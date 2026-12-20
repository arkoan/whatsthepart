import { useEffect, useState } from "react";
import { open as openNativeDialog } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  CheckCircle2,
  Cpu,
  Download,
  FileScan,
  Gauge,
  Server,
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

const HARDWARE_MODE_OPTIONS: {
  id: OmrHardwareMode;
  label: string;
  hint: string;
}[] = [
  { id: "eco", label: "Éco", hint: "Faible RAM & batterie (1-2 workers)" },
  { id: "auto", label: "Auto (adaptatif)", hint: "Équilibre optimal CPU / RAM" },
  {
    id: "performance",
    label: "Performance max",
    hint: "Parallélisme maximal sur tous les cœurs",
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
          : "Impossible d'enregistrer la configuration OMR.",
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
          : "Échec du téléchargement des modèles ONNX.",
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
    >
      <div className="modal-panel">
        <div className="modal-header">
          <div className="sidebar-title-row">
            <FileScan size={18} />
            <h2 id="pdf-import-title">Importer &amp; scanner un PDF</h2>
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

        <div className="modal-body">
          <div className="omr-backend-cards">
            <div className="omr-backend-card active">
              <div className="omr-backend-head">
                <Cpu size={16} />
                <strong>Moteur embarqué 100 % portable</strong>
                <span className="meta-pill">Actif</span>
              </div>
              <p>
                Rastérisation PDF 300 DPI en Rust pur (<code>hayro</code>) +
                inférence Transformer ONNX locale (<code>homr</code> /{" "}
                <code>ort</code>), 100 % hors ligne après installation des poids.
              </p>
            </div>

            <div className="omr-backend-card disabled">
              <div className="omr-backend-head">
                <Server size={16} />
                <strong>Serveur OMR distant (délégation)</strong>
                <span className="meta-pill">Bientôt</span>
              </div>
              <p>
                Architecture prête (<code>RemoteServerOmrBackend</code>) pour
                décharger le calcul OMR des téléphones vers un serveur privé.
              </p>
            </div>
          </div>

          {!adapter.capabilities.supportsLocalOmr ? (
            <div className="omr-warning-box">
              <AlertTriangle size={16} />
              <span>
                L&apos;import PDF local nécessite l&apos;application native
                ChoralReader (macOS, Windows ou Android). En Web PWA, ouvrez un
                fichier <code>.musicxml</code>, <code>.mxl</code>,{" "}
                <code>.choral</code> ou <code>.choralbook</code>.
              </span>
            </div>
          ) : (
            <>
              {status && (
                <>
                  <div className="omr-hardware-banner">
                    <div className="omr-hardware-title">
                      <Gauge size={15} />
                      <strong>Matériel détecté &amp; parallélisme adaptatif</strong>
                    </div>
                    <div className="omr-hardware-pills">
                      <span className="meta-pill">
                        {status.hardware.cpu_cores} cœurs CPU
                      </span>
                      <span className="meta-pill">
                        {status.hardware.total_ram_gb} Go RAM
                      </span>
                      <span className="meta-pill accent">
                        {status.hardware.planned_workers} worker(s) ×{" "}
                        {status.hardware.planned_intra_threads} thread(s)
                      </span>
                      <span className="meta-pill">
                        {status.hardware.execution_provider}
                      </span>
                    </div>
                  </div>

                  {status.available_profiles.length > 0 && (
                    <div className="omr-section">
                      <div className="omr-section-header">
                        <strong>Taille &amp; précision du modèle OMR</strong>
                        <span className="omr-section-hint">
                          Adaptable à la puissance de votre appareil
                        </span>
                      </div>
                      <div className="omr-profile-grid">
                        {status.available_profiles.map((preset) => {
                          const isSelected =
                            status.settings.model_profile === preset.id;
                          return (
                            <button
                              key={preset.id}
                              type="button"
                              disabled={isBusy}
                              className={`omr-profile-card ${isSelected ? "selected" : ""}`}
                              onClick={() =>
                                void handleUpdateSettings(
                                  preset.id,
                                  status.settings.hardware_mode,
                                )
                              }
                            >
                              <div className="omr-profile-head">
                                <strong>{preset.label}</strong>
                                {preset.recommended && (
                                  <span className="omr-badge-recommended">
                                    <Sparkles size={11} />
                                    Recommandé
                                  </span>
                                )}
                              </div>
                              <div className="omr-profile-tagline">
                                {preset.tagline}
                              </div>
                              <p className="omr-profile-desc">
                                {preset.description}
                              </p>
                              <div className="omr-profile-metrics">
                                <span>{preset.target_dpi} DPI</span>
                                <span>~{preset.estimated_ram_mb} Mo RAM</span>
                                <span>{preset.estimated_disk_mb} Mo</span>
                                {preset.uses_custom_weights && (
                                  <span className="omr-badge-custom">
                                    Poids dédiés
                                  </span>
                                )}
                              </div>
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  )}

                  <div className="omr-section">
                    <div className="omr-section-header">
                      <strong>Utilisation matérielle (multithread)</strong>
                      <span className="omr-section-hint">
                        {
                          HARDWARE_MODE_OPTIONS.find(
                            (o) => o.id === status.settings.hardware_mode,
                          )?.hint
                        }
                      </span>
                    </div>
                    <div
                      className="omr-mode-switch"
                      role="radiogroup"
                      aria-label="Mode d'utilisation matérielle"
                    >
                      {HARDWARE_MODE_OPTIONS.map((opt) => {
                        const active =
                          status.settings.hardware_mode === opt.id;
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            disabled={isBusy}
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

                  <div className="omr-section">
                    <div className="omr-section-header">
                      <strong>Prétraitement des scans difficiles</strong>
                      <span className="omr-section-hint">
                        Photos de livrets gondolés, ombres ou portées courbées
                      </span>
                    </div>
                    <label
                      className={`omr-toggle-card ${status.settings.curved_scan_mode ? "active" : ""}`}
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
                      <div className="omr-toggle-body">
                        <div className="omr-toggle-head">
                          <strong>
                            Correction parabolique &amp; normalisation d&apos;éclairage
                          </strong>
                          <span className="meta-pill">
                            {status.settings.curved_scan_mode
                              ? "Activé"
                              : "Désactivé"}
                          </span>
                        </div>
                        <p>
                          Redresse les portées arquées (courbe quadratique par
                          tranches), homogénéise le fond papier gris/ombré et
                          stabilise la lecture sur les photos de partitions.
                          Laissez désactivé pour les PDF vectoriels propres.
                        </p>
                      </div>
                    </label>
                  </div>

                  <div className="omr-status-box">
                    <div className="omr-status-row">
                      <span>Rastériseur PDF :</span>
                      <strong>{status.rasterizer}</strong>
                    </div>
                    <div className="omr-status-row">
                      <span>Dossier modèles ONNX :</span>
                      <code className="path-code">{status.models_dir}</code>
                    </div>
                    <div className="omr-models-list">
                      {status.models.map((m) => (
                        <span
                          key={m.name}
                          className={`model-pill ${m.present ? "ready" : "missing"}`}
                        >
                          {m.present ? (
                            <CheckCircle2 size={12} />
                          ) : (
                            <AlertTriangle size={12} />
                          )}
                          {m.name}
                          {m.present && m.size_bytes
                            ? ` (${(m.size_bytes / 1_048_576).toFixed(0)} Mo)`
                            : " (manquant)"}
                        </span>
                      ))}
                    </div>
                  </div>
                </>
              )}

              <div className="omr-actions-row">
                {status && !status.local_models_ready && (
                  <button
                    type="button"
                    className="btn-chord"
                    disabled={isBusy}
                    onClick={() => void handleDownloadModels()}
                  >
                    <Download size={16} />
                    {isDownloadingModels
                      ? "Téléchargement des modèles…"
                      : "Télécharger les modèles OMR (~100 Mo, 1 seule fois)"}
                  </button>
                )}

                <button
                  type="button"
                  className="btn-transport-primary"
                  disabled={isBusy}
                  onClick={() => void handleSelectAndScanPdf()}
                >
                  <FileScan size={16} />
                  {isScanning
                    ? "Reconnaissance en cours…"
                    : "Choisir un PDF à scanner"}
                </button>
              </div>

              {downloadProgress && isDownloadingModels && (
                <div className="omr-progress-box">
                  <div className="omr-progress-meta">
                    <span>{downloadProgress.message}</span>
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

              {progress && (
                <div className="omr-progress-box">
                  <div className="omr-progress-meta">
                    <span>{progress.message}</span>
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
                  <AlertTriangle size={16} />
                  <span>{error}</span>
                </div>
              )}

              {result && (
                <div className="omr-result-box">
                  <div className="omr-result-summary">
                    <strong>{result.summary.title}</strong>
                    <div className="omr-result-pills">
                      <span className="meta-pill">
                        {result.page_count} page(s) à{" "}
                        {result.pages[0]?.dpi ?? 300} DPI
                      </span>
                      <span className="meta-pill">
                        {result.total_staves} portée(s) détectées
                      </span>
                      <span className="meta-pill">
                        {result.detected_voices} voix estimées
                      </span>
                      {typeof result.elapsed_ms === "number" &&
                        result.elapsed_ms > 0 && (
                          <span className="meta-pill accent">
                            {(result.elapsed_ms / 1000).toFixed(1)} s
                            {result.workers_used
                              ? ` (${result.workers_used} workers)`
                              : ""}
                          </span>
                        )}
                      <span className="meta-pill">
                        {result.used_onnx_recognition
                          ? "Notes reconnues (ONNX)"
                          : "Squelette sans modèles ONNX"}
                      </span>
                    </div>
                  </div>

                  {result.warnings.map((w, idx) => (
                    <div key={idx} className="omr-warning-box">
                      <AlertTriangle size={15} />
                      <span>{w}</span>
                    </div>
                  ))}

                  <div className="omr-preview-grid">
                    {result.pages.map((page) => (
                      <figure
                        key={page.page_number}
                        className="omr-preview-card"
                      >
                        <img
                          src={page.preview_data_url}
                          alt={`Aperçu page ${page.page_number}`}
                        />
                        <figcaption>
                          Page {page.page_number} ({page.width}×{page.height},{" "}
                          {page.dpi} DPI) — {page.staves_detected} portées
                        </figcaption>
                      </figure>
                    ))}
                  </div>

                  <div className="omr-actions-row">
                    <button
                      type="button"
                      className="btn-transport-primary"
                      onClick={() => {
                        onOpenImportedScore(result);
                        onClose();
                      }}
                    >
                      Ouvrir la partition (.choral)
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
