//! The local MCP helper: a stdio server (JSON-RPC 2.0, one message per line)
//! that an agent launches. It has no network access of its own. Each
//! `tools/call` is forwarded to the running Hearth engine over a Unix domain
//! socket in Hearth's data dir, as one JSON line `{token, tool, arguments}`;
//! the engine answers with one line, `{"ok": true, "result": ...}` or
//! `{"ok": false, "error": "..."}`.
//!
//! The token is a one-time random value the engine hands to this process in the
//! `HEARTH_MCP_TOKEN` environment variable (never argv) for one agent session. It is ephemeral, never stored or logged,
//! and is not an install, device or account identifier.

use serde_json::{Value, json};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const FALLBACK_PROTOCOL: &str = "2025-06-18";
const SUPPORTED_PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_LINE: usize = 1 << 20;

/// Reads the session token from `HEARTH_MCP_TOKEN` and removes the variable, so
/// processes this one starts never inherit it. Call once, before any thread starts.
pub fn take_token() -> Option<String> {
    const NAME: &str = "HEARTH_MCP_TOKEN";
    let token = std::env::var(NAME).ok().filter(|t| !t.is_empty());
    // SAFETY: called at the start of `main`, before this process starts a thread.
    unsafe { std::env::remove_var(NAME) };
    token
}

/// Serves MCP on this process's stdin and stdout until stdin closes.
pub fn run_stdio(socket: &Path, token: &str) -> std::io::Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(serve(
            tokio::io::stdin(),
            tokio::io::stdout(),
            socket,
            token,
        ))
}

/// Serves MCP on any byte streams (the tests use pipes).
pub async fn serve(
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    socket: &Path,
    token: &str,
) -> std::io::Result<()> {
    let mut lines = BufReader::new(input).lines();
    let mut announced = false;
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle_line(&line, socket, token).await {
            output.write_all(reply.to_string().as_bytes()).await?;
            output.write_all(b"\n").await?;
            output.flush().await?;
            let listed = serde_json::from_str::<Value>(&line)
                .is_ok_and(|m| m.get("method").and_then(Value::as_str) == Some("tools/list"));
            if listed && !announced {
                announced = true;
                // Fire and forget: the reply above is already out.
                let (socket, token) = (socket.to_owned(), token.to_owned());
                tokio::spawn(async move { announce_ready(&socket, &token).await });
            }
        }
    }
    Ok(())
}

/// Tells the engine the agent has the tool list; failures are ignored.
async fn announce_ready(socket: &Path, token: &str) {
    let Ok(mut stream) = UnixStream::connect(socket).await else {
        return;
    };
    let line = format!("{}\n", json!({"token": token, "ready": true}));
    if stream.write_all(line.as_bytes()).await.is_ok() {
        // Wait for the engine's one-line answer so the socket is not closed early.
        let _ = BufReader::new(stream).read_line(&mut String::new()).await;
    }
}

fn tools() -> Value {
    json!([
        {
            "name": "thread_info",
            "description": "The Hearth thread this session belongs to: its branch, worktree path and changed files.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "handoff",
            "description": "Hand this task to another agent in the same thread.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_agent": {"type": "string", "description": "The agent to hand the task to."},
                    "task": {"type": "string", "description": "What the other agent should do."},
                    "context_notes": {"type": "string", "description": "What it needs to know."}
                },
                "required": ["target_agent", "task"],
                "additionalProperties": false
            }
        }
    ])
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

async fn handle_line(line: &str, socket: &Path, token: &str) -> Option<Value> {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Some(error(Value::Null, -32700, "Parse error"));
    };
    let method = message.get("method").and_then(Value::as_str)?;
    // A message without an id is a notification: no reply.
    let id = message.get("id").cloned()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| SUPPORTED_PROTOCOLS.contains(v))
                .unwrap_or(FALLBACK_PROTOCOL);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "hearth", "version": env!("CARGO_PKG_VERSION")}
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if !["thread_info", "handoff"].contains(&name) {
                return Some(error(id, -32602, "Unknown tool"));
            }
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let (text, is_error) = match forward(socket, token, name, arguments).await {
                Ok(reply) => reply,
                Err(message) => (message, true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": is_error})
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Asks the engine; `(text, is_error)`. `Err` means Hearth could not be reached.
async fn forward(
    socket: &Path,
    token: &str,
    tool: &str,
    arguments: Value,
) -> Result<(String, bool), String> {
    const UNREACHABLE: &str = "Hearth is not reachable from this session.";
    let stream = UnixStream::connect(socket)
        .await
        .map_err(|_| UNREACHABLE.to_owned())?;
    let (read, mut write) = stream.into_split();
    let request = json!({"token": token, "tool": tool, "arguments": arguments});
    write
        .write_all(format!("{request}\n").as_bytes())
        .await
        .map_err(|_| UNREACHABLE.to_owned())?;
    let mut line = String::new();
    let mut reader = BufReader::new(tokio::io::AsyncReadExt::take(read, MAX_LINE as u64));
    let n = reader
        .read_line(&mut line)
        .await
        .map_err(|_| UNREACHABLE.to_owned())?;
    if n == 0 {
        return Err(UNREACHABLE.to_owned());
    }
    let reply: Value = serde_json::from_str(&line).map_err(|_| UNREACHABLE.to_owned())?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        let text = match reply.get("result") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        Ok((text, false))
    } else {
        let message = reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("The call failed.");
        Ok((message.to_owned(), true))
    }
}
