import type { VerovioToolkit } from "verovio/esm";
import type { MeasureEntry, NoteEntry } from "../types/choral";
import { parseMusicXmlInfo } from "./musicxml";

export interface VerovioRenderResult {
  pages: string[];
  notes: NoteEntry[];
  measures: MeasureEntry[];
  totalBeats: number;
  version: string;
}

export interface VerovioRenderOptions {
  /** Largeur cible de page en unités Verovio (1/10 mm ≈ px à 100%) */
  pageWidth?: number;
  /** Hauteur de page (ignorée en mode défilement continu) */
  pageHeight?: number;
  /** Échelle d'affichage (ex. 40 = standard lisible pupitre) */
  scale?: number;
  /** Mode continu (1 seule longue page) ou paginé */
  continuous?: boolean;
}

let toolkitPromise: Promise<VerovioToolkit> | null = null;

/**
 * Initialise une instance singleton de `VerovioToolkit` (module WASM chargé en lazy chunk).
 */
export async function getVerovioToolkit(): Promise<VerovioToolkit> {
  if (!toolkitPromise) {
    toolkitPromise = (async () => {
      const [{ default: createVerovioModule }, { VerovioToolkit: ToolkitCtor }] =
        await Promise.all([import("verovio/wasm"), import("verovio/esm")]);
      const verovioModule = await createVerovioModule();
      return new ToolkitCtor(verovioModule);
    })().catch((err) => {
      toolkitPromise = null;
      throw err;
    });
  }
  return toolkitPromise;
}

/**
 * Charge un document MusicXML dans Verovio WASM, génère les pages SVG interactives
 * et construit le `NoteIndex` (`id` SVG ↔ `partId`, `measureNumber`, `beatPosition`, `midiPitch`).
 */
