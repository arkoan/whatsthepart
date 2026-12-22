import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  Loader2,
  Music,
  Plus,
  RefreshCw,
  RotateCcw,
  Sparkles,
  Trash2,
  Volume2,
  X,
} from "lucide-react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type {
  EditableMeasureEvent,
  MeasureAttributeOverride,
  OmrReanalyzeCandidate,
  OmrReanalyzeMeasureResult,
  OmrReanalyzeOptions,
  PartConfig,
} from "../types/choral";

interface MeasureRepairModalProps {
  isOpen: boolean;
  adapter: PlatformAdapter;
  projectPath: string | null;
  musicxml: string;
  parts: PartConfig[];
  initialPartId: string;
  initialMeasureNumber: number;
  totalMeasures: number;
  bpm: number;
  onClose: () => void;
  onMeasureApplied: (
    updatedMusicXml: string,
    partLabel: string,
    measureNumber: number,
  ) => void;
}

const DEFAULT_OPTIONS: OmrReanalyzeOptions = {
  mask_lyrics: false,
  faint_scan: false,
  heavy_ink: false,
  force_monophonic: true,
  include_staff_context: false,
  reanalyze_attributes: false,
};

const KEY_SIGNATURE_CHOICES: { fifths: number; label: string }[] = [
  { fifths: -7, label: "7 ♭ (Do♭ / la♭)" },
  { fifths: -6, label: "6 ♭ (Sol♭ / mi♭)" },
  { fifths: -5, label: "5 ♭ (Ré♭ / si♭)" },
  { fifths: -4, label: "4 ♭ (La♭ / fa)" },
  { fifths: -3, label: "3 ♭ (Mi♭ / do)" },
  { fifths: -2, label: "2 ♭ (Si♭ / sol)" },
  { fifths: -1, label: "1 ♭ (Fa / ré)" },
  { fifths: 0, label: "0 altération (Do / la)" },
  { fifths: 1, label: "1 ♯ (Sol / mi)" },
  { fifths: 2, label: "2 ♯ (Ré / si)" },
  { fifths: 3, label: "3 ♯ (La / fa♯)" },
  { fifths: 4, label: "4 ♯ (Mi / do♯)" },
  { fifths: 5, label: "5 ♯ (Si / sol♯)" },
  { fifths: 6, label: "6 ♯ (Fa♯ / ré♯)" },
  { fifths: 7, label: "7 ♯ (Do♯ / la♯)" },
];

const TIME_SIGNATURE_CHOICES: {
  beats: number;
  beatType: number;
  label: string;
}[] = [
  { beats: 4, beatType: 4, label: "4/4" },
  { beats: 3, beatType: 4, label: "3/4" },
  { beats: 2, beatType: 4, label: "2/4" },
  { beats: 5, beatType: 4, label: "5/4" },
  { beats: 6, beatType: 4, label: "6/4" },
  { beats: 7, beatType: 4, label: "7/4" },
  { beats: 6, beatType: 8, label: "6/8" },
  { beats: 5, beatType: 8, label: "5/8" },
  { beats: 7, beatType: 8, label: "7/8" },
  { beats: 9, beatType: 8, label: "9/8" },
  { beats: 12, beatType: 8, label: "12/8" },
  { beats: 3, beatType: 8, label: "3/8" },
  { beats: 2, beatType: 2, label: "2/2" },
  { beats: 3, beatType: 2, label: "3/2" },
];

const CLEF_CHOICES: { token: string; label: string }[] = [
  { token: "clef_G2", label: "Clef de Sol" },
  { token: "clef_G2_8vb", label: "Clef de Sol 8vb (Ténor)" },
  { token: "clef_F4", label: "Clef de Fa" },
  { token: "clef_C3", label: "Clef d'Ut 3" },
  { token: "clef_C4", label: "Clef d'Ut 4" },
];

const DIATONIC_STEPS = ["C", "D", "E", "F", "G", "A", "B"] as const;
const STEP_SEMITONES: Record<string, number> = {
  C: 0,
  D: 2,
  E: 4,
  F: 5,
  G: 7,
  A: 9,
  B: 11,
};
const STEP_FRENCH: Record<string, string> = {
  C: "Do",
  D: "Ré",
  E: "Mi",
  F: "Fa",
  G: "Sol",
  A: "La",
  B: "Si",
};

const SHARP_ORDER = ["F", "C", "G", "D", "A", "E", "B"];
const FLAT_ORDER = ["B", "E", "A", "D", "G", "C", "F"];

const DIVISIONS_PER_QUARTER = 48;
const WHOLE_NOTE_TICKS = DIVISIONS_PER_QUARTER * 4; // 192

const DURATION_CHOICES: {
  noteType: string;
  baseTicks: number;
  symbol: string;
  restSymbol: string;
  label: string;
}[] = [
  {
    noteType: "whole",
    baseTicks: 192,
    symbol: "𝅝",
    restSymbol: "𝄻",
    label: "Ronde",
  },
  {
    noteType: "half",
    baseTicks: 96,
    symbol: "𝅗𝅥",
    restSymbol: "𝄼",
    label: "Blanche",
  },
  {
    noteType: "quarter",
    baseTicks: 48,
    symbol: "♩",
    restSymbol: "𝄽",
    label: "Noire",
  },
  {
    noteType: "eighth",
    baseTicks: 24,
    symbol: "♪",
    restSymbol: "𝄾",
    label: "Croche",
  },
  {
    noteType: "16th",
    baseTicks: 12,
    symbol: "♬",
    restSymbol: "𝄿",
    label: "Double-croche",
  },
  {
    noteType: "32nd",
    baseTicks: 6,
    symbol: "𝅘𝅥𝅯",
    restSymbol: "𝅀",
    label: "Triple-croche",
  },
];

// Géométrie de la portée interactive SVG
const STAFF_HEIGHT = 204;
/** Ligne de base des paroles, sous la portée et au-dessus du nom des notes. */
const LYRIC_Y = STAFF_HEIGHT - 32;
const STAFF_Y_TOP = 58;
const STAFF_LINE_GAP = 14;
const STAFF_HALF_STEP = STAFF_LINE_GAP / 2; // 7 px par degré diatonique
const STAFF_Y_BOTTOM = STAFF_Y_TOP + STAFF_LINE_GAP * 4; // 114

function clefBottomDiatonic(clef: string): number {
  if (clef.includes("F4")) return 2 * 7 + 4; // G2 = 18
  if (clef.includes("8vb")) return 3 * 7 + 2; // E3 = 23
  if (clef.includes("C3")) return 3 * 7 + 3; // F3 = 24
  if (clef.includes("C4")) return 3 * 7 + 1; // D3 = 22
  return 4 * 7 + 2; // E4 = 30
}

function pitchToDiatonic(step: string, octave: number): number {
  const idx = DIATONIC_STEPS.indexOf(step as (typeof DIATONIC_STEPS)[number]);
  return octave * 7 + (idx >= 0 ? idx : 0);
}

function diatonicToPitch(diatonic: number): { step: string; octave: number } {
  const clamped = Math.max(10, Math.min(54, diatonic));
  const octave = Math.floor(clamped / 7);
  const stepIdx = ((clamped % 7) + 7) % 7;
  return { step: DIATONIC_STEPS[stepIdx], octave };
}

function defaultAlterForKey(step: string, keyFifths: number): number {
  if (keyFifths > 0) {
    const sharps = SHARP_ORDER.slice(0, Math.min(7, keyFifths));
    return sharps.includes(step) ? 1 : 0;
  }
  if (keyFifths < 0) {
    const flats = FLAT_ORDER.slice(0, Math.min(7, Math.abs(keyFifths)));
    return flats.includes(step) ? -1 : 0;
  }
  return 0;
}

function eventToMidi(ev: EditableMeasureEvent): number {
  const semi = STEP_SEMITONES[ev.step] ?? 0;
  return Math.max(24, Math.min(108, (ev.octave + 1) * 12 + semi + ev.alter));
}

function formatPitchLabel(ev: EditableMeasureEvent): string {
  if (ev.is_rest) return "Silence";
  const acc = ev.alter > 0 ? "♯" : ev.alter < 0 ? "♭" : "";
  const fr = STEP_FRENCH[ev.step] ?? ev.step;
  return `${fr}${acc}${ev.octave}`;
}

function formatClefLabel(clef: string): string {
  if (clef.includes("F4")) return "Clef de Fa";
  if (clef.includes("8vb")) return "Clef de Sol 8vb (Ténor)";
  if (clef.includes("C3")) return "Clef d'Ut 3";
  if (clef.includes("C4")) return "Clef d'Ut 4";
  return "Clef de Sol";
}

