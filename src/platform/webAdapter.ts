import JSZip from "jszip";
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
  PlaybackGlide,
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
  MetronomeSound,
  PartConfig,
  PlaybackEvent,
  SingingManifest,
  SingingStatus,
  AppUpdateStatus,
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
import { computeBeams } from "../services/beams";

const STORAGE_BOOKS_KEY = "choralreader.books.v1";
const STORAGE_PROJECTS_KEY = "choralreader.projects.v1";

interface ActiveVoice {
  oscillators: OscillatorNode[];
  gain: GainNode;
  releaseSec: number;
  timeoutId?: number;
}

interface ScheduledWebVoice {
  oscillators: OscillatorNode[];
  gain: GainNode;
  /** Instant de départ sur l'horloge `AudioContext`. */
  startAt: number;
}

function midiToFrequency(midi: number): number {
  return 440 * Math.pow(2, (midi - 69) / 12);
}

function clampMidi(pitch: number): number {
  return Math.max(0, Math.min(127, Math.round(pitch)));
}

function computeGainForPart(
  mode: MixMode,
  hasSolo: boolean,
  hasFocus: boolean,
): number {
  if (hasSolo) {
    return mode === "solo" ? 1.0 : 0.0;
  }
  if (hasFocus) {
    if (mode === "focus") return 1.0;
    if (mode === "normal") return 0.28;
    return 0.0;
  }
  return mode === "mute" ? 0.0 : 0.79;
}

interface WebTimbreProfile {
  oscType: OscillatorType;
  detunesCents: number[];
  subOctaveGain: number;
  filterType: BiquadFilterType;
  filterFreq: number;
  filterQ: number;
  attackSec: number;
  decaySec: number;
  sustainRatio: number;
  releaseSec: number;
  vibratoHz: number;
  vibratoCents: number;
}

function getWebTimbreProfile(program: number): WebTimbreProfile {
  if (program === 19) {
    // Orgue doux : tenue plate sans vibrato + sous-octave
    return {
      oscType: "sawtooth",
      detunesCents: [0, 1200],
      subOctaveGain: 0.25,
      filterType: "lowpass",
      filterFreq: 1800,
      filterQ: 0.8,
      attackSec: 0.016,
      decaySec: 0.05,
      sustainRatio: 0.92,
      releaseSec: 0.08,
      vibratoHz: 0,
      vibratoCents: 0,
    };
  }
  if (program === 52) {
    // Chœur Aah : formant brillant ouvert + vibrato choral
    return {
      oscType: "sawtooth",
      detunesCents: [-5, 5],
      subOctaveGain: 0,
      filterType: "bandpass",
      filterFreq: 950,
      filterQ: 1.4,
      attackSec: 0.07,
      decaySec: 0.12,
      sustainRatio: 0.88,
      releaseSec: 0.22,
      vibratoHz: 5.3,
      vibratoCents: 10,
    };
  }
  if (program === 53) {
    // Voix Ooh : formant fermé rond + vibrato doux
    return {
      oscType: "triangle",
      detunesCents: [-4, 4],
      subOctaveGain: 0,
      filterType: "lowpass",
      filterFreq: 520,
      filterQ: 1.2,
      attackSec: 0.09,
      decaySec: 0.12,
      sustainRatio: 0.9,
      releaseSec: 0.24,
      vibratoHz: 4.9,
      vibratoCents: 8,
    };
  }
  if (program === 48) {
    // Cordes : attaque lente d'archet + 3 dents de scie désaccordées
    return {
      oscType: "sawtooth",
      detunesCents: [-9, 0, 9],
      subOctaveGain: 0,
      filterType: "lowpass",
      filterFreq: 2400,
      filterQ: 0.7,
      attackSec: 0.13,
      decaySec: 0.15,
      sustainRatio: 0.85,
      releaseSec: 0.3,
      vibratoHz: 5.8,
      vibratoCents: 8,
    };
  }
  // Piano acoustique : attaque percussive + décroissance naturelle
  return {
    oscType: "triangle",
    detunesCents: [-2, 2],
    subOctaveGain: 0,
    filterType: "lowpass",
    filterFreq: 3200,
    filterQ: 0.6,
    attackSec: 0.004,
    decaySec: 0.55,
    sustainRatio: 0.12,
    releaseSec: 0.11,
    vibratoHz: 0,
    vibratoCents: 0,
  };
}

/** Durée du glissé de hauteur d'une note coulée (liaison de phrasé). */
const GLIDE_SEC = 0.06;

export class WebAdapter implements PlatformAdapter {
  readonly capabilities: PlatformCapabilities = {
    runtime: "web",
    supportsLocalOmr: false,
    supportsNativeAudio: false,
    supportsFileSystemPaths: false,
    supportsSinging: false,
    supportsAssistantConnector: false,
  };

  private audioCtx: AudioContext | null = null;
  private partGainNodes = new Map<string, GainNode>();
  private activeVoices = new Map<string, ActiveVoice>();
  /** Voix et clics planifiés par le séquenceur (annulables avant leur départ). */
  private scheduledVoices = new Set<ScheduledWebVoice>();
  private parts: PartConfig[] = [];
  private transpositionSemitones = 0;
  private transport: TransportState = {
    is_playing: false,
    bpm: 90,
    current_beat: 0,
    loop_start_beat: null,
    loop_end_beat: null,
  };

  private ensureAudioContext(): AudioContext {
    if (!this.audioCtx) {
      const AudioContextCtor =
        window.AudioContext ||
        (window as unknown as { webkitAudioContext: typeof AudioContext })
          .webkitAudioContext;
      this.audioCtx = new AudioContextCtor();
    }
    if (this.audioCtx.state === "suspended") {
      void this.audioCtx.resume();
    }
    return this.audioCtx;
  }

  private getOrCreatePartGain(partId: string): GainNode {
    const ctx = this.ensureAudioContext();
    let gainNode = this.partGainNodes.get(partId);
    if (!gainNode) {
      gainNode = ctx.createGain();
      gainNode.gain.value = 0.79;
      gainNode.connect(ctx.destination);
      this.partGainNodes.set(partId, gainNode);
    }
    return gainNode;
  }

  private applyWebMixGains(): void {
    const hasSolo = this.parts.some((p) => p.mix_mode === "solo");
    const hasFocus = this.parts.some((p) => p.mix_mode === "focus");
    const ctx = this.audioCtx;

    for (const part of this.parts) {
      const partVol = Math.max(0, Math.min(1, part.volume ?? 1));
      const target = computeGainForPart(part.mix_mode, hasSolo, hasFocus) * partVol;
      const gainNode = this.partGainNodes.get(part.part_id);
      if (gainNode && ctx) {
        gainNode.gain.setTargetAtTime(target, ctx.currentTime, 0.015);
      }
    }
  }

  private triggerVoice(
    partId: string,
    midiPitch: number,
    velocityScale: number,
    durationMs?: number,
  ): void {
    const ctx = this.ensureAudioContext();
    const part = this.parts.find((p) => p.part_id === partId);
    const octaveOffset = part?.octave_offset ?? 0;
    const gmProgram = part?.gm_program ?? 0;

    const shifted = clampMidi(
      midiPitch + octaveOffset * 12 + this.transpositionSemitones,
    );
    const voiceKey = `${partId}:${shifted}`;
    this.releaseVoiceKey(voiceKey, true);

    const { oscillators, envGain, profile } = this.buildVoiceNodes(
      partId,
      shifted,
      gmProgram,
      velocityScale,
      ctx.currentTime,
    );

    const voice: ActiveVoice = {
      oscillators,
      gain: envGain,
      releaseSec: profile.releaseSec,
    };
    if (durationMs && durationMs > 0) {
      voice.timeoutId = window.setTimeout(() => {
        this.releaseVoiceKey(voiceKey, false);
      }, durationMs);
    }

    this.activeVoices.set(voiceKey, voice);
  }