export async function renderMusicXmlWithVerovio(
  musicxml: string,
  options: VerovioRenderOptions = {},
): Promise<VerovioRenderResult> {
  const toolkit = await getVerovioToolkit();
  const {
    pageWidth = 2100,
    pageHeight = 2970,
    scale = 42,
    continuous = true,
  } = options;

  const info = parseMusicXmlInfo(musicxml);

  const hasEncodedSystemBreaks =
    musicxml.includes('new-system="yes"') || musicxml.includes("new-system='yes'");

  toolkit.setOptions({
    pageWidth,
    pageHeight: continuous ? 60000 : pageHeight,
    scale,
    adjustPageHeight: true,
    breaks: hasEncodedSystemBreaks ? "line" : "auto",
    footer: "none",
    header: "none",
    svgViewBox: true,
    svgAdditionalAttribute: ["note@pname", "note@oct"],
  });

  const loaded = toolkit.loadData(musicxml);
  if (!loaded) {
    const logMsg = toolkit.getLog();
    throw new Error(
      `Verovio n'a pas pu charger ce fichier MusicXML.${logMsg ? ` (${logMsg})` : ""}`,
    );
  }

  // Requis par Verovio avant `getMIDIValuesForElement` et `renderToTimemap`.
  toolkit.renderToMIDI();

  const pageCount = toolkit.getPageCount();
  const pages: string[] = [];
  for (let page = 1; page <= pageCount; page += 1) {
    pages.push(toolkit.renderToSVG(page, false));
  }

  // Extraction des liaisons de prolongation (`<tie startid="#A" endid="#B"/>`) depuis le MEI
  // produit par Verovio : `renderToTimemap` inclut toutes les notes liées dans `on`, donc le MEI
  // fait foi pour fusionner les durées audio et éviter toute double attaque.
  const meiXml = toolkit.getMEI();
  const tieNextById = new Map<string, string>();
  // Liaisons de phrasé (`<slur startid endid>`) : les notes qu'elles couvrent sont jouées liées.
  const slurs: Array<{ start: string; end: string }> = [];
  for (const m of meiXml.matchAll(/<slur\b[^>]*>/g)) {
    const s = m[0].match(/\bstartid="#([^"]+)"/);
    const e = m[0].match(/\bendid="#([^"]+)"/);
    if (s && e) slurs.push({ start: s[1], end: e[1] });
  }
  const tiedContinuationIds = new Set<string>();
  const tieTagRegex = /<tie\b[^>]*>/g;
  let tieMatch: RegExpExecArray | null;
  while ((tieMatch = tieTagRegex.exec(meiXml)) !== null) {
    const tag = tieMatch[0];
    const startMatch = tag.match(/\bstartid="#([^"]+)"/);
    const endMatch = tag.match(/\bendid="#([^"]+)"/);
    if (startMatch && endMatch) {
      tieNextById.set(startMatch[1], endMatch[1]);
      tiedContinuationIds.add(endMatch[1]);
    }
  }

  const pitchById = midiPitchesFromMei(meiXml);

  // Construction de la carte temporelle (qstamp = position en noires depuis le début)
  const timemap = toolkit.renderToTimemap({ includeMeasures: true });
  const onsetBeatById = new Map<string, number>();
  const durationBeatById = new Map<string, number>();
  const measureStartBeatById = new Map<string, number>();
  // Durée réelle de chaque mesure (1re occurrence). Verovio déplie les reprises dans sa carte
  // temporelle : la mesure suivante dans la partition ne commence donc pas forcément à la fin
  // de la précédente (ex. après `:||`, la mesure 3 démarre à 16 et non à 8).
  const measureDurationById = new Map<string, number>();
  let openMeasure: { id: string; start: number } | null = null;
  let maxBeat = 0;

  for (const entry of timemap) {
    const beat = typeof entry.qstamp === "number" ? entry.qstamp : 0;
    if (beat > maxBeat) {
      maxBeat = beat;
    }
    const measureOn = (entry as { measureOn?: string }).measureOn;
    if (typeof measureOn === "string") {
      if (openMeasure && !measureDurationById.has(openMeasure.id) && beat > openMeasure.start) {
        measureDurationById.set(openMeasure.id, beat - openMeasure.start);
      }
      openMeasure = { id: measureOn, start: beat };
    }
    if (typeof measureOn === "string" && !measureStartBeatById.has(measureOn)) {
      measureStartBeatById.set(measureOn, beat);
    }
    if (entry.on) {
      for (const id of entry.on) {
        if (!onsetBeatById.has(id)) {
          onsetBeatById.set(id, beat);
        }
      }
    }
    if (entry.off) {
      for (const id of entry.off) {
        const start = onsetBeatById.get(id);
        if (start !== undefined && beat >= start) {
          durationBeatById.set(id, Math.max(0.0625, beat - start));
        }
      }
    }
  }

  // Parcours des SVG rendus pour associer chaque `<g class="note" id="...">`
  // à sa portée (`partId`) et à son numéro de mesure (`measureNumber`).
  const domParser = new DOMParser();
  const notes: NoteEntry[] = [];
  const rawMeasures: Array<{
    measureNumber: number;
    elementId: string | null;
    pageIndex: number;
    startBeat: number | undefined;
    minNoteBeat: number | undefined;
    maxNoteEndBeat: number | undefined;
  }> = [];
  const seenIds = new Set<string>();
  let runningMeasureNumber = 0;

  for (let pageIndex = 0; pageIndex < pages.length; pageIndex += 1) {
    const svgString = pages[pageIndex];
    const svgDoc = domParser.parseFromString(svgString, "image/svg+xml");
    const measureNodes = Array.from(svgDoc.querySelectorAll("g.measure"));

    for (const measureEl of measureNodes) {
      runningMeasureNumber += 1;
      const measureId = measureEl.getAttribute("id");
      let minNoteBeat: number | undefined;
      let maxNoteEndBeat: number | undefined;
      const staves = Array.from(measureEl.querySelectorAll(":scope > g.staff"));

      staves.forEach((staffEl, staffIdx) => {
        const partId =
          info.staffToPartId[staffIdx] ??
          info.parts[staffIdx]?.part_id ??
          info.parts[0]?.part_id ??
          "P1";

        const noteEls = Array.from(staffEl.querySelectorAll("g.note[id]"));
        for (const noteEl of noteEls) {
          const id = noteEl.getAttribute("id");
          if (!id || seenIds.has(id)) continue;
          seenIds.add(id);

          // Hauteur lue dans le MEI (≈ 1 ms pour toute la partition) ; le moteur n'est
          // interrogé note par note qu'en dernier recours (≈ 0,1 ms par note).
          const meiPitch = pitchById.get(id);
          const midiInfo =
            meiPitch !== undefined ? { pitch: meiPitch } : toolkit.getMIDIValuesForElement(id);
          if (
            !midiInfo ||
            typeof midiInfo.pitch !== "number" ||
            midiInfo.pitch <= 0
          ) {
            continue;
          }

          const isTiedContinuation =
            tiedContinuationIds.has(id) ||
            (onsetBeatById.size > 0 && !onsetBeatById.has(id));

          let beatPosition = onsetBeatById.get(id);
          let durationBeats = durationBeatById.get(id);

          if (beatPosition === undefined || durationBeats === undefined) {
            const times = toolkit.getTimesForElement(id);
            if (times?.qfracOn && times.qfracOn[1] > 0) {
              beatPosition = times.qfracOn[0] / times.qfracOn[1];
            }
            if (times?.qfracDuration && times.qfracDuration[1] > 0) {
              durationBeats = times.qfracDuration[0] / times.qfracDuration[1];
            }
          }

          const finalBeat = beatPosition ?? 0;
          const finalDuration = Math.max(0.0625, durationBeats ?? 1);
          if (finalBeat + finalDuration > maxBeat) {
            maxBeat = finalBeat + finalDuration;
          }
          if (minNoteBeat === undefined || finalBeat < minNoteBeat) {
            minNoteBeat = finalBeat;
          }
          if (
            maxNoteEndBeat === undefined ||
            finalBeat + finalDuration > maxNoteEndBeat
          ) {
            maxNoteEndBeat = finalBeat + finalDuration;
          }

          notes.push({
            id,
            partId,
            measureNumber: runningMeasureNumber,
            beatPosition: finalBeat,
            durationBeats: finalDuration,
            midiPitch: Math.round(midiInfo.pitch),
            isTiedContinuation,
          });
        }
      });

      rawMeasures.push({
        measureNumber: runningMeasureNumber,
        elementId: measureId,
        pageIndex,
        startBeat:
          measureId !== null ? measureStartBeatById.get(measureId) : undefined,
        minNoteBeat,
        maxNoteEndBeat,
      });
    }
  }

  const totalBeats = Math.max(4, maxBeat);
  const measures: MeasureEntry[] = rawMeasures.map((raw, idx) => {
    const fallbackStart =
      raw.startBeat ??
      raw.minNoteBeat ??
      (idx === 0 ? 0 : rawMeasures[idx - 1]?.maxNoteEndBeat ?? 0);
    return {
      measureNumber: raw.measureNumber,
      elementId: raw.elementId,
      pageIndex: raw.pageIndex,
      startBeat: fallbackStart,
      endBeat: raw.maxNoteEndBeat ?? fallbackStart,
    };
  });
  if (openMeasure && !measureDurationById.has(openMeasure.id) && maxBeat > openMeasure.start) {
    measureDurationById.set(openMeasure.id, maxBeat - openMeasure.start);
  }
  for (let i = 0; i < measures.length; i += 1) {
    const ownDuration =
      measures[i].elementId !== null ? measureDurationById.get(measures[i].elementId!) : undefined;
    const nextStart =
      i + 1 < measures.length ? measures[i + 1].startBeat : totalBeats;
    const end = ownDuration !== undefined ? measures[i].startBeat + ownDuration : nextStart;
    measures[i].endBeat = Math.max(measures[i].startBeat + 0.25, end);
  }

  slursOnSamePitchAsTies(notes, slurs, tieNextById);
  markLegato(notes, slurs);

  // Calcule la durée audio cumulée (`soundDurationBeats`) pour chaque note qui démarre une liaison `<tie>`.
  if (tieNextById.size > 0) {
    const noteById = new Map<string, NoteEntry>();
    for (const n of notes) {
      noteById.set(n.id, n);
    }

    for (const note of notes) {
      if (note.isTiedContinuation) continue;
      if (!tieNextById.has(note.id)) continue;

      let endBeat = note.beatPosition + note.durationBeats;
      let cursorId: string | undefined = tieNextById.get(note.id);
      const visited = new Set<string>([note.id]);

      while (cursorId && !visited.has(cursorId)) {
        visited.add(cursorId);
        const tiedNote = noteById.get(cursorId);
        if (!tiedNote) break;
        const candidateEnd = tiedNote.beatPosition + tiedNote.durationBeats;
        if (candidateEnd > endBeat) {
          endBeat = candidateEnd;
        }
        cursorId = tieNextById.get(cursorId);
      }

      note.soundDurationBeats = Math.max(
        note.durationBeats,
        endBeat - note.beatPosition,
      );
    }
  }

  return {
    pages,
    notes,
    measures,
    totalBeats,
    version: toolkit.getVersion(),
  };
}

