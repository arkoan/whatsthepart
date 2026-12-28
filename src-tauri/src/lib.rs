pub mod app_update;
pub mod assistant_bridge;
pub mod assistant_protocol;
pub mod audio;
pub mod books;
pub mod claude_desktop;
pub mod gdrive;
pub mod homr_musicxml;
pub mod homr_onnx;
pub mod lyrics;
pub mod lyrics_ocr;
pub mod mcp_stdio;
pub mod models;
pub mod omr;
pub mod omr_eval;
pub mod singing;
pub mod singing_app;
pub mod sound_banks;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::audio::AudioEngine;
use crate::gdrive::GDriveClient;
use crate::models::{
    BookPayload, BookSummary, DriveFileItem, DriveRole, EditableMeasureEvent,
    MeasureAttributeOverride, MixMode, OmrHardwareMode, OmrImportResult, OmrMeasureMap,
    OmrModelProfile, OmrReanalyzeMeasureResult, OmrReanalyzeOptions, OmrSettings, OmrStatus,
    PartConfig, PlaybackEvent, ProjectMeta, ProjectPayload, SourcePdfPagePreview, StartingChordNote,
    TransportAction, TransportState,
};

pub struct AppState {
    pub audio: AudioEngine,
    /// Banque de sons en cours (`None` = synthétiseur intégré).
    pub sound_bank: Mutex<Option<String>>,
    pub transport: Mutex<TransportState>,
    pub gdrive: GDriveClient,
    /// Demande d'annulation du téléchargement des voix ou de la génération du chant.
    pub singing_cancel: Arc<AtomicBool>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            audio: AudioEngine::new(),
            sound_bank: Mutex::new(None),
            transport: Mutex::new(TransportState::default()),
            gdrive: GDriveClient::new(),
            singing_cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

fn app_data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|err| format!("Impossible de résoudre app_data_dir : {err}"))?;
    fs::create_dir_all(&dir)
        .map_err(|err| format!("Impossible de créer app_data_dir : {err}"))?;
    Ok(dir)
}

fn find_first_soundfont(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("sf2"))
            .unwrap_or(false)
        {
            return Some(path);
        }
    }
    None
}

// ============================================================================
// Commandes IPC — Projets & OMR
// ============================================================================

#[tauri::command]
fn omr_get_status(app: AppHandle) -> Result<OmrStatus, String> {
    let data_dir = app_data_dir(&app)?;
    Ok(omr::get_omr_status(&data_dir))
}

#[tauri::command]
fn omr_set_settings(
    app: AppHandle,
    model_profile: OmrModelProfile,
    hardware_mode: OmrHardwareMode,
    curved_scan_mode: Option<bool>,
) -> Result<OmrStatus, String> {
    let data_dir = app_data_dir(&app)?;
    let prev = omr::load_omr_settings(&data_dir);
    let settings = OmrSettings {
        model_profile,
        hardware_mode,
        curved_scan_mode: curved_scan_mode.unwrap_or(prev.curved_scan_mode),
    };
    omr::save_omr_settings(&data_dir, &settings)?;
    Ok(omr::get_omr_status(&data_dir))
}

#[tauri::command]
async fn omr_download_models(app: AppHandle) -> Result<OmrStatus, String> {
    let data_dir = app_data_dir(&app)?;
    let models_dir = omr::models_dir_for(&data_dir);
    let app_handle = app.clone();

    homr_onnx::download_homr_models(&models_dir, move |evt| {
        let _ = app_handle.emit("omr-model-download", evt);
    })
    .await?;

    // Lecture des paroles sur les scans (~8 Mo, empreinte vérifiée).
    let lyrics_handle = app.clone();
    lyrics_ocr::download_lyrics_ocr_model(&lyrics_ocr::lyrics_models_dir(&data_dir), move |evt| {
        let _ = lyrics_handle.emit("omr-model-download", evt);
    })
    .await?;

    Ok(omr::get_omr_status(&data_dir))
}

#[tauri::command]
async fn import_pdf(app: AppHandle, path: String) -> Result<OmrImportResult, String> {
    let data_dir = app_data_dir(&app)?;
    let app_handle = app.clone();
    let pdf_path = PathBuf::from(path);

    tokio::task::spawn_blocking(move || {
        omr::import_pdf_portable(&pdf_path, &data_dir, |progress| {
            let _ = app_handle.emit("omr-progress", progress);
        })
    })
    .await
    .map_err(|err| format!("Tâche OMR interrompue : {err}"))?
}

