import { useEffect, useState } from "react";
import { open as openNativeDialog } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  CheckCircle2,
  Cpu,
  Download,
  FileScan,
  Server,
  X,
} from "lucide-react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type {
  OmrImportResult,
  OmrModelDownloadEvent,
  OmrProgressEvent,
  OmrStatus,
} from "../types/choral";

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

  const isBusy = isScanning || isDownloadingModels;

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
                        {result.page_count} page(s) à 300 DPI
                      </span>
                      <span className="meta-pill">
                        {result.total_staves} portée(s) détectées
                      </span>
                      <span className="meta-pill">
                        {result.detected_voices} voix estimées
                      </span>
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
