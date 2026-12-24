import { describe, expect, it } from "vitest";
import type { NoteEntry, PlaybackEvent } from "../types/choral";
import { parseMeasureStructure } from "./performance";
import { PlaybackScheduler, type SchedulerClock, type SchedulerSink } from "./playbackScheduler";
import { markLegato, slursOnSamePitchAsTies } from "./verovioEngine";

/** Horloge manuelle : `advance(ms)` exécute les ticks du séquenceur comme le ferait `setInterval`. */
class FakeClock implements SchedulerClock {
  t = 1000;
  private fn: (() => void) | null = null;
  private every = 25;
  now() {
    return this.t;
  }
  setInterval(fn: () => void, ms: number) {
    this.fn = fn;
    this.every = ms;
    return 1;
  }
  clearInterval() {
    this.fn = null;
  }
  advance(ms: number) {
    const end = this.t + ms;
    while (this.t + this.every <= end) {
      this.t += this.every;
      this.fn?.();
    }
    this.t = end;
  }
}

interface Played {
  at: number;
  ev: PlaybackEvent;
}

class RecordingSink implements SchedulerSink {
  played: Played[] = [];
  clears = 0;
  constructor(private clock: FakeClock) {}
  schedule(events: PlaybackEvent[]) {
    for (const ev of events) this.played.push({ at: this.clock.t + ev.delay_ms, ev });
  }
  clearScheduled() {
    this.clears += 1;
    // Comme le moteur audio : les événements futurs sont annulés.
    this.played = this.played.filter((p) => p.at < this.clock.t);
  }
  stopAll() {
    this.clearScheduled();
  }
  notes() {
    return this.played.filter((p) => p.ev.kind === "note");
  }
  clicks() {
    return this.played.filter((p) => p.ev.kind === "click");
  }
}

function quarterNotes(count: number, partId = "P1"): NoteEntry[] {
  return Array.from({ length: count }, (_, i) => ({
    id: `n${i}`,
    partId,
    measureNumber: Math.floor(i / 4) + 1,
    beatPosition: i,
    durationBeats: 1,
    midiPitch: 60 + i,
  }));
}

const BWD = '<barline location="right"><repeat direction="backward"/></barline>';
const musicxml = (bodies: string[]) =>
  `<score-partwise><part id="P1">${bodies.map((b, i) => `<measure number="${i + 1}">${b}</measure>`).join("")}</part></score-partwise>`;
const TIME_44 = "<attributes><time><beats>4</beats><beat-type>4</beat-type></time></attributes>";

function setup(bodies: string[], notesCount: number) {
  const clock = new FakeClock();
  const sink = new RecordingSink(clock);
  const scheduler = new PlaybackScheduler(sink, clock);
  const measures = bodies.map((_, i) => ({ startBeat: i * 4, endBeat: i * 4 + 4 }));
  scheduler.setScore(quarterNotes(notesCount), measures, parseMeasureStructure(musicxml(bodies)));
  scheduler.setBpm(120); // 500 ms par noire
  return { clock, sink, scheduler };
}

