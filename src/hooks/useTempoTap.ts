import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type { MeasureEntry, MetronomeSound, NoteEntry } from "../types/choral";
import { parseMeasureStructure, type MeasureStructure } from "../services/performance";
import {
  PlaybackScheduler,
  VOICE_BPM_TOLERANCE,
  type LoopRange,
  type ProgressiveTempo,
  type VoiceTrack,
} from "../services/playbackScheduler";

export const MIN_TEMPO_BPM = 30;
export const MAX_TEMPO_BPM = 220;
export const TAP_TIMEOUT_MS = 12_000;
export const BPM_RAW_WEIGHT = 0.65;
export const BPM_CURRENT_WEIGHT = 0.35;

export interface TempoTapFeedback {
  kind: "reanchor" | "tempo_updated";
  bpm: number;
  rawBpm?: number;
  beatPosition: number;
  timestampMs: number;
}

export interface UseTempoTapOptions {
  adapter: PlatformAdapter;
  initialBpm?: number;
  notes: NoteEntry[];
  measures: MeasureEntry[];
  musicxml: string;
  /** Appelé quand le tempo de référence change (saisie, `- / +`, double-tap). */
  onBpmChange?: (bpm: number) => void;
  /** Pistes chantées générées (`null` = instruments seuls). */
  voiceTrack?: VoiceTrack | null;
}

export interface UseTempoTapResult {
  /** Position du curseur rouge (noires, partition gravée). */
  currentBeat: number;
  /** Tempo de référence du morceau (enregistré). */
  bpm: number;
  /** Tempo réellement joué = `bpm × tempoFactor`. */
  effectiveBpm: number;
  tempoFactor: number;
  /** La lecture utilise les pistes chantées (tempo effectif = tempo de génération). */
  voiceActive: boolean;
  isRunning: boolean;
  isCountingIn: boolean;
  lastFeedback: TempoTapFeedback | null;
  metronome: boolean;
  /** Volume des clics (métronome et décompte), 0 à 1. */
  metronomeLevel: number;
  metronomeSound: MetronomeSound;
  countIn: boolean;
  loop: LoopRange | null;
  loopProgressive: ProgressiveTempo | null;
  loopPass: number;
  structure: MeasureStructure[];
  start: (fromBeat?: number) => void;
  pause: () => void;
  stop: () => void;
  seekToBeat: (beat: number) => void;
  setManualBpm: (bpm: number, silent?: boolean) => void;
  setTempoFactor: (factor: number) => void;
  setMetronome: (on: boolean) => void;
  setMetronomeLevel: (level: number) => void;
  setMetronomeSound: (sound: MetronomeSound) => void;
  /** Joue un clic accentué au volume courant (réglage du volume). */
  playTestClick: () => void;
  setCountIn: (on: boolean) => void;
  setLoop: (range: LoopRange | null, progressive?: ProgressiveTempo | null) => void;
  /** Glisser-déposer du curseur en cours : la lecture se tait puis reprend au relâchement. */
  setScrubbing: (scrubbing: boolean) => void;
  resetTapAnchor: () => void;
  handleNoteTap: (beatPosition: number, nowMs?: number) => TempoTapFeedback;
}

interface TapAnchor {
  perf: number;
  timeMs: number;
}

function clampBpm(value: number): number {
  return Math.max(MIN_TEMPO_BPM, Math.min(MAX_TEMPO_BPM, value));
}

const PREFS_KEY = "whatsthepart_playback_prefs_v1";

interface PlaybackPrefs {
  metronome: boolean;
  countIn: boolean;
  /** Volume des clics (métronome et décompte), 0 à 1. */
  metronomeLevel: number;
  metronomeSound: MetronomeSound;
}

const DEFAULT_METRONOME_LEVEL = 0.7;
const METRONOME_SOUNDS: MetronomeSound[] = ["beep", "wood", "tick"];

