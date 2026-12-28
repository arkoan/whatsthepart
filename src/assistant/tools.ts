/**
 * Outils de l'assistant Claude (connecteur MCP) : lecture de tout un Book, corrections des paroles
 * du morceau affiché (journal et rétablissement), informations des morceaux et répétition.
 *
 * Les définitions (nom, description, paramètres) sont dans `tools.json`, partagé avec le connecteur
 * (mode `--mcp` de l'application). Les modifications de partition passent par l'éditeur
 * (affichage immédiat, enregistrement, annulation ⌘Z).
 */
import type {
  BookItem,
  BookPayload,
  EditableMeasureEvent,
  MixMode,
  OmrMeasureLocation,
  ScoreMarker,
  SourcePdfPagePreview,
} from "../types/choral";
import { isSungEvent } from "../services/measureEditing";
import type { MeasureContext } from "../hooks/useScoreEditor";
import type { ScoreSource } from "./scoreSources";
import { addJournalEntry, loadJournal, markJournalReverted, showLyrics, type LyricChange } from "./journal";

/** Contenu d'un résultat d'outil MCP. */
export type ToolContent =
  | { type: "text"; text: string }
  | { type: "image"; data: string; mimeType: string };

export interface ToolResult {
  content: ToolContent[];
  isError?: boolean;
}

export interface RehearseOptions {
  fromMeasure?: number;
  toMeasure?: number;
  loop?: boolean;
  tempoBpm?: number;
  play: boolean;
}

/** Ce que l'application met à disposition des outils. */
export interface AssistantHost {
  /** Morceau affiché (`null` : aucun). */
  current: ScoreSource | null;
  books: BookPayload[];
  activeBookId: string | null;
  /** Morceau d'un Book, lu sans l'ouvrir (ou le morceau affiché s'il s'agit de lui). */
  loadScore(bookId: string, item: BookItem): Promise<ScoreSource>;
  runExternalEdit<T>(
    partId: string,
    measureNumber: number,
    edit: (ctx: MeasureContext) => { events: EditableMeasureEvent[]; value: T },
  ): Promise<T>;
  /** Affiche un morceau ; lève une erreur lisible si c'est impossible. */
  openScore(bookId: string, item: BookItem, measure?: number): Promise<void>;
  updateBookItem(bookId: string, scoreId: string, patch: Partial<BookItem>): Promise<void>;
  playback: {
    rehearse(opts: RehearseOptions): Promise<string>;
    stop(): Promise<void>;
    setMix(partId: string, mode: MixMode): Promise<void>;
    startingChord(): Promise<void>;
  };
  onStatus(message: string): void;
}

const MAX_READ_MEASURES = 16;
const MAX_IMAGE_MEASURES = 8;
const MAX_FLAGS_PER_PART = 40;
const MAX_ISSUES_PER_SCORE = 25;
const MAX_SEARCH_HITS = 100;
const MAX_JOURNAL_LIST = 100;
const MAX_IMAGE_WIDTH = 1600;

class ToolError extends Error {}

export function text(t: string, isError = false): ToolResult {
  return { content: [{ type: "text", text: t }], isError };
}

const json = (value: unknown): ToolResult => text(JSON.stringify(value));

// ---------------------------------------------------------------------------------------------
// Lecture rapide des paroles dans le MusicXML (aperçu de toute la partition)
// ---------------------------------------------------------------------------------------------

export interface SungNote {
  measure: number;
  lyric: { text: string; syllabic: string; extend: boolean } | null;
}

function directChild(el: Element, tag: string): Element | null {
  for (const c of Array.from(el.children)) if (c.tagName === tag) return c;
  return null;
}

