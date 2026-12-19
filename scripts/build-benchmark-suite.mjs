import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import createVerovioModule from "verovio/wasm";
import { VerovioToolkit } from "verovio/esm";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const BENCH_DIR = path.join(ROOT, "benchmarks");
fs.mkdirSync(BENCH_DIR, { recursive: true });

// Divisions = 48 ticks per quarter note (exact integer ticks for 16th=12, 8th=24, 4th=48, 2nd=96, 1st=192)
const DIV = 48;

const DUR_MAP = {
  "1": { ticks: 192, type: "whole", dots: 0 },
  "2.": { ticks: 144, type: "half", dots: 1 },
  "2": { ticks: 96, type: "half", dots: 0 },
  "4.": { ticks: 72, type: "quarter", dots: 1 },
  "4": { ticks: 48, type: "quarter", dots: 0 },
  "8.": { ticks: 36, type: "eighth", dots: 1 },
  "8": { ticks: 24, type: "eighth", dots: 0 },
  "16": { ticks: 12, type: "16th", dots: 0 },
};

function keyAlter(fifths, step) {
  const sharpOrder = ["F", "C", "G", "D", "A", "E", "B"];
  const flatOrder = ["B", "E", "A", "D", "G", "C", "F"];
  if (fifths > 0 && sharpOrder.slice(0, fifths).includes(step)) return 1;
  if (fifths < 0 && flatOrder.slice(0, -fifths).includes(step)) return -1;
  return 0;
}

