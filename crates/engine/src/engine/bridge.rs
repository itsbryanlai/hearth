//! The thread-scoped bridge for the local MCP helper (`hearth-mcp`).
//!
//! Each live agent session gets one Unix domain socket in Hearth's data dir
//! (`<data>/mcp/<random>.sock`, mode 0600, in a 0700 directory). The agent
//! launches the helper with the socket path as an argument and a one-time token in
//! its environment (`HEARTH_MCP_TOKEN`, never argv); the helper
//! forwards each tool call here as one JSON line `{token, tool, arguments}` and
//! gets one line back, `{"ok": true, "result": ...}` or
//! `{"ok": false, "error": "..."}`. There is no network listener. The socket
//! is closed and removed when the session is dropped.
//!
//! The token is ephemeral: random per session, never stored or logged, and not
//! an install, device or account identifier. It is kept off the helper's
//! command line, but a process of the same user can still read the helper's
//! process environment or connect to the 0600 socket, so the threads of one
//! user are not isolated from each other by the bridge. The token keeps the
//! socket from being usable by other users and by processes that only see argv.
//!
//! At most `MAX_CONNECTIONS` calls are served at once (more are refused with an
//! error), and a client has `READ_TIMEOUT` to send its request line.
//!
//! When the helper has answered the agent's `tools/list` it sends one line
//! `{token, "ready": true}`; the engine holds a session's first prompt (at most
//! two seconds) until then, because some agents register tools only after that.
//!
//! The `handoff` tool asks the user to confirm (Hearth's own approval on the
//! calling thread), then runs the task as a sub-thread of the same checkout and
//! returns the sub-thread's final message. Every call that passes the token is
//! logged in the calling thread's transcript (`tool.start`, `tool.output`,
//! `tool.end`). A call arriving outside a running turn is attached to the
//! thread's latest assistant turn if there is one; with none it is not logged,
//! and a hand-off is refused.

use super::{Engine, Inner, ThreadWork, lock, persist};
use crate::agents::McpServerSpec;
use crate::api::AgentStatus;
use hearth_core::fsguard::FsGuard;
use hearth_core::store::{NewEvent, NewThread, ThreadStatus, TurnRole};
use hearth_protocol::{
    AgentEvent, AgentId, ApprovalDecision, ApprovalId, ApprovalOption, ApprovalOptionKind,
    ApprovalRequest, StopReason, ThreadId, ToolKind, ToolStatus, TurnId, UserInput,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};

const MAX_REQUEST: u64 = 64 * 1024;
/// Calls served at the same time per session.
const MAX_CONNECTIONS: usize = 8;
/// How long a client has to send its request line.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Hand-off state of the engine.
#[derive(Default)]
pub(super) struct Handoffs {
    /// Approvals the user has not answered yet.
    pending: HashMap<ApprovalId, PendingHandoff>,
    /// Approvals that stopped waiting unanswered (cancelled, turn ended,
    /// caller gone); a late answer gets a clear error. Bounded.
    closed: HashSet<ApprovalId>,
    /// Threads with a hand-off in flight: one at a time per thread.
    active: HashSet<ThreadId>,
}

/// A hand-off the user has not answered yet.
struct PendingHandoff {
    running: Arc<super::RunningTurn>,
    thread: ThreadId,
    turn: TurnId,
    request: ApprovalRequest,
    answer: oneshot::Sender<ApprovalDecision>,
}

/// Whether the agent has fetched Hearth's tool list (the helper says so once).
#[derive(Default)]
pub(super) struct Ready {
    flag: std::sync::atomic::AtomicBool,
    notify: tokio::sync::Notify,
    /// The first prompt of a session waits at most once.
    waited: std::sync::atomic::AtomicBool,
}

/// How long after the ready line the first prompt still waits.
pub(super) const READY_SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

/// The longest the first prompt waits for the agent to have Hearth's tools.
pub(super) const READY_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

