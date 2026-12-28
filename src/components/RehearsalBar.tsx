import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ChevronDown, Flag, Hourglass, Repeat, Speech, Trash2, Volume2, VolumeX, X } from "lucide-react";
import { MetronomeIcon } from "./MetronomeIcon";
import type { LoopRange, ProgressiveTempo } from "../services/playbackScheduler";
import type { MetronomeSound } from "../types/choral";

const METRONOME_SOUND_OPTIONS: Array<{ id: MetronomeSound; label: string; hint: string }> = [
  { id: "beep", label: "Bip", hint: "Bip électronique, net et aigu" },
  { id: "wood", label: "Bois", hint: "Bloc de bois, chaleureux et bref" },
  { id: "tick", label: "Tic", hint: "Tic mécanique de métronome à balancier" },
];

export interface RehearsalMarker {
  label: string;
  /** Index (0-based) de la mesure. */
  measureIndex: number;
  /** `printed` : repère imprimé sur la partition ; `user` : ajouté par le musicien. */
  source: "printed" | "user";
}

export interface RehearsalBarProps {
  tempoFactor: number;
  effectiveBpm: number;
  metronome: boolean;
  /** Volume des clics (métronome et décompte), 0 à 1. */
  metronomeLevel: number;
  metronomeSound: MetronomeSound;
  countIn: boolean;
  isCountingIn: boolean;
  loop: LoopRange | null;
  loopProgressive: ProgressiveTempo | null;
  loopPass: number;
  currentMeasureIndex: number;
  totalMeasures: number;
  markers: RehearsalMarker[];
  onChangeTempoFactor: (factor: number) => void;
  onToggleMetronome: () => void;
  onChangeMetronomeLevel: (level: number) => void;
  onChangeMetronomeSound: (sound: MetronomeSound) => void;
  onTestMetronome: () => void;
  onToggleCountIn: () => void;
  onSetLoop: (range: LoopRange | null, progressive: ProgressiveTempo | null) => void;
  onJumpToMeasure: (measureIndex: number) => void;
  onAddMarker: (label: string, measureIndex: number) => void;
  onDeleteMarker: (marker: RehearsalMarker) => void;
  /**
   * Chant de synthèse : `null` si la plateforme ne chante pas ; sinon le tempo du chant généré
   * (`null` = pas encore généré) et s'il est utilisé par la lecture en cours.
   */
  singing?: { generatedBpm: number | null; active: boolean } | null;
  onOpenSinging?: () => void;
}

const TEMPO_PERCENTS = [50, 60, 70, 75, 80, 85, 90, 100, 110, 120];
const PROGRESSIVE_STARTS = [50, 60, 70, 75, 80, 90];
const PROGRESSIVE_STEPS = [2, 5, 10];