  /** Construit une voix (oscillateurs + filtre + enveloppe d'attaque/décroissance) démarrant à `now`. */
  private buildVoiceNodes(
    partId: string,
    shifted: number,
    gmProgram: number,
    velocityScale: number,
    now: number,
  ): {
    oscillators: OscillatorNode[];
    envGain: GainNode;
    profile: WebTimbreProfile;
    /** Oscillateurs qui donnent la hauteur, avec leur désaccord propre (cents). */
    pitched: Array<{ osc: OscillatorNode; cents: number }>;
  } {
    const ctx = this.ensureAudioContext();
    const profile = getWebTimbreProfile(gmProgram);
    const baseFreq = midiToFrequency(shifted);

    const filter = ctx.createBiquadFilter();
    filter.type = profile.filterType;
    filter.frequency.setValueAtTime(profile.filterFreq, now);
    filter.Q.setValueAtTime(profile.filterQ, now);

    const envGain = ctx.createGain();
    const partGain = this.getOrCreatePartGain(partId);
    this.applyWebMixGains();

    const oscillators: OscillatorNode[] = [];
    const pitched: Array<{ osc: OscillatorNode; cents: number }> = [];
    const perOscScale = 1 / Math.max(1, profile.detunesCents.length);

    let lfo: OscillatorNode | null = null;
    let lfoGain: GainNode | null = null;
    if (profile.vibratoHz > 0 && profile.vibratoCents > 0) {
      lfo = ctx.createOscillator();
      lfo.type = "sine";
      lfo.frequency.setValueAtTime(profile.vibratoHz, now);
      lfoGain = ctx.createGain();
      lfoGain.gain.setValueAtTime(0, now);
      lfoGain.gain.linearRampToValueAtTime(profile.vibratoCents, now + 0.18);
      lfo.connect(lfoGain);
      lfo.start(now);
      oscillators.push(lfo);
    }

    for (const detune of profile.detunesCents) {
      const osc = ctx.createOscillator();
      osc.type = profile.oscType;
      osc.frequency.setValueAtTime(baseFreq, now);
      osc.detune.setValueAtTime(detune, now);
      if (lfoGain) {
        lfoGain.connect(osc.detune);
      }
      const oscGain = ctx.createGain();
      oscGain.gain.setValueAtTime(perOscScale, now);
      osc.connect(oscGain);
      oscGain.connect(filter);
      osc.start(now);
      oscillators.push(osc);
      pitched.push({ osc, cents: detune });
    }

    if (profile.subOctaveGain > 0) {
      const subOsc = ctx.createOscillator();
      subOsc.type = "sine";
      subOsc.frequency.setValueAtTime(baseFreq * 0.5, now);
      const subGain = ctx.createGain();
      subGain.gain.setValueAtTime(profile.subOctaveGain, now);
      subOsc.connect(subGain);
      subGain.connect(filter);
      subOsc.start(now);
      oscillators.push(subOsc);
      pitched.push({ osc: subOsc, cents: 0 });
    }

    const peak = 0.26 * velocityScale;
    envGain.gain.setValueAtTime(0.0001, now);
    envGain.gain.linearRampToValueAtTime(peak, now + profile.attackSec);
    envGain.gain.exponentialRampToValueAtTime(
      Math.max(0.0001, peak * profile.sustainRatio),
      now + profile.attackSec + profile.decaySec,
    );

    filter.connect(envGain);
    envGain.connect(partGain);

    return { oscillators, envGain, profile, pitched };
  }

  /** Voix planifiée sur l'horloge audio : attaque à `startAt`, relâchement à `startAt + durSec`. */
  private scheduleVoiceAt(
    partId: string,
    midiPitch: number,
    startAt: number,
    durSec: number,
    level = 1,
    glides: PlaybackGlide[] = [],
  ): void {
    const part = this.parts.find((p) => p.part_id === partId);
    const shifted = clampMidi(
      midiPitch + (part?.octave_offset ?? 0) * 12 + this.transpositionSemitones,
    );
    const { oscillators, envGain, profile, pitched } = this.buildVoiceNodes(
      partId,
      shifted,
      part?.gm_program ?? 0,
      Math.min(1, Math.max(0, level)),
      startAt,
    );
    // Note coulée : la hauteur glisse vers chaque note suivante, sans nouvelle attaque.
    let prev = 0;
    for (const g of glides) {
      const t = startAt + Math.max(0, g.offset_ms) / 1000;
      for (const { osc, cents } of pitched) {
        osc.detune.setValueAtTime(cents + prev * 100, t);
        osc.detune.linearRampToValueAtTime(cents + g.semitones * 100, t + GLIDE_SEC);
      }
      prev = g.semitones;
    }
    const releaseAt = startAt + Math.max(0.03, durSec);
    envGain.gain.setTargetAtTime(0.0001, releaseAt, Math.max(0.01, profile.releaseSec / 3));
    const stopAt = releaseAt + profile.releaseSec + 0.08;
    const voice: ScheduledWebVoice = { oscillators, gain: envGain, startAt };
    for (const osc of oscillators) {
      osc.stop(stopAt);
    }
    oscillators[0]?.addEventListener("ended", () => this.scheduledVoices.delete(voice));
    this.scheduledVoices.add(voice);
  }

  private noiseBuffer: AudioBuffer | null = null;

  /** Clic de métronome synthétisé : bip (sinusoïde), bois (2 partiels inharmoniques) ou tic (souffle). */
  private scheduleClickAt(startAt: number, accent: boolean, level = 1, sound: MetronomeSound = "beep"): void {
    if (level <= 0.001) return;
    const ctx = this.ensureAudioContext();
    const gain = ctx.createGain();
    const peak = (accent ? 0.46 : 0.33) * Math.min(1, level);
    const length = sound === "beep" ? 0.06 : sound === "wood" ? 0.045 : 0.025;
    gain.gain.setValueAtTime(0.0001, startAt);
    gain.gain.linearRampToValueAtTime(peak, startAt + 0.001);
    gain.gain.exponentialRampToValueAtTime(0.0001, startAt + length);
    gain.connect(ctx.destination);
    const sources: AudioScheduledSourceNode[] = [];

    if (sound === "tick") {
      if (!this.noiseBuffer) {
        const buf = ctx.createBuffer(1, Math.ceil(ctx.sampleRate * 0.05), ctx.sampleRate);
        const data = buf.getChannelData(0);
        for (let i = 0; i < data.length; i += 1) data[i] = Math.random() * 2 - 1;
        this.noiseBuffer = buf;
      }
      const src = ctx.createBufferSource();
      src.buffer = this.noiseBuffer;
      const hp = ctx.createBiquadFilter();
      hp.type = "highpass";
      hp.frequency.setValueAtTime(accent ? 3400 : 2600, startAt);
      src.connect(hp);
      hp.connect(gain);
      sources.push(src);
    } else {
      const freq = sound === "wood" ? (accent ? 1320 : 990) : accent ? 2093 : 1568;
      const partials = sound === "wood" ? [[1, 1 / 1.55], [1.58, 0.55 / 1.55]] : [[1, 1]];
      for (const [ratio, weight] of partials) {
        const osc = ctx.createOscillator();
        osc.type = "sine";
        osc.frequency.setValueAtTime(freq * ratio, startAt);
        const g = ctx.createGain();
        g.gain.setValueAtTime(weight, startAt);
        osc.connect(g);
        g.connect(gain);
        sources.push(osc);
      }
    }
    for (const src of sources) {
      src.start(startAt);
      src.stop(startAt + length + 0.01);
    }
    const voice: ScheduledWebVoice = {
      oscillators: sources as unknown as OscillatorNode[],
      gain,
      startAt,
    };
    sources[0]?.addEventListener("ended", () => this.scheduledVoices.delete(voice));
    this.scheduledVoices.add(voice);
  }

  private releaseVoiceKey(voiceKey: string, immediate: boolean): void {
    const existing = this.activeVoices.get(voiceKey);
    if (!existing) return;
    this.activeVoices.delete(voiceKey);

    if (existing.timeoutId !== undefined) {
      window.clearTimeout(existing.timeoutId);
    }

    const ctx = this.audioCtx;
    if (!ctx) return;

    const now = ctx.currentTime;
    const releaseSec = immediate ? 0.018 : existing.releaseSec;
    const gainParam = existing.gain.gain as AudioParam & {
      cancelAndHoldAtTime?: (t: number) => void;
    };
    if (typeof gainParam.cancelAndHoldAtTime === "function") {
      gainParam.cancelAndHoldAtTime(now);
    } else {
      gainParam.cancelScheduledValues(now);
      gainParam.setValueAtTime(Math.max(gainParam.value, 0.0001), now);
    }
    gainParam.exponentialRampToValueAtTime(0.0001, now + releaseSec);
    for (const osc of existing.oscillators) {
      try {
        osc.stop(now + releaseSec + 0.02);
      } catch {
        // Déjà arrêté
      }
    }
  }