describe("séquenceur de lecture", () => {
  it("planifie chaque note à son instant exact, indépendamment du rendu", () => {
    const { clock, sink, scheduler } = setup([TIME_44, ""], 8);
    const t0 = clock.t;
    scheduler.start(0);
    clock.advance(5000);
    const times = sink.notes().map((p) => p.at - t0);
    expect(times).toEqual([0, 500, 1000, 1500, 2000, 2500, 3000, 3500]);
    // Durée tenue = 92 % de la noire.
    expect(sink.notes()[0].ev.duration_ms).toBe(460);
    expect(scheduler.isRunning).toBe(false);
    expect(scheduler.currentScoreBeat()).toBe(8);
  });

  it("joue les reprises dans l'ordre d'exécution", () => {
    const { clock, sink, scheduler } = setup([TIME_44, BWD, ""], 12);
    scheduler.start(0);
    clock.advance(11_000);
    const pitches = sink.notes().map((p) => p.ev.midi_pitch! - 60);
    expect(pitches).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
  });

  it("décompte une mesure avant la première note, curseur immobile pendant le décompte", () => {
    const { clock, sink, scheduler } = setup([TIME_44, ""], 8);
    const t0 = clock.t;
    scheduler.start(0, { countIn: true });
    expect(scheduler.isCountingIn).toBe(true);
    clock.advance(1000);
    expect(scheduler.currentScoreBeat()).toBe(0);
    clock.advance(1500);
    const clicks = sink.clicks().map((p) => [p.at - t0, p.ev.accent]);
    expect(clicks).toEqual([
      [0, true],
      [500, false],
      [1000, false],
      [1500, false],
    ]);
    expect(sink.notes()[0].at - t0).toBe(2000);
    expect(scheduler.isCountingIn).toBe(false);
  });

  it("bat la mesure avec le métronome, accent sur le 1er temps", () => {
    const { clock, sink, scheduler } = setup([TIME_44, ""], 8);
    scheduler.setMetronome(true);
    const t0 = clock.t;
    scheduler.start(0);
    clock.advance(4200);
    const accents = sink.clicks().map((p) => [p.at - t0, p.ev.accent]);
    expect(accents.length).toBe(8);
    expect(accents[0]).toEqual([0, true]);
    expect(accents[4]).toEqual([2000, true]);
    expect(accents[5]).toEqual([2500, false]);
  });

  it("applique le volume du métronome aux clics, y compris en cours de lecture", () => {
    const { clock, sink, scheduler } = setup([TIME_44, ""], 8);
    scheduler.setMetronome(true);
    scheduler.setMetronomeLevel(0.4);
    scheduler.start(0, { countIn: true });
    clock.advance(1000);
    expect(sink.clicks().every((p) => p.ev.level === 0.4 && p.ev.sound === "beep")).toBe(true);
    scheduler.setMetronomeSound("wood");
    clock.advance(600);
    expect(sink.clicks().filter((p) => p.at > clock.t).every((p) => p.ev.sound === "wood")).toBe(true);
    scheduler.setMetronomeLevel(0);
    clock.advance(4000);
    const later = sink.clicks().filter((p) => p.at > clock.t - 3500);
    expect(later.length).toBeGreaterThan(0);
    expect(later.every((p) => p.ev.level === 0)).toBe(true);
    expect(sink.notes().length).toBeGreaterThan(0);
  });

  it("change de tempo en cours de lecture sans décalage", () => {
    const { clock, sink, scheduler } = setup([TIME_44, ""], 8);
    const t0 = clock.t;
    scheduler.start(0);
    clock.advance(1000); // 2 noires jouées à 120
    scheduler.setTempoFactor(0.5); // 60 BPM effectifs : 1000 ms par noire
    clock.advance(8000);
    const times = sink.notes().map((p) => p.at - t0);
    expect(times).toEqual([0, 500, 1000, 2000, 3000, 4000, 5000, 6000]);
    expect(scheduler.effectiveBpm).toBe(60);
  });

  it("boucle A–B avec tempo progressif", () => {
    const { clock, sink, scheduler } = setup([TIME_44, "", ""], 12);
    scheduler.setLoop({ fromMeasure: 1, toMeasure: 1 }, { startFactor: 0.5, step: 0.25, targetFactor: 1 });
    const t0 = clock.t;
    scheduler.start(0); // hors boucle : rejoint le début de la boucle
    clock.advance(4000 + 2667 + 2000 + 2000 + 100);
    const notes = sink.notes();
    // Toujours la mesure 2 (notes 4..7).
    expect(new Set(notes.map((p) => p.ev.midi_pitch! - 60))).toEqual(new Set([4, 5, 6, 7]));
    // Passage 1 à 50 % (1000 ms/noire), passage 2 à 75 % (≈667 ms), passages 3+ à 100 % (500 ms).
    expect(notes[1].at - notes[0].at).toBe(1000);
    expect(Math.round(notes[5].at - notes[4].at)).toBe(667);
    expect(notes[9].at - notes[8].at).toBe(500);
    // Enchaînement exact au point de bouclage.
    expect(notes[4].at - t0).toBe(4000);
    expect(scheduler.loopPass).toBeGreaterThanOrEqual(3);
    expect(scheduler.tempoFactor).toBe(1);
  });

  it("annule les notes planifiées à la pause", () => {
    const { clock, sink, scheduler } = setup([TIME_44, ""], 8);
    scheduler.start(0);
    clock.advance(600);
    scheduler.pause();
    clock.advance(3000);
    expect(sink.notes().length).toBe(2);
    expect(scheduler.currentScoreBeat()).toBeCloseTo(1.2, 5);
  });

  it("se déplace pendant la lecture (double-clic sur la partition)", () => {
    const { clock, sink, scheduler } = setup([TIME_44, ""], 8);
    const t0 = clock.t;
    scheduler.start(0);
    clock.advance(100);
    scheduler.seek(6);
    clock.advance(1200);
    expect(sink.notes().map((p) => [p.ev.midi_pitch! - 60, p.at - t0])).toEqual([
      [0, 0],
      [6, 100],
      [7, 600],
    ]);
  });

  it("joue les pistes chantées à la place des notes, en repartant à chaque reprise", () => {
    const { clock, sink, scheduler } = setup([TIME_44, BWD, ""], 12);
    scheduler.setVoiceTrack({ bpm: 120, partIds: ["P1"] });
    expect(scheduler.voiceActive).toBe(true);
    const t0 = clock.t;
    scheduler.start(0);
    clock.advance(11_000);
    // Plus aucune note d'instrument pour le pupitre chanté.
    expect(sink.notes()).toHaveLength(0);
    const voices = sink.played.filter((p) => p.ev.kind === "voice").map((p) => [p.at - t0, p.ev.offset_ms, p.ev.duration_ms]);
    // Départ : mesures 1-2 d'un seul tenant (4 s) ; reprise : de nouveau depuis 0, jusqu'à la fin (6 s).
    expect(voices).toEqual([
      [0, 0, 4000],
      [4000, 0, 6000],
    ]);
  });

  it("cale les pistes chantées sur la partition écrite quand le rendu déplie les reprises", () => {
    // Smalltown Boy : |: 1-4 :| |: 5-8 :| 9-10. Le rendu compte le temps reprises dépliées :
    // la mesure 5 commence à 32 (et non 16), la mesure 9 à 64.
    const clock = new FakeClock();
    const sink = new RecordingSink(clock);
    const scheduler = new PlaybackScheduler(sink, clock);
    const FWD = '<barline location="left"><repeat direction="forward"/></barline>';
    const bodies = [TIME_44, "", "", BWD, FWD, "", "", BWD, "", ""];
    const starts = [0, 4, 8, 12, 32, 36, 40, 44, 64, 68];
    const measures = starts.map((s) => ({ startBeat: s, endBeat: s + 4 }));
    scheduler.setScore([], measures, parseMeasureStructure(musicxml(bodies)));
    scheduler.setBpm(120);
    scheduler.setVoiceTrack({ bpm: 120, partIds: ["P1"] });
    const t0 = clock.t;
    scheduler.start(0);
    clock.advance(40_000);
    const voices = sink.played.filter((p) => p.ev.kind === "voice").map((p) => [p.at - t0, p.ev.offset_ms, p.ev.duration_ms]);
    // Piste chantée = mesures écrites bout à bout (2 s chacune) : la mesure 5 y est à 8 s.
    expect(voices).toEqual([
      [0, 0, 8000], // 1-4
      [8000, 0, 16000], // 1-4 bis puis 5-8
      [24000, 8000, 12000], // 5-8 bis puis 9-10
    ]);
  });

  it("revient aux instruments si le tempo change, et au chant au tempo de génération", () => {
    const { clock, sink, scheduler } = setup([TIME_44, "", ""], 12);
    scheduler.setVoiceTrack({ bpm: 120, partIds: ["P1"] });
    const t0 = clock.t;
    scheduler.start(0);
    clock.advance(1000);
    scheduler.setTempoFactor(0.8);
    expect(scheduler.voiceActive).toBe(false);
    clock.advance(1000);
    const stop = sink.played.find((p) => p.ev.kind === "voice" && p.ev.duration_ms === 0);
    expect(stop).toBeDefined();
    expect(sink.notes().length).toBeGreaterThan(0);
    const notesBefore = sink.notes().length;
    scheduler.setTempoFactor(1);
    expect(scheduler.voiceActive).toBe(true);
    const tBack = clock.t;
    clock.advance(1000);
    const restart = sink.played.filter((p) => p.ev.kind === "voice" && (p.ev.duration_ms ?? 0) > 0).pop()!;
    expect(restart.at).toBeGreaterThanOrEqual(tBack);
    // Reprend à la position courante : 2 temps à 120 + 1,6 temps à 96 = 3,6 temps → 1 800 ms.
    expect(restart.ev.offset_ms!).toBeGreaterThan(1750);
    expect(restart.ev.offset_ms!).toBeLessThan(1850);
    expect(sink.notes().length).toBe(notesBefore);
    expect(t0).toBeLessThan(tBack);
  });
});