/** Menu déroulant rendu dans `document.body` (jamais tronqué par la barre d'outils). */
function Popover({
  anchor,
  onClose,
  children,
}: {
  anchor: HTMLElement | null;
  onClose: () => void;
  children: ReactNode;
}) {
  const panelRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);

  useLayoutEffect(() => {
    if (!anchor) return;
    const place = () => {
      const r = anchor.getBoundingClientRect();
      const width = panelRef.current?.offsetWidth ?? 280;
      const left = Math.max(8, Math.min(window.innerWidth - width - 8, r.left));
      setPos({ top: r.bottom + 6, left });
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [anchor]);

  useEffect(() => {
    const onDown = (e: PointerEvent) => {
      const t = e.target as Node;
      if (panelRef.current?.contains(t) || anchor?.contains(t)) return;
      onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("pointerdown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [anchor, onClose]);

  return createPortal(
    <div
      ref={panelRef}
      className="rehearsal-popover"
      style={{ top: pos?.top ?? -9999, left: pos?.left ?? -9999 }}
      role="dialog"
    >
      {children}
    </div>,
    document.body,
  );
}

export function RehearsalBar({
  tempoFactor,
  effectiveBpm,
  metronome,
  metronomeLevel,
  metronomeSound,
  countIn,
  isCountingIn,
  loop,
  loopProgressive,
  loopPass,
  currentMeasureIndex,
  totalMeasures,
  markers,
  onChangeTempoFactor,
  onToggleMetronome,
  onChangeMetronomeLevel,
  onChangeMetronomeSound,
  onTestMetronome,
  onToggleCountIn,
  onSetLoop,
  onJumpToMeasure,
  onAddMarker,
  onDeleteMarker,
  singing = null,
  onOpenSinging,
}: RehearsalBarProps) {
  const [openMenu, setOpenMenu] = useState<"loop" | "markers" | "metronome" | null>(null);
  const loopBtnRef = useRef<HTMLButtonElement | null>(null);
  const metronomeGroupRef = useRef<HTMLDivElement | null>(null);
  const markersBtnRef = useRef<HTMLButtonElement | null>(null);

  const lastIdx = Math.max(0, totalMeasures - 1);
  const [loopFrom, setLoopFrom] = useState(1);
  const [loopTo, setLoopTo] = useState(4);
  const [progressiveOn, setProgressiveOn] = useState(false);
  const [progStart, setProgStart] = useState(70);
  const [progStep, setProgStep] = useState(5);
  const [markerDraft, setMarkerDraft] = useState("");

  const openLoopMenu = () => {
    if (openMenu === "loop") {
      setOpenMenu(null);
      return;
    }
    if (loop) {
      setLoopFrom(loop.fromMeasure + 1);
      setLoopTo(loop.toMeasure + 1);
      setProgressiveOn(Boolean(loopProgressive));
      if (loopProgressive) {
        setProgStart(Math.round(loopProgressive.startFactor * 100));
        setProgStep(Math.round(loopProgressive.step * 100));
      }
    } else {
      setLoopFrom(currentMeasureIndex + 1);
      setLoopTo(Math.min(lastIdx, currentMeasureIndex + 3) + 1);
    }
    setOpenMenu("loop");
  };

  const applyLoop = () => {
    const from = Math.max(0, Math.min(lastIdx, loopFrom - 1));
    const to = Math.max(0, Math.min(lastIdx, loopTo - 1));
    onSetLoop(
      { fromMeasure: Math.min(from, to), toMeasure: Math.max(from, to) },
      progressiveOn
        ? { startFactor: progStart / 100, step: progStep / 100, targetFactor: 1 }
        : null,
    );
    setOpenMenu(null);
  };

  const percent = Math.round(tempoFactor * 100);
  const percentOptions = TEMPO_PERCENTS.includes(percent)
    ? TEMPO_PERCENTS
    : [...TEMPO_PERCENTS, percent].sort((a, b) => a - b);

  const sortedMarkers = [...markers].sort((a, b) => a.measureIndex - b.measureIndex);

  return (
    <div className="rehearsal-bar" role="group" aria-label="Outils de répétition">
      <label
        className={`rehearsal-tempo ${percent !== 100 ? "is-adjusted" : ""}`}
        title="Vitesse de lecture par rapport au tempo du morceau (le tempo enregistré ne change pas)"
      >
        <select
          value={percent}
          onChange={(e) => onChangeTempoFactor(Number(e.target.value) / 100)}
          aria-label="Vitesse de lecture"
        >
          {percentOptions.map((p) => (
            <option key={p} value={p}>
              {p} %
            </option>
          ))}
        </select>
        {percent !== 100 && <span className="rehearsal-tempo-bpm">♩ {Math.round(effectiveBpm)}</span>}
      </label>

      <div ref={metronomeGroupRef} className="rehearsal-split">
        <button
          type="button"
          className={`rehearsal-toggle ${metronome ? "active" : ""}`}
          onClick={onToggleMetronome}
          aria-pressed={metronome}
          title="Métronome : un clic à chaque temps, accentué sur le premier temps"
        >
          <MetronomeIcon size={14} />
          <span>Métronome</span>
        </button>
        <button
          type="button"
          className={`rehearsal-toggle rehearsal-split-caret ${metronome ? "active" : ""}`}
          onClick={() => setOpenMenu(openMenu === "metronome" ? null : "metronome")}
          aria-expanded={openMenu === "metronome"}
          aria-label="Son et volume du métronome"
          title={`Son et volume du métronome et du décompte (${Math.round(metronomeLevel * 100)} %)`}
        >
          <ChevronDown size={12} />
        </button>
      </div>

      <button
        type="button"
        className={`rehearsal-toggle ${countIn ? "active" : ""} ${isCountingIn ? "is-counting" : ""}`}
        onClick={onToggleCountIn}
        aria-pressed={countIn}
        title="Décompte : une mesure de clics avant le départ de la lecture"
      >
        <Hourglass size={13} />
        <span>{isCountingIn ? "Décompte…" : "Décompte"}</span>
      </button>

      <button
        ref={loopBtnRef}
        type="button"
        className={`rehearsal-toggle ${loop ? "active" : ""}`}
        onClick={openLoopMenu}
        aria-expanded={openMenu === "loop"}
        title="Boucle : répéter un passage (touche L : début, puis fin, puis arrêt)"
      >
        <Repeat size={13} />
        <span>
          {loop
            ? `M.${loop.fromMeasure + 1}–${loop.toMeasure + 1}${loopPass > 0 ? ` · ${loopPass + 1}×` : ""}`
            : "Boucle"}
        </span>
      </button>

      {singing && (
        <button
          type="button"
          className={`rehearsal-toggle singing-toggle ${
            singing.generatedBpm === null ? "" : singing.active ? "active" : "is-paused"
          }`}
          onClick={onOpenSinging}
          title={
            singing.generatedBpm === null
              ? "Chant : faire chanter chaque pupitre avec ses paroles"
              : singing.active
                ? `Lecture avec le chant (généré à ♩ ${singing.generatedBpm}). Cliquer pour le régénérer.`
                : `Tempo différent du chant (♩ ${singing.generatedBpm}) : lecture avec les instruments. Revenez à ♩ ${singing.generatedBpm} pour entendre le chant.`
          }
        >
          <Speech size={13} />
          <span>
            {singing.generatedBpm === null ? "Chant" : singing.active ? "Chant" : `Chant ♩${singing.generatedBpm}`}
          </span>
        </button>
      )}

      <button
        ref={markersBtnRef}
        type="button"
        className="rehearsal-toggle"
        onClick={() => setOpenMenu(openMenu === "markers" ? null : "markers")}
        aria-expanded={openMenu === "markers"}
        title="Repères : aller directement au refrain, à la coda…"
      >
        <Flag size={13} />
        <span>Repères{sortedMarkers.length > 0 ? ` (${sortedMarkers.length})` : ""}</span>
      </button>

      {openMenu === "metronome" && (
        <Popover anchor={metronomeGroupRef.current} onClose={() => setOpenMenu(null)}>
          <div className="rehearsal-popover-title">Son du métronome</div>
          <div className="rehearsal-sound-choice" role="radiogroup" aria-label="Son du métronome">
            {METRONOME_SOUND_OPTIONS.map((opt) => (
              <button
                key={opt.id}
                type="button"
                role="radio"
                aria-checked={metronomeSound === opt.id}
                className={`rehearsal-sound-option ${metronomeSound === opt.id ? "active" : ""}`}
                onClick={() => onChangeMetronomeSound(opt.id)}
                title={opt.hint}
              >
                {opt.label}
              </button>
            ))}
          </div>
          <div className="rehearsal-popover-subtitle">Volume</div>
          <div className="rehearsal-row rehearsal-volume">
            {metronomeLevel <= 0.001 ? <VolumeX size={15} /> : <Volume2 size={15} />}
            <input
              type="range"
              min={0}
              max={100}
              step={5}
              value={Math.round(metronomeLevel * 100)}
              onChange={(e) => onChangeMetronomeLevel(Number(e.target.value) / 100)}
              onPointerUp={onTestMetronome}
              onKeyUp={(e) => {
                if (e.key.startsWith("Arrow")) onTestMetronome();
              }}
              aria-label="Volume du métronome"
            />
            <span className="rehearsal-volume-value">
              {metronomeLevel <= 0.001 ? "Muet" : `${Math.round(metronomeLevel * 100)} %`}
            </span>
          </div>
          <div className="rehearsal-hint">S'applique aussi au décompte.</div>
          <div className="rehearsal-actions">
            <button type="button" className="secondary-btn" onClick={onTestMetronome}>
              <MetronomeIcon size={13} />
              <span>Écouter</span>
            </button>
          </div>
        </Popover>
      )}

      {openMenu === "loop" && (
        <Popover anchor={loopBtnRef.current} onClose={() => setOpenMenu(null)}>
          <div className="rehearsal-popover-title">Répéter un passage</div>
          <div className="rehearsal-row">
            <span>De la mesure</span>
            <input
              type="number"
              min={1}
              max={totalMeasures}
              value={loopFrom}
              onChange={(e) => setLoopFrom(Number(e.target.value) || 1)}
            />
            <span>à</span>
            <input
              type="number"
              min={1}
              max={totalMeasures}
              value={loopTo}
              onChange={(e) => setLoopTo(Number(e.target.value) || 1)}
            />
          </div>
          <label className="rehearsal-row rehearsal-check">
            <input
              type="checkbox"
              checked={progressiveOn}
              onChange={(e) => setProgressiveOn(e.target.checked)}
            />
            <span>Accélérer à chaque passage</span>
          </label>
          {progressiveOn && (
            <div className="rehearsal-row rehearsal-sub">
              <span>Départ à</span>
              <select value={progStart} onChange={(e) => setProgStart(Number(e.target.value))}>
                {PROGRESSIVE_STARTS.map((p) => (
                  <option key={p} value={p}>
                    {p} %
                  </option>
                ))}
              </select>
              <span>puis +</span>
              <select value={progStep} onChange={(e) => setProgStep(Number(e.target.value))}>
                {PROGRESSIVE_STEPS.map((p) => (
                  <option key={p} value={p}>
                    {p} %
                  </option>
                ))}
              </select>
              <span>jusqu'à 100 %</span>
            </div>
          )}
          {loop && (
            <div className="rehearsal-status">
              Passage {loopPass + 1}
              {loopProgressive ? ` · ${percent} %` : ""}
            </div>
          )}
          <div className="rehearsal-actions">
            {loop && (
              <button
                type="button"
                className="secondary-btn"
                onClick={() => {
                  onSetLoop(null, null);
                  setOpenMenu(null);
                }}
              >
                <X size={13} />
                <span>Arrêter la boucle</span>
              </button>
            )}
            <button type="button" className="primary-btn" onClick={applyLoop}>
              <Repeat size={13} />
              <span>{loop ? "Mettre à jour" : "Boucler"}</span>
            </button>
          </div>
        </Popover>
      )}

      {openMenu === "markers" && (
        <Popover anchor={markersBtnRef.current} onClose={() => setOpenMenu(null)}>
          <div className="rehearsal-popover-title">Repères</div>
          {sortedMarkers.length === 0 ? (
            <div className="rehearsal-empty">Aucun repère pour ce morceau.</div>
          ) : (
            <ul className="rehearsal-marker-list">
              {sortedMarkers.map((m) => (
                <li key={`${m.source}-${m.measureIndex}-${m.label}`}>
                  <button
                    type="button"
                    className="rehearsal-marker-jump"
                    onClick={() => {
                      onJumpToMeasure(m.measureIndex);
                      setOpenMenu(null);
                    }}
                    title={`Aller à la mesure ${m.measureIndex + 1}`}
                  >
                    <Flag size={12} />
                    <span className="rehearsal-marker-label">{m.label}</span>
                    <span className="rehearsal-marker-measure">M.{m.measureIndex + 1}</span>
                  </button>
                  {m.source === "user" ? (
                    <button
                      type="button"
                      className="icon-btn"
                      onClick={() => onDeleteMarker(m)}
                      title="Supprimer ce repère"
                      aria-label={`Supprimer le repère ${m.label}`}
                    >
                      <Trash2 size={12} />
                    </button>
                  ) : (
                    <span className="rehearsal-marker-source" title="Repère imprimé sur la partition">
                      partition
                    </span>
                  )}
                </li>
              ))}
            </ul>
          )}
          <form
            className="rehearsal-row rehearsal-add"
            onSubmit={(e) => {
              e.preventDefault();
              const label = markerDraft.trim();
              if (!label) return;
              onAddMarker(label, currentMeasureIndex);
              setMarkerDraft("");
            }}
          >
            <input
              type="text"
              value={markerDraft}
              placeholder="Nom (ex. Refrain)"
              onChange={(e) => setMarkerDraft(e.target.value)}
              aria-label="Nom du nouveau repère"
            />
            <button type="submit" className="primary-btn" disabled={!markerDraft.trim()}>
              Ajouter à la M.{currentMeasureIndex + 1}
            </button>
          </form>
        </Popover>
      )}
    </div>
  );
}
