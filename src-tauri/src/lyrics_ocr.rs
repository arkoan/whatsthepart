//! Lecture des paroles sur les partitions scannées (le PDF ne contient que des images).
//!
//! 100 % local et portable (macOS / Windows / Android) : modèle de reconnaissance de texte
//! PaddleOCR **PP-OCRv5 latin** (32 langues, accents compris) au format ONNX, exécuté par le même
//! moteur `ort` que la lecture des notes. Aucun dictionnaire de mots : le texte est repris tel que lu.
//!
//! Étapes, pour chaque portée :
//! 1. repérer la ligne de paroles juste sous la portée (profil d'encre des lignes de pixels, en
//!    ignorant les longs traits horizontaux : ligatures, soufflets, lignes de prolongation) ;
//! 2. lire la ligne entière sur 3 variantes de l'image (brute, contrastée, noir et blanc) et garder
//!    la lecture la plus sûre ;
//! 3. situer chaque caractère d'après le pas temporel CTC où il est émis, puis regrouper en mots ;
//! 4. les mots positionnés rejoignent le placement commun (`lyrics::apply_pdf_lyrics_to_musicxml`).

use std::borrow::Cow;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionInputValue, SessionInputs};
use ort::value::Tensor;
use sha2::{Digest, Sha256};

use crate::lyrics::PageTextToken;
use crate::models::OmrModelDownloadEvent;
use crate::omr::{DetectedStaff, RasterizedPage};

pub const LYRICS_OCR_MODEL_FILENAME: &str = "latin_rec.onnx";
pub const LYRICS_OCR_DICT_FILENAME: &str = "latin_dict.txt";

/// Révision figée du dépôt (les fichiers ne peuvent pas changer sous nos pieds).
const MODEL_REVISION: &str = "7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65";
const MODEL_URL_BASE: &str = "https://huggingface.co/monkt/paddleocr-onnx/resolve";

/// Fichiers du modèle : (nom local, chemin distant, SHA-256, taille approximative en octets).
const MODEL_FILES: [(&str, &str, &str, u64); 2] = [
    (
        LYRICS_OCR_MODEL_FILENAME,
        "languages/latin/rec.onnx",
        "614ffc2d6d3902d360fad7f1b0dd455ee45e877069d14c4e51a99dc4ef144409",
        7_862_832,
    ),
    (
        LYRICS_OCR_DICT_FILENAME,
        "languages/latin/dict.txt",
        "3c0a8a79b612653c25f765271714f71281e4e955962c153e272b7b8c1d2b13ff",
        1_634,
    ),
];

/// Hauteur d'entrée attendue par le modèle (`[N, 3, 48, W]`).
const INPUT_HEIGHT: usize = 48;
/// Largeur maximale d'une ligne redimensionnée (au-delà, la ligne est découpée en tronçons).
const MAX_INPUT_WIDTH: usize = 2400;
const INK_THRESHOLD: u8 = 150;

pub fn lyrics_models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("lyrics")
}

