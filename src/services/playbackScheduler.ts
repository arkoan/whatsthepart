import type { MetronomeSound, NoteEntry, PlaybackEvent } from "../types/choral";
import {
  buildLoopTimeline,
  buildPerformanceTimeline,
  countInClicks,
  measureClicks,
  perfToScore,
  scoreToPerf,
  type ClickPosition,
  type MeasureStructure,
  type PerfSegment,
  type PerformanceTimeline,
  type TimedMeasure,
} from "./performance";

/**
 * Séquenceur de lecture indépendant du rendu React.
 *
 * Toutes les 25 ms, il envoie au moteur audio (natif ou Web Audio) les notes et clics des
 * 150 prochaines millisecondes, horodatés en délai relatif : c'est l'horloge audio qui les
 * déclenche, à l'échantillon près, même si l'interface est momentanément occupée.
 * Le curseur rouge n'est plus qu'un affichage de `currentScoreBeat()`.
 */

export const LOOKAHEAD_MS = 150;
export const TICK_MS = 25;
/** Proportion de la durée écrite réellement tenue (léger détaché entre notes répétées). */
const ARTICULATION = 0.92;
/** Plus grand intervalle joué en glissé sous une liaison de phrasé (au-delà : nouvelle attaque). */
const MAX_GLIDE_SEMITONES = 12;
const MIN_NOTE_MS = 60;
const EPS = 1e-6;

export interface SchedulerSink {
  schedule(events: PlaybackEvent[]): void;
  clearScheduled(): void;
  stopAll(): void;
}

export interface SchedulerClock {
  now(): number;
  setInterval(fn: () => void, ms: number): unknown;
  clearInterval(id: unknown): void;
}

export const browserClock: SchedulerClock = {
  now: () => performance.now(),
  setInterval: (fn, ms) => window.setInterval(fn, ms),
  clearInterval: (id) => window.clearInterval(id as number),
};

/** Boucle A–B sur des mesures (indices 0-based, bornes incluses). */
export interface LoopRange {
  fromMeasure: number;
  toMeasure: number;
}

/** Tempo progressif d'une boucle : `startFactor` puis `+step` à chaque passage, jusqu'à `targetFactor`. */
export interface ProgressiveTempo {
  startFactor: number;
  step: number;
  targetFactor: number;
}

interface Anchor {
  perf: number;
  timeMs: number;
  /** Noires par milliseconde. */
  rate: number;
}

/**
 * Pistes chantées générées pour la partition : elles remplacent les notes des pupitres concernés
 * tant que le tempo effectif est celui de la génération (sinon, retour aux instruments).
 */
export interface VoiceTrack {
  /** Tempo (noires / min) auquel les pistes ont été générées. */
  bpm: number;
  /** Pupitres chantés. */
  partIds: string[];
}

/** Écart de tempo toléré pour jouer les pistes chantées (noires / min). */
export const VOICE_BPM_TOLERANCE = 0.5;

interface CountIn {
  /** Temps d'exécution du départ réel (fin du décompte). */
  startPerf: number;
  clicks: Array<{ perf: number; accent: boolean }>;
}

export class PlaybackScheduler {
  private notes: NoteEntry[] = [];
  /** Niveau de chaque note (même indice que `notes`) : réduit quand le pupitre joue plusieurs notes à la fois. */
  /** Note suivante d'un enchaînement coulé (glissé de hauteur), ou -1. */
  private glideNext: number[] = [];
  /** Première note de l'enchaînement coulé dont fait partie la note, ou -1. */
  private glideHead: number[] = [];
  /** Instant (temps d'exécution) où chaque tête d'enchaînement a été planifiée. */
  private glideScheduled = new Map<number, number>();
  private noteLevels: number[] = [];
  private measures: TimedMeasure[] = [];
  private structure: MeasureStructure[] = [];
  /**
   * Début de chaque mesure en temps « écrit » (mesures mises bout à bout, sans déplier les
   * reprises) : c'est le temps des pistes chantées. Les positions partition, elles, viennent de
   * la carte temporelle du rendu, qui déplie déjà les reprises (la mesure après `:||` ne commence
   * pas à la fin de la précédente).
   */
  private writtenStart: number[] = [];
  private fullTimeline: PerformanceTimeline = { segments: [], totalPerfBeats: 0 };
  private loopTimeline: PerformanceTimeline | null = null;
  private loopRange: LoopRange | null = null;
  private progressive: ProgressiveTempo | null = null;
  private passCount = 0;

