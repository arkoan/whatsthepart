import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  open as openNativeDialog,
  save as saveNativeDialog,
} from "@tauri-apps/plugin-dialog";
import {
  AppPreferencesModal,
  loadAppPreferences,
  saveAppPreferences,
  type AppPreferences,
} from "./components/AppPreferencesModal";
import {
  BookPropertiesModal,
  type BookPropertiesValues,
} from "./components/BookPropertiesModal";
import { ScoreInfoModal } from "./components/ScoreInfoModal";
import { BookSidebar } from "./components/BookSidebar";
import { MeasureRepairModal } from "./components/MeasureRepairModal";
import { EditToolbar } from "./components/EditToolbar";
import { durationCursor } from "./components/DurationIcon";
import { useScoreEditor } from "./hooks/useScoreEditor";
import { useAssistantConnector } from "./assistant/useAssistantConnector";
import { createScoreLoader, type ScoreSource } from "./assistant/scoreSources";
import type { AssistantHost } from "./assistant/tools";
import { AssistantPanel } from "./components/AssistantPanel";
import { MixerPanel } from "./components/MixerPanel";
import { PdfImportModal } from "./components/PdfImportModal";
import { ScoreViewer } from "./components/ScoreViewer";
import { TransportBar } from "./components/TransportBar";
import { loadSession, saveSession } from "./services/session";
import { useTempoTap } from "./hooks/useTempoTap";
import { RehearsalBar, type RehearsalMarker } from "./components/RehearsalBar";
import { SingingModal } from "./components/SingingModal";
import { AppUpdateModal } from "./components/AppUpdateModal";
import { UnsavedChangesModal, type UnsavedChoice } from "./components/UnsavedChangesModal";
import { DiskNewerModal, type DiskNewerChoice } from "./components/DiskNewerModal";
import { WhatsThePartLogo } from "./components/WhatsThePartLogo";
import { getPlatformAdapter } from "./platform/PlatformAdapter";
import {
  buildProjectMetaFromMusicXml,
  readScoreFileInBrowser,
  withPartNames,
} from "./services/musicxml";
import { renderMusicXmlWithVerovio } from "./services/verovioEngine";
import type {
  AppMenuAction,
  AppUpdateInfo,
  BookItem,
  BookPayload,
  MeasureEntry,
  MixMode,
  NoteEntry,
  OmrImportResult,
  OmrMeasureMap,
  PartConfig,
  ProjectMeta,
  ProjectPayload,
  SingingManifest,
  SourcePdfPagePreview,
  StartingChordNote,
  TouchMode,
} from "./types/choral";

/** Book vide créé au tout premier lancement (aucune partition de démonstration). */
function createDefaultBook(): BookPayload {
  return {
    schema_version: 1,
    book_id: "book-mon-repertoire",
    title: "Mon répertoire",
    updated_at: new Date().toISOString(),
    items: [],
  };
}

const EMPTY_META: ProjectMeta = {
  schema_version: 1,
  title: "",
  bpm: 90,
  transposition_semitones: 0,
  parts: [],
};

/** Texte d'une erreur : les commandes natives renvoient une simple chaîne, pas une `Error`. */
function errorText(err: unknown, fallback: string): string {
  if (err instanceof Error && err.message) return err.message;
  if (typeof err === "string" && err.trim()) return err;
  return fallback;
}

