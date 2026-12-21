import { useEffect, useState } from "react";
import { open as openNativeDialog } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  FileScan,
  HelpCircle,
  Sparkles,
  X,
} from "lucide-react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type {
  OmrHardwareMode,
  OmrImportResult,
  OmrModelDownloadEvent,
  OmrModelProfile,
  OmrProgressEvent,
  OmrStatus,
} from "../types/choral";

const QUALITY_OPTIONS: {
  id: OmrModelProfile;
  label: string;
  tooltip: string;
}[] = [
  {
    id: "compact",
    label: "Rapide",
    tooltip:
      "Analyse plus légère et rapide, adaptée aux appareils modestes ou partitions très simples.",
  },
  {
    id: "balanced",
    label: "Standard",
    tooltip:
      "Meilleur équilibre entre rapidité et précision pour la majorité des partitions chorales.",
  },
  {
    id: "high_precision",
    label: "Haute précision",
    tooltip:
      "Lecture plus fine pour les petites notes, altérations serrées ou scans très denses.",
  },
];

const SPEED_OPTIONS: {
  id: OmrHardwareMode;
  label: string;
  tooltip: string;
}[] = [
  {
    id: "eco",
    label: "Éco",
    tooltip: "Limite la sollicitation du processeur et de la batterie.",
  },
  {
    id: "auto",
    label: "Auto",
    tooltip: "Adapte automatiquement la vitesse aux capacités de votre appareil.",
  },
  {
    id: "performance",
    label: "Rapide",
    tooltip: "Utilise davantage de cœurs pour réduire le temps d'import.",
  },
];

export interface PdfImportModalProps {
  isOpen: boolean;
  adapter: PlatformAdapter;
  onClose: () => void;
  onOpenImportedScore: (result: OmrImportResult) => void;
}

