use std::borrow::Cow;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use image::imageops::FilterType;
use image::{GrayImage, Luma};
use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionInputValue, SessionInputs};
use ort::value::{DynValue, Tensor};

use crate::models::OmrModelDownloadEvent;

pub const HOMR_ENCODER_FILENAME: &str = "encoder.onnx";
pub const HOMR_DECODER_FILENAME: &str = "decoder.onnx";

/// URLs officielles des checkpoints ONNX FP32 de `homr` (miroir Hugging Face CC-BY-SA-4.0).
pub const HOMR_ENCODER_URL: &str =
    "https://huggingface.co/hyperraccoon/homr-web/resolve/main/encoder_pytorch_model_617-b37c78a93962ecd3b4d64c17c1e4e9452e695497.onnx";
pub const HOMR_DECODER_URL: &str =
    "https://huggingface.co/hyperraccoon/homr-web/resolve/main/decoder_pytorch_model_617-b37c78a93962ecd3b4d64c17c1e4e9452e695497.onnx";

const TR_OMR_MAX_HEIGHT: u32 = 256;
const TR_OMR_MAX_WIDTH: u32 = 1280;
const MAX_SEQ_LEN: usize = 608;
const BOS_TOKEN: i64 = 1;
const EOS_TOKEN: i64 = 2;
const NONOTE_TOKEN: i64 = 0;

const DECODER_DEPTH: usize = 8;
const DECODER_HEADS: usize = 8;
const DECODER_DIM: usize = 512;
const HEAD_DIM: usize = DECODER_DIM / DECODER_HEADS;
const NUM_KV_CACHES: usize = DECODER_DEPTH * 4; // 32

const NORM_MEAN: f32 = 0.7931;
const NORM_STD: f32 = 0.1738;

static ORT_ENV: OnceLock<Environment> = OnceLock::new();

pub(crate) fn get_ort_env() -> Result<Environment, String> {
    if let Some(env) = ORT_ENV.get() {
        return Ok(env.clone());
    }
    let env = ort::init()
        .with_name("ChoralReader")
        .build()
        .map_err(|err| format!("Initialisation ONNX Runtime : {err}"))?;
    let _ = ORT_ENV.set(env.clone());
    Ok(env)
}

#[derive(Debug, Clone)]
pub struct DecodedSymbol {
    pub rhythm: String,
    pub pitch: String,
    pub lift: String,
    pub position: String,
    pub articulation: String,
    pub slur: String,
    /// Coordonnées `(x, y)` prédites par la tête d'attention dans le canevas `1280×256`.
    pub attention: Option<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub struct HomrVocabulary {
    pub rhythm: Vec<String>,
    pub pitch: Vec<String>,
    pub lift: Vec<String>,
    pub position: Vec<String>,
    pub articulation: Vec<String>,
    pub slur: Vec<String>,
}

impl HomrVocabulary {
    /// Reconstruit à l'identique les tables d'indices de `liebharc/homr` (`vocabulary.py`, commit `a48efea`).
    pub fn new() -> Self {
        Self {
            rhythm: build_rhythm_vocab(),
            pitch: build_pitch_vocab(),
            lift: build_lift_vocab(),
            position: build_position_vocab(),
            articulation: build_articulation_vocab(),
            slur: build_slur_vocab(),
        }
    }

