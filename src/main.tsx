import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./styles.css";
import { applyTheme, loadSession } from "./services/session";
import { isTauriRuntime } from "./platform/PlatformAdapter";

// Thème mémorisé appliqué avant le premier rendu (aucun flash clair au lancement en mode sombre).
applyTheme(Boolean(loadSession().viewer?.darkStandMode));

// Application installée : le menu contextuel du navigateur intégré (Recharger, Inspecter…)
// n'a pas de sens ici. On le garde seulement dans les champs de saisie, pour copier/coller.
if (isTauriRuntime()) {
  document.addEventListener("contextmenu", (event) => {
    const target = event.target as HTMLElement | null;
    const editable = target?.closest('input, textarea, [contenteditable=""], [contenteditable="true"]');
    if (!editable) event.preventDefault();
  });
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
