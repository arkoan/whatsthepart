import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AssistantToolCall,
  ClaudeDesktopStatus,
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
  PlaybackEvent,
  SingingDownloadEvent,
  SingingManifest,
  SingingProgress,
  SingingRequest,
  SingingStatus,
  AppUpdateStatus,
  AppUpdateProgress,
  SoundBankState,
  PlatformCapabilities,
  ProjectMeta,
  ProjectPayload,
  SourcePdfPagePreview,
  StartingChordNote,
  TransportAction,
  TransportState,
} from "../types/choral";
import type { PlatformAdapter, ReplaceMeasureOptions } from "./PlatformAdapter";

export class TauriAdapter implements PlatformAdapter {
  readonly capabilities: PlatformCapabilities = {
    runtime: "tauri",
    supportsLocalOmr: true,
    supportsNativeAudio: true,
    supportsFileSystemPaths: true,
    supportsSinging: true,
    supportsAssistantConnector: true,
  };

  async omrGetStatus(): Promise<OmrStatus> {
    return invoke<OmrStatus>("omr_get_status");
  }

  async omrSetSettings(
    modelProfile: OmrModelProfile,
    hardwareMode: OmrHardwareMode,
    curvedScanMode?: boolean,
  ): Promise<OmrStatus> {
    return invoke<OmrStatus>("omr_set_settings", {
      modelProfile,
      hardwareMode,
      curvedScanMode: curvedScanMode ?? null,
    });
  }

  async omrDownloadModels(): Promise<OmrStatus> {
    return invoke<OmrStatus>("omr_download_models");
  }

  async onOmrModelDownload(
    listener: (event: OmrModelDownloadEvent) => void,
  ): Promise<() => void> {
    return listen<OmrModelDownloadEvent>("omr-model-download", (evt) => {
      listener(evt.payload);
    });
  }

  async importPdf(path: string): Promise<OmrImportResult> {
    return invoke<OmrImportResult>("import_pdf", { path });
  }

  async getProjectSourcePdfPages(
    path: string,
    showGuides = false,
  ): Promise<SourcePdfPagePreview[]> {
    return invoke<SourcePdfPagePreview[]>("get_project_source_pdf_pages", {
      path,
      showGuides,
    });
  }

  async getProjectMeasureMap(path: string): Promise<OmrMeasureMap | null> {
    return invoke<OmrMeasureMap | null>("get_project_measure_map", { path });
  }

  async omrReanalyzeMeasure(
    path: string,
    partId: string,
    measureNumber: number,
    options?: OmrReanalyzeOptions,
    musicxmlFallback?: string,
  ): Promise<OmrReanalyzeMeasureResult> {
    return invoke<OmrReanalyzeMeasureResult>("omr_reanalyze_measure", {
      path,
      partId,
      measureNumber,
      options: options ?? null,
      musicxmlFallback: musicxmlFallback ?? null,
    });
  }

  async replaceMeasureInProject(
    path: string,
    partId: string,
    measureNumber: number,
    events: EditableMeasureEvent[],
    attributes?: MeasureAttributeOverride | null,
    musicxmlFallback?: string,
    options?: ReplaceMeasureOptions,
  ): Promise<string> {
    return invoke<string>("replace_measure_in_project", {
      path,
      partId,
      measureNumber,
      events,
      attributes: attributes ?? null,
      musicxmlFallback: musicxmlFallback ?? null,
      syncAdjacent: options?.syncAdjacent ?? true,
    });
  }

  async onOmrProgress(
    listener: (event: OmrProgressEvent) => void,
  ): Promise<() => void> {
    return listen<OmrProgressEvent>("omr-progress", (evt) => {
      listener(evt.payload);
    });
  }

  async loadProject(path: string): Promise<ProjectPayload> {
    return invoke<ProjectPayload>("load_project", { path });
  }

  async saveProject(
    path: string,
    meta: ProjectMeta,
    musicxml?: string | null,
  ): Promise<void> {
    await invoke<void>("save_project", {
      path,
      meta,
      musicxml: musicxml ?? null,
    });
  }

