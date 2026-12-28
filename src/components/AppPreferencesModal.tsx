import { useEffect, useState } from "react";
import { Check, Plus, SlidersHorizontal, X } from "lucide-react";
import { open as openNativeDialog } from "@tauri-apps/plugin-dialog";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type { SoundBankState } from "../types/choral";
import { ClaudeDesktopSection } from "./ClaudeDesktopSection";

export interface AppPreferences {
  defaultVoiceLabel: string;
  defaultVoiceMode: "focus" | "solo";
  keepMyVoice: boolean;
  /** Timbre appliqué à toutes les voix à l'ouverture d'un morceau (`null` = celui de la partition). */
  defaultVoiceProgram: number | null;
}

export const DEFAULT_APP_PREFERENCES: AppPreferences = {
  defaultVoiceLabel: "",
  defaultVoiceMode: "focus",
  keepMyVoice: true,
  defaultVoiceProgram: null,
};

/** Timbres proposés pour les voix (programmes General MIDI). */
const VOICE_TIMBRES: Array<{ program: number | null; label: string; hint: string }> = [
  { program: null, label: "Celui de la partition", hint: "Garde le timbre enregistré dans chaque morceau" },
  { program: 52, label: "Chœur « Aah »", hint: "Voix de chœur sur la voyelle « a »" },
  { program: 53, label: "Voix « Ooh »", hint: "Voix douces sur la voyelle « ou »" },
  { program: 0, label: "Piano", hint: "Piano acoustique, idéal pour repérer les hauteurs" },
];

const STORAGE_KEY = "whatsthepart_app_prefs_v1";

export function loadAppPreferences(): AppPreferences {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return { ...DEFAULT_APP_PREFERENCES };
    const parsed = JSON.parse(raw) as Partial<AppPreferences>;
    return {
      defaultVoiceLabel:
        typeof parsed.defaultVoiceLabel === "string"
          ? parsed.defaultVoiceLabel
          : "",
      defaultVoiceMode: parsed.defaultVoiceMode === "solo" ? "solo" : "focus",
      keepMyVoice:
        typeof parsed.keepMyVoice === "boolean" ? parsed.keepMyVoice : true,
      defaultVoiceProgram:
        typeof parsed.defaultVoiceProgram === "number" ? parsed.defaultVoiceProgram : null,
    };
  } catch {
    return { ...DEFAULT_APP_PREFERENCES };
  }
}

export function saveAppPreferences(prefs: AppPreferences): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // Stockage local indisponible
  }
}

const PRESET_VOICES = [
  { label: "", display: "Aucun (tout égal)" },
  { label: "Soprano", display: "Soprano" },
  { label: "Alto", display: "Alto" },
  { label: "Ténor", display: "Ténor" },
  { label: "Basse", display: "Basse" },
];

export interface AppPreferencesModalProps {
  isOpen: boolean;
  adapter: PlatformAdapter;
  preferences: AppPreferences;
  availableVoiceLabels: string[];
  onClose: () => void;
  onSave: (next: AppPreferences) => void;
}