function formatKeyLabel(fifths: number): string {
  if (fifths === 0) return "0 altération";
  if (fifths > 0) return `${fifths} ♯`;
  return `${Math.abs(fifths)} ♭`;
}

function computeDurationTicks(
  noteType: string,
  dots: number,
  tupletActual?: number | null,
  tupletNormal?: number | null,
): number {
  const found = DURATION_CHOICES.find((d) => d.noteType === noteType);
  let ticks = found ? found.baseTicks : DIVISIONS_PER_QUARTER;
  if (dots >= 2) ticks = Math.round((ticks * 7) / 4);
  else if (dots === 1) ticks = Math.round((ticks * 3) / 2);
  if (
    tupletActual &&
    tupletNormal &&
    tupletActual > 0 &&
    tupletNormal > 0 &&
    tupletActual !== tupletNormal
  ) {
    ticks = Math.max(1, Math.round((ticks * tupletNormal) / tupletActual));
  }
  return ticks;
}

function isTripletEvent(ev: EditableMeasureEvent): boolean {
  return ev.tuplet_actual === 3 && ev.tuplet_normal === 2;
}

/** Note chantée pouvant porter une syllabe (ni silence, ni note ajoutée à un accord). */
function isSungEvent(ev: EditableMeasureEvent): boolean {
  return !ev.is_rest && !ev.is_chord;
}

/** Reporte les paroles de `source` sur `target` dans l'ordre des notes chantées (relecture automatique). */
function withLyricsFrom(
  target: EditableMeasureEvent[],
  source: EditableMeasureEvent[],
): EditableMeasureEvent[] {
  const lyrics = source.filter(isSungEvent).map((ev) => ev.lyric ?? null);
  if (lyrics.every((l) => !l)) return target;
  let k = 0;
  return target.map((ev) => {
    if (!isSungEvent(ev)) return ev;
    const lyric = lyrics[k] ?? null;
    k += 1;
    return ev.lyric ? ev : { ...ev, lyric };
  });
}

function cloneEvents(events: EditableMeasureEvent[]): EditableMeasureEvent[] {
  return events.map((ev) => ({ ...ev }));
}

function defaultPitchForClef(
  clef: string,
  keyFifths: number,
): { step: string; alter: number; octave: number } {
  if (clef.includes("F4")) {
    return { step: "C", alter: defaultAlterForKey("C", keyFifths), octave: 3 };
  }
  if (clef.includes("8vb")) {
    return { step: "G", alter: defaultAlterForKey("G", keyFifths), octave: 3 };
  }
  return { step: "G", alter: defaultAlterForKey("G", keyFifths), octave: 4 };
}

function keySignatureRelSteps(clef: string, keyFifths: number): number[] {
  const isBass = clef.includes("F4");
  const sharpsTreble = [8, 5, 9, 6, 3, 7, 4];
  const sharpsBass = [6, 3, 7, 4, 1, 5, 2];
  const flatsTreble = [4, 7, 3, 6, 2, 5, 1];
  const flatsBass = [2, 5, 1, 4, 0, 3, -1];
  if (keyFifths > 0) {
    return (isBass ? sharpsBass : sharpsTreble).slice(0, Math.min(7, keyFifths));
  }
  if (keyFifths < 0) {
    return (isBass ? flatsBass : flatsTreble).slice(
      0,
      Math.min(7, Math.abs(keyFifths)),
    );
  }
  return [];
}

