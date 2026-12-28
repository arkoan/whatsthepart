import { useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Check, Download, Loader2, Speech, Square, Timer, X } from "lucide-react";
import type { PlatformAdapter } from "../platform/PlatformAdapter";
import type {
  PartConfig,
  SingingDownloadEvent,
  SingingManifest,
  SingingProgress,
  SingingSpeed,
  SingingStatus,
} from "../types/choral";
import { loadSession, saveSession } from "../services/session";
import { DEFAULT_EXPRESSION, EXPRESSION_LEVELS,
  COMMON_SINGING_RESOURCES,
  SINGING_VOICES,
  defaultVoiceFor,
  voiceById,
  voiceSingsLanguage,
  type SingingVoice,
} from "../services/singingVoices";

const SPEEDS: Array<{ id: SingingSpeed; label: string; hint: string }> = [
  {
    id: "fast",
    label: "Rapide",
    hint: "Toute la puissance de l'ordinateur : plusieurs pupitres sont chantés en même temps.",
  },
  {
    id: "balanced",
    label: "Équilibrée",
    hint: "Environ la moitié de la puissance : l'ordinateur reste fluide si vous continuez à travailler.",
  },
  {
    id: "eco",
    label: "Économe",
    hint: "Un pupitre à la fois, sans solliciter l'ordinateur : idéal sur batterie ou sur une machine modeste.",
  },
];

function initialSpeed(): SingingSpeed {
  const saved = loadSession().singingSpeed;
  return SPEEDS.some((s) => s.id === saved) ? (saved as SingingSpeed) : "fast";
}

/**
 * Génération du chant : télécharge les voix si besoin, puis fait chanter chaque pupitre avec
 * ses paroles et montre l'avancement piste par piste. Les pistes générées sont mixées en temps
 * réel à la lecture (volumes du mixeur), tant que le tempo reste celui de la génération.
 */
export interface SingingModalProps {
  adapter: PlatformAdapter;
  isOpen: boolean;
  onClose: () => void;
  musicxml: string;
  /** Tempo effectif actuel : le chant est généré à ce tempo. */
  effectiveBpm: number;
  transposition: number;
  parts: PartConfig[];
  manifest: SingingManifest | null;
  onGenerated: (manifest: SingingManifest) => void;
}

type Stage = "loading" | "downloading" | "options" | "generating" | "done" | "error";

const PHASES: Array<{ id: SingingProgress["phase"]; label: string }> = [
  { id: "load", label: "Préparation de la voix" },
  { id: "lyrics", label: "Paroles et syllabes" },
  { id: "singing", label: "Chant" },
  { id: "room", label: "Effet de salle" },
  { id: "level", label: "Mise à niveau" },
  { id: "save", label: "Enregistrement" },
];

/** Avancement d'un pupitre (0 à 1), même échelle que le calcul natif. */
function partFraction(st: PartState): number {
  switch (st.phase) {
    case "load":
      return 0;
    case "lyrics":
      return 0.02;
    case "singing":
      return 0.05 + (0.85 * st.done) / Math.max(1, st.total);
    case "room":
      return 0.92;
    case "level":
      return 0.96;
    case "save":
      return 0.98;
    case "done":
      return 1;
    default:
      return 0;
  }
}

/** Durée lisible : « 45 s », « 2 min 05 s ». */
function formatDuration(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const m = Math.floor(total / 60);
  const sec = total % 60;
  return m > 0 ? `${m} min ${String(sec).padStart(2, "0")} s` : `${sec} s`;
}