export function AppPreferencesModal({
  isOpen,
  adapter,
  preferences,
  availableVoiceLabels,
  onClose,
  onSave,
}: AppPreferencesModalProps) {
  const [voiceLabel, setVoiceLabel] = useState(preferences.defaultVoiceLabel);
  const [voiceMode, setVoiceMode] = useState<"focus" | "solo">(
    preferences.defaultVoiceMode,
  );
  const [keepMyVoice, setKeepMyVoice] = useState(preferences.keepMyVoice);
  const [voiceProgram, setVoiceProgram] = useState<number | null>(preferences.defaultVoiceProgram);
  const [banks, setBanks] = useState<SoundBankState | null>(null);
  const [bankBusy, setBankBusy] = useState(false);
  const [bankError, setBankError] = useState<string | null>(null);

  useEffect(() => {
    if (!isOpen) return;
    setVoiceLabel(preferences.defaultVoiceLabel);
    setVoiceMode(preferences.defaultVoiceMode);
    setKeepMyVoice(preferences.keepMyVoice);
    setVoiceProgram(preferences.defaultVoiceProgram);
  }, [isOpen, preferences]);

  useEffect(() => {
    if (!isOpen) return;
    setBankError(null);
    void adapter
      .listSoundBanks()
      .then(setBanks)
      .catch((err) => setBankError(err instanceof Error ? err.message : String(err)));
  }, [isOpen, adapter]);

  // La banque change immédiatement, pour comparer à l'oreille sans fermer la fenêtre.
  const chooseBank = async (fileName: string | null) => {
    setBankBusy(true);
    setBankError(null);
    try {
      setBanks(await adapter.selectSoundBank(fileName));
    } catch (err) {
      setBankError(err instanceof Error ? err.message : String(err));
    } finally {
      setBankBusy(false);
    }
  };

  const addBank = async () => {
    setBankError(null);
    try {
      const selected = await openNativeDialog({
        multiple: false,
        filters: [{ name: "Banque de sons (.sf2)", extensions: ["sf2"] }],
      });
      if (!selected || Array.isArray(selected)) return;
      setBankBusy(true);
      setBanks(await adapter.importSoundBank(selected));
    } catch (err) {
      setBankError(err instanceof Error ? err.message : String(err));
    } finally {
      setBankBusy(false);
    }
  };

  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isOpen, onClose]);

  if (!isOpen) return null;

  const extraVoices = availableVoiceLabels.filter(
    (v) =>
      v.trim().length > 0 &&
      !PRESET_VOICES.some(
        (p) => p.label.toLowerCase() === v.trim().toLowerCase(),
      ),
  );

  const handleSubmit = (event: React.FormEvent) => {
    event.preventDefault();
    onSave({
      defaultVoiceLabel: voiceLabel.trim(),
      defaultVoiceMode: voiceMode,
      keepMyVoice,
      defaultVoiceProgram: voiceProgram,
    });
    onClose();
  };

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="app-prefs-title"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal-panel app-prefs-modal">
        <div className="modal-header">
          <div className="sidebar-title-row">
            <SlidersHorizontal size={16} />
            <h2 id="app-prefs-title">Préférences de l&apos;application</h2>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Fermer"
          >
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit}>
          <div className="modal-body">
            <div className="prefs-section">
              <div className="prefs-label-row">
                <strong>Mon pupitre par défaut</strong>
                <span className="muted-hint">
                  Commun à tous vos Books et partitions
                </span>
              </div>

              <div className="prefs-voice-chips">
                {PRESET_VOICES.map((preset) => {
                  const selected =
                    voiceLabel.trim().toLowerCase() ===
                    preset.label.toLowerCase();
                  return (
                    <button
                      key={preset.display}
                      type="button"
                      className={`chip-toggle ${selected ? "active" : ""}`}
                      onClick={() => setVoiceLabel(preset.label)}
                    >
                      {preset.display}
                    </button>
                  );
                })}
                {extraVoices.map((label) => {
                  const selected =
                    voiceLabel.trim().toLowerCase() === label.toLowerCase();
                  return (
                    <button
                      key={label}
                      type="button"
                      className={`chip-toggle ${selected ? "active" : ""}`}
                      onClick={() => setVoiceLabel(label)}
                    >
                      {label}
                    </button>
                  );
                })}
              </div>

              <label className="form-field compact">
                <span>Ou nom de pupitre personnalisé</span>
                <input
                  type="text"
                  value={voiceLabel}
                  onChange={(e) => setVoiceLabel(e.target.value)}
                  placeholder="Ex. Soprano 1, Mezzo, Baryton…"
                />
              </label>
            </div>

            {voiceLabel.trim().length > 0 && (
              <div className="prefs-section">
                <div className="prefs-label-row">
                  <strong>Mode d&apos;écoute de mon pupitre</strong>
                </div>
                <div className="omr-mode-switch two-cols" role="radiogroup">
                  <button
                    type="button"
                    role="radio"
                    aria-checked={voiceMode === "focus"}
                    className={`omr-mode-btn ${voiceMode === "focus" ? "active" : ""}`}
                    onClick={() => setVoiceMode("focus")}
                    title="Votre voix ressort au-dessus du reste du chœur"
                  >
                    En avant (A)
                  </button>
                  <button
                    type="button"
                    role="radio"
                    aria-checked={voiceMode === "solo"}
                    className={`omr-mode-btn ${voiceMode === "solo" ? "active" : ""}`}
                    onClick={() => setVoiceMode("solo")}
                    title="Seule votre voix est entendue"
                  >
                    Solo (S)
                  </button>
                </div>
              </div>
            )}

            <div className="prefs-section">
              <div className="prefs-label-row">
                <strong>Son des voix</strong>
                <span className="muted-hint">Timbre appliqué à chaque ouverture de morceau</span>
              </div>
              <div className="prefs-voice-chips" role="radiogroup" aria-label="Timbre des voix">
                {VOICE_TIMBRES.map((t) => (
                  <button
                    key={t.label}
                    type="button"
                    role="radio"
                    aria-checked={voiceProgram === t.program}
                    className={`chip-toggle ${voiceProgram === t.program ? "active" : ""}`}
                    onClick={() => setVoiceProgram(t.program)}
                    title={t.hint}
                  >
                    {t.label}
                  </button>
                ))}
              </div>

              {banks ? (
                <>
                  <label className="form-field compact">
                    <span>Banque de sons</span>
                    <select
                      value={banks.active ?? ""}
                      disabled={bankBusy}
                      onChange={(e) => void chooseBank(e.target.value || null)}
                    >
                      <option value="">Synthétiseur intégré (léger)</option>
                      {banks.banks.map((b) => (
                        <option key={b.file_name} value={b.file_name}>
                          {b.display_name} ({Math.round(b.size_bytes / 1_048_576)} Mo)
                        </option>
                      ))}
                    </select>
                  </label>
                  <div className="prefs-bank-row">
                    <span className="muted-hint">
                      Les vraies voix enregistrées s&apos;entendent avec les timbres Chœur « Aah »
                      ou Voix « Ooh ». Le changement est immédiat : lancez la lecture pour comparer.
                    </span>
                    <button
                      type="button"
                      className="secondary-btn"
                      disabled={bankBusy}
                      onClick={() => void addBank()}
                    >
                      <Plus size={13} />
                      <span>Ajouter une banque de sons…</span>
                    </button>
                  </div>
                </>
              ) : (
                <span className="muted-hint">
                  Les banques de vraies voix sont disponibles dans l&apos;application de bureau.
                </span>
              )}
              {bankError && <div className="omr-warning-box error">{bankError}</div>}
            </div>

            {adapter.capabilities.supportsAssistantConnector && (
              <ClaudeDesktopSection adapter={adapter} />
            )}

            <label className="keep-voice-toggle">
              <input
                type="checkbox"
                checked={keepMyVoice}
                onChange={(e) => setKeepMyVoice(e.target.checked)}
              />
              <span>
                Appliquer automatiquement mon pupitre par défaut à chaque
                ouverture de morceau
              </span>
            </label>
          </div>

          <div className="modal-footer">
            <button type="button" className="secondary-btn" onClick={onClose}>
              Annuler
            </button>
            <button type="submit" className="primary-btn">
              <Check size={14} />
              <span>Enregistrer</span>
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
