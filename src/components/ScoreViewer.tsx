import { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronLeft,
  ChevronRight,
  Columns2,
  Moon,
  ScrollText,
  Sun,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import type { NoteEntry, PartConfig, TouchMode } from "../types/choral";

export interface ScoreViewerProps {
  pages: string[];
  parts: PartConfig[];
  notes: NoteEntry[];
  currentBeat: number;
  touchMode: TouchMode;
  isLoading: boolean;
  error: string | null;
  verovioVersion: string | null;
  continuousMode: boolean;
  onToggleContinuousMode: (continuous: boolean) => void;
  onNoteTap: (note: NoteEntry) => void;
}

interface BeatAnchorRect {
  beat: number;
  pageIndex: number;
  x: number;
  top: number;
  height: number;
  systemKey: string;
}

interface CursorOverlay {
  pageIndex: number;
  x: number;
  top: number;
  height: number;
}

/**
 * Visionneuse de partition Verovio WASM (SVG interactif en système ouvert).
 * - Délégation `pointerdown` sur `<g class="note" id="...">` -> `NoteIndex`.
 * - Mode Page par page / Défilement continu, zoom fluide et mode pupitre sombre.
 * - Curseur de suivi de tempo interpolé sur les positions réelles des notes gravées par Verovio.
 */
export function ScoreViewer({
  pages,
  parts,
  notes,
  currentBeat,
  touchMode,
  isLoading,
  error,
  verovioVersion,
  continuousMode,
  onToggleContinuousMode,
  onNoteTap,
}: ScoreViewerProps) {
  const [zoomPercent, setZoomPercent] = useState<number>(100);
  const [darkStandMode, setDarkStandMode] = useState<boolean>(false);
  const [currentPageIndex, setCurrentPageIndex] = useState<number>(0);
  const [beatAnchors, setBeatAnchors] = useState<BeatAnchorRect[]>([]);

  const pageRefs = useRef<Array<HTMLDivElement | null>>([]);
  const flashTimerRef = useRef<number | null>(null);
  const lastFlashedElRef = useRef<Element | null>(null);

  const noteIndex = useMemo(() => {
    const map = new Map<string, NoteEntry>();
    for (const note of notes) {
      map.set(note.id, note);
    }
    return map;
  }, [notes]);

  useEffect(() => {
    setCurrentPageIndex(0);
  }, [pages]);

  // Applique les styles visuels de mixage (voix muette / mise en avant) sur les `<g class="staff">` Verovio.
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
  }, [pages, parts, currentPageIndex, continuousMode]);

  // Mesure les coordonnées réelles des notes rendues par Verovio pour placer le curseur de tempo.
  useEffect(() => {
    const raf = requestAnimationFrame(() => {
      const anchorsByBeat = new Map<string, BeatAnchorRect>();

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

          const noteEls = systemEl.querySelectorAll("g.note[id]");
          noteEls.forEach((noteEl) => {
            const id = noteEl.getAttribute("id");
            if (!id) return;
            const entry = noteIndex.get(id);
            if (!entry) return;

            const noteRect = noteEl.getBoundingClientRect();
            const centerX = noteRect.left - containerRect.left + noteRect.width * 0.5;
            const beatKey = `${systemKey}:${entry.beatPosition.toFixed(4)}`;

            if (!anchorsByBeat.has(beatKey)) {
              anchorsByBeat.set(beatKey, {
                beat: entry.beatPosition,
                pageIndex: pageIdx,
                x: centerX,
                top: sysTop,
                height: sysHeight,
                systemKey,
              });
            }
          });
        });
      }

      const sorted = Array.from(anchorsByBeat.values()).sort(
        (a, b) => a.beat - b.beat,
      );
      setBeatAnchors(sorted);
    });

    return () => cancelAnimationFrame(raf);
  }, [pages, noteIndex, zoomPercent, continuousMode, currentPageIndex]);

  // Calcul de la position interpolée du curseur sur le système actif.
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
        x: prev.x + (next.x - prev.x) * ratio,
        top: prev.top,
        height: prev.height,
      };
    }

    return {
      pageIndex: prev.pageIndex,
      x: prev.x,
      top: prev.top,
      height: prev.height,
    };
  }, [beatAnchors, currentBeat]);

  // Surlignage en direct des notes sous le temps courant.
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
  }, [currentBeat, notes, pages, currentPageIndex, continuousMode]);

  const handleSvgPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    const target = event.target as Element | null;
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

  const visiblePageIndices = continuousMode
    ? pages.map((_, idx) => idx)
    : pages.length > 0
      ? [Math.min(currentPageIndex, pages.length - 1)]
      : [];

  return (
    <div className="score-viewer-shell">
      <div className="score-viewer-banner">
        <span className="banner-hint">
          {touchMode === "ear"
            ? "Mode Oreille — touchez une note sur la partition pour l'entendre."
            : "Mode Suivi / Recalage — 1er tap pour recaler le curseur, 2e tap pour ajuster le BPM."}
        </span>

        <div className="viewer-controls">
          <div className="segmented-control compact" role="group" aria-label="Mode d'affichage">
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

          {!continuousMode && pages.length > 1 && (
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
          )}

          <div className="stepper-control" aria-label="Zoom partition">
            <button
              type="button"
              onClick={() => setZoomPercent((z) => Math.max(60, z - 10))}
              aria-label="Dézoomer"
            >
              <ZoomOut size={14} />
            </button>
            <span className="stepper-label">{zoomPercent}%</span>
            <button
              type="button"
              onClick={() => setZoomPercent((z) => Math.min(180, z + 10))}
              aria-label="Zoomer"
            >
              <ZoomIn size={14} />
            </button>
          </div>

          <button
            type="button"
            className="icon-btn"
            onClick={() => setDarkStandMode((d) => !d)}
            title="Basculer le mode pupitre sombre"
            aria-label="Mode pupitre sombre"
          >
            {darkStandMode ? <Sun size={15} /> : <Moon size={15} />}
          </button>

          {verovioVersion && (
            <span className="verovio-badge">
              Verovio WASM {verovioVersion} • {notes.length} notes
            </span>
          )}
        </div>
      </div>

      <div className="score-scroll-area">
        {isLoading && (
          <div className="score-state-card">
            Gravure de la partition avec Verovio WASM…
          </div>
        )}

        {error && !isLoading && (
          <div className="score-state-card error">{error}</div>
        )}

        {!isLoading && !error && visiblePageIndices.length > 0 && (
          <div
            className="verovio-pages-stack"
            style={{ width: `${zoomPercent}%`, maxWidth: `${Math.max(100, zoomPercent)}%` }}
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
                  className={`verovio-page-sheet ${
                    darkStandMode ? "dark-stand" : ""
                  }`}
                  onPointerDown={handleSvgPointerDown}
                >
                  <div
                    className="verovio-svg-host"
                    dangerouslySetInnerHTML={{ __html: svgMarkup }}
                  />

                  {showCursor && cursorOverlay && (
                    <div
                      className="verovio-tempo-cursor"
                      style={{
                        transform: `translate3d(${cursorOverlay.x}px, ${cursorOverlay.top}px, 0)`,
                        height: `${cursorOverlay.height}px`,
                      }}
                    />
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
