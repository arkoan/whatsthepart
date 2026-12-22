import { describe, expect, it } from "vitest";
import { computeBeams, type BeamableEvent } from "./beams";

const note = (note_type: string, duration_ticks: number, extra: Partial<BeamableEvent> = {}): BeamableEvent => ({
  is_rest: false,
  is_chord: false,
  duration_ticks,
  note_type,
  ...extra,
});
const rest = (duration_ticks: number): BeamableEvent => ({ ...note("eighth", duration_ticks), is_rest: true });

describe("ligatures automatiques d'une mesure éditée", () => {
  it("regroupe croches et doubles croches par temps en 4/4", () => {
    const evs = [
      note("eighth", 24),
      note("eighth", 24),
      note("16th", 12),
      note("16th", 12),
      note("16th", 12),
      note("16th", 12),
      rest(24),
      note("eighth", 24),
      note("quarter", 48),
    ];
    expect(computeBeams(evs, 4, 4)).toEqual(["begin", "end", "begin", "continue", "continue", "end", null, null, null]);
  });

  it("regroupe par noire pointée en 6/8 et laisse les accords suivre", () => {
    const evs = [
      note("eighth", 24),
      note("eighth", 24, { is_chord: true }),
      note("eighth", 24),
      note("eighth", 24),
      note("eighth", 24),
      note("eighth", 24),
      note("eighth", 24),
    ];
    expect(computeBeams(evs, 6, 8)).toEqual(["begin", null, "continue", "end", "begin", "continue", "end"]);
  });

  it("ligature les croches d'un triolet ensemble", () => {
    const t = { tuplet_actual: 3, tuplet_normal: 2 };
    const evs = [note("eighth", 16, t), note("eighth", 16, t), note("eighth", 16, t), note("quarter", 48)];
    expect(computeBeams(evs, 2, 4, new Set([0]), new Set([2]))).toEqual(["begin", "continue", "end", null]);
  });
});