#[tauri::command]
async fn get_project_source_pdf_pages(
    path: String,
    show_guides: Option<bool>,
) -> Result<Vec<SourcePdfPagePreview>, String> {
    let guides = show_guides.unwrap_or(false);
    let project_path = PathBuf::from(path);

    tokio::task::spawn_blocking(move || {
        let Some(pdf_bytes) = books::read_project_source_pdf(&project_path)? else {
            return Ok(Vec::new());
        };
        omr::render_source_pdf_previews(&pdf_bytes, guides)
    })
    .await
    .map_err(|err| format!("Rendu aperçu source.pdf interrompu : {err}"))?
}

#[tauri::command]
async fn get_project_measure_map(path: String) -> Result<Option<OmrMeasureMap>, String> {
    if path.trim().is_empty() {
        return Ok(None);
    }
    books::read_project_omr_map(Path::new(&path))
}

#[tauri::command]
async fn omr_reanalyze_measure(
    app: AppHandle,
    path: String,
    part_id: String,
    measure_number: usize,
    options: Option<OmrReanalyzeOptions>,
    musicxml_fallback: Option<String>,
) -> Result<OmrReanalyzeMeasureResult, String> {
    if path.trim().is_empty() {
        let xml = musicxml_fallback
            .ok_or_else(|| "Aucun projet actif ou MusicXML fourni.".to_string())?;
        let ctx = homr_musicxml::extract_editable_measure_from_musicxml(
            &xml,
            &part_id,
            measure_number,
        )?;
        return Ok(OmrReanalyzeMeasureResult {
            part_id,
            measure_number,
            page_number: None,
            clef: ctx.clef_token,
            key_fifths: ctx.key_fifths,
            time_beats: ctx.time_beats,
            time_beat_type: ctx.time_beat_type,
            detected_clef: None,
            detected_key_fifths: None,
            detected_time_beats: None,
            detected_time_beat_type: None,
            crop_image_data_url: None,
            current_events: ctx.events,
            candidates: Vec::new(),
            elapsed_ms: 0,
            warnings: vec![
                "Aucun PDF source attaché à cette partition : édition manuelle disponible."
                    .to_string(),
            ],
        });
    }

    let data_dir = app_data_dir(&app)?;
    let project_path = PathBuf::from(path);
    let opts = options.unwrap_or_default();

    tokio::task::spawn_blocking(move || {
        omr::reanalyze_measure_in_project(&project_path, &data_dir, &part_id, measure_number, &opts)
    })
    .await
    .map_err(|err| format!("Réanalyse localisée interrompue : {err}"))?
}

#[tauri::command]
async fn replace_measure_in_project(
    path: String,
    part_id: String,
    measure_number: usize,
    events: Vec<EditableMeasureEvent>,
    attributes: Option<MeasureAttributeOverride>,
    musicxml_fallback: Option<String>,
    sync_adjacent: Option<bool>,
) -> Result<String, String> {
    if path.trim().is_empty() {
        let xml = musicxml_fallback
            .ok_or_else(|| "Aucun projet actif ou MusicXML fourni.".to_string())?;
        return homr_musicxml::replace_measure_in_musicxml_with_options(
            &xml,
            &part_id,
            measure_number,
            &events,
            attributes.as_ref(),
            sync_adjacent.unwrap_or(true),
        );
    }

    let project_path = Path::new(&path);
    let payload = books::load_project(project_path)?;
    let updated_xml = homr_musicxml::replace_measure_in_musicxml_with_attributes(
        &payload.musicxml,
        &part_id,
        measure_number,
        &events,
        attributes.as_ref(),
    )?;
    books::save_project(project_path, &payload.meta, Some(&updated_xml))?;
    Ok(updated_xml)
}

#[tauri::command]
async fn load_project(state: State<'_, AppState>, path: String) -> Result<ProjectPayload, String> {
    let payload = books::load_project(Path::new(&path))?;
    state
        .audio
        .sync_project_parts(payload.meta.parts.clone(), payload.meta.transposition_semitones)?;
    if let Ok(mut transport) = state.transport.lock() {
        transport.bpm = payload.meta.bpm.clamp(30.0, 220.0);
    }
    Ok(payload)
}

