export type MixMode = "solo" | "focus" | "normal" | "mute";

export type TouchMode = "ear" | "follow";

export type DriveRole = "reader" | "writer";

export interface PartConfig {
  part_id: string;
  label: string;
  midi_channel: number;
  gm_program: number;
  octave_offset: number;
  mix_mode: MixMode;
  /** Volume individuel de la voix (`0.0` à `1.0`, défaut `1.0`) */
  volume?: number;
}

export interface ProjectMeta {
  schema_version: number;
  title: string;
  bpm: number;
  transposition_semitones: number;
  parts: PartConfig[];
}

export interface ProjectPayload {
  path: string;
  meta: ProjectMeta;
  musicxml: string;
}

export interface ScoreSummary {
  score_id: string;
  title: string;
  file_path: string;
  part_count: number;
  bpm: number;
}

export interface NoteEntry {
  id: string;
  partId: string;
  measureNumber: number;
  /** Position absolue en noires depuis le début de la partition */
  beatPosition: number;
  durationBeats: number;
  /** Durée audio cumulée en noires (inclut toutes les notes liées suivantes via `<tie>`) */
  soundDurationBeats?: number;
  /** Hauteur MIDI avant décalage d'octave et transposition globale */
  midiPitch: number;
  /** True si cette note prolonge la précédente via un `<tie type="stop"/>` (pas de nouvelle attaque audio) */
  isTiedContinuation?: boolean;
  /** True si la note est sous une liaison de phrasé et n'en est pas la dernière : elle s'enchaîne sans silence avec la suivante. */
  legato?: boolean;
}

export interface MeasureEntry {
  measureNumber: number;
  elementId: string | null;
  pageIndex: number;
  startBeat: number;
  endBeat: number;
}

export interface BookItem {
  score_id: string;
  file_path: string;
  order: number;
  custom_label?: string | null;
  note?: string | null;
  override_bpm?: number | null;
  override_transposition?: number | null;
  /** Repères nommés ajoutés par le musicien. */
  markers?: ScoreMarker[];
  /** Morceau verrouillé : ni modification de la partition, ni retrait du Book. */
  locked?: boolean;
}

export interface ScoreMarker {
  label: string;
  /** Numéro de mesure (1-based, ordre d'affichage de la partition). */
  measure: number;
}

export interface BookPayload {
  schema_version: number;
  book_id: string;
  title: string;
  description?: string | null;
  choir_name?: string | null;
  season?: string | null;
  updated_at: string;
  items: BookItem[];
  /** Fichier `.choralbook` auquel ce Book est enregistré (Fichier > Enregistrer). */
  document_path?: string | null;
}

export type AppMenuAction =
  | "open"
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
  | "check-updates";

/** Nouvelle version de l'application proposée par la mise à jour automatique. */
export interface AppUpdateInfo {
  version: string;
  current_version: string;
  /** Nouveautés de la version. */
  notes: string | null;
}

export interface AppUpdateStatus {
  /** Mises à jour automatiques prévues dans cette version de l'application. */
  enabled: boolean;
  current_version: string;
  update: AppUpdateInfo | null;
}

export interface AppUpdateProgress {
  downloaded: number;
  total: number | null;
}

export interface BookSummary {
  book_id: string;
  title: string;
  item_count: number;
  updated_at: string;
}

export interface StartingChordNote {
  part_id: string;
  midi_pitch: number;
}

export type TransportAction =
  | { type: "play" }
  | { type: "pause" }
  | { type: "stop" }
  | { type: "seek_beat"; beat: number }
  | { type: "set_loop"; start_beat: number | null; end_beat: number | null };

export interface TransportState {
  is_playing: boolean;
  bpm: number;
  current_beat: number;
  loop_start_beat: number | null;
  loop_end_beat: number | null;
}

export interface DriveFileItem {
  id: string;
  name: string;
  mime_type: string;
  modified_time?: string | null;
  size?: number | null;
}

export interface PlatformCapabilities {
  runtime: "tauri" | "web";
  supportsLocalOmr: boolean;
  supportsNativeAudio: boolean;
  supportsFileSystemPaths: boolean;
  /** Chant de synthèse avec les paroles (application de bureau). */
  supportsSinging: boolean;
  /** Connecteur Claude Desktop : Claude agit sur la partition ouverte (application de bureau). */
  supportsAssistantConnector: boolean;
}

/** Raccordement de l'application à Claude Desktop. */
export interface ClaudeDesktopStatus {
  /** Raccordement possible sur ce système (macOS, Windows). */
  supported: boolean;
  claude_installed: boolean;
  claude_running: boolean;
  /** Claude Desktop utilise cette application comme connecteur. */
  connected: boolean;
  /** Claude Desktop est raccordé à un autre exemplaire de l'application. */
  connected_elsewhere: boolean;
}