  private bpm = 90;
  private factor = 1;
  private metronome = false;
  /** Niveau sonore des clics (métronome et décompte), 0 à 1. */
  private clickLevel = 0.7;
  private clickSound: MetronomeSound = "beep";
  private running = false;
  private anchor: Anchor = { perf: 0, timeMs: 0, rate: 90 / 60_000 };
  /** Ancre du passage précédent d'une boucle (affichage du curseur jusqu'au point de bouclage). */
  private prevAnchor: (Anchor & { endPerf: number; timeline: PerformanceTimeline }) | null = null;
  private scheduledUntil = 0;
  private countIn: CountIn | null = null;
  private timer: unknown = null;
  /** Position partition à l'arrêt. */
  private restingScoreBeat = 0;
  private voice: VoiceTrack | null = null;
  /** Les pistes chantées doivent (re)partir à la prochaine fenêtre planifiée. */
  private voicePending = false;
  private voicePlaying = false;

  /** Appelé à la fin du morceau, à chaque passage de boucle et à chaque changement de tempo effectif. */
  onChange: (() => void) | null = null;

  constructor(
    private readonly sink: SchedulerSink,
    private readonly clock: SchedulerClock = browserClock,
  ) {}

  // ---------------------------------------------------------------------------
  // Configuration
  // ---------------------------------------------------------------------------

  setScore(notes: NoteEntry[], measures: TimedMeasure[], structure: MeasureStructure[]): void {
    const score = this.currentScoreBeat();
    this.notes = notes
      .filter((n) => !n.isTiedContinuation)
      .slice()
      .sort((a, b) => a.beatPosition - b.beatPosition);
    this.noteLevels = doubledNoteLevels(this.notes);
    ({ next: this.glideNext, head: this.glideHead } = glideChains(this.notes));
    this.glideScheduled.clear();
    this.measures = measures;
    this.structure = structure;
    this.writtenStart = [];
    let written = 0;
    for (const m of measures) {
      this.writtenStart.push(written);
      written += Math.max(0, m.endBeat - m.startBeat);
    }
    this.fullTimeline = buildPerformanceTimeline(measures, structure);
    this.loopTimeline = this.loopRange
      ? buildLoopTimeline(measures, this.loopRange.fromMeasure, this.loopRange.toMeasure)
      : null;
    this.resyncAtScore(score);
  }

  get timeline(): PerformanceTimeline {
    return this.loopTimeline ?? this.fullTimeline;
  }

  get isRunning(): boolean {
    return this.running;
  }

  get isCountingIn(): boolean {
    return this.running && this.countIn !== null && this.currentPerfBeat() < this.countIn.startPerf;
  }

  get tempoFactor(): number {
    return this.factor;
  }

  get effectiveBpm(): number {
    return this.bpm * this.factor;
  }

  get loopPass(): number {
    return this.passCount;
  }

  get activeLoop(): LoopRange | null {
    return this.loopRange;
  }

  setBpm(bpm: number): void {
    if (Math.abs(bpm - this.bpm) < EPS) return;
    this.retime(() => {
      this.bpm = bpm;
    });
  }

  setTempoFactor(factor: number): void {
    const f = Math.max(0.25, Math.min(2, factor));
    if (Math.abs(f - this.factor) < EPS) return;
    this.retime(() => {
      this.factor = f;
    });
  }

  get metronomeLevel(): number {
    return this.clickLevel;
  }