export function PdfImportModal({
  isOpen,
  adapter,
  onClose,
  onOpenImportedScore,
}: PdfImportModalProps) {
  const [status, setStatus] = useState<OmrStatus | null>(null);
  const [isUpdatingSettings, setIsUpdatingSettings] = useState(false);
  const [isDownloadingModels, setIsDownloadingModels] = useState(false);
  const [downloadProgress, setDownloadProgress] =
    useState<OmrModelDownloadEvent | null>(null);
  const [isScanning, setIsScanning] = useState(false);
  const [progress, setProgress] = useState<OmrProgressEvent | null>(null);
  const [result, setResult] = useState<OmrImportResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!isOpen) return;
    setError(null);
    void adapter
      .omrGetStatus()
      .then(setStatus)
      .catch((err) => {
        setError(err instanceof Error ? err.message : String(err));
      });
  }, [adapter, isOpen]);

  useEffect(() => {
    if (!isOpen) return;
    let unlistenScan: (() => void) | null = null;
    let unlistenDownload: (() => void) | null = null;

    void adapter
      .onOmrProgress((evt) => {
        setProgress(evt);
      })
      .then((fn) => {
        unlistenScan = fn;
      });

    void adapter
      .onOmrModelDownload((evt) => {
        setDownloadProgress(evt);
      })
      .then((fn) => {
        unlistenDownload = fn;
      });

    return () => {
      unlistenScan?.();
      unlistenDownload?.();
    };
  }, [adapter, isOpen]);

  if (!isOpen) return null;

  const isBusy = isScanning || isDownloadingModels || isUpdatingSettings;

  const handleUpdateSettings = async (
    nextProfile: OmrModelProfile,
    nextHardwareMode: OmrHardwareMode,
    nextCurvedScanMode = status?.settings.curved_scan_mode ?? false,
  ) => {
    setError(null);
    setIsUpdatingSettings(true);
    try {
      const updated = await adapter.omrSetSettings(
        nextProfile,
        nextHardwareMode,
        nextCurvedScanMode,
      );
      setStatus(updated);
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Impossible d'enregistrer les réglages d'import.",
      );
    } finally {
      setIsUpdatingSettings(false);
    }
  };

  const handleDownloadModels = async () => {
    setError(null);
    setDownloadProgress(null);
    setIsDownloadingModels(true);
    try {
      const updated = await adapter.omrDownloadModels();
      setStatus(updated);
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Échec du téléchargement du module de lecture.",
      );
    } finally {
      setIsDownloadingModels(false);
    }
  };

  const handleSelectAndScanPdf = async () => {
    setError(null);
    setResult(null);
    setProgress(null);

    try {
      const selected = await openNativeDialog({
        multiple: false,
        filters: [{ name: "Partitions PDF", extensions: ["pdf"] }],
      });
      if (!selected || Array.isArray(selected)) return;

      setIsScanning(true);
      const importResult = await adapter.importPdf(selected);
      setResult(importResult);
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Échec de l'importation du PDF.",
      );
    } finally {
      setIsScanning(false);
    }
  };

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="pdf-import-title"
      onMouseDown={(e) => {
        if (!isBusy && e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal-panel pdf-import-compact-panel">
        <div className="modal-header">
          <div className="sidebar-title-row">
            <FileScan size={17} />
            <h2 id="pdf-import-title">Importer une partition PDF</h2>
            <span
              className="info-tip-icon"
              title="Convertit automatiquement un PDF de partition (imprimé ou scanné) en partition interactive jouable, 100 % hors ligne sur votre appareil."
            >
              <HelpCircle size={14} />
            </span>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            disabled={isBusy}
            aria-label="Fermer"
          >
            <X size={16} />
          </button>
        </div>

        <div className="modal-body pdf-import-compact-body">
          {!adapter.capabilities.supportsLocalOmr ? (
            <div className="omr-warning-box">
              <AlertTriangle size={16} />
              <span>
                L&apos;import de partitions PDF nécessite l&apos;application
                installée sur ordinateur ou mobile. En version navigateur,
                ouvrez directement une partition déjà convertie ou un Book.
              </span>
            </div>
          ) : (
            <>
              {status && (
                <div className="pdf-compact-settings">
                  {/* Qualité d'analyse */}
                  <div className="pdf-setting-row">
                    <div className="pdf-setting-label">
                      <span>Qualité de lecture</span>
                      <span
                        className="info-tip-icon"
                        title="Choisit la finesse de lecture des notes et altérations. Standard convient à la plupart des partitions ; Haute précision aide sur les scans denses ou petites notes."
                      >
                        <HelpCircle size={13} />
                      </span>
                    </div>
                    <div
                      className="omr-mode-switch compact"
                      role="radiogroup"
                      aria-label="Qualité de lecture"
                    >
                      {QUALITY_OPTIONS.map((opt) => {
                        const active = status.settings.model_profile === opt.id;
                        const recommended =
                          status.hardware.recommended_profile === opt.id;
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            disabled={isBusy}
                            title={opt.tooltip}
                            className={`omr-mode-btn ${active ? "active" : ""}`}
                            onClick={() =>
                              void handleUpdateSettings(
                                opt.id,
                                status.settings.hardware_mode,
                              )
                            }
                          >
                            {recommended && <Sparkles size={10} />}
                            <span>{opt.label}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  {/* Vitesse / consommation */}
                  <div className="pdf-setting-row">
                    <div className="pdf-setting-label">
                      <span>Vitesse</span>
                      <span
                        className="info-tip-icon"
                        title={`Ajuste le nombre de calculs simultanés sur votre appareil (${status.hardware.cpu_cores} cœurs, ${status.hardware.total_ram_gb} Go de mémoire).`}
                      >
                        <HelpCircle size={13} />
                      </span>
                    </div>
                    <div
                      className="omr-mode-switch compact"
                      role="radiogroup"
                      aria-label="Vitesse d'analyse"
                    >
                      {SPEED_OPTIONS.map((opt) => {
                        const active = status.settings.hardware_mode === opt.id;
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            disabled={isBusy}
                            title={opt.tooltip}
                            className={`omr-mode-btn ${active ? "active" : ""}`}
                            onClick={() =>
                              void handleUpdateSettings(
                                status.settings.model_profile,
                                opt.id,
                              )
                            }
                          >
                            {opt.label}
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  {/* Option photo / scan gondolé */}
                  <label
                    className={`omr-toggle-card compact ${status.settings.curved_scan_mode ? "active" : ""}`}
                    title="Active le redressement des portées courbées et la correction des ombres pour les photos de livrets ou scans gondolés. Laissez décoché pour les PDF numériques propres."
                  >
                    <input
                      type="checkbox"
                      checked={status.settings.curved_scan_mode}
                      disabled={isBusy}
                      onChange={(e) =>
                        void handleUpdateSettings(
                          status.settings.model_profile,
                          status.settings.hardware_mode,
                          e.target.checked,
                        )
                      }
                    />
                    <span className="pdf-toggle-label">
                      Scan photo / page gondolée (redressement parabolique)
                    </span>
                    <span
                      className="info-tip-icon"
                      title="Active le redressement des portées courbées et l'homogénéisation de l'éclairage sur les photos de partitions papier. Laissez désactivé pour les PDF propres."
                    >
                      <HelpCircle size={13} />
                    </span>
                  </label>

                  {/* Statut discret du moteur hors ligne */}
                  <div className="pdf-engine-inline-status">
                    {status.local_models_ready ? (
                      <span
                        className="model-pill ready"
                        title={`Lecture hors ligne prête (${status.hardware.planned_workers} calculs en parallèle)`}
                      >
                        <CheckCircle2 size={12} />
                        Moteur de lecture prêt (hors ligne)
                      </span>
                    ) : (
                      <span
                        className="model-pill missing"
                        title="Un téléchargement unique (~100 Mo) est requis pour lire les notes hors ligne."
                      >
                        <AlertTriangle size={12} />
                        Module de lecture non installé
                      </span>
                    )}
                    {status.local_models_ready && (
                      <span
                        className={`model-pill ${status.lyrics_reader_ready ? "ready" : "missing"}`}
                        title="Lit les paroles des partitions scannées (photos, scans). Les PDF exportés par un logiciel de gravure n'en ont pas besoin."
                      >
                        {status.lyrics_reader_ready ? <CheckCircle2 size={12} /> : <AlertTriangle size={12} />}
                        {status.lyrics_reader_ready
                          ? "Paroles des scans : prêt"
                          : "Paroles des scans : non installé"}
                      </span>
                    )}
                  </div>
                </div>
              )}

              <div className="omr-actions-row">
                {status && !status.local_models_ready && (
                  <button
                    type="button"
                    className="btn-chord"
                    disabled={isBusy}
                    onClick={() => void handleDownloadModels()}
                  >
                    <Download size={15} />
                    {isDownloadingModels
                      ? "Téléchargement…"
                      : "Installer le module de lecture (~108 Mo)"}
                  </button>
                )}
                {status && status.local_models_ready && !status.lyrics_reader_ready && (
                  <button
                    type="button"
                    className="btn-chord"
                    disabled={isBusy}
                    onClick={() => void handleDownloadModels()}
                    title="Téléchargement unique, vérifié, puis 100 % hors ligne"
                  >
                    <Download size={15} />
                    {isDownloadingModels
                      ? "Téléchargement…"
                      : "Lire les paroles des scans (8 Mo)"}
                  </button>
                )}

                <button
                  type="button"
                  className="btn-transport-primary"
                  disabled={isBusy}
                  onClick={() => void handleSelectAndScanPdf()}
                >
                  <FileScan size={15} />
                  {isScanning
                    ? "Analyse en cours…"
                    : "Choisir un fichier PDF…"}
                </button>
              </div>

              {downloadProgress && isDownloadingModels && (
                <div className="omr-progress-box">
                  <div className="omr-progress-meta">
                    <span>Téléchargement du module de lecture…</span>
                    <strong>{downloadProgress.percent} %</strong>
                  </div>
                  <div className="progress-track">
                    <div
                      className="progress-fill"
                      style={{ width: `${downloadProgress.percent}%` }}
                    />
                  </div>
                </div>
              )}

              {progress && isScanning && (
                <div className="omr-progress-box">
                  <div className="omr-progress-meta">
                    <span>
                      Page {progress.page}/{progress.total_pages} — Lecture de
                      la partition…
                    </span>
                    <strong>{progress.percent} %</strong>
                  </div>
                  <div className="progress-track">
                    <div
                      className="progress-fill"
                      style={{ width: `${progress.percent}%` }}
                    />
                  </div>
                </div>
              )}

              {error && (
                <div className="omr-warning-box error">
                  <AlertTriangle size={15} />
                  <span>{error}</span>
                </div>
              )}

              {result && (
                <div className="omr-result-box">
                  <div className="omr-result-summary">
                    <strong>{result.summary.title}</strong>
                    <div className="omr-result-pills">
                      <span className="meta-pill">
                        {result.page_count} page(s)
                      </span>
                      <span className="meta-pill">
                        {result.detected_voices} voix
                      </span>
                      <span className="meta-pill">
                        {result.total_staves} portées
                      </span>
                      {typeof result.elapsed_ms === "number" &&
                        result.elapsed_ms > 0 && (
                          <span className="meta-pill accent">
                            {(result.elapsed_ms / 1000).toFixed(1)} s
                          </span>
                        )}
                    </div>
                  </div>

                  {result.lyrics?.message && (
                    <div
                      className={`omr-lyrics-note ${result.lyrics.status === "imported" ? "ok" : "info"}`}
                      role="status"
                    >
                      <span>{result.lyrics.message}</span>
                    </div>
                  )}

                  {result.warnings.map((w, idx) => (
                    <div key={idx} className="omr-warning-box">
                      <AlertTriangle size={14} />
                      <span>{w}</span>
                    </div>
                  ))}

                  <div className="omr-actions-row">
                    <button
                      type="button"
                      className="btn-transport-primary"
                      onClick={() => {
                        onOpenImportedScore(result);
                        onClose();
                      }}
                    >
                      Ouvrir la partition
                    </button>
                  </div>
                </div>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
