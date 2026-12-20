import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Music2,
  Sliders,
  Volume2,
  VolumeX,
} from "lucide-react";
import {
  CHORAL_TIMBRE_OPTIONS,
  type MixMode,
  type PartConfig,
} from "../types/choral";

export interface MixerPanelProps {
  parts: PartConfig[];
  isCollapsed: boolean;
  onToggleCollapse: () => void;
  onUpdatePart: (
    partId: string,
    patch: Partial<
      Pick<
        PartConfig,
        "label" | "mix_mode" | "octave_offset" | "gm_program" | "volume"
      >
    >,
  ) => void;
}

const MIX_MODES: Array<{ value: MixMode; letter: string; title: string }> = [
  { value: "solo", letter: "S", title: "Solo — écouter uniquement cette voix" },
  {
    value: "focus",
    letter: "A",
    title: "En avant — mettre cette voix en avant par rapport aux autres",
  },
  { value: "normal", letter: "E", title: "Égal — volume équilibré avec le chœur" },
  { value: "mute", letter: "M", title: "Muet — couper cette voix" },
];

const OCTAVE_OPTIONS: Array<{ value: number; label: string }> = [
  { value: -1, label: "-1" },
  { value: 0, label: "0" },
  { value: 1, label: "+1" },
];

interface PopoverPos {
  partId: string;
  top: number;
  left: number;
}

