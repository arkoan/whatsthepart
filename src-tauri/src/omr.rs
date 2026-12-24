use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::content::ops::TypedInstruction;
use hayro::hayro_syntax::content::TypedIter;
use hayro::hayro_syntax::object::{Array, Dict, Name, Number, Object, Stream};
use hayro::hayro_syntax::page::Resources;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use image::imageops::FilterType;
use image::{ImageFormat, Rgb, RgbImage};

use crate::audio::AudioEngine;
use crate::books::{
    load_project, read_project_omr_map, read_project_source_pdf, save_project_full,
};
use crate::homr_musicxml::{
    build_musicxml_from_homr_parts, convert_decoded_symbols_to_editable_measure,
    extract_editable_measure_from_musicxml,
};
use crate::homr_onnx::{
    prepare_staff_tensor, DecodedSymbol, HomrOnnxSession, HOMR_DECODER_FILENAME,
    HOMR_ENCODER_FILENAME,
};
use crate::models::{
    EditableMeasureEvent, MixMode, OmrBackendKind, OmrHardwareInfo, OmrHardwareMode,
    OmrImportResult, OmrMeasureLocation, OmrMeasureMap, OmrModelFileStatus, OmrModelPresetInfo,
    OmrModelProfile, OmrPageAnalysis, OmrProgressEvent, OmrReanalyzeCandidate,
    OmrReanalyzeMeasureResult, OmrReanalyzeOptions, OmrSettings, OmrStatus, PartConfig,
    ProjectMeta, ScoreSummary, SourcePdfPagePreview, CURRENT_SCHEMA_VERSION,
};

pub const TARGET_OMR_DPI: u32 = 300;
const PDF_POINTS_PER_INCH: f32 = 72.0;
const MAX_RASTER_DIM: f32 = 4200.0;
const TARGET_PREVIEW_DPI: f32 = 150.0;
const OVERLAY_PREVIEW_MAX_WIDTH: u32 = 1400;
const PREVIEW_MAX_WIDTH: u32 = 460;

/// Modèles ONNX `homr` (Transformer Encodeur + Décodeur) attendus dans `<app_data_dir>/models/homr/`.
pub const REQUIRED_HOMR_MODELS: [&str; 2] = [HOMR_ENCODER_FILENAME, HOMR_DECODER_FILENAME];

#[derive(Debug, Clone)]
pub struct DetectedStaff {
    pub x_min: u32,
    pub x_max: u32,
    pub y_top: u32,
    pub y_bottom: u32,
    pub line_ys: Vec<u32>,
}

impl DetectedStaff {
    pub fn unit_size(&self) -> f32 {
        ((self.y_bottom.saturating_sub(self.y_top)) as f32 / 4.0).max(4.0)
    }
}

#[derive(Debug, Clone)]
pub struct RasterizedPage {
    pub page_number: usize,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub gray: Vec<u8>,
    pub staves: Vec<DetectedStaff>,
    pub staff_labels: Vec<Option<String>>,
    pub staff_time_sigs: Vec<Option<(u8, u8)>>,
    /// Texte vectoriel du PDF (hors polices musicales), positionné en pixels raster.
    pub text_tokens: Vec<crate::lyrics::PageTextToken>,
    pub systems: Vec<Vec<usize>>,
    pub systems_detected: usize,
    pub preview_data_url: String,
}

#[derive(Debug, Clone)]
pub struct OmrRecognitionOutput {
    pub musicxml: String,
    pub used_onnx_recognition: bool,
    pub recognized_notes: usize,
    pub warnings: Vec<String>,
    pub omr_map: OmrMeasureMap,
}

/// Interface modulaire permettant de basculer sans friction entre :
/// - `LocalOnnxOmrBackend` (100 % portable hors ligne, macOS / Windows / Android)
/// - `RemoteServerOmrBackend` (délégation serveur optionnelle pour accélérer les mobiles)
pub trait OmrBackend: Send + Sync {
    fn kind(&self) -> OmrBackendKind;
    fn recognize(
        &self,
        title: &str,
        pages: &[RasterizedPage],
        parts: &[PartConfig],
        on_progress: &mut dyn FnMut(OmrProgressEvent),
    ) -> Result<OmrRecognitionOutput, String>;
}

pub struct LocalOnnxOmrBackend {
    pub models_dir: PathBuf,
    pub worker_count: usize,
    pub intra_threads: usize,
    pub default_bpm: u32,
}

impl LocalOnnxOmrBackend {
    pub fn new(models_dir: PathBuf) -> Self {
        Self {
            models_dir,
            worker_count: 1,
            intra_threads: 2,
            default_bpm: 90,
        }
    }

    pub fn with_threading(models_dir: PathBuf, worker_count: usize, intra_threads: usize) -> Self {
        Self {
            models_dir,
            worker_count: worker_count.max(1),
            intra_threads: intra_threads.max(1),
            default_bpm: 90,
        }
    }

    pub fn with_bpm(mut self, bpm: u32) -> Self {
        self.default_bpm = bpm.clamp(30, 220);
        self
    }

    pub fn are_models_present(&self) -> bool {
        has_valid_homr_weights(&self.models_dir)
    }
}

impl OmrBackend for LocalOnnxOmrBackend {
    fn kind(&self) -> OmrBackendKind {
        OmrBackendKind::LocalOnnx
    }

    fn recognize(
        &self,
        title: &str,
        pages: &[RasterizedPage],
        parts: &[PartConfig],
        on_progress: &mut dyn FnMut(OmrProgressEvent),
    ) -> Result<OmrRecognitionOutput, String> {
        let total_staves: usize = pages.iter().map(|p| p.staves.len()).sum();

        if !self.are_models_present() {
            let total_systems: usize = pages.iter().map(|p| p.systems_detected.max(1)).sum();
            let estimated_measures = (total_systems * 4).clamp(4, 32);
            let musicxml = build_open_score_musicxml_scaffold(title, parts, estimated_measures);
            return Ok(OmrRecognitionOutput {
                musicxml,
                used_onnx_recognition: false,
                recognized_notes: 0,
                warnings: vec![
                    "Les modèles IA ONNX (encoder.onnx et decoder.onnx, ~100 Mo) ne sont pas encore installés : seul un squelette de mesures vides a été généré. Cliquez sur « Télécharger les modèles OMR » ci-dessus puis relancez l'import pour lire les notes."
                        .to_string(),
                ],
                omr_map: OmrMeasureMap::default(),
            });
        }

        if total_staves == 0 {
            let musicxml = build_open_score_musicxml_scaffold(title, parts, 4);
            return Ok(OmrRecognitionOutput {
                musicxml,
                used_onnx_recognition: true,
                recognized_notes: 0,
                warnings: vec![
                    "Aucune portée 5 lignes n'a été détectée sur les pages du PDF (vérifiez la qualité du scan ou l'inclinaison)."
                        .to_string(),
                ],
                omr_map: OmrMeasureMap::default(),
            });
        }

        let page_count = pages.len();

        // Prépare la structure déterministe des systèmes et la liste plate de tâches par portée.
        let mut page_systems_list: Vec<Vec<Vec<usize>>> = Vec::with_capacity(page_count);
        let mut jobs: Vec<(usize, usize)> = Vec::with_capacity(total_staves);
        for (page_idx, page) in pages.iter().enumerate() {
            let page_systems: Vec<Vec<usize>> = if page.systems.is_empty() {
                (0..page.staves.len()).map(|i| vec![i]).collect()
            } else {
                page.systems.clone()
            };
            for system in &page_systems {
                for &staff_idx in system {
                    jobs.push((page_idx, staff_idx));
                }
            }
            page_systems_list.push(page_systems);
        }

        let total_jobs = jobs.len();
        let effective_workers = self.worker_count.max(1).min(total_jobs.max(1));
        let intra_threads = self.intra_threads.max(1);

        on_progress(OmrProgressEvent {
            stage: "recognizing".to_string(),
            page: 1,
            total_pages: page_count,
            percent: 42,
            message: format!(
                "Chargement de {} worker(s) ONNX ({} thread(s)/worker)…",
                effective_workers, intra_threads
            ),
        });

        type StaffInferenceResult = (Vec<DecodedSymbol>, StaffCanvasTransform, Vec<u32>);
        let job_results: Vec<StaffInferenceResult> = if effective_workers <= 1 {
            let mut session =
                HomrOnnxSession::load_with_threads(&self.models_dir, intra_threads)?;
            let mut out = Vec::with_capacity(total_jobs);
            for (job_idx, &(page_idx, staff_idx)) in jobs.iter().enumerate() {
                let page = &pages[page_idx];
                let processed = job_idx + 1;
                let pct = 45 + ((processed * 48) / total_jobs.max(1)) as u8;
                on_progress(OmrProgressEvent {
                    stage: "recognizing".to_string(),
                    page: page.page_number,
                    total_pages: page_count,
                    percent: pct.min(93),
                    message: format!(
                        "Page {}/{} — Lecture ONNX portée {}/{}…",
                        page.page_number, page_count, processed, total_jobs
                    ),
                });

                let (tensor, canvas_xform) = prepare_clean_staff_tensor(
                    &page.gray,
                    page.width,
                    page.height,
                    &page.staves,
                    staff_idx,
                );
                let decoded = session.predict_staff(tensor)?;
                let pix_bars = detect_internal_barlines_on_staff(
                    &page.gray,
                    page.width,
                    page.height,
                    &page.staves[staff_idx],
                );
                out.push((decoded, canvas_xform, pix_bars));
            }
            out
        } else {
            let next_job = AtomicUsize::new(0);
            let completed_jobs = AtomicUsize::new(0);
            let results_slot: Mutex<Vec<Option<StaffInferenceResult>>> =
                Mutex::new((0..total_jobs).map(|_| None).collect());
            let first_err: Mutex<Option<String>> = Mutex::new(None);
            let (progress_tx, progress_rx) = std::sync::mpsc::channel::<OmrProgressEvent>();
            let models_dir = &self.models_dir;

            std::thread::scope(|scope| {
                for _ in 0..effective_workers {
                    let tx = progress_tx.clone();
                    let next_job = &next_job;
                    let completed_jobs = &completed_jobs;
                    let results_slot = &results_slot;
                    let first_err = &first_err;
                    let jobs = &jobs;
                    scope.spawn(move || {
                        let mut session =
                            match HomrOnnxSession::load_with_threads(models_dir, intra_threads) {
                                Ok(s) => s,
                                Err(err) => {
                                    if let Ok(mut guard) = first_err.lock() {
                                        if guard.is_none() {
                                            *guard = Some(err);
                                        }
                                    }
                                    return;
                                }
                            };

                        loop {
                            if let Ok(guard) = first_err.lock() {
                                if guard.is_some() {
                                    break;
                                }
                            }
                            let job_idx = next_job.fetch_add(1, Ordering::Relaxed);
                            if job_idx >= total_jobs {
                                break;
                            }

                            let (page_idx, staff_idx) = jobs[job_idx];
                            let page = &pages[page_idx];

                            let (tensor, canvas_xform) = prepare_clean_staff_tensor(
                                &page.gray,
                                page.width,
                                page.height,
                                &page.staves,
                                staff_idx,
                            );

                            let decoded = match session.predict_staff(tensor) {
                                Ok(d) => d,
                                Err(err) => {
                                    if let Ok(mut guard) = first_err.lock() {
                                        if guard.is_none() {
                                            *guard = Some(err);
                                        }
                                    }
                                    break;
                                }
                            };

                            let pix_bars = detect_internal_barlines_on_staff(
                                &page.gray,
                                page.width,
                                page.height,
                                &page.staves[staff_idx],
                            );

                            if let Ok(mut slots) = results_slot.lock() {
                                slots[job_idx] = Some((decoded, canvas_xform, pix_bars));
                            }

                            let done = completed_jobs.fetch_add(1, Ordering::Relaxed) + 1;
                            let pct = 45 + ((done * 48) / total_jobs.max(1)) as u8;
                            let _ = tx.send(OmrProgressEvent {
                                stage: "recognizing".to_string(),
                                page: page.page_number,
                                total_pages: page_count,
                                percent: pct.min(93),
                                message: format!(
                                    "Lecture ONNX parallèle ({} workers) — portée {}/{}…",
                                    effective_workers, done, total_jobs
                                ),
                            });
                        }
                    });
                }
                drop(progress_tx);
                while let Ok(evt) = progress_rx.recv() {
                    on_progress(evt);
                }
            });

            if let Some(err) = first_err.into_inner().unwrap_or(None) {
                return Err(err);
            }

            let raw_slots = results_slot
                .into_inner()
                .map_err(|_| "Erreur interne de synchronisation OMR".to_string())?;
            let mut out = Vec::with_capacity(total_jobs);
            for slot in raw_slots {
                match slot {
                    Some(v) => out.push(v),
                    None => {
                        return Err("Une portée n'a pas été traitée par le pool ONNX.".to_string())
                    }
                }
            }
            out
        };

        // Post-traitement strictement déterministe dans l'ordre original des pages et systèmes.
        let voice_count = parts.len().max(1);
        let mut part_symbols: Vec<Vec<DecodedSymbol>> = vec![Vec::new(); voice_count];

        // Regroupe les résultats ONNX par (page_idx, system_idx) afin d'appliquer un consensus
        // global et par système sur les clefs et les armures AVANT l'alignement pixel des hauteurs.
        struct SystemInference {
            page_idx: usize,
            staff_indices: Vec<usize>,
            decoded: Vec<Vec<DecodedSymbol>>,
            xforms: Vec<StaffCanvasTransform>,
            pix_bars: Vec<Vec<u32>>,
        }

        let mut all_systems: Vec<SystemInference> = Vec::new();
        let mut job_iter = job_results.into_iter();
        for (page_idx, page_systems) in page_systems_list.iter().enumerate() {
            for system in page_systems {
                let mut sys_decoded: Vec<Vec<DecodedSymbol>> = Vec::with_capacity(system.len());
                let mut sys_xforms: Vec<StaffCanvasTransform> = Vec::with_capacity(system.len());
                let mut sys_pix_bars: Vec<Vec<u32>> = Vec::with_capacity(system.len());

                for _ in system {
                    if let Some((decoded, canvas_xform, pix_bars)) = job_iter.next() {
                        sys_decoded.push(decoded);
                        sys_xforms.push(canvas_xform);
                        sys_pix_bars.push(pix_bars);
                    }
                }
                all_systems.push(SystemInference {
                    page_idx,
                    staff_indices: system.clone(),
                    decoded: sys_decoded,
                    xforms: sys_xforms,
                    pix_bars: sys_pix_bars,
                });
            }
        }

        // Consensus inter-voix (affectation des portées aux pupitres via étiquettes PDF de marge,
        // clefs et continuité chantée, armure par système autorisant les modulations, et clef par
        // pupitre) AVANT l'alignement pixel.
        let canonical_voice_labels = collect_canonical_voice_labels(pages, voice_count);
        let system_staff_labels: Vec<Vec<Option<String>>> = all_systems
            .iter()
            .map(|sys| {
                let page = &pages[sys.page_idx];
                sys.staff_indices
                    .iter()
                    .map(|&si| page.staff_labels.get(si).cloned().flatten())
                    .collect()
            })
            .collect();
        let system_pdf_time_sigs: Vec<Vec<Option<(u8, u8)>>> = all_systems
            .iter()
            .map(|sys| {
                let page = &pages[sys.page_idx];
                sys.staff_indices
                    .iter()
                    .map(|&si| page.staff_time_sigs.get(si).copied().flatten())
                    .collect()
            })
            .collect();
        let reconciliation = {
            let mut decoded_refs: Vec<&mut Vec<Vec<DecodedSymbol>>> =
                all_systems.iter_mut().map(|s| &mut s.decoded).collect();
            reconcile_score_clefs_and_keys_with_labels(
                &mut decoded_refs,
                &system_staff_labels,
                &canonical_voice_labels,
                &system_pdf_time_sigs,
                voice_count,
            )
        };

        // Suivi chronologique de la durée de mesure attendue (par système, sans jamais
        // écraser rétroactivement un système 4/4 par un changement 3/4 plus loin dans la pièce).
        let mut current_expected_ticks: u32 = 192;
        let mut current_time_sig: (u8, u8) = (4, 4);
        let mut map_measure_cursor = vec![0usize; voice_count];
        let mut map_locations: Vec<OmrMeasureLocation> = Vec::new();
        let mut page_sys_counters: std::collections::HashMap<usize, usize> =
            std::collections::HashMap::new();

        for (sys_global_idx, mut sys) in all_systems.into_iter().enumerate() {
            let page = &pages[sys.page_idx];
            let sys_idx_on_page = {
                let entry = page_sys_counters.entry(sys.page_idx).or_insert(0);
                let cur = *entry;
                *entry += 1;
                cur
            };
            let pw = (page.width as f32).max(1.0);
            let ph = (page.height as f32).max(1.0);

            // Détermine la durée de mesure attendue pour ce système (majorité des voix ayant un
            // changement explicite de chiffrage ; en cas de changement en milieu de système,
            // garde le maximum entre l'ancienne et la nouvelle pour ne pas découper les mesures
            // plus longues du début du système).
            let mut tick_votes: std::collections::HashMap<u32, usize> =
                std::collections::HashMap::new();
            let mut denom_votes: std::collections::HashMap<u8, usize> =
                std::collections::HashMap::new();
            let mut explicit_ts_votes: std::collections::HashMap<(u8, u8), usize> =
                std::collections::HashMap::new();
            for st_dec in &sys.decoded {
                let has_notes = st_dec.iter().any(|s| s.rhythm.starts_with("note_"));
                let vote_w = if has_notes { 3 } else { 1 };
                if let Some(t) = infer_staff_expected_measure_ticks(st_dec) {
                    *tick_votes.entry(t).or_insert(0) += vote_w;
                }
                if let Some(ts) = extract_leading_header(st_dec).time_tok {
                    if let Some((exp_b, d)) = parse_time_signature_token_omr(&ts) {
                        *denom_votes.entry(d).or_insert(0) += 1;
                        if let Some(b) = exp_b {
                            *explicit_ts_votes.entry((b, d)).or_insert(0) += 1;
                        }
                    }
                }
            }
            let explicit_sys_ts = explicit_ts_votes
                .into_iter()
                .max_by_key(|&(_, w)| w)
                .map(|(ts, _)| ts);
            let next_expected_ticks = if let Some((b, d)) = explicit_sys_ts {
                current_time_sig = (b, d);
                (b as u32) * (192u32 / (d.max(1) as u32)).max(1)
            } else {
                let next_t = tick_votes
                    .into_iter()
                    .max_by(|(ta, wa), (tb, wb)| wa.cmp(wb).then_with(|| ta.cmp(tb)))
                    .map(|(t, _)| t)
                    .unwrap_or(current_expected_ticks);
                let voted_denom = denom_votes
                    .into_iter()
                    .max_by_key(|&(_, w)| w)
                    .map(|(d, _)| d)
                    .unwrap_or(current_time_sig.1);
                let beat_ticks = (192u32 / (voted_denom.max(1) as u32)).max(1);
                if next_t % beat_ticks == 0 {
                    let beats = (next_t / beat_ticks) as u8;
                    if (1..=16).contains(&beats) {
                        current_time_sig = (beats, voted_denom);
                    }
                }
                next_t
            };
            let sys_has_mid_time_change = sys.decoded.iter().any(|st_dec| {
                let mut saw_note = false;
                for s in st_dec {
                    if s.rhythm.starts_with("note_") || s.rhythm.starts_with("rest_") {
                        saw_note = true;
                    } else if saw_note && s.rhythm.starts_with("timeSignature/") {
                        return true;
                    }
                }
                false
            });
            let expected_measure_ticks = if sys_has_mid_time_change {
                current_expected_ticks.max(next_expected_ticks)
            } else {
                next_expected_ticks
            };
            current_expected_ticks = next_expected_ticks;

            // Verrouille le nombre de mesures consensuel du système entre toutes les voix
            // pour empêcher qu'une barre oubliée sur une portée (ex. Basse mes. 21-22) ne décale
            // tout le reste du morceau.
            let (consensus_m, consensus_bars) = compute_system_consensus_barlines_with_ticks(
                &sys.decoded,
                &sys.pix_bars,
                Some(expected_measure_ticks),
            );

            let slot_to_voice = reconciliation
                .system_voice_assignments
                .get(sys_global_idx)
                .cloned()
                .unwrap_or_else(|| {
                    (0..sys.staff_indices.len())
                        .map(|s| s.min(voice_count - 1))
                        .collect()
                });
            let mut present_voices = vec![false; voice_count];

            for (slot_in_system, &staff_idx) in sys.staff_indices.iter().enumerate() {
                let staff = &page.staves[staff_idx];
                let decoded = &mut sys.decoded[slot_in_system];
                let xform = &sys.xforms[slot_in_system];

                reconcile_staff_measure_count(
                    decoded,
                    xform,
                    staff,
                    &consensus_bars,
                    consensus_m,
                    expected_measure_ticks,
                );

                verify_and_correct_note_pitches_from_pixels(
                    &page.gray,
                    page.width,
                    page.height,
                    staff,
                    xform,
                    decoded,
                    expected_measure_ticks,
                    if consensus_bars.len() + 1 == consensus_m {
                        Some(consensus_bars.as_slice())
                    } else {
                        None
                    },
                );

                let voice_idx = slot_to_voice
                    .get(slot_in_system)
                    .copied()
                    .unwrap_or_else(|| slot_in_system.min(voice_count - 1))
                    .min(voice_count - 1);
                present_voices[voice_idx] = true;
                let part_id = parts
                    .get(voice_idx)
                    .map(|p| p.part_id.clone())
                    .unwrap_or_else(|| format!("P{}", voice_idx + 1));

                // Enregistre dans `omr_map` les bornes EXACTES (`consensus_m`, `consensus_bars`)
                // utilisées pour produire `score.musicxml` (garantit une correspondance 1:1).
                let mut bounds: Vec<u32> = Vec::with_capacity(consensus_m + 1);
                bounds.push(staff.x_min);
                if consensus_bars.len() + 1 == consensus_m {
                    bounds.extend_from_slice(&consensus_bars);
                } else {
                    let span = staff.x_max.saturating_sub(staff.x_min);
                    for k in 1..consensus_m {
                        bounds.push(staff.x_min + (span * (k as u32)) / (consensus_m as u32));
                    }
                }
                bounds.push(staff.x_max);

                let hdr_info = extract_leading_header(decoded);
                let map_clef = hdr_info
                    .clef_tok
                    .unwrap_or_else(|| "clef_G2".to_string());
                let map_key = hdr_info.key_fifths.unwrap_or(0);
                for m_in_staff in 0..consensus_m {
                    map_measure_cursor[voice_idx] += 1;
                    map_locations.push(OmrMeasureLocation {
                        part_id: part_id.clone(),
                        measure_number: map_measure_cursor[voice_idx],
                        page_number: page.page_number,
                        system_index: sys_idx_on_page,
                        staff_index: staff_idx,
                        measure_in_staff: m_in_staff,
                        total_measures_in_staff: consensus_m,
                        x0_norm: (bounds[m_in_staff] as f32 / pw).clamp(0.0, 1.0),
                        x1_norm: (bounds[m_in_staff + 1] as f32 / pw).clamp(0.0, 1.0),
                        y_top_norm: (staff.y_top as f32 / ph).clamp(0.0, 1.0),
                        y_bottom_norm: (staff.y_bottom as f32 / ph).clamp(0.0, 1.0),
                        clef: map_clef.clone(),
                        key_fifths: map_key,
                        time_beats: current_time_sig.0,
                        time_beat_type: current_time_sig.1,
                    });
                }

                if !part_symbols[voice_idx].is_empty() && !decoded.is_empty() {
                    let ends_with_barline = part_symbols[voice_idx]
                        .last()
                        .map(|s| s.rhythm.contains("barline") || s.rhythm.contains("repeat"))
                        .unwrap_or(false);
                    if !ends_with_barline {
                        part_symbols[voice_idx].push(make_barline_symbol());
                    }
                    part_symbols[voice_idx].push(make_header_symbol("systemBreak".to_string()));
                }
                part_symbols[voice_idx].append(decoded);
            }

            // Pour toute voix absente de ce système (entrées progressives / tacet : ex. S seul
            // sur mes. 1-12, S+T sur mes. 13-25, S+A+T sur mes. 26-39), insère exactement
            // `consensus_m` mesures de silence entier et avance le curseur `omr_map` afin que
            // toutes les voix restent parfaitement synchronisées dans le temps.
            let sys_key = reconciliation
                .system_keys
                .get(sys_global_idx)
                .copied()
                .flatten();
            for (v_idx, &is_present) in present_voices.iter().enumerate() {
                if is_present {
                    continue;
                }
                if !part_symbols[v_idx].is_empty() {
                    let ends_with_barline = part_symbols[v_idx]
                        .last()
                        .map(|s| s.rhythm.contains("barline") || s.rhythm.contains("repeat"))
                        .unwrap_or(false);
                    if !ends_with_barline {
                        part_symbols[v_idx].push(make_barline_symbol());
                    }
                    part_symbols[v_idx].push(make_header_symbol("systemBreak".to_string()));
                } else {
                    if let Some(ref clef) = reconciliation.voice_consensus_clef[v_idx] {
                        part_symbols[v_idx].push(make_header_symbol(clef.clone()));
                    }
                    if let Some(k) = sys_key {
                        part_symbols[v_idx]
                            .push(make_header_symbol(format!("keySignature_{k}")));
                    }
                }
                for _ in 0..consensus_m {
                    part_symbols[v_idx].push(make_whole_rest_symbol());
                    part_symbols[v_idx].push(make_barline_symbol());
                }
                map_measure_cursor[v_idx] += consensus_m;
            }
        }

        let (musicxml, recognized_notes) =
            build_musicxml_from_homr_parts(title, parts, &part_symbols, self.default_bpm);

        let mut warnings = Vec::new();
        if recognized_notes == 0 {
            warnings.push(
                "Le modèle ONNX s'est exécuté mais aucune note n'a été reconnue sur les portées détectées."
                    .to_string(),
            );
        }

        Ok(OmrRecognitionOutput {
            musicxml,
            used_onnx_recognition: true,
            recognized_notes,
            warnings,
            omr_map: OmrMeasureMap {
                locations: map_locations,
            },
        })
    }
}

/// Backend prêt pour une future sous-traitance serveur (pour décharger les téléphones/tablettes).
pub struct RemoteServerOmrBackend {
    pub endpoint_url: String,
}

impl OmrBackend for RemoteServerOmrBackend {
    fn kind(&self) -> OmrBackendKind {
        OmrBackendKind::RemoteServer
    }

    fn recognize(
        &self,
        _title: &str,
        _pages: &[RasterizedPage],
        _parts: &[PartConfig],
        _on_progress: &mut dyn FnMut(OmrProgressEvent),
    ) -> Result<OmrRecognitionOutput, String> {
        Err(format!(
            "Délégation OMR distante vers '{}' non encore activée.",
            self.endpoint_url
        ))
    }
}

pub fn models_dir_for(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("homr")
}

fn custom_models_dir_for(data_dir: &Path, profile: OmrModelProfile) -> Option<PathBuf> {
    match profile {
        OmrModelProfile::Compact => Some(data_dir.join("models").join("homr-compact")),
        OmrModelProfile::Balanced => None,
        OmrModelProfile::HighPrecision => Some(data_dir.join("models").join("homr-large")),
    }
}

fn has_valid_homr_weights(dir: &Path) -> bool {
    REQUIRED_HOMR_MODELS.iter().all(|name| {
        fs::metadata(dir.join(name))
            .map(|m| m.is_file() && m.len() > 1_000_000)
            .unwrap_or(false)
    })
}

pub fn resolve_models_dir_for_profile(
    data_dir: &Path,
    profile: OmrModelProfile,
) -> (PathBuf, bool) {
    if let Some(custom_dir) = custom_models_dir_for(data_dir, profile) {
        if has_valid_homr_weights(&custom_dir) {
            return (custom_dir, true);
        }
    }
    (models_dir_for(data_dir), false)
}

pub fn profile_target_dpi(profile: OmrModelProfile) -> u32 {
    match profile {
        OmrModelProfile::Compact => 220,
        OmrModelProfile::Balanced => TARGET_OMR_DPI,
        OmrModelProfile::HighPrecision => 350,
    }
}

fn omr_settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("omr_settings.json")
}

pub fn load_omr_settings(data_dir: &Path) -> OmrSettings {
    let path = omr_settings_path(data_dir);
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<OmrSettings>(&raw).ok())
        .unwrap_or_default()
}

pub fn save_omr_settings(data_dir: &Path, settings: &OmrSettings) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|err| format!("Impossible de créer le dossier de configuration : {err}"))?;
    let json = serde_json::to_string_pretty(settings)
        .map_err(|err| format!("Sérialisation des réglages OMR impossible : {err}"))?;
    fs::write(omr_settings_path(data_dir), json)
        .map_err(|err| format!("Enregistrement de omr_settings.json impossible : {err}"))
}

fn detect_cpu_cores() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .max(1)
}

fn detect_total_ram_gb(cpu_cores: usize) -> u32 {
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
        {
            if output.status.success() {
                if let Ok(text) = std::str::from_utf8(&output.stdout) {
                    if let Ok(bytes) = text.trim().parse::<u64>() {
                        let gb = ((bytes as f64) / (1024.0 * 1024.0 * 1024.0)).round() as u32;
                        if gb > 0 {
                            return gb;
                        }
                    }
                }
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        if let Ok(content) = fs::read_to_string("/proc/meminfo") {
            for line in content.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    if let Some(kb_str) = rest.split_whitespace().next() {
                        if let Ok(kb) = kb_str.parse::<u64>() {
                            let gb = ((kb as f64) / (1024.0 * 1024.0)).round() as u32;
                            if gb > 0 {
                                return gb;
                            }
                        }
                    }
                }
            }
        }
    }

    if cpu_cores >= 12 {
        16
    } else if cpu_cores >= 6 {
        8
    } else {
        4
    }
}

fn recommended_profile_for_hardware(cpu_cores: usize, total_ram_gb: u32) -> OmrModelProfile {
    if total_ram_gb <= 4 || cpu_cores <= 2 {
        OmrModelProfile::Compact
    } else if total_ram_gb >= 16 && cpu_cores >= 8 {
        OmrModelProfile::HighPrecision
    } else {
        OmrModelProfile::Balanced
    }
}

/// Calcule le nombre optimal de workers ONNX parallèles et de threads intra-op par session
/// selon le CPU, la RAM disponible, le profil de modèle et le mode matériel choisi.
///
/// Remarque d'ingénierie : le décodeur Transformer autorégressif (`batch=1`, KV-cache) est
/// limité par la bande passante mémoire / cache L2 ; au-delà de 4–5 sessions parallèles ou
/// avec plusieurs threads intra-op en *spin-wait* concurrent, le débit chute. On privilégie
/// donc `1 thread intra-op` par worker dès qu'on parallélise plusieurs sessions.
pub fn plan_omr_threading(
    cpu_cores: usize,
    total_ram_gb: u32,
    profile: OmrModelProfile,
    mode: OmrHardwareMode,
) -> (usize, usize) {
    let cores = cpu_cores.max(1);
    // Chaque session ONNX consomme ~450 Mo de RAM ; on conserve au moins 2 Go libres pour l'OS/UI.
    let ram_cap = ((total_ram_gb.saturating_sub(2) as usize) * 2 / 3).max(1);

    let eco_workers = match profile {
        OmrModelProfile::Compact => 1,
        OmrModelProfile::Balanced | OmrModelProfile::HighPrecision => {
            if cores >= 6 && ram_cap >= 2 {
                2
            } else {
                1
            }
        }
    }
    .min(ram_cap)
    .max(1);

    let auto_workers = match profile {
        OmrModelProfile::Compact => (cores / 4).clamp(1, 2),
        OmrModelProfile::Balanced => (cores / 3).clamp(1, 4),
        OmrModelProfile::HighPrecision => (cores / 2).clamp(1, 4),
    }
    .min(ram_cap)
    .max(eco_workers);

    let perf_workers = (cores / 2)
        .clamp(1, 5)
        .min(ram_cap)
        .max(auto_workers);

    let workers = match mode {
        OmrHardwareMode::Eco => eco_workers,
        OmrHardwareMode::Auto => auto_workers,
        OmrHardwareMode::Performance => perf_workers,
    };

    // Un pool multi-workers tourne sans spin-wait concurrent avec `intra_threads = 1`.
    // En mono-worker (petites machines / mode Éco), on exploite 1 à 4 threads intra-op.
    let intra_threads = if workers > 1 {
        1
    } else {
        match mode {
            OmrHardwareMode::Eco => (cores / 2).clamp(1, 2),
            OmrHardwareMode::Auto => (cores.saturating_sub(1).max(1)).clamp(1, 4),
            OmrHardwareMode::Performance => cores.clamp(1, 4),
        }
    };

    (workers, intra_threads)
}

pub fn detect_hardware_info(settings: &OmrSettings) -> OmrHardwareInfo {
    let cpu_cores = detect_cpu_cores();
    let total_ram_gb = detect_total_ram_gb(cpu_cores);
    let recommended_profile = recommended_profile_for_hardware(cpu_cores, total_ram_gb);
    let (planned_workers, planned_intra_threads) = plan_omr_threading(
        cpu_cores,
        total_ram_gb,
        settings.model_profile,
        settings.hardware_mode,
    );

    let execution_provider = if cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
        "ONNX Runtime CPU (Apple Silicon NEON)".to_string()
    } else if cfg!(target_arch = "aarch64") {
        "ONNX Runtime CPU (ARM64 NEON)".to_string()
    } else {
        "ONNX Runtime CPU (SIMD multi-cœurs)".to_string()
    };

    OmrHardwareInfo {
        cpu_cores,
        total_ram_gb,
        execution_provider,
        recommended_profile,
        planned_workers,
        planned_intra_threads,
    }
}

fn build_model_presets(
    data_dir: &Path,
    hardware: &OmrHardwareInfo,
    hardware_mode: OmrHardwareMode,
    base_models_ready: bool,
) -> Vec<OmrModelPresetInfo> {
    let profiles = [
        (
            OmrModelProfile::Compact,
            "Léger / Mobile",
            "Rapide · Faible RAM (220 DPI)",
            "Idéal pour smartphones, tablettes ou machines avec 4 Go de RAM. Réduit la résolution de rastérisation et limite l'empreinte mémoire.",
            100u32,
        ),
        (
            OmrModelProfile::Balanced,
            "Équilibré (Standard)",
            "Recommandé · 300 DPI multi-thread",
            "Meilleur compromis entre rapidité et fidélité musicale pour partitions chorales SATB imprimées ou scannées.",
            100u32,
        ),
        (
            OmrModelProfile::HighPrecision,
            "Haute précision / Studio",
            "Détails fins · 350 DPI · Parallélisme étendu",
            "Rastérisation haute définition (350 DPI) pour petites notes, altérations serrées et scans denses. Exploite davantage de cœurs CPU.",
            100u32,
        ),
    ];

    profiles
        .into_iter()
        .map(|(id, label, tagline, description, disk_mb)| {
            let (resolved_dir, uses_custom) = resolve_models_dir_for_profile(data_dir, id);
            let installed = if uses_custom {
                true
            } else {
                base_models_ready
            };
            let (w, _) = plan_omr_threading(
                hardware.cpu_cores,
                hardware.total_ram_gb,
                id,
                hardware_mode,
            );
            let estimated_ram_mb = (250 + (w as u32) * 380).max(500);
            let actual_disk_mb = if uses_custom {
                let bytes: u64 = REQUIRED_HOMR_MODELS
                    .iter()
                    .filter_map(|name| fs::metadata(resolved_dir.join(name)).ok())
                    .map(|m| m.len())
                    .sum();
                ((bytes as f64) / (1024.0 * 1024.0)).round().max(1.0) as u32
            } else {
                disk_mb
            };

            OmrModelPresetInfo {
                id,
                label: label.to_string(),
                tagline: tagline.to_string(),
                description: description.to_string(),
                target_dpi: profile_target_dpi(id),
                estimated_disk_mb: actual_disk_mb,
                estimated_ram_mb,
                recommended: id == hardware.recommended_profile,
                installed,
                uses_custom_weights: uses_custom,
            }
        })
        .collect()
}

/// Retourne l'état du pipeline OMR local (rastériseur `hayro`, matériel détecté, profils & poids ONNX).
pub fn get_omr_status(data_dir: &Path) -> OmrStatus {
    let settings = load_omr_settings(data_dir);
    let hardware = detect_hardware_info(&settings);
    let (active_models_dir, _uses_custom) =
        resolve_models_dir_for_profile(data_dir, settings.model_profile);
    let base_models_dir = models_dir_for(data_dir);
    let _ = fs::create_dir_all(&base_models_dir);

    let models: Vec<OmrModelFileStatus> = REQUIRED_HOMR_MODELS
        .iter()
        .map(|name| {
            let expected = active_models_dir.join(name);
            let meta = fs::metadata(&expected).ok();
            OmrModelFileStatus {
                name: (*name).to_string(),
                expected_path: expected.to_string_lossy().to_string(),
                present: meta
                    .as_ref()
                    .map(|m| m.is_file() && m.len() > 1_000_000)
                    .unwrap_or(false),
                size_bytes: meta.map(|m| m.len()),
            }
        })
        .collect();

    let local_models_ready = models.iter().all(|m| m.present);
    let base_ready = has_valid_homr_weights(&base_models_dir);
    let available_profiles =
        build_model_presets(data_dir, &hardware, settings.hardware_mode, base_ready);
    let target_dpi = profile_target_dpi(settings.model_profile);

    OmrStatus {
        rasterizer: format!(
            "hayro 0.10 (100 % Rust pur, {} DPI, {} workers{})",
            target_dpi,
            hardware.planned_workers,
            if settings.curved_scan_mode {
                ", parabolique"
            } else {
                ""
            }
        ),
        active_backend: OmrBackendKind::LocalOnnx,
        models_dir: active_models_dir.to_string_lossy().to_string(),
        local_models_ready,
        models,
        remote_endpoint: None,
        settings,
        hardware,
        available_profiles,
        lyrics_reader_ready: crate::lyrics_ocr::is_lyrics_ocr_ready(
            &crate::lyrics_ocr::lyrics_models_dir(data_dir),
        ),
    }
}

/// Exécute le pipeline portable complet PDF → images (`hayro` multi-thread) → prétraitement
/// → détection des portées/systèmes → inférence ONNX `homr` parallèle → empaquetage `.choral`.
pub fn import_pdf_portable<F>(
    pdf_path: &Path,
    data_dir: &Path,
    mut on_progress: F,
) -> Result<OmrImportResult, String>
where
    F: FnMut(OmrProgressEvent),
{
    let started_at = Instant::now();

    if !pdf_path.exists() {
        return Err(format!("Fichier PDF introuvable : {}", pdf_path.display()));
    }

    let is_pdf = pdf_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("pdf"))
        .unwrap_or(false);

    if !is_pdf {
        return Err(format!(
            "Format non supporté pour l'import PDF : {}",
            pdf_path.display()
        ));
    }

    let settings = load_omr_settings(data_dir);
    let hardware = detect_hardware_info(&settings);
    let target_dpi = profile_target_dpi(settings.model_profile);
    let (models_dir, _uses_custom) =
        resolve_models_dir_for_profile(data_dir, settings.model_profile);

    let pdf_bytes = fs::read(pdf_path)
        .map_err(|err| format!("Impossible de lire le PDF {}: {err}", pdf_path.display()))?;

    let title = pdf_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Partition importée")
        .to_string();

    let raster_workers = match settings.hardware_mode {
        OmrHardwareMode::Eco => hardware.planned_workers,
        OmrHardwareMode::Auto | OmrHardwareMode::Performance => (hardware.cpu_cores / 2)
            .clamp(hardware.planned_workers, 8),
    };

    let mut rasterized_pages = rasterize_and_analyze_pdf_bytes_with_options(
        &pdf_bytes,
        target_dpi,
        raster_workers,
        settings.curved_scan_mode,
        &mut on_progress,
    )?;
    let page_count = rasterized_pages.len();

    let total_staves: usize = rasterized_pages.iter().map(|p| p.staves.len()).sum();
    let total_systems: usize = rasterized_pages.iter().map(|p| p.systems_detected).sum();
    let detected_voices = estimate_voice_count(&rasterized_pages);
    let parts = build_choral_parts_from_pages(&rasterized_pages, detected_voices);

    let detected_tempo_opt = detect_tempo_from_pdf_bytes(&pdf_bytes);
    let detected_bpm = detected_tempo_opt.unwrap_or(90.0).clamp(30.0, 220.0);
    let detected_bpm_u32 = detected_bpm.round() as u32;

    let backend = LocalOnnxOmrBackend::with_threading(
        models_dir,
        hardware.planned_workers,
        hardware.planned_intra_threads,
    )
    .with_bpm(detected_bpm_u32);
    let recognition = backend.recognize(&title, &rasterized_pages, &parts, &mut on_progress)?;

    on_progress(OmrProgressEvent {
        stage: "packaging".to_string(),
        page: page_count,
        total_pages: page_count,
        percent: 96,
        message: format!(
            "Empaquetage .choral ({} note(s) reconnues, ♩ = {} BPM + source.pdf)…",
            recognition.recognized_notes, detected_bpm_u32
        ),
    });

    let score_id = slugify(&title);
    let scores_dir = data_dir.join("scores");
    fs::create_dir_all(&scores_dir)
        .map_err(|err| format!("Impossible de créer le dossier scores : {err}"))?;
    let choral_path = scores_dir.join(format!("{score_id}.choral"));

    let meta = ProjectMeta {
        schema_version: CURRENT_SCHEMA_VERSION,
        title: title.clone(),
        bpm: detected_bpm,
        transposition_semitones: 0,
        parts: parts.clone(),
    };

    let omr_map = if !recognition.omr_map.locations.is_empty() {
        recognition.omr_map
    } else {
        build_omr_measure_map_from_pages(&rasterized_pages, &parts)
    };

    // Partition scannée (aucun texte dans le PDF) : lecture des paroles sur l'image, si le module
    // de lecture des paroles est installé. Les mots lus rejoignent le placement commun.
    let has_pdf_text = rasterized_pages.iter().any(|p| !p.text_tokens.is_empty());
    let mut lyrics_source = if has_pdf_text {
        LyricsSource::PdfText
    } else {
        LyricsSource::ScanWithoutReader
    };
    if recognition.used_onnx_recognition && !has_pdf_text {
        let lyrics_dir = crate::lyrics_ocr::lyrics_models_dir(data_dir);
        if let Ok(mut reader) = crate::lyrics_ocr::LyricsOcr::load(&lyrics_dir) {
            lyrics_source = LyricsSource::ScanRead;
            for (idx, page) in rasterized_pages.iter_mut().enumerate() {
                on_progress(OmrProgressEvent {
                    stage: "lyrics".to_string(),
                    page: idx + 1,
                    total_pages: page_count,
                    percent: 94,
                    message: format!("Lecture des paroles sur le scan (page {}/{page_count})…", idx + 1),
                });
                page.text_tokens = reader.read_page_tokens(page);
            }
        }
    }

    // Paroles (couche texte du PDF ou lues sur le scan) placées sous les notes.
    let (musicxml_with_lyrics, lyrics_report) = if recognition.used_onnx_recognition {
        crate::lyrics::apply_pdf_lyrics_to_musicxml(
            &recognition.musicxml,
            &rasterized_pages,
            &omr_map,
        )
    } else {
        (
            recognition.musicxml.clone(),
            crate::lyrics::LyricsImportReport::default(),
        )
    };

    save_project_full(
        &choral_path,
        &meta,
        Some(&musicxml_with_lyrics),
        Some(&pdf_bytes),
        Some(&omr_map),
    )?;

    let summary = ScoreSummary {
        score_id,
        title,
        file_path: choral_path.to_string_lossy().to_string(),
        part_count: parts.len(),
        bpm: meta.bpm,
    };

    let lyrics_summary = summarize_lyrics_import(lyrics_source, &lyrics_report);

    let pages_report: Vec<OmrPageAnalysis> = rasterized_pages
        .into_iter()
        .map(|p| OmrPageAnalysis {
            page_number: p.page_number,
            width: p.width,
            height: p.height,
            dpi: p.dpi,
            staves_detected: p.staves.len(),
            systems_detected: p.systems_detected,
            preview_data_url: p.preview_data_url,
        })
        .collect();

    let elapsed_ms = started_at.elapsed().as_millis() as u64;

    on_progress(OmrProgressEvent {
        stage: "done".to_string(),
        page: page_count,
        total_pages: page_count,
        percent: 100,
        message: if recognition.used_onnx_recognition {
            format!(
                "Reconnaissance terminée en {:.1} s ({} workers) : {} note(s), ♩ = {} BPM{}{}.",
                elapsed_ms as f64 / 1000.0,
                hardware.planned_workers,
                recognition.recognized_notes,
                detected_bpm_u32,
                if detected_tempo_opt.is_some() {
                    " (lu sur le PDF)"
                } else {
                    " (par défaut)"
                },
                if lyrics_report.syllables_placed > 0 {
                    format!(
                        ", paroles : {} syllabe(s) sur {} pupitre(s)",
                        lyrics_report.syllables_placed, lyrics_report.parts_with_lyrics
                    )
                } else {
                    String::new()
                }
            )
        } else {
            "Rastérisation terminée (modèles ONNX non installés).".to_string()
        },
    });

    Ok(OmrImportResult {
        summary,
        page_count,
        detected_voices,
        total_staves,
        total_systems,
        used_onnx_recognition: recognition.used_onnx_recognition,
        pages: pages_report,
        warnings: recognition.warnings,
        elapsed_ms,
        workers_used: hardware.planned_workers,
        profile_used: settings.model_profile,
        lyrics: lyrics_summary,
    })
}

/// Origine des paroles d'un import PDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LyricsSource {
    /// Texte présent dans le PDF (PDF numérique).
    PdfText,
    /// Scan lu par le module de lecture des paroles.
    ScanRead,
    /// Scan, module de lecture des paroles non installé.
    ScanWithoutReader,
}

/// Résume l'import des paroles pour l'affichage (vocabulaire musicien).
fn summarize_lyrics_import(
    source: LyricsSource,
    report: &crate::lyrics::LyricsImportReport,
) -> crate::models::LyricsImportSummary {
    let placed = report.syllables_placed;
    let (status, message) = match source {
        LyricsSource::PdfText if placed > 0 => (
            "imported",
            format!(
                "Paroles : {placed} syllabe(s) placée(s) sur {} pupitre(s).",
                report.parts_with_lyrics
            ),
        ),
        LyricsSource::ScanRead if placed > 0 => (
            "scan_read",
            format!(
                "Paroles lues sur le scan : {placed} syllabe(s) sur {} pupitre(s). \
                 Vérifiez-les dans l'éditeur de mesure (clic droit sur une mesure).",
                report.parts_with_lyrics
            ),
        ),
        LyricsSource::ScanRead => (
            "scanned",
            "Paroles non reconnues sur ce scan. Vous pouvez les saisir dans l'éditeur de \
             mesure (clic droit sur une mesure)."
                .to_string(),
        ),
        LyricsSource::ScanWithoutReader => (
            "scanned",
            "Paroles non lues : partition scannée (le PDF ne contient que des images). \
             Installez la lecture des paroles sur les scans, ou saisissez-les dans l'éditeur \
             de mesure (clic droit sur une mesure)."
                .to_string(),
        ),
        LyricsSource::PdfText => ("none", "Aucune parole trouvée sous les portées.".to_string()),
    };
    crate::models::LyricsImportSummary {
        status: status.to_string(),
        syllables: report.syllables_placed,
        parts: report.parts_with_lyrics,
        message,
    }
}

// ============================================================================
// Extraction automatique du tempo initial depuis le PDF source (100 % Rust)
// ============================================================================

#[derive(Debug, Default)]
struct PdfFontDecoder {
    cmap: HashMap<u16, String>,
    code_bytes: usize,
    is_music_font: bool,
    is_italic: bool,
    /// Largeurs de glyphes en 1/1000 d'em (`/Widths` des polices simples, `/W` des polices CID).
    widths: HashMap<u16, f32>,
    /// Largeur par défaut (`/DW` des polices CID), sinon estimation typographique.
    default_width: Option<f32>,
}

/// Glyphe décodé : texte Unicode, largeur en 1/1000 d'em, et indicateur d'espace mono-octet
/// (code `32`, seul concerné par l'espacement de mots `Tw`).
struct DecodedGlyph {
    text: String,
    width_units: f32,
    is_word_space: bool,
}

/// Estimation de chasse (1/1000 d'em, proche d'Helvetica/Times) pour les polices standard sans `/Widths`.
fn estimate_glyph_width_units(text: &str) -> f32 {
    let Some(ch) = text.chars().next() else {
        return 500.0;
    };
    match ch {
        ' ' => 278.0,
        '-' | '\u{2010}' | '\u{2011}' => 333.0,
        '\u{2013}' => 556.0,
        '\u{2014}' => 1000.0,
        'i' | 'l' | 'j' | 'I' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' | '\u{2019}' => 278.0,
        't' | 'f' | 'r' => 333.0,
        'm' | 'M' | 'W' => 833.0,
        'w' => 722.0,
        c if c.is_ascii_digit() => 556.0,
        c if c.is_uppercase() => 667.0,
        _ => 540.0,
    }
}

impl PdfFontDecoder {
    /// Décode les codes bruts glyphe par glyphe en conservant leur chasse (pour positionner
    /// précisément chaque mot / syllabe d'une même chaîne `Tj` / `TJ`).
    fn decode_glyphs(&self, raw: &[u8]) -> Vec<DecodedGlyph> {
        let mut out = Vec::new();
        let mut i = 0usize;
        while i < raw.len() {
            let (code, len) = if self.code_bytes >= 2 && i + 1 < raw.len() {
                (u16::from_be_bytes([raw[i], raw[i + 1]]), 2usize)
            } else {
                (raw[i] as u16, 1usize)
            };
            let text = if let Some(s) = self.cmap.get(&code) {
                s.clone()
            } else if len == 1 && (0x20..=0x7E).contains(&raw[i]) {
                (raw[i] as char).to_string()
            } else if len == 1 && self.cmap.is_empty() {
                " ".to_string()
            } else {
                String::new()
            };
            let width_units = self
                .widths
                .get(&code)
                .copied()
                .or(self.default_width)
                .unwrap_or_else(|| estimate_glyph_width_units(&text));
            out.push(DecodedGlyph {
                is_word_space: len == 1 && code == 32,
                text,
                width_units,
            });
            i += len;
        }
        out
    }
}

fn decode_utf16be_hex(hex: &str) -> String {
    let clean: String = hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.len() < 2 {
        return String::new();
    }
    let mut bytes = Vec::with_capacity(clean.len() / 2);
    let mut idx = 0usize;
    while idx + 1 < clean.len() {
        if let Ok(b) = u8::from_str_radix(&clean[idx..idx + 2], 16) {
            bytes.push(b);
        }
        idx += 2;
    }
    if bytes.len() == 1 {
        return (bytes[0] as char).to_string();
    }
    let u16s: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&u16s)
}

fn extract_angle_hex_tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(rel_l) = s[pos..].find('<') {
        let l = pos + rel_l + 1;
        let Some(rel_r) = s[l..].find('>') else {
            break;
        };
        let r = l + rel_r;
        out.push(s[l..r].trim());
        pos = r + 1;
    }
    out
}

fn parse_tounicode_cmap(data: &[u8]) -> (HashMap<u16, String>, usize) {
    let txt = String::from_utf8_lossy(data);
    let mut map: HashMap<u16, String> = HashMap::new();
    let mut max_code_bytes = 1usize;

    let mut pos = 0usize;
    while let Some(rel) = txt[pos..].find("beginbfchar") {
        let start = pos + rel + "beginbfchar".len();
        let Some(end_rel) = txt[start..].find("endbfchar") else {
            break;
        };
        let block = &txt[start..start + end_rel];
        let toks = extract_angle_hex_tokens(block);
        for pair in toks.chunks_exact(2) {
            if pair[0].len() > 2 {
                max_code_bytes = 2;
            }
            if let Ok(code) = u16::from_str_radix(pair[0], 16) {
                let decoded = decode_utf16be_hex(pair[1]);
                if !decoded.is_empty() {
                    map.insert(code, decoded);
                }
            }
        }
        pos = start + end_rel + "endbfchar".len();
    }

    pos = 0;
    while let Some(rel) = txt[pos..].find("beginbfrange") {
        let start = pos + rel + "beginbfrange".len();
        let Some(end_rel) = txt[start..].find("endbfrange") else {
            break;
        };
        let block = &txt[start..start + end_rel];
        for line in block.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(br_s) = line.find('[') {
                let head_toks = extract_angle_hex_tokens(&line[..br_s]);
                let arr_toks = extract_angle_hex_tokens(&line[br_s..]);
                if head_toks.len() >= 2 {
                    if head_toks[0].len() > 2 {
                        max_code_bytes = 2;
                    }
                    if let (Ok(c_start), Ok(c_end)) = (
                        u16::from_str_radix(head_toks[0], 16),
                        u16::from_str_radix(head_toks[1], 16),
                    ) {
                        for (offset, dst_hex) in arr_toks.iter().enumerate() {
                            let code = c_start.saturating_add(offset as u16);
                            if code > c_end {
                                break;
                            }
                            let decoded = decode_utf16be_hex(dst_hex);
                            if !decoded.is_empty() {
                                map.insert(code, decoded);
                            }
                        }
                    }
                }
            } else {
                let toks = extract_angle_hex_tokens(line);
                if toks.len() >= 3 {
                    if toks[0].len() > 2 {
                        max_code_bytes = 2;
                    }
                    if let (Ok(c_start), Ok(c_end), Ok(dst_start)) = (
                        u16::from_str_radix(toks[0], 16),
                        u16::from_str_radix(toks[1], 16),
                        u32::from_str_radix(toks[2], 16),
                    ) {
                        let span = (c_end.saturating_sub(c_start)).min(256);
                        for offset in 0..=span {
                            if let Some(ch) = char::from_u32(dst_start + offset as u32) {
                                map.insert(c_start + offset, ch.to_string());
                            }
                        }
                    }
                }
            }
        }
        pos = start + end_rel + "endbfrange".len();
    }

    (map, max_code_bytes)
}

fn mul_affine_2d(a: [f32; 6], b: [f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

fn apply_affine_2d(m: [f32; 6], x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// Fragment de texte (non vectoriel musical) extrait d'un flux de contenu PDF.
/// Coordonnées en points PDF, origine en haut à gauche (`y_from_top` = ligne de base).
#[derive(Debug, Clone)]
pub(crate) struct PdfTextSpan {
    pub(crate) x: f32,
    pub(crate) y_from_top: f32,
    pub(crate) text: String,
    pub(crate) is_music_font: bool,
    pub(crate) is_italic: bool,
    /// Corps effectif en points page (taille `Tf` × échelle `Tm`·`CTM`).
    pub(crate) font_size: f32,
    /// Mots séparés par des espaces, chacun positionné d'après la chasse réelle des glyphes.
    pub(crate) pieces: Vec<PdfTextPiece>,
}

#[derive(Debug, Clone)]
pub(crate) struct PdfTextPiece {
    pub(crate) text: String,
    pub(crate) x: f32,
    pub(crate) width: f32,
}

/// Lit le tableau `/W` d'une police CID : `c [w1 w2 …]` ou `c_first c_last w`.
fn parse_cid_widths(w_arr: &Array<'_>, widths: &mut HashMap<u16, f32>) {
    let items: Vec<Object<'_>> = w_arr.filter_iter::<Object<'_>>().collect();
    let mut i = 0usize;
    while i < items.len() {
        let Object::Number(first) = &items[i] else {
            i += 1;
            continue;
        };
        let first = first.as_i64().clamp(0, u16::MAX as i64) as u16;
        match items.get(i + 1) {
            Some(Object::Array(list)) => {
                for (offset, w) in list.filter_iter::<Number>().enumerate() {
                    widths.insert(first.saturating_add(offset as u16), w.as_f32());
                }
                i += 2;
            }
            Some(Object::Number(last)) => {
                let last = last.as_i64().clamp(0, u16::MAX as i64) as u16;
                if let Some(Object::Number(w)) = items.get(i + 2) {
                    let span = last.saturating_sub(first).min(4096);
                    for offset in 0..=span {
                        widths.insert(first.saturating_add(offset), w.as_f32());
                    }
                }
                i += 3;
            }
            _ => i += 1,
        }
    }
}

fn build_font_decoders(resources: &Resources<'_>) -> HashMap<Vec<u8>, PdfFontDecoder> {
    let mut fonts: HashMap<Vec<u8>, PdfFontDecoder> = HashMap::new();

    for key in resources.fonts.keys() {
        let Some(font_dict) = resources.fonts.get::<Dict<'_>>(key.as_ref()) else {
            continue;
        };
        let base_font = font_dict
            .get::<Name<'_>>(b"BaseFont")
            .map(|n| String::from_utf8_lossy(n.as_ref()).to_ascii_lowercase())
            .unwrap_or_default();
        let is_music_font = [
            "opus",
            "maestro",
            "bravura",
            "leland",
            "petaluma",
            "sonata",
            "fughetta",
            "jazz",
            "helsinki",
            "engraver",
            "metronome",
            "music",
        ]
        .iter()
        .any(|kw| base_font.contains(kw));

        let (cmap, mut code_bytes) = font_dict
            .get::<Stream<'_>>(b"ToUnicode")
            .and_then(|s| s.decoded_data().ok())
            .map(|d| parse_tounicode_cmap(&d))
            .unwrap_or_default();

        let is_type0 = font_dict
            .get::<Name<'_>>(b"Subtype")
            .map(|n| n.as_ref() == b"Type0")
            .unwrap_or(false);
        let mut widths: HashMap<u16, f32> = HashMap::new();
        let mut default_width: Option<f32> = None;
        if is_type0 {
            code_bytes = code_bytes.max(2);
            if let Some(desc) = font_dict
                .get::<Array<'_>>(b"DescendantFonts")
                .and_then(|arr| arr.filter_iter::<Dict<'_>>().next())
            {
                default_width = Some(desc.get::<Number>(b"DW").map(|n| n.as_f32()).unwrap_or(1000.0));
                if let Some(w_arr) = desc.get::<Array<'_>>(b"W") {
                    parse_cid_widths(&w_arr, &mut widths);
                }
            }
        } else if let (Some(first), Some(w_arr)) = (
            font_dict.get::<Number>(b"FirstChar"),
            font_dict.get::<Array<'_>>(b"Widths"),
        ) {
            let first = first.as_i64().clamp(0, 255) as u16;
            for (offset, w) in w_arr.filter_iter::<Number>().enumerate() {
                widths.insert(first.saturating_add(offset as u16), w.as_f32());
            }
        }

        fonts.insert(
            key.as_ref().to_vec(),
            PdfFontDecoder {
                cmap,
                code_bytes,
                is_music_font,
                is_italic: ["italic", "oblique", "-it", ",it"]
                    .iter()
                    .any(|kw| base_font.contains(kw)),
                widths,
                default_width,
            },
        );
    }

    fonts
}

/// État typographique courant (opérateurs `Tf`, `Tc`, `Tw`, `Tz`).
#[derive(Clone, Copy)]
struct PdfTextState {
    font_size: f32,
    char_spacing: f32,
    word_spacing: f32,
    h_scale: f32,
}

/// Morceau d'un opérateur d'affichage de texte : chaîne brute ou ajustement `TJ` (1/1000 d'em).
enum ShowChunk<'s> {
    Bytes(&'s [u8]),
    Adjust(f32),
}

/// Pose une suite de glyphes à partir de la matrice de texte `tm`, la fait avancer de la chasse
/// totale (sémantique PDF) et ajoute le fragment positionné (découpé en mots) à `spans`.
#[allow(clippy::too_many_arguments)]
fn layout_text_show(
    chunks: &[ShowChunk<'_>],
    font: Option<&PdfFontDecoder>,
    ts: PdfTextState,
    ctm: [f32; 6],
    tm: &mut [f32; 6],
    page_h: f32,
    spans: &mut Vec<PdfTextSpan>,
) {
    let trm = mul_affine_2d(ctm, *tm);
    let size_scale = (trm[2] * trm[2] + trm[3] * trm[3]).sqrt().max(1e-3);
    let font_size_page = (ts.font_size.abs() * size_scale).max(0.1);
    let is_music = font.map(|f| f.is_music_font).unwrap_or(false);
    let is_italic = font.map(|f| f.is_italic).unwrap_or(false);
    let th = ts.h_scale;

    // Positions en espace texte (avant transformation) de chaque glyphe.
    let mut cursor = 0.0f32;
    let mut glyphs: Vec<(String, f32, f32)> = Vec::new(); // (texte, x_debut, avance)
    for chunk in chunks {
        match chunk {
            ShowChunk::Adjust(n) => {
                let shift = -n / 1000.0 * ts.font_size * th;
                // Un crénage resserre légèrement deux lettres (valeur positive, < 0,2 em). Un
                // écartement vers la droite d'au moins 0,1 em, ou tout grand saut, sépare deux mots
                // ou syllabes posés dans la même chaîne `TJ` (exports MuseScore notamment).
                if *n <= -100.0 || *n >= 200.0 {
                    glyphs.push((" ".to_string(), cursor, 0.0));
                }
                cursor += shift;
            }
            ShowChunk::Bytes(raw) => {
                let decoded: Vec<DecodedGlyph> = match font {
                    Some(f) => f.decode_glyphs(raw),
                    None => raw
                        .iter()
                        .map(|&b| {
                            let text = if (0x20..=0x7E).contains(&b) {
                                (b as char).to_string()
                            } else {
                                " ".to_string()
                            };
                            DecodedGlyph {
                                width_units: estimate_glyph_width_units(&text),
                                is_word_space: b == 32,
                                text,
                            }
                        })
                        .collect(),
                };
                for g in decoded {
                    let mut adv = g.width_units / 1000.0 * ts.font_size + ts.char_spacing;
                    if g.is_word_space {
                        adv += ts.word_spacing;
                    }
                    adv *= th;
                    glyphs.push((g.text, cursor, adv));
                    cursor += adv;
                }
            }
        }
    }

    let to_page = |tx: f32| -> (f32, f32) { apply_affine_2d(trm, tx, 0.0) };
    let (px0, py0) = to_page(0.0);
    let text: String = glyphs.iter().map(|g| g.0.as_str()).collect();

    // Découpe en mots positionnés.
    let mut pieces: Vec<PdfTextPiece> = Vec::new();
    let mut cur_text = String::new();
    let mut cur_x0 = 0.0f32;
    let mut cur_x1 = 0.0f32;
    let flush = |cur_text: &mut String, x0: f32, x1: f32, pieces: &mut Vec<PdfTextPiece>| {
        if !cur_text.trim().is_empty() {
            let (a, _) = to_page(x0);
            let (b, _) = to_page(x1);
            pieces.push(PdfTextPiece {
                text: cur_text.trim().to_string(),
                x: a.min(b),
                width: (b - a).abs(),
            });
        }
        cur_text.clear();
    };
    for (g_text, gx, adv) in &glyphs {
        if g_text.chars().all(char::is_whitespace) {
            flush(&mut cur_text, cur_x0, cur_x1, &mut pieces);
            continue;
        }
        if cur_text.is_empty() {
            cur_x0 = *gx;
        }
        cur_text.push_str(g_text);
        cur_x1 = gx + adv;
    }
    flush(&mut cur_text, cur_x0, cur_x1, &mut pieces);

    // Avance la matrice de texte de la chasse totale (les `Tj` suivants sans `Td` s'enchaînent).
    *tm = mul_affine_2d(*tm, [1.0, 0.0, 0.0, 1.0, cursor, 0.0]);

    if text.trim().is_empty() {
        return;
    }
    spans.push(PdfTextSpan {
        x: px0,
        y_from_top: (page_h - py0).clamp(0.0, page_h * 1.2),
        text,
        is_music_font: is_music,
        is_italic,
        font_size: font_size_page,
        pieces,
    });
}

pub(crate) fn extract_stream_text_spans(
    stream_bytes: &[u8],
    resources: &Resources<'_>,
    initial_ctm: [f32; 6],
    page_h: f32,
    depth: usize,
    spans: &mut Vec<PdfTextSpan>,
) {
    if depth > 6 {
        return;
    }
    let fonts = build_font_decoders(resources);

    let mut ctm = initial_ctm;
    let mut ctm_stack: Vec<([f32; 6], PdfTextState, Vec<u8>)> = Vec::new();
    let mut tm = [1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut tlm = tm;
    let mut leading: f32 = 0.0;
    let mut cur_font: Vec<u8> = Vec::new();
    let mut ts = PdfTextState {
        font_size: 1.0,
        char_spacing: 0.0,
        word_spacing: 0.0,
        h_scale: 1.0,
    };

    let mut ops = TypedIter::new(stream_bytes);
    while let Some(op) = ops.next() {
        match op {
            TypedInstruction::SaveState(_) => ctm_stack.push((ctm, ts, cur_font.clone())),
            TypedInstruction::RestoreState(_) => {
                if let Some((prev, prev_ts, prev_font)) = ctm_stack.pop() {
                    ctm = prev;
                    ts = prev_ts;
                    cur_font = prev_font;
                }
            }
            TypedInstruction::Transform(t) => {
                let m = [
                    t.0.as_f32(),
                    t.1.as_f32(),
                    t.2.as_f32(),
                    t.3.as_f32(),
                    t.4.as_f32(),
                    t.5.as_f32(),
                ];
                ctm = mul_affine_2d(ctm, m);
            }
            TypedInstruction::XObject(xo) => {
                if let Some(x_stream) = resources.x_objects.get::<Stream<'_>>(xo.0.as_ref()) {
                    let is_form = x_stream
                        .dict()
                        .get::<Name<'_>>(b"Subtype")
                        .map(|n| n.as_ref() == b"Form")
                        .unwrap_or(false);
                    if is_form {
                        let form_matrix = x_stream
                            .dict()
                            .get::<Array<'_>>(b"Matrix")
                            .map(|arr| {
                                let vals: Vec<f32> = arr
                                    .filter_iter::<Number>()
                                    .map(|n| n.as_f32())
                                    .collect();
                                if vals.len() == 6 {
                                    [vals[0], vals[1], vals[2], vals[3], vals[4], vals[5]]
                                } else {
                                    [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
                                }
                            })
                            .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                        let child_ctm = mul_affine_2d(ctm, form_matrix);
                        let child_res = x_stream
                            .dict()
                            .get::<Dict<'_>>(b"Resources")
                            .map(Resources::new);
                        let active_res = child_res.as_ref().unwrap_or(resources);
                        if let Ok(decoded) = x_stream.decoded_data() {
                            extract_stream_text_spans(
                                &decoded,
                                active_res,
                                child_ctm,
                                page_h,
                                depth + 1,
                                spans,
                            );
                        }
                    }
                }
            }
            TypedInstruction::BeginText(_) => {
                tm = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
                tlm = tm;
            }
            TypedInstruction::TextLeading(tl) => {
                leading = tl.0.as_f32();
            }
            TypedInstruction::TextFont(tf) => {
                cur_font = tf.0.as_ref().to_vec();
                ts.font_size = tf.1.as_f32();
            }
            TypedInstruction::CharacterSpacing(c) => ts.char_spacing = c.0.as_f32(),
            TypedInstruction::WordSpacing(w) => ts.word_spacing = w.0.as_f32(),
            TypedInstruction::HorizontalScaling(h) => ts.h_scale = h.0.as_f32() / 100.0,
            TypedInstruction::SetTextMatrix(m) => {
                tm = [
                    m.0.as_f32(),
                    m.1.as_f32(),
                    m.2.as_f32(),
                    m.3.as_f32(),
                    m.4.as_f32(),
                    m.5.as_f32(),
                ];
                tlm = tm;
            }
            TypedInstruction::NextLine(nl) => {
                tlm = mul_affine_2d(tlm, [1.0, 0.0, 0.0, 1.0, nl.0.as_f32(), nl.1.as_f32()]);
                tm = tlm;
            }
            TypedInstruction::NextLineAndSetLeading(nl) => {
                leading = -nl.1.as_f32();
                tlm = mul_affine_2d(tlm, [1.0, 0.0, 0.0, 1.0, nl.0.as_f32(), nl.1.as_f32()]);
                tm = tlm;
            }
            TypedInstruction::NextLineUsingLeading(_) => {
                tlm = mul_affine_2d(tlm, [1.0, 0.0, 0.0, 1.0, 0.0, -leading]);
                tm = tlm;
            }
            TypedInstruction::ShowText(st) => {
                layout_text_show(
                    &[ShowChunk::Bytes(st.0.as_bytes())],
                    fonts.get(&cur_font),
                    ts,
                    ctm,
                    &mut tm,
                    page_h,
                    spans,
                );
            }
            TypedInstruction::NextLineAndShowText(st) => {
                tlm = mul_affine_2d(tlm, [1.0, 0.0, 0.0, 1.0, 0.0, -leading]);
                tm = tlm;
                layout_text_show(
                    &[ShowChunk::Bytes(st.0.as_bytes())],
                    fonts.get(&cur_font),
                    ts,
                    ctm,
                    &mut tm,
                    page_h,
                    spans,
                );
            }
            TypedInstruction::ShowTextWithParameters(st) => {
                ts.word_spacing = st.0.as_f32();
                ts.char_spacing = st.1.as_f32();
                tlm = mul_affine_2d(tlm, [1.0, 0.0, 0.0, 1.0, 0.0, -leading]);
                tm = tlm;
                layout_text_show(
                    &[ShowChunk::Bytes(st.2.as_bytes())],
                    fonts.get(&cur_font),
                    ts,
                    ctm,
                    &mut tm,
                    page_h,
                    spans,
                );
            }
            TypedInstruction::ShowTexts(arr) => {
                let objs: Vec<Object<'_>> = arr.0.filter_iter::<Object<'_>>().collect();
                let chunks: Vec<ShowChunk<'_>> = objs
                    .iter()
                    .filter_map(|obj| match obj {
                        Object::String(s) => Some(ShowChunk::Bytes(s.as_bytes())),
                        Object::Number(n) => Some(ShowChunk::Adjust(n.as_f32())),
                        _ => None,
                    })
                    .collect();
                layout_text_show(
                    &chunks,
                    fonts.get(&cur_font),
                    ts,
                    ctm,
                    &mut tm,
                    page_h,
                    spans,
                );
            }
            _ => {}
        }
    }
}

fn extract_page_text_lines(page: &hayro::hayro_syntax::page::Page<'_>) -> Vec<(f32, String)> {
    let (_, page_h) = page.base_dimensions();
    let mut spans: Vec<PdfTextSpan> = Vec::new();
    if let Some(stream) = page.page_stream() {
        extract_stream_text_spans(
            stream,
            page.resources(),
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            page_h,
            0,
            &mut spans,
        );
    }

    // Regroupe les spans sur la même ligne horizontale (`|dy| <= 10 pt`) et trie de gauche à droite.
    spans.sort_by(|a, b| {
        a.y_from_top
            .partial_cmp(&b.y_from_top)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
    });

    let mut lines: Vec<(f32, Vec<PdfTextSpan>)> = Vec::new();
    for sp in spans {
        if let Some((ly, grp)) = lines.last_mut() {
            if (sp.y_from_top - *ly).abs() <= 10.0 {
                grp.push(sp);
                continue;
            }
        }
        lines.push((sp.y_from_top, vec![sp]));
    }

    lines
        .into_iter()
        .map(|(y, mut grp)| {
            grp.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
            let mut s = String::new();
            let mut prev_x: Option<f32> = None;
            let mut prev_music = false;
            for sp in grp {
                if let Some(px) = prev_x {
                    let dx = sp.x - px;
                    if (dx > 8.5 || (prev_music != sp.is_music_font && dx > 2.5))
                        && !s.ends_with(' ')
                    {
                        s.push(' ');
                    }
                }
                s.push_str(&sp.text);
                prev_x = Some(sp.x + (sp.text.chars().count() as f32 * 4.5));
                prev_music = sp.is_music_font;
            }
            (y / page_h.max(1.0), s)
        })
        .collect()
}

fn parse_first_bpm_number(s: &str) -> Option<f32> {
    let trimmed = s.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, 'c' | 'C' | 'a' | 'A' | '.' | '~' | '≈' | '(')
    });
    let mut digits = String::new();
    let mut rest = trimmed;
    for (idx, ch) in trimmed.char_indices() {
        if ch.is_ascii_digit() {
            digits.push(ch);
            rest = &trimmed[idx + ch.len_utf8()..];
        } else {
            break;
        }
    }
    if digits.len() < 2 || digits.len() > 3 {
        return None;
    }
    let first: f32 = digits.parse().ok()?;
    if !(28.0..=260.0).contains(&first) {
        return None;
    }
    // Gère les fourchettes ex. `= 116-124` ou `= 116–124` -> moyenne `120`.
    let rest_trim = rest.trim_start();
    if let Some(after_dash) = rest_trim
        .strip_prefix('-')
        .or_else(|| rest_trim.strip_prefix('–'))
        .or_else(|| rest_trim.strip_prefix('—'))
    {
        let after_trim = after_dash.trim_start();
        let d2: String = after_trim
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if (2..=3).contains(&d2.len()) {
            if let Ok(second) = d2.parse::<f32>() {
                if (28.0..=260.0).contains(&second) && (second - first).abs() <= 40.0 {
                    return Some(((first + second) * 0.5).round());
                }
            }
        }
    }
    Some(first)
}

fn beat_unit_multiplier_before_eq(prefix: &str) -> f32 {
    let p = prefix.trim();
    if p.is_empty() {
        return 1.0;
    }
    let dotted = p.ends_with('.') || p.ends_with('·') || p.ends_with('\u{E1E7}');
    let core = p.trim_end_matches(|c: char| matches!(c, '.' | '·' | '\u{E1E7}' | ' '));
    let last_token = core.split_whitespace().last().unwrap_or("");
    let last_char = last_token.chars().last();

    let base = match last_char {
        // Blanche : `h`, `𝅗𝅥`, SMuFL `U+E1D3`, `U+E1D4`
        Some('h') | Some('\u{1D15E}') | Some('\u{E1D3}') | Some('\u{E1D4}') => 2.0,
        // Croche : `e`, `♪`, `𝅘𝅥𝅮`, SMuFL `U+E1D7`, `U+E1D8`
        Some('e')
        | Some('\u{266A}')
        | Some('\u{1D160}')
        | Some('\u{E1D7}')
        | Some('\u{E1D8}') => 0.5,
        // Noire : `q`, `♩`, `𝅘𝅥`, SMuFL `U+E1D5`, `U+E1D6`
        Some('q')
        | Some('\u{2669}')
        | Some('\u{1D15F}')
        | Some('\u{E1D5}')
        | Some('\u{E1D6}') => 1.0,
        _ => {
            // Vérifie si le dernier mot complet est `half`, `quarter`, `eighth`
            let lower = last_token.to_ascii_lowercase();
            if lower == "half" {
                2.0
            } else if lower == "eighth" {
                0.5
            } else {
                1.0
            }
        }
    };
    if dotted {
        base * 1.5
    } else {
        base
    }
}

/// Analyse les lignes de texte extraites des premières pages d'un PDF pour en déduire le tempo
/// initial en noires par minute (`30.0..=220.0`).
fn parse_tempo_from_pdf_lines(lines: &[(f32, String)]) -> Option<f32> {
    let is_boilerplate = |lower: &str| -> bool {
        lower.contains("copyright")
            || lower.contains("sheetmusic")
            || lower.contains("sheet music")
            || lower.contains("purchased by")
            || lower.contains("order ")
            || lower.contains("all rights")
            || lower.contains("http")
            || lower.contains(".com")
    };

    // Passe 1 : indications métronomiques explicites (`= 122`, `q = 122`, `♩. = 66`, `BPM 120`, etc.)
    // Priorité aux lignes dans les 60 % supérieurs de la page.
    let mut best_metronome: Option<(f32, f32)> = None; // (y_norm, bpm)
    for (y_norm, raw_line) in lines {
        let lower = raw_line.to_ascii_lowercase();
        if is_boilerplate(&lower) {
            continue;
        }

        // 1a. Signe `=` suivi d'un nombre
        let mut search_pos = 0usize;
        while let Some(rel) = raw_line[search_pos..].find('=') {
            let eq_idx = search_pos + rel;
            let prefix = &raw_line[..eq_idx];
            let suffix = &raw_line[eq_idx + 1..];
            if let Some(val) = parse_first_bpm_number(suffix) {
                let mult = beat_unit_multiplier_before_eq(prefix);
                let quarter_bpm = (val * mult).round();
                if (30.0..=220.0).contains(&quarter_bpm) {
                    let is_better = best_metronome
                        .map(|(by, _)| *y_norm < by)
                        .unwrap_or(true);
                    if is_better {
                        best_metronome = Some((*y_norm, quarter_bpm));
                    }
                }
            }
            search_pos = eq_idx + 1;
        }

        // 1b. Motifs `BPM 120`, `120 BPM`, `M.M. 120`, `Tempo 120`
        for kw in ["bpm", "m.m.", "tempo"] {
            if let Some(kp) = lower.find(kw) {
                let after = &raw_line[kp + kw.len()..];
                let cleaned = after.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, ':' | '=' | '.')
                });
                if let Some(val) = parse_first_bpm_number(cleaned) {
                    if (30.0..=220.0).contains(&val) {
                        let is_better = best_metronome
                            .map(|(by, _)| *y_norm < by)
                            .unwrap_or(true);
                        if is_better {
                            best_metronome = Some((*y_norm, val));
                        }
                    }
                }
                if kp > 0 {
                    let before = raw_line[..kp].trim_end();
                    let tail_digits: String = before
                        .chars()
                        .rev()
                        .take_while(|c| c.is_ascii_digit())
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect();
                    if (2..=3).contains(&tail_digits.len()) {
                        if let Ok(val) = tail_digits.parse::<f32>() {
                            if (30.0..=220.0).contains(&val) {
                                let is_better = best_metronome
                                    .map(|(by, _)| *y_norm < by)
                                    .unwrap_or(true);
                                if is_better {
                                    best_metronome = Some((*y_norm, val));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some((_, bpm)) = best_metronome {
        return Some(bpm);
    }

    // Passe 2 (repli) : indications expressives / italiennes classiques dans la moitié supérieure.
    const TEMPO_WORDS: [(&str, f32); 16] = [
        ("presto", 176.0),
        ("vivace", 156.0),
        ("allegretto", 116.0),
        ("allegro", 132.0),
        ("moderato", 106.0),
        ("moderately", 104.0),
        ("andantino", 84.0),
        ("andante", 76.0),
        ("adagio", 64.0),
        ("lento", 56.0),
        ("largo", 50.0),
        ("grave", 44.0),
        ("maestoso", 84.0),
        ("brightly", 124.0),
        ("upbeat", 124.0),
        ("slowly", 68.0),
    ];

    for (y_norm, raw_line) in lines {
        if *y_norm > 0.55 {
            continue;
        }
        let lower = raw_line.to_ascii_lowercase();
        if is_boilerplate(&lower) {
            continue;
        }
        for &(word, bpm) in &TEMPO_WORDS {
            if lower
                .split(|c: char| !c.is_ascii_alphabetic())
                .any(|tok| tok == word)
            {
                return Some(bpm);
            }
        }
    }

    None
}

/// Tente de lire le tempo initial (`30..=220 BPM` à la noire) directement depuis les premières pages
/// d'un PDF de partition (via décodage `hayro_syntax` + tables `ToUnicode` CMap).
pub fn detect_tempo_from_pdf_bytes(pdf_bytes: &[u8]) -> Option<f32> {
    let pdf = Pdf::new(Arc::new(pdf_bytes.to_vec())).ok()?;
    for page in pdf.pages().iter().take(3) {
        let lines = extract_page_text_lines(page);
        if let Some(bpm) = parse_tempo_from_pdf_lines(&lines) {
            return Some(bpm);
        }
    }
    None
}

/// Construit la table de localisation normalisée `(part_id, measure_number) -> zone PDF`
/// à partir des pages rastérisées (utilisée à l'import et comme repli pour anciens `.choral`).
pub fn build_omr_measure_map_from_pages(
    pages: &[RasterizedPage],
    parts: &[PartConfig],
) -> OmrMeasureMap {
    let voice_count = parts.len().max(1);
    let canonical_labels = collect_canonical_voice_labels(pages, voice_count);
    let mut voice_measure_cursor = vec![0usize; voice_count];
    let mut locations = Vec::new();
    let mut prev_active: Option<Vec<bool>> = None;
    let mut active_time_sig: (u8, u8) = (4, 4);

    for page in pages {
        let pw = (page.width as f32).max(1.0);
        let ph = (page.height as f32).max(1.0);
        let page_systems: Vec<Vec<usize>> = if page.systems.is_empty() {
            (0..page.staves.len()).map(|i| vec![i]).collect()
        } else {
            page.systems.clone()
        };

        for (sys_idx, sys) in page_systems.iter().enumerate() {
            // Calcule les barres internes consensuelles sur le système via les pixels.
            let sys_pix_bars: Vec<Vec<u32>> = sys
                .iter()
                .map(|&si| {
                    detect_internal_barlines_on_staff(
                        &page.gray,
                        page.width,
                        page.height,
                        &page.staves[si],
                    )
                })
                .collect();
            let empty_decoded: Vec<Vec<DecodedSymbol>> = Vec::new();
            let (consensus_m, consensus_bars) =
                compute_system_consensus_barlines(&empty_decoded, &sys_pix_bars);

            let sys_labels: Vec<Option<String>> = sys
                .iter()
                .map(|&si| page.staff_labels.get(si).cloned().flatten())
                .collect();
            let empty_clefs: Vec<Option<String>> = vec![None; sys.len()];
            let canonical_clefs: Vec<Option<String>> = vec![None; voice_count];
            let slot_to_voice = assign_system_staves_to_voices(
                &empty_clefs,
                &canonical_clefs,
                &sys_labels,
                &canonical_labels,
                prev_active.as_deref(),
                None,
                voice_count,
            );

            let mut ts_votes: HashMap<(u8, u8), usize> = HashMap::new();
            for &si in sys {
                if let Some(Some(ts)) = page.staff_time_sigs.get(si) {
                    *ts_votes.entry(*ts).or_insert(0) += 1;
                }
            }
            if let Some((ts, _)) = ts_votes.into_iter().max_by_key(|&(_, c)| c) {
                active_time_sig = ts;
            }

            let mut present_voices = vec![false; voice_count];
            for (slot, &staff_idx) in sys.iter().enumerate() {
                let voice_idx = slot_to_voice
                    .get(slot)
                    .copied()
                    .unwrap_or_else(|| slot.min(voice_count - 1))
                    .min(voice_count - 1);
                present_voices[voice_idx] = true;
                let part_id = parts
                    .get(voice_idx)
                    .map(|p| p.part_id.clone())
                    .unwrap_or_else(|| format!("P{}", voice_idx + 1));
                let st = &page.staves[staff_idx];

                let mut bounds: Vec<u32> = Vec::with_capacity(consensus_m + 1);
                bounds.push(st.x_min);
                if consensus_bars.len() + 1 == consensus_m {
                    bounds.extend_from_slice(&consensus_bars);
                } else {
                    let span = st.x_max.saturating_sub(st.x_min);
                    for k in 1..consensus_m {
                        bounds.push(st.x_min + (span * (k as u32)) / (consensus_m as u32));
                    }
                }
                bounds.push(st.x_max);

                for m_in_staff in 0..consensus_m {
                    voice_measure_cursor[voice_idx] += 1;
                    let m_num = voice_measure_cursor[voice_idx];
                    locations.push(OmrMeasureLocation {
                        part_id: part_id.clone(),
                        measure_number: m_num,
                        page_number: page.page_number,
                        system_index: sys_idx,
                        staff_index: staff_idx,
                        measure_in_staff: m_in_staff,
                        total_measures_in_staff: consensus_m,
                        x0_norm: (bounds[m_in_staff] as f32 / pw).clamp(0.0, 1.0),
                        x1_norm: (bounds[m_in_staff + 1] as f32 / pw).clamp(0.0, 1.0),
                        y_top_norm: (st.y_top as f32 / ph).clamp(0.0, 1.0),
                        y_bottom_norm: (st.y_bottom as f32 / ph).clamp(0.0, 1.0),
                        clef: "clef_G2".to_string(),
                        key_fifths: 0,
                        time_beats: active_time_sig.0,
                        time_beat_type: active_time_sig.1,
                    });
                }
            }
            for (v_idx, &present) in present_voices.iter().enumerate() {
                if !present {
                    voice_measure_cursor[v_idx] += consensus_m;
                }
            }
            prev_active = Some(present_voices);
        }
    }

    OmrMeasureMap { locations }
}

pub(crate) fn rasterize_single_page_number_from_pdf(
    pdf_bytes: &[u8],
    page_number: usize,
    target_dpi: u32,
    curved_scan_mode: bool,
) -> Result<RasterizedPage, String> {
    let pdf = Pdf::new(Arc::new(pdf_bytes.to_vec()))
        .map_err(|err| format!("Impossible d'ouvrir source.pdf : {err:?}"))?;
    let pages = pdf.pages();
    if page_number == 0 || page_number > pages.len() {
        return Err(format!(
            "Page {page_number} hors limites (PDF de {} page(s)).",
            pages.len()
        ));
    }
    let cache = RenderCache::new();
    let interpreter_settings = InterpreterSettings::default();
    let render_settings = RenderSettings::default();
    rasterize_single_pdf_page(
        &pages[page_number - 1],
        page_number,
        target_dpi,
        curved_scan_mode,
        &cache,
        &interpreter_settings,
        &render_settings,
    )
}

/// Extrait du PDF original pour l'éditeur de mesure : la mesure visée est **encadrée** (et
/// légèrement teintée) au milieu de son contexte — mesures voisines, portées du dessus et du
/// dessous, paroles — au lieu d'être découpée au ras de la portée.
/// Portée de la page correspondant à une mesure de la carte d'import : celle dont le haut est à
/// l'ordonnée enregistrée. Si la détection de cette page l'a manquée (portée chargée de nuances,
/// liaisons, lignes supplémentaires, surtout à basse résolution), elle est reconstituée d'après la
/// carte et insérée à sa place, plutôt que de prendre la portée voisine (un autre pupitre).
fn staff_index_for_location(
    staves: &mut Vec<DetectedStaff>,
    width: u32,
    height: u32,
    loc: &OmrMeasureLocation,
) -> usize {
    let h = (height as f32).max(1.0);
    let nearest = staves
        .iter()
        .enumerate()
        .map(|(i, s)| (i, (s.y_top as f32 / h - loc.y_top_norm).abs()))
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let staff_h = (loc.y_bottom_norm - loc.y_top_norm).abs().max(0.004);
    if let Some((i, d)) = nearest {
        if d <= 0.4 * staff_h {
            return i;
        }
    }
    let y_top = (loc.y_top_norm * h).round().max(0.0) as u32;
    let y_bottom = ((loc.y_bottom_norm * h).round() as u32).max(y_top + 8).min(height.saturating_sub(1));
    let (x_min, x_max) = nearest
        .and_then(|(i, _)| staves.get(i))
        .map(|s| (s.x_min, s.x_max))
        .unwrap_or((0, width.saturating_sub(1)));
    let line_ys = (0..5).map(|k| y_top + (y_bottom - y_top) * k / 4).collect();
    let rebuilt = DetectedStaff { x_min, x_max, y_top, y_bottom, line_ys };
    let pos = staves.iter().position(|s| s.y_top > y_top).unwrap_or(staves.len());
    staves.insert(pos, rebuilt);
    pos
}

fn render_measure_crop_data_url(
    gray: &[u8],
    width: u32,
    height: u32,
    staves: &[DetectedStaff],
    staff_idx: usize,
    x0: u32,
    x1: u32,
) -> Result<String, String> {
    let staff = staves
        .get(staff_idx)
        .ok_or_else(|| "Portée introuvable pour l'extrait.".to_string())?;
    let unit = staff.unit_size().max(10.0);

    // Contexte horizontal : environ une mesure de chaque côté (au moins 10 interlignes).
    let measure_w = x1.saturating_sub(x0).max(1);
    let pad_x = measure_w.max((10.0 * unit) as u32);
    let cx0 = x0.saturating_sub(pad_x);
    let cx1 = (x1 + pad_x).min(width).max(cx0 + 1);

    // Contexte vertical : portée voisine du dessus et du dessous (autres pupitres, paroles).
    let above = staff_idx
        .checked_sub(1)
        .and_then(|i| staves.get(i))
        .filter(|s| s.y_bottom < staff.y_top);
    let below = staves.get(staff_idx + 1).filter(|s| s.y_top > staff.y_bottom);
    let cy0 = match above {
        Some(s) => s.y_top.saturating_sub((1.5 * unit) as u32),
        None => staff.y_top.saturating_sub((5.0 * unit) as u32),
    }
    .min(height.saturating_sub(1));
    let cy1 = match below {
        Some(s) => s.y_bottom + (1.5 * unit) as u32,
        None => staff.y_bottom + (8.0 * unit) as u32,
    }
    .min(height)
    .max(cy0 + 1);

    let cw = cx1 - cx0;
    let ch = cy1 - cy0;
    let pw = width as usize;
    let mut rgb = RgbImage::new(cw, ch);
    for y in 0..ch {
        let src_row = ((cy0 + y) as usize) * pw;
        for x in 0..cw {
            let v = gray[src_row + ((cx0 + x) as usize)];
            rgb.put_pixel(x, y, Rgb([v, v, v]));
        }
    }

    // Cadre émeraude épais autour de la mesure visée (portée + marges), intérieur légèrement teinté.
    let margin = (0.9 * unit) as u32;
    let bx0 = x0.saturating_sub(cx0);
    let bx1 = x1.saturating_sub(cx0).min(cw - 1);
    let by0 = staff.y_top.saturating_sub(margin).saturating_sub(cy0);
    let by1 = (staff.y_bottom + margin).saturating_sub(cy0).min(ch - 1);
    let thickness = ((unit * 0.28).round() as u32).clamp(2, 8);
    let frame = [16u8, 185, 129];
    let tint = [16.0f32, 185.0, 129.0];
    for y in by0..=by1 {
        for x in bx0..=bx1 {
            let on_border = x < bx0 + thickness
                || x + thickness > bx1
                || y < by0 + thickness
                || y + thickness > by1;
            let px = rgb.get_pixel_mut(x, y);
            if on_border {
                *px = Rgb(frame);
            } else {
                for c in 0..3 {
                    px.0[c] = (px.0[c] as f32 * 0.86 + tint[c] * 0.14).round() as u8;
                }
            }
        }
    }

    let max_w = 1400u32;
    let final_img = if cw > max_w {
        let new_h = ((ch as f32) * (max_w as f32 / cw as f32)).round().max(1.0) as u32;
        image::imageops::resize(&rgb, max_w, new_h, FilterType::Triangle)
    } else {
        rgb
    };

    let mut png_bytes = Vec::new();
    final_img
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|err| format!("Encodage PNG crop mesure : {err}"))?;
    Ok(format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(&png_bytes)
    ))
}

#[derive(Clone, Copy)]
enum ContrastVariant {
    Normal,
    FaintBoost,
    HeavyClean,
    AdaptiveStretch,
}

fn apply_contrast_variant(buf: &mut [u8], w: usize, h: usize, variant: ContrastVariant) {
    match variant {
        ContrastVariant::Normal => {}
        ContrastVariant::FaintBoost => {
            // Renforce les traits pâles : dilatation légère 3x3 sur pixels sombres + gamma > 1.
            let src = buf.to_vec();
            for y in 1..h.saturating_sub(1) {
                for x in 1..w.saturating_sub(1) {
                    let mut m = src[y * w + x];
                    m = m
                        .min(src[(y - 1) * w + x])
                        .min(src[(y + 1) * w + x])
                        .min(src[y * w + x - 1])
                        .min(src[y * w + x + 1]);
                    let center = src[y * w + x];
                    let blended = ((center as u16 * 2 + m as u16 * 3) / 5) as u8;
                    let norm = (blended as f32) / 255.0;
                    buf[y * w + x] = (norm.powf(1.45) * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        ContrastVariant::HeavyClean => {
            // Éclaircit l'encre baveuse / scans trop sombres pour mieux séparer têtes & lignes.
            for px in buf.iter_mut() {
                let norm = (*px as f32) / 255.0;
                *px = (norm.powf(0.68) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
        ContrastVariant::AdaptiveStretch => {
            // Étire le contraste local entre le 2e et 95e percentile.
            for px in buf.iter_mut() {
                let v = *px as f32;
                let stretched = ((v - 35.0) / 195.0 * 255.0).clamp(0.0, 255.0);
                *px = stretched.round() as u8;
            }
        }
    }
}

/// Construit une bande zoomée haute résolution `[en-tête clef+armure] + [mesure cible]`
/// afin que le Transformer `homr` consacre ses `1280 px` horizontaux à 1 seule mesure
/// (résolution 3× à 4× supérieure à une lecture sur portée entière).
#[allow(clippy::too_many_arguments)]
fn prepare_zoomed_measure_strip_tensor(
    page_gray: &[u8],
    page_width: u32,
    page_height: u32,
    staves: &[DetectedStaff],
    staff_idx: usize,
    measure_x0: u32,
    measure_x1: u32,
    key_fifths: i8,
    mask_lyrics_tight: bool,
    contrast: ContrastVariant,
) -> (Vec<f32>, StaffCanvasTransform, u32) {
    let staff = &staves[staff_idx];
    let unit = staff.unit_size().max(10.0);
    let (_, mut y_min, _, mut y_max) =
        compute_staff_crop_bounds(page_gray, page_width, page_height, staves, staff_idx);

    if mask_lyrics_tight {
        let tight_top = staff.y_top.saturating_sub((1.95 * unit).round() as u32);
        let tight_bot = (staff.y_bottom + (1.95 * unit).round() as u32).min(page_height);
        y_min = y_min.max(tight_top);
        y_max = y_max.min(tight_bot).max(y_min + 16);
    }

    let header_u = 4.2 + (key_fifths.unsigned_abs() as f32) * 1.15;
    let hdr_x0 = staff.x_min.saturating_sub(1);
    let hdr_x1 = (staff.x_min + (header_u * unit).round() as u32)
        .min(measure_x0)
        .min(page_width);
    let hdr_w = hdr_x1.saturating_sub(hdr_x0);

    let m_x0 = measure_x0.min(page_width.saturating_sub(1));
    let m_x1 = (measure_x1 + (0.6 * unit).round() as u32)
        .min(page_width)
        .max(m_x0 + 1);
    let m_w = m_x1 - m_x0;

    let include_header = hdr_w >= (2.5 * unit) as u32 && m_x0 > hdr_x1 + (0.4 * unit) as u32;
    let total_w = (if include_header { hdr_w } else { 0 }) + m_w;
    let crop_h = y_max.saturating_sub(y_min).max(1);

    let mut strip = vec![255u8; (total_w as usize) * (crop_h as usize)];
    let pw = page_width as usize;
    let tw = total_w as usize;

    let copy_rect = |dst: &mut [u8], src_x_start: u32, rect_w: u32, dst_x_off: u32| {
        for cy in 0..crop_h {
            let src_y = y_min + cy;
            let src_row = (src_y as usize) * pw;
            let dst_row = (cy as usize) * tw;
            let is_outside_staff = src_y + 2 < staff.y_top || src_y > staff.y_bottom + 2;
            for cx in 0..rect_w {
                if dst_x_off == 0 && is_outside_staff && cx <= 6 {
                    continue;
                }
                let sx = (src_x_start + cx) as usize;
                if sx < pw {
                    dst[dst_row + ((dst_x_off + cx) as usize)] = page_gray[src_row + sx];
                }
            }
        }
    };

    let measure_dst_x0 = if include_header {
        copy_rect(&mut strip, hdr_x0, hdr_w, 0);
        copy_rect(&mut strip, m_x0, m_w, hdr_w);
        hdr_w
    } else {
        copy_rect(&mut strip, m_x0, m_w, 0);
        0
    };

    apply_contrast_variant(&mut strip, tw, crop_h as usize, contrast);

    let tr_ratio = 256.0_f32 / 1280.0_f32;
    let crop_ratio = (crop_h as f32) / (total_w as f32);
    let (new_w, new_h) = if crop_ratio > tr_ratio {
        (
            ((total_w as f32 / crop_h as f32) * 256.0)
                .round()
                .clamp(1.0, 1280.0),
            256.0_f32,
        )
    } else {
        (
            1280.0_f32,
            ((crop_h as f32 / total_w as f32) * 1280.0)
                .round()
                .clamp(1.0, 256.0),
        )
    };
    let y_offset = ((256.0 - new_h) / 2.0).floor();
    let xform = StaffCanvasTransform {
        src_x0: m_x0.saturating_sub(measure_dst_x0),
        src_y0: y_min,
        scale_x: (total_w as f32) / new_w,
        scale_y: (crop_h as f32) / new_h,
        y_offset,
    };

    let tensor = prepare_staff_tensor(&strip, total_w, crop_h, 0, 0, total_w, crop_h);
    (tensor, xform, measure_dst_x0)
}

fn slice_nth_measure_symbols(symbols: &[DecodedSymbol], target_m_idx: usize) -> Vec<DecodedSymbol> {
    let mut saw_timed = false;
    let mut cur_slice: Vec<DecodedSymbol> = Vec::new();
    let mut all_slices: Vec<Vec<DecodedSymbol>> = Vec::new();

    for sym in symbols {
        let tok = sym.rhythm.as_str();
        if tok.starts_with("clef_")
            || tok.starts_with("keySignature_")
            || tok.starts_with("timeSignature_")
        {
            continue;
        }
        if tok.contains("barline") || tok.contains("repeat") {
            if saw_timed {
                all_slices.push(std::mem::take(&mut cur_slice));
                saw_timed = false;
            }
            continue;
        }
        if tok.starts_with("note_") || tok.starts_with("rest_") {
            saw_timed = true;
        }
        cur_slice.push(sym.clone());
    }
    if saw_timed {
        all_slices.push(cur_slice);
    }

    all_slices
        .get(target_m_idx)
        .cloned()
        .or_else(|| all_slices.last().cloned())
        .unwrap_or_default()
}

fn extract_attributes_at_measure(
    symbols: &[DecodedSymbol],
    target_m_idx: usize,
    fallback_clef: &str,
    fallback_key: i8,
    fallback_time: (u8, u8),
) -> (String, i8, (u8, u8)) {
    let mut cur_clef = fallback_clef.to_string();
    let mut cur_key: Option<i8> = None;
    let mut cur_time = fallback_time;
    let mut cur_m = 0usize;
    let mut saw_timed = false;
    let mut saw_any_barline_or_note = false;
    let mut pending_denom: Option<u8> = None;
    let mut measure_ticks: u32 = 0;
    let mut in_chord = false;

    for sym in symbols {
        let tok = sym.rhythm.as_str();
        if tok == "chord" {
            in_chord = true;
            continue;
        }
        if tok.starts_with("clef_") {
            cur_clef = tok.to_string();
            continue;
        }
        if let Some(k_str) = tok.strip_prefix("keySignature_") {
            if let Ok(k) = k_str.parse::<i8>() {
                cur_key = Some(k.clamp(-7, 7));
            }
            continue;
        }
        if let Some(d_str) = tok.strip_prefix("timeSignature/") {
            if let Ok(d) = d_str.parse::<u8>() {
                if matches!(d, 1 | 2 | 4 | 8 | 16) {
                    pending_denom = Some(d);
                    cur_time = (if d == 8 { 6 } else { 4 }, d);
                }
            }
            continue;
        }
        if tok.contains("barline") || tok.contains("repeat") {
            if saw_timed {
                if let Some(denom) = pending_denom.take() {
                    let beat_t = 192 / (denom.max(1) as u32);
                    if beat_t > 0 && measure_ticks > 0 && measure_ticks % beat_t == 0 {
                        let b = (measure_ticks / beat_t) as u8;
                        if (denom == 8 && matches!(b, 3 | 6 | 9 | 12))
                            || (denom != 8 && matches!(b, 2 | 3 | 4 | 6))
                        {
                            cur_time = (b, denom);
                        }
                    }
                }
                if cur_m == target_m_idx {
                    break;
                }
                cur_m += 1;
                saw_timed = false;
                measure_ticks = 0;
            }
            saw_any_barline_or_note = true;
            continue;
        }
        if tok.starts_with("note_") || tok.starts_with("rest_") {
            if !in_chord {
                let exp_t = ((cur_time.0 as u32) * 192 / (cur_time.1.max(1) as u32)).max(48);
                measure_ticks += symbol_duration_ticks(tok, exp_t);
            }
            in_chord = false;
            saw_timed = true;
            saw_any_barline_or_note = true;
        }
    }

    if saw_timed {
        if let Some(denom) = pending_denom.take() {
            let beat_t = 192 / (denom.max(1) as u32);
            if beat_t > 0 && measure_ticks > 0 && measure_ticks % beat_t == 0 {
                let b = (measure_ticks / beat_t) as u8;
                if (denom == 8 && matches!(b, 3 | 6 | 9 | 12))
                    || (denom != 8 && matches!(b, 2 | 3 | 4 | 6))
                {
                    cur_time = (b, denom);
                }
            }
        }
    }

    let resolved_key = if saw_any_barline_or_note {
        cur_key.unwrap_or(0)
    } else {
        cur_key.unwrap_or(fallback_key)
    };
    (cur_clef, resolved_key, cur_time)
}

fn summarize_editable_events(events: &[EditableMeasureEvent]) -> String {
    if events.is_empty() {
        return "Mesure vide".to_string();
    }
    events
        .iter()
        .map(|ev| {
            let dur_glyph = match ev.note_type.as_str() {
                "whole" => "1",
                "half" => "2",
                "quarter" => "4",
                "eighth" => "8",
                "16th" => "16",
                _ => "32",
            };
            let dot = if ev.dots > 0 { "." } else { "" };
            let tup = match (ev.tuplet_actual, ev.tuplet_normal) {
                (Some(3), Some(2)) => "³".to_string(),
                (Some(a), Some(n)) if a > 0 && n > 0 && a != n => format!("({a}:{n})"),
                _ => String::new(),
            };
            if ev.is_rest {
                format!("Silence({dur_glyph}{dot}{tup})")
            } else {
                let alt = match ev.alter {
                    2 => "##",
                    1 => "#",
                    -1 => "b",
                    -2 => "bb",
                    _ => "",
                };
                let ch = if ev.is_chord { "+" } else { "" };
                format!("{ch}{}{alt}{}({dur_glyph}{dot}{tup})", ev.step, ev.octave)
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn count_part_measures_in_musicxml(musicxml: &str, part_id: &str) -> usize {
    let needle = format!("<part id=\"{part_id}\"");
    let Some(start) = musicxml.find(&needle) else {
        return 0;
    };
    let rest = &musicxml[start..];
    let body = rest.split("</part>").next().unwrap_or(rest);
    body.matches("<measure ").count()
}

/// Résout la localisation `(page, staff, measure_in_staff)` d'une mesure dans `omr_map` :
/// 1. Correspondance exacte `(part_id, measure_number)` en priorité.
/// 2. Repli ancré en fin/proportionnel si l'archive `.choral` est ancienne (sans `omr_map.json`)
///    et que la carte reconstruite présente un léger décalage de ±1–2 mesures (ex. mesure 67/67
///    ancrée sur la dernière mesure du PDF).
fn resolve_measure_location_in_map(
    omr_map: &OmrMeasureMap,
    part_id: &str,
    measure_number: usize,
    total_xml_measures: usize,
) -> Option<(OmrMeasureLocation, bool)> {
    if let Some(exact) = omr_map
        .locations
        .iter()
        .find(|l| l.part_id == part_id && l.measure_number == measure_number)
    {
        return Some((exact.clone(), false));
    }

    let mut part_locs: Vec<&OmrMeasureLocation> = omr_map
        .locations
        .iter()
        .filter(|l| l.part_id == part_id)
        .collect();
    if part_locs.is_empty() {
        return None;
    }
    part_locs.sort_by_key(|l| l.measure_number);

    if total_xml_measures > 0 && measure_number >= total_xml_measures {
        return Some(((*part_locs.last().unwrap()).clone(), true));
    }
    if measure_number <= 1 {
        return Some((part_locs[0].clone(), true));
    }

    let denom = total_xml_measures.max(measure_number).max(1);
    let idx = ((measure_number - 1) * part_locs.len() / denom).min(part_locs.len() - 1);
    Some((part_locs[idx].clone(), true))
}

/// Ré-analyse localement une seule mesure pointée par l'utilisateur à très haute résolution
/// (`500 DPI`) via 4 passes multi-paramètres (zoom mesure + portée entière + masquage paroles
/// + contraste adaptatif), et retourne le crop PDF haute définition ainsi que les meilleurs
/// candidats classés par consensus et cohérence rythmique.
pub fn reanalyze_measure_in_project(
    project_path: &Path,
    data_dir: &Path,
    part_id: &str,
    measure_number: usize,
    options: &OmrReanalyzeOptions,
) -> Result<OmrReanalyzeMeasureResult, String> {
    let started = Instant::now();
    let payload = load_project(project_path)?;
    let ctx = extract_editable_measure_from_musicxml(&payload.musicxml, part_id, measure_number)?;
    let time_sig = (ctx.time_beats, ctx.time_beat_type);
    let total_xml_measures = count_part_measures_in_musicxml(&payload.musicxml, part_id);

    let make_manual_only_result =
        |warnings: Vec<String>, page_number: Option<usize>| OmrReanalyzeMeasureResult {
            part_id: part_id.to_string(),
            measure_number,
            page_number,
            clef: ctx.clef_token.clone(),
            key_fifths: ctx.key_fifths,
            time_beats: ctx.time_beats,
            time_beat_type: ctx.time_beat_type,
            detected_clef: None,
            detected_key_fifths: None,
            detected_time_beats: None,
            detected_time_beat_type: None,
            crop_image_data_url: None,
            current_events: ctx.events.clone(),
            candidates: Vec::new(),
            elapsed_ms: started.elapsed().as_millis() as u64,
            warnings,
        };

    let mut warnings = Vec::new();
    let Some(pdf_bytes) = read_project_source_pdf(project_path)? else {
        warnings.push(
            "Aucun PDF source n'est embarqué dans cette partition : seule l'édition manuelle est disponible."
                .to_string(),
        );
        return Ok(make_manual_only_result(warnings, None));
    };

    let settings = load_omr_settings(data_dir);

    // Mode ouverture rapide (édition manuelle prioritaire) : renvoie instantanément les notes
    // actuelles et, si `omr_map.json` existe déjà, un aperçu rapide de la mesure PDF sans lancer l'IA.
    if options.skip_ai {
        let mut quick_crop: Option<String> = None;
        let mut quick_page: Option<usize> = None;
        if let Ok(Some(omr_map)) = read_project_omr_map(project_path) {
            if let Some((loc, _)) =
                resolve_measure_location_in_map(&omr_map, part_id, measure_number, total_xml_measures)
            {
                quick_page = Some(loc.page_number);
                if let Ok(page_fast) = rasterize_single_page_number_from_pdf(
                    &pdf_bytes,
                    loc.page_number,
                    180,
                    settings.curved_scan_mode,
                ) {
                    let mut page_fast = page_fast;
                    if !page_fast.staves.is_empty() {
                        let s_idx = staff_index_for_location(
                            &mut page_fast.staves,
                            page_fast.width,
                            page_fast.height,
                            &loc,
                        );
                        let mx0 = (loc.x0_norm * page_fast.width as f32)
                            .round()
                            .clamp(0.0, (page_fast.width.saturating_sub(1)) as f32)
                            as u32;
                        let mx1 = (loc.x1_norm * page_fast.width as f32)
                            .round()
                            .clamp((mx0 + 16) as f32, page_fast.width as f32)
                            as u32;
                        quick_crop = render_measure_crop_data_url(
                            &page_fast.gray,
                            page_fast.width,
                            page_fast.height,
                            &page_fast.staves,
                            s_idx,
                            mx0,
                            mx1,
                        )
                        .ok();
                    }
                }
            }
        }
        return Ok(OmrReanalyzeMeasureResult {
            part_id: part_id.to_string(),
            measure_number,
            page_number: quick_page,
            clef: ctx.clef_token,
            key_fifths: ctx.key_fifths,
            time_beats: ctx.time_beats,
            time_beat_type: ctx.time_beat_type,
            detected_clef: None,
            detected_key_fifths: None,
            detected_time_beats: None,
            detected_time_beat_type: None,
            crop_image_data_url: quick_crop,
            current_events: ctx.events,
            candidates: Vec::new(),
            elapsed_ms: started.elapsed().as_millis() as u64,
            warnings,
        });
    }

    let (models_dir, _) = resolve_models_dir_for_profile(data_dir, settings.model_profile);
    if !has_valid_homr_weights(&models_dir) {
        warnings.push(
            "Les modèles ONNX OMR ne sont pas installés : édition manuelle disponible."
                .to_string(),
        );
        return Ok(make_manual_only_result(warnings, None));
    }

    // 1. Résout la localisation exacte `(page, staff, measure_in_staff)` via `omr_map.json`
    //    (ou la reconstruit automatiquement pour les `.choral` plus anciens, en testant le mode
    //    alternatif si le compte de mesures diverge du MusicXML).
    let mut effective_curved_mode = settings.curved_scan_mode;
    let omr_map = match read_project_omr_map(project_path)? {
        Some(m) if !m.locations.is_empty() => m,
        _ => {
            let quick_pages = rasterize_and_analyze_pdf_bytes_with_options(
                &pdf_bytes,
                260,
                4,
                effective_curved_mode,
                &mut |_| {},
            )?;
            let mut best_map = build_omr_measure_map_from_pages(&quick_pages, &payload.meta.parts);
            let best_cnt = best_map
                .locations
                .iter()
                .filter(|l| l.part_id == part_id)
                .count();
            if total_xml_measures > 0 && best_cnt != total_xml_measures {
                let alt_mode = !effective_curved_mode;
                if let Ok(alt_pages) = rasterize_and_analyze_pdf_bytes_with_options(
                    &pdf_bytes,
                    260,
                    4,
                    alt_mode,
                    &mut |_| {},
                ) {
                    let alt_map = build_omr_measure_map_from_pages(&alt_pages, &payload.meta.parts);
                    let alt_cnt = alt_map
                        .locations
                        .iter()
                        .filter(|l| l.part_id == part_id)
                        .count();
                    let best_diff = best_cnt.abs_diff(total_xml_measures);
                    let alt_diff = alt_cnt.abs_diff(total_xml_measures);
                    if alt_cnt > 0 && alt_diff < best_diff {
                        best_map = alt_map;
                        effective_curved_mode = alt_mode;
                    }
                }
            }
            best_map
        }
    };

    let Some((loc, is_approx)) =
        resolve_measure_location_in_map(&omr_map, part_id, measure_number, total_xml_measures)
    else {
        warnings.push(format!(
            "Impossible de localiser la mesure {measure_number} ({part_id}) dans le PDF source : édition manuelle disponible."
        ));
        return Ok(make_manual_only_result(warnings, None));
    };
    if is_approx {
        warnings.push(
            "Localisation ajustée sur le PDF source (archive sans carte des mesures) — vérifiez l'aperçu PDF ci-dessous."
                .to_string(),
        );
    }

    // 2. Super-résolution ciblée : rastérise UNIQUEMENT cette page à 500 DPI (+ deskew/dewarp).
    let mut page500 = rasterize_single_page_number_from_pdf(
        &pdf_bytes,
        loc.page_number,
        500,
        effective_curved_mode,
    )?;
    if page500.staves.is_empty() {
        if let Ok(alt_page) = rasterize_single_page_number_from_pdf(
            &pdf_bytes,
            loc.page_number,
            500,
            !effective_curved_mode,
        ) {
            if !alt_page.staves.is_empty() {
                page500 = alt_page;
            }
        }
    }
    if page500.staves.is_empty() {
        warnings.push(format!(
            "Aucune portée détectée sur la page {} à 500 DPI : édition manuelle disponible.",
            loc.page_number
        ));
        return Ok(make_manual_only_result(warnings, Some(loc.page_number)));
    }

    // Retrouve la portée correspondante (ordonnée enregistrée à l'import).
    let staff_idx = staff_index_for_location(&mut page500.staves, page500.width, page500.height, &loc);
    let staff = &page500.staves[staff_idx];

    // Détermine les bornes horizontales exactes `[mx0 .. mx1]` de la mesure à 500 DPI.
    let pix_bars_500 =
        detect_internal_barlines_on_staff(&page500.gray, page500.width, page500.height, staff);
    let (mx0, mx1) = if pix_bars_500.len() + 1 == loc.total_measures_in_staff
        && loc.measure_in_staff < loc.total_measures_in_staff
    {
        let b0 = if loc.measure_in_staff == 0 {
            staff.x_min
        } else {
            pix_bars_500[loc.measure_in_staff - 1]
        };
        let b1 = if loc.measure_in_staff + 1 == loc.total_measures_in_staff {
            staff.x_max
        } else {
            pix_bars_500[loc.measure_in_staff]
        };
        (b0, b1)
    } else {
        let x0 = (loc.x0_norm * page500.width as f32).round() as u32;
        let x1 = (loc.x1_norm * page500.width as f32).round() as u32;
        (x0.max(staff.x_min), x1.min(staff.x_max).max(x0 + 20))
    };

    let crop_image_data_url =
        render_measure_crop_data_url(
            &page500.gray,
            page500.width,
            page500.height,
            &page500.staves,
            staff_idx,
            mx0,
            mx1,
        )
            .ok();

    // 3. Prépare 4 passes complémentaires à 500 DPI :
    //    - Passe A : Zoom mesure 500 DPI + en-tête clef/armure (3× plus de pixels/note dans le Transformer)
    //    - Passe B : Portée complète 500 DPI + alignement pixel haute résolution
    //    - Passe C : Zoom mesure 500 DPI avec masquage serré paroles/nuances + contraste ciblé
    //    - Passe D : Contraste alternatif (scan pâle ou encre épaisse)
    let primary_contrast = if options.faint_scan {
        ContrastVariant::FaintBoost
    } else if options.heavy_ink {
        ContrastVariant::HeavyClean
    } else {
        ContrastVariant::Normal
    };
    let secondary_contrast = if options.faint_scan {
        ContrastVariant::AdaptiveStretch
    } else if options.heavy_ink {
        ContrastVariant::AdaptiveStretch
    } else {
        ContrastVariant::FaintBoost
    };

    let header_key_hint = if options.reanalyze_attributes {
        6
    } else {
        ctx.key_fifths
    };

    let (t_zoom_a, _, _) = prepare_zoomed_measure_strip_tensor(
        &page500.gray,
        page500.width,
        page500.height,
        &page500.staves,
        staff_idx,
        mx0,
        mx1,
        header_key_hint,
        options.mask_lyrics,
        primary_contrast,
    );
    let (t_full_b, xf_full_b) = prepare_clean_staff_tensor(
        &page500.gray,
        page500.width,
        page500.height,
        &page500.staves,
        staff_idx,
    );
    let (t_zoom_c, _, _) = prepare_zoomed_measure_strip_tensor(
        &page500.gray,
        page500.width,
        page500.height,
        &page500.staves,
        staff_idx,
        mx0,
        mx1,
        header_key_hint,
        true, // masquage serré paroles/nuances
        if options.heavy_ink {
            ContrastVariant::HeavyClean
        } else {
            ContrastVariant::AdaptiveStretch
        },
    );
    let (t_zoom_d, _, _) = prepare_zoomed_measure_strip_tensor(
        &page500.gray,
        page500.width,
        page500.height,
        &page500.staves,
        staff_idx,
        mx0,
        mx1,
        header_key_hint,
        options.mask_lyrics,
        secondary_contrast,
    );

    struct PassJob {
        label: &'static str,
        strategy: &'static str,
        tensor: Vec<f32>,
        is_full_staff: bool,
        base_weight: u32,
    }

    let passes = vec![
        PassJob {
            label: "Zoom mesure 500 DPI",
            strategy: "zoom_500dpi_header",
            tensor: t_zoom_a,
            is_full_staff: false,
            base_weight: if options.include_staff_context { 24 } else { 32 },
        },
        PassJob {
            label: "Portée complète 500 DPI + pixels",
            strategy: "full_staff_500dpi_pixel",
            tensor: t_full_b,
            is_full_staff: true,
            base_weight: if options.include_staff_context { 36 } else { 28 },
        },
        PassJob {
            label: "Masquage paroles + contraste adaptatif",
            strategy: "zoom_500dpi_masked_contrast",
            tensor: t_zoom_c,
            is_full_staff: false,
            base_weight: if options.mask_lyrics { 34 } else { 24 },
        },
        PassJob {
            label: "Contraste renforcé (scan pâle / net)",
            strategy: "zoom_500dpi_alt_contrast",
            tensor: t_zoom_d,
            is_full_staff: false,
            base_weight: if options.faint_scan || options.heavy_ink { 32 } else { 20 },
        },
    ];

    // Exécute les 4 passes en parallèle (jusqu'à 4 workers × 1 thread = ~1.2–1.8 s au total).
    let n_passes = passes.len();
    let pass_outputs: Mutex<Vec<Option<Vec<DecodedSymbol>>>> =
        Mutex::new((0..n_passes).map(|_| None).collect());
    let first_err: Mutex<Option<String>> = Mutex::new(None);
    let models_dir_ref = &models_dir;

    std::thread::scope(|scope| {
        for (idx, job) in passes.iter().enumerate() {
            let tensor = job.tensor.clone();
            let pass_outputs = &pass_outputs;
            let first_err = &first_err;
            scope.spawn(move || {
                let mut session = match HomrOnnxSession::load_with_threads(models_dir_ref, 1) {
                    Ok(s) => s,
                    Err(e) => {
                        if let Ok(mut g) = first_err.lock() {
                            if g.is_none() {
                                *g = Some(e);
                            }
                        }
                        return;
                    }
                };
                match session.predict_staff(tensor) {
                    Ok(dec) => {
                        if let Ok(mut slots) = pass_outputs.lock() {
                            slots[idx] = Some(dec);
                        }
                    }
                    Err(e) => {
                        if let Ok(mut g) = first_err.lock() {
                            if g.is_none() {
                                *g = Some(e);
                            }
                        }
                    }
                }
            });
        }
    });

    if let Some(err) = first_err.into_inner().unwrap_or(None) {
        return Err(err);
    }

    let raw_outs = pass_outputs.into_inner().unwrap_or_default();

    // 4. Normalise chaque passe (en ré-inférant clef/armure/chiffrage si demandé), vote par consensus et déduplique.
    struct ScoredCandidate {
        label: String,
        strategy: String,
        events: Vec<EditableMeasureEvent>,
        eff_clef: String,
        eff_key_fifths: i8,
        eff_time_sig: (u8, u8),
        score: u32,
        votes: usize,
        exact_rhythm: bool,
    }

    let mut grouped: Vec<ScoredCandidate> = Vec::new();

    for (idx, maybe_dec) in raw_outs.into_iter().enumerate() {
        let Some(mut dec) = maybe_dec else { continue };
        let job = &passes[idx];

        let (eff_clef, eff_key_fifths, eff_time_sig) = if options.reanalyze_attributes {
            let target_idx = if job.is_full_staff {
                loc.measure_in_staff
            } else {
                usize::MAX
            };
            extract_attributes_at_measure(
                &dec,
                target_idx,
                &ctx.clef_token,
                ctx.key_fifths,
                time_sig,
            )
        } else {
            (ctx.clef_token.clone(), ctx.key_fifths, time_sig)
        };
        let eff_expected_ticks =
            ((eff_time_sig.0 as u32) * 192 / (eff_time_sig.1.max(1) as u32)).max(48);

        let measure_syms = if job.is_full_staff {
            if !options.reanalyze_attributes {
                // Injecte la clef & armure connues en tête puis applique la correction pixel 500 DPI.
                let hdr = extract_leading_header(&dec);
                if let Some(ci) = hdr.clef_idx {
                    dec[ci].rhythm = ctx.clef_token.clone();
                } else {
                    dec.insert(0, make_header_symbol(ctx.clef_token.clone()));
                }
                let hdr2 = extract_leading_header(&dec);
                let k_tok = format!("keySignature_{}", ctx.key_fifths);
                if let Some(ki) = hdr2.key_idx {
                    dec[ki].rhythm = k_tok;
                } else {
                    dec.insert(1.min(dec.len()), make_header_symbol(k_tok));
                }
            }
            verify_and_correct_note_pitches_from_pixels(
                &page500.gray,
                page500.width,
                page500.height,
                staff,
                &xf_full_b,
                &mut dec,
                eff_expected_ticks,
                if pix_bars_500.len() + 1 == loc.total_measures_in_staff {
                    Some(pix_bars_500.as_slice())
                } else {
                    None
                },
            );
            slice_nth_measure_symbols(&dec, loc.measure_in_staff)
        } else {
            // Sur une bande zoomée `[header + 1 mesure]`, on prend directement la mesure (la dernière si
            // une barre de séparation initiale a été émise).
            slice_nth_measure_symbols(&dec, usize::MAX)
        };

        let (events, naturally_exact) = convert_decoded_symbols_to_editable_measure(
            &measure_syms,
            &eff_clef,
            eff_key_fifths,
            eff_time_sig,
            options.force_monophonic,
        );
        let attr_bonus = if options.reanalyze_attributes && job.is_full_staff {
            10
        } else {
            0
        };
        let pass_score = job.base_weight + attr_bonus + if naturally_exact { 18 } else { 0 };

        if let Some(existing) = grouped.iter_mut().find(|g| {
            g.events == events
                && g.eff_clef == eff_clef
                && g.eff_key_fifths == eff_key_fifths
                && g.eff_time_sig == eff_time_sig
        }) {
            existing.votes += 1;
            existing.score += pass_score;
            existing.exact_rhythm |= naturally_exact;
        } else {
            grouped.push(ScoredCandidate {
                label: job.label.to_string(),
                strategy: job.strategy.to_string(),
                events,
                eff_clef,
                eff_key_fifths,
                eff_time_sig,
                score: pass_score,
                votes: 1,
                exact_rhythm: naturally_exact,
            });
        }
    }

    grouped.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| b.votes.cmp(&a.votes)));
    let max_possible_score: u32 = passes
        .iter()
        .map(|p| {
            p.base_weight
                + if options.reanalyze_attributes && p.is_full_staff {
                    10
                } else {
                    0
                }
                + 18
        })
        .sum::<u32>()
        .max(1);

    let (top_clef, top_key, top_beats, top_beat_type) = if options.reanalyze_attributes {
        if let Some(top) = grouped.first() {
            (
                Some(top.eff_clef.clone()),
                Some(top.eff_key_fifths),
                Some(top.eff_time_sig.0),
                Some(top.eff_time_sig.1),
            )
        } else {
            (None, None, None, None)
        }
    } else {
        (None, None, None, None)
    };

    let candidates: Vec<OmrReanalyzeCandidate> = grouped
        .into_iter()
        .take(4)
        .enumerate()
        .map(|(i, g)| {
            let conf = (((g.score as f32) / (max_possible_score as f32)) * 100.0)
                .round()
                .clamp(35.0, 99.0) as u8;
            let suffix = if g.votes > 1 {
                format!(" ({}/{} passes d'accord)", g.votes, n_passes)
            } else if g.exact_rhythm {
                " (rythme exact)".to_string()
            } else {
                String::new()
            };
            let base_summary = summarize_editable_events(&g.events);
            let summary = if options.reanalyze_attributes {
                let key_str = if g.eff_key_fifths > 0 {
                    format!("{}♯", g.eff_key_fifths)
                } else if g.eff_key_fifths < 0 {
                    format!("{}♭", g.eff_key_fifths.abs())
                } else {
                    "0 alt.".to_string()
                };
                format!(
                    "[{key_str} · {}/{}] {base_summary}",
                    g.eff_time_sig.0, g.eff_time_sig.1
                )
            } else {
                base_summary
            };
            OmrReanalyzeCandidate {
                id: format!("cand-{}", i + 1),
                label: format!("{}{suffix}", g.label),
                strategy: g.strategy,
                confidence_pct: conf,
                events: g.events,
                summary,
                detected_clef: if options.reanalyze_attributes {
                    Some(g.eff_clef)
                } else {
                    None
                },
                detected_key_fifths: if options.reanalyze_attributes {
                    Some(g.eff_key_fifths)
                } else {
                    None
                },
                detected_time_beats: if options.reanalyze_attributes {
                    Some(g.eff_time_sig.0)
                } else {
                    None
                },
                detected_time_beat_type: if options.reanalyze_attributes {
                    Some(g.eff_time_sig.1)
                } else {
                    None
                },
            }
        })
        .collect();

    Ok(OmrReanalyzeMeasureResult {
        part_id: part_id.to_string(),
        measure_number,
        page_number: Some(loc.page_number),
        clef: ctx.clef_token,
        key_fifths: ctx.key_fifths,
        time_beats: ctx.time_beats,
        time_beat_type: ctx.time_beat_type,
        detected_clef: top_clef,
        detected_key_fifths: top_key,
        detected_time_beats: top_beats,
        detected_time_beat_type: top_beat_type,
        crop_image_data_url,
        current_events: ctx.events,
        candidates,
        elapsed_ms: started.elapsed().as_millis() as u64,
        warnings,
    })
}

fn rasterize_single_pdf_page<'a>(
    page: &'a hayro::hayro_syntax::page::Page<'a>,
    page_num: usize,
    target_dpi: u32,
    curved_scan_mode: bool,
    cache: &RenderCache<'a>,
    interpreter_settings: &InterpreterSettings,
    render_settings: &RenderSettings,
) -> Result<RasterizedPage, String> {
    let (pt_w, pt_h) = page.render_dimensions();
    let target_scale = target_dpi as f32 / PDF_POINTS_PER_INCH;
    let max_dim = if target_dpi > 350 {
        6400.0
    } else {
        MAX_RASTER_DIM
    };
    let max_scale = (max_dim / pt_w.max(pt_h).max(1.0)).min(target_scale);
    let scale = max_scale.max(1.0);
    let effective_dpi = (scale * PDF_POINTS_PER_INCH).round() as u32;

    let pixmap = hayro::render(
        page,
        cache,
        interpreter_settings,
        render_settings,
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );

    let width = pixmap.width() as u32;
    let height = pixmap.height() as u32;
    let rgba_pixels = pixmap.data();

    let mut gray = Vec::with_capacity((width as usize) * (height as usize));
    for px in rgba_pixels {
        let luma = ((px.r as u32 * 77 + px.g as u32 * 150 + px.b as u32 * 29) >> 8) as u8;
        gray.push(luma);
    }

    let clean_digital_bg = is_uniform_clean_white_page(&gray);
    let apply_scan_norm = curved_scan_mode && !clean_digital_bg;

    if apply_scan_norm {
        normalize_scan_illumination(&mut gray, width as usize, height as usize);
    }

    let mut threshold = compute_otsu_threshold(&gray);
    if apply_scan_norm {
        // Après normalisation locale du fond papier vers ~255, un plancher à 185 préserve
        // les lignes de portée fines/pâles sur les photos de livrets.
        threshold = threshold.max(185);
    }
    if deskew_gray_page_if_needed(&mut gray, width as usize, height as usize, threshold) {
        threshold = compute_otsu_threshold(&gray);
        if apply_scan_norm {
            threshold = threshold.max(185);
        }
    }

    let mut staves = detect_five_line_staves(&gray, width as usize, height as usize, threshold);
    if curved_scan_mode {
        // Garde-fou anti-régression : exécute le redressement parabolique (jusqu'à 2 passes)
        // sur une copie et ne le valide que s'il conserve ou augmente le nombre de portées
        // détectées (ou améliore nettement leur netteté horizontale). Une partition numérique
        // déjà droite reste ainsi strictement intacte même si l'option scan gondolé est cochée.
        let baseline_score =
            staff_detection_quality_score(&gray, width as usize, height as usize, threshold, &staves);
        let mut cand_gray = gray.clone();
        let mut cand_threshold = threshold;
        let mut did_unwarp = false;
        for _ in 0..2 {
            if !unwarp_parabolic_scan_page(
                &mut cand_gray,
                width as usize,
                height as usize,
                cand_threshold,
            ) {
                break;
            }
            did_unwarp = true;
            cand_threshold = compute_otsu_threshold(&cand_gray);
            if apply_scan_norm {
                cand_threshold = cand_threshold.max(185);
            }
        }
        if did_unwarp {
            let cand_staves = detect_five_line_staves(
                &cand_gray,
                width as usize,
                height as usize,
                cand_threshold,
            );
            let cand_score = staff_detection_quality_score(
                &cand_gray,
                width as usize,
                height as usize,
                cand_threshold,
                &cand_staves,
            );
            let accept = cand_staves.len() > staves.len()
                || (cand_staves.len() == staves.len()
                    && (staves.len() < 4 || cand_score > baseline_score + 0.12));
            if accept {
                gray = cand_gray;
                threshold = cand_threshold;
                staves = cand_staves;
            }
        }
    }

    let systems =
        group_staves_into_systems(&gray, width as usize, height as usize, &staves, threshold);
    align_system_staff_horizontal_bounds(&mut staves, &systems, width);
    if straighten_systems_in_page(
        &mut gray,
        width as usize,
        height as usize,
        &mut staves,
        &systems,
        threshold,
        curved_scan_mode && !clean_digital_bg,
    ) {
        align_system_staff_horizontal_bounds(&mut staves, &systems, width);
    }
    let staff_labels = extract_staff_labels_from_pdf_page(page, &staves, width, height);
    let staff_time_sigs = extract_staff_time_sigs_from_pdf_page(page, &staves, width, height);
    let text_tokens = crate::lyrics::extract_page_text_tokens(page, width, height);
    let systems_detected = systems.len();
    let preview_data_url =
        render_preview_data_url(&gray, width, height, &staves, PREVIEW_MAX_WIDTH, true)?;

    Ok(RasterizedPage {
        page_number: page_num,
        width,
        height,
        dpi: effective_dpi,
        gray,
        staves,
        staff_labels,
        staff_time_sigs,
        text_tokens,
        systems,
        systems_detected,
        preview_data_url,
    })
}

/// Rastérise chaque page d'un PDF à `target_dpi` via `hayro` (parallélisé sur `worker_count`
/// threads indépendants), applique Otsu et détecte les portées 5 lignes & systèmes ouverts.
pub fn rasterize_and_analyze_pdf_bytes_configured<F>(
    pdf_bytes: &[u8],
    target_dpi: u32,
    worker_count: usize,
    on_progress: &mut F,
) -> Result<Vec<RasterizedPage>, String>
where
    F: FnMut(OmrProgressEvent),
{
    rasterize_and_analyze_pdf_bytes_with_options(
        pdf_bytes,
        target_dpi,
        worker_count,
        false,
        on_progress,
    )
}

/// Variante complète de rastérisation PDF avec option `curved_scan_mode` (normalisation locale
/// d'éclairage + redressement parabolique `y(x) = a·x² + b·x + c` pour scans/photos gondolés).
pub fn rasterize_and_analyze_pdf_bytes_with_options<F>(
    pdf_bytes: &[u8],
    target_dpi: u32,
    worker_count: usize,
    curved_scan_mode: bool,
    on_progress: &mut F,
) -> Result<Vec<RasterizedPage>, String>
where
    F: FnMut(OmrProgressEvent),
{
    let shared_bytes = Arc::new(pdf_bytes.to_vec());
    let probe_pdf = Pdf::new(Arc::clone(&shared_bytes))
        .map_err(|err| format!("Impossible d'analyser la structure PDF : {err:?}"))?;
    let total_pages = probe_pdf.pages().len();
    if total_pages == 0 {
        return Err("Le fichier PDF ne contient aucune page.".to_string());
    }

    let mode_tag = if curved_scan_mode {
        " · parabolique"
    } else {
        ""
    };
    let effective_workers = worker_count.max(1).min(total_pages);
    if effective_workers <= 1 {
        let pages = probe_pdf.pages();
        let cache = RenderCache::new();
        let interpreter_settings = InterpreterSettings::default();
        let render_settings = RenderSettings::default();
        let mut results = Vec::with_capacity(total_pages);

        for (idx, page) in pages.iter().enumerate() {
            let page_num = idx + 1;
            let base_percent = ((idx as f32 / total_pages as f32) * 40.0) as u8;
            on_progress(OmrProgressEvent {
                stage: "rasterizing".to_string(),
                page: page_num,
                total_pages,
                percent: base_percent.max(4),
                message: format!(
                    "Page {page_num}/{total_pages} — Rastérisation {target_dpi} DPI{mode_tag} (hayro)…"
                ),
            });

            let rasterized = rasterize_single_pdf_page(
                page,
                page_num,
                target_dpi,
                curved_scan_mode,
                &cache,
                &interpreter_settings,
                &render_settings,
            )?;

            on_progress(OmrProgressEvent {
                stage: "preprocessing".to_string(),
                page: page_num,
                total_pages,
                percent: (base_percent + (20 / total_pages.max(1)) as u8).min(40),
                message: format!(
                    "Page {page_num}/{total_pages} — {} portée(s) détectée(s) ({}×{})",
                    rasterized.staves.len(),
                    rasterized.width,
                    rasterized.height
                ),
            });

            results.push(rasterized);
        }
        return Ok(results);
    }

    drop(probe_pdf);
    on_progress(OmrProgressEvent {
        stage: "rasterizing".to_string(),
        page: 1,
        total_pages,
        percent: 4,
        message: format!(
            "Rastérisation {target_dpi} DPI{mode_tag} parallèle ({effective_workers} workers) de {total_pages} page(s)…"
        ),
    });

    let next_page = AtomicUsize::new(0);
    let completed_pages = AtomicUsize::new(0);
    let results_slot: Mutex<Vec<Option<RasterizedPage>>> =
        Mutex::new((0..total_pages).map(|_| None).collect());
    let first_err: Mutex<Option<String>> = Mutex::new(None);
    let (progress_tx, progress_rx) = std::sync::mpsc::channel::<OmrProgressEvent>();

    std::thread::scope(|scope| {
        for _ in 0..effective_workers {
            let bytes = Arc::clone(&shared_bytes);
            let tx = progress_tx.clone();
            let next_page = &next_page;
            let completed_pages = &completed_pages;
            let results_slot = &results_slot;
            let first_err = &first_err;
            scope.spawn(move || {
                let pdf = match Pdf::new(bytes) {
                    Ok(p) => p,
                    Err(err) => {
                        if let Ok(mut guard) = first_err.lock() {
                            if guard.is_none() {
                                *guard =
                                    Some(format!("Impossible d'analyser la structure PDF : {err:?}"));
                            }
                        }
                        return;
                    }
                };
                let pages = pdf.pages();
                let cache = RenderCache::new();
                let interpreter_settings = InterpreterSettings::default();
                let render_settings = RenderSettings::default();

                loop {
                    if let Ok(guard) = first_err.lock() {
                        if guard.is_some() {
                            break;
                        }
                    }
                    let idx = next_page.fetch_add(1, Ordering::Relaxed);
                    if idx >= total_pages {
                        break;
                    }
                    let page_num = idx + 1;
                    match rasterize_single_pdf_page(
                        &pages[idx],
                        page_num,
                        target_dpi,
                        curved_scan_mode,
                        &cache,
                        &interpreter_settings,
                        &render_settings,
                    ) {
                        Ok(rasterized) => {
                            let staves_count = rasterized.staves.len();
                            if let Ok(mut slots) = results_slot.lock() {
                                slots[idx] = Some(rasterized);
                            }
                            let done = completed_pages.fetch_add(1, Ordering::Relaxed) + 1;
                            let pct = ((done * 40) / total_pages.max(1)).clamp(6, 40) as u8;
                            let _ = tx.send(OmrProgressEvent {
                                stage: "preprocessing".to_string(),
                                page: page_num,
                                total_pages,
                                percent: pct,
                                message: format!(
                                    "Rastérisation parallèle ({effective_workers} workers{mode_tag}) — {done}/{total_pages} page(s), {staves_count} portée(s)"
                                ),
                            });
                        }
                        Err(err) => {
                            if let Ok(mut guard) = first_err.lock() {
                                if guard.is_none() {
                                    *guard = Some(err);
                                }
                            }
                            break;
                        }
                    }
                }
            });
        }
        drop(progress_tx);
        while let Ok(evt) = progress_rx.recv() {
            on_progress(evt);
        }
    });

    if let Some(err) = first_err.into_inner().unwrap_or(None) {
        return Err(err);
    }

    let raw_slots = results_slot
        .into_inner()
        .map_err(|_| "Erreur interne de synchronisation lors de la rastérisation PDF".to_string())?;
    let mut results = Vec::with_capacity(total_pages);
    for slot in raw_slots {
        match slot {
            Some(page) => results.push(page),
            None => return Err("Une page PDF n'a pas pu être rastérisée.".to_string()),
        }
    }
    Ok(results)
}

/// Rastérise chaque page d'un PDF à 300 DPI via `hayro` (100 % Rust pur),
/// applique une binarisation Otsu et détecte les portées 5 lignes & systèmes ouverts.
pub fn rasterize_and_analyze_pdf_bytes<F>(
    pdf_bytes: &[u8],
    on_progress: &mut F,
) -> Result<Vec<RasterizedPage>, String>
where
    F: FnMut(OmrProgressEvent),
{
    rasterize_and_analyze_pdf_bytes_configured(pdf_bytes, TARGET_OMR_DPI, 1, on_progress)
}

/// Seuil automatique d'Otsu pour séparer l'encre noire du fond papier.
fn compute_otsu_threshold(gray: &[u8]) -> u8 {
    if gray.is_empty() {
        return 180;
    }

    let mut hist = [0u64; 256];
    for &v in gray {
        hist[v as usize] += 1;
    }

    let total = gray.len() as f64;
    let mut sum_all = 0.0;
    for (i, &count) in hist.iter().enumerate() {
        sum_all += (i as f64) * (count as f64);
    }

    let mut sum_bg = 0.0;
    let mut weight_bg = 0.0;
    let mut best_var = -1.0;
    let mut best_threshold = 180u8;

    for (t, &count) in hist.iter().enumerate() {
        weight_bg += count as f64;
        if weight_bg == 0.0 {
            continue;
        }
        let weight_fg = total - weight_bg;
        if weight_fg == 0.0 {
            break;
        }

        sum_bg += (t as f64) * (count as f64);
        let mean_bg = sum_bg / weight_bg;
        let mean_fg = (sum_all - sum_bg) / weight_fg;
        let diff = mean_bg - mean_fg;
        let between_var = weight_bg * weight_fg * diff * diff;

        if between_var > best_var {
            best_var = between_var;
            best_threshold = t as u8;
        }
    }

    best_threshold.clamp(90, 225)
}

/// Estime et corrige automatiquement l'inclinaison d'une page scannée (`±0.12°` à `±4.0°`)
/// en maximisant la netteté de la projection horizontale des traits horizontaux fins (lignes de portée).
///
/// - Coût nul (aucune rotation) sur les PDF vectoriels droits (`|angle| < 0.12°`).
/// - Redresse les scans de livres inclinés (ex. pages paires de *Human* inclinées de 0.6°–1.5°)
///   afin que les 5 lignes de chaque portée restent parfaitement horizontales sur toute la largeur.
fn deskew_gray_page_if_needed(
    gray: &mut Vec<u8>,
    width: usize,
    height: usize,
    threshold: u8,
) -> bool {
    if width < 200 || height < 200 || gray.len() != width * height {
        return false;
    }

    // Collecte les pixels appartenant à des traits horizontaux fins (lignes de portée) dans la zone centrale.
    let x_lo = width / 12;
    let x_hi = width.saturating_sub(width / 12);
    let y_lo = height / 25;
    let y_hi = height.saturating_sub(height / 25);
    let cx = (width as f32) * 0.5;
    let cy = (height as f32) * 0.5;

    let collect_points = |step_x: usize, step_y: usize| -> Vec<(f32, f32)> {
        let mut pts = Vec::with_capacity(40_000);
        let clear_dy = (height / 500).clamp(3, 7);
        let mut y = y_lo.max(clear_dy);
        while y + clear_dy < y_hi {
            let row = y * width;
            let row_up = (y - clear_dy) * width;
            let row_dn = (y + clear_dy) * width;
            let mut x = x_lo;
            while x < x_hi {
                if gray[row + x] < threshold
                    && (gray[row_up + x] >= threshold || gray[row_dn + x] >= threshold)
                {
                    pts.push((x as f32 - cx, y as f32 - cy));
                }
                x += step_x;
            }
            y += step_y;
        }
        pts
    };

    let coarse_pts = collect_points(4, 2);
    if coarse_pts.len() < 400 || coarse_pts.len() > (width * height) / 16 {
        return false;
    }

    let proj_variance = |pts: &[(f32, f32)], angle_deg: f32| -> f64 {
        let slope = angle_deg.to_radians().tan();
        let pad = (width as f32 * 0.08).ceil() as i32;
        let bins = (height as i32 + 2 * pad) as usize;
        let mut hist = vec![0u32; bins];
        let offset = cy + pad as f32;
        for &(dx, dy) in pts {
            let yp = (dy - dx * slope + offset).round() as isize;
            if yp >= 0 && (yp as usize) < bins {
                hist[yp as usize] += 1;
            }
        }
        hist.iter().map(|&c| (c as f64) * (c as f64)).sum()
    };

    // Passe 1 : balayage grossier de -4.0° à +4.0° par pas de 0.25°.
    let zero_coarse = proj_variance(&coarse_pts, 0.0);
    let mut best_angle = 0.0_f32;
    let mut best_coarse = zero_coarse;
    for step in -16i32..=16 {
        let ang = (step as f32) * 0.25;
        let v = proj_variance(&coarse_pts, ang);
        if v > best_coarse {
            best_coarse = v;
            best_angle = ang;
        }
    }

    // Si l'optimum grossier est proche de 0° sans gain significatif, vérifie seulement autour de 0°.
    let fine_pts = collect_points(2, 1);
    let zero_fine = proj_variance(&fine_pts, 0.0);
    let mut best_fine_angle = best_angle;
    let mut best_fine = proj_variance(&fine_pts, best_angle);
    for step in -8i32..=8 {
        let ang = best_angle + (step as f32) * 0.04;
        let v = proj_variance(&fine_pts, ang);
        if v > best_fine {
            best_fine = v;
            best_fine_angle = ang;
        }
    }

    // Ne pivote que si l'inclinaison est réelle (>= 0.12°) et améliore nettement la netteté (>= +15 %).
    if best_fine_angle.abs() < 0.12 || best_fine < zero_fine * 1.15 {
        return false;
    }

    // Rotation bilinéaire autour du centre (pour un angle θ tel que y_ligne = y0 + x*tan(θ),
    // on échantillonne `(src_x, src_y) = R(+θ) * (dx, dy)` afin de ramener la ligne à l'horizontale).
    let rad = best_fine_angle.to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let mut rotated = vec![255u8; width * height];
    let w_max = (width - 1) as f32;
    let h_max = (height - 1) as f32;

    for y in 0..height {
        let dy = y as f32 - cy;
        let base_sx = cx - dy * sin_a;
        let base_sy = cy + dy * cos_a;
        let dst_row = y * width;
        for x in 0..width {
            let dx = x as f32 - cx;
            let sx = base_sx + dx * cos_a;
            let sy = base_sy + dx * sin_a;
            if sx < 0.0 || sy < 0.0 || sx >= w_max || sy >= h_max {
                continue;
            }
            let x0 = sx as usize;
            let y0 = sy as usize;
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let r0 = y0 * width;
            let r1 = r0 + width;
            let v00 = gray[r0 + x0] as f32;
            let v10 = gray[r0 + x0 + 1] as f32;
            let v01 = gray[r1 + x0] as f32;
            let v11 = gray[r1 + x0 + 1] as f32;
            let top = v00 + (v10 - v00) * fx;
            let bot = v01 + (v11 - v01) * fx;
            rotated[dst_row + x] = (top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8;
        }
    }

    *gray = rotated;
    true
}

/// Normalise localement l'éclairage d'une photo ou d'un scan gondolé (vignettage, ombres de reliure,
/// papier gris hétérogène) en divisant chaque pixel par une enveloppe lumineuse locale lissée.
///
/// Effet : le fond papier redevient uniformément blanc (`~255`) tandis que les lignes de portée et
/// têtes de notes conservent un contraste noir net, sans affecter les zones sombres de marge.
fn normalize_scan_illumination(gray: &mut [u8], width: usize, height: usize) {
    if width < 64 || height < 64 || gray.len() != width * height {
        return;
    }

    // 1. Sous-échantillonnage ×4 par maximum local (ignore naturellement les traits fins & têtes).
    const DS: usize = 4;
    let sw = (width + DS - 1) / DS;
    let sh = (height + DS - 1) / DS;
    let mut small = vec![0u8; sw * sh];

    for sy in 0..sh {
        let y0 = sy * DS;
        let y1 = (y0 + DS).min(height);
        for sx in 0..sw {
            let x0 = sx * DS;
            let x1 = (x0 + DS).min(width);
            let mut max_v = 0u8;
            for y in y0..y1 {
                let row = y * width;
                for x in x0..x1 {
                    let v = gray[row + x];
                    if v > max_v {
                        max_v = v;
                    }
                }
            }
            small[sy * sw + sx] = max_v;
        }
    }

    // 2. Dilatation séparable (maximum local) sur rayon ~48–72 px pleine résolution pour estimer
    //    le fond papier même sous des accords denses, clefs ou annotations au crayon.
    let rad = (sw / 36).clamp(6, 16);
    let mut tmp = vec![0u8; sw * sh];
    for sy in 0..sh {
        let row = sy * sw;
        for sx in 0..sw {
            let lo = sx.saturating_sub(rad);
            let hi = (sx + rad).min(sw - 1);
            let mut m = 0u8;
            for x in lo..=hi {
                let v = small[row + x];
                if v > m {
                    m = v;
                }
            }
            tmp[row + sx] = m;
        }
    }
    let mut bg = vec![0u8; sw * sh];
    for sx in 0..sw {
        for sy in 0..sh {
            let lo = sy.saturating_sub(rad);
            let hi = (sy + rad).min(sh - 1);
            let mut m = 0u8;
            for y in lo..=hi {
                let v = tmp[y * sw + sx];
                if v > m {
                    m = v;
                }
            }
            bg[sy * sw + sx] = m;
        }
    }

    // 3. Lissage séparable (box blur ×2) pour éviter toute marche d'escalier sur l'enveloppe.
    let blur_r = (rad / 2).max(2);
    for _ in 0..2 {
        for sy in 0..sh {
            let row = sy * sw;
            let mut acc: u32 = 0;
            let mut cnt: u32 = 0;
            for x in 0..=blur_r.min(sw - 1) {
                acc += bg[row + x] as u32;
                cnt += 1;
            }
            for sx in 0..sw {
                tmp[row + sx] = (acc / cnt.max(1)) as u8;
                if sx + blur_r + 1 < sw {
                    acc += bg[row + sx + blur_r + 1] as u32;
                    cnt += 1;
                }
                if sx >= blur_r {
                    acc = acc.saturating_sub(bg[row + sx - blur_r] as u32);
                    cnt = cnt.saturating_sub(1);
                }
            }
        }
        for sx in 0..sw {
            let mut acc: u32 = 0;
            let mut cnt: u32 = 0;
            for y in 0..=blur_r.min(sh - 1) {
                acc += tmp[y * sw + sx] as u32;
                cnt += 1;
            }
            for sy in 0..sh {
                bg[sy * sw + sx] = (acc / cnt.max(1)) as u8;
                if sy + blur_r + 1 < sh {
                    acc += tmp[(sy + blur_r + 1) * sw + sx] as u32;
                    cnt += 1;
                }
                if sy >= blur_r {
                    acc = acc.saturating_sub(tmp[(sy - blur_r) * sw + sx] as u32);
                    cnt = cnt.saturating_sub(1);
                }
            }
        }
    }

    // 4. Nettoyage préventif des fines bandes sombres de table/bord de scan collées au cadre (<= 2.2 %).
    let border_x = (width * 22 / 1000).clamp(4, 56);
    let border_y = (height * 22 / 1000).clamp(4, 56);

    // 5. Division locale + étirement propre du blanc papier (`ratio >= 0.88` -> 255).
    let sw_max = (sw - 1) as f32;
    let sh_max = (sh - 1) as f32;
    for y in 0..height {
        let fy_g = ((y as f32) / (DS as f32)).min(sh_max);
        let y0 = fy_g as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy_g - y0 as f32;
        let row = y * width;
        let bg_r0 = y0 * sw;
        let bg_r1 = y1 * sw;
        let near_tb = y < border_y || y + border_y >= height;

        for x in 0..width {
            let fx_g = ((x as f32) / (DS as f32)).min(sw_max);
            let x0 = fx_g as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = fx_g - x0 as f32;

            let b00 = bg[bg_r0 + x0] as f32;
            let b10 = bg[bg_r0 + x1] as f32;
            let b01 = bg[bg_r1 + x0] as f32;
            let b11 = bg[bg_r1 + x1] as f32;
            let top = b00 + (b10 - b00) * wx;
            let bot = b01 + (b11 - b01) * wx;
            let local_bg = (top + (bot - top) * wy).max(40.0);

            let raw = gray[row + x];
            let near_lr = x < border_x || x + border_x >= width;
            if (near_tb || near_lr) && raw < 120 && local_bg < 155.0 {
                gray[row + x] = 255;
                continue;
            }

            let ratio = (raw as f32) / local_bg;
            let linear = ((ratio - 0.12) / (0.91 - 0.12)).clamp(0.0, 1.0);
            // Gamma léger (> 1) pour renforcer les traits fins/pâles de portées photographiées
            // tout en gardant le fond papier (`ratio >= 0.91`) strictement blanc (255).
            let boosted = (linear.powf(1.45) * 255.0).clamp(0.0, 255.0);
            gray[row + x] = boosted.round() as u8;
        }
    }
}

fn solve_3x3_linear(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut pivot = col;
        let mut max_abs = a[col][col].abs();
        for r in (col + 1)..3 {
            let v = a[r][col].abs();
            if v > max_abs {
                max_abs = v;
                pivot = r;
            }
        }
        if max_abs < 1e-10 {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        let diag = a[col][col];
        for r in (col + 1)..3 {
            let factor = a[r][col] / diag;
            for c in col..3 {
                a[r][c] -= factor * a[col][c];
            }
            b[r] -= factor * b[col];
        }
    }
    let mut x = [0.0f64; 3];
    for r in (0..3).rev() {
        let mut rhs = b[r];
        for c in (r + 1)..3 {
            rhs -= a[r][c] * x[c];
        }
        x[r] = rhs / a[r][r];
    }
    Some(x)
}

/// Ajuste une parabole quadratique `y(u) = a·u² + b·u + c` par moindres carrés repondérés (IRLS / Huber)
/// robuste aux tranches bruitées par des paroles, accords denses ou annotations manuscrites.
fn fit_parabola_irls(points: &[(f32, f32)], huber_scale: f32) -> Option<(f32, f32, f32, usize)> {
    if points.len() < 4 {
        return None;
    }
    let mut weights = vec![1.0_f64; points.len()];
    let mut coeffs = [0.0_f64; 3];
    let scale = (huber_scale as f64).max(2.0);

    for _iter in 0..4 {
        let mut ata = [[0.0_f64; 3]; 3];
        let mut atb = [0.0_f64; 3];
        for (&(u_f, y_f), &w) in points.iter().zip(weights.iter()) {
            let u = u_f as f64;
            let y = y_f as f64;
            let basis = [u * u, u, 1.0];
            for r in 0..3 {
                for c in 0..3 {
                    ata[r][c] += w * basis[r] * basis[c];
                }
                atb[r] += w * basis[r] * y;
            }
        }
        // Légère régularisation de Tikhonov sur le terme quadratique pour éviter tout sur-ajustement
        // sur des portées courtes/indentées.
        ata[0][0] += 1e-4;
        ata[1][1] += 1e-5;
        coeffs = solve_3x3_linear(ata, atb)?;

        for (&(u_f, y_f), w_slot) in points.iter().zip(weights.iter_mut()) {
            let u = u_f as f64;
            let pred = coeffs[0] * u * u + coeffs[1] * u + coeffs[2];
            let err = (y_f as f64 - pred).abs();
            *w_slot = if err <= scale {
                1.0
            } else {
                (scale / err).powi(2)
            };
        }
    }

    let inliers = points
        .iter()
        .filter(|&&(u_f, y_f)| {
            let u = u_f as f64;
            let pred = coeffs[0] * u * u + coeffs[1] * u + coeffs[2];
            (y_f as f64 - pred).abs() <= scale * 1.4
        })
        .count();

    Some((coeffs[0] as f32, coeffs[1] as f32, coeffs[2] as f32, inliers))
}

/// Détecte les peignes de 5 lignes de portée à l'intérieur d'une bande verticale étroite `[sx0..sx1)`
/// (assez étroite pour qu'une portée fortement courbée y paraisse localement quasi horizontale).
/// Retourne `(y_center, unit_size)` pour chaque portée détectée dans cette tranche.
fn detect_local_staves_in_strip(
    gray: &[u8],
    width: usize,
    height: usize,
    sx0: usize,
    sx1: usize,
    threshold: u8,
) -> Vec<(f32, f32)> {
    let sw = sx1.saturating_sub(sx0);
    if sw < 24 || height < 64 {
        return Vec::new();
    }

    let mut row_ink = vec![0usize; height];
    for y in 0..height {
        let row = &gray[y * width + sx0..y * width + sx1];
        row_ink[y] = row.iter().filter(|&&px| px < threshold).count();
    }

    let min_pixels = ((sw as f32) * 0.42).round().max(12.0) as usize;
    let max_gap = (height as f32 / 55.0).clamp(24.0, 65.0);
    let max_thickness = (height / 90).clamp(4, 14);

    let mut candidates: Vec<f32> = Vec::new();
    let mut y = 0usize;
    while y < height {
        if row_ink[y] >= min_pixels {
            let start = y;
            let mut w_sum = 0usize;
            let mut w_tot = 0usize;
            while y < height && row_ink[y] >= min_pixels {
                w_sum += y * row_ink[y];
                w_tot += row_ink[y];
                y += 1;
            }
            if y - start <= max_thickness && w_tot > 0 {
                candidates.push(w_sum as f32 / w_tot as f32);
            }
        } else {
            y += 1;
        }
    }

    let mut out = Vec::new();
    let mut used = vec![false; candidates.len()];
    for i in 0..candidates.len() {
        if used[i] {
            continue;
        }
        let y0 = candidates[i];
        let mut matched: Option<[usize; 5]> = None;

        for j in (i + 1)..(i + 4).min(candidates.len()) {
            if used[j] {
                continue;
            }
            let gap = candidates[j] - y0;
            if gap < 4.0 {
                continue;
            }
            if gap > max_gap {
                break;
            }
            let mut idxs = [i, j, 0, 0, 0];
            let mut ok = true;
            let mut search_from = j + 1;
            let mut prev_y = candidates[j];
            let mut est_gap = gap;

            for k in 2..5 {
                let tol = est_gap * 0.30 + 2.2;
                let target = prev_y + est_gap;
                let mut best_idx: Option<usize> = None;
                let mut best_err = f32::INFINITY;
                for m in search_from..(search_from + 3).min(candidates.len()) {
                    if used[m] {
                        continue;
                    }
                    let diff = candidates[m] - target;
                    if diff > tol {
                        break;
                    }
                    let err = diff.abs();
                    if err <= tol && err < best_err {
                        best_err = err;
                        best_idx = Some(m);
                    }
                }
                if let Some(found) = best_idx {
                    idxs[k] = found;
                    search_from = found + 1;
                    prev_y = candidates[found];
                    est_gap = (prev_y - y0) / (k as f32);
                } else {
                    ok = false;
                    break;
                }
            }

            if ok {
                let ys = [
                    candidates[idxs[0]],
                    candidates[idxs[1]],
                    candidates[idxs[2]],
                    candidates[idxs[3]],
                    candidates[idxs[4]],
                ];
                let gaps = [ys[1] - ys[0], ys[2] - ys[1], ys[3] - ys[2], ys[4] - ys[3]];
                let avg_gap = (gaps[0] + gaps[1] + gaps[2] + gaps[3]) * 0.25;
                if gaps
                    .iter()
                    .all(|&g| (g - avg_gap).abs() <= avg_gap * 0.28 + 1.8)
                {
                    matched = Some(idxs);
                    break;
                }
            }
        }

        if let Some(idxs) = matched {
            for &idx in &idxs {
                used[idx] = true;
            }
            let y_top = candidates[idxs[0]];
            let y_bot = candidates[idxs[4]];
            out.push(((y_top + y_bot) * 0.5, (y_bot - y_top) * 0.25));
        }
    }

    out
}

/// Redressement parabolique global d'une page scannée/photographiée courbée (`y(u) = a·u² + b·u + c`) :
/// 1. Découpe la page en 14 tranches verticales chevauchantes et détecte les peignes de 5 lignes
///    localement dans chaque tranche.
/// 2. Suit chaque portée courbée de gauche à droite et ajuste une parabole quadratique robuste (IRLS).
/// 3. Construit un champ continu de déformation verticale `Δy(x, y) = a(y)·u² + b(y)·u` interpolé
///    doucement du haut en bas de la page (gère à la fois la courbure de reliure et la perspective).
/// 4. Ré-échantillonne bilinéairement l'image afin que toutes les portées deviennent rectilignes
///    avant la détection globale des portées et l'inférence ONNX.
fn unwarp_parabolic_scan_page(
    gray: &mut Vec<u8>,
    width: usize,
    height: usize,
    threshold: u8,
) -> bool {
    if width < 300 || height < 300 || gray.len() != width * height {
        return false;
    }

    const NUM_STRIPS: usize = 14;
    let x_start = (width * 7) / 100;
    let x_end = (width * 93) / 100;
    let span = x_end.saturating_sub(x_start);
    if span < 200 {
        return false;
    }
    let strip_w = (span / 9).clamp(48, 320);
    let step_x = (span.saturating_sub(strip_w)) as f32 / ((NUM_STRIPS - 1) as f32);

    let mut strip_cx = [0.0_f32; NUM_STRIPS];
    let mut strip_dets: Vec<Vec<(f32, f32)>> = Vec::with_capacity(NUM_STRIPS);
    let mut all_units: Vec<f32> = Vec::new();

    for k in 0..NUM_STRIPS {
        let sx0 = x_start + ((k as f32) * step_x).round() as usize;
        let sx1 = (sx0 + strip_w).min(width);
        strip_cx[k] = ((sx0 + sx1) as f32) * 0.5;
        let dets = detect_local_staves_in_strip(gray, width, height, sx0, sx1, threshold);
        for &(_, u) in &dets {
            all_units.push(u);
        }
        strip_dets.push(dets);
    }

    if all_units.len() < 8 {
        return false;
    }
    all_units.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_unit = all_units[all_units.len() / 2].max(5.0);

    // Filtre les détections hors échelle de portée.
    for dets in &mut strip_dets {
        dets.retain(|&(_, u)| u >= median_unit * 0.65 && u <= median_unit * 1.45);
    }

    // Suivi gauche -> droite des portées courbées à travers les tranches verticales.
    struct Track {
        pts: Vec<(usize, f32, f32)>, // (strip_k, x_cx, y_center)
    }

    let mut tracks: Vec<Track> = Vec::new();
    let max_link_dy = (median_unit * 1.85).max(14.0);

    for k in 0..NUM_STRIPS {
        let dets = &strip_dets[k];
        if dets.is_empty() {
            continue;
        }
        let mut used_track = vec![false; tracks.len()];
        let mut used_det = vec![false; dets.len()];

        // Construit toutes les paires plausibles (track, det) et associe par distance croissante.
        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for (ti, tr) in tracks.iter().enumerate() {
            let &(last_k, last_x, last_y) = tr.pts.last().unwrap();
            let dk = k.saturating_sub(last_k);
            if dk == 0 || dk > 2 {
                continue;
            }
            let pred_y = if tr.pts.len() >= 2 {
                let (_, prev_x, prev_y) = tr.pts[tr.pts.len() - 2];
                let slope = ((last_y - prev_y) / (last_x - prev_x).max(1.0)).clamp(-0.18, 0.18);
                last_y + slope * (strip_cx[k] - last_x)
            } else {
                last_y
            };
            let allowed = max_link_dy * (if dk == 2 { 1.45 } else { 1.0 });
            for (di, &(det_y, _)) in dets.iter().enumerate() {
                let err = (det_y - pred_y).abs();
                if err <= allowed {
                    pairs.push((err, ti, di));
                }
            }
        }

        pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        for (_, ti, di) in pairs {
            if used_track[ti] || used_det[di] {
                continue;
            }
            used_track[ti] = true;
            used_det[di] = true;
            tracks[ti].pts.push((k, strip_cx[k], dets[di].0));
        }

        for (di, &(det_y, _)) in dets.iter().enumerate() {
            if !used_det[di] {
                tracks.push(Track {
                    pts: vec![(k, strip_cx[k], det_y)],
                });
            }
        }
    }

    // Ajuste une parabole quadratique robuste `y(u) = a·u² + b·u + c` sur chaque portée suivie.
    #[derive(Clone, Copy)]
    struct FittedCurve {
        y_ref: f32,
        a: f32,
        b: f32,
    }

    let half_w = (width as f32) * 0.5;
    let max_coeff = (height as f32) * 0.09;
    let min_x_span = (width as f32) * 0.34;
    let mut curves: Vec<FittedCurve> = Vec::new();

    for tr in tracks {
        if tr.pts.len() < 5 {
            continue;
        }
        let x_first = tr.pts.first().unwrap().1;
        let x_last = tr.pts.last().unwrap().1;
        if x_last - x_first < min_x_span {
            continue;
        }
        let norm_pts: Vec<(f32, f32)> = tr
            .pts
            .iter()
            .map(|&(_, x, y)| ((x - half_w) / half_w, y))
            .collect();
        if let Some((a, b, c, inliers)) = fit_parabola_irls(&norm_pts, median_unit * 0.38) {
            if inliers >= 5
                && a.is_finite()
                && b.is_finite()
                && c.is_finite()
                && a.abs() <= max_coeff
                && b.abs() <= max_coeff
                && c >= 0.0
                && c < height as f32
            {
                curves.push(FittedCurve { y_ref: c, a, b });
            }
        }
    }

    if curves.is_empty() {
        return false;
    }

    curves.sort_by(|p, q| {
        p.y_ref
            .partial_cmp(&q.y_ref)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Lisse toute courbe aberrante (ex. doubles ligatures de doubles-croches sur une portée isolée)
    // qui divergerait de ses voisines verticales ou de la courbure médiane de la page, tout en
    // préservant le gradient de pente `b(y)` dû à la perspective/keystone entre haut et bas.
    if curves.len() >= 3 {
        let orig = curves.clone();
        let mut all_a: Vec<f32> = orig.iter().map(|c| c.a).collect();
        all_a.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let median_a = all_a[all_a.len() / 2];
        let max_local_jump_a = (median_unit * 0.55).max(8.0);
        let max_local_jump_b = (median_unit * 0.65).max(10.0);
        for i in 0..curves.len() {
            let neigh_a = if i == 0 {
                orig[1].a
            } else if i + 1 == curves.len() {
                orig[i - 1].a
            } else {
                (orig[i - 1].a + orig[i + 1].a) * 0.5
            };
            let neigh_b = if i == 0 {
                orig[1].b
            } else if i + 1 == curves.len() {
                orig[i - 1].b
            } else {
                (orig[i - 1].b + orig[i + 1].b) * 0.5
            };
            if (orig[i].a - neigh_a).abs() > max_local_jump_a
                || (orig[i].a - median_a).abs() > max_local_jump_a * 1.4
            {
                curves[i].a = neigh_a;
            }
            if (orig[i].b - neigh_b).abs() > max_local_jump_b {
                curves[i].b = neigh_b;
            }
        }
    }

    // Vérifie si la déformation réelle de la page mérite un ré-échantillonnage (>= 1.5 px).
    // Utilise la médiane des flèches par portée lorsqu'il y a >= 3 portées afin qu'un seul
    // outlier ne déclenche jamais un déformation inutile d'une page parfaitement droite.
    let mut curve_deflections: Vec<f32> = curves
        .iter()
        .map(|c| {
            [-0.85_f32, -0.45, 0.0, 0.45, 0.85]
                .into_iter()
                .map(|u| (c.a * u * u + c.b * u).abs())
                .fold(0.0_f32, f32::max)
        })
        .collect();
    curve_deflections.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    let effective_deflection = if curve_deflections.len() >= 3 {
        curve_deflections[curve_deflections.len() / 2]
    } else {
        *curve_deflections.last().unwrap_or(&0.0)
    };
    if effective_deflection < 1.5 {
        return false;
    }

    // Pré-calcule `(u, u²)` pour chaque colonne `x` et `(a(y), b(y))` interpolés pour chaque ligne `y`.
    let mut u_lut = Vec::with_capacity(width);
    let mut u2_lut = Vec::with_capacity(width);
    for x in 0..width {
        let u = (x as f32 - half_w) / half_w;
        u_lut.push(u);
        u2_lut.push(u * u);
    }

    let mut row_ab = Vec::with_capacity(height);
    for y in 0..height {
        let yf = y as f32;
        let (a, b) = if curves.len() == 1 || yf <= curves[0].y_ref {
            (curves[0].a, curves[0].b)
        } else if yf >= curves[curves.len() - 1].y_ref {
            let last = curves[curves.len() - 1];
            (last.a, last.b)
        } else {
            let mut seg = 0usize;
            while seg + 1 < curves.len() && curves[seg + 1].y_ref < yf {
                seg += 1;
            }
            let c0 = curves[seg];
            let c1 = curves[seg + 1];
            let t = ((yf - c0.y_ref) / (c1.y_ref - c0.y_ref).max(1.0)).clamp(0.0, 1.0);
            (c0.a + (c1.a - c0.a) * t, c0.b + (c1.b - c0.b) * t)
        };
        row_ab.push((a, b));
    }

    let mut unwarped = vec![255u8; width * height];
    let h_max = (height - 1) as f32;

    for y in 0..height {
        let (a, b) = row_ab[y];
        let yf = y as f32;
        let dst_row = y * width;
        for x in 0..width {
            let sy = yf + a * u2_lut[x] + b * u_lut[x];
            if sy < 0.0 || sy >= h_max {
                continue;
            }
            let y0 = sy as usize;
            let fy = sy - y0 as f32;
            let v0 = gray[y0 * width + x] as f32;
            let v1 = gray[(y0 + 1) * width + x] as f32;
            unwarped[dst_row + x] = (v0 + (v1 - v0) * fy).round().clamp(0.0, 255.0) as u8;
        }
    }

    *gray = unwarped;
    true
}

/// Redresse individuellement chaque système (« ligne » regroupant toutes ses voix) pour corriger :
/// 1. une inclinaison différentielle entre le haut et le bas d'une page scannée,
/// 2. une courbure ou ondulation locale (reliure de livre ouvert, page gondolée) via un
///    dé-gauchissement vertical doux guidé simultanément par toutes les lignes de portée du système.
///
/// Ne modifie aucun pixel sur les PDF vectoriels droits (`|angle| < 0.08°` et ondulation `< 1.5 px`).
/// Conserve un alignement vertical rigoureux entre toutes les voix d'un même système.
fn straighten_systems_in_page(
    gray: &mut [u8],
    width: usize,
    height: usize,
    staves: &mut [DetectedStaff],
    systems: &[Vec<usize>],
    threshold: u8,
    curved_scan_mode: bool,
) -> bool {
    if width < 200 || height < 100 || staves.is_empty() || systems.is_empty() {
        return false;
    }

    // Calcule des bandes verticales strictement disjointes `[band_y0 .. band_y1)` pour chaque système.
    let sys_spans: Vec<(usize, usize, f32)> = systems
        .iter()
        .map(|sys| {
            let y_top = sys
                .iter()
                .map(|&i| staves[i].y_top as usize)
                .min()
                .unwrap_or(0);
            let y_bot = sys
                .iter()
                .map(|&i| staves[i].y_bottom as usize)
                .max()
                .unwrap_or(0);
            let avg_unit = sys.iter().map(|&i| staves[i].unit_size()).sum::<f32>()
                / (sys.len().max(1) as f32);
            (y_top, y_bot, avg_unit.max(8.0))
        })
        .collect();

    let mut any_changed = false;

    for (s_idx, sys) in systems.iter().enumerate() {
        if sys.is_empty() {
            continue;
        }
        let (sys_top, sys_bot, unit) = sys_spans[s_idx];
        let pad = (unit * 4.2).round() as usize;
        let band_y0 = if s_idx == 0 {
            sys_top.saturating_sub(pad)
        } else {
            let prev_bot = sys_spans[s_idx - 1].1;
            ((prev_bot + sys_top) / 2).min(sys_top.saturating_sub(4))
        };
        let band_y1 = if s_idx + 1 == systems.len() {
            (sys_bot + pad).min(height)
        } else {
            let next_top = sys_spans[s_idx + 1].0;
            ((sys_bot + next_top) / 2).max((sys_bot + 4).min(height))
        };
        if band_y1 <= band_y0 + 24 {
            continue;
        }

        let sys_x_min = sys
            .iter()
            .map(|&i| staves[i].x_min as usize)
            .min()
            .unwrap_or(0)
            .min(width.saturating_sub(1));
        let sys_x_max = sys
            .iter()
            .map(|&i| staves[i].x_max as usize)
            .max()
            .unwrap_or(width)
            .min(width);
        if sys_x_max <= sys_x_min + 80 {
            continue;
        }

        let mut band_changed = false;

        // Étape A : redressement fin d'inclinaison propre à cette bande de système.
        if deskew_system_band_if_needed(
            gray,
            width,
            height,
            band_y0,
            band_y1,
            sys_x_min,
            sys_x_max,
            threshold,
        ) {
            band_changed = true;
            refine_system_staff_lines(gray, width, height, staves, sys, sys_x_min, sys_x_max, threshold);
        }

        // Étape B : dé-gauchissement vertical doux (courbure de reliure / page gondolée).
        if dewarp_system_band_vertical_if_needed(
            gray,
            width,
            height,
            band_y0,
            band_y1,
            sys_x_min,
            sys_x_max,
            staves,
            sys,
            threshold,
            curved_scan_mode,
        ) {
            band_changed = true;
            refine_system_staff_lines(gray, width, height, staves, sys, sys_x_min, sys_x_max, threshold);
        }

        if band_changed {
            for &si in sys {
                let (nx0, nx1) = estimate_staff_horizontal_bounds(
                    gray,
                    width,
                    height,
                    &staves[si].line_ys,
                    threshold,
                );
                staves[si].x_min = nx0;
                staves[si].x_max = nx1;
            }
            any_changed = true;
        }
    }

    any_changed
}

#[allow(clippy::too_many_arguments)]
fn deskew_system_band_if_needed(
    gray: &mut [u8],
    width: usize,
    height: usize,
    band_y0: usize,
    band_y1: usize,
    x_min: usize,
    x_max: usize,
    threshold: u8,
) -> bool {
    let band_h = band_y1 - band_y0;
    let cx = ((x_min + x_max) as f32) * 0.5;
    let cy = ((band_y0 + band_y1) as f32) * 0.5;
    let clear_dy = (height / 500).clamp(3, 6);

    let collect = |step_x: usize, step_y: usize| -> Vec<(f32, f32)> {
        let mut pts = Vec::with_capacity(12_000);
        let y_start = (band_y0 + clear_dy).min(band_y1);
        let y_end = band_y1.saturating_sub(clear_dy);
        let mut y = y_start;
        while y < y_end {
            let row = y * width;
            let row_up = (y - clear_dy) * width;
            let row_dn = (y + clear_dy) * width;
            let mut x = x_min;
            while x < x_max {
                if gray[row + x] < threshold
                    && (gray[row_up + x] >= threshold || gray[row_dn + x] >= threshold)
                {
                    pts.push((x as f32 - cx, y as f32 - cy));
                }
                x += step_x;
            }
            y += step_y;
        }
        pts
    };

    let coarse_pts = collect(3, 1);
    if coarse_pts.len() < 250 {
        return false;
    }

    let proj_variance = |pts: &[(f32, f32)], angle_deg: f32| -> f64 {
        let slope = angle_deg.to_radians().tan();
        let pad = ((x_max - x_min) as f32 * 0.05).ceil() as i32 + 4;
        let bins = (band_h as i32 + 2 * pad) as usize;
        let mut hist = vec![0u32; bins];
        let offset = (band_h as f32) * 0.5 + (pad as f32);
        for &(dx, dy) in pts {
            let yp = (dy - dx * slope + offset).round() as isize;
            if yp >= 0 && (yp as usize) < bins {
                hist[yp as usize] += 1;
            }
        }
        hist.iter().map(|&c| (c as f64) * (c as f64)).sum()
    };

    let zero_coarse = proj_variance(&coarse_pts, 0.0);
    let mut best_coarse_ang = 0.0_f32;
    let mut best_coarse = zero_coarse;
    for step in -10i32..=10 {
        let ang = (step as f32) * 0.20;
        let v = proj_variance(&coarse_pts, ang);
        if v > best_coarse {
            best_coarse = v;
            best_coarse_ang = ang;
        }
    }

    let fine_pts = collect(2, 1);
    let zero_fine = proj_variance(&fine_pts, 0.0);
    let mut best_ang = best_coarse_ang;
    let mut best_fine = proj_variance(&fine_pts, best_coarse_ang);
    for step in -8i32..=8 {
        let ang = best_coarse_ang + (step as f32) * 0.03;
        let v = proj_variance(&fine_pts, ang);
        if v > best_fine {
            best_fine = v;
            best_ang = ang;
        }
    }

    if best_ang.abs() < 0.08 || best_fine < zero_fine * 1.06 {
        return false;
    }

    let rad = best_ang.to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let w_max = (width - 1) as f32;
    let h_max = (height - 1) as f32;
    let mut out_band = vec![255u8; band_h * width];

    for by in 0..band_h {
        let y = band_y0 + by;
        let dy = y as f32 - cy;
        let base_sx = cx - dy * sin_a;
        let base_sy = cy + dy * cos_a;
        let dst_row = by * width;
        for x in 0..width {
            let dx = x as f32 - cx;
            let sx = base_sx + dx * cos_a;
            let sy = base_sy + dx * sin_a;
            if sx < 0.0 || sy < 0.0 || sx >= w_max || sy >= h_max {
                continue;
            }
            let x0 = sx as usize;
            let y0 = sy as usize;
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let r0 = y0 * width;
            let r1 = r0 + width;
            let v00 = gray[r0 + x0] as f32;
            let v10 = gray[r0 + x0 + 1] as f32;
            let v01 = gray[r1 + x0] as f32;
            let v11 = gray[r1 + x0 + 1] as f32;
            let top = v00 + (v10 - v00) * fx;
            let bot = v01 + (v11 - v01) * fx;
            out_band[dst_row + x] = (top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8;
        }
    }

    gray[band_y0 * width..band_y1 * width].copy_from_slice(&out_band);
    true
}

#[allow(clippy::too_many_arguments)]
fn dewarp_system_band_vertical_if_needed(
    gray: &mut [u8],
    width: usize,
    height: usize,
    band_y0: usize,
    band_y1: usize,
    x_min: usize,
    x_max: usize,
    staves: &[DetectedStaff],
    sys: &[usize],
    threshold: u8,
    curved_scan_mode: bool,
) -> bool {
    let ref_ys: Vec<usize> = sys
        .iter()
        .flat_map(|&si| staves[si].line_ys.iter().map(|&y| y as usize))
        .collect();
    if ref_ys.len() < 5 {
        return false;
    }

    const NUM_SLICES: usize = 10;
    let span_x = x_max.saturating_sub(x_min);
    if span_x < NUM_SLICES * 24 {
        return false;
    }

    let max_shift: i32 = if curved_scan_mode { 20 } else { 12 };
    let num_d = (2 * max_shift + 1) as usize;
    let mut slice_cx = [0.0_f32; NUM_SLICES];
    let mut raw_dy: [Option<f32>; NUM_SLICES] = [None; NUM_SLICES];

    for k in 0..NUM_SLICES {
        let sx0 = x_min + (span_x * k) / NUM_SLICES;
        let sx1 = x_min + (span_x * (k + 1)) / NUM_SLICES;
        slice_cx[k] = ((sx0 + sx1) as f32) * 0.5;

        let mut scores = vec![0u64; num_d];
        let mut best_idx = max_shift as usize;
        let mut best_score = 0u64;
        let mut sum_score = 0u64;

        for (di, d) in (-max_shift..=max_shift).enumerate() {
            let mut ink_sum = 0u64;
            for &ry in &ref_ys {
                let y = ry as i32 + d;
                if y < 0 || (y as usize) >= height {
                    continue;
                }
                let row = (y as usize) * width;
                let mut x = sx0;
                while x < sx1 {
                    let px = gray[row + x];
                    if px < threshold {
                        ink_sum += (255u8.saturating_sub(px)) as u64;
                    }
                    x += 2;
                }
            }
            scores[di] = ink_sum;
            sum_score += ink_sum;
            if ink_sum > best_score
                || (ink_sum == best_score
                    && d.abs() < (best_idx as i32 - max_shift).abs())
            {
                best_score = ink_sum;
                best_idx = di;
            }
        }

        let mean_score = (sum_score as f32) / (num_d.max(1) as f32);
        if best_score > 0 && (best_score as f32) >= mean_score * 1.35 {
            // Raffinement sous-pixel autour du pic `[best_idx - 1 ..= best_idx + 1]`.
            let lo = best_idx.saturating_sub(1);
            let hi = (best_idx + 1).min(num_d - 1);
            let mut w_sum = 0.0_f32;
            let mut d_sum = 0.0_f32;
            for idx in lo..=hi {
                let w = scores[idx] as f32;
                w_sum += w;
                d_sum += w * ((idx as i32 - max_shift) as f32);
            }
            let refined_d = if w_sum > 0.0 {
                d_sum / w_sum
            } else {
                (best_idx as i32 - max_shift) as f32
            };
            raw_dy[k] = Some(refined_d);
        }
    }

    // Remplit les tranches incertaines par interpolation à partir des voisines valides.
    let valid_vals: Vec<f32> = raw_dy.iter().flatten().copied().collect();
    if valid_vals.len() < NUM_SLICES / 2 {
        return false;
    }
    let mut dy = [0.0_f32; NUM_SLICES];
    for k in 0..NUM_SLICES {
        if let Some(v) = raw_dy[k] {
            dy[k] = v;
        } else {
            let left = (0..k).rev().find_map(|i| raw_dy[i].map(|v| (i, v)));
            let right = ((k + 1)..NUM_SLICES).find_map(|i| raw_dy[i].map(|v| (i, v)));
            dy[k] = match (left, right) {
                (Some((li, lv)), Some((ri, rv))) => {
                    let t = ((k - li) as f32) / ((ri - li) as f32);
                    lv + (rv - lv) * t
                }
                (Some((_, lv)), None) => lv,
                (None, Some((_, rv))) => rv,
                (None, None) => 0.0,
            };
        }
    }

    // Centre par rapport à la médiane pour éviter un décalage global inutile.
    let mut sorted_dy = dy.to_vec();
    sorted_dy.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_dy = sorted_dy[sorted_dy.len() / 2];
    for v in &mut dy {
        *v -= median_dy;
    }

    // En mode scan courbé, ajuste une parabole quadratique lisse sur les décalages de tranches
    // pour éliminer tout résidu de courbure sans marches d'escalier.
    if curved_scan_mode {
        let mid_x = ((x_min + x_max) as f32) * 0.5;
        let half_span = ((span_x as f32) * 0.5).max(1.0);
        let fit_pts: Vec<(f32, f32)> = (0..NUM_SLICES)
            .filter_map(|k| raw_dy[k].map(|v| ((slice_cx[k] - mid_x) / half_span, v - median_dy)))
            .collect();
        if let Some((a, b, c, inliers)) = fit_parabola_irls(&fit_pts, 3.0) {
            if inliers >= 5 {
                for k in 0..NUM_SLICES {
                    let u = (slice_cx[k] - mid_x) / half_span;
                    dy[k] = (a * u * u + b * u + c).clamp(-(max_shift as f32), max_shift as f32);
                }
            }
        }
    }

    // Garantit la continuité physique (pas de saut brutal > 4 px entre deux tranches adjacentes).
    let max_step = if curved_scan_mode { 6.0 } else { 4.0 };
    for k in 1..NUM_SLICES {
        let diff = dy[k] - dy[k - 1];
        if diff.abs() > max_step {
            dy[k] = dy[k - 1] + diff.clamp(-max_step, max_step);
        }
    }

    let min_dy = dy.iter().copied().fold(f32::INFINITY, f32::min);
    let max_dy = dy.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let max_abs = min_dy.abs().max(max_dy.abs());
    let span_dy = max_dy - min_dy;
    if max_abs < 1.5 || span_dy < 2.0 {
        return false;
    }

    // Pré-calcule le décalage vertical `shift_x[x]` par interpolation linéaire par morceaux.
    let mut shift_x = vec![0.0_f32; width];
    for (x, slot) in shift_x.iter_mut().enumerate() {
        let xf = x as f32;
        if xf <= slice_cx[0] {
            *slot = dy[0];
        } else if xf >= slice_cx[NUM_SLICES - 1] {
            *slot = dy[NUM_SLICES - 1];
        } else {
            let mut seg = 0usize;
            while seg + 1 < NUM_SLICES && slice_cx[seg + 1] < xf {
                seg += 1;
            }
            let x0 = slice_cx[seg];
            let x1 = slice_cx[seg + 1];
            let t = ((xf - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
            *slot = dy[seg] + (dy[seg + 1] - dy[seg]) * t;
        }
    }

    let band_h = band_y1 - band_y0;
    let h_max = (height - 1) as f32;
    let mut out_band = vec![255u8; band_h * width];

    for by in 0..band_h {
        let y = (band_y0 + by) as f32;
        let dst_row = by * width;
        for x in 0..width {
            let sy = y + shift_x[x];
            if sy < 0.0 || sy >= h_max {
                continue;
            }
            let y0 = sy as usize;
            let fy = sy - y0 as f32;
            let v0 = gray[y0 * width + x] as f32;
            let v1 = gray[(y0 + 1) * width + x] as f32;
            out_band[dst_row + x] = (v0 + (v1 - v0) * fy).round().clamp(0.0, 255.0) as u8;
        }
    }

    gray[band_y0 * width..band_y1 * width].copy_from_slice(&out_band);
    true
}

/// Recalibre au pixel près les 5 lignes `line_ys`, `y_top` et `y_bottom` de chaque portée d'un
/// système après redressement / dé-gauchissement local.
#[allow(clippy::too_many_arguments)]
fn refine_system_staff_lines(
    gray: &[u8],
    width: usize,
    height: usize,
    staves: &mut [DetectedStaff],
    sys: &[usize],
    x_min: usize,
    x_max: usize,
    threshold: u8,
) {
    let x0 = x_min.min(width.saturating_sub(1));
    let x1 = x_max.min(width);
    if x1 <= x0 + 20 {
        return;
    }

    for &si in sys {
        let st = &mut staves[si];
        let mut new_ys = Vec::with_capacity(st.line_ys.len());
        for &old_y in &st.line_ys {
            let y_lo = (old_y as usize).saturating_sub(6);
            let y_hi = ((old_y as usize) + 6).min(height.saturating_sub(1));
            let mut best_y = old_y as usize;
            let mut best_ink = 0usize;
            for y in y_lo..=y_hi {
                let row = &gray[y * width + x0..y * width + x1];
                let ink = row.iter().filter(|&&px| px < threshold).count();
                if ink > best_ink {
                    best_ink = ink;
                    best_y = y;
                }
            }
            new_ys.push(best_y as u32);
        }
        if new_ys.len() == 5 && new_ys.windows(2).all(|w| w[1] > w[0] + 2) {
            st.y_top = new_ys[0];
            st.y_bottom = new_ys[4];
            st.line_ys = new_ys;
        }
    }
}

/// Détection par projection horizontale des groupes de 5 lignes parallèles (portées musicales)
/// et détermination de leurs bornes horizontales `(x_min, x_max)`.
fn detect_five_line_staves(
    gray: &[u8],
    width: usize,
    height: usize,
    threshold: u8,
) -> Vec<DetectedStaff> {
    if width < 32 || height < 32 {
        return Vec::new();
    }

    let mut row_ink = vec![0usize; height];
    for y in 0..height {
        let row = &gray[y * width..(y + 1) * width];
        let dark_count = row.iter().filter(|&&px| px < threshold).count();
        row_ink[y] = dark_count;
    }

    let max_gap = (height as f32 / 55.0).clamp(24.0, 65.0);
    let max_line_thickness = (height / 80).max(12);
    let max_row_ink = row_ink.iter().copied().max().unwrap_or(0);
    let mut staves = Vec::new();

    // Passes adaptatives par rapport au pic maximal d'encre horizontale de la page (`max_row_ink`) :
    // - Passe 1 (`80 %` du max) : isole exclusivement les vraies lignes de portée (insensible aux
    //   ligatures, accords denses, grandes liaisons et longs traits de paroles `ooh______`).
    // - Passe 2 (`52 %` du max) : récupère les systèmes fortement indentés.
    // - Passe 3 (`24 %` de la largeur) : récupère les courtes portées isolées (coda/incise).
    let pass_thresholds = [
        ((max_row_ink as f32) * 0.80)
            .max((width as f32) * 0.35) as usize,
        ((max_row_ink as f32) * 0.52)
            .max((width as f32) * 0.28) as usize,
        ((width as f32) * 0.24) as usize,
    ];

    for &min_line_pixels in &pass_thresholds {
        let mut candidates: Vec<u32> = Vec::new();

        let mut y = 0;
        while y < height {
            if row_ink[y] >= min_line_pixels {
                let start = y;
                let mut weighted_sum = 0usize;
                let mut weight_total = 0usize;
                while y < height && row_ink[y] >= min_line_pixels {
                    weighted_sum += y * row_ink[y];
                    weight_total += row_ink[y];
                    y += 1;
                }
                let thickness = y - start;
                if thickness <= max_line_thickness && weight_total > 0 {
                    let center = (weighted_sum / weight_total) as u32;
                    let already_covered = staves.iter().any(|s: &DetectedStaff| {
                        center + 4 >= s.y_top && center <= s.y_bottom + 4
                    });
                    if !already_covered {
                        candidates.push(center);
                    }
                }
            } else {
                y += 1;
            }
        }

        let mut used = vec![false; candidates.len()];
        for i in 0..candidates.len() {
            if used[i] {
                continue;
            }
            let y0 = candidates[i];
            let mut matched: Option<[usize; 5]> = None;

            // Cherche une progression arithmétique régulière de 5 lignes (au plus 2 pics parasites sautés
            // entre deux lignes consécutives, afin de ne jamais enjamber une autre portée).
            for j in (i + 1)..(i + 4).min(candidates.len()) {
                if used[j] {
                    continue;
                }
                let gap = (candidates[j].saturating_sub(y0)) as f32;
                if gap < 3.0 {
                    continue;
                }
                if gap > max_gap {
                    break;
                }
                let mut indices = [i, j, 0, 0, 0];
                let mut ok = true;
                let mut search_from = j + 1;
                let mut prev_y = candidates[j] as f32;
                let mut est_gap = gap;
                for k in 2..5 {
                    let tol = est_gap * 0.32 + 2.5;
                    let target = prev_y + est_gap;
                    let mut best_idx: Option<usize> = None;
                    let mut best_err = f32::INFINITY;
                    for m in search_from..(search_from + 3).min(candidates.len()) {
                        if used[m] {
                            continue;
                        }
                        let diff = (candidates[m] as f32) - target;
                        if diff > tol {
                            break;
                        }
                        let err = diff.abs();
                        if err <= tol && err < best_err {
                            best_err = err;
                            best_idx = Some(m);
                        }
                    }
                    if let Some(found) = best_idx {
                        indices[k] = found;
                        search_from = found + 1;
                        prev_y = candidates[found] as f32;
                        est_gap = (prev_y - y0 as f32) / (k as f32);
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    let ys = [
                        candidates[indices[0]],
                        candidates[indices[1]],
                        candidates[indices[2]],
                        candidates[indices[3]],
                        candidates[indices[4]],
                    ];
                    let gaps = [
                        ys[1].saturating_sub(ys[0]) as f32,
                        ys[2].saturating_sub(ys[1]) as f32,
                        ys[3].saturating_sub(ys[2]) as f32,
                        ys[4].saturating_sub(ys[3]) as f32,
                    ];
                    let avg_gap = (gaps[0] + gaps[1] + gaps[2] + gaps[3]) / 4.0;
                    if gaps
                        .iter()
                        .all(|&g| (g - avg_gap).abs() <= avg_gap * 0.30 + 1.5)
                    {
                        matched = Some(indices);
                        break;
                    }
                }
            }

            if let Some(idxs) = matched {
                let slice: Vec<u32> = idxs.iter().map(|&idx| candidates[idx]).collect();
                for &idx in &idxs {
                    used[idx] = true;
                }
                let y_top = slice[0];
                let y_bottom = slice[4];
                let (x_min, x_max) =
                    estimate_staff_horizontal_bounds(gray, width, height, &slice, threshold);
                staves.push(DetectedStaff {
                    x_min,
                    x_max,
                    y_top,
                    y_bottom,
                    line_ys: slice,
                });
            }
        }
    }

    staves.sort_by_key(|s| s.y_top);
    staves
}

/// Détecte précisément le début et la fin horizontaux des 5 lignes de portée
/// (en exigeant qu'au moins 4 des 5 lignes soient encrées sur un segment continu),
/// afin d'exclure les noms de pupitres (« Soprano », « Violin »…) et les accolades à gauche.
fn estimate_staff_horizontal_bounds(
    gray: &[u8],
    width: usize,
    height: usize,
    line_ys: &[u32],
    threshold: u8,
) -> (u32, u32) {
    let mut has_staff_lines = vec![false; width];
    for x in 0..width {
        let mut lines_hit = 0usize;
        for &ly in line_ys {
            let y_center = ly as usize;
            let y_lo = y_center.saturating_sub(2);
            let y_hi = (y_center + 2).min(height.saturating_sub(1));
            let mut dark_near_line = false;
            for y in y_lo..=y_hi {
                if gray[y * width + x] < threshold {
                    dark_near_line = true;
                    break;
                }
            }
            if dark_near_line {
                lines_hit += 1;
            }
        }
        has_staff_lines[x] = lines_hit >= 4;
    }

    // Exige une fenêtre glissante continue (au moins 75 % sur 20 px) puis retient le plus long
    // segment contigu (en pontant les micro-coupures <= 40 px mais sans jamais franchir une marge
    // blanche vers du texte de copyright vertical ou un bord de scan).
    let win = 20usize.min(width);
    let mut valid_windows: Vec<(usize, usize)> = Vec::new();
    let mut count = has_staff_lines[..win].iter().filter(|&&b| b).count();
    let mut cur_run: Option<(usize, usize)> = None;

    let mut push_win = |x: usize| {
        let end = x + win;
        if let Some((_, ref mut run_end)) = cur_run {
            if x <= *run_end + 40 {
                *run_end = (*run_end).max(end);
            } else {
                valid_windows.push(cur_run.take().unwrap());
                cur_run = Some((x, end));
            }
        } else {
            cur_run = Some((x, end));
        }
    };

    if count >= (win * 3) / 4 {
        push_win(0);
    }
    for x in 1..=width.saturating_sub(win) {
        if has_staff_lines[x - 1] {
            count -= 1;
        }
        if has_staff_lines[x + win - 1] {
            count += 1;
        }
        if count >= (win * 3) / 4 {
            push_win(x);
        }
    }
    if let Some(run) = cur_run {
        valid_windows.push(run);
    }

    let (start_usize, end_usize) = valid_windows
        .into_iter()
        .max_by_key(|&(s, e)| e.saturating_sub(s))
        .unwrap_or((0, width.saturating_sub(1)));

    let start = start_usize as u32;
    let end = end_usize.max(start_usize + 1).min(width) as u32;
    (start, end)
}

/// Regroupe les portées d'une page en systèmes choraux/d'ensemble :
/// 1. Détecte d'abord la barre verticale gauche qui relie physiquement les portées d'un même système.
/// 2. En l'absence de barre verticale continue (ex. partition sans barre de système), bascule sur
///    la séparation par écarts verticaux.
fn group_staves_into_systems(
    gray: &[u8],
    width: usize,
    height: usize,
    staves: &[DetectedStaff],
    threshold: u8,
) -> Vec<Vec<usize>> {
    if staves.is_empty() {
        return Vec::new();
    }
    if staves.len() == 1 {
        return vec![vec![0]];
    }

    // Teste si chaque paire de portées consécutives est reliée par une barre verticale gauche.
    let mut barline_connected = Vec::with_capacity(staves.len() - 1);
    let mut any_barline = false;

    for pair in staves.windows(2) {
        let upper = &pair[0];
        let lower = &pair[1];
        let connected = has_left_connecting_barline(gray, width, height, upper, lower, threshold);
        if connected {
            any_barline = true;
        }
        barline_connected.push(connected);
    }

    if any_barline {
        let mut systems: Vec<Vec<usize>> = vec![vec![0]];
        for (idx, &connected) in barline_connected.iter().enumerate() {
            if connected {
                if let Some(last) = systems.last_mut() {
                    last.push(idx + 1);
                }
            } else {
                systems.push(vec![idx + 1]);
            }
        }
        // Répare toute coupure de la barre verticale gauche sur un scan (ex. `[0], [1,2,3,4]`
        // ou `[0,1], [2,3,4]` alors que l'écart vertical entre les deux blocs est strictement
        // identique aux écarts internes d'un système, bien inférieur à l'écart inter-systèmes).
        let mut intra_gaps: Vec<u32> = Vec::new();
        for sys in &systems {
            for pair in sys.windows(2) {
                intra_gaps.push(staves[pair[1]].y_top.saturating_sub(staves[pair[0]].y_bottom));
            }
        }
        let max_all_gap = staves
            .windows(2)
            .map(|p| p[1].y_top.saturating_sub(p[0].y_bottom))
            .max()
            .unwrap_or(0);
        let max_barline_sys_len = systems.iter().map(Vec::len).max().unwrap_or(1);
        if !intra_gaps.is_empty() && systems.len() >= 2 {
            intra_gaps.sort_unstable();
            let median_intra = intra_gaps[intra_gaps.len() / 2].max(1);
            let inter_mid = if (max_all_gap as f32) > (median_intra as f32) * 1.65 {
                (median_intra + max_all_gap) / 2
            } else {
                ((median_intra as f32) * 1.45).round() as u32
            };
            let max_merge_gap = (((median_intra as f32) * 1.45).round() as u32).min(inter_mid);
            let max_partial_bar_gap = (((median_intra as f32) * 1.65).round() as u32).min(inter_mid);

            let mut merged: Vec<Vec<usize>> = Vec::with_capacity(systems.len());
            for sys in systems {
                let should_merge = if let Some(prev) = merged.last() {
                    // Ne jamais fusionner deux systèmes déjà complets (ex. 4 + 4 = 8 voix sur
                    // une page compacte Verovio/Finale où l'écart inter-systèmes est serré).
                    if prev.len() + sys.len() > max_barline_sys_len {
                        false
                    } else {
                        let prev_last = *prev.last().unwrap();
                        let cur_first = sys[0];
                        let gap = staves[cur_first]
                            .y_top
                            .saturating_sub(staves[prev_last].y_bottom);
                        let overlap_lo = staves[prev_last].x_min.max(staves[cur_first].x_min);
                        let overlap_hi = staves[prev_last].x_max.min(staves[cur_first].x_max);
                        let min_w =
                            (staves[prev_last].x_max.saturating_sub(staves[prev_last].x_min))
                                .min(
                                    staves[cur_first]
                                        .x_max
                                        .saturating_sub(staves[cur_first].x_min),
                                )
                                .max(1);
                        let x_overlaps = overlap_hi > overlap_lo
                            && (overlap_hi - overlap_lo) * 100 >= min_w * 35;
                        if !x_overlaps {
                            false
                        } else if gap <= max_merge_gap {
                            true
                        } else if gap <= max_partial_bar_gap {
                            left_connecting_barline_coverage(
                                gray,
                                width,
                                height,
                                &staves[prev_last],
                                &staves[cur_first],
                                threshold,
                            ) >= 0.42
                        } else {
                            false
                        }
                    }
                } else {
                    false
                };
                if should_merge {
                    merged.last_mut().unwrap().extend(sys);
                } else {
                    merged.push(sys);
                }
            }
            return merged;
        }
        return systems;
    }

    // Fallback par écarts verticaux si aucune barre verticale gauche n'a été détectée.
    let gaps: Vec<u32> = staves
        .windows(2)
        .map(|pair| pair[1].y_top.saturating_sub(pair[0].y_bottom))
        .collect();
    let mut sorted_gaps = gaps.clone();
    sorted_gaps.sort_unstable();

    let min_gap = sorted_gaps[0].max(1);
    let max_gap = *sorted_gaps.last().unwrap_or(&min_gap);

    if (max_gap as f32) < (min_gap as f32) * 1.35 {
        return vec![(0..staves.len()).collect()];
    }

    let split_threshold = (min_gap + max_gap) / 2;
    let mut systems: Vec<Vec<usize>> = vec![vec![0]];
    for (idx, &gap) in gaps.iter().enumerate() {
        if gap > split_threshold {
            systems.push(vec![idx + 1]);
        } else if let Some(last) = systems.last_mut() {
            last.push(idx + 1);
        }
    }
    systems
}

/// Mesure la couverture maximale (`0.0..=1.0`) d'une barre verticale gauche reliant
/// le bas de `upper` au haut de `lower` (avec tolérance d'inclinaison perspective).
fn left_connecting_barline_coverage(
    gray: &[u8],
    width: usize,
    height: usize,
    upper: &DetectedStaff,
    lower: &DetectedStaff,
    threshold: u8,
) -> f32 {
    let y_start = (upper.y_bottom as usize).min(height.saturating_sub(1));
    let y_end = (lower.y_top as usize).min(height.saturating_sub(1));
    if y_end <= y_start + 4 {
        return 1.0;
    }

    let x_center = upper.x_min.min(lower.x_min) as usize;
    let x_lo = x_center.saturating_sub(24);
    let x_hi = (x_center + 24).min(width.saturating_sub(1));
    let span_y = y_end - y_start;
    let mut best_cov = 0.0_f32;

    for x in x_lo..=x_hi {
        // Tolère une légère inclinaison perspective (jusqu'à ±6 px entre les deux portées).
        for dx_end in [-6i32, -3, 0, 3, 6] {
            let mut dark_rows = 0usize;
            for y in y_start..y_end {
                let frac = (y - y_start) as f32 / (span_y.max(1) as f32);
                let cx = ((x as f32) + (dx_end as f32) * frac)
                    .round()
                    .clamp(0.0, (width - 1) as f32) as usize;
                let mut min_px = 255u8;
                let x_l = cx.saturating_sub(2);
                let x_r = (cx + 2).min(width.saturating_sub(1));
                let row = y * width;
                for xx in x_l..=x_r {
                    min_px = min_px.min(gray[row + xx]);
                }
                if min_px < threshold {
                    dark_rows += 1;
                }
            }
            let cov = (dark_rows as f32) / (span_y as f32);
            if cov > best_cov {
                best_cov = cov;
                if best_cov >= 0.72 {
                    return best_cov;
                }
            }
        }
    }
    best_cov
}

/// Vérifie la présence d'une barre verticale continue à l'extrémité gauche (`x_min`)
/// entre le bas d'une portée et le haut de la suivante.
fn has_left_connecting_barline(
    gray: &[u8],
    width: usize,
    height: usize,
    upper: &DetectedStaff,
    lower: &DetectedStaff,
    threshold: u8,
) -> bool {
    left_connecting_barline_coverage(gray, width, height, upper, lower, threshold) >= 0.72
}

/// Aligne les bornes horizontales `(x_min, x_max)` de toutes les portées d'un même système
/// choral sur le bord gauche/droit commun du système, afin qu'un léger effacement d'encre sur
/// une portée scannée ne tronque jamais la clef ni l'armure à gauche.
fn align_system_staff_horizontal_bounds(
    staves: &mut [DetectedStaff],
    systems: &[Vec<usize>],
    page_width: u32,
) {
    for sys in systems {
        if sys.len() < 2 {
            continue;
        }
        let mut xmins: Vec<u32> = sys.iter().map(|&idx| staves[idx].x_min).collect();
        let mut xmaxs: Vec<u32> = sys.iter().map(|&idx| staves[idx].x_max).collect();
        xmins.sort_unstable();
        xmaxs.sort_unstable();

        // Prend le 25e percentile (robuste contre 1 portée rognée à droite ou 1 artefact à gauche).
        let target_xmin = xmins[xmins.len() / 4];
        let target_xmax = xmaxs[(xmaxs.len() * 3) / 4];
        if target_xmax <= target_xmin + 40 {
            continue;
        }
        for &idx in sys {
            let st = &mut staves[idx];
            if st.x_min > target_xmin {
                st.x_min = target_xmin;
            }
            if st.x_max < target_xmax {
                st.x_max = target_xmax.min(page_width);
            }
        }
    }
}

fn estimate_voice_count(pages: &[RasterizedPage]) -> usize {
    let mut system_sizes: Vec<usize> = Vec::new();
    for page in pages {
        for sys in &page.systems {
            if (1..=12).contains(&sys.len()) {
                system_sizes.push(sys.len());
            }
        }
    }
    if system_sizes.is_empty() {
        return 4;
    }
    // Prend le nombre maximal de portées dans un système complet (les systèmes partiels cachent des voix au repos).
    *system_sizes.iter().max().unwrap_or(&4)
}

/// Retourne `true` si la page présente un fond blanc numérique homogène (>= 82 % de pixels >= 248),
/// typique d'un PDF vectoriel exporté (MuseScore, Finale, Sibelius, Dorico).
fn is_uniform_clean_white_page(gray: &[u8]) -> bool {
    if gray.is_empty() {
        return false;
    }
    let mut white = 0usize;
    let mut total = 0usize;
    let mut i = 0usize;
    while i < gray.len() {
        if gray[i] >= 248 {
            white += 1;
        }
        total += 1;
        i += 16;
    }
    total > 0 && white * 100 >= total * 82
}

/// Mesure la netteté horizontale moyenne des lignes de portée détectées (somme des taux d'encre
/// sur les 5 lignes de chaque portée). Permet de vérifier qu'un redressement parabolique améliore
/// réellement la rectitude des portées avant de le valider.
fn staff_detection_quality_score(
    gray: &[u8],
    width: usize,
    height: usize,
    threshold: u8,
    staves: &[DetectedStaff],
) -> f32 {
    if staves.is_empty() || width == 0 || height == 0 {
        return 0.0;
    }
    let mut total_score = 0.0_f32;
    for st in staves {
        let x0 = (st.x_min as usize).min(width.saturating_sub(1));
        let x1 = (st.x_max as usize).min(width);
        let span = x1.saturating_sub(x0).max(1);
        let mut staff_cov = 0.0_f32;
        for &ly in &st.line_ys {
            let y0 = (ly as usize).saturating_sub(1);
            let y1 = ((ly as usize) + 1).min(height.saturating_sub(1));
            let mut hits = 0usize;
            for x in x0..x1 {
                let mut dark = false;
                for y in y0..=y1 {
                    if gray[y * width + x] < threshold {
                        dark = true;
                        break;
                    }
                }
                if dark {
                    hits += 1;
                }
            }
            staff_cov += hits as f32 / span as f32;
        }
        total_score += staff_cov / (st.line_ys.len().max(1) as f32);
    }
    total_score
}

fn estimate_label_char_advance_pt(ch: char) -> f32 {
    if matches!(ch, 'i' | 'l' | 'I' | 'j' | 't' | 'f' | '.' | ',' | ':' | ';' | '\'' | '!' | '|') {
        3.2
    } else if matches!(ch, 'm' | 'w' | 'M' | 'W') {
        8.2
    } else if ch.is_uppercase() {
        6.7
    } else if ch.is_ascii_digit() {
        5.4
    } else {
        5.0
    }
}

fn is_non_voice_margin_token(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 28 {
        return true;
    }
    // Ignore les numéros de page / de mesure purs et la ponctuation isolée.
    if !trimmed.chars().any(|c| c.is_alphabetic()) {
        return true;
    }
    let lower = trimmed.to_lowercase();
    let clean = lower.trim_matches(|c: char| !c.is_alphanumeric());
    matches!(
        clean,
        "p" | "pp"
            | "ppp"
            | "mp"
            | "mf"
            | "f"
            | "ff"
            | "fff"
            | "fp"
            | "sf"
            | "sfz"
            | "rfz"
            | "cresc"
            | "dim"
            | "rit"
            | "rall"
            | "accel"
            | "a"
            | "fine"
            | "dc"
            | "ds"
    ) && !matches!(trimmed, "A" | "A." | "S" | "S." | "T" | "T." | "B" | "B.")
}

/// Extrait les étiquettes de pupitres imprimées dans la marge gauche de chaque portée depuis la
/// couche texte vectorielle du PDF (ex. `Soli`, `Soprano`/`S.`, `Alto 1`/`A1`, `Ténor`/`T.`, `Basse`/`B.`).
/// Retourne `None` pour les portées sans texte vectoriel (scans/photos).
fn extract_staff_labels_from_pdf_page(
    page: &hayro::hayro_syntax::page::Page<'_>,
    staves: &[DetectedStaff],
    img_width: u32,
    img_height: u32,
) -> Vec<Option<String>> {
    if staves.is_empty() || img_width == 0 || img_height == 0 {
        return Vec::new();
    }
    let (page_w, page_h) = page.base_dimensions();
    if page_w <= 1.0 || page_h <= 1.0 {
        return vec![None; staves.len()];
    }

    let mut spans: Vec<PdfTextSpan> = Vec::new();
    if let Some(stream) = page.page_stream() {
        extract_stream_text_spans(
            stream,
            page.resources(),
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            page_h,
            0,
            &mut spans,
        );
    }
    let text_spans: Vec<PdfTextSpan> = spans
        .into_iter()
        .filter(|sp| !sp.is_music_font && !sp.text.trim().is_empty())
        .collect();
    if text_spans.is_empty() {
        return vec![None; staves.len()];
    }

    let iw = img_width as f32;
    let ih = img_height as f32;
    let mut labels = Vec::with_capacity(staves.len());

    for st in staves {
        let x_limit_norm = (st.x_min as f32 / iw) + 0.004;
        let y_top_norm = st.y_top as f32 / ih;
        let y_bot_norm = st.y_bottom as f32 / ih;
        let y_mid_norm = (y_top_norm + y_bot_norm) * 0.5;
        let staff_h_norm = (y_bot_norm - y_top_norm).max(0.018);

        let y_lo = (y_top_norm - staff_h_norm * 0.55).max(0.0);
        let y_hi = (y_bot_norm + staff_h_norm * 0.75).min(1.0);

        let mut cand: Vec<&PdfTextSpan> = text_spans
            .iter()
            .filter(|sp| {
                let xn = sp.x / page_w;
                let yn = sp.y_from_top / page_h;
                xn >= 0.0 && xn < x_limit_norm && yn >= y_lo && yn <= y_hi
            })
            .collect();

        if cand.is_empty() {
            labels.push(None);
            continue;
        }

        // Regroupe en lignes horizontales (`|dy| <= 6 pt`).
        cand.sort_by(|a, b| {
            a.y_from_top
                .partial_cmp(&b.y_from_top)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut lines: Vec<(f32, Vec<&PdfTextSpan>)> = Vec::new();
        for sp in cand {
            if let Some((ly, grp)) = lines.last_mut() {
                if (sp.y_from_top - *ly).abs() <= 6.0 {
                    grp.push(sp);
                    continue;
                }
            }
            lines.push((sp.y_from_top, vec![sp]));
        }

        // Reconstruit chaque ligne de gauche à droite en préservant les espaces réels (ex. `Alto 1`).
        let mut rendered_lines: Vec<(f32, String)> = Vec::new();
        for (ly, mut grp) in lines {
            grp.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
            let mut text = String::new();
            let mut prev_end_x: Option<f32> = None;
            for sp in grp {
                let piece = sp.text.trim();
                if piece.is_empty() {
                    continue;
                }
                if let Some(end_x) = prev_end_x {
                    if sp.x - end_x > 2.2 && !text.ends_with(' ') {
                        text.push(' ');
                    }
                }
                text.push_str(piece);
                let adv: f32 = piece.chars().map(estimate_label_char_advance_pt).sum();
                prev_end_x = Some(sp.x + adv);
            }
            let cleaned = text.trim().to_string();
            if !cleaned.is_empty() {
                rendered_lines.push((ly / page_h, cleaned));
            }
        }

        // Si deux lignes proches constituent un nom sur deux lignes (ex. `"Alto"` + `"1"`), les joint.
        let best_label = if rendered_lines.len() == 2
            && (rendered_lines[1].0 - rendered_lines[0].0).abs() <= staff_h_norm * 0.9
            && !is_non_voice_margin_token(&format!(
                "{} {}",
                rendered_lines[0].1, rendered_lines[1].1
            ))
        {
            Some(format!("{} {}", rendered_lines[0].1, rendered_lines[1].1))
        } else {
            rendered_lines
                .into_iter()
                .filter(|(_, txt)| !is_non_voice_margin_token(txt))
                .min_by(|(ya, _), (yb, _)| {
                    (ya - y_mid_norm)
                        .abs()
                        .partial_cmp(&(yb - y_mid_norm).abs())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(_, txt)| txt)
        };

        labels.push(best_label);
    }

    labels
}

fn decode_time_sig_glyph(text: &str) -> Option<(Option<(u8, u8)>, Option<String>)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut digits = String::new();
    for ch in trimmed.chars() {
        match ch {
            '0'..='9' => digits.push(ch),
            // SMuFL time signature digits U+E080..=U+E089
            '\u{E080}'..='\u{E089}' => {
                let d = ((ch as u32) - 0xE080) as u8;
                digits.push((b'0' + d) as char);
            }
            // SMuFL Common time (C = 4/4) et Cut time (¢ = 2/2)
            '\u{E08A}' if trimmed.chars().count() == 1 => return Some((Some((4, 4)), None)),
            '\u{E08B}' if trimmed.chars().count() == 1 => return Some((Some((2, 2)), None)),
            _ => return None,
        }
    }
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    Some((None, Some(digits)))
}

/// Extrait les chiffrages de mesure explicites `(numérateur, dénominateur)` (ex. `7/4`, `5/4`,
/// `6/8`, `12/8`, `4/4`, `2/2`) présents dans l'en-tête vectoriel de chaque portée du PDF.
fn extract_staff_time_sigs_from_pdf_page(
    page: &hayro::hayro_syntax::page::Page<'_>,
    staves: &[DetectedStaff],
    img_width: u32,
    img_height: u32,
) -> Vec<Option<(u8, u8)>> {
    if staves.is_empty() || img_width == 0 || img_height == 0 {
        return Vec::new();
    }
    let (page_w, page_h) = page.base_dimensions();
    if page_w <= 1.0 || page_h <= 1.0 {
        return vec![None; staves.len()];
    }

    let mut spans: Vec<PdfTextSpan> = Vec::new();
    if let Some(stream) = page.page_stream() {
        extract_stream_text_spans(
            stream,
            page.resources(),
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            page_h,
            0,
            &mut spans,
        );
    }

    struct DigitAtom {
        x: f32,
        y: f32,
        text: String,
    }
    struct FullSigAtom {
        x: f32,
        y: f32,
        sig: (u8, u8),
    }

    let mut digit_atoms: Vec<DigitAtom> = Vec::new();
    let mut full_atoms: Vec<FullSigAtom> = Vec::new();
    for sp in &spans {
        if let Some((full_sig, digits)) = decode_time_sig_glyph(&sp.text) {
            if let Some(sig) = full_sig {
                full_atoms.push(FullSigAtom {
                    x: sp.x,
                    y: sp.y_from_top,
                    sig,
                });
            } else if let Some(d) = digits {
                digit_atoms.push(DigitAtom {
                    x: sp.x,
                    y: sp.y_from_top,
                    text: d,
                });
            }
        }
    }

    let iw = img_width as f32;
    let ih = img_height as f32;
    let mut results = Vec::with_capacity(staves.len());

    for st in staves {
        let x_min_pt = (st.x_min as f32 / iw) * page_w;
        let x_max_hdr_pt = x_min_pt + page_w * 0.18;
        let y_top_pt = (st.y_top as f32 / ih) * page_h;
        let y_bot_pt = (st.y_bottom as f32 / ih) * page_h;
        let staff_h_pt = (y_bot_pt - y_top_pt).max(12.0);
        let y_lo = (y_top_pt - staff_h_pt * 0.45).max(0.0);
        let y_hi = (y_bot_pt + staff_h_pt * 0.55).min(page_h);

        // 1. Regroupe les chiffres voisins sur une même ligne horizontale (ex. `"1"` + `"2"` -> `12`).
        let mut local: Vec<&DigitAtom> = digit_atoms
            .iter()
            .filter(|a| a.x >= x_min_pt - 2.0 && a.x <= x_max_hdr_pt && a.y >= y_lo && a.y <= y_hi)
            .collect();
        local.sort_by(|a, b| {
            a.y.partial_cmp(&b.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });

        let mut numbers: Vec<(f32, f32, u8)> = Vec::new(); // (x_center, y, value)
        let mut used = vec![false; local.len()];
        for i in 0..local.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            let mut combined = local[i].text.clone();
            let mut x_sum = local[i].x;
            let mut cnt = 1.0_f32;
            let base_y = local[i].y;
            let mut last_x = local[i].x;
            for j in (i + 1)..local.len() {
                if used[j] {
                    continue;
                }
                if (local[j].y - base_y).abs() <= 2.5
                    && local[j].x >= last_x
                    && (local[j].x - last_x) <= 10.0
                    && combined.len() + local[j].text.len() <= 2
                {
                    used[j] = true;
                    combined.push_str(&local[j].text);
                    x_sum += local[j].x;
                    cnt += 1.0;
                    last_x = local[j].x;
                }
            }
            if let Ok(val) = combined.parse::<u8>() {
                numbers.push((x_sum / cnt, base_y, val));
            }
        }

        // 2. Cherche la paire empilée verticalement (numérateur au-dessus du dénominateur).
        let min_dy = staff_h_pt * 0.22;
        let max_dy = staff_h_pt * 0.95;
        let mut best_pair: Option<(f32, u8, u8)> = None; // (x, beats, denom)
        for i in 0..numbers.len() {
            let (tx, ty, top_v) = numbers[i];
            if !(1..=16).contains(&top_v) {
                continue;
            }
            for j in 0..numbers.len() {
                if i == j {
                    continue;
                }
                let (bx, by, bot_v) = numbers[j];
                if !matches!(bot_v, 1 | 2 | 4 | 8 | 16) {
                    continue;
                }
                let dy = by - ty;
                let dx = (bx - tx).abs();
                if dy >= min_dy && dy <= max_dy && dx <= 10.0 {
                    let mid_x = (tx + bx) * 0.5;
                    let is_better = best_pair.map(|(px, _, _)| mid_x < px).unwrap_or(true);
                    if is_better {
                        best_pair = Some((mid_x, top_v, bot_v));
                    }
                }
            }
        }

        let found = if let Some((_, beats, denom)) = best_pair {
            Some((beats, denom))
        } else {
            full_atoms
                .iter()
                .filter(|a| {
                    a.x >= x_min_pt - 2.0 && a.x <= x_max_hdr_pt && a.y >= y_lo && a.y <= y_hi
                })
                .min_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
                .map(|a| a.sig)
        };

        results.push(found);
    }

    results
}

fn parse_time_signature_token_omr(tok: &str) -> Option<(Option<u8>, u8)> {
    let rest = tok.strip_prefix("timeSignature/")?;
    let valid_denom = |d: u8| match d {
        1 | 2 | 4 | 8 | 16 => Some(d),
        _ => None,
    };
    if let Some((b_str, d_str)) = rest.split_once('/') {
        let beats = b_str.parse::<u8>().ok()?;
        let denom = valid_denom(d_str.parse::<u8>().ok()?)?;
        if (1..=16).contains(&beats) {
            return Some((Some(beats), denom));
        }
        return None;
    }
    let denom = valid_denom(rest.parse::<u8>().ok()?)?;
    Some((None, denom))
}

fn normalize_voice_label_ascii(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_space = true;
    for ch in raw.trim().chars() {
        let mapped = match ch {
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'à' | 'â' | 'ä' | 'À' | 'Â' | 'Ä' => 'a',
            'î' | 'ï' | 'Î' | 'Ï' => 'i',
            'ô' | 'ö' | 'Ô' | 'Ö' => 'o',
            'ù' | 'û' | 'ü' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            c => c.to_ascii_lowercase(),
        };
        if mapped.is_ascii_alphanumeric() {
            out.push(mapped);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// Décompose une étiquette de pupitre (ex. `Alto 1`, `A1`, `S.`, `Soli`, `Ténor`, `B.`)
/// en `(forme_normalisée, famille_chorale, numéro_de_voix_optionnel)`.
fn parse_voice_label_identity(raw: &str) -> (String, Option<&'static str>, Option<u8>) {
    let norm = normalize_voice_label_ascii(raw);
    if norm.is_empty() {
        return (norm, None, None);
    }

    let mut num: Option<u8> = None;
    let mut stem = norm.clone();

    // Extrait un éventuel chiffre final collé ou séparé (`a1`, `alto 2`, `soprano ii`).
    let tokens: Vec<&str> = norm.split_whitespace().collect();
    if tokens.len() >= 2 {
        let last = *tokens.last().unwrap();
        let parsed_n = match last {
            "1" | "i" => Some(1),
            "2" | "ii" => Some(2),
            "3" | "iii" => Some(3),
            "4" | "iv" => Some(4),
            _ => None,
        };
        if let Some(n) = parsed_n {
            num = Some(n);
            stem = tokens[..tokens.len() - 1].join(" ");
        }
    } else if tokens.len() == 1 {
        let tok = tokens[0];
        if let Some(last_ch) = tok.chars().last() {
            if matches!(last_ch, '1'..='4') && tok.len() >= 2 {
                let prefix = &tok[..tok.len() - 1];
                if prefix.chars().all(|c| c.is_ascii_alphabetic()) {
                    num = Some((last_ch as u8) - b'0');
                    stem = prefix.to_string();
                }
            }
        }
    }

    let compact_stem = stem.replace(' ', "");
    let family = match compact_stem.as_str() {
        "solo" | "soli" | "sol" | "soliste" | "solistes" | "lead" | "chanteur" | "chanteuse" => {
            Some("solo")
        }
        "s" | "sop" | "sopr" | "soprano" | "sopranos" | "sopran" => Some("soprano"),
        "ms" | "mez" | "mezzo" | "mezzosoprano" => Some("mezzo"),
        "a" | "alt" | "alto" | "altos" | "contralto" | "c" => Some("alto"),
        "t" | "ten" | "tenor" | "tenors" => Some("tenor"),
        "bar" | "bary" | "baryton" | "baritone" | "baritones" => Some("baritone"),
        "b" | "bas" | "bass" | "basse" | "basses" => Some("bass"),
        "choeur" | "choir" | "ch" | "tutti" => Some("choir"),
        "piano" | "pno" | "acc" | "accompagnement" => Some("piano"),
        _ => None,
    };

    (norm, family, num)
}

fn voice_label_match_score(staff_label: &str, canonical_labels: &[String]) -> i32 {
    if canonical_labels.is_empty() {
        return 0;
    }
    let (s_norm, s_fam, s_num) = parse_voice_label_identity(staff_label);
    if s_norm.is_empty() {
        return 0;
    }
    let mut best = i32::MIN;
    for canon in canonical_labels {
        let (c_norm, c_fam, c_num) = parse_voice_label_identity(canon);
        if c_norm.is_empty() {
            continue;
        }
        let sc = if s_norm == c_norm {
            500
        } else if let (Some(sf), Some(cf)) = (s_fam, c_fam) {
            if sf == cf {
                match (s_num, c_num) {
                    (a, b) if a == b => 450,
                    (Some(_), Some(_)) => -350,
                    _ => 120,
                }
            } else {
                -350
            }
        } else if s_num == c_num && (c_norm.starts_with(&s_norm) || s_norm.starts_with(&c_norm)) {
            240
        } else {
            -120
        };
        if sc > best {
            best = sc;
        }
    }
    if best == i32::MIN {
        0
    } else {
        best
    }
}

fn collect_canonical_voice_labels(pages: &[RasterizedPage], voice_count: usize) -> Vec<Vec<String>> {
    let mut labels_per_voice: Vec<Vec<String>> = vec![Vec::new(); voice_count];
    if voice_count == 0 {
        return labels_per_voice;
    }
    for page in pages {
        for sys in &page.systems {
            if sys.len() != voice_count {
                continue;
            }
            for (slot, &staff_idx) in sys.iter().enumerate() {
                if let Some(Some(lbl)) = page.staff_labels.get(staff_idx) {
                    let norm = normalize_voice_label_ascii(lbl);
                    if norm.is_empty() {
                        continue;
                    }
                    let exists = labels_per_voice[slot]
                        .iter()
                        .any(|existing| normalize_voice_label_ascii(existing) == norm);
                    if !exists {
                        labels_per_voice[slot].push(lbl.clone());
                    }
                }
            }
        }
    }
    labels_per_voice
}

fn build_choral_parts_from_pages(pages: &[RasterizedPage], voice_count: usize) -> Vec<PartConfig> {
    let mut parts = build_choral_parts(voice_count);
    let canonical = collect_canonical_voice_labels(pages, voice_count);
    for (idx, part) in parts.iter_mut().enumerate() {
        if let Some(cands) = canonical.get(idx) {
            // Préfère le nom complet le plus explicite (ex. `Soprano` plutôt que `S.`, `Alto 1` plutôt que `A1`).
            if let Some(best) = cands.iter().max_by_key(|s| {
                let no_dot = if s.ends_with('.') { 0usize } else { 4usize };
                s.chars().count() + no_dot
            }) {
                part.label = best.trim().to_string();
            }
        }
    }
    parts
}

fn build_choral_parts(voice_count: usize) -> Vec<PartConfig> {
    let default_labels: &[&str] = match voice_count {
        1 => &["Voix 1"],
        2 => &["Voix 1 (Soprano)", "Voix 2 (Alto)"],
        3 => &["Soprano", "Alto", "Baryton"],
        4 => &["Soprano", "Alto", "Ténor", "Basse"],
        _ => &[],
    };

    (0..voice_count)
        .map(|idx| {
            let label = default_labels
                .get(idx)
                .map(|s| (*s).to_string())
                .unwrap_or_else(|| format!("Voix {}", idx + 1));
            PartConfig {
                part_id: format!("P{}", idx + 1),
                label,
                midi_channel: AudioEngine::assign_midi_channel(idx),
                gm_program: 0,
                octave_offset: 0,
                mix_mode: MixMode::Normal,
                volume: 1.0,
            }
        })
        .collect()
}

/// Rend les pages d'un `source.pdf` embarqué à 150 DPI pour la vue Raster superposée / côte à côte.
pub fn render_source_pdf_previews(
    pdf_bytes: &[u8],
    show_guides: bool,
) -> Result<Vec<SourcePdfPagePreview>, String> {
    let pdf = Pdf::new(Arc::new(pdf_bytes.to_vec()))
        .map_err(|err| format!("Impossible d'ouvrir le source.pdf : {err:?}"))?;

    let pages = pdf.pages();
    let cache = RenderCache::new();
    let interpreter_settings = InterpreterSettings::default();
    let render_settings = RenderSettings::default();
    let mut previews = Vec::with_capacity(pages.len());

    for (idx, page) in pages.iter().enumerate() {
        let (pt_w, pt_h) = page.render_dimensions();
        let target_scale = TARGET_PREVIEW_DPI / PDF_POINTS_PER_INCH;
        let max_scale = (2400.0 / pt_w.max(pt_h).max(1.0)).min(target_scale);
        let scale = max_scale.max(1.0);

        let pixmap = hayro::render(
            page,
            &cache,
            &interpreter_settings,
            &render_settings,
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
            },
        );

        let width = pixmap.width() as u32;
        let height = pixmap.height() as u32;
        let mut gray = Vec::with_capacity((width as usize) * (height as usize));
        for px in pixmap.data() {
            let luma = ((px.r as u32 * 77 + px.g as u32 * 150 + px.b as u32 * 29) >> 8) as u8;
            gray.push(luma);
        }

        let staves = if show_guides {
            let threshold = compute_otsu_threshold(&gray);
            detect_five_line_staves(&gray, width as usize, height as usize, threshold)
        } else {
            Vec::new()
        };

        let image_data_url = render_preview_data_url(
            &gray,
            width,
            height,
            &staves,
            OVERLAY_PREVIEW_MAX_WIDTH,
            show_guides,
        )?;

        previews.push(SourcePdfPagePreview {
            page_number: idx + 1,
            width,
            height,
            staves_detected: staves.len(),
            image_data_url,
        });
    }

    Ok(previews)
}

/// Calcule les bornes `(x_min, y_min, x_max, y_max)` d'une portée en coupant proprement
/// sur la ligne horizontale d'encre minimale entre deux portées adjacentes afin de ne jamais
/// emprunter de notes, hampes ou paroles à la portée du dessus ni du dessous.
pub fn compute_staff_crop_bounds(
    gray: &[u8],
    page_width: u32,
    page_height: u32,
    staves: &[DetectedStaff],
    staff_idx: usize,
) -> (u32, u32, u32, u32) {
    let staff = &staves[staff_idx];
    let unit = staff.unit_size();
    let max_vertical_margin = 4.0 * unit;

    let x_min = staff.x_min.saturating_sub(2);
    let x_max = (staff.x_max + 4).min(page_width);

    let above_seam = if staff_idx > 0 {
        find_inter_staff_seam_y(
            gray,
            page_width,
            page_height,
            x_min,
            x_max,
            staves[staff_idx - 1].y_bottom,
            staff.y_top,
        )
    } else {
        0
    };

    let below_seam = if staff_idx + 1 < staves.len() {
        find_inter_staff_seam_y(
            gray,
            page_width,
            page_height,
            x_min,
            x_max,
            staff.y_bottom,
            staves[staff_idx + 1].y_top,
        )
    } else {
        page_height
    };

    let y_min = ((staff.y_top as f32) - max_vertical_margin)
        .max(above_seam as f32)
        .max(0.0) as u32;
    let y_max = ((staff.y_bottom as f32) + max_vertical_margin)
        .min(below_seam as f32)
        .min(page_height as f32) as u32;

    (x_min, y_min, x_max, y_max.max(y_min + 1))
}

/// Transformation géométrique exacte entre le canevas `1280×256` de `homr`
/// et les coordonnées pixels 300 DPI de la page d'origine.
#[derive(Debug, Clone, Copy)]
struct StaffCanvasTransform {
    src_x0: u32,
    src_y0: u32,
    scale_x: f32,
    scale_y: f32,
    y_offset: f32,
}

impl StaffCanvasTransform {
    fn canvas_to_page(&self, ax: f32, ay: f32) -> (f32, f32) {
        (
            (self.src_x0 as f32) + ax * self.scale_x,
            (self.src_y0 as f32) + (ay - self.y_offset) * self.scale_y,
        )
    }
}

/// Prépare le tenseur `1280×256` nettoyé pour `homr` :
/// - Coupe verticalement sur les coutures blanches inter-portées (`compute_staff_crop_bounds`).
/// - Recadre horizontalement au ras de la portée (`staff.x_min..staff.x_max`) pour exclure
///   totalement les accolades chorales `[` / `{` et noms de pupitres tout en maximisant
///   la résolution des têtes de notes dans le canevas `1280×256`.
/// - Supprime les prolongements verticaux de la barre de système au-dessus de `y_top` et
///   en dessous de `y_bottom` sur le bord gauche de la portée.
fn prepare_clean_staff_tensor(
    page_gray: &[u8],
    page_width: u32,
    page_height: u32,
    staves: &[DetectedStaff],
    staff_idx: usize,
) -> (Vec<f32>, StaffCanvasTransform) {
    let staff = &staves[staff_idx];
    let (_, y_min, _, y_max) =
        compute_staff_crop_bounds(page_gray, page_width, page_height, staves, staff_idx);

    let src_x0 = staff.x_min.saturating_sub(1).min(page_width.saturating_sub(1));
    let src_x1 = (staff.x_max + 2).min(page_width).max(src_x0 + 1);
    let crop_w = src_x1 - src_x0;
    let crop_h = y_max.saturating_sub(y_min).max(1);

    let mut clean_buf = vec![255u8; (crop_w as usize) * (crop_h as usize)];
    let pw = page_width as usize;
    let cw = crop_w as usize;

    for cy in 0..crop_h {
        let src_y = y_min + cy;
        let src_row = (src_y as usize) * pw;
        let dst_row = (cy as usize) * cw;
        let is_outside_staff_y =
            src_y + 2 < staff.y_top || src_y > staff.y_bottom + 2;

        for cx in 0..crop_w {
            // Coupe les prolongements verticaux de la barre de liaison inter-portées sur le bord gauche.
            if is_outside_staff_y && cx <= 6 {
                continue;
            }
            let src_x = (src_x0 + cx) as usize;
            clean_buf[dst_row + (cx as usize)] = page_gray[src_row + src_x];
        }
    }

    // Reproduit le ratio exact de `prepare_staff_tensor` pour la rétro-projection des coordonnées d'attention.
    let tr_ratio = 256.0_f32 / 1280.0_f32;
    let crop_ratio = (crop_h as f32) / (crop_w as f32);
    let (new_w, new_h) = if crop_ratio > tr_ratio {
        (
            ((crop_w as f32 / crop_h as f32) * 256.0).round().clamp(1.0, 1280.0),
            256.0_f32,
        )
    } else {
        (
            1280.0_f32,
            ((crop_h as f32 / crop_w as f32) * 1280.0).round().clamp(1.0, 256.0),
        )
    };
    let y_offset = ((256.0 - new_h) / 2.0).floor();
    let xform = StaffCanvasTransform {
        src_x0,
        src_y0: y_min,
        scale_x: (crop_w as f32) / new_w,
        scale_y: (crop_h as f32) / new_h,
        y_offset,
    };

    let tensor = prepare_staff_tensor(&clean_buf, crop_w, crop_h, 0, 0, crop_w, crop_h);
    (tensor, xform)
}

/// Vérifie la cohérence visuelle entre la hauteur prédite par le Transformer `homr` et
/// la position réelle de la tête de note noire sur le raster 300 DPI (via les coordonnées
/// d'attention `(x, y)` + les 5 lignes de portée détectées).
///
/// Corrige en particulier les dérives de clef (ex. notes graves en clef de Fa lues en clef de Sol
/// comme `D4#` ou `C5#` dans le vide au-dessus de la portée alors que la tête de note réelle
/// se trouve sous la ligne 1 en `F2#`).
fn verify_and_correct_note_pitches_from_pixels(
    page_gray: &[u8],
    page_width: u32,
    page_height: u32,
    staff: &DetectedStaff,
    xform: &StaffCanvasTransform,
    symbols: &mut Vec<DecodedSymbol>,
    expected_measure_ticks: u32,
    override_internal_bars: Option<&[u32]>,
) {
    let unit = staff.unit_size();
    if unit < 6.0 || symbols.is_empty() {
        return;
    }

    // Identifie les symboles faisant partie d'un accord (plusieurs têtes à la même abscisse) pour ne pas y toucher.
    let mut is_in_chord = vec![false; symbols.len()];
    for i in 0..symbols.len() {
        if symbols[i].rhythm == "chord" {
            if i > 0 {
                is_in_chord[i - 1] = true;
            }
            if i + 1 < symbols.len() {
                is_in_chord[i + 1] = true;
            }
        }
    }

    // Passe 0 (la plus précise) : alignement 1-à-1 par mesure entre les vraies têtes de notes
    // détectées sur le raster 300 DPI (en ordre gauche -> droite) et les notes prédites par `homr`,
    // avec réparation guidée par les pixels en cas de note hallucinée (+1) ou manquante (-1).
    let aligned_by_measure = align_measure_noteheads_from_pixels(
        page_gray,
        page_width,
        page_height,
        staff,
        symbols,
        &is_in_chord,
        expected_measure_ticks,
        override_internal_bars,
    );

    // Recalcule `is_in_chord` si des notes manquantes ont été insérées par la passe 0.
    let mut is_in_chord = vec![false; symbols.len()];
    for i in 0..symbols.len() {
        if symbols[i].rhythm == "chord" {
            if i > 0 {
                is_in_chord[i - 1] = true;
            }
            if i + 1 < symbols.len() {
                is_in_chord[i + 1] = true;
            }
        }
    }

    let mut bottom_line_diatonic: Option<i32> = None;
    let mut key_fifths: i8 = 0;
    let mut measure_printed_accidentals: std::collections::HashSet<char> =
        std::collections::HashSet::new();

    for i in 0..symbols.len() {
        let tok = symbols[i].rhythm.as_str();
        if tok.contains("barline") || tok.contains("repeat") {
            measure_printed_accidentals.clear();
            continue;
        }
        if let Some(d) = clef_bottom_line_diatonic(tok) {
            bottom_line_diatonic = Some(d);
            continue;
        }
        if let Some(k) = tok.strip_prefix("keySignature_") {
            if let Ok(f) = k.parse::<i8>() {
                key_fifths = f.clamp(-7, 7);
            }
            continue;
        }
        if aligned_by_measure[i] {
            continue;
        }
        let is_filled = is_filled_note_rhythm(tok);
        let is_hollow = !is_filled && is_hollow_note_rhythm(tok);
        if !is_filled && !is_hollow {
            continue;
        }

        let Some(base_diatonic) = bottom_line_diatonic else {
            continue;
        };
        let Some((ax, ay)) = symbols[i].attention else {
            continue;
        };
        let Some((mut cur_step, cur_oct)) = parse_simple_pitch(&symbols[i].pitch) else {
            continue;
        };

        let (px, py) = xform.canvas_to_page(ax, ay);
        if px < (staff.x_min as f32) || px > (staff.x_max as f32) {
            continue;
        }

        let pred_diatonic = diatonic_index(cur_step, cur_oct);
        let pred_half_step = pred_diatonic - base_diatonic;
        let attn_half_step = ((staff.y_bottom as f32) - py) / (unit * 0.5);
        let y_pred = (staff.y_bottom as f32) - (pred_half_step as f32) * (unit * 0.5);
        let vertical_mismatch = ((pred_half_step as f32) - attn_half_step).abs();
        let is_extreme_off_staff = pred_half_step < -6 || pred_half_step > 13;

        // Pour les notes en accord (divisi), on ne touche qu'aux dérives extrêmes de clef (±12 degrés
        // diatoniques dans le vide hors portée, ex. `D3` au lieu de `B4` sous un `D5` en clef de Sol),
        // en vérifiant strictement la position équivalente `pred_half_step ± 12`.
        if is_in_chord[i] {
            if is_extreme_off_staff {
                let swap_step = if pred_half_step < -6 {
                    pred_half_step + 12
                } else {
                    pred_half_step - 12
                };
                let swap_y = (staff.y_bottom as f32) - (swap_step as f32) * (unit * 0.5);
                let (pred_score, swap_score, swap_cx) = if is_filled {
                    let (pf, _) = best_notehead_fill_at_y(
                        page_gray,
                        page_width,
                        page_height,
                        px,
                        y_pred,
                        unit,
                        1.35 * unit,
                    );
                    let (sf, scx) = best_notehead_fill_at_y(
                        page_gray,
                        page_width,
                        page_height,
                        px,
                        swap_y,
                        unit,
                        2.20 * unit,
                    );
                    (pf, sf, scx)
                } else {
                    let (pr, _) = best_hollow_ring_at_y(
                        page_gray,
                        page_width,
                        page_height,
                        px,
                        y_pred,
                        unit,
                        1.35 * unit,
                    );
                    let (sr, scx) = best_hollow_ring_at_y(
                        page_gray,
                        page_width,
                        page_height,
                        px,
                        swap_y,
                        unit,
                        2.20 * unit,
                    );
                    (pr, sr, scx)
                };
                if pred_score < 0.42 && swap_score >= 0.55 {
                    let (new_step, new_oct) = diatonic_to_pitch(base_diatonic + swap_step);
                    symbols[i].pitch = format!("{new_step}{new_oct}");
                    let has_glyph = has_printed_accidental_left_of(
                        page_gray,
                        page_width,
                        page_height,
                        staff,
                        swap_cx,
                        swap_y,
                        unit,
                    );
                    if !has_glyph && !measure_printed_accidentals.contains(&new_step) {
                        symbols[i].lift =
                            key_signature_lift_str(key_fifths, new_step).to_string();
                    } else if has_glyph {
                        measure_printed_accidentals.insert(new_step);
                    }
                }
            }
            continue;
        }

        // Fallback pour les notes blanches/rondes (`note_2`, `note_1`) :
        // 1) corrige les dérives majeures de clef (`D3` au lieu de `B4`, `D5#` au lieu de `F#3`),
        // 2) vérifie aussi les altérations hors armure (ex. bécarre fantôme sur une ronde `G♮4` -> `G♯4` en mes. 24).
        if is_hollow {
            let mut hollow_cx = px;
            let mut hollow_cy = y_pred;
            let mut hollow_step = cur_step;
            let mut hollow_pitch_corrected = false;

            let (pred_ring, pred_ring_cx) = best_hollow_ring_at_y(
                page_gray,
                page_width,
                page_height,
                px,
                y_pred,
                unit,
                2.0 * unit,
            );
            if pred_ring >= 0.45 {
                hollow_cx = pred_ring_cx;
            }

            if is_extreme_off_staff
                || (vertical_mismatch >= 4.5 && (pred_half_step < -5 || pred_half_step > 13))
            {
                if pred_ring < 0.45 {
                    let center_step = if is_extreme_off_staff {
                        if pred_half_step < -6 {
                            pred_half_step + 12
                        } else {
                            pred_half_step - 12
                        }
                    } else {
                        attn_half_step.round() as i32
                    };
                    let min_step = (center_step - 4).max(-6);
                    let max_step = (center_step + 4).min(14);
                    let mut best: Option<(i32, f32, f32, f32)> = None;
                    for s in min_step..=max_step {
                        let cand_y = (staff.y_bottom as f32) - (s as f32) * (unit * 0.5);
                        let (ring, cx) = best_hollow_ring_at_y(
                            page_gray,
                            page_width,
                            page_height,
                            px,
                            cand_y,
                            unit,
                            2.20 * unit,
                        );
                        if ring < 0.58 {
                            continue;
                        }
                        let ref_step = if is_extreme_off_staff {
                            center_step as f32
                        } else {
                            attn_half_step
                        };
                        let score = ring - 0.015 * ((s as f32) - ref_step).abs();
                        if best.map(|b| score > b.1).unwrap_or(true) {
                            best = Some((s, score, ring, cx));
                        }
                    }
                    if let Some((s, _, best_ring, best_cx)) = best {
                        if s != pred_half_step && best_ring >= pred_ring + 0.18 {
                            let (new_step, new_oct) = diatonic_to_pitch(base_diatonic + s);
                            symbols[i].pitch = format!("{new_step}{new_oct}");
                            hollow_step = new_step;
                            hollow_cx = best_cx;
                            hollow_cy = (staff.y_bottom as f32) - (s as f32) * (unit * 0.5);
                            hollow_pitch_corrected = true;
                        }
                    }
                }
            }

            // Passe B sur blanches/rondes : vérifie qu'une altération contredisant l'armure est bien imprimée.
            let key_lift = key_signature_lift_str(key_fifths, hollow_step);
            let cur_lift = symbols[i].lift.as_str();
            let contradicts_key = match cur_lift {
                "#" | "##" | "b" | "bb" => cur_lift != key_lift,
                "N" | "_" | "." => key_lift != "_",
                _ => false,
            };
            if (hollow_pitch_corrected || contradicts_key)
                && !measure_printed_accidentals.contains(&hollow_step)
            {
                let has_glyph = has_printed_accidental_left_of(
                    page_gray,
                    page_width,
                    page_height,
                    staff,
                    hollow_cx,
                    hollow_cy,
                    unit,
                );
                if has_glyph {
                    measure_printed_accidentals.insert(hollow_step);
                } else {
                    symbols[i].lift = key_lift.to_string();
                }
            }
            continue;
        }

        let (pred_fill, mut note_cx) = best_notehead_fill_at_y(
            page_gray,
            page_width,
            page_height,
            px,
            y_pred,
            unit,
            1.35 * unit,
        );
        let mut note_cy = y_pred;
        let mut pitch_was_corrected = false;

        // Passe A : corrige les dérives majeures de clef (>= 4.5 demi-interlignes) ou les notes
        // projetées hors portée (±4 lignes supplémentaires, dont `y_pred` tombe souvent dans les
        // paroles de la portée voisine).
        let can_try_clef_fix = (vertical_mismatch >= 4.5 && pred_fill < 0.42)
            || (is_extreme_off_staff && (pred_fill < 0.42 || vertical_mismatch >= 4.5));
        if can_try_clef_fix {
            let swap_step = if pred_half_step < -6 {
                pred_half_step + 12
            } else {
                pred_half_step - 12
            };
            let (min_step, max_step, ref_step, dx_search) = if is_extreme_off_staff {
                (-3, 11, swap_step as f32, 3.2 * unit)
            } else {
                let c = attn_half_step.round() as i32;
                ((c - 4).max(-6), (c + 4).min(14), attn_half_step, 1.50 * unit)
            };

            let mut best: Option<(i32, f32, f32, f32)> = None; // (step, score, fill, cx)
            for s in min_step..=max_step {
                let cand_y = (staff.y_bottom as f32) - (s as f32) * (unit * 0.5);
                let (fill, cx) = best_notehead_fill_at_y(
                    page_gray,
                    page_width,
                    page_height,
                    px,
                    cand_y,
                    unit,
                    dx_search,
                );
                if fill < 0.52 {
                    continue;
                }
                let score = fill - 0.012 * ((s as f32) - ref_step).abs();
                if best.map(|b| score > b.1).unwrap_or(true) {
                    best = Some((s, score, fill, cx));
                }
            }

            if let Some((s, _, best_fill, best_cx)) = best {
                let beats_pred = if is_extreme_off_staff && vertical_mismatch >= 4.5 {
                    best_fill >= 0.72
                } else {
                    best_fill >= pred_fill + 0.20
                };
                if s != pred_half_step && beats_pred {
                    let (new_step, new_oct) = diatonic_to_pitch(base_diatonic + s);
                    cur_step = new_step;
                    symbols[i].pitch = format!("{new_step}{new_oct}");
                    symbols[i].lift = key_signature_lift_str(key_fifths, new_step).to_string();
                    note_cx = best_cx;
                    note_cy = (staff.y_bottom as f32) - (s as f32) * (unit * 0.5);
                    pitch_was_corrected = true;
                }
            }
        }

        // Passe B : vérification visuelle des altérations accidentelles contredisant l'armure.
        // Si `homr` prédit une altération hors armure (ex. `G♮` ou `D♯` en La majeur) alors qu'aucun
        // signe d'altération (`♮`/`♯`/`♭`) n'est imprimé à gauche de la tête de note (ni plus tôt dans
        // la mesure), on rabat la note sur l'armure courante.
        let key_lift = key_signature_lift_str(key_fifths, cur_step);
        let cur_lift = symbols[i].lift.as_str();
        let contradicts_key = match cur_lift {
            "#" | "##" | "b" | "bb" => cur_lift != key_lift,
            "N" | "_" | "." => key_lift != "_",
            _ => false,
        };

        if contradicts_key && !measure_printed_accidentals.contains(&cur_step) {
            let head_confirmed = pitch_was_corrected || pred_fill >= 0.42;
            if head_confirmed {
                let has_glyph = has_printed_accidental_left_of(
                    page_gray,
                    page_width,
                    page_height,
                    staff,
                    note_cx,
                    note_cy,
                    unit,
                );
                if has_glyph {
                    measure_printed_accidentals.insert(cur_step);
                } else {
                    symbols[i].lift = key_lift.to_string();
                }
            } else if pitch_was_corrected {
                symbols[i].lift = key_lift.to_string();
            }
        }
    }
}

fn is_filled_note_rhythm(tok: &str) -> bool {
    let Some(kern) = tok.strip_prefix("note_") else {
        return false;
    };
    if kern.contains('G') {
        return false;
    }
    let digits: String = kern.chars().take_while(|c| c.is_ascii_digit()).collect();
    matches!(digits.parse::<u32>(), Ok(n) if n >= 4)
}

fn is_half_note_rhythm(tok: &str) -> bool {
    let Some(kern) = tok.strip_prefix("note_") else {
        return false;
    };
    if kern.contains('G') {
        return false;
    }
    let digits: String = kern.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits == "2"
}

fn is_whole_note_rhythm(tok: &str) -> bool {
    let Some(kern) = tok.strip_prefix("note_") else {
        return false;
    };
    if kern.contains('G') {
        return false;
    }
    let digits: String = kern.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits == "1"
}

fn is_hollow_note_rhythm(tok: &str) -> bool {
    let Some(kern) = tok.strip_prefix("note_") else {
        return false;
    };
    if kern.contains('G') {
        return false;
    }
    let digits: String = kern.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits == "1" || digits == "2"
}

fn clef_bottom_line_diatonic(tok: &str) -> Option<i32> {
    let rest = tok.strip_prefix("clef_")?;
    let base = rest
        .strip_suffix("_8vb")
        .or_else(|| rest.strip_suffix("_8va"))
        .unwrap_or(rest);
    match base {
        "G2" => Some(diatonic_index('E', 4)),
        "G1" => Some(diatonic_index('G', 4)),
        "F4" => Some(diatonic_index('G', 2)),
        "F3" => Some(diatonic_index('B', 2)),
        "C1" => Some(diatonic_index('C', 4)),
        "C2" => Some(diatonic_index('A', 3)),
        "C3" => Some(diatonic_index('F', 3)),
        "C4" => Some(diatonic_index('D', 3)),
        _ => None,
    }
}

fn diatonic_index(step: char, octave: i32) -> i32 {
    let offset = match step {
        'C' => 0,
        'D' => 1,
        'E' => 2,
        'F' => 3,
        'G' => 4,
        'A' => 5,
        'B' => 6,
        _ => 0,
    };
    octave * 7 + offset
}

fn diatonic_to_pitch(idx: i32) -> (char, i32) {
    let oct = idx.div_euclid(7);
    let step = match idx.rem_euclid(7) {
        0 => 'C',
        1 => 'D',
        2 => 'E',
        3 => 'F',
        4 => 'G',
        5 => 'A',
        _ => 'B',
    };
    (step, oct)
}

fn parse_simple_pitch(tok: &str) -> Option<(char, i32)> {
    let mut chars = tok.chars();
    let step = chars.next()?;
    if !matches!(step, 'A' | 'B' | 'C' | 'D' | 'E' | 'F' | 'G') {
        return None;
    }
    let oct = chars.as_str().parse::<i32>().ok()?;
    Some((step, oct))
}

fn key_signature_lift_str(fifths: i8, step: char) -> &'static str {
    const SHARPS: [char; 7] = ['F', 'C', 'G', 'D', 'A', 'E', 'B'];
    const FLATS: [char; 7] = ['B', 'E', 'A', 'D', 'G', 'C', 'F'];
    if fifths > 0 {
        let n = (fifths as usize).min(7);
        if SHARPS[..n].contains(&step) {
            return "#";
        }
    } else if fifths < 0 {
        let n = ((-fifths) as usize).min(7);
        if FLATS[..n].contains(&step) {
            return "b";
        }
    }
    "_"
}

/// Évalue la densité d'encre d'une tête de note pleine (ovale compact `0.38u × 0.28u`) autour de `(px, py)`,
/// en pénalisant les barres de ligature horizontales continues qui s'étendent d'un côté ou de l'autre.
/// Retourne `(meilleur_taux_remplissage, abscisse_cx_optimale)`.
fn best_notehead_fill_at_y(
    gray: &[u8],
    w: u32,
    h: u32,
    px: f32,
    py: f32,
    unit: f32,
    dx_max: f32,
) -> (f32, f32) {
    let rx = (0.38 * unit).max(2.0);
    let ry = (0.28 * unit).max(2.0);
    let rx_i = rx.ceil() as i32;
    let ry_i = ry.ceil() as i32;
    let step_x = (unit * 0.18).max(1.5);
    let y_center = py.round() as i32;

    if y_center - ry_i < 0 || y_center + ry_i >= (h as i32) {
        return (0.0, px);
    }

    let mut best = 0.0_f32;
    let mut best_cx = px;
    let mut dx = -dx_max;
    while dx <= dx_max + 0.1 {
        let cx = (px + dx).round() as i32;
        if cx - rx_i >= 0 && cx + rx_i < (w as i32) {
            for dy_off in [-1i32, 0, 1] {
                let cy = y_center + dy_off;
                if cy - ry_i < 0 || cy + ry_i >= (h as i32) {
                    continue;
                }
                let mut total = 0u32;
                let mut dark = 0u32;
                for oy in -ry_i..=ry_i {
                    let ny = (oy as f32) / ry;
                    let row = ((cy + oy) as usize) * (w as usize);
                    for ox in -rx_i..=rx_i {
                        let nx = (ox as f32) / rx;
                        if nx * nx + ny * ny <= 1.0 {
                            total += 1;
                            if gray[row + ((cx + ox) as usize)] < 175 {
                                dark += 1;
                            }
                        }
                    }
                }
                if total == 0 {
                    continue;
                }
                let fill = (dark as f32) / (total as f32);
                if fill > best {
                    // Écarte les ligatures horizontales épaisses (même aux extrémités d'une ligature de 2 croches) :
                    // une ligature reste épaisse (>= 4 px en hauteur) loin à gauche OU loin à droite.
                    let is_thick_beam_side = |dir: i32| -> bool {
                        let d1 = (0.85 * unit).round() as i32;
                        let d2 = (1.35 * unit).round() as i32;
                        let mut thick_cols = 0u32;
                        let mut checked = 0u32;
                        let mut d = d1;
                        while d <= d2 {
                            let sx = (cx + dir * d).clamp(0, w as i32 - 1) as usize;
                            let mut col_dark = 0u32;
                            for oy in -3i32..=3 {
                                let r = ((cy + oy).clamp(0, h as i32 - 1) as usize) * (w as usize);
                                if gray[r + sx] < 150 {
                                    col_dark += 1;
                                }
                            }
                            if col_dark >= 4 {
                                thick_cols += 1;
                            }
                            checked += 1;
                            d += 2;
                        }
                        checked > 0 && thick_cols * 4 >= checked * 3
                    };
                    if is_thick_beam_side(-1) || is_thick_beam_side(1) {
                        continue;
                    }
                    best = fill;
                    best_cx = cx as f32;
                }
            }
        }
        dx += step_x;
    }

    (best, best_cx)
}

/// Vérifie la présence visuelle d'un signe d'altération imprimé (`♮`, `♯`, `♭`) immédiatement
/// à gauche d'une tête de note `(note_cx, note_cy)` : un glyphe d'altération comporte au moins
/// une colonne avec un trait vertical continu d'au moins `0.65 × unit` de hauteur, SANS être
/// une barre de mesure verticale traversant les 5 lignes de la portée.
fn has_printed_accidental_left_of(
    gray: &[u8],
    w: u32,
    h: u32,
    staff: &DetectedStaff,
    note_cx: f32,
    note_cy: f32,
    unit: f32,
) -> bool {
    let x0 = ((note_cx - 1.85 * unit).round() as i32).max(0) as usize;
    let x1 = ((note_cx - 0.78 * unit).round() as i32).clamp(0, w as i32 - 1) as usize;
    let y0 = ((note_cy - 1.05 * unit).round() as i32).max(0) as usize;
    let y1 = ((note_cy + 1.05 * unit).round() as i32).clamp(0, h as i32 - 1) as usize;
    if x1 <= x0 + 2 || y1 <= y0 + 4 {
        return false;
    }

    let min_vertical_run = (0.65 * unit).round().max(6.0) as usize;
    let pw = w as usize;
    let sy0 = (staff.y_top as usize).min(h as usize - 1);
    let sy1 = (staff.y_bottom as usize).min(h as usize - 1);
    let staff_span = sy1.saturating_sub(sy0) + 1;

    for x in x0..=x1 {
        let mut cur_run = 0usize;
        let mut max_run = 0usize;
        for y in y0..=y1 {
            if gray[y * pw + x] < 170 {
                cur_run += 1;
                if cur_run > max_run {
                    max_run = cur_run;
                }
            } else {
                cur_run = 0;
            }
        }
        if max_run >= min_vertical_run {
            // Exclut les barres de mesure verticales (trait sombre traversant >= 85% des 5 lignes).
            if staff_span >= 12 {
                let mut staff_dark = 0usize;
                for y in sy0..=sy1 {
                    if gray[y * pw + x] < 170 {
                        staff_dark += 1;
                    }
                }
                if staff_dark * 100 >= staff_span * 85 {
                    continue;
                }
            }
            return true;
        }
    }

    false
}

/// Calcule la durée en ticks (48 ticks = 1 noire, 192 ticks = 1 ronde) d'un token `homr`.
fn symbol_duration_ticks(rhythm: &str, expected_measure_ticks: u32) -> u32 {
    let kern = if let Some(k) = rhythm.strip_prefix("note_") {
        k
    } else if let Some(k) = rhythm.strip_prefix("rest_") {
        if k.ends_with('m') {
            return expected_measure_ticks;
        }
        k
    } else {
        return 0;
    };

    if kern.contains('G') {
        return 0;
    }
    let dots = kern.chars().filter(|&c| c == '.').count().min(2) as u8;
    let digits: String = kern.chars().take_while(|c| c.is_ascii_digit()).collect();
    let base: u32 = digits.parse().unwrap_or(4);
    if base == 0 {
        return expected_measure_ticks;
    }
    if rhythm.starts_with("rest_") && base == 1 && dots == 0 {
        return expected_measure_ticks;
    }
    let mut ticks = (192.0_f64 / (base as f64)).round().max(1.0) as u32;
    if dots > 0 {
        let mut add = ticks / 2;
        for _ in 0..dots {
            ticks += add;
            add /= 2;
        }
    }
    ticks
}

fn ticks_to_filled_rhythm(ticks: u32) -> Option<&'static str> {
    match ticks {
        8 => Some("note_24"),
        12 => Some("note_16"),
        16 => Some("note_12"),
        18 => Some("note_16."),
        24 => Some("note_8"),
        32 => Some("note_6"),
        36 => Some("note_8."),
        48 => Some("note_4"),
        72 => Some("note_4."),
        _ => None,
    }
}

/// Déduit la durée cible d'une mesure (en ticks de 48/noire) lorsqu'une signature rythmique
/// apparaît explicitement sur la portée (vote sur l'ensemble des mesures complètes afin qu'une
/// anacrouse en mesure 1 — ex. 2 noires avant du 3/4 — ne fasse pas inférer du 2/4).
fn infer_staff_expected_measure_ticks(symbols: &[DecodedSymbol]) -> Option<u32> {
    let mut explicit_ticks: Option<u32> = None;
    let mut denom: Option<u32> = None;
    let mut cur_ticks = 0u32;
    let mut cur_is_whole_rest_only = true;
    let mut saw_timed = false;
    let mut in_chord = false;
    let mut measure_ticks: Vec<(u32, bool)> = Vec::new();

    for sym in symbols {
        let tok = sym.rhythm.as_str();
        if tok == "chord" {
            in_chord = true;
            continue;
        }
        if let Some((exp_b, d)) = parse_time_signature_token_omr(tok) {
            if let Some(b) = exp_b {
                let beat_ticks = (192u32 / (d as u32)).max(1);
                explicit_ticks = Some((b as u32) * beat_ticks);
            }
            denom = Some(d as u32);
            measure_ticks.clear();
            cur_ticks = 0;
            cur_is_whole_rest_only = true;
            saw_timed = false;
            continue;
        }
        if tok.contains("barline") || tok.contains("repeat") {
            if saw_timed {
                if denom.is_some() {
                    measure_ticks.push((cur_ticks, cur_is_whole_rest_only));
                }
                cur_ticks = 0;
                cur_is_whole_rest_only = true;
                saw_timed = false;
                in_chord = false;
            }
            continue;
        }
        if tok.starts_with("note_") || tok.starts_with("rest_") {
            saw_timed = true;
            if tok != "rest_1" && tok != "rest_0" {
                cur_is_whole_rest_only = false;
            }
            if !in_chord {
                cur_ticks += symbol_duration_ticks(tok, 192);
            }
            in_chord = false;
        }
    }
    if saw_timed && denom.is_some() {
        measure_ticks.push((cur_ticks, cur_is_whole_rest_only));
    }

    if let Some(et) = explicit_ticks {
        return Some(et);
    }

    let d = denom?;
    let beat_ticks = 192 / d;
    if beat_ticks == 0 {
        return Some(if d == 8 { 144 } else { 192 });
    }

    let vote_slice = if measure_ticks.len() >= 2 {
        // Privilégie les mesures après la 1re (évite les anacrouses) tout en gardant la 1re
        // si toutes les suivantes sont des silences entiers.
        let after_first: Vec<u32> = measure_ticks[1..]
            .iter()
            .filter(|&&(_, whole_rest)| !whole_rest)
            .map(|&(t, _)| t)
            .collect();
        if !after_first.is_empty() {
            after_first
        } else {
            measure_ticks.iter().map(|&(t, _)| t).collect()
        }
    } else {
        measure_ticks.iter().map(|&(t, _)| t).collect()
    };

    let mut votes: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
    for t in vote_slice {
        if t >= beat_ticks {
            let beats = ((t as f32) / (beat_ticks as f32)).round() as u32;
            if (1..=16).contains(&beats) {
                *votes.entry(beats * beat_ticks).or_insert(0) += 1;
            }
        }
    }

    votes
        .into_iter()
        .max_by(|(ta, wa), (tb, wb)| wa.cmp(wb).then_with(|| ta.cmp(tb)))
        .map(|(t, _)| t)
        .or_else(|| Some(if d == 8 { 144 } else { 192 }))
}

/// Détecte un point de prolongation (`.`) imprimé immédiatement à droite d'une tête de note `(note_cx, note_cy)`.
fn has_augmentation_dot_right_of(
    gray: &[u8],
    w: u32,
    h: u32,
    note_cx: f32,
    note_cy: f32,
    unit: f32,
) -> bool {
    let x0 = ((note_cx + 0.72 * unit).round() as i32).max(0);
    let x1 = ((note_cx + 1.48 * unit).round() as i32).min(w as i32 - 1);
    let y0 = ((note_cy - 0.55 * unit).round() as i32).max(0);
    let y1 = ((note_cy + 0.55 * unit).round() as i32).min(h as i32 - 1);
    if x1 <= x0 + 3 || y1 <= y0 + 3 {
        return false;
    }

    let r = (0.14 * unit).round().max(1.5) as i32;
    let pw = w as usize;
    for cy in (y0 + r)..=(y1 - r) {
        for cx in (x0 + r)..=(x1 - r) {
            if gray[(cy as usize) * pw + (cx as usize)] >= 145 {
                continue;
            }
            let mut inner_dark = 0u32;
            let mut inner_tot = 0u32;
            for oy in -r..=r {
                let row = ((cy + oy) as usize) * pw;
                for ox in -r..=r {
                    inner_tot += 1;
                    if gray[row + ((cx + ox) as usize)] < 165 {
                        inner_dark += 1;
                    }
                }
            }
            if inner_tot > 0 && inner_dark * 100 >= inner_tot * 72 {
                // Vérifie que ce n'est pas une ligne continue (clair à gauche ou au-dessus/en-dessous).
                let above_y = (cy - r - 2).max(0) as usize;
                let below_y = (cy + r + 2).min(h as i32 - 1) as usize;
                let left_x = (cx - r - 2).max(0) as usize;
                let right_x = (cx + r + 2).min(w as i32 - 1) as usize;
                let clear_v = gray[above_y * pw + (cx as usize)] > 195
                    && gray[below_y * pw + (cx as usize)] > 195;
                let clear_h = gray[(cy as usize) * pw + left_x] > 195
                    && gray[(cy as usize) * pw + right_x] > 195;
                if clear_v && clear_h {
                    return true;
                }
            }
        }
    }
    false
}

/// Transfère proprement les marqueurs de ligature/liaison d'un symbole supprimé vers un voisin
/// afin de ne pas casser un groupe de croches ou une liaison de prolongation.
fn transfer_slur_beam_on_drop(symbols: &mut [DecodedSymbol], drop_idx: usize, keep_idx: usize) {
    let dropped_slur = symbols[drop_idx].slur.clone();
    if dropped_slur.is_empty() || dropped_slur == "." || dropped_slur == "_" {
        return;
    }
    let mut parts: Vec<String> = if symbols[keep_idx].slur.is_empty()
        || symbols[keep_idx].slur == "."
        || symbols[keep_idx].slur == "_"
    {
        Vec::new()
    } else {
        symbols[keep_idx]
            .slur
            .split('_')
            .map(ToString::to_string)
            .collect()
    };
    for tag in dropped_slur.split('_') {
        if matches!(tag, "beamStart" | "beamStop" | "slurStart" | "slurStop")
            && !parts.iter().any(|p| p == tag)
        {
            if tag == "beamStart" {
                parts.retain(|p| p != "beamContinue");
            } else if tag == "beamStop" {
                parts.retain(|p| p != "beamContinue");
            }
            parts.push(tag.to_string());
        }
    }
    if !parts.is_empty() {
        symbols[keep_idx].slur = parts.join("_");
    }
}

/// Compte le nombre de mesures non vides dans une séquence décodée `homr` d'une portée.
fn count_decoded_measures(symbols: &[DecodedSymbol]) -> usize {
    let mut count = 0usize;
    let mut saw_timed = false;
    for sym in symbols {
        let tok = sym.rhythm.as_str();
        if tok.contains("barline") || tok.contains("repeat") {
            if saw_timed {
                count += 1;
                saw_timed = false;
            }
        } else if tok.starts_with("note_") || tok.starts_with("rest_") {
            saw_timed = true;
        }
    }
    if saw_timed {
        count += 1;
    }
    count.max(1)
}

#[derive(Debug, Default)]
struct StaffLeadingHeader {
    clef_idx: Option<usize>,
    clef_tok: Option<String>,
    key_idx: Option<usize>,
    key_fifths: Option<i8>,
    time_idx: Option<usize>,
    time_tok: Option<String>,
}

fn extract_leading_header(symbols: &[DecodedSymbol]) -> StaffLeadingHeader {
    let mut hdr = StaffLeadingHeader::default();
    for (i, sym) in symbols.iter().enumerate() {
        let tok = sym.rhythm.as_str();
        if tok.starts_with("note_")
            || tok.starts_with("rest_")
            || tok.contains("barline")
            || tok.contains("repeat")
        {
            break;
        }
        if tok.starts_with("clef_") && hdr.clef_idx.is_none() {
            hdr.clef_idx = Some(i);
            hdr.clef_tok = Some(tok.to_string());
        } else if let Some(k_str) = tok.strip_prefix("keySignature_") {
            if let Ok(f) = k_str.parse::<i8>() {
                if hdr.key_idx.is_none() {
                    hdr.key_idx = Some(i);
                    hdr.key_fifths = Some(f.clamp(-7, 7));
                }
            }
        } else if tok.starts_with("timeSignature/") && hdr.time_idx.is_none() {
            hdr.time_idx = Some(i);
            hdr.time_tok = Some(tok.to_string());
        }
    }
    hdr
}

fn make_header_symbol(rhythm: String) -> DecodedSymbol {
    let is_clef = rhythm.starts_with("clef_");
    DecodedSymbol {
        rhythm,
        pitch: if is_clef { "_".to_string() } else { ".".to_string() },
        lift: if is_clef { "_".to_string() } else { ".".to_string() },
        position: ".".to_string(),
        articulation: ".".to_string(),
        slur: ".".to_string(),
        attention: None,
    }
}

#[derive(Debug, Clone)]
struct ScoreReconciliationPlan {
    system_voice_assignments: Vec<Vec<usize>>,
    voice_consensus_clef: Vec<Option<String>>,
    system_keys: Vec<Option<i8>>,
}

fn clef_family_code(tok: &str) -> char {
    if tok.starts_with("clef_G") {
        'G'
    } else if tok.starts_with("clef_F") {
        'F'
    } else if tok.starts_with("clef_C") {
        'C'
    } else {
        '?'
    }
}

fn enumerate_increasing_voice_combos(
    start: usize,
    remaining: usize,
    voice_count: usize,
    cur: &mut Vec<usize>,
    out: &mut Vec<Vec<usize>>,
) {
    if remaining == 0 {
        out.push(cur.clone());
        return;
    }
    if start + remaining > voice_count {
        return;
    }
    for v in start..=(voice_count - remaining) {
        cur.push(v);
        enumerate_increasing_voice_combos(v + 1, remaining - 1, voice_count, cur, out);
        cur.pop();
    }
}

/// Associe les `k` portées d'un système (éventuellement partiel lorsque des voix sont tacets ou
/// masquées, ex. `[S, A1, A2, T, B]` sans `Soli`, `[T, B]`, ou entrées progressives `[S]`, `[S, T]`)
/// à une sous-suite strictement croissante de pupitres canoniques `0 <= v_0 < ... < v_{k-1} < voice_count`.
///
/// Critères par ordre de priorité :
/// 1. Correspondance d'étiquette de marge gauche du PDF (`Soli`, `S.`/`Soprano`, `A1`/`Alto 1`, `A2`/`Alto 2`, `T.`/`Ténor`, `B.`/`Basse`).
/// 2. Correspondance exacte de clef (`G2`, `G2_8vb`, `F4`) avec la clef canonique du pupitre.
/// 3. Continuité des voix qui chantaient réellement (avec notes, et pas uniquement des silences) au système précédent.
/// 4. Préférence naturelle des voix supérieures uniquement en cas d'égalité stricte.
fn assign_system_staves_to_voices(
    staff_clefs: &[Option<String>],
    canonical_clefs: &[Option<String>],
    staff_labels: &[Option<String>],
    canonical_labels: &[Vec<String>],
    prev_active_voices: Option<&[bool]>,
    prev_singing_voices: Option<&[bool]>,
    voice_count: usize,
) -> Vec<usize> {
    let k = staff_clefs.len().max(staff_labels.len());
    if k == 0 || voice_count == 0 {
        return Vec::new();
    }
    if k >= voice_count || voice_count > 12 {
        return (0..k).map(|s| s.min(voice_count - 1)).collect();
    }

    let mut combos: Vec<Vec<usize>> = Vec::new();
    let mut cur: Vec<usize> = Vec::with_capacity(k);
    enumerate_increasing_voice_combos(0, k, voice_count, &mut cur, &mut combos);

    let mut best_combo: Option<Vec<usize>> = None;
    let mut best_score = i32::MIN;

    for combo in combos {
        let mut score = 0i32;
        for (slot, &v) in combo.iter().enumerate() {
            if let (Some(sl), Some(cl)) = (
                staff_labels.get(slot).and_then(|o| o.as_deref()),
                canonical_labels.get(v),
            ) {
                score += voice_label_match_score(sl, cl);
            }
            if let (Some(sc), Some(cc)) = (
                staff_clefs.get(slot).and_then(|o| o.as_deref()),
                canonical_clefs.get(v).and_then(|c| c.as_deref()),
            ) {
                if sc == cc {
                    score += 100;
                } else if clef_family_code(sc) == clef_family_code(cc) {
                    score += 15;
                } else {
                    score -= 80;
                }
            }
            if prev_singing_voices
                .and_then(|prev| prev.get(v).copied())
                .unwrap_or(false)
            {
                score += 35;
            } else if prev_active_voices
                .and_then(|prev| prev.get(v).copied())
                .unwrap_or(false)
            {
                score += 12;
            }
            score += ((voice_count - v) as i32) * 3;
        }
        if score > best_score {
            best_score = score;
            best_combo = Some(combo);
        }
    }

    best_combo.unwrap_or_else(|| (0..k).collect())
}

/// Harmonise les affectations voix/système (en cas d'entrées progressives ou portées masquées),
/// les clefs (par pupitre à travers la partition) et les armures (par système entre toutes les voix,
/// tout en préservant les vraies modulations en cours de morceau) AVANT la passe pixel des hauteurs.
/// Raccourci sans étiquettes ni chiffrages PDF, utilisé par les tests ; l'import appelle
/// directement `reconcile_score_clefs_and_keys_with_labels`.
#[cfg(test)]
fn reconcile_score_clefs_and_keys(
    all_systems: &mut [&mut Vec<Vec<DecodedSymbol>>],
    voice_count: usize,
) -> ScoreReconciliationPlan {
    let empty_sys_labels: Vec<Vec<Option<String>>> = all_systems
        .iter()
        .map(|sys| vec![None; sys.len()])
        .collect();
    let empty_canon: Vec<Vec<String>> = vec![Vec::new(); voice_count];
    let empty_pdf_ts: Vec<Vec<Option<(u8, u8)>>> = all_systems
        .iter()
        .map(|sys| vec![None; sys.len()])
        .collect();
    reconcile_score_clefs_and_keys_with_labels(
        all_systems,
        &empty_sys_labels,
        &empty_canon,
        &empty_pdf_ts,
        voice_count,
    )
}

fn reconcile_score_clefs_and_keys_with_labels(
    all_systems: &mut [&mut Vec<Vec<DecodedSymbol>>],
    system_staff_labels: &[Vec<Option<String>>],
    canonical_voice_labels: &[Vec<String>],
    system_pdf_time_sigs: &[Vec<Option<(u8, u8)>>],
    voice_count: usize,
) -> ScoreReconciliationPlan {
    if all_systems.is_empty() || voice_count == 0 {
        return ScoreReconciliationPlan {
            system_voice_assignments: Vec::new(),
            voice_consensus_clef: vec![None; voice_count],
            system_keys: Vec::new(),
        };
    }

    // 1. Consensus de clef par pupitre (voix `0..voice_count`) sur l'ensemble des systèmes complets.
    let mut voice_clef_votes: Vec<std::collections::HashMap<String, usize>> =
        vec![std::collections::HashMap::new(); voice_count];
    let has_full_systems = all_systems.iter().any(|s| s.len() == voice_count);
    for sys in all_systems.iter() {
        if has_full_systems && sys.len() != voice_count {
            continue;
        }
        for (slot, staff_syms) in sys.iter().enumerate() {
            let v = slot.min(voice_count - 1);
            let hdr = extract_leading_header(staff_syms);
            if let Some(clef) = hdr.clef_tok {
                *voice_clef_votes[v].entry(clef).or_insert(0) += 1;
            }
        }
    }

    let voice_consensus_clef: Vec<Option<String>> = voice_clef_votes
        .into_iter()
        .map(|votes| {
            let total: usize = votes.values().sum();
            let best = votes
                .into_iter()
                .max_by(|(ca, wa), (cb, wb)| wa.cmp(wb).then_with(|| ca.cmp(cb)));
            match best {
                // Exige une majorité claire (>= 55 %) sur au moins 2 systèmes (ou 1 seul système complet).
                Some((clef, count))
                    if (total >= 2 && count * 100 >= total * 55)
                        || (total == 1 && all_systems.iter().filter(|s| s.len() == voice_count).count() == 1) =>
                {
                    Some(clef)
                }
                _ => None,
            }
        })
        .collect();

    // 1b. Affecte les portées de chaque système aux pupitres canoniques AVANT toute réécriture de clef.
    let mut system_voice_assignments: Vec<Vec<usize>> = Vec::with_capacity(all_systems.len());
    let mut prev_active: Option<Vec<bool>> = None;
    let mut prev_singing: Option<Vec<bool>> = None;
    for (sys_idx, sys) in all_systems.iter().enumerate() {
        let staff_clefs: Vec<Option<String>> = sys
            .iter()
            .map(|st| extract_leading_header(st).clef_tok)
            .collect();
        let empty_labels: Vec<Option<String>> = Vec::new();
        let staff_labels = system_staff_labels
            .get(sys_idx)
            .map(|v| v.as_slice())
            .unwrap_or(&empty_labels);
        let assignment = assign_system_staves_to_voices(
            &staff_clefs,
            &voice_consensus_clef,
            staff_labels,
            canonical_voice_labels,
            prev_active.as_deref(),
            prev_singing.as_deref(),
            voice_count,
        );
        let mut active_now = vec![false; voice_count];
        let mut singing_now = vec![false; voice_count];
        for (slot, &v) in assignment.iter().enumerate() {
            if v < voice_count {
                active_now[v] = true;
                let has_notes = sys
                    .get(slot)
                    .map(|st| st.iter().any(|s| s.rhythm.starts_with("note_")))
                    .unwrap_or(false);
                if has_notes {
                    singing_now[v] = true;
                }
            }
        }
        prev_active = Some(active_now);
        prev_singing = Some(singing_now);
        system_voice_assignments.push(assignment);
    }

    // 2. Consensus d'armure par système (toutes les voix d'un même système partagent la même armure).
    //    On suit aussi l'armure de FIN de système (`system_trailing_keys`) lorsqu'une modulation
    //    survient en milieu de portée (ex. *Dreams* p. 3 : 4♯ → 1♯ puis système suivant 1♯ → 4♯)
    //    ainsi que le taux d'accord inter-voix, afin de ne jamais écraser une vraie modulation d'un système.
    let mut system_keys: Vec<Option<i8>> = Vec::with_capacity(all_systems.len());
    let mut system_key_agree: Vec<(usize, usize)> = Vec::with_capacity(all_systems.len());
    let mut system_trailing_keys: Vec<Option<i8>> = Vec::with_capacity(all_systems.len());

    let extract_trailing_key = |staff_syms: &[DecodedSymbol]| -> Option<i8> {
        let mut last_k: Option<i8> = None;
        for sym in staff_syms {
            if let Some(k_str) = sym.rhythm.strip_prefix("keySignature_") {
                if let Ok(k) = k_str.parse::<i8>() {
                    last_k = Some(k.clamp(-7, 7));
                }
            }
        }
        last_k
    };

    for sys in all_systems.iter() {
        let mut votes: std::collections::HashMap<i8, usize> = std::collections::HashMap::new();
        let mut raw_counts: std::collections::HashMap<i8, usize> = std::collections::HashMap::new();
        let mut trailing_votes: std::collections::HashMap<i8, usize> =
            std::collections::HashMap::new();

        for staff_syms in sys.iter() {
            let hdr = extract_leading_header(staff_syms);
            let k = hdr.key_fifths.unwrap_or(0);
            let weight = if k != 0 { 2 } else { 1 };
            *votes.entry(k).or_insert(0) += weight;
            *raw_counts.entry(k).or_insert(0) += 1;

            let tk = extract_trailing_key(staff_syms).unwrap_or(k);
            let t_weight = if tk != k { 2 } else { 1 };
            *trailing_votes.entry(tk).or_insert(0) += t_weight;
        }
        let best_k = votes
            .into_iter()
            .max_by(|(ka, wa), (kb, wb)| wa.cmp(wb).then_with(|| ka.abs().cmp(&kb.abs())))
            .map(|(k, _)| k);
        let agree_cnt = best_k
            .and_then(|bk| raw_counts.get(&bk).copied())
            .unwrap_or(0);
        let best_trailing = trailing_votes
            .into_iter()
            .max_by(|(ka, wa), (kb, wb)| wa.cmp(wb).then_with(|| ka.abs().cmp(&kb.abs())))
            .map(|(k, _)| k);

        system_keys.push(best_k);
        system_key_agree.push((agree_cnt, sys.len()));
        system_trailing_keys.push(best_trailing);
    }

    // Lisse les accidents d'armure isolés sur 1 seul système (ex. `4 -> 0 -> 4` sur un scan dégradé),
    // tout en préservant :
    // - toute modulation continue avec une modulation en milieu de système précédent (`4..1 -> 1..4`) ;
    // - toute armure explicite non-nulle votée par une super-majorité des voix (>= 60 % et >= 2 voix).
    let mut global_key_votes: std::collections::HashMap<i8, usize> =
        std::collections::HashMap::new();
    for k in system_keys.iter().flatten() {
        *global_key_votes.entry(*k).or_insert(0) += 1;
    }
    let global_dominant_key = global_key_votes
        .into_iter()
        .max_by_key(|&(_, c)| c)
        .filter(|&(_, c)| c * 100 >= system_keys.len().max(1) * 60)
        .map(|(k, _)| k);

    let n_sys = system_keys.len();
    for idx in 0..n_sys {
        let prev_k = if idx > 0 {
            system_trailing_keys[idx - 1].or(system_keys[idx - 1])
        } else {
            None
        };
        let next_k = if idx + 1 < n_sys { system_keys[idx + 1] } else { None };
        let (agree_cnt, sys_staves) = system_key_agree[idx];
        let strong_explicit_key = system_keys[idx].map(|k| k != 0).unwrap_or(false)
            && sys_staves >= 2
            && agree_cnt >= 2
            && agree_cnt * 100 >= sys_staves * 60;

        if prev_k.is_some()
            && prev_k == next_k
            && system_keys[idx] != prev_k
            && !strong_explicit_key
        {
            system_keys[idx] = prev_k;
        } else if idx == 0 && n_sys >= 2 && system_keys[0] != next_k && next_k == global_dominant_key
        {
            // Système 1 très souvent indenté (titre/noms de voix) : s'il diverge du reste du morceau
            // alors que le système 2 porte déjà la tonalité dominante, on l'aligne.
            let sys0_non_zero = all_systems[0]
                .iter()
                .filter(|st| extract_leading_header(st).key_fifths == next_k)
                .count();
            if sys0_non_zero >= 1 || system_keys[0] == Some(0) {
                system_keys[0] = next_k;
            }
        }
    }

    // 3. Consensus de chiffre de mesure par système (PDF explicite prioritaire : ex. `7/4`, `5/4`,
    //    `6/8`, sinon consensus `homr` sur le système 1).
    let system_explicit_ts: Vec<Option<String>> = (0..all_systems.len())
        .map(|sys_idx| {
            let mut votes: std::collections::HashMap<(u8, u8), usize> =
                std::collections::HashMap::new();
            if let Some(sys_ts) = system_pdf_time_sigs.get(sys_idx) {
                for ts in sys_ts.iter().flatten() {
                    *votes.entry(*ts).or_insert(0) += 1;
                }
            }
            let min_req = if all_systems[sys_idx].len() >= 2 { 2 } else { 1 };
            votes
                .into_iter()
                .filter(|&(_, c)| c >= min_req)
                .max_by_key(|&(_, c)| c)
                .map(|((b, d), _)| format!("timeSignature/{b}/{d}"))
        })
        .collect();

    let sys0_time_sig: Option<String> = system_explicit_ts
        .first()
        .cloned()
        .flatten()
        .or_else(|| {
            if !all_systems.is_empty() {
                let mut t_votes: std::collections::HashMap<String, usize> =
                    std::collections::HashMap::new();
                for staff_syms in all_systems[0].iter() {
                    if let Some(ts) = extract_leading_header(staff_syms).time_tok {
                        *t_votes.entry(ts).or_insert(0) += 1;
                    }
                }
                t_votes.into_iter().max_by_key(|&(_, c)| c).map(|(t, _)| t)
            } else {
                None
            }
        });

    // 4. Applique les clefs, armures et chiffre de mesure consensuels à chaque portée.
    for (sys_idx, sys) in all_systems.iter_mut().enumerate() {
        let target_key = system_keys[sys_idx];
        let assignment = &system_voice_assignments[sys_idx];
        for (slot, staff_syms) in sys.iter_mut().enumerate() {
            if staff_syms.is_empty() {
                continue;
            }
            let voice_idx = assignment
                .get(slot)
                .copied()
                .unwrap_or_else(|| slot.min(voice_count - 1))
                .min(voice_count - 1);
            let hdr = extract_leading_header(staff_syms);
            let old_clef_tok = hdr.clef_tok.clone();
            let old_key = hdr.key_fifths.unwrap_or(0);

            // A. Correction de la clef si elle diverge du consensus du pupitre.
            let mut clef_diatonic_delta = 0i32;
            if let Some(ref target_clef) = voice_consensus_clef[voice_idx] {
                if old_clef_tok.as_deref() != Some(target_clef.as_str()) {
                    if let Some(old_c) = old_clef_tok.as_deref() {
                        if let (Some(old_d), Some(new_d)) = (
                            clef_bottom_line_diatonic(old_c),
                            clef_bottom_line_diatonic(target_clef),
                        ) {
                            clef_diatonic_delta = new_d - old_d;
                        }
                    }
                    if let Some(c_idx) = hdr.clef_idx {
                        staff_syms[c_idx].rhythm = target_clef.clone();
                    } else {
                        staff_syms.insert(0, make_header_symbol(target_clef.clone()));
                    }
                }
            }

            // B. Correction de l'armure si elle diverge du consensus du système.
            let hdr_after_clef = extract_leading_header(staff_syms);
            let mut key_changed = false;
            if let Some(tk) = target_key {
                if hdr_after_clef.key_fifths != Some(tk) {
                    key_changed = tk != old_key;
                    let key_tok = format!("keySignature_{tk}");
                    if let Some(k_idx) = hdr_after_clef.key_idx {
                        staff_syms[k_idx].rhythm = key_tok;
                    } else {
                        let ins_pos = hdr_after_clef.clef_idx.map(|i| i + 1).unwrap_or(0);
                        staff_syms.insert(ins_pos, make_header_symbol(key_tok));
                    }
                }
            }

            // C. Propagation ou enrichissement du chiffre de mesure (ex. `timeSignature/4` -> `timeSignature/7/4`
            //    lorsque le PDF vectoriel déclare explicitement un chiffrage complet).
            let target_ts = system_explicit_ts
                .get(sys_idx)
                .cloned()
                .flatten()
                .or_else(|| if sys_idx == 0 { sys0_time_sig.clone() } else { None });
            if let Some(ref ts) = target_ts {
                let hdr_now = extract_leading_header(staff_syms);
                if let Some(t_idx) = hdr_now.time_idx {
                    if system_explicit_ts.get(sys_idx).and_then(|o| o.as_ref()).is_some() {
                        staff_syms[t_idx].rhythm = ts.clone();
                    }
                } else {
                    let ins_pos = hdr_now
                        .key_idx
                        .or(hdr_now.clef_idx)
                        .map(|i| i + 1)
                        .unwrap_or(0);
                    staff_syms.insert(ins_pos, make_header_symbol(ts.clone()));
                }
            }

            // D. Si la clef écrite ou l'armure a changé, remappe les hauteurs/altérations d'armure
            //    de la portée avant l'alignement pixel (en s'arrêtant en cas de modulation interne).
            if clef_diatonic_delta != 0 || key_changed {
                let effective_key = target_key.unwrap_or(old_key);
                let mut seen_header_clef = false;
                let mut seen_header_key = false;
                let mut remap_key = key_changed;
                for sym in staff_syms.iter_mut() {
                    let tok = sym.rhythm.as_str();
                    if tok.starts_with("clef_") {
                        if seen_header_clef {
                            break;
                        }
                        seen_header_clef = true;
                        continue;
                    }
                    if tok.starts_with("keySignature_") {
                        if seen_header_key {
                            // Une modulation explicite en milieu de portée prend le relais.
                            remap_key = false;
                            if clef_diatonic_delta == 0 {
                                break;
                            }
                        } else {
                            seen_header_key = true;
                        }
                        continue;
                    }
                    if !tok.starts_with("note_") {
                        continue;
                    }
                    if let Some((old_step, old_oct)) = parse_simple_pitch(&sym.pitch) {
                        let old_key_lift = key_signature_lift_str(old_key, old_step);
                        let was_old_key_sig = sym.lift.as_str() == old_key_lift
                            || (old_key == 0 && matches!(sym.lift.as_str(), "_" | "." | "N"));

                        let new_step = if clef_diatonic_delta != 0 {
                            let (ns, no) =
                                diatonic_to_pitch(diatonic_index(old_step, old_oct) + clef_diatonic_delta);
                            sym.pitch = format!("{ns}{no}");
                            ns
                        } else {
                            old_step
                        };

                        if remap_key && was_old_key_sig {
                            sym.lift = key_signature_lift_str(effective_key, new_step).to_string();
                        }
                    }
                }
            }
        }
    }

    ScoreReconciliationPlan {
        system_voice_assignments,
        voice_consensus_clef,
        system_keys,
    }
}

/// Calcule par vote majoritaire le nombre consensuel de mesures d'un système choral ainsi que
/// les abscisses médianes des barres de mesure internes.
///
/// - Sur un système mono-portée (ex. entrée solo Soprano), fait confiance au comptage `homr` afin
///   qu'un trait vertical parasite (hampe longue, annotation au crayon) ne génère jamais de
///   mesures de silence fantômes en fin de ligne.
/// - Sur un système multi-voix, combine à poids égal (2) le comptage `homr` de chaque voix et les
///   barres visuelles `pix_bars`, avec un bonus d'accord inter-modal (`homr` + pixels) pour éviter
///   qu'une fausse barre visuelle sans aucun accord `homr` n'ajoute de fausses mesures à tout le chœur.
fn compute_system_consensus_barlines(
    sys_decoded: &[Vec<DecodedSymbol>],
    sys_pix_bars: &[Vec<u32>],
) -> (usize, Vec<u32>) {
    compute_system_consensus_barlines_with_ticks(sys_decoded, sys_pix_bars, None)
}

fn compute_system_consensus_barlines_with_ticks(
    sys_decoded: &[Vec<DecodedSymbol>],
    sys_pix_bars: &[Vec<u32>],
    expected_measure_ticks: Option<u32>,
) -> (usize, Vec<u32>) {
    // Lorsque la durée attendue par mesure est connue (ex. 7/4 = 336 ticks), calcule le nombre
    // approximatif de mesures compatibles avec la somme totale des notes du système afin d'éviter
    // qu'une sous-barre en pointillés (ex. découpe 4+3 dans du 7/4) ne scinde 1 mesure en 2.
    let duration_preferred_m: Option<usize> = expected_measure_ticks.and_then(|exp_t| {
        if exp_t < 96 || sys_decoded.is_empty() {
            return None;
        }
        let mut staff_totals: Vec<u32> = sys_decoded
            .iter()
            .filter(|st| st.iter().any(|s| s.rhythm.starts_with("note_")))
            .map(|st| {
                let mut sum = 0u32;
                let mut in_chord = false;
                for s in st {
                    if s.rhythm == "chord" {
                        in_chord = true;
                    } else if s.rhythm.starts_with("note_") || s.rhythm.starts_with("rest_") {
                        if !in_chord {
                            sum += symbol_duration_ticks(&s.rhythm, exp_t);
                        }
                        in_chord = false;
                    } else {
                        in_chord = false;
                    }
                }
                sum
            })
            .filter(|&t| t >= exp_t / 2)
            .collect();
        if staff_totals.is_empty() {
            return None;
        }
        staff_totals.sort_unstable();
        let med_t = staff_totals[staff_totals.len() / 2];
        let est = ((med_t as f32) / (exp_t as f32)).round() as usize;
        if est >= 1 && (med_t as i64 - (est as i64 * exp_t as i64)).abs() * 100 <= (exp_t as i64) * 30
        {
            Some(est)
        } else {
            None
        }
    });

    let consensus_m = if sys_decoded.len() == 1 {
        count_decoded_measures(&sys_decoded[0]).max(1)
    } else {
        let mut pix_counts: std::collections::HashMap<usize, usize> =
            std::collections::HashMap::new();
        let mut homr_counts: std::collections::HashMap<usize, usize> =
            std::collections::HashMap::new();
        let mut candidates: std::collections::HashSet<usize> = std::collections::HashSet::new();

        for bars in sys_pix_bars {
            let m = bars.len() + 1;
            *pix_counts.entry(m).or_insert(0) += 1;
            candidates.insert(m);
        }
        for syms in sys_decoded {
            let c = count_decoded_measures(syms);
            *homr_counts.entry(c).or_insert(0) += 1;
            candidates.insert(c);
        }

        candidates
            .into_iter()
            .max_by(|&m_a, &m_b| {
                let pa = pix_counts.get(&m_a).copied().unwrap_or(0);
                let ha = homr_counts.get(&m_a).copied().unwrap_or(0);
                let pb = pix_counts.get(&m_b).copied().unwrap_or(0);
                let hb = homr_counts.get(&m_b).copied().unwrap_or(0);

                // Poids 2 par vote `homr`, 2 par vote `pix_bars`, +1 si accord entre les deux modalités,
                // et +2 si `m` correspond à la durée totale attendue (tranche les égalités sur sous-barres pointillées).
                let dur_a = if duration_preferred_m == Some(m_a) { 2 } else { 0 };
                let dur_b = if duration_preferred_m == Some(m_b) { 2 } else { 0 };
                let score_a = ha * 2 + pa * 2 + usize::from(ha > 0 && pa > 0) + dur_a;
                let score_b = hb * 2 + pb * 2 + usize::from(hb > 0 && pb > 0) + dur_b;
                score_a
                    .cmp(&score_b)
                    .then_with(|| ha.cmp(&hb))
                    .then_with(|| m_b.cmp(&m_a))
            })
            .unwrap_or(1)
            .max(1)
    };

    let need_bars = consensus_m.saturating_sub(1);
    if need_bars == 0 {
        return (consensus_m, Vec::new());
    }

    let matching: Vec<&Vec<u32>> = sys_pix_bars
        .iter()
        .filter(|b| b.len() == need_bars)
        .collect();
    if matching.is_empty() {
        return (consensus_m, Vec::new());
    }

    let mut median_bars = Vec::with_capacity(need_bars);
    for b_idx in 0..need_bars {
        let mut xs: Vec<u32> = matching.iter().map(|b| b[b_idx]).collect();
        xs.sort_unstable();
        median_bars.push(xs[xs.len() / 2]);
    }
    (consensus_m, median_bars)
}

fn make_barline_symbol() -> DecodedSymbol {
    DecodedSymbol {
        rhythm: "barline".to_string(),
        pitch: ".".to_string(),
        lift: ".".to_string(),
        position: ".".to_string(),
        articulation: ".".to_string(),
        slur: ".".to_string(),
        attention: None,
    }
}

fn make_whole_rest_symbol() -> DecodedSymbol {
    DecodedSymbol {
        rhythm: "rest_1".to_string(),
        pitch: ".".to_string(),
        lift: ".".to_string(),
        position: ".".to_string(),
        articulation: ".".to_string(),
        slur: ".".to_string(),
        attention: None,
    }
}

/// Aligne le nombre de mesures d'une portée sur le consensus du système (`target_m`) :
/// - Si `homr` a oublié une ou plusieurs barres (`cur_m < target_m`, ex. Basse mes. 21-22),
///   insère la barre manquante au croisement exact de la barre visuelle du système (via `attention_x`)
///   ou à la frontière de durée `expected_measure_ticks`, ou ajoute une mesure de silence si une
///   tranche visuelle entière a été omise.
/// - Si `homr` a halluciné une barre en trop (`cur_m > target_m`), fusionne les deux demi-mesures
///   dont la somme est la plus proche de `expected_measure_ticks`.
fn reconcile_staff_measure_count(
    symbols: &mut Vec<DecodedSymbol>,
    xform: &StaffCanvasTransform,
    staff: &DetectedStaff,
    consensus_bars: &[u32],
    target_m: usize,
    expected_measure_ticks: u32,
) {
    let target_ticks = if expected_measure_ticks >= 48 {
        expected_measure_ticks
    } else {
        192
    };
    let unit = staff.unit_size();

    // 1. Cas `homr` a oublié au moins une barre de mesure -> scission guidée par les barres visuelles.
    let mut safety = 0usize;
    while count_decoded_measures(symbols) < target_m && safety < 8 {
        safety += 1;
        // Identifie les plages de chaque mesure actuelle dans `symbols`.
        let mut measure_spans: Vec<(usize, usize, u32)> = Vec::new();
        let mut start = 0usize;
        let mut ticks = 0u32;
        let mut saw_timed = false;
        let mut next_chord = false;

        for (i, sym) in symbols.iter().enumerate() {
            let tok = sym.rhythm.as_str();
            if tok == "chord" {
                next_chord = true;
                continue;
            }
            if tok.contains("barline") || tok.contains("repeat") {
                if saw_timed {
                    measure_spans.push((start, i, ticks));
                    saw_timed = false;
                    ticks = 0;
                    next_chord = false;
                }
                start = i + 1;
                continue;
            }
            if tok.starts_with("note_") || tok.starts_with("rest_") {
                saw_timed = true;
                if !next_chord {
                    ticks += symbol_duration_ticks(tok, target_ticks);
                }
                next_chord = false;
            }
        }
        if saw_timed {
            measure_spans.push((start, symbols.len(), ticks));
        }

        // Priorité A : cherche une mesure trop longue (`m_ticks > target_ticks`, signe d'une barre
        // oubliée) dont les coordonnées `attention_x` franchissent une barre consensuelle `bar_x`.
        let mut best_split: Option<(usize, i32)> = None; // (insert_idx, score)
        if !consensus_bars.is_empty() {
            for &(s, e, m_ticks) in &measure_spans {
                if m_ticks <= target_ticks {
                    continue;
                }
                // Collecte les symboles chronologiques (hors accords secondaires) avec leur abscisse page `px`.
                let mut timed_with_x: Vec<(usize, f32, u32)> = Vec::new();
                let mut cum_t = 0u32;
                let mut is_ch = false;
                for idx in s..e {
                    let tok = symbols[idx].rhythm.as_str();
                    if tok == "chord" {
                        is_ch = true;
                        continue;
                    }
                    if tok.starts_with("note_") || tok.starts_with("rest_") {
                        if !is_ch {
                            let px = symbols[idx]
                                .attention
                                .map(|(ax, ay)| xform.canvas_to_page(ax, ay).0);
                            if let Some(x) = px {
                                timed_with_x.push((idx, x, cum_t));
                            }
                            cum_t += symbol_duration_ticks(tok, target_ticks);
                        }
                        is_ch = false;
                    }
                }

                if timed_with_x.len() < 2 {
                    continue;
                }

                for &bar_x in consensus_bars {
                    let bx = bar_x as f32;
                    let left_cnt = timed_with_x.iter().filter(|&&(_, x, _)| x < bx - 0.4 * unit).count();
                    let right_pos = timed_with_x.iter().position(|&(_, x, _)| x > bx + 0.2 * unit);
                    if left_cnt > 0 {
                        if let Some(r_pos) = right_pos {
                            let right_cnt = timed_with_x.len() - r_pos;
                            if right_cnt > 0 && r_pos > 0 {
                                let (split_idx, _, left_ticks) = timed_with_x[r_pos];
                                let right_ticks = m_ticks.saturating_sub(left_ticks);
                                // Privilégie une scission dont les deux moitiés se rapprochent de `target_ticks`.
                                let err = ((left_ticks as i32) - (target_ticks as i32)).abs()
                                    + ((right_ticks as i32) - (target_ticks as i32)).abs();
                                let overflow_bonus = if m_ticks > target_ticks { 300 } else { 0 };
                                let score = overflow_bonus - err;
                                if best_split.map(|(_, bs)| score > bs).unwrap_or(true) {
                                    best_split = Some((split_idx, score));
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some((split_idx, _)) = best_split {
            symbols.insert(split_idx, make_barline_symbol());
            continue;
        }

        // Priorité B : si aucune coordonnée d'attention ne croise la barre, scinde la mesure la plus longue (> target_ticks)
        // à l'endroit où la somme cumulée est la plus proche de `target_ticks`.
        if let Some(&(s, e, m_ticks)) = measure_spans
            .iter()
            .filter(|&&(_, _, t)| t > target_ticks)
            .max_by_key(|&&(_, _, t)| t)
        {
            let mut cum_t = 0u32;
            let mut best_pos: Option<(usize, i32)> = None;
            let mut is_ch = false;
            for idx in s..e {
                let tok = symbols[idx].rhythm.as_str();
                if tok == "chord" {
                    is_ch = true;
                    continue;
                }
                if tok.starts_with("note_") || tok.starts_with("rest_") {
                    if !is_ch {
                        if cum_t > 0 && cum_t < m_ticks {
                            let diff = ((cum_t as i32) - (target_ticks as i32)).abs();
                            if best_pos.map(|(_, bd)| diff < bd).unwrap_or(true) {
                                best_pos = Some((idx, diff));
                            }
                        }
                        cum_t += symbol_duration_ticks(tok, target_ticks);
                    }
                    is_ch = false;
                }
            }
            if let Some((split_idx, _)) = best_pos {
                symbols.insert(split_idx, make_barline_symbol());
                continue;
            }
        }

        // Priorité C : une mesure entière de silence a été omise par `homr` -> ajoute `rest_1` en fin de portée.
        let ends_bar = symbols
            .last()
            .map(|s| s.rhythm.contains("barline") || s.rhythm.contains("repeat"))
            .unwrap_or(false);
        if !ends_bar && !symbols.is_empty() {
            symbols.push(make_barline_symbol());
        }
        symbols.push(make_whole_rest_symbol());
        symbols.push(make_barline_symbol());
    }

    // 2. Cas `homr` a halluciné une barre de mesure en trop -> fusionne les deux demi-mesures adjacentes.
    let mut merge_safety = 0usize;
    while count_decoded_measures(symbols) > target_m && merge_safety < 8 {
        merge_safety += 1;
        let mut bar_indices: Vec<(usize, u32, u32)> = Vec::new(); // (bar_idx, left_ticks, right_ticks)
        let mut measure_ticks_list: Vec<(usize, u32)> = Vec::new(); // (end_bar_idx_or_len, ticks)
        let mut ticks = 0u32;
        let mut saw_timed = false;
        let mut next_chord = false;

        for (i, sym) in symbols.iter().enumerate() {
            let tok = sym.rhythm.as_str();
            if tok == "chord" {
                next_chord = true;
                continue;
            }
            if tok.contains("barline") || tok.contains("repeat") {
                if saw_timed {
                    measure_ticks_list.push((i, ticks));
                    saw_timed = false;
                    ticks = 0;
                    next_chord = false;
                }
                continue;
            }
            if tok.starts_with("note_") || tok.starts_with("rest_") {
                saw_timed = true;
                if !next_chord {
                    ticks += symbol_duration_ticks(tok, target_ticks);
                }
                next_chord = false;
            }
        }
        if saw_timed {
            measure_ticks_list.push((symbols.len(), ticks));
        }

        for k in 0..measure_ticks_list.len().saturating_sub(1) {
            let (bar_idx, left_t) = measure_ticks_list[k];
            let (_, right_t) = measure_ticks_list[k + 1];
            if bar_idx < symbols.len() {
                bar_indices.push((bar_idx, left_t, right_t));
            }
        }

        if let Some(&(drop_bar_idx, _, _)) = bar_indices
            .iter()
            .min_by_key(|&&(_, lt, rt)| ((lt + rt) as i32 - target_ticks as i32).abs())
        {
            symbols.remove(drop_bar_idx);
        } else {
            break;
        }
    }
}

/// Aligne 1-à-1, mesure par mesure, les notes pleines et blanches (non-accords) de `homr` avec les
/// têtes de notes réellement détectées sur le raster 300 DPI.
/// Répare aussi, lorsque le compte visuel et la signature rythmique concordent :
/// - les notes en trop hallucinées (`K == N - 1` et dépassement de mesure, ex. mesure 18 de *September*),
/// - les notes manquantes (`K == N + 1` et mesure trop courte),
/// - les points de prolongation manquants (`K == N` avec point visible à droite).
/// Retourne un masque booléen des symboles déjà vérifiés/corrigés par cette passe.
fn align_measure_noteheads_from_pixels(
    page_gray: &[u8],
    page_width: u32,
    page_height: u32,
    staff: &DetectedStaff,
    symbols: &mut Vec<DecodedSymbol>,
    is_in_chord: &[bool],
    expected_measure_ticks: u32,
    override_internal_bars: Option<&[u32]>,
) -> Vec<bool> {
    let mut handled = vec![false; symbols.len()];
    let unit = staff.unit_size();
    if unit < 8.0 || symbols.is_empty() {
        return handled;
    }
    let target_ticks = if expected_measure_ticks >= 48 {
        expected_measure_ticks
    } else {
        192
    };

    // 1. Découpe `symbols` en mesures selon les barres prédites par `homr`.
    struct SymMeasure {
        filled_indices: Vec<usize>,
        half_indices: Vec<usize>,
        whole_indices: Vec<usize>,
        measure_ticks: u32,
        clef_bottom: Option<i32>,
        key_fifths: i8,
        has_time_sig: bool,
        has_mid_key_sig: bool,
        has_chord: bool,
    }

    let mut sym_measures: Vec<SymMeasure> = Vec::new();
    let mut cur_clef: Option<i32> = None;
    let mut cur_key: i8 = 0;
    let mut cur = SymMeasure {
        filled_indices: Vec::new(),
        half_indices: Vec::new(),
        whole_indices: Vec::new(),
        measure_ticks: 0,
        clef_bottom: None,
        key_fifths: 0,
        has_time_sig: false,
        has_mid_key_sig: false,
        has_chord: false,
    };
    let mut saw_timed_in_cur = false;
    let mut next_is_chord = false;

    for (idx, sym) in symbols.iter().enumerate() {
        let tok = sym.rhythm.as_str();
        if tok == "chord" {
            next_is_chord = true;
            cur.has_chord = true;
            continue;
        }
        if let Some(d) = clef_bottom_line_diatonic(tok) {
            cur_clef = Some(d);
            cur.clef_bottom = cur_clef;
            continue;
        }
        if let Some(k) = tok.strip_prefix("keySignature_") {
            if let Ok(f) = k.parse::<i8>() {
                let clamped = f.clamp(-7, 7);
                if !sym_measures.is_empty() && clamped != cur_key {
                    cur.has_mid_key_sig = true;
                }
                cur_key = clamped;
                cur.key_fifths = cur_key;
            }
            continue;
        }
        if tok.starts_with("timeSignature/") {
            cur.has_time_sig = true;
            continue;
        }
        if tok.contains("barline") || tok.contains("repeat") {
            if saw_timed_in_cur {
                cur.clef_bottom = cur_clef;
                cur.key_fifths = cur_key;
                sym_measures.push(cur);
                cur = SymMeasure {
                    filled_indices: Vec::new(),
                    half_indices: Vec::new(),
                    whole_indices: Vec::new(),
                    measure_ticks: 0,
                    clef_bottom: cur_clef,
                    key_fifths: cur_key,
                    has_time_sig: false,
                    has_mid_key_sig: false,
                    has_chord: false,
                };
                saw_timed_in_cur = false;
                next_is_chord = false;
            }
            continue;
        }
        if tok.starts_with("note_") || tok.starts_with("rest_") {
            saw_timed_in_cur = true;
            if !next_is_chord {
                cur.measure_ticks += symbol_duration_ticks(tok, target_ticks);
            }
            next_is_chord = false;
            if tok.starts_with("note_") {
                if is_in_chord[idx] {
                    cur.has_chord = true;
                } else if is_filled_note_rhythm(tok) {
                    cur.filled_indices.push(idx);
                } else if is_half_note_rhythm(tok) {
                    cur.half_indices.push(idx);
                } else if is_whole_note_rhythm(tok) {
                    cur.whole_indices.push(idx);
                }
            }
        }
    }
    if saw_timed_in_cur {
        cur.clef_bottom = cur_clef;
        cur.key_fifths = cur_key;
        sym_measures.push(cur);
    }

    if sym_measures.is_empty() {
        return handled;
    }

    // 2. Détecte les barres de mesure verticales internes sur le raster 300 DPI (ou utilise le consensus du système).
    let detected_bars;
    let internal_bars: &[u32] = if let Some(bars) = override_internal_bars {
        bars
    } else {
        detected_bars = detect_internal_barlines_on_staff(page_gray, page_width, page_height, staff);
        &detected_bars
    };
    let mut boundaries: Vec<u32> = Vec::with_capacity(internal_bars.len() + 2);
    boundaries.push(staff.x_min);
    boundaries.extend_from_slice(internal_bars);
    boundaries.push(staff.x_max);

    // Exige exactement le même nombre de mesures entre le raster et `homr` pour une correspondance 1-à-1 sûre.
    if boundaries.len() - 1 != sym_measures.len() {
        return handled;
    }

    let mut pending_insertions: Vec<(usize, DecodedSymbol)> = Vec::new();

    for (m_idx, sm) in sym_measures.iter().enumerate() {
        let Some(base_diatonic) = sm.clef_bottom else {
            continue;
        };
        if sm.has_chord
            || (sm.filled_indices.is_empty()
                && sm.half_indices.is_empty()
                && sm.whole_indices.is_empty())
        {
            continue;
        }

        let mut x0 = boundaries[m_idx] + (0.6 * unit) as u32;
        if m_idx == 0 {
            // Saute clef + armure + chiffre de mesure au début de la portée.
            let header_u = 4.4
                + (sm.key_fifths.unsigned_abs() as f32) * 1.05
                + if sm.has_time_sig { 3.3 } else { 0.0 };
            x0 = staff.x_min + (header_u * unit).round() as u32;
        } else if sm.has_time_sig || sm.has_mid_key_sig {
            // Saute un changement d'armure et/ou de chiffre de mesure en milieu de système
            // (évite qu'un `3/4` ou un dièse d'armure ne soit pris pour une tête de note).
            let mid_u = 0.6
                + if sm.has_mid_key_sig {
                    (sm.key_fifths.unsigned_abs() as f32) * 1.05 + 1.0
                } else {
                    0.0
                }
                + if sm.has_time_sig { 3.2 } else { 0.0 };
            x0 = boundaries[m_idx] + (mid_u * unit).round() as u32;
        }
        // Sur la dernière mesure d'une portée, laisse une marge de 1.6u à droite pour ne jamais
        // confondre une double-barre finale (`||` ou `|]`) avec une tête de note noire.
        let right_margin = if m_idx + 1 == boundaries.len() - 1 {
            (1.6 * unit) as u32
        } else {
            (0.5 * unit) as u32
        };
        let x1 = boundaries[m_idx + 1].saturating_sub(right_margin);
        if x1 <= x0 + (unit as u32) {
            continue;
        }

        let filled_heads =
            detect_filled_noteheads_in_span(page_gray, page_width, page_height, staff, x0, x1);

        let mut matched: Vec<(usize, f32, f32)> = Vec::new();
        let n_filled = sm.filled_indices.len();
        let k_filled = filled_heads.len();

        if !sm.filled_indices.is_empty() && k_filled == n_filled {
            for (&sym_idx, &(hx, hy)) in sm.filled_indices.iter().zip(filled_heads.iter()) {
                matched.push((sym_idx, hx, hy));
            }
            // Vérification d'un point de prolongation manquant si K == N mais la mesure est trop courte d'un demi-temps / quart de temps.
            if sm.measure_ticks < target_ticks {
                let shortfall = target_ticks - sm.measure_ticks;
                let dot_candidates: Vec<usize> = sm
                    .filled_indices
                    .iter()
                    .zip(filled_heads.iter())
                    .filter_map(|(&sym_idx, &(hx, hy))| {
                        let r = symbols[sym_idx].rhythm.as_str();
                        if r.contains('.') {
                            return None;
                        }
                        let base_t = symbol_duration_ticks(r, target_ticks);
                        if base_t / 2 == shortfall
                            && has_augmentation_dot_right_of(
                                page_gray,
                                page_width,
                                page_height,
                                hx,
                                hy,
                                unit,
                            )
                        {
                            Some(sym_idx)
                        } else {
                            None
                        }
                    })
                    .collect();
                if dot_candidates.len() == 1 {
                    let idx = dot_candidates[0];
                    symbols[idx].rhythm.push('.');
                }
            } else if sm.measure_ticks > target_ticks && n_filled >= 3 {
                // Vérification d'un triolet manqué par `homr` lorsque K == N (toutes les têtes existent réellement
                // dans le PDF mais la somme dépasse la mesure d'un multiple de 24t / 12t / 48t).
                let mut excess = sm.measure_ticks - target_ticks;
                let specs: [(&str, &str, u32); 3] = [
                    ("note_8", "note_12", 24),
                    ("note_16", "note_24", 12),
                    ("note_4", "note_6", 48),
                ];
                let mut used = vec![false; n_filled];
                for &(src_tok, dst_tok, saving) in &specs {
                    while excess >= saving && excess % saving == 0 {
                        let mut best_pos: Option<(usize, i32)> = None;
                        for pos in 0..=n_filled - 3 {
                            if used[pos] || used[pos + 1] || used[pos + 2] {
                                continue;
                            }
                            let i0 = sm.filled_indices[pos];
                            let i1 = sm.filled_indices[pos + 1];
                            let i2 = sm.filled_indices[pos + 2];
                            if symbols[i0].rhythm != src_tok
                                || symbols[i1].rhythm != src_tok
                                || symbols[i2].rhythm != src_tok
                            {
                                continue;
                            }
                            // Exige que les 3 notes soient contiguës dans la séquence (pas séparées par d'autres figures).
                            if i1 != i0 + 1 || i2 != i1 + 1 {
                                continue;
                            }
                            let mut score = 0i32;
                            if symbols[i0].slur.contains("beamStart")
                                && symbols[i1].slur.contains("beamContinue")
                                && symbols[i2].slur.contains("beamStop")
                            {
                                score += 60;
                            }
                            // Régularité horizontale des 3 têtes dans le PDF (un triolet a des espacements très réguliers).
                            let dx1 = (filled_heads[pos + 1].0 - filled_heads[pos].0).abs();
                            let dx2 = (filled_heads[pos + 2].0 - filled_heads[pos + 1].0).abs();
                            let max_dx = dx1.max(dx2).max(1.0);
                            if (dx1 - dx2).abs() / max_dx <= 0.35 && max_dx <= 5.5 * unit {
                                score += 20;
                            }
                            if score >= 20 && best_pos.map(|(_, bs)| score > bs).unwrap_or(true) {
                                best_pos = Some((pos, score));
                            }
                        }
                        if let Some((pos, _)) = best_pos {
                            for k in 0..3 {
                                let idx = sm.filled_indices[pos + k];
                                symbols[idx].rhythm = dst_tok.to_string();
                                used[pos + k] = true;
                            }
                            excess -= saving;
                        } else {
                            break;
                        }
                    }
                }
            }
        } else if k_filled > 0
            && k_filled + 1 == n_filled
            && sm.measure_ticks > target_ticks
        {
            // Cas B : `homr` a halluciné 1 note pleine en trop (dépassement rythmique ET K = N - 1 têtes réelles,
            // ex. mesure 18 des Basses sur *September* : 8 notes prédites pour 7 têtes réelles en 4/4).
            let excess = sm.measure_ticks - target_ticks;
            let head_steps: Vec<i32> = filled_heads
                .iter()
                .map(|&(_, hy)| (((staff.y_bottom as f32) - hy) / (unit * 0.5)).round() as i32)
                .collect();

            let mut best_drop: Option<(usize, i32)> = None;
            for drop_pos in 0..n_filled {
                let drop_sym_idx = sm.filled_indices[drop_pos];
                if symbol_duration_ticks(&symbols[drop_sym_idx].rhythm, target_ticks) != excess {
                    continue;
                }
                let mut score = 0i32;
                let mut k_cursor = 0usize;
                for pos in 0..n_filled {
                    if pos == drop_pos {
                        continue;
                    }
                    let s_idx = sm.filled_indices[pos];
                    if let Some((st, oc)) = parse_simple_pitch(&symbols[s_idx].pitch) {
                        let pred_hs = diatonic_index(st, oc) - base_diatonic;
                        let diff = (pred_hs - head_steps[k_cursor]).abs();
                        if diff == 0 {
                            score += 10;
                        } else if diff == 1 {
                            score += 4;
                        } else {
                            score -= diff.min(6);
                        }
                    }
                    k_cursor += 1;
                }
                // Préfère supprimer une note dupliquée (même hauteur qu'une voisine immédiate).
                let dup_prev = drop_pos > 0
                    && symbols[sm.filled_indices[drop_pos - 1]].pitch == symbols[drop_sym_idx].pitch;
                let dup_next = drop_pos + 1 < n_filled
                    && symbols[sm.filled_indices[drop_pos + 1]].pitch == symbols[drop_sym_idx].pitch;
                if dup_prev || dup_next {
                    score += 8;
                }
                // Évite de supprimer une note portant une liaison si une autre candidate existe.
                let has_slur = symbols[drop_sym_idx].slur.contains("slurStart")
                    || symbols[drop_sym_idx].slur.contains("slurStop");
                if has_slur {
                    score -= 6;
                }
                if best_drop.map(|(_, bs)| score > bs).unwrap_or(true) {
                    best_drop = Some((drop_pos, score));
                }
            }

            if let Some((drop_pos, _)) = best_drop {
                let drop_sym_idx = sm.filled_indices[drop_pos];
                let keep_neighbor = if drop_pos > 0 {
                    sm.filled_indices[drop_pos - 1]
                } else {
                    sm.filled_indices[drop_pos + 1]
                };
                transfer_slur_beam_on_drop(symbols, drop_sym_idx, keep_neighbor);
                symbols[drop_sym_idx].rhythm = "PAD".to_string();
                symbols[drop_sym_idx].slur = "_".to_string();
                handled[drop_sym_idx] = true;

                let mut k_cursor = 0usize;
                for pos in 0..n_filled {
                    if pos == drop_pos {
                        continue;
                    }
                    let sym_idx = sm.filled_indices[pos];
                    let (hx, hy) = filled_heads[k_cursor];
                    matched.push((sym_idx, hx, hy));
                    k_cursor += 1;
                }
            }
        } else if n_filled > 0
            && k_filled == n_filled + 1
            && sm.measure_ticks < target_ticks
            && !sm.has_time_sig
        {
            // Cas C : `homr` a omis 1 note pleine réelle (mesure trop courte ET K = N + 1 têtes détectées).
            let shortfall = target_ticks - sm.measure_ticks;
            if let Some(insert_rhythm) = ticks_to_filled_rhythm(shortfall) {
                let head_steps: Vec<i32> = filled_heads
                    .iter()
                    .map(|&(_, hy)| (((staff.y_bottom as f32) - hy) / (unit * 0.5)).round() as i32)
                    .collect();

                let mut best_insert: Option<(usize, usize, i32)> = None; // (head_idx, close_matches, score)
                for skip_k in 0..k_filled {
                    let mut score = 0i32;
                    let mut close_matches = 0usize;
                    let mut k_cursor = 0usize;
                    for &s_idx in &sm.filled_indices {
                        if k_cursor == skip_k {
                            k_cursor += 1;
                        }
                        if let Some((st, oc)) = parse_simple_pitch(&symbols[s_idx].pitch) {
                            let pred_hs = diatonic_index(st, oc) - base_diatonic;
                            let diff = (pred_hs - head_steps[k_cursor]).abs();
                            if diff == 0 {
                                score += 10;
                                close_matches += 1;
                            } else if diff == 1 {
                                score += 4;
                                close_matches += 1;
                            } else {
                                score -= diff.min(6);
                            }
                        }
                        k_cursor += 1;
                    }
                    if best_insert.map(|(_, _, bs)| score > bs).unwrap_or(true) {
                        best_insert = Some((skip_k, close_matches, score));
                    }
                }

                if let Some((skip_k, close_matches, _)) = best_insert {
                    if close_matches * 10 >= n_filled * 7 {
                        let (_, ins_hy) = filled_heads[skip_k];
                        let ins_hs =
                            (((staff.y_bottom as f32) - ins_hy) / (unit * 0.5)).round() as i32;
                        let (ins_step, ins_oct) = diatonic_to_pitch(base_diatonic + ins_hs);
                        let ins_lift = key_signature_lift_str(sm.key_fifths, ins_step).to_string();
                        let insert_pos = if skip_k < n_filled {
                            sm.filled_indices[skip_k]
                        } else {
                            sm.filled_indices[n_filled - 1] + 1
                        };
                        pending_insertions.push((
                            insert_pos,
                            DecodedSymbol {
                                rhythm: insert_rhythm.to_string(),
                                pitch: format!("{ins_step}{ins_oct}"),
                                lift: ins_lift,
                                position: "upper".to_string(),
                                articulation: "_".to_string(),
                                slur: "_".to_string(),
                                attention: None,
                            },
                        ));

                        let mut k_cursor = 0usize;
                        for &sym_idx in &sm.filled_indices {
                            if k_cursor == skip_k {
                                k_cursor += 1;
                            }
                            let (hx, hy) = filled_heads[k_cursor];
                            matched.push((sym_idx, hx, hy));
                            k_cursor += 1;
                        }
                    }
                }
            }
        }

        let mut half_heads: Vec<(f32, f32)> = Vec::new();
        if !sm.half_indices.is_empty() {
            half_heads = detect_hollow_half_noteheads_in_span(
                page_gray,
                page_width,
                page_height,
                staff,
                x0,
                x1,
                &filled_heads,
            );
            if half_heads.len() == sm.half_indices.len() {
                for (&sym_idx, &(hx, hy)) in sm.half_indices.iter().zip(half_heads.iter()) {
                    matched.push((sym_idx, hx, hy));
                }
            }
        }

        if !sm.whole_indices.is_empty() {
            let mut excluded = filled_heads.clone();
            excluded.extend_from_slice(&half_heads);
            let whole_heads = detect_whole_noteheads_in_span(
                page_gray,
                page_width,
                page_height,
                staff,
                x0,
                x1,
                &excluded,
            );
            if whole_heads.len() == sm.whole_indices.len() {
                for (&sym_idx, &(hx, hy)) in sm.whole_indices.iter().zip(whole_heads.iter()) {
                    matched.push((sym_idx, hx, hy));
                }
            }
        }

        if matched.is_empty() {
            continue;
        }

        // Trie dans l'ordre chronologique de la mesure pour propager correctement les altérations accidentelles.
        matched.sort_by_key(|&(sym_idx, _, _)| sym_idx);

        let mut measure_printed_accidentals: std::collections::HashSet<char> =
            std::collections::HashSet::new();

        for (sym_idx, hx, hy) in matched {
            let half_step = (((staff.y_bottom as f32) - hy) / (unit * 0.5)).round() as i32;
            let (true_step, true_oct) = diatonic_to_pitch(base_diatonic + half_step);
            let new_pitch = format!("{true_step}{true_oct}");
            let old_step = parse_simple_pitch(&symbols[sym_idx].pitch).map(|(st, _)| st);
            let old_key_lift = old_step.map(|st| key_signature_lift_str(sm.key_fifths, st));
            let pitch_changed = symbols[sym_idx].pitch != new_pitch;

            // Garde-fou pour notes blanches/rondes : ne jamais sauter de > 5 demi-interlignes
            // loin d'une vraie tête creuse déjà visible à la hauteur prédite par `homr`.
            if pitch_changed && is_hollow_note_rhythm(&symbols[sym_idx].rhythm) {
                if let Some((ost, ooct)) = parse_simple_pitch(&symbols[sym_idx].pitch) {
                    let pred_hs = diatonic_index(ost, ooct) - base_diatonic;
                    if (pred_hs - half_step).abs() > 5 {
                        let y_pred =
                            (staff.y_bottom as f32) - (pred_hs as f32) * (unit * 0.5);
                        let (pred_ring, _) = best_hollow_ring_at_y(
                            page_gray,
                            page_width,
                            page_height,
                            hx,
                            y_pred,
                            unit,
                            2.0 * unit,
                        );
                        if pred_ring >= 0.58 {
                            handled[sym_idx] = true;
                            continue;
                        }
                    }
                }
            }

            if pitch_changed {
                symbols[sym_idx].pitch = new_pitch;
            }

            // Vérifie l'altération (respecte l'armure sauf si un signe d'altération est réellement imprimé à gauche).
            let key_lift = key_signature_lift_str(sm.key_fifths, true_step);
            let cur_lift = symbols[sym_idx].lift.as_str();
            let contradicts_key = match cur_lift {
                "#" | "##" | "b" | "bb" => cur_lift != key_lift,
                "N" | "_" | "." => key_lift != "_",
                _ => false,
            };

            if pitch_changed {
                // Si `homr` n'avait prédit aucune altération accidentelle (son `lift` correspondait
                // simplement à l'armure de l'ancienne note, ex. C# en La majeur), ne jamais reporter
                // cette altération d'armure sur la nouvelle note (ce qui créerait un faux `B#`).
                let was_just_old_key_sig = old_key_lift == Some(cur_lift);
                if was_just_old_key_sig {
                    symbols[sym_idx].lift = key_lift.to_string();
                } else {
                    let has_glyph = has_printed_accidental_left_of(
                        page_gray,
                        page_width,
                        page_height,
                        staff,
                        hx,
                        hy,
                        unit,
                    );
                    if !has_glyph && !measure_printed_accidentals.contains(&true_step) {
                        symbols[sym_idx].lift = key_lift.to_string();
                    } else if has_glyph {
                        measure_printed_accidentals.insert(true_step);
                    }
                }
            } else if contradicts_key && !measure_printed_accidentals.contains(&true_step) {
                let has_glyph = has_printed_accidental_left_of(
                    page_gray,
                    page_width,
                    page_height,
                    staff,
                    hx,
                    hy,
                    unit,
                );
                if has_glyph {
                    measure_printed_accidentals.insert(true_step);
                } else {
                    symbols[sym_idx].lift = key_lift.to_string();
                }
            }

            handled[sym_idx] = true;
        }
    }

    // Applique les insertions de notes manquantes en ordre décroissant d'indice.
    if !pending_insertions.is_empty() {
        pending_insertions.sort_by(|a, b| b.0.cmp(&a.0));
        for (pos, sym) in pending_insertions {
            let clamped = pos.min(symbols.len());
            symbols.insert(clamped, sym);
            handled.insert(clamped, true);
        }
    }

    handled
}

/// Détecte les barres de mesure verticales internes sur une portée (traits verticaux fins
/// traversant les 5 lignes sans tête de note accolée).
fn detect_internal_barlines_on_staff(
    gray: &[u8],
    w: u32,
    h: u32,
    staff: &DetectedStaff,
) -> Vec<u32> {
    let unit = staff.unit_size();
    let y0 = staff.y_top as usize;
    let y1 = (staff.y_bottom as usize).min(h as usize - 1);
    let span_y = y1.saturating_sub(y0) + 1;
    if span_y < 12 {
        return Vec::new();
    }

    let x_start = (staff.x_min + (5.0 * unit).round() as u32).min(staff.x_max);
    let x_end = staff.x_max.saturating_sub((2.0 * unit).round() as u32);
    if x_end <= x_start {
        return Vec::new();
    }

    let pw = w as usize;
    let mut bars = Vec::new();
    let mut x = x_start;
    while x <= x_end {
        let xi = x as usize;
        let mut dark_rows = 0usize;
        for y in y0..=y1 {
            if gray[y * pw + xi] < 165 {
                dark_rows += 1;
            }
        }
        if dark_rows * 100 >= span_y * 92 {
            // Mesure la largeur du trait vertical (une barre de mesure fait <= 6 px ; une barre épaisse <= 10 px).
            let run_start = x;
            while x <= x_end {
                let cx = x as usize;
                let mut d = 0usize;
                for y in y0..=y1 {
                    if gray[y * pw + cx] < 165 {
                        d += 1;
                    }
                }
                if d * 100 >= span_y * 85 {
                    x += 1;
                } else {
                    break;
                }
            }
            let bar_w = x - run_start;
            let bar_center = (run_start + x - 1) / 2;
            // Accepte les barres simples (<= 8 px) ainsi que les barres de reprise épaisses `:||:` (<= 0.75 * unit),
            // mais ignore les barres de début de reprise `||:` placées en tout début de système juste après la clef/armure.
            let max_bar_w = (0.75 * unit).round().clamp(10.0, 18.0) as u32;
            let is_opening_repeat_start =
                bar_w >= 5 && bar_center < staff.x_min + (10.5 * unit).round() as u32;
            let is_valid_bar_width = bar_w <= max_bar_w && !is_opening_repeat_start;

            // Vérifie qu'il ne s'agit pas d'une hampe longue de note (une vraie barre de mesure
            // n'a pas de tête de note — pleine OU blanche creuse — collée immédiatement contre elle,
            // y compris sur les lignes supplémentaires basses/hautes comme Ré4 ou La5).
            let mut touches_notehead = false;
            if bar_w <= 8 {
                let side_off = (0.55 * unit).round() as i32;
                let check_rx = (0.32 * unit).round().max(2.0) as i32;
                let check_ry = (0.26 * unit).round().max(2.0) as i32;
                'check: for side in [-1i32, 1] {
                    let cx = (bar_center as i32) + side * side_off;
                    if cx - check_rx < 0 || cx + check_rx >= w as i32 {
                        continue;
                    }
                    for s in -4i32..=12 {
                        let cy = ((staff.y_bottom as f32) - (s as f32) * (unit * 0.5)).round() as i32;
                        if cy - check_ry < 0 || cy + check_ry >= h as i32 {
                            continue;
                        }
                        let mut tot = 0u32;
                        let mut dk = 0u32;
                        for oy in -check_ry..=check_ry {
                            let row = ((cy + oy) as usize) * pw;
                            for ox in -check_rx..=check_rx {
                                tot += 1;
                                if gray[row + ((cx + ox) as usize)] < 165 {
                                    dk += 1;
                                }
                            }
                        }
                        if tot > 0 && dk * 100 >= tot * 74 {
                            touches_notehead = true;
                            break 'check;
                        }
                        // Rejette aussi la hampe d'une blanche (`note_2` / `note_2.`) qui traverse
                        // les 5 lignes de la portée (ex. Ré4/Do4/Mi4 avec hampe montante).
                        for dx_try in [-2i32, 0, 2] {
                            if evaluate_hollow_notehead_at(gray, w, h, cx + dx_try, cy, unit)
                                .is_some()
                            {
                                touches_notehead = true;
                                break 'check;
                            }
                        }
                    }
                }
            }

            // Vérifie que le trait vertical est bien une barre de mesure dégagée et non le fût
            // vertical d'un chiffrage `4/4` (ou d'un dièse `#` d'armure) entouré d'encre dans
            // plusieurs interlignes (limité à la zone d'en-tête gauche afin de ne jamais rejeter
            // une barre de reprise `:||:` en milieu de portée dont les points occupent 2 interlignes).
            let mut is_glyph_stroke = false;
            let in_header_zone = bar_center < staff.x_min + (14.0 * unit).round() as u32;
            if bar_w <= 8 && in_header_zone && !touches_notehead && staff.line_ys.len() == 5 {
                let gap_w = (0.48 * unit).round().max(3.0) as u32;
                let run_end = x.saturating_sub(1);
                let mut cluttered_left = 0usize;
                let mut cluttered_right = 0usize;

                for k in 0..4 {
                    let ly0 = staff.line_ys[k] as usize;
                    let ly1 = staff.line_ys[k + 1] as usize;
                    let margin = ((ly1.saturating_sub(ly0)) / 4).max(1);
                    let sy0 = (ly0 + margin).min(h as usize - 1);
                    let sy1 = ly1.saturating_sub(margin).max(sy0);

                    // Zone immédiatement à gauche de `run_start`.
                    let lx0 = run_start.saturating_sub(gap_w + 1);
                    let lx1 = run_start.saturating_sub(1);
                    if lx1 > lx0 {
                        let mut tot = 0u32;
                        let mut dk = 0u32;
                        for yy in sy0..=sy1 {
                            let row = yy * pw;
                            for xx in lx0..lx1 {
                                tot += 1;
                                if gray[row + (xx as usize)] < 165 {
                                    dk += 1;
                                }
                            }
                        }
                        if tot > 0 && dk * 100 >= tot * 32 {
                            cluttered_left += 1;
                        }
                    }

                    // Zone immédiatement à droite de `run_end`.
                    let rx0 = (run_end + 1).min(w);
                    let rx1 = (run_end + 1 + gap_w).min(w);
                    if rx1 > rx0 {
                        let mut tot = 0u32;
                        let mut dk = 0u32;
                        for yy in sy0..=sy1 {
                            let row = yy * pw;
                            for xx in rx0..rx1 {
                                tot += 1;
                                if gray[row + (xx as usize)] < 165 {
                                    dk += 1;
                                }
                            }
                        }
                        if tot > 0 && dk * 100 >= tot * 32 {
                            cluttered_right += 1;
                        }
                    }
                }

                // Un chiffre `4/4` remplit au moins 2 interlignes à gauche (les deux `4`) et
                // souvent 1–2 à droite ; une barre simple ou double `||` garde au moins un côté libre.
                if (cluttered_left >= 2 && (cluttered_right >= 1 || cluttered_left >= 3))
                    || (cluttered_right >= 2 && (cluttered_left >= 1 || cluttered_right >= 3))
                {
                    is_glyph_stroke = true;
                }
            }

            // Vérifie que les lignes de portée continuent réellement à droite de `bar_center`
            // (exclut toute barre finale ou double-barre en fin de système).
            let mut staff_continues_right = true;
            if is_valid_bar_width && !touches_notehead && !is_glyph_stroke && staff.line_ys.len() == 5 {
                let r_lo = (bar_center + (1.0 * unit).round().max(8.0) as u32).min(w.saturating_sub(1));
                let r_hi = (bar_center + (3.2 * unit).round().max(24.0) as u32).min(w.saturating_sub(1));
                if r_hi <= r_lo + 4 {
                    staff_continues_right = false;
                } else {
                    let mut ok_cols = 0u32;
                    let total_cols = r_hi - r_lo + 1;
                    for rx in r_lo..=r_hi {
                        let rxi = rx as usize;
                        let mut hit_lines = 0usize;
                        for &ly in &staff.line_ys {
                            let y_lo = (ly as usize).saturating_sub(2);
                            let y_hi = ((ly as usize) + 2).min(h as usize - 1);
                            if (y_lo..=y_hi).any(|yy| gray[yy * pw + rxi] < 175) {
                                hit_lines += 1;
                            }
                        }
                        if hit_lines >= 3 {
                            ok_cols += 1;
                        }
                    }
                    if ok_cols * 100 < total_cols * 55 {
                        staff_continues_right = false;
                    }
                }
            }

            if is_valid_bar_width && !touches_notehead && !is_glyph_stroke && staff_continues_right {
                bars.push(bar_center);
                x = bar_center + (2.5 * unit).round() as u32;
                continue;
            }
        }
        x += 1;
    }

    bars
}

/// Vérifie qu'une hampe verticale droite (>= 1.85u) est rattachée au bord droit (montante)
/// ou au bord gauche (descendante) d'une tête de note centrée en `(cx, cy)`.
fn has_attached_stem_at(gray: &[u8], w: u32, h: u32, cx: i32, cy: i32, unit: f32) -> bool {
    let pw = w as usize;
    let stem_off_min = (0.34 * unit).round().max(2.0) as i32;
    let stem_off_max = (0.82 * unit).round().max(4.0) as i32;
    let stem_y_start = (0.20 * unit).round().max(2.0) as i32;
    let stem_y_end = (2.05 * unit).round().max(10.0) as i32;
    let min_total = ((stem_y_end - stem_y_start) as u32 * 3 / 4).max(8);

    for &(side, dir) in &[(1i32, -1i32), (-1i32, 1i32)] {
        for off in stem_off_min..=stem_off_max {
            let sx = cx + side * off;
            if sx < 0 || sx + 1 >= w as i32 {
                continue;
            }
            let sxu = sx as usize;
            let mut total = 0u32;
            let mut dark = 0u32;
            for dy in stem_y_start..=stem_y_end {
                let sy = cy + dir * dy;
                if sy < 0 || sy >= h as i32 {
                    break;
                }
                total += 1;
                let row = (sy as usize) * pw;
                if gray[row + sxu] < 190 || gray[row + sxu + 1] < 190 {
                    dark += 1;
                }
            }
            if total >= min_total && dark * 100 >= total * 82 {
                return true;
            }
        }
    }
    false
}

/// Détecte une barre de ligature horizontale ou inclinée épaisse s'étendant à gauche (`dir = -1`)
/// ou à droite (`dir = +1`) de `(cx, cy)`.
fn is_thick_beam_side_at(gray: &[u8], w: u32, h: u32, cx: i32, cy: i32, unit: f32, dir: i32) -> bool {
    let pw = w as usize;
    let d1 = (0.85 * unit).round() as i32;
    let d2 = (1.40 * unit).round() as i32;
    let slope_band = (0.35 * unit).round().max(3.0) as i32;
    let mut thick_cols = 0u32;
    let mut checked = 0u32;
    let mut d = d1;
    while d <= d2 {
        let sx = (cx + dir * d).clamp(0, w as i32 - 1) as usize;
        let mut max_run = 0u32;
        let mut cur_run = 0u32;
        for oy in -slope_band..=slope_band {
            let r = ((cy + oy).clamp(0, h as i32 - 1) as usize) * pw;
            if gray[r + sx] < 155 {
                cur_run += 1;
                if cur_run > max_run {
                    max_run = cur_run;
                }
            } else {
                cur_run = 0;
            }
        }
        if max_run >= 4 {
            thick_cols += 1;
        }
        checked += 1;
        d += 2;
    }
    checked > 0 && thick_cols * 4 >= checked * 3
}

/// Évalue la qualité d'un anneau ovale de note blanche (`note_2` / `note_1`) centré en `(cx, cy)` :
/// intérieur clair (même si une ligne de portée traverse le centre), arcs haut/bas et parois
/// gauche/droite fermées. Retourne `Some((score_0_1, y_centré_raffiné))`.
fn evaluate_hollow_notehead_at(
    gray: &[u8],
    w: u32,
    h: u32,
    cx: i32,
    cy: i32,
    unit: f32,
) -> Option<(f32, f32)> {
    let margin_x = (0.90 * unit).ceil() as i32;
    let margin_y = (0.58 * unit).ceil() as i32;
    if cx < margin_x || cx + margin_x >= w as i32 || cy < margin_y || cy + margin_y >= h as i32 {
        return None;
    }
    let pw = w as usize;

    // 1. Intérieur ovale clair (tolère une ligne de portée fine de ~2 px passant au milieu).
    let in_rx = (0.30 * unit).max(2.0);
    let in_ry = (0.22 * unit).max(2.0);
    let in_rx_i = in_rx.ceil() as i32;
    let in_ry_i = in_ry.ceil() as i32;
    let mut in_tot = 0u32;
    let mut in_bright = 0u32;
    let mut in_dark = 0u32;
    for oy in -in_ry_i..=in_ry_i {
        let ny = (oy as f32) / in_ry;
        let row = ((cy + oy) as usize) * pw;
        for ox in -in_rx_i..=in_rx_i {
            let nx = (ox as f32) / in_rx;
            if nx * nx + ny * ny <= 1.0 {
                in_tot += 1;
                let v = gray[row + ((cx + ox) as usize)];
                if v >= 175 {
                    in_bright += 1;
                } else if v < 155 {
                    in_dark += 1;
                }
            }
        }
    }
    if in_tot == 0 {
        return None;
    }
    let bright_frac = (in_bright as f32) / (in_tot as f32);
    let dark_frac = (in_dark as f32) / (in_tot as f32);
    if bright_frac < 0.30 || dark_frac > 0.62 {
        return None;
    }

    // 2. Arcs supérieur et inférieur sombres de l'anneau ovale (bornés à 0.46*unit et
    //    `ox in -0.22u..+0.22u` pour ne capter ni une liaison sous la note ni une hampe sur le bord).
    let arc_hx = (0.22 * unit).round().max(2.0) as i32;
    let arc_y0 = (0.18 * unit).round().max(2.0) as i32;
    let arc_y1 = (0.46 * unit).round().max(4.0) as i32;
    let mut top_hits = 0u32;
    let mut bot_hits = 0u32;
    let mut top_y_sum = 0.0_f32;
    let mut top_y_cnt = 0.0_f32;
    let mut bot_y_sum = 0.0_f32;
    let mut bot_y_cnt = 0.0_f32;
    let cols = (2 * arc_hx + 1) as u32;
    for ox in -arc_hx..=arc_hx {
        let x = (cx + ox) as usize;
        let mut t_dk = 0u32;
        for dy in arc_y0..=arc_y1 {
            let y = (cy - dy) as usize;
            if gray[y * pw + x] < 165 {
                t_dk += 1;
                top_y_sum += y as f32;
                top_y_cnt += 1.0;
            }
        }
        if t_dk >= 2 {
            top_hits += 1;
        }
        let mut b_dk = 0u32;
        for dy in arc_y0..=arc_y1 {
            let y = (cy + dy) as usize;
            if gray[y * pw + x] < 165 {
                b_dk += 1;
                bot_y_sum += y as f32;
                bot_y_cnt += 1.0;
            }
        }
        if b_dk >= 2 {
            bot_hits += 1;
        }
    }
    let top_cov = (top_hits as f32) / (cols as f32);
    let bot_cov = (bot_hits as f32) / (cols as f32);
    if top_cov < 0.68 || bot_cov < 0.68 {
        return None;
    }

    // 3. Parois gauche et droite sombres — exige la symétrie haut/bas (empêche un décalage
    //    d'un demi-interligne vers une liaison sous une ronde posée sur ligne supplémentaire).
    let wall_y_min = (0.06 * unit).round().max(1.0) as i32;
    let wall_y_max = (0.30 * unit).round().max(2.0) as i32;
    let wall_x0 = (0.30 * unit).round().max(2.0) as i32;
    let wall_x1 = (0.88 * unit).round().max(5.0) as i32;
    let half_rows = (wall_y_max - wall_y_min + 1).max(1) as u32;

    let mut ul_hits = 0u32;
    let mut ur_hits = 0u32;
    let mut ll_hits = 0u32;
    let mut lr_hits = 0u32;
    for dy in wall_y_min..=wall_y_max {
        let row_up = ((cy - dy) as usize) * pw;
        let row_dn = ((cy + dy) as usize) * pw;
        if (wall_x0..=wall_x1).any(|dx| gray[row_up + ((cx - dx) as usize)] < 165) {
            ul_hits += 1;
        }
        if (wall_x0..=wall_x1).any(|dx| gray[row_up + ((cx + dx) as usize)] < 165) {
            ur_hits += 1;
        }
        if (wall_x0..=wall_x1).any(|dx| gray[row_dn + ((cx - dx) as usize)] < 165) {
            ll_hits += 1;
        }
        if (wall_x0..=wall_x1).any(|dx| gray[row_dn + ((cx + dx) as usize)] < 165) {
            lr_hits += 1;
        }
    }
    let ul_cov = (ul_hits as f32) / (half_rows as f32);
    let ur_cov = (ur_hits as f32) / (half_rows as f32);
    let ll_cov = (ll_hits as f32) / (half_rows as f32);
    let lr_cov = (lr_hits as f32) / (half_rows as f32);
    let left_cov = 0.5 * (ul_cov + ll_cov);
    let right_cov = 0.5 * (ur_cov + lr_cov);
    let upper_wall_cov = 0.5 * (ul_cov + ur_cov);
    let lower_wall_cov = 0.5 * (ll_cov + lr_cov);
    if left_cov < 0.50 || right_cov < 0.50 || upper_wall_cov < 0.55 || lower_wall_cov < 0.55 {
        return None;
    }

    // Centre vertical robuste : moyenne des arcs haut/bas strictement au centre horizontal
    // (`ox in -0.22u..+0.22u`, totalement insensible aux hampes sur les bords gauche/droite).
    let wall_sym = upper_wall_cov.min(lower_wall_cov);
    let score = (top_cov + bot_cov + left_cov + right_cov) * 0.20
        + wall_sym * 0.14
        + bright_frac.min(0.45) * 0.14;
    let refined_y = if top_y_cnt > 0.0 && bot_y_cnt > 0.0 {
        0.5 * ((top_y_sum / top_y_cnt) + (bot_y_sum / bot_y_cnt))
    } else {
        cy as f32
    };
    Some((score, refined_y))
}

/// Recherche le meilleur score d'anneau de note blanche (`note_2`/`note_1`) à une ordonnée `py` donnée.
fn best_hollow_ring_at_y(
    gray: &[u8],
    w: u32,
    h: u32,
    px: f32,
    py: f32,
    unit: f32,
    dx_max: f32,
) -> (f32, f32) {
    let step_x = (unit * 0.18).max(1.5);
    let y_center = py.round() as i32;
    let mut best = 0.0_f32;
    let mut best_cx = px;
    let mut dx = -dx_max;
    while dx <= dx_max + 0.1 {
        let cx = (px + dx).round() as i32;
        for dy_off in [-2i32, 0, 2] {
            let cy = y_center + dy_off;
            if let Some((score, _)) = evaluate_hollow_notehead_at(gray, w, h, cx, cy, unit) {
                if score > best {
                    best = score;
                    best_cx = cx as f32;
                }
            }
        }
        dx += step_x;
    }
    (best, best_cx)
}

/// Vérifie qu'une tête de note située hors des 5 lignes de la portée (`half_step <= -2` ou
/// `half_step >= 10`) repose bien sur au moins une ligne supplémentaire horizontale (`ledger line`)
/// dépassant légèrement de part et d'autre de la tête.
///
/// Élimine radicalement les faux positifs sur les nuances (`pp`, `p`, `mp`, `mf`), numéros de mesure
/// et lettres de paroles (`o`, `p`, `d`, `b`) flottant au-dessus ou au-dessous de la portée.
fn has_ledger_line_support(
    gray: &[u8],
    w: u32,
    h: u32,
    staff: &DetectedStaff,
    cx: f32,
    cy: f32,
) -> bool {
    let unit = staff.unit_size();
    let half_step = ((staff.y_bottom as f32) - cy) / (unit * 0.5);
    // À l'intérieur de la portée ou dans l'interligne immédiatement adjacent (`-1` ou `+9`) :
    // aucune ligne supplémentaire n'est requise.
    if (-1.45..=9.45).contains(&half_step) {
        return true;
    }

    let req_hs = if half_step < -1.45 { -2 } else { 10 };
    let target_y = ((staff.y_bottom as f32) - (req_hs as f32) * (unit * 0.5)).round() as i32;
    let pw = w as usize;
    let cx_i = cx.round() as i32;

    let half_span = (0.85 * unit).round().max(6.0) as i32;
    let x_lo = (cx_i - half_span).max(0);
    let x_hi = (cx_i + half_span).min(w as i32 - 1);
    if x_hi <= x_lo + 4 {
        return false;
    }

    // Cherche un trait horizontal continu d'au moins 72 % de la largeur `[cx - 0.85u .. cx + 0.85u]`
    // centré à `target_y ± 2 px`, avec fond clair au-dessus et au-dessous sur les ailes (exclut
    // les lettres pleines et nuances italiques comme `pp`).
    let wing_off = (0.82 * unit).round().max(6.0) as i32;
    let clear_dy = (0.34 * unit).round().max(3.0) as i32;
    for dy in -2i32..=2 {
        let y = target_y + dy;
        if y - clear_dy < 0 || y + clear_dy >= h as i32 {
            continue;
        }
        let mut dark_cols = 0u32;
        let total_cols = (x_hi - x_lo + 1) as u32;
        for x in x_lo..=x_hi {
            // Tolère ±1 px d'épaisseur / antialiasing sur la ligne supplémentaire.
            let is_line_ink = (-1i32..=1).any(|o| {
                let yy = (y + o).clamp(0, h as i32 - 1) as usize;
                gray[yy * pw + (x as usize)] < 170
            });
            if is_line_ink {
                dark_cols += 1;
            }
        }
        if dark_cols * 100 < total_cols * 72 {
            continue;
        }

        // Vérifie que la ligne est fine (fond clair au-dessus et au-dessous sur au moins une aile).
        let mut thin_wings = 0u32;
        for sign in [-1i32, 1] {
            let wx = cx_i + sign * wing_off;
            if wx >= 0 && wx < w as i32 {
                let above = gray[((y - clear_dy) as usize) * pw + (wx as usize)];
                let below = gray[((y + clear_dy) as usize) * pw + (wx as usize)];
                if above >= 185 && below >= 185 {
                    thin_wings += 1;
                }
            }
        }
        if thin_wings >= 1 {
            return true;
        }
    }

    false
}

/// Détecte toutes les têtes de notes blanches (`note_2`, ovales creux munis d'une hampe) dans la
/// tranche horizontale `[x0..x1]` d'une portée monophonique, en excluant les abscisses déjà occupées
/// par des têtes de notes pleines.
pub(crate) fn detect_hollow_half_noteheads_in_span(
    gray: &[u8],
    w: u32,
    h: u32,
    staff: &DetectedStaff,
    x0: u32,
    x1: u32,
    filled_heads: &[(f32, f32)],
) -> Vec<(f32, f32)> {
    let unit = staff.unit_size();
    let margin_x = (0.90 * unit).ceil() as i32;
    let margin_y = (0.58 * unit).ceil() as i32;

    let y_min = ((staff.y_top as f32) - 2.8 * unit)
        .round()
        .max(margin_y as f32) as i32;
    let y_max = ((staff.y_bottom as f32) + 2.8 * unit)
        .round()
        .min((h as i32 - 1 - margin_y) as f32) as i32;
    let x_lo = (x0 as i32).max(margin_x);
    let x_hi = (x1 as i32).min(w as i32 - 1 - margin_x);
    if x_hi <= x_lo || y_max <= y_min {
        return Vec::new();
    }

    let excl_rx = 1.25 * unit;
    let mut candidates: Vec<(f32, f32, f32)> = Vec::new(); // (score, cx, refined_y)

    let mut cy = y_min;
    while cy <= y_max {
        let mut cx = x_lo;
        while cx <= x_hi {
            let near_filled = filled_heads
                .iter()
                .any(|&(fx, fy)| (fx - (cx as f32)).abs() < excl_rx && (fy - (cy as f32)).abs() < 1.15 * unit);
            if !near_filled {
                if let Some((score, refined_y)) =
                    evaluate_hollow_notehead_at(gray, w, h, cx, cy, unit)
                {
                    if score >= 0.62
                        && has_ledger_line_support(gray, w, h, staff, cx as f32, refined_y)
                        && !is_thick_beam_side_at(gray, w, h, cx, cy, unit, -1)
                        && !is_thick_beam_side_at(gray, w, h, cx, cy, unit, 1)
                        && has_attached_stem_at(gray, w, h, cx, cy, unit)
                    {
                        candidates.push((score, cx as f32, refined_y));
                    }
                }
            }
            cx += 2;
        }
        cy += 2;
    }

    candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let nms_rx = 1.25 * unit;
    let mut peaks: Vec<(f32, f32)> = Vec::new();
    for &(_, cx, ry) in &candidates {
        if !peaks.iter().any(|&(px, _)| (px - cx).abs() < nms_rx) {
            peaks.push((cx, ry));
        }
    }
    peaks.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    peaks
}

/// Détecte les têtes de rondes (`note_1`, ovales creux larges sans hampe) dans `[x0..x1]`,
/// en excluant les abscisses déjà occupées par des têtes pleines ou des blanches.
pub(crate) fn detect_whole_noteheads_in_span(
    gray: &[u8],
    w: u32,
    h: u32,
    staff: &DetectedStaff,
    x0: u32,
    x1: u32,
    excluded_heads: &[(f32, f32)],
) -> Vec<(f32, f32)> {
    let unit = staff.unit_size();
    let margin_x = (0.90 * unit).ceil() as i32;
    let margin_y = (0.58 * unit).ceil() as i32;

    let y_min = ((staff.y_top as f32) - 2.6 * unit)
        .round()
        .max(margin_y as f32) as i32;
    let y_max = ((staff.y_bottom as f32) + 2.6 * unit)
        .round()
        .min((h as i32 - 1 - margin_y) as f32) as i32;
    let x_lo = (x0 as i32).max(margin_x);
    let x_hi = (x1 as i32).min(w as i32 - 1 - margin_x);
    if x_hi <= x_lo || y_max <= y_min {
        return Vec::new();
    }

    let excl_rx = 1.40 * unit;
    let excl_ry = 1.15 * unit;
    let mut candidates: Vec<(f32, f32, f32)> = Vec::new();

    let mut cy = y_min;
    while cy <= y_max {
        let mut cx = x_lo;
        while cx <= x_hi {
            let near_excl = excluded_heads.iter().any(|&(fx, fy)| {
                (fx - (cx as f32)).abs() < excl_rx && (fy - (cy as f32)).abs() < excl_ry
            });
            if !near_excl {
                if let Some((score, refined_y)) =
                    evaluate_hollow_notehead_at(gray, w, h, cx, cy, unit)
                {
                    if score >= 0.68
                        && has_ledger_line_support(gray, w, h, staff, cx as f32, refined_y)
                        && !is_thick_beam_side_at(gray, w, h, cx, cy, unit, -1)
                        && !is_thick_beam_side_at(gray, w, h, cx, cy, unit, 1)
                        && !has_attached_stem_at(gray, w, h, cx, cy, unit)
                    {
                        candidates.push((score, cx as f32, refined_y));
                    }
                }
            }
            cx += 2;
        }
        cy += 2;
    }

    candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let nms_rx = 1.50 * unit;
    let mut peaks: Vec<(f32, f32)> = Vec::new();
    for &(_, cx, ry) in &candidates {
        if !peaks.iter().any(|&(px, _)| (px - cx).abs() < nms_rx) {
            peaks.push((cx, ry));
        }
    }
    peaks.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    peaks
}

/// Détecte toutes les têtes de notes pleines (noires, croches, doubles…) dans la tranche horizontale
/// `[x0..x1]` d'une portée monophonique, triées strictement de gauche à droite (`cx`).
pub(crate) fn detect_filled_noteheads_in_span(
    gray: &[u8],
    w: u32,
    h: u32,
    staff: &DetectedStaff,
    x0: u32,
    x1: u32,
) -> Vec<(f32, f32)> {
    let unit = staff.unit_size();
    let rx = (0.42 * unit).max(2.5);
    let ry = (0.31 * unit).max(2.0);
    let rx_i = rx.ceil() as i32;
    let ry_i = ry.ceil() as i32;
    let pw = w as usize;

    // Pré-calcule les offsets `(ox, oy)` à l'intérieur de l'ellipse de tête de note.
    let mut oval_offsets: Vec<(i32, i32)> = Vec::new();
    for oy in -ry_i..=ry_i {
        let ny = (oy as f32) / ry;
        for ox in -rx_i..=rx_i {
            let nx = (ox as f32) / rx;
            if nx * nx + ny * ny <= 1.0 {
                oval_offsets.push((ox, oy));
            }
        }
    }
    let oval_total = oval_offsets.len().max(1) as f32;

    let y_min = ((staff.y_top as f32) - 2.8 * unit).round().max(ry_i as f32) as i32;
    let y_max = ((staff.y_bottom as f32) + 2.8 * unit)
        .round()
        .min((h as i32 - 1 - ry_i) as f32) as i32;
    let x_lo = (x0 as i32).max(rx_i);
    let x_hi = (x1 as i32).min(w as i32 - 1 - rx_i);
    if x_hi <= x_lo || y_max <= y_min {
        return Vec::new();
    }

    let min_center_h = (0.65 * unit).round().max(5.0) as i32;
    let step_x = 2i32;
    let step_y = 2i32;
    let mut candidates: Vec<(f32, f32, f32)> = Vec::new(); // (score, cx, cy)

    let mut cy = y_min;
    while cy <= y_max {
        let mut cx = x_lo;
        while cx <= x_hi {
            // Rejet rapide sur le pixel central : une tête de note pleine est sombre en son centre.
            if gray[(cy as usize) * pw + (cx as usize)] < 150 {
                let mut dark = 0u32;
                for &(ox, oy) in &oval_offsets {
                    if gray[((cy + oy) as usize) * pw + ((cx + ox) as usize)] < 165 {
                        dark += 1;
                    }
                }
                let fill = (dark as f32) / oval_total;
                if fill >= 0.80 {
                    // Mesure la hauteur verticale sombre continue au centre `cx` (élimine les barres/demi-pauses fines).
                    let mut up = 0i32;
                    while cy - up - 1 >= 0
                        && up < (unit as i32)
                        && gray[((cy - up - 1) as usize) * pw + (cx as usize)] < 170
                    {
                        up += 1;
                    }
                    let mut dn = 0i32;
                    while cy + dn + 1 < h as i32
                        && dn < (unit as i32)
                        && gray[((cy + dn + 1) as usize) * pw + (cx as usize)] < 170
                    {
                        dn += 1;
                    }
                    let center_h = up + dn + 1;
                    if center_h >= min_center_h
                        && !is_thick_beam_side_at(gray, w, h, cx, cy, unit, -1)
                        && !is_thick_beam_side_at(gray, w, h, cx, cy, unit, 1)
                        && has_attached_stem_at(gray, w, h, cx, cy, unit)
                    {
                        // Score combinant remplissage ovale et épaisseur verticale (une vraie tête fait ~0.9u).
                        let h_bonus = ((center_h as f32) / unit).min(1.0) * 0.25;
                        candidates.push((fill + h_bonus, cx as f32, cy as f32));
                    }
                }
            }
            cx += step_x;
        }
        cy += step_y;
    }

    // Non-maximum suppression horizontale 1D : la mesure étant monophonique (pas d'accord),
    // au plus une tête de note peut exister dans une bande de ±1.25u en X. Cela élimine
    // systématiquement les crochets/drapeaux situés à l'extrémité des hampes.
    candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let nms_rx = 1.25 * unit;
    let mut peaks: Vec<(f32, f32)> = Vec::new();

    for &(_, cx, cy) in &candidates {
        let too_close = peaks.iter().any(|&(px, _)| (px - cx).abs() < nms_rx);
        if !too_close {
            // Raffine le centroïde `(cx, cy)` au pixel près sur la fenêtre `±0.45u` autour du pic.
            let win_x = (0.45 * unit).round() as i32;
            let win_y = (0.40 * unit).round() as i32;
            let mut sum_x = 0.0_f32;
            let mut sum_y = 0.0_f32;
            let mut sum_w = 0.0_f32;
            for oy in -win_y..=win_y {
                let y = (cy.round() as i32 + oy).clamp(0, h as i32 - 1) as usize;
                for ox in -win_x..=win_x {
                    let x = (cx.round() as i32 + ox).clamp(0, w as i32 - 1) as usize;
                    let v = gray[y * pw + x];
                    if v < 165 {
                        let weight = (255 - v) as f32;
                        sum_x += (x as f32) * weight;
                        sum_y += (y as f32) * weight;
                        sum_w += weight;
                    }
                }
            }
            if sum_w > 0.0 {
                peaks.push((sum_x / sum_w, sum_y / sum_w));
            } else {
                peaks.push((cx, cy));
            }
        }
    }

    // Trie strictement de gauche à droite.
    peaks.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    peaks
}

/// Recherche la ligne horizontale la plus blanche entre la portée supérieure (`prev_bottom`)
/// et la portée inférieure (`next_top`), avec une légère préférence sous les paroles de la
/// portée du dessus (~60 % de l'inter-portée).
fn find_inter_staff_seam_y(
    gray: &[u8],
    page_width: u32,
    page_height: u32,
    x_min: u32,
    x_max: u32,
    prev_bottom: u32,
    next_top: u32,
) -> u32 {
    if next_top <= prev_bottom + 6 {
        return (prev_bottom + next_top) / 2;
    }

    let gap = next_top - prev_bottom;
    let search_start = (prev_bottom + ((gap as f32) * 0.28) as u32).min(page_height.saturating_sub(1));
    let search_end = (next_top.saturating_sub(((gap as f32) * 0.14) as u32))
        .max(search_start)
        .min(page_height.saturating_sub(1));

    let preferred_y = prev_bottom + ((gap as f32) * 0.60) as u32;
    let x0 = (x_min as usize).min(page_width as usize);
    let x1 = (x_max as usize).min(page_width as usize);
    let span = x1.saturating_sub(x0).max(1);
    let w = page_width as usize;

    let mut row_darkness: Vec<f32> = Vec::with_capacity((search_end - search_start + 1) as usize);
    for y in search_start..=search_end {
        let row_base = (y as usize) * w;
        let mut dark = 0usize;
        for x in x0..x1 {
            if gray[row_base + x] < 200 {
                dark += 1;
            }
        }
        row_darkness.push((dark as f32) / (span as f32));
    }

    let mut best_y = preferred_y.clamp(search_start, search_end);
    let mut best_score = f32::INFINITY;

    for idx in 0..row_darkness.len() {
        let y = search_start + idx as u32;
        // Moyenne glissante sur 5 lignes pour privilégier une vraie bande blanche continue.
        let lo = idx.saturating_sub(2);
        let hi = (idx + 2).min(row_darkness.len() - 1);
        let avg_ink: f32 =
            row_darkness[lo..=hi].iter().sum::<f32>() / ((hi - lo + 1) as f32);
        let dist_penalty =
            ((y as f32 - preferred_y as f32).abs() / (gap as f32).max(1.0)) * 0.008;
        let score = avg_ink + dist_penalty;
        if score < best_score {
            best_score = score;
            best_y = y;
        }
    }

    best_y
}

fn render_preview_data_url(
    gray: &[u8],
    width: u32,
    height: u32,
    staves: &[DetectedStaff],
    max_width: u32,
    draw_guides: bool,
) -> Result<String, String> {
    let mut rgb = RgbImage::new(width, height);
    for (idx, &luma) in gray.iter().enumerate() {
        let x = (idx as u32) % width;
        let y = (idx as u32) / width;
        rgb.put_pixel(x, y, Rgb([luma, luma, luma]));
    }

    if draw_guides {
        for (staff_idx, staff) in staves.iter().enumerate() {
            let band_top = staff.y_top.saturating_sub(3);
            let band_bottom = (staff.y_bottom + 3).min(height.saturating_sub(1));
            for y in band_top..=band_bottom {
                let is_border = y == band_top || y == band_bottom;
                for x in staff.x_min..staff.x_max.min(width) {
                    let px = rgb.get_pixel_mut(x, y);
                    if is_border {
                        *px = Rgb([2, 132, 199]);
                    } else {
                        px[0] = ((px[0] as u16 * 88 + 56 * 12) / 100) as u8;
                        px[1] = ((px[1] as u16 * 88 + 189 * 12) / 100) as u8;
                        px[2] = ((px[2] as u16 * 88 + 248 * 12) / 100) as u8;
                    }
                }
            }

            // Dessine en pointillés ambre la ligne de coupe réelle utilisée pour le recadrage ONNX.
            let (cx0, cy0, cx1, cy1) =
                compute_staff_crop_bounds(gray, width, height, staves, staff_idx);
            for &cut_y in &[cy0, cy1.min(height.saturating_sub(1))] {
                for x in cx0..cx1.min(width) {
                    if (x / 10) % 2 == 0 {
                        rgb.put_pixel(x, cut_y, Rgb([245, 158, 11]));
                    }
                }
            }
        }
    }

    let resized = if width > max_width {
        let new_h = ((height as f64) * (max_width as f64) / (width as f64)).round() as u32;
        image::imageops::resize(&rgb, max_width, new_h.max(1), FilterType::Triangle)
    } else {
        rgb
    };

    let mut png_bytes = Vec::new();
    resized
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|err| format!("Encodage aperçu PNG : {err}"))?;

    Ok(format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(png_bytes)
    ))
}

fn build_open_score_musicxml_scaffold(
    title: &str,
    parts: &[PartConfig],
    measure_count: usize,
) -> String {
    let escaped_title = escape_xml(title);
    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<score-partwise version=\"3.1\">\n");
    xml.push_str(&format!(
        "  <work><work-title>{escaped_title}</work-title></work>\n"
    ));
    xml.push_str("  <part-list>\n");
    xml.push_str("    <part-group type=\"start\" number=\"1\"><group-symbol>bracket</group-symbol><group-barline>yes</group-barline></part-group>\n");
    for part in parts {
        xml.push_str(&format!(
            "    <score-part id=\"{}\"><part-name>{}</part-name></score-part>\n",
            escape_xml(&part.part_id),
            escape_xml(&part.label)
        ));
    }
    xml.push_str("    <part-group type=\"stop\" number=\"1\"/>\n");
    xml.push_str("  </part-list>\n");

    for (idx, part) in parts.iter().enumerate() {
        let is_bass = part.label.to_ascii_lowercase().contains("bass")
            || (parts.len() >= 4 && idx == parts.len() - 1);
        let is_tenor = part.label.to_ascii_lowercase().contains("ténor")
            || part.label.to_ascii_lowercase().contains("tenor");
        let clef = if is_bass {
            "<clef><sign>F</sign><line>4</line></clef>"
        } else if is_tenor {
            "<clef><sign>G</sign><line>2</line><clef-octave-change>-1</clef-octave-change></clef>"
        } else {
            "<clef><sign>G</sign><line>2</line></clef>"
        };

        xml.push_str(&format!("  <part id=\"{}\">\n", escape_xml(&part.part_id)));
        for m in 1..=measure_count {
            xml.push_str(&format!("    <measure number=\"{m}\">\n"));
            if m == 1 {
                xml.push_str(&format!(
                    "      <attributes><divisions>1</divisions><key><fifths>0</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time>{clef}</attributes>\n"
                ));
                if idx == 0 {
                    xml.push_str("      <direction placement=\"above\"><direction-type><metronome><beat-unit>quarter</beat-unit><per-minute>90</per-minute></metronome></direction-type><sound tempo=\"90\"/></direction>\n");
                }
            }
            xml.push_str("      <note><rest/><duration>4</duration><type>whole</type></note>\n");
            if m == measure_count {
                xml.push_str("      <barline location=\"right\"><bar-style>light-heavy</bar-style></barline>\n");
            }
            xml.push_str("    </measure>\n");
        }
        xml.push_str("  </part>\n");
    }

    xml.push_str("</score-partwise>\n");
    xml
}

fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn slugify(input: &str) -> String {
    let slug: String = input
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "partition-pdf".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod staff_location_tests {
    use super::*;

    fn staff(y: u32) -> DetectedStaff {
        DetectedStaff { x_min: 50, x_max: 950, y_top: y, y_bottom: y + 40, line_ys: vec![y, y + 10, y + 20, y + 30, y + 40] }
    }

    fn loc(y_top: f32, y_bottom: f32) -> OmrMeasureLocation {
        OmrMeasureLocation {
            part_id: "P1".into(),
            measure_number: 14,
            page_number: 3,
            system_index: 1,
            staff_index: 4,
            measure_in_staff: 1,
            total_measures_in_staff: 4,
            x0_norm: 0.3,
            x1_norm: 0.5,
            y_top_norm: y_top,
            y_bottom_norm: y_bottom,
            clef: "clef_G2".into(),
            key_fifths: 3,
            time_beats: 4,
            time_beat_type: 4,
        }
    }

    /// Vérification manuelle sur une vraie partition : `CROP_PROBE_CHORAL=… CROP_PROBE_PART=P1
    /// CROP_PROBE_MEASURE=14 CROP_PROBE_OUT=crop.png` (aperçu rapide de l'éditeur de mesure).
    #[test]
    #[ignore]
    fn probe_quick_measure_crop() {
        use base64::Engine;
        let choral = std::path::PathBuf::from(std::env::var("CROP_PROBE_CHORAL").unwrap());
        let part = std::env::var("CROP_PROBE_PART").unwrap();
        let measure: usize = std::env::var("CROP_PROBE_MEASURE").unwrap().parse().unwrap();
        let data_dir = std::env::temp_dir();
        let opts = OmrReanalyzeOptions { skip_ai: true, ..Default::default() };
        let r = reanalyze_measure_in_project(&choral, &data_dir, &part, measure, &opts).unwrap();
        let url = r.crop_image_data_url.expect("aperçu");
        let b64 = url.split(',').nth(1).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        std::fs::write(std::env::var("CROP_PROBE_OUT").unwrap(), bytes).unwrap();
    }

    #[test]
    fn missed_staff_is_rebuilt_instead_of_taking_the_next_part() {
        // Page de 1000 px : sopranos (y 360) manqués par la détection, altos à 440 présents.
        let mut staves = vec![staff(70), staff(140), staff(440), staff(510)];
        let idx = staff_index_for_location(&mut staves, 1000, 1000, &loc(0.360, 0.400));
        assert_eq!(idx, 2);
        assert_eq!(staves.len(), 5);
        assert_eq!((staves[2].y_top, staves[2].y_bottom), (360, 400));
        assert_eq!(staves[3].y_top, 440, "les altos restent à leur place");

        // Portée bien détectée : retrouvée telle quelle, rien n'est ajouté.
        let mut staves = vec![staff(70), staff(362), staff(440)];
        assert_eq!(staff_index_for_location(&mut staves, 1000, 1000, &loc(0.360, 0.400)), 1);
        assert_eq!(staves.len(), 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_satb_pdf() -> Vec<u8> {
        let mut content = String::from("0 0 0 RG 0.8 w\n");
        for staff_idx in 0..4 {
            let base_y = 700.0 - (staff_idx as f32) * 100.0;
            for line in 0..5 {
                let y = base_y - (line as f32) * 6.0;
                content.push_str(&format!("60 {y:.1} m 535 {y:.1} l S\n"));
            }
        }

        let objects = [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R >>\nendobj\n"
                .to_string(),
            format!(
                "4 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
                content.len(),
                content
            ),
        ];

        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offsets = vec![0usize];
        for obj in &objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj.as_bytes());
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for &offset in &offsets[1..] {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn hayro_rasterizes_and_detects_four_satb_staves() {
        let pdf_bytes = build_synthetic_satb_pdf();
        let mut events = Vec::new();
        let pages = rasterize_and_analyze_pdf_bytes(&pdf_bytes, &mut |evt| events.push(evt))
            .expect("Rastérisation PDF hayro réussie");

        assert_eq!(pages.len(), 1);
        assert!(pages[0].width > 2000);
        assert!(pages[0].height > 3000);
        assert_eq!(pages[0].staves.len(), 4);
        assert_eq!(pages[0].systems_detected, 1);
        assert!(pages[0].staves[0].x_max > pages[0].staves[0].x_min + 1000);
        assert!(pages[0].preview_data_url.starts_with("data:image/png;base64,"));
        assert!(!events.is_empty());
    }

    #[test]
    fn inter_staff_seam_excludes_notes_hanging_from_upper_staff() {
        // Page blanche 400×400 avec deux portées espacées (y=60..100 et y=220..260).
        // Une note/parole pend sous la portée du dessus (y=115..145).
        let w = 400u32;
        let h = 400u32;
        let mut gray = vec![255u8; (w * h) as usize];
        for y in 115..=145 {
            for x in 80..320 {
                gray[(y * w + x) as usize] = 20;
            }
        }
        let staves = vec![
            DetectedStaff {
                x_min: 40,
                x_max: 360,
                y_top: 60,
                y_bottom: 100,
                line_ys: vec![60, 70, 80, 90, 100],
            },
            DetectedStaff {
                x_min: 40,
                x_max: 360,
                y_top: 220,
                y_bottom: 260,
                line_ys: vec![220, 230, 240, 250, 260],
            },
        ];

        let (_, lower_y_min, _, _) = compute_staff_crop_bounds(&gray, w, h, &staves, 1);
        assert!(
            lower_y_min > 145,
            "La découpe de la portée inférieure doit couper sous les éléments de la portée du dessus (lower_y_min={lower_y_min})"
        );
    }

    #[test]
    fn detect_five_line_staves_ignores_intervening_thick_beam() {
        // Simule une portée de 5 lignes (espacement 17 px) avec une ligature épaisse (28% d'encre)
        // entre la 2e et la 3e ligne, reproduisant le cas de la page 7 de September.
        let w = 1000usize;
        let h = 400usize;
        let mut gray = vec![255u8; w * h];
        let staff_ys = [100usize, 117, 134, 151, 168];
        for &ly in &staff_ys {
            for dy in 0..2 {
                for x in 80..920 {
                    gray[(ly + dy) * w + x] = 10;
                }
            }
        }
        // Ligature épaisse parasite entre la ligne 117 et la ligne 134 (28% de la largeur).
        for dy in 0..3 {
            for x in 200..480 {
                gray[(125 + dy) * w + x] = 10;
            }
        }

        let staves = detect_five_line_staves(&gray, w, h, 180);
        assert_eq!(staves.len(), 1, "La portée doit être détectée malgré la ligature parasite");
        assert_eq!(staves[0].line_ys.len(), 5);
        assert!((staves[0].y_top as i32 - 100).abs() <= 2);
        assert!((staves[0].y_bottom as i32 - 168).abs() <= 2);
    }

    #[test]
    fn pixel_grounder_corrects_bass_clef_drift_without_touching_valid_notes() {
        // Portée clef de Fa (lignes y = 100, 120, 140, 160, 180 -> unit = 20, 1 demi-interligne = 10 px).
        let w = 400u32;
        let h = 260u32;
        let mut gray = vec![255u8; (w * h) as usize];
        for ly in [100u32, 120, 140, 160, 180] {
            for x in 20..380 {
                gray[(ly * w + x) as usize] = 20;
            }
        }
        // Dessine 2 vraies têtes de notes pleines :
        // 1) D3 sur la ligne centrale (x=150, y=140, step=+4)
        // 2) F2 sous la ligne 1 (x=250, y=190, step=-1)
        for &(cx, cy) in &[(150i32, 140i32), (250i32, 190i32)] {
            for oy in -8i32..=8 {
                for ox in -10i32..=10 {
                    let nx = (ox as f32) / 9.5;
                    let ny = (oy as f32) / 7.5;
                    if nx * nx + ny * ny <= 1.0 {
                        gray[((cy + oy) as u32 * w + (cx + ox) as u32) as usize] = 10;
                    }
                }
            }
        }

        let staff = DetectedStaff {
            x_min: 20,
            x_max: 380,
            y_top: 100,
            y_bottom: 180,
            line_ys: vec![100, 120, 140, 160, 180],
        };
        let xform = StaffCanvasTransform {
            src_x0: 0,
            src_y0: 0,
            scale_x: 1.0,
            scale_y: 1.0,
            y_offset: 0.0,
        };

        let mut syms = vec![
            DecodedSymbol {
                rhythm: "clef_F4".to_string(),
                pitch: "_".to_string(),
                lift: "_".to_string(),
                position: "upper".to_string(),
                articulation: "_".to_string(),
                slur: "_".to_string(),
                attention: Some((30.0, 120.0)),
            },
            DecodedSymbol {
                rhythm: "keySignature_3".to_string(),
                pitch: ".".to_string(),
                lift: ".".to_string(),
                position: ".".to_string(),
                articulation: ".".to_string(),
                slur: ".".to_string(),
                attention: None,
            },
            // Note valide D3 (doit rester intacte)
            DecodedSymbol {
                rhythm: "note_8".to_string(),
                pitch: "D3".to_string(),
                lift: "_".to_string(),
                position: "upper".to_string(),
                articulation: "_".to_string(),
                slur: "_".to_string(),
                attention: Some((150.0, 142.0)),
            },
            // Dérive de clef Fa -> Sol : `D4#` prédit au-dessus de la portée alors que la tête est en `F2#`
            DecodedSymbol {
                rhythm: "note_8".to_string(),
                pitch: "D4".to_string(),
                lift: "#".to_string(),
                position: "upper".to_string(),
                articulation: "_".to_string(),
                slur: "_".to_string(),
                attention: Some((252.0, 184.0)),
            },
        ];

        verify_and_correct_note_pitches_from_pixels(&gray, w, h, &staff, &xform, &mut syms, 192, None);
        assert_eq!(syms[2].pitch, "D3");
        assert_eq!(syms[2].lift, "_");
        assert_eq!(syms[3].pitch, "F2");
        assert_eq!(syms[3].lift, "#");
    }

    #[test]
    fn measure_aligner_snaps_fine_pitch_errors_and_ignores_rests_and_flags() {
        // Portée clef de Sol (lignes y = 100, 120, 140, 160, 180 -> unit = 20, 1 demi-interligne = 10 px).
        // Mesure 1 (x=20..420) : 3 têtes noires F#4 (s=+1, y=170), A4 (s=+3, y=150), B4 (s=+4, y=140)
        // avec hampes, un faux drapeau au-dessus de la 3e note et une demi-pause (sans hampe).
        // Barre de mesure interne à x = 420.
        let w = 640u32;
        let h = 280u32;
        let mut gray = vec![255u8; (w * h) as usize];
        for ly in [100u32, 120, 140, 160, 180] {
            for dy in 0..2 {
                for x in 20..620 {
                    gray[((ly + dy) * w + x) as usize] = 20;
                }
            }
        }
        // Barre de mesure verticale interne à x = 420.
        for y in 100..=180 {
            gray[(y * w + 420) as usize] = 15;
            gray[(y * w + 421) as usize] = 15;
        }
        // Demi-pause (rectangle plat sans hampe à x=255..275, y=132..140) : doit être ignorée.
        for y in 132..=140 {
            for x in 255..=275 {
                gray[(y * w + x) as usize] = 15;
            }
        }
        // Dessine 3 têtes de notes pleines + hampes :
        // F#4 (x=295, y=170, hampe montante), A4 (x=340, y=150, hampe montante), B4 (x=385, y=140, hampe descendante).
        let draw_note = |buf: &mut [u8], cx: i32, cy: i32, stem_up: bool| {
            for oy in -9i32..=9 {
                for ox in -11i32..=11 {
                    let nx = (ox as f32) / 10.5;
                    let ny = (oy as f32) / 8.5;
                    if nx * nx + ny * ny <= 1.0 {
                        buf[((cy + oy) as u32 * w + (cx + ox) as u32) as usize] = 10;
                    }
                }
            }
            if stem_up {
                let sx = (cx + 10) as u32;
                for y in (cy - 55)..=(cy - 2) {
                    buf[(y as u32 * w + sx) as usize] = 10;
                    buf[(y as u32 * w + sx + 1) as usize] = 10;
                }
            } else {
                let sx = (cx - 10) as u32;
                for y in (cy + 2)..=(cy + 55) {
                    buf[(y as u32 * w + sx) as usize] = 10;
                    buf[(y as u32 * w + sx + 1) as usize] = 10;
                }
            }
        };
        draw_note(&mut gray, 295, 170, true);
        draw_note(&mut gray, 340, 150, true);
        draw_note(&mut gray, 385, 140, false);
        // Mesure 2 : 1 note C#5 (x=500, y=130, hampe descendante).
        draw_note(&mut gray, 500, 130, false);

        let staff = DetectedStaff {
            x_min: 20,
            x_max: 620,
            y_top: 100,
            y_bottom: 180,
            line_ys: vec![100, 120, 140, 160, 180],
        };
        let xform = StaffCanvasTransform {
            src_x0: 0,
            src_y0: 0,
            scale_x: 1.0,
            scale_y: 1.0,
            y_offset: 0.0,
        };

        let make_sym = |rhythm: &str, pitch: &str, lift: &str| DecodedSymbol {
            rhythm: rhythm.to_string(),
            pitch: pitch.to_string(),
            lift: lift.to_string(),
            position: "upper".to_string(),
            articulation: "_".to_string(),
            slur: "_".to_string(),
            attention: None,
        };

        let mut syms = vec![
            make_sym("clef_G2", "_", "_"),
            make_sym("keySignature_3", ".", "."),
            make_sym("timeSignature/4/4", ".", "."),
            make_sym("rest_2", ".", "."),
            make_sym("note_8", "F4", "#"),
            make_sym("note_8", "A4", "_"),
            // Erreur fine de 2 demi-interlignes (D5 au lieu de B4, comme la mesure 1 des Ténors sur September).
            make_sym("note_8", "D5", "_"),
            make_sym("barline", ".", "."),
            make_sym("note_4", "C5", "_"), // Altération à la clef oubliée (C5_ au lieu de C5#).
        ];

        verify_and_correct_note_pitches_from_pixels(&gray, w, h, &staff, &xform, &mut syms, 192, None);

        assert_eq!(syms[4].pitch, "F4");
        assert_eq!(syms[4].lift, "#");
        assert_eq!(syms[5].pitch, "A4");
        assert_eq!(syms[5].lift, "_");
        assert_eq!(syms[6].pitch, "B4");
        assert_eq!(syms[6].lift, "_");
        assert_eq!(syms[8].pitch, "C5");
        assert_eq!(syms[8].lift, "#");
    }

    #[test]
    fn measure_aligner_handles_hollow_half_note_and_filled_notes_together() {
        // Reproduit la mesure 9 des Ténors sur September (clef de Sol, 3 dièses) :
        // 1 blanche creuse sur la 3e ligne (B4, y=140, traversée par la ligne de portée + hampe descendante)
        // suivie de 4 croches pleines : B4 (y=140), C#5 (y=130), B4 (y=140), A4 (y=150).
        let w = 640u32;
        let h = 280u32;
        let mut gray = vec![255u8; (w * h) as usize];
        for ly in [100u32, 120, 140, 160, 180] {
            for dy in 0..2 {
                for x in 20..620 {
                    gray[((ly + dy) * w + x) as usize] = 20;
                }
            }
        }

        // Dessine la blanche creuse B4 à (x=250, y=140) avec contour ovale sombre, intérieur blanc et hampe descendante.
        let hcx = 250i32;
        let hcy = 140i32;
        for oy in -10i32..=10 {
            for ox in -12i32..=12 {
                let outer = ((ox as f32) / 11.5).powi(2) + ((oy as f32) / 9.0).powi(2);
                let inner = ((ox as f32) / 7.2).powi(2) + ((oy as f32) / 4.8).powi(2);
                if outer <= 1.0 && inner >= 1.0 {
                    gray[((hcy + oy) as u32 * w + (hcx + ox) as u32) as usize] = 10;
                }
            }
        }
        // Hampe descendante à gauche de la blanche.
        for y in (hcy + 2)..=(hcy + 55) {
            gray[(y as u32 * w + (hcx - 11) as u32) as usize] = 10;
            gray[(y as u32 * w + (hcx - 10) as u32) as usize] = 10;
        }

        // Dessine les 4 croches pleines : B4 (380,140), C#5 (430,130), B4 (480,140), A4 (530,150).
        let draw_filled = |buf: &mut [u8], cx: i32, cy: i32| {
            for oy in -9i32..=9 {
                for ox in -11i32..=11 {
                    let nx = (ox as f32) / 10.5;
                    let ny = (oy as f32) / 8.5;
                    if nx * nx + ny * ny <= 1.0 {
                        buf[((cy + oy) as u32 * w + (cx + ox) as u32) as usize] = 10;
                    }
                }
            }
            for y in (cy + 2)..=(cy + 55) {
                buf[(y as u32 * w + (cx - 10) as u32) as usize] = 10;
                buf[(y as u32 * w + (cx - 9) as u32) as usize] = 10;
            }
        };
        draw_filled(&mut gray, 380, 140);
        draw_filled(&mut gray, 430, 130);
        draw_filled(&mut gray, 480, 140);
        draw_filled(&mut gray, 530, 150);

        let staff = DetectedStaff {
            x_min: 20,
            x_max: 620,
            y_top: 100,
            y_bottom: 180,
            line_ys: vec![100, 120, 140, 160, 180],
        };
        let xform = StaffCanvasTransform {
            src_x0: 0,
            src_y0: 0,
            scale_x: 1.0,
            scale_y: 1.0,
            y_offset: 0.0,
        };
        let make_sym = |rhythm: &str, pitch: &str, lift: &str| DecodedSymbol {
            rhythm: rhythm.to_string(),
            pitch: pitch.to_string(),
            lift: lift.to_string(),
            position: "lower".to_string(),
            articulation: "_".to_string(),
            slur: "_".to_string(),
            attention: None,
        };

        let mut syms = vec![
            make_sym("clef_G2", "_", "_"),
            make_sym("keySignature_3", ".", "."),
            make_sym("note_2", "D3", "_"),  // dérive de clef Fa -> Sol sur la blanche
            make_sym("note_8", "D3", "_"),  // dérive sur la 1re croche
            make_sym("note_8", "C5", "#"),
            make_sym("note_8", "D3", "_"),  // dérive sur la 3e croche
            make_sym("note_8", "A4", "#"),  // altération fantôme hors armure
        ];

        verify_and_correct_note_pitches_from_pixels(&gray, w, h, &staff, &xform, &mut syms, 192, None);

        assert_eq!((syms[2].pitch.as_str(), syms[2].lift.as_str()), ("B4", "_"));
        assert_eq!((syms[3].pitch.as_str(), syms[3].lift.as_str()), ("B4", "_"));
        assert_eq!((syms[4].pitch.as_str(), syms[4].lift.as_str()), ("C5", "#"));
        assert_eq!((syms[5].pitch.as_str(), syms[5].lift.as_str()), ("B4", "_"));
        assert_eq!((syms[6].pitch.as_str(), syms[6].lift.as_str()), ("A4", "_"));
    }

    #[test]
    fn measure_aligner_drops_hallucinated_extra_note_matching_pixel_count() {
        // Reproduit la mesure 18 des Basses (clef de Fa, 3 dièses, 4/4 = 192 ticks) :
        // 7 têtes réelles sur le raster (B2 noire, F#3, E3~E3, E3, D3, C#3 croches),
        // mais `homr` a halluciné 1 croche E3 en trop (8 notes = 216 ticks).
        let w = 640u32;
        let h = 280u32;
        let mut gray = vec![255u8; (w * h) as usize];
        for ly in [100u32, 120, 140, 160, 180] {
            for dy in 0..2 {
                for x in 20..620 {
                    gray[((ly + dy) * w + x) as usize] = 20;
                }
            }
        }
        let draw_note = |buf: &mut [u8], cx: i32, cy: i32, stem_up: bool| {
            for oy in -9i32..=9 {
                for ox in -11i32..=11 {
                    let nx = (ox as f32) / 10.5;
                    let ny = (oy as f32) / 8.5;
                    if nx * nx + ny * ny <= 1.0 {
                        buf[((cy + oy) as u32 * w + (cx + ox) as u32) as usize] = 10;
                    }
                }
            }
            if stem_up {
                let sx = (cx + 10) as u32;
                for y in (cy - 55)..=(cy - 2) {
                    buf[(y as u32 * w + sx) as usize] = 10;
                    buf[(y as u32 * w + sx + 1) as usize] = 10;
                }
            } else {
                let sx = (cx - 10) as u32;
                for y in (cy + 2)..=(cy + 55) {
                    buf[(y as u32 * w + sx) as usize] = 10;
                    buf[(y as u32 * w + sx + 1) as usize] = 10;
                }
            }
        };
        // Clef de Fa : y_bottom = 180 = G2 (s=0), B2 (s=+2, y=160), C#3 (s=+3, y=150), D3 (s=+4, y=140),
        // E3 (s=+5, y=130), F#3 (s=+6, y=120).
        draw_note(&mut gray, 210, 160, true);  // B2
        draw_note(&mut gray, 270, 120, false); // F#3
        draw_note(&mut gray, 320, 130, false); // E3
        draw_note(&mut gray, 370, 130, false); // E3
        draw_note(&mut gray, 420, 130, false); // E3
        draw_note(&mut gray, 470, 140, false); // D3
        draw_note(&mut gray, 530, 150, true);  // C#3

        let staff = DetectedStaff {
            x_min: 20,
            x_max: 620,
            y_top: 100,
            y_bottom: 180,
            line_ys: vec![100, 120, 140, 160, 180],
        };
        let xform = StaffCanvasTransform {
            src_x0: 0,
            src_y0: 0,
            scale_x: 1.0,
            scale_y: 1.0,
            y_offset: 0.0,
        };
        let make_sym = |rhythm: &str, pitch: &str, lift: &str, slur: &str| DecodedSymbol {
            rhythm: rhythm.to_string(),
            pitch: pitch.to_string(),
            lift: lift.to_string(),
            position: "lower".to_string(),
            articulation: "_".to_string(),
            slur: slur.to_string(),
            attention: None,
        };

        let mut syms = vec![
            make_sym("clef_F4", "_", "_", "_"),
            make_sym("keySignature_3", ".", ".", "_"),
            make_sym("note_4", "A2", "_", "_"),          // erreur fine A2 -> B2
            make_sym("note_8", "F3", "#", "_"),
            make_sym("note_8", "E3", "_", "slurStart"),
            make_sym("note_8", "E3", "_", "slurStop"),
            make_sym("note_8", "E3", "_", "beamStart"),
            make_sym("note_8", "E3", "_", "beamContinue"), // note hallucinée en trop !
            make_sym("note_8", "D3", "_", "beamStop"),
            make_sym("note_8", "B2", "_", "slurStart"),  // erreur fine B2 -> C#3
        ];

        verify_and_correct_note_pitches_from_pixels(&gray, w, h, &staff, &xform, &mut syms, 192, None);

        let active_notes: Vec<(&str, &str, &str)> = syms
            .iter()
            .filter(|s| s.rhythm.starts_with("note_"))
            .map(|s| (s.rhythm.as_str(), s.pitch.as_str(), s.lift.as_str()))
            .collect();
        assert_eq!(
            active_notes,
            vec![
                ("note_4", "B2", "_"),
                ("note_8", "F3", "#"),
                ("note_8", "E3", "_"),
                ("note_8", "E3", "_"),
                ("note_8", "E3", "_"),
                ("note_8", "D3", "_"),
                ("note_8", "C3", "#"),
            ]
        );
    }

    #[test]
    fn reconcile_staff_measure_count_splits_missed_barline_at_consensus_x() {
        let staff = DetectedStaff {
            x_min: 50,
            x_max: 850,
            y_top: 100,
            y_bottom: 180,
            line_ys: vec![100, 120, 140, 160, 180],
        };
        let xform = StaffCanvasTransform {
            src_x0: 0,
            src_y0: 0,
            scale_x: 1.0,
            scale_y: 1.0,
            y_offset: 0.0,
        };
        let make_n = |r: &str, p: &str, x: f32| DecodedSymbol {
            rhythm: r.to_string(),
            pitch: p.to_string(),
            lift: "_".to_string(),
            position: "upper".to_string(),
            articulation: "_".to_string(),
            slur: "_".to_string(),
            attention: Some((x, 140.0)),
        };

        // `homr` a oublié la barre de mesure à x = 450 (fusionnant 2 mesures en 1).
        let mut syms = vec![
            make_n("clef_F4", ".", 60.0),
            make_n("note_2", "C3", 180.0),
            make_n("note_2", "F2", 330.0),
            make_n("note_2", "E3", 520.0),
            make_n("note_2", "D3", 680.0),
            make_barline_symbol(),
        ];
        assert_eq!(count_decoded_measures(&syms), 1);

        reconcile_staff_measure_count(&mut syms, &xform, &staff, &[450], 2, 192);
        assert_eq!(count_decoded_measures(&syms), 2);
        assert_eq!(syms[3].rhythm, "barline");
    }

    #[test]
    fn whole_note_detector_snaps_m24_whole_note_pitch_and_removes_spurious_natural() {
        // Reproduit la ronde A4 en mesure 24 Soprano (clef de Sol, 3 dièses) lue par erreur `G4_` (G bécarre).
        let w = 420u32;
        let h = 260u32;
        let mut gray = vec![255u8; (w * h) as usize];
        for ly in [100u32, 120, 140, 160, 180] {
            for dy in 0..2 {
                for x in 20..400 {
                    gray[((ly + dy) * w + x) as usize] = 20;
                }
            }
        }
        // Dessine une ronde creuse (sans hampe) en espace 2 = A4 (y = 150, s = +3).
        let cx = 200i32;
        let cy = 150i32;
        for oy in -10i32..=10 {
            for ox in -15i32..=15 {
                let outer = ((ox as f32) / 14.5).powi(2) + ((oy as f32) / 9.2).powi(2);
                let inner = ((ox as f32) / 8.0).powi(2) + ((oy as f32) / 4.8).powi(2);
                if outer <= 1.0 && inner >= 1.0 {
                    gray[((cy + oy) as u32 * w + (cx + ox) as u32) as usize] = 10;
                }
            }
        }

        let staff = DetectedStaff {
            x_min: 20,
            x_max: 400,
            y_top: 100,
            y_bottom: 180,
            line_ys: vec![100, 120, 140, 160, 180],
        };
        let xform = StaffCanvasTransform {
            src_x0: 0,
            src_y0: 0,
            scale_x: 1.0,
            scale_y: 1.0,
            y_offset: 0.0,
        };
        let mut syms = vec![
            DecodedSymbol {
                rhythm: "clef_G2".to_string(),
                pitch: "_".to_string(),
                lift: "_".to_string(),
                position: "upper".to_string(),
                articulation: "_".to_string(),
                slur: "_".to_string(),
                attention: None,
            },
            DecodedSymbol {
                rhythm: "keySignature_3".to_string(),
                pitch: ".".to_string(),
                lift: ".".to_string(),
                position: ".".to_string(),
                articulation: ".".to_string(),
                slur: ".".to_string(),
                attention: None,
            },
            DecodedSymbol {
                rhythm: "note_1".to_string(),
                pitch: "G4".to_string(), // erreur de 1 demi-interligne (G♮4 au lieu de A4)
                lift: "_".to_string(),
                position: "upper".to_string(),
                articulation: "_".to_string(),
                slur: "_".to_string(),
                attention: Some((200.0, 150.0)),
            },
        ];

        verify_and_correct_note_pitches_from_pixels(&gray, w, h, &staff, &xform, &mut syms, 192, None);
        assert_eq!(syms[2].pitch, "A4");
        assert_eq!(syms[2].lift, "_");
    }

    #[test]
    fn hardware_profile_adapts_workers_to_mode_and_settings_persist() {
        for (cores, ram) in [(2usize, 4u32), (8, 8), (10, 16), (16, 32)] {
            for profile in [
                OmrModelProfile::Compact,
                OmrModelProfile::Balanced,
                OmrModelProfile::HighPrecision,
            ] {
                let (w_eco, t_eco) =
                    plan_omr_threading(cores, ram, profile, OmrHardwareMode::Eco);
                let (w_auto, t_auto) =
                    plan_omr_threading(cores, ram, profile, OmrHardwareMode::Auto);
                let (w_perf, t_perf) =
                    plan_omr_threading(cores, ram, profile, OmrHardwareMode::Performance);

                assert!(w_eco >= 1 && t_eco >= 1);
                assert!(w_auto >= w_eco && t_auto >= 1);
                assert!(w_perf >= w_auto && t_perf >= 1);
            }
        }

        assert_eq!(recommended_profile_for_hardware(2, 4), OmrModelProfile::Compact);
        assert_eq!(recommended_profile_for_hardware(6, 8), OmrModelProfile::Balanced);
        assert_eq!(
            recommended_profile_for_hardware(10, 16),
            OmrModelProfile::HighPrecision
        );

        let tmp = std::env::temp_dir().join(format!(
            "choralreader_omr_settings_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let chosen = OmrSettings {
            model_profile: OmrModelProfile::HighPrecision,
            hardware_mode: OmrHardwareMode::Performance,
            curved_scan_mode: true,
        };
        save_omr_settings(&tmp, &chosen).expect("save settings");
        let loaded = load_omr_settings(&tmp);
        assert_eq!(loaded.model_profile, OmrModelProfile::HighPrecision);
        assert_eq!(loaded.hardware_mode, OmrHardwareMode::Performance);
        assert!(loaded.curved_scan_mode);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn whole_note_detector_ignores_off_staff_dynamic_pp_and_keeps_ledger_line_c4() {
        // Reproduit la mesure 67 Soprano de *Somewhere Only We Know* (clef de Sol, 3 dièses) :
        // - nuance `pp` flottant au-dessus de la portée à la hauteur de B5 (sans ligne supplémentaire),
        // - vraie ronde `C#4` posée sur la 1re ligne supplémentaire sous la portée + liaison dessous.
        let w = 420u32;
        let h = 300u32;
        let mut gray = vec![255u8; (w * h) as usize];
        // Portée 5 lignes (unit = 20 px, y_top = 120, y_bottom = 200)
        for ly in [120u32, 140, 160, 180, 200] {
            for dy in 0..2 {
                for x in 20..400 {
                    gray[((ly + dy) * w + x) as usize] = 20;
                }
            }
        }
        // Dessine une fausse nuance `pp` (deux boucles creuses sans ligne supplémentaire) à y = 90 (B5).
        for cx in [165i32, 195] {
            let cy = 90i32;
            for oy in -9i32..=9 {
                for ox in -10i32..=10 {
                    let outer = ((ox as f32) / 9.5).powi(2) + ((oy as f32) / 8.0).powi(2);
                    let inner = ((ox as f32) / 5.5).powi(2) + ((oy as f32) / 4.5).powi(2);
                    if outer <= 1.0 && inner >= 1.0 {
                        gray[((cy + oy) as u32 * w + (cx + ox) as u32) as usize] = 15;
                    }
                }
            }
        }
        // Dessine la 1re ligne supplémentaire sous la portée à y = 220 (C4, half_step = -2).
        for dy in 0..2 {
            for x in 172..228 {
                gray[((220 + dy) * w + x) as usize] = 20;
            }
        }
        // Dessine la ronde C4 centrée en (200, 220) + un arc de liaison juste en dessous.
        let cx = 200i32;
        let cy = 220i32;
        for oy in -10i32..=10 {
            for ox in -15i32..=15 {
                let outer = ((ox as f32) / 14.5).powi(2) + ((oy as f32) / 9.0).powi(2);
                let inner = ((ox as f32) / 7.5).powi(2) + ((oy as f32) / 4.8).powi(2);
                if outer <= 1.0 && inner >= 1.0 {
                    gray[((cy + oy) as u32 * w + (cx + ox) as u32) as usize] = 10;
                }
            }
        }
        // Arc de liaison sous la ronde (y = 230..233)
        for ox in -18i32..=4 {
            let y = 231 + ((ox + 7).abs() / 6);
            for dy in 0..2 {
                gray[((y + dy) as u32 * w + (cx + ox) as u32) as usize] = 20;
            }
        }

        let staff = DetectedStaff {
            x_min: 20,
            x_max: 400,
            y_top: 120,
            y_bottom: 200,
            line_ys: vec![120, 140, 160, 180, 200],
        };
        let xform = StaffCanvasTransform {
            src_x0: 0,
            src_y0: 0,
            scale_x: 1.0,
            scale_y: 1.0,
            y_offset: 0.0,
        };
        let mut syms = vec![
            DecodedSymbol {
                rhythm: "clef_G2".to_string(),
                pitch: "_".to_string(),
                lift: "_".to_string(),
                position: "upper".to_string(),
                articulation: "_".to_string(),
                slur: "_".to_string(),
                attention: None,
            },
            DecodedSymbol {
                rhythm: "keySignature_3".to_string(),
                pitch: ".".to_string(),
                lift: ".".to_string(),
                position: ".".to_string(),
                articulation: ".".to_string(),
                slur: ".".to_string(),
                attention: None,
            },
            DecodedSymbol {
                rhythm: "note_1".to_string(),
                pitch: "C4".to_string(),
                lift: "#".to_string(),
                position: "upper".to_string(),
                articulation: "_".to_string(),
                slur: "slurStop".to_string(),
                attention: Some((200.0, 220.0)),
            },
        ];

        verify_and_correct_note_pitches_from_pixels(
            &gray, w, h, &staff, &xform, &mut syms, 192, None,
        );
        assert_eq!(syms[2].pitch, "C4");
        assert_eq!(syms[2].lift, "#");
    }

    #[test]
    fn deskew_straightens_tilted_five_line_staff_for_detection() {
        // Génère une page synthétique inclinée de +1.4° (comme une page paire scannée de *Human*)
        // où la projection horizontale brute échoue, puis vérifie que `deskew_gray_page_if_needed`
        // redresse parfaitement les 5 lignes et permet leur détection.
        let w = 1200usize;
        let h = 600usize;
        let mut gray = vec![255u8; w * h];
        let slope = 1.4_f32.to_radians().tan();
        let cx = (w as f32) * 0.5;
        let base_ys = [240.0_f32, 256.0, 272.0, 288.0, 304.0];

        for x in 100..(w - 100) {
            let dx = x as f32 - cx;
            for &by in &base_ys {
                let yf = by + dx * slope;
                let yi = yf.round() as isize;
                for dy in -1isize..=1 {
                    let yy = yi + dy;
                    if yy >= 0 && (yy as usize) < h {
                        gray[(yy as usize) * w + x] = 20;
                    }
                }
            }
        }

        let thr = compute_otsu_threshold(&gray);
        let raw_staves = detect_five_line_staves(&gray, w, h, thr);
        assert!(
            raw_staves.is_empty(),
            "Tilted staff should fail raw horizontal projection before deskew"
        );

        let deskewed = deskew_gray_page_if_needed(&mut gray, w, h, thr);
        assert!(deskewed, "Expected deskew to detect and correct 1.4° tilt");

        let fixed_thr = compute_otsu_threshold(&gray);
        let fixed_staves = detect_five_line_staves(&gray, w, h, fixed_thr);
        assert_eq!(fixed_staves.len(), 1);
        assert_eq!(fixed_staves[0].line_ys.len(), 5);
        assert!(fixed_staves[0].x_min <= 130);
        assert!(fixed_staves[0].x_max >= w as u32 - 130);
    }

    #[test]
    fn reconcile_score_clefs_and_keys_fixes_outliers_and_preserves_modulations() {
        let mk_staff = |clef: &str, key: Option<i8>, pitch: &str, lift: &str| -> Vec<DecodedSymbol> {
            let mut v = vec![make_header_symbol(clef.to_string())];
            if let Some(k) = key {
                v.push(make_header_symbol(format!("keySignature_{k}")));
            }
            v.push(DecodedSymbol {
                rhythm: "note_4".to_string(),
                pitch: pitch.to_string(),
                lift: lift.to_string(),
                position: "upper".to_string(),
                articulation: "_".to_string(),
                slur: "_".to_string(),
                attention: None,
            });
            v
        };

        // 4 systèmes en 4 voix (S, A, T, B) :
        // - Systèmes 0 & 1 : 4 dièses (Mi majeur / Do# mineur), mais Soprano syst. 0 a été lu par erreur
        //   en `clef_F4` + `0` dièse et Ténor syst. 1 en `clef_C3` + `0` dièse.
        // - Systèmes 2 & 3 : vraie modulation persistante vers 2 bémols (-2) sur toutes les voix.
        let mut sys0 = vec![
            mk_staff("clef_F4", Some(0), "E3", "_"),    // S corrompue -> doit devenir clef_G2, key 4, pitch C5#
            mk_staff("clef_G2", Some(4), "G4", "#"),    // A ok
            mk_staff("clef_G2_8vb", Some(4), "E4", "_"),// T ok
            mk_staff("clef_F4", Some(4), "C3", "#"),    // B ok
        ];
        let mut sys1 = vec![
            mk_staff("clef_G2", Some(4), "C5", "#"),    // S ok
            mk_staff("clef_G2", Some(4), "G4", "#"),    // A ok
            mk_staff("clef_C3", Some(0), "C4", "_"),    // T corrompue -> doit devenir clef_G2_8vb, key 4
            mk_staff("clef_F4", Some(4), "C3", "#"),    // B ok
        ];
        let mut sys2 = vec![
            mk_staff("clef_G2", Some(-2), "B4", "b"),   // modulation -2
            mk_staff("clef_G2", Some(-2), "F4", "_"),
            mk_staff("clef_G2_8vb", Some(-2), "D4", "_"),
            mk_staff("clef_F4", Some(-2), "B2", "b"),
        ];
        let mut sys3 = vec![
            mk_staff("clef_G2", Some(-2), "E5", "b"),
            mk_staff("clef_G2", Some(-2), "G4", "_"),
            mk_staff("clef_G2_8vb", Some(-2), "E4", "b"),
            mk_staff("clef_F4", Some(-2), "E3", "b"),
        ];

        let mut refs: Vec<&mut Vec<Vec<DecodedSymbol>>> =
            vec![&mut sys0, &mut sys1, &mut sys2, &mut sys3];
        reconcile_score_clefs_and_keys(&mut refs, 4);

        // Système 0 Soprano : corrigé en clef_G2, keySignature_4, et E3 (F4) -> C5# (G2)
        assert_eq!(sys0[0][0].rhythm, "clef_G2");
        assert_eq!(sys0[0][1].rhythm, "keySignature_4");
        assert_eq!(sys0[0][2].pitch, "C5");
        assert_eq!(sys0[0][2].lift, "#");

        // Système 1 Ténor : corrigé en clef_G2_8vb + keySignature_4
        assert_eq!(sys1[2][0].rhythm, "clef_G2_8vb");
        assert_eq!(sys1[2][1].rhythm, "keySignature_4");

        // Systèmes 2 & 3 : la vraie modulation à -2 bémols est intégralement préservée
        assert_eq!(sys2[0][1].rhythm, "keySignature_-2");
        assert_eq!(sys3[3][1].rhythm, "keySignature_-2");
    }

    #[test]
    fn per_system_straightening_flattens_warped_curved_multi_voice_scan() {
        // Génère un système choral 2 voix subissant une courbure parabolique de reliure de 8 px
        // (les bords gauche et droit plongent vers le bas par rapport au centre) et vérifie que
        // `straighten_systems_in_page` remet toutes les lignes rigoureusement à l'horizontale (< 1.5 px).
        let w = 1200usize;
        let h = 500usize;
        let mut gray = vec![255u8; w * h];
        let cx = (w as f32) * 0.5;
        let half_w = 500.0_f32;
        let staff1_ys = [120u32, 136, 152, 168, 184];
        let staff2_ys = [280u32, 296, 312, 328, 344];

        let warp_dy = |x: usize| -> f32 {
            let t = ((x as f32) - cx) / half_w; // -1..+1
            8.0 * t * t - 2.5
        };

        for x in 100..(w - 100) {
            let off = warp_dy(x);
            for &by in staff1_ys.iter().chain(staff2_ys.iter()) {
                let yf = (by as f32) + off;
                let yi = yf.round() as isize;
                for dy in -1isize..=1 {
                    let yy = yi + dy;
                    if yy >= 0 && (yy as usize) < h {
                        gray[(yy as usize) * w + x] = 15;
                    }
                }
            }
        }

        let mut staves = vec![
            DetectedStaff {
                x_min: 100,
                x_max: (w - 100) as u32,
                y_top: staff1_ys[0],
                y_bottom: staff1_ys[4],
                line_ys: staff1_ys.to_vec(),
            },
            DetectedStaff {
                x_min: 100,
                x_max: (w - 100) as u32,
                y_top: staff2_ys[0],
                y_bottom: staff2_ys[4],
                line_ys: staff2_ys.to_vec(),
            },
        ];
        let systems = vec![vec![0, 1]];
        let thr = compute_otsu_threshold(&gray);

        let changed =
            straighten_systems_in_page(&mut gray, w, h, &mut staves, &systems, thr, false);
        assert!(changed, "Expected per-system dewarping to flatten curved scan");

        // Vérifie que la ligne 0 de la portée 1 est maintenant à la même ordonnée à gauche, au centre et à droite.
        let measure_line_y = |x_start: usize, x_end: usize, ref_y: u32| -> f32 {
            let mut sum_y = 0.0_f32;
            let mut cnt = 0.0_f32;
            let y_lo = (ref_y as usize).saturating_sub(8);
            let y_hi = ((ref_y as usize) + 8).min(h - 1);
            for y in y_lo..=y_hi {
                for x in x_start..x_end {
                    if gray[y * w + x] < thr {
                        sum_y += y as f32;
                        cnt += 1.0;
                    }
                }
            }
            assert!(cnt > 0.0, "Line ink missing after dewarping");
            sum_y / cnt
        };

        let y_left = measure_line_y(130, 210, staves[0].line_ys[0]);
        let y_mid = measure_line_y(560, 640, staves[0].line_ys[0]);
        let y_right = measure_line_y(990, 1070, staves[0].line_ys[0]);
        assert!(
            (y_left - y_mid).abs() <= 1.5 && (y_right - y_mid).abs() <= 1.5,
            "Expected flat dewarped staff line, got left={y_left:.2}, mid={y_mid:.2}, right={y_right:.2}"
        );
    }

    #[test]
    fn estimate_staff_bounds_and_internal_barlines_ignore_copyright_and_end_doublebarline() {
        // Reproduit la page 2 de *Human* (350 DPI) :
        // - portée de x = 100 à x = 800 avec 1 barre interne à x = 450 et une double-barre finale à x = 790..800,
        // - texte de copyright vertical dense dans la marge droite à x = 880..930.
        let w = 960usize;
        let h = 240usize;
        let mut gray = vec![255u8; w * h];
        let line_ys = [80u32, 98, 116, 134, 152]; // unit = 18 px

        for &ly in &line_ys {
            for dy in 0..2 {
                for x in 100..=800 {
                    gray[(ly as usize + dy) * w + x] = 20;
                }
            }
        }
        // Barre interne à x = 450
        for y in 80..=153 {
            for dx in 0..2 {
                gray[y * w + 450 + dx] = 15;
            }
        }
        // Double-barre finale à x = 788 et x = 798
        for y in 80..=153 {
            for bx in [788usize, 798] {
                for dx in 0..3 {
                    gray[y * w + bx + dx] = 15;
                }
            }
        }
        // Texte de copyright vertical dans la marge droite (x = 880..920)
        for y in 40..200 {
            for x in 880..920 {
                if (x + y) % 2 == 0 {
                    gray[y * w + x] = 25;
                }
            }
        }

        let thr = compute_otsu_threshold(&gray);
        let (x_min, x_max) = estimate_staff_horizontal_bounds(&gray, w, h, &line_ys, thr);
        assert!(x_min <= 105 && x_min >= 95, "x_min={x_min}");
        assert!(x_max <= 810, "x_max={x_max} should not bleed into right-margin copyright");

        // Même si x_max débordait artificiellement à 930, `detect_internal_barlines_on_staff`
        // ne doit détecter que la vraie barre interne (450) et jamais la double-barre finale (788/798).
        let staff = DetectedStaff {
            x_min,
            x_max: 930,
            y_top: line_ys[0],
            y_bottom: line_ys[4],
            line_ys: line_ys.to_vec(),
        };
        let bars = detect_internal_barlines_on_staff(&gray, w as u32, h as u32, &staff);
        assert_eq!(bars.len(), 1, "Expected only 1 internal barline, got {bars:?}");
        assert!((bars[0] as i32 - 450).abs() <= 2);
    }

    #[test]
    fn group_staves_into_systems_merges_two_plus_three_split_on_broken_scan_barline() {
        // Reproduit la page 3 / page 11 de *Human* : 10 portées (2 systèmes de 5 voix),
        // avec une barre gauche continue partout SAUF une coupure de scan entre portée 1 et portée 2.
        let w = 600usize;
        let h = 1200usize;
        let mut gray = vec![255u8; w * h];

        let staff_tops: [u32; 10] = [50, 140, 230, 320, 410, 650, 740, 830, 920, 1010];
        let mut staves = Vec::new();
        for &yt in &staff_tops {
            let line_ys = vec![yt, yt + 10, yt + 20, yt + 30, yt + 40];
            for &ly in &line_ys {
                for x in 50..550 {
                    gray[(ly as usize) * w + x] = 20;
                }
            }
            staves.push(DetectedStaff {
                x_min: 50,
                x_max: 550,
                y_top: yt,
                y_bottom: yt + 40,
                line_ys,
            });
        }

        // Barre verticale gauche reliant (0-1), (2-3-4) et (5-6-7-8-9), mais coupée entre 1 et 2.
        for &(y0, y1) in &[(50usize, 180usize), (230, 450), (650, 1050)] {
            for y in y0..=y1 {
                gray[y * w + 50] = 15;
                gray[y * w + 51] = 15;
            }
        }

        let systems = group_staves_into_systems(&gray, w, h, &staves, 160);
        assert_eq!(systems, vec![vec![0, 1, 2, 3, 4], vec![5, 6, 7, 8, 9]]);
    }

    #[test]
    fn slice_nth_measure_symbols_preserves_accidentals_and_ties() {
        let mk = |r: &str, p: &str, lift: &str, slur: &str| DecodedSymbol {
            rhythm: r.to_string(),
            pitch: p.to_string(),
            lift: lift.to_string(),
            position: "<none>".to_string(),
            articulation: "<none>".to_string(),
            slur: slur.to_string(),
            attention: None,
        };
        let syms = vec![
            mk("clef_G2", "<none>", "<none>", "<none>"),
            mk("keySignature_2", "<none>", "<none>", "<none>"),
            mk("timeSignature_4/4", "<none>", "<none>", "<none>"),
            mk("note_whole", "C4", "<none>", "<none>"),
            mk("barline", "<none>", "<none>", "<none>"),
            mk("accidental_sharp", "<none>", "<none>", "<none>"),
            mk("note_half", "G4", "sharp", "tie_start"),
            mk("note_half", "G4", "<none>", "tie_stop"),
            mk("barline", "<none>", "<none>", "<none>"),
        ];

        let m1 = slice_nth_measure_symbols(&syms, 1);
        let tokens: Vec<&str> = m1.iter().map(|s| s.rhythm.as_str()).collect();
        assert_eq!(tokens, vec!["accidental_sharp", "note_half", "note_half"]);
        assert_eq!(m1[1].lift, "sharp");
        assert_eq!(m1[1].slur, "tie_start");
    }

    #[test]
    fn reconcile_score_clefs_and_keys_preserves_one_system_modulation_like_dreams() {
        let mk_staff = |clef: &str, k_lead: i8, k_mid: Option<i8>| {
            let mut v = vec![
                make_header_symbol(clef.to_string()),
                make_header_symbol(format!("keySignature_{k_lead}")),
                DecodedSymbol {
                    rhythm: "note_1".to_string(),
                    pitch: "E4".to_string(),
                    lift: "_".to_string(),
                    position: "upper".to_string(),
                    articulation: ".".to_string(),
                    slur: ".".to_string(),
                    attention: None,
                },
                make_header_symbol("barline".to_string()),
            ];
            if let Some(km) = k_mid {
                v.push(make_header_symbol(format!("keySignature_{km}")));
                v.push(DecodedSymbol {
                    rhythm: "note_1".to_string(),
                    pitch: "G4".to_string(),
                    lift: "_".to_string(),
                    position: "upper".to_string(),
                    articulation: ".".to_string(),
                    slur: ".".to_string(),
                    attention: None,
                });
                v.push(make_header_symbol("barline".to_string()));
            }
            v
        };

        // Reproduit *Dreams* p. 3 :
        // sys0 : 4# -> module en milieu de système vers 1#
        // sys1 : 1# (sur les 4 voix) -> module en fin de système vers 4#
        // sys2 : 4#
        let mut sys0 = vec![
            mk_staff("clef_G2", 4, Some(1)),
            mk_staff("clef_G2", 4, Some(1)),
            mk_staff("clef_G2_8vb", 4, Some(1)),
            mk_staff("clef_F4", 4, Some(1)),
        ];
        let mut sys1 = vec![
            mk_staff("clef_G2", 1, Some(4)),
            mk_staff("clef_G2", 1, Some(4)),
            mk_staff("clef_G2_8vb", 1, Some(4)),
            mk_staff("clef_F4", 1, Some(4)),
        ];
        let mut sys2 = vec![
            mk_staff("clef_G2", 4, None),
            mk_staff("clef_G2", 4, None),
            mk_staff("clef_G2_8vb", 4, None),
            mk_staff("clef_F4", 4, None),
        ];

        let mut all = vec![&mut sys0, &mut sys1, &mut sys2];
        reconcile_score_clefs_and_keys(&mut all, 4);

        // Le système 1 doit impérativement conserver son armure de départ 1♯ (pas écrasée par 4♯ !).
        for slot in 0..4 {
            assert_eq!(
                extract_leading_header(&sys1[slot]).key_fifths,
                Some(1),
                "voix {slot} doit garder 1#"
            );
        }
        assert_eq!(extract_leading_header(&sys2[0]).key_fifths, Some(4));
    }

    #[test]
    fn detect_internal_barlines_ignores_four_four_time_signature_and_keeps_real_barlines() {
        let w = 900usize;
        let h = 140usize;
        let mut gray = vec![255u8; w * h];
        let line_ys = vec![30u32, 46, 62, 78, 94]; // unit = 16 px
        for &ly in &line_ys {
            for x in 40..860 {
                gray[(ly as usize) * w + x] = 20;
            }
        }
        let staff = DetectedStaff {
            x_min: 40,
            x_max: 860,
            y_top: 30,
            y_bottom: 94,
            line_ys: line_ys.clone(),
        };

        // Simule un chiffrage `4/4` à x = 180 (tige verticale continue de y=30..94 + barres
        // obliques/horizontales épaisses à gauche et à droite dans les interlignes supérieurs et inférieurs).
        for y in 30..=94 {
            gray[y * w + 180] = 15;
            gray[y * w + 181] = 15;
        }
        for &(yy0, yy1) in &[(34usize, 58usize), (66, 90)] {
            for y in yy0..=yy1 {
                for x in 172..180 {
                    gray[y * w + x] = 15;
                }
            }
            for y in (yy1 - 5)..=yy1 {
                for x in 182..187 {
                    gray[y * w + x] = 15;
                }
            }
        }

        // Deux vraies barres de mesure propres à x = 420 et x = 660.
        for &bx in &[420usize, 660usize] {
            for y in 30..=94 {
                gray[y * w + bx] = 15;
                gray[y * w + bx + 1] = 15;
            }
        }

        let bars = detect_internal_barlines_on_staff(&gray, w as u32, h as u32, &staff);
        assert_eq!(bars.len(), 2, "4/4 ne doit pas être détecté comme barre interne: {bars:?}");
        assert!((bars[0] as i32 - 420).abs() <= 2);
        assert!((bars[1] as i32 - 660).abs() <= 2);
    }

    #[test]
    fn parses_tempo_from_pdf_lines_and_handles_beat_units_and_ranges() {
        // Cas September (`q = 122`) avec copyright ignoré
        let lines = vec![
            (0.05, "Copyright © 1978 EMI Music".to_string()),
            (0.18, "q = 122".to_string()),
        ];
        assert_eq!(parse_tempo_from_pdf_lines(&lines), Some(122.0));

        // Noire pointée `♩. = 66` -> 99 BPM à la noire
        let dotted = vec![(0.16, "♩. = 66".to_string())];
        assert_eq!(parse_tempo_from_pdf_lines(&dotted), Some(99.0));

        // Blanche `h = 72` -> 144 BPM à la noire
        let half = vec![(0.16, "h = 72".to_string())];
        assert_eq!(parse_tempo_from_pdf_lines(&half), Some(144.0));

        // Fourchette `= 116-124` -> moyenne 120
        let range = vec![(0.20, "Allegro (q = 116-124)".to_string())];
        assert_eq!(parse_tempo_from_pdf_lines(&range), Some(120.0));

        // Repli sur terme italien
        let italian = vec![(0.15, "Andante espressivo".to_string())];
        assert_eq!(parse_tempo_from_pdf_lines(&italian), Some(76.0));

        // Format compact sans espace `q=122 A` (tel qu'extrait d'un PDF Sibelius/SheetMusicPlus)
        let compact = vec![(0.159, "q=122 A".to_string())];
        assert_eq!(parse_tempo_from_pdf_lines(&compact), Some(122.0));
    }

    #[test]
    fn parabolic_unwarp_and_illumination_flatten_curved_shaded_scan() {
        let w = 1200usize;
        let h = 680usize;
        let mut gray = vec![200u8; w * h];

        // Simule un fond photo gris hétérogène (vignettage sombre sur les bords, clair au centre).
        let half_w = (w as f32) * 0.5;
        let half_h = (h as f32) * 0.5;
        for y in 0..h {
            let ny = (y as f32 - half_h) / half_h;
            for x in 0..w {
                let nx = (x as f32 - half_w) / half_w;
                let bg = (218.0 - 52.0 * nx * nx - 28.0 * ny * ny).clamp(135.0, 225.0);
                gray[y * w + x] = bg.round() as u8;
            }
        }

        // Dessine 2 portées de 5 lignes (espacement 14 px) fortement arquées par une parabole
        // `Δy(u) = 24·u² - 10·u` (~28 px de flèche verticale) -> indétectables en projection droite.
        let staff_centers = [190.0_f32, 430.0_f32];
        let unit = 14.0_f32;
        for &yc in &staff_centers {
            for line_i in -2i32..=2 {
                let base_y = yc + (line_i as f32) * unit;
                for x in 110..1090 {
                    let u = (x as f32 - half_w) / half_w;
                    let yf = base_y + 24.0 * u * u - 10.0 * u;
                    let yi = yf.round() as isize;
                    for dy in 0..=1 {
                        let yy = yi + dy;
                        if yy >= 0 && (yy as usize) < h {
                            gray[(yy as usize) * w + x] = 48;
                        }
                    }
                }
            }
        }

        // Avant correction parabolique : la projection droite tronque fortement la portée arquée
        // (ou la rate complètement) car la courbe dévie de ~28 px entre le centre et les bords.
        let raw_th = compute_otsu_threshold(&gray);
        let raw_staves = detect_five_line_staves(&gray, w, h, raw_th);
        let raw_max_span = raw_staves
            .iter()
            .map(|s| s.x_max.saturating_sub(s.x_min))
            .max()
            .unwrap_or(0);
        assert!(
            raw_staves.len() < 2 || raw_max_span < 700,
            "les portées arquées ne devraient pas couvrir toute la largeur avant unwarp (span={raw_max_span})"
        );

        // Après normalisation d'éclairage + redressement parabolique : les 2 portées 5 lignes
        // doivent être parfaitement aplaties sur toute leur largeur (~980 px).
        normalize_scan_illumination(&mut gray, w, h);
        let th1 = compute_otsu_threshold(&gray).max(185);
        let unwarped = unwarp_parabolic_scan_page(&mut gray, w, h, th1);
        assert!(unwarped, "unwarp_parabolic_scan_page doit redresser la page arquée");

        let th2 = compute_otsu_threshold(&gray).max(185);
        let flat_staves = detect_five_line_staves(&gray, w, h, th2);
        assert_eq!(
            flat_staves.len(),
            2,
            "les 2 portées doivent être détectées après redressement parabolique: {flat_staves:?}"
        );
        for st in &flat_staves {
            assert_eq!(st.line_ys.len(), 5);
            assert!(
                st.x_max.saturating_sub(st.x_min) >= 900,
                "la portée aplatie doit couvrir toute la largeur, obtenu {}..{}",
                st.x_min,
                st.x_max
            );
            assert!(
                (st.unit_size() - unit).abs() <= 2.0,
                "espacement attendu ~{unit}, obtenu {}",
                st.unit_size()
            );
        }
    }

    #[test]
    fn progressive_voice_entries_map_staves_by_clef_and_keep_tenor_out_of_alto() {
        let mk = |clef: &str| {
            vec![
                make_header_symbol(clef.to_string()),
                make_header_symbol("keySignature_2".to_string()),
                DecodedSymbol {
                    rhythm: "note_4".to_string(),
                    pitch: "F4".to_string(),
                    lift: "sharp".to_string(),
                    position: "upper".to_string(),
                    articulation: ".".to_string(),
                    slur: ".".to_string(),
                    attention: None,
                },
                make_barline_symbol(),
            ]
        };

        // Reproduit la structure d'entrées progressives de *In This Heart* :
        // Sys 0-1 : S seul (G2)
        // Sys 2-3 : S + T (G2, G2_8vb) -> Alto est encore tacet !
        // Sys 4   : S + A + T (G2, G2, G2_8vb)
        // Sys 5-6 : S + A + T + B (G2, G2, G2_8vb, F4)
        let mut sys0 = vec![mk("clef_G2")];
        let mut sys1 = vec![mk("clef_G2")];
        let mut sys2 = vec![mk("clef_G2"), mk("clef_G2_8vb")];
        let mut sys3 = vec![mk("clef_G2"), mk("clef_G2_8vb")];
        let mut sys4 = vec![mk("clef_G2"), mk("clef_G2"), mk("clef_G2_8vb")];
        let mut sys5 = vec![
            mk("clef_G2"),
            mk("clef_G2"),
            mk("clef_G2_8vb"),
            mk("clef_F4"),
        ];
        let mut sys6 = vec![
            mk("clef_G2"),
            mk("clef_G2"),
            mk("clef_G2_8vb"),
            mk("clef_F4"),
        ];

        let mut all = vec![
            &mut sys0, &mut sys1, &mut sys2, &mut sys3, &mut sys4, &mut sys5, &mut sys6,
        ];
        let plan = reconcile_score_clefs_and_keys(&mut all, 4);

        assert_eq!(plan.system_voice_assignments[0], vec![0]);
        assert_eq!(plan.system_voice_assignments[1], vec![0]);
        assert_eq!(plan.system_voice_assignments[2], vec![0, 2]);
        assert_eq!(plan.system_voice_assignments[3], vec![0, 2]);
        assert_eq!(plan.system_voice_assignments[4], vec![0, 1, 2]);
        assert_eq!(plan.system_voice_assignments[5], vec![0, 1, 2, 3]);
        assert_eq!(plan.system_voice_assignments[6], vec![0, 1, 2, 3]);

        // La clef du Ténor dans les systèmes à 2 portées doit rester `clef_G2_8vb` (pas écrasée par Alto `clef_G2`).
        assert_eq!(
            extract_leading_header(&sys2[1]).clef_tok.as_deref(),
            Some("clef_G2_8vb")
        );
        assert_eq!(
            extract_leading_header(&sys3[1]).clef_tok.as_deref(),
            Some("clef_G2_8vb")
        );
    }

    #[test]
    fn internal_barlines_ignore_hollow_half_note_stem_and_solo_system_avoids_phantom_rests() {
        let w = 900usize;
        let h = 160usize;
        let mut gray = vec![255u8; w * h];
        let line_ys = vec![34u32, 50, 66, 82, 98]; // unit = 16 px
        for &ly in &line_ys {
            for x in 40..860 {
                gray[(ly as usize) * w + x] = 20;
            }
        }
        let staff = DetectedStaff {
            x_min: 40,
            x_max: 860,
            y_top: 34,
            y_bottom: 98,
            line_ys: line_ys.clone(),
        };

        // Dessine une blanche creuse Ré4 (`s = -1`, `cy = 98 + 8 = 106`) centrée en `cx = 310`
        // avec une longue hampe montante à `x = 319` traversant les 5 lignes (`y = 34..=106`).
        let cx = 310i32;
        let cy = 106i32;
        let rx = 9.0_f32;
        let ry = 6.5_f32;
        for y in (cy - 9)..=(cy + 9) {
            for x in (cx - 11)..=(cx + 11) {
                let nx = (x - cx) as f32 / rx;
                let ny = (y - cy) as f32 / ry;
                let r2 = nx * nx + ny * ny;
                if (0.36..=1.15).contains(&r2) {
                    gray[(y as usize) * w + (x as usize)] = 20;
                }
            }
        }
        for y in 34..=106 {
            gray[y * w + 319] = 18;
            gray[y * w + 320] = 18;
        }

        // Deux vraies barres de mesure propres à `x = 500` et `x = 700`.
        for &bx in &[500usize, 700usize] {
            for y in 34..=98 {
                gray[y * w + bx] = 15;
                gray[y * w + bx + 1] = 15;
            }
        }

        let bars = detect_internal_barlines_on_staff(&gray, w as u32, h as u32, &staff);
        assert_eq!(
            bars.len(),
            2,
            "La hampe d'une blanche creuse Ré4 ne doit pas être détectée comme barre interne : {bars:?}"
        );
        assert!((bars[0] as i32 - 500).abs() <= 2);
        assert!((bars[1] as i32 - 700).abs() <= 2);

        // Sur un système mono-portée (ex. Soprano solo mes. 1-7), un bruit de barres visuelles
        // (ex. 8 barres -> 9 mesures) ne doit pas imposer 2 mesures de silences fantômes face aux 7 mesures `homr`.
        let mut solo_syms = Vec::new();
        for _ in 0..7 {
            solo_syms.push(DecodedSymbol {
                rhythm: "note_2.".to_string(),
                pitch: "F4".to_string(),
                lift: "#".to_string(),
                position: ".".to_string(),
                articulation: ".".to_string(),
                slur: ".".to_string(),
                attention: None,
            });
            solo_syms.push(make_barline_symbol());
        }
        let noisy_pix = vec![vec![150, 250, 350, 450, 550, 650, 720, 790]];
        let (cons_m, _) = compute_system_consensus_barlines(&[solo_syms], &noisy_pix);
        assert_eq!(cons_m, 7, "Le système solo doit conserver ses 7 mesures réelles");
    }

    #[test]
    fn resolve_measure_location_anchors_final_measure_when_legacy_map_is_one_short() {
        let map = OmrMeasureMap {
            locations: (1..=66)
                .map(|m| OmrMeasureLocation {
                    part_id: "P1".to_string(),
                    measure_number: m,
                    page_number: if m >= 64 { 9 } else { 2 },
                    system_index: 2,
                    staff_index: 8,
                    measure_in_staff: (m - 1) % 4,
                    total_measures_in_staff: 4,
                    x0_norm: 0.72,
                    x1_norm: 0.94,
                    y_top_norm: 0.68,
                    y_bottom_norm: 0.71,
                    clef: "clef_G2".to_string(),
                    key_fifths: 3,
                    time_beats: 4,
                    time_beat_type: 4,
                })
                .collect(),
        };

        let (exact_loc, exact_approx) =
            resolve_measure_location_in_map(&map, "P1", 66, 67).expect("M66 found");
        assert_eq!(exact_loc.measure_number, 66);
        assert!(!exact_approx);

        let (last_loc, last_approx) =
            resolve_measure_location_in_map(&map, "P1", 67, 67).expect("M67 anchored to last");
        assert_eq!(last_loc.page_number, 9);
        assert_eq!(last_loc.measure_number, 66);
        assert!(last_approx);
    }

    #[test]
    fn hidden_soli_staff_keeps_soprano_alto1_alto2_aligned_by_labels_and_singing_continuity() {
        let mk_staff = |clef: &str, with_notes: bool| -> Vec<DecodedSymbol> {
            let mut syms = vec![
                make_header_symbol(clef.to_string()),
                make_header_symbol("keySignature_-5".to_string()),
            ];
            if with_notes {
                syms.push(DecodedSymbol {
                    rhythm: "note_4".to_string(),
                    pitch: "D4".to_string(),
                    lift: ".".to_string(),
                    position: ".".to_string(),
                    articulation: ".".to_string(),
                    slur: ".".to_string(),
                    attention: None,
                });
            } else {
                syms.push(make_whole_rest_symbol());
            }
            syms.push(make_barline_symbol());
            syms
        };

        // 1. Avec étiquettes de marge PDF (`Soli`, `Soprano`, `Alto 1`, `Alto 2`, `Ténor`, `Basse`) :
        //    Système 1 (6 voix), Système 2 (5 voix sans Soli : `S.`, `A1`, `A2`, `T.`, `B.`),
        //    Système 3 (2 voix : `T.`, `B.`), Système 4 (6 voix avec retour de `Soli`).
        let mut s1 = vec![
            mk_staff("clef_G2", false),
            mk_staff("clef_G2", false),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2_8vb", false),
            mk_staff("clef_F4", true),
        ];
        let mut s2 = vec![
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2_8vb", true),
            mk_staff("clef_F4", true),
        ];
        let mut s3 = vec![
            mk_staff("clef_G2_8vb", true),
            mk_staff("clef_F4", true),
        ];
        let mut s4 = vec![
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2_8vb", true),
            mk_staff("clef_F4", true),
        ];
        let mut all_sys: Vec<&mut Vec<Vec<DecodedSymbol>>> =
            vec![&mut s1, &mut s2, &mut s3, &mut s4];
        let sys_labels = vec![
            vec![
                Some("Soli".to_string()),
                Some("Soprano".to_string()),
                Some("Alto 1".to_string()),
                Some("Alto 2".to_string()),
                Some("Ténor".to_string()),
                Some("Basse".to_string()),
            ],
            vec![
                Some("S.".to_string()),
                Some("A1".to_string()),
                Some("A2".to_string()),
                Some("T.".to_string()),
                Some("B.".to_string()),
            ],
            vec![Some("T.".to_string()), Some("B.".to_string())],
            vec![
                Some("Soli".to_string()),
                Some("S.".to_string()),
                Some("A1".to_string()),
                Some("A2".to_string()),
                Some("T.".to_string()),
                Some("B.".to_string()),
            ],
        ];
        let canonical = vec![
            vec!["Soli".to_string()],
            vec!["Soprano".to_string(), "S.".to_string()],
            vec!["Alto 1".to_string(), "A1".to_string()],
            vec!["Alto 2".to_string(), "A2".to_string()],
            vec!["Ténor".to_string(), "T.".to_string()],
            vec!["Basse".to_string(), "B.".to_string()],
        ];
        let empty_ts: Vec<Vec<Option<(u8, u8)>>> = vec![
            vec![None; 6],
            vec![None; 5],
            vec![None; 2],
            vec![None; 6],
        ];
        let plan = reconcile_score_clefs_and_keys_with_labels(
            &mut all_sys,
            &sys_labels,
            &canonical,
            &empty_ts,
            6,
        );
        assert_eq!(plan.system_voice_assignments[0], vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(
            plan.system_voice_assignments[1],
            vec![1, 2, 3, 4, 5],
            "S., A1, A2, T., B. doivent rester sur les voix 1..5 (sans décaler dans Soli)"
        );
        assert_eq!(plan.system_voice_assignments[2], vec![4, 5]);
        assert_eq!(plan.system_voice_assignments[3], vec![0, 1, 2, 3, 4, 5]);

        // 2. Même sans aucune étiquette PDF (scan photo), si Soli était au repos au système 1
        //    alors que S, A1, A2 chantaient, le système 2 à 5 portées écarte Soli (0) et conserve 1..5.
        let mut t1 = vec![
            mk_staff("clef_G2", false),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2_8vb", true),
            mk_staff("clef_F4", true),
        ];
        let mut t2 = vec![
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2", true),
            mk_staff("clef_G2_8vb", true),
            mk_staff("clef_F4", true),
        ];
        let mut scan_sys: Vec<&mut Vec<Vec<DecodedSymbol>>> = vec![&mut t1, &mut t2];
        let scan_plan = reconcile_score_clefs_and_keys(&mut scan_sys, 6);
        assert_eq!(
            scan_plan.system_voice_assignments[1],
            vec![1, 2, 3, 4, 5],
            "La continuité des voix chantées doit conserver les voix actives 1..5"
        );
    }

    #[test]
    fn seven_four_time_signature_preserved_via_pdf_header_and_inferred_with_silent_top_voices() {
        let mk_sym = |r: &str, p: &str| DecodedSymbol {
            rhythm: r.to_string(),
            pitch: p.to_string(),
            lift: ".".to_string(),
            position: ".".to_string(),
            articulation: ".".to_string(),
            slur: ".".to_string(),
            attention: None,
        };

        // 1. Cas PDF vectoriel : 5 voix dont 4 en silence entier sur m.1 et 1 voix chantant 7 temps.
        //    Le PDF déclare explicitement `7/4` : `reconcile_score_clefs_and_keys_with_labels` doit
        //    injecter `timeSignature/7/4` sur toutes les voix et générer du `<beats>7</beats>/<beat-type>4</beat-type>`.
        let mut s0_voices: Vec<Vec<DecodedSymbol>> = vec![
            vec![
                mk_sym("clef_G2", "."),
                mk_sym("keySignature_-2", "."),
                mk_sym("timeSignature/4", "."),
                mk_sym("rest_1", "."),
                mk_sym("barline", "."),
            ],
            vec![
                mk_sym("clef_F4", "."),
                mk_sym("keySignature_-2", "."),
                mk_sym("timeSignature/4", "."),
                mk_sym("note_4", "D3"),
                mk_sym("note_4", "D3"),
                mk_sym("note_4", "F3"),
                mk_sym("note_4", "G3"),
                mk_sym("note_4", "A3"),
                mk_sym("note_4", "G3"),
                mk_sym("note_4", "F3"),
                mk_sym("barline", "."),
            ],
        ];
        let mut all_refs: Vec<&mut Vec<Vec<DecodedSymbol>>> = vec![&mut s0_voices];
        let sys_labels = vec![vec![None, None]];
        let canon_labels = vec![Vec::new(), Vec::new()];
        let pdf_ts = vec![vec![Some((7, 4)), Some((7, 4))]];
        reconcile_score_clefs_and_keys_with_labels(
            &mut all_refs,
            &sys_labels,
            &canon_labels,
            &pdf_ts,
            2,
        );
        assert_eq!(
            infer_staff_expected_measure_ticks(&s0_voices[0]),
            Some(336),
            "7/4 explicite doit produire 336 ticks (7 × 48)"
        );
        let parts = build_choral_parts(2);
        let (xml, notes) = build_musicxml_from_homr_parts("Test 7/4", &parts, &s0_voices, 60);
        assert!(notes >= 7);
        assert!(xml.contains("<beats>7</beats>"), "Le MusicXML doit déclarer 7 temps : {xml}");
        assert!(xml.contains("<beat-type>4</beat-type>"));

        // 2. Cas scan sans couche texte PDF (`timeSignature/4` uniquement, voix 1 muette, voix 2 chantant 7 noires) :
        //    le vote inter-voix doit inférer 7/4 depuis la voix active au lieu de laisser la voix 1 muette imposer 4/4.
        let scan_voices: Vec<Vec<DecodedSymbol>> = vec![
            vec![
                mk_sym("clef_G2", "."),
                mk_sym("timeSignature/4", "."),
                mk_sym("rest_1", "."),
                mk_sym("barline", "."),
            ],
            vec![
                mk_sym("clef_F4", "."),
                mk_sym("timeSignature/4", "."),
                mk_sym("note_4", "D3"),
                mk_sym("note_4", "D3"),
                mk_sym("note_4", "F3"),
                mk_sym("note_4", "G3"),
                mk_sym("note_4", "A3"),
                mk_sym("note_4", "G3"),
                mk_sym("note_4", "F3"),
                mk_sym("barline", "."),
            ],
        ];
        let (xml_scan, _) = build_musicxml_from_homr_parts("Scan 7/4", &parts, &scan_voices, 60);
        assert!(
            xml_scan.contains("<beats>7</beats>"),
            "Même sans texte PDF, une mesure complète de 7 noires doit être inférée en 7/4 : {xml_scan}"
        );
    }
}