/** Notes chantées (ni silence, ni accord, ni ornement) de chaque pupitre, avec la parole du 1er couplet. */
export function sungNotesByPart(musicxml: string): Map<string, SungNote[]> {
  const doc = new DOMParser().parseFromString(musicxml, "application/xml");
  const out = new Map<string, SungNote[]>();
  for (const part of Array.from(doc.getElementsByTagName("part"))) {
    const id = part.getAttribute("id") ?? "";
    const notes: SungNote[] = [];
    let ordinal = 0;
    for (const measure of Array.from(part.children)) {
      if (measure.tagName !== "measure") continue;
      ordinal += 1;
      for (const note of Array.from(measure.children)) {
        if (note.tagName !== "note") continue;
        if (directChild(note, "rest") || directChild(note, "chord") || directChild(note, "grace")) continue;
        let lyric: SungNote["lyric"] = null;
        for (const l of Array.from(note.children)) {
          if (l.tagName !== "lyric") continue;
          const num = l.getAttribute("number");
          if (num && num !== "1") continue;
          lyric = {
            text: directChild(l, "text")?.textContent ?? "",
            syllabic: directChild(l, "syllabic")?.textContent ?? "single",
            extend: directChild(l, "extend") !== null,
          };
          break;
        }
        notes.push({ measure: ordinal, lyric });
      }
    }
    out.set(id, notes);
  }
  return out;
}

export interface LyricFlag {
  measure: number;
  reason: string;
}

/** Mesures dont les paroles semblent douteuses. */
export function suspiciousLyricMeasures(notes: SungNote[]): LyricFlag[] {
  const flags = new Map<number, Set<string>>();
  const flag = (m: number, r: string) => {
    if (!flags.has(m)) flags.set(m, new Set());
    flags.get(m)!.add(r);
  };
  // Le texte continue-t-il (mot coupé ou syllabe tenue) après la dernière parole vue ?
  let continuing = false;
  let seenLyric = false;
  for (let i = 0; i < notes.length; i += 1) {
    const n = notes[i];
    if (n.lyric) {
      if (/\S\s+\S/.test(n.lyric.text.trim())) flag(n.measure, "plusieurs mots sous une seule note");
      seenLyric = true;
      continuing = n.lyric.extend || n.lyric.syllabic === "begin" || n.lyric.syllabic === "middle";
      continue;
    }
    if (!seenLyric || continuing) continue;
    const nextHasLyric = notes.slice(i + 1).some((x) => x.lyric !== null && x.measure - n.measure <= 1);
    if (nextHasLyric) flag(n.measure, "note chantée sans parole (ni tiret ni prolongation avant)");
  }
  return Array.from(flags.entries())
    .sort((a, b) => a[0] - b[0])
    .map(([measure, reasons]) => ({ measure, reason: Array.from(reasons).join(" ; ") }));
}

// ---------------------------------------------------------------------------------------------
// Arguments et résolution Book / morceau / pupitre
// ---------------------------------------------------------------------------------------------

type Args = Record<string, unknown>;

function intArg(args: Args, key: string): number {
  const v = args[key];
  if (typeof v !== "number" || !Number.isInteger(v) || v < 1) {
    throw new ToolError(`Paramètre « ${key} » invalide : nombre entier ≥ 1 attendu.`);
  }
  return v;
}

function optString(args: Args, key: string): string | undefined {
  const v = args[key];
  return typeof v === "string" && v.trim() ? v.trim() : undefined;
}

function sortedItems(book: BookPayload): BookItem[] {
  return [...book.items].sort((a, b) => a.order - b.order);
}

function resolveBook(host: AssistantHost, args: Args): BookPayload {
  const id = optString(args, "book_id") ?? host.activeBookId;
  const book = host.books.find((b) => b.book_id === id) ?? (id ? undefined : host.books[0]);
  if (!book) {
    const ids = host.books.map((b) => `${b.book_id} (${b.title})`).join(", ") || "aucun";
    throw new ToolError(`Book introuvable${id ? ` : ${id}` : ""}. Books : ${ids}.`);
  }
  return book;
}