function parsePitch(p) {
  // Format: "C#4", "Bb3", "A4", "F4"
  const m = /^([A-G])(#|b|n)?(\d)$/.exec(p);
  if (!m) throw new Error(`Invalid pitch: ${p}`);
  const step = m[1];
  const alter = m[2] === "#" ? 1 : m[2] === "b" ? -1 : 0;
  const octave = Number(m[3]);
  return { step, alter, octave };
}

function n(pitch, dur, opts = {}) {
  return { kind: "note", pitch, dur, ...opts };
}
function r(dur, opts = {}) {
  return { kind: "rest", dur, ...opts };
}

// ============================================================================
// Partition chorale SATB de référence (24 mesures, 3 pages, 6 systèmes)
// Couvre :
// - M1..M12  : La majeur (3 dièses, 4/4) — mélodie lyrique, syncopes liées, altérations accidentelles,
//              rondes sur portée et sur ligne supplémentaire, blanches creuses, croches ligaturées,
//              doubles-croches (16-16-8), nuances (pp, mp, mf, f) et paroles denses.
// - M13..M18 : Modulation vers Mi majeur / Do# mineur (4 dièses) + changement de chiffrage 3/4 en M17 !
// - M19..M24 : Modulation vers Fa majeur (1 bémol, 3/4) — bémols, bécarres, lignes supplémentaires
//              aiguës et graves, ronde/blanche pointée finale sous `pp` avec double-barre finale.
// ============================================================================

const MEASURE_SPECS = [
  // ---- M1..M4 : A major (3 sharps), 4/4 ----
  {
    num: 1,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("A4", "4", { dyn: "mf", lyric: "O" }),
        n("B4", "8", { beam: "begin", lyric: "hear" }),
        n("C#5", "8", { beam: "end", lyric: "our" }),
        n("E5", "4.", { lyric: "song" }),
        n("D5", "8", { lyric: "a-" }),
      ],
      P2: [
        n("E4", "4", { dyn: "mf", lyric: "O" }),
        n("E4", "4", { lyric: "hear" }),
        n("A4", "4", { lyric: "our" }),
        n("G#4", "4", { lyric: "song" }),
      ],
      P3: [
        n("C#4", "4", { dyn: "mf", lyric: "O" }),
        n("B3", "4", { lyric: "hear" }),
        n("C#4", "4", { lyric: "our" }),
        n("B3", "4", { lyric: "song" }),
      ],
      P4: [
        n("A2", "2", { dyn: "mf", lyric: "O" }),
        n("A2", "4", { lyric: "hear" }),
        n("E2", "4", { lyric: "our" }),
      ],
    },
  },
  {
    num: 2,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("C#5", "2", { slurStart: true, lyric: "rise" }),
        n("B4", "4", { slurStop: true, lyric: "in" }),
        n("A4", "4", { tieStart: true, lyric: "gold" }),
      ],
      P2: [
        n("A4", "2", { lyric: "rise" }),
        n("G#4", "4", { lyric: "in" }),
        n("E4", "4", { tieStart: true, lyric: "gold" }),
      ],
      P3: [
        n("A3", "4", { lyric: "rise" }),
        n("C#4", "4", { lyric: "now" }),
        n("E4", "4", { lyric: "in" }),
        n("C#4", "4", { tieStart: true, lyric: "gold" }),
      ],
      P4: [
        n("F#2", "2", { lyric: "rise" }),
        n("E2", "4", { lyric: "in" }),
        n("A2", "4", { tieStart: true, lyric: "gold" }),
      ],
    },
  },
  {
    num: 3,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("A4", "4", { tieStop: true }),
        n("G#4", "8", { beam: "begin", lyric: "Ba-" }),
        n("A4", "8", { beam: "end", lyric: "dee-" }),
        n("B4", "8", { beam: "begin", lyric: "ya" }),
        n("C#5", "8", { beam: "continue", lyric: "sing" }),
        n("B4", "8", { beam: "continue", lyric: "it" }),
        n("A4", "8", { beam: "end", lyric: "clear" }),
      ],
      P2: [
        n("E4", "4", { tieStop: true }),
        n("E4", "4", { lyric: "sing" }),
        n("F#4", "4", { lyric: "it" }),
        n("E4", "4", { lyric: "clear" }),
      ],
      P3: [
        n("C#4", "4", { tieStop: true }),
        n("B3", "4", { lyric: "sing" }),
        n("D4", "4", { lyric: "it" }),
        n("C#4", "4", { lyric: "clear" }),
      ],
      P4: [
        n("A2", "4", { tieStop: true }),
        n("E3", "8", { beam: "begin", lyric: "Ba-" }),
        n("D3", "8", { beam: "end", lyric: "dee-" }),
        n("B2", "4", { lyric: "ya" }),
        n("A2", "4", { lyric: "clear" }),
      ],
    },
  },
  {
    num: 4,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      // Whole notes + pp dynamic test (like SOWK M67 & September M24!)
      P1: [n("A4", "1", { dyn: "pp", lyric: "Oh___" })],
      P2: [n("C#4", "1", { dyn: "pp", lyric: "Oh___" })],
      P3: [n("A3", "1", { dyn: "pp", lyric: "Oh___" })],
      P4: [n("A2", "1", { dyn: "pp", lyric: "Oh___" })],
    },
  },

  // ---- M5..M8 : A major (3 sharps), 4/4 — accidentals, rests, syncopation, 16ths ----
  {
    num: 5,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("C#5", "16", { dyn: "mf", beam: "begin", lyric: "doo" }),
        n("B4", "16", { beam: "continue", lyric: "dn" }),
        n("C#5", "8", { beam: "end", lyric: "doo" }),
        r("8"),
        n("D5", "8", { lyric: "now" }),
        n("D#5", "4", { lyric: "bright" }), // printed sharp accidental
        n("E5", "4", { lyric: "day" }),
      ],
      P2: [
        n("E4", "16", { dyn: "mf", beam: "begin", lyric: "doo" }),
        n("D4", "16", { beam: "continue", lyric: "dn" }),
        n("E4", "8", { beam: "end", lyric: "doo" }),
        r("8"),
        n("F#4", "8", { lyric: "now" }),
        n("F#4", "4", { lyric: "bright" }),
        n("G#4", "4", { lyric: "day" }),
      ],
      P3: [
        n("A3", "4", { dyn: "mf", lyric: "doo" }),
        r("4"),
        n("B3", "4", { lyric: "bright" }),
        n("B3", "4", { lyric: "day" }),
      ],
      P4: [
        n("A2", "16", { dyn: "mf", beam: "begin", lyric: "doo" }),
        n("G#2", "16", { beam: "continue", lyric: "dn" }),
        n("A2", "8", { beam: "end", lyric: "doo" }),
        r("8"),
        n("B2", "8", { lyric: "now" }),
        n("B2", "4", { lyric: "bright" }),
        n("E2", "4", { lyric: "day" }),
      ],
    },
  },
  {
    num: 6,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      // Bar-level accidental persistence (G natural twice in same measure!) & cancellation in M7
      P1: [
        n("G4", "4", { lyric: "soft" }), // printed natural!
        n("G4", "4", { lyric: "and" }), // stays natural in bar!
        n("F#4", "4", { lyric: "low" }),
        r("4"),
      ],
      P2: [
        n("D4", "4", { lyric: "soft" }),
        n("E4", "4", { lyric: "and" }),
        n("D4", "4", { lyric: "low" }),
        r("4"),
      ],
      P3: [
        n("B3", "2", { lyric: "soft" }),
        n("A3", "4", { lyric: "low" }),
        r("4"),
      ],
      P4: [
        n("G2", "4", { lyric: "soft" }), // printed natural!
        n("A2", "4", { lyric: "and" }),
        n("D3", "4", { lyric: "low" }),
        r("4"),
      ],
    },
  },
  {
    num: 7,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      // High ledger lines (Soprano A5, G#5) & Bass upper register (C#4, B3)
      P1: [
        n("E5", "4", { dyn: "f", lyric: "high" }),
        n("G#5", "4", { lyric: "in" }),
        n("A5", "4", { lyric: "sky" }),
        n("E5", "4", { lyric: "we" }),
      ],
      P2: [
        n("G#4", "4", { dyn: "f", lyric: "high" }),
        n("B4", "4", { lyric: "in" }),
        n("C#5", "4", { lyric: "sky" }),
        n("B4", "4", { lyric: "we" }),
      ],
      P3: [
        n("B3", "4", { dyn: "f", lyric: "high" }),
        n("E4", "4", { lyric: "in" }),
        n("E4", "4", { lyric: "sky" }),
        n("D4", "4", { lyric: "we" }),
      ],
      P4: [
        n("E3", "4", { dyn: "f", lyric: "high" }),
        n("B3", "4", { lyric: "in" }),
        n("C#4", "4", { lyric: "sky" }),
        n("G#3", "4", { lyric: "we" }),
      ],
    },
  },
  {
    num: 8,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      // Whole rest in Alto & Bass, dotted half + quarter in Soprano & Tenor
      P1: [
        n("F#5", "2.", { lyric: "fly" }),
        n("E5", "4", { lyric: "home" }),
      ],
      P2: [r("1")],
      P3: [
        n("D4", "2.", { lyric: "fly" }),
        n("C#4", "4", { lyric: "home" }),
      ],
      P4: [r("1")],
    },
  },

  // ---- M9..M12 : A major (3 sharps), 4/4 — hollow half notes + 8th groups + ledger line C#4 ----
  {
    num: 9,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("D5", "2", { dyn: "mp", lyric: "hearts" }),
        n("C#5", "8", { beam: "begin", lyric: "were" }),
        n("D5", "8", { beam: "continue", lyric: "ring-" }),
        n("C#5", "8", { beam: "continue", lyric: "ing" }),
        n("B4", "8", { beam: "end", lyric: "true" }),
      ],
      P2: [
        n("F#4", "2", { dyn: "mp", lyric: "hearts" }),
        n("E4", "2", { lyric: "true" }),
      ],
      P3: [
        n("B3", "2", { dyn: "mp", lyric: "hearts" }),
        n("A3", "8", { beam: "begin", lyric: "were" }),
        n("B3", "8", { beam: "continue", lyric: "ring-" }),
        n("A3", "8", { beam: "continue", lyric: "ing" }),
        n("G#3", "8", { beam: "end", lyric: "true" }),
      ],
      P4: [
        n("B2", "2", { dyn: "mp", lyric: "hearts" }),
        n("E3", "4", { lyric: "ring" }),
        n("E2", "4", { lyric: "true" }),
      ],
    },
  },
  {
    num: 10,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("A4", "4", { lyric: "know" }),
        n("B4", "8", { beam: "begin", lyric: "the" }),
        n("A4", "8", { beam: "end", lyric: "way" }),
        n("G#4", "4", { lyric: "we" }),
        n("E4", "4", { lyric: "go" }),
      ],
      P2: [
        n("E4", "4", { lyric: "know" }),
        n("D4", "4", { lyric: "way" }),
        n("E4", "4", { lyric: "we" }),
        n("C#4", "4", { lyric: "go" }),
      ],
      P3: [
        n("A3", "4", { lyric: "know" }),
        n("B3", "4", { lyric: "way" }),
        n("B3", "4", { lyric: "we" }),
        n("A3", "4", { lyric: "go" }),
      ],
      P4: [
        n("F#2", "4", { lyric: "know" }),
        n("B2", "8", { beam: "begin", lyric: "the" }),
        n("A2", "8", { beam: "end", lyric: "way" }),
        n("E2", "4", { lyric: "we" }),
        n("A2", "4", { lyric: "go" }),
      ],
    },
  },
  {
    num: 11,
    fifths: 3,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("D4", "8", { beam: "begin", lyric: "some-" }),
        n("C#4", "8", { beam: "continue", lyric: "where" }),
        n("D4", "8", { beam: "continue", lyric: "on-" }),
        n("E4", "8", { beam: "end", lyric: "ly" }),
        n("D4", "4", { lyric: "we" }),
        n("C#4", "4", { tieStart: true, lyric: "know" }),
      ],
      P2: [
        n("B3", "4", { lyric: "some-" }),
        n("A3", "4", { lyric: "where" }),
        n("B3", "4", { lyric: "we" }),
        n("A3", "4", { tieStart: true, lyric: "know" }),
      ],
      P3: [
        n("F#3", "4", { lyric: "some-" }),
        n("E3", "4", { lyric: "where" }),
        n("G#3", "4", { lyric: "we" }),
        n("E3", "4", { tieStart: true, lyric: "know" }),
      ],
      P4: [
        n("D2", "2", { lyric: "some-" }),
        n("E2", "4", { lyric: "we" }),
        n("A2", "4", { tieStart: true, lyric: "know" }),
      ],
    },
  },
  {
    num: 12,
    fifths: 3,
    beats: 4,
    beatType: 4,
    rightBarline: "light-light",
    voices: {
      // Ledger-line C#4 tied whole note under pp (SOWK M67 stress case!)
      P1: [n("C#4", "1", { dyn: "pp", tieStop: true })],
      P2: [n("A3", "1", { dyn: "pp", tieStop: true })],
      P3: [n("E3", "1", { dyn: "pp", tieStop: true })],
      P4: [n("A2", "1", { dyn: "pp", tieStop: true })],
    },
  },

  // ---- M13..M16 : MODULATION -> E major / C# minor (4 sharps), 4/4 ----
  {
    num: 13,
    fifths: 4,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("C#4", "16", { dyn: "mf", beam: "begin", lyric: "doo" }),
        n("B3", "16", { beam: "continue", lyric: "dn" }),
        n("C#4", "8", { beam: "end", lyric: "doo" }),
        r("8"),
        n("C#4", "16", { beam: "begin", lyric: "doo" }),
        n("B3", "16", { beam: "continue", lyric: "dn" }),
        n("C#4", "8", { beam: "end", lyric: "doo" }),
        r("8"),
        r("4"),
      ],
      P2: [
        n("G#4", "4", { dyn: "mf", lyric: "hu-" }),
        n("F#4", "4", { lyric: "man" }),
        n("E4", "4", { lyric: "af-" }),
        n("D#4", "4", { lyric: "ter" }),
      ],
      P3: [
        n("E4", "4", { dyn: "mf", lyric: "hu-" }),
        n("D#4", "4", { lyric: "man" }),
        n("C#4", "4", { lyric: "af-" }),
        n("B3", "4", { lyric: "ter" }),
      ],
      P4: [
        n("C#3", "16", { dyn: "mf", beam: "begin", lyric: "doo" }),
        n("B2", "16", { beam: "continue", lyric: "dn" }),
        n("C#3", "8", { beam: "end", lyric: "doo" }),
        r("8"),
        n("C#3", "16", { beam: "begin", lyric: "doo" }),
        n("B2", "16", { beam: "continue", lyric: "dn" }),
        n("C#3", "8", { beam: "end", lyric: "doo" }),
        r("8"),
        r("4"),
      ],
    },
  },
  {
    num: 14,
    fifths: 4,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("E4", "4", { lyric: "all" }),
        n("F#4", "4", { lyric: "we" }),
        n("G#4", "2", { lyric: "stand" }),
      ],
      P2: [
        n("C#4", "2", { lyric: "all" }),
        n("E4", "2", { lyric: "stand" }),
      ],
      P3: [
        n("C#4", "2", { lyric: "all" }),
        n("B3", "2", { lyric: "stand" }),
      ],
      P4: [
        n("A2", "4", { lyric: "all" }),
        n("B2", "4", { lyric: "we" }),
        n("E2", "2", { lyric: "stand" }),
      ],
    },
  },
  {
    num: 15,
    fifths: 4,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [
        n("B4", "4.", { lyric: "bright" }),
        n("A4", "8", { lyric: "star" }),
        n("G#4", "4", { lyric: "in" }),
        n("F#4", "4", { lyric: "night" }),
      ],
      P2: [
        n("G#4", "4", { lyric: "bright" }),
        n("F#4", "4", { lyric: "star" }),
        n("E4", "4", { lyric: "in" }),
        n("D#4", "4", { lyric: "night" }),
      ],
      P3: [
        n("E4", "4", { lyric: "bright" }),
        n("D#4", "4", { lyric: "star" }),
        n("C#4", "4", { lyric: "in" }),
        n("B3", "4", { lyric: "night" }),
      ],
      P4: [
        n("E3", "4", { lyric: "bright" }),
        n("B2", "4", { lyric: "star" }),
        n("C#3", "4", { lyric: "in" }),
        n("B2", "4", { lyric: "night" }),
      ],
    },
  },
  {
    num: 16,
    fifths: 4,
    beats: 4,
    beatType: 4,
    voices: {
      P1: [n("E4", "2", { lyric: "peace" }), r("2")],
      P2: [n("E4", "2", { lyric: "peace" }), r("2")],
      P3: [n("G#3", "2", { lyric: "peace" }), r("2")],
      P4: [n("E2", "2", { lyric: "peace" }), r("2")],
    },
  },

  // ---- M17..M18 : E major (4 sharps), TIME SIGNATURE CHANGE -> 3/4 ----
  {
    num: 17,
    fifths: 4,
    beats: 3,
    beatType: 4,
    voices: {
      P1: [
        n("G#4", "4", { dyn: "p", lyric: "waltz" }),
        n("A4", "4", { lyric: "in" }),
        n("B4", "4", { lyric: "three" }),
      ],
      P2: [
        n("E4", "4", { dyn: "p", lyric: "waltz" }),
        n("F#4", "4", { lyric: "in" }),
        n("G#4", "4", { lyric: "three" }),
      ],
      P3: [
        n("B3", "4", { dyn: "p", lyric: "waltz" }),
        n("C#4", "4", { lyric: "in" }),
        n("E4", "4", { lyric: "three" }),
      ],
      P4: [
        n("E2", "2", { dyn: "p", lyric: "waltz" }),
        n("B2", "4", { lyric: "three" }),
      ],
    },
  },
  {
    num: 18,
    fifths: 4,
    beats: 3,
    beatType: 4,
    rightBarline: "light-light",
    voices: {
      P1: [n("C#5", "2", { lyric: "now" }), n("B4", "4", { lyric: "turn" })],
      P2: [n("A4", "2", { lyric: "now" }), n("G#4", "4", { lyric: "turn" })],
      P3: [n("E4", "2", { lyric: "now" }), n("E4", "4", { lyric: "turn" })],
      P4: [n("A2", "2", { lyric: "now" }), n("E2", "4", { lyric: "turn" })],
    },
  },

  // ---- M19..M24 : MODULATION -> F major (1 flat: Bb), 3/4 ----
  {
    num: 19,
    fifths: -1,
    beats: 3,
    beatType: 4,
    voices: {
      P1: [
        n("A4", "4", { dyn: "mf", lyric: "warm" }),
        n("Bb4", "4", { lyric: "wind" }),
        n("C5", "4", { lyric: "blows" }),
      ],
      P2: [
        n("F4", "4", { dyn: "mf", lyric: "warm" }),
        n("G4", "4", { lyric: "wind" }),
        n("A4", "4", { lyric: "blows" }),
      ],
      P3: [
        n("C4", "4", { dyn: "mf", lyric: "warm" }),
        n("D4", "4", { lyric: "wind" }),
        n("F4", "4", { lyric: "blows" }),
      ],
      P4: [
        n("F2", "4", { dyn: "mf", lyric: "warm" }),
        n("G2", "4", { lyric: "wind" }),
        n("A2", "4", { lyric: "blows" }),
      ],
    },
  },
  {
    num: 20,
    fifths: -1,
    beats: 3,
    beatType: 4,
    voices: {
      P1: [
        n("D5", "4.", { lyric: "o-" }),
        n("C5", "8", { lyric: "ver" }),
        n("Bb4", "4", { lyric: "hills" }),
      ],
      P2: [
        n("Bb4", "2", { lyric: "o-" }),
        n("G4", "4", { lyric: "hills" }),
      ],
      P3: [
        n("F4", "2", { lyric: "o-" }),
        n("D4", "4", { lyric: "hills" }),
      ],
      P4: [
        n("Bb2", "2", { lyric: "o-" }),
        n("G2", "4", { lyric: "hills" }),
      ],
    },
  },
  {
    num: 21,
    fifths: -1,
    beats: 3,
    beatType: 4,
    voices: {
      // Accidental natural on B (cancelling key flat) + Eb flat accidental!
      P1: [
        n("B4", "4", { lyric: "bright" }), // printed natural!
        n("C5", "4", { lyric: "and" }),
        n("Eb5", "4", { lyric: "deep" }), // printed flat!
      ],
      P2: [
        n("G4", "4", { lyric: "bright" }),
        n("G4", "4", { lyric: "and" }),
        n("G4", "4", { lyric: "deep" }),
      ],
      P3: [
        n("D4", "4", { lyric: "bright" }),
        n("E4", "4", { lyric: "and" }),
        n("C4", "4", { lyric: "deep" }),
      ],
      P4: [
        n("G2", "4", { lyric: "bright" }),
        n("C3", "4", { lyric: "and" }),
        n("C3", "4", { lyric: "deep" }),
      ],
    },
  },
  {
    num: 22,
    fifths: -1,
    beats: 3,
    beatType: 4,
    voices: {
      P1: [
        n("D5", "8", { beam: "begin", lyric: "sing" }),
        n("C5", "8", { beam: "end", lyric: "it" }),
        n("Bb4", "4", { lyric: "soft-" }),
        n("A4", "4", { lyric: "ly" }),
      ],
      P2: [
        n("F4", "4", { lyric: "sing" }),
        n("G4", "4", { lyric: "soft-" }),
        n("F4", "4", { lyric: "ly" }),
      ],
      P3: [
        n("Bb3", "4", { lyric: "sing" }),
        n("D4", "4", { lyric: "soft-" }),
        n("C4", "4", { lyric: "ly" }),
      ],
      P4: [
        n("Bb2", "4", { lyric: "sing" }),
        n("G2", "4", { lyric: "soft-" }),
        n("F2", "4", { lyric: "ly" }),
      ],
    },
  },
  {
    num: 23,
    fifths: -1,
    beats: 3,
    beatType: 4,
    voices: {
      P1: [
        n("G4", "4", { dyn: "p", lyric: "now" }),
        n("A4", "4", { lyric: "we" }),
        n("G4", "4", { lyric: "rest" }),
      ],
      P2: [
        n("E4", "2", { dyn: "p", lyric: "now" }),
        n("E4", "4", { lyric: "rest" }),
      ],
      P3: [
        n("C4", "2", { dyn: "p", lyric: "now" }),
        n("Bb3", "4", { lyric: "rest" }),
      ],
      P4: [
        n("C3", "2", { dyn: "p", lyric: "now" }),
        n("C2", "4", { lyric: "rest" }),
      ],
    },
  },
  {
    num: 24,
    fifths: -1,
    beats: 3,
    beatType: 4,
    rightBarline: "light-heavy",
    voices: {
      P1: [n("F4", "2.", { dyn: "pp", lyric: "home." })],
      P2: [n("C4", "2.", { dyn: "pp", lyric: "home." })],
      P3: [n("A3", "2.", { dyn: "pp", lyric: "home." })],
      P4: [n("F2", "2.", { dyn: "pp", lyric: "home." })],
    },
  },
];

