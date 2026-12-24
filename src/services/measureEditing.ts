/**
 * Outils partagés d'édition d'une mesure : hauteurs, durées, armure.
 * Utilisés par l'éditeur de mesure détaillé et par le mode édition de la partition.
 */
import type { EditableMeasureEvent } from "../types/choral";

export const DIATONIC_STEPS = ["C", "D", "E", "F", "G", "A", "B"] as const;
export const STEP_SEMITONES: Record<string, number> = {
  C: 0,
  D: 2,
  E: 4,
  F: 5,
  G: 7,
  A: 9,
  B: 11,
};
export const STEP_FRENCH: Record<string, string> = {
  C: "Do",
  D: "Ré",
  E: "Mi",
  F: "Fa",
  G: "Sol",
  A: "La",
  B: "Si",
};

export const SHARP_ORDER = ["F", "C", "G", "D", "A", "E", "B"];
export const FLAT_ORDER = ["B", "E", "A", "D", "G", "C", "F"];

export const DIVISIONS_PER_QUARTER = 48;
export const WHOLE_NOTE_TICKS = DIVISIONS_PER_QUARTER * 4; // 192

export const DURATION_CHOICES: {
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

export function clefBottomDiatonic(clef: string): number {
  if (clef.includes("F4")) return 2 * 7 + 4; // G2 = 18
  if (clef.includes("8vb")) return 3 * 7 + 2; // E3 = 23
  if (clef.includes("C3")) return 3 * 7 + 3; // F3 = 24
  if (clef.includes("C4")) return 3 * 7 + 1; // D3 = 22
  return 4 * 7 + 2; // E4 = 30
}

export function pitchToDiatonic(step: string, octave: number): number {
  const idx = DIATONIC_STEPS.indexOf(step as (typeof DIATONIC_STEPS)[number]);
  return octave * 7 + (idx >= 0 ? idx : 0);
}

export function diatonicToPitch(diatonic: number): { step: string; octave: number } {
  const clamped = Math.max(10, Math.min(54, diatonic));
  const octave = Math.floor(clamped / 7);
  const stepIdx = ((clamped % 7) + 7) % 7;
  return { step: DIATONIC_STEPS[stepIdx], octave };
}

export function defaultAlterForKey(step: string, keyFifths: number): number {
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

export function eventToMidi(ev: EditableMeasureEvent): number {
  const semi = STEP_SEMITONES[ev.step] ?? 0;
  return Math.max(24, Math.min(108, (ev.octave + 1) * 12 + semi + ev.alter));
}

export function formatPitchLabel(ev: EditableMeasureEvent): string {
  if (ev.is_rest) return "Silence";
  const acc = ev.alter > 0 ? "♯" : ev.alter < 0 ? "♭" : "";
  const fr = STEP_FRENCH[ev.step] ?? ev.step;
  return `${fr}${acc}${ev.octave}`;
}

export function formatClefLabel(clef: string): string {
  if (clef.includes("F4")) return "Clef de Fa";
  if (clef.includes("8vb")) return "Clef de Sol 8vb (Ténor)";
  if (clef.includes("C3")) return "Clef d'Ut 3";
  if (clef.includes("C4")) return "Clef d'Ut 4";
  return "Clef de Sol";
}

export function formatKeyLabel(fifths: number): string {
  if (fifths === 0) return "0 altération";
  if (fifths > 0) return `${fifths} ♯`;
  return `${Math.abs(fifths)} ♭`;
}

export function computeDurationTicks(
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

export function isTripletEvent(ev: EditableMeasureEvent): boolean {
  return ev.tuplet_actual === 3 && ev.tuplet_normal === 2;
}

/** Note chantée pouvant porter une syllabe (ni silence, ni note ajoutée à un accord). */
export function isSungEvent(ev: EditableMeasureEvent): boolean {
  return !ev.is_rest && !ev.is_chord;
}

/** Reporte les paroles de `source` sur `target` dans l'ordre des notes chantées (relecture automatique). */
export function withLyricsFrom(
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

export function cloneEvents(events: EditableMeasureEvent[]): EditableMeasureEvent[] {
  return events.map((ev) => ({ ...ev }));
}

export function defaultPitchForClef(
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

export function keySignatureRelSteps(clef: string, keyFifths: number): number[] {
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

// ─────────────────────────────────────────────────────────────────────────────
// Mode édition de la partition : opérations sur la liste d'événements d'une mesure.
// Une « position » est une note seule, un silence ou un accord (la tête et ses notes ajoutées).
// ─────────────────────────────────────────────────────────────────────────────

export type EditTool = "select" | "note" | "rest" | "lyrics" | "link";

export interface InputDuration {
  noteType: string;
  dots: number;
  triplet: boolean;
}

export interface EventPitch {
  step: string;
  alter: number;
  octave: number;
}

/** Durée totale d'une mesure attendue par son chiffrage, en unités de l'éditeur (48 par noire). */
export function expectedMeasureTicks(timeBeats: number, timeBeatType: number): number {
  return Math.round((timeBeats * WHOLE_NOTE_TICKS) / Math.max(1, timeBeatType));
}

/** Somme des durées des notes et silences (les notes ajoutées à un accord ne comptent pas). */
export function measureTicks(events: EditableMeasureEvent[]): number {
  return events.reduce((sum, ev) => (ev.is_chord ? sum : sum + ev.duration_ticks), 0);
}

/** Indice de la tête de la position qui contient l'événement `idx`. */
export function groupHead(events: EditableMeasureEvent[], idx: number): number {
  let i = Math.max(0, Math.min(idx, events.length - 1));
  while (i > 0 && events[i].is_chord) i -= 1;
  return i;
}

/** Indice juste après la dernière note de la position qui commence en `head`. */
export function groupEnd(events: EditableMeasureEvent[], head: number): number {
  let i = head + 1;
  while (i < events.length && events[i].is_chord) i += 1;
  return i;
}

export function durationFields(
  dur: InputDuration,
): Pick<EditableMeasureEvent, "note_type" | "dots" | "duration_ticks" | "tuplet_actual" | "tuplet_normal"> {
  const tupletActual = dur.triplet ? 3 : null;
  const tupletNormal = dur.triplet ? 2 : null;
  return {
    note_type: dur.noteType,
    dots: dur.dots,
    tuplet_actual: tupletActual,
    tuplet_normal: tupletNormal,
    duration_ticks: computeDurationTicks(dur.noteType, dur.dots, tupletActual, tupletNormal),
  };
}

export function eventDuration(ev: EditableMeasureEvent): InputDuration {
  return { noteType: ev.note_type, dots: ev.dots, triplet: isTripletEvent(ev) };
}

export function makeEvent(dur: InputDuration, pitch: EventPitch | null): EditableMeasureEvent {
  return {
    is_rest: pitch === null,
    is_chord: false,
    step: pitch ? pitch.step : "R",
    alter: pitch ? pitch.alter : 0,
    octave: pitch ? pitch.octave : 4,
    tie_start: false,
    tie_stop: false,
    slur_start: false,
    slur_stop: false,
    lyric: null,
    ...durationFields(dur),
  };
}

/** Hauteur d'une position sur la portée : `staffStep` demi-interlignes au-dessus de la ligne du bas. */
export function pitchFromStaffStep(clef: string, staffStep: number, keyFifths: number): EventPitch {
  const { step, octave } = diatonicToPitch(clefBottomDiatonic(clef) + staffStep);
  return { step, octave, alter: defaultAlterForKey(step, keyFifths) };
}

export interface EditResult {
  events: EditableMeasureEvent[];
  /** Événement à sélectionner après l'opération (null : aucun). */
  index: number | null;
}

/** Insère une nouvelle position avant l'événement `beforeIndex` (en fin de mesure si hors limites). */
export function insertEvent(
  events: EditableMeasureEvent[],
  beforeIndex: number,
  ev: EditableMeasureEvent,
): EditResult {
  const at =
    beforeIndex >= events.length || beforeIndex < 0 ? events.length : groupHead(events, beforeIndex);
  const next = cloneEvents(events);
  next.splice(at, 0, { ...ev, is_chord: false });
  return { events: next, index: at };
}

/** Ajoute une note à l'accord de la position `idx` (un silence devient une note). */
export function addChordNote(
  events: EditableMeasureEvent[],
  idx: number,
  pitch: EventPitch,
): EditResult {
  const head = groupHead(events, idx);
  const next = cloneEvents(events);
  const h = next[head];
  if (h.is_rest) {
    next[head] = { ...h, is_rest: false, ...pitch };
    return { events: next, index: head };
  }
  const end = groupEnd(next, head);
  const same = next.slice(head, end).some(
    (e) => e.step === pitch.step && e.octave === pitch.octave && e.alter === pitch.alter,
  );
  if (same) return { events: next, index: head };
  next.splice(end, 0, {
    ...h,
    ...pitch,
    is_chord: true,
    lyric: null,
    tie_start: false,
    tie_stop: false,
    slur_start: false,
    slur_stop: false,
  });
  return { events: next, index: end };
}

/** Supprime l'événement `idx` : une note d'accord seule, ou toute la position. */
export function removeEvent(events: EditableMeasureEvent[], idx: number): EditResult {
  if (idx < 0 || idx >= events.length) return { events, index: null };
  const next = cloneEvents(events);
  const head = groupHead(next, idx);
  const end = groupEnd(next, head);
  if (end - head > 1) {
    // Accord : on retire seulement cette note ; la suivante devient la tête si besoin.
    const removed = next.splice(idx, 1)[0];
    if (!removed.is_chord) {
      next[idx] = { ...next[idx], is_chord: false, lyric: removed.lyric ?? next[idx].lyric ?? null };
    }
    return { events: next, index: head };
  }
  next.splice(head, 1);
  if (next.length === 0) return { events: next, index: null };
  return { events: next, index: Math.min(head, next.length - 1) };
}

/** Change la note ou l'accord `idx` en silence de même durée (ou l'inverse). */
export function toggleRest(
  events: EditableMeasureEvent[],
  idx: number,
  pitch: EventPitch,
): EditResult {
  const head = groupHead(events, idx);
  const end = groupEnd(events, head);
  const next = cloneEvents(events);
  const h = next[head];
  const replaced: EditableMeasureEvent = h.is_rest
    ? { ...h, is_rest: false, ...pitch }
    : { ...h, is_rest: true, step: "R", alter: 0, octave: 4, lyric: null, tie_start: false, tie_stop: false };
  next.splice(head, end - head, replaced);
  return { events: next, index: head };
}

/** Applique une durée à toute la position `idx`. */
export function setDuration(
  events: EditableMeasureEvent[],
  idx: number,
  dur: InputDuration,
): EditResult {
  const head = groupHead(events, idx);
  const end = groupEnd(events, head);
  const fields = durationFields(dur);
  const next = events.map((ev, i) => (i >= head && i < end ? { ...ev, ...fields } : { ...ev }));
  return { events: next, index: idx };
}

/** Monte ou descend la note `idx` de `steps` degrés en suivant l'armure. */
export function transposeEvent(
  events: EditableMeasureEvent[],
  idx: number,
  steps: number,
  keyFifths: number,
): EditResult {
  const ev = events[idx];
  if (!ev || ev.is_rest) return { events, index: idx };
  const { step, octave } = diatonicToPitch(pitchToDiatonic(ev.step, ev.octave) + steps);
  const next = cloneEvents(events);
  next[idx] = { ...ev, step, octave, alter: defaultAlterForKey(step, keyFifths) };
  return { events: next, index: idx };
}

export function setAlter(events: EditableMeasureEvent[], idx: number, alter: number): EditResult {
  const ev = events[idx];
  if (!ev || ev.is_rest) return { events, index: idx };
  const next = cloneEvents(events);
  next[idx] = { ...ev, alter };
  return { events: next, index: idx };
}

/** Liaison de tenue vers la note suivante (même hauteur), sur toute la position. */
/**
 * Liaison de prolongation au départ de la note `idx`. Une liaison a deux bouts : dans la même
 * mesure, la note suivante de même hauteur reçoit (ou perd) l'arrivée de la liaison ; sans elle,
 * l'enregistrement effacerait la liaison incomplète. Depuis la dernière note de la mesure,
 * l'arrivée est posée dans la mesure suivante à l'enregistrement.
 */
export function toggleTieStart(events: EditableMeasureEvent[], idx: number): EditResult {
  const ev = events[idx];
  if (!ev || ev.is_rest) return { events, index: idx };
  const on = !ev.tie_start;
  const next = cloneEvents(events);
  next[idx] = { ...ev, tie_start: on };
  const following = groupEnd(events, groupHead(events, idx));
  if (following < events.length && !events[following].is_rest) {
    const end = groupEnd(events, following);
    const sameStep = (e: EditableMeasureEvent) => e.step === ev.step && e.octave === ev.octave;
    let target = -1;
    for (let i = following; i < end; i += 1) {
      if (sameStep(events[i])) {
        target = i;
        break;
      }
    }
    if (target >= 0) next[target] = { ...next[target], tie_stop: on };
  }
  return { events: next, index: idx };
}

export function setLyric(events: EditableMeasureEvent[], idx: number, text: string): EditResult {
  const head = groupHead(events, idx);
  const ev = events[head];
  if (!ev || ev.is_rest) return { events, index: idx };
  const next = cloneEvents(events);
  const clean = text.trim();
  next[head] = { ...ev, lyric: clean.length > 0 ? clean : null };
  return { events: next, index: head };
}

/** Note chantée suivante (`dir` = 1) ou précédente (`dir` = −1) dans la mesure, ou null. */
export function nextSungIndex(
  events: EditableMeasureEvent[],
  from: number,
  dir: 1 | -1,
): number | null {
  for (let i = from + dir; i >= 0 && i < events.length; i += dir) {
    if (isSungEvent(events[i])) return i;
  }
  return null;
}

export function firstSungIndex(events: EditableMeasureEvent[], fromEnd = false): number | null {
  return fromEnd ? nextSungIndex(events, events.length, -1) : nextSungIndex(events, -1, 1);
}

/** Libellé d'une durée en temps, pour l'indicateur de longueur : « 3 ½ / 4 temps ». */
export function formatBeats(ticks: number, timeBeatType: number): string {
  const unit = WHOLE_NOTE_TICKS / Math.max(1, timeBeatType);
  const value = ticks / unit;
  const whole = Math.floor(value + 1e-6);
  const frac = value - whole;
  const fracs: [number, string][] = [
    [0.25, "¼"],
    [1 / 3, "⅓"],
    [0.5, "½"],
    [2 / 3, "⅔"],
    [0.75, "¾"],
  ];
  if (frac < 0.02) return `${whole}`;
  const found = fracs.find(([f]) => Math.abs(frac - f) < 0.02);
  if (found) return whole > 0 ? `${whole} ${found[1]}` : found[1];
  return value.toFixed(2).replace(".", ",");
}

/** Décompose une durée en silences usuels (du plus long au plus court). */
export function restsForTicks(ticks: number): EditableMeasureEvent[] {
  const out: EditableMeasureEvent[] = [];
  let left = ticks;
  for (const d of DURATION_CHOICES) {
    while (left >= d.baseTicks) {
      out.push(makeEvent({ noteType: d.noteType, dots: 0, triplet: false }, null));
      left -= d.baseTicks;
    }
  }
  return out;
}

/**
 * Remplace le silence `idx` par la note `ev` : si la note est plus courte, la fin du silence
 * reste en silences, et la mesure garde sa longueur.
 */
export function replaceRestWithNote(
  events: EditableMeasureEvent[],
  idx: number,
  ev: EditableMeasureEvent,
): EditResult {
  const head = groupHead(events, idx);
  const restEv = events[head];
  if (!restEv || !restEv.is_rest) return insertEvent(events, idx, ev);
  const next = cloneEvents(events);
  const remainder = restEv.duration_ticks - ev.duration_ticks;
  const filler = remainder > 0 ? restsForTicks(remainder) : [];
  next.splice(head, 1, { ...ev, is_chord: false }, ...filler);
  return { events: next, index: head };
}

/** Place de la note d'arrivée par rapport à celle de départ. */
export type LinkRelation = "same-measure" | "next-measure" | "later-measure";

export interface LinkPlan {
  /** Prolongation (même note tenue, jouée d'un seul son) ou phrasé (notes différentes). */
  kind: "tie" | "slur";
  /** Vrai : la liaison est posée ; faux : elle existait et est retirée. */
  on: boolean;
  startEvents: EditableMeasureEvent[];
  /** Mêmes événements que `startEvents` quand les deux notes sont dans la même mesure. */
  endEvents: EditableMeasureEvent[];
}

/**
 * Liaison entre une note de départ et une note d'arrivée choisies par le musicien. Deux notes
 * qui se suivent à la même hauteur reçoivent une liaison de prolongation (une seule note jouée) ;
 * sinon, une liaison de phrasé les relie. Relier deux notes déjà liées retire la liaison.
 */
export function planLink(
  startEvents: EditableMeasureEvent[],
  startIdx: number,
  endEvents: EditableMeasureEvent[],
  endIdx: number,
  relation: LinkRelation,
): LinkPlan | null {
  const start = startEvents[startIdx];
  const end = endEvents[endIdx];
  if (!start || start.is_rest || !end || end.is_rest) return null;
  const startNext = cloneEvents(startEvents);
  const endNext = relation === "same-measure" ? startNext : cloneEvents(endEvents);

  const startHead = groupHead(startEvents, startIdx);
  const endHead = groupHead(endEvents, endIdx);
  const consecutive =
    relation === "same-measure"
      ? groupEnd(startEvents, startHead) === endHead
      : relation === "next-measure" &&
        groupEnd(startEvents, startHead) >= startEvents.length &&
        endHead === 0;

  // Prolongation : la note de même hauteur dans la position d'arrivée (accord compris).
  let tieTarget = -1;
  if (consecutive) {
    const stop = groupEnd(endEvents, endHead);
    for (let i = endHead; i < stop; i += 1) {
      const e = endEvents[i];
      if (!e.is_rest && e.step === start.step && e.octave === start.octave) {
        tieTarget = i;
        break;
      }
    }
  }
  if (tieTarget >= 0) {
    const on = !(start.tie_start && endEvents[tieTarget].tie_stop);
    startNext[startIdx] = { ...startNext[startIdx], tie_start: on };
    endNext[tieTarget] = {
      ...endNext[tieTarget],
      tie_stop: on,
      // La note tenue garde l'altération de la note de départ.
      ...(on ? { alter: start.alter } : {}),
    };
    return { kind: "tie", on, startEvents: startNext, endEvents: endNext };
  }

  const on = !(startEvents[startHead].slur_start && endEvents[endHead].slur_stop);
  startNext[startHead] = { ...startNext[startHead], slur_start: on };
  endNext[endHead] = { ...endNext[endHead], slur_stop: on };
  return { kind: "slur", on, startEvents: startNext, endEvents: endNext };
}
