use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use image::imageops::FilterType;
use image::{ImageFormat, Rgb, RgbImage};

use crate::audio::AudioEngine;
use crate::books::save_project_with_source_pdf;
use crate::homr_musicxml::build_musicxml_from_homr_parts;
use crate::homr_onnx::{
    prepare_staff_tensor, DecodedSymbol, HomrOnnxSession, HOMR_DECODER_FILENAME,
    HOMR_ENCODER_FILENAME,
};
use crate::models::{
    MixMode, OmrBackendKind, OmrImportResult, OmrModelFileStatus, OmrPageAnalysis,
    OmrProgressEvent, OmrStatus, PartConfig, ProjectMeta, ScoreSummary, SourcePdfPagePreview,
    CURRENT_SCHEMA_VERSION,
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
}

impl LocalOnnxOmrBackend {
    pub fn new(models_dir: PathBuf) -> Self {
        Self { models_dir }
    }

    pub fn are_models_present(&self) -> bool {
        REQUIRED_HOMR_MODELS
            .iter()
            .all(|name| self.models_dir.join(name).is_file())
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
            });
        }

        let page_count = pages.len();
        on_progress(OmrProgressEvent {
            stage: "recognizing".to_string(),
            page: 1,
            total_pages: page_count,
            percent: 42,
            message: "Chargement du modèle Transformer ONNX (homr)…".to_string(),
        });

        let mut session = HomrOnnxSession::load(&self.models_dir)?;
        let voice_count = parts.len().max(1);
        let mut part_symbols: Vec<Vec<DecodedSymbol>> = vec![Vec::new(); voice_count];
        let mut processed_staves = 0usize;

        for page in pages {
            let page_systems: Vec<Vec<usize>> = if page.systems.is_empty() {
                (0..page.staves.len()).map(|i| vec![i]).collect()
            } else {
                page.systems.clone()
            };

            for system in &page_systems {
                for (slot_in_system, &staff_idx) in system.iter().enumerate() {
                    processed_staves += 1;
                    let pct = 45 + ((processed_staves * 48) / total_staves.max(1)) as u8;
                    on_progress(OmrProgressEvent {
                        stage: "recognizing".to_string(),
                        page: page.page_number,
                        total_pages: page_count,
                        percent: pct.min(93),
                        message: format!(
                            "Page {}/{} — Lecture ONNX portée {}/{}…",
                            page.page_number, page_count, processed_staves, total_staves
                        ),
                    });

                    let (tensor, canvas_xform) = prepare_clean_staff_tensor(
                        &page.gray,
                        page.width,
                        page.height,
                        &page.staves,
                        staff_idx,
                    );

                    let mut decoded = session.predict_staff(tensor)?;
                    verify_and_correct_note_pitches_from_pixels(
                        &page.gray,
                        page.width,
                        page.height,
                        &page.staves[staff_idx],
                        &canvas_xform,
                        &mut decoded,
                    );
                    let voice_idx = slot_in_system.min(voice_count - 1);
                    if !part_symbols[voice_idx].is_empty() && !decoded.is_empty() {
                        let ends_with_barline = part_symbols[voice_idx]
                            .last()
                            .map(|s| s.rhythm.contains("barline") || s.rhythm.contains("repeat"))
                            .unwrap_or(false);
                        if !ends_with_barline {
                            part_symbols[voice_idx].push(DecodedSymbol {
                                rhythm: "barline".to_string(),
                                pitch: ".".to_string(),
                                lift: ".".to_string(),
                                position: ".".to_string(),
                                articulation: ".".to_string(),
                                slur: ".".to_string(),
                                attention: None,
                            });
                        }
                    }
                    part_symbols[voice_idx].append(&mut decoded);
                }
            }
        }

        let (musicxml, recognized_notes) =
            build_musicxml_from_homr_parts(title, parts, &part_symbols, 90);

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