impl Ready {
    /// Holds the first prompt until the helper reported ready and `settle`
    /// more has passed (the agent registers the tools a moment after the
    /// helper answers), `bound` in all has passed, or `cancelled` fired.
    /// Later calls return at once.
    pub(super) async fn wait(
        &self,
        running: &super::RunningTurn,
        bound: std::time::Duration,
        settle: std::time::Duration,
    ) {
        use std::sync::atomic::Ordering::{AcqRel, Acquire};
        if self.waited.swap(true, AcqRel) {
            return;
        }
        let deadline = tokio::time::sleep(bound);
        tokio::pin!(deadline);
        loop {
            let ready = self.notify.notified();
            let cancelled = running.cancelled.notified();
            tokio::pin!(ready, cancelled);
            // Register before the checks, so a wake between check and await is kept.
            ready.as_mut().enable();
            cancelled.as_mut().enable();
            if running.cancel_requested.load(Acquire) {
                return;
            }
            if self.flag.load(Acquire) {
                tokio::select! {
                    () = tokio::time::sleep(settle) => {}
                    () = &mut cancelled => {}
                    () = &mut deadline => {}
                }
                return;
            }
            tokio::select! {
                () = &mut ready => {}
                () = &mut cancelled => {}
                () = &mut deadline => return,
            }
        }
    }
}

struct Shared {
    thread: ThreadId,
    token: String,
    ready: Arc<Ready>,
    /// The assistant turn the agent is in, so a call lands in the transcript.
    turn: Mutex<Option<TurnId>>,
    inner: Weak<Inner>,
}

/// The longest socket path macOS accepts (`sun_path` is 104 bytes with the NUL).
const MAX_SOCKET_PATH: usize = 103;

/// The user's private temp folder (not the shared `/tmp`).
fn user_temp_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        // `confstr(_CS_DARWIN_USER_TEMP_DIR)`: a per-user folder under /var/folders.
        unsafe extern "C" {
            fn confstr(name: i32, buf: *mut u8, len: usize) -> usize;
        }
        const CS_DARWIN_USER_TEMP_DIR: i32 = 65537;
        let mut buf = [0u8; 1024];
        // SAFETY: `buf` is valid for `buf.len()` writable bytes; confstr writes
        // at most that many, NUL-terminated, and returns the length it needs.
        let n = unsafe { confstr(CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr(), buf.len()) };
        if n > 1
            && n <= buf.len()
            && let Ok(text) = std::str::from_utf8(&buf[..n - 1])
        {
            return PathBuf::from(text);
        }
    }
    std::env::temp_dir()
}

/// Where sockets go when the data folder's path is too long for one.
pub(super) fn fallback_root() -> PathBuf {
    user_temp_dir().join("hearth-mcp")
}

/// One folder per data folder, so a sweep never touches another running Hearth.
pub(super) fn fallback_dir(data: &std::path::Path) -> PathBuf {
    let hash = data
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
        });
    fallback_root().join(format!("{hash:016x}"))
}

/// Creates `dir` (and parents) mode 0700; refuses a symlink in its place.
fn private_dir(dir: &std::path::Path) -> Result<(), &'static str> {
    // A planted link would send the chmod below (and the socket) elsewhere.
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("the socket folder is a link.");
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .and_then(|()| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)))
        .map_err(|_| "the socket folder cannot be created.")
}

/// Makes the fallback socket folder and returns it as a guard root, so every
/// access to a socket there goes through the file-access guard.
pub(super) fn fallback_guard_root() -> Option<PathBuf> {
    let root = fallback_root();
    private_dir(&root).ok()?;
    root.canonicalize().ok()
}

/// Removes `*.sock` and `*.mcp.json` files left by a run that did not end cleanly: in
/// `<data>/mcp` and in this data folder's fallback folder.
pub(super) fn remove_stale_sockets(data: &std::path::Path, home: &std::path::Path) {
    sweep(&data.join("mcp"), data, home);
    if let Ok(canonical) = data.canonicalize()
        && let Ok(root) = fallback_root().canonicalize()
    {
        sweep(&fallback_dir(&canonical), &root, home);
    }
}