pub fn is_lyrics_ocr_ready(dir: &Path) -> bool {
    MODEL_FILES.iter().all(|(name, _, _, size)| {
        fs::metadata(dir.join(name))
            .map(|m| m.is_file() && m.len() + 64 >= *size / 2)
            .unwrap_or(false)
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Télécharge le module de lecture des paroles (~8 Mo) et vérifie l'empreinte de chaque fichier.
pub async fn download_lyrics_ocr_model<F>(dir: &Path, mut on_progress: F) -> Result<(), String>
where
    F: FnMut(OmrModelDownloadEvent),
{
    fs::create_dir_all(dir).map_err(|err| format!("Impossible de créer {}: {err}", dir.display()))?;
    let client = reqwest::Client::builder()
        .user_agent("WhatsThePart/1.1")
        .build()
        .map_err(|err| format!("Client HTTP : {err}"))?;

    for (index, (name, remote, expected_sha, size)) in MODEL_FILES.iter().enumerate() {
        let dest = dir.join(name);
        if let Ok(existing) = fs::read(&dest) {
            if sha256_hex(&existing) == *expected_sha {
                continue;
            }
        }
        on_progress(OmrModelDownloadEvent {
            model_name: (*name).to_string(),
            file_index: index + 1,
            total_files: MODEL_FILES.len(),
            downloaded_bytes: 0,
            total_bytes: Some(*size),
            percent: ((index * 100) / MODEL_FILES.len()) as u8,
            message: "Téléchargement du module de lecture des paroles…".to_string(),
        });
        let url = format!("{MODEL_URL_BASE}/{MODEL_REVISION}/{remote}");
        let response = client
            .get(&url)
            .send()
            .await
            .map_err(|err| format!("Téléchargement du module des paroles : {err}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "Téléchargement du module des paroles impossible (HTTP {}).",
                response.status()
            ));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|err| format!("Téléchargement du module des paroles : {err}"))?;
        if sha256_hex(&bytes) != *expected_sha {
            return Err(
                "Le module de lecture des paroles téléchargé est altéré (empreinte invalide) : \
                 il n'a pas été installé."
                    .to_string(),
            );
        }
        let part = dir.join(format!("{name}.part"));
        let mut file =
            File::create(&part).map_err(|err| format!("Écriture du module des paroles : {err}"))?;
        file.write_all(&bytes)
            .map_err(|err| format!("Écriture du module des paroles : {err}"))?;
        drop(file);
        fs::rename(&part, &dest).map_err(|err| format!("Installation du module des paroles : {err}"))?;
    }
    on_progress(OmrModelDownloadEvent {
        model_name: "paroles".to_string(),
        file_index: MODEL_FILES.len(),
        total_files: MODEL_FILES.len(),
        downloaded_bytes: 0,
        total_bytes: None,
        percent: 100,
        message: "Lecture des paroles sur les scans prête.".to_string(),
    });
    Ok(())
}

// ============================================================================
// Repérage de la ligne de paroles sous une portée
// ============================================================================

/// Zone d'une ligne de paroles sur la page (pixels raster).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LyricLineRegion {
    pub x0: u32,
    pub x1: u32,
    pub y0: u32,
    pub y1: u32,
    /// Ligne de base (bas des lettres sans jambage).
    pub baseline: f32,
    /// Corps estimé de la police.
    pub font_px: f32,
}

/// Encre « textuelle » d'une ligne de pixels : les longs traits horizontaux (ligatures, soufflets,
/// lignes de prolongation) ne comptent pas.
fn row_text_ink(gray: &[u8], w: u32, y: u32, x0: u32, x1: u32, max_run: u32) -> u32 {
    let row = &gray[(y * w) as usize..((y + 1) * w) as usize];
    let mut total = 0u32;
    let mut run = 0u32;
    for &px in &row[x0 as usize..=x1 as usize] {
        if px < INK_THRESHOLD {
            run += 1;
        } else {
            if run > 0 && run <= max_run {
                total += run;
            }
            run = 0;
        }
    }
    if run > 0 && run <= max_run {
        total += run;
    }
    total
}

/// Repère la 1re ligne de texte candidate sous la portée (voir `find_lyric_line_candidates`).
pub fn find_lyric_line(
    gray: &[u8],
    w: u32,
    h: u32,
    staff: &DetectedStaff,
    next_staff_top: Option<u32>,
) -> Option<LyricLineRegion> {
    find_lyric_line_candidates(gray, w, h, staff, next_staff_top).into_iter().next()
}

/// Lignes de texte candidates sous la portée, de haut en bas (4 au plus). Plusieurs bandes
/// d'encre peuvent ressembler à du texte : têtes de notes et lignes supplémentaires sous la
/// portée (notes graves d'une voix aiguë), nuances, paroles. La lecture de chacune départage
/// ensuite (`LyricsOcr::read_page_tokens`).
pub fn find_lyric_line_candidates(
    gray: &[u8],
    w: u32,
    h: u32,
    staff: &DetectedStaff,
    next_staff_top: Option<u32>,
) -> Vec<LyricLineRegion> {
    let unit = staff.unit_size();
    let x0 = staff.x_min.min(w.saturating_sub(1));
    let x1 = staff.x_max.min(w.saturating_sub(1));
    if x1 <= x0 + 10 {
        return Vec::new();
    }
    let band_top = (staff.y_bottom as f32 + 0.9 * unit) as u32;
    let mut band_bottom = (staff.y_bottom as f32 + 9.0 * unit) as u32;
    if let Some(next) = next_staff_top {
        band_bottom = band_bottom.min(next.saturating_sub((0.4 * unit) as u32));
    }
    band_bottom = band_bottom.min(h.saturating_sub(1));
    if band_bottom <= band_top + 4 {
        return Vec::new();
    }

    let max_run = (2.5 * unit).max(6.0) as u32;
    let profile: Vec<u32> = (band_top..=band_bottom)
        .map(|y| row_text_ink(gray, w, y, x0, x1, max_run))
        .collect();
    let staff_width = (x1 - x0) as f32;
    // Encre minimale d'une ligne de texte (un mot court suffit : « huh », « oh »).
    let min_peak = (0.006 * staff_width).max(4.0);

    // Bandes denses, de la plus encrée à la moins encrée : chacune est grandie autour de son pic
    // (seuil relatif à ce pic), puis retirée avant de chercher la suivante.
    let mut used = vec![false; profile.len()];
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for _ in 0..6 {
        let Some((pi, &pv)) = profile.iter().enumerate().filter(|(i, _)| !used[*i]).max_by_key(|(_, v)| **v) else {
            break;
        };
        if (pv as f32) < min_peak {
            break;
        }
        let thr = (pv as f32 * 0.32).max(3.0) as u32;
        let grow = |dir: isize| -> usize {
            let mut last = pi as isize;
            let mut i = pi as isize + dir;
            while i >= 0 && (i as usize) < profile.len() && !used[i as usize] {
                if profile[i as usize] >= thr {
                    last = i;
                } else if (i - last).abs() > 2 {
                    // Tolère 2 lignes claires (interlettrage) avant de clore la bande.
                    break;
                }
                i += dir;
            }
            last as usize
        };
        let (g0, g1) = (grow(-1), grow(1));
        let lo = g0.saturating_sub(2);
        let hi = (g1 + 2).min(profile.len() - 1);
        for u in used.iter_mut().take(hi + 1).skip(lo) {
            *u = true;
        }
        groups.push((g0, g1));
    }
    groups.sort();

    let mut out = Vec::new();
    // Bas de la dernière bande retenue (têtes de notes graves au-dessus des paroles, par exemple).
    let mut prev_kept_bottom: Option<u32> = None;
    for &(g0, g1) in groups.iter() {
        let core_h = (g1 - g0 + 1) as f32;
        if core_h < 0.45 * unit || core_h > 3.2 * unit {
            continue;
        }
        let c0 = band_top + g0 as u32;
        let c1 = band_top + g1 as u32;
        // Étendue horizontale du texte sur la hauteur d'x.
        let mut first: Option<u32> = None;
        let mut last = 0u32;
        let mut ink_cols = 0u32;
        for x in x0..=x1 {
            let has = (c0..=c1).any(|y| gray[(y * w + x) as usize] < INK_THRESHOLD);
            if has {
                ink_cols += 1;
                first.get_or_insert(x);
                last = x;
            }
        }
        let Some(first) = first else { continue };
        if (ink_cols as f32) < 0.02 * staff_width {
            continue;
        }
        let pad_x = (0.6 * unit) as u32;
        let mut y0 = (c0 as f32 - 1.0 * core_h).max(band_top.saturating_sub((0.3 * unit) as u32) as f32) as u32;
        let y1 = ((c1 as f32 + 0.75 * core_h) as u32).min(band_bottom.max(c1 + 1));
        // La zone lue ne remonte pas sur la bande retenue au-dessus (têtes de notes) : son encre
        // fausserait la lecture. Le haut des lettres (hampes des d, l…) reste compris.
        if let Some(pb) = prev_kept_bottom {
            y0 = y0.max(pb + 1).min(c0);
        }
        prev_kept_bottom = Some(y1);
        out.push(LyricLineRegion {
            x0: first.saturating_sub(pad_x),
            x1: (last + pad_x).min(w - 1),
            y0,
            y1: y1.min(h - 1),
            baseline: c1 as f32 + 0.5,
            font_px: (core_h * 2.0).max(unit),
        });
        if out.len() == 4 {
            break;
        }
    }
    out
}

// ============================================================================
// Reconnaissance d'une ligne (modèle CTC)
// ============================================================================

/// Caractère lu : texte, centre horizontal sur la page et confiance.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadChar {
    pub text: String,
    pub x: f32,
    pub conf: f32,
}