function resolveItem(book: BookPayload, scoreId: string): BookItem {
  const item = book.items.find((i) => i.score_id === scoreId);
  if (!item) {
    const ids = sortedItems(book).map((i) => `${i.score_id} (${i.custom_label ?? i.score_id})`).join(", ");
    throw new ToolError(`Morceau introuvable dans « ${book.title} » : ${scoreId}. Morceaux : ${ids}.`);
  }
  return item;
}

/** Morceau visé : `score_id` du Book (actif par défaut), sinon le morceau affiché. */
async function resolveScore(host: AssistantHost, args: Args): Promise<ScoreSource> {
  const scoreId = optString(args, "score_id");
  if (!scoreId) {
    if (!host.current) throw new ToolError("Aucun morceau n'est affiché : précisez score_id (voir get_book).");
    return host.current;
  }
  const book = resolveBook(host, args);
  return host.loadScore(book.book_id, resolveItem(book, scoreId));
}

function partLabel(score: ScoreSource, partId: string): string {
  const p = score.parts.find((x) => x.part_id === partId);
  if (!p) {
    const ids = score.parts.map((x) => `${x.part_id} (${x.label})`).join(", ");
    throw new ToolError(`Pupitre inconnu dans « ${score.title} » : ${partId}. Pupitres : ${ids}.`);
  }
  return p.label;
}

function measureRange(score: ScoreSource, args: Args, max: number): [number, number] {
  const from = intArg(args, "from_measure");
  const to = intArg(args, "to_measure");
  if (to < from) throw new ToolError("to_measure doit être ≥ from_measure.");
  if (to > score.totalMeasures) throw new ToolError(`« ${score.title} » compte ${score.totalMeasures} mesures.`);
  if (to - from + 1 > max) throw new ToolError(`Au plus ${max} mesures par appel.`);
  return [from, to];
}

function requireOpen(host: AssistantHost): ScoreSource {
  if (!host.current) throw new ToolError("Aucun morceau n'est affiché : ouvrez-en un avec open_score.");
  return host.current;
}

function pitchName(ev: EditableMeasureEvent): string {
  const acc = { [-2]: "bb", [-1]: "b", 0: "", 1: "#", 2: "##" }[ev.alter] ?? "";
  return `${ev.step}${acc}${ev.octave}`;
}

function describeEvent(ev: EditableMeasureEvent, index: number): Record<string, unknown> {
  const out: Record<string, unknown> = {
    index,
    kind: ev.is_rest ? "rest" : "note",
    duration: ev.note_type + (ev.dots ? ".".repeat(ev.dots) : ""),
  };
  if (!ev.is_rest) out.pitch = pitchName(ev);
  if (ev.is_chord) out.is_chord = true;
  if (ev.tuplet_actual && ev.tuplet_normal) out.tuplet = `${ev.tuplet_actual}:${ev.tuplet_normal}`;
  if (ev.tie_start) out.tie_to_next = true;
  if (ev.tie_stop) out.tied_from_previous = true;
  if (ev.slur_start) out.slur_start = true;
  if (ev.slur_stop) out.slur_end = true;
  if (isSungEvent(ev)) out.lyric = ev.lyric ?? null;
  return out;
}


// ---------------------------------------------------------------------------------------------
// Lecture : Books et morceaux
// ---------------------------------------------------------------------------------------------

function scoreFlags(score: ScoreSource) {
  const byPart = sungNotesByPart(score.musicxml);
  return score.parts.map((p) => {
    const notes = byPart.get(p.part_id) ?? [];
    return { part: p, notes, flags: suspiciousLyricMeasures(notes) };
  });
}

function listBooks(host: AssistantHost): ToolResult {
  return json({
    active_book_id: host.activeBookId,
    books: host.books.map((b) => ({
      book_id: b.book_id,
      title: b.title,
      choir: b.choir_name ?? null,
      season: b.season ?? null,
      score_count: b.items.length,
    })),
  });
}

