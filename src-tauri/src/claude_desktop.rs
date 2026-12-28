//! Raccordement de What's The Part! à Claude Desktop, depuis l'application.
//!
//! Claude Desktop lance lui-même les connecteurs déclarés dans `claude_desktop_config.json`
//! (rubrique `mcpServers`). L'application s'y inscrit elle-même : son exécutable lancé avec `--mcp`
//! est le connecteur. Claude Desktop est redémarré s'il est ouvert : il ne relit sa configuration
//! qu'au lancement, et pourrait réécrire le fichier par-dessus s'il restait ouvert.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

/// Nom du connecteur dans la configuration de Claude Desktop.
pub const SERVER_NAME: &str = "whatsthepart";
const BACKUP_SUFFIX: &str = "avant-whatsthepart.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ClaudeDesktopStatus {
    /// Raccordement possible sur ce système (macOS, Windows).
    pub supported: bool,
    /// Claude Desktop semble installé.
    pub claude_installed: bool,
    pub claude_running: bool,
    /// Claude Desktop est configuré avec le connecteur de cette application.
    pub connected: bool,
    /// Claude Desktop est configuré avec un autre exemplaire du connecteur (autre installation).
    pub connected_elsewhere: bool,
}

/// Argument qui fait de l'exécutable de l'application le connecteur de Claude Desktop.
pub const MCP_ARG: &str = "--mcp";

/// Exécutable de l'application (lancé avec `--mcp` par Claude Desktop).
pub fn connector_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.canonicalize().unwrap_or(exe))
}

fn claude_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/Claude"))
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Claude"))
    } else {
        None
    }
}

pub fn config_path() -> Option<PathBuf> {
    claude_dir().map(|d| d.join("claude_desktop_config.json"))
}

fn claude_installed() -> bool {
    if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        Path::new("/Applications/Claude.app").exists()
            || home.join("Applications/Claude.app").exists()
            || claude_dir().map(|d| d.exists()).unwrap_or(false)
    } else if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        local.map(|l| l.join("AnthropicClaude").exists()).unwrap_or(false)
            || claude_dir().map(|d| d.exists()).unwrap_or(false)
    } else {
        false
    }
}

