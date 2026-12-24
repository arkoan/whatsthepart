import { describe, expect, it } from "vitest";
import type { EditableMeasureEvent } from "../types/choral";
import {
  addChordNote,
  expectedMeasureTicks,
  formatBeats,
  insertEvent,
  makeEvent,
  measureTicks,
  nextSungIndex,
  pitchFromStaffStep,
  planLink,
  removeEvent,
  replaceRestWithNote,
  setDuration,
  setLyric,
  toggleRest,
  transposeEvent,
} from "./measureEditing";

const q = { noteType: "quarter", dots: 0, triplet: false };
const note = (step: string, octave = 4): EditableMeasureEvent => makeEvent(q, { step, alter: 0, octave });
const rest = (): EditableMeasureEvent => makeEvent(q, null);

describe("mode édition : opérations sur une mesure", () => {
  it("compte la longueur de la mesure sans les notes d'accord", () => {
    const { events } = addChordNote([note("C"), note("D")], 0, { step: "E", alter: 0, octave: 4 });
    expect(events).toHaveLength(3);
    expect(measureTicks(events)).toBe(96);
    expect(expectedMeasureTicks(4, 4)).toBe(192);
    expect(expectedMeasureTicks(6, 8)).toBe(144);
  });

  it("insère avant une position sans couper un accord", () => {
    const chord = addChordNote([note("C"), note("D")], 0, { step: "E", alter: 0, octave: 4 }).events;
    const r = insertEvent(chord, 1, note("G"));
    expect(r.index).toBe(0);
    expect(r.events.map((e) => e.step)).toEqual(["G", "C", "E", "D"]);
    expect(r.events[2].is_chord).toBe(true);
    expect(insertEvent(chord, 99, rest()).index).toBe(3);
  });

  it("supprime une note d'accord ou toute la position", () => {
    const chord = addChordNote([note("C"), note("D")], 0, { step: "E", alter: 0, octave: 4 }).events;
    const head = removeEvent(chord, 0);
    expect(head.events.map((e) => [e.step, e.is_chord])).toEqual([
      ["E", false],
      ["D", false],
    ]);
    expect(removeEvent([note("C")], 0)).toEqual({ events: [], index: null });
  });

  it("change la durée de tout l'accord et transpose selon l'armure", () => {
    const chord = addChordNote([note("C")], 0, { step: "E", alter: 0, octave: 4 }).events;
    const half = setDuration(chord, 1, { noteType: "half", dots: 1, triplet: false }).events;
    expect(half.map((e) => e.duration_ticks)).toEqual([144, 144]);
    // Sol majeur : Mi monte sur Fa♯.
    const up = transposeEvent([note("E")], 0, 1, 1).events[0];
    expect([up.step, up.alter, up.octave]).toEqual(["F", 1, 4]);
  });

  it("place la hauteur d'après la portée et la clef", () => {
    expect(pitchFromStaffStep("clef_G2", 0, 0)).toEqual({ step: "E", alter: 0, octave: 4 });
    expect(pitchFromStaffStep("clef_F4", 8, 0)).toEqual({ step: "A", alter: 0, octave: 3 });
    expect(pitchFromStaffStep("clef_G2", 4, -1).alter).toBe(-1);
    expect(pitchFromStaffStep("clef_G2", 4, -1).step).toBe("B");
    expect(pitchFromStaffStep("clef_G2", 4, 0).octave).toBe(4);
  });

  it("note ↔ silence et paroles", () => {
    const withLyric = setLyric([note("C")], 0, " Glo- ").events;
    expect(withLyric[0].lyric).toBe("Glo-");
    const r = toggleRest(withLyric, 0, { step: "B", alter: 0, octave: 4 });
    expect(r.events[0].is_rest).toBe(true);
    expect(r.events[0].lyric).toBeNull();
    expect(setLyric([rest()], 0, "a").events[0].lyric).toBeNull();
  });

  it("trouve la note chantée suivante en sautant silences et accords", () => {
    const evs = addChordNote([note("C"), rest(), note("D")], 0, { step: "E", alter: 0, octave: 4 }).events;
    expect(nextSungIndex(evs, 0, 1)).toBe(3);
    expect(nextSungIndex(evs, 3, -1)).toBe(0);
    expect(nextSungIndex(evs, 3, 1)).toBeNull();
  });

  it("affiche les temps en fractions lisibles", () => {
    expect(formatBeats(168, 4)).toBe("3 ½");
    expect(formatBeats(192, 4)).toBe("4");
    expect(formatBeats(24, 8)).toBe("1");
  });
});

describe("mode édition : silences", () => {
  it("une note posée sur une pause garde la mesure complète", () => {
    const pause = makeEvent({ noteType: "whole", dots: 0, triplet: false }, null);
    const r = replaceRestWithNote([pause], 0, note("C"));
    expect(r.index).toBe(0);
    expect(r.events.map((e) => (e.is_rest ? `R${e.note_type}` : e.step))).toEqual([
      "C",
      "Rhalf",
      "Rquarter",
    ]);
    expect(measureTicks(r.events)).toBe(192);
  });

  it("une note plus longue que le silence le remplace simplement", () => {
    const r = replaceRestWithNote([rest()], 0, makeEvent({ noteType: "half", dots: 0, triplet: false }, { step: "D", alter: 0, octave: 4 }));
    expect(r.events).toHaveLength(1);
    expect(r.events[0].step).toBe("D");
  });
});

describe("outil Liaison", () => {
  it("lie deux notes voisines de même hauteur (un seul son), puis retire la liaison", () => {
    const m = [note("C"), note("C"), note("D")];
    const plan = planLink(m, 0, m, 1, "same-measure")!;
    expect(plan.kind).toBe("tie");
    expect(plan.startEvents[0].tie_start).toBe(true);
    expect(plan.startEvents[1].tie_stop).toBe(true);
    const undo = planLink(plan.startEvents, 0, plan.startEvents, 1, "same-measure")!;
    expect(undo.on).toBe(false);
    expect(undo.startEvents[0].tie_start).toBe(false);
    expect(undo.startEvents[1].tie_stop).toBe(false);
  });

  it("lie la dernière note d'une mesure à la première de la suivante", () => {
    const a = [note("C"), note("E")];
    const b = [note("E"), note("F")];
    const plan = planLink(a, 1, b, 0, "next-measure")!;
    expect(plan.kind).toBe("tie");
    expect(plan.startEvents[1].tie_start).toBe(true);
    expect(plan.endEvents[0].tie_stop).toBe(true);
  });

  it("relie par une liaison de phrasé des notes différentes ou éloignées", () => {
    const m = [note("C"), note("D"), note("E")];
    const plan = planLink(m, 0, m, 2, "same-measure")!;
    expect(plan.kind).toBe("slur");
    expect(plan.startEvents[0].slur_start).toBe(true);
    expect(plan.startEvents[2].slur_stop).toBe(true);
    const far = planLink([note("C")], 0, [note("C")], 0, "later-measure")!;
    expect(far.kind).toBe("slur");
  });

  it("ne relie pas un silence", () => {
    expect(planLink([rest(), note("C")], 0, [rest(), note("C")], 1, "same-measure")).toBeNull();
  });
});
