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
//! an install, device or account identifier. It guards only against other
//! users and accidental access: a process of the same user can read the
//! helper's command line, so the threads of one user are not isolated from
//! each other by the bridge.
//!
//! At most `MAX_CONNECTIONS` calls are served at once (more are refused with an
//! error), and a client has `READ_TIMEOUT` to send its request line.
//!
//! The `handoff` tool asks the user to confirm (Hearth's own approval on the
//! calling thread), then runs the task as a sub-thread of the same checkout and
//! returns the sub-thread's final message. Every call that passes the token is
//! logged in the calling thread's transcript (`tool.start`, `tool.output`,
//! `tool.end`). A call arriving outside a running turn is attached to the
//! thread's latest assistant turn if there is one; with none it is not logged,
//! and a hand-off is refused.

use super::{Engine, Inner, ThreadWork, lock, persist};
use crate::agents::{HEARTH_MCP_SERVER, McpServerSpec};
use crate::api::AgentStatus;
use hearth_core::fsguard::FsGuard;
use hearth_core::store::{NewEvent, NewThread, ThreadStatus, TurnRole};
use hearth_protocol::{
    AgentEvent, AgentId, ApprovalDecision, ApprovalId, ApprovalOption, ApprovalOptionKind,
    ApprovalRequest, StopReason, ThreadId, ToolKind, ToolStatus, TurnId, UserInput,
};
use serde_json::{Value, json};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};

const MAX_REQUEST: u64 = 64 * 1024;
const SERVER_NAME: &str = HEARTH_MCP_SERVER;
/// Calls served at the same time per session.
const MAX_CONNECTIONS: usize = 8;
/// How long a client has to send its request line.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// A hand-off the user has not answered yet.
pub(super) struct PendingHandoff {
    thread: ThreadId,
    turn: TurnId,
    request: ApprovalRequest,
    answer: oneshot::Sender<ApprovalDecision>,
}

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
        // A planted link would send the chmod below (and the socket) elsewhere.
        if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err("the socket folder is a link.".into());
        }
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
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { break };
                match slots.clone().try_acquire_owned() {
                    Ok(slot) => {
                        let shared = shared.clone();
                        connections.spawn(async move {
                            serve(stream, shared).await;
                            drop(slot);
                        });
                    }
                    Err(_) => {
                        connections.spawn(refuse(stream));
                    }
                }
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

async fn refuse(stream: UnixStream) {
    let (_, mut write) = stream.into_split();
    let reply = json!({"ok": false, "error": "Too many calls at once. Try again."});
    let _ = write.write_all(format!("{reply}\n").as_bytes()).await;
}

async fn serve(stream: UnixStream, shared: Arc<Shared>) {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    let mut reader = BufReader::new(read.take(MAX_REQUEST));
    let read_line = reader.read_line(&mut line);
    // A client that connects and says nothing must not hold a slot.
    if !matches!(
        tokio::time::timeout(READ_TIMEOUT, read_line).await,
        Ok(Ok(n)) if n > 0
    ) {
        return;
    }
    let request: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    let authorized = request
        .get("token")
        .and_then(Value::as_str)
        .is_some_and(|token| same(token, &shared.token));
    let reply = if authorized {
        let tool = request.get("tool").and_then(Value::as_str).unwrap_or("");
        let arguments = request.get("arguments").cloned().unwrap_or(Value::Null);
        let logged = log_start(&shared, tool, &arguments);
        let outcome = call(&shared, tool, &arguments).await;
        log_end(&shared, logged, &outcome);
        match outcome {
            Ok(result) => json!({"ok": true, "result": result}),
            Err(message) => json!({"ok": false, "error": message}),
        }
    } else {
        json!({"ok": false, "error": "Not authorized."})
    };
    let _ = write.write_all(format!("{reply}\n").as_bytes()).await;
}

async fn call(shared: &Shared, tool: &str, arguments: &Value) -> Result<Value, String> {
    match tool {
        "thread_info" => thread_info(shared).await,
        "handoff" => handoff(shared, arguments).await,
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

/// A logged call: where its events go.
struct Logged {
    turn: TurnId,
    tool_call_id: String,
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(80)
        .collect()
}

fn argument<'a>(arguments: &'a Value, key: &str) -> &'a str {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map_or("", str::trim)
}

fn title_of(tool: &str, arguments: &Value) -> String {
    match tool {
        "handoff" => format!(
            "Hearth hand-off to {}: {}",
            argument(arguments, "target_agent"),
            first_line(argument(arguments, "task"))
        ),
        _ => format!("Hearth {}", tool.replace('_', " ")),
    }
}

