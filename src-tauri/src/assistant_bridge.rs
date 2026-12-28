//! Pont local de l'assistant : reçoit les appels d'outils du connecteur Claude (`--mcp`) et les
//! fait exécuter par l'interface, qui agit sur la partition ouverte (affichage immédiat, annulation).
//!
//! Chemin d'un appel : connecteur → TCP `127.0.0.1` (jeton) → événement `assistant-tool-call` →
//! l'interface exécute l'outil → commande `assistant_tool_result` → réponse au connecteur.

use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use crate::assistant_protocol::{bridge_file_path, text_result, BridgeInfo, BridgeRequest, BridgeResponse};

/// Délai laissé à l'interface pour exécuter un outil.
const TOOL_TIMEOUT: Duration = Duration::from_secs(110);
/// Taille maximale d'une requête (une ligne JSON).
const MAX_REQUEST_BYTES: usize = 1 << 20;

/// Appel d'outil transmis à l'interface.
#[derive(Debug, Clone, Serialize)]
pub struct AssistantToolCall {
    pub id: u64,
    pub tool: String,
    pub arguments: serde_json::Value,
}

#[derive(Default)]
pub struct AssistantBridge {
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<serde_json::Value>>>,
}

impl AssistantBridge {
    /// Réponse de l'interface à l'appel `id` (ignorée si l'appel a déjà expiré).
    pub fn resolve(&self, id: u64, result: serde_json::Value) {
        if let Some(tx) = self.pending.lock().ok().and_then(|mut p| p.remove(&id)) {
            let _ = tx.send(result);
        }
    }
}

/// Jeton aléatoire de 128 bits (graines aléatoires du système, via `RandomState`).
fn random_token() -> String {
    let mut out = String::new();
    for _ in 0..2 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0));
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

fn write_bridge_file(info: &BridgeInfo) -> Result<(), String> {
    let path = bridge_file_path().ok_or("Dossier de données introuvable")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string(info).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Démarre le pont (appelé une fois au lancement de l'application de bureau).
pub fn start(app: AppHandle, bridge: Arc<AssistantBridge>) {
    tauri::async_runtime::spawn(async move {
        let listener = match TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(l) => l,
            Err(e) => {
                log::warn!("Pont de l'assistant indisponible : {e}");
                return;
            }
        };
        let Ok(addr) = listener.local_addr() else { return };
        let token = random_token();
        let info = BridgeInfo { port: addr.port(), token: token.clone(), pid: std::process::id() };
        if let Err(e) = write_bridge_file(&info) {
            log::warn!("Adresse du pont de l'assistant non écrite : {e}");
            return;
        }
        let token = Arc::new(token);
        loop {
            let Ok((stream, peer)) = listener.accept().await else { continue };
            if !peer.ip().is_loopback() {
                continue;
            }
            let (app, bridge, token) = (app.clone(), Arc::clone(&bridge), Arc::clone(&token));
            tauri::async_runtime::spawn(async move {
                let _ = handle_connection(stream, app, bridge, &token).await;
            });
        }
    });
}

async fn handle_connection(
    stream: TcpStream,
    app: AppHandle,
    bridge: Arc<AssistantBridge>,
    token: &str,
) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read).take(MAX_REQUEST_BYTES as u64);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let result = match serde_json::from_str::<BridgeRequest>(&line) {
        Err(_) => text_result("Requête illisible.", true),
        Ok(req) if req.token != token => text_result("Accès refusé.", true),
        Ok(req) => call_tool(&app, &bridge, req).await,
    };
    let mut out = serde_json::to_string(&BridgeResponse { result }).unwrap_or_default();
    out.push('\n');
    write.write_all(out.as_bytes()).await?;
    write.shutdown().await
}

async fn call_tool(app: &AppHandle, bridge: &AssistantBridge, req: BridgeRequest) -> serde_json::Value {
    let id = bridge.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    let (tx, rx) = oneshot::channel();
    if let Ok(mut p) = bridge.pending.lock() {
        p.insert(id, tx);
    }
    let call = AssistantToolCall { id, tool: req.tool, arguments: req.arguments };
    if app.emit("assistant-tool-call", call).is_err() {
        bridge.pending.lock().ok().map(|mut p| p.remove(&id));
        return text_result("L'application n'a pas pu traiter la demande.", true);
    }
    match tokio::time::timeout(TOOL_TIMEOUT, rx).await {
        Ok(Ok(result)) => result,
        _ => {
            bridge.pending.lock().ok().map(|mut p| p.remove(&id));
            text_result(
                "What's The Part! n'a pas répondu à temps (aucune partition ouverte ?).",
                true,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_long_and_distinct() {
        let a = random_token();
        let b = random_token();
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }

    #[test]
    fn resolve_delivers_once() {
        let bridge = AssistantBridge::default();
        let (tx, mut rx) = oneshot::channel();
        bridge.pending.lock().unwrap().insert(7, tx);
        bridge.resolve(7, serde_json::json!({"ok": true}));
        bridge.resolve(7, serde_json::json!({"ok": false}));
        assert_eq!(rx.try_recv().unwrap(), serde_json::json!({"ok": true}));
    }
}
