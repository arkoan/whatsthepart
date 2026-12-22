/**
 * Ligatures automatiques d'une mesure réécrite par l'éditeur (version web, même règle que le
 * cœur natif `auto_beam_by_beat`) : croches et plus courtes regroupées par temps, coupées par les
 * silences et les figures plus longues ; triolets ligaturés à l'intérieur de chaque triolet.
 * Les notes d'accord suivent la note principale (pas de ligature propre).
 * Durées en ticks à 48 par noire.
 */
export interface BeamableEvent {
  is_rest: boolean;
  is_chord: boolean;
  duration_ticks: number;
  note_type: string;
  tuplet_actual?: number | null;
  tuplet_normal?: number | null;
}

export type BeamState = "begin" | "continue" | "end";

const SHORT_TYPES = new Set(["eighth", "16th", "32nd", "64th"]);

/** Durée d'un groupe de ligature : noire pointée en mesure composée, toute la mesure en 3/8, sinon noire. */
export function beamGroupTicks(beats: number, beatType: number): number {
  if (beatType === 8 && beats % 3 === 0) return 72;
  if (beatType === 16) return beats % 3 === 0 ? 36 : 24;
  return 48;
}

function isTuplet(ev: BeamableEvent): boolean {
  return !!ev.tuplet_actual && !!ev.tuplet_normal && ev.tuplet_actual !== ev.tuplet_normal;
}

export function computeBeams(
  events: BeamableEvent[],
  beats: number,
  beatType: number,
  tupletStart: Set<number> = new Set(),
  tupletStop: Set<number> = new Set(),
): Array<BeamState | null> {
  const out: Array<BeamState | null> = events.map(() => null);
  const group = Math.max(1, beamGroupTicks(beats, beatType));
  let run: number[] = [];
  let runKey: string | null = null;
  const flush = () => {
    if (run.length >= 2) {
      run.forEach((idx, pos) => {
        out[idx] = pos === 0 ? "begin" : pos === run.length - 1 ? "end" : "continue";
      });
    }
    run = [];
    runKey = null;
  };
  let onset = 0;
  let tupletIdx = 0;
  let inTuplet = false;
  for (let i = 0; i < events.length; i += 1) {
    const ev = events[i];
    if (tupletStart.has(i)) {
      inTuplet = true;
      tupletIdx += 1;
    }
    if (!(ev.is_chord && !ev.is_rest)) {
      const beamable = !ev.is_rest && SHORT_TYPES.has(ev.note_type);
      let key: string | null = null;
      if (beamable && isTuplet(ev)) {
        key = inTuplet ? `t${tupletIdx}` : null;
      } else if (beamable) {
        const g = Math.floor(onset / group);
        const endG = Math.floor((onset + ev.duration_ticks - 1) / group);
        key = g === endG ? `b${g}` : null;
      }
      if (key === null) {
        flush();
      } else {
        if (runKey !== key) flush();
        runKey = key;
        run.push(i);
      }
      onset += ev.duration_ticks;
    }
    if (tupletStop.has(i)) {
      inTuplet = false;
    }
  }
  flush();
  return out;
}