/// Lit un morceau sans l'ouvrir (ni le lecteur ni le tempo ne changent) : outils de l'assistant.
#[tauri::command]
async fn read_project(path: String) -> Result<ProjectPayload, String> {
    tokio::task::spawn_blocking(move || books::load_project(Path::new(&path)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_project(
    state: State<'_, AppState>,
    path: String,
    meta: ProjectMeta,
    musicxml: Option<String>,
) -> Result<(), String> {
    books::save_project(Path::new(&path), &meta, musicxml.as_deref())?;
    state
        .audio
        .sync_project_parts(meta.parts.clone(), meta.transposition_semitones)?;
    Ok(())
}

#[tauri::command]
async fn save_project_as(
    state: State<'_, AppState>,
    src_path: Option<String>,
    dest_path: String,
    meta: ProjectMeta,
    musicxml: Option<String>,
) -> Result<String, String> {
    let src = src_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(Path::new);
    let dest = Path::new(&dest_path);
    books::save_project_as(src, dest, &meta, musicxml.as_deref())?;
    state
        .audio
        .sync_project_parts(meta.parts.clone(), meta.transposition_semitones)?;
    Ok(dest_path)
}

// ============================================================================
// Commandes IPC — Audio temps réel & Mixage
// ============================================================================

#[tauri::command]
fn play_single_note(
    state: State<'_, AppState>,
    part_id: String,
    midi_pitch: u8,
    duration_ms: Option<u32>,
) -> Result<(), String> {
    state
        .audio
        .play_single_note(&part_id, midi_pitch, duration_ms)
}

/// Séquenceur : notes et clics planifiés à l'avance, déclenchés à l'échantillon près par le moteur audio.
#[tauri::command]
fn schedule_playback_events(
    state: State<'_, AppState>,
    events: Vec<PlaybackEvent>,
) -> Result<(), String> {
    state.audio.schedule_events(&events)
}

fn sound_bank_state(app: &AppHandle, state: &AppState) -> Result<sound_banks::SoundBankState, String> {
    let data_dir = app_data_dir(app)?;
    Ok(sound_banks::SoundBankState {
        banks: sound_banks::list_banks(&data_dir),
        active: state.sound_bank.lock().map(|g| g.clone()).unwrap_or(None),
    })
}

fn apply_sound_bank(state: &AppState, file_name: Option<String>, path: Option<PathBuf>) -> Result<(), String> {
    match path {
        Some(p) => state.audio.load_soundfont(p)?,
        None => state.audio.unload_soundfont()?,
    }
    if let Ok(mut current) = state.sound_bank.lock() {
        *current = file_name;
    }
    Ok(())
}

/// Banques de sons disponibles (vraies voix enregistrées) et banque active.
#[tauri::command]
async fn list_sound_banks(app: AppHandle, state: State<'_, AppState>) -> Result<sound_banks::SoundBankState, String> {
    sound_bank_state(&app, &state)
}

/// Choisit la banque de sons (`None` = synthétiseur intégré), mémorisée pour les prochains lancements.
#[tauri::command]
async fn select_sound_bank(
    app: AppHandle,
    state: State<'_, AppState>,
    file_name: Option<String>,
) -> Result<sound_banks::SoundBankState, String> {
    let data_dir = app_data_dir(&app)?;
    let path = sound_banks::choose_bank(&data_dir, file_name.as_deref())?;
    apply_sound_bank(&state, file_name, path)?;
    sound_bank_state(&app, &state)
}

// ---------------------------------------------------------------------------------------------
// Chant de synthèse
// ---------------------------------------------------------------------------------------------

#[tauri::command]
fn singing_status(app: AppHandle) -> Result<singing_app::SingingStatus, String> {
    Ok(singing_app::status(&app_data_dir(&app)?))
}

/// Télécharge et installe les voix manquantes (événements `singing-download`).
#[tauri::command]
async fn singing_download(
    app: AppHandle,
    state: State<'_, AppState>,
    resources: Option<Vec<String>>,
) -> Result<singing_app::SingingStatus, String> {
    let data_dir = app_data_dir(&app)?;
    state.singing_cancel.store(false, Ordering::Relaxed);
    let cancel = Arc::clone(&state.singing_cancel);
    let handle = app.clone();
    singing_app::download_missing(&data_dir, resources, cancel, move |evt| {
        let _ = handle.emit("singing-download", evt);
    })
    .await
}

#[tauri::command]
fn singing_cancel(state: State<'_, AppState>) {
    state.singing_cancel.store(true, Ordering::Relaxed);
}

/// Génère les pistes chantées de la partition (événements `singing-progress`) puis les charge
/// dans le moteur audio pour le mixage en temps réel.
#[tauri::command]
async fn singing_generate(
    app: AppHandle,
    state: State<'_, AppState>,
    request: singing_app::SingingRequest,
) -> Result<singing_app::SingingManifest, String> {
    let data_dir = app_data_dir(&app)?;
    state.singing_cancel.store(false, Ordering::Relaxed);
    let cancel = Arc::clone(&state.singing_cancel);
    let handle = app.clone();
    let dd = data_dir.clone();
    let manifest = tokio::task::spawn_blocking(move || {
        singing_app::generate(&dd, &request, &cancel, |p| {
            let _ = handle.emit("singing-progress", p);
        })
    })
    .await
    .map_err(|e| format!("Génération interrompue : {e}"))??;
    let tracks = singing_app::load_render_tracks(&data_dir, &manifest)?;
    state.audio.load_voices(tracks, manifest.sample_rate)?;
    Ok(manifest)
}

/// Charge la génération existante de cette partition (s'il y en a une) dans le moteur audio.
#[tauri::command]
async fn singing_load(
    app: AppHandle,
    state: State<'_, AppState>,
    musicxml: String,
) -> Result<Option<singing_app::SingingManifest>, String> {
    let data_dir = app_data_dir(&app)?;
    let dd = data_dir.clone();
    let found = tokio::task::spawn_blocking(move || {
        singing_app::find_render(&dd, &musicxml).map(|m| singing_app::load_render_tracks(&dd, &m).map(|t| (m, t)))
    })
    .await
    .map_err(|e| e.to_string())?;
    match found {
        Some(Ok((manifest, tracks))) => {
            state.audio.load_voices(tracks, manifest.sample_rate)?;
            Ok(Some(manifest))
        }
        Some(Err(e)) => Err(e),
        None => {
            state.audio.unload_voices()?;
            Ok(None)
        }
    }
}

// ============================================================================
// Commandes IPC — Assistant (connecteur Claude)
// ============================================================================

/// Résultat d'un outil de l'assistant exécuté par l'interface (contenu MCP).
#[tauri::command]
fn assistant_tool_result(
    bridge: State<'_, Arc<assistant_bridge::AssistantBridge>>,
    id: u64,
    result: serde_json::Value,
) {
    bridge.resolve(id, result);
}

#[tauri::command]
async fn claude_desktop_status() -> Result<claude_desktop::ClaudeDesktopStatus, String> {
    tokio::task::spawn_blocking(claude_desktop::status).await.map_err(|e| e.to_string())
}

/// Inscrit le connecteur dans Claude Desktop (redémarré s'il était ouvert).
#[tauri::command]
async fn claude_desktop_connect() -> Result<claude_desktop::ClaudeDesktopStatus, String> {
    tokio::task::spawn_blocking(claude_desktop::connect).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn claude_desktop_disconnect() -> Result<claude_desktop::ClaudeDesktopStatus, String> {
    tokio::task::spawn_blocking(claude_desktop::disconnect).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn claude_desktop_open() -> Result<(), String> {
    tokio::task::spawn_blocking(claude_desktop::open_claude).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn singing_unload(state: State<'_, AppState>) -> Result<(), String> {
    state.audio.unload_voices()
}

/// Ajoute une banque `.sf2` choisie par le musicien et l'active.
#[tauri::command]
async fn import_sound_bank(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<sound_banks::SoundBankState, String> {
    let data_dir = app_data_dir(&app)?;
    let file_name = sound_banks::import_bank(&data_dir, Path::new(&path))?;
    let bank_path = sound_banks::choose_bank(&data_dir, Some(&file_name))?;
    apply_sound_bank(&state, Some(file_name), bank_path)?;
    sound_bank_state(&app, &state)
}

#[tauri::command]
fn clear_scheduled_playback(state: State<'_, AppState>) -> Result<(), String> {
    state.audio.clear_scheduled()
}

#[tauri::command]
fn play_starting_chord(
    state: State<'_, AppState>,
    notes: Vec<StartingChordNote>,
    duration_ms: Option<u32>,
) -> Result<(), String> {
    state.audio.play_starting_chord(&notes, duration_ms)
}

#[tauri::command]
fn stop_note(state: State<'_, AppState>, part_id: String, midi_pitch: u8) -> Result<(), String> {
    state.audio.stop_note(&part_id, midi_pitch)
}

#[tauri::command]
fn stop_all_notes(state: State<'_, AppState>, immediate: Option<bool>) -> Result<(), String> {
    state.audio.stop_all_notes(immediate.unwrap_or(false))
}

#[tauri::command]
fn transport_control(
    state: State<'_, AppState>,
    action: TransportAction,
) -> Result<TransportState, String> {
    let mut transport = state
        .transport
        .lock()
        .map_err(|_| "Verrou transport corrompu".to_string())?;

    match action {
        TransportAction::Play => {
            transport.is_playing = true;
        }
        TransportAction::Pause => {
            transport.is_playing = false;
            state.audio.stop_all_notes(false)?;
        }
        TransportAction::Stop => {
            transport.is_playing = false;
            transport.current_beat = 0.0;
            state.audio.stop_all_notes(false)?;
        }
        TransportAction::SeekBeat { beat } => {
            transport.current_beat = beat.max(0.0);
        }
        TransportAction::SetLoop {
            start_beat,
            end_beat,
        } => {
            transport.loop_start_beat = start_beat;
            transport.loop_end_beat = end_beat;
        }
    }

    Ok(transport.clone())
}

#[tauri::command]
fn sync_parts(
    state: State<'_, AppState>,
    parts: Vec<PartConfig>,
    transposition_semitones: i8,
) -> Result<(), String> {
    state
        .audio
        .sync_project_parts(parts, transposition_semitones.clamp(-12, 12))
}

#[tauri::command]
fn set_mix(
    state: State<'_, AppState>,
    part_id: String,
    mode: MixMode,
    octave_offset: i8,
    gm_program: Option<u8>,
    volume: Option<f32>,
) -> Result<(), String> {
    state
        .audio
        .set_mix(&part_id, mode, octave_offset, gm_program, volume)
}

#[tauri::command]
fn set_bpm(state: State<'_, AppState>, bpm: f32) -> Result<f32, String> {
    let clamped = bpm.clamp(30.0, 220.0);
    let mut transport = state
        .transport
        .lock()
        .map_err(|_| "Verrou transport corrompu".to_string())?;
    transport.bpm = clamped;
    Ok(clamped)
}

#[tauri::command]
fn set_transposition(state: State<'_, AppState>, semitones: i8) -> Result<(), String> {
    state.audio.set_transposition(semitones.clamp(-12, 12))
}

// ============================================================================
// Commandes IPC — Books & .choralbook
// ============================================================================

#[tauri::command]
async fn list_books(app: AppHandle) -> Result<Vec<BookPayload>, String> {
    let data_dir = app_data_dir(&app)?;
    books::list_books(&data_dir)
}

#[tauri::command]
async fn save_book(app: AppHandle, book: BookPayload) -> Result<(), String> {
    let data_dir = app_data_dir(&app)?;
    books::save_book(&data_dir, &book)
}

#[tauri::command]
async fn export_choralbook(app: AppHandle, book_id: String, dest_path: String) -> Result<(), String> {
    let data_dir = app_data_dir(&app)?;
    books::export_choralbook(&data_dir, &book_id, Path::new(&dest_path))
}

#[tauri::command]
async fn import_choralbook(app: AppHandle, src_path: String) -> Result<BookSummary, String> {
    let data_dir = app_data_dir(&app)?;
    books::import_choralbook(&data_dir, Path::new(&src_path))
}

// ============================================================================
// Commandes IPC — Google Drive (optionnel)
// ============================================================================

#[tauri::command]
async fn gdrive_connect(state: State<'_, AppState>) -> Result<(), String> {
    state.gdrive.connect().await
}

#[tauri::command]
async fn gdrive_disconnect(state: State<'_, AppState>) -> Result<(), String> {
    state.gdrive.disconnect().await
}

#[tauri::command]
async fn gdrive_list_folder(
    state: State<'_, AppState>,
    folder_id: Option<String>,
) -> Result<Vec<DriveFileItem>, String> {
    state.gdrive.list_folder(folder_id.as_deref()).await
}

#[tauri::command]
async fn gdrive_download_file(
    app: AppHandle,
    state: State<'_, AppState>,
    file_id: String,
    dest_name: String,
) -> Result<String, String> {
    let data_dir = app_data_dir(&app)?;
    state
        .gdrive
        .download_file(&file_id, &dest_name, &data_dir)
        .await
}

#[tauri::command]
async fn gdrive_push_book(
    app: AppHandle,
    state: State<'_, AppState>,
    book_id: String,
    folder_id: Option<String>,
) -> Result<DriveFileItem, String> {
    let data_dir = app_data_dir(&app)?;
    state
        .gdrive
        .push_book(&book_id, folder_id.as_deref(), &data_dir)
        .await
}

#[tauri::command]
async fn gdrive_share_book(
    state: State<'_, AppState>,
    file_id: String,
    role: DriveRole,
    email: Option<String>,
) -> Result<String, String> {
    state
        .gdrive
        .share_book(&file_id, role, email.as_deref())
        .await
}

/// Des modifications d'un Book ne sont pas encore écrites dans son fichier : la fermeture de la
/// fenêtre et « Quitter » passent alors par la fenêtre « Enregistrer / Ignorer » de l'interface.
static UNSAVED_CHANGES: AtomicBool = AtomicBool::new(false);
static QUIT_CONFIRMED: AtomicBool = AtomicBool::new(false);

/// Date de dernière modification d'un fichier (millisecondes depuis 1970), `None` s'il est absent.
#[tauri::command]
async fn file_modified_ms(path: String) -> Option<u64> {
    let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
    modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
}

#[tauri::command]
fn set_unsaved_changes(unsaved: bool) {
    UNSAVED_CHANGES.store(unsaved, Ordering::SeqCst);
}

/// Quitte après la réponse du musicien (enregistré ou ignoré).
#[tauri::command]
fn quit_app(app: AppHandle) {
    QUIT_CONFIRMED.store(true, Ordering::SeqCst);
    app.exit(0);
}

fn quit_needs_confirmation() -> bool {
    UNSAVED_CHANGES.load(Ordering::SeqCst) && !QUIT_CONFIRMED.load(Ordering::SeqCst)
}

/// Sous-menu « Ouvrir récent » et la liste des Books qu'il propose.
#[cfg(desktop)]
struct RecentMenu {
    submenu: Mutex<Option<tauri::menu::Submenu<tauri::Wry>>>,
    paths: Mutex<Vec<String>>,
}

#[cfg(desktop)]
fn fill_recent_menu<M: tauri::Manager<tauri::Wry>>(
    manager: &M,
    submenu: &tauri::menu::Submenu<tauri::Wry>,
    paths: &[String],
) -> tauri::Result<()> {
    use tauri::menu::{MenuItem, PredefinedMenuItem};
    while submenu.remove_at(0)?.is_some() {}
    if paths.is_empty() {
        submenu.append(&MenuItem::new(manager, "Aucun fichier récent", false, None::<&str>)?)?;
        return Ok(());
    }
    for (index, path) in paths.iter().enumerate() {
        let name = std::path::Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(path);
        submenu.append(&MenuItem::with_id(
            manager,
            format!("recent:{index}"),
            name,
            true,
            None::<&str>,
        )?)?;
    }
    submenu.append(&PredefinedMenuItem::separator(manager)?)?;
    submenu.append(&MenuItem::with_id(
        manager,
        "recent-clear",
        "Effacer la liste",
        true,
        None::<&str>,
    )?)?;
    Ok(())
}

/// Met à jour le sous-menu « Ouvrir récent » (chemins des Books, du plus récent au plus ancien).
#[tauri::command]
async fn set_recent_documents(app: AppHandle, paths: Vec<String>) -> Result<(), String> {
    #[cfg(desktop)]
    {
        if let Some(recent) = app.try_state::<RecentMenu>() {
            *recent.paths.lock().map_err(|e| e.to_string())? = paths.clone();
            if let Some(submenu) = recent.submenu.lock().map_err(|e| e.to_string())?.as_ref() {
                fill_recent_menu(&app, submenu, &paths).map_err(|e| e.to_string())?;
            }
        }
    }
    #[cfg(not(desktop))]
    let _ = (app, paths);
    Ok(())
}

#[cfg(desktop)]
fn build_desktop_menu(app: &tauri::App) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};

    let new_book_item = MenuItem::with_id(
        app,
        "new-book",
        "Nouveau Book…",
        true,
        Some("CmdOrCtrl+N"),
    )?;
    let open_item = MenuItem::with_id(app, "open", "Ouvrir…", true, Some("CmdOrCtrl+O"))?;
    let recent_menu = Submenu::with_id(app, "recent", "Ouvrir récent", true)?;
    fill_recent_menu(app.handle(), &recent_menu, &[])?;
    app.manage(RecentMenu {
        submenu: Mutex::new(Some(recent_menu.clone())),
        paths: Mutex::new(Vec::new()),
    });
    let import_pdf_item = MenuItem::with_id(
        app,
        "import-pdf",
        "Importer un PDF…",
        true,
        Some("CmdOrCtrl+I"),
    )?;
    let save_item = MenuItem::with_id(app, "save", "Enregistrer", true, Some("CmdOrCtrl+S"))?;
    let save_as_item = MenuItem::with_id(
        app,
        "save-as",
        "Enregistrer sous…",
        true,
        Some("CmdOrCtrl+Shift+S"),
    )?;
    let export_score_item = MenuItem::with_id(
        app,
        "export-score",
        "Exporter la partition…",
        true,
        None::<&str>,
    )?;

    let file_menu = Submenu::with_items(
        app,
        "Fichier",
        true,
        &[
            &new_book_item,
            &open_item,
            &recent_menu,
            &PredefinedMenuItem::separator(app)?,
            &import_pdf_item,
            &PredefinedMenuItem::separator(app)?,
            &save_item,
            &save_as_item,
            &export_score_item,
        ],
    )?;

    let book_props_item = MenuItem::with_id(
        app,
        "book-properties",
        "Propriétés du Book…",
        true,
        Some("CmdOrCtrl+,"),
    )?;

    let book_menu = Submenu::with_items(app, "Book", true, &[&book_props_item])?;

    let edit_menu = Submenu::with_items(
        app,
        "Édition",
        true,
        &[
            &PredefinedMenuItem::undo(app, Some("Annuler"))?,
            &PredefinedMenuItem::redo(app, Some("Rétablir"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, Some("Couper"))?,
            &PredefinedMenuItem::copy(app, Some("Copier"))?,
            &PredefinedMenuItem::paste(app, Some("Coller"))?,
            &PredefinedMenuItem::select_all(app, Some("Tout sélectionner"))?,
        ],
    )?;

    let play_pause_item = MenuItem::with_id(
        app,
        "play-pause",
        "Lecture / Pause",
        true,
        None::<&str>,
    )?;
    let restart_item = MenuItem::with_id(
        app,
        "restart",
        "Revenir au début",
        true,
        None::<&str>,
    )?;
    let chord_item = MenuItem::with_id(
        app,
        "starting-chord",
        "Jouer l'accord de départ",
        true,
        None::<&str>,
    )?;

    let playback_menu = Submenu::with_items(
        app,
        "Lecture",
        true,
        &[&play_pause_item, &restart_item, &chord_item],
    )?;

    let window_menu = Submenu::with_items(
        app,
        "Fenêtre",
        true,
        &[
            &PredefinedMenuItem::minimize(app, Some("Réduire"))?,
            &PredefinedMenuItem::maximize(app, Some("Agrandir"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, Some("Fermer"))?,
        ],
    )?;

    #[cfg(target_os = "macos")]
    {
        let prefs_item =
            MenuItem::with_id(app, "preferences", "Préférences…", true, Some("CmdOrCtrl+,"))?;
        let updates_item =
            MenuItem::with_id(app, "check-updates", "Rechercher des mises à jour…", true, None::<&str>)?;
        let app_menu = Submenu::with_items(
            app,
            "What's The Part!",
            true,
            &[
                &PredefinedMenuItem::about(app, Some("À propos de What's The Part!"), None)?,
                &updates_item,
                &PredefinedMenuItem::separator(app)?,
                &prefs_item,
                &book_props_item,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::services(app, Some("Services"))?,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::hide(app, Some("Masquer What's The Part!"))?,
                &PredefinedMenuItem::hide_others(app, Some("Masquer les autres"))?,
                &PredefinedMenuItem::show_all(app, Some("Tout afficher"))?,
                &PredefinedMenuItem::separator(app)?,
                &MenuItem::with_id(app, "quit", "Quitter What's The Part!", true, Some("CmdOrCtrl+Q"))?,
            ],
        )?;
        Menu::with_items(
            app,
            &[
                &app_menu,
                &file_menu,
                &book_menu,
                &edit_menu,
                &playback_menu,
                &window_menu,
            ],
        )
    }

    #[cfg(not(target_os = "macos"))]
    {
        let help_menu = Submenu::with_items(
            app,
            "Aide",
            true,
            &[&MenuItem::with_id(app, "check-updates", "Rechercher des mises à jour…", true, None::<&str>)?],
        )?;
        Menu::with_items(
            app,
            &[
                &file_menu,
                &book_menu,
                &edit_menu,
                &playback_menu,
                &window_menu,
                &help_menu,
            ],
        )
    }
}

// ============================================================================
// Point d'entrée commun Desktop (macOS / Windows) + Mobile (Android)
// ============================================================================

#[cfg(target_os = "macos")]
fn set_macos_dock_icon() {
    use objc2::AnyThread;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{MainThreadMarker, NSData};

    const ICON_PNG: &[u8] = include_bytes!("../icons/icon.png");
    if let Some(mtm) = MainThreadMarker::new() {
        let data = NSData::with_bytes(ICON_PNG);
        if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
            let app = NSApplication::sharedApplication(mtm);
            unsafe {
                app.setApplicationIconImage(Some(&image));
            }
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .manage(AppState::new())
        .manage(Arc::new(assistant_bridge::AssistantBridge::default()))
        .setup(|app| {
            #[cfg(target_os = "macos")]
            set_macos_dock_icon();

            app_update::register(app.handle())?;

            #[cfg(desktop)]
            {
                if let (Some(win), Some(icon)) = (
                    app.get_webview_window("main"),
                    app.default_window_icon(),
                ) {
                    let _ = win.set_icon(icon.clone());
                }
                if let Ok(menu) = build_desktop_menu(app) {
                    let _ = app.set_menu(menu);
                }
                // Connecteur Claude : pont local vers la partition ouverte.
                let bridge = Arc::clone(app.state::<Arc<assistant_bridge::AssistantBridge>>().inner());
                assistant_bridge::start(app.handle().clone(), bridge);
            }
            // Banque de sons choisie par le musicien (dossier soundfont/ des données de l'application).
            if let Ok(data_dir) = app.path().app_data_dir() {
                let state = app.state::<AppState>();
                let has_choice = data_dir.join("audio_settings.json").is_file();
                match sound_banks::startup_bank(&data_dir) {
                    Some((name, path)) => {
                        let _ = apply_sound_bank(&state, Some(name), Some(path));
                        return Ok(());
                    }
                    // Synthétiseur intégré choisi explicitement.
                    None if has_choice => return Ok(()),
                    None => {}
                }
            }
            // Sinon : recherche automatique d'un SoundFont .sf2 (ressources ou dossier dev).
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Ok(resource_dir) = app.path().resource_dir() {
                candidates.push(resource_dir.join("resources").join("soundfont"));
                candidates.push(resource_dir.join("soundfont"));
            }
            if let Ok(data_dir) = app.path().app_data_dir() {
                candidates.push(data_dir.join("soundfont"));
            }
            #[cfg(debug_assertions)]
            {
                candidates.push(
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("resources")
                        .join("soundfont"),
                );
            }
            for dir in candidates {
                if let Some(sf2_path) = find_first_soundfont(&dir) {
                    let state = app.state::<AppState>();
                    let _ = state.audio.load_soundfont(sf2_path);
                    break;
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if quit_needs_confirmation() {
                    api.prevent_close();
                    let _ = window.emit("app-quit-requested", ());
                }
            }
        })
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            if id == "quit" {
                if quit_needs_confirmation() {
                    let _ = app.emit("app-quit-requested", ());
                } else {
                    app.exit(0);
                }
                return;
            }
            if matches!(
                id,
                "open"
                    | "import-pdf"
                    | "save"
                    | "save-as"
                    | "export-score"
                    | "recent-clear"
                    | "book-properties"
                    | "new-book"
                    | "preferences"
                    | "play-pause"
                    | "restart"
                    | "starting-chord"
                    | "check-updates"
            ) {
                let _ = app.emit("menu-action", id);
            } else if let Some(index) = id.strip_prefix("recent:") {
                #[cfg(desktop)]
                if let (Ok(index), Some(recent)) =
                    (index.parse::<usize>(), app.try_state::<RecentMenu>())
                {
                    let path = recent.paths.lock().ok().and_then(|p| p.get(index).cloned());
                    if let Some(path) = path {
                        let _ = app.emit("menu-open-recent", path);
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            omr_get_status,
            omr_set_settings,
            omr_download_models,
            import_pdf,
            set_recent_documents,
            set_unsaved_changes,
            file_modified_ms,
            quit_app,
            get_project_source_pdf_pages,
            get_project_measure_map,
            omr_reanalyze_measure,
            replace_measure_in_project,
            load_project,
            read_project,
            save_project,
            save_project_as,
            play_single_note,
            play_starting_chord,
            stop_note,
            stop_all_notes,
            schedule_playback_events,
            clear_scheduled_playback,
            list_sound_banks,
            select_sound_bank,
            import_sound_bank,
            app_update::app_update_check,
            app_update::app_update_install,
            singing_status,
            singing_download,
            singing_cancel,
            singing_generate,
            singing_load,
            singing_unload,
            assistant_tool_result,
            claude_desktop_status,
            claude_desktop_connect,
            claude_desktop_disconnect,
            claude_desktop_open,
            transport_control,
            sync_parts,
            set_mix,
            set_bpm,
            set_transposition,
            list_books,
            save_book,
            export_choralbook,
            import_choralbook,
            gdrive_connect,
            gdrive_disconnect,
            gdrive_list_folder,
            gdrive_download_file,
            gdrive_push_book,
            gdrive_share_book,
        ])
        .run(tauri::generate_context!())
        .expect("Erreur au démarrage de What's The Part!");
}