fn claude_running() -> bool {
    if cfg!(target_os = "macos") {
        Command::new("pgrep")
            .args(["-x", "Claude"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    } else if cfg!(windows) {
        Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq claude.exe", "/NH"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains("claude.exe"))
            .unwrap_or(false)
    } else {
        false
    }
}

fn quit_claude() -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let _ = Command::new("osascript")
            .args(["-e", "tell application \"Claude\" to quit"])
            .output();
    } else if cfg!(windows) {
        let _ = Command::new("taskkill").args(["/IM", "claude.exe"]).output();
    }
    let start = Instant::now();
    while claude_running() {
        if start.elapsed() > Duration::from_secs(15) {
            return Err("Claude Desktop ne s'est pas fermé : quittez-le, puis réessayez.".into());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    // Laisse Claude Desktop finir d'écrire ses réglages.
    std::thread::sleep(Duration::from_millis(500));
    Ok(())
}

/// Ouvre Claude Desktop (macOS ; ailleurs l'utilisateur le relance lui-même).
pub fn open_claude() -> Result<(), String> {
    if cfg!(target_os = "macos") {
        Command::new("open")
            .args(["-a", "Claude"])
            .status()
            .map_err(|e| e.to_string())
            .and_then(|s| if s.success() { Ok(()) } else { Err("Claude Desktop introuvable.".into()) })
    } else {
        Err("Ouvrez Claude Desktop depuis le menu Démarrer.".into())
    }
}

/// Commande inscrite pour le connecteur (exécutable et arguments).
fn registered_command(config: &Value) -> Option<(String, Vec<String>)> {
    let entry = config.get("mcpServers")?.get(SERVER_NAME)?;
    let command = entry.get("command")?.as_str()?.to_string();
    let args = entry
        .get("args")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    Some((command, args))
}

/// Ajoute (ou remplace) le connecteur dans la configuration ; garde les autres réglages.
fn with_connector(mut config: Value, command: &str) -> Value {
    if !config.is_object() {
        config = json!({});
    }
    let obj = config.as_object_mut().expect("objet");
    let servers = obj.entry("mcpServers").or_insert_with(|| json!({}));
    if !servers.is_object() {
        *servers = json!({});
    }
    servers
        .as_object_mut()
        .expect("objet")
        .insert(SERVER_NAME.into(), json!({ "command": command, "args": [MCP_ARG] }));
    config
}

fn without_connector(mut config: Value) -> Value {
    if let Some(servers) = config.get_mut("mcpServers").and_then(Value::as_object_mut) {
        servers.remove(SERVER_NAME);
    }
    config
}

fn read_config(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(s) if s.trim().is_empty() => Ok(json!({})),
        Ok(s) => serde_json::from_str(&s)
            .map_err(|e| format!("Réglages de Claude Desktop illisibles ({e}) : rien n'a été modifié.")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("Réglages de Claude Desktop inaccessibles : {e}")),
    }
}

/// Écrit la configuration (copie de sauvegarde au premier raccordement, écriture atomique).
fn write_config(path: &Path, config: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let backup = dir.join(format!("claude_desktop_config.{BACKUP_SUFFIX}"));
        if path.exists() && !backup.exists() {
            std::fs::copy(path, &backup).map_err(|e| format!("Sauvegarde impossible : {e}"))?;
        }
    }
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.whatsthepart-tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("Écriture impossible : {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("Écriture impossible : {e}"))
}

pub fn status() -> ClaudeDesktopStatus {
    let supported = cfg!(any(target_os = "macos", windows));
    let registered = config_path()
        .and_then(|p| read_config(&p).ok())
        .and_then(|c| registered_command(&c));
    let ours = connector_path().map(|p| (p.to_string_lossy().into_owned(), vec![MCP_ARG.to_string()]));
    ClaudeDesktopStatus {
        supported,
        claude_installed: supported && claude_installed(),
        claude_running: supported && claude_running(),
        connected: registered.is_some() && registered == ours,
        connected_elsewhere: registered.is_some() && registered != ours,
    }
}

/// Modifie la configuration de Claude Desktop, en le fermant puis le rouvrant s'il était ouvert.
fn update_config(change: impl FnOnce(Value) -> Value) -> Result<ClaudeDesktopStatus, String> {
    let path = config_path().ok_or("Claude Desktop n'est pas disponible sur ce système.")?;
    // Lecture avant fermeture : un fichier illisible ne doit pas fermer Claude pour rien.
    read_config(&path)?;
    let was_running = claude_running();
    if was_running {
        quit_claude()?;
    }
    let config = read_config(&path)?;
    write_config(&path, &change(config))?;
    if was_running {
        let _ = open_claude();
    }
    Ok(status())
}

pub fn connect() -> Result<ClaudeDesktopStatus, String> {
    let connector = connector_path().ok_or("Emplacement de l'application introuvable.")?;
    let command = connector.to_string_lossy().into_owned();
    update_config(|c| with_connector(c, &command))
}

pub fn disconnect() -> Result<ClaudeDesktopStatus, String> {
    update_config(without_connector)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_is_added_without_touching_other_settings() {
        let before = json!({
            "preferences": { "sidebarMode": "chat" },
            "mcpServers": { "other": { "command": "/bin/other" } }
        });
        let after = with_connector(before, "/Apps/WTP");
        assert_eq!(after["preferences"]["sidebarMode"], "chat");
        assert_eq!(after["mcpServers"]["other"]["command"], "/bin/other");
        assert_eq!(registered_command(&after), Some(("/Apps/WTP".into(), vec!["--mcp".into()])));
    }

    #[test]
    fn connector_is_added_to_empty_config() {
        let after = with_connector(json!({}), "/x/WTP");
        assert_eq!(registered_command(&after).map(|c| c.0).as_deref(), Some("/x/WTP"));
    }

    #[test]
    fn connector_is_removed_alone() {
        let before = json!({ "mcpServers": { "other": {"command": "a"}, "whatsthepart": {"command": "b"} } });
        let after = without_connector(before);
        assert!(registered_command(&after).is_none());
        assert_eq!(after["mcpServers"]["other"]["command"], "a");
    }

    #[test]
    fn write_keeps_a_backup_once() {
        let dir = std::env::temp_dir().join(format!("wtp-claude-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("claude_desktop_config.json");
        std::fs::write(&path, "{\"preferences\":{}}").unwrap();
        write_config(&path, &with_connector(read_config(&path).unwrap(), "/a")).unwrap();
        write_config(&path, &with_connector(read_config(&path).unwrap(), "/b")).unwrap();
        let backup = std::fs::read_to_string(dir.join(format!("claude_desktop_config.{BACKUP_SUFFIX}"))).unwrap();
        assert_eq!(backup, "{\"preferences\":{}}");
        assert_eq!(registered_command(&read_config(&path).unwrap()).map(|c| c.0).as_deref(), Some("/b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_config_is_refused() {
        let dir = std::env::temp_dir().join(format!("wtp-claude-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("claude_desktop_config.json");
        std::fs::write(&path, "{ pas du json").unwrap();
        assert!(read_config(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