  /** Règle le volume des clics ; les clics déjà planifiés sont replanifiés au nouveau niveau. */
  setMetronomeLevel(level: number): void {
    const l = Math.max(0, Math.min(1, level));
    if (Math.abs(l - this.clickLevel) < EPS) return;
    this.clickLevel = l;
    if (this.metronome || this.countIn) this.reschedule();
  }

  get metronomeSound(): MetronomeSound {
    return this.clickSound;
  }

  setMetronomeSound(sound: MetronomeSound): void {
    if (sound === this.clickSound) return;
    this.clickSound = sound;
    if (this.metronome || this.countIn) this.reschedule();
  }

  /** Pistes chantées de la partition (`null` = instruments seuls). */
  setVoiceTrack(track: VoiceTrack | null): void {
    this.voice = track && track.partIds.length > 0 ? track : null;
    this.voicePending = true;
    this.reschedule();
    this.onChange?.();
  }

  /** Vrai si la lecture utilise les pistes chantées (tempo effectif = tempo de génération). */
  get voiceActive(): boolean {
    return this.voice !== null && Math.abs(this.effectiveBpm - this.voice.bpm) <= VOICE_BPM_TOLERANCE;
  }

  setMetronome(on: boolean): void {
    if (on === this.metronome) return;
    this.metronome = on;
    this.reschedule();
  }

  /** Active / désactive la boucle A–B. La lecture en cours rejoint la boucle sans s'arrêter. */
  setLoop(range: LoopRange | null, progressive: ProgressiveTempo | null = null): void {
    const score = this.currentScoreBeat();
    this.loopRange = range;
    this.progressive = range ? progressive : null;
    this.passCount = 0;
    this.prevAnchor = null;
    this.loopTimeline = range
      ? buildLoopTimeline(this.measures, range.fromMeasure, range.toMeasure)
      : null;
    if (range && progressive) {
      this.factor = Math.max(0.25, Math.min(2, progressive.startFactor));
    }
    const tl = this.timeline;
    const inLoop =
      !range ||
      tl.segments.some((s) => score >= s.scoreStart - EPS && score < s.scoreEnd - EPS);
    this.resyncAtScore(inLoop ? score : (tl.segments[0]?.scoreStart ?? 0));
    this.onChange?.();
  }

  // ---------------------------------------------------------------------------
  // Transport
  // ---------------------------------------------------------------------------

  start(fromScoreBeat: number, options: { countIn?: boolean } = {}): void {
    this.stopTimer();
    this.sink.clearScheduled();
    this.glideScheduled.clear();
    const tl = this.timeline;
    let score = fromScoreBeat;
    if (this.loopRange && !tl.segments.some((s) => score >= s.scoreStart - EPS && score < s.scoreEnd - EPS)) {
      score = tl.segments[0]?.scoreStart ?? score;
    }
    if (tl.totalPerfBeats > 0 && scoreToPerf(tl, score) >= tl.totalPerfBeats - EPS) {
      score = tl.segments[0]?.scoreStart ?? 0; // Relance depuis le début en fin de morceau.
    }
    const startPerf = scoreToPerf(tl, score);
    const now = this.clock.now();
    this.prevAnchor = null;
    this.countIn = null;
    let anchorPerf = startPerf;
    if (options.countIn) {
      const seg = tl.segments.find((s) => startPerf >= s.perfStart - EPS) ?? tl.segments[0];
      const ms = seg ? this.structure[seg.measureIndex] : undefined;
      const clicks = countInClicks(ms?.timeBeats ?? 4, ms?.timeBeatType ?? 4);
      this.countIn = {
        startPerf,
        clicks: clicks.map((c) => ({ perf: startPerf + c.offset, accent: c.accent })),
      };
      anchorPerf = startPerf + (clicks[0]?.offset ?? 0);
    }
    this.anchor = { perf: anchorPerf, timeMs: now, rate: this.rate() };
    this.scheduledUntil = anchorPerf;
    this.voicePending = true;
    this.voicePlaying = false;
    this.running = true;
    this.timer = this.clock.setInterval(() => this.tick(), TICK_MS);
    this.tick();
  }