/** Appel d'un outil de l'assistant Claude, reçu du connecteur. */
export interface AssistantToolCall {
  id: number;
  tool: string;
  arguments: unknown;
}

export type OmrBackendKind = "local_onnx" | "remote_server";

export type OmrModelProfile = "compact" | "balanced" | "high_precision";

export type OmrHardwareMode = "auto" | "eco" | "performance";

export interface OmrSettings {
  model_profile: OmrModelProfile;
  hardware_mode: OmrHardwareMode;
  curved_scan_mode: boolean;
}

export interface OmrHardwareInfo {
  cpu_cores: number;
  total_ram_gb: number;
  execution_provider: string;
  recommended_profile: OmrModelProfile;
  planned_workers: number;
  planned_intra_threads: number;
}

export interface OmrModelPresetInfo {
  id: OmrModelProfile;
  label: string;
  tagline: string;
  description: string;
  target_dpi: number;
  estimated_disk_mb: number;
  estimated_ram_mb: number;
  recommended: boolean;
  installed: boolean;
  uses_custom_weights: boolean;
}

export interface OmrModelFileStatus {
  name: string;
  expected_path: string;
  present: boolean;
  size_bytes?: number | null;
}

export interface OmrStatus {
  /** Lecture des paroles sur les partitions scannées installée. */
  lyrics_reader_ready?: boolean;
  rasterizer: string;
  active_backend: OmrBackendKind;
  models_dir: string;
  local_models_ready: boolean;
  models: OmrModelFileStatus[];
  remote_endpoint?: string | null;
  settings: OmrSettings;
  hardware: OmrHardwareInfo;
  available_profiles: OmrModelPresetInfo[];
}

export interface OmrProgressEvent {
  stage: string;
  page: number;
  total_pages: number;
  percent: number;
  message: string;
}

export interface OmrModelDownloadEvent {
  model_name: string;
  file_index: number;
  total_files: number;
  downloaded_bytes: number;
  total_bytes?: number | null;
  percent: number;
  message: string;
}

export interface OmrPageAnalysis {
  page_number: number;
  width: number;
  height: number;
  dpi: number;
  staves_detected: number;
  systems_detected: number;
  preview_data_url: string;
}

export interface OmrImportResult {
  summary: ScoreSummary;
  page_count: number;
  detected_voices: number;
  total_staves: number;
  total_systems: number;
  used_onnx_recognition: boolean;
  pages: OmrPageAnalysis[];
  warnings: string[];
  elapsed_ms?: number;
  workers_used?: number;
  profile_used?: OmrModelProfile;
  lyrics?: LyricsImportSummary;
}

export interface LyricsImportSummary {
  status: "imported" | "scanned" | "none" | string;
  syllables: number;
  parts: number;
  message: string;
}

export interface SourcePdfPagePreview {
  page_number: number;
  width: number;
  height: number;
  staves_detected: number;
  image_data_url: string;
}

export interface OmrMeasureLocation {
  part_id: string;
  measure_number: number;
  page_number: number;
  system_index: number;
  staff_index: number;
  measure_in_staff: number;
  total_measures_in_staff: number;
  x0_norm: number;
  x1_norm: number;
  y_top_norm: number;
  y_bottom_norm: number;
  clef: string;
  key_fifths: number;
  time_beats: number;
  time_beat_type: number;
}

export interface OmrMeasureMap {
  locations: OmrMeasureLocation[];
}

export interface OmrReanalyzeOptions {
  mask_lyrics: boolean;
  faint_scan: boolean;
  heavy_ink: boolean;
  force_monophonic: boolean;
  include_staff_context: boolean;
  reanalyze_attributes: boolean;
  skip_ai?: boolean;
}

export interface MeasureAttributeOverride {
  clef?: string | null;
  key_fifths?: number | null;
  time_beats?: number | null;
  time_beat_type?: number | null;
  apply_key_time_to_all_parts?: boolean;
}

export interface EditableMeasureEvent {
  is_rest: boolean;
  is_chord: boolean;
  step: string;
  alter: number;
  octave: number;
  duration_ticks: number;
  note_type: string;
  dots: number;
  tie_start: boolean;
  tie_stop: boolean;
  /** Liaison de phrasé (entre notes différentes) qui part de / arrive sur cette note. */
  slur_start?: boolean;
  slur_stop?: boolean;
  tuplet_actual?: number | null;
  tuplet_normal?: number | null;
  /** Syllabe (couplet 1) sous forme imprimée : `Glo-` (le mot continue), `a_` (syllabe tenue), `men.`. */
  lyric?: string | null;
}

