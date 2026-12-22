import { useEffect, useState } from "react";
import { Download, Loader2, RefreshCw, X } from "lucide-react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type { AppUpdateInfo, AppUpdateProgress } from "../types/choral";

/**
 * Nouvelle version de l'application disponible : nouveautés, puis téléchargement et installation
 * (l'application redémarre d'elle-même sur la nouvelle version).
 */
export interface AppUpdateModalProps {
  adapter: PlatformAdapter;
  update: AppUpdateInfo;
  onClose: () => void;
}

function formatMb(bytes: number): string {
  return `${(bytes / 1_048_576).toFixed(1).replace(".", ",")} Mo`;
}

export function AppUpdateModal({ adapter, update, onClose }: AppUpdateModalProps) {
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<AppUpdateProgress | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let off: (() => void) | null = null;
    void adapter.onAppUpdateProgress(setProgress).then((f) => {
      off = f;
    });
    return () => off?.();
  }, [adapter]);

  const install = async () => {
    setInstalling(true);
    setError(null);
    try {
      await adapter.appUpdateInstall();
    } catch (e) {
      setError(String(e));
      setInstalling(false);
    }
  };

  const pct = progress?.total ? Math.round((progress.downloaded / progress.total) * 100) : null;
  const done = pct !== null && pct >= 100;

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="app-update-title"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !installing) onClose();
      }}
    >
      <div className="modal-panel app-update-modal">
        <div className="modal-header">
          <div className="modal-title-group">
            <RefreshCw size={16} />
            <h2 id="app-update-title">Nouvelle version disponible</h2>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} disabled={installing} aria-label="Fermer">
            <X size={16} />
          </button>
        </div>
        <div className="modal-body">
          <p>
            <strong>What's The Part! {update.version}</strong> est disponible (vous avez la version{" "}
            {update.current_version}).
          </p>
          {update.notes && (
            <div className="app-update-notes">
              <span className="muted-hint">Nouveautés</span>
              <p>{update.notes}</p>
            </div>
          )}
          {installing && (
            <div className="app-update-progress">
              <progress max={100} value={pct ?? undefined} />
              <span className="muted-hint">
                {done
                  ? "Installation… l'application va redémarrer."
                  : progress
                    ? `Téléchargement ${formatMb(progress.downloaded)}${progress.total ? ` / ${formatMb(progress.total)}` : ""}`
                    : "Préparation du téléchargement…"}
              </span>
            </div>
          )}
          {error && <p className="singing-line error">{error}</p>}
          {!installing && (
            <p className="muted-hint">Vos Books, partitions, voix et réglages sont conservés.</p>
          )}
        </div>
        <div className="modal-footer">
          <button type="button" className="secondary-btn" onClick={onClose} disabled={installing}>
            Plus tard
          </button>
          <button type="button" className="primary-btn" onClick={() => void install()} disabled={installing}>
            {installing ? <Loader2 size={14} className="spin" /> : <Download size={14} />}
            <span>Installer et redémarrer</span>
          </button>
        </div>
      </div>
    </div>
  );
}
