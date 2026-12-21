import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  Activity,
  ChevronLeft,
  ChevronRight,
  Ear,
  FileScan,
  FolderOpen,
  Music,
  PanelLeftOpen,
  Pause,
  Play,
  SkipBack,
  StepBack,
  StepForward,
} from "lucide-react";
import type { TempoTapFeedback } from "../hooks/useTempoTap";
import type { PlatformCapabilities, TouchMode } from "../types/choral";
import { WhatsThePartLogo } from "./WhatsThePartLogo";

export interface TransportBarProps {
  title: string;
  isSidebarOpen: boolean;
  isPlaying: boolean;
  bpm: number;
  transposition: number;
  touchMode: TouchMode;
  capabilities: PlatformCapabilities;
  lastFeedback: TempoTapFeedback | null;
  currentMeasure: number;
  totalMeasures: number;
  canRestart: boolean;
  canPrevMeasure: boolean;
  canNextMeasure: boolean;
  activeScoreIndex: number;
  totalBookScores: number;
  canPrevScore: boolean;
  canNextScore: boolean;
  onToggleSidebar: () => void;
  onOpenPdfModal: () => void;
  onOpenScoreNative: () => void;
  onOpenScoreFile: (file: File) => void;
  onPlayPause: () => void;
  onRestart: () => void;
  onPrevMeasure: () => void;
  onNextMeasure: () => void;
  onPrevScore: () => void;
  onNextScore: () => void;
  onPlayStartingChord: () => void;
  onChangeTouchMode: (mode: TouchMode) => void;
  onChangeBpm: (bpm: number) => void;
  onChangeTransposition: (semitones: number) => void;
  /** Outils de répétition (vitesse, métronome, décompte, boucle, repères). */
  rehearsalTools?: ReactNode;
}

