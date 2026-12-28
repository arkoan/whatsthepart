//! Connecteur MCP (stdio) de What's The Part! pour Claude Desktop.
//!
//! Claude Desktop lance l'exécutable de l'application avec `--mcp` (voir `main.rs`) : il ne démarre
//! alors aucune fenêtre et parle en JSON-RPC sur l'entrée/sortie standard.
//! Les définitions d'outils viennent de `src/assistant/tools.json` (partagé avec l'interface) ;
//! chaque appel est relayé à l'application ouverte par son pont local, qui l'exécute sur la
//! partition affichée.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use crate::assistant_protocol::{bridge_file_path, text_result, BridgeInfo, BridgeRequest, BridgeResponse};
use serde_json::{json, Value};

const TOOLS_JSON: &str = include_str!("../../src/assistant/tools.json");
const SUPPORTED_PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const INSTRUCTIONS: &str = "Outils de What's The Part!, lecteur de partitions chorales ; l'application doit être lancée. \
Un Book est un répertoire de morceaux (list_books, get_book). La lecture (get_score_overview, read_measures, get_measure_image, find_lyric_issues, search_lyrics) marche sur tout morceau d'un Book via score_id ; les modifications de paroles (set_measure_lyrics) seulement sur le morceau affiché : ouvrez-le d'abord avec open_score. \
Pour corriger des paroles : find_lyric_issues pour repérer les mesures douteuses, puis read_measures et get_measure_image (l'image de la partition originale fait foi), puis set_measure_lyrics mesure par mesure. Un mot coupé entre deux mesures garde son tiret (« Glo- » en fin de mesure). Ne modifiez que ce que l'image confirme. Un morceau verrouillé ne se modifie pas. \
Chaque correction est notée dans un journal (list_lyric_changes) et peut être rétablie (revert_lyric_change) ; l'utilisateur la voit aussi dans l'application (bouton cerveau). Résumez-lui les mesures modifiées. \
Pour faire répéter : rehearse (plage, boucle, tempo), set_voice_mix (faire ressortir un pupitre), play_starting_chord, stop_playback.";

fn log(msg: &str) {
    eprintln!("[whatsthepart-mcp] {msg}");
}

fn not_running() -> Value {
    text_result(
        "What's The Part! n'est pas ouvert. Demandez à l'utilisateur de lancer l'application et d'ouvrir la partition, puis réessayez.",
        true,
    )
}

/// Relaie un appel d'outil à l'application ouverte.
fn call_app(tool: &str, arguments: Value) -> Value {
    let Some(path) = bridge_file_path() else { return not_running() };
    let Some(info) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<BridgeInfo>(&s).ok())
    else {
        return not_running();
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], info.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        return not_running();
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let req = BridgeRequest { token: info.token, tool: tool.to_string(), arguments };
    let mut line = serde_json::to_string(&req).unwrap_or_default();
    line.push('\n');
    if stream.write_all(line.as_bytes()).is_err() {
        return not_running();
    }
    let mut reply = String::new();
    if BufReader::new(stream).read_line(&mut reply).is_err() || reply.trim().is_empty() {
        return text_result("What's The Part! n'a pas répondu.", true);
    }
    match serde_json::from_str::<BridgeResponse>(&reply) {
        Ok(r) => r.result,
        Err(_) => text_result("Réponse illisible de What's The Part!.", true),
    }
}

fn handle(method: &str, params: &Value, tools: &Value) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = if SUPPORTED_PROTOCOLS.contains(&asked) { asked } else { SUPPORTED_PROTOCOLS[0] };
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "whatsthepart", "title": "What's The Part!", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let known = tools
                .as_array()
                .map(|a| a.iter().any(|t| t.get("name").and_then(Value::as_str) == Some(name)))
                .unwrap_or(false);
            if !known {
                return Err((-32602, format!("Outil inconnu : {name}")));
            }
            let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            Ok(call_app(name, arguments))
        }
        _ => Err((-32601, format!("Méthode non prise en charge : {method}"))),
    }
}

/// Boucle du connecteur : lit les messages JSON-RPC sur l'entrée standard jusqu'à sa fermeture.
pub fn run() {
    let tools: Value = serde_json::from_str(TOOLS_JSON).expect("tools.json invalide");
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                log(&format!("message illisible : {e}"));
                continue;
            }
        };
        // Notification (sans id) : rien à répondre.
        let Some(id) = msg.get("id").cloned() else { continue };
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let reply = match handle(method, &params, &tools) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            }
        };
        let mut out = serde_json::to_string(&reply).unwrap_or_default();
        out.push('\n');
        if stdout.write_all(out.as_bytes()).and_then(|_| stdout.flush()).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Value {
        serde_json::from_str(TOOLS_JSON).unwrap()
    }

    #[test]
    fn tool_definitions_are_valid() {
        let t = tools();
        let list = t.as_array().unwrap();
        assert!(list.len() >= 16);
        for tool in list {
            assert!(tool["name"].is_string());
            assert!(tool["description"].is_string());
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert!(tool["annotations"]["readOnlyHint"].is_boolean(), "{}", tool["name"]);
        }
    }

    #[test]
    fn initialize_echoes_supported_version() {
        let r = handle("initialize", &json!({"protocolVersion": "2025-03-26"}), &tools()).unwrap();
        assert_eq!(r["protocolVersion"], "2025-03-26");
        let r = handle("initialize", &json!({"protocolVersion": "1999-01-01"}), &tools()).unwrap();
        assert_eq!(r["protocolVersion"], SUPPORTED_PROTOCOLS[0]);
    }

    #[test]
    fn unknown_tool_and_method_are_errors() {
        assert!(handle("tools/call", &json!({"name": "rm_rf"}), &tools()).is_err());
        assert_eq!(handle("resources/list", &Value::Null, &tools()).unwrap_err().0, -32601);
    }
}