  pause(): void {
    if (!this.running) return;
    this.restingScoreBeat = this.currentScoreBeat();
    this.running = false;
    this.countIn = null;
    this.prevAnchor = null;
    this.voicePlaying = false;
    this.stopTimer();
    this.sink.stopAll();
  }

  /** Déplace la lecture (ou la position de départ à l'arrêt) sur une position de la partition. */
  seek(scoreBeat: number): void {
    this.resyncAtScore(scoreBeat);
  }

  /** Temps d'exécution correspondant à une position partition, au plus près de la position actuelle. */
  perfForScore(scoreBeat: number): number {
    return scoreToPerf(this.timeline, scoreBeat, this.currentPerfBeat());
  }

  currentPerfBeat(nowMs: number = this.clock.now()): number {
    if (!this.running) return scoreToPerf(this.timeline, this.restingScoreBeat);
    if (this.prevAnchor && nowMs < this.anchor.timeMs) {
      const p = this.prevAnchor.perf + (nowMs - this.prevAnchor.timeMs) * this.prevAnchor.rate;
      return Math.min(p, this.prevAnchor.endPerf - EPS);
    }
    return this.anchor.perf + (nowMs - this.anchor.timeMs) * this.anchor.rate;
  }

  /** Position du curseur rouge (temps partition). */
  currentScoreBeat(nowMs: number = this.clock.now()): number {
    if (!this.running) return this.restingScoreBeat;
    if (this.prevAnchor && nowMs < this.anchor.timeMs) {
      return perfToScore(this.prevAnchor.timeline, this.currentPerfBeat(nowMs));
    }
    let perf = this.currentPerfBeat(nowMs);
    if (this.countIn && perf < this.countIn.startPerf) perf = this.countIn.startPerf;
    return perfToScore(this.timeline, perf);
  }

  dispose(): void {
    this.stopTimer();
    this.running = false;
  }

  // ---------------------------------------------------------------------------
  // Interne
  // ---------------------------------------------------------------------------

  private rate(): number {
    return (this.bpm * this.factor) / 60_000;
  }

  private stopTimer(): void {
    if (this.timer !== null) {
      this.clock.clearInterval(this.timer);
      this.timer = null;
    }
  }

  private timeAtPerf(perf: number, anchor: Anchor = this.anchor): number {
    return anchor.timeMs + (perf - anchor.perf) / anchor.rate;
  }

  /** Change le tempo en conservant la position exacte, puis replanifie. */
  private retime(mutate: () => void): void {
    if (!this.running) {
      mutate();
      return;
    }
    const now = this.clock.now();
    const perf = this.currentPerfBeat(now);
    mutate();
    this.prevAnchor = null;
    this.anchor = { perf, timeMs: now, rate: this.rate() };
    this.reschedule();
    this.onChange?.();
  }

  /** Annule ce qui était planifié et repart de la position courante. */
  private reschedule(): void {
    if (!this.running) return;
    this.sink.clearScheduled();
    this.glideScheduled.clear();
    const now = this.clock.now();
    const perf = this.currentPerfBeat(now);
    this.prevAnchor = null;
    this.anchor = { perf, timeMs: now, rate: this.anchor.rate };
    this.scheduledUntil = perf;
    this.voicePending = true;
    this.tick();
  }

  private resyncAtScore(scoreBeat: number): void {
    if (!this.running) {
      this.restingScoreBeat = Math.max(0, scoreBeat);
      return;
    }
    const now = this.clock.now();
    const perf = scoreToPerf(this.timeline, scoreBeat, this.currentPerfBeat(now));
    this.sink.clearScheduled();
    this.glideScheduled.clear();
    this.countIn = null;
    this.prevAnchor = null;
    this.anchor = { perf, timeMs: now, rate: this.rate() };
    this.scheduledUntil = perf;
    this.voicePending = true;
    this.tick();
  }

