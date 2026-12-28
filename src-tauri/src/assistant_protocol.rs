//! Protocole du pont local entre l'application et le connecteur Claude (mode `--mcp`).
//!
//! Partagé par l'application ouverte (serveur du pont) et par l'exécutable lancé par Claude Desktop
//! avec `--mcp` (client).
//!
//! - L'application écoute sur `127.0.0.1`, port libre choisi au démarrage, et écrit
//!   `{ port, token, pid }` dans [`bridge_file_path`] (lisible par l'utilisateur seul).
//! - Une connexion = une requête JSON sur une ligne, puis une réponse JSON sur une ligne.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Identifiant de l'application (`tauri.conf.json`), qui fixe son dossier de données.
pub const APP_IDENTIFIER: &str = "fr.choralreader.app";
/// Nom du fichier d'adresse du pont dans le dossier de données de l'application.
pub const BRIDGE_FILE_NAME: &str = "assistant-bridge.json";

/// Adresse du pont, écrite par l'application à son démarrage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BridgeInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

/// Requête du connecteur vers l'application.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeRequest {
    pub token: String,
    /// Nom de l'outil appelé.
    pub tool: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
}

/// Réponse de l'application : contenu MCP d'un résultat d'outil (`content`, `isError`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeResponse {
    pub result: serde_json::Value,
}

/// Dossier de données de l'application, comme le calcule Tauri (`app_data_dir`).
pub fn app_data_dir() -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    }?;
    Some(base.join(APP_IDENTIFIER))
}

pub fn bridge_file_path() -> Option<PathBuf> {
    app_data_dir().map(|d| d.join(BRIDGE_FILE_NAME))
}

/// Résultat d'outil MCP réduit à un message texte.
pub fn text_result(text: &str, is_error: bool) -> serde_json::Value {
    serde_json::json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    })
}