const PARTS = [
  { id: "P1", name: "Soprano", sign: "G", line: 2, octChange: 0 },
  { id: "P2", name: "Alto", sign: "G", line: 2, octChange: 0 },
  { id: "P3", name: "Tenor", sign: "G", line: 2, octChange: -1 },
  { id: "P4", name: "Bass", sign: "F", line: 4, octChange: 0 },
];

function buildMusicXml() {
  const lines = [];
  lines.push(`<?xml version="1.0" encoding="UTF-8"?>`);
  lines.push(
    `<!DOCTYPE score-partwise PUBLIC "-//Recordare//DTD MusicXML 3.1 Partwise//EN" "http://www.musicxml.org/dtds/partwise.dtd">`,
  );
  lines.push(`<score-partwise version="3.1">`);
  lines.push(`  <work><work-title>ChoralReader OMR Stress Benchmark</work-title></work>`);
  lines.push(`  <part-list>`);
  for (const p of PARTS) {
    lines.push(`    <score-part id="${p.id}"><part-name>${p.name}</part-name></score-part>`);
  }
  lines.push(`  </part-list>`);

  for (const part of PARTS) {
    lines.push(`  <part id="${part.id}">`);
    let prevFifths = null;
    let prevTime = null;

    for (const ms of MEASURE_SPECS) {
      const expectedTicks = ms.beats * (DIV * 4 / ms.beatType);
      const events = ms.voices[part.id];
      const totalTicks = events.reduce((acc, ev) => acc + DUR_MAP[ev.dur].ticks, 0);
      if (totalTicks !== expectedTicks) {
        throw new Error(
          `Timing error in ${part.id} M${ms.num}: got ${totalTicks}, expected ${expectedTicks}`,
        );
      }

      lines.push(`    <measure number="${ms.num}">`);
      const needKey = prevFifths !== ms.fifths;
      const curTimeKey = `${ms.beats}/${ms.beatType}`;
      const needTime = prevTime !== curTimeKey;
      const needClef = ms.num === 1;

      if (needKey || needTime || needClef) {
        lines.push(`      <attributes>`);
        if (ms.num === 1) lines.push(`        <divisions>${DIV}</divisions>`);
        if (needKey) {
          lines.push(`        <key><fifths>${ms.fifths}</fifths></key>`);
          prevFifths = ms.fifths;
        }
        if (needTime) {
          lines.push(
            `        <time><beats>${ms.beats}</beats><beat-type>${ms.beatType}</beat-type></time>`,
          );
          prevTime = curTimeKey;
        }
        if (needClef) {
          const octTag =
            part.octChange !== 0
              ? `<clef-octave-change>${part.octChange}</clef-octave-change>`
              : "";
          lines.push(
            `        <clef><sign>${part.sign}</sign><line>${part.line}</line>${octTag}</clef>`,
          );
        }
        lines.push(`      </attributes>`);
      }

      const barAccidentals = new Map();
      for (const ev of events) {
        if (ev.dyn) {
          lines.push(
            `      <direction placement="above"><direction-type><dynamics><${ev.dyn}/></dynamics></direction-type></direction>`,
          );
        }
        const dInfo = DUR_MAP[ev.dur];
        if (ev.kind === "rest") {
          const isWholeMeasure = dInfo.ticks === expectedTicks;
          lines.push(
            `      <note><rest${isWholeMeasure ? ' measure="yes"' : ""}/><duration>${dInfo.ticks}</duration><voice>1</voice><type>${dInfo.type}</type>${"<dot/>".repeat(dInfo.dots)}</note>`,
          );
          continue;
        }

        const { step, alter, octave } = parsePitch(ev.pitch);
        const keyAlt = keyAlter(ms.fifths, step);
        const pitchKey = `${step}${octave}`;
        const activeAlt = barAccidentals.has(pitchKey)
          ? barAccidentals.get(pitchKey)
          : keyAlt;
        let accXml = "";
        if (alter !== activeAlt) {
          barAccidentals.set(pitchKey, alter);
          const accName =
            alter === 1 ? "sharp" : alter === -1 ? "flat" : "natural";
          accXml = `<accidental>${accName}</accidental>`;
        }
        const alterXml = alter !== 0 ? `<alter>${alter}</alter>` : "";
        const tieStartXml = ev.tieStart ? `<tie type="start"/>` : "";
        const tieStopXml = ev.tieStop ? `<tie type="stop"/>` : "";
        const beamXml = ev.beam ? `<beam number="1">${ev.beam}</beam>` : "";
        const notations = [];
        if (ev.tieStop) notations.push(`<tied type="stop"/>`);
        if (ev.tieStart) notations.push(`<tied type="start"/>`);
        if (ev.slurStart) notations.push(`<slur type="start" number="1"/>`);
        if (ev.slurStop) notations.push(`<slur type="stop" number="1"/>`);
        const notationsXml =
          notations.length > 0 ? `<notations>${notations.join("")}</notations>` : "";
        const lyricXml = ev.lyric
          ? `<lyric number="1"><text>${ev.lyric}</text></lyric>`
          : "";

        lines.push(
          `      <note><pitch><step>${step}</step>${alterXml}<octave>${octave}</octave></pitch><duration>${dInfo.ticks}</duration>${tieStopXml}${tieStartXml}<voice>1</voice><type>${dInfo.type}</type>${"<dot/>".repeat(dInfo.dots)}${accXml}${beamXml}${notationsXml}${lyricXml}</note>`,
        );
      }

      if (ms.rightBarline) {
        lines.push(
          `      <barline location="right"><bar-style>${ms.rightBarline}</bar-style></barline>`,
        );
      }
      lines.push(`    </measure>`);
    }
    lines.push(`  </part>`);
  }
  lines.push(`</score-partwise>\n`);
  return lines.join("\n");
}