  async saveProjectAs(
    srcPath: string | null,
    destPath: string,
    meta: ProjectMeta,
    musicxml?: string | null,
  ): Promise<string> {
    return invoke<string>("save_project_as", {
      srcPath,
      destPath,
      meta,
      musicxml: musicxml ?? null,
    });
  }

  async onMenuAction(
    listener: (action: AppMenuAction) => void,
  ): Promise<() => void> {
    return listen<AppMenuAction>("menu-action", (evt) => {
      listener(evt.payload);
    });
  }

  async readProject(path: string): Promise<ProjectPayload> {
    return invoke<ProjectPayload>("read_project", { path });
  }

  async onAssistantToolCall(
    listener: (call: AssistantToolCall) => void,
  ): Promise<() => void> {
    return listen<AssistantToolCall>("assistant-tool-call", (evt) => listener(evt.payload));
  }

  async assistantToolResult(id: number, result: unknown): Promise<void> {
    await invoke("assistant_tool_result", { id, result });
  }

  async claudeDesktopStatus(): Promise<ClaudeDesktopStatus | null> {
    return invoke<ClaudeDesktopStatus>("claude_desktop_status");
  }

  async claudeDesktopConnect(): Promise<ClaudeDesktopStatus> {
    return invoke<ClaudeDesktopStatus>("claude_desktop_connect");
  }

  async claudeDesktopDisconnect(): Promise<ClaudeDesktopStatus> {
    return invoke<ClaudeDesktopStatus>("claude_desktop_disconnect");
  }

  async claudeDesktopOpen(): Promise<void> {
    await invoke("claude_desktop_open");
  }

  async setRecentDocuments(paths: string[]): Promise<void> {
    await invoke<void>("set_recent_documents", { paths });
  }

  async onOpenRecent(listener: (path: string) => void): Promise<() => void> {
    return listen<string>("menu-open-recent", (evt) => {
      listener(evt.payload);
    });
  }

  async fileModifiedAt(path: string): Promise<number | null> {
    return (await invoke<number | null>("file_modified_ms", { path })) ?? null;
  }

  async setUnsavedChanges(unsaved: boolean): Promise<void> {
    await invoke<void>("set_unsaved_changes", { unsaved });
  }

  async onQuitRequested(listener: () => void): Promise<() => void> {
    return listen("app-quit-requested", () => listener());
  }

  async quitApp(): Promise<void> {
    await invoke<void>("quit_app");
  }

  async syncParts(
    parts: PartConfig[],
    transpositionSemitones: number,
  ): Promise<void> {
    await invoke<void>("sync_parts", {
      parts,
      transpositionSemitones,
    });
  }

  async playSingleNote(
    partId: string,
    midiPitch: number,
    durationMs?: number,
  ): Promise<void> {
    await invoke<void>("play_single_note", {
      partId,
      midiPitch,
      durationMs: durationMs ?? null,
    });
  }

  async playStartingChord(
    notes: StartingChordNote[],
    durationMs?: number,
  ): Promise<void> {
    await invoke<void>("play_starting_chord", {
      notes,
      durationMs: durationMs ?? null,
    });
  }

  async stopNote(partId: string, midiPitch: number): Promise<void> {
    await invoke<void>("stop_note", { partId, midiPitch });
  }

  async stopAllNotes(immediate = false): Promise<void> {
    await invoke<void>("stop_all_notes", { immediate });
  }
  async schedulePlaybackEvents(events: PlaybackEvent[]): Promise<void> {
    if (events.length === 0) return;
    await invoke("schedule_playback_events", { events });
  }

  async clearScheduledPlayback(): Promise<void> {
    await invoke("clear_scheduled_playback");
  }
  async listSoundBanks(): Promise<SoundBankState | null> {
    return invoke<SoundBankState>("list_sound_banks");
  }

  async selectSoundBank(fileName: string | null): Promise<SoundBankState | null> {
    return invoke<SoundBankState>("select_sound_bank", { fileName });
  }

  async importSoundBank(path: string): Promise<SoundBankState | null> {
    return invoke<SoundBankState>("import_sound_bank", { path });
  }

