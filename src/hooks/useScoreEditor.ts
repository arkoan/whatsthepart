import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type { EditableMeasureEvent, PartConfig, ProjectMeta } from "../types/choral";
import type { EditHit, EditSelection } from "../components/ScoreViewer";
import {
  addChordNote,
  eventDuration,
  eventToMidi,
  expectedMeasureTicks,
  firstSungIndex,
  insertEvent,
  isSungEvent,
  makeEvent,
  measureTicks,
  nextSungIndex,
  pitchFromStaffStep,
  planLink,
  removeEvent,
  replaceRestWithNote,
  setAlter,
  setDuration,
  setLyric,
  toggleRest,
  toggleTieStart,
  transposeEvent,
  type EditResult,
  type EditTool,
  type InputDuration,
} from "../services/measureEditing";

/** Contenu éditable d'une mesure d'un pupitre, lu dans la partition courante. */
export interface MeasureContext {
  xml: string;
  partId: string;
  measureNumber: number;
  clef: string;
  keyFifths: number;
  timeBeats: number;
  timeBeatType: number;
  events: EditableMeasureEvent[];
}

interface Options {
  adapter: PlatformAdapter;
  projectPath: string | null;
  musicxml: string;
  meta: ProjectMeta;
  parts: PartConfig[];
  totalMeasures: number;
  setMusicxml: (xml: string) => void;
  /** Appelé après chaque modification écrite (le Book doit être enregistré). */
  onEdited: () => void;
  onStatus: (message: string) => void;
  /** Ouvre l'éditeur de mesure détaillé. */
  onOpenDetailedEditor: (partId: string, measureNumber: number) => void;
  /** Une fenêtre est ouverte : le clavier ne doit pas agir sur la partition. */
  keyboardBlocked: boolean;
}

const UNDO_LIMIT = 60;
/** Au-delà, un clic est trop loin de la portée pour y poser une note. */
const MIN_STAFF_STEP = -8;
const MAX_STAFF_STEP = 16;

const DURATION_KEYS: Record<string, string> = {
  "3": "16th",
  "4": "eighth",
  "5": "quarter",
  "6": "half",
  "7": "whole",
};