const PNAME_SEMITONES: Record<string, number> = { c: 0, d: 2, e: 4, f: 5, g: 7, a: 9, b: 11 };
const ACCID_SEMITONES: Record<string, number> = {
  s: 1,
  f: -1,
  ss: 2,
  x: 2,
  ff: -2,
  n: 0,
  ts: 3,
  tf: -3,
};

/**
 * Hauteur MIDI de chaque note d'après le MEI produit par Verovio (`pname`, `oct`, altération
 * écrite ou implicite `accid.ges`, sur la note ou sur son `<accid>`). Vérifié identique à
 * `getMIDIValuesForElement` sur plusieurs milliers de notes.
 */
export function midiPitchesFromMei(mei: string): Map<string, number> {
  const map = new Map<string, number>();
  const re = /<note\b([^>]*?)(\/>|>([\s\S]*?)<\/note>)/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(mei)) !== null) {
    const attrs = m[1];
    const body = m[3] ?? "";
    const id = attrs.match(/xml:id="([^"]+)"/)?.[1];
    const pname = attrs.match(/\bpname="([a-g])"/)?.[1];
    const oct = attrs.match(/\boct="(-?\d+)"/)?.[1];
    if (!id || !pname || oct === undefined) continue;
    const accid =
      attrs.match(/\baccid\.ges="(\w+)"/)?.[1] ??
      attrs.match(/\baccid="(\w+)"/)?.[1] ??
      body.match(/accid\.ges="(\w+)"/)?.[1] ??
      body.match(/\baccid="(\w+)"/)?.[1];
    const alter = accid ? (ACCID_SEMITONES[accid] ?? 0) : 0;
    map.set(id, (Number(oct) + 1) * 12 + PNAME_SEMITONES[pname] + alter);
  }
  return map;
}