    fn lookup(table: &[String], idx: usize) -> String {
        table
            .get(idx)
            .cloned()
            .unwrap_or_else(|| ".".to_string())
    }
}

impl Default for HomrVocabulary {
    fn default() -> Self {
        Self::new()
    }
}

fn build_rhythm_vocab() -> Vec<String> {
    let mut v: Vec<String> = vec![
        "PAD",
        "BOS",
        "EOS",
        "chord",
        "barline",
        "doublebarline",
        "bolddoublebarline",
        "repeatStart",
        "repeatEnd",
        "repeatEndStart",
        "voltaStart",
        "voltaStop",
        "voltaDiscontinue",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    for c in 3..6 {
        v.push(format!("clef_F{c}"));
    }
    for c in 1..6 {
        v.push(format!("clef_C{c}"));
    }
    for c in 1..3 {
        v.push(format!("clef_G{c}"));
    }
    v.push("clef_TAB5".to_string());

    for c in -7..=7 {
        v.push(format!("keySignature_{c}"));
    }
    for c in [1, 2, 3, 4, 6, 8, 12, 16, 32, 48] {
        v.push(format!("timeSignature/{c}"));
    }
    for c in 2..=10 {
        v.push(format!("rest_{c}m"));
    }

    let kern_base_durations = [0, 1, 2, 3, 4, 5, 6, 8, 10, 12, 16, 32, 64, 128];
    let graces = ["", "G"];
    let dots = ["", ".", ".."];
    let mut kern_values = Vec::new();
    for d in kern_base_durations {
        for g in graces {
            for dot in dots {
                kern_values.push(format!("{d}{g}{dot}"));
            }
        }
    }
    let irregular_durations = [
        7, 11, 13, 18, 20, 21, 22, 24, 26, 28, 30, 34, 36, 40, 48, 56, 96,
    ];

    for val in &kern_values {
        v.push(format!("note_{val}"));
    }
    for d in irregular_durations {
        v.push(format!("note_{d}"));
    }
    for val in &kern_values {
        v.push(format!("rest_{val}"));
    }
    for d in irregular_durations {
        v.push(format!("rest_{d}"));
    }

    for dyn_tok in [
        "pppp", "ppp", "pp", "p", "mp", "mf", "f", "ff", "fff", "sfz", "sffz", "fp", "sf", "fz",
        "rf", "rfz", "sfp", "empty",
    ] {
        v.push(format!("dynamic_{dyn_tok}"));
    }

    for extra in [
        "clef_G2_8vb",
        "clef_G2_8va",
        "clef_F4_8vb",
        "clef_F4_8va",
        "octaveShift_8va",
        "octaveShift_8vb",
        "octaveShiftStop",
    ] {
        v.push(extra.to_string());
    }

    v
}

fn build_lift_vocab() -> Vec<String> {
    [".", "_", "#", "##", "N", "b", "bb"]
        .into_iter()
        .map(String::from)
        .collect()
}

fn build_position_vocab() -> Vec<String> {
    [".", "upper", "upper2", "lower", "lower2"]
        .into_iter()
        .map(String::from)
        .collect()
}

fn build_pitch_vocab() -> Vec<String> {
    let mut v = vec![".".to_string(), "_".to_string()];
    let names = ["C", "D", "E", "F", "G", "A", "B"];
    let mut notes = Vec::with_capacity(70);
    for oct in 0..10 {
        for n in names {
            notes.push(format!("{n}{oct}"));
        }
    }
    notes.reverse();
    v.extend(notes);
    v
}

fn build_articulation_vocab() -> Vec<String> {
    let mut v: Vec<String> = vec![
        ".",
        "_",
        "accent",
        "accent_accentStrong",
        "accent_arpeggiate",
        "accent_arpeggiate_fermata",
        "accent_arpeggiate_staccato",
        "accent_arpeggiate_tenuto",
        "accent_breathMark",
        "accent_breathMark_fermata",
        "accent_fermata",
        "accent_fermata_tremolo",
        "accent_staccatissimo",
        "accent_staccato",
        "accent_staccato_tenuto",
        "accent_staccato_tremolo",
        "accent_staccato_trill",
        "accent_tenuto",
        "accent_tremolo",
        "accent_trill",
        "accentStrong",
        "accentStrong_arpeggiate",
        "accentStrong_arpeggiate_fermata",
        "accentStrong_arpeggiate_staccato",
        "accentStrong_arpeggiate_tenuto",
        "accentStrong_breathMark",
        "accentStrong_breathMark_fermata",
        "accentStrong_fermata",
        "accentStrong_fermata_tremolo",
        "accentStrong_staccatissimo",
        "accentStrong_staccato",
        "accentStrong_staccato_tenuto",
        "accentStrong_staccato_tremolo",
        "accentStrong_staccato_trill",
        "accentStrong_tenuto",
        "accentStrong_tremolo",
        "accentStrong_trill",
        "arpeggiate",
        "arpeggiate_breathMark",
        "arpeggiate_fermata",
        "arpeggiate_fermata_staccato",
        "arpeggiate_fermata_tenuto",
        "arpeggiate_staccatissimo",
        "arpeggiate_staccatissimo_staccato",
        "arpeggiate_staccato",
        "arpeggiate_staccato_tenuto",
        "arpeggiate_tenuto",
        "arpeggiate_tremolo",
        "arpeggiate_trill",
        "breathMark",
        "breathMark_fermata",
        "breathMark_fermata_tenuto",
        "breathMark_staccato",
        "breathMark_tenuto",
        "breathMark_tremolo",
        "breathMark_trill",
        "fermata",
        "fermata_staccato",
        "fermata_tenuto",
        "fermata_tremolo",
        "fermata_trill",
        "fermata_turn",
        "mordent",
        "staccatissimo",
        "staccatissimo_staccato",
        "staccatissimo_staccato_tenuto",
        "staccatissimo_staccato_tenuto_trill",
        "staccatissimo_tenuto",
        "staccato",
        "staccato_tenuto",
        "staccato_tremolo",
        "staccato_trill",
        "staccato_turn",
        "tenuto",
        "tenuto_tremolo",
        "tenuto_trill",
        "tremolo",
        "trill",
        "trill_turn",
        "turn",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    for modifier in [
        "piu", "dolce", "poco", "espress", "subito", "atempo", "leggiero", "pocopiu", "sempre",
    ] {
        v.push(format!("dynamic_{modifier}"));
    }

    for extra in [
        "accent_accentStrong_tremolo",
        "accent_arpeggiate_staccatissimo",
        "accent_fermata_trill",
        "fermata_mordent_staccato_trill",
        "fermata_staccatissimo",
        "mordent_staccato",
        "mordent_trill",
    ] {
        v.push(extra.to_string());
    }

    v
}

fn build_slur_vocab() -> Vec<String> {
    let slurs = ["slurStart_slurStop", "slurStart", "slurStop"];
    let beams = ["beamStart", "beamContinue", "beamStop"];
    let mut v: Vec<String> = vec![".".to_string(), "_".to_string()];
    for s in slurs {
        v.push(s.to_string());
    }
    for b in beams {
        v.push(b.to_string());
        for s in slurs {
            v.push(format!("{b}_{s}"));
        }
    }
    v
}

/// Prépare un crop de portée en niveaux de gris dans le canevas exact `1280×256` attendu par `homr`.
pub fn prepare_staff_tensor(
    page_gray: &[u8],
    page_width: u32,
    page_height: u32,
    x_min: u32,
    y_min: u32,
    x_max: u32,
    y_max: u32,
) -> Vec<f32> {
    let x0 = x_min.min(page_width.saturating_sub(1));
    let y0 = y_min.min(page_height.saturating_sub(1));
    let x1 = x_max.max(x0 + 1).min(page_width);
    let y1 = y_max.max(y0 + 1).min(page_height);

    let crop_w = (x1 - x0).max(1);
    let crop_h = (y1 - y0).max(1);

    let mut cropped = GrayImage::new(crop_w, crop_h);
    for cy in 0..crop_h {
        let src_row = ((y0 + cy) as usize) * (page_width as usize);
        for cx in 0..crop_w {
            let px = page_gray[src_row + (x0 + cx) as usize];
            cropped.put_pixel(cx, cy, Luma([px]));
        }
    }

    // Ratio exact `homr::staff_parsing::get_tr_omr_canvas_size`
    let tr_ratio = (TR_OMR_MAX_HEIGHT as f32) / (TR_OMR_MAX_WIDTH as f32);
    let crop_ratio = (crop_h as f32) / (crop_w as f32);
    let (new_w, new_h) = if crop_ratio > tr_ratio {
        let w = ((crop_w as f32 / crop_h as f32) * TR_OMR_MAX_HEIGHT as f32)
            .round()
            .clamp(1.0, TR_OMR_MAX_WIDTH as f32) as u32;
        (w, TR_OMR_MAX_HEIGHT)
    } else {
        let h = ((crop_h as f32 / crop_w as f32) * TR_OMR_MAX_WIDTH as f32)
            .round()
            .clamp(1.0, TR_OMR_MAX_HEIGHT as f32) as u32;
        (TR_OMR_MAX_WIDTH, h)
    };

    let resized = image::imageops::resize(&cropped, new_w, new_h, FilterType::Triangle);

    // Canevas blanc `255` de `1280×256`, aligné à gauche (x=0) et centré verticalement.
    let y_offset = (TR_OMR_MAX_HEIGHT.saturating_sub(new_h)) / 2;
    let total_pixels = (TR_OMR_MAX_HEIGHT as usize) * (TR_OMR_MAX_WIDTH as usize);
    let white_norm = (1.0_f32 - NORM_MEAN) / NORM_STD;
    let mut tensor = vec![white_norm; total_pixels];

    for ry in 0..new_h {
        let dst_row = ((y_offset + ry) as usize) * (TR_OMR_MAX_WIDTH as usize);
        for rx in 0..new_w {
            let val = (resized.get_pixel(rx, ry).0[0] as f32) / 255.0;
            tensor[dst_row + rx as usize] = (val - NORM_MEAN) / NORM_STD;
        }
    }

    tensor
}

/// Session ONNX Runtime `homr` (Encodeur + Décodeur Transformer avec KV-cache).
pub struct HomrOnnxSession {
    encoder: Session,
    decoder: Session,
    vocab: HomrVocabulary,
}

impl HomrOnnxSession {
    pub fn load(models_dir: &Path) -> Result<Self, String> {
        Self::load_with_threads(models_dir, 2)
    }

    /// Charge une session ONNX Runtime (`encoder.onnx` + `decoder.onnx`) avec un nombre de threads
    /// intra-opérateur explicitement calibré pour un pool multi-workers sans sur-souscription CPU.
    pub fn load_with_threads(models_dir: &Path, intra_threads: usize) -> Result<Self, String> {
        let encoder_path = models_dir.join(HOMR_ENCODER_FILENAME);
        let decoder_path = models_dir.join(HOMR_DECODER_FILENAME);

        if !encoder_path.is_file() || !decoder_path.is_file() {
            return Err(format!(
                "Modèles ONNX manquants dans {}. Téléchargez {} et {}.",
                models_dir.display(),
                HOMR_ENCODER_FILENAME,
                HOMR_DECODER_FILENAME
            ));
        }

        let threads = intra_threads.clamp(1, 8);
        let env = get_ort_env()?;
        let encoder = Session::builder(&env)
            .map_err(|err| format!("Builder encodeur ONNX : {err}"))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|err| format!("Opt encodeur ONNX : {err}"))?
            .with_intra_threads(threads)
            .map_err(|err| format!("Threads encodeur ONNX : {err}"))?
            .with_inter_threads(1)
            .map_err(|err| format!("Inter-threads encodeur ONNX : {err}"))?
            .with_parallel_execution(false)
            .map_err(|err| format!("Exec encodeur ONNX : {err}"))?
            .commit_from_file(&encoder_path)
            .map_err(|err| format!("Chargement {} : {err}", encoder_path.display()))?;

        let decoder = Session::builder(&env)
            .map_err(|err| format!("Builder décodeur ONNX : {err}"))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|err| format!("Opt décodeur ONNX : {err}"))?
            .with_intra_threads(threads)
            .map_err(|err| format!("Threads décodeur ONNX : {err}"))?
            .with_inter_threads(1)
            .map_err(|err| format!("Inter-threads décodeur ONNX : {err}"))?
            .with_parallel_execution(false)
            .map_err(|err| format!("Exec décodeur ONNX : {err}"))?
            .commit_from_file(&decoder_path)
            .map_err(|err| format!("Chargement {} : {err}", decoder_path.display()))?;

        Ok(Self {
            encoder,
            decoder,
            vocab: HomrVocabulary::new(),
        })
    }

    /// Transcrit une portée unique (`[1, 1, 256, 1280]` normalisé) en symboles musicaux `homr`.
    pub fn predict_staff(&mut self, input_tensor_data: Vec<f32>) -> Result<Vec<DecodedSymbol>, String> {
        let input_tensor = Tensor::from_array((
            [1usize, 1, TR_OMR_MAX_HEIGHT as usize, TR_OMR_MAX_WIDTH as usize],
            input_tensor_data,
        ))
        .map_err(|err| format!("Tenseur entrée encodeur : {err}"))?;

        let encoder_outputs = self
            .encoder
            .run(SessionInputs::from(vec![(
                Cow::Borrowed("input"),
                SessionInputValue::from(input_tensor),
            )]))
            .map_err(|err| format!("Inférence encodeur ONNX : {err}"))?;

        let (ctx_shape, ctx_slice) = encoder_outputs["output"]
            .try_extract_tensor::<f32>()
            .map_err(|err| format!("Extraction contexte encodeur : {err}"))?;

        if ctx_shape.len() != 3 {
            return Err(format!(
                "Forme inattendue du contexte encodeur : {:?}",
                ctx_shape
            ));
        }
        let ctx_dims = [
            ctx_shape[0] as usize,
            ctx_shape[1] as usize,
            ctx_shape[2] as usize,
        ];
        let full_context_data = ctx_slice.to_vec();
        let reduced_len = ctx_dims[0] * ctx_dims[2];
        let reduced_context_data = full_context_data[..reduced_len.min(full_context_data.len())].to_vec();
        drop(encoder_outputs);

        let full_context_val: DynValue = Tensor::from_array((ctx_dims, full_context_data))
            .map_err(|err| format!("Tenseur contexte complet : {err}"))?
            .into_dyn();
        let reduced_context_val: DynValue =
            Tensor::from_array(([ctx_dims[0], 1, ctx_dims[2]], reduced_context_data))
                .map_err(|err| format!("Tenseur contexte réduit : {err}"))?
                .into_dyn();

        // Initialise les 32 tenseurs KV-cache vides `[1, 8, 0, 64]`.
        let mut kv_caches: Vec<DynValue> = Vec::with_capacity(NUM_KV_CACHES);
        for _ in 0..NUM_KV_CACHES {
            let empty_cache = Tensor::<f32>::from_array((
                [1usize, DECODER_HEADS, 0, HEAD_DIM],
                Vec::<f32>::new(),
            ))
            .map_err(|err| format!("Initialisation KV-cache : {err}"))?
            .into_dyn();
            kv_caches.push(empty_cache);
        }

        let kv_in_names: Vec<String> = (0..NUM_KV_CACHES).map(|i| format!("cache_in{i}")).collect();
        let kv_out_names: Vec<String> =
            (0..NUM_KV_CACHES).map(|i| format!("cache_out{i}")).collect();

        let mut cur_rhythm = BOS_TOKEN;
        let mut cur_pitch = NONOTE_TOKEN;
        let mut cur_lift = NONOTE_TOKEN;
        let mut cur_articulation = NONOTE_TOKEN;
        let mut cur_slur = NONOTE_TOKEN;

        let mut symbols = Vec::new();

        for step in 0..MAX_SEQ_LEN {
            let t_rhythm = Tensor::from_array(([1usize, 1], vec![cur_rhythm]))
                .map_err(|e| format!("Tenseur rhythms : {e}"))?;
            let t_pitch = Tensor::from_array(([1usize, 1], vec![cur_pitch]))
                .map_err(|e| format!("Tenseur pitchs : {e}"))?;
            let t_lift = Tensor::from_array(([1usize, 1], vec![cur_lift]))
                .map_err(|e| format!("Tenseur lifts : {e}"))?;
            let t_art = Tensor::from_array(([1usize, 1], vec![cur_articulation]))
                .map_err(|e| format!("Tenseur articulations : {e}"))?;
            let t_slur = Tensor::from_array(([1usize, 1], vec![cur_slur]))
                .map_err(|e| format!("Tenseur slurs : {e}"))?;
            let t_cache_len = Tensor::from_array(([1usize], vec![step as i64]))
                .map_err(|e| format!("Tenseur cache_len : {e}"))?;

            let mut inputs: Vec<(Cow<'_, str>, SessionInputValue<'_>)> =
                Vec::with_capacity(7 + NUM_KV_CACHES);
            inputs.push((Cow::Borrowed("rhythms"), SessionInputValue::from(t_rhythm)));
            inputs.push((Cow::Borrowed("pitchs"), SessionInputValue::from(t_pitch)));
            inputs.push((Cow::Borrowed("lifts"), SessionInputValue::from(t_lift)));
            inputs.push((
                Cow::Borrowed("articulations"),
                SessionInputValue::from(t_art),
            ));
            inputs.push((Cow::Borrowed("slurs"), SessionInputValue::from(t_slur)));
            inputs.push((
                Cow::Borrowed("context"),
                if step == 0 {
                    SessionInputValue::from(&full_context_val)
                } else {
                    SessionInputValue::from(&reduced_context_val)
                },
            ));
            inputs.push((
                Cow::Borrowed("cache_len"),
                SessionInputValue::from(t_cache_len),
            ));

            for (name, cache_val) in kv_in_names.iter().zip(kv_caches.drain(..)) {
                inputs.push((Cow::Borrowed(name.as_str()), SessionInputValue::from(cache_val)));
            }

            let mut outputs = self
                .decoder
                .run(SessionInputs::from(inputs))
                .map_err(|err| format!("Inférence décodeur ONNX (step {step}) : {err}"))?;

            let next_rhythm = argmax_last_step(&outputs["out_rhythms"], 0)?;
            let rhythm_str = HomrVocabulary::lookup(&self.vocab.rhythm, next_rhythm);
            // Une note (`note_*`) a toujours une hauteur musicale réelle (indices >= 2, jamais `.` ni `_`).
            let pitch_start_idx = if rhythm_str.starts_with("note_") { 2 } else { 0 };
            let next_pitch = argmax_last_step(&outputs["out_pitchs"], pitch_start_idx)?;
            let next_lift = argmax_last_step(&outputs["out_lifts"], 0)?;
            let next_pos = argmax_last_step(&outputs["out_positions"], 0)?;
            let next_art = argmax_last_step(&outputs["out_articulations"], 0)?;
            let next_slur = argmax_last_step(&outputs["out_slurs"], 0)?;
            let attention = extract_attention_xy(&outputs["attention"]);

            if next_rhythm as i64 == EOS_TOKEN {
                break;
            }

            let mut next_caches = Vec::with_capacity(NUM_KV_CACHES);
            for out_name in &kv_out_names {
                let next_cache = outputs
                    .remove(out_name.as_str())
                    .ok_or_else(|| format!("Sortie KV-cache '{out_name}' manquante"))?;
                next_caches.push(next_cache);
            }
            kv_caches = next_caches;

            let position = HomrVocabulary::lookup(&self.vocab.position, next_pos);
            symbols.push(DecodedSymbol {
                rhythm: rhythm_str,
                pitch: HomrVocabulary::lookup(&self.vocab.pitch, next_pitch),
                lift: HomrVocabulary::lookup(&self.vocab.lift, next_lift),
                position,
                articulation: HomrVocabulary::lookup(&self.vocab.articulation, next_art),
                slur: HomrVocabulary::lookup(&self.vocab.slur, next_slur),
                attention,
            });

            cur_rhythm = next_rhythm as i64;
            cur_pitch = next_pitch as i64;
            cur_lift = next_lift as i64;
            cur_articulation = next_art as i64;
            cur_slur = next_slur as i64;
        }

        Ok(symbols)
    }
}

fn argmax_last_step(value: &DynValue, start_idx: usize) -> Result<usize, String> {
    let (shape, data) = value
        .try_extract_tensor::<f32>()
        .map_err(|err| format!("Extraction logits ONNX : {err}"))?;

    if data.is_empty() || shape.is_empty() {
        return Ok(start_idx);
    }
    let vocab_size = *shape.last().unwrap_or(&1) as usize;
    if vocab_size == 0 || data.len() < vocab_size {
        return Ok(start_idx);
    }

    let last_slice = &data[data.len() - vocab_size..];
    let first = start_idx.min(vocab_size.saturating_sub(1));
    let mut best_idx = first;
    let mut best_val = f32::NEG_INFINITY;
    for (idx, &val) in last_slice.iter().enumerate().skip(first) {
        if val > best_val {
            best_val = val;
            best_idx = idx;
        }
    }
    Ok(best_idx)
}

fn extract_attention_xy(value: &DynValue) -> Option<(f32, f32)> {
    let (_, data) = value.try_extract_tensor::<f32>().ok()?;
    if data.len() < 2 {
        return None;
    }
    let x = data[data.len() - 2];
    let y = data[data.len() - 1];
    if x.is_finite() && y.is_finite() {
        Some((x, y))
    } else {
        None
    }
}

/// Télécharge en une fois les deux modèles ONNX `homr` (`encoder.onnx` + `decoder.onnx`)
/// dans `<app_data_dir>/models/homr/` avec progression en streaming.
pub async fn download_homr_models<F>(models_dir: &Path, mut on_progress: F) -> Result<(), String>
where
    F: FnMut(OmrModelDownloadEvent),
{
    fs::create_dir_all(models_dir)
        .map_err(|err| format!("Impossible de créer {}: {err}", models_dir.display()))?;

    let client = reqwest::Client::builder()
        .user_agent("ChoralReader/0.1")
        .build()
        .map_err(|err| format!("Client HTTP : {err}"))?;

    let files = [
        (HOMR_ENCODER_FILENAME, HOMR_ENCODER_URL),
        (HOMR_DECODER_FILENAME, HOMR_DECODER_URL),
    ];

    for (index, (filename, url)) in files.iter().enumerate() {
        let dest_path: PathBuf = models_dir.join(filename);
        if dest_path.is_file() && fs::metadata(&dest_path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
            on_progress(OmrModelDownloadEvent {
                model_name: (*filename).to_string(),
                file_index: index + 1,
                total_files: files.len(),
                downloaded_bytes: fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(0),
                total_bytes: fs::metadata(&dest_path).ok().map(|m| m.len()),
                percent: (((index + 1) * 100) / files.len()) as u8,
                message: format!("{filename} déjà présent localement."),
            });
            continue;
        }

        on_progress(OmrModelDownloadEvent {
            model_name: (*filename).to_string(),
            file_index: index + 1,
            total_files: files.len(),
            downloaded_bytes: 0,
            total_bytes: None,
            percent: ((index * 100) / files.len()) as u8,
            message: format!("Connexion pour télécharger {filename}…"),
        });

        let mut response = client
            .get(*url)
            .send()
            .await
            .map_err(|err| format!("Téléchargement {filename} : {err}"))?;

        if !response.status().is_success() {
            return Err(format!(
                "Échec téléchargement {filename} : HTTP {}",
                response.status()
            ));
        }

        let total_bytes = response.content_length();
        let part_path = models_dir.join(format!("{filename}.part"));
        let mut out_file = File::create(&part_path)
            .map_err(|err| format!("Création fichier temporaire {} : {err}", part_path.display()))?;

        let mut downloaded: u64 = 0;
        let mut last_emitted_percent: u8 = 255;

        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|err| format!("Flux téléchargement {filename} : {err}"))?
        {
            out_file
                .write_all(&chunk)
                .map_err(|err| format!("Écriture {filename} : {err}"))?;
            downloaded += chunk.len() as u64;

            let file_pct = total_bytes
                .filter(|&t| t > 0)
                .map(|t| ((downloaded.saturating_mul(100)) / t).min(100) as u8)
                .unwrap_or(50);
            let overall_pct =
                ((index as u16 * 100 + file_pct as u16) / files.len() as u16).min(100) as u8;

            if overall_pct != last_emitted_percent {
                last_emitted_percent = overall_pct;
                on_progress(OmrModelDownloadEvent {
                    model_name: (*filename).to_string(),
                    file_index: index + 1,
                    total_files: files.len(),
                    downloaded_bytes: downloaded,
                    total_bytes,
                    percent: overall_pct,
                    message: format!(
                        "Téléchargement {filename} ({:.1} Mo{})…",
                        downloaded as f64 / 1_048_576.0,
                        total_bytes
                            .map(|t| format!(" / {:.1} Mo", t as f64 / 1_048_576.0))
                            .unwrap_or_default()
                    ),
                });
            }
        }

        out_file
            .flush()
            .map_err(|err| format!("Finalisation {filename} : {err}"))?;
        drop(out_file);

        fs::rename(&part_path, &dest_path)
            .map_err(|err| format!("Installation {filename} : {err}"))?;
    }