/// Retourne l'état du pipeline OMR local (rastériseur `hayro` + présence des poids ONNX `homr`).
pub fn get_omr_status(data_dir: &Path) -> OmrStatus {
    let models_dir = models_dir_for(data_dir);
    let _ = fs::create_dir_all(&models_dir);

    let models: Vec<OmrModelFileStatus> = REQUIRED_HOMR_MODELS
        .iter()
        .map(|name| {
            let expected = models_dir.join(name);
            let meta = fs::metadata(&expected).ok();
            OmrModelFileStatus {
                name: (*name).to_string(),
                expected_path: expected.to_string_lossy().to_string(),
                present: meta.as_ref().map(|m| m.is_file() && m.len() > 1_000_000).unwrap_or(false),
                size_bytes: meta.map(|m| m.len()),
            }
        })
        .collect();

    let local_models_ready = models.iter().all(|m| m.present);

    OmrStatus {
        rasterizer: "hayro 0.10 (100 % Rust pur, 300 DPI)".to_string(),
        active_backend: OmrBackendKind::LocalOnnx,
        models_dir: models_dir.to_string_lossy().to_string(),
        local_models_ready,
        models,
        remote_endpoint: None,
    }
}

/// Exécute le pipeline portable complet PDF → images 300 DPI (`hayro`) → prétraitement
/// → détection des portées/systèmes → inférence ONNX `homr` → empaquetage `.choral`.
pub fn import_pdf_portable<F>(
    pdf_path: &Path,
    data_dir: &Path,
    mut on_progress: F,
) -> Result<OmrImportResult, String>
where
    F: FnMut(OmrProgressEvent),
{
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

    let pdf_bytes = fs::read(pdf_path)
        .map_err(|err| format!("Impossible de lire le PDF {}: {err}", pdf_path.display()))?;

    let title = pdf_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Partition importée")
        .to_string();

    let rasterized_pages = rasterize_and_analyze_pdf_bytes(&pdf_bytes, &mut on_progress)?;
    let page_count = rasterized_pages.len();

    let total_staves: usize = rasterized_pages.iter().map(|p| p.staves.len()).sum();
    let total_systems: usize = rasterized_pages.iter().map(|p| p.systems_detected).sum();
    let detected_voices = estimate_voice_count(&rasterized_pages);
    let parts = build_choral_parts(detected_voices);

    let backend = LocalOnnxOmrBackend::new(models_dir_for(data_dir));
    let recognition = backend.recognize(&title, &rasterized_pages, &parts, &mut on_progress)?;

    on_progress(OmrProgressEvent {
        stage: "packaging".to_string(),
        page: page_count,
        total_pages: page_count,
        percent: 96,
        message: format!(
            "Empaquetage .choral ({} note(s) reconnues + source.pdf)…",
            recognition.recognized_notes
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
        bpm: 90.0,
        transposition_semitones: 0,
        parts: parts.clone(),
    };

    save_project_with_source_pdf(
        &choral_path,
        &meta,
        Some(&recognition.musicxml),
        Some(&pdf_bytes),
    )?;

    let summary = ScoreSummary {
        score_id,
        title,
        file_path: choral_path.to_string_lossy().to_string(),
        part_count: parts.len(),
        bpm: meta.bpm,
    };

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

    on_progress(OmrProgressEvent {
        stage: "done".to_string(),
        page: page_count,
        total_pages: page_count,
        percent: 100,
        message: if recognition.used_onnx_recognition {
            format!(
                "Reconnaissance terminée : {} note(s) extraites.",
                recognition.recognized_notes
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
    })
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
    let pdf = Pdf::new(Arc::new(pdf_bytes.to_vec()))
        .map_err(|err| format!("Impossible d'analyser la structure PDF : {err:?}"))?;

    let pages = pdf.pages();
    let total_pages = pages.len();
    if total_pages == 0 {
        return Err("Le fichier PDF ne contient aucune page.".to_string());
    }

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
                "Page {page_num}/{total_pages} — Rastérisation 300 DPI (hayro)…"
            ),
        });

        let (pt_w, pt_h) = page.render_dimensions();
        let target_scale = TARGET_OMR_DPI as f32 / PDF_POINTS_PER_INCH;
        let max_scale = (MAX_RASTER_DIM / pt_w.max(pt_h).max(1.0)).min(target_scale);
        let scale = max_scale.max(1.0);
        let effective_dpi = (scale * PDF_POINTS_PER_INCH).round() as u32;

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
        let rgba_pixels = pixmap.data();

        on_progress(OmrProgressEvent {
            stage: "preprocessing".to_string(),
            page: page_num,
            total_pages,
            percent: (base_percent + (20 / total_pages.max(1)) as u8).min(40),
            message: format!(
                "Page {page_num}/{total_pages} — Détection des portées ({width}×{height})…"
            ),
        });

        let mut gray = Vec::with_capacity((width as usize) * (height as usize));
        for px in rgba_pixels {
            let luma = ((px.r as u32 * 77 + px.g as u32 * 150 + px.b as u32 * 29) >> 8) as u8;
            gray.push(luma);
        }

        let threshold = compute_otsu_threshold(&gray);
        let staves = detect_five_line_staves(&gray, width as usize, height as usize, threshold);
        let systems = group_staves_into_systems(&gray, width as usize, height as usize, &staves, threshold);
        let systems_detected = systems.len();
        let preview_data_url = render_preview_data_url(&gray, width, height, &staves, PREVIEW_MAX_WIDTH, true)?;

        results.push(RasterizedPage {
            page_number: page_num,
            width,
            height,
            dpi: effective_dpi,
            gray,
            staves,
            systems,
            systems_detected,
            preview_data_url,
        });
    }

    Ok(results)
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

    // Exige une fenêtre glissante continue (au moins 16 px consécutifs sur 20) pour ignorer
    // les lettres isolées et les accolades verticales à gauche de la portée.
    let win = 20usize.min(width);
    let mut x_min: Option<usize> = None;
    let mut x_max: usize = width.saturating_sub(1);

    let mut count = has_staff_lines[..win].iter().filter(|&&b| b).count();
    if count >= (win * 3) / 4 {
        x_min = Some(0);
    }
    for x in 1..=width.saturating_sub(win) {
        if has_staff_lines[x - 1] {
            count -= 1;
        }
        if has_staff_lines[x + win - 1] {
            count += 1;
        }
        if count >= (win * 3) / 4 {
            if x_min.is_none() {
                x_min = Some(x);
            }
            x_max = x + win;
        }
    }

    let start = x_min.unwrap_or(0) as u32;
    let end = x_max.max(start as usize + 1).min(width) as u32;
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
    let y_start = (upper.y_bottom as usize).min(height.saturating_sub(1));
    let y_end = (lower.y_top as usize).min(height.saturating_sub(1));
    if y_end <= y_start + 4 {
        return true;
    }

    let x_center = upper.x_min.min(lower.x_min) as usize;
    let x_lo = x_center.saturating_sub(18);
    let x_hi = (x_center + 18).min(width.saturating_sub(1));
    let span_y = y_end - y_start;

    for x in x_lo..=x_hi {
        let mut dark_rows = 0usize;
        for y in y_start..y_end {
            // Tolérance de ±1 px en x pour une très légère inclinaison du scan.
            let p0 = gray[y * width + x];
            let p_left = if x > 0 { gray[y * width + x - 1] } else { 255 };
            let p_right = if x + 1 < width { gray[y * width + x + 1] } else { 255 };
            if p0.min(p_left).min(p_right) < threshold {
                dark_rows += 1;
            }
        }
        if (dark_rows as f32) / (span_y as f32) >= 0.80 {
            return true;
        }
    }
    false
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
    symbols: &mut [DecodedSymbol],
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

    // Indice diatonique de la ligne 1 (bas de portée) selon la clef courante :
    // G2 -> E4 (30), F4 -> G2 (18), C3 -> F3 (24), C4 -> D3 (22).
    let mut bottom_line_diatonic: Option<i32> = None;
    let mut key_fifths: i8 = 0;

    for i in 0..symbols.len() {
        let tok = symbols[i].rhythm.as_str();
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
        if is_in_chord[i] || !is_filled_note_rhythm(tok) {
            continue;
        }

        let Some(base_diatonic) = bottom_line_diatonic else {
            continue;
        };
        let Some((ax, ay)) = symbols[i].attention else {
            continue;
        };
        let Some((pred_step, pred_oct)) = parse_simple_pitch(&symbols[i].pitch) else {
            continue;
        };

        let (px, py) = xform.canvas_to_page(ax, ay);
        if px < (staff.x_min as f32) || px > (staff.x_max as f32) {
            continue;
        }

        let pred_diatonic = diatonic_index(pred_step, pred_oct);
        let pred_half_step = pred_diatonic - base_diatonic;
        let attn_half_step = ((staff.y_bottom as f32) - py) / (unit * 0.5);

        // N'intervient que sur une incohérence verticale manifeste entre la hauteur prédite
        // et la zone d'attention réelle (>= 4.8 demi-interlignes = >= 2.4 interlignes complets,
        // typique d'une dérive de clef Fa -> Sol comme `D4#` / `C5#` au lieu de `F2#`).
        if ((pred_half_step as f32) - attn_half_step).abs() < 4.8 {
            continue;
        }

        let y_pred = (staff.y_bottom as f32) - (pred_half_step as f32) * (unit * 0.5);
        let pred_fill = best_notehead_fill_at_y(
            page_gray,
            page_width,
            page_height,
            px,
            y_pred,
            unit,
            1.25 * unit,
        );

        // Si une vraie tête de note noire est présente là où `homr` a prédit, on conserve tel quel.
        if pred_fill >= 0.42 {
            continue;
        }

        // Aucune tête de note à la hauteur prédite : recherche locale autour de `attn_y` (±4 demi-interlignes).
        let center_step = attn_half_step.round() as i32;
        let min_step = (center_step - 4).max(-6);
        let max_step = (center_step + 4).min(14);

        let mut best_step: Option<i32> = None;
        let mut best_fill = 0.0_f32;
        let mut best_score = f32::NEG_INFINITY;

        for s in min_step..=max_step {
            let cand_y = (staff.y_bottom as f32) - (s as f32) * (unit * 0.5);
            let fill = best_notehead_fill_at_y(
                page_gray,
                page_width,
                page_height,
                px,
                cand_y,
                unit,
                1.50 * unit,
            );
            if fill < 0.52 {
                continue;
            }
            let score = fill - 0.012 * ((s as f32) - attn_half_step).abs();
            if score > best_score {
                best_score = score;
                best_fill = fill;
                best_step = Some(s);
            }
        }

        if let Some(s) = best_step {
            if s != pred_half_step && best_fill >= pred_fill + 0.20 {
                let (new_step, new_oct) = diatonic_to_pitch(base_diatonic + s);
                symbols[i].pitch = format!("{new_step}{new_oct}");
                // Réaligne `lift` sur l'armure courante (évite qu'un `#` hérité de la fausse hauteur ne subsiste).
                symbols[i].lift = key_signature_lift_str(key_fifths, new_step).to_string();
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
/// en pénalisant les barres de ligature horizontales continues qui s'étendent des deux côtés.
fn best_notehead_fill_at_y(
    gray: &[u8],
    w: u32,
    h: u32,
    px: f32,
    py: f32,
    unit: f32,
    dx_max: f32,
) -> f32 {
    let rx = (0.38 * unit).max(2.0);
    let ry = (0.28 * unit).max(2.0);
    let rx_i = rx.ceil() as i32;
    let ry_i = ry.ceil() as i32;
    let step_x = (unit * 0.18).max(1.5);
    let y_center = py.round() as i32;

    if y_center - ry_i < 0 || y_center + ry_i >= (h as i32) {
        return 0.0;
    }

    let mut best = 0.0_f32;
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
                }
            }
        }
        dx += step_x;
    }

    best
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

        verify_and_correct_note_pitches_from_pixels(&gray, w, h, &staff, &xform, &mut syms);
        assert_eq!(syms[2].pitch, "D3");
        assert_eq!(syms[2].lift, "_");
        assert_eq!(syms[3].pitch, "F2");
        assert_eq!(syms[3].lift, "#");
    }
}
