//! The thread-scoped bridge for the local MCP helper (`hearth-mcp`).
//!
//! Each live agent session gets one Unix domain socket in Hearth's data dir
//! (`<data>/mcp/<random>.sock`, mode 0600, in a 0700 directory). The agent
//! launches the helper with the socket path and a one-time token; the helper
//! forwards each tool call here as one JSON line `{token, tool, arguments}` and
//! gets one line back, `{"ok": true, "result": ...}` or
//! `{"ok": false, "error": "..."}`. There is no network listener. The socket
//! is closed and removed when the session is dropped.
//!
//! The token is ephemeral: random per session, never stored or logged, and not
//! an install, device or account identifier.

use super::{Engine, Inner, lock, persist};
use crate::agents::McpServerSpec;
use hearth_core::fsguard::FsGuard;
use hearth_core::store::NewEvent;
use hearth_protocol::{AgentEvent, ThreadId, ToolKind, ToolStatus, TurnId};
use serde_json::{Value, json};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::{JoinHandle, JoinSet};

const MAX_REQUEST: u64 = 64 * 1024;
const SERVER_NAME: &str = "hearth";

struct Shared {
    thread: ThreadId,
    token: String,
    /// The assistant turn the agent is in, so a call lands in the transcript.
    turn: Mutex<Option<TurnId>>,
    inner: Weak<Inner>,
}

/// Removes `*.sock` files left in `<data>/mcp` by a run that did not end cleanly.
pub(super) fn remove_stale_sockets(data: &std::path::Path, home: &std::path::Path) {
    let guard = FsGuard::new([data.to_path_buf()], home.to_path_buf());
    let Ok(dir) = guard.try_check(&data.join("mcp")) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir.as_path()) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "sock") && guard.try_check(&path).is_ok() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(super) struct Bridge {
    path: PathBuf,
    task: JoinHandle<()>,
    shared: Arc<Shared>,
    pub(super) spec: McpServerSpec,
}

impl Bridge {
    /// Binds the socket and returns the helper command for the agent. `Ok(None)`
    /// when no helper is configured; `Err(reason)` when the socket cannot be
    /// made safely (the session then opens without it). Reasons carry no paths.
    pub(super) fn open(inner: &Arc<Inner>, thread: &ThreadId) -> Result<Option<Self>, String> {
        let Some((program, mut args)) = lock(&inner.mcp_helper).clone() else {
            return Ok(None);
        };
        let parent = inner
            .snapshot_parent
            .clone()
            .ok_or("Hearth has no data folder.")?;
        let guard = FsGuard::new([parent.clone()], inner.home.clone());
        let dir = guard
            .try_check(&parent)
            .map_err(|_| "the data folder is not allowed.")?
            .as_path()
            .join("mcp");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .and_then(|()| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)))
            .map_err(|_| "the socket folder cannot be created.")?;
        let name = uuid::Uuid::new_v4().simple().to_string();
        // Short: a Unix socket path is limited to about 100 bytes.
        let path = dir.join(format!("{}.sock", &name[..12]));
        let listener = UnixListener::bind(&path).map_err(|_| "the socket cannot be created.")?;
        let secured = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .is_ok()
            && guard.try_check(&path).is_ok();
        if !secured {
            let _ = std::fs::remove_file(&path);
            return Err("the socket cannot be made private.".into());
        }
        let token = uuid::Uuid::new_v4().simple().to_string();
        args.extend([
            "--socket".to_owned(),
            path.to_string_lossy().into_owned(),
            "--token".to_owned(),
            token.clone(),
        ]);
        let shared = Arc::new(Shared {
            thread: thread.clone(),
            token,
            turn: Mutex::new(None),
            inner: Arc::downgrade(inner),
        });
        let task = tokio::spawn(accept(listener, shared.clone()));
        Ok(Some(Self {
            path,
            task,
            shared,
            spec: McpServerSpec {
                name: SERVER_NAME.to_owned(),
                command: program.to_string_lossy().into_owned(),
                args,
            },
        }))
    }

    pub(super) fn set_turn(&self, turn: &TurnId) {
        *lock(&self.shared.turn) = Some(turn.clone());
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        // Aborting the accept task drops the listener and every open connection.
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

async fn accept(listener: UnixListener, shared: Arc<Shared>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { break };
                connections.spawn(serve(stream, shared.clone()));
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

async fn serve(stream: UnixStream, shared: Arc<Shared>) {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    if BufReader::new(read.take(MAX_REQUEST))
        .read_line(&mut line)
        .await
        .unwrap_or(0)
        == 0
    {
        return;
    }
    let request: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    let authorized = request
        .get("token")
        .and_then(Value::as_str)
        .is_some_and(|token| same(token, &shared.token));
    let reply = if authorized {
        let tool = request.get("tool").and_then(Value::as_str).unwrap_or("");
        let outcome = call(&shared, tool).await;
        record(&shared, tool, outcome.is_ok());
        match outcome {
            Ok(result) => json!({"ok": true, "result": result}),
            Err(message) => json!({"ok": false, "error": message}),
        }
    } else {
        json!({"ok": false, "error": "Not authorized."})
    };
    let _ = write.write_all(format!("{reply}\n").as_bytes()).await;
}

async fn call(shared: &Shared, tool: &str) -> Result<Value, String> {
    match tool {
        "thread_info" => thread_info(shared).await,
        // Implemented on top of this bridge.
        "handoff" => Err("Hand-off is not available yet.".into()),
        _ => Err("Unknown tool.".into()),
    }
}

async fn thread_info(shared: &Shared) -> Result<Value, String> {
    let inner = shared.inner.upgrade().ok_or("Hearth is shutting down.")?;
    let thread = lock(&inner.store)
        .get_thread(&shared.thread)
        .map_err(|e| e.to_string())?;
    let engine = Engine { inner };
    let files = engine.handoff_changes(&thread).await.map(|files| {
        files
            .into_iter()
            .map(|f| json!({"path": f.path, "status": f.status}))
            .collect::<Vec<_>>()
    });
    Ok(json!({
        "branch": thread.branch,
        "worktree_path": thread.worktree_path,
        "changed_files": files,
    }))
}

/// Tells the transcript the helper is missing for this session.
pub(super) fn report_unavailable(inner: &Inner, thread: &ThreadId, turn: &TurnId, reason: &str) {
    let events = vec![NewEvent {
        event: AgentEvent::Error {
            message: format!("Hearth's local tools are unavailable for this session: {reason}"),
        },
        raw: None,
    }];
    for payload in persist(inner, thread, turn, events) {
        inner.sink.emit(payload);
    }
}

/// Every call that gets past the token is written to the thread's transcript.
fn record(shared: &Shared, tool: &str, ok: bool) {
    let Some(inner) = shared.inner.upgrade() else {
        return;
    };
    let Some(turn) = lock(&shared.turn).clone() else {
        return;
    };
    let tool_call_id = uuid::Uuid::new_v4().to_string();
    let events = vec![
        NewEvent {
            event: AgentEvent::ToolStart {
                tool_call_id: tool_call_id.clone(),
                tool: format!("hearth.{tool}"),
                tool_kind: ToolKind::Other,
                title: format!("Hearth {}", tool.replace('_', " ")),
            },
            raw: None,
        },
        NewEvent {
            event: AgentEvent::ToolEnd {
                tool_call_id,
                status: if ok {
                    ToolStatus::Completed
                } else {
                    ToolStatus::Failed
                },
            },
            raw: None,
        },
    ];
    for payload in persist(&inner, &shared.thread, &turn, events) {
        inner.sink.emit(payload);
    }
}
