import { ChevronDown, ChevronUp, Sliders } from "lucide-react";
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
    patch: Partial<Pick<PartConfig, "label" | "mix_mode" | "octave_offset" | "gm_program">>,
  ) => void;
}

const MIX_MODES: Array<{ value: MixMode; label: string; short: string }> = [
  { value: "solo", label: "Solo", short: "Solo" },
  { value: "focus", label: "En avant", short: "Avant" },
  { value: "normal", label: "Égal", short: "Égal" },
  { value: "mute", label: "Muet", short: "Muet" },
];

const OCTAVE_OPTIONS: Array<{ value: number; label: string }> = [
  { value: -1, label: "-1 oct" },
  { value: 0, label: "0" },
  { value: 1, label: "+1 oct" },
];

export function MixerPanel({
  parts,
  isCollapsed,
  onToggleCollapse,
  onUpdatePart,
}: MixerPanelProps) {
  return (
    <section className="mixer-panel" aria-label="Mixeur par pupitre">
      <button
        type="button"
        className="mixer-header"
        onClick={onToggleCollapse}
        aria-expanded={!isCollapsed}
      >
        <span className="mixer-title">
          <Sliders size={15} />
          Mixeur chorale ({parts.length} pupitres)
        </span>
        <span className="mixer-chevron">
          {isCollapsed ? <ChevronDown size={16} /> : <ChevronUp size={16} />}
        </span>
      </button>

      {!isCollapsed && (
        <div className="mixer-rows">
          {parts.map((part) => (
            <div key={part.part_id} className="mixer-row">
              <div className="mixer-part-identity">
                <span className="part-badge">{part.part_id}</span>
                <input
                  type="text"
                  className="part-label-input"
                  value={part.label}
                  aria-label={`Nom du pupitre ${part.part_id}`}
                  onChange={(e) =>
                    onUpdatePart(part.part_id, { label: e.target.value })
                  }
                />
              </div>

              <div
                className="segmented-control"
                role="group"
                aria-label={`Mode d'écoute ${part.label}`}
              >
                {MIX_MODES.map((option) => (
                  <button
                    key={option.value}
                    type="button"
                    className={`seg-btn mode-${option.value} ${
                      part.mix_mode === option.value ? "active" : ""
                    }`}
                    onClick={() =>
                      onUpdatePart(part.part_id, { mix_mode: option.value })
                    }
                  >
                    {option.label}
                  </button>
                ))}
              </div>

              <div
                className="segmented-control compact"
                role="group"
                aria-label={`Correction d'octave ${part.label}`}
              >
                {OCTAVE_OPTIONS.map((oct) => (
                  <button
                    key={oct.value}
                    type="button"
                    className={`seg-btn ${
                      part.octave_offset === oct.value ? "active" : ""
                    }`}
                    onClick={() =>
                      onUpdatePart(part.part_id, { octave_offset: oct.value })
                    }
                  >
                    {oct.label}
                  </button>
                ))}
              </div>

              <select
                className="timbre-select"
                aria-label={`Timbre ${part.label}`}
                value={part.gm_program}
                onChange={(e) =>
                  onUpdatePart(part.part_id, {
                    gm_program: Number(e.target.value),
                  })
                }
              >
                {CHORAL_TIMBRE_OPTIONS.map((opt) => (
                  <option key={opt.program} value={opt.program}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
