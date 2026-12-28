import type {
  AppMenuAction,
  BookPayload,
  BookSummary,
  DriveFileItem,
  DriveRole,
  EditableMeasureEvent,
  MeasureAttributeOverride,
  MixMode,
  OmrHardwareMode,
  OmrImportResult,
  OmrMeasureMap,
  OmrModelDownloadEvent,
  OmrModelProfile,
  OmrProgressEvent,
  OmrReanalyzeMeasureResult,
  OmrReanalyzeOptions,
  OmrStatus,
  PartConfig,
  PlatformCapabilities,
  PlaybackEvent,
  SingingDownloadEvent,
  SingingManifest,
  SingingProgress,
  SingingRequest,
  SingingStatus,
  AppUpdateStatus,
  AssistantToolCall,
  ClaudeDesktopStatus,
  AppUpdateProgress,
  SoundBankState,
  ProjectMeta,
  ProjectPayload,
  SourcePdfPagePreview,
  StartingChordNote,
  TransportAction,
  TransportState,
} from "../types/choral";
import { TauriAdapter } from "./tauriAdapter";
import { WebAdapter } from "./webAdapter";

/** Réglages d'écriture d'une mesure. */
export interface ReplaceMeasureOptions {
  /**
   * Faux : les mesures voisines ne sont pas retouchées (liaisons à cheval sur la barre). Utile
   * quand on écrit soi-même les deux bouts d'une liaison qui traverse plusieurs mesures.
   */
  syncAdjacent?: boolean;
}

export interface PlatformAdapter {
  readonly capabilities: PlatformCapabilities;

  // Projets & OMR portable
  omrGetStatus(): Promise<OmrStatus>;
  omrSetSettings(
    modelProfile: OmrModelProfile,
    hardwareMode: OmrHardwareMode,
    curvedScanMode?: boolean,
  ): Promise<OmrStatus>;
  omrDownloadModels(): Promise<OmrStatus>;
  onOmrModelDownload(
    listener: (event: OmrModelDownloadEvent) => void,
  ): Promise<() => void>;
  importPdf(path: string): Promise<OmrImportResult>;
  getProjectSourcePdfPages(
    path: string,
    showGuides?: boolean,
  ): Promise<SourcePdfPagePreview[]>;
  getProjectMeasureMap(path: string): Promise<OmrMeasureMap | null>;
  omrReanalyzeMeasure(
    path: string,
    partId: string,
    measureNumber: number,
    options?: OmrReanalyzeOptions,
    musicxmlFallback?: string,
  ): Promise<OmrReanalyzeMeasureResult>;
  replaceMeasureInProject(
    path: string,
    partId: string,
    measureNumber: number,
    events: EditableMeasureEvent[],
    attributes?: MeasureAttributeOverride | null,
    musicxmlFallback?: string,
    options?: ReplaceMeasureOptions,
  ): Promise<string>;
  onOmrProgress(
    listener: (event: OmrProgressEvent) => void,
  ): Promise<() => void>;
  loadProject(path: string): Promise<ProjectPayload>;
  /** Lit un morceau sans l'ouvrir : le lecteur, les pupitres et le tempo ne changent pas. */
  readProject(path: string): Promise<ProjectPayload>;
  saveProject(
    path: string,
    meta: ProjectMeta,
    musicxml?: string | null,
  ): Promise<void>;
  saveProjectAs(
    srcPath: string | null,
    destPath: string,
    meta: ProjectMeta,
    musicxml?: string | null,
  ): Promise<string>;
  onMenuAction(listener: (action: AppMenuAction) => void): Promise<() => void>;
  /** Fichier > Ouvrir récent : liste affichée et choix d'un fichier. */
  setRecentDocuments(paths: string[]): Promise<void>;
  onOpenRecent(listener: (path: string) => void): Promise<() => void>;
  /** Modifications non enregistrées : la fermeture demande alors confirmation à l'interface. */
  setUnsavedChanges(unsaved: boolean): Promise<void>;
  /** Date de dernière modification d'un fichier (ms), `null` si inconnue (version web). */
  fileModifiedAt(path: string): Promise<number | null>;
  onQuitRequested(listener: () => void): Promise<() => void>;
  quitApp(): Promise<void>;

