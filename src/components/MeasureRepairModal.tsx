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

const TIME_SIGNATURE_CHOICES: { beats: number; beatType: number; label: string }[] = [
  { beats: 4, beatType: 4, label: "4/4" },
  { beats: 3, beatType: 4, label: "3/4" },
  { beats: 2, beatType: 4, label: "2/4" },
  { beats: 6, beatType: 8, label: "6/8" },
  { beats: 9, beatType: 8, label: "9/8" },
  { beats: 12, beatType: 8, label: "12/8" },
  { beats: 3, beatType: 8, label: "3/8" },
  { beats: 2, beatType: 2, label: "2/2" },
  { beats: 6, beatType: 4, label: "6/4" },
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
  label: string;
}[] = [
  { noteType: "whole", baseTicks: 192, symbol: "𝅝", label: "Ronde" },
  { noteType: "half", baseTicks: 96, symbol: "𝅗𝅥", label: "Blanche" },
  { noteType: "quarter", baseTicks: 48, symbol: "♩", label: "Noire" },
  { noteType: "eighth", baseTicks: 24, symbol: "♪", label: "Croche" },
  { noteType: "16th", baseTicks: 12, symbol: "♬", label: "Double-croche" },
  { noteType: "32nd", baseTicks: 6, symbol: "𝅘𝅥𝅯", label: "Triple-croche" },
];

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
  return `${fr}${acc}${ev.octave} (${ev.step}${acc})`;
}

function formatShortPitch(ev: EditableMeasureEvent): string {
  if (ev.is_rest) return "Sil.";
  const acc = ev.alter > 0 ? "♯" : ev.alter < 0 ? "♭" : "";
  return `${ev.step}${acc}${ev.octave}`;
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
  if (tupletActual && tupletNormal && tupletActual > 0 && tupletNormal > 0 && tupletActual !== tupletNormal) {
    ticks = Math.max(1, Math.round((ticks * tupletNormal) / tupletActual));
  }
  return ticks;
}

function isTripletEvent(ev: EditableMeasureEvent): boolean {
  return ev.tuplet_actual === 3 && ev.tuplet_normal === 2;
}

function cloneEvents(events: EditableMeasureEvent[]): EditableMeasureEvent[] {
  return events.map((ev) => ({ ...ev }));
}