  private tick(): void {
    if (!this.running) return;
    const now = this.clock.now();
    const horizon = now + LOOKAHEAD_MS;
    const events: PlaybackEvent[] = [];
    if (this.voicePlaying && !this.voiceActive) {
      // Tempo modifié : les pistes chantées se taisent, les instruments prennent le relais.
      events.push({ kind: "voice", delay_ms: 0, offset_ms: 0, duration_ms: 0 });
      this.voicePlaying = false;
    }

    for (let guard = 0; guard < 8; guard += 1) {
      const tl = this.timeline;
      const total = tl.totalPerfBeats;
      const horizonPerf = this.anchor.perf + (horizon - this.anchor.timeMs) * this.anchor.rate;

      if (total <= EPS) {
        this.finish();
        return;
      }

      if (horizonPerf < total) {
        this.collect(this.scheduledUntil, horizonPerf, now, events);
        this.scheduledUntil = Math.max(this.scheduledUntil, horizonPerf);
        break;
      }

      // La fenêtre atteint la fin de la frise.
      this.collect(this.scheduledUntil, total, now, events);
      this.scheduledUntil = total;
      const endTime = this.timeAtPerf(total);

      if (this.loopRange) {
        // Bouclage : nouveau passage (tempo progressif éventuel) ancré à l'instant exact de fin.
        this.passCount += 1;
        if (this.progressive) {
          const p = this.progressive;
          const next = Math.min(p.targetFactor, this.factor + p.step);
          if (next > this.factor + EPS) this.factor = next;
        }
        this.prevAnchor = { ...this.anchor, endPerf: total, timeline: tl };
        this.anchor = { perf: 0, timeMs: endTime, rate: this.rate() };
        this.countIn = null;
        this.scheduledUntil = 0;
        this.voicePending = true;
        this.onChange?.();
        continue;
      }

      if (now >= endTime) this.finish();
      break;
    }

    if (events.length > 0) this.sink.schedule(events);
  }

  private finish(): void {
    const tl = this.timeline;
    this.restingScoreBeat = tl.segments.length > 0 ? tl.segments[tl.segments.length - 1].scoreEnd : 0;
    this.running = false;
    this.countIn = null;
    this.prevAnchor = null;
    this.stopTimer();
    this.onChange?.();
  }

  private firstNoteIndexAtOrAfter(beat: number): number {
    let lo = 0;
    let hi = this.notes.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (this.notes[mid].beatPosition < beat - EPS) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }

  /** Début d'un segment en temps écrit (voir `writtenStart`). */
  private writtenBeat(seg: PerfSegment): number {
    return this.writtenStart[seg.measureIndex] ?? seg.scoreStart;
  }

  /** `b` suit directement `a` dans la partition écrite (pas de saut de reprise entre les deux). */
  private writtenFollows(a: PerfSegment, b: PerfSegment): boolean {
    return b.measureIndex === a.measureIndex + 1;
  }

