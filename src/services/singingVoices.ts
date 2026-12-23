/**
 * Voix de chant proposées dans la fenêtre de génération (même liste côté natif,
 * `VOICES` dans `src-tauri/src/singing_app.rs`).
 */
export interface SingingVoice {
  id: string;
  name: string;
  gender: "femme" | "homme";
  /** Pupitres pour lesquels la voix convient le mieux. */
  range: string;
  /** Éléments à télécharger pour cette voix (identifiants des ressources de chant). */
  resources: string[];
  /** Langues chantées. */
  languages: Array<"en" | "fr">;
}

const WOMEN = { resources: ["women"], languages: ["en", "fr"] as Array<"en" | "fr"> };
const MEN = { resources: ["men-core", "men"], languages: ["en", "fr"] as Array<"en" | "fr"> };

export const SINGING_VOICES: SingingVoice[] = [
  { id: "chiaki", name: "CHiAKi", gender: "femme", range: "soprano, alto", ...WOMEN },
  { id: "tiger_fresh", name: "TIGER Fresh", gender: "homme", range: "ténor", ...MEN },
  { id: "tiger_disco", name: "TIGER Disco", gender: "homme", range: "ténor", ...MEN },
  { id: "tiger_electric", name: "TIGER Electric", gender: "homme", range: "ténor", ...MEN },
  { id: "tiger_vinyl", name: "TIGER Vinyl", gender: "homme", range: "ténor", ...MEN },
  { id: "tiger_mystic", name: "TIGER Mystic", gender: "homme", range: "ténor, voix douce", ...MEN },
  { id: "tiger_glam", name: "TIGER Glam", gender: "homme", range: "ténor, voix puissante", ...MEN },
  { id: "tiger_royal", name: "TIGER Royal", gender: "homme", range: "ténor aigu, voix de tête", ...MEN },
  { id: "canary_arc", name: "Canary Arc", gender: "homme", range: "baryton, basse", ...MEN },
  { id: "canary_spark", name: "Canary Spark", gender: "homme", range: "baryton, basse", ...MEN },
  { id: "canary_voltage", name: "Canary Voltage", gender: "homme", range: "baryton, basse", ...MEN },
];

/** Voix par défaut d'un pupitre, d'après son nom. */
export function defaultVoiceFor(label: string): string {
  const l = label.toLowerCase();
  if (["ténor", "tenor", "tén", "ten."].some((k) => l.includes(k))) return "tiger_fresh";
  if (["baryton", "bariton", "basse", "bass"].some((k) => l.includes(k))) return "canary_arc";
  return "chiaki";
}

export function voiceById(id: string | undefined): SingingVoice | undefined {
  return SINGING_VOICES.find((v) => v.id === id);
}

/** Ressource toujours nécessaire : la prononciation de l'anglais (aussi utilisée pour détecter la langue). */
export const COMMON_SINGING_RESOURCES = ["dict-en"];

/** La voix chante-t-elle la langue choisie (« auto » : il faut le français et l'anglais) ? */
export function voiceSingsLanguage(voice: SingingVoice, language: string): boolean {
  if (language === "en" || language === "fr") return voice.languages.includes(language);
  return voice.languages.includes("en") && voice.languages.includes("fr");
}

/**
 * Niveaux d'interprétation proposés pour chaque pupitre : de la ligne parfaitement droite au
 * chant le plus expressif (vibrato, attaques, liaisons). Le centre de chaque note reste juste à
 * tous les niveaux.
 */
export const EXPRESSION_LEVELS = [
  { level: 0, label: "Droit" },
  { level: 1, label: "Sobre" },
  { level: 2, label: "Naturel" },
  { level: 3, label: "Expressif" },
  { level: 4, label: "Très expressif" },
] as const;

export const DEFAULT_EXPRESSION = 2;