function defaultPitchForClef(clef: string, keyFifths: number): {
  step: string;
  alter: number;
  octave: number;
} {
  if (clef.includes("F4")) {
    return { step: "C", alter: defaultAlterForKey("C", keyFifths), octave: 3 };
  }
  if (clef.includes("8vb")) {
    return { step: "G", alter: defaultAlterForKey("G", keyFifths), octave: 3 };
  }
  return { step: "G", alter: defaultAlterForKey("G", keyFifths), octave: 4 };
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
  const [draftKeyFifths, setDraftKeyFifths] = useState<number>(0);
  const [draftTimeBeats, setDraftTimeBeats] = useState<number>(4);
  const [draftTimeBeatType, setDraftTimeBeatType] = useState<number>(4);
  const [draftClef, setDraftClef] = useState<string>("clef_G2");
  const [applyAttrAllParts, setApplyAttrAllParts] = useState<boolean>(true);
  const [isAnalyzing, setIsAnalyzing] = useState(false);
  const [isApplying, setIsApplying] = useState(false);
  const [isPlayingPreview, setIsPlayingPreview] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const previewTimersRef = useRef<number[]>([]);
  const requestSeqRef = useRef(0);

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
    setError(null);
  }, [isOpen, initialPartId, initialMeasureNumber, clearPreviewTimers]);

  const runAnalysis = useCallback(
    async (
      targetPartId: string,
      targetMeasure: number,
      targetOptions: OmrReanalyzeOptions,
      clearPreviousResult = false,
    ) => {
      const seq = ++requestSeqRef.current;
      if (clearPreviousResult) {
        setResult(null);
      }
      setIsAnalyzing(true);
      setError(null);
      try {
        const res = await adapter.omrReanalyzeMeasure(
          projectPath ?? "",
          targetPartId,
          targetMeasure,
          targetOptions,
          musicxml,
        );
        if (seq !== requestSeqRef.current) return;
        setResult(res);
        setDraftEvents(cloneEvents(res.current_events));
        setDraftKeyFifths(
          targetOptions.reanalyze_attributes &&
            res.detected_key_fifths !== undefined &&
            res.detected_key_fifths !== null
            ? res.detected_key_fifths
            : res.key_fifths,
        );
        setDraftTimeBeats(
          targetOptions.reanalyze_attributes && res.detected_time_beats
            ? res.detected_time_beats
            : res.time_beats,
        );
        setDraftTimeBeatType(
          targetOptions.reanalyze_attributes && res.detected_time_beat_type
            ? res.detected_time_beat_type
            : res.time_beat_type,
        );
        setDraftClef(
          targetOptions.reanalyze_attributes && res.detected_clef
            ? res.detected_clef
            : res.clef,
        );
      } catch (err) {
        if (seq !== requestSeqRef.current) return;
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        if (seq === requestSeqRef.current) {
          setIsAnalyzing(false);
        }
      }
    },
    [adapter, projectPath, musicxml],
  );

  useEffect(() => {
    if (!isOpen || !selectedPartId) return;
    void runAnalysis(selectedPartId, measureNumber, options, true);
    // Déclenche automatiquement à l'ouverture ou lors d'un changement de voix/mesure.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isOpen, selectedPartId, measureNumber]);

  useEffect(() => {
    return () => clearPreviewTimers();
  }, [clearPreviewTimers]);

  const selectedPart = useMemo(
    () => parts.find((p) => p.part_id === selectedPartId) ?? parts[0],
    [parts, selectedPartId],
  );

  const expectedTicks = useMemo(() => {
    return Math.max(
      1,
      Math.round((draftTimeBeats * WHOLE_NOTE_TICKS) / Math.max(1, draftTimeBeatType)),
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

  const currentBeatsDisplay = (currentTicks / beatScale).toFixed(2).replace(/\.00$/, "");
  const expectedBeatsDisplay = (expectedTicks / beatScale).toFixed(2).replace(/\.00$/, "");
  const rhythmExact = currentTicks === expectedTicks;

  const previewSingleNote = useCallback(
    (ev: EditableMeasureEvent) => {
      if (ev.is_rest) return;
      void adapter.playSingleNote(selectedPartId, eventToMidi(ev), 420);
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
        // Prolonge la durée si la note est liée à la suivante de même hauteur.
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

  const updateEvent = (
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
  };

  const stepPitch = (idx: number, delta: 1 | -1) => {
    const keyFifths = draftKeyFifths;
    updateEvent(
      idx,
      (ev) => {
        if (ev.is_rest) return ev;
        const curIdx = DIATONIC_STEPS.indexOf(
          ev.step as (typeof DIATONIC_STEPS)[number],
        );
        const safeIdx = curIdx >= 0 ? curIdx : 0;
        let nextIdx = safeIdx + delta;
        let nextOct = ev.octave;
        if (nextIdx >= DIATONIC_STEPS.length) {
          nextIdx = 0;
          nextOct = Math.min(7, nextOct + 1);
        } else if (nextIdx < 0) {
          nextIdx = DIATONIC_STEPS.length - 1;
          nextOct = Math.max(1, nextOct - 1);
        }
        const nextStep = DIATONIC_STEPS[nextIdx];
        return {
          ...ev,
          step: nextStep,
          octave: nextOct,
          alter: defaultAlterForKey(nextStep, keyFifths),
        };
      },
      true,
    );
  };

  const cycleAccidental = (idx: number) => {
    updateEvent(
      idx,
      (ev) => {
        if (ev.is_rest) return ev;
        const nextAlter = ev.alter === 0 ? 1 : ev.alter === 1 ? -1 : 0;
        return { ...ev, alter: nextAlter };
      },
      true,
    );
  };

  const toggleTieStart = (idx: number) => {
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
  };

  const toggleTieStop = (idx: number) => {
    setDraftEvents((prev) => {
      const next = cloneEvents(prev);
      const cur = next[idx];
      if (!cur || cur.is_rest) return prev;
      cur.tie_stop = !cur.tie_stop;
      return next;
    });
  };

  const addEvent = (isRest: boolean, afterIdx?: number) => {
    const keyFifths = draftKeyFifths;
    const clef = draftClef;
    const basePitch =
      draftEvents.find((e) => !e.is_rest) ?? defaultPitchForClef(clef, keyFifths);
    const remaining = Math.max(0, expectedTicks - currentTicks);
    const defaultType =
      remaining === 96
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
    setDraftEvents((prev) => {
      const next = cloneEvents(prev);
      if (afterIdx === undefined || afterIdx >= next.length) {
        next.push(newEv);
      } else {
        next.splice(afterIdx + 1, 0, newEv);
      }
      return next;
    });
    if (!isRest) previewSingleNote(newEv);
  };

  const addTripletGroup = () => {
    const keyFifths = draftKeyFifths;
    const clef = draftClef;
    const basePitch =
      draftEvents.find((e) => !e.is_rest) ?? defaultPitchForClef(clef, keyFifths);
    const group: EditableMeasureEvent[] = [0, 1, 2].map(() => ({
      is_rest: false,
      is_chord: false,
      step: basePitch.step,
      alter: basePitch.alter,
      octave: basePitch.octave,
      duration_ticks: 16, // croche de triolet (3 × 16 = 48 = 1 noire)
      note_type: "eighth",
      dots: 0,
      tie_start: false,
      tie_stop: false,
      tuplet_actual: 3,
      tuplet_normal: 2,
    }));
    setDraftEvents((prev) => [...prev, ...group]);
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
    setDraftEvents(cloneEvents(cand.events));
    if (cand.detected_key_fifths !== undefined && cand.detected_key_fifths !== null) {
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
      const clefDiff = Boolean(cand.detected_clef && cand.detected_clef !== result.clef);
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
    void applyEventsToScore(cand.events, candAttr);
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

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label="Réanalyse localisée et éditeur de mesure"
    >
      <div className="modal-card repair-modal-card">
        <div className="modal-header repair-modal-header">
          <div className="repair-header-title">
            <Sparkles size={18} />
            <strong>Corriger une mesure</strong>
            <span className="meta-pill accent">500 DPI · Multi-passes</span>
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
                disabled={measureNumber <= 1 || isAnalyzing}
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
                  isAnalyzing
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
          {isAnalyzing && (
            <div className="repair-busy-banner" role="status" aria-live="polite">
              <div className="repair-busy-head">
                <Loader2 size={16} className="spin" />
                <span>
                  Rastérisation 500 DPI et analyse IA en cours (4 passes
                  parallèles) — {selectedPart?.label ?? selectedPartId}, mesure{" "}
                  {measureNumber}…
                </span>
              </div>
              <div className="repair-progress-track">
                <div className="repair-progress-bar" />
              </div>
            </div>
          )}

          {error && (
            <div className="omr-warning-box error">
              <AlertTriangle size={15} />
              <span>{error}</span>
            </div>
          )}

          {/* 1. Extrait zoomé du PDF original à 500 DPI */}
          <section className="repair-section">
            <div className="repair-section-head">
              <strong>Original PDF (zoom haute définition)</strong>
              {result && (
                <div className="repair-meta-pills">
                  {result.page_number && (
                    <span className="meta-pill">Page {result.page_number}</span>
                  )}
                  <span className="meta-pill">{formatClefLabel(result.clef)}</span>
                  <span className="meta-pill">{formatKeyLabel(result.key_fifths)}</span>
                  <span className="meta-pill">
                    {result.time_beats}/{result.time_beat_type}
                  </span>
                </div>
              )}
            </div>

            {isAnalyzing && !result?.crop_image_data_url ? (
              <div className="repair-crop-placeholder">
                <Loader2 size={18} className="spin" />
                <span>
                  Rastérisation 500 DPI et analyse multi-passes en cours…
                </span>
              </div>
            ) : result?.crop_image_data_url ? (
              <div className={`repair-crop-frame ${isAnalyzing ? "is-loading" : ""}`}>
                <img
                  src={result.crop_image_data_url}
                  alt={`Extrait PDF original mesure ${measureNumber}`}
                />
                {isAnalyzing && (
                  <div className="repair-loading-overlay">
                    <Loader2 size={20} className="spin" />
                    <span>Réanalyse 500 DPI…</span>
                  </div>
                )}
              </div>
            ) : (
              <div className="repair-crop-empty">
                Aucun extrait PDF disponible pour cette partition — vous pouvez
                éditer les notes manuellement ci-dessous.
              </div>
            )}
          </section>

          {/* 2. Paramètres ciblés + Relance IA + Propositions */}
          {adapter.capabilities.supportsLocalOmr && projectPath && (
            <section className="repair-section">
              <div className="repair-section-head">
                <strong>Réanalyse IA renforcée (4 passes parallèles)</strong>
                {result && result.elapsed_ms > 0 && !isAnalyzing && (
                  <span className="muted-hint">
                    Calculé en {(result.elapsed_ms / 1000).toFixed(2)} s
                  </span>
                )}
              </div>

              <div className="repair-options-row">
                <button
                  type="button"
                  className={`chip-toggle ${options.mask_lyrics ? "active" : ""}`}
                  onClick={() => toggleOption("mask_lyrics")}
                  title="Resserre le cadrage vertical pour masquer les paroles collées à la portée"
                >
                  Masquer paroles
                </button>
                <button
                  type="button"
                  className={`chip-toggle ${options.faint_scan ? "active" : ""}`}
                  onClick={() => toggleOption("faint_scan")}
                  title="Renforce le contraste pour un scan pâle ou des traits fins"
                >
                  Scan pâle
                </button>
                <button
                  type="button"
                  className={`chip-toggle ${options.heavy_ink ? "active" : ""}`}
                  onClick={() => toggleOption("heavy_ink")}
                  title="Affine les traits pour une impression sombre ou baveuse"
                >
                  Encre épaisse
                </button>
                <button
                  type="button"
                  className={`chip-toggle ${options.force_monophonic ? "active" : ""}`}
                  onClick={() => toggleOption("force_monophonic")}
                  title="Supprime les accords parasites sur une ligne chorale à 1 voix"
                >
                  Monophonique
                </button>
                <button
                  type="button"
                  className={`chip-toggle ${options.include_staff_context ? "active" : ""}`}
                  onClick={() => toggleOption("include_staff_context")}
                  title="Privilégie la lecture sur la portée complète à 500 DPI"
                >
                  Contexte portée
                </button>
                <button
                  type="button"
                  className={`chip-toggle ${options.reanalyze_attributes ? "active" : ""}`}
                  onClick={() => toggleOption("reanalyze_attributes")}
                  title="Réanalyse aussi l'armure (dièses/bémols), le chiffrage et la clef sur cette mesure au lieu de garder ceux déjà enregistrés"
                >
                  Armure & signature
                </button>

                <button
                  type="button"
                  className="primary-btn repair-rerun-btn"
                  disabled={isAnalyzing}
                  onClick={() =>
                    void runAnalysis(selectedPartId, measureNumber, options)
                  }
                >
                  {isAnalyzing ? (
                    <Loader2 size={14} className="spin" />
                  ) : (
                    <RefreshCw size={14} />
                  )}
                  <span>
                    {isAnalyzing ? "Analyse 500 DPI…" : "Relancer l'IA"}
                  </span>
                </button>
              </div>

              {result && result.warnings.length > 0 && (
                <div className="omr-warning-box">
                  <AlertTriangle size={14} />
                  <span>{result.warnings.join(" · ")}</span>
                </div>
              )}

              {result && result.candidates.length > 0 && (
                <div className={`repair-candidates-list ${isAnalyzing ? "is-loading" : ""}`}>
                  {result.candidates.map((cand) => (
                    <div key={cand.id} className="repair-candidate-card">
                      <div className="repair-candidate-info">
                        <div className="repair-candidate-head">
                          <strong>{cand.label}</strong>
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
                          onClick={() => handleLoadCandidateIntoEditor(cand)}
                          title="Charger cette proposition dans l'éditeur manuel pour l'ajuster"
                        >
                          Éditer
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
            </section>
          )}

          {/* 3. Éditeur manuel rapide (filet de sécurité 100 % fiable) */}
          <section className="repair-section">
            <div className="repair-section-head">
              <div className="repair-editor-title">
                <Music size={15} />
                <strong>Éditeur rapide de la mesure</strong>
                <span
                  className={`rhythm-badge ${rhythmExact ? "ok" : "warn"}`}
                  title="Somme des durées par rapport à la signature rythmique"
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
                  title="Écouter la mesure éditée au tempo actuel"
                >
                  <Volume2 size={14} />
                  <span>{isPlayingPreview ? "Lecture…" : "Écouter"}</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() => addEvent(false)}
                >
                  <Plus size={14} />
                  <span>Note</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={addTripletGroup}
                  title="Insère un triolet de 3 croches (1 temps)"
                >
                  <Plus size={14} />
                  <span>Triolet</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() => addEvent(true)}
                >
                  <Plus size={14} />
                  <span>Silence</span>
                </button>
                {currentTicks < expectedTicks && (
                  <button
                    type="button"
                    className="secondary-btn"
                    onClick={fillRemainingWithRest}
                    title="Complète le temps restant avec un ou plusieurs silences"
                  >
                    Compléter silence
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
                    title="Rétablir la mesure actuelle"
                  >
                    <RotateCcw size={14} />
                  </button>
                )}
              </div>
            </div>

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
                <span>Signature</span>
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
                title="Applique ou supprime le changement d'armure / signature sur l'ensemble des pupitres à cette mesure"
              >
                <input
                  type="checkbox"
                  checked={applyAttrAllParts}
                  onChange={(e) => setApplyAttrAllParts(e.target.checked)}
                />
                <span>Toutes les voix</span>
              </label>
            </div>

            {draftEvents.length === 0 ? (
              <div className="repair-crop-empty">
                Aucun événement dans cette mesure. Cliquez sur « + Note » ou « +
                Silence » pour commencer.
              </div>
            ) : (
              <div className="repair-events-grid">
                {draftEvents.map((ev, idx) => (
                  <div
                    key={idx}
                    className={`repair-event-card ${ev.is_rest ? "is-rest" : ""}`}
                  >
                    <div className="repair-event-top">
                      <span className="repair-event-idx">#{idx + 1}</span>
                      <button
                        type="button"
                        className="repair-mode-pill"
                        onClick={() =>
                          updateEvent(idx, (cur) => ({
                            ...cur,
                            is_rest: !cur.is_rest,
                            tie_start: false,
                            tie_stop: false,
                          }))
                        }
                        title="Basculer entre Note et Silence"
                      >
                        {ev.is_rest ? "Silence" : formatShortPitch(ev)}
                      </button>
                      <button
                        type="button"
                        className="repair-mini-btn danger"
                        onClick={() =>
                          setDraftEvents((prev) =>
                            prev.filter((_, i) => i !== idx),
                          )
                        }
                        title="Supprimer cet événement"
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>

                    {!ev.is_rest && (
                      <div className="repair-pitch-controls">
                        <button
                          type="button"
                          className="repair-mini-btn"
                          onClick={() => stepPitch(idx, -1)}
                          title="Descendre d'un degré"
                        >
                          <ChevronDown size={14} />
                        </button>
                        <button
                          type="button"
                          className="repair-pitch-display"
                          onClick={() => previewSingleNote(ev)}
                          title="Cliquer pour écouter cette note"
                        >
                          {formatPitchLabel(ev)}
                        </button>
                        <button
                          type="button"
                          className="repair-mini-btn"
                          onClick={() => stepPitch(idx, 1)}
                          title="Monter d'un degré"
                        >
                          <ChevronUp size={14} />
                        </button>
                        <button
                          type="button"
                          className={`repair-mini-btn acc ${ev.alter !== 0 ? "active" : ""}`}
                          onClick={() => cycleAccidental(idx)}
                          title="Altération : ♮ / ♯ / ♭"
                        >
                          {ev.alter > 0 ? "♯" : ev.alter < 0 ? "♭" : "♮"}
                        </button>
                      </div>
                    )}

                    <div className="repair-duration-row">
                      <select
                        className="repair-dur-select"
                        value={ev.note_type}
                        onChange={(e) => {
                          const nextType = e.target.value;
                          updateEvent(idx, (cur) => ({
                            ...cur,
                            note_type: nextType,
                            duration_ticks: computeDurationTicks(
                              nextType,
                              cur.dots,
                              cur.tuplet_actual,
                              cur.tuplet_normal,
                            ),
                          }));
                        }}
                        aria-label="Durée"
                      >
                        {DURATION_CHOICES.map((d) => (
                          <option key={d.noteType} value={d.noteType}>
                            {d.symbol} {d.label}
                          </option>
                        ))}
                      </select>

                      <button
                        type="button"
                        className={`repair-mini-btn ${ev.dots > 0 ? "active" : ""}`}
                        onClick={() =>
                          updateEvent(idx, (cur) => {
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
                        title="Pointée (×1,5)"
                      >
                        •
                      </button>

                      <button
                        type="button"
                        className={`repair-mini-btn ${isTripletEvent(ev) ? "active" : ""}`}
                        onClick={() =>
                          updateEvent(idx, (cur) => {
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

                      {!ev.is_rest && idx === 0 && measureNumber > 1 && (
                        <button
                          type="button"
                          className={`repair-mini-btn ${ev.tie_stop ? "active" : ""}`}
                          onClick={() => toggleTieStop(idx)}
                          title="Lier depuis la dernière note de la mesure précédente"
                        >
                          ←⌒
                        </button>
                      )}

                      {!ev.is_rest && (
                        <button
                          type="button"
                          className={`repair-mini-btn ${ev.tie_start ? "active" : ""}`}
                          onClick={() => toggleTieStart(idx)}
                          title={
                            idx === draftEvents.length - 1
                              ? "Lier vers la 1re note de la mesure suivante (synchronise la liaison et l'altération)"
                              : "Lier vers la note suivante"
                          }
                        >
                          ⌒
                        </button>
                      )}

                      <button
                        type="button"
                        className="repair-mini-btn"
                        onClick={() => addEvent(false, idx)}
                        title="Insérer une note après"
                      >
                        +
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </section>
        </div>

        <div className="modal-footer repair-modal-footer">
          <span className="muted-hint">
            Astuce : clic droit sur n'importe quelle mesure de la partition pour
            ouvrir directement cet outil.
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
              <span>Appliquer & enregistrer</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
