import { describe, expect, it } from "vitest";
import { SINGING_VOICES, defaultVoiceFor, voiceById, voiceSingsLanguage } from "./singingVoices";

describe("voix de chant", () => {
  it("donne une voix par défaut du catalogue à chaque pupitre", () => {
    expect(defaultVoiceFor("S.")).toBe("chiaki");
    expect(defaultVoiceFor("Ténor")).toBe("tiger_fresh");
    expect(defaultVoiceFor("Basse")).toBe("canary_arc");
    for (const label of ["S.", "Ténor", "Basse"]) expect(voiceById(defaultVoiceFor(label))).toBeDefined();
  });

  it("filtre les voix par langue chantée", () => {
    const enOnly = { ...SINGING_VOICES[0], languages: ["en" as const] };
    expect(voiceSingsLanguage(enOnly, "en")).toBe(true);
    expect(voiceSingsLanguage(enOnly, "fr")).toBe(false);
    // Automatique : la langue n'est connue qu'à la génération, il faut les deux.
    expect(voiceSingsLanguage(enOnly, "auto")).toBe(false);
    expect(voiceSingsLanguage(SINGING_VOICES[0], "auto")).toBe(true);
  });
});
