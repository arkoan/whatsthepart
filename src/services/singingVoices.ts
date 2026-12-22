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
}

export const SINGING_VOICES: SingingVoice[] = [
  { id: "chiaki", name: "CHiAKi", gender: "femme", range: "soprano, alto" },
  { id: "tiger_fresh", name: "TIGER Fresh", gender: "homme", range: "ténor" },
  { id: "tiger_disco", name: "TIGER Disco", gender: "homme", range: "ténor" },
  { id: "tiger_electric", name: "TIGER Electric", gender: "homme", range: "ténor" },
  { id: "tiger_vinyl", name: "TIGER Vinyl", gender: "homme", range: "ténor" },
  { id: "tiger_mystic", name: "TIGER Mystic", gender: "homme", range: "ténor, voix douce" },
  { id: "tiger_glam", name: "TIGER Glam", gender: "homme", range: "ténor, voix puissante" },
  { id: "tiger_royal", name: "TIGER Royal", gender: "homme", range: "ténor aigu, voix de tête" },
  { id: "canary_arc", name: "Canary Arc", gender: "homme", range: "baryton, basse" },
  { id: "canary_spark", name: "Canary Spark", gender: "homme", range: "baryton, basse" },
  { id: "canary_voltage", name: "Canary Voltage", gender: "homme", range: "baryton, basse" },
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