  async appUpdateCheck(): Promise<AppUpdateStatus> {
    return invoke<AppUpdateStatus>("app_update_check");
  }

  async appUpdateInstall(): Promise<void> {
    await invoke("app_update_install");
  }

  async onAppUpdateProgress(listener: (event: AppUpdateProgress) => void): Promise<() => void> {
    return listen<AppUpdateProgress>("app-update-progress", (evt) => listener(evt.payload));
  }

  async singingStatus(): Promise<SingingStatus | null> {
    return invoke<SingingStatus>("singing_status");
  }

  async singingDownload(resources?: string[]): Promise<SingingStatus> {
    return invoke<SingingStatus>("singing_download", { resources: resources ?? null });
  }

  async onSingingDownload(listener: (event: SingingDownloadEvent) => void): Promise<() => void> {
    return listen<SingingDownloadEvent>("singing-download", (evt) => listener(evt.payload));
  }

  async singingCancel(): Promise<void> {
    await invoke("singing_cancel");
  }

  async singingGenerate(request: SingingRequest): Promise<SingingManifest> {
    return invoke<SingingManifest>("singing_generate", { request });
  }

  async onSingingProgress(listener: (event: SingingProgress) => void): Promise<() => void> {
    return listen<SingingProgress>("singing-progress", (evt) => listener(evt.payload));
  }

  async singingLoad(musicxml: string): Promise<SingingManifest | null> {
    return invoke<SingingManifest | null>("singing_load", { musicxml });
  }

  async singingUnload(): Promise<void> {
    await invoke("singing_unload");
  }



  async transportControl(action: TransportAction): Promise<TransportState> {
    return invoke<TransportState>("transport_control", { action });
  }

  async setMix(
    partId: string,
    mode: MixMode,
    octaveOffset: number,
    gmProgram?: number,
    volume?: number,
  ): Promise<void> {
    await invoke<void>("set_mix", {
      partId,
      mode,
      octaveOffset,
      gmProgram: gmProgram ?? null,
      volume: volume ?? null,
    });
  }

  async setBpm(bpm: number): Promise<number> {
    return invoke<number>("set_bpm", { bpm });
  }

  async setTransposition(semitones: number): Promise<void> {
    await invoke<void>("set_transposition", { semitones });
  }

  async listBooks(): Promise<BookPayload[]> {
    return invoke<BookPayload[]>("list_books");
  }

  async saveBook(book: BookPayload): Promise<void> {
    await invoke<void>("save_book", { book });
  }

  async exportChoralbook(bookId: string, destPath?: string): Promise<void> {
    if (!destPath) {
      throw new Error(
        "Un chemin de destination est requis pour exporter le .choralbook en mode natif.",
      );
    }
    await invoke<void>("export_choralbook", { bookId, destPath });
  }

  async importChoralbook(source: string | File): Promise<BookSummary> {
    if (typeof source !== "string") {
      throw new Error(
        "En mode natif Tauri, passez le chemin local du fichier .choralbook.",
      );
    }
    return invoke<BookSummary>("import_choralbook", { srcPath: source });
  }

  async gdriveConnect(): Promise<void> {
    await invoke<void>("gdrive_connect");
  }

  async gdriveDisconnect(): Promise<void> {
    await invoke<void>("gdrive_disconnect");
  }

  async gdriveListFolder(folderId?: string): Promise<DriveFileItem[]> {
    return invoke<DriveFileItem[]>("gdrive_list_folder", {
      folderId: folderId ?? null,
    });
  }

  async gdriveDownloadFile(fileId: string, destName: string): Promise<string> {
    return invoke<string>("gdrive_download_file", { fileId, destName });
  }

  async gdrivePushBook(
    bookId: string,
    folderId?: string,
  ): Promise<DriveFileItem> {
    return invoke<DriveFileItem>("gdrive_push_book", {
      bookId,
      folderId: folderId ?? null,
    });
  }

  async gdriveShareBook(
    fileId: string,
    role: DriveRole,
    email?: string,
  ): Promise<string> {
    return invoke<string>("gdrive_share_book", {
      fileId,
      role,
      email: email ?? null,
    });
  }
}