export interface OmrReanalyzeCandidate {
  id: string;
  label: string;
  strategy: string;
  confidence_pct: number;
  events: EditableMeasureEvent[];
  summary: string;
  detected_clef?: string | null;
  detected_key_fifths?: number | null;
  detected_time_beats?: number | null;
  detected_time_beat_type?: number | null;
}

export interface OmrReanalyzeMeasureResult {
  part_id: string;
  measure_number: number;
  page_number?: number | null;
  clef: string;
  key_fifths: number;
  time_beats: number;
  time_beat_type: number;
  detected_clef?: string | null;
  detected_key_fifths?: number | null;
  detected_time_beats?: number | null;
  detected_time_beat_type?: number | null;
  crop_image_data_url?: string | null;
  current_events: EditableMeasureEvent[];
  candidates: OmrReanalyzeCandidate[];
  elapsed_ms: number;
  warnings: string[];
}

export interface GmTimbreOption {
  program: number;
  label: string;
}

export const CHORAL_TIMBRE_OPTIONS: GmTimbreOption[] = [
  { program: 0, label: "Piano acoustique" },
  { program: 19, label: "Orgue doux" },
  { program: 52, label: "Chœur Aah" },
  { program: 53, label: "Voix Ooh" },
  { program: 48, label: "Cordes" },
];

/** Événement planifié par le séquenceur de lecture (déclenché `delay_ms` après l'envoi). */
export interface PlaybackEvent {
  /** `voice` : pistes chantées (départ à `offset_ms` dans les pistes, pendant `duration_ms` ; 0 = arrêt). */
  kind: "note" | "click" | "voice";
  part_id?: string;
  midi_pitch?: number;
  delay_ms: number;
  duration_ms?: number;
  accent?: boolean;
  /** Niveau sonore d'un clic, ou d'une note jouée avec d'autres du même pupitre (0 à 1). */
  level?: number;
  /** Son du clic. */
  sound?: MetronomeSound;
  /** Position de départ dans les pistes chantées (ms). */
  offset_ms?: number;
  /**
   * Note coulée (liaison de phrasé) : la note n'est pas réattaquée, sa hauteur glisse vers chaque
   * note suivante. `offset_ms` depuis l'attaque, `semitones` par rapport à `midi_pitch`.
   */
  glides?: PlaybackGlide[];
}

export interface PlaybackGlide {
  offset_ms: number;
  semitones: number;
}

/** Banque de sons `.sf2` (vraies voix enregistrées). */
export interface SoundBankInfo {
  file_name: string;
  display_name: string;
  size_bytes: number;
}

export interface SoundBankState {
  banks: SoundBankInfo[];
  /** Banque utilisée (`null` = synthétiseur intégré). */
  active: string | null;
}

/** Sons de métronome : bip électronique, bloc de bois, tic mécanique. */
export type MetronomeSound = "beep" | "wood" | "tick";

/** Voix et dictionnaire nécessaires au chant de synthèse. */
export interface SingingResource {
  id: string;
  label: string;
  size_bytes: number;
  installed: boolean;
}

export interface SingingStatus {
  resources: SingingResource[];
  ready: boolean;
  missing_bytes: number;
}

export interface SingingDownloadEvent {
  resource_id: string;
  label: string;
  phase: "download" | "verify" | "install" | "done";
  downloaded_bytes: number;
  total_bytes: number;
}

export interface SingingPartRequest {
  part_id: string;
  label: string;
  /** Voix choisie (identifiant de `SINGING_VOICES`) ; absente : voix par défaut du pupitre. */
  voice?: string;
  /** Interprétation, de 0 (droit) à 4 (très expressif) ; absente : 2 (naturel). */
  expression?: number;
}

export interface SingingRequest {
  musicxml: string;
  bpm: number;
  transposition: number;
  /** `auto`, `en` ou `fr`. */
  language: string;
  parts: SingingPartRequest[];
  /** Vitesse de génération : `fast` (défaut), `balanced` ou `eco`. */
  speed?: SingingSpeed;
}

export type SingingSpeed = "fast" | "balanced" | "eco";

export interface SingingManifestPart {
  part_id: string;
  label: string;
  voice: string;
  file: string;
}

/** Pistes chantées générées pour une partition (tempo et transposition de génération). */
export interface SingingManifest {
  key: string;
  bpm: number;
  transposition: number;
  language: string;
  sample_rate: number;
  parts: SingingManifestPart[];
}

export interface SingingProgress {
  part_id: string;
  part_label: string;
  voice: string;
  phase: "wait" | "load" | "lyrics" | "singing" | "room" | "level" | "save" | "done";
  done: number;
  total: number;
  overall: number;
  language: string;
}
