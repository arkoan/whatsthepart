import { useEffect, useState } from "react";
import { BookOpen, Check, Download, X } from "lucide-react";
import type { BookPayload } from "../types/choral";

export interface BookPropertiesValues {
  title: string;
  choir_name: string | null;
  season: string | null;
  description: string | null;
}

export interface BookPropertiesModalProps {
  mode: "edit" | "create" | null;
  book: BookPayload | null;
  onClose: () => void;
  onSave: (values: BookPropertiesValues) => Promise<void> | void;
  onExportBook?: (bookId: string) => void;
}

export function BookPropertiesModal({
  mode,
  book,
  onClose,
  onSave,
  onExportBook,
}: BookPropertiesModalProps) {
  const [title, setTitle] = useState("");
  const [choirName, setChoirName] = useState("");
  const [season, setSeason] = useState("");
  const [description, setDescription] = useState("");
  const [isSaving, setIsSaving] = useState(false);

  useEffect(() => {
    if (!mode) return;
    if (mode === "edit" && book) {
      setTitle(book.title ?? "");
      setChoirName(book.choir_name ?? "");
      setSeason(book.season ?? "");
      setDescription(book.description ?? "");
    } else {
      setTitle("");
      setChoirName("");
      setSeason("");
      setDescription("");
    }
  }, [mode, book]);

  useEffect(() => {
    if (!mode) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [mode, onClose]);

  if (!mode) return null;

  const isEdit = mode === "edit" && book !== null;
  const trimmedTitle = title.trim();

  const handleSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!trimmedTitle || isSaving) return;
    setIsSaving(true);
    try {
      await onSave({
        title: trimmedTitle,
        choir_name: choirName.trim() || null,
        season: season.trim() || null,
        description: description.trim() || null,
      });
      onClose();
    } finally {
      setIsSaving(false);
    }
  };

  const formattedUpdatedAt = book?.updated_at
    ? new Date(book.updated_at).toLocaleString("fr-FR", {
        dateStyle: "medium",
        timeStyle: "short",
      })
    : null;

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="book-properties-title"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal-card book-properties-modal">
        <div className="modal-header">
          <div className="modal-title-group">
            <BookOpen size={17} />
            <h2 id="book-properties-title">
              {isEdit ? "Propriétés du Book" : "Nouveau Book"}
            </h2>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Fermer"
          >
            <X size={16} />
          </button>
        </div>

        <form className="book-props-form" onSubmit={(e) => void handleSubmit(e)}>
          <div className="book-props-body">
            <label className="book-props-field">
              <span>Nom du Book *</span>
              <input
                type="text"
                required
                autoFocus
                placeholder="Ex. Concert de printemps 2026"
                value={title}
                onChange={(e) => setTitle(e.target.value)}
              />
            </label>

            <div className="book-props-row">
              <label className="book-props-field">
                <span>Chorale / Ensemble</span>
                <input
                  type="text"
                  placeholder="Ex. What the Pop ! — Séné"
                  value={choirName}
                  onChange={(e) => setChoirName(e.target.value)}
                />
              </label>

              <label className="book-props-field">
                <span>Saison / Événement</span>
                <input
                  type="text"
                  placeholder="Ex. Saison 2025–2026"
                  value={season}
                  onChange={(e) => setSeason(e.target.value)}
                />
              </label>
            </div>

            <label className="book-props-field">
              <span>Description & notes de répétition</span>
              <textarea
                rows={3}
                placeholder="Ordre du programme, remarques de direction, tonalités…"
                value={description}
                onChange={(e) => setDescription(e.target.value)}
              />
            </label>

            {isEdit && book && (
              <div className="book-props-summary">
                <span>
                  <strong>{book.items.length}</strong>{" "}
                  {book.items.length > 1 ? "morceaux" : "morceau"}
                </span>
                {formattedUpdatedAt && (
                  <span>Modifié le {formattedUpdatedAt}</span>
                )}
              </div>
            )}
          </div>

          <div className="modal-footer book-props-footer">
            <div>
              {isEdit && book && onExportBook && (
                <button
                  type="button"
                  className="btn-secondary-sm"
                  onClick={() => onExportBook(book.book_id)}
                >
                  <Download size={13} />
                  <span>Exporter .choralbook</span>
                </button>
              )}
            </div>

            <div className="book-props-actions">
              <button
                type="button"
                className="secondary-btn"
                onClick={onClose}
              >
                Annuler
              </button>
              <button
                type="submit"
                className="primary-btn"
                disabled={!trimmedTitle || isSaving}
              >
                <Check size={14} />
                <span>{isEdit ? "Enregistrer" : "Créer le Book"}</span>
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
}
