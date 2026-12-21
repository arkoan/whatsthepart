import { useMemo, useState, type ReactNode } from "react";
import {
  ArrowDown,
  ArrowUp,
  BookOpen,
  Download,
  Lock,
  PanelLeftClose,
  Plus,
  Search,
  Settings2,
  Trash2,
  Upload,
} from "lucide-react";
import type { BookItem, BookPayload } from "../types/choral";
import { WhatsThePartLogo } from "./WhatsThePartLogo";

export interface BookSidebarProps {
  isOpen: boolean;
  books: BookPayload[];
  activeBookId: string | null;
  activeScoreId: string | null;
  keepMyVoice: boolean;
  preferredVoiceLabel: string | null;
  mixerSlot?: ReactNode;
  onClose: () => void;
  onSelectBook: (bookId: string) => void;
  onSelectItem: (item: BookItem) => void;
  onCreateBook: (title: string) => void;
  onOpenBookProperties: () => void;
  onOpenAppPreferences: () => void;
  onReorderItem: (bookId: string, index: number, direction: -1 | 1) => void;
  onRemoveItem: (bookId: string, scoreId: string) => void;
  onExportBook: (bookId: string) => void;
  onImportBookNative?: () => void;
  onImportChoralbookFile?: (file: File) => void;
  onToggleKeepMyVoice: (enabled: boolean) => void;
}