describe("notes doublées sur une portée", () => {
  it("baisse chaque note d'un accord sans toucher aux autres pupitres", () => {
    const clock = new FakeClock();
    const sink = new RecordingSink(clock);
    const scheduler = new PlaybackScheduler(sink, clock);
    const note = (id: string, partId: string, beat: number, dur: number, pitch: number): NoteEntry => ({
      id,
      partId,
      measureNumber: 1,
      beatPosition: beat,
      durationBeats: dur,
      midiPitch: pitch,
    });
    scheduler.setScore(
      [
        note("a", "P1", 0, 1, 72), // accord de deux notes (divisi des sopranos)
        note("b", "P1", 0, 1, 67),
        note("c", "P2", 0, 1, 60), // altos seuls
        note("d", "P1", 1, 2, 72), // ronde tenue…
        note("e", "P1", 2, 1, 64), // …pendant qu'une autre note du pupitre attaque
        note("f", "P1", 3, 1, 65), // seule à nouveau
      ],
      [{ startBeat: 0, endBeat: 4 }],
      parseMeasureStructure(musicxml([TIME_44])),
    );
    scheduler.setBpm(120);
    scheduler.start(0);
    clock.advance(3000);
    const level = (pitch: number, beat: number) =>
      sink.notes().find((p) => p.ev.midi_pitch === pitch && Math.round((p.at - 1000) / 500) === beat)?.ev.level ?? 1;
    expect(level(72, 0)).toBeCloseTo(1 / Math.SQRT2);
    expect(level(67, 0)).toBeCloseTo(1 / Math.SQRT2);
    expect(level(60, 0)).toBe(1);
    expect(level(72, 1)).toBe(1);
    expect(level(64, 2)).toBeCloseTo(1 / Math.SQRT2);
    expect(level(65, 3)).toBe(1);
  });
});