export function MeasureRepairModal({
  isOpen,
  adapter,
  projectPath,
  musicxml,
  parts,
  initialPartId,
  initialMeasureNumber,
  totalMeasures,
  bpm,
  onClose,
  onMeasureApplied,
}: MeasureRepairModalProps) {
  const [selectedPartId, setSelectedPartId] = useState(initialPartId);
  const [measureNumber, setMeasureNumber] = useState(initialMeasureNumber);
  const [options, setOptions] = useState<OmrReanalyzeOptions>(DEFAULT_OPTIONS);
  const [result, setResult] = useState<OmrReanalyzeMeasureResult | null>(null);
  const [draftEvents, setDraftEvents] = useState<EditableMeasureEvent[]>([]);
  const [selectedIdx, setSelectedIdx] = useState<number>(0);
  const [draftKeyFifths, setDraftKeyFifths] = useState<number>(0);
  const [draftTimeBeats, setDraftTimeBeats] = useState<number>(4);
  const [draftTimeBeatType, setDraftTimeBeatType] = useState<number>(4);
  const [draftClef, setDraftClef] = useState<string>("clef_G2");
  const [applyAttrAllParts, setApplyAttrAllParts] = useState<boolean>(true);
  const [isLoadingMeasure, setIsLoadingMeasure] = useState(false);
  const [isAnalyzingAi, setIsAnalyzingAi] = useState(false);
  const [showAiPanel, setShowAiPanel] = useState(false);
  const [isApplying, setIsApplying] = useState(false);
  const [isPlayingPreview, setIsPlayingPreview] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [draggingNoteIdx, setDraggingNoteIdx] = useState<number | null>(null);
  const [hoverAddRelStep, setHoverAddRelStep] = useState<number | null>(null);
  const lyricInputRef = useRef<HTMLInputElement | null>(null);
  const [isCropExpanded, setIsCropExpanded] = useState<boolean>(false);

  const previewTimersRef = useRef<number[]>([]);
  const requestSeqRef = useRef(0);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const dragStateRef = useRef<{
    idx: number;
    lastDiatonic: number;
  } | null>(null);

  const clearPreviewTimers = useCallback(() => {
    for (const id of previewTimersRef.current) {
      window.clearTimeout(id);
    }
    previewTimersRef.current = [];
    setIsPlayingPreview(false);
  }, []);

  useEffect(() => {
    if (!isOpen) {
      clearPreviewTimers();
      return;
    }
    setSelectedPartId(initialPartId);
    setMeasureNumber(Math.max(1, initialMeasureNumber));
    setShowAiPanel(false);
    setError(null);
  }, [isOpen, initialPartId, initialMeasureNumber, clearPreviewTimers]);

  // Charge instantanément les notes actuelles de la mesure (+ aperçu PDF rapide si disponible),
  // SANS lancer l'IA tant que l'utilisateur ne le demande pas explicitement.
  const loadMeasureFast = useCallback(
    async (targetPartId: string, targetMeasure: number) => {
      const seq = ++requestSeqRef.current;
      setIsLoadingMeasure(true);
      setIsAnalyzingAi(false);
      setError(null);
      try {
        const res = await adapter.omrReanalyzeMeasure(
          projectPath ?? "",
          targetPartId,
          targetMeasure,
          { ...DEFAULT_OPTIONS, skip_ai: true },
          musicxml,
        );
        if (seq !== requestSeqRef.current) return;
        setResult(res);
        setDraftEvents(cloneEvents(res.current_events));
        setSelectedIdx(0);
        setDraftKeyFifths(res.key_fifths);
        setDraftTimeBeats(res.time_beats);
        setDraftTimeBeatType(res.time_beat_type);
        setDraftClef(res.clef);
      } catch (err) {
        if (seq !== requestSeqRef.current) return;
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        if (seq === requestSeqRef.current) {
          setIsLoadingMeasure(false);
        }
      }
    },
    [adapter, projectPath, musicxml],
  );

  // Relecture IA approfondie à la demande uniquement.
  const runDeepAiAnalysis = useCallback(
    async (
      targetPartId: string,
      targetMeasure: number,
      targetOptions: OmrReanalyzeOptions,
    ) => {
      const seq = ++requestSeqRef.current;
      setIsAnalyzingAi(true);
      setError(null);
      try {
        const res = await adapter.omrReanalyzeMeasure(
          projectPath ?? "",
          targetPartId,
          targetMeasure,
          { ...targetOptions, skip_ai: false },
          musicxml,
        );
        if (seq !== requestSeqRef.current) return;
        setResult(res);
      } catch (err) {
        if (seq !== requestSeqRef.current) return;
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        if (seq === requestSeqRef.current) {
          setIsAnalyzingAi(false);
        }
      }
    },
    [adapter, projectPath, musicxml],
  );

  useEffect(() => {
    if (!isOpen || !selectedPartId) return;
    void loadMeasureFast(selectedPartId, measureNumber);
  }, [isOpen, selectedPartId, measureNumber, loadMeasureFast]);

  useEffect(() => {
    return () => clearPreviewTimers();
  }, [clearPreviewTimers]);

  useEffect(() => {
    if (draftEvents.length === 0) {
      setSelectedIdx(0);
    } else if (selectedIdx >= draftEvents.length) {
      setSelectedIdx(draftEvents.length - 1);
    }
  }, [draftEvents.length, selectedIdx]);

  const selectedPart = useMemo(
    () => parts.find((p) => p.part_id === selectedPartId) ?? parts[0],
    [parts, selectedPartId],
  );

  const expectedTicks = useMemo(() => {
    return Math.max(
      1,
      Math.round(
        (draftTimeBeats * WHOLE_NOTE_TICKS) / Math.max(1, draftTimeBeatType),
      ),
    );
  }, [draftTimeBeats, draftTimeBeatType]);

  const currentTicks = useMemo(
    () =>
      draftEvents.reduce(
        (acc, ev) => acc + (ev.is_chord && !ev.is_rest ? 0 : ev.duration_ticks),
        0,
      ),
    [draftEvents],
  );

  const beatScale = useMemo(() => {
    return WHOLE_NOTE_TICKS / Math.max(1, draftTimeBeatType);
  }, [draftTimeBeatType]);

  const currentBeatsDisplay = (currentTicks / beatScale)
    .toFixed(2)
    .replace(/\.00$/, "");
  const expectedBeatsDisplay = (expectedTicks / beatScale)
    .toFixed(2)
    .replace(/\.00$/, "");
  const rhythmExact = currentTicks === expectedTicks;

  const previewSingleNote = useCallback(
    (ev: EditableMeasureEvent) => {
      if (ev.is_rest) return;
      void adapter.playSingleNote(selectedPartId, eventToMidi(ev), 380);
    },
    [adapter, selectedPartId],
  );

  const handlePlayMeasurePreview = useCallback(() => {
    clearPreviewTimers();
    if (draftEvents.length === 0) return;

    const quarterMs = (60 / Math.max(30, Math.min(220, bpm))) * 1000;
    const tickMs = quarterMs / DIVISIONS_PER_QUARTER;
    setIsPlayingPreview(true);

    let cursorMs = 0;
    for (let i = 0; i < draftEvents.length; i += 1) {
      const ev = draftEvents[i];
      const durMs = Math.max(80, ev.duration_ticks * tickMs);
      if (!ev.is_rest && !ev.tie_stop) {
        let soundMs = durMs;
        let j = i;
        while (
          draftEvents[j]?.tie_start &&
          j + 1 < draftEvents.length &&
          !draftEvents[j + 1].is_rest &&
          eventToMidi(draftEvents[j + 1]) === eventToMidi(ev)
        ) {
          j += 1;
          soundMs += Math.max(80, draftEvents[j].duration_ticks * tickMs);
        }
        const midi = eventToMidi(ev);
        const startAt = cursorMs;
        const tId = window.setTimeout(() => {
          void adapter.playSingleNote(
            selectedPartId,
            midi,
            Math.max(110, Math.round(soundMs * 0.94)),
          );
        }, startAt);
        previewTimersRef.current.push(tId);
      }
      if (!(ev.is_chord && !ev.is_rest)) {
        cursorMs += durMs;
      }
    }

    const endId = window.setTimeout(() => {
      setIsPlayingPreview(false);
    }, cursorMs + 120);
    previewTimersRef.current.push(endId);
  }, [adapter, bpm, clearPreviewTimers, draftEvents, selectedPartId]);

  const updateEvent = useCallback(
    (
      idx: number,
      updater: (ev: EditableMeasureEvent) => EditableMeasureEvent,
      playAfter = false,
    ) => {
      setDraftEvents((prev) => {
        const next = prev.map((ev, i) => (i === idx ? updater(ev) : ev));
        if (playAfter && next[idx] && !next[idx].is_rest) {
          previewSingleNote(next[idx]);
        }
        return next;
      });
    },
    [previewSingleNote],
  );

  const stepPitch = useCallback(
    (idx: number, delta: 1 | -1) => {
      const keyFifths = draftKeyFifths;
      updateEvent(
        idx,
        (ev) => {
          if (ev.is_rest) return ev;
          const nextDiat = pitchToDiatonic(ev.step, ev.octave) + delta;
          const { step, octave } = diatonicToPitch(nextDiat);
          return {
            ...ev,
            step,
            octave,
            alter: defaultAlterForKey(step, keyFifths),
          };
        },
        true,
      );
    },
    [draftKeyFifths, updateEvent],
  );

  const cycleAccidental = useCallback(
    (idx: number) => {
      updateEvent(
        idx,
        (ev) => {
          if (ev.is_rest) return ev;
          const nextAlter = ev.alter === 0 ? 1 : ev.alter === 1 ? -1 : 0;
          return { ...ev, alter: nextAlter };
        },
        true,
      );
    },
    [updateEvent],
  );

  const toggleTieStart = useCallback((idx: number) => {
    setDraftEvents((prev) => {
      const next = cloneEvents(prev);
      const cur = next[idx];
      if (!cur || cur.is_rest) return prev;
      const enable = !cur.tie_start;
      cur.tie_start = enable;
      if (idx + 1 < next.length && !next[idx + 1].is_rest) {
        const nxt = next[idx + 1];
        if (nxt.step === cur.step && nxt.octave === cur.octave) {
          nxt.tie_stop = enable;
          if (enable) {
            nxt.alter = cur.alter;
          }
        }
      }
      return next;
    });
  }, []);

  const toggleTieStop = useCallback((idx: number) => {
    setDraftEvents((prev) => {
      const next = cloneEvents(prev);
      const cur = next[idx];
      if (!cur || cur.is_rest) return prev;
      cur.tie_stop = !cur.tie_stop;
      return next;
    });
  }, []);

  /** Liaison de phrasé vers la note suivante (hauteurs libres), dans la mesure ou vers la suivante. */
  const toggleSlurStart = useCallback((idx: number) => {
    setDraftEvents((prev) => {
      const next = cloneEvents(prev);
      const cur = next[idx];
      if (!cur || cur.is_rest) return prev;
      const enable = !cur.slur_start;
      cur.slur_start = enable;
      // Première note du groupe d'attaque suivant (on saute les notes d'accord).
      let k = idx + 1;
      while (k < next.length && next[k].is_chord && !next[k].is_rest) k += 1;
      if (k < next.length && !next[k].is_rest) {
        next[k].slur_stop = enable;
      }
      return next;
    });
  }, []);

  const toggleSlurStop = useCallback((idx: number) => {
    setDraftEvents((prev) => {
      const next = cloneEvents(prev);
      const cur = next[idx];
      if (!cur || cur.is_rest) return prev;
      cur.slur_stop = !cur.slur_stop;
      return next;
    });
  }, []);

  const addEvent = useCallback(
    (
      isRest: boolean,
      afterIdx?: number,
      explicitPitch?: { step: string; octave: number },
    ) => {
      const keyFifths = draftKeyFifths;
      const clef = draftClef;
      const basePitch = explicitPitch
        ? {
            step: explicitPitch.step,
            octave: explicitPitch.octave,
            alter: defaultAlterForKey(explicitPitch.step, keyFifths),
          }
        : draftEvents.find((e) => !e.is_rest) ??
          defaultPitchForClef(clef, keyFifths);
      const remaining = Math.max(0, expectedTicks - currentTicks);
      const defaultType =
        remaining === 192
          ? "whole"
          : remaining === 96
            ? "half"
            : remaining === 24
              ? "eighth"
              : remaining === 12
                ? "16th"
                : "quarter";
      const newEv: EditableMeasureEvent = {
        is_rest: isRest,
        is_chord: false,
        step: basePitch.step,
        alter: basePitch.alter,
        octave: basePitch.octave,
        duration_ticks: computeDurationTicks(defaultType, 0, null, null),
        note_type: defaultType,
        dots: 0,
        tie_start: false,
        tie_stop: false,
        tuplet_actual: null,
        tuplet_normal: null,
      };
      let insertedAt = draftEvents.length;
      setDraftEvents((prev) => {
        const next = cloneEvents(prev);
        if (afterIdx === undefined || afterIdx >= next.length) {
          insertedAt = next.length;
          next.push(newEv);
        } else {
          insertedAt = afterIdx + 1;
          next.splice(afterIdx + 1, 0, newEv);
        }
        return next;
      });
      setSelectedIdx(insertedAt);
      if (!isRest) previewSingleNote(newEv);
    },
    [
      currentTicks,
      draftClef,
      draftEvents,
      draftKeyFifths,
      expectedTicks,
      previewSingleNote,
    ],
  );

  const addTripletGroup = () => {
    const keyFifths = draftKeyFifths;
    const clef = draftClef;
    const basePitch =
      draftEvents.find((e) => !e.is_rest) ??
      defaultPitchForClef(clef, keyFifths);
    const group: EditableMeasureEvent[] = [0, 1, 2].map(() => ({
      is_rest: false,
      is_chord: false,
      step: basePitch.step,
      alter: basePitch.alter,
      octave: basePitch.octave,
      duration_ticks: 16,
      note_type: "eighth",
      dots: 0,
      tie_start: false,
      tie_stop: false,
      tuplet_actual: 3,
      tuplet_normal: 2,
    }));
    setDraftEvents((prev) => {
      setSelectedIdx(prev.length);
      return [...prev, ...group];
    });
    previewSingleNote(group[0]);
  };

  const fillRemainingWithRest = () => {
    let rem = expectedTicks - currentTicks;
    if (rem <= 0) return;
    const additions: EditableMeasureEvent[] = [];
    const table: [number, string, number, number | null, number | null][] = [
      [192, "whole", 0, null, null],
      [144, "half", 1, null, null],
      [96, "half", 0, null, null],
      [72, "quarter", 1, null, null],
      [48, "quarter", 0, null, null],
      [36, "eighth", 1, null, null],
      [32, "quarter", 0, 3, 2],
      [24, "eighth", 0, null, null],
      [18, "16th", 1, null, null],
      [16, "eighth", 0, 3, 2],
      [12, "16th", 0, null, null],
      [8, "16th", 0, 3, 2],
      [6, "32nd", 0, null, null],
    ];
    for (const [ticks, noteType, dots, ta, tn] of table) {
      while (rem >= ticks) {
        additions.push({
          is_rest: true,
          is_chord: false,
          step: "R",
          alter: 0,
          octave: 4,
          duration_ticks: ticks,
          note_type: noteType,
          dots,
          tie_start: false,
          tie_stop: false,
          tuplet_actual: ta,
          tuplet_normal: tn,
        });
        rem -= ticks;
      }
    }
    if (additions.length > 0) {
      setDraftEvents((prev) => [...prev, ...additions]);
    }
  };

  // Raccourcis clavier sur la note sélectionnée (↑/↓ hauteur, ←/→ navigation, Suppr supprimer)
  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "SELECT" ||
          target.tagName === "TEXTAREA")
      ) {
        return;
      }
      if (e.key === "Escape") {
        onClose();
        return;
      }
      if (draftEvents.length === 0) return;
      if (e.key === "ArrowUp") {
        e.preventDefault();
        stepPitch(selectedIdx, 1);
      } else if (e.key === "ArrowDown") {
        e.preventDefault();
        stepPitch(selectedIdx, -1);
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        setSelectedIdx((i) => Math.max(0, i - 1));
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        setSelectedIdx((i) => Math.min(draftEvents.length - 1, i + 1));
      } else if (e.key === "Backspace" || e.key === "Delete") {
        e.preventDefault();
        setDraftEvents((prev) => prev.filter((_, i) => i !== selectedIdx));
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [draftEvents.length, isOpen, onClose, selectedIdx, stepPitch]);

  // Conversion coordonnée écran -> coordonnée Y dans le repère viewBox du SVG
  const clientYToRelStep = (clientY: number): number => {
    const svg = svgRef.current;
    if (!svg) return 4;
    const rect = svg.getBoundingClientRect();
    const scaleY = STAFF_HEIGHT / Math.max(1, rect.height);
    const svgY = (clientY - rect.top) * scaleY;
    const rawStep = Math.round((STAFF_Y_BOTTOM - svgY) / STAFF_HALF_STEP);
    return Math.max(-7, Math.min(15, rawStep));
  };

  const handleNotePointerDown = (
    event: React.PointerEvent<SVGGElement>,
    idx: number,
  ) => {
    event.stopPropagation();
    setSelectedIdx(idx);
    const ev = draftEvents[idx];
    if (!ev) return;
    if (ev.is_rest) return;

    event.currentTarget.setPointerCapture(event.pointerId);
    const startDiat = pitchToDiatonic(ev.step, ev.octave);
    dragStateRef.current = { idx, lastDiatonic: startDiat };
    setDraggingNoteIdx(idx);
    previewSingleNote(ev);
  };

  const handleNotePointerMove = (event: React.PointerEvent<SVGGElement>) => {
    const drag = dragStateRef.current;
    if (!drag) return;
    event.stopPropagation();
    const relStep = clientYToRelStep(event.clientY);
    const nextDiat = clefBottomDiatonic(draftClef) + relStep;
    if (nextDiat === drag.lastDiatonic) return;

    drag.lastDiatonic = nextDiat;
    const { step, octave } = diatonicToPitch(nextDiat);
    const alter = defaultAlterForKey(step, draftKeyFifths);
    updateEvent(
      drag.idx,
      (ev) => (ev.is_rest ? ev : { ...ev, step, octave, alter }),
      true,
    );
  };

  const handleNotePointerUp = (event: React.PointerEvent<SVGGElement>) => {
    if (!dragStateRef.current) return;
    event.stopPropagation();
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    dragStateRef.current = null;
    setDraggingNoteIdx(null);
  };

  const buildDraftAttributeOverride = (): MeasureAttributeOverride | null => {
    if (!result) return null;
    const keyChanged = draftKeyFifths !== result.key_fifths;
    const timeChanged =
      draftTimeBeats !== result.time_beats ||
      draftTimeBeatType !== result.time_beat_type;
    const clefChanged = draftClef !== result.clef;
    if (!keyChanged && !timeChanged && !clefChanged) return null;
    return {
      key_fifths: keyChanged ? draftKeyFifths : null,
      time_beats: timeChanged ? draftTimeBeats : null,
      time_beat_type: timeChanged ? draftTimeBeatType : null,
      clef: clefChanged ? draftClef : null,
      apply_key_time_to_all_parts: applyAttrAllParts,
    };
  };

  const applyEventsToScore = async (
    eventsToApply: EditableMeasureEvent[],
    explicitAttrOverride?: MeasureAttributeOverride | null,
  ) => {
    if (eventsToApply.length === 0) {
      setError("La mesure doit contenir au moins une note ou un silence.");
      return;
    }
    setIsApplying(true);
    setError(null);
    try {
      const attrOverride =
        explicitAttrOverride !== undefined
          ? explicitAttrOverride
          : buildDraftAttributeOverride();
      const updatedXml = await adapter.replaceMeasureInProject(
        projectPath ?? "",
        selectedPartId,
        measureNumber,
        eventsToApply,
        attrOverride,
        musicxml,
      );
      onMeasureApplied(
        updatedXml,
        selectedPart?.label ?? selectedPartId,
        measureNumber,
      );
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsApplying(false);
    }
  };

  const handleLoadCandidateIntoEditor = (cand: OmrReanalyzeCandidate) => {
    setDraftEvents(withLyricsFrom(cloneEvents(cand.events), draftEvents));
    setSelectedIdx(0);
    if (
      cand.detected_key_fifths !== undefined &&
      cand.detected_key_fifths !== null
    ) {
      setDraftKeyFifths(cand.detected_key_fifths);
    }
    if (cand.detected_time_beats && cand.detected_time_beat_type) {
      setDraftTimeBeats(cand.detected_time_beats);
      setDraftTimeBeatType(cand.detected_time_beat_type);
    }
    if (cand.detected_clef) {
      setDraftClef(cand.detected_clef);
    }
  };

  const handleApplyCandidate = (cand: OmrReanalyzeCandidate) => {
    let candAttr: MeasureAttributeOverride | null = null;
    if (result) {
      const keyDiff =
        cand.detected_key_fifths !== undefined &&
        cand.detected_key_fifths !== null &&
        cand.detected_key_fifths !== result.key_fifths;
      const timeDiff =
        Boolean(cand.detected_time_beats && cand.detected_time_beat_type) &&
        (cand.detected_time_beats !== result.time_beats ||
          cand.detected_time_beat_type !== result.time_beat_type);
      const clefDiff = Boolean(
        cand.detected_clef && cand.detected_clef !== result.clef,
      );
      if (keyDiff || timeDiff || clefDiff) {
        candAttr = {
          key_fifths: keyDiff ? cand.detected_key_fifths : null,
          time_beats: timeDiff ? cand.detected_time_beats : null,
          time_beat_type: timeDiff ? cand.detected_time_beat_type : null,
          clef: clefDiff ? cand.detected_clef : null,
          apply_key_time_to_all_parts: applyAttrAllParts,
        };
      }
    }
    void applyEventsToScore(withLyricsFrom(cand.events, draftEvents), candAttr);
  };

  const toggleOption = (key: keyof OmrReanalyzeOptions) => {
    setOptions((prev) => {
      const next = { ...prev, [key]: !prev[key] };
      if (key === "faint_scan" && next.faint_scan) next.heavy_ink = false;
      if (key === "heavy_ink" && next.heavy_ink) next.faint_scan = false;
      return next;
    });
  };

  if (!isOpen) return null;

  const selectedEvent = draftEvents[selectedIdx] ?? null;
  const baseDiatonic = clefBottomDiatonic(draftClef);
  const keyRelSteps = keySignatureRelSteps(draftClef, draftKeyFifths);
  const keyStartX = 56;
  const timeSigX = keyStartX + keyRelSteps.length * 11 + 14;
  const notesStartX = timeSigX + 34;
  const slotSpacing = Math.max(
    48,
    Math.min(72, 430 / Math.max(1, draftEvents.length + 1)),
  );
  const addZoneX = notesStartX + draftEvents.length * slotSpacing + 10;
  const svgWidth = Math.max(580, addZoneX + 68);

  const hoverAddPitch =
    hoverAddRelStep !== null
      ? diatonicToPitch(baseDiatonic + hoverAddRelStep)
      : null;

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label="Éditeur de mesure"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal-card repair-modal-card">
        <div className="modal-header repair-modal-header">
          <div className="repair-header-title">
            <Music size={17} />
            <strong>Modifier la mesure</strong>
          </div>

          <div className="repair-target-controls">
            <select
              className="control-select"
              value={selectedPartId}
              onChange={(e) => setSelectedPartId(e.target.value)}
              aria-label="Choisir la voix"
            >
              {parts.map((p) => (
                <option key={p.part_id} value={p.part_id}>
                  {p.label}
                </option>
              ))}
            </select>

            <div className="repair-measure-stepper">
              <button
                type="button"
                className="icon-btn"
                disabled={measureNumber <= 1 || isLoadingMeasure}
                onClick={() => setMeasureNumber((m) => Math.max(1, m - 1))}
                title="Mesure précédente"
              >
                <ChevronLeft size={16} />
              </button>
              <span className="repair-measure-badge">
                Mesure {measureNumber}
                {totalMeasures > 0 ? ` / ${totalMeasures}` : ""}
              </span>
              <button
                type="button"
                className="icon-btn"
                disabled={
                  (totalMeasures > 0 && measureNumber >= totalMeasures) ||
                  isLoadingMeasure
                }
                onClick={() =>
                  setMeasureNumber((m) =>
                    totalMeasures > 0 ? Math.min(totalMeasures, m + 1) : m + 1,
                  )
                }
                title="Mesure suivante"
              >
                <ChevronRight size={16} />
              </button>
            </div>
          </div>

          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Fermer"
          >
            <X size={18} />
          </button>
        </div>

        <div className="modal-body repair-modal-body">
          {error && (
            <div className="omr-warning-box error">
              <AlertTriangle size={15} />
              <span>{error}</span>
            </div>
          )}

          {/* Aperçu compact de la mesure PDF originale (si disponible) */}
          {result?.crop_image_data_url && (
            <section className="repair-section repair-pdf-preview-compact">
              <div className="repair-section-head">
                <strong>Partition originale</strong>
                <div className="repair-meta-pills">
                  {result.page_number && (
                    <span className="meta-pill">Page {result.page_number}</span>
                  )}
                  <span className="meta-pill">
                    {formatClefLabel(result.clef)}
                  </span>
                  <span className="meta-pill">
                    {formatKeyLabel(result.key_fifths)}
                  </span>
                  <span className="meta-pill">
                    {result.time_beats}/{result.time_beat_type}
                  </span>
                </div>
              </div>
              <div
                className={`repair-crop-frame compact ${isCropExpanded ? "expanded" : ""}`}
                onClick={() => setIsCropExpanded((v) => !v)}
                title={
                  isCropExpanded
                    ? "Cliquer pour réduire l'extrait"
                    : "Mesure encadrée dans son contexte · cliquer pour agrandir"
                }
              >
                <img
                  src={result.crop_image_data_url}
                  alt={`Extrait PDF original mesure ${measureNumber} dans son contexte`}
                />
              </div>
            </section>
          )}

          {/* 1. Éditeur visuel sur portée interactive (prioritaire et instantané) */}
          <section className="repair-section">
            <div className="repair-section-head">
              <div className="repair-editor-title">
                <strong>Portée interactive</strong>
                <span
                  className={`rhythm-badge ${rhythmExact ? "ok" : "warn"}`}
                  title="Durée totale des notes par rapport au chiffrage de la mesure"
                >
                  {currentBeatsDisplay} / {expectedBeatsDisplay} temps
                  {rhythmExact ? " ✓" : ""}
                </span>
              </div>

              <div className="repair-editor-toolbar">
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={handlePlayMeasurePreview}
                  disabled={draftEvents.length === 0}
                  title="Écouter la mesure au tempo actuel"
                >
                  <Volume2 size={14} />
                  <span>{isPlayingPreview ? "Lecture…" : "Écouter"}</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() => addEvent(false, selectedIdx)}
                  title="Ajouter une note après la sélection"
                >
                  <Plus size={14} />
                  <span>Note</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() => addEvent(true, selectedIdx)}
                  title="Ajouter un silence"
                >
                  <Plus size={14} />
                  <span>Silence</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={addTripletGroup}
                  title="Insérer un triolet de 3 croches (1 temps)"
                >
                  <Plus size={14} />
                  <span>Triolet</span>
                </button>
                {currentTicks < expectedTicks && (
                  <button
                    type="button"
                    className="secondary-btn"
                    onClick={fillRemainingWithRest}
                    title="Compléter la fin de la mesure avec des silences"
                  >
                    Compléter
                  </button>
                )}
                {result && (
                  <button
                    type="button"
                    className="icon-btn"
                    onClick={() => {
                      setDraftEvents(cloneEvents(result.current_events));
                      setDraftKeyFifths(result.key_fifths);
                      setDraftTimeBeats(result.time_beats);
                      setDraftTimeBeatType(result.time_beat_type);
                      setDraftClef(result.clef);
                    }}
                    title="Rétablir la mesure d'origine"
                  >
                    <RotateCcw size={14} />
                  </button>
                )}
              </div>
            </div>

            {/* Portée SVG manipulable au glisser-déposer */}
            <div className="interactive-staff-wrap">
              <div className="interactive-staff-hint">
                Glissez une note vers le haut ou le bas pour changer sa hauteur ·
                Cliquez dans la zone <strong>+</strong> à droite pour ajouter une
                note à la hauteur souhaitée
              </div>
              <svg
                ref={svgRef}
                className={`interactive-staff-svg ${draggingNoteIdx !== null ? "is-dragging" : ""}`}
                viewBox={`0 0 ${svgWidth} ${STAFF_HEIGHT}`}
                role="application"
                aria-label="Portée musicale interactive"
              >
                {/* 5 lignes de la portée */}
                {[0, 1, 2, 3, 4].map((lineIdx) => {
                  const y = STAFF_Y_TOP + lineIdx * STAFF_LINE_GAP;
                  return (
                    <line
                      key={lineIdx}
                      x1={14}
                      y1={y}
                      x2={svgWidth - 14}
                      y2={y}
                      className="staff-grid-line"
                    />
                  );
                })}
                {/* Barres de début et fin de mesure */}
                <line
                  x1={14}
                  y1={STAFF_Y_TOP}
                  x2={14}
                  y2={STAFF_Y_BOTTOM}
                  className="staff-barline"
                />
                <line
                  x1={svgWidth - 14}
                  y1={STAFF_Y_TOP}
                  x2={svgWidth - 14}
                  y2={STAFF_Y_BOTTOM}
                  className="staff-barline"
                />

                {/* Clef */}
                <text
                  x={22}
                  y={draftClef.includes("F4") ? STAFF_Y_TOP + 34 : STAFF_Y_TOP + 45}
                  className="staff-clef-glyph"
                >
                  {draftClef.includes("F4")
                    ? "𝄢"
                    : draftClef.includes("C")
                      ? "𝄡"
                      : "𝄞"}
                </text>
                {draftClef.includes("8vb") && (
                  <text
                    x={31}
                    y={STAFF_Y_BOTTOM + 14}
                    className="staff-clef-8"
                  >
                    8
                  </text>
                )}

                {/* Armure */}
                {keyRelSteps.map((rs, i) => (
                  <text
                    key={i}
                    x={keyStartX + i * 11}
                    y={STAFF_Y_BOTTOM - rs * STAFF_HALF_STEP + 5}
                    className="staff-key-glyph"
                  >
                    {draftKeyFifths > 0 ? "♯" : "♭"}
                  </text>
                ))}

                {/* Chiffrage de mesure */}
                <text
                  x={timeSigX}
                  y={STAFF_Y_TOP + 24}
                  className="staff-time-glyph"
                >
                  {draftTimeBeats}
                </text>
                <text
                  x={timeSigX}
                  y={STAFF_Y_TOP + 51}
                  className="staff-time-glyph"
                >
                  {draftTimeBeatType}
                </text>

                {/* Notes et silences de la mesure */}
                {draftEvents.map((ev, idx) => {
                  const x = notesStartX + idx * slotSpacing;
                  const isSelected = idx === selectedIdx;
                  const isDragging = idx === draggingNoteIdx;

                  if (ev.is_rest) {
                    const restInfo =
                      DURATION_CHOICES.find(
                        (d) => d.noteType === ev.note_type,
                      ) ?? DURATION_CHOICES[2];
                    return (
                      <g
                        key={idx}
                        className={`staff-event-group is-rest ${isSelected ? "selected" : ""}`}
                        onClick={() => setSelectedIdx(idx)}
                      >
                        <rect
                          x={x - 18}
                          y={STAFF_Y_TOP - 10}
                          width={36}
                          height={STAFF_Y_BOTTOM - STAFF_Y_TOP + 20}
                          rx={6}
                          className="staff-selection-halo"
                        />
                        <text
                          x={x}
                          y={STAFF_Y_TOP + 36}
                          textAnchor="middle"
                          className="staff-rest-glyph"
                        >
                          {restInfo.restSymbol}
                        </text>
                        {ev.dots > 0 && (
                          <circle
                            cx={x + 12}
                            cy={STAFF_Y_TOP + 24}
                            r={2.4}
                            className="staff-note-fill"
                          />
                        )}
                      </g>
                    );
                  }

                  const diat = pitchToDiatonic(ev.step, ev.octave);
                  const relStep = diat - baseDiatonic;
                  const cy = STAFF_Y_BOTTOM - relStep * STAFF_HALF_STEP;
                  const isHollow =
                    ev.note_type === "whole" || ev.note_type === "half";
                  const hasStem = ev.note_type !== "whole";
                  const stemUp = relStep < 4;
                  const stemX = stemUp ? x + 7.2 : x - 7.2;
                  const stemY2 = stemUp ? cy - 36 : cy + 36;
                  const flagCount =
                    ev.note_type === "eighth"
                      ? 1
                      : ev.note_type === "16th"
                        ? 2
                        : ev.note_type === "32nd"
                          ? 3
                          : 0;

                  // Lignes supplémentaires si hors portée
                  const ledgerYs: number[] = [];
                  if (relStep <= -2) {
                    for (let s = -2; s >= relStep; s -= 2) {
                      ledgerYs.push(STAFF_Y_BOTTOM - s * STAFF_HALF_STEP);
                    }
                  } else if (relStep >= 10) {
                    for (let s = 10; s <= relStep; s += 2) {
                      ledgerYs.push(STAFF_Y_BOTTOM - s * STAFF_HALF_STEP);
                    }
                  }

                  const keyAlter = defaultAlterForKey(ev.step, draftKeyFifths);
                  const showAccidental = ev.alter !== keyAlter;
                  const accGlyph =
                    ev.alter > 0 ? "♯" : ev.alter < 0 ? "♭" : "♮";

                  return (
                    <g
                      key={idx}
                      className={`staff-event-group ${isSelected ? "selected" : ""} ${isDragging ? "dragging" : ""}`}
                      onPointerDown={(e) => handleNotePointerDown(e, idx)}
                      onPointerMove={handleNotePointerMove}
                      onPointerUp={handleNotePointerUp}
                      onPointerCancel={handleNotePointerUp}
                    >
                      {/* Zone de saisie généreuse */}
                      <rect
                        x={x - 18}
                        y={Math.min(cy - 22, STAFF_Y_TOP - 8)}
                        width={36}
                        height={Math.max(
                          44,
                          STAFF_Y_BOTTOM - STAFF_Y_TOP + 16,
                        )}
                        rx={6}
                        className="staff-selection-halo"
                      />

                      {/* Lignes supplémentaires */}
                      {ledgerYs.map((ly) => (
                        <line
                          key={ly}
                          x1={x - 13}
                          y1={ly}
                          x2={x + 13}
                          y2={ly}
                          className="staff-ledger-line"
                        />
                      ))}

                      {/* Altération accidentelle */}
                      {showAccidental && (
                        <text
                          x={x - 16}
                          y={cy + 5}
                          textAnchor="middle"
                          className="staff-accidental-glyph"
                        >
                          {accGlyph}
                        </text>
                      )}

                      {/* Hampe + crochets */}
                      {hasStem && (
                        <>
                          <line
                            x1={stemX}
                            y1={cy}
                            x2={stemX}
                            y2={stemY2}
                            className="staff-stem-line"
                          />
                          {Array.from({ length: flagCount }).map((_, fi) => {
                            const fy = stemUp
                              ? stemY2 + fi * 6
                              : stemY2 - fi * 6;
                            const d = stemUp
                              ? `M ${stemX} ${fy} C ${stemX + 10} ${fy + 4}, ${stemX + 11} ${fy + 13}, ${stemX + 6} ${fy + 18}`
                              : `M ${stemX} ${fy} C ${stemX + 10} ${fy - 4}, ${stemX + 11} ${fy - 13}, ${stemX + 6} ${fy - 18}`;
                            return (
                              <path
                                key={fi}
                                d={d}
                                className="staff-flag-path"
                              />
                            );
                          })}
                        </>
                      )}

                      {/* Tête de note */}
                      <ellipse
                        cx={x}
                        cy={cy}
                        rx={7.6}
                        ry={5.4}
                        transform={`rotate(-18 ${x} ${cy})`}
                        className={
                          isHollow ? "staff-note-hollow" : "staff-note-fill"
                        }
                      />

                      {/* Point de prolongation */}
                      {ev.dots > 0 && (
                        <circle
                          cx={x + 13}
                          cy={relStep % 2 === 0 ? cy - 3.5 : cy}
                          r={2.3}
                          className="staff-note-fill"
                        />
                      )}

                      {/* Marqueur triolet */}
                      {isTripletEvent(ev) && (
                        <text
                          x={x}
                          y={STAFF_Y_TOP - 14}
                          textAnchor="middle"
                          className="staff-triplet-label"
                        >
                          3
                        </text>
                      )}

                      {/* Liaison sortante */}
                      {ev.tie_start && (
                        <path
                          d={`M ${x + 6} ${cy + 9} Q ${x + slotSpacing * 0.5} ${cy + 20}, ${x + slotSpacing - 6} ${cy + 9}`}
                          className="staff-tie-arc"
                        />
                      )}

                      {/* Liaison de phrasé sortante (au-dessus des notes) */}
                      {ev.slur_start && (
                        <path
                          d={`M ${x + 4} ${cy - 10} Q ${x + slotSpacing * 0.5} ${cy - 26}, ${x + slotSpacing - 4} ${cy - 10}`}
                          className="staff-tie-arc staff-slur-arc"
                        />
                      )}

                      {/* Liaison de phrasé entrante depuis la mesure précédente */}
                      {idx === 0 && ev.slur_stop && (
                        <path
                          d={`M ${x - 26} ${cy - 10} Q ${x - 15} ${cy - 20}, ${x - 4} ${cy - 10}`}
                          className="staff-tie-arc staff-slur-arc"
                        />
                      )}

                      {/* Liaison entrante depuis la mesure précédente */}
                      {idx === 0 && ev.tie_stop && (
                        <path
                          d={`M ${x - 24} ${cy + 9} Q ${x - 14} ${cy + 18}, ${x - 6} ${cy + 9}`}
                          className="staff-tie-arc"
                        />
                      )}

                      {/* Syllabe (cliquer pour la modifier) */}
                      {isSungEvent(ev) && ev.lyric && (
                        <text
                          x={x}
                          y={LYRIC_Y}
                          textAnchor="middle"
                          className="staff-lyric-text"
                          onClick={(e) => {
                            e.stopPropagation();
                            setSelectedIdx(idx);
                            window.setTimeout(() => lyricInputRef.current?.focus(), 0);
                          }}
                        >
                          {ev.lyric}
                        </text>
                      )}

                      {/* Nom de la note en dessous */}
                      <text
                        x={x}
                        y={STAFF_HEIGHT - 8}
                        textAnchor="middle"
                        className="staff-pitch-caption"
                      >
                        {formatPitchLabel(ev)}
                      </text>
                    </g>
                  );
                })}

                {/* Zone interactive `+` à droite pour ajouter une note directement à la hauteur cliquée */}
                <g
                  className="staff-add-zone"
                  onPointerMove={(e) =>
                    setHoverAddRelStep(clientYToRelStep(e.clientY))
                  }
                  onPointerLeave={() => setHoverAddRelStep(null)}
                  onClick={(e) => {
                    const rs = clientYToRelStep(e.clientY);
                    const p = diatonicToPitch(baseDiatonic + rs);
                    addEvent(false, draftEvents.length - 1, p);
                  }}
                >
                  <rect
                    x={addZoneX - 20}
                    y={12}
                    width={52}
                    height={STAFF_HEIGHT - 24}
                    rx={8}
                    className="staff-add-hit"
                  />
                  {hoverAddRelStep !== null && hoverAddPitch ? (
                    <>
                      <ellipse
                        cx={addZoneX + 6}
                        cy={STAFF_Y_BOTTOM - hoverAddRelStep * STAFF_HALF_STEP}
                        rx={7.4}
                        ry={5.2}
                        transform={`rotate(-18 ${addZoneX + 6} ${STAFF_Y_BOTTOM - hoverAddRelStep * STAFF_HALF_STEP})`}
                        className="staff-ghost-note"
                      />
                      <text
                        x={addZoneX + 6}
                        y={STAFF_HEIGHT - 8}
                        textAnchor="middle"
                        className="staff-ghost-caption"
                      >
                        + {STEP_FRENCH[hoverAddPitch.step]}
                        {hoverAddPitch.octave}
                      </text>
                    </>
                  ) : (
                    <text
                      x={addZoneX + 6}
                      y={STAFF_Y_TOP + 34}
                      textAnchor="middle"
                      className="staff-add-plus"
                    >
                      +
                    </text>
                  )}
                </g>
              </svg>
            </div>

            {/* Barre de réglage instantané de la note sélectionnée */}
            {selectedEvent ? (
              <div className="selected-note-inspector">
                <div className="inspector-group">
                  <span className="inspector-badge">
                    #{selectedIdx + 1} ·{" "}
                    {selectedEvent.is_rest
                      ? "Silence"
                      : formatPitchLabel(selectedEvent)}
                  </span>

                  <button
                    type="button"
                    className="repair-mode-pill"
                    onClick={() =>
                      updateEvent(selectedIdx, (cur) => ({
                        ...cur,
                        is_rest: !cur.is_rest,
                        tie_start: false,
                        tie_stop: false,
                      }))
                    }
                    title="Transformer cette note en silence (ou inversement)"
                  >
                    {selectedEvent.is_rest ? "→ Note" : "→ Silence"}
                  </button>
                </div>

                {!selectedEvent.is_rest && (
                  <div className="inspector-group">
                    <button
                      type="button"
                      className="repair-mini-btn"
                      onClick={() => stepPitch(selectedIdx, -1)}
                      title="Descendre d'une note (flèche bas)"
                    >
                      <ChevronDown size={14} />
                    </button>
                    <button
                      type="button"
                      className="repair-mini-btn"
                      onClick={() => stepPitch(selectedIdx, 1)}
                      title="Monter d'une note (flèche haut)"
                    >
                      <ChevronUp size={14} />
                    </button>
                    <button
                      type="button"
                      className={`repair-mini-btn acc ${selectedEvent.alter !== 0 ? "active" : ""}`}
                      onClick={() => cycleAccidental(selectedIdx)}
                      title="Changer l'altération (bécarre / dièse / bémol)"
                    >
                      {selectedEvent.alter > 0
                        ? "♯"
                        : selectedEvent.alter < 0
                          ? "♭"
                          : "♮"}
                    </button>
                  </div>
                )}

                {isSungEvent(selectedEvent) && (
                  <label
                    className="inspector-group inspector-lyric"
                    title={
                      "Parole chantée sur cette note, telle qu'imprimée.\n" +
                      "Terminez par « - » si le mot continue (Glo-), par « _ » pour une syllabe tenue (a_).\n" +
                      "Entrée ou Tab : note suivante · Maj+Tab : note précédente."
                    }
                  >
                    <span className="inspector-lyric-label">Parole</span>
                    <input
                      ref={lyricInputRef}
                      type="text"
                      className="inspector-lyric-input"
                      value={selectedEvent.lyric ?? ""}
                      placeholder="—"
                      spellCheck={false}
                      onChange={(e) => {
                        const value = e.target.value;
                        updateEvent(selectedIdx, (cur) => ({
                          ...cur,
                          lyric: value.trim() ? value : null,
                        }));
                      }}
                      onKeyDown={(e) => {
                        if (e.key !== "Enter" && e.key !== "Tab") return;
                        const dir = e.shiftKey ? -1 : 1;
                        let i = selectedIdx + dir;
                        while (i >= 0 && i < draftEvents.length && !isSungEvent(draftEvents[i])) {
                          i += dir;
                        }
                        if (i >= 0 && i < draftEvents.length) {
                          e.preventDefault();
                          setSelectedIdx(i);
                        }
                      }}
                    />
                  </label>
                )}

                <div className="inspector-group">
                  {DURATION_CHOICES.slice(0, 5).map((d) => (
                    <button
                      key={d.noteType}
                      type="button"
                      className={`repair-mini-btn dur-pill ${selectedEvent.note_type === d.noteType ? "active" : ""}`}
                      onClick={() =>
                        updateEvent(selectedIdx, (cur) => ({
                          ...cur,
                          note_type: d.noteType,
                          duration_ticks: computeDurationTicks(
                            d.noteType,
                            cur.dots,
                            cur.tuplet_actual,
                            cur.tuplet_normal,
                          ),
                        }))
                      }
                      title={d.label}
                    >
                      {d.symbol}
                    </button>
                  ))}

                  <button
                    type="button"
                    className={`repair-mini-btn ${selectedEvent.dots > 0 ? "active" : ""}`}
                    onClick={() =>
                      updateEvent(selectedIdx, (cur) => {
                        const nextDots = cur.dots > 0 ? 0 : 1;
                        return {
                          ...cur,
                          dots: nextDots,
                          duration_ticks: computeDurationTicks(
                            cur.note_type,
                            nextDots,
                            cur.tuplet_actual,
                            cur.tuplet_normal,
                          ),
                        };
                      })
                    }
                    title="Note pointée (×1,5)"
                  >
                    •
                  </button>

                  <button
                    type="button"
                    className={`repair-mini-btn ${isTripletEvent(selectedEvent) ? "active" : ""}`}
                    onClick={() =>
                      updateEvent(selectedIdx, (cur) => {
                        const enable = !isTripletEvent(cur);
                        const ta = enable ? 3 : null;
                        const tn = enable ? 2 : null;
                        const nextDots = enable ? 0 : cur.dots;
                        return {
                          ...cur,
                          dots: nextDots,
                          tuplet_actual: ta,
                          tuplet_normal: tn,
                          duration_ticks: computeDurationTicks(
                            cur.note_type,
                            nextDots,
                            ta,
                            tn,
                          ),
                        };
                      })
                    }
                    title="Triolet (3 pour 2)"
                  >
                    ³
                  </button>

                  {!selectedEvent.is_rest &&
                    selectedIdx === 0 &&
                    measureNumber > 1 && (
                      <button
                        type="button"
                        className={`repair-mini-btn ${selectedEvent.tie_stop ? "active" : ""}`}
                        onClick={() => toggleTieStop(selectedIdx)}
                        title="Liaison de prolongation depuis la dernière note de la mesure précédente (même note)"
                      >
                        ←⌒
                      </button>
                    )}

                  {!selectedEvent.is_rest &&
                    selectedIdx === 0 &&
                    measureNumber > 1 && (
                      <button
                        type="button"
                        className={`repair-mini-btn ${selectedEvent.slur_stop ? "active" : ""}`}
                        onClick={() => toggleSlurStop(selectedIdx)}
                        title="Liaison de phrasé depuis la dernière note de la mesure précédente"
                      >
                        ←⁀
                      </button>
                    )}

                  {!selectedEvent.is_rest && (
                    <button
                      type="button"
                      className={`repair-mini-btn ${selectedEvent.tie_start ? "active" : ""}`}
                      onClick={() => toggleTieStart(selectedIdx)}
                      title={
                        selectedIdx === draftEvents.length - 1
                          ? "Liaison de prolongation vers la première note de la mesure suivante (même note)"
                          : "Liaison de prolongation vers la note suivante (même note)"
                      }
                    >
                      ⌒
                    </button>
                  )}

                  {!selectedEvent.is_rest && (
                    <button
                      type="button"
                      className={`repair-mini-btn ${selectedEvent.slur_start ? "active" : ""}`}
                      onClick={() => toggleSlurStart(selectedIdx)}
                      title={
                        selectedIdx === draftEvents.length - 1
                          ? "Liaison de phrasé vers la première note de la mesure suivante"
                          : "Liaison de phrasé vers la note suivante"
                      }
                    >
                      ⁀
                    </button>
                  )}

                  <button
                    type="button"
                    className="repair-mini-btn danger"
                    onClick={() =>
                      setDraftEvents((prev) =>
                        prev.filter((_, i) => i !== selectedIdx),
                      )
                    }
                    title="Supprimer cette note (touche Suppr)"
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              </div>
            ) : (
              <div className="repair-crop-empty">
                Mesure vide — cliquez sur la zone <strong>+</strong> de la portée
                ou sur « + Note » pour ajouter une note.
              </div>
            )}

            {/* Armure, chiffrage & clef */}
            <div className="repair-attr-bar">
              <label className="repair-attr-field">
                <span>Armure</span>
                <select
                  className="repair-dur-select"
                  value={draftKeyFifths}
                  onChange={(e) => setDraftKeyFifths(Number(e.target.value))}
                >
                  {KEY_SIGNATURE_CHOICES.map((k) => (
                    <option key={k.fifths} value={k.fifths}>
                      {k.label}
                    </option>
                  ))}
                </select>
              </label>

              <label className="repair-attr-field">
                <span>Mesure</span>
                <select
                  className="repair-dur-select"
                  value={`${draftTimeBeats}/${draftTimeBeatType}`}
                  onChange={(e) => {
                    const [b, bt] = e.target.value.split("/").map(Number);
                    if (b && bt) {
                      setDraftTimeBeats(b);
                      setDraftTimeBeatType(bt);
                    }
                  }}
                >
                  {TIME_SIGNATURE_CHOICES.map((ts) => (
                    <option key={ts.label} value={ts.label}>
                      {ts.label}
                    </option>
                  ))}
                </select>
              </label>

              <label className="repair-attr-field">
                <span>Clef</span>
                <select
                  className="repair-dur-select"
                  value={draftClef}
                  onChange={(e) => setDraftClef(e.target.value)}
                >
                  {CLEF_CHOICES.map((c) => (
                    <option key={c.token} value={c.token}>
                      {c.label}
                    </option>
                  ))}
                </select>
              </label>

              <label
                className="repair-attr-checkbox"
                title="Appliquer le changement d'armure ou de chiffrage à tous les pupitres sur cette mesure"
              >
                <input
                  type="checkbox"
                  checked={applyAttrAllParts}
                  onChange={(e) => setApplyAttrAllParts(e.target.checked)}
                />
                <span>Toutes les voix</span>
              </label>
            </div>
          </section>

          {/* 2. Section secondaire (dépliable) : relecture approfondie par analyse optique */}
          {adapter.capabilities.supportsLocalOmr && projectPath && (
            <section className="repair-section repair-ai-secondary">
              <button
                type="button"
                className="repair-ai-toggle"
                onClick={() => setShowAiPanel((v) => !v)}
                aria-expanded={showAiPanel}
              >
                <span className="repair-ai-toggle-left">
                  <Sparkles size={14} />
                  <strong>Relecture approfondie automatique</strong>
                  <span className="muted-hint">(optionnel)</span>
                </span>
                {showAiPanel ? (
                  <ChevronDown size={15} />
                ) : (
                  <ChevronRight size={15} />
                )}
              </button>

              {showAiPanel && (
                <div className="repair-ai-body">
                  <div className="repair-options-row">
                    <button
                      type="button"
                      className={`chip-toggle ${options.mask_lyrics ? "active" : ""}`}
                      onClick={() => toggleOption("mask_lyrics")}
                      title="Masquer les paroles trop proches de la portée"
                    >
                      Masquer paroles
                    </button>
                    <button
                      type="button"
                      className={`chip-toggle ${options.faint_scan ? "active" : ""}`}
                      onClick={() => toggleOption("faint_scan")}
                      title="Renforcer les traits fins sur un scan clair ou pâle"
                    >
                      Scan pâle
                    </button>
                    <button
                      type="button"
                      className={`chip-toggle ${options.heavy_ink ? "active" : ""}`}
                      onClick={() => toggleOption("heavy_ink")}
                      title="Alléger les traits sur une photocopie trop sombre"
                    >
                      Encre épaisse
                    </button>
                    <button
                      type="button"
                      className={`chip-toggle ${options.force_monophonic ? "active" : ""}`}
                      onClick={() => toggleOption("force_monophonic")}
                      title="Une seule note à la fois (évite les faux accords)"
                    >
                      Voix simple
                    </button>
                    <button
                      type="button"
                      className={`chip-toggle ${options.reanalyze_attributes ? "active" : ""}`}
                      onClick={() => toggleOption("reanalyze_attributes")}
                      title="Relire aussi l'armure, le chiffrage et la clef sur cette mesure"
                    >
                      Armure &amp; clef
                    </button>

                    <button
                      type="button"
                      className="primary-btn repair-rerun-btn"
                      disabled={isAnalyzingAi}
                      onClick={() =>
                        void runDeepAiAnalysis(
                          selectedPartId,
                          measureNumber,
                          options,
                        )
                      }
                    >
                      {isAnalyzingAi ? (
                        <Loader2 size={14} className="spin" />
                      ) : (
                        <RefreshCw size={14} />
                      )}
                      <span>
                        {isAnalyzingAi
                          ? "Analyse en cours…"
                          : "Lancer la relecture"}
                      </span>
                    </button>
                  </div>

                  {isAnalyzingAi && (
                    <div
                      className="repair-busy-banner"
                      role="status"
                      aria-live="polite"
                    >
                      <div className="repair-busy-head">
                        <Loader2 size={15} className="spin" />
                        <span>
                          Relecture haute précision en cours sur la mesure{" "}
                          {measureNumber}…
                        </span>
                      </div>
                      <div className="repair-progress-track">
                        <div className="repair-progress-bar" />
                      </div>
                    </div>
                  )}

                  {result && result.warnings.length > 0 && (
                    <div className="omr-warning-box">
                      <AlertTriangle size={14} />
                      <span>{result.warnings.join(" · ")}</span>
                    </div>
                  )}

                  {result && result.candidates.length > 0 && (
                    <div className="repair-candidates-list">
                      {result.candidates.map((cand) => (
                        <div key={cand.id} className="repair-candidate-card">
                          <div className="repair-candidate-info">
                            <div className="repair-candidate-head">
                              <strong>Proposition</strong>
                              <span
                                className={`confidence-pill ${
                                  cand.confidence_pct >= 75
                                    ? "high"
                                    : cand.confidence_pct >= 55
                                      ? "mid"
                                      : "low"
                                }`}
                              >
                                {cand.confidence_pct}%
                              </span>
                            </div>
                            <div className="repair-candidate-summary">
                              {cand.summary}
                            </div>
                          </div>
                          <div className="repair-candidate-actions">
                            <button
                              type="button"
                              className="secondary-btn"
                              onClick={() =>
                                handleLoadCandidateIntoEditor(cand)
                              }
                              title="Charger cette proposition sur la portée interactive"
                            >
                              Charger
                            </button>
                            <button
                              type="button"
                              className="primary-btn"
                              disabled={isApplying}
                              onClick={() => handleApplyCandidate(cand)}
                            >
                              <Check size={14} />
                              <span>Appliquer</span>
                            </button>
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              )}
            </section>
          )}
        </div>

        <div className="modal-footer repair-modal-footer">
          <span className="muted-hint">
            Clic droit (ou 2 doigts sur Mac) sur une mesure pour l&apos;ouvrir
            directement
          </span>
          <div className="repair-footer-actions">
            <button type="button" className="secondary-btn" onClick={onClose}>
              Annuler
            </button>
            <button
              type="button"
              className="primary-btn"
              disabled={isApplying || draftEvents.length === 0}
              onClick={() => void applyEventsToScore(draftEvents)}
            >
              {isApplying ? (
                <Loader2 size={14} className="spin" />
              ) : (
                <Check size={14} />
              )}
              <span>Enregistrer</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
