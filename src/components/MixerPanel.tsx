import { useEffect, useRef, useState } from "react";
import { Check, ChevronDown, ChevronRight, Music2, Sliders } from "lucide-react";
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
      Pick<PartConfig, "label" | "mix_mode" | "octave_offset" | "gm_program">
    >,
  ) => void;
}

const MIX_MODES: Array<{ value: MixMode; letter: string; title: string }> = [
  { value: "solo", letter: "S", title: "Solo — isoler cette voix" },
  { value: "normal", letter: "E", title: "Égal — volume équilibré" },
  { value: "mute", letter: "M", title: "Muet — couper cette voix" },
  { value: "focus", letter: "F", title: "Fort — mettre cette voix en avant" },
];

const OCTAVE_OPTIONS: Array<{ value: number; label: string }> = [
  { value: -1, label: "-1" },
  { value: 0, label: "0" },
  { value: 1, label: "+1" },
];

export function MixerPanel({
  parts,
  isCollapsed,
  onToggleCollapse,
  onUpdatePart,
}: MixerPanelProps) {
  const [openTimbrePartId, setOpenTimbrePartId] = useState<string | null>(null);
  const panelRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!openTimbrePartId) return;
    const handlePointerDown = (event: MouseEvent) => {
      if (panelRef.current && !panelRef.current.contains(event.target as Node)) {
        setOpenTimbrePartId(null);
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setOpenTimbrePartId(null);
      }
    };
    document.addEventListener("mousedown", handlePointerDown);
    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("mousedown", handlePointerDown);
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [openTimbrePartId]);

  return (
    <section
      ref={panelRef}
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
            const isMenuOpen = openTimbrePartId === part.part_id;

            return (
              <div
                key={part.part_id}
                className={`compact-mixer-row mode-${part.mix_mode}`}
              >
                <input
                  type="text"
                  className="compact-voice-input"
                  value={part.label}
                  title={`Renommer ${part.label}`}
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
                  title={`Octaveur ${part.label} (${part.octave_offset > 0 ? `+${part.octave_offset}` : part.octave_offset} oct)`}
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
                    type="button"
                    className={`timbre-icon-btn ${isMenuOpen ? "open" : ""}`}
                    title={`Instrument : ${activeTimbre}`}
                    aria-label={`Choisir l'instrument pour ${part.label} (${activeTimbre})`}
                    aria-expanded={isMenuOpen}
                    aria-haspopup="menu"
                    onClick={() =>
                      setOpenTimbrePartId((prev) =>
                        prev === part.part_id ? null : part.part_id,
                      )
                    }
                  >
                    <Music2 size={12} />
                  </button>

                  {isMenuOpen && (
                    <div className="timbre-popover" role="menu">
                      {CHORAL_TIMBRE_OPTIONS.map((opt) => {
                        const selected = opt.program === part.gm_program;
                        return (
                          <button
                            key={opt.program}
                            type="button"
                            role="menuitemradio"
                            aria-checked={selected}
                            className={`timbre-popover-item ${
                              selected ? "active" : ""
                            }`}
                            onClick={() => {
                              onUpdatePart(part.part_id, {
                                gm_program: opt.program,
                              });
                              setOpenTimbrePartId(null);
                            }}
                          >
                            <span>{opt.label}</span>
                            {selected && <Check size={12} />}
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