  /** Ajoute à `out` les événements dont le temps d'exécution est dans `[p0, p1)`. */
  private collect(p0: number, p1: number, now: number, out: PlaybackEvent[]): void {
    if (p1 <= p0 + EPS) return;
    const delayFor = (perf: number) => Math.max(0, this.timeAtPerf(perf) - now);

    if (this.countIn) {
      for (const c of this.countIn.clicks) {
        if (c.perf >= p0 - EPS && c.perf < p1 - EPS) {
          out.push({
            kind: "click",
            delay_ms: delayFor(c.perf),
            accent: c.accent,
            level: this.clickLevel,
            sound: this.clickSound,
          });
        }
      }
    }

    const segs = this.timeline.segments;
    const lo = Math.max(p0, this.countIn?.startPerf ?? 0, 0);
    const voice = this.voiceActive ? this.voice : null;
    for (let si = 0; si < segs.length; si += 1) {
      const seg = segs[si];
      const segLen = seg.scoreEnd - seg.scoreStart;
      const segEndPerf = seg.perfStart + segLen;
      if (segEndPerf <= lo + EPS || seg.perfStart >= p1 - EPS) continue;

      const fromScore = seg.scoreStart + Math.max(0, lo - seg.perfStart);
      const toScore = seg.scoreStart + Math.min(segLen, p1 - seg.perfStart);

      // Fin de la portion jouée d'un seul tenant (une note liée ne déborde pas sur un saut de reprise).
      let contiguousEndPerf = segEndPerf;
      for (let k = si + 1; k < segs.length; k += 1) {
        if (Math.abs(segs[k].scoreStart - segs[k - 1].scoreEnd) > EPS) break;
        contiguousEndPerf = segs[k].perfStart + (segs[k].scoreEnd - segs[k].scoreStart);
      }

      if (voice) {
        // Les pistes chantées démarrent au début de la lecture et à chaque saut (reprise, boucle) ;
        // elles jouent d'un seul tenant jusqu'au prochain saut, repéré en temps écrit.
        const portionStart = Math.max(lo, seg.perfStart);
        const jump = si === 0 || !this.writtenFollows(segs[si - 1], seg);
        const startsHere = seg.perfStart >= lo - EPS && seg.perfStart < p1 - EPS && jump;
        if ((this.voicePending && portionStart < p1 - EPS) || startsHere) {
          let voiceEndPerf = segEndPerf;
          for (let k = si + 1; k < segs.length && this.writtenFollows(segs[k - 1], segs[k]); k += 1) {
            voiceEndPerf = segs[k].perfStart + (segs[k].scoreEnd - segs[k].scoreStart);
          }
          const writtenAt = this.writtenBeat(seg) + (portionStart - seg.perfStart);
          out.push({
            kind: "voice",
            delay_ms: delayFor(portionStart),
            offset_ms: (writtenAt * 60_000) / voice.bpm,
            duration_ms: Math.max(1, Math.round((voiceEndPerf - portionStart) / this.anchor.rate)),
          });
          this.voicePending = false;
          this.voicePlaying = true;
        }
      }

      for (let ni = this.firstNoteIndexAtOrAfter(fromScore); ni < this.notes.length; ni += 1) {
        const note = this.notes[ni];
        if (note.beatPosition >= toScore - EPS) break;
        if (voice && voice.partIds.includes(note.partId)) continue;
        const perf = seg.perfStart + (note.beatPosition - seg.scoreStart);
        // Note coulée déjà jouée par la tête de son enchaînement : pas de nouvelle attaque.
        const head = this.glideHead[ni];
        if (head >= 0) {
          const headPerf = perf - (note.beatPosition - this.notes[head].beatPosition);
          const done = this.glideScheduled.get(head);
          if (done !== undefined && Math.abs(done - headPerf) < EPS) continue;
        }
        // Enchaînement coulé : une seule attaque, la hauteur glisse vers chaque note suivante.
        const glides: { offset_ms: number; semitones: number }[] = [];
        let last = note;
        for (let j = this.glideNext[ni]; j >= 0; j = this.glideNext[j]) {
          const nxt = this.notes[j];
          if (perf + (nxt.beatPosition - note.beatPosition) >= contiguousEndPerf - EPS) break;
          glides.push({
            offset_ms: Math.round((nxt.beatPosition - note.beatPosition) / this.anchor.rate),
            semitones: nxt.midiPitch - note.midiPitch,
          });
          last = nxt;
        }
        if (glides.length > 0) this.glideScheduled.set(ni, perf);
        const lastPerf = perf + (last.beatPosition - note.beatPosition);
        const lastBeats = Math.min(last.soundDurationBeats ?? last.durationBeats, contiguousEndPerf - lastPerf);
        // Sous une liaison de phrasé, la note dure jusqu'à l'attaque suivante (aucun silence).
        const lastMs = (lastBeats / this.anchor.rate) * (last.legato ? 1 : ARTICULATION);
        const ms = (last.beatPosition - note.beatPosition) / this.anchor.rate + lastMs;
        out.push({
          kind: "note",
          part_id: note.partId,
          midi_pitch: note.midiPitch,
          delay_ms: delayFor(perf),
          duration_ms: Math.max(MIN_NOTE_MS, Math.round(ms)),
          ...(this.noteLevels[ni] < 1 ? { level: this.noteLevels[ni] } : {}),
          ...(glides.length > 0 ? { glides } : {}),
        });
      }

      if (this.metronome) {
        const ms = this.structure[seg.measureIndex];
        const clicks: ClickPosition[] = measureClicks(segLen, ms?.timeBeats ?? 4, ms?.timeBeatType ?? 4);
        for (const c of clicks) {
          const perf = seg.perfStart + c.offset;
          if (perf >= lo - EPS && perf < p1 - EPS) {
            out.push({
              kind: "click",
              delay_ms: delayFor(perf),
              accent: c.accent,
              level: this.clickLevel,
              sound: this.clickSound,
            });
          }
        }
      }
    }
  }
}