export function TransportBar({
  title,
  isSidebarOpen,
  isPlaying,
  bpm,
  transposition,
  touchMode,
  capabilities,
  lastFeedback,
  currentMeasure,
  totalMeasures,
  canRestart,
  canPrevMeasure,
  canNextMeasure,
  activeScoreIndex,
  totalBookScores,
  canPrevScore,
  canNextScore,
  onToggleSidebar,
  onOpenPdfModal,
  onOpenScoreNative,
  onOpenScoreFile,
  onPlayPause,
  onRestart,
  onPrevMeasure,
  onNextMeasure,
  onPrevScore,
  onNextScore,
  onPlayStartingChord,
  onChangeTouchMode,
  onChangeBpm,
  onChangeTransposition,
  rehearsalTools,
}: TransportBarProps) {
  const [isScrubbingBpm, setIsScrubbingBpm] = useState(false);
  const [bpmDraftText, setBpmDraftText] = useState<string | null>(null);
  const bpmInputRef = useRef<HTMLInputElement | null>(null);
  const bpmDragRef = useRef<{
    startX: number;
    startY: number;
    startBpm: number;
    hasDragged: boolean;
  } | null>(null);

  useEffect(() => {
    const handleMove = (event: PointerEvent) => {
      const drag = bpmDragRef.current;
      if (!drag) return;
      const dx = event.clientX - drag.startX;
      const dy = drag.startY - event.clientY;
      if (!drag.hasDragged && Math.hypot(dx, dy) < 4) {
        return;
      }
      if (!drag.hasDragged) {
        drag.hasDragged = true;
        setIsScrubbingBpm(true);
        setBpmDraftText(null);
        bpmInputRef.current?.blur();
        document.body.style.cursor = "ew-resize";
        document.body.style.userSelect = "none";
      }
      event.preventDefault();
      // Glisser vers la droite ou vers le haut augmente le tempo ; gauche ou bas le diminue.
      // Maintenir Shift active un réglage fin.
      const dominantPx = Math.abs(dx) >= Math.abs(dy) ? dx : dy;
      const pxPerBpm = event.shiftKey ? 8 : 2.5;
      const nextBpm = Math.max(
        30,
        Math.min(220, Math.round(drag.startBpm + dominantPx / pxPerBpm)),
      );
      onChangeBpm(nextBpm);
    };

    const handleEnd = () => {
      const drag = bpmDragRef.current;
      if (!drag) return;
      const didDrag = drag.hasDragged;
      bpmDragRef.current = null;
      if (didDrag) {
        setIsScrubbingBpm(false);
        document.body.style.cursor = "";
        document.body.style.userSelect = "";
      }
    };

    window.addEventListener("pointermove", handleMove);
    window.addEventListener("pointerup", handleEnd);
    window.addEventListener("pointercancel", handleEnd);
    return () => {
      window.removeEventListener("pointermove", handleMove);
      window.removeEventListener("pointerup", handleEnd);
      window.removeEventListener("pointercancel", handleEnd);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
    };
  }, [onChangeBpm]);

  const handleBpmPointerDown = (event: React.PointerEvent<HTMLElement>) => {
    if (event.button !== 0) return;
    // Si l'utilisateur édite déjà le champ au clavier, laisse la sélection texte normale.
    if (document.activeElement === bpmInputRef.current) return;
    bpmDragRef.current = {
      startX: event.clientX,
      startY: event.clientY,
      startBpm: Math.round(bpm),
      hasDragged: false,
    };
  };

  return (
    <header className="transport-bar">
      <div className="transport-group">
        {!isSidebarOpen && (
          <>
            <button
              type="button"
              className="icon-btn"
              onClick={onToggleSidebar}
              title="Ouvrir le panneau Pupitres & Books"
              aria-label="Ouvrir le panneau latéral"
            >
              <PanelLeftOpen size={15} />
            </button>
            <WhatsThePartLogo compact />
          </>
        )}

        {/* Navigation entre morceaux du Book */}
        <div
          className="book-piece-switcher"
          role="group"
          aria-label="Navigation entre les morceaux du Book"
        >
          <button
            type="button"
            className="piece-nav-btn"
            disabled={!canPrevScore}
            onClick={onPrevScore}
            title="Morceau précédent du Book"
            aria-label="Morceau précédent du Book"
          >
            <ChevronLeft size={13} />
          </button>

          <div className="piece-heading-inline">
            <h1 title={title}>{title}</h1>
            {totalBookScores > 0 && activeScoreIndex >= 0 && (
              <span className="book-index-pill">
                {activeScoreIndex + 1}/{totalBookScores}
              </span>
            )}
          </div>

          <button
            type="button"
            className="piece-nav-btn"
            disabled={!canNextScore}
            onClick={onNextScore}
            title="Morceau suivant du Book"
            aria-label="Morceau suivant du Book"
          >
            <ChevronRight size={13} />
          </button>
        </div>

        <button
          type="button"
          className="btn-secondary-sm"
          onClick={onOpenPdfModal}
          title="Importer une partition PDF"
        >
          <FileScan size={13} />
          <span>PDF</span>
        </button>

        {capabilities.runtime === "tauri" ? (
          <button
            type="button"
            className="btn-secondary-sm"
            onClick={onOpenScoreNative}
            title="Ouvrir une partition ou un Book"
          >
            <FolderOpen size={13} />
            <span>Ouvrir</span>
          </button>
        ) : (
          <label
            className="btn-secondary-sm file-upload-btn"
            title="Ouvrir un fichier de partition"
          >
            <FolderOpen size={13} />
            <span>Ouvrir</span>
            <input
              type="file"
              accept=".musicxml,.xml,.mxl,.choral"
              hidden
              onChange={(event) => {
                const file = event.target.files?.[0];
                if (file) {
                  onOpenScoreFile(file);
                  event.target.value = "";
                }
              }}
            />
          </label>
        )}
      </div>

      {/* Contrôles de lecture compacts */}
      <div className="transport-group">
        <div
          className="playback-transport-deck"
          role="group"
          aria-label="Contrôles de lecture de la partition"
        >
          <button
            type="button"
            className="transport-deck-btn"
            disabled={!canRestart}
            onClick={onRestart}
            title="Revenir au début (touche Début)"
            aria-label="Revenir au début"
          >
            <SkipBack size={13} />
          </button>

          <button
            type="button"
            className="transport-deck-btn"
            disabled={!canPrevMeasure}
            onClick={onPrevMeasure}
            title="Mesure précédente (←)"
            aria-label="Mesure précédente"
          >
            <StepBack size={13} />
          </button>

          <button
            type="button"
            className={`btn-transport-primary ${isPlaying ? "playing" : ""}`}
            onClick={onPlayPause}
            title={
              isPlaying
                ? "Mettre en pause (Espace)"
                : "Lancer la lecture (Espace)"
            }
            aria-label={isPlaying ? "Pause" : "Lecture"}
          >
            {isPlaying ? <Pause size={13} /> : <Play size={13} />}
            <span>{isPlaying ? "Pause" : "Lecture"}</span>
          </button>

          <button
            type="button"
            className="transport-deck-btn"
            disabled={!canNextMeasure}
            onClick={onNextMeasure}
            title="Mesure suivante (→)"
            aria-label="Mesure suivante"
          >
            <StepForward size={13} />
          </button>

          {totalMeasures > 0 && (
            <span
              className="measure-readout"
              title="Mesure courante du marqueur de lecture"
            >
              M.{currentMeasure}/{totalMeasures}
            </span>
          )}
        </div>

        <button
          type="button"
          className="btn-chord"
          onClick={onPlayStartingChord}
          title="Jouer l'accord de départ à la mesure courante"
        >
          <Music size={13} />
          <span>Accord</span>
        </button>
      </div>

      {rehearsalTools && <div className="transport-group">{rehearsalTools}</div>}

      <div className="transport-group">
        <div
          className="touch-mode-switch"
          role="group"
          aria-label="Mode au toucher"
        >
          <button
            type="button"
            className={`mode-btn ${touchMode === "ear" ? "active ear" : ""}`}
            onClick={() => onChangeTouchMode("ear")}
            title="Mode Oreille : cliquer une note pour l'entendre"
          >
            <Ear size={12} />
            <span>Oreille</span>
          </button>
          <button
            type="button"
            className={`mode-btn ${
              touchMode === "follow" ? "active follow" : ""
            }`}
            onClick={() => onChangeTouchMode("follow")}
            title="Mode Suivi : taper les notes en rythme pour recaler et ajuster le tempo"
          >
            <Activity size={12} />
            <span>Suivi</span>
          </button>
        </div>

        <div
          className={`stepper-control ${isScrubbingBpm ? "is-scrubbing" : ""}`}
          aria-label="Tempo en BPM"
        >
          <button
            type="button"
            onClick={() => onChangeBpm(bpm - 2)}
            aria-label="Diminuer le tempo"
          >
            −
          </button>
          <label
            className="stepper-value tempo-scrub-field"
            onPointerDown={handleBpmPointerDown}
            title="Cliquer-glisser (↔ ou ↕) pour faire varier le tempo (Maj = fin), ou cliquer pour saisir"
          >
            <span className="tempo-note-icon" aria-hidden="true">
              ♩
            </span>
            <input
              ref={bpmInputRef}
              type="number"
              min={30}
              max={220}
              value={bpmDraftText ?? String(Math.round(bpm))}
              onFocus={(e) => {
                setBpmDraftText(String(Math.round(bpm)));
                e.currentTarget.select();
              }}
              onChange={(e) => {
                const raw = e.target.value;
                setBpmDraftText(raw);
                const parsed = Number(raw);
                if (raw.trim() !== "" && Number.isFinite(parsed) && parsed >= 30 && parsed <= 220) {
                  onChangeBpm(parsed);
                }
              }}
              onBlur={() => {
                if (bpmDraftText !== null) {
                  const parsed = Number(bpmDraftText);
                  if (Number.isFinite(parsed)) {
                    onChangeBpm(Math.max(30, Math.min(220, Math.round(parsed))));
                  }
                }
                setBpmDraftText(null);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.currentTarget.blur();
                } else if (e.key === "Escape") {
                  setBpmDraftText(null);
                  e.currentTarget.blur();
                }
              }}
            />
          </label>
          <button
            type="button"
            onClick={() => onChangeBpm(bpm + 2)}
            aria-label="Augmenter le tempo"
          >
            +
          </button>
        </div>

        <div className="stepper-control" aria-label="Transposition en demi-tons">
          <button
            type="button"
            onClick={() => onChangeTransposition(transposition - 1)}
            aria-label="Transposer plus bas"
          >
            −
          </button>
          <span className="stepper-label">
            {transposition > 0 ? `+${transposition}` : transposition} dt
          </span>
          <button
            type="button"
            onClick={() => onChangeTransposition(transposition + 1)}
            aria-label="Transposer plus haut"
          >
            +
          </button>
        </div>

        {lastFeedback && (
          <span
            className={`tempo-feedback-badge ${lastFeedback.kind}`}
            role="status"
          >
            {lastFeedback.kind === "tempo_updated"
              ? `♩=${Math.round(lastFeedback.bpm)}`
              : "Recalé"}
          </span>
        )}
      </div>
    </header>
  );
}
