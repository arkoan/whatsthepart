import JSZip from "jszip";
import type { PartConfig, ProjectMeta, ProjectPayload } from "../types/choral";

export interface ParsedMusicXmlInfo {
  title: string;
  bpm: number;
  parts: PartConfig[];
  /** Correspondance 1-based staffIndex (dans chaque mesure Verovio) -> part_id MusicXML */
  staffToPartId: string[];
}

function assignMidiChannel(index: number): number {
  const slot = index % 15;
  return slot >= 9 ? slot + 1 : slot;
}

/**
 * Extrait les métadonnées chorales (titre, tempo, liste des portées/pupitres)
 * d'un document MusicXML (score-partwise).
 */
export function parseMusicXmlInfo(
  musicxml: string,
  fallbackTitle = "Partition sans titre",
): ParsedMusicXmlInfo {
  const parser = new DOMParser();
  const doc = parser.parseFromString(musicxml, "application/xml");

  const title =
    doc.querySelector("work > work-title")?.textContent?.trim() ||
    doc.querySelector("movement-title")?.textContent?.trim() ||
    fallbackTitle;

  // Recherche du premier tempo explicite (<sound tempo="..."/> ou <metronome>)
  let bpm = 90;
  const soundTempoAttr = doc
    .querySelector("sound[tempo]")
    ?.getAttribute("tempo");
  if (soundTempoAttr) {
    const parsed = Number(soundTempoAttr);
    if (Number.isFinite(parsed) && parsed >= 30 && parsed <= 240) {
      bpm = Math.round(Math.max(30, Math.min(220, parsed)));
    }
  } else {
    const metronomeEl = doc.querySelector("metronome");
    const perMinute = metronomeEl?.querySelector("per-minute")?.textContent;
    if (perMinute) {
      const parsed = Number(perMinute.trim());
      if (Number.isFinite(parsed) && parsed >= 15 && parsed <= 320) {
        const beatUnit =
          metronomeEl?.querySelector("beat-unit")?.textContent?.trim() ??
          "quarter";
        const hasDot = Boolean(metronomeEl?.querySelector("beat-unit-dot"));
        const unitFactor =
          beatUnit === "whole"
            ? 4
            : beatUnit === "half"
              ? 2
              : beatUnit === "eighth"
                ? 0.5
                : beatUnit === "16th"
                  ? 0.25
                  : 1;
        const quarterBpm = parsed * unitFactor * (hasDot ? 1.5 : 1);
        if (quarterBpm >= 25 && quarterBpm <= 260) {
          bpm = Math.round(Math.max(30, Math.min(220, quarterBpm)));
        }
      }
    }
  }

  const scoreParts = Array.from(doc.querySelectorAll("part-list > score-part"));
  const parts: PartConfig[] = [];
  const staffToPartId: string[] = [];

  scoreParts.forEach((scorePart, index) => {
    const partId = scorePart.getAttribute("id") || `P${index + 1}`;
    const label =
      scorePart.querySelector("part-name")?.textContent?.trim() ||
      scorePart.querySelector("part-abbreviation")?.textContent?.trim() ||
      `Voix ${index + 1}`;

    parts.push({
      part_id: partId,
      label,
      midi_channel: assignMidiChannel(index),
      gm_program: 0,
      octave_offset: 0,
      mix_mode: "normal",
    });

    // Vérifie si cette partie comporte plusieurs portées (ex. accompagnement piano : <staves>2</staves>)
    const partEl = doc.querySelector(`part[id="${CSS.escape(partId)}"]`);
    const stavesText = partEl?.querySelector("attributes > staves")?.textContent;
    const stavesCount = Math.max(1, Number(stavesText) || 1);
    for (let s = 0; s < stavesCount; s += 1) {
      staffToPartId.push(partId);
    }
  });

  if (parts.length === 0) {
    parts.push({
      part_id: "P1",
      label: "Voix 1",
      midi_channel: 0,
      gm_program: 0,
      octave_offset: 0,
      mix_mode: "normal",
    });
    staffToPartId.push("P1");
  }

  return { title, bpm, parts, staffToPartId };
}

/**
 * Fusionne les métadonnées sauvegardées (.choral) avec les portées détectées dans le MusicXML.
 */
export function buildProjectMetaFromMusicXml(
  musicxml: string,
  fallbackTitle: string,
  existingMeta?: Partial<ProjectMeta>,
): ProjectMeta {
  const info = parseMusicXmlInfo(musicxml, fallbackTitle);
  const parts =
    existingMeta?.parts && existingMeta.parts.length > 0
      ? existingMeta.parts
      : info.parts;

  return {
    schema_version: existingMeta?.schema_version ?? 1,
    title: existingMeta?.title || info.title,
    bpm: existingMeta?.bpm ?? info.bpm,
    transposition_semitones: existingMeta?.transposition_semitones ?? 0,
    parts,
  };
}