describe("liaison de phrasé", () => {
  it("enchaîne sans silence les notes sous la liaison, la dernière garde sa respiration", () => {
    const clock = new FakeClock();
    const sink = new RecordingSink(clock);
    const scheduler = new PlaybackScheduler(sink, clock);
    // Double croche (mi) liée à la noire de la mesure suivante (do#), comme « blind » dans Human.
    const notes: NoteEntry[] = [
      { id: "a", partId: "P1", measureNumber: 1, beatPosition: 3.75, durationBeats: 0.25, midiPitch: 52 },
      { id: "b", partId: "P1", measureNumber: 2, beatPosition: 4, durationBeats: 1, midiPitch: 49 },
      { id: "c", partId: "P2", measureNumber: 1, beatPosition: 3.75, durationBeats: 0.25, midiPitch: 60 },
    ];
    markLegato(notes, [{ start: "a", end: "b" }]);
    expect(notes.map((n) => Boolean(n.legato))).toEqual([true, false, false]);
    const measures = [
      { startBeat: 0, endBeat: 4 },
      { startBeat: 4, endBeat: 8 },
    ];
    scheduler.setScore(notes, measures, parseMeasureStructure(musicxml([TIME_44, ""])));
    scheduler.setBpm(120);
    scheduler.start(3.75);
    clock.advance(3000);
    const played = sink.notes().map((p) => [p.ev.part_id, p.ev.midi_pitch, p.ev.duration_ms, p.ev.glides]);
    // Basses : une seule attaque (mi) qui glisse vers le do# au bout de 125 ms, puis tient la
    // noire (92 %). L'autre pupitre est joué normalement.
    expect(played).toEqual([
      ["P1", 52, 125 + 460, [{ offset_ms: 125, semitones: -3 }]],
      ["P2", 60, 115, undefined],
    ]);
  });

  it("joue comme une seule note une liaison de phrasé entre deux notes identiques", () => {
    const notes: NoteEntry[] = [
      { id: "a", partId: "P1", measureNumber: 1, beatPosition: 3.75, durationBeats: 0.25, midiPitch: 49 },
      { id: "b", partId: "P1", measureNumber: 2, beatPosition: 4, durationBeats: 1, midiPitch: 49 },
    ];
    const ties = new Map<string, string>();
    slursOnSamePitchAsTies(notes, [{ start: "a", end: "b" }], ties);
    expect(ties.get("a")).toBe("b");
    expect(notes[1].isTiedContinuation).toBe(true);
  });
});
