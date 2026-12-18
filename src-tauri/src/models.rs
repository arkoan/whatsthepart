use serde::{Deserialize, Serialize};

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

fn default_bpm() -> f32 {
    90.0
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookPayload {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub book_id: String,
    pub title: String,
    pub updated_at: String,
    #[serde(default)]
    pub items: Vec<BookItem>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourcePdfPagePreview {
    pub page_number: usize,
    pub width: u32,
    pub height: u32,
    pub staves_detected: usize,
    pub image_data_url: String,
}
