import { Save, X } from "lucide-react";

export type UnsavedChoice = "save" | "ignore" | "cancel";

interface UnsavedChangesModalProps {
  /** Titres des Books dont les modifications ne sont pas écrites dans leur fichier. */
  titles: string[];
  onChoice: (choice: UnsavedChoice) => void;
}

/** « Enregistrer les modifications ? » avant de quitter ou de changer de Book. */
export function UnsavedChangesModal({ titles, onChoice }: UnsavedChangesModalProps) {
  const many = titles.length > 1;
  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="unsaved-title"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onChoice("cancel");
      }}
    >
      <div className="modal-panel app-update-modal">
        <div className="modal-header">
          <div className="modal-title-group">
            <Save size={16} />
            <h2 id="unsaved-title">Modifications non enregistrées</h2>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={() => onChoice("cancel")}
            aria-label="Annuler"
          >
            <X size={16} />
          </button>
        </div>
        <div className="modal-body">
          {many ? (
            <>
              <p>Ces Books ont des modifications qui ne sont pas enregistrées :</p>
              <ul>
                {titles.map((t) => (
                  <li key={t}>
                    <strong>{t}</strong>
                  </li>
                ))}
              </ul>
            </>
          ) : (
            <p>
              Le Book <strong>« {titles[0]} »</strong> a des modifications qui ne sont pas
              enregistrées.
            </p>
          )}
          <p className="muted-hint">
            « Ignorer » abandonne ces modifications et revient à la dernière version enregistrée.
          </p>
        </div>
        <div className="modal-footer">
          <button type="button" className="secondary-btn" onClick={() => onChoice("cancel")}>
            Annuler
          </button>
          <button type="button" className="secondary-btn" onClick={() => onChoice("ignore")}>
            Ignorer
          </button>
          <button
            type="button"
            className="primary-btn"
            autoFocus
            onClick={() => onChoice("save")}
          >
            <Save size={14} />
            <span>Enregistrer</span>
          </button>
        </div>
      </div>
    </div>
  );
}