async function getBook(host: AssistantHost, args: Args): Promise<ToolResult> {
  const book = resolveBook(host, args);
  const scores = [];
  for (const item of sortedItems(book)) {
    const base = {
      score_id: item.score_id,
      title: item.custom_label ?? item.score_id,
      is_open: host.current?.isOpen === true && host.current.filePath === item.file_path,
      locked: item.locked === true,
      tempo_bpm: item.override_bpm ?? null,
      transposition: item.override_transposition ?? 0,
      note: item.note ?? null,
      markers: item.markers ?? [],
    };
    try {
      const score = await host.loadScore(book.book_id, item);
      const flags = scoreFlags(score);
      scores.push({
        ...base,
        measure_count: score.totalMeasures,
        parts: score.parts.map((p) => ({ part_id: p.part_id, name: p.label })),
        suspicious_lyric_measures: flags.reduce((n, f) => n + f.flags.length, 0),
      });
    } catch (err) {
      scores.push({ ...base, error: err instanceof Error ? err.message : String(err) });
    }
  }
  return json({ book_id: book.book_id, title: book.title, description: book.description ?? null, scores });
}

async function findLyricIssues(host: AssistantHost, args: Args): Promise<ToolResult> {
  const book = resolveBook(host, args);
  const onlyId = optString(args, "score_id");
  const items = onlyId ? [resolveItem(book, onlyId)] : sortedItems(book);
  const scores = [];
  for (const item of items) {
    const score = await host.loadScore(book.book_id, item);
    const parts = scoreFlags(score)
      .filter((f) => f.flags.length > 0)
      .map((f) => ({
        part_id: f.part.part_id,
        name: f.part.label,
        count: f.flags.length,
        measures: f.flags.slice(0, MAX_ISSUES_PER_SCORE),
      }));
    if (parts.length > 0) scores.push({ score_id: item.score_id, title: score.title, locked: score.locked, parts });
  }
  return json({ book_id: book.book_id, scores_with_issues: scores.length, scores });
}

/** Texte sans accents ni majuscules, pour comparer. */
function fold(s: string): string {
  return s.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
}

/** Mots du 1er couplet d'un pupitre, reconstitués à partir des syllabes. */
export function wordsOf(notes: SungNote[]): Array<{ word: string; measure: number }> {
  const words: Array<{ word: string; measure: number }> = [];
  let current: { word: string; measure: number } | null = null;
  for (const n of notes) {
    if (!n.lyric) continue;
    const t = n.lyric.text.trim();
    if (!t) continue;
    if (current && (n.lyric.syllabic === "middle" || n.lyric.syllabic === "end")) {
      current.word += t;
    } else {
      if (current) words.push(current);
      current = { word: t, measure: n.measure };
    }
    if (n.lyric.syllabic === "single" || n.lyric.syllabic === "end") {
      words.push(current);
      current = null;
    }
  }
  if (current) words.push(current);
  return words;
}

async function searchLyrics(host: AssistantHost, args: Args): Promise<ToolResult> {
  const query = optString(args, "query");
  if (!query) throw new ToolError("« query » est vide.");
  const q = fold(query);
  const book = resolveBook(host, args);
  const hits = [];
  let total = 0;
  for (const item of sortedItems(book)) {
    const score = await host.loadScore(book.book_id, item);
    for (const { part, notes } of scoreFlags(score)) {
      for (const w of wordsOf(notes)) {
        if (!fold(w.word).includes(q)) continue;
        total += 1;
        if (hits.length < MAX_SEARCH_HITS) {
          hits.push({ score_id: item.score_id, title: score.title, part_id: part.part_id, part: part.label, measure: w.measure, word: w.word });
        }
      }
    }
  }
  return json({ query, total, hits, ...(total > hits.length ? { truncated: true } : {}) });
}

