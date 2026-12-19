import {
  Activity,
  BookOpen,
  ChevronLeft,
  ChevronRight,
  Ear,
  FileScan,
  FolderOpen,
  ListMusic,
  Music,
  Pause,
  Play,
  SkipBack,
  StepBack,
  StepForward,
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
}

export function TransportBar({
  title,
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

        {/* Navigation entre morceaux du Book — visuellement distincte des contrôles de lecture */}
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
            <ChevronLeft size={15} />
          </button>

          <div className="piece-heading-meta">
            <div className="piece-title-row">
              <ListMusic size={14} className="piece-icon" />
              <h1 title={title}>{title}</h1>
            </div>
            <div className="piece-sub-row">
              {totalBookScores > 0 && activeScoreIndex >= 0 && (
                <span className="book-index-pill">
                  Morceau {activeScoreIndex + 1} / {totalBookScores}
                </span>
              )}
              <span className="runtime-pill">
                {capabilities.runtime === "tauri" ? "Tauri Natif" : "Web PWA"}
              </span>
            </div>
          </div>

          <button
            type="button"
            className="piece-nav-btn"
            disabled={!canNextScore}
            onClick={onNextScore}
            title="Morceau suivant du Book"
            aria-label="Morceau suivant du Book"
          >
            <ChevronRight size={15} />
          </button>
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

      {/* Contrôles de lecture de la partition en cours (Début, -1 mes., Lecture/Pause, +1 mes.) */}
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
            title="Revenir au début de la partition (touche Début)"
            aria-label="Revenir au début"
          >
            <SkipBack size={15} />
            <span className="deck-btn-label">Début</span>
          </button>

          <button
            type="button"
            className="transport-deck-btn"
            disabled={!canPrevMeasure}
            onClick={onPrevMeasure}
            title="Reculer d'une mesure (←)"
            aria-label="Mesure précédente"
          >
            <StepBack size={15} />
            <span className="deck-btn-label">−1 mes.</span>
          </button>

          <button
            type="button"
            className={`btn-transport-primary ${isPlaying ? "playing" : ""}`}
            onClick={onPlayPause}
            title={isPlaying ? "Mettre en pause (Espace)" : "Lancer la lecture (Espace)"}
            aria-label={isPlaying ? "Pause" : "Lecture"}
          >
            {isPlaying ? <Pause size={16} /> : <Play size={16} />}
            <span>{isPlaying ? "Pause" : "Lecture"}</span>
          </button>

          <button
            type="button"
            className="transport-deck-btn"
            disabled={!canNextMeasure}
            onClick={onNextMeasure}
            title="Avancer d'une mesure (→)"
            aria-label="Mesure suivante"
          >
            <span className="deck-btn-label">+1 mes.</span>
            <StepForward size={15} />
          </button>

          {totalMeasures > 0 && (
            <span
              className="measure-readout"
              title="Mesure courante du marqueur de lecture"
            >
              Mes. {currentMeasure} / {totalMeasures}
            </span>
          )}
        </div>

        <button
          type="button"
          className="btn-chord"
          onClick={onPlayStartingChord}
          title="Jouer l'accord de départ à la mesure courante"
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
