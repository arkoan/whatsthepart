/**
 * Journal des corrections de paroles faites par Claude : de quoi les revoir et les rétablir,
 * même après avoir changé de morceau (l'annulation ⌘Z repart de zéro à chaque ouverture).
 */
export interface LyricChange {
  id: string;
  /** Date ISO de la correction. */
  at: string;
  bookId: string | null;
  scoreId: string | null;
  /** Fichier du morceau : identifie le morceau quel que soit le Book. */
  filePath: string | null;
  scoreTitle: string;
  partId: string;
  partLabel: string;
  measure: number;
  before: Array<string | null>;
  after: Array<string | null>;
  reverted: boolean;
}

const STORAGE_KEY = "whatsthepart_assistant_journal_v1";
const MAX_ENTRIES = 500;

export function loadJournal(): LyricChange[] {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    const parsed = raw ? (JSON.parse(raw) as unknown) : [];
    return Array.isArray(parsed) ? (parsed as LyricChange[]) : [];
  } catch {
    return [];
  }
}

function saveJournal(entries: LyricChange[]): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(entries.slice(-MAX_ENTRIES)));
  } catch {
    // Stockage local indisponible : le journal reste en mémoire pour la session.
  }
}

const listeners = new Set<() => void>();

/** Abonnement aux changements du journal (affichage de la liste des corrections). */
export function subscribeJournal(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function commit(entries: LyricChange[]): void {
  saveJournal(entries);
  listeners.forEach((l) => l());
}

export function addJournalEntry(entry: Omit<LyricChange, "id" | "at" | "reverted">): LyricChange {
  const full: LyricChange = {
    ...entry,
    id: `c${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`,
    at: new Date().toISOString(),
    reverted: false,
  };
  commit([...loadJournal(), full]);
  return full;
}

export function markJournalReverted(id: string): void {
  commit(loadJournal().map((e) => (e.id === id ? { ...e, reverted: true } : e)));
}

export function clearJournal(bookId: string | null): void {
  commit(loadJournal().filter((e) => e.bookId !== bookId));
}

/** Affichage compact de paroles : « Glo- ri- a_ · · men. ». */
export function showLyrics(l: Array<string | null>): string {
  return l.map((s) => s ?? "·").join(" ");
}