async function overview(host: AssistantHost, args: Args): Promise<ToolResult> {
  const score = await resolveScore(host, args);
  const parts = scoreFlags(score).map(({ part, notes, flags }) => ({
    part_id: part.part_id,
    name: part.label,
    sung_notes: notes.length,
    notes_with_lyrics: notes.filter((n) => n.lyric).length,
    suspicious_measures: flags.slice(0, MAX_FLAGS_PER_PART),
    ...(flags.length > MAX_FLAGS_PER_PART ? { more_suspicious_measures: flags.length - MAX_FLAGS_PER_PART } : {}),
  }));
  const images = await score.images();
  return json({
    score_id: score.scoreId,
    title: score.title,
    is_open: score.isOpen,
    locked: score.locked,
    measure_count: score.totalMeasures,
    original_score_image_available: images.pages.length > 0 && images.map !== null,
    parts,
  });
}

async function readMeasures(host: AssistantHost, args: Args): Promise<ToolResult> {
  const score = await resolveScore(host, args);
  const partId = String(args.part_id ?? "");
  const label = partLabel(score, partId);
  const [from, to] = measureRange(score, args, MAX_READ_MEASURES);
  const measures = [];
  for (let m = from; m <= to; m += 1) {
    const ctx = await score.readMeasure(partId, m);
    measures.push({
      measure: m,
      time: `${ctx.timeBeats}/${ctx.timeBeatType}`,
      clef: ctx.clef,
      sung_note_count: ctx.events.filter(isSungEvent).length,
      events: ctx.events.map(describeEvent),
    });
  }
  return json({ score_id: score.scoreId, title: score.title, part_id: partId, name: label, measures });
}

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new ToolError("Image de la page illisible."));
    img.src = src;
  });
}

/** Découpe d'une ligne de portée : mesures contiguës d'un même pupitre sur une même page. */
async function cropLine(page: SourcePdfPagePreview, locs: OmrMeasureLocation[]): Promise<string> {
  const img = await loadImage(page.image_data_url);
  const W = img.naturalWidth;
  const H = img.naturalHeight;
  const x0 = Math.min(...locs.map((l) => l.x0_norm));
  const x1 = Math.max(...locs.map((l) => l.x1_norm));
  const top = Math.min(...locs.map((l) => l.y_top_norm));
  const bottom = Math.max(...locs.map((l) => l.y_bottom_norm));
  const staffH = bottom - top;
  // Un peu au-dessus (notes hautes), nettement en dessous : la ligne de paroles.
  const sx = Math.max(0, Math.floor((x0 - 0.01) * W));
  const ex = Math.min(W, Math.ceil((x1 + 0.01) * W));
  const sy = Math.max(0, Math.floor((top - staffH * 0.8) * H));
  const ey = Math.min(H, Math.ceil((bottom + staffH * 2.2) * H));
  const w = ex - sx;
  const h = ey - sy;
  const scale = Math.min(1, MAX_IMAGE_WIDTH / w);
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(w * scale));
  canvas.height = Math.max(1, Math.round(h * scale));
  const g = canvas.getContext("2d");
  if (!g) throw new ToolError("Découpe de l'image impossible.");
  g.fillStyle = "#fff";
  g.fillRect(0, 0, canvas.width, canvas.height);
  g.drawImage(img, sx, sy, w, h, 0, 0, canvas.width, canvas.height);
  return canvas.toDataURL("image/png").replace(/^data:image\/png;base64,/, "");
}

async function measureImage(host: AssistantHost, args: Args): Promise<ToolResult> {
  const score = await resolveScore(host, args);
  const partId = String(args.part_id ?? "");
  const label = partLabel(score, partId);
  const [from, to] = measureRange(score, args, MAX_IMAGE_MEASURES);
  const { pages, map } = await score.images();
  if (!map || pages.length === 0) {
    return text(
      `Pas de partition originale pour « ${score.title} » (non importé d'un PDF, ou pages en cours de chargement).`,
      true,
    );
  }
  const locs = map.locations
    .filter((l) => l.part_id === partId && l.measure_number >= from && l.measure_number <= to)
    .sort((a, b) => a.measure_number - b.measure_number);
  if (locs.length === 0) return text(`Mesures ${from}–${to} (${label}) introuvables sur l'original.`, true);
  // Une image par ligne de portée.
  const lines = new Map<string, OmrMeasureLocation[]>();
  for (const l of locs) {
    const key = `${l.page_number}#${l.system_index}#${l.staff_index}`;
    if (!lines.has(key)) lines.set(key, []);
    lines.get(key)!.push(l);
  }
  const content: ToolContent[] = [];
  for (const group of lines.values()) {
    const page = pages.find((p) => p.page_number === group[0].page_number);
    if (!page) continue;
    const first = group[0].measure_number;
    const last = group[group.length - 1].measure_number;
    content.push({
      type: "text",
      text: `${score.title} — ${label}, mesure${first === last ? ` ${first}` : `s ${first}–${last}`} (page ${page.page_number}) :`,
    });
    content.push({ type: "image", data: await cropLine(page, group), mimeType: "image/png" });
  }
  if (content.length === 0) return text("Pages de l'original indisponibles.", true);
  return { content };
}