/// Every call that gets past the token is written to the thread's transcript.
fn log_start(shared: &Shared, tool: &str, arguments: &Value) -> Option<Logged> {
    let inner = shared.inner.upgrade()?;
    let turn = lock(&shared.turn).clone()?;
    let tool_call_id = uuid::Uuid::new_v4().to_string();
    let events = vec![NewEvent {
        event: AgentEvent::ToolStart {
            tool_call_id: tool_call_id.clone(),
            tool: format!("hearth.{tool}"),
            tool_kind: ToolKind::Other,
            title: title_of(tool, arguments),
        },
        raw: None,
    }];
    for payload in persist(&inner, &shared.thread, &turn, events) {
        inner.sink.emit(payload);
    }
    Some(Logged { turn, tool_call_id })
}

fn log_end(shared: &Shared, logged: Option<Logged>, outcome: &Result<Value, String>) {
    let (Some(inner), Some(Logged { turn, tool_call_id })) = (shared.inner.upgrade(), logged)
    else {
        return;
    };
    let text = match outcome {
        Ok(Value::String(text)) => text.clone(),
        Ok(other) => other.to_string(),
        Err(message) => message.clone(),
    };
    let events = vec![
        NewEvent {
            event: AgentEvent::ToolOutput {
                tool_call_id: tool_call_id.clone(),
                text,
            },
            raw: None,
        },
        NewEvent {
            event: AgentEvent::ToolEnd {
                tool_call_id,
                status: if outcome.is_ok() {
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

/// Cancels the sub-thread's turn if the call is dropped (the session closed)
/// before the sub-thread finished.
struct ChildGuard {
    engine: Engine,
    child: ThreadId,
    armed: bool,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.armed
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let (engine, child) = (self.engine.clone(), self.child.clone());
            runtime.spawn(async move {
                let _ = engine.cancel_turn(&child).await;
            });
        }
    }
}

/// Removes the pending approval however the call ends.
struct PendingGuard<'a> {
    inner: &'a Inner,
    id: ApprovalId,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        lock(&self.inner.handoffs).remove(&self.id);
    }
}

impl Engine {
    /// Answers a hand-off approval. `None`: the id is not a hand-off one.
    pub(super) fn answer_handoff(
        &self,
        thread: &ThreadId,
        approval: &ApprovalId,
        decision: ApprovalDecision,
    ) -> Option<Result<(), super::EngineError>> {
        let mut pending = lock(&self.inner.handoffs);
        let found = pending.get(approval)?;
        if found.thread != *thread {
            return Some(Err("unknown or already answered approval".into()));
        }
        if decision == ApprovalDecision::AllowForThread {
            return Some(Err("This approval can only be allowed once.".into()));
        }
        let found = pending.remove(approval)?;
        drop(pending);
        let recorded = {
            let mut store = lock(&self.inner.store);
            store
                .record_approval(&found.turn, &found.request, decision)
                .and_then(|()| store.update_thread_status(thread, ThreadStatus::Running))
        };
        if let Err(error) = recorded {
            return Some(Err(error.into()));
        }
        // The call may have been cancelled meanwhile; then nobody is listening.
        let _ = found.answer.send(decision);
        Some(Ok(()))
    }
}

/// The agent-initiated hand-off: validate, ask the user once, run the task as
/// a sub-thread in the same checkout and return its final message.
async fn handoff(shared: &Shared, arguments: &Value) -> Result<Value, String> {
    let inner = shared.inner.upgrade().ok_or("Hearth is shutting down.")?;
    let engine = Engine {
        inner: inner.clone(),
    };
    let task = argument(arguments, "task");
    if task.is_empty() {
        return Err("A task is required.".into());
    }
    let notes = argument(arguments, "context_notes");
    let target = AgentId::from(argument(arguments, "target_agent").to_owned());
    let registered = engine
        .registration(&target)
        .map_err(|_| "Unknown target agent. Use \"claude-code\" or \"qwen-code\".")?;
    if !matches!(registered.adapter.availability().await, AgentStatus::Ready) {
        return Err(format!("{} is not available.", registered.label));
    }
    let label = registered.label;

    let running = match lock(&inner.work).get(&shared.thread) {
        Some(ThreadWork::Turn(running)) => running.clone(),
        _ => return Err("A hand-off can only be requested while the thread's turn runs.".into()),
    };
    let turn = lock(&shared.turn)
        .clone()
        .ok_or("A hand-off can only be requested while the thread's turn runs.")?;
    let (parent, caller) = {
        let store = lock(&inner.store);
        let parent = store
            .get_thread(&shared.thread)
            .map_err(|e| e.to_string())?;
        let caller = store
            .latest_agent_session(&shared.thread)
            .map_err(|e| e.to_string())?
            .map(|s| s.agent);
        (parent, caller)
    };
    let caller_label = caller
        .and_then(|agent| engine.registration(&agent).ok().map(|r| r.label))
        .unwrap_or("the calling agent");

    // The one approval gate: Hearth's, on the calling thread.
    let id = ApprovalId(uuid::Uuid::new_v4().to_string());
    let request = ApprovalRequest {
        id: id.clone(),
        tool: "hearth.handoff".into(),
        title: format!("Hand off to {label}"),
        detail: if notes.is_empty() {
            task.to_owned()
        } else {
            format!("{task}\n\nContext notes:\n{notes}")
        },
        options: vec![
            ApprovalOption {
                option_id: "allow".into(),
                label: "Allow once".into(),
                kind: ApprovalOptionKind::AllowOnce,
            },
            ApprovalOption {
                option_id: "deny".into(),
                label: "Deny".into(),
                kind: ApprovalOptionKind::RejectOnce,
            },
        ],
    };
    let (answer, answered) = oneshot::channel();
    let pending = PendingGuard {
        inner: &inner,
        id: id.clone(),
    };
    lock(&inner.handoffs).insert(
        id,
        PendingHandoff {
            thread: shared.thread.clone(),
            turn: turn.clone(),
            request: request.clone(),
            answer,
        },
    );
    let payloads = persist(
        &inner,
        &shared.thread,
        &turn,
        vec![NewEvent {
            event: AgentEvent::ApprovalRequest {
                request: request.clone(),
            },
            raw: None,
        }],
    );
    let _ = lock(&inner.store).update_thread_status(&shared.thread, ThreadStatus::AwaitingApproval);
    for payload in payloads {
        inner.sink.emit(payload);
    }
    let decision = tokio::select! {
        biased;
        answer = answered => answer.ok(),
        () = running.wait_cancelled() => None,
    };
    drop(pending);
    let Some(decision) = decision else {
        let _ = lock(&inner.store).record_approval(&turn, &request, ApprovalDecision::Deny);
        return Err("The turn was cancelled before the hand-off was answered.".into());
    };
    if decision == ApprovalDecision::Deny {
        return Err("The user declined the hand-off.".into());
    }

    // Same checkout, own transcript.
    let child = {
        let title = format!("Hand-off: {}", first_line(task));
        let mut store = lock(&inner.store);
        let created = store
            .create_thread_with_session(
                &parent.project_id,
                NewThread {
                    title: &title,
                    cwd: &parent.cwd,
                    worktree_path: parent.worktree_path.as_deref(),
                    worktree_parent: parent.worktree_parent.as_deref(),
                    branch: parent.branch.as_deref(),
                    base_ref: parent.base_ref.as_deref(),
                    parent_thread_id: Some(&parent.id.0),
                },
                &target,
            )
            .map_err(|e| e.to_string())?;
        created.id
    };
    let message = if notes.is_empty() {
        task.to_owned()
    } else {
        format!("{task}\n\nContext from {caller_label}:\n{notes}")
    };
    let mut guard = ChildGuard {
        engine: engine.clone(),
        child: child.clone(),
        armed: true,
    };
    let (_, child_turn) = engine
        .send_tracked(&child, UserInput::Text { text: message })
        .await
        .map_err(|e| e.to_string())?;
    let cancelled = tokio::select! {
        biased;
        () = child_turn.wait_ended() => false,
        () = running.wait_cancelled() => true,
    };
    if cancelled {
        let _ = engine.cancel_turn(&child).await;
        child_turn.wait_ended().await;
        guard.armed = false;
        return Err("The turn was cancelled; the hand-off was stopped.".into());
    }
    guard.armed = false;
    final_message(&inner, &child)
}

/// The sub-thread's last assistant message, or why it has none.
fn final_message(inner: &Inner, child: &ThreadId) -> Result<Value, String> {
    let loaded = lock(&inner.store)
        .load_thread(child)
        .map_err(|e| e.to_string())?;
    let turn = loaded
        .turns
        .iter()
        .rev()
        .find(|t| t.turn.role == TurnRole::Assistant)
        .ok_or("The sub-thread produced no reply.")?;
    let mut text = String::new();
    let mut error = None;
    let mut stop = None;
    for stored in &turn.events {
        match &stored.event {
            AgentEvent::TextDelta { text: delta } => text.push_str(delta),
            AgentEvent::Error { message } => error = Some(message.clone()),
            AgentEvent::TurnEnd { stop_reason } => stop = Some(*stop_reason),
            _ => {}
        }
    }
    if let Some(message) = error {
        return Err(format!("The sub-thread failed: {message}"));
    }
    if stop == Some(StopReason::Cancelled) {
        return Err("The sub-thread was cancelled.".into());
    }
    Ok(Value::String(text))
}