/**
 * Marque `legato` les notes couvertes par une liaison de phrasé, de sa note de départ jusqu'à
 * l'avant-dernière (la dernière garde sa respiration normale), dans le même pupitre.
 */
export function markLegato(notes: NoteEntry[], slurs: Array<{ start: string; end: string }>): void {
  if (slurs.length === 0) return;
  const byId = new Map(notes.map((n) => [n.id, n]));
  for (const { start, end } of slurs) {
    const a = byId.get(start);
    const b = byId.get(end);
    if (!a || !b || a.partId !== b.partId) continue;
    const from = Math.min(a.beatPosition, b.beatPosition);
    const to = Math.max(a.beatPosition, b.beatPosition);
    for (const n of notes) {
      if (n.partId === a.partId && n.beatPosition >= from - 1e-6 && n.beatPosition < to - 1e-6) {
        n.legato = true;
      }
    }
  }
}

/**
 * Liaison de phrasé entre deux notes voisines de même hauteur : à l'oreille, c'est une note
 * tenue. Elle est jouée comme une liaison de prolongation (un seul son).
 */
export function slursOnSamePitchAsTies(
  notes: NoteEntry[],
  slurs: Array<{ start: string; end: string }>,
  tieNextById: Map<string, string>,
): void {
  if (slurs.length === 0) return;
  const byId = new Map(notes.map((n) => [n.id, n]));
  for (const { start, end } of slurs) {
    const a = byId.get(start);
    const b = byId.get(end);
    if (!a || !b || a === b || a.partId !== b.partId || a.midiPitch !== b.midiPitch) continue;
    if (Math.abs(a.beatPosition + a.durationBeats - b.beatPosition) > 1e-6) continue;
    if (tieNextById.has(a.id)) continue;
    tieNextById.set(a.id, b.id);
    b.isTiedContinuation = true;
  }
}