/// Décodage CTC glouton : un caractère par changement de classe non vide, situé au pas émis.
/// `probs` est `[T × classes]` ; la classe 0 est le « vide » CTC.
pub fn ctc_decode(
    probs: &[f32],
    steps: usize,
    classes: usize,
    charset: &[String],
    x_of_step: impl Fn(usize) -> f32,
) -> (Vec<ReadChar>, f32) {
    let mut out = Vec::new();
    let mut prev = 0usize;
    let mut conf_sum = 0.0f32;
    let mut conf_n = 0usize;
    for t in 0..steps {
        let row = &probs[t * classes..(t + 1) * classes];
        let (mut best, mut best_p) = (0usize, f32::MIN);
        for (k, &p) in row.iter().enumerate() {
            if p > best_p {
                best = k;
                best_p = p;
            }
        }
        if best != 0 && best != prev {
            let text = charset.get(best).cloned().unwrap_or_default();
            if !text.is_empty() {
                if text != " " {
                    conf_sum += best_p;
                    conf_n += 1;
                }
                out.push(ReadChar {
                    text,
                    x: x_of_step(t),
                    conf: best_p,
                });
            }
        }
        prev = best;
    }
    let mean = if conf_n > 0 { conf_sum / conf_n as f32 } else { 0.0 };
    (out, mean)
}