export default function App() {
  const adapter = useMemo(() => getPlatformAdapter(), []);
  /** Session du lancement précédent (Book, morceau, mesure, affichage). */
  const initialSession = useMemo(loadSession, []);

  const [books, setBooks] = useState<BookPayload[]>([]);
  const [activeBookId, setActiveBookId] = useState<string>(
    initialSession.bookId ?? "",
  );
  const [activeScoreId, setActiveScoreId] = useState<string>("");
  // Books modifiés depuis leur dernier enregistrement dans leur fichier.
  const [dirtyBooks, setDirtyBooks] = useState<Set<string>>(() => new Set());
  const dirtyBooksRef = useRef(dirtyBooks);
  dirtyBooksRef.current = dirtyBooks;
  const markDirty = useCallback((ids: string[]) => {
    setDirtyBooks((prev) => {
      if (ids.every((id) => prev.has(id))) return prev;
      const next = new Set(prev);
      ids.forEach((id) => next.add(id));
      return next;
    });
  }, []);
  const markClean = useCallback((ids: string[]) => {
    setDirtyBooks((prev) => {
      if (!ids.some((id) => prev.has(id))) return prev;
      const next = new Set(prev);
      ids.forEach((id) => next.delete(id));
      return next;
    });
  }, []);
  useEffect(() => {
    void adapter.setUnsavedChanges(dirtyBooks.size > 0).catch(() => {});
  }, [adapter, dirtyBooks]);
  const [unsavedPrompt, setUnsavedPrompt] = useState<{
    titles: string[];
    resolve: (choice: UnsavedChoice) => void;
  } | null>(null);
  const [recentBooks, setRecentBooks] = useState<string[]>(
    initialSession.recentBooks ?? [],
  );
  const addRecentBook = (path: string) =>
    setRecentBooks((prev) => [path, ...prev.filter((p) => p !== path)].slice(0, 10));
  useEffect(() => {
    saveSession({ recentBooks });
    void adapter.setRecentDocuments(recentBooks).catch(() => {});
  }, [adapter, recentBooks]);

  const [meta, setMeta] = useState<ProjectMeta>(EMPTY_META);
  const [musicxml, setMusicxml] = useState<string>("");

  // État Verovio WASM
  const [svgPages, setSvgPages] = useState<string[]>([]);
  const [notes, setNotes] = useState<NoteEntry[]>([]);
  const [measures, setMeasures] = useState<MeasureEntry[]>([]);
  const [totalBeats, setTotalBeats] = useState<number>(16);
  const [verovioVersion, setVerovioVersion] = useState<string | null>(null);
  const [isRenderingScore, setIsRenderingScore] = useState<boolean>(true);
  const lastRenderKeyRef = useRef<string | null>(null);
  const [renderError, setRenderError] = useState<string | null>(null);
  const [continuousMode, setContinuousMode] = useState<boolean>(
    initialSession.continuousMode ?? true,
  );
  const [activeProjectPath, setActiveProjectPath] = useState<string | null>(
    null,
  );
  const [projectLoadNonce, setProjectLoadNonce] = useState<number>(0);
  const [sourcePdfPages, setSourcePdfPages] = useState<SourcePdfPagePreview[]>(
    [],
  );
  const [isLoadingSourcePdf, setIsLoadingSourcePdf] = useState<boolean>(false);
  const [measureMap, setMeasureMap] = useState<OmrMeasureMap | null>(null);
  const [showRasterGuides, setShowRasterGuides] = useState<boolean>(
    initialSession.viewer?.showRasterGuides ?? true,
  );

  const [touchMode, setTouchMode] = useState<TouchMode>("ear");
  const [isSidebarOpen, setIsSidebarOpen] = useState<boolean>(
    initialSession.sidebarOpen ?? true,
  );
  const [isMixerCollapsed, setIsMixerCollapsed] = useState<boolean>(
    initialSession.mixerCollapsed ?? false,
  );
  /** Restauration en cours : rien n'est réenregistré tant que la session n'est pas réappliquée. */
  const sessionRestoredRef = useRef<boolean>(false);
  const pendingRestoreBeatRef = useRef<number | null>(null);
  const [isPdfModalOpen, setIsPdfModalOpen] = useState<boolean>(false);
  const [bookPropsModalMode, setBookPropsModalMode] = useState<
    "edit" | "create" | null
  >(null);
  const [repairTarget, setRepairTarget] = useState<{
    partId: string;
    measureNumber: number;
  } | null>(null);
  const [appPreferences, setAppPreferences] = useState<AppPreferences>(() =>
    loadAppPreferences(),
  );
  const [isAppPrefsOpen, setIsAppPrefsOpen] = useState<boolean>(false);
  const [isAssistantPanelOpen, setIsAssistantPanelOpen] = useState<boolean>(false);
  /** Morceau dont on édite les informations (menu « ⋮ » du Book). */
  const [scoreInfoTarget, setScoreInfoTarget] = useState<{ bookId: string; item: BookItem } | null>(null);
  const [isSingingOpen, setIsSingingOpen] = useState<boolean>(false);
  /** Pistes chantées générées pour la partition ouverte (`null` = aucune). */
  const [singingManifest, setSingingManifest] = useState<SingingManifest | null>(null);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [appUpdate, setAppUpdate] = useState<AppUpdateInfo | null>(null);


  // Références à jour pour la persistance automatique du tempo par morceau (sans boucle de rendu).
  const metaRef = useRef<ProjectMeta>(meta);
  metaRef.current = meta;
  const booksRef = useRef<BookPayload[]>(books);
  booksRef.current = books;
  const activeScoreIdRef = useRef<string>(activeScoreId);
  activeScoreIdRef.current = activeScoreId;
  const activeProjectPathRef = useRef<string | null>(activeProjectPath);
  activeProjectPathRef.current = activeProjectPath;

  const bpmSaveTimerRef = useRef<number | null>(null);
  const pendingBpmSaveRef = useRef<{
    projectPath: string | null;
    meta: ProjectMeta;
    booksToSave: BookPayload[];
  } | null>(null);

  const flushPendingBpmSave = useCallback(() => {
    if (bpmSaveTimerRef.current !== null) {
      window.clearTimeout(bpmSaveTimerRef.current);
      bpmSaveTimerRef.current = null;
    }
    const pending = pendingBpmSaveRef.current;
    if (!pending) return;
    pendingBpmSaveRef.current = null;

    for (const book of pending.booksToSave) {
      void adapter.saveBook(book).catch(() => {});
    }
    if (
      pending.projectPath &&
      pending.projectPath.toLowerCase().endsWith(".choral")
    ) {
      void adapter
        .saveProject(pending.projectPath, pending.meta, null)
        .catch(() => {});
    }
  }, [adapter]);

  const schedulePersistBpmForCurrentScore = useCallback(
    (nextBpm: number) => {
      const roundedBpm = Math.round(Math.max(30, Math.min(220, nextBpm)));
      const scoreId = activeScoreIdRef.current;
      const projectPath = activeProjectPathRef.current;
      const updatedMeta: ProjectMeta = {
        ...metaRef.current,
        bpm: roundedBpm,
      };
      metaRef.current = updatedMeta;
      setMeta(updatedMeta);

      // Met immédiatement à jour `override_bpm` dans tous les Books contenant ce morceau
      // pour que changer de morceau instantanément conserve le tempo réglé.
      const nowIso = new Date().toISOString();
      const booksToSave: BookPayload[] = [];
      const updatedBooks = booksRef.current.map((book) => {
        const matches = book.items.some(
          (item) =>
            item.score_id === scoreId ||
            (projectPath !== null && item.file_path === projectPath),
        );
        if (!matches) return book;
        const nextBook: BookPayload = {
          ...book,
          updated_at: nowIso,
          items: book.items.map((item) =>
            item.score_id === scoreId ||
            (projectPath !== null && item.file_path === projectPath)
              ? { ...item, override_bpm: roundedBpm }
              : item,
          ),
        };
        booksToSave.push(nextBook);
        return nextBook;
      });

      if (booksToSave.length > 0) {
        booksRef.current = updatedBooks;
        setBooks(updatedBooks);
        markDirty(booksToSave.map((b) => b.book_id));
      }

      pendingBpmSaveRef.current = {
        projectPath,
        meta: updatedMeta,
        booksToSave,
      };

      if (bpmSaveTimerRef.current !== null) {
        window.clearTimeout(bpmSaveTimerRef.current);
      }
      bpmSaveTimerRef.current = window.setTimeout(() => {
        flushPendingBpmSave();
      }, 380);
    },
    [flushPendingBpmSave, markDirty],
  );

  /** Enregistre la partition (réglages des pupitres) peu après la dernière modification, comme le tempo. */
  const schedulePersistMeta = useCallback(
    (updatedMeta: ProjectMeta) => {
      metaRef.current = updatedMeta;
      const pending = pendingBpmSaveRef.current;
      pendingBpmSaveRef.current = {
        projectPath: activeProjectPathRef.current,
        meta: updatedMeta,
        booksToSave: pending?.booksToSave ?? [],
      };
      if (bpmSaveTimerRef.current !== null) window.clearTimeout(bpmSaveTimerRef.current);
      bpmSaveTimerRef.current = window.setTimeout(() => flushPendingBpmSave(), 600);
    },
    [flushPendingBpmSave],
  );

  useEffect(() => {
    const handleBeforeUnload = () => {
      flushPendingBpmSave();
    };
    window.addEventListener("beforeunload", handleBeforeUnload);
    return () => {
      window.removeEventListener("beforeunload", handleBeforeUnload);
      flushPendingBpmSave();
    };
  }, [flushPendingBpmSave]);

  // Chant : recharge les pistes déjà générées pour cette partition (même contenu exact).
  useEffect(() => {
    if (!adapter.capabilities.supportsSinging || !musicxml) {
      setSingingManifest(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void adapter
        .singingLoad(musicxml)
        .then((m) => {
          if (!cancelled) setSingingManifest(m);
        })
        .catch(() => {
          if (!cancelled) setSingingManifest(null);
        });
    }, 400);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [adapter, musicxml]);

  const voiceTrack = useMemo(
    () =>
      singingManifest && singingManifest.transposition === meta.transposition_semitones
        ? { bpm: singingManifest.bpm, partIds: singingManifest.parts.map((p) => p.part_id) }
        : null,
    [singingManifest, meta.transposition_semitones],
  );

  const tempo = useTempoTap({
    adapter,
    initialBpm: meta.bpm,
    notes,
    measures,
    musicxml,
    voiceTrack,
    onBpmChange: (nextBpm) => {
      void adapter.setBpm(nextBpm);
      schedulePersistBpmForCurrentScore(nextBpm);
    },
  });

  // Charge les pages rasterisées du `source.pdf` et la carte des mesures (`omr_map.json`).
  // Remet immédiatement à zéro les anciennes pages pour éviter tout décalage en mode côte à côte.
  useEffect(() => {
    if (!activeProjectPath) {
      setSourcePdfPages([]);
      setMeasureMap(null);
      setIsLoadingSourcePdf(false);
      return;
    }
    let cancelled = false;
    setSourcePdfPages([]);
    setMeasureMap(null);
    setIsLoadingSourcePdf(true);

    void adapter
      .getProjectSourcePdfPages(activeProjectPath, showRasterGuides)
      .then((pages) => {
        if (!cancelled) {
          setSourcePdfPages(pages);
          setIsLoadingSourcePdf(false);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setSourcePdfPages([]);
          setIsLoadingSourcePdf(false);
        }
      });

    void adapter
      .getProjectMeasureMap(activeProjectPath)
      .then((map) => {
        if (!cancelled) {
          setMeasureMap(map);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setMeasureMap(null);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [adapter, activeProjectPath, projectLoadNonce, showRasterGuides]);

  // Noms des pupitres du mixeur appliqués à l'affichage (après une courte pause de frappe).
  const partNamesKey = JSON.stringify(meta.parts.map((p) => [p.part_id, p.label]));
  const [renderedPartNames, setRenderedPartNames] = useState(partNamesKey);
  const partNamesKeyRef = useRef(partNamesKey);
  partNamesKeyRef.current = partNamesKey;
  /** Dernier MusicXML et dernière entrée rendus : évite un rendu identique. */
  const lastRenderedXmlRef = useRef<string | null>(null);
  const lastRenderInputRef = useRef<string | null>(null);
  /** Numéro du dernier rendu lancé : un rendu dépassé n'est pas affiché. */
  const renderSeqRef = useRef(0);
  useEffect(() => {
    const timer = window.setTimeout(() => setRenderedPartNames(partNamesKey), 350);
    return () => window.clearTimeout(timer);
  }, [partNamesKey]);

  // Rendu Verovio WASM dès que le MusicXML, les noms des pupitres ou le mode Continu/Paginé changent.
  useEffect(() => {
    if (!musicxml.trim()) {
      // Aucune partition ouverte : écran d'accueil.
      setSvgPages([]);
      setNotes([]);
      setMeasures([]);
      setTotalBeats(16);
      setIsRenderingScore(false);
      setRenderError(null);
      lastRenderKeyRef.current = null;
      lastRenderedXmlRef.current = null;
      lastRenderInputRef.current = null;
      renderSeqRef.current += 1;
      return;
    }
    // Même partition réaffichée (mesure corrigée) : l'ancien rendu reste visible jusqu'au nouveau,
    // pour garder la position de lecture à l'écran au lieu de revenir au début.
    const renderKey = `${activeProjectPath ?? "none"}#${projectLoadNonce}#${continuousMode}`;
    if (lastRenderKeyRef.current !== renderKey) {
      setIsRenderingScore(true);
    }
    lastRenderKeyRef.current = renderKey;

    // Nouvelle partition : ses propres noms tout de suite ; renommage : après la pause de frappe.
    const namesKey = lastRenderedXmlRef.current !== musicxml ? partNamesKeyRef.current : renderedPartNames;
    lastRenderedXmlRef.current = musicxml;
    const names = (JSON.parse(namesKey) as Array<[string, string]>).map(([part_id, label]) => ({
      part_id,
      label,
    }));
    const renderInput = withPartNames(musicxml, names);
    const inputKey = `${renderKey}#${renderInput}`;
    // Même entrée que le rendu en cours ou affiché : rien à refaire (et le rendu en cours continue).
    if (lastRenderInputRef.current === inputKey) return;
    lastRenderInputRef.current = inputKey;
    setRenderError(null);
    const seq = ++renderSeqRef.current;
    const isStale = () => seq !== renderSeqRef.current;
    void renderMusicXmlWithVerovio(renderInput, {
      continuous: continuousMode,
      scale: 42,
      pageWidth: 2100,
    })
      .then((result) => {
        if (isStale()) return;
        setSvgPages(result.pages);
        setNotes(result.notes);
        setMeasures(result.measures);
        setTotalBeats(result.totalBeats);
        setVerovioVersion(result.version);
        setIsRenderingScore(false);
      })
      .catch((err) => {
        if (isStale()) return;
        setRenderError(
          err instanceof Error
            ? err.message
            : "Impossible d'afficher cette partition.",
        );
        setIsRenderingScore(false);
      });

  }, [musicxml, continuousMode, renderedPartNames]);

  // La lecture audio est planifiée par le séquenceur (`useTempoTap` → `PlaybackScheduler`),
  // indépendamment du rendu : aucune note n'est déclenchée depuis ce composant.

  // Chargement initial des Books locaux et synchronisation du mixeur audio.
  useEffect(() => {
    const initialParts = applyVoicePreference(meta.parts, appPreferences);
    const hasPrefDiff = initialParts.some(
      (p, i) => p.mix_mode !== meta.parts[i]?.mix_mode,
    );
    if (hasPrefDiff) {
      setMeta((prev) => ({ ...prev, parts: initialParts }));
    }
    void adapter.syncParts(initialParts, meta.transposition_semitones);
    void (async () => {
      try {
        let stored = await adapter.listBooks();
        if (stored.length === 0) {
          const seed = createDefaultBook();
          await adapter.saveBook(seed);
          stored = [seed];
        }
        booksRef.current = stored;
        setBooks(stored);

        // Réouvre le Book et le morceau de la dernière session (à défaut : 1er morceau du 1er Book).
        const book =
          stored.find((b) => b.book_id === initialSession.bookId) ?? stored[0];
        setActiveBookId(book.book_id);
        const ordered = [...book.items].sort((x, y) => x.order - y.order);
        const sessionItem = ordered.find(
          (i) =>
            (initialSession.scoreId && i.score_id === initialSession.scoreId) ||
            (initialSession.projectPath && i.file_path === initialSession.projectPath),
        );
        if (sessionItem && typeof initialSession.beat === "number") {
          pendingRestoreBeatRef.current = initialSession.beat;
        }
        if (typeof initialSession.tempoFactor === "number") {
          tempo.setTempoFactor(initialSession.tempoFactor);
        }

        if (sessionItem ?? ordered[0]) {
          await openBookItem((sessionItem ?? ordered[0]) as BookItem);
        } else if (initialSession.projectPath) {
          // Morceau ouvert hors Book lors de la dernière session.
          try {
            const payload = await adapter.loadProject(initialSession.projectPath);
            if (typeof initialSession.beat === "number") {
              pendingRestoreBeatRef.current = initialSession.beat;
            }
            await activateLoadedProject(
              initialSession.scoreId ?? payload.meta.title,
              payload,
              false,
            );
          } catch {
            // Fichier déplacé ou supprimé : écran d'accueil.
          }
        }
      } catch (err) {
        setStatusMessage(
          errorText(err, "Impossible de charger les Books."),
        );
      } finally {
        if (pendingRestoreBeatRef.current === null) {
          sessionRestoredRef.current = true;
        }
      }
    })();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [adapter]);

  const activeBook = useMemo(
    () => books.find((b) => b.book_id === activeBookId) ?? books[0] ?? null,
    [books, activeBookId],
  );

  const orderedItems = useMemo(() => {
    if (!activeBook) return [];
    return [...activeBook.items].sort((a, b) => a.order - b.order);
  }, [activeBook]);

  const activeItemIndex = orderedItems.findIndex(
    (item) => item.score_id === activeScoreId,
  );

  const persistBook = useCallback(
    async (updatedBook: BookPayload, opts?: { clean?: boolean }) => {
      if (!opts?.clean) markDirty([updatedBook.book_id]);
      const stamped: BookPayload = {
        ...updatedBook,
        updated_at: new Date().toISOString(),
      };
      setBooks((prev) => {
        const exists = prev.some((b) => b.book_id === stamped.book_id);
        return exists
          ? prev.map((b) => (b.book_id === stamped.book_id ? stamped : b))
          : [stamped, ...prev];
      });
      await adapter.saveBook(stamped);
    },
    [adapter, markDirty],
  );

  const applyVoicePreference = useCallback(
    (
      parts: PartConfig[],
      prefs: AppPreferences = appPreferences,
    ): PartConfig[] => {
      // Timbre par défaut des voix (ex. Chœur « Aah » avec une banque de vraies voix).
      if (prefs.defaultVoiceProgram !== null) {
        const program = prefs.defaultVoiceProgram;
        parts = parts.map((p) => ({ ...p, gm_program: program }));
      }
      if (!prefs.keepMyVoice || !prefs.defaultVoiceLabel.trim()) return parts;
      const normalize = (s: string) =>
        s
          .trim()
          .toLowerCase()
          .normalize("NFD")
          .replace(/[\u0300-\u036f]/g, "")
          .replace(/[^a-z0-9]+/g, "");
      const targetNorm = normalize(prefs.defaultVoiceLabel);
      if (!targetNorm) return parts;

      const matchesVoice = (label: string) => {
        const norm = normalize(label);
        if (!norm) return false;
        if (norm === targetNorm) return true;
        if (norm.startsWith(targetNorm) || targetNorm.startsWith(norm)) {
          return norm.length >= 2 || targetNorm[0] === norm[0];
        }
        return false;
      };

      const hasMatch = parts.some((p) => matchesVoice(p.label));
      if (!hasMatch) return parts;
      return parts.map((part) => ({
        ...part,
        mix_mode: matchesVoice(part.label) ? prefs.defaultVoiceMode : "normal",
      }));
    },
    [appPreferences],
  );

  const handleSaveAppPreferences = useCallback(
    (next: AppPreferences) => {
      setAppPreferences(next);
      saveAppPreferences(next);

      const updatedParts = next.keepMyVoice && next.defaultVoiceLabel.trim()
        ? applyVoicePreference(metaRef.current.parts, next)
        : applyVoicePreference(
            metaRef.current.parts.map((p) => ({ ...p, mix_mode: "normal" as MixMode })),
            next,
          );
      const nextMeta: ProjectMeta = { ...metaRef.current, parts: updatedParts };
      setMeta(nextMeta);
      void adapter.syncParts(updatedParts, nextMeta.transposition_semitones);
      setStatusMessage(
        next.defaultVoiceLabel.trim()
          ? `Pupitre par défaut enregistré : ${next.defaultVoiceLabel} (${next.defaultVoiceMode === "solo" ? "Solo" : "En avant"}).`
          : "Pupitre par défaut réinitialisé (toutes les voix égales).",
      );
    },
    [adapter, applyVoicePreference],
  );

  const handleToggleKeepMyVoice = useCallback(
    (checked: boolean) => {
      const next: AppPreferences = {
        ...appPreferences,
        keepMyVoice: checked,
      };
      setAppPreferences(next);
      saveAppPreferences(next);
      if (checked && next.defaultVoiceLabel.trim()) {
        const updatedParts = applyVoicePreference(metaRef.current.parts, next);
        setMeta((prev) => ({ ...prev, parts: updatedParts }));
        void adapter.syncParts(
          updatedParts,
          metaRef.current.transposition_semitones,
        );
      }
    },
    [adapter, appPreferences, applyVoicePreference],
  );

  const activateLoadedProject = useCallback(
    async (
      scoreId: string,
      payload: ProjectPayload,
      addToCurrentBook: boolean,
    ) => {
      flushPendingBpmSave();
      tempo.stop();
      setTouchMode("ear");

      const enrichedMeta = buildProjectMetaFromMusicXml(
        payload.musicxml,
        payload.meta.title,
        payload.meta,
      );
      enrichedMeta.parts = applyVoicePreference(enrichedMeta.parts);

      // Si ce morceau existe déjà dans le Book actif avec un tempo personnalisé et que
      // l'archive ne porte que le tempo par défaut (90 BPM), préserve le tempo du Book.
      const existingBookItem = activeBook?.items.find(
        (i) => i.score_id === scoreId || i.file_path === payload.path,
      );
      if (
        existingBookItem?.override_bpm != null &&
        Math.round(enrichedMeta.bpm) === 90 &&
        Math.round(existingBookItem.override_bpm) !== 90
      ) {
        enrichedMeta.bpm = Math.round(existingBookItem.override_bpm);
      }

      setActiveScoreId(scoreId);
      setActiveProjectPath(payload.path);
      setProjectLoadNonce((n) => n + 1);
      setMeta(enrichedMeta);
      setMusicxml(payload.musicxml);
      tempo.setManualBpm(enrichedMeta.bpm, true);
      await adapter.setBpm(enrichedMeta.bpm);
      await adapter.syncParts(
        enrichedMeta.parts,
        enrichedMeta.transposition_semitones,
      );

      if (addToCurrentBook && activeBook) {
        const alreadyInBook = activeBook.items.some(
          (i) => i.score_id === scoreId,
        );
        if (!alreadyInBook) {
          const nextItem: BookItem = {
            score_id: scoreId,
            file_path: payload.path,
            order: activeBook.items.length,
            custom_label: enrichedMeta.title,
            note: null,
            override_bpm: Math.round(enrichedMeta.bpm),
            override_transposition: enrichedMeta.transposition_semitones,
          };
          await persistBook({
            ...activeBook,
            items: [...activeBook.items, nextItem],
          });
        }
      }

      setStatusMessage(
        `Partition chargée : ${enrichedMeta.title} (${enrichedMeta.parts.length} voix)`,
      );
    },
    [
      activeBook,
      adapter,
      applyVoicePreference,
      flushPendingBpmSave,
      persistBook,
      tempo,
    ],
  );

  const openBookItem = useCallback(
    async (item: BookItem) => {
      flushPendingBpmSave();
      tempo.stop();
      setTouchMode("ear");
      setActiveScoreId(item.score_id);

      let nextMeta: ProjectMeta;
      let nextMusicXml: string;
      {
        try {
          const loaded = await adapter.loadProject(item.file_path);
          setActiveProjectPath(loaded.path);
          setProjectLoadNonce((n) => n + 1);
          nextMeta = buildProjectMetaFromMusicXml(
            loaded.musicxml,
            item.custom_label ?? loaded.meta.title,
            {
              ...loaded.meta,
              bpm: item.override_bpm ?? loaded.meta.bpm,
              transposition_semitones:
                item.override_transposition ??
                loaded.meta.transposition_semitones,
            },
          );
          nextMusicXml = loaded.musicxml;
        } catch (err) {
          setStatusMessage(
            err instanceof Error
              ? err.message
              : "Impossible d'ouvrir la partition.",
          );
          return;
        }
      }

      nextMeta.parts = applyVoicePreference(nextMeta.parts);
      setMeta(nextMeta);
      setMusicxml(nextMusicXml);
      tempo.setManualBpm(nextMeta.bpm, true);
      await adapter.setBpm(nextMeta.bpm);
      await adapter.syncParts(nextMeta.parts, nextMeta.transposition_semitones);
      setStatusMessage(
        `Partition ouverte : ${item.custom_label ?? nextMeta.title}`,
      );
    },
    [adapter, applyVoicePreference, flushPendingBpmSave, tempo],
  );

  const handleOpenScoreFile = async (file: File) => {
    try {
      const payload = await readScoreFileInBrowser(file);
      const slug =
        payload.meta.title
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, "-")
          .replace(/(^-|-$)/g, "") || `score-${Date.now()}`;
      await adapter.saveProject(payload.path, payload.meta, payload.musicxml);
      await activateLoadedProject(slug, payload, true);
    } catch (err) {
      setStatusMessage(
        err instanceof Error
          ? err.message
          : "Impossible d'importer ce fichier de partition.",
      );
    }
  };

  const handleOpenImportedPdf = async (importResult: OmrImportResult) => {
    try {
      const payload = await adapter.loadProject(importResult.summary.file_path);
      await activateLoadedProject(importResult.summary.score_id, payload, true);
    } catch (err) {
      setStatusMessage(
        err instanceof Error
          ? err.message
          : "Impossible d'ouvrir la partition importée.",
      );
    }
  };

  const handleOpenScoreNative = async () => {
    try {
      const selected = await openNativeDialog({
        multiple: false,
        filters: [
          {
            name: "Partitions & Books What's The Part!",
            extensions: ["choral", "musicxml", "xml", "choralbook"],
          },
          {
            name: "Books (.choralbook)",
            extensions: ["choralbook"],
          },
          {
            name: "Partitions (.choral, .musicxml, .xml)",
            extensions: ["choral", "musicxml", "xml"],
          },
        ],
      });
      if (!selected || Array.isArray(selected)) return;

      if (selected.toLowerCase().endsWith(".choralbook")) {
        await openBookDocument(selected);
        return;
      }

      const payload = await adapter.loadProject(selected);
      const slug =
        payload.meta.title
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, "-")
          .replace(/(^-|-$)/g, "") || `score-${Date.now()}`;
      await activateLoadedProject(slug, payload, true);
    } catch (err) {
      setStatusMessage(
        err instanceof Error
          ? err.message
          : "Impossible d'ouvrir le fichier sélectionné.",
      );
    }
  };

  /** Ouvre un Book enregistré dans un fichier .choralbook et le relie à ce fichier. */
  const openBookDocument = async (path: string) => {
    if (!(await confirmLeave([activeBook?.book_id]))) return;
    try {
      const summary = await adapter.importChoralbook(path);
      const refreshed = await adapter.listBooks();
      const imported = refreshed.find((b) => b.book_id === summary.book_id);
      if (imported) {
        const linked: BookPayload = { ...imported, document_path: path };
        await adapter.saveBook(linked);
        const next = refreshed.map((b) => (b.book_id === linked.book_id ? linked : b));
        booksRef.current = next;
        setBooks(next);
        markClean([linked.book_id]);
        setActiveBookId(linked.book_id);
        if (linked.items.length > 0) {
          const sorted = [...linked.items].sort((x, y) => x.order - y.order);
          await openBookItem(sorted[0]);
        }
      }
      addRecentBook(path);
      await rememberMtime(path);
      setStatusMessage(
        `Book « ${summary.title} » ouvert (${summary.item_count} morceaux).`,
      );
    } catch (err) {
      setStatusMessage(
        errorText(err, "Impossible d'ouvrir ce Book."),
      );
    }
  };

  /** Fichier > Exporter la partition… : le morceau seul (.choral ou MusicXML). */
  const handleExportScore = async () => {
    const roundedBpm = Math.round(tempo.bpm);
    const updatedMeta: ProjectMeta = { ...meta, bpm: roundedBpm };
    const slug =
      (updatedMeta.title || "partition")
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/(^-|-$)/g, "") || "partition";

    try {
      if (adapter.capabilities.runtime === "tauri") {
        const dest = await saveNativeDialog({
          defaultPath: `${slug}.choral`,
          filters: [
            {
              name: "Partition What's The Part! (.choral)",
              extensions: ["choral"],
            },
            {
              name: "Partition MusicXML (.musicxml)",
              extensions: ["musicxml"],
            },
          ],
        });
        if (!dest) return;


        const savedPath = await adapter.saveProjectAs(
          activeProjectPath,
          dest,
          updatedMeta,
          musicxml,
        );
        setMeta(updatedMeta);
        if (savedPath.toLowerCase().endsWith(".choral")) {
          setActiveProjectPath(savedPath);
          if (activeBook && activeScoreId) {
            const updatedItems = activeBook.items.map((item) =>
              item.score_id === activeScoreId
                ? {
                    ...item,
                    file_path: savedPath,
                    override_bpm: roundedBpm,
                    override_transposition: updatedMeta.transposition_semitones,
                  }
                : item,
            );
            await persistBook({ ...activeBook, items: updatedItems });
          }
        }
        setStatusMessage(`Partition sauvegardée sous : ${savedPath}`);
      } else {
        const saved = await adapter.saveProjectAs(
          activeProjectPath,
          `${slug}.choral`,
          updatedMeta,
          musicxml,
        );
        setMeta(updatedMeta);
        setStatusMessage(`Partition téléchargée (${saved}).`);
      }
    } catch (err) {
      setStatusMessage(
        err instanceof Error
          ? err.message
          : "Impossible de sauvegarder le fichier.",
      );
    }
  };

  /** Enregistre le morceau ouvert (partition, tempo) et le Book dans la bibliothèque. */
  const saveCurrentScore = async (): Promise<BookPayload | null> => {
    if (bpmSaveTimerRef.current !== null) {
      window.clearTimeout(bpmSaveTimerRef.current);
      bpmSaveTimerRef.current = null;
    }
    pendingBpmSaveRef.current = null;

    const roundedBpm = Math.round(tempo.bpm);
    const updatedMeta: ProjectMeta = { ...meta, bpm: roundedBpm };
    setMeta(updatedMeta);

    let book: BookPayload | null = null;
    if (activeBook) {
      book = {
        ...activeBook,
        items: activeBook.items.map((item) =>
          item.score_id === activeScoreId
            ? {
                ...item,
                override_bpm: roundedBpm,
                override_transposition: updatedMeta.transposition_semitones,
              }
            : item,
        ),
      };
      await persistBook(book);
    }
    if (activeProjectPath) {
      await adapter.saveProject(activeProjectPath, updatedMeta, musicxml);
    }
    return book;
  };

  const fileNameOf = (path: string) => path.split(/[\\/]/).pop() ?? path;

  // ── Fichier du Book modifié ailleurs (autre ordinateur, dossier partagé…) ─────────────────
  /** Date de modification connue de chaque fichier de Book (après ouverture ou enregistrement). */
  const knownMtimeRef = useRef(new Map<string, number>());
  /** Écriture faite par l'appli en cours : sa nouvelle date n'est pas un changement extérieur. */
  const writingBookFileRef = useRef(0);
  const diskBusyRef = useRef(false);
  const [diskNewer, setDiskNewer] = useState<BookPayload | null>(null);

  const rememberMtime = async (path?: string | null) => {
    if (!path) return;
    const t = await adapter.fileModifiedAt(path).catch(() => null);
    if (t !== null) knownMtimeRef.current.set(path, t);
  };

  const writeBookFile = async (bookId: string, path: string) => {
    writingBookFileRef.current += 1;
    try {
      await adapter.exportChoralbook(bookId, path);
      await rememberMtime(path);
    } finally {
      writingBookFileRef.current -= 1;
    }
  };

  /**
   * Recharge le Book depuis son fichier sans toucher à l'affichage : même morceau, même position,
   * même mixage ; seule la partition (et ce qui a changé) est remplacée.
   */
  const reloadBookFromDisk = async (book: BookPayload) => {
    if (!book.document_path) return;
    await adapter.importChoralbook(book.document_path);
    const refreshed = await adapter.listBooks();
    const next = refreshed.map((b) =>
      b.book_id === book.book_id ? { ...b, document_path: book.document_path } : b,
    );
    const restored = next.find((b) => b.book_id === book.book_id);
    if (restored) await adapter.saveBook(restored);
    booksRef.current = next;
    setBooks(next);
    markClean([book.book_id]);
    await rememberMtime(book.document_path);
    if (!restored || book.book_id !== activeBook?.book_id) return;

    const item = restored.items.find((i) => i.score_id === activeScoreId);
    if (!item) {
      const first = [...restored.items].sort((x, y) => x.order - y.order)[0];
      if (first) await openBookItem(first);
      return;
    }
    const loaded = await adapter.loadProject(item.file_path);
    const fresh = buildProjectMetaFromMusicXml(
      loaded.musicxml,
      item.custom_label ?? loaded.meta.title,
      {
        ...loaded.meta,
        bpm: item.override_bpm ?? loaded.meta.bpm,
        transposition_semitones:
          item.override_transposition ?? loaded.meta.transposition_semitones,
      },
    );
    // Le mixage en cours (En avant, Solo, volumes, octaves, timbres) est conservé.
    const current = new Map(meta.parts.map((p) => [p.part_id, p]));
    fresh.parts = applyVoicePreference(fresh.parts).map((p) => {
      const c = current.get(p.part_id);
      return c
        ? {
            ...p,
            mix_mode: c.mix_mode,
            volume: c.volume,
            octave_offset: c.octave_offset,
            gm_program: c.gm_program,
          }
        : p;
    });
    if (loaded.path !== activeProjectPath) setActiveProjectPath(loaded.path);
    if (loaded.musicxml !== musicxml) setMusicxml(loaded.musicxml);
    setMeta(fresh);
    if (Math.round(fresh.bpm) !== Math.round(meta.bpm)) {
      tempo.setManualBpm(fresh.bpm, true);
      await adapter.setBpm(fresh.bpm);
    }
    await adapter.syncParts(fresh.parts, fresh.transposition_semitones);
    setStatusMessage(`Book « ${restored.title} » mis à jour depuis le disque.`);
  };

  /** Vérifie si le fichier du Book ouvert a changé sur le disque (état courant à chaque appel). */
  const diskCheckRef = useRef<() => Promise<void>>(async () => {});
  diskCheckRef.current = async () => {
    const book = activeBook;
    const path = book?.document_path;
    if (adapter.capabilities.runtime !== "tauri" || !book || !path) return;
    if (diskBusyRef.current || writingBookFileRef.current > 0 || diskNewer || unsavedPrompt) return;
    const t = await adapter.fileModifiedAt(path).catch(() => null);
    if (t === null || writingBookFileRef.current > 0) return;
    const known = knownMtimeRef.current.get(path);
    if (known === undefined) {
      knownMtimeRef.current.set(path, t);
      return;
    }
    // Pendant la lecture, on attend l'arrêt pour ne pas couper la musique.
    if (t <= known + 500 || tempo.isRunning) return;
    diskBusyRef.current = true;
    try {
      if (dirtyBooksRef.current.has(book.book_id)) {
        setDiskNewer(book);
      } else {
        await reloadBookFromDisk(book);
      }
    } catch (err) {
      knownMtimeRef.current.set(path, t);
      setStatusMessage(errorText(err, "Impossible de recharger le Book depuis le disque."));
    } finally {
      diskBusyRef.current = false;
    }
  };
  useEffect(() => {
    if (adapter.capabilities.runtime !== "tauri") return;
    const check = () => void diskCheckRef.current();
    const id = window.setInterval(check, 3000);
    window.addEventListener("focus", check);
    return () => {
      window.clearInterval(id);
      window.removeEventListener("focus", check);
    };
  }, [adapter]);

  const handleDiskNewerChoice = async (choice: DiskNewerChoice) => {
    const book = diskNewer;
    if (!book) return;
    try {
      if (choice === "discard") {
        setDiskNewer(null);
        await reloadBookFromDisk(book);
      } else {
        const current =
          book.book_id === activeBook?.book_id ? ((await saveCurrentScore()) ?? book) : book;
        // Dialogue d'enregistrement annulé : la question reste posée.
        if (await saveBookAs(current)) setDiskNewer(null);
      }
    } catch (err) {
      setStatusMessage(errorText(err, "Échec de l'enregistrement."));
    }
  };

  /** Écrit le Book dans un fichier .choralbook choisi par le musicien, et l'y relie. */
  const saveBookAs = async (book: BookPayload) => {
    const slug =
      (book.title || "book")
        .toLowerCase()
        .normalize("NFD")
        .replace(/[\u0300-\u036f]/g, "")
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/(^-|-$)/g, "") || "book";
    const dest = await saveNativeDialog({
      defaultPath: book.document_path ?? `${slug}.choralbook`,
      filters: [{ name: "Book What's The Part! (.choralbook)", extensions: ["choralbook"] }],
    });
    if (!dest) return false;
    await persistBook({ ...book, document_path: dest }, { clean: true });
    await writeBookFile(book.book_id, dest);
    markClean([book.book_id]);
    addRecentBook(dest);
    setStatusMessage(`Book « ${book.title} » enregistré dans ${fileNameOf(dest)}.`);
    return true;
  };

  /** Écrit un Book dans son fichier (le demande s'il n'en a pas). Faux si abandonné. */
  const saveBookToFile = async (target: BookPayload): Promise<boolean> => {
    const book =
      target.book_id === activeBook?.book_id ? ((await saveCurrentScore()) ?? target) : target;
    if (!book.document_path) return saveBookAs(book);
    await writeBookFile(book.book_id, book.document_path);
    markClean([book.book_id]);
    addRecentBook(book.document_path);
    return true;
  };

  /** « Ignorer » : revient à la version enregistrée dans le fichier du Book. */
  const revertBookFromFile = async (book: BookPayload) => {
    if (!book.document_path) return;
    try {
      await adapter.importChoralbook(book.document_path);
      const refreshed = await adapter.listBooks();
      const next = refreshed.map((b) =>
        b.book_id === book.book_id ? { ...b, document_path: book.document_path } : b,
      );
      const restored = next.find((b) => b.book_id === book.book_id);
      if (restored) await adapter.saveBook(restored);
      booksRef.current = next;
      setBooks(next);
      if (restored && book.book_id === activeBook?.book_id) {
        const current = restored.items.find((i) => i.score_id === activeScoreId);
        if (current) await openBookItem(current);
      }
    } catch {
      // Fichier déplacé ou illisible : on garde la version de la bibliothèque.
    }
  };

  /**
   * Avant de quitter un Book (changer de Book, en ouvrir un autre, quitter) : propose
   * d'enregistrer ses modifications. Faux si le musicien annule.
   */
  const confirmLeave = async (ids: (string | null | undefined)[]): Promise<boolean> => {
    if (adapter.capabilities.runtime !== "tauri") return true;
    const targets = booksRef.current.filter(
      (b) => ids.includes(b.book_id) && dirtyBooksRef.current.has(b.book_id),
    );
    if (targets.length === 0) return true;
    const choice = await new Promise<UnsavedChoice>((resolve) =>
      setUnsavedPrompt({ titles: targets.map((b) => b.title), resolve }),
    );
    setUnsavedPrompt(null);
    if (choice === "cancel") return false;
    try {
      if (choice === "ignore") {
        for (const b of targets) await revertBookFromFile(b);
        markClean(targets.map((b) => b.book_id));
        return true;
      }
      for (const b of targets) {
        if (!(await saveBookToFile(b))) return false;
      }
      return true;
    } catch (err) {
      setStatusMessage(errorText(err, "Échec de l'enregistrement."));
      return false;
    }
  };

  /** Fichier > Enregistrer : le Book dans son fichier (demandé la première fois). */
  const handleSave = async () => {
    try {
      const book = await saveCurrentScore();
      if (adapter.capabilities.runtime === "tauri" && book) {
        if (book.document_path) {
          await writeBookFile(book.book_id, book.document_path);
          markClean([book.book_id]);
          addRecentBook(book.document_path);
          setStatusMessage(
            `Book « ${book.title} » enregistré dans ${fileNameOf(book.document_path)}.`,
          );
        } else {
          await saveBookAs(book);
        }
      } else if (book) {
        setStatusMessage(`Book « ${book.title} » enregistré.`);
      } else if (activeProjectPath) {
        setStatusMessage(`Partition « ${meta.title} » enregistrée.`);
      } else {
        await handleExportScore();
      }
    } catch (err) {
      setStatusMessage(
        errorText(err, "Échec de l'enregistrement."),
      );
    }
  };

  /** Fichier > Enregistrer sous… : le Book dans un nouveau fichier. */
  const handleSaveAs = async () => {
    try {
      const book = await saveCurrentScore();
      if (!book) {
        await handleExportScore();
      } else if (adapter.capabilities.runtime === "tauri") {
        await saveBookAs(book);
      } else {
        await adapter.exportChoralbook(book.book_id);
        setStatusMessage(`Book « ${book.title} » téléchargé.`);
      }
    } catch (err) {
      setStatusMessage(
        errorText(err, "Échec de l'enregistrement."),
      );
    }
  };

  const currentMeasureIndex = useMemo(() => {
    if (measures.length === 0) return 0;
    let idx = 0;
    for (let i = 0; i < measures.length; i += 1) {
      if (measures[i].startBeat <= tempo.currentBeat + 0.02) {
        idx = i;
      } else {
        break;
      }
    }
    return idx;
  }, [measures, tempo.currentBeat]);

  const currentMeasureNumber =
    measures[currentMeasureIndex]?.measureNumber ?? 1;

  // ---------------------------------------------------------------------------
  // Outils de répétition : repères (imprimés + ajoutés), boucle A–B
  // ---------------------------------------------------------------------------

  const isCurrentScoreItem = useCallback(
    (item: BookItem) =>
      item.score_id === activeScoreIdRef.current ||
      (activeProjectPathRef.current !== null &&
        item.file_path === activeProjectPathRef.current),
    [],
  );

  const currentBookItem = useMemo(
    () => books.find((b) => b.book_id === activeBookId)?.items.find(isCurrentScoreItem) ?? null,
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [books, activeBookId, activeScoreId, activeProjectPath, isCurrentScoreItem],
  );

  /** Morceau affiché verrouillé : ni mode édition, ni modification par l'assistant. */
  const activeItemLocked = currentBookItem?.locked === true;

  const rehearsalMarkers = useMemo<RehearsalMarker[]>(() => {
    const out: RehearsalMarker[] = [];
    if (tempo.structure.length === measures.length) {
      tempo.structure.forEach((m, idx) => {
        if (m.rehearsal) out.push({ label: m.rehearsal, measureIndex: idx, source: "printed" });
      });
    }
    for (const mk of currentBookItem?.markers ?? []) {
      const idx = Math.max(0, Math.min(measures.length - 1, mk.measure - 1));
      out.push({ label: mk.label, measureIndex: idx, source: "user" });
    }
    return out;
  }, [currentBookItem, measures.length, tempo.structure]);

  /** Modifie l'entrée du morceau courant dans tous les Books qui le contiennent, puis enregistre. */
  const patchCurrentBookItems = useCallback(
    (patch: (item: BookItem) => BookItem) => {
      const nowIso = new Date().toISOString();
      const toSave: BookPayload[] = [];
      const updated = booksRef.current.map((book) => {
        if (!book.items.some(isCurrentScoreItem)) return book;
        const next: BookPayload = {
          ...book,
          updated_at: nowIso,
          items: book.items.map((item) => (isCurrentScoreItem(item) ? patch(item) : item)),
        };
        toSave.push(next);
        return next;
      });
      if (toSave.length === 0) {
        setStatusMessage("Ajoutez ce morceau à un Book pour y enregistrer des repères.");
        return false;
      }
      booksRef.current = updated;
      setBooks(updated);
      markDirty(toSave.map((b) => b.book_id));
      for (const book of toSave) {
        void adapter.saveBook(book).catch((err) => {
          setStatusMessage(err instanceof Error ? err.message : String(err));
        });
      }
      return true;
    },
    [adapter, isCurrentScoreItem, markDirty],
  );

  const handleAddMarker = useCallback(
    (label: string, measureIndex: number) => {
      const measure = measureIndex + 1;
      const saved = patchCurrentBookItems((item) => ({
        ...item,
        markers: [
          ...(item.markers ?? []).filter((m) => !(m.measure === measure && m.label === label)),
          { label, measure },
        ].sort((a, b) => a.measure - b.measure),
      }));
      if (saved) setStatusMessage(`Repère « ${label} » ajouté à la mesure ${measure}.`);
    },
    [patchCurrentBookItems],
  );

  const handleDeleteMarker = useCallback(
    (marker: RehearsalMarker) => {
      const measure = marker.measureIndex + 1;
      patchCurrentBookItems((item) => ({
        ...item,
        markers: (item.markers ?? []).filter(
          (m) => !(m.measure === measure && m.label === marker.label),
        ),
      }));
    },
    [patchCurrentBookItems],
  );

  const loopAnchorRef = useRef<number | null>(null);

  // La boucle ne survit pas à un changement de morceau.
  useEffect(() => {
    tempo.setLoop(null);
    loopAnchorRef.current = null;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeScoreId, activeProjectPath]);

  /** Touche L : 1er appui = début de boucle, 2e = fin (boucle active), 3e = arrêt. */
  const handleLoopKey = useCallback(() => {
    if (tempo.loop) {
      tempo.setLoop(null);
      loopAnchorRef.current = null;
      setStatusMessage("Boucle arrêtée.");
      return;
    }
    if (loopAnchorRef.current === null) {
      loopAnchorRef.current = currentMeasureIndex;
      setStatusMessage(
        `Début de boucle : mesure ${currentMeasureIndex + 1}. Appuyez à nouveau sur L à la mesure de fin.`,
      );
      return;
    }
    const a = loopAnchorRef.current;
    const b = currentMeasureIndex;
    loopAnchorRef.current = null;
    tempo.setLoop({ fromMeasure: Math.min(a, b), toMeasure: Math.max(a, b) });
    setStatusMessage(`Boucle mesures ${Math.min(a, b) + 1} à ${Math.max(a, b) + 1}.`);
  }, [currentMeasureIndex, tempo]);

  const handleSeekBeat = useCallback(
    async (rawBeat: number) => {
      const clampedBeat = Math.max(0, Math.min(totalBeats, rawBeat));
      tempo.seekToBeat(clampedBeat);
      await adapter.transportControl({
        type: "seek_beat",
        beat: clampedBeat,
      });
    },
    [adapter, tempo, totalBeats],
  );

  // Restauration : replace le curseur à la position de la dernière session dès que la partition est prête.
  useEffect(() => {
    const beat = pendingRestoreBeatRef.current;
    if (beat === null || measures.length === 0) return;
    pendingRestoreBeatRef.current = null;
    void handleSeekBeat(beat);
    sessionRestoredRef.current = true;
  }, [handleSeekBeat, measures]);

  // Mémorise la session (Book, morceau, affichage) pour la rouvrir au prochain lancement.
  useEffect(() => {
    if (!sessionRestoredRef.current) return;
    saveSession({
      bookId: activeBookId || null,
      scoreId: activeScoreId || null,
      projectPath: activeProjectPath,
      continuousMode,
      sidebarOpen: isSidebarOpen,
      mixerCollapsed: isMixerCollapsed,
      tempoFactor: tempo.tempoFactor,
      viewer: { showRasterGuides },
    });
  }, [
    activeBookId,
    activeScoreId,
    activeProjectPath,
    continuousMode,
    isSidebarOpen,
    isMixerCollapsed,
    showRasterGuides,
    tempo.tempoFactor,
  ]);

  // Position du curseur : enregistrée à chaque changement de mesure et à la fermeture.
  const currentBeatRef = useRef<number>(0);
  currentBeatRef.current = tempo.currentBeat;
  useEffect(() => {
    if (!sessionRestoredRef.current || measures.length === 0) return;
    saveSession({ beat: measures[currentMeasureIndex]?.startBeat ?? 0 });
  }, [currentMeasureIndex, measures]);
  useEffect(() => {
    const onUnload = () => {
      if (sessionRestoredRef.current) saveSession({ beat: currentBeatRef.current });
    };
    window.addEventListener("beforeunload", onUnload);
    window.addEventListener("pagehide", onUnload);
    return () => {
      window.removeEventListener("beforeunload", onUnload);
      window.removeEventListener("pagehide", onUnload);
    };
  }, []);

  const handlePlayPause = useCallback(async () => {
    if (tempo.isRunning) {
      tempo.pause();
      setTouchMode("ear");
      await adapter.transportControl({ type: "pause" });
    } else {
      // Le séquenceur relance depuis le début si le curseur est en fin de morceau.
      const startFrom = tempo.currentBeat;
      tempo.start(startFrom);
      setTouchMode("follow");
      await adapter.transportControl({ type: "seek_beat", beat: startFrom });
      await adapter.transportControl({ type: "play" });
    }
  }, [adapter, tempo, totalBeats]);

  const handleRestart = useCallback(async () => {
    await handleSeekBeat(0);
    setStatusMessage("Curseur replacé au début (mesure 1).");
  }, [handleSeekBeat]);

  const handlePrevMeasure = useCallback(async () => {
    if (measures.length === 0) {
      await handleSeekBeat(Math.max(0, tempo.currentBeat - 4));
      return;
    }
    const targetIdx = Math.max(0, currentMeasureIndex - 1);
    const target = measures[targetIdx];
    await handleSeekBeat(target.startBeat);
    setStatusMessage(`Mesure ${target.measureNumber} / ${measures.length}`);
  }, [currentMeasureIndex, handleSeekBeat, measures, tempo.currentBeat]);

  const handleNextMeasure = useCallback(async () => {
    if (measures.length === 0) {
      await handleSeekBeat(Math.min(totalBeats, tempo.currentBeat + 4));
      return;
    }
    const targetIdx = Math.min(measures.length - 1, currentMeasureIndex + 1);
    const target = measures[targetIdx];
    await handleSeekBeat(target.startBeat);
    setStatusMessage(`Mesure ${target.measureNumber} / ${measures.length}`);
  }, [
    currentMeasureIndex,
    handleSeekBeat,
    measures,
    tempo.currentBeat,
    totalBeats,
  ]);

  const handleCursorDragStateChange = useCallback(
    (isDragging: boolean) => {
      tempo.setScrubbing(isDragging);
    },
    [tempo],
  );

  // Raccourcis clavier de transport (Espace = Lecture/Pause, ←/→ = −1/+1 mesure, Début = mesure 1).
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        isPdfModalOpen ||
        repairTarget !== null ||
        bookPropsModalMode !== null ||
        isAppPrefsOpen
      )
        return;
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

      if (event.code === "Space") {
        event.preventDefault();
        void handlePlayPause();
      } else if (event.key === "ArrowLeft" && !event.metaKey && !event.ctrlKey) {
        event.preventDefault();
        void handlePrevMeasure();
      } else if (event.key === "ArrowRight" && !event.metaKey && !event.ctrlKey) {
        event.preventDefault();
        void handleNextMeasure();
      } else if (event.key === "Home") {
        event.preventDefault();
        void handleRestart();
      } else if (
        (event.key === "l" || event.key === "L") &&
        !event.metaKey &&
        !event.ctrlKey &&
        !event.altKey
      ) {
        event.preventDefault();
        handleLoopKey();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    handleNextMeasure,
    handlePlayPause,
    handlePrevMeasure,
    handleRestart,
    handleLoopKey,
    isPdfModalOpen,
    repairTarget,
    bookPropsModalMode,
    isAppPrefsOpen,
  ]);

  const handleNoteTap = useCallback(
    async (note: NoteEntry) => {
      if (touchMode === "follow") {
        const feedback = tempo.handleNoteTap(note.beatPosition);
        await adapter.transportControl({
          type: "seek_beat",
          beat: note.beatPosition,
        });
        if (feedback.kind === "tempo_updated") {
          setStatusMessage(
            `Tempo recalculé : ♩ = ${Math.round(feedback.bpm)} BPM`,
          );
        } else {
          setStatusMessage(
            `Pointeur recalé sur la mesure ${note.measureNumber}.`,
          );
        }
      } else {
        // En mode Oreille : simple clic joue uniquement la note (double-clic ou poignée rouge pour déplacer la barre).
        await adapter.playSingleNote(note.partId, note.midiPitch, 850);
      }
    },
    [adapter, tempo, touchMode],
  );

  const editor = useScoreEditor({
    adapter,
    projectPath: activeProjectPath,
    musicxml,
    meta,
    parts: meta.parts,
    totalMeasures: measures.length,
    setMusicxml,
    onEdited: () => {
      if (activeBook) markDirty([activeBook.book_id]);
    },
    onStatus: setStatusMessage,
    onOpenDetailedEditor: (partId, measureNumber) => setRepairTarget({ partId, measureNumber }),
    keyboardBlocked:
      isPdfModalOpen ||
      repairTarget !== null ||
      bookPropsModalMode !== null ||
      isAppPrefsOpen ||
      isAssistantPanelOpen ||
      scoreInfoTarget !== null,
  });

  // Connecteur Claude Desktop : Claude lit les Books, corrige le morceau affiché et fait répéter.
  const scoreLoader = useMemo(() => createScoreLoader(adapter), [adapter]);
  /** Mesure à rejoindre dès que le morceau ouvert par l'assistant est prêt. */
  const pendingAssistantMeasureRef = useRef<number | null>(null);
  useEffect(() => {
    const m = pendingAssistantMeasureRef.current;
    if (m === null || measures.length === 0) return;
    pendingAssistantMeasureRef.current = null;
    const entry = measures[Math.min(m, measures.length) - 1];
    if (entry) void handleSeekBeat(entry.startBeat);
  }, [handleSeekBeat, measures]);

  const assistantCurrent: ScoreSource | null = musicxml
    ? {
        bookId: activeBook?.book_id ?? null,
        scoreId: activeScoreId || null,
        filePath: activeProjectPath,
        title: meta.title,
        parts: meta.parts.map((p) => ({ part_id: p.part_id, label: p.label })),
        musicxml,
        totalMeasures: measures.length,
        locked: activeItemLocked,
        isOpen: true,
        images: async () => ({ pages: sourcePdfPages, map: measureMap }),
        readMeasure: editor.readMeasure,
      }
    : null;

  const assistantHost: AssistantHost = {
    current: assistantCurrent,
    books,
    activeBookId: activeBook?.book_id ?? null,
    loadScore: (bookId, item) =>
      assistantCurrent && item.file_path === activeProjectPath
        ? Promise.resolve(assistantCurrent)
        : scoreLoader.source(bookId, item),
    runExternalEdit: editor.runExternalEdit,
    openScore: async (bookId, item, measure) => {
      if (bookId !== activeBook?.book_id) {
        if (activeBook && dirtyBooksRef.current.has(activeBook.book_id)) {
          throw new Error(
            `Le Book « ${activeBook.title} » a des modifications non enregistrées : demandez à l'utilisateur de l'enregistrer avant de changer de Book.`,
          );
        }
        setActiveBookId(bookId);
      }
      pendingAssistantMeasureRef.current = measure ?? null;
      if (item.file_path === activeProjectPath && measure) {
        pendingAssistantMeasureRef.current = null;
        const entry = measures[Math.min(measure, measures.length) - 1];
        if (entry) await handleSeekBeat(entry.startBeat);
        return;
      }
      if (item.file_path !== activeProjectPath) await openBookItem(item);
    },
    updateBookItem: async (bookId, scoreId, patch) => {
      await updateBookItem(bookId, scoreId, (i) => ({ ...i, ...patch }));
      if (patch.custom_label && scoreId === activeScoreId) {
        setMeta((m) => ({ ...m, title: patch.custom_label as string }));
      }
    },
    playback: {
      rehearse: async ({ fromMeasure, toMeasure, loop, tempoBpm, play }) => {
        const parts: string[] = [];
        if (tempoBpm) {
          tempo.setManualBpm(Math.round(tempoBpm));
          parts.push(`tempo ♩ = ${Math.round(tempoBpm)}`);
        }
        let startBeat = tempo.currentBeat;
        if (fromMeasure !== undefined) {
          const last = Math.min(toMeasure ?? fromMeasure, measures.length);
          tempo.setLoop(loop ? { fromMeasure: fromMeasure - 1, toMeasure: last - 1 } : null);
          startBeat = measures[fromMeasure - 1]?.startBeat ?? 0;
          await handleSeekBeat(startBeat);
          parts.push(loop ? `boucle mesures ${fromMeasure} à ${last}` : `départ mesure ${fromMeasure}`);
        }
        if (play && !tempo.isRunning) {
          tempo.start(startBeat);
          setTouchMode("follow");
          await adapter.transportControl({ type: "seek_beat", beat: startBeat });
          await adapter.transportControl({ type: "play" });
          parts.push("lecture lancée");
        }
        const msg = parts.length > 0 ? `Répétition : ${parts.join(", ")}.` : "Rien à changer.";
        setStatusMessage(msg);
        return msg;
      },
      stop: async () => {
        if (tempo.isRunning) await handlePlayPause();
      },
      setMix: (partId, mode) => handleUpdatePart(partId, { mix_mode: mode }),
      startingChord: () => handlePlayStartingChord(),
    },
    onStatus: setStatusMessage,
  };
  useAssistantConnector(adapter, assistantHost);

  // Morceau verrouillé pendant l'édition : on quitte le mode édition.
  useEffect(() => {
    if (activeItemLocked && editor.editMode) editor.setEditMode(false);
  }, [activeItemLocked, editor]);

  const handlePlayStartingChord = async () => {
    const currentMeasure = currentMeasureNumber;
    const chordNotes: StartingChordNote[] = [];

    for (const part of meta.parts) {
      const partNotes = notes
        .filter((n) => n.partId === part.part_id)
        .sort((a, b) => a.beatPosition - b.beatPosition);
      const inMeasure =
        partNotes.find((n) => n.measureNumber >= currentMeasure) ?? partNotes[0];
      if (inMeasure) {
        chordNotes.push({
          part_id: part.part_id,
          midi_pitch: inMeasure.midiPitch,
        });
      }
    }

    if (chordNotes.length === 0) return;
    await adapter.playStartingChord(chordNotes, 1800);
    setStatusMessage(`Accord de départ joué (mesure ${currentMeasure}).`);
  };

  const handleUpdatePart = async (
    partId: string,
    patch: Partial<
      Pick<
        PartConfig,
        "label" | "mix_mode" | "octave_offset" | "gm_program" | "volume"
      >
    >,
  ) => {
    const updatedParts = meta.parts.map((part) =>
      part.part_id === partId ? { ...part, ...patch } : part,
    );
    const changed = updatedParts.find((p) => p.part_id === partId);
    setMeta((prev) => ({ ...prev, parts: updatedParts }));
    // Nouveau nom de pupitre : enregistré avec la partition (pas un nom vide en cours de frappe).
    if (patch.label !== undefined && patch.label.trim()) {
      schedulePersistMeta({ ...metaRef.current, parts: updatedParts });
    }

    if (changed) {
      await adapter.setMix(
        changed.part_id,
        changed.mix_mode,
        changed.octave_offset,
        changed.gm_program,
        changed.volume ?? 1,
      );

      // Si l'utilisateur change de sonorité à l'arrêt, joue une courte note d'aperçu du pupitre.
      if (
        patch.gm_program !== undefined &&
        !tempo.isRunning &&
        changed.mix_mode !== "mute"
      ) {
        const partNotes = notes
          .filter((n) => n.partId === changed.part_id)
          .sort((a, b) => a.beatPosition - b.beatPosition);
        const previewNote =
          partNotes.find((n) => n.measureNumber >= currentMeasureNumber) ??
          partNotes[0];
        const previewMidi = previewNote?.midiPitch ?? 69;
        await adapter.playSingleNote(changed.part_id, previewMidi, 650);
      }
    }
  };

  const handleChangeTransposition = async (semitones: number) => {
    const clamped = Math.max(-12, Math.min(12, semitones));
    setMeta((prev) => ({ ...prev, transposition_semitones: clamped }));
    if (activeBook) markDirty([activeBook.book_id]);
    await adapter.setTransposition(clamped);
  };

  const handleCreateBook = async (
    title: string,
    extra?: Partial<Pick<BookPayload, "choir_name" | "season" | "description">>,
  ) => {
    const slug = title
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/(^-|-$)/g, "");
    if (!(await confirmLeave([activeBook?.book_id]))) return;
    const newBook: BookPayload = {
      schema_version: 1,
      book_id: `book-${slug || Date.now()}`,
      title,
      choir_name: extra?.choir_name ?? null,
      season: extra?.season ?? null,
      description: extra?.description ?? null,
      updated_at: new Date().toISOString(),
      items: [],
    };
    await persistBook(newBook);
    setActiveBookId(newBook.book_id);
    setStatusMessage(`Book « ${title} » créé.`);
  };

  const handleSaveBookProperties = async (values: BookPropertiesValues) => {
    if (bookPropsModalMode === "create") {
      await handleCreateBook(values.title, {
        choir_name: values.choir_name,
        season: values.season,
        description: values.description,
      });
      return;
    }
    if (!activeBook) return;
    await persistBook({
      ...activeBook,
      title: values.title,
      choir_name: values.choir_name,
      season: values.season,
      description: values.description,
    });
    setStatusMessage(`Propriétés du Book « ${values.title} » enregistrées.`);
  };

  /** Glisser-déposer d'un morceau dans la liste du Book. */
  const handleMoveItem = async (bookId: string, from: number, to: number) => {
    const targetBook = books.find((b) => b.book_id === bookId);
    if (!targetBook) return;
    const sorted = [...targetBook.items].sort((a, b) => a.order - b.order);
    if (from < 0 || from >= sorted.length || to < 0 || to >= sorted.length || from === to) return;
    const [moved] = sorted.splice(from, 1);
    sorted.splice(to, 0, moved);
    const reindexed = sorted.map((item, order) => ({ ...item, order }));
    await persistBook({ ...targetBook, items: reindexed });
  };

  /** Modifie un morceau d'un Book (informations, verrou). */
  const updateBookItem = async (
    bookId: string,
    scoreId: string,
    patch: (item: BookItem) => BookItem,
  ) => {
    const targetBook = books.find((b) => b.book_id === bookId);
    if (!targetBook) return;
    await persistBook({
      ...targetBook,
      items: targetBook.items.map((i) => (i.score_id === scoreId ? patch(i) : i)),
    });
  };

  const handleToggleLockItem = async (bookId: string, scoreId: string) => {
    const item = books.find((b) => b.book_id === bookId)?.items.find((i) => i.score_id === scoreId);
    if (!item) return;
    const locked = !item.locked;
    await updateBookItem(bookId, scoreId, (i) => ({ ...i, locked }));
    setStatusMessage(
      locked
        ? `« ${item.custom_label ?? scoreId} » est verrouillé : la partition ne peut plus être modifiée.`
        : `« ${item.custom_label ?? scoreId} » est déverrouillé.`,
    );
  };

  const handleRemoveItem = async (bookId: string, scoreId: string) => {
    const targetBook = books.find((b) => b.book_id === bookId);
    if (!targetBook) return;
    if (targetBook.items.find((i) => i.score_id === scoreId)?.locked) return;
    const remaining = targetBook.items
      .filter((i) => i.score_id !== scoreId)
      .map((item, order) => ({ ...item, order }));
    await persistBook({ ...targetBook, items: remaining });
  };

  /** Bouton « Enregistrer sous… » du panneau Books. */
  const handleExportBook = async (bookId: string) => {
    try {
      const targetBook = books.find((b) => b.book_id === bookId);
      if (!targetBook) return;
      if (targetBook.book_id === activeBook?.book_id) {
        await handleSaveAs();
      } else if (adapter.capabilities.runtime === "tauri") {
        await saveBookAs(targetBook);
      } else {
        await persistBook(targetBook);
        await adapter.exportChoralbook(bookId);
        setStatusMessage(`Book « ${targetBook.title} » téléchargé.`);
      }
    } catch (err) {
      setStatusMessage(
        errorText(err, "Impossible d'enregistrer le Book."),
      );
    }
  };

  // Mise à jour automatique : vérification discrète peu après le lancement (sans effet si les
  // mises à jour ne sont pas prévues dans cette version ou hors ligne).
  useEffect(() => {
    const id = window.setTimeout(() => {
      void adapter
        .appUpdateCheck()
        .then((st) => {
          if (st.update) setAppUpdate(st.update);
        })
        .catch(() => {});
    }, 5000);
    return () => window.clearTimeout(id);
  }, [adapter]);

  const handleCheckUpdates = async () => {
    try {
      const st = await adapter.appUpdateCheck();
      if (st.update) {
        setAppUpdate(st.update);
      } else if (!st.enabled) {
        setStatusMessage(
          `Version ${st.current_version} : les mises à jour automatiques ne sont pas disponibles dans cette version.`,
        );
      } else {
        setStatusMessage(`What's The Part! est à jour (version ${st.current_version}).`);
      }
    } catch (err) {
      setStatusMessage(err instanceof Error ? err.message : String(err));
    }
  };

  // Écoute les actions du menu natif (Fichier, Book, Lecture).
  const menuHandlersRef = useRef<(action: AppMenuAction) => void>(() => {});
  menuHandlersRef.current = (action: AppMenuAction) => {
    switch (action) {
      case "open":
        void handleOpenScoreNative();
        break;
      case "import-pdf":
        setIsPdfModalOpen(true);
        break;
      case "save":
        void handleSave();
        break;
      case "save-as":
        void handleSaveAs();
        break;
      case "export-score":
        void handleExportScore();
        break;
      case "recent-clear":
        setRecentBooks([]);
        break;
      case "book-properties":
        if (activeBook) {
          setBookPropsModalMode("edit");
        } else {
          setBookPropsModalMode("create");
        }
        break;
      case "new-book":
        setBookPropsModalMode("create");
        break;
      case "preferences":
        setIsAppPrefsOpen(true);
        break;
      case "play-pause":
        void handlePlayPause();
        break;
      case "restart":
        void handleRestart();
        break;
      case "starting-chord":
        void handlePlayStartingChord();
        break;
      case "check-updates":
        void handleCheckUpdates();
        break;
    }
  };

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    void adapter
      .onMenuAction((action) => {
        menuHandlersRef.current(action);
      })
      .then((fn) => {
        unlisten = fn;
      });
    return () => {
      if (unlisten) unlisten();
    };
  }, [adapter]);

  // Fermeture de la fenêtre / Quitter avec des modifications non enregistrées.
  const quitRef = useRef<() => void>(() => {});
  quitRef.current = () =>
    void (async () => {
      if (await confirmLeave([...dirtyBooksRef.current])) await adapter.quitApp();
    })();
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    void adapter
      .onQuitRequested(() => quitRef.current())
      .then((fn) => {
        unlisten = fn;
      });
    return () => {
      if (unlisten) unlisten();
    };
  }, [adapter]);

  // Fichier > Ouvrir récent.
  const openRecentRef = useRef<(path: string) => void>(() => {});
  openRecentRef.current = (path: string) => void openBookDocument(path);
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    void adapter
      .onOpenRecent((path) => openRecentRef.current(path))
      .then((fn) => {
        unlisten = fn;
      });
    return () => {
      if (unlisten) unlisten();
    };
  }, [adapter]);

  const handleImportChoralbookFile = async (file: File) => {
    try {
      const summary = await adapter.importChoralbook(file);
      const refreshed = await adapter.listBooks();
      setBooks(refreshed);
      setActiveBookId(summary.book_id);
      setStatusMessage(
        `Book « ${summary.title} » importé (${summary.item_count} morceaux).`,
      );
    } catch (err) {
      setStatusMessage(
        errorText(err, "Impossible d'importer ce Book."),
      );
    }
  };

  return (
    <div className="app-shell">
      <BookSidebar
        isOpen={isSidebarOpen}
        books={books}
        activeBookId={activeBookId}
        activeScoreId={activeScoreId}
        keepMyVoice={appPreferences.keepMyVoice}
        preferredVoiceLabel={appPreferences.defaultVoiceLabel || null}
        mixerSlot={
          <MixerPanel
            parts={meta.parts}
            isCollapsed={isMixerCollapsed}
            onToggleCollapse={() => setIsMixerCollapsed((c) => !c)}
            onUpdatePart={(partId, patch) => void handleUpdatePart(partId, patch)}
          />
        }
        onClose={() => setIsSidebarOpen(false)}
        onSelectBook={(id) =>
          void (async () => {
            if (id !== activeBook?.book_id && !(await confirmLeave([activeBook?.book_id]))) return;
            setActiveBookId(id);
          })()
        }
        onSelectItem={(item) => void openBookItem(item)}
        onCreateBook={(title) => void handleCreateBook(title)}
        onOpenBookProperties={() =>
          setBookPropsModalMode(activeBook ? "edit" : "create")
        }
        onOpenAppPreferences={() => setIsAppPrefsOpen(true)}
        onOpenClaude={
          adapter.capabilities.supportsAssistantConnector ? () => setIsAssistantPanelOpen(true) : undefined
        }
        onMoveItem={(bookId, from, to) => void handleMoveItem(bookId, from, to)}
        onEditItem={(bookId, item) => setScoreInfoTarget({ bookId, item })}
        onToggleLockItem={(bookId, scoreId) => void handleToggleLockItem(bookId, scoreId)}
        onRemoveItem={(bookId, scoreId) =>
          void handleRemoveItem(bookId, scoreId)
        }
        onExportBook={(bookId) => void handleExportBook(bookId)}
        onImportBookNative={
          adapter.capabilities.runtime === "tauri"
            ? () => void handleOpenScoreNative()
            : undefined
        }
        onImportChoralbookFile={
          adapter.capabilities.runtime === "web"
            ? (file) => void handleImportChoralbookFile(file)
            : undefined
        }
        onToggleKeepMyVoice={handleToggleKeepMyVoice}
      />

      <main className="workspace-main">
        <TransportBar
          title={meta.title}
          isSidebarOpen={isSidebarOpen}
          isPlaying={tempo.isRunning}
          bpm={tempo.bpm}
          transposition={meta.transposition_semitones}
          touchMode={touchMode}
          capabilities={adapter.capabilities}
          lastFeedback={tempo.lastFeedback}
          currentMeasure={currentMeasureNumber}
          totalMeasures={measures.length}
          canRestart={tempo.currentBeat > 0.01}
          canPrevMeasure={
            measures.length > 0
              ? currentMeasureIndex > 0 || tempo.currentBeat > 0.05
              : tempo.currentBeat > 0.05
          }
          canNextMeasure={
            measures.length > 0
              ? currentMeasureIndex < measures.length - 1
              : tempo.currentBeat < totalBeats - 0.05
          }
          activeScoreIndex={activeItemIndex}
          totalBookScores={orderedItems.length}
          canPrevScore={activeItemIndex > 0}
          canNextScore={
            activeItemIndex >= 0 && activeItemIndex < orderedItems.length - 1
          }
          onToggleSidebar={() => setIsSidebarOpen((open) => !open)}
          onOpenPdfModal={() => setIsPdfModalOpen(true)}
          onOpenScoreNative={() => void handleOpenScoreNative()}
          onOpenScoreFile={(file) => void handleOpenScoreFile(file)}
          onPlayPause={() => void handlePlayPause()}
          onRestart={() => void handleRestart()}
          onPrevMeasure={() => void handlePrevMeasure()}
          onNextMeasure={() => void handleNextMeasure()}
          onPrevScore={() => {
            if (activeItemIndex > 0) {
              void openBookItem(orderedItems[activeItemIndex - 1]);
            }
          }}
          onNextScore={() => {
            if (
              activeItemIndex >= 0 &&
              activeItemIndex < orderedItems.length - 1
            ) {
              void openBookItem(orderedItems[activeItemIndex + 1]);
            }
          }}
          onPlayStartingChord={() => void handlePlayStartingChord()}
          onChangeTouchMode={setTouchMode}
          onChangeBpm={(nextBpm) => tempo.setManualBpm(nextBpm)}
          onChangeTransposition={(st) => void handleChangeTransposition(st)}
          rehearsalTools={
            <RehearsalBar
              tempoFactor={tempo.tempoFactor}
              effectiveBpm={tempo.effectiveBpm}
              metronome={tempo.metronome}
              metronomeLevel={tempo.metronomeLevel}
              metronomeSound={tempo.metronomeSound}
              countIn={tempo.countIn}
              isCountingIn={tempo.isCountingIn}
              loop={tempo.loop}
              loopProgressive={tempo.loopProgressive}
              loopPass={tempo.loopPass}
              currentMeasureIndex={currentMeasureIndex}
              totalMeasures={measures.length}
              markers={rehearsalMarkers}
              onChangeTempoFactor={tempo.setTempoFactor}
              onToggleMetronome={() => tempo.setMetronome(!tempo.metronome)}
              onChangeMetronomeLevel={tempo.setMetronomeLevel}
              onChangeMetronomeSound={tempo.setMetronomeSound}
              onTestMetronome={tempo.playTestClick}
              singing={
                adapter.capabilities.supportsSinging && musicxml
                  ? { generatedBpm: voiceTrack ? voiceTrack.bpm : null, active: tempo.voiceActive }
                  : null
              }
              onOpenSinging={() => setIsSingingOpen(true)}
              onToggleCountIn={() => tempo.setCountIn(!tempo.countIn)}
              onSetLoop={(range, progressive) => {
                tempo.setLoop(range, progressive);
                loopAnchorRef.current = null;
                if (range) {
                  setStatusMessage(
                    `Boucle mesures ${range.fromMeasure + 1} à ${range.toMeasure + 1}${
                      progressive ? `, de ${Math.round(progressive.startFactor * 100)} % à 100 %` : ""
                    }.`,
                  );
                }
              }}
              onJumpToMeasure={(idx) => {
                const target = measures[idx];
                if (target) void handleSeekBeat(target.startBeat);
              }}
              onAddMarker={handleAddMarker}
              onDeleteMarker={handleDeleteMarker}
            />
          }
        />

        {musicxml.trim() ? (
          <ScoreViewer
            pages={svgPages}
            parts={meta.parts}
            notes={notes}
            measures={measures}
            currentBeat={tempo.currentBeat}
            isPlaying={tempo.isRunning}
            touchMode={touchMode}
            isLoading={isRenderingScore}
            error={renderError}
            verovioVersion={verovioVersion}
            continuousMode={continuousMode}
            sourcePdfKey={`${activeProjectPath ?? "none"}#${projectLoadNonce}`}
            sourcePdfPages={sourcePdfPages}
            isLoadingSourcePdf={isLoadingSourcePdf}
            measureMap={measureMap}
            showRasterGuides={showRasterGuides}
            onToggleContinuousMode={setContinuousMode}
            onToggleRasterGuides={setShowRasterGuides}
            onNoteTap={(note) => void handleNoteTap(note)}
            onSeekBeat={(beat) => void handleSeekBeat(beat)}
            onCursorDragStateChange={handleCursorDragStateChange}
            editMode={editor.editMode}
            onToggleEditMode={(on: boolean) => {
              if (on && activeItemLocked) {
                setStatusMessage("Ce morceau est verrouillé : déverrouillez-le (menu ⋮ du Book) pour le modifier.");
                return;
              }
              editor.setEditMode(on);
            }}
            editToolbar={<EditToolbar editor={editor} />}
            editSelection={editor.selection}
            lyricEditing={editor.lyricEditing}
            lyricValue={editor.lyricValue}
            onEditHit={(hit) => void editor.handleHit(hit)}
            onEditLyricOpen={(hit) => void editor.handleLyricOpen(hit)}
            onEditLyricCommit={(text, move) => void editor.handleLyricCommit(text, move)}
            editCursor={
              editor.tool === "note" || editor.tool === "rest"
                ? durationCursor(editor.duration.noteType, editor.tool === "rest", editor.duration.dots > 0)
                : null
            }
            onEditPitchDrag={
              editor.tool === "select" || editor.tool === "note" ? editor.pitchDrag : null
            }
          />
        ) : (
          <div className="welcome-screen">
            <WhatsThePartLogo />
            <h2>Aucune partition ouverte</h2>
            <p>
              Importez une partition PDF ou ouvrez une partition, puis retrouvez-la dans
              votre Book au prochain lancement.
            </p>
            <div className="welcome-actions">
              {adapter.capabilities.supportsLocalOmr && (
                <button
                  type="button"
                  className="primary-btn"
                  onClick={() => setIsPdfModalOpen(true)}
                >
                  Importer un PDF
                </button>
              )}
              {adapter.capabilities.runtime === "tauri" ? (
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() => void handleOpenScoreNative()}
                >
                  Ouvrir une partition ou un Book
                </button>
              ) : (
                <label className="primary-btn welcome-file-btn">
                  Ouvrir une partition
                  <input
                    type="file"
                    accept=".choral,.musicxml,.xml,.mxl"
                    onChange={(e) => {
                      const file = e.target.files?.[0];
                      if (file) void handleOpenScoreFile(file);
                      e.target.value = "";
                    }}
                  />
                </label>
              )}
            </div>
          </div>
        )}

        {statusMessage && (
          <footer className="status-bar" role="status">
            <span>{statusMessage}</span>
            <button
              type="button"
              className="status-dismiss"
              onClick={() => setStatusMessage(null)}
            >
              OK
            </button>
          </footer>
        )}
      </main>

      <PdfImportModal
        isOpen={isPdfModalOpen}
        adapter={adapter}
        onClose={() => setIsPdfModalOpen(false)}
        onOpenImportedScore={(res) => void handleOpenImportedPdf(res)}
      />

      <AssistantPanel
        open={isAssistantPanelOpen}
        adapter={adapter}
        host={assistantHost}
        onClose={() => setIsAssistantPanelOpen(false)}
        onOpenPreferences={() => {
          setIsAssistantPanelOpen(false);
          setIsAppPrefsOpen(true);
        }}
      />

      <ScoreInfoModal
        item={scoreInfoTarget?.item ?? null}
        onClose={() => setScoreInfoTarget(null)}
        onSave={async (values) => {
          if (!scoreInfoTarget) return;
          const { bookId, item } = scoreInfoTarget;
          await updateBookItem(bookId, item.score_id, (i) => ({ ...i, ...values }));
          if (item.score_id === activeScoreId) setMeta((m) => ({ ...m, title: values.custom_label }));
        }}
      />

      <BookPropertiesModal
        mode={bookPropsModalMode}
        book={activeBook}
        onClose={() => setBookPropsModalMode(null)}
        onSave={(values) => handleSaveBookProperties(values)}
        onExportBook={(bookId) => void handleExportBook(bookId)}
      />

      {diskNewer && (
        <DiskNewerModal
          title={diskNewer.title}
          fileName={fileNameOf(diskNewer.document_path ?? "")}
          onChoice={(choice) => void handleDiskNewerChoice(choice)}
        />
      )}
      {unsavedPrompt && (
        <UnsavedChangesModal
          titles={unsavedPrompt.titles}
          onChoice={(choice) => unsavedPrompt.resolve(choice)}
        />
      )}

      {appUpdate && (
        <AppUpdateModal adapter={adapter} update={appUpdate} onClose={() => setAppUpdate(null)} />
      )}

      <SingingModal
        adapter={adapter}
        isOpen={isSingingOpen}
        onClose={() => setIsSingingOpen(false)}
        musicxml={musicxml}
        effectiveBpm={tempo.effectiveBpm}
        transposition={meta.transposition_semitones}
        parts={meta.parts}
        manifest={singingManifest}
        onGenerated={(m) => {
          setSingingManifest(m);
          setStatusMessage(`Chant prêt à ♩ ${m.bpm} : ${m.parts.length} pupitres mixés en temps réel.`);
        }}
      />

      <AppPreferencesModal
        isOpen={isAppPrefsOpen}
        adapter={adapter}
        preferences={appPreferences}
        availableVoiceLabels={meta.parts.map((p) => p.label)}
        onClose={() => setIsAppPrefsOpen(false)}
        onSave={handleSaveAppPreferences}
      />

      {repairTarget && (
        <MeasureRepairModal
          isOpen
          adapter={adapter}
          projectPath={activeProjectPath}
          musicxml={musicxml}
          parts={meta.parts}
          initialPartId={repairTarget.partId}
          initialMeasureNumber={repairTarget.measureNumber}
          totalMeasures={measures.length}
          bpm={tempo.bpm}
          onClose={() => setRepairTarget(null)}
          onMeasureApplied={(updatedXml, partLabel, mNum) => {
            setMusicxml(updatedXml);
            if (activeBook) markDirty([activeBook.book_id]);
            setStatusMessage(
              `Mesure ${mNum} (${partLabel}) corrigée et enregistrée.`,
            );
          }}
        />
      )}
    </div>
  );
}