function readPrefs(): PlaybackPrefs {
  try {
    const raw = window.localStorage.getItem(PREFS_KEY);
    if (raw) {
      const p = JSON.parse(raw) as Partial<PlaybackPrefs>;
      const level = typeof p.metronomeLevel === "number" ? p.metronomeLevel : DEFAULT_METRONOME_LEVEL;
      return {
        metronome: Boolean(p.metronome),
        countIn: Boolean(p.countIn),
        metronomeLevel: Math.max(0, Math.min(1, level)),
        metronomeSound: METRONOME_SOUNDS.includes(p.metronomeSound as MetronomeSound)
          ? (p.metronomeSound as MetronomeSound)
          : "beep",
      };
    }
  } catch {
    // Stockage indisponible : valeurs par défaut.
  }
  return {
    metronome: false,
    countIn: false,
    metronomeLevel: DEFAULT_METRONOME_LEVEL,
    metronomeSound: "beep",
  };
}

function writePrefs(patch: Partial<PlaybackPrefs>): void {
  try {
    window.localStorage.setItem(PREFS_KEY, JSON.stringify({ ...readPrefs(), ...patch }));
  } catch {
    // Stockage indisponible : préférence non mémorisée.
  }
}

/**
 * Lecture de la partition : séquenceur audio indépendant du rendu (`PlaybackScheduler`),
 * reprises dépliées, tempo en %, métronome, décompte, boucle A–B (progressive) et suivi au toucher :
 * - 1er tap (ou retour en arrière, > 12 s, BPM hors [30, 220]) : simple recalage ;
 * - 2e tap : BPM brut lissé `0.65 × brut + 0.35 × actuel` (mesuré en temps d'exécution, reprises comprises).
 */
