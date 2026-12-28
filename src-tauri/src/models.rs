use serde::{Deserialize, Serialize};

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

fn default_bpm() -> f32 {
    90.0
}

fn default_part_volume() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MixMode {
    Solo,
    Focus,
    #[default]
    Normal,
    Mute,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartConfig {
    pub part_id: String,
    pub label: String,
    pub midi_channel: u8,
    #[serde(default)]
    pub gm_program: u8,
    #[serde(default)]
    pub octave_offset: i8,
    #[serde(default)]
    pub mix_mode: MixMode,
    #[serde(default = "default_part_volume")]
    pub volume: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectMeta {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub title: String,
    #[serde(default = "default_bpm")]
    pub bpm: f32,
    #[serde(default)]
    pub transposition_semitones: i8,
    #[serde(default)]
    pub parts: Vec<PartConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectPayload {
    pub path: String,
    pub meta: ProjectMeta,
    pub musicxml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreSummary {
    pub score_id: String,
    pub title: String,
    pub file_path: String,
    pub part_count: usize,
    pub bpm: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookItem {
    pub score_id: String,
    pub file_path: String,
    pub order: u32,
    #[serde(default)]
    pub custom_label: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub override_bpm: Option<f32>,
    #[serde(default)]
    pub override_transposition: Option<i8>,
    /// Repères nommés ajoutés par le musicien (« Refrain », « Coda »…).
    #[serde(default)]
    pub markers: Vec<ScoreMarker>,
    /// Morceau verrouillé : ni modification de la partition, ni retrait du Book.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScoreMarker {
    pub label: String,
    /// Numéro de mesure (1-based, ordre d'affichage de la partition).
    pub measure: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookPayload {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub book_id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub choir_name: Option<String>,
    #[serde(default)]
    pub season: Option<String>,
    pub updated_at: String,
    #[serde(default)]
    pub items: Vec<BookItem>,
    /// Fichier `.choralbook` auquel ce Book est enregistré (Fichier > Enregistrer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookSummary {
    pub book_id: String,
    pub title: String,
    pub item_count: usize,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartingChordNote {
    pub part_id: String,
    pub midi_pitch: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TransportAction {
    Play,
    Pause,
    Stop,
    SeekBeat {
        beat: f64,
    },
    SetLoop {
        start_beat: Option<f64>,
        end_beat: Option<f64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportState {
    pub is_playing: bool,
    pub bpm: f32,
    pub current_beat: f64,
    pub loop_start_beat: Option<f64>,
    pub loop_end_beat: Option<f64>,
}

impl Default for TransportState {
    fn default() -> Self {
        Self {
            is_playing: false,
            bpm: default_bpm(),
            current_beat: 0.0,
            loop_start_beat: None,
            loop_end_beat: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveFileItem {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(default)]
    pub modified_time: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveRole {
    Reader,
    Writer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OmrBackendKind {
    #[default]
    LocalOnnx,
    RemoteServer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OmrModelProfile {
    /// Léger / Mobile (220 DPI, empreinte RAM réduite)
    Compact,
    /// Équilibré / Standard (300 DPI, multi-thread adaptatif)
    #[default]
    Balanced,
    /// Haute précision / Studio (350 DPI, multi-thread étendu + support poids large)
    HighPrecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OmrHardwareMode {
    /// Adapte automatiquement workers et threads au CPU et à la RAM détectés
    #[default]
    Auto,
    /// Économie d'énergie / RAM (1 à 2 workers)
    Eco,
    /// Performance maximale (jusqu'à 6 workers parallèles selon le matériel)
    Performance,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OmrSettings {
    #[serde(default)]
    pub model_profile: OmrModelProfile,
    #[serde(default)]
    pub hardware_mode: OmrHardwareMode,
    /// Mode scan déformé / photo de livret : normalisation locale d'éclairage + redressement
    /// parabolique `y(x) = a·x² + b·x + c` avant détection des portées.
    #[serde(default)]
    pub curved_scan_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrHardwareInfo {
    pub cpu_cores: usize,
    pub total_ram_gb: u32,
    pub execution_provider: String,
    pub recommended_profile: OmrModelProfile,
    pub planned_workers: usize,
    pub planned_intra_threads: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrModelPresetInfo {
    pub id: OmrModelProfile,
    pub label: String,
    pub tagline: String,
    pub description: String,
    pub target_dpi: u32,
    pub estimated_disk_mb: u32,
    pub estimated_ram_mb: u32,
    pub recommended: bool,
    pub installed: bool,
    pub uses_custom_weights: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrModelFileStatus {
    pub name: String,
    pub expected_path: String,
    pub present: bool,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrStatus {
    pub rasterizer: String,
    pub active_backend: OmrBackendKind,
    pub models_dir: String,
    pub local_models_ready: bool,
    pub models: Vec<OmrModelFileStatus>,
    pub remote_endpoint: Option<String>,
    pub settings: OmrSettings,
    pub hardware: OmrHardwareInfo,
    pub available_profiles: Vec<OmrModelPresetInfo>,
    /// Lecture des paroles sur les partitions scannées installée.
    #[serde(default)]
    pub lyrics_reader_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrProgressEvent {
    pub stage: String,
    pub page: usize,
    pub total_pages: usize,
    pub percent: u8,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrModelDownloadEvent {
    pub model_name: String,
    pub file_index: usize,
    pub total_files: usize,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: u8,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrPageAnalysis {
    pub page_number: usize,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub staves_detected: usize,
    pub systems_detected: usize,
    pub preview_data_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrImportResult {
    pub summary: ScoreSummary,
    pub page_count: usize,
    pub detected_voices: usize,
    pub total_staves: usize,
    pub total_systems: usize,
    pub used_onnx_recognition: bool,
    pub pages: Vec<OmrPageAnalysis>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub workers_used: usize,
    #[serde(default)]
    pub profile_used: OmrModelProfile,
    /// Bilan des paroles importées, affiché dans le résumé de l'import.
    #[serde(default)]
    pub lyrics: LyricsImportSummary,
}

/// Bilan des paroles d'un import PDF.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LyricsImportSummary {
    /// `"imported"` (paroles placées), `"scanned"` (aucun texte dans le PDF : scan ou photo),
    /// `"none"` (texte présent mais aucune parole sous les portées).
    pub status: String,
    pub syllables: usize,
    pub parts: usize,
    /// Phrase prête à afficher (vocabulaire musicien).
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourcePdfPagePreview {
    pub page_number: usize,
    pub width: u32,
    pub height: u32,
    pub staves_detected: usize,
    pub image_data_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrMeasureLocation {
    pub part_id: String,
    pub measure_number: usize,
    pub page_number: usize,
    pub system_index: usize,
    pub staff_index: usize,
    pub measure_in_staff: usize,
    pub total_measures_in_staff: usize,
    pub x0_norm: f32,
    pub x1_norm: f32,
    pub y_top_norm: f32,
    pub y_bottom_norm: f32,
    pub clef: String,
    pub key_fifths: i8,
    pub time_beats: u8,
    pub time_beat_type: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OmrMeasureMap {
    pub locations: Vec<OmrMeasureLocation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OmrReanalyzeOptions {
    #[serde(default)]
    pub mask_lyrics: bool,
    #[serde(default)]
    pub faint_scan: bool,
    #[serde(default)]
    pub heavy_ink: bool,
    #[serde(default)]
    pub force_monophonic: bool,
    #[serde(default)]
    pub include_staff_context: bool,
    #[serde(default)]
    pub reanalyze_attributes: bool,
    /// Si `true`, renvoie immédiatement les notes actuelles (+ aperçu PDF rapide si dispo)
    /// sans exécuter les 4 passes IA ONNX.
    #[serde(default)]
    pub skip_ai: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MeasureAttributeOverride {
    #[serde(default)]
    pub clef: Option<String>,
    #[serde(default)]
    pub key_fifths: Option<i8>,
    #[serde(default)]
    pub time_beats: Option<u8>,
    #[serde(default)]
    pub time_beat_type: Option<u8>,
    #[serde(default)]
    pub apply_key_time_to_all_parts: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditableMeasureEvent {
    pub is_rest: bool,
    pub is_chord: bool,
    pub step: String,
    pub alter: i8,
    pub octave: i8,
    pub duration_ticks: u32,
    pub note_type: String,
    pub dots: u8,
    pub tie_start: bool,
    pub tie_stop: bool,
    /// Liaison de phrasé (entre notes différentes) qui part de / arrive sur cette note.
    #[serde(default)]
    pub slur_start: bool,
    #[serde(default)]
    pub slur_stop: bool,
    #[serde(default)]
    pub tuplet_actual: Option<u8>,
    #[serde(default)]
    pub tuplet_normal: Option<u8>,
    /// Syllabe (couplet 1) sous forme imprimée : `Glo-` (mot qui continue), `a_` (syllabe tenue),
    /// `men.` (fin de mot). `None` = pas de parole sur cette note.
    #[serde(default)]
    pub lyric: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrReanalyzeCandidate {
    pub id: String,
    pub label: String,
    pub strategy: String,
    pub confidence_pct: u8,
    pub events: Vec<EditableMeasureEvent>,
    pub summary: String,
    #[serde(default)]
    pub detected_clef: Option<String>,
    #[serde(default)]
    pub detected_key_fifths: Option<i8>,
    #[serde(default)]
    pub detected_time_beats: Option<u8>,
    #[serde(default)]
    pub detected_time_beat_type: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmrReanalyzeMeasureResult {
    pub part_id: String,
    pub measure_number: usize,
    pub page_number: Option<usize>,
    pub clef: String,
    pub key_fifths: i8,
    pub time_beats: u8,
    pub time_beat_type: u8,
    #[serde(default)]
    pub detected_clef: Option<String>,
    #[serde(default)]
    pub detected_key_fifths: Option<i8>,
    #[serde(default)]
    pub detected_time_beats: Option<u8>,
    #[serde(default)]
    pub detected_time_beat_type: Option<u8>,
    pub crop_image_data_url: Option<String>,
    pub current_events: Vec<EditableMeasureEvent>,
    pub candidates: Vec<OmrReanalyzeCandidate>,
    pub elapsed_ms: u64,
    pub warnings: Vec<String>,
}

/// Événement de lecture planifié à l'avance par le séquenceur (`delay_ms` après la réception).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlaybackEvent {
    /// `"note"` (note d'un pupitre), `"click"` (métronome / décompte) ou `"voice"` (pistes chantées).
    pub kind: String,
    #[serde(default)]
    pub part_id: Option<String>,
    #[serde(default)]
    pub midi_pitch: Option<u8>,
    pub delay_ms: f64,
    #[serde(default)]
    pub duration_ms: Option<u32>,
    #[serde(default)]
    pub accent: bool,
    /// Niveau sonore du clic (`0.0..=1.0`, défaut `1.0`).
    #[serde(default)]
    pub level: Option<f32>,
    /// Son du clic : `"beep"` (défaut), `"wood"` (bloc de bois) ou `"tick"` (tic mécanique).
    #[serde(default)]
    pub sound: Option<String>,
    /// `"voice"` : position de départ dans les pistes chantées (ms) ; `duration_ms` = durée de la
    /// portion jouée (0 = arrêt).
    #[serde(default)]
    pub offset_ms: Option<f64>,
    /// Note coulée (liaison de phrasé) : glissés de hauteur depuis l'attaque, sans nouvelle attaque.
    #[serde(default)]
    pub glides: Vec<PlaybackGlide>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlaybackGlide {
    /// Instant du glissé depuis l'attaque de la note (ms).
    pub offset_ms: f64,
    /// Hauteur visée, en demi-tons par rapport à la note attaquée.
    pub semitones: f32,
}
