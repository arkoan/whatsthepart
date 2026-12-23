/**
 * Session de travail mémorisée entre deux lancements : l'application se rouvre sur le même Book,
 * le même morceau, à la même mesure, avec le même affichage.
 *
 * Stockée dans `localStorage` (persistant dans la WebView Tauri comme dans la PWA). Toute erreur
 * de stockage (navigation privée, quota) est ignorée : l'application démarre alors normalement.
 */

export interface ViewerSession {
  verovioZoom?: number;
  rasterZoom?: number;
  rasterMode?: string;
  syncSplitScroll?: boolean;
  darkStandMode?: boolean;
  showRasterGuides?: boolean;
}

export interface AppSession {
  bookId?: string | null;
  scoreId?: string | null;
  /** Chemin du projet ouvert (repli si le morceau n'est plus dans le Book). */
  projectPath?: string | null;
  /** Position du curseur (noires, partition gravée). */
  beat?: number;
  continuousMode?: boolean;
  sidebarOpen?: boolean;
  mixerCollapsed?: boolean;
  tempoFactor?: number;
  /** Vitesse de génération du chant choisie en dernier. */
  singingSpeed?: string;
  /** Voix de chant choisie par nom de pupitre. */
  singingVoices?: Record<string, string>;
  /** Interprétation du chant (0 à 4) choisie par nom de pupitre. */
  singingExpressions?: Record<string, number>;
  /** Books (.choralbook) ouverts ou enregistrés récemment, du plus récent au plus ancien. */
  recentBooks?: string[];
  viewer?: ViewerSession;
}

const SESSION_KEY = "whatsthepart_session_v1";

/** Applique le thème clair / sombre à toute l'interface (`<html data-theme="…">`). */
export function applyTheme(dark: boolean): void {
  document.documentElement.dataset.theme = dark ? "dark" : "light";
}

export function loadSession(): AppSession {
  try {
    const raw = window.localStorage.getItem(SESSION_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    return parsed && typeof parsed === "object" ? (parsed as AppSession) : {};
  } catch {
    return {};
  }
}

/** Fusionne `patch` dans la session enregistrée (les champs `viewer` sont fusionnés eux aussi). */
export function saveSession(patch: AppSession): void {
  try {
    const current = loadSession();
    const next: AppSession = {
      ...current,
      ...patch,
      viewer: patch.viewer ? { ...current.viewer, ...patch.viewer } : current.viewer,
    };
    window.localStorage.setItem(SESSION_KEY, JSON.stringify(next));
  } catch {
    // Stockage indisponible : la session ne sera simplement pas restaurée.
  }
}
