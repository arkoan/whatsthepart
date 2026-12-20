import { useCallback, useEffect, useRef, useState } from "react";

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
  initialBpm?: number;
  totalBeats?: number;
  onBpmChange?: (bpm: number) => void;
}

export interface UseTempoTapResult {
  currentBeat: number;
  bpm: number;
  isRunning: boolean;
  lastFeedback: TempoTapFeedback | null;
  start: (fromBeat?: number) => void;
  pause: () => void;
  stop: () => void;
  seekToBeat: (beat: number) => void;
  setManualBpm: (bpm: number, silent?: boolean) => void;
  resetTapAnchor: () => void;
  handleNoteTap: (beatPosition: number, nowMs?: number) => TempoTapFeedback;
}

interface AnchorState {
  beat: number;
  timeMs: number;
}

function clampBpm(value: number): number {
  return Math.max(MIN_TEMPO_BPM, Math.min(MAX_TEMPO_BPM, value));
}

/**
 * Hook de suivi de tempo temps réel (60 fps via `requestAnimationFrame`)
 * avec recalage tactile au 1er tap et déduction automatique du BPM au 2e tap :
 * - b(t) = b_anchor + (t - t_anchor) * (BPM / 60)
 * - Garde-fou : BPM brut hors [30, 220], delta > 12 s ou retour en arrière -> recalage simple
 * - Lissage pondéré : 0.65 * BPM_raw + 0.35 * BPM_current
 */