    on_progress(OmrModelDownloadEvent {
        model_name: "homr".to_string(),
        file_index: files.len(),
        total_files: files.len(),
        downloaded_bytes: 0,
        total_bytes: None,
        percent: 100,
        message: "Modèles ONNX prêts (100 % hors ligne).".to_string(),
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homr_vocabulary_indices_match_reference() {
        let vocab = HomrVocabulary::new();
        assert_eq!(vocab.rhythm[0], "PAD");
        assert_eq!(vocab.rhythm[1], "BOS");
        assert_eq!(vocab.rhythm[2], "EOS");
        assert_eq!(vocab.rhythm[3], "chord");
        assert_eq!(vocab.rhythm[4], "barline");
        assert_eq!(vocab.lift, vec![".", "_", "#", "##", "N", "b", "bb"]);
        assert_eq!(vocab.pitch[0], ".");
        assert_eq!(vocab.pitch[1], "_");
        assert_eq!(vocab.pitch[2], "B9");
        assert_eq!(vocab.pitch.last().map(String::as_str), Some("C0"));
        assert_eq!(vocab.position[0], ".");
        assert_eq!(vocab.position[1], "upper");
        assert!(vocab.rhythm.iter().any(|t| t == "clef_G2_8vb"));
        assert!(vocab.rhythm.iter().any(|t| t == "note_4"));
        assert!(vocab.rhythm.iter().any(|t| t == "rest_4"));
    }
}