export function MixerPanel({
  parts,
  isCollapsed,
  onToggleCollapse,
  onUpdatePart,
}: MixerPanelProps) {
  const [openPopover, setOpenPopover] = useState<PopoverPos | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const triggerRefs = useRef<Map<string, HTMLButtonElement | null>>(new Map());

  useEffect(() => {
    if (!openPopover) return;
    const handlePointerDown = (event: MouseEvent) => {
      const target = event.target as Node;
      if (popoverRef.current?.contains(target)) return;
      const triggerEl = triggerRefs.current.get(openPopover.partId);
      if (triggerEl?.contains(target)) return;
      setOpenPopover(null);
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setOpenPopover(null);
      }
    };
    const handleViewportChange = () => {
      setOpenPopover(null);
    };
    document.addEventListener("mousedown", handlePointerDown);
    document.addEventListener("keydown", handleKeyDown);
    window.addEventListener("resize", handleViewportChange);
    window.addEventListener("scroll", handleViewportChange, true);
    return () => {
      document.removeEventListener("mousedown", handlePointerDown);
      document.removeEventListener("keydown", handleKeyDown);
      window.removeEventListener("resize", handleViewportChange);
      window.removeEventListener("scroll", handleViewportChange, true);
    };
  }, [openPopover]);

  const toggleTimbreMenu = (partId: string) => {
    if (openPopover?.partId === partId) {
      setOpenPopover(null);
      return;
    }
    const btn = triggerRefs.current.get(partId);
    if (!btn) return;
    const rect = btn.getBoundingClientRect();
    const menuWidth = 172;
    const estimatedHeight = CHORAL_TIMBRE_OPTIONS.length * 30 + 12;
    const openUpward = rect.bottom + estimatedHeight > window.innerHeight - 10;
    const top = openUpward
      ? Math.max(8, rect.top - estimatedHeight - 4)
      : rect.bottom + 4;
    const left = Math.max(
      8,
      Math.min(window.innerWidth - menuWidth - 8, rect.right - menuWidth),
    );
    setOpenPopover({ partId, top, left });
  };

  const openPart = openPopover
    ? parts.find((p) => p.part_id === openPopover.partId) ?? null
    : null;

  return (
    <section
      className="sidebar-mixer-section"
      aria-label="Mixeur par pupitre"
    >
      <button
        type="button"
        className="sidebar-section-toggle"
        onClick={onToggleCollapse}
        aria-expanded={!isCollapsed}
      >
        <span className="sidebar-section-label">
          <Sliders size={13} />
          <span>Pupitres ({parts.length})</span>
        </span>
        {isCollapsed ? <ChevronRight size={13} /> : <ChevronDown size={13} />}
      </button>

      {!isCollapsed && (
        <div className="compact-mixer-list">
          {parts.map((part) => {
            const activeTimbre =
              CHORAL_TIMBRE_OPTIONS.find((o) => o.program === part.gm_program)
                ?.label ?? "Piano acoustique";
            const isMenuOpen = openPopover?.partId === part.part_id;
            const volPct = Math.round(
              Math.max(0, Math.min(1, part.volume ?? 1)) * 100,
            );
            const isMutedVisual = part.mix_mode === "mute" || volPct === 0;

            return (
              <div
                key={part.part_id}
                className={`compact-mixer-row mode-${part.mix_mode}`}
              >
                <div className="compact-mixer-top">
                  <input
                    type="text"
                    className="compact-voice-input"
                    value={part.label}
                    title={`Renommer la voix « ${part.label} »`}
                    aria-label={`Nom du pupitre ${part.part_id}`}
                    onChange={(e) =>
                      onUpdatePart(part.part_id, { label: e.target.value })
                    }
                  />

                  <div
                    className="semf-group"
                    role="group"
                    aria-label={`Mixage ${part.label}`}
                  >
                    {MIX_MODES.map((m) => (
                      <button
                        key={m.value}
                        type="button"
                        className={`semf-btn semf-${m.value} ${
                          part.mix_mode === m.value ? "active" : ""
                        }`}
                        title={m.title}
                        aria-label={`${part.label} : ${m.title}`}
                        onClick={() =>
                          onUpdatePart(part.part_id, { mix_mode: m.value })
                        }
                      >
                        {m.letter}
                      </button>
                    ))}
                  </div>

                  <select
                    className={`compact-oct-select ${
                      part.octave_offset !== 0 ? "shifted" : ""
                    }`}
                    title={`Décalage d'octave pour ${part.label} (${part.octave_offset > 0 ? `+${part.octave_offset}` : part.octave_offset} oct.)`}
                    aria-label={`Octaveur ${part.label}`}
                    value={part.octave_offset}
                    onChange={(e) =>
                      onUpdatePart(part.part_id, {
                        octave_offset: Number(e.target.value),
                      })
                    }
                  >
                    {OCTAVE_OPTIONS.map((oct) => (
                      <option key={oct.value} value={oct.value}>
                        {oct.label}
                      </option>
                    ))}
                  </select>

                  <div className="timbre-dropdown-wrap">
                    <button
                      ref={(el) => {
                        triggerRefs.current.set(part.part_id, el);
                      }}
                      type="button"
                      className={`timbre-icon-btn ${isMenuOpen ? "open" : ""}`}
                      title={`Sonorité : ${activeTimbre} (cliquer pour changer)`}
                      aria-label={`Choisir l'instrument pour ${part.label} (${activeTimbre})`}
                      aria-expanded={isMenuOpen}
                      aria-haspopup="menu"
                      onClick={() => toggleTimbreMenu(part.part_id)}
                    >
                      <Music2 size={12} />
                    </button>
                  </div>
                </div>

                <div
                  className="compact-volume-row"
                  title={`Volume individuel de ${part.label} : ${volPct} %`}
                >
                  {isMutedVisual ? (
                    <VolumeX size={11} className="compact-vol-icon muted" />
                  ) : (
                    <Volume2 size={11} className="compact-vol-icon" />
                  )}
                  <input
                    type="range"
                    className="compact-vol-slider"
                    min={0}
                    max={100}
                    step={1}
                    value={volPct}
                    aria-label={`Volume de ${part.label}`}
                    onChange={(e) => {
                      const nextPct = Number(e.target.value);
                      onUpdatePart(part.part_id, { volume: nextPct / 100 });
                    }}
                  />
                  <span className="compact-vol-pct">{volPct}%</span>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {openPopover &&
        openPart &&
        createPortal(
          <div
            ref={popoverRef}
            className="timbre-popover timbre-popover-portal"
            role="menu"
            style={{
              top: `${openPopover.top}px`,
              left: `${openPopover.left}px`,
            }}
          >
            {CHORAL_TIMBRE_OPTIONS.map((opt) => {
              const selected = opt.program === openPart.gm_program;
              return (
                <button
                  key={opt.program}
                  type="button"
                  role="menuitemradio"
                  aria-checked={selected}
                  className={`timbre-popover-item ${selected ? "active" : ""}`}
                  onClick={() => {
                    onUpdatePart(openPart.part_id, {
                      gm_program: opt.program,
                    });
                    setOpenPopover(null);
                  }}
                >
                  <span>{opt.label}</span>
                  {selected && <Check size={12} />}
                </button>
              );
            })}
          </div>,
          document.body,
        )}
    </section>
  );
}