/// Caractères possibles dans des paroles : lettres (accents compris), chiffres, apostrophes,
/// tirets, élisions et ponctuation. Le reste (•, @, $, ², |, ~…) est du bruit de lecture.
fn is_lyric_char(c: char) -> bool {
    c.is_alphabetic()
        || c.is_ascii_digit()
        || matches!(
            c,
            '\'' | '\u{2019}' | '\u{2018}' | '-' | '\u{2010}' | '\u{2011}' | '\u{2013}' | '_' | '\u{203F}'
                | ',' | '.' | ';' | ':' | '!' | '?' | '(' | ')' | '"' | '\u{201C}' | '\u{201D}'
                | '\u{00AB}' | '\u{00BB}' | '\u{2026}'
        )
}

/// Regroupe les caractères lus en mots positionnés (espaces lus ou grands écarts).
pub fn chars_to_tokens(chars: &[ReadChar], baseline: f32, font_px: f32) -> Vec<PageTextToken> {
    let mut tokens = Vec::new();
    let mut word: Vec<&ReadChar> = Vec::new();
    let flush = |word: &mut Vec<&ReadChar>, tokens: &mut Vec<PageTextToken>| {
        if word.is_empty() {
            return;
        }
        let text: String = word.iter().map(|c| c.text.as_str()).collect();
        let mean_conf = word.iter().map(|c| c.conf).sum::<f32>() / word.len() as f32;
        // Traits isolés (hampes, barres) pris pour des lettres : écartés.
        let is_stroke_noise = text.chars().count() == 1
            && matches!(text.as_str(), "|" | "I" | "l" | "1" | "!" | "i" | "'" | "." | ",")
            && mean_conf < 0.85;
        if mean_conf >= 0.45 && !is_stroke_noise && !text.trim().is_empty() {
            let first = word.first().unwrap().x;
            let last = word.last().unwrap().x;
            let n = word.len();
            let char_w = if n > 1 {
                ((last - first) / (n - 1) as f32).clamp(0.25 * font_px, 0.9 * font_px)
            } else {
                0.5 * font_px
            };
            tokens.push(PageTextToken {
                text: text.trim().to_string(),
                x: first - 0.5 * char_w,
                width: (last - first) + char_w,
                baseline,
                font_px,
                is_italic: false,
                from_scan: true,
            });
        }
        word.clear();
    };
    for c in chars {
        if !c.text.trim().is_empty() && !c.text.chars().all(is_lyric_char) {
            continue;
        }
        if c.text.trim().is_empty() {
            flush(&mut word, &mut tokens);
            continue;
        }
        if let Some(prev) = word.last() {
            if c.x - prev.x > 1.3 * font_px {
                flush(&mut word, &mut tokens);
            }
        }
        word.push(c);
    }
    flush(&mut word, &mut tokens);
    tokens
}