  async omrGetStatus(): Promise<OmrStatus> {
    const cores =
      typeof navigator !== "undefined" && navigator.hardwareConcurrency
        ? navigator.hardwareConcurrency
        : 4;
    return {
      rasterizer: "Indisponible en Web PWA (natif Tauri requis)",
      active_backend: "local_onnx",
      models_dir: "(stockage natif uniquement)",
      local_models_ready: false,
      models: [],
      remote_endpoint: null,
      settings: {
        model_profile: "balanced",
        hardware_mode: "auto",
        curved_scan_mode: false,
      },
      hardware: {
        cpu_cores: cores,
        total_ram_gb: 8,
        execution_provider: "Navigateur Web (OMR natif non actif)",
        recommended_profile: "balanced",
        planned_workers: 1,
        planned_intra_threads: 1,
      },
      available_profiles: [],
    };
  }

  async omrSetSettings(
    _modelProfile: OmrModelProfile,
    _hardwareMode: OmrHardwareMode,
    _curvedScanMode?: boolean,
  ): Promise<OmrStatus> {
    return this.omrGetStatus();
  }

  async omrDownloadModels(): Promise<OmrStatus> {
    throw new Error(
      "Le téléchargement des modèles ONNX locaux n'est disponible que sur l'application native.",
    );
  }

  async onOmrModelDownload(
    _listener: (event: OmrModelDownloadEvent) => void,
  ): Promise<() => void> {
    return () => {};
  }

  async importPdf(_path: string): Promise<OmrImportResult> {
    throw new Error(
      "La conversion PDF → MusicXML (OMR local) est disponible sur l'application native macOS / Windows / Android. La délégation serveur optionnelle sera ajoutée ultérieurement.",
    );
  }

  async getProjectSourcePdfPages(
    _path: string,
    _showGuides = false,
  ): Promise<SourcePdfPagePreview[]> {
    return [];
  }

  async getProjectMeasureMap(_path: string): Promise<OmrMeasureMap | null> {
    return null;
  }

  async omrReanalyzeMeasure(
    path: string,
    partId: string,
    measureNumber: number,
    _options?: OmrReanalyzeOptions,
    musicxmlFallback?: string,
  ): Promise<OmrReanalyzeMeasureResult> {
    const projects = this.readProjectsMap();
    const xml = (path ? projects[path]?.musicxml : null) ?? musicxmlFallback ?? "";
    const parsed = parseWebMeasureFromXml(xml, partId, measureNumber);
    return {
      part_id: partId,
      measure_number: measureNumber,
      page_number: null,
      clef: parsed.clef,
      key_fifths: parsed.keyFifths,
      time_beats: parsed.timeBeats,
      time_beat_type: parsed.timeBeatType,
      crop_image_data_url: null,
      current_events: parsed.events,
      candidates: [],
      elapsed_ms: 0,
      warnings: [
        "La réanalyse IA 500 DPI est disponible sur l'application native ; l'éditeur manuel de mesure reste pleinement actif ici.",
      ],
    };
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
    const projects = this.readProjectsMap();
    const existing = path ? projects[path] : undefined;
    const baseXml = existing?.musicxml ?? musicxmlFallback;
    if (!baseXml) {
      throw new Error("Aucune partition MusicXML disponible pour la mise à jour.");
    }
    const updatedXml = replaceWebMeasureInXml(
      baseXml,
      partId,
      measureNumber,
      events,
      attributes ?? null,
      options?.syncAdjacent ?? true,
    );
    if (path && existing) {
      projects[path] = { ...existing, musicxml: updatedXml };
      localStorage.setItem(STORAGE_PROJECTS_KEY, JSON.stringify(projects));
    }
    return updatedXml;
  }

  async onOmrProgress(
    _listener: (event: OmrProgressEvent) => void,
  ): Promise<() => void> {
    return () => {};
  }

  async readProject(path: string): Promise<ProjectPayload> {
    const found = this.readProjectsMap()[path];
    if (!found) throw new Error(`Partition '${path}' introuvable dans le stockage Web local.`);
    return found;
  }

  async loadProject(path: string): Promise<ProjectPayload> {
    const projects = this.readProjectsMap();
    const found = projects[path];
    if (!found) {
      throw new Error(`Partition '${path}' introuvable dans le stockage Web local.`);
    }
    await this.syncParts(found.meta.parts, found.meta.transposition_semitones);
    this.transport.bpm = found.meta.bpm;
    return found;
  }

  async saveProject(
    path: string,
    meta: ProjectMeta,
    musicxml?: string | null,
  ): Promise<void> {
    const projects = this.readProjectsMap();
    const existing = projects[path];
    projects[path] = {
      path,
      meta,
      musicxml: musicxml ?? existing?.musicxml ?? "",
    };
    localStorage.setItem(STORAGE_PROJECTS_KEY, JSON.stringify(projects));
    await this.syncParts(meta.parts, meta.transposition_semitones);
  }

  async saveProjectAs(
    _srcPath: string | null,
    destPath: string,
    meta: ProjectMeta,
    musicxml?: string | null,
  ): Promise<string> {
    const lower = destPath.toLowerCase();
    const xml = musicxml ?? "";
    const slug = (meta.title || "partition")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/(^-|-$)/g, "") || "partition";

