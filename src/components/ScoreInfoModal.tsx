import { useEffect, useState } from "react";
import { Check, Music, X } from "lucide-react";
import type { BookItem } from "../types/choral";

export interface ScoreInfoValues {
  custom_label: string;
  note: string | null;
}

export interface ScoreInfoModalProps {
  /** Morceau édité (`null` : fenêtre fermée). */
  item: BookItem | null;
  onClose: () => void;
  onSave: (values: ScoreInfoValues) => Promise<void> | void;
}

/** Informations d'un morceau du Book : titre affiché et note de répétition. */
export function ScoreInfoModal({ item, onClose, onSave }: ScoreInfoModalProps) {
  const [title, setTitle] = useState("");
  const [note, setNote] = useState("");
  const [isSaving, setIsSaving] = useState(false);

  useEffect(() => {
    if (!item) return;
    setTitle(item.custom_label ?? item.score_id);
    setNote(item.note ?? "");
  }, [item]);

  useEffect(() => {
    if (!item) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [item, onClose]);

  if (!item) return null;
  const trimmedTitle = title.trim();

  const handleSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!trimmedTitle || isSaving) return;
    setIsSaving(true);
    try {
      await onSave({ custom_label: trimmedTitle, note: note.trim() || null });
      onClose();
    } finally {
      setIsSaving(false);
    }
  };

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="score-info-title"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal-card book-properties-modal">
        <div className="modal-header">
          <div className="modal-title-group">
            <Music size={17} />
            <h2 id="score-info-title">Informations du morceau</h2>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Fermer">
            <X size={16} />
          </button>
        </div>

        <form className="book-props-form" onSubmit={(e) => void handleSubmit(e)}>
          <div className="book-props-body">
            <label className="book-props-field">
              <span>Titre *</span>
              <input
                type="text"
                required
                autoFocus
                value={title}
                onChange={(e) => setTitle(e.target.value)}
              />
            </label>
            <label className="book-props-field">
              <span>Note de répétition</span>
              <textarea
                rows={3}
                placeholder="Ex. Attention à l'entrée des altos mesure 17, respirer avant le refrain…"
                value={note}
                onChange={(e) => setNote(e.target.value)}
              />
            </label>
          </div>
          <div className="modal-footer book-props-footer">
            <div />
            <div className="book-props-actions">
              <button type="button" className="secondary-btn" onClick={onClose}>
                Annuler
              </button>
              <button type="submit" className="primary-btn" disabled={!trimmedTitle || isSaving}>
                <Check size={14} />
                <span>Enregistrer</span>
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
}