async function main() {
  const xml = buildMusicXml();
  const xmlPath = path.join(BENCH_DIR, "choral_stress_test.musicxml");
  fs.writeFileSync(xmlPath, xml, "utf8");
  console.log(`Wrote ground-truth MusicXML: ${xmlPath}`);

  const module = await createVerovioModule();
  const tk = new VerovioToolkit(module);
  tk.setOptions({
    pageHeight: 2970,
    pageWidth: 2100,
    pageMarginTop: 120,
    pageMarginBottom: 120,
    pageMarginLeft: 130,
    pageMarginRight: 130,
    scale: 38,
    adjustPageHeight: false,
    breaks: "auto",
    footer: "none",
    header: "auto",
  });
  const loaded = tk.loadData(xml);
  if (!loaded) throw new Error("Verovio failed to load benchmark MusicXML");

  const pageCount = tk.getPageCount();
  console.log(`Verovio engraved ${pageCount} A4 page(s).`);

  const svgs = [];
  for (let p = 1; p <= pageCount; p++) {
    svgs.push(tk.renderToSVG(p));
  }

  const chromeBin = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

  // 1. Clean publication-grade vector PDF
  const cleanHtml = `<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<style>
  @page { size: A4 portrait; margin: 0; }
  html, body { margin: 0; padding: 0; background: #fff; }
  .page { width: 210mm; height: 297mm; page-break-after: always; overflow: hidden; display: flex; align-items: flex-start; justify-content: center; }
  .page:last-child { page-break-after: auto; }
  .page svg { width: 210mm; height: 297mm; display: block; }
</style>
</head>
<body>
${svgs.map((s) => `<div class="page">${s}</div>`).join("\n")}
</body>
</html>`;
  const cleanHtmlPath = path.join(BENCH_DIR, "_tmp_clean.html");
  const cleanPdfPath = path.join(BENCH_DIR, "choral_stress_test_clean.pdf");
  fs.writeFileSync(cleanHtmlPath, cleanHtml, "utf8");
  execFileSync(chromeBin, [
    "--headless=new",
    "--disable-gpu",
    "--no-sandbox",
    "--no-pdf-header-footer",
    `--print-to-pdf=${cleanPdfPath}`,
    `file://${cleanHtmlPath}`,
  ]);
  fs.unlinkSync(cleanHtmlPath);
  console.log(`Generated clean PDF: ${cleanPdfPath}`);

  // 2. Simulated book-scan PDF (alternating tilt +1.15° / -0.85°, warm paper contrast, vertical right-margin copyright text)
  const scannedPagesHtml = svgs
    .map((svg, idx) => {
      const deg = idx % 2 === 0 ? -0.85 : 1.15;
      return `<div class="page">
        <div class="scan-sheet" style="transform: rotate(${deg}deg) scale(0.965);">
          ${svg}
          <div class="copyright-margin">© 2026 ChoralReader Synthetic Scan Stress Test · Order #99999 · All Rights Reserved Worldwide</div>
        </div>
      </div>`;
    })
    .join("\n");

  const scanHtml = `<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<style>
  @page { size: A4 portrait; margin: 0; }
  html, body { margin: 0; padding: 0; background: #f6f4ef; }
  .page { width: 210mm; height: 297mm; page-break-after: always; overflow: hidden; position: relative; background: #f8f7f3; }
  .page:last-child { page-break-after: auto; }
  .scan-sheet { width: 210mm; height: 297mm; position: relative; transform-origin: center center; filter: contrast(1.06) brightness(0.98); }
  .scan-sheet svg { width: 210mm; height: 297mm; display: block; }
  .copyright-margin {
    position: absolute; right: 4mm; top: 30mm; bottom: 30mm;
    writing-mode: vertical-rl; text-orientation: mixed;
    font-family: Georgia, serif; font-size: 7.5pt; color: #333;
    letter-spacing: 0.4px;
  }
</style>
</head>
<body>
${scannedPagesHtml}
</body>
</html>`;
  const scanHtmlPath = path.join(BENCH_DIR, "_tmp_scanned.html");
  const scanPdfPath = path.join(BENCH_DIR, "choral_stress_test_scanned.pdf");
  fs.writeFileSync(scanHtmlPath, scanHtml, "utf8");
  execFileSync(chromeBin, [
    "--headless=new",
    "--disable-gpu",
    "--no-sandbox",
    "--no-pdf-header-footer",
    `--print-to-pdf=${scanPdfPath}`,
    `file://${scanHtmlPath}`,
  ]);
  fs.unlinkSync(scanHtmlPath);
  console.log(`Generated degraded-scan PDF: ${scanPdfPath}`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