// ---------------------------------------------------------------------------------------------
// Navigation et écriture
// ---------------------------------------------------------------------------------------------

async function openScore(host: AssistantHost, args: Args): Promise<ToolResult> {
  const scoreId = optString(args, "score_id");
  if (!scoreId) throw new ToolError("« score_id » est requis.");
  const book = resolveBook(host, args);
  const item = resolveItem(book, scoreId);
  const measure = args.measure === undefined ? undefined : intArg(args, "measure");
  await host.openScore(book.book_id, item, measure);
  return text(
    `« ${item.custom_label ?? scoreId} » est affiché${measure ? ` (mesure ${measure})` : ""}` +
      (item.locked ? " — verrouillé : ses paroles ne peuvent pas être modifiées." : "."),
  );
}

/** Écrit les paroles d'une mesure du morceau affiché ; renvoie les paroles d'avant. */
async function writeLyrics(
  host: AssistantHost,
  score: ScoreSource,
  partId: string,
  measure: number,
  syllables: Array<string | null>,
  expectedBefore?: Array<string | null>,
): Promise<Array<string | null>> {
  const label = partLabel(score, partId);
  return host.runExternalEdit(partId, measure, (ctx) => {
    const sung = ctx.events.map((ev, i) => (isSungEvent(ev) ? i : -1)).filter((i) => i >= 0);
    if (sung.length !== syllables.length) {
      throw new ToolError(
        `La mesure ${measure} (${label}) a ${sung.length} note(s) chantée(s), ${syllables.length} parole(s) reçue(s). ` +
          "Relisez-la avec read_measures.",
      );
    }
    const before = sung.map((i) => ctx.events[i].lyric ?? null);
    if (expectedBefore && showLyrics(before) !== showLyrics(expectedBefore)) {
      throw new ToolError(
        `Les paroles de la mesure ${measure} (${label}) ont changé depuis cette correction : rétablissement annulé.`,
      );
    }
    const events = ctx.events.map((ev) => ({ ...ev }));
    sung.forEach((i, k) => {
      events[i].lyric = syllables[k];
    });
    return { events, value: before };
  });
}

function currentBookId(host: AssistantHost, score: ScoreSource): string | null {
  return score.bookId ?? host.activeBookId;
}

async function setMeasureLyrics(host: AssistantHost, args: Args): Promise<ToolResult> {
  const score = requireOpen(host);
  if (score.locked) throw new ToolError(`« ${score.title} » est verrouillé : demandez à l'utilisateur de le déverrouiller.`);
  const partId = String(args.part_id ?? "");
  const label = partLabel(score, partId);
  const measure = intArg(args, "measure");
  if (measure > score.totalMeasures) throw new ToolError(`« ${score.title} » compte ${score.totalMeasures} mesures.`);
  const raw = args.syllables;
  if (!Array.isArray(raw) || raw.some((s) => s !== null && typeof s !== "string")) {
    throw new ToolError("« syllables » doit être une liste de textes (ou null).");
  }
  const syllables = raw.map((s) => (typeof s === "string" && s.trim() ? s.trim() : null));
  const before = await writeLyrics(host, score, partId, measure, syllables);
  if (showLyrics(before) === showLyrics(syllables)) {
    return text(`Mesure ${measure} (${label}) : paroles inchangées.`);
  }
  const entry = addJournalEntry({
    bookId: currentBookId(host, score),
    scoreId: score.scoreId,
    filePath: score.filePath,
    scoreTitle: score.title,
    partId,
    partLabel: label,
    measure,
    before,
    after: syllables,
  });
  host.onStatus(`Claude a modifié les paroles de la mesure ${measure} (${label}). Corrections de Claude : bouton cerveau.`);
  return text(`Mesure ${measure} (${label}) : « ${showLyrics(before)} » → « ${showLyrics(syllables)} » (change_id ${entry.id}).`);
}