    if (lower.endsWith(".musicxml") || lower.endsWith(".xml")) {
      const blob = new Blob([xml], { type: "application/xml" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = destPath || `${slug}.musicxml`;
      a.click();
      URL.revokeObjectURL(url);
      return a.download;
    }

    const zip = new JSZip();
    zip.file("meta.json", JSON.stringify(meta, null, 2));
    zip.file("score.musicxml", xml);
    const blob = await zip.generateAsync({ type: "blob" });
    const fileName = destPath.endsWith(".choral") ? destPath : `${slug}.choral`;
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = fileName;
    a.click();
    URL.revokeObjectURL(url);

    await this.saveProject(`scores/${fileName}`, meta, xml);
    return `scores/${fileName}`;
  }

  async onMenuAction(
    _listener: (action: AppMenuAction) => void,
  ): Promise<() => void> {
    return () => {};
  }

  async onAssistantToolCall(
    _listener: (call: AssistantToolCall) => void,
  ): Promise<() => void> {
    return () => {};
  }

  async assistantToolResult(_id: number, _result: unknown): Promise<void> {}

  async claudeDesktopStatus(): Promise<ClaudeDesktopStatus | null> {
    return null;
  }

  async claudeDesktopConnect(): Promise<ClaudeDesktopStatus> {
    throw new Error("Claude Desktop se raccorde depuis l'application de bureau.");
  }

  async claudeDesktopDisconnect(): Promise<ClaudeDesktopStatus> {
    throw new Error("Claude Desktop se raccorde depuis l'application de bureau.");
  }

  async claudeDesktopOpen(): Promise<void> {
    throw new Error("Claude Desktop s'ouvre depuis l'application de bureau.");
  }

  async setRecentDocuments(_paths: string[]): Promise<void> {
    return;
  }

  async onOpenRecent(_listener: (path: string) => void): Promise<() => void> {
    return () => {};
  }

  async fileModifiedAt(_path: string): Promise<number | null> {
    return null;
  }

  async setUnsavedChanges(_unsaved: boolean): Promise<void> {
    return;
  }

  async onQuitRequested(_listener: () => void): Promise<() => void> {
    return () => {};
  }

  async quitApp(): Promise<void> {
    return;
  }

  async syncParts(
    parts: PartConfig[],
    transpositionSemitones: number,
  ): Promise<void> {
    this.parts = parts.map((p) => ({ ...p }));
    this.transpositionSemitones = transpositionSemitones;
    this.applyWebMixGains();
  }

  async playSingleNote(
    partId: string,
    midiPitch: number,
    durationMs = 850,
  ): Promise<void> {
    this.triggerVoice(partId, midiPitch, 1.0, durationMs);
  }

  async playStartingChord(
    notes: StartingChordNote[],
    durationMs = 1800,
  ): Promise<void> {
    const hasSolo = this.parts.some((p) => p.mix_mode === "solo");
    const hasFocus = this.parts.some((p) => p.mix_mode === "focus");

    for (const note of notes) {
      const part = this.parts.find((p) => p.part_id === note.part_id);
      if (part) {
        const partVol = Math.max(0, Math.min(1, part.volume ?? 1));
        const isActive = hasSolo
          ? part.mix_mode === "solo"
          : part.mix_mode !== "mute";
        if (!isActive || partVol <= 0.01) continue;

        const velocityScale =
          (!hasSolo && hasFocus && part.mix_mode === "normal" ? 0.72 : 1.0) *
          partVol;
        this.triggerVoice(
          note.part_id,
          note.midi_pitch,
          velocityScale,
          durationMs,
        );
      } else {
        this.triggerVoice(note.part_id, note.midi_pitch, 1.0, durationMs);
      }
    }
  }

  async stopNote(partId: string, midiPitch: number): Promise<void> {
    const part = this.parts.find((p) => p.part_id === partId);
    const shifted = clampMidi(
      midiPitch + (part?.octave_offset ?? 0) * 12 + this.transpositionSemitones,
    );
    this.releaseVoiceKey(`${partId}:${shifted}`, false);
  }

  async stopAllNotes(immediate = false): Promise<void> {
    for (const key of Array.from(this.activeVoices.keys())) {
      this.releaseVoiceKey(key, immediate);
    }
    this.cancelScheduledVoices(true);
  }

  async schedulePlaybackEvents(events: PlaybackEvent[]): Promise<void> {
    if (events.length === 0) return;
    const ctx = this.ensureAudioContext();
    // Même marge de sécurité que le moteur natif (absorbe la latence de l'appel).
    const base = ctx.currentTime + 0.012;
    for (const ev of events) {
      const at = base + Math.max(0, ev.delay_ms) / 1000;
      if (ev.kind === "click") {
        this.scheduleClickAt(at, Boolean(ev.accent), ev.level ?? 1, ev.sound ?? "beep");
      } else if (ev.part_id && typeof ev.midi_pitch === "number") {
        this.scheduleVoiceAt(
          ev.part_id,
          ev.midi_pitch,
          at,
          (ev.duration_ms ?? 500) / 1000,
          ev.level ?? 1,
          ev.glides ?? [],
        );
      }
    }
  }

  async clearScheduledPlayback(): Promise<void> {
    this.cancelScheduledVoices(false);
  }
  // Banques de sons : application de bureau uniquement (la PWA garde le synthétiseur intégré).
  async listSoundBanks(): Promise<SoundBankState | null> {
    return null;
  }

  async selectSoundBank(): Promise<SoundBankState | null> {
    return null;
  }

  async importSoundBank(): Promise<SoundBankState | null> {
    return null;
  }

  // Mise à jour : la version web se met à jour toute seule (service worker).
  async appUpdateCheck(): Promise<AppUpdateStatus> {
    return { enabled: false, current_version: "", update: null };
  }

  async appUpdateInstall(): Promise<void> {}

  async onAppUpdateProgress(): Promise<() => void> {
    return () => {};
  }

  // Chant de synthèse : application de bureau uniquement (modèles trop lourds pour le navigateur).
  async singingStatus(): Promise<SingingStatus | null> {
    return null;
  }

  async singingDownload(): Promise<SingingStatus> {
    throw new Error("Le chant de synthèse est disponible dans l'application de bureau.");
  }

  async onSingingDownload(): Promise<() => void> {
    return () => {};
  }

  async singingCancel(): Promise<void> {}

  async singingGenerate(): Promise<SingingManifest> {
    throw new Error("Le chant de synthèse est disponible dans l'application de bureau.");
  }

  async onSingingProgress(): Promise<() => void> {
    return () => {};
  }

  async singingLoad(): Promise<SingingManifest | null> {
    return null;
  }

  async singingUnload(): Promise<void> {}


  /** Annule les voix planifiées non encore commencées (et, si `all`, éteint aussi celles qui sonnent). */
  private cancelScheduledVoices(all: boolean): void {
    const ctx = this.audioCtx;
    if (!ctx) return;
    const now = ctx.currentTime;
    for (const voice of Array.from(this.scheduledVoices)) {
      if (!all && voice.startAt <= now) continue;
      voice.gain.gain.cancelScheduledValues(now);
      voice.gain.gain.setValueAtTime(voice.startAt > now ? 0 : Math.max(voice.gain.gain.value, 0.0001), now);
      voice.gain.gain.exponentialRampToValueAtTime(0.0001, now + 0.02);
      for (const osc of voice.oscillators) {
        try {
          osc.stop(now + 0.03);
        } catch {
          // Déjà arrêté
        }
      }
      this.scheduledVoices.delete(voice);
    }
  }

  async transportControl(action: TransportAction): Promise<TransportState> {
    switch (action.type) {
      case "play":
        this.transport.is_playing = true;
        break;
      case "pause":
        this.transport.is_playing = false;
        await this.stopAllNotes(false);
        break;
      case "stop":
        this.transport.is_playing = false;
        this.transport.current_beat = 0;
        await this.stopAllNotes(false);
        break;
      case "seek_beat":
        this.transport.current_beat = Math.max(0, action.beat);
        break;
      case "set_loop":
        this.transport.loop_start_beat = action.start_beat;
        this.transport.loop_end_beat = action.end_beat;
        break;
    }
    return { ...this.transport };
  }

  async setMix(
    partId: string,
    mode: MixMode,
    octaveOffset: number,
    gmProgram?: number,
    volume?: number,
  ): Promise<void> {
    const idx = this.parts.findIndex((p) => p.part_id === partId);
    if (idx >= 0) {
      this.parts[idx] = {
        ...this.parts[idx],
        mix_mode: mode,
        octave_offset: Math.max(-2, Math.min(2, octaveOffset)),
        gm_program: gmProgram ?? this.parts[idx].gm_program,
        volume:
          volume !== undefined
            ? Math.max(0, Math.min(1, volume))
            : (this.parts[idx].volume ?? 1),
      };
    } else {
      this.parts.push({
        part_id: partId,
        label: partId,
        midi_channel: this.parts.length,
        gm_program: gmProgram ?? 0,
        octave_offset: octaveOffset,
        mix_mode: mode,
        volume: volume !== undefined ? Math.max(0, Math.min(1, volume)) : 1,
      });
    }
    this.applyWebMixGains();
  }

  async setBpm(bpm: number): Promise<number> {
    this.transport.bpm = Math.max(30, Math.min(220, bpm));
    return this.transport.bpm;
  }

  async setTransposition(semitones: number): Promise<void> {
    this.transpositionSemitones = Math.max(-12, Math.min(12, semitones));
  }

  async listBooks(): Promise<BookPayload[]> {
    try {
      const raw = localStorage.getItem(STORAGE_BOOKS_KEY);
      if (!raw) return [];
      const parsed = JSON.parse(raw) as BookPayload[];
      return parsed.sort((a, b) => b.updated_at.localeCompare(a.updated_at));
    } catch {
      return [];
    }
  }

  async saveBook(book: BookPayload): Promise<void> {
    const books = await this.listBooks();
    const idx = books.findIndex((b) => b.book_id === book.book_id);
    if (idx >= 0) {
      books[idx] = book;
    } else {
      books.push(book);
    }
    localStorage.setItem(STORAGE_BOOKS_KEY, JSON.stringify(books));
  }

  async exportChoralbook(bookId: string): Promise<void> {
    const books = await this.listBooks();
    const book = books.find((b) => b.book_id === bookId);
    if (!book) {
      throw new Error(`Book '${bookId}' introuvable.`);
    }

    const zip = new JSZip();
    zip.file("book.json", JSON.stringify(book, null, 2));

    const projects = this.readProjectsMap();
    for (const item of book.items) {
      const project = projects[item.file_path];
      if (!project) continue;
      const scoreZip = new JSZip();
      scoreZip.file("meta.json", JSON.stringify(project.meta, null, 2));
      scoreZip.file("score.musicxml", project.musicxml);
      const scoreBlob = await scoreZip.generateAsync({ type: "uint8array" });
      const fileName = item.file_path.split("/").pop() || `${item.score_id}.choral`;
      zip.file(`scores/${fileName}`, scoreBlob);
    }

    const archiveBlob = await zip.generateAsync({ type: "blob" });
    const url = URL.createObjectURL(archiveBlob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `${book.book_id}.choralbook`;
    document.body.appendChild(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(url);
  }

  async importChoralbook(source: string | File): Promise<BookSummary> {
    if (typeof source === "string") {
      throw new Error(
        "En mode Web PWA, sélectionnez un fichier .choralbook depuis le sélecteur de fichiers.",
      );
    }

    const zip = await JSZip.loadAsync(source);
    const bookFile = zip.file("book.json");
    if (!bookFile) {
      throw new Error("Archive .choralbook invalide : book.json manquant.");
    }

    const book = JSON.parse(await bookFile.async("string")) as BookPayload;
    const projects = this.readProjectsMap();

    const entries = Object.values(zip.files);
    for (const entry of entries) {
      if (entry.dir || !entry.name.startsWith("scores/")) continue;
      const scoreBytes = await entry.async("uint8array");
      const scoreZip = await JSZip.loadAsync(scoreBytes);
      const metaEntry = scoreZip.file("meta.json");
      const xmlEntry = scoreZip.file("score.musicxml");
      if (!metaEntry || !xmlEntry) continue;

      const meta = JSON.parse(await metaEntry.async("string")) as ProjectMeta;
      const musicxml = await xmlEntry.async("string");
      projects[entry.name] = { path: entry.name, meta, musicxml };
    }

    localStorage.setItem(STORAGE_PROJECTS_KEY, JSON.stringify(projects));
    // Les chemins du Book sont ceux de l'ordinateur qui l'a exporté : on les repointe vers
    // les partitions qui viennent d'être extraites.
    book.items = book.items.map((item) => {
      const name = item.file_path.split(/[\\/]/).pop() ?? "";
      return projects[`scores/${name}`] ? { ...item, file_path: `scores/${name}` } : item;
    });
    await this.saveBook(book);

    return {
      book_id: book.book_id,
      title: book.title,
      item_count: book.items.length,
      updated_at: book.updated_at,
    };
  }

  async gdriveConnect(): Promise<void> {
    throw new Error(
      "Google Drive (Google Identity Services) n'est pas encore configuré sur la cible Web PWA.",
    );
  }

  async gdriveDisconnect(): Promise<void> {
    return;
  }

  async gdriveListFolder(_folderId?: string): Promise<DriveFileItem[]> {
    return [];
  }

  async gdriveDownloadFile(_fileId: string, _destName: string): Promise<string> {
    throw new Error("Téléchargement Google Drive Web non encore configuré.");
  }

  async gdrivePushBook(
    _bookId: string,
    _folderId?: string,
  ): Promise<DriveFileItem> {
    throw new Error("Publication Google Drive Web non encore configurée.");
  }

  async gdriveShareBook(
    _fileId: string,
    _role: DriveRole,
    _email?: string,
  ): Promise<string> {
    throw new Error("Partage Google Drive Web non encore configuré.");
  }

  private readProjectsMap(): Record<string, ProjectPayload> {
    try {
      const raw = localStorage.getItem(STORAGE_PROJECTS_KEY);
      return raw ? (JSON.parse(raw) as Record<string, ProjectPayload>) : {};
    } catch {
      return {};
    }
  }
}

function parseWebMeasureFromXml(
  xml: string,
  partId: string,
  measureNumber: number,
): {
  clef: string;
  keyFifths: number;
  timeBeats: number;
  timeBeatType: number;
  events: EditableMeasureEvent[];
} {
  let clef = "clef_G2";
  let keyFifths = 0;
  let timeBeats = 4;
  let timeBeatType = 4;
  const events: EditableMeasureEvent[] = [];
  if (!xml || typeof DOMParser === "undefined") {
    return { clef, keyFifths, timeBeats, timeBeatType, events };
  }

  const doc = new DOMParser().parseFromString(xml, "application/xml");
  const partEl = doc.querySelector(`part[id="${CSS.escape(partId)}"]`);
  if (!partEl) {
    return { clef, keyFifths, timeBeats, timeBeatType, events };
  }

  let divisions = 48;
  const measures = Array.from(partEl.querySelectorAll(":scope > measure"));
  for (let i = 0; i < measures.length; i += 1) {
    const mEl = measures[i];
    const mNum = Number(mEl.getAttribute("number")) || i + 1;
    const divTxt = mEl.querySelector("attributes > divisions")?.textContent;
    if (divTxt && Number(divTxt) > 0) divisions = Number(divTxt);
    const fifthsTxt = mEl.querySelector("attributes > key > fifths")?.textContent;
    if (fifthsTxt !== null && fifthsTxt !== undefined) keyFifths = Number(fifthsTxt) || 0;
    const beatsTxt = mEl.querySelector("attributes > time > beats")?.textContent;
    const beatTypeTxt = mEl.querySelector("attributes > time > beat-type")?.textContent;
    if (beatsTxt && beatTypeTxt) {
      timeBeats = Number(beatsTxt) || 4;
      timeBeatType = Number(beatTypeTxt) || 4;
    }
    const sign = mEl.querySelector("attributes > clef > sign")?.textContent?.trim();
    const line = mEl.querySelector("attributes > clef > line")?.textContent?.trim();
    const octCh = mEl.querySelector("attributes > clef > clef-octave-change")?.textContent?.trim();
    if (sign === "F") clef = "clef_F4";
    else if (sign === "C") clef = line === "4" ? "clef_C4" : "clef_C3";
    else if (sign === "G") clef = octCh === "-1" ? "clef_G2_8vb" : "clef_G2";

    if (mNum === measureNumber) {
      const notes = Array.from(mEl.querySelectorAll(":scope > note"));
      for (const nEl of notes) {
        if (nEl.querySelector(":scope > grace")) continue;
        const isRest = Boolean(nEl.querySelector(":scope > rest"));
        const isChord = Boolean(nEl.querySelector(":scope > chord"));
        const rawDur = Number(nEl.querySelector(":scope > duration")?.textContent) || divisions;
        const durationTicks = Math.max(1, Math.round((rawDur * 48) / divisions));
        const noteType = nEl.querySelector(":scope > type")?.textContent?.trim() || "quarter";
        const dots = nEl.querySelectorAll(":scope > dot").length;
        const step = nEl.querySelector(":scope > pitch > step")?.textContent?.trim() || "C";
        const alter = Number(nEl.querySelector(":scope > pitch > alter")?.textContent) || 0;
        const octave = Number(nEl.querySelector(":scope > pitch > octave")?.textContent) || 4;
        const ties = Array.from(nEl.querySelectorAll(":scope > tie")).map((t) =>
          t.getAttribute("type"),
        );
        const actualTxt = nEl.querySelector(":scope > time-modification > actual-notes")?.textContent;
        const normalTxt = nEl.querySelector(":scope > time-modification > normal-notes")?.textContent;
        const tAct = actualTxt ? Number(actualTxt) : null;
        const tNorm = normalTxt ? Number(normalTxt) : null;
        const validTup = tAct && tNorm && tAct > 0 && tNorm > 0 && tAct !== tNorm;
        events.push({
          is_rest: isRest,
          is_chord: isChord,
          step,
          alter,
          octave,
          duration_ticks: durationTicks,
          note_type: noteType,
          dots,
          tie_start: ties.includes("start"),
          tie_stop: ties.includes("stop"),
          slur_start: !isRest && noteSlurTypes(nEl).includes("start"),
          slur_stop: !isRest && noteSlurTypes(nEl).includes("stop"),
          tuplet_actual: validTup ? tAct : null,
          tuplet_normal: validTup ? tNorm : null,
          lyric: isRest ? null : lyricDisplayFromNote(nEl),
        });
      }
      break;
    }
  }
  return { clef, keyFifths, timeBeats, timeBeatType, events };
}

// ----------------------------------------------------------------------------
// Paroles (couplet 1) : forme imprimée `Glo-` / `a_` / `men.` ↔ `<lyric>` MusicXML.
// Même logique que `src-tauri/src/lyrics.rs` (sans dictionnaire : seuls le tiret et le trait bas
// finaux sont interprétés, le reste du texte est conservé tel quel).
// ----------------------------------------------------------------------------

const HYPHEN_CHARS = "-\u2010\u2011\u2012\u2013\u2014";

/** Types des liaisons de phrasé (`<notations><slur type=...>`) portées par une note. */
function noteSlurTypes(noteEl: Element): string[] {
  return Array.from(noteEl.querySelectorAll(":scope > notations > slur")).map((s) => s.getAttribute("type") ?? "");
}

/** Bornes `[début, fin)` du premier et du dernier groupe d'attaque (une note et ses accords). */
function edgeOnsetGroups(events: EditableMeasureEvent[]): { first: EditableMeasureEvent[]; last: EditableMeasureEvent[] } {
  if (events.length === 0) return { first: [], last: [] };
  let firstEnd = 1;
  while (firstEnd < events.length && events[firstEnd].is_chord && !events[firstEnd].is_rest) firstEnd += 1;
  let lastStart = events.length - 1;
  while (lastStart > 0 && events[lastStart].is_chord && !events[lastStart].is_rest) lastStart -= 1;
  return { first: events.slice(0, firstEnd), last: events.slice(lastStart) };
}

function isFirstVerseLyric(lyricEl: Element): boolean {
  const n = lyricEl.getAttribute("number");
  return n === null || n === "1";
}

function lyricDisplayFromNote(noteEl: Element): string | null {
  const lyricEl = Array.from(noteEl.querySelectorAll(":scope > lyric")).find(isFirstVerseLyric);
  if (!lyricEl) return null;
  const text = lyricEl.querySelector(":scope > text")?.textContent ?? "";
  if (!text.trim()) return null;
  const syllabic = lyricEl.querySelector(":scope > syllabic")?.textContent?.trim();
  let display = text;
  if (syllabic === "begin" || syllabic === "middle") display += "-";
  if (lyricEl.querySelector(":scope > extend")) display += "_";
  return display;
}

function parseLyricDisplay(
  display: string | null | undefined,
): { text: string; hyphenAfter: boolean; extend: boolean } | null {
  let text = (display ?? "").trim();
  let hyphenAfter = false;
  let extend = false;
  for (;;) {
    if (text.endsWith("_")) {
      extend = true;
      text = text.slice(0, -1).trimEnd();
    } else if (Array.from(text).length > 1 && HYPHEN_CHARS.includes(text.slice(-1))) {
      hyphenAfter = true;
      while (text && HYPHEN_CHARS.includes(text.slice(-1))) text = text.slice(0, -1);
      text = text.trimEnd();
    } else {
      break;
    }
  }
  while (text && HYPHEN_CHARS.includes(text[0])) text = text.slice(1);
  text = text.trim();
  return text ? { text, hyphenAfter, extend } : null;
}

function syllabicFor(inWord: boolean, hyphenAfter: boolean): string {
  if (inWord) return hyphenAfter ? "middle" : "end";
  return hyphenAfter ? "begin" : "single";
}

function firstVerseLyricsOf(measureEl: Element): Element[] {
  return Array.from(measureEl.querySelectorAll(":scope > note > lyric")).filter(isFirstVerseLyric);
}

function replaceWebMeasureInXml(
  xml: string,
  partId: string,
  measureNumber: number,
  events: EditableMeasureEvent[],
  attributes?: MeasureAttributeOverride | null,
  syncAdjacent = true,
): string {
  const doc = new DOMParser().parseFromString(xml, "application/xml");
  const partEl = doc.querySelector(`part[id="${CSS.escape(partId)}"]`);
  if (!partEl) {
    throw new Error(`Pupitre ${partId} introuvable dans le MusicXML.`);
  }
  let divisions = 48;
  const measures = Array.from(partEl.querySelectorAll(":scope > measure"));
  let targetIdx = -1;
  for (let i = 0; i < measures.length; i += 1) {
    const mEl = measures[i];
    const divTxt = mEl.querySelector("attributes > divisions")?.textContent;
    if (divTxt && Number(divTxt) > 0) divisions = Number(divTxt);
    const mNum = Number(mEl.getAttribute("number")) || i + 1;
    if (mNum === measureNumber) {
      targetIdx = i;
      break;
    }
  }
  if (targetIdx < 0) {
    throw new Error(`Mesure ${measureNumber} introuvable pour ${partId}.`);
  }
  const targetMeasure = measures[targetIdx];
  // Liaisons de phrasé aux bords de la mesure avant édition (pour ne synchroniser que les changements).
  const oldEdges = edgeOnsetGroups(parseWebMeasureFromXml(xml, partId, measureNumber).events);
  const oldSlurOut = oldEdges.last.some((e) => !e.is_rest && e.slur_start);
  const oldSlurIn = oldEdges.first.some((e) => !e.is_rest && e.slur_stop);

  const hasTuplet = events.some(
    (ev) =>
      ev.tuplet_actual &&
      ev.tuplet_normal &&
      ev.tuplet_actual > 0 &&
      ev.tuplet_normal > 0 &&
      ev.tuplet_actual !== ev.tuplet_normal,
  );
  const needDivUpscale = hasTuplet && divisions % 3 !== 0;
  const effectiveDiv = needDivUpscale ? 48 : divisions;

  if (needDivUpscale) {
    let attrEl = targetMeasure.querySelector(":scope > attributes");
    if (!attrEl) {
      attrEl = doc.createElement("attributes");
      targetMeasure.insertBefore(attrEl, targetMeasure.firstChild);
    }
    let divEl = attrEl.querySelector(":scope > divisions");
    if (!divEl) {
      divEl = doc.createElement("divisions");
      attrEl.insertBefore(divEl, attrEl.firstChild);
    }
    divEl.textContent = String(effectiveDiv);

    const nextMeasure = measures[targetIdx + 1];
    if (nextMeasure && !nextMeasure.querySelector(":scope > attributes > divisions")) {
      const restoreAttr = doc.createElement("attributes");
      const restoreDiv = doc.createElement("divisions");
      restoreDiv.textContent = String(divisions);
      restoreAttr.appendChild(restoreDiv);
      nextMeasure.insertBefore(restoreAttr, nextMeasure.firstChild);
    }
  }

  if (attributes) {
    const targetParts = attributes.apply_key_time_to_all_parts
      ? Array.from(doc.querySelectorAll("part"))
      : [partEl];
    for (const p of targetParts) {
      const pMeasures = Array.from(p.querySelectorAll(":scope > measure"));
      const m = pMeasures[targetIdx];
      if (!m) continue;
      let prevKey = 0;
      let prevTime = "4/4";
      for (let k = 0; k < targetIdx; k += 1) {
        const fk = pMeasures[k].querySelector("attributes > key > fifths")?.textContent;
        if (fk !== null && fk !== undefined) prevKey = Number(fk) || 0;
        const tb = pMeasures[k].querySelector("attributes > time > beats")?.textContent;
        const tbt = pMeasures[k].querySelector("attributes > time > beat-type")?.textContent;
        if (tb && tbt) prevTime = `${tb}/${tbt}`;
      }
      let attrEl = m.querySelector(":scope > attributes");
      const ensureAttr = () => {
        if (!attrEl) {
          attrEl = doc.createElement("attributes");
          m.insertBefore(attrEl, m.firstChild);
        }
        return attrEl;
      };
      if (attributes.key_fifths !== undefined && attributes.key_fifths !== null) {
        const existingKey = attrEl?.querySelector(":scope > key");
        if (targetIdx > 0 && attributes.key_fifths === prevKey) {
          existingKey?.remove();
        } else {
          const a = ensureAttr();
          const kEl = existingKey ?? doc.createElement("key");
          let fEl = kEl.querySelector(":scope > fifths");
          if (!fEl) {
            fEl = doc.createElement("fifths");
            kEl.appendChild(fEl);
          }
          fEl.textContent = String(attributes.key_fifths);
          if (!existingKey) a.appendChild(kEl);
        }
      }
      if (
        attributes.time_beats &&
        attributes.time_beat_type &&
        attributes.time_beats > 0 &&
        attributes.time_beat_type > 0
      ) {
        const nextTime = `${attributes.time_beats}/${attributes.time_beat_type}`;
        const existingTime = attrEl?.querySelector(":scope > time");
        if (targetIdx > 0 && nextTime === prevTime) {
          existingTime?.remove();
        } else {
          const a = ensureAttr();
          const tEl = existingTime ?? doc.createElement("time");
          tEl.innerHTML = `<beats>${attributes.time_beats}</beats><beat-type>${attributes.time_beat_type}</beat-type>`;
          if (!existingTime) a.appendChild(tEl);
        }
      }
      if (attrEl && attrEl.children.length === 0) {
        attrEl.remove();
      }
    }
  }

  // Paroles des notes chantées, réattribuées dans le même ordre après réécriture de la mesure.
  const isSungNote = (el: Element): boolean =>
    el.tagName === "note" &&
    !el.querySelector(":scope > rest, :scope > chord, :scope > grace") &&
    !el.querySelector(':scope > tie[type="stop"]');
  // Couplets 2+ conservés tels quels ; le couplet 1 provient de `events[*].lyric`.
  const previousLyrics: Element[][] = Array.from(targetMeasure.children)
    .filter(isSungNote)
    .map((el) =>
      Array.from(el.querySelectorAll(":scope > lyric"))
        .filter((l) => !isFirstVerseLyric(l))
        .map((l) => l.cloneNode(true) as Element),
    );

  for (const child of Array.from(targetMeasure.children)) {
    if (child.tagName === "note" || child.tagName === "backup" || child.tagName === "forward") {
      targetMeasure.removeChild(child);
    }
  }

  // Calcule les bornes <tuplet type="start|stop"/> pour séparer les triolets consécutifs.
  const tupletStart = new Set<number>();
  const tupletStop = new Set<number>();
  let idx = 0;
  while (idx < events.length) {
    const ev = events[idx];
    const isTup = Boolean(
      ev.tuplet_actual &&
        ev.tuplet_normal &&
        ev.tuplet_actual > 0 &&
        ev.tuplet_normal > 0 &&
        ev.tuplet_actual !== ev.tuplet_normal,
    );
    if (!isTup) {
      idx += 1;
      continue;
    }
    const runStart = idx;
    let runEnd = idx + 1;
    while (
      runEnd < events.length &&
      events[runEnd].tuplet_actual === ev.tuplet_actual &&
      events[runEnd].tuplet_normal === ev.tuplet_normal
    ) {
      runEnd += 1;
    }
    let cur = runStart;
    while (cur < runEnd) {
      let subEnd = runEnd;
      if (ev.tuplet_actual === 3 && ev.tuplet_normal === 2) {
        let sum = 0;
        let maxEv = 0;
        for (let k = cur; k < runEnd; k += 1) {
          const t = events[k].is_chord && !events[k].is_rest ? 0 : events[k].duration_ticks;
          sum += t;
          maxEv = Math.max(maxEv, t);
          if (
            k - cur + 1 >= 2 &&
            ((sum === 24 && maxEv <= 16) ||
              (sum === 48 && maxEv <= 32) ||
              (sum === 96 && maxEv <= 64) ||
              sum === 192)
          ) {
            subEnd = k + 1;
            break;
          }
        }
      }
      tupletStart.add(cur);
      tupletStop.add(subEnd - 1);
      cur = subEnd;
    }
    idx = runEnd;
  }

  // Ligatures automatiques (par temps, triolets à part), selon la métrique en vigueur dans la mesure.
  let beatsNow = 4;
  let beatTypeNow = 4;
  for (let k = 0; k <= targetIdx; k += 1) {
    const tb = measures[k].querySelector("attributes > time > beats")?.textContent;
    const tbt = measures[k].querySelector("attributes > time > beat-type")?.textContent;
    if (tb && tbt && Number(tb) > 0 && Number(tbt) > 0) {
      beatsNow = Number(tb);
      beatTypeNow = Number(tbt);
    }
  }
  const beams = computeBeams(events, beatsNow, beatTypeNow, tupletStart, tupletStop);

  // Les notes s'insèrent avant la barre de droite ; une barre de gauche (reprise `||:`) reste en tête.
  const barline = Array.from(targetMeasure.querySelectorAll(":scope > barline")).find(
    (b) => b.getAttribute("location") !== "left",
  );
  for (let i = 0; i < events.length; i += 1) {
    const ev = events[i];
    const noteEl = doc.createElement("note");
    if (ev.is_chord && !ev.is_rest) {
      noteEl.appendChild(doc.createElement("chord"));
    }
    if (ev.is_rest) {
      noteEl.appendChild(doc.createElement("rest"));
    } else {
      const pitchEl = doc.createElement("pitch");
      const stepEl = doc.createElement("step");
      stepEl.textContent = ev.step;
      pitchEl.appendChild(stepEl);
      if (ev.alter !== 0) {
        const alterEl = doc.createElement("alter");
        alterEl.textContent = String(ev.alter);
        pitchEl.appendChild(alterEl);
      }
      const octEl = doc.createElement("octave");
      octEl.textContent = String(ev.octave);
      pitchEl.appendChild(octEl);
      noteEl.appendChild(pitchEl);
    }
    const durEl = doc.createElement("duration");
    durEl.textContent = String(
      Math.max(1, Math.round((ev.duration_ticks * effectiveDiv) / 48)),
    );
    noteEl.appendChild(durEl);

    if (!ev.is_rest) {
      if (ev.tie_stop) {
        const t = doc.createElement("tie");
        t.setAttribute("type", "stop");
        noteEl.appendChild(t);
      }
      if (ev.tie_start) {
        const t = doc.createElement("tie");
        t.setAttribute("type", "start");
        noteEl.appendChild(t);
      }
    }

    const voiceEl = doc.createElement("voice");
    voiceEl.textContent = "1";
    noteEl.appendChild(voiceEl);

    const typeEl = doc.createElement("type");
    typeEl.textContent = ev.note_type || "quarter";
    noteEl.appendChild(typeEl);

    for (let d = 0; d < (ev.dots || 0); d += 1) {
      noteEl.appendChild(doc.createElement("dot"));
    }

    if (
      ev.tuplet_actual &&
      ev.tuplet_normal &&
      ev.tuplet_actual > 0 &&
      ev.tuplet_normal > 0 &&
      ev.tuplet_actual !== ev.tuplet_normal
    ) {
      const tm = doc.createElement("time-modification");
      const act = doc.createElement("actual-notes");
      act.textContent = String(ev.tuplet_actual);
      const norm = doc.createElement("normal-notes");
      norm.textContent = String(ev.tuplet_normal);
      tm.appendChild(act);
      tm.appendChild(norm);
      noteEl.appendChild(tm);
    }

    const beamState = beams[i];
    if (beamState) {
      const beamEl = doc.createElement("beam");
      beamEl.setAttribute("number", "1");
      beamEl.textContent = beamState;
      noteEl.appendChild(beamEl);
    }

    const hasTieNotations = !ev.is_rest && (ev.tie_start || ev.tie_stop || ev.slur_start || ev.slur_stop);
    const hasTupNotations = tupletStart.has(i) || tupletStop.has(i);
    if (hasTieNotations || hasTupNotations) {
      const notations = doc.createElement("notations");
      if (!ev.is_rest && ev.tie_stop) {
        const t = doc.createElement("tied");
        t.setAttribute("type", "stop");
        notations.appendChild(t);
      }
      if (!ev.is_rest && ev.tie_start) {
        const t = doc.createElement("tied");
        t.setAttribute("type", "start");
        notations.appendChild(t);
      }
      for (const kind of ["stop", "start"] as const) {
        if (!ev.is_rest && (kind === "stop" ? ev.slur_stop : ev.slur_start)) {
          const sl = doc.createElement("slur");
          sl.setAttribute("type", kind);
          sl.setAttribute("number", "1");
          notations.appendChild(sl);
        }
      }
      if (tupletStart.has(i)) {
        const tp = doc.createElement("tuplet");
        tp.setAttribute("type", "start");
        tp.setAttribute("bracket", "yes");
        notations.appendChild(tp);
      }
      if (tupletStop.has(i)) {
        const tp = doc.createElement("tuplet");
        tp.setAttribute("type", "stop");
        notations.appendChild(tp);
      }
      noteEl.appendChild(notations);
    }

    if (barline) {
      targetMeasure.insertBefore(noteEl, barline);
    } else {
      targetMeasure.appendChild(noteEl);
    }
  }

  // Couplet 1 : syllabique recalculée d'après les tirets et la mesure précédente.
  let inWord = false;
  for (let back = 1; back <= 8 && targetIdx - back >= 0; back += 1) {
    const lyrics = firstVerseLyricsOf(measures[targetIdx - back]);
    if (lyrics.length > 0) {
      const syl = lyrics[lyrics.length - 1].querySelector(":scope > syllabic")?.textContent?.trim();
      inWord = syl === "begin" || syl === "middle";
      break;
    }
  }
  const mainNotes = Array.from(targetMeasure.children).filter(
    (el) =>
      el.tagName === "note" && !el.querySelector(":scope > rest, :scope > chord, :scope > grace"),
  );
  const sungEvents = events.filter((ev) => !ev.is_rest && !ev.is_chord);
  sungEvents.forEach((ev, k) => {
    const parsed = parseLyricDisplay(ev.lyric);
    const noteEl = mainNotes[k];
    if (!parsed || !noteEl) return;
    const lyricEl = doc.createElement("lyric");
    lyricEl.setAttribute("number", "1");
    const sylEl = doc.createElement("syllabic");
    sylEl.textContent = syllabicFor(inWord, parsed.hyphenAfter);
    const textEl = doc.createElement("text");
    textEl.textContent = parsed.text;
    lyricEl.append(sylEl, textEl);
    if (parsed.extend) lyricEl.appendChild(doc.createElement("extend"));
    noteEl.appendChild(lyricEl);
    inWord = parsed.hyphenAfter;
  });

  Array.from(targetMeasure.children)
    .filter(isSungNote)
    .forEach((noteEl, k) => {
      for (const lyric of previousLyrics[k] ?? []) {
        noteEl.appendChild(lyric);
      }
    });

  // Un tiret ajouté ou retiré en fin de mesure change le statut de la syllabe suivante.
  for (let ahead = 1; ahead <= 8 && targetIdx + ahead < measures.length; ahead += 1) {
    const nextLyric = firstVerseLyricsOf(measures[targetIdx + ahead])[0];
    if (!nextLyric) continue;
    let sylEl = nextLyric.querySelector(":scope > syllabic");
    const cur = sylEl?.textContent?.trim() ?? "single";
    const wanted = syllabicFor(inWord, cur === "begin" || cur === "middle");
    if (wanted !== cur) {
      if (!sylEl) {
        sylEl = doc.createElement("syllabic");
        nextLyric.insertBefore(sylEl, nextLyric.firstChild);
      }
      sylEl.textContent = wanted;
    }
    break;
  }

  // Synchronise les liaisons inter-mesures (`M` -> `M+1` et `M` -> `M-1`) en mode Web PWA.
  const ensureTieTag = (
    noteEl: Element,
    type: "start" | "stop",
    enable: boolean,
  ) => {
    const existingTie = Array.from(noteEl.children).find(
      (c) => c.tagName === "tie" && c.getAttribute("type") === type,
    );
    if (enable && !existingTie) {
      const t = doc.createElement("tie");
      t.setAttribute("type", type);
      const voiceEl = noteEl.querySelector(":scope > voice");
      if (voiceEl) noteEl.insertBefore(t, voiceEl);
      else noteEl.appendChild(t);
    } else if (!enable && existingTie) {
      existingTie.remove();
    }

    let notations = noteEl.querySelector(":scope > notations");
    const existingTied = notations
      ? Array.from(notations.children).find(
          (c) => c.tagName === "tied" && c.getAttribute("type") === type,
        )
      : null;
    if (enable && !existingTied) {
      if (!notations) {
        notations = doc.createElement("notations");
        noteEl.appendChild(notations);
      }
      const td = doc.createElement("tied");
      td.setAttribute("type", type);
      notations.appendChild(td);
    } else if (!enable && existingTied) {
      existingTied.remove();
      if (notations && notations.children.length === 0) {
        notations.remove();
      }
    }
  };

  const setNoteAlter = (noteEl: Element, alter: number) => {
    const pitchEl = noteEl.querySelector(":scope > pitch");
    if (!pitchEl) return;
    let alterEl = pitchEl.querySelector(":scope > alter");
    if (alter === 0) {
      alterEl?.remove();
    } else {
      if (!alterEl) {
        alterEl = doc.createElement("alter");
        const octEl = pitchEl.querySelector(":scope > octave");
        if (octEl) pitchEl.insertBefore(alterEl, octEl);
        else pitchEl.appendChild(alterEl);
      }
      alterEl.textContent = String(alter);
    }
  };

  // Avant : dernière note de M -> première note (et chaîne liée) de M+1
  const nextMeasure = measures[targetIdx + 1];
  if (nextMeasure && syncAdjacent) {
    const nextNotes = Array.from(nextMeasure.querySelectorAll(":scope > note"));
    const firstNext = nextNotes[0];
    const lastCur = events[events.length - 1];
    if (firstNext && !firstNext.querySelector(":scope > rest")) {
      const nStep = firstNext.querySelector(":scope > pitch > step")?.textContent?.trim();
      const nOct = Number(firstNext.querySelector(":scope > pitch > octave")?.textContent ?? "4");
      if (
        lastCur &&
        !lastCur.is_rest &&
        lastCur.tie_start &&
        nStep === lastCur.step &&
        nOct === lastCur.octave
      ) {
        ensureTieTag(firstNext, "stop", true);
        setNoteAlter(firstNext, lastCur.alter);
        // Propage l'altération sur les notes liées suivantes dans M+1
        let k = 0;
        while (
          k + 1 < nextNotes.length &&
          Array.from(nextNotes[k].children).some(
            (c) => c.tagName === "tie" && c.getAttribute("type") === "start",
          )
        ) {
          const cand = nextNotes[k + 1];
          const cStep = cand.querySelector(":scope > pitch > step")?.textContent?.trim();
          const cOct = Number(cand.querySelector(":scope > pitch > octave")?.textContent ?? "4");
          const hasStop = Array.from(cand.children).some(
            (c) => c.tagName === "tie" && c.getAttribute("type") === "stop",
          );
          if (cStep === lastCur.step && cOct === lastCur.octave && hasStop) {
            setNoteAlter(cand, lastCur.alter);
            k += 1;
          } else {
            break;
          }
        }
      } else {
        ensureTieTag(firstNext, "stop", false);
      }
    }
  }

  // Arrière : première note de M -> dernière note de M-1
  const prevMeasure = targetIdx > 0 ? measures[targetIdx - 1] : null;
  if (prevMeasure && syncAdjacent) {
    const prevNotes = Array.from(prevMeasure.querySelectorAll(":scope > note"));
    const lastPrev = prevNotes[prevNotes.length - 1];
    const firstCur = events[0];
    if (lastPrev && !lastPrev.querySelector(":scope > rest")) {
      const pStep = lastPrev.querySelector(":scope > pitch > step")?.textContent?.trim();
      const pOct = Number(lastPrev.querySelector(":scope > pitch > octave")?.textContent ?? "4");
      const shouldTie = Boolean(
        firstCur &&
          !firstCur.is_rest &&
          firstCur.tie_stop &&
          pStep === firstCur.step &&
          pOct === firstCur.octave,
      );
      ensureTieTag(lastPrev, "start", shouldTie);
    }
  }

  // Liaisons de phrasé à cheval sur une barre : la mesure voisine ne suit que si l'édition a
  // ajouté ou retiré la liaison du bord (les longues liaisons existantes restent intactes).
  const ensureSlurTag = (noteEl: Element, type: "start" | "stop", enable: boolean) => {
    let notations = noteEl.querySelector(":scope > notations");
    const existing = notations
      ? Array.from(notations.children).filter((c) => c.tagName === "slur" && c.getAttribute("type") === type)
      : [];
    if (enable && existing.length === 0) {
      if (!notations) {
        notations = doc.createElement("notations");
        noteEl.appendChild(notations);
      }
      const sl = doc.createElement("slur");
      sl.setAttribute("type", type);
      sl.setAttribute("number", "1");
      notations.appendChild(sl);
    } else if (!enable && existing.length > 0) {
      existing.forEach((e) => e.remove());
      if (notations && notations.children.length === 0) notations.remove();
    }
  };
  const isNote = (n: Element) => !n.querySelector(":scope > rest") && !n.querySelector(":scope > grace");
  const newEdges = edgeOnsetGroups(events);
  const newSlurOut = newEdges.last.some((e) => !e.is_rest && e.slur_start);
  const newSlurIn = newEdges.first.some((e) => !e.is_rest && e.slur_stop);
  if (syncAdjacent && newSlurOut !== oldSlurOut && nextMeasure) {
    const firstNote = Array.from(nextMeasure.querySelectorAll(":scope > note")).find(isNote);
    if (firstNote) ensureSlurTag(firstNote, "stop", newSlurOut);
  }
  if (syncAdjacent && newSlurIn !== oldSlurIn && prevMeasure) {
    const notes = Array.from(prevMeasure.querySelectorAll(":scope > note")).filter(
      (n) => !n.querySelector(":scope > grace"),
    );
    // Dernier groupe d'attaque : on remonte les notes d'accord jusqu'à la note principale.
    let k = notes.length - 1;
    while (k > 0 && notes[k].querySelector(":scope > chord")) k -= 1;
    const lastNote = notes[k];
    if (lastNote && isNote(lastNote)) ensureSlurTag(lastNote, "start", newSlurIn);
  }

  return new XMLSerializer().serializeToString(doc);
}