fn otsu(values: &[u8]) -> u8 {
    let mut hist = [0u64; 256];
    for &v in values {
        hist[v as usize] += 1;
    }
    let total = values.len() as f64;
    let sum_all: f64 = hist.iter().enumerate().map(|(i, &c)| i as f64 * c as f64).sum();
    let (mut w_b, mut sum_b, mut best, mut best_t) = (0.0f64, 0.0f64, 0.0f64, 128u8);
    for (t, &c) in hist.iter().enumerate() {
        w_b += c as f64;
        if w_b == 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0.0 {
            break;
        }
        sum_b += t as f64 * c as f64;
        let m_b = sum_b / w_b;
        let m_f = (sum_all - sum_b) / w_f;
        let between = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if between > best {
            best = between;
            best_t = t as u8;
        }
    }
    best_t
}

/// Redimensionne (bilinéaire) une zone grise vers `out_w × out_h`.
fn resize_gray(src: &[u8], sw: usize, sh: usize, out_w: usize, out_h: usize) -> Vec<u8> {
    let mut out = vec![255u8; out_w * out_h];
    let sx = sw as f32 / out_w as f32;
    let sy = sh as f32 / out_h as f32;
    for oy in 0..out_h {
        let fy = ((oy as f32 + 0.5) * sy - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let dy = fy - y0 as f32;
        for ox in 0..out_w {
            let fx = ((ox as f32 + 0.5) * sx - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let dx = fx - x0 as f32;
            let p = |x: usize, y: usize| src[y * sw + x] as f32;
            let v = p(x0, y0) * (1.0 - dx) * (1.0 - dy)
                + p(x1, y0) * dx * (1.0 - dy)
                + p(x0, y1) * (1.0 - dx) * dy
                + p(x1, y1) * dx * dy;
            out[oy * out_w + ox] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// Variantes d'image d'une même ligne : brute, contraste étiré, noir et blanc (Otsu).
fn image_variants(crop: &[u8]) -> Vec<Vec<u8>> {
    let mut sorted = crop.to_vec();
    sorted.sort_unstable();
    let lo = sorted[sorted.len() * 2 / 100] as f32;
    let hi = sorted[(sorted.len() * 98 / 100).min(sorted.len() - 1)] as f32;
    let stretched: Vec<u8> = if hi > lo + 10.0 {
        crop.iter()
            .map(|&v| (((v as f32 - lo) / (hi - lo)) * 255.0).clamp(0.0, 255.0) as u8)
            .collect()
    } else {
        crop.to_vec()
    };
    let t = otsu(crop);
    let binary: Vec<u8> = crop.iter().map(|&v| if v <= t { 0 } else { 255 }).collect();
    vec![crop.to_vec(), stretched, binary]
}

pub struct LyricsOcr {
    session: Session,
    /// Index 0 = vide CTC, 1..=N = dictionnaire, N+1 = espace.
    charset: Vec<String>,
}

impl LyricsOcr {
    pub fn load(dir: &Path) -> Result<Self, String> {
        if !is_lyrics_ocr_ready(dir) {
            return Err("Module de lecture des paroles non installé.".to_string());
        }
        let dict = fs::read_to_string(dir.join(LYRICS_OCR_DICT_FILENAME))
            .map_err(|err| format!("Lecture du dictionnaire des paroles : {err}"))?;
        let mut charset = vec![String::new()];
        charset.extend(dict.lines().map(|l| l.trim_end_matches('\r').to_string()));
        charset.push(" ".to_string());

        let env = crate::homr_onnx::get_ort_env()?;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
        let session = Session::builder(&env)
            .map_err(|err| format!("Module des paroles : {err}"))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|err| format!("Module des paroles : {err}"))?
            .with_intra_threads(threads)
            .map_err(|err| format!("Module des paroles : {err}"))?
            .commit_from_file(dir.join(LYRICS_OCR_MODEL_FILENAME))
            .map_err(|err| format!("Chargement du module des paroles : {err}"))?;
        Ok(Self { session, charset })
    }

    /// Lit une zone (pixels raster) et renvoie les caractères situés sur la page.
    /// Les 3 variantes d'image sont lues en un seul lot ; la lecture la plus sûre est retenue.
    pub fn read_region(
        &mut self,
        gray: &[u8],
        w: u32,
        region: &LyricLineRegion,
    ) -> Result<(Vec<ReadChar>, f32), String> {
        let rw = (region.x1 - region.x0 + 1) as usize;
        let rh = (region.y1 - region.y0 + 1) as usize;
        if rw < 8 || rh < 4 {
            return Ok((Vec::new(), 0.0));
        }
        let mut crop = Vec::with_capacity(rw * rh);
        for y in region.y0..=region.y1 {
            let row = (y * w) as usize;
            crop.extend_from_slice(&gray[row + region.x0 as usize..=row + region.x1 as usize]);
        }

        // Tronçons de largeur maîtrisée (lignes très longues), avec léger recouvrement.
        let scale = INPUT_HEIGHT as f32 / rh as f32;
        let chunk_src_w = ((MAX_INPUT_WIDTH as f32 / scale) as usize).max(rh * 4);
        let overlap = (rh * 2).min(chunk_src_w / 4);
        let mut all_chars: Vec<ReadChar> = Vec::new();
        let mut conf_acc = 0.0f32;
        let mut conf_n = 0usize;
        let mut start = 0usize;
        while start < rw {
            let end = (start + chunk_src_w).min(rw);
            let cw = end - start;
            let mut chunk = Vec::with_capacity(cw * rh);
            for y in 0..rh {
                chunk.extend_from_slice(&crop[y * rw + start..y * rw + end]);
            }
            let out_w = ((cw as f32 * scale).round() as usize).clamp(16, MAX_INPUT_WIDTH);
            let variants = image_variants(&chunk);
            let n = variants.len();
            let mut data = Vec::with_capacity(n * 3 * INPUT_HEIGHT * out_w);
            for v in &variants {
                let resized = resize_gray(v, cw, rh, out_w, INPUT_HEIGHT);
                let norm: Vec<f32> = resized.iter().map(|&p| (p as f32 / 255.0 - 0.5) / 0.5).collect();
                for _ in 0..3 {
                    data.extend_from_slice(&norm);
                }
            }
            let input = Tensor::from_array(([n, 3, INPUT_HEIGHT, out_w], data))
                .map_err(|err| format!("Module des paroles : {err}"))?;
            let input_name = self.session.inputs()[0].name().to_string();
            let outputs = self
                .session
                .run(SessionInputs::from(vec![(
                    Cow::Owned(input_name),
                    SessionInputValue::from(input),
                )]))
                .map_err(|err| format!("Lecture des paroles : {err}"))?;
            let (shape, probs) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|err| format!("Lecture des paroles : {err}"))?;
            if shape.len() != 3 {
                return Err(format!("Sortie inattendue du module des paroles : {shape:?}"));
            }
            let steps = shape[1] as usize;
            let classes = shape[2] as usize;
            let x_origin = region.x0 as f32 + start as f32;
            let step_px = cw as f32 / steps.max(1) as f32;

            let mut best: Option<(Vec<ReadChar>, f32)> = None;
            for b in 0..n {
                let slice = &probs[b * steps * classes..(b + 1) * steps * classes];
                let decoded = ctc_decode(slice, steps, classes, &self.charset, |t| {
                    x_origin + (t as f32 + 0.5) * step_px
                });
                if best.as_ref().map(|(_, c)| decoded.1 > *c).unwrap_or(true) {
                    best = Some(decoded);
                }
            }
            if let Some((chars, conf)) = best {
                // Recouvrement : on ne garde que les caractères au-delà du tronçon précédent.
                let min_x = if start == 0 { f32::MIN } else { x_origin + overlap as f32 / 2.0 };
                let kept: Vec<ReadChar> = chars.into_iter().filter(|c| c.x >= min_x).collect();
                if !kept.is_empty() {
                    conf_acc += conf * kept.len() as f32;
                    conf_n += kept.len();
                }
                all_chars.extend(kept);
            }
            if end == rw {
                break;
            }
            start = end - overlap;
        }
        let mean = if conf_n > 0 { conf_acc / conf_n as f32 } else { 0.0 };
        Ok((all_chars, mean))
    }

    /// Mots positionnés lus sous chaque portée d'une page scannée.
    pub fn read_page_tokens(&mut self, page: &RasterizedPage) -> Vec<PageTextToken> {
        let mut tokens = Vec::new();
        for staff in &page.staves {
            let next_top = page
                .staves
                .iter()
                .map(|s| s.y_top)
                .filter(|&y| y > staff.y_bottom)
                .min();
            // Une seule ligne de paroles par portée : parmi les bandes candidates (têtes de notes
            // graves, nuances, paroles…), celle qui se lit le mieux comme du texte.
            let mut best: Option<(f32, Vec<ReadChar>, LyricLineRegion)> = None;
            for region in find_lyric_line_candidates(&page.gray, page.width, page.height, staff, next_top) {
                let Ok((chars, conf)) = self.read_region(&page.gray, page.width, &region) else {
                    continue;
                };
                let letters = chars.iter().filter(|c| c.text.chars().any(char::is_alphabetic)).count();
                // Ligne illisible (bruit, nuances, ornements) : écartée.
                if conf < 0.5 || letters < 2 {
                    continue;
                }
                let score = conf * letters as f32;
                if best.as_ref().map(|(b, _, _)| score > *b).unwrap_or(true) {
                    best = Some((score, chars, region));
                }
            }
            if let Some((_, chars, region)) = best {
                tokens.extend(chars_to_tokens(&chars, region.baseline, region.font_px));
            }
        }
        tokens
    }
}

#[cfg(test)]
mod scan_probe {
    use super::*;

    /// Diagnostic manuel : portées repérées sur une page à une résolution donnée.
    /// `STAFF_PROBE_PDF=… STAFF_PROBE_PAGE=3 STAFF_PROBE_DPI=180`
    #[test]
    #[ignore]
    fn probe_page_staves() {
        let pdf = std::fs::read(std::env::var("STAFF_PROBE_PDF").unwrap()).unwrap();
        let page_no: usize = std::env::var("STAFF_PROBE_PAGE").unwrap().parse().unwrap();
        let dpi: u32 = std::env::var("STAFF_PROBE_DPI").unwrap().parse().unwrap();
        let page = crate::omr::rasterize_single_page_number_from_pdf(&pdf, page_no, dpi, false).unwrap();
        for (i, s) in page.staves.iter().enumerate() {
            println!("portée {i} : y {:.3}..{:.3}", s.y_top as f32 / page.height as f32, s.y_bottom as f32 / page.height as f32);
        }
    }

    /// Diagnostic manuel : `LYRICS_PROBE_PDF=… LYRICS_PROBE_MODELS=<dossier lyrics> LYRICS_PROBE_PAGE=3`.
    #[test]
    #[ignore]
    fn probe_scanned_page_lyrics() {
        let pdf = std::fs::read(std::env::var("LYRICS_PROBE_PDF").unwrap()).unwrap();
        let page_no: usize = std::env::var("LYRICS_PROBE_PAGE").ok().and_then(|p| p.parse().ok()).unwrap_or(3);
        let mut reader = LyricsOcr::load(Path::new(&std::env::var("LYRICS_PROBE_MODELS").unwrap())).unwrap();
        let dpi: u32 = std::env::var("LYRICS_PROBE_DPI").ok().and_then(|p| p.parse().ok()).unwrap_or(300);
        let pages = crate::omr::rasterize_and_analyze_pdf_bytes_with_options(&pdf, dpi, 4, dpi != 300, &mut |_| {}).unwrap();
        let page = &pages[page_no - 1];
        println!("page {page_no} : {}×{}, {} portées, systèmes {:?}", page.width, page.height, page.staves.len(), page.systems);
        for (i, staff) in page.staves.iter().enumerate() {
            let next_top = page.staves.iter().map(|s| s.y_top).filter(|&y| y > staff.y_bottom).min();
            print!("portée {i} y {}..{} unit {:.1} x {}..{} : ", staff.y_top, staff.y_bottom, staff.unit_size(), staff.x_min, staff.x_max);
            println!();
            for r in find_lyric_line_candidates(&page.gray, page.width, page.height, staff, next_top) {
                let (chars, conf) = reader.read_region(&page.gray, page.width, &r).unwrap();
                let txt: String = chars.iter().map(|c| c.text.as_str()).collect();
                println!("    ligne y {}..{} x {}..{} conf {conf:.2} « {txt} »", r.y0, r.y1, r.x0, r.x1);
            }
            let kept: String = reader
                .read_page_tokens(&crate::omr::RasterizedPage { staves: vec![staff.clone()], text_tokens: Vec::new(), ..page.clone() })
                .iter()
                .map(|t| t.text.clone())
                .collect::<Vec<_>>()
                .join(" ");
            println!("    → gardé : « {kept} »");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn charset() -> Vec<String> {
        let mut c = vec![String::new()];
        c.extend(["a", "b", "-", "e", "G", "l", "o", "r", "i"].iter().map(|s| s.to_string()));
        c.push(" ".into());
        c
    }

    fn one_hot(seq: &[usize], classes: usize) -> Vec<f32> {
        let mut v = vec![0.0; seq.len() * classes];
        for (t, &k) in seq.iter().enumerate() {
            v[t * classes + k] = 0.9;
            if k != 0 {
                v[t * classes] = 0.1;
            }
        }
        v
    }

    #[test]
    fn ctc_decoding_collapses_repeats_and_keeps_positions() {
        let cs = charset();
        let classes = cs.len();
        // « Glo- ri- a » : G l l o - _ _ r i - (vide) a
        let seq = [5, 6, 6, 7, 3, 0, 10, 8, 9, 3, 0, 1];
        let (chars, conf) = ctc_decode(&one_hot(&seq, classes), seq.len(), classes, &cs, |t| t as f32 * 10.0);
        let text: String = chars.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(text, "Glo- ri-a");
        assert_eq!(chars[0].x, 0.0);
        assert_eq!(chars[1].x, 10.0, "« l » répété n'est émis qu'une fois, au 1er pas");
        assert!((conf - 0.9).abs() < 1e-6);
    }

    #[test]
    fn read_chars_become_positioned_words() {
        let mk = |t: &str, x: f32, conf: f32| ReadChar { text: t.into(), x, conf };
        let chars = vec![
            mk("G", 100.0, 0.95),
            mk("l", 110.0, 0.95),
            mk("o", 120.0, 0.95),
            mk("-", 130.0, 0.9),
            mk(" ", 140.0, 0.9),
            mk("r", 180.0, 0.9),
            mk("i", 190.0, 0.9),
            // grand écart sans espace lu : nouveau mot
            mk("a", 260.0, 0.9),
            // hampe prise pour un « l » peu sûr : écartée
            mk(" ", 300.0, 0.9),
            mk("l", 330.0, 0.5),
        ];
        let tokens = chars_to_tokens(&chars, 500.0, 40.0);
        let texts: Vec<&str> = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, vec!["Glo-", "ri", "a"]);
        assert!((tokens[0].x - 95.0).abs() < 1e-3);
        assert!((tokens[0].width - 40.0).abs() < 1e-3);
        assert_eq!(tokens[2].baseline, 500.0);
    }

    #[test]
    fn finds_the_lyric_line_under_a_staff_and_ignores_long_lines() {
        let (w, h) = (600u32, 400u32);
        let mut gray = vec![255u8; (w * h) as usize];
        let mut ink = |x0: u32, x1: u32, y0: u32, y1: u32| {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    gray[(y * w + x) as usize] = 0;
                }
            }
        };
        let staff = DetectedStaff {
            x_min: 40,
            x_max: 560,
            y_top: 100,
            y_bottom: 140,
            line_ys: vec![100, 110, 120, 130, 140],
        };
        // Long trait horizontal (soufflet / prolongation) juste sous la portée : ignoré.
        ink(60, 540, 152, 153);
        // « Lettres » : blocs de hauteur d'x 10 px répartis sur la largeur, ligne de base y = 179.
        for k in 0..24 {
            let x = 70 + k * 20;
            ink(x, x + 6, 170, 179);
        }
        let region = find_lyric_line(&gray, w, h, &staff, Some(260)).expect("ligne de paroles");
        assert!((region.baseline - 179.5).abs() < 1.0, "{region:?}");
        assert!(region.y0 < 170 && region.y1 > 179, "{region:?}");
        assert!(region.x0 <= 70 && region.x1 >= 536, "{region:?}");
        assert!((region.font_px - 20.0).abs() < 1.0, "{region:?}");

        // Rien sous la portée : aucune ligne.
        let blank = vec![255u8; (w * h) as usize];
        assert!(find_lyric_line(&blank, w, h, &staff, Some(260)).is_none());
    }
}