function listChanges(host: AssistantHost, args: Args): ToolResult {
  const book = resolveBook(host, args);
  const entries = loadJournal()
    .filter((e) => e.bookId === book.book_id)
    .reverse()
    .slice(0, MAX_JOURNAL_LIST)
    .map((e: LyricChange) => ({
      change_id: e.id,
      at: e.at,
      score_id: e.scoreId,
      title: e.scoreTitle,
      part_id: e.partId,
      part: e.partLabel,
      measure: e.measure,
      before: showLyrics(e.before),
      after: showLyrics(e.after),
      reverted: e.reverted,
    }));
  return json({ book_id: book.book_id, changes: entries });
}

/** Rétablit une correction du journal (morceau affiché seulement). */
export async function revertChange(host: AssistantHost, changeId: string): Promise<string> {
  const entry = loadJournal().find((e) => e.id === changeId);
  if (!entry) throw new ToolError(`Correction introuvable : ${changeId}.`);
  if (entry.reverted) throw new ToolError("Cette correction a déjà été rétablie.");
  const score = requireOpen(host);
  if (score.filePath !== entry.filePath) {
    throw new ToolError(`Affichez d'abord « ${entry.scoreTitle} » (open_score ${entry.scoreId ?? ""}).`);
  }
  if (score.locked) throw new ToolError(`« ${score.title} » est verrouillé.`);
  await writeLyrics(host, score, entry.partId, entry.measure, entry.before, entry.after);
  markJournalReverted(entry.id);
  const msg = `Mesure ${entry.measure} (${entry.partLabel}) de « ${entry.scoreTitle} » rétablie : « ${showLyrics(entry.before)} ».`;
  host.onStatus(msg);
  return msg;
}

async function updateScoreInfo(host: AssistantHost, args: Args): Promise<ToolResult> {
  const scoreId = optString(args, "score_id");
  if (!scoreId) throw new ToolError("« score_id » est requis.");
  const book = resolveBook(host, args);
  const item = resolveItem(book, scoreId);
  const patch: Partial<BookItem> = {};
  if (args.title !== undefined) {
    const t = optString(args, "title");
    if (!t) throw new ToolError("« title » ne peut pas être vide.");
    patch.custom_label = t;
  }
  if (args.note !== undefined) patch.note = typeof args.note === "string" && args.note.trim() ? args.note.trim() : null;
  if (args.markers !== undefined) {
    if (!Array.isArray(args.markers)) throw new ToolError("« markers » doit être une liste.");
    const markers: ScoreMarker[] = args.markers.map((m) => {
      const o = (m ?? {}) as Args;
      const label = optString(o, "label");
      if (!label) throw new ToolError("Chaque repère doit avoir un « label ».");
      return { label, measure: intArg(o, "measure") };
    });
    patch.markers = markers.sort((a, b) => a.measure - b.measure);
  }
  if (Object.keys(patch).length === 0) throw new ToolError("Rien à modifier : title, note ou markers.");
  await host.updateBookItem(book.book_id, scoreId, patch);
  const changed = [patch.custom_label && "titre", patch.note !== undefined && "note", patch.markers && "repères"]
    .filter(Boolean)
    .join(", ");
  host.onStatus(`Claude a modifié « ${item.custom_label ?? scoreId} » (${changed}).`);
  return text(`« ${patch.custom_label ?? item.custom_label ?? scoreId} » : ${changed} mis à jour.`);
}