export function useTempoTap(
  options: UseTempoTapOptions = {},
): UseTempoTapResult {
  const { initialBpm = 90, totalBeats, onBpmChange } = options;

  const [bpm, setBpm] = useState<number>(() => clampBpm(initialBpm));
  const [currentBeat, setCurrentBeat] = useState<number>(0);
  const [isRunning, setIsRunning] = useState<boolean>(false);
  const [lastFeedback, setLastFeedback] = useState<TempoTapFeedback | null>(
    null,
  );

  const bpmRef = useRef<number>(clampBpm(initialBpm));
  const currentBeatRef = useRef<number>(0);
  const isRunningRef = useRef<boolean>(false);
  const playbackAnchorRef = useRef<AnchorState>({
    beat: 0,
    timeMs: performance.now(),
  });
  const lastTapRef = useRef<AnchorState | null>(null);
  const rafIdRef = useRef<number | null>(null);
  const onBpmChangeRef = useRef(onBpmChange);
  onBpmChangeRef.current = onBpmChange;

  useEffect(() => {
    const clamped = clampBpm(initialBpm);
    bpmRef.current = clamped;
    setBpm(clamped);
    if (isRunningRef.current) {
      playbackAnchorRef.current = {
        beat: currentBeatRef.current,
        timeMs: performance.now(),
      };
    }
  }, [initialBpm]);

  useEffect(() => {
    if (!isRunning) {
      if (rafIdRef.current !== null) {
        cancelAnimationFrame(rafIdRef.current);
        rafIdRef.current = null;
      }
      return;
    }

    const tick = (nowMs: number) => {
      const elapsedSec = Math.max(
        0,
        (nowMs - playbackAnchorRef.current.timeMs) / 1000,
      );
      let nextBeat =
        playbackAnchorRef.current.beat + elapsedSec * (bpmRef.current / 60);

      if (totalBeats !== undefined && totalBeats > 0 && nextBeat >= totalBeats) {
        nextBeat = totalBeats;
        currentBeatRef.current = nextBeat;
        setCurrentBeat(nextBeat);
        isRunningRef.current = false;
        setIsRunning(false);
        return;
      }

      currentBeatRef.current = nextBeat;
      setCurrentBeat(nextBeat);
      rafIdRef.current = requestAnimationFrame(tick);
    };

    rafIdRef.current = requestAnimationFrame(tick);

    return () => {
      if (rafIdRef.current !== null) {
        cancelAnimationFrame(rafIdRef.current);
        rafIdRef.current = null;
      }
    };
  }, [isRunning, totalBeats]);

  const start = useCallback((fromBeat?: number) => {
    const startBeat = Math.max(0, fromBeat ?? currentBeatRef.current);
    const now = performance.now();
    currentBeatRef.current = startBeat;
    playbackAnchorRef.current = { beat: startBeat, timeMs: now };
    setCurrentBeat(startBeat);
    isRunningRef.current = true;
    setIsRunning(true);
  }, []);

  const pause = useCallback(() => {
    isRunningRef.current = false;
    setIsRunning(false);
    lastTapRef.current = null;
  }, []);

  const stop = useCallback(() => {
    isRunningRef.current = false;
    setIsRunning(false);
    currentBeatRef.current = 0;
    playbackAnchorRef.current = { beat: 0, timeMs: performance.now() };
    lastTapRef.current = null;
    setCurrentBeat(0);
  }, []);

  const seekToBeat = useCallback((beat: number) => {
    const clampedBeat = Math.max(0, beat);
    const now = performance.now();
    currentBeatRef.current = clampedBeat;
    playbackAnchorRef.current = { beat: clampedBeat, timeMs: now };
    lastTapRef.current = null;
    setCurrentBeat(clampedBeat);
  }, []);

  const setManualBpm = useCallback((nextBpm: number, silent = false) => {
    const clamped = Math.round(clampBpm(nextBpm) * 10) / 10;
    const now = performance.now();
    if (isRunningRef.current) {
      const elapsedSec = Math.max(
        0,
        (now - playbackAnchorRef.current.timeMs) / 1000,
      );
      const exactBeat =
        playbackAnchorRef.current.beat + elapsedSec * (bpmRef.current / 60);
      currentBeatRef.current = exactBeat;
      playbackAnchorRef.current = { beat: exactBeat, timeMs: now };
    }
    bpmRef.current = clamped;
    setBpm(clamped);
    if (!silent) {
      onBpmChangeRef.current?.(clamped);
    }
  }, []);

  const resetTapAnchor = useCallback(() => {
    lastTapRef.current = null;
  }, []);

  const handleNoteTap = useCallback(
    (beatPosition: number, nowMs: number = performance.now()): TempoTapFeedback => {
      const prevTap = lastTapRef.current;
      const targetBeat = Math.max(0, beatPosition);

      // Mise à jour immédiate de la position du curseur sur la note touchée.
      currentBeatRef.current = targetBeat;
      playbackAnchorRef.current = { beat: targetBeat, timeMs: nowMs };
      setCurrentBeat(targetBeat);

      const isFirstOrExpired =
        prevTap === null ||
        nowMs - prevTap.timeMs <= 0 ||
        nowMs - prevTap.timeMs > TAP_TIMEOUT_MS ||
        targetBeat <= prevTap.beat;

      if (isFirstOrExpired) {
        lastTapRef.current = { beat: targetBeat, timeMs: nowMs };
        const feedback: TempoTapFeedback = {
          kind: "reanchor",
          bpm: bpmRef.current,
          beatPosition: targetBeat,
          timestampMs: nowMs,
        };
        setLastFeedback(feedback);
        return feedback;
      }

      const deltaBeats = targetBeat - prevTap.beat;
      const deltaSec = (nowMs - prevTap.timeMs) / 1000;
      const rawBpm = (deltaBeats / deltaSec) * 60;

      // Garde-fou [30, 220] BPM : hors plage -> simple recalage sans modifier le BPM.
      if (rawBpm < MIN_TEMPO_BPM || rawBpm > MAX_TEMPO_BPM) {
        lastTapRef.current = { beat: targetBeat, timeMs: nowMs };
        const feedback: TempoTapFeedback = {
          kind: "reanchor",
          bpm: bpmRef.current,
          rawBpm,
          beatPosition: targetBeat,
          timestampMs: nowMs,
        };
        setLastFeedback(feedback);
        return feedback;
      }

      const smoothedBpm =
        Math.round(
          (BPM_RAW_WEIGHT * rawBpm + BPM_CURRENT_WEIGHT * bpmRef.current) * 10,
        ) / 10;

      bpmRef.current = smoothedBpm;
      lastTapRef.current = { beat: targetBeat, timeMs: nowMs };
      setBpm(smoothedBpm);
      onBpmChangeRef.current?.(smoothedBpm);

      const feedback: TempoTapFeedback = {
        kind: "tempo_updated",
        bpm: smoothedBpm,
        rawBpm: Math.round(rawBpm * 10) / 10,
        beatPosition: targetBeat,
        timestampMs: nowMs,
      };
      setLastFeedback(feedback);
      return feedback;
    },
    [],
  );

  return {
    currentBeat,
    bpm,
    isRunning,
    lastFeedback,
    start,
    pause,
    stop,
    seekToBeat,
    setManualBpm,
    resetTapAnchor,
    handleNoteTap,
  };
}
