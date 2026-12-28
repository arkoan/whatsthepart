import { useMemo, useState, type ReactNode } from "react";
import {
  BookOpen,
  Download,
  Lock,
  PanelLeftClose,
  Plus,
  Search,
  Brain,
  Settings2,
  Upload,
} from "lucide-react";
import type { BookItem, BookPayload } from "../types/choral";
import { WhatsThePartLogo } from "./WhatsThePartLogo";
import { BookItemList } from "./BookItemList";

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
  /** Ouvre Claude Desktop (assistant), absent si la plateforme ne le permet pas. */
  onOpenClaude?: () => void;
  /** Déplace un morceau de la position `from` à la position `to` (glisser-déposer). */
  onMoveItem: (bookId: string, from: number, to: number) => void;
  onRemoveItem: (bookId: string, scoreId: string) => void;
  onEditItem: (bookId: string, item: BookItem) => void;
  onToggleLockItem: (bookId: string, scoreId: string) => void;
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
  onOpenClaude,
  onMoveItem,
  onRemoveItem,
  onEditItem,
  onToggleLockItem,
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
          {onOpenClaude && (
            <button
              type="button"
              className="icon-btn"
              onClick={onOpenClaude}
              title="Assistant Claude : corriger la partition avec Claude"
              aria-label="Assistant Claude"
            >
              <Brain size={19} />
            </button>
          )}
          <button
            type="button"
            className="icon-btn"
            onClick={onOpenAppPreferences}
            title="Préférences de l'application (pupitre par défaut…)"
            aria-label="Préférences de l'application"
          >
            <Settings2 size={18} />
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            title="Replier le panneau latéral"
            aria-label="Replier le panneau latéral"
          >
            <PanelLeftClose size={18} />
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
            <Settings2 size={16} />
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={() => setIsCreating((prev) => !prev)}
            title="Nouveau Book"
            aria-label="Créer un nouveau Book"
          >
            <Plus size={17} />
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
            <BookItemList
              items={filteredItems}
              activeScoreId={activeScoreId}
              reorderable={filterQuery.trim().length === 0 && filteredItems.length > 1}
              onSelect={onSelectItem}
              onMove={(from, to) => onMoveItem(activeBook.book_id, from, to)}
              onEdit={(item) => onEditItem(activeBook.book_id, item)}
              onToggleLock={(item) => onToggleLockItem(activeBook.book_id, item.score_id)}
              onRemove={(item) => onRemoveItem(activeBook.book_id, item.score_id)}
            />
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
            Enregistrer sous…
          </button>
        )}

        {onImportBookNative && (
          <button
            type="button"
            className="btn-secondary-sm"
            onClick={onImportBookNative}
          >
            <Upload size={12} />
            Ouvrir un Book…
          </button>
        )}

        {onImportChoralbookFile && (
          <label className="btn-secondary-sm file-upload-btn">
            <Upload size={12} />
            Ouvrir un Book…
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