  // Audio temps réel & mixage par pupitre
  syncParts(parts: PartConfig[], transpositionSemitones: number): Promise<void>;
  playSingleNote(
    partId: string,
    midiPitch: number,
    durationMs?: number,
  ): Promise<void>;
  playStartingChord(
    notes: StartingChordNote[],
    durationMs?: number,
  ): Promise<void>;
  stopNote(partId: string, midiPitch: number): Promise<void>;
  stopAllNotes(immediate?: boolean): Promise<void>;
  /** Planifie des notes / clics à l'avance sur l'horloge audio (séquenceur, métronome, décompte). */
  schedulePlaybackEvents(events: PlaybackEvent[]): Promise<void>;
  /** Annule les événements planifiés non encore joués (les notes en cours continuent). */
  clearScheduledPlayback(): Promise<void>;
  /** Banques de sons disponibles (`null` si la plateforme ne les prend pas en charge). */
  listSoundBanks(): Promise<SoundBankState | null>;
  /** Choisit la banque de sons (`null` = synthétiseur intégré). */
  selectSoundBank(fileName: string | null): Promise<SoundBankState | null>;
  /** Ajoute une banque `.sf2` (chemin local) et l'active. */
  importSoundBank(path: string): Promise<SoundBankState | null>;

  // Mise à jour automatique de l'application (bureau)
  /** Version installée et nouvelle version disponible (`update = null` si à jour). */
  appUpdateCheck(): Promise<AppUpdateStatus>;
  /** Télécharge et installe la nouvelle version, puis relance l'application. */
  appUpdateInstall(): Promise<void>;
  onAppUpdateProgress(listener: (event: AppUpdateProgress) => void): Promise<() => void>;

  // Chant de synthèse (pistes chantées par pupitre, mixées en temps réel)
  /** Voix installées / à télécharger (`null` si la plateforme ne chante pas). */
  singingStatus(): Promise<SingingStatus | null>;
  /** Télécharge les ressources manquantes (toutes, ou seulement `resources`). */
  singingDownload(resources?: string[]): Promise<SingingStatus>;
  onSingingDownload(listener: (event: SingingDownloadEvent) => void): Promise<() => void>;
  /** Annule le téléchargement ou la génération en cours. */
  singingCancel(): Promise<void>;
  /** Génère les pistes chantées puis les charge pour la lecture. */
  singingGenerate(request: SingingRequest): Promise<SingingManifest>;
  onSingingProgress(listener: (event: SingingProgress) => void): Promise<() => void>;
  /** Charge les pistes déjà générées pour cette partition (`null` s'il n'y en a pas). */
  singingLoad(musicxml: string): Promise<SingingManifest | null>;
  singingUnload(): Promise<void>;
  transportControl(action: TransportAction): Promise<TransportState>;
  setMix(
    partId: string,
    mode: MixMode,
    octaveOffset: number,
    gmProgram?: number,
    volume?: number,
  ): Promise<void>;
  setBpm(bpm: number): Promise<number>;
  setTransposition(semitones: number): Promise<void>;

  // Assistant Claude (connecteur Claude Desktop)
  /** Appels d'outils de Claude à exécuter sur la partition ouverte. */
  onAssistantToolCall(listener: (call: AssistantToolCall) => void): Promise<() => void>;
  /** Renvoie le résultat (contenu MCP) de l'appel `id`. */
  assistantToolResult(id: number, result: unknown): Promise<void>;
  /** État du raccordement à Claude Desktop (`null` si la plateforme ne le permet pas). */
  claudeDesktopStatus(): Promise<ClaudeDesktopStatus | null>;
  /** Raccorde l'application à Claude Desktop (redémarré s'il est ouvert). */
  claudeDesktopConnect(): Promise<ClaudeDesktopStatus>;
  claudeDesktopDisconnect(): Promise<ClaudeDesktopStatus>;
  /** Ouvre Claude Desktop. */
  claudeDesktopOpen(): Promise<void>;

  // Books & .choralbook
  listBooks(): Promise<BookPayload[]>;
  saveBook(book: BookPayload): Promise<void>;
  exportChoralbook(bookId: string, destPath?: string): Promise<void>;
  importChoralbook(source: string | File): Promise<BookSummary>;

  // Google Drive (optionnel)
  gdriveConnect(): Promise<void>;
  gdriveDisconnect(): Promise<void>;
  gdriveListFolder(folderId?: string): Promise<DriveFileItem[]>;
  gdriveDownloadFile(fileId: string, destName: string): Promise<string>;
  gdrivePushBook(bookId: string, folderId?: string): Promise<DriveFileItem>;
  gdriveShareBook(
    fileId: string,
    role: DriveRole,
    email?: string,
  ): Promise<string>;
}

export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in (window as unknown as Record<string, unknown>)
  );
}

let cachedAdapter: PlatformAdapter | null = null;

export function getPlatformAdapter(): PlatformAdapter {
  if (!cachedAdapter) {
    cachedAdapter = isTauriRuntime() ? new TauriAdapter() : new WebAdapter();
  }
  return cachedAdapter;
}