/**
 * Lit un fichier local (`.musicxml`, `.xml`, `.mxl` compressé ou `.choral`) côté navigateur/WebView
 * et renvoie un `ProjectPayload` prêt à être rendu par Verovio.
 */
export async function readScoreFileInBrowser(file: File): Promise<ProjectPayload> {
  const lower = file.name.toLowerCase();
  const baseTitle = file.name.replace(/\.(musicxml|xml|mxl|choral)$/i, "");

  if (lower.endsWith(".choral")) {
    const zip = await JSZip.loadAsync(file);
    const metaEntry = zip.file("meta.json");
    const xmlEntry = zip.file("score.musicxml");
    if (!xmlEntry) {
      throw new Error("Archive .choral invalide : score.musicxml manquant.");
    }
    const musicxml = await xmlEntry.async("string");
    const rawMeta = metaEntry
      ? (JSON.parse(await metaEntry.async("string")) as ProjectMeta)
      : undefined;
    const meta = buildProjectMetaFromMusicXml(musicxml, baseTitle, rawMeta);
    return { path: `scores/${file.name}`, meta, musicxml };
  }

  if (lower.endsWith(".mxl")) {
    const zip = await JSZip.loadAsync(file);
    let rootFilePath: string | null = null;
    const containerEntry = zip.file("META-INF/container.xml");
    if (containerEntry) {
      const containerXml = await containerEntry.async("string");
      const doc = new DOMParser().parseFromString(
        containerXml,
        "application/xml",
      );
      rootFilePath =
        doc.querySelector("rootfile")?.getAttribute("full-path") ?? null;
    }

    const xmlEntry =
      (rootFilePath ? zip.file(rootFilePath) : null) ??
      Object.values(zip.files).find(
        (entry) =>
          !entry.dir &&
          !entry.name.startsWith("META-INF/") &&
          /\.(musicxml|xml)$/i.test(entry.name),
      );

    if (!xmlEntry) {
      throw new Error("Archive .mxl invalide : aucun fichier MusicXML trouvé.");
    }
    const musicxml = await xmlEntry.async("string");
    const meta = buildProjectMetaFromMusicXml(musicxml, baseTitle);
    return { path: `scores/${baseTitle}.choral`, meta, musicxml };
  }

  const musicxml = await file.text();
  if (!musicxml.includes("<score-partwise") && !musicxml.includes("<score-timewise")) {
    throw new Error(
      "Le fichier sélectionné ne semble pas être un document MusicXML valide.",
    );
  }

  const meta = buildProjectMetaFromMusicXml(musicxml, baseTitle);
  return { path: `scores/${baseTitle}.choral`, meta, musicxml };
}

/**
 * Applique au MusicXML les noms de pupitres choisis dans le mixeur (`part-name` et `part-abbreviation`
 * de chaque `score-part`), pour que la partition affiche les mêmes noms. Renvoie le texte d'origine
 * quand rien ne change.
 */
export function withPartNames(
  musicxml: string,
  labels: ReadonlyArray<{ part_id: string; label: string }>,
): string {
  if (!musicxml.trim() || labels.length === 0) return musicxml;
  const doc = new DOMParser().parseFromString(musicxml, "application/xml");
  if (doc.getElementsByTagName("parsererror").length > 0) return musicxml;
  let changed = false;
  for (const scorePart of Array.from(doc.querySelectorAll("part-list > score-part"))) {
    const wanted = labels.find((l) => l.part_id === scorePart.getAttribute("id"))?.label.trim();
    if (!wanted) continue;
    let name = scorePart.querySelector(":scope > part-name");
    if (name?.textContent?.trim() === wanted) continue;
    if (!name) {
      name = doc.createElement("part-name");
      scorePart.insertBefore(name, scorePart.firstChild);
    }
    name.textContent = wanted;
    // L'abréviation (systèmes suivants) suit le nouveau nom ; les variantes d'affichage sont retirées.
    const abbr = scorePart.querySelector(":scope > part-abbreviation");
    if (abbr) abbr.textContent = wanted;
    scorePart.querySelector(":scope > part-name-display")?.remove();
    scorePart.querySelector(":scope > part-abbreviation-display")?.remove();
    changed = true;
  }
  return changed ? new XMLSerializer().serializeToString(doc) : musicxml;
}
