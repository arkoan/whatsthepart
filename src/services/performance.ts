/**
 * Déroulé d'exécution d'une partition (reprises, 1re/2e fois, D.C., D.S., Coda, Fine),
 * frise d'exécution ↔ position dans la partition, et positions des clics de métronome.
 *
 * Module pur (aucun DOM, aucune horloge) : testé par `performance.test.ts`.
 *
 * Vocabulaire :
 * - **temps partition** (`scoreBeat`) : position en noires dans la partition gravée (Verovio `qstamp`),
 *   sans reprise dépliée — c'est la position du curseur rouge.
 * - **temps d'exécution** (`perfBeat`) : position en noires dans l'exécution réelle, reprises dépliées.
 */

export interface MeasureStructure {
  /** Barre de reprise ouvrante `||:` au début de la mesure. */
  repeatForward: boolean;
  /** Barre de reprise fermante `:||` à la fin de la mesure. */
  repeatBackward: boolean;
  /** Nombre total de passages demandés par la reprise fermante (2 par défaut). */
  repeatTimes: number;
  /** Numéros de la volta qui commence sur cette mesure (`[1]`, `[1, 2]`…), sinon `null`. */
  endingStart: number[] | null;
  /** La volta se termine sur cette mesure. */
  endingStop: boolean;
  segno: boolean;
  coda: boolean;
  toCoda: boolean;
  daCapo: boolean;
  dalSegno: boolean;
  fine: boolean;
  /** Repère imprimé (`<rehearsal>A</rehearsal>`). */
  rehearsal: string | null;
  timeBeats: number;
  timeBeatType: number;
}

export interface TimedMeasure {
  startBeat: number;
  endBeat: number;
}

export interface PerfSegment {
  /** Début du segment en temps d'exécution. */
  perfStart: number;
  scoreStart: number;
  scoreEnd: number;
  /** Index (0-based) de la mesure dans la partition. */
  measureIndex: number;
}

export interface PerformanceTimeline {
  segments: PerfSegment[];
  totalPerfBeats: number;
}

export interface ClickPosition {
  /** Position relative au début de la mesure, en noires. */
  offset: number;
  accent: boolean;
}

const EPS = 1e-6;

function defaultStructure(timeBeats = 4, timeBeatType = 4): MeasureStructure {
  return {
    repeatForward: false,
    repeatBackward: false,
    repeatTimes: 2,
    endingStart: null,
    endingStop: false,
    segno: false,
    coda: false,
    toCoda: false,
    daCapo: false,
    dalSegno: false,
    fine: false,
    rehearsal: null,
    timeBeats,
    timeBeatType,
  };
}

function decodeXmlText(input: string): string {
  return input
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&amp;/g, "&");
}

/**
 * Lit la structure de chaque mesure de la 1re voix d'un MusicXML `score-partwise`
 * (les reprises et indications de navigation sont communes à toutes les voix).
 */
export function parseMeasureStructure(musicxml: string): MeasureStructure[] {
  const partStart = musicxml.search(/<part\s[^>]*id=/);
  if (partStart < 0) return [];
  const partEnd = musicxml.indexOf("</part>", partStart);
  const part = musicxml.slice(partStart, partEnd < 0 ? undefined : partEnd);

  const out: MeasureStructure[] = [];
  let timeBeats = 4;
  let timeBeatType = 4;
  const measureRe = /<measure\b[^>]*>([\s\S]*?)<\/measure>/g;
  let m: RegExpExecArray | null;
  while ((m = measureRe.exec(part)) !== null) {
    const body = m[1];
    const beats = body.match(/<beats>\s*(\d+)\s*<\/beats>/);
    const beatType = body.match(/<beat-type>\s*(\d+)\s*<\/beat-type>/);
    if (beats && beatType) {
      timeBeats = Number(beats[1]) || timeBeats;
      timeBeatType = Number(beatType[1]) || timeBeatType;
    }
    const s = defaultStructure(timeBeats, timeBeatType);

    s.repeatForward = /<repeat\b[^>]*direction="forward"/.test(body);
    const back = body.match(/<repeat\b[^>]*direction="backward"[^>]*>/);
    if (back) {
      s.repeatBackward = true;
      const times = back[0].match(/times="(\d+)"/);
      s.repeatTimes = times ? Math.max(2, Number(times[1])) : 2;
    }

    const endingRe = /<ending\b([^>]*)>/g;
    let e: RegExpExecArray | null;
    while ((e = endingRe.exec(body)) !== null) {
      const attrs = e[1];
      const type = attrs.match(/type="([^"]+)"/)?.[1];
      if (type === "start") {
        const numbers = (attrs.match(/number="([^"]*)"/)?.[1] ?? "1")
          .split(/[^\d]+/)
          .map(Number)
          .filter((n) => n > 0);
        s.endingStart = numbers.length > 0 ? numbers : [1];
      } else if (type === "stop" || type === "discontinue") {
        s.endingStop = true;
      }
    }

    const words = Array.from(body.matchAll(/<words\b[^>]*>([\s\S]*?)<\/words>/g)).map((w) =>
      decodeXmlText(w[1]).trim(),
    );
    const hasWord = (re: RegExp) => words.some((w) => re.test(w));

    s.segno = /<segno\b/.test(body) || /<sound\b[^>]*\ssegno="/.test(body);
    s.coda = /<coda\b/.test(body) || /<sound\b[^>]*\scoda="/.test(body);
    s.toCoda = /<sound\b[^>]*\stocoda="/.test(body) || hasWord(/^(to|vers la|à la)\s+coda/i);
    s.daCapo =
      /<sound\b[^>]*\sdacapo="yes"/.test(body) || hasWord(/^D\.?\s?C\.?(\s|$)|^da\s+capo/i);
    s.dalSegno =
      /<sound\b[^>]*\sdalsegno="/.test(body) || hasWord(/^D\.?\s?S\.?(\s|$)|^dal\s+segno/i);
    s.fine = /<sound\b[^>]*\sfine="/.test(body) || hasWord(/^fine\.?$/i);
    // « To Coda » ne doit pas être lu comme une arrivée à la Coda.
    if (s.toCoda && !/<coda\b/.test(body) && !/<sound\b[^>]*\scoda="/.test(body)) {
      s.coda = false;
    }

    const rehearsal = body.match(/<rehearsal\b[^>]*>([\s\S]*?)<\/rehearsal>/);
    s.rehearsal = rehearsal ? decodeXmlText(rehearsal[1]).trim() || null : null;

    out.push(s);
  }
  return out;
}