// ---------------------------------------------------------------------------------------------
// Répétition
// ---------------------------------------------------------------------------------------------

async function rehearse(host: AssistantHost, args: Args): Promise<ToolResult> {
  const score = requireOpen(host);
  const from = args.from_measure === undefined ? undefined : intArg(args, "from_measure");
  const to = args.to_measure === undefined ? undefined : intArg(args, "to_measure");
  if (from !== undefined && to !== undefined && to < from) throw new ToolError("to_measure doit être ≥ from_measure.");
  if ((to ?? from ?? 1) > score.totalMeasures) throw new ToolError(`« ${score.title} » compte ${score.totalMeasures} mesures.`);
  if (args.loop === true && from === undefined) throw new ToolError("Une boucle demande from_measure (et to_measure).");
  const tempo = args.tempo_bpm;
  if (tempo !== undefined && (typeof tempo !== "number" || tempo < 30 || tempo > 220)) {
    throw new ToolError("tempo_bpm doit être compris entre 30 et 220.");
  }
  const msg = await host.playback.rehearse({
    fromMeasure: from,
    toMeasure: to ?? from,
    loop: args.loop === true,
    tempoBpm: tempo as number | undefined,
    play: args.play !== false,
  });
  return text(msg);
}

async function setVoiceMix(host: AssistantHost, args: Args): Promise<ToolResult> {
  const score = requireOpen(host);
  const partId = String(args.part_id ?? "");
  const label = partLabel(score, partId);
  const mode = args.mode;
  if (mode !== "focus" && mode !== "solo" && mode !== "normal" && mode !== "mute") {
    throw new ToolError("mode : focus, solo, normal ou mute.");
  }
  await host.playback.setMix(partId, mode);
  const names = { focus: "en avant", solo: "en solo", normal: "à égalité", mute: "muet" };
  return text(`${label} : ${names[mode]}.`);
}

// ---------------------------------------------------------------------------------------------
// Aiguillage
// ---------------------------------------------------------------------------------------------

/** Exécute un appel d'outil ; les erreurs deviennent un résultat d'erreur lisible par Claude. */
export async function runAssistantTool(
  host: AssistantHost | null,
  tool: string,
  args: unknown,
): Promise<ToolResult> {
  if (!host) return text("What's The Part! n'est pas prêt : réessayez dans un instant.", true);
  const a = (args && typeof args === "object" ? args : {}) as Args;
  try {
    switch (tool) {
      case "list_books":
        return listBooks(host);
      case "get_book":
        return await getBook(host, a);
      case "find_lyric_issues":
        return await findLyricIssues(host, a);
      case "search_lyrics":
        return await searchLyrics(host, a);
      case "get_score_overview":
        return await overview(host, a);
      case "read_measures":
        return await readMeasures(host, a);
      case "get_measure_image":
        return await measureImage(host, a);
      case "open_score":
        return await openScore(host, a);
      case "set_measure_lyrics":
        return await setMeasureLyrics(host, a);
      case "list_lyric_changes":
        return listChanges(host, a);
      case "revert_lyric_change": {
        const id = optString(a, "change_id");
        if (!id) throw new ToolError("« change_id » est requis.");
        return text(await revertChange(host, id));
      }
      case "update_score_info":
        return await updateScoreInfo(host, a);
      case "rehearse":
        return await rehearse(host, a);
      case "stop_playback":
        await host.playback.stop();
        return text("Lecture arrêtée.");
      case "set_voice_mix":
        return await setVoiceMix(host, a);
      case "play_starting_chord":
        requireOpen(host);
        await host.playback.startingChord();
        return text("Accord de départ joué.");
      default:
        return text(`Outil inconnu : ${tool}.`, true);
    }
  } catch (err) {
    return text(err instanceof Error ? err.message : String(err), true);
  }
}
