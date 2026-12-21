import { describe, expect, it } from "vitest";
import {
  buildLoopTimeline,
  buildPerformanceTimeline,
  countInClicks,
  expandMeasureOrder,
  measureClicks,
  parseMeasureStructure,
  perfToScore,
  scoreToPerf,
  type MeasureStructure,
} from "./performance";

function score(measures: string[]): string {
  const body = measures.map((m, i) => `<measure number="${i + 1}">${m}<note/></measure>`).join("\n");
  return `<score-partwise><part id="P1">${body}</part><part id="P2"><measure number="1"/></part></score-partwise>`;
}

const FWD = '<barline location="left"><repeat direction="forward"/></barline>';
const BWD = '<barline location="right"><repeat direction="backward"/></barline>';
const end = (n: string, type = "start") => `<barline><ending number="${n}" type="${type}"/></barline>`;

function order(measures: string[]): number[] {
  return expandMeasureOrder(parseMeasureStructure(score(measures))).map((i) => i + 1);
}

describe("déroulé des reprises", () => {
  it("joue deux fois une section reprise", () => {
    expect(order(["", FWD, BWD, ""])).toEqual([1, 2, 3, 2, 3, 4]);
  });

  it("reprend depuis le début sans barre ouvrante", () => {
    expect(order(["", BWD, ""])).toEqual([1, 2, 1, 2, 3]);
  });

  it("respecte times=3", () => {
    const bwd3 = '<barline><repeat direction="backward" times="3"/></barline>';
    expect(order([FWD, bwd3, ""])).toEqual([1, 2, 1, 2, 1, 2, 3]);
  });

  it("gère les 1re et 2e fois", () => {
    expect(
      order([FWD, "", end("1") + BWD + end("1", "stop"), end("2") + end("2", "discontinue"), ""]),
    ).toEqual([1, 2, 3, 1, 2, 4, 5]);
  });

  it("gère une volta « 1, 2. » puis « 3. » avec times=3", () => {
    const bwd3 = '<barline><repeat direction="backward" times="3"/></barline>';
    expect(order(["", end("1, 2") + bwd3 + end("1, 2", "stop"), end("3") + end("3", "stop")])).toEqual(
      [1, 2, 1, 2, 1, 3],
    );
  });

  it("enchaîne deux sections reprises avec voltas", () => {
    const section = [FWD, end("1") + BWD + end("1", "stop"), end("2") + end("2", "stop")];
    expect(order([...section, ...section])).toEqual([1, 2, 1, 3, 4, 5, 4, 6]);
  });

  it("D.C. al Fine : reprise du début sans reprises, arrêt au Fine", () => {
    const fine = '<direction><direction-type><words>Fine</words></direction-type></direction>';
    const dc = '<direction><direction-type><words>D.C. al Fine</words></direction-type></direction>';
    expect(order([FWD, BWD + fine, "", dc])).toEqual([1, 2, 1, 2, 3, 4, 1, 2]);
  });

  it("D.S. al Coda via les attributs <sound>", () => {
    const segno = '<direction><direction-type><segno/></direction-type><sound segno="s"/></direction>';
    const toCoda = '<direction><direction-type><words>To Coda</words></direction-type><sound tocoda="c"/></direction>';
    const ds = '<direction><sound dalsegno="s"/></direction>';
    const coda = '<direction><direction-type><coda/></direction-type><sound coda="c"/></direction>';
    expect(order(["", segno, toCoda, ds, coda])).toEqual([1, 2, 3, 4, 2, 3, 5]);
  });

  it("lit les chiffrages et les repères imprimés", () => {
    const s = parseMeasureStructure(
      score([
        "<attributes><time><beats>6</beats><beat-type>8</beat-type></time></attributes>",
        '<direction><direction-type><rehearsal>A</rehearsal></direction-type></direction>',
      ]),
    );
    expect(s.map((m) => [m.timeBeats, m.timeBeatType])).toEqual([
      [6, 8],
      [6, 8],
    ]);
    expect(s[1].rehearsal).toBe("A");
  });

  it("une boucle infinie de structure incohérente est bornée", () => {
    const broken: MeasureStructure[] = parseMeasureStructure(score([BWD, BWD]));
    broken.forEach((m) => (m.repeatTimes = 1000));
    expect(expandMeasureOrder(broken).length).toBeLessThan(200);
  });
});

describe("frise d'exécution", () => {
  const measures = [
    { startBeat: 0, endBeat: 4 },
    { startBeat: 4, endBeat: 8 },
    { startBeat: 8, endBeat: 12 },
  ];
  const structure = parseMeasureStructure(score(["", BWD, ""]));
  const tl = buildPerformanceTimeline(measures, structure);

  it("déplie les reprises", () => {
    expect(tl.totalPerfBeats).toBe(20);
    expect(tl.segments.map((s) => s.measureIndex)).toEqual([0, 1, 0, 1, 2]);
  });

  it("convertit exécution → partition", () => {
    expect(perfToScore(tl, 2)).toBe(2);
    expect(perfToScore(tl, 9)).toBe(1);
    expect(perfToScore(tl, 17)).toBe(9);
    expect(perfToScore(tl, -3)).toBe(0);
    expect(perfToScore(tl, 99)).toBe(12);
  });

  it("choisit l'occurrence la plus proche de la position actuelle", () => {
    expect(scoreToPerf(tl, 5)).toBe(5);
    expect(scoreToPerf(tl, 5, 12)).toBe(13);
    expect(scoreToPerf(tl, 9, 0)).toBe(17);
  });

  it("reste linéaire si la structure ne correspond pas aux mesures affichées", () => {
    const linear = buildPerformanceTimeline(measures, structure.slice(0, 2));
    expect(linear.totalPerfBeats).toBe(12);
  });

  it("construit une boucle A–B", () => {
    const loop = buildLoopTimeline(measures, 2, 1);
    expect(loop.segments.map((s) => s.measureIndex)).toEqual([1, 2]);
    expect(loop.totalPerfBeats).toBe(8);
  });
});

describe("métronome", () => {
  it("bat les noires en 4/4 avec accent sur le 1er temps", () => {
    expect(measureClicks(4, 4, 4)).toEqual([
      { offset: 0, accent: true },
      { offset: 1, accent: false },
      { offset: 2, accent: false },
      { offset: 3, accent: false },
    ]);
  });

  it("bat la noire pointée en 6/8", () => {
    expect(measureClicks(3, 6, 8).map((c) => c.offset)).toEqual([0, 1.5]);
  });

  it("aligne les clics d'une levée sur la fin de la mesure", () => {
    expect(measureClicks(1, 4, 4)).toEqual([{ offset: 0, accent: false }]);
    expect(measureClicks(2, 3, 4).map((c) => c.offset)).toEqual([0, 1]);
  });

  it("décompte une mesure avant le départ", () => {
    expect(countInClicks(3, 4)).toEqual([
      { offset: -3, accent: true },
      { offset: -2, accent: false },
      { offset: -1, accent: false },
    ]);
    expect(countInClicks(6, 8).map((c) => c.offset)).toEqual([-3, -1.5]);
  });
});