/** Fin (index inclus) du bloc de volta qui commence en `start`. */
function endingBlockEnd(structure: MeasureStructure[], start: number): number {
  for (let j = start; j < structure.length; j += 1) {
    if (structure[j].endingStop) return j;
    if (j > start && structure[j].endingStart) return j - 1;
  }
  return start;
}

/** Vrai si une autre volta commence juste après le bloc qui débute en `start`. */
function hasFollowingEnding(structure: MeasureStructure[], start: number): boolean {
  const end = endingBlockEnd(structure, start);
  return Boolean(structure[end + 1]?.endingStart);
}

/**
 * Ordre d'exécution des mesures (indices 0-based) :
 * - reprises `||: … :||` (avec `times`), reprise implicite depuis le début ou la dernière reprise fermée ;
 * - voltas 1re/2e fois (et `1, 2.` / `3.`) ;
 * - D.C. / D.S. (sans reprise au second passage, dernière volta seulement), « To Coda » → Coda, Fine.
 */
export function expandMeasureOrder(structure: MeasureStructure[]): number[] {
  const n = structure.length;
  const order: number[] = [];
  if (n === 0) return order;

  const segnoIdx = structure.findIndex((s) => s.segno);
  const codaIdx = structure.findIndex((s) => s.coda);

  let i = 0;
  let repeatStart = 0;
  let pass = 1;
  let jumped = false;
  let jumpUsed = false;
  const passesDone = new Map<number, number>();
  let guard = 0;

  while (i < n && guard < n * 16 + 64) {
    guard += 1;
    const s = structure[i];

    if (s.repeatForward && !jumped) {
      // Entrée dans une nouvelle section reprise (et non retour en arrière).
      if (repeatStart !== i) pass = 1;
      repeatStart = i;
    }

    if (s.endingStart) {
      const skip = jumped
        ? hasFollowingEnding(structure, i) // Après D.C./D.S. : seule la dernière volta est jouée.
        : !s.endingStart.includes(pass);
      if (skip) {
        i = endingBlockEnd(structure, i) + 1;
        continue;
      }
    }

    order.push(i);

    if (jumped && s.fine) break;
    if (jumped && s.toCoda && codaIdx > i) {
      i = codaIdx;
      continue;
    }

    if (s.repeatBackward && !jumped) {
      const done = passesDone.get(i) ?? 1;
      if (done < s.repeatTimes) {
        passesDone.set(i, done + 1);
        pass = done + 1;
        i = repeatStart;
        continue;
      }
      passesDone.delete(i);
      repeatStart = i + 1;
      pass = 1;
    }

    if (!jumpUsed && (s.daCapo || (s.dalSegno && segnoIdx >= 0))) {
      jumpUsed = true;
      jumped = true;
      pass = 1;
      i = s.daCapo ? 0 : segnoIdx;
      continue;
    }

    // Sortie d'une volta sans reprise fermante : on revient au 1er passage.
    if (s.endingStop && !s.repeatBackward && !structure[i + 1]?.endingStart) {
      pass = 1;
    }
    i += 1;
  }
  return order;
}

/** Frise d'exécution à partir d'un ordre de mesures et de leurs bornes en temps partition. */
export function buildTimeline(order: number[], measures: TimedMeasure[]): PerformanceTimeline {
  const segments: PerfSegment[] = [];
  let perf = 0;
  for (const idx of order) {
    const m = measures[idx];
    if (!m) continue;
    const len = Math.max(0, m.endBeat - m.startBeat);
    if (len <= EPS) continue;
    segments.push({ perfStart: perf, scoreStart: m.startBeat, scoreEnd: m.endBeat, measureIndex: idx });
    perf += len;
  }
  return { segments, totalPerfBeats: perf };
}

