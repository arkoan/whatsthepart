import { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronLeft,
  ChevronRight,
  Columns2,
  Eye,
  FileImage,
  Layers,
  Moon,
  Music,
  RotateCcw,
  ScanLine,
  ScrollText,
  Sparkles,
  Sun,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { usePinchZoom } from "../hooks/usePinchZoom";
import type {
  MeasureEntry,
  NoteEntry,
  PartConfig,
  SourcePdfPagePreview,
  TouchMode,
} from "../types/choral";

export type RasterViewMode = "score" | "overlay" | "split";

const MIN_ZOOM = 50;
const MAX_ZOOM = 300;
const ZOOM_STEP = 15;

export interface ScoreViewerProps {
  pages: string[];
  parts: PartConfig[];
  notes: NoteEntry[];
  measures: MeasureEntry[];
  currentBeat: number;
  touchMode: TouchMode;
  isLoading: boolean;
  error: string | null;
  verovioVersion: string | null;
  continuousMode: boolean;
  sourcePdfPages: SourcePdfPagePreview[];
  showRasterGuides: boolean;
  onToggleContinuousMode: (continuous: boolean) => void;
  onToggleRasterGuides: (show: boolean) => void;
  onNoteTap: (note: NoteEntry) => void;
  onSeekBeat: (beat: number) => void;
  onCursorDragStateChange?: (isDragging: boolean) => void;
  onRequestMeasureRepair?: (partId: string, measureNumber: number) => void;
}

interface BeatAnchorRect {
  beat: number;
  pageIndex: number;
  x: number;
  top: number;
  height: number;
  systemKey: string;
}

interface SystemGeometry {
  pageIndex: number;
  systemKey: string;
  top: number;
  bottom: number;
  height: number;
  anchors: BeatAnchorRect[];
}

interface CursorOverlay {
  pageIndex: number;
  systemKey: string;
  x: number;
  top: number;
  height: number;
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
 * avec vue de comparaison Raster PDF (Superposé à opacité réglable ou Côte à côte),
 * barres de zoom différenciées par vue et support du pincement trackpad/tactile.
 */
export function ScoreViewer({
  pages,
  parts,
  notes,
  measures,
  currentBeat,
  touchMode,
  isLoading,
  error,
  verovioVersion,
  continuousMode,
  sourcePdfPages,
  showRasterGuides,
  onToggleContinuousMode,
  onToggleRasterGuides,
  onNoteTap,
  onSeekBeat,
  onCursorDragStateChange,
  onRequestMeasureRepair,
}: ScoreViewerProps) {
  const [verovioZoom, setVerovioZoom] = useState<number>(100);
  const [rasterZoom, setRasterZoom] = useState<number>(100);
  const [darkStandMode, setDarkStandMode] = useState<boolean>(false);
  const [currentPageIndex, setCurrentPageIndex] = useState<number>(0);
  const [beatAnchors, setBeatAnchors] = useState<BeatAnchorRect[]>([]);
  const [systemsGeometry, setSystemsGeometry] = useState<SystemGeometry[]>([]);
  const [isDraggingCursor, setIsDraggingCursor] = useState<boolean>(false);

  // Contrôles de superposition / comparaison du raster PDF original
  const [rasterMode, setRasterMode] = useState<RasterViewMode>("score");
  const [overlayOpacity, setOverlayOpacity] = useState<number>(45);
  const [overlayOffsetY, setOverlayOffsetY] = useState<number>(0);
  const [overlayScale, setOverlayScale] = useState<number>(100);

  const pageRefs = useRef<Array<HTMLDivElement | null>>([]);
  const singleViewportRef = useRef<HTMLDivElement | null>(null);
  const splitVerovioViewportRef = useRef<HTMLDivElement | null>(null);
  const splitRasterViewportRef = useRef<HTMLDivElement | null>(null);
  const flashTimerRef = useRef<number | null>(null);
  const lastFlashedElRef = useRef<Element | null>(null);
  const isDraggingCursorRef = useRef<boolean>(false);
  const prevBeatForPageFollowRef = useRef<number>(currentBeat);
  const cursorElRef = useRef<HTMLDivElement | null>(null);
  const lastScrolledSystemRef = useRef<string | null>(null);

  const hasSourcePdf = sourcePdfPages.length > 0;
  const isSplitMode = rasterMode === "split" && hasSourcePdf;

  useEffect(() => {
    if (!hasSourcePdf && rasterMode !== "score") {
      setRasterMode("score");
    }
  }, [hasSourcePdf, rasterMode]);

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

  useEffect(() => {
    setCurrentPageIndex(0);
  }, [pages]);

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

  // Mesure les coordonnées réelles des notes et mesures rendues par Verovio pour placer
  // et glisser le curseur de lecture de manière fluide, même sur les mesures de silence.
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
        const containerRect = container.getBoundingClientRect();
        if (containerRect.width === 0 || containerRect.height === 0) continue;

        const systems = Array.from(container.querySelectorAll("g.system"));
        systems.forEach((systemEl, sysIdx) => {
          const sysRect = systemEl.getBoundingClientRect();
          const sysTop = sysRect.top - containerRect.top;
          const sysHeight = Math.max(40, sysRect.height);
          const systemKey = `${pageIdx}:${sysIdx}`;
          const systemAnchorsByBeat = new Map<string, BeatAnchorRect>();

          const registerAnchor = (beat: number, x: number, overwrite = false) => {
            const beatKey = `${systemKey}:${beat.toFixed(4)}`;
            if (overwrite || !systemAnchorsByBeat.has(beatKey)) {
              const anchor: BeatAnchorRect = {
                beat,
                pageIndex: pageIdx,
                x,
                top: sysTop,
                height: sysHeight,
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

            const noteRect = noteEl.getBoundingClientRect();
            const centerX =
              noteRect.left - containerRect.left + noteRect.width * 0.5;
            registerAnchor(entry.beatPosition, centerX, false);
          });

          // Ajoute des ancres aux bornes des mesures (utile pour les mesures de silences et le glisser fluide).
          const measureEls = Array.from(
            systemEl.querySelectorAll("g.measure[id]"),
          );
          measureEls.forEach((measureEl, mIdx) => {
            const mId = measureEl.getAttribute("id");
            if (!mId) return;
            const mEntry = measureById.get(mId);
            if (!mEntry) return;
            const mRect = measureEl.getBoundingClientRect();
            if (mRect.width <= 4) return;
            const leftX = mRect.left - containerRect.left + Math.min(12, mRect.width * 0.12);
            const rightX = mRect.right - containerRect.left - Math.min(6, mRect.width * 0.05);

            const hasStartNote = Array.from(systemAnchorsByBeat.values()).some(
              (a) => Math.abs(a.beat - mEntry.startBeat) < 0.05,
            );
            if (!hasStartNote) {
              registerAnchor(mEntry.startBeat, leftX, false);
            }
            if (mIdx === measureEls.length - 1) {
              const hasEndAnchor = Array.from(systemAnchorsByBeat.values()).some(
                (a) => Math.abs(a.beat - mEntry.endBeat) < 0.05,
              );
              if (!hasEndAnchor) {
                registerAnchor(mEntry.endBeat, rightX, false);
              }
            }
          });

          const sysSorted = Array.from(systemAnchorsByBeat.values()).sort(
            (a, b) => a.beat - b.beat,
          );
          if (sysSorted.length > 0) {
            collectedSystems.push({
              pageIndex: pageIdx,
              systemKey,
              top: sysTop,
              bottom: sysTop + sysHeight,
              height: sysHeight,
              anchors: sysSorted,
            });
          }
        });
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
    verovioZoom,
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
        x: prev.x + (next.x - prev.x) * ratio,
        top: prev.top,
        height: prev.height,
      };
    }

    return {
      pageIndex: prev.pageIndex,
      systemKey: prev.systemKey,
      x: prev.x,
      top: prev.top,
      height: prev.height,
    };
  }, [beatAnchors, currentBeat]);

  // Garde automatiquement le système courant visible lorsque le marqueur change de ligne (sauf pendant un glisser manuel).
  useEffect(() => {
    if (!cursorOverlay || isDraggingCursorRef.current) return;
    if (lastScrolledSystemRef.current === cursorOverlay.systemKey) return;
    const isInitial = lastScrolledSystemRef.current === null;
    lastScrolledSystemRef.current = cursorOverlay.systemKey;
    if (isInitial) return;
    cursorElRef.current?.scrollIntoView({
      behavior: "smooth",
      block: "nearest",
      inline: "nearest",
    });
  }, [cursorOverlay]);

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

    // 1. Trouve la page la plus proche verticalement du pointeur.
    let bestPageIdx: number | null = null;
    let bestPageRect: DOMRect | null = null;
    let bestPageDist = Number.POSITIVE_INFINITY;

    for (const pageIdx of visiblePageIndices) {
      const container = pageRefs.current[pageIdx];
      if (!container) continue;
      const rect = container.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;
      const dist =
        clientY < rect.top
          ? rect.top - clientY
          : clientY > rect.bottom
            ? clientY - rect.bottom
            : 0;
      if (dist < bestPageDist) {
        bestPageDist = dist;
        bestPageIdx = pageIdx;
        bestPageRect = rect;
      }
    }

    if (bestPageIdx === null || !bestPageRect) return null;

    const localX = clientX - bestPageRect.left;
    const localY = clientY - bestPageRect.top;

    // 2. Sélectionne le système de cette page contenant `localY` (ou le plus proche verticalement).
    const pageSystems = systemsGeometry.filter(
      (s) => s.pageIndex === bestPageIdx,
    );
    if (pageSystems.length === 0) return null;

    let bestSys = pageSystems[0];
    let bestSysDist = Number.POSITIVE_INFINITY;
    for (const sys of pageSystems) {
      const dist =
        localY < sys.top
          ? sys.top - localY
          : localY > sys.bottom
            ? localY - sys.bottom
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
    const byX = [...anchors].sort((a, b) => a.x - b.x);
    if (localX <= byX[0].x) return byX[0].beat;
    if (localX >= byX[byX.length - 1].x) return byX[byX.length - 1].beat;

    for (let i = 0; i < byX.length - 1; i += 1) {
      const left = byX[i];
      const right = byX[i + 1];
      if (localX >= left.x && localX <= right.x) {
        const spanX = right.x - left.x;
        if (spanX <= 0.5) return left.beat;
        const ratio = (localX - left.x) / spanX;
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

  const handleSvgPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    const target = event.target as Element | null;
    if (target?.closest(".cursor-grab-handle")) return;

    const noteGroup = target?.closest("g.note");
    if (!noteGroup) return;

    const noteId = noteGroup.getAttribute("id");
    if (!noteId) return;

    const entry = noteIndex.get(noteId);
    if (!entry) return;

    if (lastFlashedElRef.current) {
      lastFlashedElRef.current.classList.remove("choral-note-flash");
    }
    noteGroup.classList.add("choral-note-flash");
    lastFlashedElRef.current = noteGroup;

    if (flashTimerRef.current !== null) {
      window.clearTimeout(flashTimerRef.current);
    }
    flashTimerRef.current = window.setTimeout(() => {
      noteGroup.classList.remove("choral-note-flash");
    }, 340);

    onNoteTap(entry);
  };

  const handleSvgDoubleClick = (event: React.MouseEvent<HTMLDivElement>) => {
    const target = event.target as Element | null;
    if (target?.closest(".cursor-grab-handle")) return;

    const noteGroup = target?.closest("g.note");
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

  const defaultRepairPartId = useMemo(() => {
    const preferred =
      parts.find((p) => p.mix_mode === "solo") ??
      parts.find((p) => p.mix_mode === "focus") ??
      parts[0];
    return preferred?.part_id ?? "P1";
  }, [parts]);

  const activePlayheadMeasureNumber = useMemo(() => {
    if (measures.length === 0) return 1;
    let found = measures[0].measureNumber;
    for (const m of measures) {
      if (m.startBeat <= currentBeat + 0.02) {
        found = m.measureNumber;
      } else {
        break;
      }
    }
    return found;
  }, [measures, currentBeat]);

  const handleSvgContextMenu = (event: React.MouseEvent<HTMLDivElement>) => {
    if (!onRequestMeasureRepair) return;
    const target = event.target as Element | null;
    if (!target || target.closest(".cursor-grab-handle")) return;

    const noteGroup = target.closest("g.note");
    if (noteGroup) {
      const noteId = noteGroup.getAttribute("id");
      const entry = noteId ? noteIndex.get(noteId) : undefined;
      if (entry) {
        event.preventDefault();
        onRequestMeasureRepair(entry.partId, entry.measureNumber);
        return;
      }
    }

    const measureEl = target.closest("g.measure");
    if (!measureEl) return;

    const measureId = measureEl.getAttribute("id");
    const matchedMeasure = measureId ? measureById.get(measureId) : undefined;
    const resolvedMeasureNum =
      matchedMeasure?.measureNumber ?? activePlayheadMeasureNumber;

    let resolvedPartId = defaultRepairPartId;
    const staffEls = Array.from(measureEl.querySelectorAll("g.staff"));
    if (staffEls.length > 0 && parts.length > 0) {
      const directStaff = target.closest("g.staff");
      let staffIdx = directStaff ? staffEls.indexOf(directStaff) : -1;
      if (staffIdx < 0) {
        // Si le clic droit tombe entre deux portées de la mesure, choisit la portée la plus proche en Y.
        let bestDist = Number.POSITIVE_INFINITY;
        staffEls.forEach((stEl, idx) => {
          const rect = stEl.getBoundingClientRect();
          const midY = (rect.top + rect.bottom) / 2;
          const dist = Math.abs(event.clientY - midY);
          if (dist < bestDist) {
            bestDist = dist;
            staffIdx = idx;
          }
        });
      }
      if (staffIdx >= 0 && staffIdx < parts.length) {
        resolvedPartId = parts[staffIdx].part_id;
      }
    }

    event.preventDefault();
    onRequestMeasureRepair(resolvedPartId, resolvedMeasureNum);
  };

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
            className={`verovio-page-sheet ${darkStandMode ? "dark-stand" : ""}`}
            onPointerDown={handleSvgPointerDown}
            onDoubleClick={handleSvgDoubleClick}
            onContextMenu={handleSvgContextMenu}
          >
            <div
              className="verovio-svg-host"
              dangerouslySetInnerHTML={{ __html: svgMarkup }}
            />

            {rasterMode === "overlay" && hasSourcePdf && (
              <div
                className="raster-overlay-layer"
                style={{
                  opacity: overlayOpacity / 100,
                  transform: `translateY(${overlayOffsetY}px) scale(${overlayScale / 100})`,
                }}
              >
                {continuousMode ? (
                  sourcePdfPages.map((pdfPage) => (
                    <img
                      key={pdfPage.page_number}
                      src={pdfPage.image_data_url}
                      alt={`Raster superposé page ${pdfPage.page_number}`}
                    />
                  ))
                ) : sourcePdfPages[pageIdx] ? (
                  <img
                    src={sourcePdfPages[pageIdx].image_data_url}
                    alt={`Raster superposé page ${pageIdx + 1}`}
                  />
                ) : null}
              </div>
            )}

            {showCursor && cursorOverlay && (
              <div
                ref={cursorElRef}
                className={`verovio-tempo-cursor ${isDraggingCursor ? "dragging" : ""}`}
                style={{
                  transform: `translate3d(${cursorOverlay.x}px, ${cursorOverlay.top}px, 0)`,
                  height: `${cursorOverlay.height}px`,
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
          {touchMode === "ear"
            ? "Mode Oreille — cliquez une note pour l'entendre, double-cliquez pour déplacer le marqueur, clic droit sur une mesure pour la corriger."
            : "Mode Suivi / Recalage — 1er tap pour recaler, 2e tap pour ajuster le BPM, clic droit sur une mesure pour la corriger."}
        </span>

        <div className="viewer-controls">
          {onRequestMeasureRepair && parts.length > 0 && (
            <button
              type="button"
              className="btn-secondary-sm"
              onClick={() =>
                onRequestMeasureRepair(
                  defaultRepairPartId,
                  activePlayheadMeasureNumber,
                )
              }
              title="Réanalyser une mesure à 500 DPI ou corriger ses notes manuellement (ou clic droit sur une mesure)"
            >
              <Sparkles size={13} />
              Corriger mesure
            </button>
          )}
          {hasSourcePdf && (
            <>
              <div
                className="segmented-control compact"
                role="group"
                aria-label="Comparaison avec le PDF original"
              >
                <button
                  type="button"
                  className={`seg-btn ${rasterMode === "score" ? "active" : ""}`}
                  onClick={() => setRasterMode("score")}
                  title="Partition Verovio seule"
                >
                  <Eye size={13} /> Verovio
                </button>
                <button
                  type="button"
                  className={`seg-btn ${rasterMode === "overlay" ? "active" : ""}`}
                  onClick={() => setRasterMode("overlay")}
                  title="Superposer le raster PDF original sur la partition"
                >
                  <Layers size={13} /> Superposé
                </button>
                <button
                  type="button"
                  className={`seg-btn ${rasterMode === "split" ? "active" : ""}`}
                  onClick={() => setRasterMode("split")}
                  title="Afficher le raster PDF original à côté de Verovio avec zooms indépendants"
                >
                  <Columns2 size={13} /> Côte à côte
                </button>
              </div>

              {rasterMode === "overlay" && (
                <button
                  type="button"
                  className={`btn-secondary-sm ${showRasterGuides ? "active-pill" : ""}`}
                  onClick={() => onToggleRasterGuides(!showRasterGuides)}
                  title="Afficher les portées détectées (bleu) et les lignes de coupe ONNX (ambre)"
                >
                  <ScanLine size={13} />
                  Repères OMR
                </button>
              )}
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
                label="Zoom partition Verovio"
                zoom={verovioZoom}
                onChange={setVerovioZoom}
              />

              <button
                type="button"
                className="icon-btn"
                onClick={() => setDarkStandMode((d) => !d)}
                title="Basculer le mode pupitre sombre"
                aria-label="Mode pupitre sombre"
              >
                {darkStandMode ? <Sun size={15} /> : <Moon size={15} />}
              </button>
            </>
          )}

          {verovioVersion && (
            <span className="verovio-badge">
              Verovio WASM {verovioVersion} • {notes.length} notes
            </span>
          )}
        </div>
      </div>

      {hasSourcePdf && rasterMode === "overlay" && (
        <div className="raster-overlay-toolbar">
          <span className="pane-toolbar-title">
            <FileImage size={13} /> Calque PDF
          </span>

          <label className="slider-control">
            <span>Opacité : {overlayOpacity} %</span>
            <input
              type="range"
              min={10}
              max={90}
              value={overlayOpacity}
              onChange={(e) => setOverlayOpacity(Number(e.target.value))}
            />
          </label>

          <label className="slider-control">
            <span>Décalage Y : {overlayOffsetY} px</span>
            <input
              type="range"
              min={-240}
              max={240}
              value={overlayOffsetY}
              onChange={(e) => setOverlayOffsetY(Number(e.target.value))}
            />
          </label>

          <label className="slider-control">
            <span>Échelle PDF : {overlayScale} %</span>
            <input
              type="range"
              min={60}
              max={150}
              value={overlayScale}
              onChange={(e) => setOverlayScale(Number(e.target.value))}
            />
          </label>

          <button
            type="button"
            className="status-dismiss"
            onClick={() => {
              setOverlayOpacity(45);
              setOverlayOffsetY(0);
              setOverlayScale(100);
            }}
          >
            Réinitialiser
          </button>
        </div>
      )}

      {isLoading && (
        <div className="score-scroll-area">
          <div className="score-state-card">
            Gravure de la partition avec Verovio WASM…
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
                  title="Afficher les portées détectées (bleu) et les lignes de coupe ONNX (ambre)"
                >
                  <ScanLine size={13} />
                  Repères OMR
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
            >
              <div
                className="raster-column"
                style={{
                  width: `${rasterZoom}%`,
                  minWidth: `${rasterZoom}%`,
                }}
              >
                {sourcePdfPages.map((pdfPage) => (
                  <figure key={pdfPage.page_number} className="raster-page-card">
                    <img
                      src={pdfPage.image_data_url}
                      alt={`PDF original page ${pdfPage.page_number}`}
                    />
                    <figcaption>Page {pdfPage.page_number}</figcaption>
                  </figure>
                ))}
              </div>
            </div>
          </section>

          <section className="viewer-pane" aria-label="Vue partition Verovio">
            <div className="pane-toolbar">
              <div className="pane-toolbar-left">
                <span className="pane-toolbar-title">
                  <Music size={14} /> Partition Verovio
                </span>
                {renderPageStepper()}
              </div>
              <div className="pane-toolbar-right">
                <ZoomControlBar
                  label="Zoom partition Verovio"
                  zoom={verovioZoom}
                  onChange={setVerovioZoom}
                />
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => setDarkStandMode((d) => !d)}
                  title="Basculer le mode pupitre sombre"
                  aria-label="Mode pupitre sombre"
                >
                  {darkStandMode ? <Sun size={15} /> : <Moon size={15} />}
                </button>
              </div>
            </div>

            <div
              ref={splitVerovioViewportRef}
              className="pane-scroll-viewport"
            >
              {renderVerovioSheets()}
            </div>
          </section>
        </div>
      )}
    </div>
  );
}
