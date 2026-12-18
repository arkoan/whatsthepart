import {
  Activity,
  BookOpen,
  Ear,
  FileScan,
  FolderOpen,
  Music,
  Pause,
  Play,
  SkipBack,
  SkipForward,
  Square,
} from "lucide-react";
import type { TempoTapFeedback } from "../hooks/useTempoTap";
import type { PlatformCapabilities, TouchMode } from "../types/choral";

export interface TransportBarProps {
  title: string;
  isPlaying: boolean;
  bpm: number;
  transposition: number;
  touchMode: TouchMode;
  capabilities: PlatformCapabilities;
  lastFeedback: TempoTapFeedback | null;
  canPrevScore: boolean;
  canNextScore: boolean;
  onToggleSidebar: () => void;
  onOpenPdfModal: () => void;
  onOpenScoreNative: () => void;
  onOpenScoreFile: (file: File) => void;
  onPlayPause: () => void;
  onStop: () => void;
  onPrevScore: () => void;
  onNextScore: () => void;
  onPlayStartingChord: () => void;
  onChangeTouchMode: (mode: TouchMode) => void;
  onChangeBpm: (bpm: number) => void;
  onChangeTransposition: (semitones: number) => void;
}

export function TransportBar({
  title,
  isPlaying,
  bpm,
  transposition,
  touchMode,
  capabilities,
  lastFeedback,
  canPrevScore,
  canNextScore,
  onToggleSidebar,
  onOpenPdfModal,
  onOpenScoreNative,
  onOpenScoreFile,
  onPlayPause,
  onStop,
  onPrevScore,
  onNextScore,
  onPlayStartingChord,
  onChangeTouchMode,
  onChangeBpm,
  onChangeTransposition,
}: TransportBarProps) {
  return (
    <header className="transport-bar">
      <div className="transport-group">
        <button
          type="button"
          className="icon-btn"
          onClick={onToggleSidebar}
          title="Afficher / masquer le panneau des Books"
          aria-label="Basculer le panneau des Books"
        >
          <BookOpen size={18} />
        </button>

        <div className="score-heading">
          <h1>{title}</h1>
          <span className="runtime-pill">
            {capabilities.runtime === "tauri" ? "Tauri Natif" : "Web PWA"}
          </span>
        </div>

        <button
          type="button"
          className="btn-secondary-sm"
          onClick={onOpenPdfModal}
          title="Importer et scanner une partition PDF (moteur OMR portable)"
        >
          <FileScan size={14} />
          Importer PDF
        </button>

        {capabilities.runtime === "tauri" ? (
          <button
            type="button"
            className="btn-secondary-sm"
            onClick={onOpenScoreNative}
            title="Ouvrir une partition .musicxml, .xml ou .choral"
          >
            <FolderOpen size={14} />
            Ouvrir MusicXML / .choral
          </button>
        ) : (
          <label
            className="btn-secondary-sm file-upload-btn"
            title="Ouvrir un fichier .musicxml, .xml, .mxl ou .choral"
          >
            <FolderOpen size={14} />
            Ouvrir MusicXML / .choral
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

      <div className="transport-group">
        <button
          type="button"
          className="icon-btn"
          disabled={!canPrevScore}
          onClick={onPrevScore}
          title="Morceau précédent du Book"
          aria-label="Morceau précédent"
        >
          <SkipBack size={16} />
        </button>

        <button
          type="button"
          className="btn-transport-primary"
          onClick={onPlayPause}
          aria-label={isPlaying ? "Pause" : "Lecture"}
        >
          {isPlaying ? <Pause size={16} /> : <Play size={16} />}
          <span>{isPlaying ? "Pause" : "Lecture"}</span>
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onStop}
          title="Stop et retour au début"
          aria-label="Stop"
        >
          <Square size={15} />
        </button>

        <button
          type="button"
          className="icon-btn"
          disabled={!canNextScore}
          onClick={onNextScore}
          title="Morceau suivant du Book"
          aria-label="Morceau suivant"
        >
          <SkipForward size={16} />
        </button>

        <button
          type="button"
          className="btn-chord"
          onClick={onPlayStartingChord}
          title="Jouer l'accord de départ des voix actives"
        >
          <Music size={15} />
          <span>Accord de départ</span>
        </button>
      </div>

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
          >
            <Ear size={14} />
            Oreille
          </button>
          <button
            type="button"
            className={`mode-btn ${
              touchMode === "follow" ? "active follow" : ""
            }`}
            onClick={() => onChangeTouchMode("follow")}
          >
            <Activity size={14} />
            Suivi / Recalage
          </button>
        </div>

        <div className="stepper-control" aria-label="Tempo en BPM">
          <button
            type="button"
            onClick={() => onChangeBpm(bpm - 2)}
            aria-label="Diminuer le tempo"
          >
            −
          </button>
          <label className="stepper-value">
            <span>♩=</span>
            <input
              type="number"
              min={30}
              max={220}
              value={Math.round(bpm)}
              onChange={(e) => {
                const parsed = Number(e.target.value);
                if (!Number.isNaN(parsed)) {
                  onChangeBpm(parsed);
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
              ? `♩ = ${Math.round(lastFeedback.bpm)}`
              : "Recalé"}
          </span>
        )}
      </div>
    </header>
  );
}
