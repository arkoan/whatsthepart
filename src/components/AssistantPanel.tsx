import { useEffect, useRef, useState } from "react";
import { Brain, Eye, RotateCcw, X } from "lucide-react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type { ClaudeDesktopStatus } from "../types/choral";
import { loadJournal, showLyrics, subscribeJournal, type LyricChange } from "../assistant/journal";
import { revertChange, type AssistantHost } from "../assistant/tools";

export interface AssistantPanelProps {
  open: boolean;
  adapter: PlatformAdapter;
  host: AssistantHost;
  onClose: () => void;
  /** Ouvre les Préférences (raccordement à Claude Desktop). */
  onOpenPreferences: () => void;
}

const dateFormat = new Intl.DateTimeFormat("fr-FR", { dateStyle: "short", timeStyle: "short" });

/** Panneau du bouton cerveau : accès à Claude et journal des corrections de paroles. */
export function AssistantPanel({ open, adapter, host, onClose, onOpenPreferences }: AssistantPanelProps) {
  const [entries, setEntries] = useState<LyricChange[]>([]);
  const [status, setStatus] = useState<ClaudeDesktopStatus | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    const refresh = () => setEntries(loadJournal().filter((e) => e.bookId === host.activeBookId).reverse());
    refresh();
    setError(null);
    void adapter.claudeDesktopStatus().then(setStatus).catch(() => setStatus(null));
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onCloseRef.current();
    window.addEventListener("keydown", onKey);
    const unsubscribe = subscribeJournal(refresh);
    return () => {
      unsubscribe();
      window.removeEventListener("keydown", onKey);
    };
  }, [open, adapter, host.activeBookId]);

  if (!open) return null;

  const book = host.books.find((b) => b.book_id === host.activeBookId);
  const itemOf = (e: LyricChange) => book?.items.find((i) => i.file_path === e.filePath || i.score_id === e.scoreId);
  const isDisplayed = (e: LyricChange) => host.current?.filePath === e.filePath;

  const run = async (id: string, action: () => Promise<unknown>) => {
    setBusyId(id);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="assistant-panel-title"
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <div className="modal-card assistant-panel">
        <div className="modal-header">
          <div className="modal-title-group">
            <Brain size={18} />
            <h2 id="assistant-panel-title">Assistant Claude</h2>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Fermer">
            <X size={16} />
          </button>
        </div>

        <div className="assistant-panel-body">
          <div className="assistant-panel-connect">
            {status?.connected ? (
              <>
                <p>
                  Demandez à Claude, dans Claude Desktop, de corriger les paroles d'un morceau ou de tout le Book,
                  de poser les repères ou de vous faire répéter un passage.
                </p>
                <button type="button" className="primary-btn" onClick={() => void adapter.claudeDesktopOpen()}>
                  <Brain size={14} />
                  <span>Ouvrir Claude</span>
                </button>
              </>
            ) : (
              <>
                <p>Raccordez What's The Part! à Claude Desktop pour que Claude travaille sur vos partitions.</p>
                <button type="button" className="primary-btn" onClick={onOpenPreferences}>
                  <span>Raccorder à Claude…</span>
                </button>
              </>
            )}
          </div>

          <h3 className="assistant-panel-subtitle">
            Corrections de Claude{book ? ` — ${book.title}` : ""}
          </h3>
          {error && <p className="assistant-panel-error">{error}</p>}
          {entries.length === 0 ? (
            <p className="assistant-panel-empty">Aucune correction pour ce Book.</p>
          ) : (
            <ul className="assistant-journal">
              {entries.map((e) => {
                const item = itemOf(e);
                return (
                  <li key={e.id} className={e.reverted ? "reverted" : undefined}>
                    <div className="assistant-journal-head">
                      <strong>{e.scoreTitle}</strong>
                      <span>
                        {e.partLabel} · mesure {e.measure} · {dateFormat.format(new Date(e.at))}
                      </span>
                    </div>
                    <div className="assistant-journal-diff">
                      <span className="before">{showLyrics(e.before)}</span>
                      <span aria-hidden="true">→</span>
                      <span className="after">{showLyrics(e.after)}</span>
                    </div>
                    <div className="assistant-journal-actions">
                      {e.reverted ? (
                        <span className="assistant-journal-tag">Rétablie</span>
                      ) : (
                        <>
                          {item && host.activeBookId && (
                            <button
                              type="button"
                              className="secondary-btn"
                              disabled={busyId !== null}
                              onClick={() => void run(e.id, () => host.openScore(host.activeBookId!, item, e.measure))}
                            >
                              <Eye size={14} />
                              <span>Afficher</span>
                            </button>
                          )}
                          <button
                            type="button"
                            className="secondary-btn"
                            disabled={busyId !== null || !isDisplayed(e)}
                            title={isDisplayed(e) ? undefined : "Affichez d'abord ce morceau."}
                            onClick={() => void run(e.id, () => revertChange(host, e.id))}
                          >
                            <RotateCcw size={14} />
                            <span>Rétablir</span>
                          </button>
                        </>
                      )}
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </div>
    </div>
  );
}