/**
 * Frise complète d'une partition : reprises dépliées si la structure correspond aux mesures
 * affichées, sinon ordre linéaire (aucune perte de lecture en cas de doute).
 */
export function buildPerformanceTimeline(
  measures: TimedMeasure[],
  structure: MeasureStructure[],
  options: { unfoldRepeats?: boolean } = {},
): PerformanceTimeline {
  const linear = measures.map((_, i) => i);
  const canUnfold = options.unfoldRepeats !== false && structure.length === measures.length;
  return buildTimeline(canUnfold ? expandMeasureOrder(structure) : linear, measures);
}

/** Frise d'une boucle A–B (mesures `fromIdx..=toIdx` dans l'ordre de la partition). */
export function buildLoopTimeline(
  measures: TimedMeasure[],
  fromIdx: number,
  toIdx: number,
): PerformanceTimeline {
  const a = Math.max(0, Math.min(fromIdx, toIdx));
  const b = Math.min(measures.length - 1, Math.max(fromIdx, toIdx));
  const order: number[] = [];
  for (let i = a; i <= b; i += 1) order.push(i);
  return buildTimeline(order, measures);
}

function segmentIndexAtPerf(tl: PerformanceTimeline, perfBeat: number): number {
  const segs = tl.segments;
  let lo = 0;
  let hi = segs.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (segs[mid].perfStart <= perfBeat + EPS) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/** Temps d'exécution → position partition (bornée au début / à la fin). */
export function perfToScore(tl: PerformanceTimeline, perfBeat: number): number {
  const segs = tl.segments;
  if (segs.length === 0) return Math.max(0, perfBeat);
  if (perfBeat <= 0) return segs[0].scoreStart;
  if (perfBeat >= tl.totalPerfBeats) return segs[segs.length - 1].scoreEnd;
  const seg = segs[segmentIndexAtPerf(tl, perfBeat)];
  return Math.min(seg.scoreEnd, seg.scoreStart + (perfBeat - seg.perfStart));
}

/**
 * Position partition → temps d'exécution. Une mesure reprise apparaît plusieurs fois :
 * on choisit l'occurrence la plus proche de `hintPerf` (position d'exécution actuelle),
 * à défaut la première.
 */
export function scoreToPerf(tl: PerformanceTimeline, scoreBeat: number, hintPerf?: number): number {
  const segs = tl.segments;
  if (segs.length === 0) return Math.max(0, scoreBeat);
  let best: number | null = null;
  for (const seg of segs) {
    if (scoreBeat + EPS < seg.scoreStart || scoreBeat >= seg.scoreEnd - EPS) continue;
    const perf = seg.perfStart + (scoreBeat - seg.scoreStart);
    if (best === null) {
      best = perf;
      if (hintPerf === undefined) break;
    } else if (hintPerf !== undefined && Math.abs(perf - hintPerf) < Math.abs(best - hintPerf)) {
      best = perf;
    }
  }
  if (best !== null) return best;
  // Hors de toute mesure jouée (ex. volta sautée) : début de la mesure jouée suivante.
  const next = segs.find((s) => s.scoreStart >= scoreBeat - EPS);
  return next ? next.perfStart : tl.totalPerfBeats;
}

/** Durée d'une unité de battue en noires et nombre de battues par mesure (6/8 → 2 × noire pointée). */
export function beatUnit(timeBeats: number, timeBeatType: number): { unit: number; count: number } {
  const quarter = 4 / Math.max(1, timeBeatType);
  const compound = timeBeatType >= 8 && timeBeats > 3 && timeBeats % 3 === 0;
  return compound
    ? { unit: quarter * 3, count: timeBeats / 3 }
    : { unit: quarter, count: Math.max(1, timeBeats) };
}

/**
 * Clics de métronome d'une mesure de longueur réelle `length` (noires). Une mesure incomplète
 * (levée) reçoit ses clics alignés sur la fin, sans accent.
 */
export function measureClicks(length: number, timeBeats: number, timeBeatType: number): ClickPosition[] {
  const { unit, count } = beatUnit(timeBeats, timeBeatType);
  const nominal = unit * count;
  const clicks: ClickPosition[] = [];
  if (length >= nominal - EPS) {
    for (let k = 0; k * unit < length - EPS; k += 1) {
      clicks.push({ offset: k * unit, accent: k % count === 0 });
    }
  } else {
    for (let off = length - unit; off > -EPS; off -= unit) {
      clicks.unshift({ offset: Math.max(0, off), accent: false });
    }
  }
  return clicks;
}

/** Décompte d'une mesure (clics avant le départ), en temps d'exécution relatif au départ. */
export function countInClicks(timeBeats: number, timeBeatType: number): ClickPosition[] {
  const { unit, count } = beatUnit(timeBeats, timeBeatType);
  return Array.from({ length: count }, (_, k) => ({
    offset: -(count - k) * unit,
    accent: k === 0,
  }));
}