function formatSize(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1).replace(".", ",")} Go`;
  return `${Math.max(1, Math.round(bytes / 1e6))} Mo`;
}

interface PartState {
  phase: SingingProgress["phase"];
  done: number;
  total: number;
}

export function SingingModal({
  adapter,
  isOpen,
  onClose,
  musicxml,
  effectiveBpm,
  transposition,
  parts,
  manifest,
  onGenerated,
}: SingingModalProps) {
  const [stage, setStage] = useState<Stage>("loading");
  const [status, setStatus] = useState<SingingStatus | null>(null);
  const [download, setDownload] = useState<Record<string, SingingDownloadEvent>>({});
  const [downloadIds, setDownloadIds] = useState<string[]>([]);
  const [language, setLanguage] = useState<string>("auto");
  const [speed, setSpeed] = useState<SingingSpeed>(initialSpeed);
  // Voix choisie par nom de pupitre (« S. », « Ténor »…), gardée d'une partition à l'autre.
  const [voiceChoices, setVoiceChoices] = useState<Record<string, string>>(() => loadSession().singingVoices ?? {});
  /** Voix utilisée pour un pupitre : celle choisie, sinon celle par défaut, si elles chantent la langue. */
  const voiceFor = (label: string): string | undefined => {
    const fits = (id: string | undefined) => {
      const v = voiceById(id);
      return v && voiceSingsLanguage(v, language) ? v.id : undefined;
    };
    const def = voiceById(defaultVoiceFor(label));
    return (
      fits(voiceChoices[label]) ??
      fits(def?.id) ??
      SINGING_VOICES.find((v) => v.gender === def?.gender && voiceSingsLanguage(v, language))?.id ??
      SINGING_VOICES.find((v) => voiceSingsLanguage(v, language))?.id
    );
  };
  const chooseVoice = (label: string, id: string) => {
    const next = { ...voiceChoices, [label]: id };
    setVoiceChoices(next);
    saveSession({ singingVoices: next });
  };
  // Interprétation choisie par nom de pupitre, gardée elle aussi d'une partition à l'autre.
  const [expressions, setExpressions] = useState<Record<string, number>>(() => loadSession().singingExpressions ?? {});
  const expressionFor = (label: string): number => expressions[label] ?? DEFAULT_EXPRESSION;
  const chooseExpression = (label: string, level: number) => {
    const next = { ...expressions, [label]: level };
    setExpressions(next);
    saveSession({ singingExpressions: next });
  };
  const [partStates, setPartStates] = useState<Record<string, PartState>>({});
  const [overall, setOverall] = useState(0);
  const [detectedLanguage, setDetectedLanguage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Chronomètre : début / fin de la génération et de chaque pupitre (horloge locale, ms).
  const [genTimes, setGenTimes] = useState<{ start: number | null; end: number | null }>({ start: null, end: null });
  const [partTimes, setPartTimes] = useState<Record<string, { start: number; end?: number }>>({});
  const [now, setNow] = useState(() => Date.now());
  const busyRef = useRef(false);

  useEffect(() => {
    if (stage !== "generating") return;
    const id = window.setInterval(() => setNow(Date.now()), 500);
    return () => window.clearInterval(id);
  }, [stage]);

  const bpm = Math.round(effectiveBpm * 10) / 10;
  const singingParts = useMemo(() => parts.filter((p) => p.part_id), [parts]);

  useEffect(() => {
    if (!isOpen || busyRef.current) return;
    setError(null);
    setStage("loading");
    void adapter
      .singingStatus()
      .then((st) => {
        setStatus(st);
        setStage(st ? "options" : "error");
        if (!st) setError("Le chant de synthèse est disponible dans l'application de bureau.");
      })
      .catch((e) => {
        setError(String(e));
        setStage("error");
      });
  }, [isOpen, adapter]);

  useEffect(() => {
    if (!isOpen) return;
    let offDl: (() => void) | null = null;
    let offPg: (() => void) | null = null;
    void adapter.onSingingDownload((ev) => setDownload((d) => ({ ...d, [ev.resource_id]: ev }))).then((f) => {
      offDl = f;
    });
    void adapter
      .onSingingProgress((ev) => {
        setOverall(ev.overall);
        setDetectedLanguage(ev.language);
        setPartStates((s) => ({ ...s, [ev.part_id]: { phase: ev.phase, done: ev.done, total: ev.total } }));
        const t = Date.now();
        setPartTimes((pt) => {
          const cur = pt[ev.part_id];
          if (!cur) return { ...pt, [ev.part_id]: { start: t, end: ev.phase === "done" ? t : undefined } };
          if (ev.phase === "done" && cur.end === undefined) return { ...pt, [ev.part_id]: { ...cur, end: t } };
          return pt;
        });
      })
      .then((f) => {
        offPg = f;
      });
    return () => {
      offDl?.();
      offPg?.();
    };
  }, [isOpen, adapter]);

  useEffect(() => {
    if (!isOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busyRef.current) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [isOpen, onClose]);

  if (!isOpen) return null;

  const isInstalled = (id: string) => status?.resources.find((r) => r.id === id)?.installed ?? false;
  const missingFor = (v: SingingVoice) => v.resources.filter((r) => !isInstalled(r));
  const sizeOf = (ids: string[]) =>
    ids.reduce((sum, id) => sum + (status?.resources.find((r) => r.id === id)?.size_bytes ?? 0), 0);
  const chosenVoices = singingParts.map((p) => voiceFor(p.label));
  const toDownload = Array.from(
    new Set([
      ...COMMON_SINGING_RESOURCES.filter((r) => !isInstalled(r)),
      ...chosenVoices.flatMap((id) => {
        const v = voiceById(id);
        return v ? missingFor(v) : [];
      }),
    ]),
  );
  const canGenerate = !!musicxml && !!status && chosenVoices.every(Boolean);

  const startGeneration = async () => {
    busyRef.current = true;
    if (toDownload.length > 0) {
      // Voix choisies pas encore installées : téléchargées avant de chanter.
      setDownloadIds(toDownload);
      setDownload({});
      setStage("downloading");
      try {
        setStatus(await adapter.singingDownload(toDownload));
      } catch (e) {
        setError(String(e));
        setStage("error");
        busyRef.current = false;
        return;
      }
    }
    setStage("generating");
    setPartStates(Object.fromEntries(singingParts.map((p) => [p.part_id, { phase: "wait", done: 0, total: 0 }])));
    setOverall(0);
    setPartTimes({});
    const t0 = Date.now();
    setGenTimes({ start: t0, end: null });
    setNow(t0);
    try {
      const m = await adapter.singingGenerate({
        musicxml,
        bpm,
        transposition,
        language,
        parts: singingParts.map((p) => ({ part_id: p.part_id, label: p.label, voice: voiceFor(p.label),
          expression: expressionFor(p.label),
        })),
        speed,
      });
      onGenerated(m);
      setGenTimes((g) => ({ ...g, end: Date.now() }));
      setStage("done");
    } catch (e) {
      setError(String(e));
      setStage("error");
    } finally {
      busyRef.current = false;
    }
  };

  const cancel = () => void adapter.singingCancel();
  const busy = stage === "downloading" || stage === "generating";

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="singing-title"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) onClose();
      }}
    >
      <div className="modal-panel singing-modal">
        <div className="modal-header">
          <div className="modal-title-group">
            <Speech size={16} />
            <h2 id="singing-title">Chant avec les paroles</h2>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} disabled={busy} aria-label="Fermer">
            <X size={16} />
          </button>
        </div>

        <div className="modal-body">
          {stage === "loading" && (
            <p className="singing-line">
              <Loader2 size={14} className="spin" /> Vérification des voix…
            </p>
          )}

          {stage === "downloading" && status && (
            <>
              <p className="singing-intro">
                Installation des voix choisies sur cet ordinateur, une seule fois ; le chant démarre juste après.
              </p>
              <ul className="singing-resources">
                {status.resources
                  .filter((r) => downloadIds.includes(r.id))
                  .map((r) => {
                    const ev = download[r.id];
                    const pct = ev && ev.total_bytes > 0 ? Math.min(100, (100 * ev.downloaded_bytes) / ev.total_bytes) : 0;
                    const done = ev?.phase === "done";
                    return (
                      <li key={r.id} className={done ? "done" : ""}>
                        <span className="singing-res-label">
                          {done ? <Check size={13} /> : <Download size={13} />} {r.label}
                        </span>
                        <span className="singing-res-size">{done ? "installé" : formatSize(r.size_bytes)}</span>
                        {!done && (
                          <span className="singing-res-progress">
                            <progress max={100} value={ev?.phase === "download" ? pct : ev ? 100 : 0} />
                            <span className="muted-hint">
                              {!ev
                                ? "en attente"
                                : ev.phase === "download"
                                  ? `${Math.round(pct)} %`
                                  : ev.phase === "verify"
                                    ? "vérification…"
                                    : "installation…"}
                            </span>
                          </span>
                        )}
                      </li>
                    );
                  })}
              </ul>
            </>
          )}

          {stage === "options" && (
            <>
              <p className="singing-intro">
                Chaque pupitre est chanté avec ses paroles, puis légèrement réverbéré. À la lecture, les pistes sont
                mixées en direct : le mixeur (En avant, Solo, Égal, Muet, volume) agit sur le chant.
              </p>
              <div className="singing-options">
                <label>
                  <span>Langue des paroles</span>
                  <select value={language} onChange={(e) => setLanguage(e.target.value)}>
                    <option value="auto">Automatique</option>
                    <option value="en">Anglais</option>
                    <option value="fr">Français</option>
                  </select>
                </label>
                <label>
                  <span>Vitesse de génération</span>
                  <select
                    value={speed}
                    onChange={(e) => {
                      const next = e.target.value as SingingSpeed;
                      setSpeed(next);
                      saveSession({ singingSpeed: next });
                    }}
                  >
                    {SPEEDS.map((s) => (
                      <option key={s.id} value={s.id}>
                        {s.label}
                      </option>
                    ))}
                  </select>
                </label>
                <div>
                  <span>Tempo du chant</span>
                  <strong>♩ {bpm}</strong>
                </div>
              </div>
              <p className="muted-hint singing-speed-hint">
                {SPEEDS.find((s) => s.id === speed)?.hint} La mémoire de l'ordinateur n'est jamais dépassée.
              </p>
              <ul className="singing-parts-preview">
                {singingParts.map((p) => (
                  <li key={p.part_id}>
                    <span>{p.label}</span>
                    {voiceFor(p.label) ? (
                      <select
                        className="singing-voice-select"
                        aria-label={`Voix pour ${p.label}`}
                        value={voiceFor(p.label)}
                        onChange={(e) => chooseVoice(p.label, e.target.value)}
                      >
                        {(["femme", "homme"] as const).map((g) => {
                          const list = SINGING_VOICES.filter((v) => v.gender === g && voiceSingsLanguage(v, language));
                          if (list.length === 0) return null;
                          return (
                            <optgroup key={g} label={g === "femme" ? "Voix de femme" : "Voix d'homme"}>
                              {list.map((v) => {
                                const miss = missingFor(v);
                                return (
                                  <option key={v.id} value={v.id}>
                                    {miss.length > 0 ? "⬇ " : ""}
                                    {v.name} — {v.range}
                                    {miss.length > 0 ? ` (à télécharger, ${formatSize(sizeOf(miss))})` : ""}
                                  </option>
                                );
                              })}
                            </optgroup>
                          );
                        })}
                      </select>
                    ) : (
                      <span className="muted-hint">aucune voix pour cette langue</span>
                    )}
                    <select
                      className="singing-expression-select"
                      aria-label={`Interprétation pour ${p.label}`}
                      title="Interprétation : de la ligne droite au chant le plus expressif (vibrato, attaques, liaisons). Les notes restent justes à tous les niveaux."
                      value={expressionFor(p.label)}
                      onChange={(e) => chooseExpression(p.label, Number(e.target.value))}
                    >
                      {EXPRESSION_LEVELS.map((x) => (
                        <option key={x.level} value={x.level}>
                          {x.label}
                        </option>
                      ))}
                    </select>
                  </li>
                ))}
              </ul>
              {toDownload.length > 0 && (
                <p className="muted-hint singing-download-note">
                  <Download size={12} /> Voix à télécharger : elles seront installées au lancement de la génération (
                  {formatSize(sizeOf(toDownload))}), une seule fois sur cet ordinateur.
                </p>
              )}
              <p className="muted-hint">
                Le chant est lu tant que le tempo reste à ♩ {bpm} ; à un autre tempo, la lecture repasse aux
                instruments, puis revient au chant dès que vous revenez à ce tempo.
                {manifest && ` Un chant existe déjà à ♩ ${manifest.bpm} : il sera remplacé.`}
              </p>
            </>
          )}

          {(stage === "generating" || stage === "done") && (
            <>
              <div className="singing-overall">
                <progress max={100} value={Math.round((stage === "done" ? 1 : overall) * 100)} />
                <span>{stage === "done" ? "Chant prêt" : `${Math.round(overall * 100)} %`}</span>
                {genTimes.start !== null && (
                  <span className="singing-timer" title="Temps écoulé depuis le début de la génération">
                    <Timer size={13} /> {formatDuration((genTimes.end ?? now) - genTimes.start)}
                  </span>
                )}
                {detectedLanguage && (
                  <span className="muted-hint">{detectedLanguage === "en" ? "anglais" : "français"}</span>
                )}
              </div>
              <ul className="singing-tracks">
                {singingParts.map((p) => {
                  const st = partStates[p.part_id] ?? { phase: "wait", done: 0, total: 0 };
                  const phaseIdx = st.phase === "done" ? PHASES.length : PHASES.findIndex((x) => x.id === st.phase);
                  const frac = partFraction(st);
                  const pt = partTimes[p.part_id];
                  return (
                    <li key={p.part_id}>
                      <div className="singing-track-head">
                        <strong>{p.label}</strong>
                        <span className="muted-hint">voix {voiceById(voiceFor(p.label))?.name}</span>
                        <span className="singing-track-time">
                          {pt ? formatDuration((pt.end ?? now) - pt.start) : "en attente"}
                        </span>
                        {st.phase === "done" && <Check size={14} className="ok" />}
                      </div>
                      <div className="singing-track-bar">
                        <progress max={100} value={Math.round(frac * 100)} />
                        <span>{Math.round(frac * 100)} %</span>
                      </div>
                      <ol className="singing-phases">
                        {PHASES.map((ph, i) => (
                          <li
                            key={ph.id}
                            className={i < phaseIdx ? "done" : i === phaseIdx ? "current" : ""}
                          >
                            {ph.label}
                            {ph.id === "singing" && i === phaseIdx && st.total > 0 && (
                              <span className="muted-hint">
                                {" "}
                                · phrase {Math.min(st.done + 1, st.total)}/{st.total}
                              </span>
                            )}
                          </li>
                        ))}
                      </ol>
                    </li>
                  );
                })}
              </ul>
              {stage === "done" && (
                <p className="singing-line ok">
                  <Check size={14} /> Mixage en temps réel prêt : lancez la lecture au tempo ♩ {bpm}.
                </p>
              )}
            </>
          )}

          {stage === "error" && (
            <p className="singing-line error">
              <AlertTriangle size={14} /> {error}
            </p>
          )}
        </div>

        <div className="modal-footer">
          {busy ? (
            <button type="button" className="secondary-btn" onClick={cancel}>
              <Square size={13} />
              <span>Annuler</span>
            </button>
          ) : (
            <button type="button" className="secondary-btn" onClick={onClose}>
              {stage === "done" ? "Fermer" : "Annuler"}
            </button>
          )}
          {(stage === "options" || stage === "error") && status && (
            <button type="button" className="primary-btn" onClick={() => void startGeneration()} disabled={!canGenerate}>
              {toDownload.length > 0 ? <Download size={14} /> : <Speech size={14} />}
              <span>
                {toDownload.length > 0
                  ? `Télécharger (${formatSize(sizeOf(toDownload))}) et générer`
                  : "Générer le chant"}
              </span>
            </button>
          )}
          {stage === "downloading" && (
            <span className="muted-hint singing-footer-note">
              <Loader2 size={13} className="spin" /> Téléchargement…
            </span>
          )}
        </div>
      </div>
    </div>
  );
}
