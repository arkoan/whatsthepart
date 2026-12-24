import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { applyTheme, loadSession, saveSession } from "../services/session";
import {
  ChevronLeft,
  ChevronRight,
  Columns2,
  Eye,
  FileImage,
  Link2,
  Link2Off,
  Moon,
  Music,
  RotateCcw,
  ScanLine,
  ScrollText,
  Pencil,
  Sun,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { usePinchZoom } from "../hooks/usePinchZoom";
import type {
  MeasureEntry,
  NoteEntry,
  OmrMeasureMap,
  PartConfig,
  SourcePdfPagePreview,
  TouchMode,
} from "../types/choral";

export type RasterViewMode = "score" | "split";

const MIN_ZOOM = 50;
const MAX_ZOOM = 300;
const ZOOM_STEP = 15;

export interface ScoreViewerProps {
  pages: string[];
  parts: PartConfig[];
  notes: NoteEntry[];
  measures: MeasureEntry[];
  currentBeat: number;
  /** Lecture en cours : la ligne lue est alors gardée au centre de la fenêtre. */
  isPlaying?: boolean;
  touchMode: TouchMode;
  isLoading: boolean;
  error: string | null;
  verovioVersion: string | null;
  continuousMode: boolean;
  sourcePdfKey?: string;
  sourcePdfPages: SourcePdfPagePreview[];
  isLoadingSourcePdf?: boolean;
  measureMap?: OmrMeasureMap | null;
  showRasterGuides: boolean;
  onToggleContinuousMode: (continuous: boolean) => void;
  onToggleRasterGuides: (show: boolean) => void;
  onNoteTap: (note: NoteEntry) => void;
  onSeekBeat: (beat: number) => void;
  onCursorDragStateChange?: (isDragging: boolean) => void;
  /** Mode édition : les clics posent ou sélectionnent des notes au lieu de les jouer. */
  editMode?: boolean;
  onToggleEditMode?: (on: boolean) => void;
  /** Barre d'outils d'édition, affichée sous la barre de la partition en mode édition. */
  editToolbar?: React.ReactNode;
  editSelection?: EditSelection | null;
  /** Saisie de la syllabe de la note sélectionnée en cours. */
  lyricEditing?: boolean;
  lyricValue?: string;
  onEditHit?: (hit: EditHit) => void;
  onEditLyricOpen?: (hit: EditHit) => void;
  /** `text` null : saisie abandonnée. `move` : 1 note suivante, −1 précédente, 0 fermer. */
  onEditLyricCommit?: (text: string | null, move: 1 | -1 | 0) => void;
  /** Glisser vertical d'une note en mode édition : aperçu sonore à chaque degré, puis validation. */
  /** Pointeur à la figure de l'outil quand la souris survole une portée (outils Note / Silence). */
  editCursor?: string | null;
  onEditPitchDrag?: {
    preview: (target: EditTarget, steps: number) => void;
    commit: (target: EditTarget, steps: number) => void;
  } | null;
}

export interface EditSelection {
  partId: string;
  measureNumber: number;
  /** Indice de l'événement dans la mesure (null : la mesure seule est sélectionnée). */
  eventIndex: number | null;
}

/** Ce qui se trouve sous un clic en mode édition. */
export interface EditHit {
  partId: string;
  measureNumber: number;
  /** Note ou silence sous le pointeur (indice dans la mesure), sinon null. */
  eventIndex: number | null;
  /** Indice avant lequel insérer une nouvelle note à cet endroit. */
  insertIndex: number;
  /** Demi-interlignes au-dessus de la ligne du bas de la portée. */
  staffStep: number;
  /** Nombre de notes et silences dessinés dans la mesure de cette portée. */
  elementCount: number;
  onLyric: boolean;
  altKey: boolean;
}

/** Notes et silences dessinés sur une portée, dans l'ordre de la partition. */
/** Note visée par un glisser vertical : pupitre, mesure et rang dans la mesure. */
export interface EditTarget {
  partId: string;
  measureNumber: number;
  eventIndex: number;
}

function staffEventElements(staffEl: Element): Element[] {
  return Array.from(staffEl.querySelectorAll("g.note, g.rest, g.mRest, g.multiRest"));
}

/** Ordonnées (écran) des lignes de la portée, de haut en bas. */
function staffLineYs(staffEl: Element): number[] {
  return Array.from(staffEl.children)
    .filter((c) => c.tagName.toLowerCase() === "path")
    .map((c) => {
      const r = c.getBoundingClientRect();
      return r.top + r.height / 2;
    })
    .sort((a, b) => a - b);
}

function headRect(el: Element): DOMRect {
  return (el.querySelector("g.notehead") ?? el).getBoundingClientRect();
}

interface BeatAnchorRect {
  beat: number;
  pageIndex: number;
  /** Coordonnées normalisées en % (0..100) dans le repère du `<svg>` Verovio — invariantes au zoom */
  xPct: number;
  topPct: number;
  heightPct: number;
  systemKey: string;
}

interface SystemGeometry {
  pageIndex: number;
  systemKey: string;
  topPct: number;
  bottomPct: number;
  heightPct: number;
  anchors: BeatAnchorRect[];
}

interface CursorOverlay {
  pageIndex: number;
  systemKey: string;
  xPct: number;
  topPct: number;
  heightPct: number;
}

interface ZoomControlBarProps {
  label: string;
  zoom: number;
  onChange: (next: number) => void;
}

function ZoomControlBar({ label, zoom, onChange }: ZoomControlBarProps) {
  return (
    <div className="stepper-control zoom-control" aria-label={label}>
      <button
        type="button"
        disabled={zoom <= MIN_ZOOM}
        onClick={() => onChange(Math.max(MIN_ZOOM, zoom - ZOOM_STEP))}
        title={`${label} — Dézoomer`}
        aria-label={`${label} : dézoomer`}
      >
        <ZoomOut size={14} />
      </button>
      <button
        type="button"
        className="zoom-reset-btn"
        onClick={() => onChange(100)}
        title="Cliquer pour revenir à 100 % (pincement trackpad pris en charge)"
        aria-label={`Réinitialiser ${label} à 100 %`}
      >
        {zoom}%
      </button>
      <button
        type="button"
        disabled={zoom >= MAX_ZOOM}
        onClick={() => onChange(Math.min(MAX_ZOOM, zoom + ZOOM_STEP))}
        title={`${label} — Zoomer`}
        aria-label={`${label} : zoomer`}
      >
        <ZoomIn size={14} />
      </button>
      {zoom !== 100 && (
        <button
          type="button"
          className="zoom-reset-icon"
          onClick={() => onChange(100)}
          title="Réinitialiser le zoom à 100 %"
          aria-label="Réinitialiser à 100 %"
        >
          <RotateCcw size={12} />
        </button>
      )}
    </div>
  );
}

/**
 * Visionneuse de partition Verovio WASM (SVG interactif en système ouvert)
 * avec vue de comparaison Raster PDF (Côte à côte),
 * barres de zoom différenciées par vue et support du pincement trackpad/tactile.
 */
export function ScoreViewer({
  pages,
  parts,
  notes,
  measures,
  currentBeat,
  isPlaying = false,
  touchMode,
  isLoading,
  error,
  verovioVersion,
  continuousMode,
  sourcePdfKey = "default",
  sourcePdfPages,
  isLoadingSourcePdf = false,
  measureMap = null,
  showRasterGuides,
  onToggleContinuousMode,
  onToggleRasterGuides,
  onNoteTap,
  onSeekBeat,
  onCursorDragStateChange,
  editMode = false,
  onToggleEditMode,
  editToolbar,
  editSelection = null,
  lyricEditing = false,
  lyricValue = "",
  onEditHit,
  onEditLyricOpen,
  onEditLyricCommit,
  onEditPitchDrag,
  editCursor,
}: ScoreViewerProps) {
  // Réglages d'affichage restaurés depuis la dernière session.
  const savedView = useMemo(() => loadSession().viewer ?? {}, []);
  const [verovioZoom, setVerovioZoom] = useState<number>(savedView.verovioZoom ?? 100);
  const [rasterZoom, setRasterZoom] = useState<number>(savedView.rasterZoom ?? 100);
  const [syncSplitScroll, setSyncSplitScroll] = useState<boolean>(
    savedView.syncSplitScroll ?? true,
  );
  const [darkStandMode, setDarkStandMode] = useState<boolean>(savedView.darkStandMode ?? false);
  const [currentPageIndex, setCurrentPageIndex] = useState<number>(0);
  const [beatAnchors, setBeatAnchors] = useState<BeatAnchorRect[]>([]);
  const [systemsGeometry, setSystemsGeometry] = useState<SystemGeometry[]>([]);
  const [isDraggingCursor, setIsDraggingCursor] = useState<boolean>(false);

  // Contrôles de superposition / comparaison du raster PDF original
  const [rasterMode, setRasterMode] = useState<RasterViewMode>(
    savedView.rasterMode === "split" ? "split" : "score",
  );

  useEffect(() => {
    saveSession({
      viewer: {
        verovioZoom,
        rasterZoom,
        syncSplitScroll,
        darkStandMode,
        rasterMode,
      },
    });
  }, [verovioZoom, rasterZoom, syncSplitScroll, darkStandMode, rasterMode]);

  // Le mode sombre s'applique à toute l'interface (et inverse les pages de papier).
  useEffect(() => {
    applyTheme(darkStandMode);
  }, [darkStandMode]);

  const pageRefs = useRef<Array<HTMLDivElement | null>>([]);
  const rasterPageImgRefs = useRef<Map<number, HTMLImageElement | null>>(
    new Map(),
  );
  const singleViewportRef = useRef<HTMLDivElement | null>(null);
  const splitVerovioViewportRef = useRef<HTMLDivElement | null>(null);
  const splitRasterViewportRef = useRef<HTMLDivElement | null>(null);
  const syncLockRef = useRef<"verovio" | "raster" | null>(null);
  const syncUnlockTimerRef = useRef<number | null>(null);
  const flashTimerRef = useRef<number | null>(null);
  const lastFlashedElRef = useRef<Element | null>(null);
  const isDraggingCursorRef = useRef<boolean>(false);
  const prevBeatForPageFollowRef = useRef<number>(currentBeat);
  const cursorElRef = useRef<HTMLDivElement | null>(null);
  const lastScrolledSystemRef = useRef<string | null>(null);

  const hasSourcePdf = sourcePdfPages.length > 0;
  const hasOrLoadingSourcePdf = hasSourcePdf || isLoadingSourcePdf;
  const isSplitMode = rasterMode === "split" && hasOrLoadingSourcePdf;

  useEffect(() => {
    if (!hasSourcePdf && !isLoadingSourcePdf && rasterMode !== "score") {
      setRasterMode("score");
    }
  }, [hasSourcePdf, isLoadingSourcePdf, rasterMode]);

  // Nettoie les références d'images raster et remet le défilement en haut lors d'un changement de partition.
  useEffect(() => {
    rasterPageImgRefs.current.clear();
    if (splitRasterViewportRef.current) {
      splitRasterViewportRef.current.scrollTop = 0;
    }
    if (splitVerovioViewportRef.current) {
      splitVerovioViewportRef.current.scrollTop = 0;
    }
    if (singleViewportRef.current) {
      singleViewportRef.current.scrollTop = 0;
    }
  }, [sourcePdfKey]);

  const noteIndex = useMemo(() => {
    const map = new Map<string, NoteEntry>();
    for (const note of notes) {
      map.set(note.id, note);
    }
    return map;
  }, [notes]);

  const measureById = useMemo(() => {
    const map = new Map<string, MeasureEntry>();
    for (const m of measures) {
      if (m.elementId) {
        map.set(m.elementId, m);
      }
    }
    return map;
  }, [measures]);

  // Nouvelle partition : retour à la première page. Un simple réaffichage (mesure corrigée) garde la page.
  useEffect(() => {
    setCurrentPageIndex(0);
  }, [sourcePdfKey]);

  // En mode paginé, bascule automatiquement sur la page contenant le curseur lorsque la position change.
  useEffect(() => {
    if (continuousMode || measures.length === 0) {
      prevBeatForPageFollowRef.current = currentBeat;
      return;
    }
    if (Math.abs(currentBeat - prevBeatForPageFollowRef.current) < 0.001) {
      return;
    }
    prevBeatForPageFollowRef.current = currentBeat;

    let activeMeasure = measures[0];
    for (let i = 0; i < measures.length; i += 1) {
      if (measures[i].startBeat <= currentBeat + 0.001) {
        activeMeasure = measures[i];
      } else {
        break;
      }
    }
    if (
      activeMeasure &&
      activeMeasure.pageIndex >= 0 &&
      activeMeasure.pageIndex < pages.length &&
      activeMeasure.pageIndex !== currentPageIndex
    ) {
      setCurrentPageIndex(activeMeasure.pageIndex);
    }
  }, [continuousMode, currentBeat, currentPageIndex, measures, pages.length]);

  const visiblePageIndices = continuousMode
    ? pages.map((_, idx) => idx)
    : pages.length > 0
      ? [Math.min(currentPageIndex, pages.length - 1)]
      : [];

  const canRenderContent = !isLoading && !error && visiblePageIndices.length > 0;

  // Pinch-to-zoom trackpad/tactile pour la vue simple ou superposée (Verovio)
  usePinchZoom(singleViewportRef, {
    zoom: verovioZoom,
    onZoomChange: setVerovioZoom,
    min: MIN_ZOOM,
    max: MAX_ZOOM,
    enabled: canRenderContent && !isSplitMode,
    mountKey: `${rasterMode}-${pages.length}`,
  });

  // Pinch-to-zoom indépendant pour le volet Verovio en mode Côte à côte
  usePinchZoom(splitVerovioViewportRef, {
    zoom: verovioZoom,
    onZoomChange: setVerovioZoom,
    min: MIN_ZOOM,
    max: MAX_ZOOM,
    enabled: canRenderContent && isSplitMode,
    mountKey: `split-verovio-${pages.length}`,
  });

  // Pinch-to-zoom indépendant pour le volet PDF original en mode Côte à côte
  usePinchZoom(splitRasterViewportRef, {
    zoom: rasterZoom,
    onZoomChange: setRasterZoom,
    min: MIN_ZOOM,
    max: MAX_ZOOM,
    enabled: canRenderContent && isSplitMode,
    mountKey: `split-raster-${sourcePdfPages.length}`,
  });

  // Applique les styles visuels de mixage sur les `<g class="staff">` Verovio.
  useEffect(() => {
    const hasSolo = parts.some((p) => p.mix_mode === "solo");

    pageRefs.current.forEach((container) => {
      if (!container) return;
      const measures = container.querySelectorAll("g.measure");
      measures.forEach((measureEl) => {
        const staves = measureEl.querySelectorAll(":scope > g.staff");
        staves.forEach((staffEl, idx) => {
          const part = parts[idx];
          if (!part) return;
          const isMuted =
            part.mix_mode === "mute" || (hasSolo && part.mix_mode !== "solo");
          const isHighlighted =
            part.mix_mode === "solo" || part.mix_mode === "focus";

          staffEl.classList.toggle("choral-staff-muted", isMuted);
          staffEl.classList.toggle("choral-staff-highlighted", isHighlighted);
        });
      });
    });
  }, [pages, parts, currentPageIndex, continuousMode, rasterMode]);

  // Mesure les coordonnées normalisées (% 0..100 du `<svg>`) des notes, portées et mesures Verovio.
  // Exprimées dans le repère propre du `<svg>`, ces coordonnées restent 100 % exactes quel que soit
  // le niveau de zoom, la largeur de la fenêtre ou l'ouverture/fermeture du panneau latéral.
  useEffect(() => {
    const raf = requestAnimationFrame(() => {
      const anchorsByBeat = new Map<string, BeatAnchorRect>();
      const collectedSystems: SystemGeometry[] = [];

      const indicesToMeasure = continuousMode
        ? pages.map((_, idx) => idx)
        : [currentPageIndex];

      for (const pageIdx of indicesToMeasure) {
        const container = pageRefs.current[pageIdx];
        if (!container) continue;
        const svgEl = container.querySelector(".verovio-svg-host svg");
        if (!svgEl) continue;
        const svgRect = svgEl.getBoundingClientRect();
        if (svgRect.width <= 1 || svgRect.height <= 1) continue;

        const systems = Array.from(svgEl.querySelectorAll("g.system"));
        const rawBands: Array<{
          systemEl: Element;
          sysIdx: number;
          topPct: number;
          bottomPct: number;
        }> = [];

        systems.forEach((systemEl, sysIdx) => {
          // Utilise strictement les `<g class="staff">` pour borner la hauteur du système :
          // empêche les liaisons/nuances ou repères débordants de faire chevaucher deux lignes.
          const staffEls = Array.from(systemEl.querySelectorAll("g.staff"));
          let minTop = Number.POSITIVE_INFINITY;
          let maxBottom = Number.NEGATIVE_INFINITY;
          for (const stEl of staffEls) {
            const stRect = stEl.getBoundingClientRect();
            if (stRect.height <= 0.5) continue;
            if (stRect.top < minTop) minTop = stRect.top;
            if (stRect.bottom > maxBottom) maxBottom = stRect.bottom;
          }
          if (!Number.isFinite(minTop) || !Number.isFinite(maxBottom)) {
            const sr = systemEl.getBoundingClientRect();
            minTop = sr.top;
            maxBottom = sr.bottom;
          }
          const rawTopPct = ((minTop - svgRect.top) / svgRect.height) * 100;
          const rawBotPct = ((maxBottom - svgRect.top) / svgRect.height) * 100;
          const span = Math.max(0.5, rawBotPct - rawTopPct);
          const pad = Math.min(0.45, span * 0.05);
          rawBands.push({
            systemEl,
            sysIdx,
            topPct: Math.max(0, rawTopPct - pad),
            bottomPct: Math.min(100, rawBotPct + pad),
          });
        });

        // Empêche mathématiquement tout chevauchement vertical entre deux systèmes consécutifs.
        for (let i = 0; i < rawBands.length - 1; i += 1) {
          if (rawBands[i].bottomPct > rawBands[i + 1].topPct) {
            const mid = (rawBands[i].bottomPct + rawBands[i + 1].topPct) / 2;
            rawBands[i].bottomPct = Math.max(rawBands[i].topPct + 0.4, mid - 0.1);
            rawBands[i + 1].topPct = Math.min(rawBands[i + 1].bottomPct - 0.4, mid + 0.1);
          }
        }

        for (const band of rawBands) {
          const { systemEl, sysIdx, topPct, bottomPct } = band;
          const heightPct = Math.max(0.5, bottomPct - topPct);
          const systemKey = `${pageIdx}:${sysIdx}`;
          const systemAnchorsByBeat = new Map<string, BeatAnchorRect>();

          const registerAnchor = (beat: number, xPct: number, overwrite = false) => {
            const clampedX = Math.max(0, Math.min(100, xPct));
            const beatKey = `${systemKey}:${beat.toFixed(4)}`;
            if (overwrite || !systemAnchorsByBeat.has(beatKey)) {
              const anchor: BeatAnchorRect = {
                beat,
                pageIndex: pageIdx,
                xPct: clampedX,
                topPct,
                heightPct,
                systemKey,
              };
              systemAnchorsByBeat.set(beatKey, anchor);
              anchorsByBeat.set(beatKey, anchor);
            }
          };

          const noteEls = systemEl.querySelectorAll("g.note[id]");
          noteEls.forEach((noteEl) => {
            const id = noteEl.getAttribute("id");
            if (!id) return;
            const entry = noteIndex.get(id);
            if (!entry) return;

            // Centre de la tête de note seule : altération, hampe et crochet décaleraient
            // l'ancre et feraient reculer le curseur d'une note à l'autre.
            const headEl = noteEl.querySelector("g.notehead") ?? noteEl;
            const noteRect = headEl.getBoundingClientRect();
            if (noteRect.width <= 0) return;
            const centerXPct =
              ((noteRect.left - svgRect.left + noteRect.width * 0.5) /
                svgRect.width) *
              100;
            registerAnchor(entry.beatPosition, centerXPct, false);
          });

          // Ajoute des ancres aux bornes des mesures (mesures de silences et glisser fluide).
          const measureEls = Array.from(
            systemEl.querySelectorAll("g.measure[id]"),
          );
          measureEls.forEach((measureEl, mIdx) => {
            const mId = measureEl.getAttribute("id");
            if (!mId) return;
            const mEntry = measureById.get(mId);
            if (!mEntry) return;
            const mRect = measureEl.getBoundingClientRect();
            if (mRect.width <= 2) return;
            const leftXPct =
              ((mRect.left - svgRect.left + Math.min(10, mRect.width * 0.1)) /
                svgRect.width) *
              100;
            const rightXPct =
              ((mRect.right - svgRect.left - Math.min(5, mRect.width * 0.04)) /
                svgRect.width) *
              100;

            const hasStartNote = Array.from(systemAnchorsByBeat.values()).some(
              (a) => Math.abs(a.beat - mEntry.startBeat) < 0.05,
            );
            if (!hasStartNote) {
              registerAnchor(mEntry.startBeat, leftXPct, false);
            }
            // Fin de chaque mesure : avec les reprises dépliées, la mesure suivante ne commence pas
            // forcément au temps où celle-ci finit ; sans cette ancre le curseur ralentirait puis sauterait.
            void mIdx;
            const hasEndAnchor = Array.from(systemAnchorsByBeat.values()).some(
              (a) => Math.abs(a.beat - mEntry.endBeat) < 0.05,
            );
            if (!hasEndAnchor) {
              registerAnchor(mEntry.endBeat, rightXPct, false);
            }
          });

          const sysSorted = Array.from(systemAnchorsByBeat.values()).sort(
            (a, b) => a.beat - b.beat,
          );
          // Le curseur ne doit jamais reculer sur une ligne : ancres strictement croissantes en x
          // (protège des ornements, notes d'agrément et décalages de voix).
          for (let i = 1; i < sysSorted.length; i += 1) {
            if (sysSorted[i].xPct < sysSorted[i - 1].xPct) {
              sysSorted[i].xPct = sysSorted[i - 1].xPct;
            }
          }
          if (sysSorted.length > 0) {
            collectedSystems.push({
              pageIndex: pageIdx,
              systemKey,
              topPct,
              bottomPct,
              heightPct,
              anchors: sysSorted,
            });
          }
        }
      }

      const sorted = Array.from(anchorsByBeat.values()).sort((a, b) => {
        if (a.beat !== b.beat) return a.beat - b.beat;
        if (a.pageIndex !== b.pageIndex) return a.pageIndex - b.pageIndex;
        return a.systemKey.localeCompare(b.systemKey, undefined, {
          numeric: true,
        });
      });
      setBeatAnchors(sorted);
      setSystemsGeometry(collectedSystems);
    });

    return () => cancelAnimationFrame(raf);
  }, [
    pages,
    noteIndex,
    measureById,
    continuousMode,
    currentPageIndex,
    rasterMode,
  ]);

  const cursorOverlay = useMemo<CursorOverlay | null>(() => {
    if (beatAnchors.length === 0) return null;

    let prev = beatAnchors[0];
    let next: BeatAnchorRect | null = null;

    for (let i = 0; i < beatAnchors.length; i += 1) {
      if (beatAnchors[i].beat <= currentBeat) {
        prev = beatAnchors[i];
        next = beatAnchors[i + 1] ?? null;
      } else {
        next = beatAnchors[i];
        break;
      }
    }

    if (
      next &&
      next.systemKey === prev.systemKey &&
      next.beat > prev.beat &&
      currentBeat >= prev.beat
    ) {
      const ratio = Math.max(
        0,
        Math.min(1, (currentBeat - prev.beat) / (next.beat - prev.beat)),
      );
      return {
        pageIndex: prev.pageIndex,
        systemKey: prev.systemKey,
        xPct: prev.xPct + (next.xPct - prev.xPct) * ratio,
        topPct: prev.topPct,
        heightPct: prev.heightPct,
      };
    }

    return {
      pageIndex: prev.pageIndex,
      systemKey: prev.systemKey,
      xPct: prev.xPct,
      topPct: prev.topPct,
      heightPct: prev.heightPct,
    };
  }, [beatAnchors, currentBeat]);

  // Garde automatiquement le système courant visible lorsque le marqueur change de ligne (sauf pendant un glisser manuel).
  // Pendant la lecture, la ligne lue est centrée dans la fenêtre (aussi dès le départ de la lecture).
  const wasPlayingRef = useRef<boolean>(isPlaying);
  useEffect(() => {
    const justStarted = isPlaying && !wasPlayingRef.current;
    wasPlayingRef.current = isPlaying;
    if (!cursorOverlay || isDraggingCursorRef.current) return;
    const systemChanged = lastScrolledSystemRef.current !== cursorOverlay.systemKey;
    if (!systemChanged && !justStarted) return;
    // Mode édition sans lecture : la vue ne suit pas le curseur (elle reste là où l'on édite).
    if (editMode && !isPlaying) {
      lastScrolledSystemRef.current = cursorOverlay.systemKey;
      return;
    }
    const isInitial = lastScrolledSystemRef.current === null;
    lastScrolledSystemRef.current = cursorOverlay.systemKey;
    if (isInitial && !justStarted) return;
    cursorElRef.current?.scrollIntoView({
      behavior: "smooth",
      block: isPlaying ? "center" : "nearest",
      inline: "nearest",
    });
  }, [cursorOverlay, isPlaying, editMode]);

  useEffect(() => {
    const activeIds = new Set<string>();
    for (const note of notes) {
      if (
        currentBeat >= note.beatPosition &&
        currentBeat < note.beatPosition + note.durationBeats
      ) {
        activeIds.add(note.id);
      }
    }

    pageRefs.current.forEach((container) => {
      if (!container) return;
      container.querySelectorAll("g.note.choral-note-active").forEach((el) => {
        if (!activeIds.has(el.id)) {
          el.classList.remove("choral-note-active");
        }
      });
      activeIds.forEach((id) => {
        const el = container.querySelector(`g.note[id="${CSS.escape(id)}"]`);
        el?.classList.add("choral-note-active");
      });
    });
  }, [currentBeat, notes, pages, currentPageIndex, continuousMode, rasterMode]);

  const resolveBeatFromClientPoint = (
    clientX: number,
    clientY: number,
  ): number | null => {
    if (systemsGeometry.length === 0) return null;

    // 1. Trouve le `<svg>` Verovio le plus proche verticalement du pointeur.
    let bestPageIdx: number | null = null;
    let bestSvgRect: DOMRect | null = null;
    let bestPageDist = Number.POSITIVE_INFINITY;

    for (const pageIdx of visiblePageIndices) {
      const container = pageRefs.current[pageIdx];
      if (!container) continue;
      const svgEl = container.querySelector(".verovio-svg-host svg");
      if (!svgEl) continue;
      const rect = svgEl.getBoundingClientRect();
      if (rect.width <= 1 || rect.height <= 1) continue;
      const dist =
        clientY < rect.top
          ? rect.top - clientY
          : clientY > rect.bottom
            ? clientY - rect.bottom
            : 0;
      if (dist < bestPageDist) {
        bestPageDist = dist;
        bestPageIdx = pageIdx;
        bestSvgRect = rect;
      }
    }

    if (bestPageIdx === null || !bestSvgRect) return null;

    const localXPct = ((clientX - bestSvgRect.left) / bestSvgRect.width) * 100;
    const localYPct = ((clientY - bestSvgRect.top) / bestSvgRect.height) * 100;

    // 2. Sélectionne le système de cette page contenant `localYPct` (ou le plus proche verticalement).
    const pageSystems = systemsGeometry.filter(
      (s) => s.pageIndex === bestPageIdx,
    );
    if (pageSystems.length === 0) return null;

    let bestSys = pageSystems[0];
    let bestSysDist = Number.POSITIVE_INFINITY;
    for (const sys of pageSystems) {
      const dist =
        localYPct < sys.topPct
          ? sys.topPct - localYPct
          : localYPct > sys.bottomPct
            ? localYPct - sys.bottomPct
            : 0;
      if (dist < bestSysDist) {
        bestSysDist = dist;
        bestSys = sys;
      }
    }

    const anchors = bestSys.anchors;
    if (anchors.length === 0) return null;
    if (anchors.length === 1) return anchors[0].beat;

    // 3. Interpole la position en noires le long des ancres horizontales du système.
    const byX = [...anchors].sort((a, b) => a.xPct - b.xPct);
    if (localXPct <= byX[0].xPct) return byX[0].beat;
    if (localXPct >= byX[byX.length - 1].xPct) return byX[byX.length - 1].beat;

    for (let i = 0; i < byX.length - 1; i += 1) {
      const left = byX[i];
      const right = byX[i + 1];
      if (localXPct >= left.xPct && localXPct <= right.xPct) {
        const spanX = right.xPct - left.xPct;
        if (spanX <= 0.05) return left.beat;
        const ratio = (localXPct - left.xPct) / spanX;
        return Math.max(0, left.beat + (right.beat - left.beat) * ratio);
      }
    }

    return byX[0].beat;
  };

  const handleCursorPointerDown = (
    event: React.PointerEvent<HTMLSpanElement>,
  ) => {
    event.stopPropagation();
    event.preventDefault();
    try {
      event.currentTarget.setPointerCapture(event.pointerId);
    } catch {
      // Ignore si la capture de pointeur n'est pas disponible
    }
    isDraggingCursorRef.current = true;
    setIsDraggingCursor(true);
    onCursorDragStateChange?.(true);
  };

  const handleCursorPointerMove = (
    event: React.PointerEvent<HTMLSpanElement>,
  ) => {
    if (!isDraggingCursorRef.current) return;
    event.preventDefault();
    const beat = resolveBeatFromClientPoint(event.clientX, event.clientY);
    if (beat !== null) {
      onSeekBeat(beat);
    }
  };

  const handleCursorPointerUp = (event: React.PointerEvent<HTMLSpanElement>) => {
    if (!isDraggingCursorRef.current) return;
    event.stopPropagation();
    const beat = resolveBeatFromClientPoint(event.clientX, event.clientY);
    if (beat !== null) {
      onSeekBeat(beat);
    }
    isDraggingCursorRef.current = false;
    setIsDraggingCursor(false);
    onCursorDragStateChange?.(false);
    try {
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
    } catch {
      // Ignore
    }
  };

  /**
   * Note visée par un clic : la note exactement sous le pointeur, sinon la plus proche dans une zone
   * élargie autour de sa tête (≈ 1,6 largeur de tête horizontalement, 1,3 hauteur verticalement),
   * cherchée dans le système sous le pointeur. Rend les notes faciles à toucher, même au doigt.
   */
  const findNoteGroupNear = (
    target: Element | null,
    host: Element,
    clientX: number,
    clientY: number,
    reach = 1,
  ): Element | null => {
    const direct = target?.closest("g.note");
    if (direct) return direct;
    const scope = target?.closest("g.system") ?? host;
    let best: Element | null = null;
    let bestDist = Infinity;
    for (const note of Array.from(scope.querySelectorAll("g.note[id]"))) {
      const head = note.querySelector("g.notehead") ?? note;
      const r = head.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) continue;
      const rx = Math.max(r.width * 1.6, 10) * reach;
      const ry = Math.max(r.height * 1.3, 9) * reach;
      const dx = (clientX - (r.left + r.width / 2)) / rx;
      const dy = (clientY - (r.top + r.height / 2)) / ry;
      const d = dx * dx + dy * dy;
      // À égalité (notes à l'unisson dessinées au même endroit), la dernière, dessinée au-dessus.
      if (d <= 1 && d <= bestDist) {
        bestDist = d;
        best = note;
      }
    }
    return best;
  };

  /**
   * La note et celles dessinées exactement au même endroit sur sa portée : deux voix d'une même
   * portée à l'unisson ont deux têtes superposées, et colorer seulement celle du dessous ne se
   * verrait pas.
   */
  const withUnisonNotes = (note: Element): Element[] => {
    const staff = note.closest("g.staff");
    const head = (n: Element) => (n.querySelector("g.notehead") ?? n).getBoundingClientRect();
    const r = head(note);
    if (!staff || r.width === 0) return [note];
    const tol = Math.max(1, r.width * 0.15);
    return Array.from(staff.querySelectorAll("g.note")).filter((n) => {
      if (n === note) return true;
      const o = head(n);
      return Math.abs(o.left - r.left) <= tol && Math.abs(o.top - r.top) <= tol;
    });
  };

  const hoverNoteRef = useRef<Element | null>(null);
  const hoverGroupRef = useRef<Element[]>([]);
  const hoverRafRef = useRef<number | null>(null);
  const setHoverNote = (note: Element | null) => {
    if (hoverNoteRef.current === note) return;
    hoverGroupRef.current.forEach((n) => n.classList.remove("choral-note-near"));
    // Bloc complet : un accord porte sa hampe et ses paroles, colorés avec toutes ses notes.
    hoverGroupRef.current = note
      ? Array.from(new Set(withUnisonNotes(note).map((n) => n.closest("g.chord") ?? n)))
      : [];
    hoverGroupRef.current.forEach((n) => n.classList.add("choral-note-near"));
    hoverNoteRef.current = note;
  };

  const handleSvgPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    if (movePitchDrag(event)) return;
    if (event.pointerType !== "mouse" || hoverRafRef.current !== null) return;
    const host = event.currentTarget;
    const { clientX, clientY } = event;
    const target = event.target as Element | null;
    hoverRafRef.current = requestAnimationFrame(() => {
      hoverRafRef.current = null;
      if (editMode && editCursor) host.classList.toggle("over-staff", isNearStaff(target, host, clientX, clientY));
      setHoverNote(
        target?.closest(".cursor-grab-handle") ? null : findNoteGroupNear(target, host, clientX, clientY),
      );
    });
  };

  const handleSvgPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (editMode) {
      handleEditPointerDown(event);
      return;
    }
    const target = event.target as Element | null;
    if (target?.closest(".cursor-grab-handle")) return;

    const noteGroup = findNoteGroupNear(target, event.currentTarget, event.clientX, event.clientY);
    if (!noteGroup) return;

    const noteId = noteGroup.getAttribute("id");
    if (!noteId) return;

    const entry = noteIndex.get(noteId);
    if (!entry) return;

    if (lastFlashedElRef.current) {
      lastFlashedElRef.current.classList.remove("choral-note-flash");
    }
    const flashed = noteGroup.closest("g.chord") ?? noteGroup;
    flashed.classList.add("choral-note-flash");
    lastFlashedElRef.current = flashed;

    if (flashTimerRef.current !== null) {
      window.clearTimeout(flashTimerRef.current);
    }
    flashTimerRef.current = window.setTimeout(() => {
      flashed.classList.remove("choral-note-flash");
    }, 340);

    onNoteTap(entry);
  };

  const handleSvgDoubleClick = (event: React.MouseEvent<HTMLDivElement>) => {
    if (editMode) {
      handleEditDoubleClick(event);
      return;
    }
    const target = event.target as Element | null;
    if (target?.closest(".cursor-grab-handle")) return;

    const noteGroup = findNoteGroupNear(target, event.currentTarget, event.clientX, event.clientY);
    if (noteGroup) {
      const noteId = noteGroup.getAttribute("id");
      const entry = noteId ? noteIndex.get(noteId) : undefined;
      if (entry) {
        onSeekBeat(entry.beatPosition);
        return;
      }
    }

    if (target?.closest("g.measure, g.system, svg")) {
      const beat = resolveBeatFromClientPoint(event.clientX, event.clientY);
      if (beat !== null) {
        onSeekBeat(beat);
      }
    }
  };

  /** Mesure et portée sous le pointeur, même entre deux portées ou au-dessus d'une portée. */
  /** Vrai si le pointeur est sur une portée (ou à moins de deux interlignes). */
  const isNearStaff = (target: Element | null, host: Element, clientX: number, clientY: number) => {
    const found = resolveStaffAt(target, host, clientX, clientY);
    if (!found) return false;
    const ys = staffLineYs(found.staffEl);
    if (ys.length < 2) return false;
    const space = (ys[ys.length - 1] - ys[0]) / (ys.length - 1);
    return clientY >= ys[0] - 2.5 * space && clientY <= ys[ys.length - 1] + 2.5 * space;
  };

  const resolveStaffAt = (
    target: Element | null,
    host: Element,
    clientX: number,
    clientY: number,
  ): { staffEl: Element; partId: string; measureNumber: number } | null => {
    let measureEl = target?.closest("g.measure[id]") ?? null;
    if (!measureEl) {
      let bestD = Infinity;
      for (const m of Array.from(host.querySelectorAll("g.measure[id]"))) {
        const r = m.getBoundingClientRect();
        if (clientX < r.left || clientX > r.right) continue;
        const d = clientY < r.top ? r.top - clientY : clientY > r.bottom ? clientY - r.bottom : 0;
        if (d < bestD) {
          bestD = d;
          measureEl = m;
        }
      }
      if (bestD > 90) measureEl = null;
    }
    if (!measureEl) return null;
    const entry = measureById.get(measureEl.getAttribute("id") ?? "");
    if (!entry) return null;
    const staffEls = Array.from(measureEl.querySelectorAll("g.staff"));
    const direct = target?.closest("g.staff");
    let staffIdx = direct ? staffEls.indexOf(direct) : -1;
    if (staffIdx < 0) {
      let bestD = Infinity;
      staffEls.forEach((st, idx) => {
        const ys = staffLineYs(st);
        const r = st.getBoundingClientRect();
        const top = ys[0] ?? r.top;
        const bottom = ys[ys.length - 1] ?? r.bottom;
        const d = clientY < top ? top - clientY : clientY > bottom ? clientY - bottom : 0;
        if (d < bestD) {
          bestD = d;
          staffIdx = idx;
        }
      });
    }
    if (staffIdx < 0 || staffIdx >= parts.length) return null;
    return {
      staffEl: staffEls[staffIdx],
      partId: parts[staffIdx].part_id,
      measureNumber: entry.measureNumber,
    };
  };

  const computeEditHit = (
    target: Element | null,
    host: Element,
    clientX: number,
    clientY: number,
    altKey: boolean,
  ): EditHit | null => {
    const st = resolveStaffAt(target, host, clientX, clientY);
    if (!st) return null;
    const els = staffEventElements(st.staffEl);
    const ys = staffLineYs(st.staffEl);
    let staffStep = 0;
    if (ys.length >= 2) {
      const gap = (ys[ys.length - 1] - ys[0]) / (ys.length - 1);
      staffStep = Math.round((ys[ys.length - 1] - clientY) / (gap / 2));
    }

    // Syllabe visée : elle appartient à sa note (ou à l'accord, dont on prend la première note).
    const verse = target?.closest("g.verse");
    let hitEl: Element | null = null;
    if (verse) {
      hitEl = verse.closest("g.note") ?? verse.closest("g.chord")?.querySelector("g.note") ?? null;
    }
    if (!hitEl) {
      const direct = target?.closest("g.note, g.rest, g.mRest, g.multiRest");
      if (direct && els.includes(direct)) hitEl = direct;
    }
    const gap = ys.length >= 2 ? (ys[ys.length - 1] - ys[0]) / (ys.length - 1) : 8;
    // Mesure qui ne contient qu'un silence (pause) : tout clic dans la portée le vise.
    if (
      !hitEl &&
      els.length === 1 &&
      !els[0].classList.contains("note") &&
      ys.length >= 2 &&
      clientY >= ys[0] - gap * 3 &&
      clientY <= ys[ys.length - 1] + gap * 3
    ) {
      hitEl = els[0];
    }
    if (!hitEl) {
      let bestD = Infinity;
      for (const el of els) {
        const r = headRect(el);
        if (r.width === 0 || r.height === 0) continue;
        // Les silences sont petits (une pause fait une demi-interligne) : zone élargie.
        const isRest = !el.classList.contains("note");
        const rx = isRest ? Math.max(r.width * 1.8, gap * 2.2) : Math.max(r.width * 1.6, 10);
        const ry = isRest ? Math.max(r.height * 1.5, gap * 2.2) : Math.max(r.height * 1.3, 9);
        const dx = (clientX - (r.left + r.width / 2)) / rx;
        const dy = (clientY - (r.top + r.height / 2)) / ry;
        const d = dx * dx + dy * dy;
        if (d <= 1 && d <= bestD) {
          bestD = d;
          hitEl = el;
        }
      }
    }
    let insertIndex = els.length;
    for (let i = 0; i < els.length; i += 1) {
      const r = headRect(els[i]);
      if (r.left + r.width / 2 > clientX) {
        insertIndex = i;
        break;
      }
    }
    const eventIndex = hitEl ? els.indexOf(hitEl) : -1;
    return {
      partId: st.partId,
      measureNumber: st.measureNumber,
      eventIndex: eventIndex >= 0 ? eventIndex : null,
      insertIndex,
      staffStep,
      elementCount: els.length,
      onLyric: Boolean(verse),
      altKey,
    };
  };

  /** Élément dessiné de la sélection d'édition (note ou silence), s'il est affiché. */
  const selectedEditElement = useCallback((): Element | null => {
    if (!editSelection || editSelection.eventIndex === null) return null;
    const partIdx = parts.findIndex((p) => p.part_id === editSelection.partId);
    if (partIdx < 0) return null;
    for (const m of measures) {
      if (m.measureNumber !== editSelection.measureNumber || !m.elementId) continue;
      const measureEl = document.getElementById(m.elementId);
      if (!measureEl) continue;
      const staffEl = measureEl.querySelectorAll("g.staff")[partIdx];
      if (!staffEl) return null;
      return staffEventElements(staffEl)[editSelection.eventIndex] ?? null;
    }
    return null;
  }, [editSelection, measures, parts]);

  /**
   * Position de la vue au moment d'une modification : le redessin de la partition, la mise au
   * point du champ des paroles ou le moteur d'affichage ne doivent pas la déplacer. Un défilement
   * fait par l'utilisateur (molette, glisser, clavier) libère la vue.
   */
  const scrollPinRef = useRef<{ el: HTMLElement; top: number; left: number; until: number } | null>(
    null,
  );
  const pinScroll = (from: Element | null) => {
    const el = from?.closest(".score-scroll-area, .pane-scroll-viewport") as HTMLElement | null;
    if (!el) return;
    scrollPinRef.current = {
      el,
      top: el.scrollTop,
      left: el.scrollLeft,
      until: performance.now() + 2500,
    };
  };
  useEffect(() => {
    if (!editMode) {
      scrollPinRef.current = null;
      return;
    }
    const release = () => {
      scrollPinRef.current = null;
    };
    const onScroll = (event: Event) => {
      const pin = scrollPinRef.current;
      if (!pin || event.target !== pin.el) return;
      if (performance.now() > pin.until) {
        scrollPinRef.current = null;
        return;
      }
      if (pin.el.scrollTop !== pin.top || pin.el.scrollLeft !== pin.left) {
        pin.el.scrollTop = pin.top;
        pin.el.scrollLeft = pin.left;
      }
    };
    const onKey = (event: KeyboardEvent) => {
      if (["PageUp", "PageDown", "Home", "End"].includes(event.key)) release();
    };
    // Clic sur la barre de défilement elle-même : l'utilisateur fait défiler.
    const onPointerDown = (event: PointerEvent) => {
      if (scrollPinRef.current && event.target === scrollPinRef.current.el) release();
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("wheel", release, { capture: true, passive: true });
    window.addEventListener("touchmove", release, { capture: true, passive: true });
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("wheel", release, true);
      window.removeEventListener("touchmove", release, true);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("pointerdown", onPointerDown, true);
    };
  }, [editMode]);
  // Après chaque redessin, la vue reprend la position épinglée si elle a bougé.
  useEffect(() => {
    const pin = scrollPinRef.current;
    if (!pin || performance.now() > pin.until) return;
    pin.el.scrollTop = pin.top;
    pin.el.scrollLeft = pin.left;
    pin.until = Math.max(pin.until, performance.now() + 800);
  }, [pages]);

  const [lyricBox, setLyricBox] = useState<{ pageIdx: number; left: number; top: number } | null>(
    null,
  );
  const lyricDoneRef = useRef(false);
  const lyricInputRef = useRef<HTMLInputElement | null>(null);

  // Mise au point du champ sans défilement automatique (WebKit recentre l'élément sinon) ;
  // la vue ne bouge que si le champ est hors de la fenêtre (note suivante sur une autre ligne).
  useEffect(() => {
    const input = lyricInputRef.current;
    if (!lyricBox || !input) return;
    if (document.activeElement !== input) {
      input.focus({ preventScroll: true });
      input.select();
    }
    const viewport = input.closest(".score-scroll-area, .pane-scroll-viewport") as HTMLElement | null;
    if (!viewport) return;
    const v = viewport.getBoundingClientRect();
    const r = input.getBoundingClientRect();
    let dy = 0;
    if (r.bottom > v.bottom - 12) dy = r.bottom - v.bottom + 60;
    else if (r.top < v.top + 12) dy = r.top - v.top - 60;
    if (dy !== 0) {
      viewport.scrollTop += dy;
      const pin = scrollPinRef.current;
      if (pin && pin.el === viewport) pin.top = viewport.scrollTop;
    }
  }, [lyricBox]);

  // Surligne la sélection et place le champ de saisie des paroles sous la note, après chaque rendu.
  useEffect(() => {
    document
      .querySelectorAll(".choral-edit-selected")
      .forEach((el) => el.classList.remove("choral-edit-selected"));
    if (!editMode) {
      setLyricBox(null);
      return;
    }
    const el = selectedEditElement();
    if (!el) {
      setLyricBox(null);
      return;
    }
    const group = el.closest("g.chord") ?? el;
    group.classList.add("choral-edit-selected");
    if (!lyricEditing) {
      setLyricBox(null);
      return;
    }
    const sheet = el.closest(".verovio-page-sheet") as HTMLElement | null;
    if (!sheet) return;
    const sheetRect = sheet.getBoundingClientRect();
    const head = headRect(el);
    const verse = group.querySelector("g.verse");
    let top: number;
    if (verse) {
      top = verse.getBoundingClientRect().top - 4;
    } else {
      const staffEl = el.closest("g.staff");
      const ys = staffEl ? staffLineYs(staffEl) : [];
      const gap = ys.length >= 2 ? (ys[ys.length - 1] - ys[0]) / (ys.length - 1) : 8;
      top = (ys[ys.length - 1] ?? head.bottom) + gap * 2.2;
    }
    lyricDoneRef.current = false;
    setLyricBox({
      pageIdx: Number(sheet.dataset.pageIndex ?? 0),
      left: head.left + head.width / 2 - sheetRect.left,
      top: top - sheetRect.top,
    });
    // `pages` et le zoom déplacent les notes : on recalcule après chaque rendu.
  }, [editMode, lyricEditing, selectedEditElement, pages, verovioZoom, currentPageIndex, rasterMode]);

  const commitLyric = (text: string | null, move: 1 | -1 | 0) => {
    if (lyricDoneRef.current) return;
    lyricDoneRef.current = true;
    pinScroll(lyricInputRef.current);
    onEditLyricCommit?.(text, move);
  };

  /** Glisser vertical en cours : la note suit le pointeur de degré en degré. */
  const pitchDragRef = useRef<{
    pointerId: number;
    host: HTMLElement;
    target: EditTarget;
    group: SVGGraphicsElement;
    startY: number;
    /** Demi-interligne en pixels écran (un degré). */
    half: number;
    /** Échelle verticale entre l'écran et le repère du dessin. */
    scaleY: number;
    steps: number;
  } | null>(null);

  const startPitchDrag = (event: React.PointerEvent<HTMLDivElement>, hit: EditHit) => {
    if (!onEditPitchDrag || hit.eventIndex === null || event.altKey) return;
    const partIdx = parts.findIndex((p) => p.part_id === hit.partId);
    const m = measures.find((x) => x.measureNumber === hit.measureNumber && x.elementId);
    const measureEl = m?.elementId ? document.getElementById(m.elementId) : null;
    const staffEl = measureEl?.querySelectorAll("g.staff")[partIdx];
    const el = staffEl ? staffEventElements(staffEl)[hit.eventIndex] : null;
    if (!staffEl || !el || !el.matches("g.note")) return;
    const lines = staffLineYs(staffEl);
    if (lines.length < 2) return;
    const half = (lines[lines.length - 1] - lines[0]) / ((lines.length - 1) * 2);
    const group = (el.closest("g.chord") ?? el) as SVGGraphicsElement;
    const scaleY = group.getScreenCTM?.()?.d || 1;
    if (half <= 0) return;
    pitchDragRef.current = {
      pointerId: event.pointerId,
      host: event.currentTarget,
      target: { partId: hit.partId, measureNumber: hit.measureNumber, eventIndex: hit.eventIndex },
      group,
      startY: event.clientY,
      half,
      scaleY,
      steps: 0,
    };
    try {
      event.currentTarget.setPointerCapture(event.pointerId);
    } catch {
      // Capture impossible (pointeur déjà relâché) : le glisser reste utilisable sans.
    }
  };

  const movePitchDrag = (event: React.PointerEvent<HTMLDivElement>): boolean => {
    const drag = pitchDragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return false;
    const steps = Math.max(-14, Math.min(14, Math.round((drag.startY - event.clientY) / drag.half)));
    if (steps !== drag.steps) {
      drag.steps = steps;
      drag.group.style.transform = steps
        ? `translate(0px, ${(-steps * drag.half) / drag.scaleY}px)`
        : "";
      drag.group.classList.toggle("choral-edit-dragging", steps !== 0);
      if (steps !== 0) onEditPitchDrag?.preview(drag.target, steps);
    }
    return true;
  };

  const endPitchDrag = (event: React.PointerEvent<HTMLDivElement>, cancelled: boolean) => {
    const drag = pitchDragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    pitchDragRef.current = null;
    drag.group.style.transform = "";
    drag.group.classList.remove("choral-edit-dragging");
    try {
      drag.host.releasePointerCapture(drag.pointerId);
    } catch {
      // Déjà relâchée.
    }
    if (!cancelled && drag.steps !== 0) {
      pinScroll(drag.host);
      onEditPitchDrag?.commit(drag.target, drag.steps);
    }
  };

  const handleEditPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    pinScroll(event.currentTarget);
    const hit = computeEditHit(
      event.target as Element | null,
      event.currentTarget,
      event.clientX,
      event.clientY,
      event.altKey,
    );
    if (hit) {
      onEditHit?.(hit);
      startPitchDrag(event, hit);
    }
  };

  const handleEditDoubleClick = (event: React.MouseEvent<HTMLDivElement>) => {
    pinScroll(event.currentTarget);
    const hit = computeEditHit(
      event.target as Element | null,
      event.currentTarget,
      event.clientX,
      event.clientY,
      false,
    );
    if (hit && hit.eventIndex !== null) onEditLyricOpen?.(hit);
  };

  // Index mesure -> position PDF normalisée (pour la synchronisation par interpolation en mode Côte à côte).
  const pdfMeasureTopByNumber = useMemo(() => {
    const map = new Map<number, { pageNumber: number; yTopNorm: number }>();
    if (!measureMap?.locations?.length) return map;
    for (const loc of measureMap.locations) {
      const existing = map.get(loc.measure_number);
      if (
        !existing ||
        loc.page_number < existing.pageNumber ||
        (loc.page_number === existing.pageNumber &&
          loc.y_top_norm < existing.yTopNorm)
      ) {
        map.set(loc.measure_number, {
          pageNumber: loc.page_number,
          yTopNorm: loc.y_top_norm,
        });
      }
    }
    return map;
  }, [measureMap]);

  const computeSplitScrollAnchors = useCallback((): Array<{
    vY: number;
    rY: number;
  }> => {
    const vEl = splitVerovioViewportRef.current;
    const rEl = splitRasterViewportRef.current;
    if (!vEl || !rEl) return [];

    const vMax = Math.max(0, vEl.scrollHeight - vEl.clientHeight);
    const rMax = Math.max(0, rEl.scrollHeight - rEl.clientHeight);
    const anchors: Array<{ vY: number; rY: number }> = [{ vY: 0, rY: 0 }];

    if (pdfMeasureTopByNumber.size > 0) {
      const vRect = vEl.getBoundingClientRect();
      const rRect = rEl.getBoundingClientRect();
      const systems = Array.from(vEl.querySelectorAll("g.system"));
      const rawPairs: Array<{ vY: number; rY: number }> = [];

      for (const sysEl of systems) {
        const firstMeasure = sysEl.querySelector("g.measure[id]");
        const mId = firstMeasure?.getAttribute("id");
        const mEntry = mId ? measureById.get(mId) : undefined;
        if (!mEntry) continue;
        const pdfLoc = pdfMeasureTopByNumber.get(mEntry.measureNumber);
        if (!pdfLoc) continue;
        const imgEl = rasterPageImgRefs.current.get(pdfLoc.pageNumber);
        if (!imgEl) continue;
        const imgRect = imgEl.getBoundingClientRect();
        if (imgRect.height <= 4) continue;

        const sysRect = sysEl.getBoundingClientRect();
        const vY = Math.max(
          0,
          Math.min(vMax, sysRect.top - vRect.top + vEl.scrollTop - 16),
        );
        const rImgTop = imgRect.top - rRect.top + rEl.scrollTop;
        const rY = Math.max(
          0,
          Math.min(rMax, rImgTop + pdfLoc.yTopNorm * imgRect.height - 16),
        );
        rawPairs.push({ vY, rY });
      }

      rawPairs.sort((a, b) => a.vY - b.vY);
      for (const pt of rawPairs) {
        const last = anchors[anchors.length - 1];
        if (pt.vY > last.vY + 6) {
          anchors.push({
            vY: pt.vY,
            rY: Math.max(last.rY, pt.rY),
          });
        }
      }
    }

    const last = anchors[anchors.length - 1];
    if (vMax > last.vY + 1 || rMax > last.rY + 1) {
      anchors.push({ vY: Math.max(last.vY + 1, vMax), rY: Math.max(last.rY, rMax) });
    }
    return anchors;
  }, [measureById, pdfMeasureTopByNumber]);

  const handleSplitPaneScroll = useCallback(
    (source: "verovio" | "raster") => {
      if (!syncSplitScroll || !isSplitMode) return;
      if (syncLockRef.current && syncLockRef.current !== source) return;

      const vEl = splitVerovioViewportRef.current;
      const rEl = splitRasterViewportRef.current;
      if (!vEl || !rEl) return;

      const anchors = computeSplitScrollAnchors();
      if (anchors.length < 2) return;

      syncLockRef.current = source;
      if (syncUnlockTimerRef.current !== null) {
        window.clearTimeout(syncUnlockTimerRef.current);
      }
      syncUnlockTimerRef.current = window.setTimeout(() => {
        syncLockRef.current = null;
        syncUnlockTimerRef.current = null;
      }, 65);

      const interpolate = (
        val: number,
        fromKey: "vY" | "rY",
        toKey: "vY" | "rY",
      ): number => {
        if (val <= anchors[0][fromKey]) return anchors[0][toKey];
        const lastAnchor = anchors[anchors.length - 1];
        if (val >= lastAnchor[fromKey]) return lastAnchor[toKey];

        for (let i = 0; i < anchors.length - 1; i += 1) {
          const a = anchors[i];
          const b = anchors[i + 1];
          if (val >= a[fromKey] && val <= b[fromKey]) {
            const span = b[fromKey] - a[fromKey];
            if (span <= 0.5) return a[toKey];
            const ratio = (val - a[fromKey]) / span;
            return a[toKey] + (b[toKey] - a[toKey]) * ratio;
          }
        }
        return lastAnchor[toKey];
      };

      if (source === "verovio") {
        const targetR = interpolate(vEl.scrollTop, "vY", "rY");
        if (Math.abs(rEl.scrollTop - targetR) > 1) {
          rEl.scrollTop = targetR;
        }
      } else {
        const targetV = interpolate(rEl.scrollTop, "rY", "vY");
        if (Math.abs(vEl.scrollTop - targetV) > 1) {
          vEl.scrollTop = targetV;
        }
      }
    },
    [computeSplitScrollAnchors, isSplitMode, syncSplitScroll],
  );

  useEffect(() => {
    return () => {
      if (syncUnlockTimerRef.current !== null) {
        window.clearTimeout(syncUnlockTimerRef.current);
      }
    };
  }, []);

  const renderVerovioSheets = () => (
    <div
      className="verovio-pages-stack"
      style={{
        width: `${verovioZoom}%`,
        minWidth: `${verovioZoom}%`,
      }}
    >
      {visiblePageIndices.map((pageIdx) => {
        const svgMarkup = pages[pageIdx];
        const showCursor =
          cursorOverlay !== null && cursorOverlay.pageIndex === pageIdx;

        return (
          <div
            key={pageIdx}
            ref={(el) => {
              pageRefs.current[pageIdx] = el;
            }}
            className={`verovio-page-sheet ${editMode ? "editing" : ""}`}
            style={
              editMode && editCursor
                ? ({ "--edit-cursor": editCursor } as React.CSSProperties)
                : undefined
            }
            onPointerDown={handleSvgPointerDown}
            onPointerMove={handleSvgPointerMove}
            onPointerUp={(e) => endPitchDrag(e, false)}
            onPointerCancel={(e) => endPitchDrag(e, true)}
            onPointerLeave={(e) => {
              setHoverNote(null);
              e.currentTarget.classList.remove("over-staff");
            }}
            onDoubleClick={handleSvgDoubleClick}
            data-page-index={pageIdx}
          >
            <div className="verovio-svg-host">
              <div
                className="verovio-svg-markup"
                dangerouslySetInnerHTML={{ __html: svgMarkup }}
              />

              {lyricBox && lyricBox.pageIdx === pageIdx && (
                <input
                  key={`${editSelection?.partId}-${editSelection?.measureNumber}-${editSelection?.eventIndex}`}
                  className="score-lyric-input"
                  style={{ left: lyricBox.left, top: lyricBox.top }}
                  ref={lyricInputRef}
                  defaultValue={lyricValue}
                  spellCheck={false}
                  aria-label="Syllabe de la note"
                  title="Entrée : valider · Tab : note suivante · Maj+Tab : précédente · Échap : annuler. « Glo- » si le mot continue, « a_ » pour une syllabe tenue."
                  onFocus={(e) => e.currentTarget.select()}
                  onPointerDown={(e) => e.stopPropagation()}
                  onDoubleClick={(e) => e.stopPropagation()}
                  onKeyDown={(e) => {
                    e.stopPropagation();
                    if (e.key === "Enter") {
                      e.preventDefault();
                      commitLyric(e.currentTarget.value, 0);
                    } else if (e.key === "Tab") {
                      e.preventDefault();
                      commitLyric(e.currentTarget.value, e.shiftKey ? -1 : 1);
                    } else if (e.key === "Escape") {
                      e.preventDefault();
                      commitLyric(null, 0);
                    }
                  }}
                  onBlur={(e) => commitLyric(e.currentTarget.value, 0)}
                />
              )}

              {showCursor && cursorOverlay && (
                <div
                  ref={cursorElRef}
                  className={`verovio-tempo-cursor ${isDraggingCursor ? "dragging" : ""}`}
                  style={{
                    left: `${cursorOverlay.xPct}%`,
                    top: `${cursorOverlay.topPct}%`,
                    height: `${cursorOverlay.heightPct}%`,
                  }}
                >
                  <span
                    className="cursor-grab-handle"
                    role="slider"
                    aria-label="Poignée du marqueur de lecture"
                    aria-valuenow={Math.round(currentBeat * 10) / 10}
                    title="Glissez cette poignée rouge (ou double-cliquez sur la partition) pour déplacer la lecture"
                    onPointerDown={handleCursorPointerDown}
                    onPointerMove={handleCursorPointerMove}
                    onPointerUp={handleCursorPointerUp}
                    onPointerCancel={handleCursorPointerUp}
                  />
                  <span className="cursor-line" />
                </div>
              )}
            </div>

          </div>
        );
      })}
    </div>
  );

  const renderPageStepper = () =>
    !continuousMode && pages.length > 1 ? (
      <div className="stepper-control" aria-label="Navigation par page">
        <button
          type="button"
          disabled={currentPageIndex === 0}
          onClick={() => setCurrentPageIndex((p) => Math.max(0, p - 1))}
          aria-label="Page précédente"
        >
          <ChevronLeft size={14} />
        </button>
        <span className="stepper-label">
          {currentPageIndex + 1} / {pages.length}
        </span>
        <button
          type="button"
          disabled={currentPageIndex >= pages.length - 1}
          onClick={() =>
            setCurrentPageIndex((p) => Math.min(pages.length - 1, p + 1))
          }
          aria-label="Page suivante"
        >
          <ChevronRight size={14} />
        </button>
      </div>
    ) : null;

  return (
    <div className="score-viewer-shell">
      <div className="score-viewer-banner">
        <span className="banner-hint">
          {editMode
            ? "Mode édition · Clic = sélectionner ou poser · Double-clic = paroles · Échap = sortir"
            : touchMode === "ear"
              ? "Clic = écouter · Double-clic = déplacer le curseur · Modifier = mode édition"
              : "Taper les notes en rythme pour suivre · Modifier = mode édition"}
        </span>

        <div className="viewer-controls">
          {onToggleEditMode && parts.length > 0 && (
            <button
              type="button"
              className={`btn-secondary-sm ${editMode ? "active-pill" : ""}`}
              onClick={() => onToggleEditMode(!editMode)}
              aria-pressed={editMode}
              title={
                editMode
                  ? "Revenir en mode lecture (Échap)"
                  : "Passer en mode édition : ajouter des notes, des silences et des paroles"
              }
            >
              <Pencil size={12} />
              {editMode ? "Édition" : "Modifier"}
            </button>
          )}
          {hasSourcePdf && (
            <>
              <div
                className="segmented-control compact"
                role="group"
                aria-label="Comparaison avec la partition originale"
              >
                <button
                  type="button"
                  className={`seg-btn ${rasterMode === "score" ? "active" : ""}`}
                  onClick={() => setRasterMode("score")}
                  title="Afficher la partition interactive seule"
                >
                  <Eye size={13} /> Partition
                </button>
                <button
                  type="button"
                  className={`seg-btn ${rasterMode === "split" ? "active" : ""}`}
                  onClick={() => setRasterMode("split")}
                  title="Afficher le PDF original à côté de la partition interactive"
                >
                  <Columns2 size={13} /> Côte à côte
                </button>
              </div>

            </>
          )}

          <div
            className="segmented-control compact"
            role="group"
            aria-label="Mode d'affichage"
          >
            <button
              type="button"
              className={`seg-btn ${continuousMode ? "active" : ""}`}
              onClick={() => onToggleContinuousMode(true)}
              title="Défilement continu"
            >
              <ScrollText size={13} /> Continu
            </button>
            <button
              type="button"
              className={`seg-btn ${!continuousMode ? "active" : ""}`}
              onClick={() => onToggleContinuousMode(false)}
              title="Affichage page par page"
            >
              <Columns2 size={13} /> Pages
            </button>
          </div>

          {!isSplitMode && (
            <>
              {renderPageStepper()}

              <ZoomControlBar
                label="Zoom de la partition"
                zoom={verovioZoom}
                onChange={setVerovioZoom}
              />

              <button
                type="button"
                className="icon-btn"
                onClick={() => setDarkStandMode((d) => !d)}
                title={darkStandMode ? "Revenir au mode clair" : "Mode sombre (toute l'interface)"}
                aria-label={darkStandMode ? "Mode clair" : "Mode sombre"}
              >
                {darkStandMode ? <Sun size={15} /> : <Moon size={15} />}
              </button>
            </>
          )}

          {verovioVersion && (
            <span className="verovio-badge">
              {measures.length} mes. · {notes.length} notes
            </span>
          )}
        </div>
      </div>


      {editMode && editToolbar}

      {isLoading && (
        <div className="score-scroll-area">
          <div className="score-state-card">
            Préparation de la partition…
          </div>
        </div>
      )}

      {error && !isLoading && (
        <div className="score-scroll-area">
          <div className="score-state-card error">{error}</div>
        </div>
      )}

      {canRenderContent && !isSplitMode && (
        <div ref={singleViewportRef} className="score-scroll-area">
          <div className="score-single-flow">{renderVerovioSheets()}</div>
        </div>
      )}

      {canRenderContent && isSplitMode && (
        <div className="score-split-grid">
          <section className="viewer-pane" aria-label="Vue PDF original">
            <div className="pane-toolbar">
              <div className="pane-toolbar-left">
                <span className="pane-toolbar-title">
                  <FileImage size={14} /> PDF original ({sourcePdfPages.length}{" "}
                  p.)
                </span>
                <button
                  type="button"
                  className={`btn-secondary-sm ${showRasterGuides ? "active-pill" : ""}`}
                  onClick={() => onToggleRasterGuides(!showRasterGuides)}
                  title="Afficher les repères de portées détectées sur le PDF original"
                >
                  <ScanLine size={13} />
                  Repères
                </button>
              </div>
              <div className="pane-toolbar-right">
                <ZoomControlBar
                  label="Zoom PDF original"
                  zoom={rasterZoom}
                  onChange={setRasterZoom}
                />
              </div>
            </div>

            <div
              ref={splitRasterViewportRef}
              className="pane-scroll-viewport"
              onScroll={() => handleSplitPaneScroll("raster")}
            >
              <div
                className="raster-column"
                style={{
                  width: `${rasterZoom}%`,
                  minWidth: `${rasterZoom}%`,
                }}
              >
                {isLoadingSourcePdf && sourcePdfPages.length === 0 ? (
                  <div className="score-state-card">
                    Chargement du PDF source…
                  </div>
                ) : (
                  sourcePdfPages.map((pdfPage) => (
                    <figure
                      key={`${sourcePdfKey}-p-${pdfPage.page_number}`}
                      className="raster-page-card"
                    >
                      <img
                        ref={(el) => {
                          rasterPageImgRefs.current.set(
                            pdfPage.page_number,
                            el,
                          );
                        }}
                        src={pdfPage.image_data_url}
                        alt={`PDF original page ${pdfPage.page_number}`}
                      />
                      <figcaption>Page {pdfPage.page_number}</figcaption>
                    </figure>
                  ))
                )}
              </div>
            </div>
          </section>

          <section className="viewer-pane" aria-label="Vue partition interactive">
            <div className="pane-toolbar">
              <div className="pane-toolbar-left">
                <span className="pane-toolbar-title">
                  <Music size={13} /> Partition
                </span>
                {renderPageStepper()}
                <button
                  type="button"
                  className={`btn-secondary-sm ${syncSplitScroll ? "active-pill" : ""}`}
                  onClick={() => setSyncSplitScroll((s) => !s)}
                  title={
                    syncSplitScroll
                      ? "Défilement synchronisé des deux vues (actif)"
                      : "Défilement indépendant des deux vues"
                  }
                >
                  {syncSplitScroll ? <Link2 size={12} /> : <Link2Off size={12} />}
                  Sync
                </button>
              </div>
              <div className="pane-toolbar-right">
                <ZoomControlBar
                  label="Zoom de la partition"
                  zoom={verovioZoom}
                  onChange={setVerovioZoom}
                />
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => setDarkStandMode((d) => !d)}
                  title={darkStandMode ? "Revenir au mode clair" : "Mode sombre (toute l'interface)"}
                  aria-label={darkStandMode ? "Mode clair" : "Mode sombre"}
                >
                  {darkStandMode ? <Sun size={14} /> : <Moon size={14} />}
                </button>
              </div>
            </div>

            <div
              ref={splitVerovioViewportRef}
              className="pane-scroll-viewport"
              onScroll={() => handleSplitPaneScroll("verovio")}
            >
              {renderVerovioSheets()}
            </div>
          </section>
        </div>
      )}
    </div>
  );
}