export function useTempoTap(options: UseTempoTapOptions): UseTempoTapResult {
  const { adapter, initialBpm = 90, notes, measures, musicxml, onBpmChange, voiceTrack } = options;

  const schedulerRef = useRef<PlaybackScheduler | null>(null);
  if (schedulerRef.current === null) {
    schedulerRef.current = new PlaybackScheduler({
      schedule: (events) => void adapter.schedulePlaybackEvents(events),
      clearScheduled: () => void adapter.clearScheduledPlayback(),
      stopAll: () => void adapter.stopAllNotes(false),
    });
  }
  const scheduler = schedulerRef.current;

  const [bpm, setBpm] = useState<number>(() => clampBpm(initialBpm));
  const [tempoFactor, setTempoFactorState] = useState<number>(1);
  const [currentBeat, setCurrentBeat] = useState<number>(0);
  const [isRunning, setIsRunning] = useState<boolean>(false);
  const [isCountingIn, setIsCountingIn] = useState<boolean>(false);
  const [lastFeedback, setLastFeedback] = useState<TempoTapFeedback | null>(null);
  const initialPrefs = useMemo(readPrefs, []);
  const [metronome, setMetronomeState] = useState<boolean>(initialPrefs.metronome);
  const [countIn, setCountInState] = useState<boolean>(initialPrefs.countIn);
  const [metronomeLevel, setMetronomeLevelState] = useState<number>(initialPrefs.metronomeLevel);
  const [metronomeSound, setMetronomeSoundState] = useState<MetronomeSound>(
    initialPrefs.metronomeSound,
  );
  const [loop, setLoopState] = useState<LoopRange | null>(null);
  const [loopProgressive, setLoopProgressive] = useState<ProgressiveTempo | null>(null);
  const [loopPass, setLoopPass] = useState<number>(0);

  const bpmRef = useRef<number>(clampBpm(initialBpm));
  const countInRef = useRef<boolean>(initialPrefs.countIn);
  const lastTapRef = useRef<TapAnchor | null>(null);
  const scrubResumeRef = useRef<boolean>(false);
  const onBpmChangeRef = useRef(onBpmChange);
  onBpmChangeRef.current = onBpmChange;

  const structure = useMemo(() => parseMeasureStructure(musicxml), [musicxml]);

  // Synchronise l'état React avec le séquenceur (fin du morceau, passage de boucle, tempo progressif).
  const syncFromScheduler = useCallback(() => {
    setIsRunning(scheduler.isRunning);
    setIsCountingIn(scheduler.isCountingIn);
    setTempoFactorState(scheduler.tempoFactor);
    setLoopPass(scheduler.loopPass);
    setCurrentBeat(scheduler.currentScoreBeat());
  }, [scheduler]);

  useEffect(() => {
    scheduler.onChange = syncFromScheduler;
    return () => {
      scheduler.onChange = null;
    };
  }, [scheduler, syncFromScheduler]);

  useEffect(() => () => scheduler.dispose(), [scheduler]);

  const voiceKey = voiceTrack ? `${voiceTrack.bpm}|${voiceTrack.partIds.join(",")}` : "";
  useEffect(() => {
    scheduler.setVoiceTrack(voiceTrack ?? null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scheduler, voiceKey]);

  useEffect(() => {
    scheduler.setScore(
      notes,
      measures.map((m) => ({ startBeat: m.startBeat, endBeat: m.endBeat })),
      structure,
    );
  }, [scheduler, notes, measures, structure]);

  useEffect(() => {
    const clamped = clampBpm(initialBpm);
    bpmRef.current = clamped;
    setBpm(clamped);
    scheduler.setBpm(clamped);
  }, [initialBpm, scheduler]);

  useEffect(() => {
    scheduler.setMetronome(metronome);
  }, [metronome, scheduler]);

  useEffect(() => {
    scheduler.setMetronomeLevel(metronomeLevel);
  }, [metronomeLevel, scheduler]);

  useEffect(() => {
    scheduler.setMetronomeSound(metronomeSound);
  }, [metronomeSound, scheduler]);

  // Affichage du curseur (60 fps) : simple lecture de l'horloge du séquenceur.
  useEffect(() => {
    if (!isRunning) return;
    let raf = 0;
    const frame = () => {
      setCurrentBeat(scheduler.currentScoreBeat());
      setIsCountingIn(scheduler.isCountingIn);
      if (scheduler.isRunning) {
        raf = requestAnimationFrame(frame);
      } else {
        syncFromScheduler();
      }
    };
    raf = requestAnimationFrame(frame);
    return () => cancelAnimationFrame(raf);
  }, [isRunning, scheduler, syncFromScheduler]);

  const start = useCallback(
    (fromBeat?: number) => {
      scheduler.start(Math.max(0, fromBeat ?? scheduler.currentScoreBeat()), {
        countIn: countInRef.current,
      });
      lastTapRef.current = null;
      syncFromScheduler();
    },
    [scheduler, syncFromScheduler],
  );

  const pause = useCallback(() => {
    scheduler.pause();
    lastTapRef.current = null;
    syncFromScheduler();
  }, [scheduler, syncFromScheduler]);

  const stop = useCallback(() => {
    scheduler.pause();
    scheduler.seek(0);
    lastTapRef.current = null;
    syncFromScheduler();
  }, [scheduler, syncFromScheduler]);

  const seekToBeat = useCallback(
    (beat: number) => {
      scheduler.seek(Math.max(0, beat));
      lastTapRef.current = null;
      setCurrentBeat(scheduler.currentScoreBeat());
    },
    [scheduler],
  );

  const setManualBpm = useCallback(
    (nextBpm: number, silent = false) => {
      const clamped = Math.round(clampBpm(nextBpm) * 10) / 10;
      bpmRef.current = clamped;
      setBpm(clamped);
      scheduler.setBpm(clamped);
      if (!silent) onBpmChangeRef.current?.(clamped);
    },
    [scheduler],
  );

  const setTempoFactor = useCallback(
    (factor: number) => {
      scheduler.setTempoFactor(factor);
      setTempoFactorState(scheduler.tempoFactor);
    },
    [scheduler],
  );

  const setMetronome = useCallback((on: boolean) => {
    setMetronomeState(on);
    writePrefs({ metronome: on });
  }, []);

  const setMetronomeLevel = useCallback((level: number) => {
    const l = Math.max(0, Math.min(1, level));
    setMetronomeLevelState(l);
    writePrefs({ metronomeLevel: l });
  }, []);

  const setMetronomeSound = useCallback(
    (sound: MetronomeSound) => {
      setMetronomeSoundState(sound);
      writePrefs({ metronomeSound: sound });
      scheduler.setMetronomeSound(sound);
      // Aperçu immédiat : temps fort puis temps faible.
      void adapter.schedulePlaybackEvents([
        { kind: "click", delay_ms: 0, accent: true, level: scheduler.metronomeLevel, sound },
        { kind: "click", delay_ms: 320, accent: false, level: scheduler.metronomeLevel, sound },
      ]);
    },
    [adapter, scheduler],
  );

  const playTestClick = useCallback(() => {
    void adapter.schedulePlaybackEvents([
      {
        kind: "click",
        delay_ms: 0,
        accent: true,
        level: scheduler.metronomeLevel,
        sound: scheduler.metronomeSound,
      },
    ]);
  }, [adapter, scheduler]);

  const setCountIn = useCallback((on: boolean) => {
    countInRef.current = on;
    setCountInState(on);
    writePrefs({ countIn: on });
  }, []);

  const setLoop = useCallback(
    (range: LoopRange | null, progressive: ProgressiveTempo | null = null) => {
      scheduler.setLoop(range, progressive);
      setLoopState(range);
      setLoopProgressive(range ? progressive : null);
      syncFromScheduler();
    },
    [scheduler, syncFromScheduler],
  );

  const setScrubbing = useCallback(
    (scrubbing: boolean) => {
      if (scrubbing) {
        scrubResumeRef.current = scheduler.isRunning;
        if (scheduler.isRunning) scheduler.pause();
      } else if (scrubResumeRef.current) {
        scrubResumeRef.current = false;
        scheduler.start(scheduler.currentScoreBeat());
      }
      syncFromScheduler();
    },
    [scheduler, syncFromScheduler],
  );

  const resetTapAnchor = useCallback(() => {
    lastTapRef.current = null;
  }, []);

  const handleNoteTap = useCallback(
    (beatPosition: number, nowMs: number = performance.now()): TempoTapFeedback => {
      const prevTap = lastTapRef.current;
      const targetBeat = Math.max(0, beatPosition);
      // Position d'exécution de la note touchée (occurrence la plus proche, reprises comprises).
      const targetPerf = scheduler.perfForScore(targetBeat);
      scheduler.seek(targetBeat);
      setCurrentBeat(scheduler.currentScoreBeat());

      const reanchor = (rawBpm?: number): TempoTapFeedback => {
        lastTapRef.current = { perf: targetPerf, timeMs: nowMs };
        const feedback: TempoTapFeedback = {
          kind: "reanchor",
          bpm: bpmRef.current,
          rawBpm,
          beatPosition: targetBeat,
          timestampMs: nowMs,
        };
        setLastFeedback(feedback);
        return feedback;
      };

      if (
        prevTap === null ||
        nowMs - prevTap.timeMs <= 0 ||
        nowMs - prevTap.timeMs > TAP_TIMEOUT_MS ||
        targetPerf <= prevTap.perf
      ) {
        return reanchor();
      }

      const rawBpm = ((targetPerf - prevTap.perf) / ((nowMs - prevTap.timeMs) / 1000)) * 60;
      if (rawBpm < MIN_TEMPO_BPM || rawBpm > MAX_TEMPO_BPM) {
        return reanchor(rawBpm);
      }

      // Le BPM mesuré est le tempo réellement chanté : le tempo de référence en est déduit (÷ tempo %).
      const factor = scheduler.tempoFactor;
      const smoothedEffective =
        BPM_RAW_WEIGHT * rawBpm + BPM_CURRENT_WEIGHT * bpmRef.current * factor;
      const nextBpm = Math.round(clampBpm(smoothedEffective / factor) * 10) / 10;
      bpmRef.current = nextBpm;
      setBpm(nextBpm);
      scheduler.setBpm(nextBpm);
      onBpmChangeRef.current?.(nextBpm);
      lastTapRef.current = { perf: targetPerf, timeMs: nowMs };

      const feedback: TempoTapFeedback = {
        kind: "tempo_updated",
        bpm: nextBpm,
        rawBpm: Math.round(rawBpm * 10) / 10,
        beatPosition: targetBeat,
        timestampMs: nowMs,
      };
      setLastFeedback(feedback);
      return feedback;
    },
    [scheduler],
  );

  return {
    currentBeat,
    bpm,
    effectiveBpm: bpm * tempoFactor,
    tempoFactor,
    voiceActive: Boolean(voiceTrack && Math.abs(bpm * tempoFactor - voiceTrack.bpm) <= VOICE_BPM_TOLERANCE),
    isRunning,
    isCountingIn,
    lastFeedback,
    metronome,
    metronomeLevel,
    metronomeSound,
    countIn,
    loop,
    loopProgressive,
    loopPass,
    structure,
    start,
    pause,
    stop,
    seekToBeat,
    setManualBpm,
    setTempoFactor,
    setMetronome,
    setMetronomeLevel,
    setMetronomeSound,
    playTestClick,
    setCountIn,
    setLoop,
    setScrubbing,
    resetTapAnchor,
    handleNoteTap,
  };
}