/// Removes this data folder's fallback socket folder once it is empty (after
/// [`remove_stale_sockets`]). Only the folder Hearth would create: inside the
/// fallback root, never the root itself, never a link. A folder that still
/// holds anything is left.
pub(super) fn remove_fallback_dir(data: &std::path::Path, home: &std::path::Path) {
    let Ok(canonical) = data.canonicalize() else {
        return;
    };
    let Ok(root) = fallback_root().canonicalize() else {
        return;
    };
    let Some(name) = fallback_dir(&canonical).file_name().map(ToOwned::to_owned) else {
        return;
    };
    let dir = root.join(name);
    if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return;
    }
    let guard = FsGuard::new([root.clone()], home.to_path_buf());
    if let Ok(checked) = guard.try_check(&dir)
        && checked.as_path() != root
        && checked.as_path() == dir
    {
        let _ = std::fs::remove_dir(&dir);
    }
}

fn sweep(dir: &std::path::Path, root: &std::path::Path, home: &std::path::Path) {
    let guard = FsGuard::new([root.to_path_buf()], home.to_path_buf());
    let Ok(dir) = guard.try_check(dir) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir.as_path()) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let stale = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".sock") || n.ends_with(".mcp.json"));
        if stale && guard.try_check(&path).is_ok() {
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
        let data = guard
            .try_check(&parent)
            .map_err(|_| "the data folder is not allowed.")?
            .as_path()
            .to_path_buf();
        let name = uuid::Uuid::new_v4().simple().to_string();
        // Short: a Unix socket path is limited to about 100 bytes.
        let file = format!("{}.sock", &name[..12]);
        let mut dir = data.join("mcp");
        if dir.join(&file).as_os_str().len() > MAX_SOCKET_PATH {
            // Too long for a socket: use the user's private temp folder instead.
            dir = fallback_dir(&data);
        }
        private_dir(&dir)?;
        let dir = dir
            .canonicalize()
            .map_err(|_| "the socket folder cannot be created.")?;
        let path = dir.join(file);
        if path.as_os_str().len() > MAX_SOCKET_PATH {
            return Err("the socket path is too long.".into());
        }
        // The data folder, or the fallback folder the engine registered as a root.
        let guard = FsGuard::new([data, fallback_root()], inner.home.clone());
        // The config file sits next to the socket; its folder must pass the guard too.
        let config_path = path.with_extension("mcp.json");
        if config_path
            .parent()
            .is_none_or(|dir| guard.try_check(dir).is_err())
        {
            return Err("the config folder is not allowed.".into());
        }
        let listener = UnixListener::bind(&path).map_err(|_| "the socket cannot be created.")?;
        let secured = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .is_ok()
            && guard.try_check(&path).is_ok();
        if !secured {
            let _ = std::fs::remove_file(&path);
            return Err("the socket cannot be made private.".into());
        }
        let token = uuid::Uuid::new_v4().simple().to_string();
        // A name only this session's agent knows: another server the user
        // configured cannot pass for Hearth's tools. Random, never stored.
        let name = format!("hearth_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        args.extend(["--socket".to_owned(), path.to_string_lossy().into_owned()]);
        let env = vec![("HEARTH_MCP_TOKEN".to_owned(), token.clone())];
        let shared = Arc::new(Shared {
            thread: thread.clone(),
            token,
            ready: Arc::default(),
            turn: Mutex::new(None),
            inner: Arc::downgrade(inner),
        });
        let task = tokio::spawn(accept(listener, shared.clone()));
        Ok(Some(Self {
            path,
            task,
            shared,
            spec: McpServerSpec {
                name,
                command: program.to_string_lossy().into_owned(),
                args,
                env,
                config_path,
            },
        }))
    }

    pub(super) fn ready(&self) -> Arc<Ready> {
        self.shared.ready.clone()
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
        let _ = std::fs::remove_file(&self.spec.config_path);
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
    // What is left of the stream: the helper closing it means it gave up waiting.
    let mut read = reader.into_inner().into_inner();
    let request: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    let authorized = request
        .get("token")
        .and_then(Value::as_str)
        .is_some_and(|token| same(token, &shared.token));
    let reply = if authorized && request.get("ready").and_then(Value::as_bool) == Some(true) {
        shared
            .ready
            .flag
            .store(true, std::sync::atomic::Ordering::Release);
        shared.ready.notify.notify_waiters();
        json!({"ok": true})
    } else if authorized {
        let tool = request.get("tool").and_then(Value::as_str).unwrap_or("");
        let arguments = request.get("arguments").cloned().unwrap_or(Value::Null);
        let logged = log_start(&shared, tool, &arguments);
        // Dropping the call (the helper left) cancels a waiting hand-off and its sub-thread.
        let outcome = tokio::select! {
            outcome = call(&shared, tool, &arguments) => outcome,
            () = disconnected(&mut read) => {
                Err("The caller disconnected before the call finished.".into())
            }
        };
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

/// Resolves when the peer closes its end (or the read fails).
async fn disconnected(read: &mut tokio::net::unix::OwnedReadHalf) {
    let mut sink = [0u8; 256];
    // The helper sends one line and then nothing; bytes are ignored.
    while matches!(read.read(&mut sink).await, Ok(n) if n > 0) {}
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
    if thread.worktree_path.is_none() {
        // Working in the project folder: read the checkout itself, read-only.
        let (branch, files) = engine.checkout_state(&thread.id).await;
        return Ok(json!({
            "branch": branch,
            "worktree_path": Value::Null,
            "changed_files": files,
        }));
    }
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

/// Removes the pending approval however the call ends; one that ends
/// unanswered is remembered as closed.
struct PendingGuard<'a> {
    inner: &'a Inner,
    id: ApprovalId,
    answered: bool,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        let mut handoffs = lock(&self.inner.handoffs);
        handoffs.pending.remove(&self.id);
        if !self.answered {
            if handoffs.closed.len() >= 256 {
                handoffs.closed.clear();
            }
            handoffs.closed.insert(self.id.clone());
        }
    }
}

/// Marks the thread as having a hand-off in flight.
struct ActiveGuard<'a> {
    inner: &'a Inner,
    thread: ThreadId,
}

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        lock(&self.inner.handoffs).active.remove(&self.thread);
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
        let mut handoffs = lock(&self.inner.handoffs);
        const GONE: &str = "This hand-off is no longer waiting.";
        let Some(found) = handoffs.pending.get(approval) else {
            return handoffs.closed.contains(approval).then(|| Err(GONE.into()));
        };
        if found.thread != *thread {
            return Some(Err("unknown or already answered approval".into()));
        }
        if found.running.cancel_requested.load(Ordering::Acquire)
            || found.running.done.load(Ordering::Acquire)
        {
            // The turn is over; the call is about to give up. Start nothing.
            return Some(Err(GONE.into()));
        }
        if decision == ApprovalDecision::AllowForThread {
            return Some(Err("This approval can only be allowed once.".into()));
        }
        let found = handoffs.pending.remove(approval)?;
        drop(handoffs);
        let recorded = {
            let mut store = lock(&self.inner.store);
            store
                .record_approval(&found.turn, &found.request, decision)
                .and_then(|()| store.update_thread_status(thread, ThreadStatus::Running))
        };
        if let Err(error) = recorded {
            return Some(Err(error.into()));
        }
        // The call may have stopped waiting meanwhile; then nobody is listening.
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
    let registered = engine.registration(&target).map_err(|_| {
        let known: Vec<String> = inner
            .agents
            .iter()
            .map(|a| String::from(a.id.clone()))
            .collect();
        format!("Unknown target agent. Use one of: {}.", known.join(", "))
    })?;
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
    if !lock(&inner.handoffs).active.insert(shared.thread.clone()) {
        return Err("Another hand-off from this thread is already in progress.".into());
    }
    let _active = ActiveGuard {
        inner: &inner,
        thread: shared.thread.clone(),
    };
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
    let mut pending = PendingGuard {
        inner: &inner,
        id: id.clone(),
        answered: false,
    };
    lock(&inner.handoffs).pending.insert(
        id,
        PendingHandoff {
            running: running.clone(),
            thread: shared.thread.clone(),
            turn: turn.clone(),
            request: request.clone(),
            answer,
        },
    );
    let mut events = vec![NewEvent {
        event: AgentEvent::ApprovalRequest {
            request: request.clone(),
        },
        raw: None,
    }];
    let waiting =
        lock(&inner.store).update_thread_status(&shared.thread, ThreadStatus::AwaitingApproval);
    if let Err(error) = waiting {
        events.push(NewEvent {
            event: AgentEvent::Error {
                message: format!("Could not mark the thread as waiting for approval: {error}"),
            },
            raw: None,
        });
    }
    let payloads = persist(&inner, &shared.thread, &turn, events);
    for payload in payloads {
        inner.sink.emit(payload);
    }
    let decision = tokio::select! {
        // A cancel or an ended turn wins over an answer that arrives with it.
        biased;
        () = running.wait_cancelled() => None,
        () = running.wait_ended() => None,
        answer = answered => answer.ok(),
    };
    pending.answered = decision.is_some();
    drop(pending);
    let Some(decision) = decision else {
        let _ = lock(&inner.store).record_approval(&turn, &request, ApprovalDecision::Deny);
        return Err("The turn ended before the hand-off was answered.".into());
    };
    if decision == ApprovalDecision::Deny {
        return Err("The user declined the hand-off.".into());
    }

    // Same checkout, own transcript.
    let child = {
        let title = format!("Hand-off: {}", first_line(task));
        let mut store = lock(&inner.store);
        let inherited = store
            .latest_agent_session(&parent.id)
            .map_err(|e| e.to_string())?
            .filter(|s| s.agent == target)
            .map(|s| s.profile_id);
        let profile = super::profiles::resolve_preferred(
            &store,
            registered.adapter.profile_env().is_some(),
            &parent.project_id,
            &target,
            inherited,
        )
        .map_err(|e| e.0)?;
        let created = store
            .create_thread_with_profile(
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
                profile.as_deref(),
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
        () = running.wait_cancelled() => true,
        () = running.wait_ended() => true,
        () = child_turn.wait_ended() => false,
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

/// How long the checkout may take to answer before the fields are null.
const CHECKOUT_READ_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

impl Engine {
    /// Branch and uncommitted changes of a thread working in the project folder.
    /// Null for a field when the guard refuses the folder, Git fails or the read
    /// outlasts the limit (the child is killed when dropped).
    async fn checkout_state(
        &self,
        thread: &hearth_protocol::ThreadId,
    ) -> (Option<String>, Option<Vec<Value>>) {
        let Ok(cwd) = self.git_checkout(thread) else {
            return (None, None);
        };
        let home = self.inner.home.clone();
        let read = async {
            let run = |command: std::process::Command| async move {
                let mut command = tokio::process::Command::from(command);
                command
                    .kill_on_drop(true)
                    .stdin(std::process::Stdio::null());
                command.output().await.ok().filter(|o| o.status.success())
            };
            let branch = run(hearth_core::git::current_branch_command(&cwd, &home))
                .await
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|b| b.trim().to_owned())
                .filter(|b| !b.is_empty());
            let files = run(hearth_core::git::uncommitted_changes_command(&cwd, &home))
                .await
                .map(|o| {
                    hearth_core::git::parse_uncommitted_changes(&o.stdout)
                        .into_iter()
                        .map(|(status, path)| json!({"path": path, "status": status}))
                        .collect::<Vec<_>>()
                });
            (branch, files)
        };
        tokio::time::timeout(CHECKOUT_READ_LIMIT, read)
            .await
            .unwrap_or((None, None))
    }
}