export function useScoreEditor({
  adapter,
  projectPath,
  musicxml,
  meta,
  parts,
  totalMeasures,
  setMusicxml,
  onEdited,
  onStatus,
  onOpenDetailedEditor,
  keyboardBlocked,
}: Options) {
  const [editMode, setEditModeState] = useState(false);
  const [tool, setTool] = useState<EditTool>("note");
  const [duration, setInputDuration] = useState<InputDuration>({
    noteType: "quarter",
    dots: 0,
    triplet: false,
  });
  const [selection, setSelection] = useState<EditSelection | null>(null);
  const [lyricEditing, setLyricEditing] = useState(false);
  const [context, setContext] = useState<MeasureContext | null>(null);
  const [warning, setWarning] = useState<string | null>(null);
  const [undoStack, setUndoStack] = useState<string[]>([]);
  const [redoStack, setRedoStack] = useState<string[]>([]);
  /** Outil Liaison : note de départ choisie, en attente de la note d'arrivée. */
  const [linkStart, setLinkStartState] = useState<EditSelection | null>(null);
  const linkStartRef = useRef<EditSelection | null>(null);
  const setLinkStart = useCallback((s: EditSelection | null) => {
    linkStartRef.current = s;
    setLinkStartState(s);
  }, []);

  const xmlRef = useRef(musicxml);
  xmlRef.current = musicxml;
  const metaRef = useRef(meta);
  metaRef.current = meta;
  const busyRef = useRef<Promise<unknown>>(Promise.resolve());

  // Enregistrement différé : la partition s'affiche tout de suite, le fichier est écrit juste après
  // (une seule écriture pour une rafale de modifications, jamais deux écritures en même temps).
  const pendingSaveRef = useRef<{ path: string; xml: string } | null>(null);
  const saveTimerRef = useRef<number | null>(null);
  const saveChainRef = useRef<Promise<void>>(Promise.resolve());
  const onStatusRef = useRef(onStatus);
  onStatusRef.current = onStatus;

  const flushSave = useCallback((): Promise<void> => {
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const pending = pendingSaveRef.current;
    if (!pending) return saveChainRef.current;
    pendingSaveRef.current = null;
    saveChainRef.current = saveChainRef.current.then(() =>
      adapter.saveProject(pending.path, metaRef.current, pending.xml).catch((err) => {
        onStatusRef.current(
          `Enregistrement impossible : ${err instanceof Error ? err.message : String(err)}`,
        );
      }),
    );
    return saveChainRef.current;
  }, [adapter]);

  const scheduleSave = useCallback(
    (xml: string) => {
      if (!projectPath) return;
      pendingSaveRef.current = { path: projectPath, xml };
      if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = window.setTimeout(() => void flushSave(), 350);
    },
    [flushSave, projectPath],
  );

  // Changement de morceau, fermeture de la fenêtre : rien ne doit rester en attente.
  useEffect(() => {
    const onHide = () => void flushSave();
    window.addEventListener("pagehide", onHide);
    window.addEventListener("beforeunload", onHide);
    return () => {
      window.removeEventListener("pagehide", onHide);
      window.removeEventListener("beforeunload", onHide);
      void flushSave();
    };
  }, [flushSave, projectPath]);

  /** Les modifications sont faites l'une après l'autre, dans l'ordre des clics et des touches. */
  const enqueue = useCallback(<T,>(job: () => Promise<T>): Promise<T> => {
    const run = busyRef.current.then(job, job);
    busyRef.current = run.catch(() => undefined);
    return run;
  }, []);

  const loadContext = useCallback(
    async (partId: string, measureNumber: number): Promise<MeasureContext> => {
      const xml = xmlRef.current;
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
        xml,
      );
      return {
        xml,
        partId,
        measureNumber,
        clef: res.clef,
        keyFifths: res.key_fifths,
        timeBeats: res.time_beats,
        timeBeatType: res.time_beat_type,
        events: res.current_events,
      };
    },
    [adapter],
  );

  const contextFor = useCallback(
    async (partId: string, measureNumber: number): Promise<MeasureContext> => {
      const c = context;
      if (
        c &&
        c.xml === xmlRef.current &&
        c.partId === partId &&
        c.measureNumber === measureNumber
      ) {
        return c;
      }
      const fresh = await loadContext(partId, measureNumber);
      setContext(fresh);
      return fresh;
    },
    [context, loadContext],
  );

  const partLabel = useCallback(
    (partId: string) => parts.find((p) => p.part_id === partId)?.label ?? partId,
    [parts],
  );

  const playEvent = useCallback(
    (partId: string, ev: EditableMeasureEvent | undefined) => {
      if (!ev || ev.is_rest) return;
      void adapter.playSingleNote(partId, eventToMidi(ev), 500).catch(() => undefined);
    },
    [adapter],
  );

  /** Écrit la mesure modifiée dans la partition (et sur le disque), avec possibilité d'annuler. */
  const applyResult = useCallback(
    async (ctx: MeasureContext, result: EditResult, opts?: { sound?: boolean }) => {
      const before = xmlRef.current;
      try {
        // Calcul seul (sans écrire le fichier) : l'enregistrement suit en arrière-plan.
        const updated = await adapter.replaceMeasureInProject(
          "",
          ctx.partId,
          ctx.measureNumber,
          result.events,
          null,
          before,
        );
        xmlRef.current = updated;
        setUndoStack((u) => [...u.slice(-(UNDO_LIMIT - 1)), before]);
        setRedoStack([]);
        setMusicxml(updated);
        setContext({ ...ctx, xml: updated, events: result.events });
        setSelection({
          partId: ctx.partId,
          measureNumber: ctx.measureNumber,
          eventIndex: result.index,
        });
        setWarning(null);
        scheduleSave(updated);
        onEdited();
        if (opts?.sound && result.index !== null) {
          playEvent(ctx.partId, result.events[result.index]);
        }
        return updated;
      } catch (err) {
        onStatus(`Modification impossible : ${err instanceof Error ? err.message : String(err)}`);
        return null;
      }
    },
    [adapter, onEdited, onStatus, playEvent, scheduleSave, setMusicxml],
  );

  /** Mesure lisible dans le mode édition (une seule voix par portée, dessin conforme). */
  const checkDrawable = useCallback(
    (ctx: MeasureContext, elementCount: number): boolean => {
      if (elementCount === ctx.events.length) return true;
      setWarning(
        `La mesure ${ctx.measureNumber} (${partLabel(ctx.partId)}) a plusieurs voix superposées : ` +
          "utilisez « Mesure détaillée… » pour la modifier.",
      );
      return false;
    },
    [partLabel],
  );

  /** Pose (ou retire) la liaison entre deux notes d'un même pupitre, dans l'ordre de lecture. */
  const applyLink = useCallback(
    async (a: EditSelection, b: EditSelection) => {
      if (a.eventIndex === null || b.eventIndex === null) return;
      const before = xmlRef.current;
      const ctxA = await contextFor(a.partId, a.measureNumber);
      const same = a.measureNumber === b.measureNumber;
      const ctxB = same ? ctxA : await loadContext(b.partId, b.measureNumber);
      const plan = planLink(
        ctxA.events,
        a.eventIndex,
        ctxB.events,
        b.eventIndex,
        same ? "same-measure" : b.measureNumber === a.measureNumber + 1 ? "next-measure" : "later-measure",
      );
      if (!plan) return;
      try {
        // Les deux bouts sont écrits ici : les mesures voisines ne doivent pas être retouchées.
        const opts = { syncAdjacent: false };
        let updated = await adapter.replaceMeasureInProject(
          "", a.partId, a.measureNumber, plan.startEvents, null, before, opts,
        );
        if (!same) {
          updated = await adapter.replaceMeasureInProject(
            "", b.partId, b.measureNumber, plan.endEvents, null, updated, opts,
          );
        }
        xmlRef.current = updated;
        setUndoStack((u) => [...u.slice(-(UNDO_LIMIT - 1)), before]);
        setRedoStack([]);
        setMusicxml(updated);
        setContext({ ...ctxB, xml: updated, events: plan.endEvents });
        setSelection(b);
        setWarning(null);
        scheduleSave(updated);
        onEdited();
        onStatus(
          plan.on
            ? plan.kind === "tie"
              ? "Notes liées : elles sont jouées comme une seule note."
              : "Liaison de phrasé ajoutée."
            : "Liaison retirée.",
        );
      } catch (err) {
        onStatus(`Modification impossible : ${err instanceof Error ? err.message : String(err)}`);
      }
    },
    [adapter, contextFor, loadContext, onEdited, onStatus, scheduleSave, setMusicxml],
  );

  const handleHit = useCallback(
    (hit: EditHit) =>
      enqueue(async () => {
        const ctx = await contextFor(hit.partId, hit.measureNumber);
        setLyricEditing(false);
        if (!checkDrawable(ctx, hit.elementCount)) {
          setSelection({ partId: hit.partId, measureNumber: hit.measureNumber, eventIndex: null });
          return;
        }
        if (tool === "link") {
          const ev = hit.eventIndex !== null ? ctx.events[hit.eventIndex] : undefined;
          if (hit.eventIndex === null || !ev || ev.is_rest) {
            setLinkStart(null);
            setSelection(null);
            onStatus("Liaison : clique la note de départ, puis la note d'arrivée.");
            return;
          }
          const here: EditSelection = {
            partId: hit.partId,
            measureNumber: hit.measureNumber,
            eventIndex: hit.eventIndex,
          };
          const start = linkStartRef.current;
          if (!start || start.partId !== hit.partId) {
            setLinkStart(here);
            setSelection(here);
            playEvent(hit.partId, ev);
            onStatus("Liaison : clique maintenant la note d'arrivée (même pupitre).");
            return;
          }
          setLinkStart(null);
          const order = (s: EditSelection) => s.measureNumber * 100000 + (s.eventIndex ?? 0);
          if (order(start) === order(here)) {
            onStatus("Liaison annulée.");
            return;
          }
          const [a, b] = order(start) < order(here) ? [start, here] : [here, start];
          await applyLink(a, b);
          return;
        }
        const pitch = pitchFromStaffStep(ctx.clef, hit.staffStep, ctx.keyFifths);
        const select = (eventIndex: number | null) =>
          setSelection({ partId: hit.partId, measureNumber: hit.measureNumber, eventIndex });

        if (hit.eventIndex !== null) {
          const ev = ctx.events[hit.eventIndex];
          if (tool === "note" && hit.altKey && !hit.onLyric) {
            await applyResult(ctx, addChordNote(ctx.events, hit.eventIndex, pitch), { sound: true });
            return;
          }
          // Outil Note sur un silence : il devient la note (le reste du silence est conservé).
          if (tool === "note" && ev?.is_rest && !hit.onLyric) {
            await applyResult(
              ctx,
              replaceRestWithNote(ctx.events, hit.eventIndex, makeEvent(duration, pitch)),
              { sound: true },
            );
            return;
          }
          // Outil Silence sur une note : elle devient un silence de même durée.
          if (tool === "rest" && ev && !ev.is_rest && !hit.onLyric) {
            await applyResult(ctx, toggleRest(ctx.events, hit.eventIndex, pitch));
            return;
          }
          select(hit.eventIndex);
          if ((tool === "lyrics" || hit.onLyric) && ev && !ev.is_rest) {
            setLyricEditing(true);
          } else {
            playEvent(hit.partId, ev);
          }
          return;
        }

        if (
          (tool === "note" || tool === "rest") &&
          !hit.onLyric &&
          hit.staffStep >= MIN_STAFF_STEP &&
          hit.staffStep <= MAX_STAFF_STEP
        ) {
          const ev = makeEvent(duration, tool === "note" ? pitch : null);
          await applyResult(ctx, insertEvent(ctx.events, hit.insertIndex, ev), { sound: true });
          return;
        }
        select(null);
      }),
    [applyLink, applyResult, checkDrawable, contextFor, duration, enqueue, onStatus, playEvent, setLinkStart, tool],
  );

  // Changer d'outil abandonne une liaison commencée.
  useEffect(() => {
    if (tool !== "link") setLinkStart(null);
  }, [tool, setLinkStart]);

  const handleLyricOpen = useCallback(
    (hit: EditHit) =>
      enqueue(async () => {
        if (hit.eventIndex === null) return;
        const ctx = await contextFor(hit.partId, hit.measureNumber);
        if (!checkDrawable(ctx, hit.elementCount)) return;
        const ev = ctx.events[hit.eventIndex];
        if (!ev || ev.is_rest) return;
        setSelection({
          partId: hit.partId,
          measureNumber: hit.measureNumber,
          eventIndex: hit.eventIndex,
        });
        setLyricEditing(true);
      }),
    [checkDrawable, contextFor, enqueue],
  );

  /** Première (ou dernière) note chantée d'une mesure voisine, en sautant les mesures sans note. */
  const findSungInNeighbour = useCallback(
    async (partId: string, from: number, dir: 1 | -1) => {
      for (let m = from + dir; m >= 1 && m <= totalMeasures && Math.abs(m - from) <= 16; m += dir) {
        const ctx = await loadContext(partId, m).catch(() => null);
        if (!ctx) return null;
        const idx = firstSungIndex(ctx.events, dir === -1);
        if (idx !== null) {
          setContext(ctx);
          return { ctx, idx };
        }
      }
      return null;
    },
    [loadContext, totalMeasures],
  );

  const handleLyricCommit = useCallback(
    (text: string | null, move: 1 | -1 | 0) =>
      enqueue(async () => {
        const sel = selection;
        if (!sel || sel.eventIndex === null) {
          setLyricEditing(false);
          return;
        }
        let ctx = await contextFor(sel.partId, sel.measureNumber);
        let events = ctx.events;
        const current = events[sel.eventIndex];
        if (text !== null && current && (current.lyric ?? "") !== text.trim()) {
          const result = setLyric(events, sel.eventIndex, text);
          const updated = await applyResult(ctx, result);
          if (updated === null) return;
          ctx = { ...ctx, xml: updated, events: result.events };
          events = result.events;
        }
        if (move === 0 || text === null) {
          setLyricEditing(false);
          return;
        }
        const nextIdx = nextSungIndex(events, sel.eventIndex, move);
        if (nextIdx !== null) {
          setSelection({ ...sel, eventIndex: nextIdx });
          setLyricEditing(true);
          return;
        }
        const found = await findSungInNeighbour(sel.partId, sel.measureNumber, move);
        if (found) {
          setSelection({
            partId: sel.partId,
            measureNumber: found.ctx.measureNumber,
            eventIndex: found.idx,
          });
          setLyricEditing(true);
        } else {
          setLyricEditing(false);
        }
      }),
    [applyResult, contextFor, enqueue, findSungInNeighbour, selection],
  );

  /** Applique une opération à la sélection courante. */
  const editSelection = useCallback(
    (
      op: (ctx: MeasureContext, idx: number) => EditResult | null,
      opts?: { sound?: boolean },
    ) =>
      enqueue(async () => {
        const sel = selection;
        if (!sel || sel.eventIndex === null) return;
        const ctx = await contextFor(sel.partId, sel.measureNumber);
        if (sel.eventIndex >= ctx.events.length) return;
        const result = op(ctx, sel.eventIndex);
        if (result) await applyResult(ctx, result, opts);
      }),
    [applyResult, contextFor, enqueue, selection],
  );

  const chooseDuration = useCallback(
    (next: Partial<InputDuration>) => {
      const merged = { ...duration, ...next };
      setInputDuration(merged);
      if (selection?.eventIndex !== null && selection?.eventIndex !== undefined) {
        void editSelection((ctx, idx) => setDuration(ctx.events, idx, merged));
      }
    },
    [duration, editSelection, selection],
  );

  const moveSelection = useCallback(
    (dir: 1 | -1) =>
      enqueue(async () => {
        const sel = selection;
        if (!sel) return;
        const ctx = await contextFor(sel.partId, sel.measureNumber);
        const idx = (sel.eventIndex ?? (dir === 1 ? -1 : ctx.events.length)) + dir;
        if (idx >= 0 && idx < ctx.events.length) {
          setSelection({ ...sel, eventIndex: idx });
          playEvent(sel.partId, ctx.events[idx]);
          return;
        }
        const m = sel.measureNumber + dir;
        if (m < 1 || m > totalMeasures) return;
        const next = await loadContext(sel.partId, m).catch(() => null);
        if (!next) return;
        setContext(next);
        const nIdx = next.events.length === 0 ? null : dir === 1 ? 0 : next.events.length - 1;
        setSelection({ partId: sel.partId, measureNumber: m, eventIndex: nIdx });
        if (nIdx !== null) playEvent(sel.partId, next.events[nIdx]);
      }),
    [contextFor, enqueue, loadContext, playEvent, selection, totalMeasures],
  );

  const restoreXml = useCallback(
    async (xml: string) => {
      xmlRef.current = xml;
      setMusicxml(xml);
      setContext(null);
      setLyricEditing(false);
      scheduleSave(xml);
      onEdited();
    },
    [onEdited, scheduleSave, setMusicxml],
  );

  const undo = useCallback(
    () =>
      enqueue(async () => {
        const prev = undoStack[undoStack.length - 1];
        if (prev === undefined) return;
        setUndoStack((u) => u.slice(0, -1));
        setRedoStack((r) => [...r, xmlRef.current]);
        await restoreXml(prev);
        onStatus("Modification annulée.");
      }),
    [enqueue, onStatus, restoreXml, undoStack],
  );

  const redo = useCallback(
    () =>
      enqueue(async () => {
        const next = redoStack[redoStack.length - 1];
        if (next === undefined) return;
        setRedoStack((r) => r.slice(0, -1));
        setUndoStack((u) => [...u, xmlRef.current]);
        await restoreXml(next);
        onStatus("Modification rétablie.");
      }),
    [enqueue, onStatus, redoStack, restoreXml],
  );

  /**
   * Modification d'une mesure demandée de l'extérieur (assistant Claude) : relue dans la partition
   * courante, écrite comme une modification ordinaire (affichage immédiat, enregistrement, annulation).
   * `edit` peut lever une erreur pour refuser la modification.
   */
  const runExternalEdit = useCallback(
    <T,>(
      partId: string,
      measureNumber: number,
      edit: (ctx: MeasureContext) => { events: EditableMeasureEvent[]; value: T },
    ): Promise<T> =>
      enqueue(async () => {
        const ctx = await loadContext(partId, measureNumber);
        const { events, value } = edit(ctx);
        const before = xmlRef.current;
        const updated = await adapter.replaceMeasureInProject(
          "",
          partId,
          measureNumber,
          events,
          null,
          before,
        );
        xmlRef.current = updated;
        setUndoStack((u) => [...u.slice(-(UNDO_LIMIT - 1)), before]);
        setRedoStack([]);
        setMusicxml(updated);
        setContext(null);
        scheduleSave(updated);
        onEdited();
        return value;
      }),
    [adapter, enqueue, loadContext, onEdited, scheduleSave, setMusicxml],
  );

  const setEditMode = useCallback((on: boolean) => {
    if (!on) void flushSave();
    setEditModeState(on);
    setLyricEditing(false);
    setWarning(null);
    if (!on) setSelection(null);
  }, [flushSave]);

  // Changement de morceau : on quitte l'édition et l'historique d'annulation repart de zéro.
  useEffect(() => {
    setEditModeState(false);
    setSelection(null);
    setLyricEditing(false);
    setContext(null);
    setUndoStack([]);
    setRedoStack([]);
  }, [projectPath]);

  // Contexte de la mesure sélectionnée, pour l'indicateur de longueur.
  useEffect(() => {
    if (!editMode || !selection) return;
    if (
      context &&
      context.xml === musicxml &&
      context.partId === selection.partId &&
      context.measureNumber === selection.measureNumber
    ) {
      return;
    }
    let cancelled = false;
    loadContext(selection.partId, selection.measureNumber)
      .then((c) => {
        if (!cancelled) setContext(c);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [context, editMode, loadContext, musicxml, selection]);

  // Clavier du mode édition (prioritaire sur les raccourcis de lecture, sauf Espace).
  useEffect(() => {
    if (!editMode) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (keyboardBlocked) return;
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable)
      ) {
        return;
      }
      const mod = event.metaKey || event.ctrlKey;
      let handled = true;
      if (mod && (event.key === "z" || event.key === "Z")) {
        if (event.shiftKey) void redo();
        else void undo();
      } else if (mod && (event.key === "y" || event.key === "Y")) {
        void redo();
      } else if (event.key === "Escape") {
        if (selection) setSelection(null);
        else setEditMode(false);
      } else if (!selection || mod || event.altKey) {
        handled = false;
      } else if (event.key === "ArrowUp" || event.key === "ArrowDown") {
        const steps = (event.key === "ArrowUp" ? 1 : -1) * (event.shiftKey ? 7 : 1);
        void editSelection((ctx, idx) => transposeEvent(ctx.events, idx, steps, ctx.keyFifths), {
          sound: true,
        });
      } else if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
        void moveSelection(event.key === "ArrowRight" ? 1 : -1);
      } else if (event.key === "Delete" || event.key === "Backspace") {
        void editSelection((ctx, idx) => removeEvent(ctx.events, idx));
      } else if (event.key === "Enter") {
        if (selection.eventIndex !== null && context?.events[selection.eventIndex]) {
          if (isSungEvent(context.events[selection.eventIndex])) setLyricEditing(true);
        }
      } else if (DURATION_KEYS[event.key]) {
        chooseDuration({ noteType: DURATION_KEYS[event.key], dots: 0 });
      } else if (event.key === ".") {
        chooseDuration({ dots: duration.dots > 0 ? 0 : 1 });
      } else {
        handled = false;
      }
      if (handled) {
        event.preventDefault();
        event.stopImmediatePropagation();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [
    chooseDuration,
    context,
    duration.dots,
    editMode,
    editSelection,
    keyboardBlocked,
    moveSelection,
    redo,
    selection,
    setEditMode,
    undo,
  ]);

  const selectedEvent =
    selection && selection.eventIndex !== null && context &&
    context.partId === selection.partId && context.measureNumber === selection.measureNumber
      ? (context.events[selection.eventIndex] ?? null)
      : null;

  const measureFill =
    selection && context &&
    context.partId === selection.partId && context.measureNumber === selection.measureNumber
      ? {
          measureNumber: context.measureNumber,
          partLabel: partLabel(context.partId),
          ticks: measureTicks(context.events),
          expected: expectedMeasureTicks(context.timeBeats, context.timeBeatType),
          timeBeatType: context.timeBeatType,
        }
      : null;

  // La durée choisie suit la note sélectionnée, comme dans un logiciel de gravure.
  const selectedKey = selectedEvent
    ? `${selection?.partId}#${selection?.measureNumber}#${selection?.eventIndex}`
    : null;
  useEffect(() => {
    if (selectedEvent) setInputDuration(eventDuration(selectedEvent));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedKey]);

  /** Glisser vertical d'une note : aperçu sonore pendant le geste, une seule modification à la fin. */
  const pitchDrag = useMemo(
    () => ({
      preview: (target: { partId: string; measureNumber: number; eventIndex: number }, steps: number) => {
        void contextFor(target.partId, target.measureNumber)
          .then((ctx) => {
            const r = transposeEvent(ctx.events, target.eventIndex, steps, ctx.keyFifths);
            playEvent(target.partId, r.events[target.eventIndex]);
          })
          .catch(() => undefined);
      },
      commit: (target: { partId: string; measureNumber: number; eventIndex: number }, steps: number) => {
        void enqueue(async () => {
          const ctx = await contextFor(target.partId, target.measureNumber);
          if (target.eventIndex >= ctx.events.length) return;
          const r = transposeEvent(ctx.events, target.eventIndex, steps, ctx.keyFifths);
          await applyResult(ctx, r);
        });
      },
    }),
    [applyResult, contextFor, enqueue, playEvent],
  );

  return {
    readMeasure: loadContext,
    runExternalEdit,
    pitchDrag,
    linkStart,
    editMode,
    setEditMode,
    tool,
    setTool,
    duration,
    chooseDuration,
    selection,
    selectedEvent,
    lyricEditing,
    lyricValue: selectedEvent?.lyric ?? "",
    measureFill,
    warning,
    canUndo: undoStack.length > 0,
    canRedo: redoStack.length > 0,
    undo,
    redo,
    handleHit,
    handleLyricOpen,
    handleLyricCommit,
    openLyrics: () => {
      if (selectedEvent && isSungEvent(selectedEvent)) setLyricEditing(true);
    },
    setAccidental: (alter: number) =>
      void editSelection((ctx, idx) => setAlter(ctx.events, idx, alter), { sound: true }),
    toggleTie: () => void editSelection((ctx, idx) => toggleTieStart(ctx.events, idx)),
    toggleRestSelection: () =>
      void editSelection(
        (ctx, idx) =>
          toggleRest(ctx.events, idx, pitchFromStaffStep(ctx.clef, 4, ctx.keyFifths)),
        { sound: true },
      ),
    deleteSelection: () => void editSelection((ctx, idx) => removeEvent(ctx.events, idx)),
    openDetailedEditor: () => {
      const partId = selection?.partId ?? parts[0]?.part_id;
      // L'éditeur détaillé relit le fichier : il doit contenir les dernières modifications.
      if (partId) {
        void flushSave().then(() => onOpenDetailedEditor(partId, selection?.measureNumber ?? 1));
      }
    },
  };
}
