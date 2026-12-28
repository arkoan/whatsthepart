import { describe, expect, it } from "vitest";
import { wordsOf, suspiciousLyricMeasures, type SungNote } from "./tools";

const n = (measure: number, text?: string, syllabic = "single", extend = false): SungNote => ({
  measure,
  lyric: text === undefined ? null : { text, syllabic, extend },
});

describe("suspiciousLyricMeasures", () => {
  it("signale plusieurs mots sous une seule note", () => {
    const flags = suspiciousLyricMeasures([n(1, "Ave"), n(2, "gratia plena")]);
    expect(flags).toEqual([{ measure: 2, reason: "plusieurs mots sous une seule note" }]);
  });

  it("signale une note sans parole entre deux paroles", () => {
    const flags = suspiciousLyricMeasures([n(3, "Do"), n(3), n(3, "mi")]);
    expect(flags.map((f) => f.measure)).toEqual([3]);
  });

  it("accepte les mélismes et les mots coupés", () => {
    expect(
      suspiciousLyricMeasures([
        n(1, "Glo", "begin"), n(1), n(1, "ri", "middle"), n(2, "a", "end", true), n(2), n(2, "in"),
      ]),
    ).toEqual([]);
  });

  it("ignore les notes avant la première parole (introduction sans texte)", () => {
    expect(suspiciousLyricMeasures([n(1), n(1), n(2, "Ky", "begin"), n(2, "ri", "end")])).toEqual([]);
  });
});

describe("wordsOf", () => {
  const n = (measure: number, text: string, syllabic: string) => ({ measure, lyric: { text, syllabic, extend: false } });
  it("reconstitue les mots coupés en syllabes, même par-dessus la barre", () => {
    const words = wordsOf([
      n(1, "Glo", "begin"),
      n(1, "ri", "middle"),
      { measure: 1, lyric: null },
      n(2, "a", "end"),
      n(2, "in", "single"),
      n(3, "ex", "begin"),
      n(3, "cel", "middle"),
      n(3, "sis", "end"),
    ]);
    expect(words).toEqual([
      { word: "Gloria", measure: 1 },
      { word: "in", measure: 2 },
      { word: "excelsis", measure: 3 },
    ]);
  });
});
