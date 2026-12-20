import { useEffect, useState } from "react";
import { Check, SlidersHorizontal, X } from "lucide-react";

export interface AppPreferences {
  defaultVoiceLabel: string;
  defaultVoiceMode: "focus" | "solo";
  keepMyVoice: boolean;
}

export const DEFAULT_APP_PREFERENCES: AppPreferences = {
  defaultVoiceLabel: "",
  defaultVoiceMode: "focus",
  keepMyVoice: true,
};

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
  preferences: AppPreferences;
  availableVoiceLabels: string[];
  onClose: () => void;
  onSave: (next: AppPreferences) => void;
}

export function AppPreferencesModal({
  isOpen,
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

  useEffect(() => {
    if (!isOpen) return;
    setVoiceLabel(preferences.defaultVoiceLabel);
    setVoiceMode(preferences.defaultVoiceMode);
    setKeepMyVoice(preferences.keepMyVoice);
  }, [isOpen, preferences]);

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
