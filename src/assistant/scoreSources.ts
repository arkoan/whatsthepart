/**
 * Morceaux lus sans être ouverts (outils de l'assistant sur tout un Book) : MusicXML, pupitres,
 * mesures et images de l'original, gardés en mémoire tant que le fichier ne change pas.
 */
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type { BookItem, OmrMeasureMap, SourcePdfPagePreview } from "../types/choral";
import type { MeasureContext } from "../hooks/useScoreEditor";
import { buildProjectMetaFromMusicXml } from "../services/musicxml";

export interface ScoreImages {
  pages: SourcePdfPagePreview[];
  map: OmrMeasureMap | null;
}

/** Morceau vu par les outils (affiché ou lu en arrière-plan). */
export interface ScoreSource {
  bookId: string | null;
  scoreId: string | null;
  filePath: string | null;
  title: string;
  parts: Array<{ part_id: string; label: string }>;
  musicxml: string;
  totalMeasures: number;
  locked: boolean;
  /** Morceau affiché dans l'application (seul modifiable). */
  isOpen: boolean;
  images(): Promise<ScoreImages>;
  readMeasure(partId: string, measureNumber: number): Promise<MeasureContext>;
}

/** Nombre de mesures (premier pupitre) d'un MusicXML. */
export function countMeasures(musicxml: string): number {
  const doc = new DOMParser().parseFromString(musicxml, "application/xml");
  const part = doc.getElementsByTagName("part")[0];
  if (!part) return 0;
  return Array.from(part.children).filter((c) => c.tagName === "measure").length;
}

/** Lecture d'une mesure dans un MusicXML donné (même chemin que l'éditeur de partition). */
export async function readMeasureFromXml(
  adapter: PlatformAdapter,
  musicxml: string,
  partId: string,
  measureNumber: number,
): Promise<MeasureContext> {
  const res = await adapter.omrReanalyzeMeasure(
    "",
    partId,
    measureNumber,
    {
      mask_lyrics: false,
      faint_scan: false,
      heavy_ink: false,
      force_monophonic: true,
      include_staff_context: false,
      reanalyze_attributes: false,
      skip_ai: true,
    },
    musicxml,
  );
  return {
    xml: musicxml,
    partId,
    measureNumber,
    clef: res.clef,
    keyFifths: res.key_fifths,
    timeBeats: res.time_beats,
    timeBeatType: res.time_beat_type,
    events: res.current_events,
  };
}

interface CachedScore {
  modifiedAt: number | null;
  musicxml: string;
  parts: Array<{ part_id: string; label: string }>;
  title: string;
  totalMeasures: number;
  images?: Promise<ScoreImages>;
}

/** Lecteur de morceaux avec cache (invalidé quand la date du fichier change). */
export function createScoreLoader(adapter: PlatformAdapter) {
  const cache = new Map<string, CachedScore>();

  async function load(item: BookItem): Promise<CachedScore> {
    const modifiedAt = await adapter.fileModifiedAt(item.file_path).catch(() => null);
    const hit = cache.get(item.file_path);
    if (hit && (modifiedAt === null || hit.modifiedAt === modifiedAt)) return hit;
    const payload = await adapter.readProject(item.file_path);
    const meta = buildProjectMetaFromMusicXml(payload.musicxml, item.custom_label ?? payload.meta.title, payload.meta);
    const entry: CachedScore = {
      modifiedAt,
      musicxml: payload.musicxml,
      parts: meta.parts.map((p) => ({ part_id: p.part_id, label: p.label })),
      title: item.custom_label ?? meta.title,
      totalMeasures: countMeasures(payload.musicxml),
    };
    cache.set(item.file_path, entry);
    return entry;
  }

  return {
    async source(bookId: string, item: BookItem): Promise<ScoreSource> {
      const entry = await load(item);
      return {
        bookId,
        scoreId: item.score_id,
        filePath: item.file_path,
        title: entry.title,
        parts: entry.parts,
        musicxml: entry.musicxml,
        totalMeasures: entry.totalMeasures,
        locked: item.locked === true,
        isOpen: false,
        images: () => {
          entry.images ??= Promise.all([
            adapter.getProjectSourcePdfPages(item.file_path, false),
            adapter.getProjectMeasureMap(item.file_path),
          ]).then(([pages, map]) => ({ pages, map }));
          return entry.images;
        },
        readMeasure: (partId, m) => readMeasureFromXml(adapter, entry.musicxml, partId, m),
      };
    },
  };
}

export type ScoreLoader = ReturnType<typeof createScoreLoader>;