export function BookSidebar({
  isOpen,
  books,
  activeBookId,
  activeScoreId,
  keepMyVoice,
  preferredVoiceLabel,
  mixerSlot,
  onClose,
  onSelectBook,
  onSelectItem,
  onCreateBook,
  onOpenBookProperties,
  onOpenAppPreferences,
  onReorderItem,
  onRemoveItem,
  onExportBook,
  onImportBookNative,
  onImportChoralbookFile,
  onToggleKeepMyVoice,
}: BookSidebarProps) {
  const [filterQuery, setFilterQuery] = useState("");
  const [isCreating, setIsCreating] = useState(false);
  const [newBookTitle, setNewBookTitle] = useState("");

  const activeBook = useMemo(
    () => books.find((b) => b.book_id === activeBookId) ?? books[0] ?? null,
    [books, activeBookId],
  );

  const filteredItems = useMemo(() => {
    if (!activeBook) return [];
    const sorted = [...activeBook.items].sort((a, b) => a.order - b.order);
    const q = filterQuery.trim().toLowerCase();
    if (!q) return sorted;
    return sorted.filter((item) => {
      const label = (item.custom_label ?? item.score_id).toLowerCase();
      const note = (item.note ?? "").toLowerCase();
      return label.includes(q) || note.includes(q);
    });
  }, [activeBook, filterQuery]);

  if (!isOpen) {
    return null;
  }

  const handleCreateSubmit = (event: React.FormEvent) => {
    event.preventDefault();
    const trimmed = newBookTitle.trim();
    if (!trimmed) return;
    onCreateBook(trimmed);
    setNewBookTitle("");
    setIsCreating(false);
  };

  return (
    <aside
      className="book-sidebar"
      aria-label="Panneau latéral Mixeur et Books"
    >
      <div className="sidebar-header">
        <WhatsThePartLogo />
        <div className="sidebar-header-actions">
          <button
            type="button"
            className="icon-btn"
            onClick={onOpenAppPreferences}
            title="Préférences de l'application (pupitre par défaut…)"
            aria-label="Préférences de l'application"
          >
            <Settings2 size={14} />
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            title="Replier le panneau latéral"
            aria-label="Replier le panneau latéral"
          >
            <PanelLeftClose size={15} />
          </button>
        </div>
      </div>

      {/* Mixeur compact de pupitres empilé au-dessus des morceaux */}
      {mixerSlot}

      <div className="sidebar-books-section">
        <div className="sidebar-section-heading">
          <BookOpen size={13} />
          <span>Répertoire</span>
        </div>

        <div className="sidebar-book-selector">
          <select
            aria-label="Sélectionner un Book"
            value={activeBook?.book_id ?? ""}
            onChange={(e) => onSelectBook(e.target.value)}
          >
            {books.map((book) => (
              <option key={book.book_id} value={book.book_id}>
                {book.title} ({book.items.length})
              </option>
            ))}
          </select>
          <button
            type="button"
            className="icon-btn"
            disabled={!activeBook}
            onClick={onOpenBookProperties}
            title="Propriétés du Book (nom, chorale, notes…)"
            aria-label="Propriétés du Book"
          >
            <Settings2 size={13} />
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={() => setIsCreating((prev) => !prev)}
            title="Nouveau Book"
            aria-label="Créer un nouveau Book"
          >
            <Plus size={14} />
          </button>
        </div>

        {activeBook && (activeBook.choir_name || activeBook.season) && (
          <div className="sidebar-book-subtitle" title={activeBook.description ?? undefined}>
            {[activeBook.choir_name, activeBook.season]
              .filter(Boolean)
              .join(" · ")}
          </div>
        )}

        {isCreating && (
          <form className="sidebar-create-form" onSubmit={handleCreateSubmit}>
            <input
              type="text"
              placeholder="Ex. Concert d'été…"
              value={newBookTitle}
              onChange={(e) => setNewBookTitle(e.target.value)}
              autoFocus
            />
            <button type="submit" className="btn-primary-sm">
              OK
            </button>
          </form>
        )}

        <div className="sidebar-search">
          <Search size={12} />
          <input
            type="search"
            placeholder="Filtrer les morceaux…"
            value={filterQuery}
            onChange={(e) => setFilterQuery(e.target.value)}
          />
        </div>

        <div className="keep-voice-row">
          <label className="keep-voice-toggle">
            <input
              type="checkbox"
              checked={keepMyVoice}
              onChange={(e) => onToggleKeepMyVoice(e.target.checked)}
            />
            <Lock size={12} />
            <span>
              Mon pupitre
              {preferredVoiceLabel ? (
                <strong> ({preferredVoiceLabel})</strong>
              ) : (
                <span className="muted-inline"> (aucun)</span>
              )}
            </span>
          </label>
          <button
            type="button"
            className="keep-voice-edit-btn"
            onClick={onOpenAppPreferences}
            title="Choisir votre pupitre par défaut dans les préférences de l'application"
          >
            Choisir
          </button>
        </div>

        <div className="sidebar-items">
          {!activeBook || filteredItems.length === 0 ? (
            <p className="sidebar-empty">
              {activeBook
                ? activeBook.items.length === 0
                  ? "Ce Book est vide : importez un PDF ou ouvrez une partition pour l'ajouter."
                  : "Aucun morceau ne correspond au filtre."
                : "Créez votre premier Book."}
            </p>
          ) : (
            filteredItems.map((item, idx) => {
              const isActive = item.score_id === activeScoreId;
              return (
                <div
                  key={item.score_id}
                  className={`book-item-card ${isActive ? "active" : ""}`}
                >
                  <button
                    type="button"
                    className="book-item-main"
                    onClick={() => onSelectItem(item)}
                  >
                    <div className="book-item-head">
                      <span className="book-item-index">{idx + 1}.</span>
                      <span className="book-item-title">
                        {item.custom_label || item.score_id}
                      </span>
                    </div>
                    {(item.override_bpm || item.override_transposition) && (
                      <div className="book-item-meta">
                        {item.override_bpm ? (
                          <span className="meta-pill">♩={item.override_bpm}</span>
                        ) : null}
                        {item.override_transposition ? (
                          <span className="meta-pill">
                            {item.override_transposition > 0
                              ? `+${item.override_transposition}`
                              : item.override_transposition}{" "}
                            dt
                          </span>
                        ) : null}
                      </div>
                    )}
                    {item.note ? (
                      <p className="book-item-note">{item.note}</p>
                    ) : null}
                  </button>

                  <div className="book-item-actions">
                    <button
                      type="button"
                      className="icon-btn-xs"
                      disabled={idx === 0 || filterQuery.length > 0}
                      onClick={() =>
                        onReorderItem(activeBook.book_id, idx, -1)
                      }
                      title="Monter"
                      aria-label="Monter le morceau"
                    >
                      <ArrowUp size={11} />
                    </button>
                    <button
                      type="button"
                      className="icon-btn-xs"
                      disabled={
                        idx === filteredItems.length - 1 ||
                        filterQuery.length > 0
                      }
                      onClick={() =>
                        onReorderItem(activeBook.book_id, idx, 1)
                      }
                      title="Descendre"
                      aria-label="Descendre le morceau"
                    >
                      <ArrowDown size={11} />
                    </button>
                    <button
                      type="button"
                      className="icon-btn-xs danger"
                      onClick={() =>
                        onRemoveItem(activeBook.book_id, item.score_id)
                      }
                      title="Retirer du Book"
                      aria-label="Retirer du Book"
                    >
                      <Trash2 size={11} />
                    </button>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </div>

      <div className="sidebar-footer">
        {activeBook && (
          <button
            type="button"
            className="btn-secondary-sm"
            onClick={() => onExportBook(activeBook.book_id)}
          >
            <Download size={12} />
            Exporter le Book
          </button>
        )}

        {onImportBookNative && (
          <button
            type="button"
            className="btn-secondary-sm"
            onClick={onImportBookNative}
          >
            <Upload size={12} />
            Importer un Book
          </button>
        )}

        {onImportChoralbookFile && (
          <label className="btn-secondary-sm file-upload-btn">
            <Upload size={12} />
            Importer un Book
            <input
              type="file"
              accept=".choralbook,.zip"
              hidden
              onChange={(event) => {
                const file = event.target.files?.[0];
                if (file) {
                  onImportChoralbookFile(file);
                  event.target.value = "";
                }
              }}
            />
          </label>
        )}
      </div>
    </aside>
  );
}
