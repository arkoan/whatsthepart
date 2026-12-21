import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./styles.css";
import { applyTheme, loadSession } from "./services/session";

// Thème mémorisé appliqué avant le premier rendu (aucun flash clair au lancement en mode sombre).
applyTheme(Boolean(loadSession().viewer?.darkStandMode));

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
