import { FileWarning, Save, Undo2 } from "lucide-react";

export type DiskNewerChoice = "discard" | "save-as";

interface DiskNewerModalProps {
  /** Titre du Book dont le fichier a changé sur le disque. */
  title: string;
  fileName: string;
  onChoice: (choice: DiskNewerChoice) => void;
}

/**
 * Le fichier du Book a été modifié ailleurs (autre ordinateur, dossier partagé…) alors que des
 * modifications sont en cours ici : on ne recharge pas sans l'accord du musicien.
 */
export function DiskNewerModal({ title, fileName, onChoice }: DiskNewerModalProps) {
  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="disk-newer-title">
      <div className="modal-panel app-update-modal">
        <div className="modal-header">
          <div className="modal-title-group">
            <FileWarning size={16} />
            <h2 id="disk-newer-title">Version plus récente sur le disque</h2>
          </div>
        </div>
        <div className="modal-body">
          <p>
            Le fichier <strong>{fileName}</strong> du Book <strong>« {title} »</strong> a été modifié
            ailleurs depuis son ouverture : il est plus récent que la version ouverte ici, qui a des
            modifications non enregistrées.
          </p>
          <p className="muted-hint">
            « Abandonner mes modifications » charge la version du disque. « Enregistrer ma version
            sous… » garde ton travail dans un autre fichier ; celui du disque n'est pas touché.
          </p>
        </div>
        <div className="modal-footer">
          <button type="button" className="secondary-btn" onClick={() => onChoice("discard")}>
            <Undo2 size={14} />
            <span>Abandonner mes modifications</span>
          </button>
          <button type="button" className="primary-btn" autoFocus onClick={() => onChoice("save-as")}>
            <Save size={14} />
            <span>Enregistrer ma version sous…</span>
          </button>
        </div>
      </div>
    </div>
  );
}