/**
 * Niveau de chaque note (triées par position) : quand un pupitre joue plusieurs notes à la fois
 * (accord, divisi, deux voix sur la portée), chacune est baissée à 1/√n, n étant le nombre de
 * notes du pupitre qui sonnent à son attaque. Le pupitre garde ainsi la même puissance qu'avec
 * une seule note et ne couvre pas les autres.
 */
export function doubledNoteLevels(notes: NoteEntry[]): number[] {
  const EPS_BEAT = 1e-4;
  const levels: number[] = [];
  // Notes encore tenues, par pupitre : fins (en temps écrit).
  const sounding = new Map<string, number[]>();
  for (let i = 0; i < notes.length; i += 1) {
    const n = notes[i];
    const at = n.beatPosition;
    const ends = (sounding.get(n.partId) ?? []).filter((end) => end > at + EPS_BEAT);
    let count = ends.length + 1;
    // Notes du même pupitre attaquées au même instant (accord), y compris les suivantes.
    for (let j = i + 1; j < notes.length && notes[j].beatPosition <= at + EPS_BEAT; j += 1) {
      if (notes[j].partId === n.partId) count += 1;
    }
    levels.push(1 / Math.sqrt(count));
    ends.push(at + (n.soundDurationBeats ?? n.durationBeats));
    sounding.set(n.partId, ends);
  }
  return levels;
}

/**
 * Enchaînements coulés : une note sous liaison de phrasé suivie, sans silence, d'une autre note
 * du même pupitre, chacune seule à son instant (pas d'accord ni d'autre note tenue), à moins
 * d'une octave. `next[i]` = note suivante de l'enchaînement, `head[i]` = sa première note.
 */
export function glideChains(notes: NoteEntry[]): { next: number[]; head: number[] } {
  const next = notes.map(() => -1);
  const head = notes.map(() => -1);
  const byPart = new Map<string, number[]>();
  notes.forEach((n, i) => {
    const list = byPart.get(n.partId) ?? [];
    list.push(i);
    byPart.set(n.partId, list);
  });
  const end = (n: NoteEntry) => n.beatPosition + (n.soundDurationBeats ?? n.durationBeats);
  for (const list of byPart.values()) {
    const alone = (k: number) => {
      const n = notes[list[k]];
      return list.every((j) => {
        if (j === list[k]) return true;
        const o = notes[j];
        return o.beatPosition >= end(n) - EPS || end(o) <= n.beatPosition + EPS;
      });
    };
    for (let k = 0; k + 1 < list.length; k += 1) {
      const a = notes[list[k]];
      const b = notes[list[k + 1]];
      if (!a.legato || a.midiPitch === b.midiPitch) continue;
      if (Math.abs(end(a) - b.beatPosition) > EPS) continue;
      if (Math.abs(b.midiPitch - a.midiPitch) > MAX_GLIDE_SEMITONES) continue;
      if (!alone(k) || !alone(k + 1)) continue;
      next[list[k]] = list[k + 1];
      head[list[k + 1]] = head[list[k]] >= 0 ? head[list[k]] : list[k];
    }
  }
  return { next, head };
}
