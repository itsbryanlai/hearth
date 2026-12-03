//! The engine against the replay stub (`qwen-replay`) and a real store.

use hearth_adapter_qwen::SpawnConfig;
use hearth_engine::AgentStatus;
use hearth_engine::agents::claude::ClaudeAdapter;
use hearth_engine::agents::qwen::{AgentLauncher, QwenAdapter};
use hearth_engine::agents::{
    AgentAdapter, AgentFuture, AgentItem, AgentSession, AgentStream, McpServerSpec, OpenSession,
    Registration, StreamItem,
};
use hearth_engine::{
    DeleteBranchOutcome, Engine, EngineConfig, EventSink, RemoveWorktreeOutcome, ThreadEventPayload,
};
use hearth_protocol::{
    AgentEvent, AgentId, ApprovalDecision, ApprovalId, ApprovalRequest, StopReason, ThreadId,
    UserInput,
};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, mpsc};

/// `qwen-replay` sits in the target profile directory, some levels above the
/// test binary; build it if it is not there.
fn replay_bin(name: &str, package: &str) -> PathBuf {
    let find = || {
        let exe = std::env::current_exe().unwrap();
        exe.ancestors().map(|d| d.join(name)).find(|p| p.is_file())
    };
    if let Some(bin) = find() {
        return bin;
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let ok = std::process::Command::new(cargo)
        .args(["build", "--offline", "-p", package, "--bin", name])
        .status()
        .unwrap()
        .success();
    assert!(ok, "could not build {name}");
    find().unwrap_or_else(|| panic!("{name} is not built"))
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/qwen")
        .join(name)
}

struct ReplayLauncher(PathBuf);

impl AgentLauncher for ReplayLauncher {
    fn spawn_config(&self, cwd: &Path, _passthrough: &[String]) -> Result<SpawnConfig, String> {
        let mut c =
            SpawnConfig::qwen_defaults(replay_bin("qwen-replay", "hearth-adapter-qwen"), cwd);
        c.args = vec![self.0.to_string_lossy().into_owned()];
        Ok(c)
    }
}

struct RecordingLauncher {
    fixture: PathBuf,
    cwd: Arc<std::sync::Mutex<Vec<PathBuf>>>,
}

impl AgentLauncher for RecordingLauncher {
    fn spawn_config(&self, cwd: &Path, passthrough: &[String]) -> Result<SpawnConfig, String> {
        self.cwd.lock().unwrap().push(cwd.to_path_buf());
        ReplayLauncher(self.fixture.clone()).spawn_config(cwd, passthrough)
    }
}

struct ChannelSink(mpsc::UnboundedSender<ThreadEventPayload>);

impl EventSink for ChannelSink {
    fn emit(&self, payload: ThreadEventPayload) {
        let _ = self.0.send(payload);
    }
}

struct World {
    _tmp: tempfile::TempDir,
    db: PathBuf,
    home: PathBuf,
    project: PathBuf,
}

fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let (home, project) = (base.join("home"), base.join("project"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    World {
        db: base.join("hearth.db"),
        home,
        project,
        _tmp: tmp,
    }
}

fn engine(
    w: &World,
    fixture_path: PathBuf,
) -> (Engine, mpsc::UnboundedReceiver<ThreadEventPayload>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![Registration {
                id: AgentId::QwenCode,
                label: "Qwen Code",
                adapter: Arc::new(QwenAdapter(Arc::new(ReplayLauncher(fixture_path)))),
            }],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    (engine, rx)
}

fn say(t: &str) -> UserInput {
    UserInput::Text { text: t.into() }
}

async fn thread_of(engine: &Engine, w: &World) -> ThreadId {
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    engine
        .create_thread(&project.id, AgentId::QwenCode)
        .await
        .unwrap()
        .id
}

/// Events up to and including the first one `stop` accepts.
async fn until(
    rx: &mut mpsc::UnboundedReceiver<ThreadEventPayload>,
    stop: impl Fn(&AgentEvent) -> bool,
) -> Vec<ThreadEventPayload> {
    let mut seen = Vec::new();
    loop {
        let p = tokio::time::timeout(Duration::from_secs(30), rx.recv())
            .await
            .expect("timed out waiting for an event")
            .expect("sink closed");
        let done = stop(&p.event);
        seen.push(p);
        if done {
            return seen;
        }
    }
}

fn is_end(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::TurnEnd { .. })
}

fn is_approval(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::ApprovalRequest { .. })
}

// Fails if events are emitted out of order or with a repeated/skipped seq, are
// not persisted exactly as emitted, or the user's message is not stored.
#[tokio::test]
async fn send_streams_in_order_and_persists_what_it_emitted() {
    let w = world();
    let (engine, mut rx) = engine(&w, fixture("acp-approval-allowed.jsonl"));
    let thread = thread_of(&engine, &w).await;
    engine.send_message(&thread, say("go")).await.unwrap();
    let approval = until(&mut rx, is_approval).await;
    let AgentEvent::ApprovalRequest { request } = &approval.last().unwrap().event else {
        unreachable!()
    };
    engine
        .answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    let mut emitted = approval;
    emitted.extend(until(&mut rx, is_end).await);

    let seqs: Vec<u64> = emitted.iter().map(|p| p.seq).collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    let snap = engine.load_thread(&thread).unwrap();
    assert_eq!(snap.last_seq, seqs.len() as u64);
    assert_eq!(snap.turns.len(), 1);
    assert_eq!(snap.turns[0].input, say("go"));
    let stored: Vec<&AgentEvent> = snap.turns[0].events.iter().collect();
    let live: Vec<&AgentEvent> = emitted.iter().map(|p| &p.event).collect();
    assert_eq!(stored, live);
    assert_eq!(snap.thread.title, "go");
}

// Fails if "allow for this thread" does not answer the next identical request
// by itself (the turn would then wait for an answer forever).
#[tokio::test]
async fn allow_for_thread_answers_the_next_identical_request() {
    let w = world();
    let source = std::fs::read_to_string(fixture("acp-approval-allowed.jsonl")).unwrap();
    let lines: Vec<&str> = source.lines().collect();
    // initialize, session/new, then the prompt segment twice.
    let doubled: Vec<&str> = lines.iter().chain(lines[2..].iter()).copied().collect();
    let path = w.project.parent().unwrap().join("twice.jsonl");
    std::fs::write(&path, doubled.join("\n")).unwrap();
    let (engine, mut rx) = engine(&w, path);
    let thread = thread_of(&engine, &w).await;

    engine.send_message(&thread, say("one")).await.unwrap();
    let seen = until(&mut rx, is_approval).await;
    let AgentEvent::ApprovalRequest { request } = &seen.last().unwrap().event else {
        unreachable!()
    };
    engine
        .answer_approval(&thread, &request.id, ApprovalDecision::AllowForThread)
        .await
        .unwrap();
    until(&mut rx, is_end).await;

    engine.send_message(&thread, say("two")).await.unwrap();
    let second = until(&mut rx, is_end).await;
    let shown = second
        .iter()
        .find_map(|p| match &p.event {
            AgentEvent::ApprovalRequest { request } => Some(request.title.clone()),
            _ => None,
        })
        .expect("the second request is still shown");
    assert!(shown.ends_with("(allowed for this thread)"), "{shown}");
}

// Fails if cancel does not end the turn as cancelled, or the end is not stored.
#[tokio::test]
async fn cancel_ends_the_turn_cancelled_and_persists_it() {
    let w = world();
    let (engine, mut rx) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&engine, &w).await;
    engine.send_message(&thread, say("count")).await.unwrap();
    engine.cancel_turn(&thread).await.unwrap();
    let seen = until(&mut rx, is_end).await;
    assert!(matches!(
        seen.last().unwrap().event,
        AgentEvent::TurnEnd {
            stop_reason: StopReason::Cancelled
        }
    ));
    let snap = engine.load_thread(&thread).unwrap();
    assert!(matches!(
        snap.turns[0].events.last(),
        Some(AgentEvent::TurnEnd {
            stop_reason: StopReason::Cancelled
        })
    ));
}

/// A fixture of `chunks` answer chunks, then a turn end of `stop_reason`
/// (the stub waits for `session/cancel` before a `cancelled` one).
fn long_answer_fixture(w: &World, chunks: usize, stop_reason: &str) -> PathBuf {
    let base = std::fs::read_to_string(fixture("acp-cancel.jsonl")).unwrap();
    let mut out: Vec<String> = base.lines().take(2).map(str::to_owned).collect();
    let sid = "fff0a4aa-ad95-475a-98f5-729ea9c8c498";
    for i in 0..chunks {
        out.push(format!(
            r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{sid}","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"{i}\n"}}}}}}}}"#
        ));
    }
    out.push(format!(
        r#"{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"{stop_reason}"}}}}"#
    ));
    let path = w.home.join(format!("long-{stop_reason}.jsonl"));
    std::fs::write(&path, out.join("\n")).unwrap();
    path
}

// Fails if Stop, pressed while a long answer is still being streamed and
// saved, does not end the turn as cancelled.
#[tokio::test]
async fn cancel_during_a_long_stream_ends_the_turn_cancelled() {
    let w = world();
    let (engine, mut rx) = engine(&w, long_answer_fixture(&w, 3000, "cancelled"));
    let thread = thread_of(&engine, &w).await;
    engine.send_message(&thread, say("count")).await.unwrap();
    until(&mut rx, |e| matches!(e, AgentEvent::TextDelta { .. })).await;
    engine.cancel_turn(&thread).await.unwrap();
    let seen = until(&mut rx, is_end).await;
    assert!(matches!(
        seen.last().unwrap().event,
        AgentEvent::TurnEnd {
            stop_reason: StopReason::Cancelled
        }
    ));
}

// Fails if an agent that ignores `session/cancel` leaves the turn running
// forever instead of the engine ending it as cancelled.
#[tokio::test]
async fn a_cancelled_turn_the_agent_never_ends_is_ended_by_the_engine() {
    let w = world();
    let (engine, mut rx) = engine(&w, long_answer_fixture(&w, 5, "hang"));
    engine.set_cancel_grace(Duration::from_millis(50));
    let thread = thread_of(&engine, &w).await;
    engine.send_message(&thread, say("count")).await.unwrap();
    until(&mut rx, |e| matches!(e, AgentEvent::TextDelta { .. })).await;
    engine.cancel_turn(&thread).await.unwrap();
    let seen = until(&mut rx, is_end).await;
    assert!(matches!(
        seen.last().unwrap().event,
        AgentEvent::TurnEnd {
            stop_reason: StopReason::Cancelled
        }
    ));
    let snap = engine.load_thread(&thread).unwrap();
    assert!(matches!(
        snap.turns[0].events.last(),
        Some(AgentEvent::TurnEnd {
            stop_reason: StopReason::Cancelled
        })
    ));
}

// Fails if the model the agent reports for the session is not what the thread
// shows once a message was sent (a new thread starts with none).
#[tokio::test]
async fn send_returns_the_thread_with_the_agents_current_model() {
    let w = world();
    let (engine, _rx) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&engine, &w).await;
    let summary = engine.send_message(&thread, say("count")).await.unwrap();
    assert_eq!(summary.model, "qwen3.8-flash(openai)");
    assert_eq!(
        engine.load_thread(&thread).unwrap().thread.model,
        summary.model
    );
}

// Fails if a reopened thread loses the user's message or events, or its
// numbering restarts (the UI would then drop or duplicate live events).
#[tokio::test]
async fn reopening_the_database_restores_the_thread_and_keeps_numbering() {
    let w = world();
    let (first, mut rx) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&first, &w).await;
    first.send_message(&thread, say("count")).await.unwrap();
    first.cancel_turn(&thread).await.unwrap();
    let emitted = until(&mut rx, is_end).await;
    let before = first.load_thread(&thread).unwrap();
    drop(first);

    let (second, _rx) = engine(&w, fixture("acp-cancel.jsonl"));
    let after = second.load_thread(&thread).unwrap();
    assert_eq!(after, before);
    assert_eq!(after.turns[0].input, say("count"));
    assert_eq!(after.last_seq, emitted.last().unwrap().seq);
    assert_eq!(second.list_projects().unwrap().len(), 1);
    assert_eq!(
        second.list_threads(&after.thread.project_id).unwrap().len(),
        1
    );
}

// Fails if a folder under a protected home location can become a project.
#[tokio::test]
async fn add_project_refuses_a_protected_folder() {
    let w = world();
    let (engine, _rx) = engine(&w, fixture("acp-cancel.jsonl"));
    let secret = w.home.join(".ssh");
    std::fs::create_dir_all(&secret).unwrap();
    let err = engine.add_project(secret.to_str().unwrap()).unwrap_err();
    assert!(err.0.contains("protected"), "{err}");
    assert!(engine.list_projects().unwrap().is_empty());
}

// Fails if a missing path is reported with the raw io text instead of "No folder at".
#[tokio::test]
async fn add_project_refuses_a_missing_path_in_plain_words() {
    let w = world();
    let (engine, _rx) = engine(&w, fixture("acp-cancel.jsonl"));
    let missing = w.home.join("nope");
    let err = engine.add_project(missing.to_str().unwrap()).unwrap_err();
    assert_eq!(err.0, format!("No folder at {}.", missing.display()));
}

// Fails if a leading ~ is taken literally instead of meaning the configured home.
#[tokio::test]
async fn add_project_expands_a_leading_tilde_to_the_configured_home() {
    let w = world();
    let (engine, _rx) = engine(&w, fixture("acp-cancel.jsonl"));
    let dir = w.home.join("site");
    std::fs::create_dir_all(&dir).unwrap();
    let project = engine.add_project("~/site").unwrap();
    assert_eq!(
        std::path::Path::new(&project.path),
        dir.canonicalize().unwrap()
    );
    let missing = engine.add_project("~/nope").unwrap_err();
    assert_eq!(missing.0, "No folder at ~/nope.");
}

// Fails if a turn cut off by quitting stays open after reopening (the UI would
// refuse new messages), or if sending again does not work.
#[tokio::test]
async fn reopening_after_a_turn_left_mid_approval_ends_it_and_allows_sending() {
    let w = world();
    let (first, mut rx) = engine(&w, fixture("acp-approval-allowed.jsonl"));
    let thread = thread_of(&first, &w).await;
    first.send_message(&thread, say("go")).await.unwrap();
    let seen = until(&mut rx, is_approval).await;
    let AgentEvent::ApprovalRequest { request } = &seen.last().unwrap().event else {
        unreachable!()
    };
    let stale = request.id.clone();
    drop(first);

    let (second, mut rx) = engine(&w, fixture("acp-approval-allowed.jsonl"));
    let snap = second.load_thread(&thread).unwrap();
    let events = &snap.turns[0].events;
    assert!(matches!(
        &events[events.len() - 2],
        AgentEvent::Error { message } if message == "Hearth closed during this turn"
    ));
    assert!(matches!(
        events.last(),
        Some(AgentEvent::TurnEnd {
            stop_reason: StopReason::Cancelled
        })
    ));
    assert!(
        second
            .answer_approval(&thread, &stale, ApprovalDecision::AllowOnce)
            .await
            .is_err()
    );
    second.send_message(&thread, say("again")).await.unwrap();
    let next = until(&mut rx, is_approval).await;
    assert_eq!(next[0].seq, snap.last_seq + 1);
}

/// One line per agent spawn: the `CLAUDE_CONFIG_DIR` it was given, or `UNSET`.
fn config_dir_log(w: &World) -> PathBuf {
    w.home.join("claude-config-dir.log")
}

fn claude_adapter(
    w: &World,
    scenario: &str,
    fixture: &Path,
    expected_resume: Option<&str>,
) -> ClaudeAdapter {
    let replay = replay_bin("claude-replay", "hearth-adapter-claude");
    let script = w.home.join("claude");
    let check_resume = expected_resume
        .map(|id| format!("export REPLAY_RESUME='{id}'"))
        .unwrap_or_default();
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
test "$DISABLE_TELEMETRY:$DO_NOT_TRACK:$CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC" = 1:1:1 || exit 1
test "$1" = --version || printf '%s\n' "${{CLAUDE_CONFIG_DIR-UNSET}}" >> '{}'
export REPLAY_VERSION=2.1.328 REPLAY_SCENARIO='{scenario}' REPLAY_FIXTURE='{}'
{check_resume}
exec '{}' "$@"
"#,
            config_dir_log(w).display(),
            fixture.display(),
            replay.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    ClaudeAdapter::new(w.home.clone(), None, Some(script))
}

fn engine_with_claude(
    w: &World,
    adapter: Arc<dyn AgentAdapter>,
) -> (Engine, mpsc::UnboundedReceiver<ThreadEventPayload>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![Registration {
                id: AgentId::ClaudeCode,
                label: "Claude Code",
                adapter,
            }],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    (engine, rx)
}

fn claude_engine(
    w: &World,
    scenario: &str,
    fixture: &Path,
    expected_resume: Option<&str>,
) -> (Engine, mpsc::UnboundedReceiver<ThreadEventPayload>) {
    engine_with_claude(
        w,
        Arc::new(claude_adapter(w, scenario, fixture, expected_resume)),
    )
}

struct GatedClaude {
    adapter: ClaudeAdapter,
    entered: Notify,
    release: Notify,
}

impl AgentAdapter for GatedClaude {
    fn availability(&self) -> AgentFuture<'_, AgentStatus> {
        self.adapter.availability()
    }

    fn open_session<'a>(
        &'a self,
        cwd: &'a Path,
        resume_id: Option<&'a str>,
        passthrough: &'a [String],
        mcp: Option<&'a McpServerSpec>,
        profile_dir: Option<&'a Path>,
    ) -> AgentFuture<'a, Result<OpenSession, String>> {
        Box::pin(async move {
            self.entered.notify_one();
            self.release.notified().await;
            self.adapter
                .open_session(cwd, resume_id, passthrough, mcp, profile_dir)
                .await
        })
    }
}

// Fails if Stop during initial session launch submits the cancelled prompt or cancels the next one.
#[tokio::test]
async fn cancelling_during_startup_does_not_submit_or_cancel_the_next_turn() {
    let w = world();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude/simple.jsonl");
    let gated = Arc::new(GatedClaude {
        adapter: claude_adapter(&w, "simple", &fixture, None),
        entered: Notify::new(),
        release: Notify::new(),
    });
    let (engine, mut rx) = engine_with_claude(&w, gated.clone());
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread(&project.id, AgentId::ClaudeCode)
        .await
        .unwrap()
        .id;
    let sending = tokio::spawn({
        let engine = engine.clone();
        let thread = thread.clone();
        async move {
            engine
                .send_message(&thread, say("Must not reach replay"))
                .await
        }
    });
    gated.entered.notified().await;
    engine.cancel_turn(&thread).await.unwrap();
    gated.release.notify_one();
    sending.await.unwrap().unwrap();
    let first = until(&mut rx, is_end).await;
    assert_eq!(first.len(), 1);
    assert!(matches!(
        first[0].event,
        AgentEvent::TurnEnd {
            stop_reason: StopReason::Cancelled
        }
    ));

    engine.send_message(&thread, say("Replay")).await.unwrap();
    let next = until(&mut rx, is_end).await;
    assert!(
        next.iter()
            .any(|payload| matches!(payload.event, AgentEvent::TextDelta { .. }))
    );
    assert!(matches!(
        next.last().unwrap().event,
        AgentEvent::TurnEnd {
            stop_reason: StopReason::EndTurn
        }
    ));
    assert_eq!(engine.load_thread(&thread).unwrap().turns.len(), 2);
}

// Fails if Claude cannot stream, replay an approval once, persist its native resume ID, or cancel after reopening.
#[tokio::test]
async fn claude_thread_streams_approvals_and_resumes_for_cancellation() {
    let w = world();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude");
    let approval_path = fixtures.join("approval-allowed.jsonl");
    let (first, mut rx) = claude_engine(&w, "allow", &approval_path, None);
    assert!(matches!(
        first.list_agents().await[0].status,
        AgentStatus::Ready
    ));
    let project = first.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = first
        .create_thread(&project.id, AgentId::ClaudeCode)
        .await
        .unwrap()
        .id;

    first.send_message(&thread, say("Replay")).await.unwrap();
    let before = until(&mut rx, is_approval).await;
    assert!(
        before
            .iter()
            .any(|event| event.model.as_deref() == Some("claude-haiku-5-5"))
    );
    let AgentEvent::ApprovalRequest { request } = &before.last().unwrap().event else {
        unreachable!()
    };
    assert!(
        first
            .answer_approval(&thread, &request.id, ApprovalDecision::AllowForThread)
            .await
            .is_err()
    );
    first
        .answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    let after = until(&mut rx, is_end).await;
    assert!(
        after
            .iter()
            .any(|event| matches!(event.event, AgentEvent::TextDelta { .. }))
    );
    drop(first);

    let approval_init: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(approval_path)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let session_id = approval_init["session_id"].as_str().unwrap();
    let (reopened, mut rx) = claude_engine(
        &w,
        "interrupt",
        &fixtures.join("interrupt.jsonl"),
        Some(session_id),
    );
    let snapshot = reopened.load_thread(&thread).unwrap();
    assert_eq!(snapshot.thread.model, "claude-haiku-5-5");
    assert_eq!(snapshot.turns.len(), 1);
    reopened.send_message(&thread, say("Replay")).await.unwrap();
    until(&mut rx, |event| {
        matches!(event, AgentEvent::TextDelta { .. })
    })
    .await;
    reopened.cancel_turn(&thread).await.unwrap();
    let finished = until(&mut rx, is_end).await;
    assert!(matches!(
        finished.last().unwrap().event,
        AgentEvent::TurnEnd {
            stop_reason: StopReason::Cancelled
        }
    ));
    assert_eq!(reopened.load_thread(&thread).unwrap().turns.len(), 2);
}

// Fails if switching changes the native session, rewrites history, or restores the wrong model.
#[tokio::test]
async fn qwen_switch_keeps_native_context_and_historical_labels_across_reopen() {
    let w = world();
    let fixture = model_fixture(&w, &["slow", "fast"], true);
    let (first, mut events) = engine(&w, fixture.clone());
    let thread = thread_of(&first, &w).await;
    first
        .send_message(&thread, say("Earlier request"))
        .await
        .unwrap();
    until(&mut events, is_end).await;

    let options = first.list_thread_models(&thread).await.unwrap();
    assert_eq!(options.selected, None);
    assert_eq!(options.current.as_deref(), Some("slow"));
    assert_eq!(
        options
            .choices
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["slow", "fast"]
    );
    assert_eq!(
        first.set_thread_model(&thread, "fast").await.unwrap().model,
        "fast"
    );
    first
        .send_message(&thread, say("Next request"))
        .await
        .unwrap();
    until(&mut events, is_end).await;
    drop(first);

    let (reopened, mut events) = engine(&w, fixture);
    let snapshot = reopened.load_thread(&thread).unwrap();
    assert_eq!(snapshot.thread.model, "fast");
    assert_eq!(
        snapshot
            .turns
            .iter()
            .map(|turn| turn.model.as_str())
            .collect::<Vec<_>>(),
        ["slow", "fast"]
    );
    assert_eq!(
        reopened
            .list_thread_models(&thread)
            .await
            .unwrap()
            .selected
            .as_deref(),
        Some("fast")
    );
    assert_eq!(
        reopened
            .send_message(&thread, say("After restart"))
            .await
            .unwrap()
            .model,
        "fast"
    );
    until(&mut events, is_end).await;
    let store = hearth_core::store::Store::open(&w.db).unwrap();
    let session = store.latest_agent_session(&thread).unwrap().unwrap();
    assert_eq!(
        session.external_session_id.as_deref(),
        Some("same-native-session")
    );
    assert_eq!(session.model, "fast");
}

// Fails if either an unlisted choice or a native control rejection overwrites the current model.
#[tokio::test]
async fn rejected_model_change_keeps_the_previous_selection() {
    let w = world();
    let (engine, mut events) = engine(&w, model_fixture(&w, &["slow", "fast"], false));
    let thread = thread_of(&engine, &w).await;
    engine
        .send_message(&thread, say("Earlier request"))
        .await
        .unwrap();
    until(&mut events, is_end).await;
    for rejected in ["unlisted", "fast"] {
        assert!(engine.set_thread_model(&thread, rejected).await.is_err());
        assert_eq!(engine.load_thread(&thread).unwrap().thread.model, "slow");
        assert_eq!(
            engine.list_thread_models(&thread).await.unwrap().selected,
            None
        );
    }
}

// Fails if reopening with a removed model silently sends using a different one.
#[tokio::test]
async fn removed_saved_model_blocks_sending_until_an_available_choice_is_made() {
    let w = world();
    let (first, mut events) = engine(&w, model_fixture(&w, &["slow", "fast"], true));
    let thread = thread_of(&first, &w).await;
    first.set_thread_model(&thread, "fast").await.unwrap();
    first.send_message(&thread, say("Used fast")).await.unwrap();
    until(&mut events, is_end).await;
    drop(first);

    let (reopened, mut events) = engine(&w, model_fixture(&w, &["slow"], true));
    let options = reopened.list_thread_models(&thread).await.unwrap();
    assert_eq!(options.selected.as_deref(), Some("fast"));
    assert_eq!(options.choices.len(), 1);
    assert!(
        reopened
            .send_message(&thread, say("Do not send"))
            .await
            .is_err()
    );
    assert_eq!(reopened.load_thread(&thread).unwrap().turns.len(), 1);
    assert_eq!(
        reopened
            .set_thread_model(&thread, "slow")
            .await
            .unwrap()
            .model,
        "slow"
    );
    reopened
        .send_message(&thread, say("Used slow"))
        .await
        .unwrap();
    until(&mut events, is_end).await;
    let turns = reopened.load_thread(&thread).unwrap().turns;
    assert_eq!(
        turns
            .iter()
            .map(|turn| turn.model.as_str())
            .collect::<Vec<_>>(),
        ["fast", "slow"]
    );
}

// Fails if a model choice can overlap submission while either operation starts the native session.
#[tokio::test]
async fn model_change_and_sending_cannot_overlap_session_startup() {
    for switching_first in [false, true] {
        let w = world();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude/simple.jsonl");
        let gated = Arc::new(GatedClaude {
            adapter: claude_adapter(&w, "simple", &fixture, None),
            entered: Notify::new(),
            release: Notify::new(),
        });
        let (engine, mut events) = engine_with_claude(&w, gated.clone());
        let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
        let thread = engine
            .create_thread(&project.id, AgentId::ClaudeCode)
            .await
            .unwrap()
            .id;
        let first = tokio::spawn({
            let engine = engine.clone();
            let thread = thread.clone();
            async move {
                if switching_first {
                    engine.set_thread_model(&thread, "haiku").await
                } else {
                    engine.send_message(&thread, say("Replay")).await
                }
            }
        });

        gated.entered.notified().await;
        if switching_first {
            assert!(
                engine
                    .send_message(&thread, say("Must not reach replay"))
                    .await
                    .is_err()
            );
        } else {
            assert!(engine.set_thread_model(&thread, "haiku").await.is_err());
        }
        gated.release.notify_one();
        let result = first.await.unwrap().unwrap();
        if switching_first {
            assert_eq!(result.model, "claude-haiku-5-5");
            engine.send_message(&thread, say("Replay")).await.unwrap();
        }
        until(&mut events, is_end).await;
        assert_eq!(engine.load_thread(&thread).unwrap().turns.len(), 1);
    }
}

fn model_fixture(w: &World, models: &[&str], switch_ack: bool) -> PathBuf {
    use serde_json::json;
    let choices = models
        .iter()
        .map(|id| json!({"modelId": id, "name": id}))
        .collect::<Vec<_>>();
    let path = w
        .project
        .join(format!("model-{}-{switch_ack}.jsonl", models.join("-")));
    let models = json!({"currentModelId":models[0],"availableModels":choices});
    let mut frames = vec![
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}),
        json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"same-native-session","models":models}}),
        json!({"jsonrpc":"2.0","id":3,"result":{"modes":{},"models":models}}),
    ];
    if switch_ack {
        frames.push(json!({"jsonrpc":"2.0","id":4,"result":{"_meta":{"qwenModelSwitch":{}}}}));
    }
    for id in 5..7 {
        frames.push(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
    }
    std::fs::write(
        &path,
        frames
            .into_iter()
            .map(|frame| frame.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    path
}

fn git_in(path: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn init_git(w: &World) {
    git_in(&w.project, &["init", "-q"]);
    std::fs::write(w.project.join("tracked"), "base").unwrap();
    git_in(&w.project, &["add", "tracked"]);
    git_in(
        &w.project,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
}

// Fails if a thread without a worktree returns a stat, or a worktree thread does not count its edits.
#[tokio::test]
async fn worktree_diff_stat_is_none_without_a_worktree_and_counts_edits_with_one() {
    let w = world();
    init_git(&w);
    let (app, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = app.add_project(w.project.to_str().unwrap()).unwrap();
    let direct = app
        .create_thread(&project.id, AgentId::QwenCode)
        .await
        .unwrap();
    assert!(app.worktree_diff_stat(&direct.id).await.unwrap().is_none());
    let thread = app
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let saved = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread.id)
        .unwrap();
    std::fs::write(Path::new(&saved.cwd).join("new"), "a\nb\n").unwrap();
    let stat = app.worktree_diff_stat(&thread.id).await.unwrap().unwrap();
    assert_eq!((stat.files, stat.added, stat.deleted), (1, 2, 0));
}

// Fails if the whole-worktree review misses untracked files, changes Git metadata,
// or reads later checkout contents instead of the captured tree.
#[tokio::test]
async fn worktree_review_captures_and_reads_the_original_view() {
    let w = world();
    init_git(&w);
    git_in(&w.project, &["repack", "-ad"]);
    let (app, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = app.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = app
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let direct = app
        .create_thread(&project.id, AgentId::QwenCode)
        .await
        .unwrap();
    assert!(
        app.worktree_diff_files(&direct.id, &app.start_worktree_review(&direct.id))
            .await
            .unwrap()
            .is_none()
    );
    let saved = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread.id)
        .unwrap();
    let checkout = Path::new(&saved.cwd);
    std::fs::write(checkout.join("tracked"), "first\n").unwrap();
    std::fs::write(checkout.join("new"), "new file\n").unwrap();
    let other = app
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let other_saved = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&other.id)
        .unwrap();
    let index_before = std::fs::read(w.project.join(".git/index")).unwrap();
    let refs_before = git_in(&w.project, &["show-ref"]);
    let objects_before = git_in(&w.project, &["count-objects", "-v"]);
    let durable = w.db.parent().unwrap().join("snapshots");
    std::fs::create_dir(&durable).unwrap();
    std::fs::write(durable.join("retained"), b"existing snapshot").unwrap();
    let view = app
        .worktree_diff_files(&thread.id, &app.start_worktree_review(&thread.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read_dir(&durable).unwrap().count(), 1);
    assert_eq!(
        std::fs::read(durable.join("retained")).unwrap(),
        b"existing snapshot"
    );
    assert_eq!(
        view.files
            .iter()
            .map(|f| (f.path.as_str(), f.status.as_str()))
            .collect::<Vec<_>>(),
        vec![("new", "A"), ("tracked", "M")]
    );
    let file = view.files.iter().find(|f| f.path == "tracked").unwrap();
    std::fs::write(checkout.join("tracked"), "later\n").unwrap();
    let diff = app
        .worktree_diff_file(&thread.id, &view.id, &file.id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        diff.hunks
            .iter()
            .flat_map(|h| &h.rows)
            .any(|r| r.text == "first")
    );
    assert!(
        !diff
            .hunks
            .iter()
            .flat_map(|h| &h.rows)
            .any(|r| r.text == "later")
    );
    assert!(
        app.worktree_diff_file(&direct.id, &view.id, &file.id)
            .await
            .unwrap()
            .is_none()
    );
    let dotgit = checkout.join(".git");
    let original = std::fs::read(&dotgit).unwrap();
    std::fs::write(
        &dotgit,
        std::fs::read(Path::new(&other_saved.cwd).join(".git")).unwrap(),
    )
    .unwrap();
    assert!(
        app.worktree_diff_file(&thread.id, &view.id, &file.id)
            .await
            .unwrap()
            .is_none()
    );
    std::fs::write(&dotgit, original).unwrap();

    let next = app
        .worktree_diff_files(&thread.id, &app.start_worktree_review(&thread.id))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(view.id, next.id);
    assert!(
        app.worktree_diff_file(&thread.id, &view.id, &file.id)
            .await
            .unwrap()
            .is_none()
    );
    app.release_worktree_review(&thread.id, &next.id).await;
    assert_eq!(std::fs::read_dir(&durable).unwrap().count(), 1);
    assert!(
        !std::fs::read_dir(w.db.parent().unwrap())
            .unwrap()
            .any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("live-review-")
            })
    );
    assert!(
        app.worktree_diff_file(&thread.id, &next.id, &file.id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        std::fs::read(w.project.join(".git/index")).unwrap(),
        index_before
    );
    assert_eq!(git_in(&w.project, &["show-ref"]), refs_before);
    assert_eq!(git_in(&w.project, &["count-objects", "-v"]), objects_before);
}

// Fails if releasing a pending review allows it to replace a newer request.
#[tokio::test]
async fn released_pending_worktree_review_cannot_replace_a_new_request() {
    let w = world();
    init_git(&w);
    let (app, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = app.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = app
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let cancelled = app.start_worktree_review(&thread.id);
    app.release_worktree_review(&thread.id, &cancelled).await;
    let current = app.start_worktree_review(&thread.id);
    assert!(
        app.worktree_diff_files(&thread.id, &cancelled)
            .await
            .unwrap()
            .is_none()
    );
    app.release_worktree_review(&thread.id, &cancelled).await;
    assert!(
        app.worktree_diff_files(&thread.id, &current)
            .await
            .unwrap()
            .is_some()
    );
    app.release_worktree_review(&thread.id, &current).await;
}

// Fails if a source alternate is followed to read an unguarded object store.
#[tokio::test]
async fn worktree_review_rejects_source_object_alternates() {
    let w = world();
    init_git(&w);
    let (app, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = app.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = app
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    std::fs::write(
        w.project.join(".git/objects/info/alternates"),
        "../elsewhere\n",
    )
    .unwrap();
    assert!(
        app.worktree_diff_files(&thread.id, &app.start_worktree_review(&thread.id))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !std::fs::read_dir(w.db.parent().unwrap())
            .unwrap()
            .any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("live-review-")
            })
    );
    assert!(!w.db.parent().unwrap().join("snapshots").exists());
}

// Fails if a project whose folder was removed shows the raw guard error instead of the restore/remove sentence.
#[test]
fn worktree_info_says_the_folder_is_gone_when_the_project_folder_was_removed() {
    let w = world();
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    std::fs::remove_dir_all(&w.project).unwrap();
    let err = engine.worktree_info(&project.id).unwrap_err().to_string();
    assert!(
        err.starts_with("The folder for this project no longer exists:")
            && err.contains(w.project.to_str().unwrap())
            && err.contains("Remove from Hearth"),
        "{err}"
    );
}

// Fails if creation skips home-configured hooks, changes the source, loses its base, or reopens external metadata.
#[tokio::test]
async fn worktree_persists_and_reopens_with_the_source_untouched() {
    let w = world();
    init_git(&w);
    let hooks = w.home.join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    std::fs::write(&hook, "#!/bin/sh\nprintf ran > checkout-marker\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        w.home.join(".gitconfig"),
        format!("[core]\n hooksPath = {}\n", hooks.display()),
    )
    .unwrap();
    let base = git_in(&w.project, &["rev-parse", "HEAD"]);
    std::fs::write(w.project.join("tracked"), "dirty").unwrap();
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let info = engine.worktree_info(&project.id).unwrap();
    assert!(info.is_git && info.base.is_some());
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, info.base)
        .await
        .unwrap();
    assert!(thread.branch.as_deref().unwrap().starts_with("hearth/"));
    let store = hearth_core::store::Store::open(&w.db).unwrap();
    let saved = store.get_thread(&thread.id).unwrap();
    assert_eq!(saved.base_ref.as_deref(), Some(base.as_str()));
    assert_eq!(saved.worktree_path.as_deref(), Some(saved.cwd.as_str()));
    assert_eq!(
        std::fs::read_to_string(Path::new(&saved.cwd).join("checkout-marker")).unwrap(),
        "ran"
    );
    assert_eq!(
        std::fs::read_to_string(w.project.join("tracked")).unwrap(),
        "dirty"
    );
    assert_eq!(
        std::fs::read_to_string(Path::new(&saved.cwd).join("tracked")).unwrap(),
        "base"
    );
    drop(store);
    drop(engine);
    let opened_cwds = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (tx, _rx) = mpsc::unbounded_channel();
    let reopened = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![Registration {
                id: AgentId::QwenCode,
                label: "Qwen Code",
                adapter: Arc::new(QwenAdapter(Arc::new(RecordingLauncher {
                    fixture: fixture("acp-cancel.jsonl"),
                    cwd: opened_cwds.clone(),
                }))),
            }],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    assert_eq!(
        reopened.load_thread(&thread.id).unwrap().thread.branch,
        thread.branch
    );
    reopened.list_thread_models(&thread.id).await.unwrap();
    assert_eq!(
        *opened_cwds.lock().unwrap(),
        vec![PathBuf::from(&saved.cwd)]
    );
    drop(reopened);
    let external = w.project.parent().unwrap().join("other-metadata");
    git_in(
        &w.project,
        &["init", "--bare", "-q", external.to_str().unwrap()],
    );
    std::fs::write(
        Path::new(&saved.cwd).join(".git"),
        format!("gitdir: {}\n", external.display()),
    )
    .unwrap();
    let (reopened, _) = self::engine(&w, fixture("acp-cancel.jsonl"));
    assert!(reopened.list_thread_models(&thread.id).await.is_err());
}

// Fails if a chosen parent is forgotten on reopen or the source checkout changes.
#[tokio::test]
async fn custom_worktree_parent_survives_reopen() {
    let w = world();
    init_git(&w);
    let parent = w.project.parent().unwrap().join("chosen");
    std::fs::create_dir(&parent).unwrap();
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in_parent(
            &project.id,
            AgentId::QwenCode,
            Some("HEAD".into()),
            Some(parent.to_string_lossy().into_owned()),
            None,
        )
        .await
        .unwrap();
    let store = hearth_core::store::Store::open(&w.db).unwrap();
    let saved = store.get_thread(&thread.id).unwrap();
    assert_eq!(
        Path::new(&saved.cwd).parent().unwrap(),
        parent.join("project")
    );
    assert_eq!(
        std::fs::read_to_string(w.project.join("tracked")).unwrap(),
        "base"
    );
    assert_eq!(
        git_in(Path::new(&saved.cwd), &["branch", "--show-current"]),
        thread.branch.as_deref().unwrap()
    );
    drop(store);
    drop(engine);
    let (reopened, _) = self::engine(&w, fixture("acp-cancel.jsonl"));
    reopened.list_thread_models(&thread.id).await.unwrap();
    let review = reopened.staged_review(&thread.id).unwrap();
    assert_eq!(review.branch, thread.branch.unwrap());
}

// Fails if protected, redirected, or in-project parents create a thread.
#[tokio::test]
async fn invalid_custom_parents_are_refused() {
    let w = world();
    init_git(&w);
    let protected = w.home.join(".ssh");
    std::fs::create_dir(&protected).unwrap();
    let link = w.project.parent().unwrap().join("redirected");
    std::os::unix::fs::symlink(&w.home, &link).unwrap();
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    for parent in [&protected, &link, &w.project, w.project.parent().unwrap()] {
        assert!(
            engine
                .create_thread_in_parent(
                    &project.id,
                    AgentId::QwenCode,
                    Some("HEAD".into()),
                    Some(parent.to_string_lossy().into_owned()),
                    None,
                )
                .await
                .is_err()
        );
    }
    assert!(engine.list_threads(&project.id).unwrap().is_empty());
}

// Fails if an invalid base or a symlinked destination creates a thread or changes the source.
#[tokio::test]
async fn worktree_refuses_invalid_base_and_symlink_destination() {
    let w = world();
    init_git(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    assert!(
        engine
            .create_thread_in(&project.id, AgentId::QwenCode, Some("missing-base".into()))
            .await
            .is_err()
    );
    let outside = w.project.parent().unwrap().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(
        &outside,
        w.project.parent().unwrap().join(".hearth-worktrees"),
    )
    .unwrap();
    assert!(
        engine
            .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
            .await
            .is_err()
    );
    assert!(engine.list_threads(&project.id).unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(w.project.join("tracked")).unwrap(),
        "base"
    );
}

// Fails if ordinary folders or explicit repo-mode threads require a worktree.
#[tokio::test]
async fn direct_threads_still_open_in_the_project_folder() {
    let w = world();
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    assert!(!engine.worktree_info(&project.id).unwrap().is_git);
    let thread = engine
        .create_thread(&project.id, AgentId::QwenCode)
        .await
        .unwrap();
    let store = hearth_core::store::Store::open(&w.db).unwrap();
    let saved = store.get_thread(&thread.id).unwrap();
    assert_eq!(saved.cwd, project.path);
    assert!(saved.worktree_path.is_none());
}

// Fails if Git probes external common metadata for a new worktree or blocks direct threads.
#[tokio::test]
async fn external_git_metadata_refuses_worktrees_but_allows_direct_threads() {
    let w = world();
    let metadata = w.project.parent().unwrap().join("separate-metadata");
    git_in(
        &w.project,
        &[
            "init",
            "-q",
            "--separate-git-dir",
            metadata.to_str().unwrap(),
        ],
    );
    std::fs::write(w.project.join("tracked"), "base").unwrap();
    git_in(&w.project, &["add", "tracked"]);
    git_in(
        &w.project,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let info = engine.worktree_info(&project.id).unwrap();
    assert!(!info.is_git);
    assert!(info.reason.unwrap().contains("outside the project"));
    let error = engine
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("outside the project"));
    assert!(
        !w.project
            .parent()
            .unwrap()
            .join(".hearth-worktrees")
            .exists()
    );
    engine
        .create_thread(&project.id, AgentId::QwenCode)
        .await
        .unwrap();

    let linked_world = world();
    init_git(&linked_world);
    let linked = linked_world.project.parent().unwrap().join("linked");
    git_in(
        &linked_world.project,
        &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
    );
    let (linked_engine, _) = self::engine(&linked_world, fixture("acp-cancel.jsonl"));
    let linked_project = linked_engine.add_project(linked.to_str().unwrap()).unwrap();
    assert!(
        linked_engine
            .worktree_info(&linked_project.id)
            .unwrap()
            .reason
            .unwrap()
            .contains("outside the project")
    );
    assert!(
        linked_engine
            .create_thread_in(&linked_project.id, AgentId::QwenCode, Some("HEAD".into()))
            .await
            .is_err()
    );
    linked_engine
        .create_thread(&linked_project.id, AgentId::QwenCode)
        .await
        .unwrap();
}

// Fails if turn diffs lose edits, deletions, links or history across reopen.
#[tokio::test]
async fn snapshots_changed_checkout_and_reopens_the_diff() {
    use std::os::unix::fs::symlink;
    let w = world();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&w.project)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q"]);
    std::fs::write(w.project.join("file"), "before\n").unwrap();
    std::fs::write(w.project.join("deleted"), "gone\n").unwrap();
    std::fs::write(w.project.join(".gitignore"), "ignored\n").unwrap();
    std::fs::write(w.project.join("ignored"), "secret\n").unwrap();
    std::fs::write(w.project.join(".git/info/exclude"), "local-ignore\n").unwrap();
    std::fs::write(w.project.join("local-ignore"), "secret\n").unwrap();
    symlink("old-target", w.project.join("link")).unwrap();
    git(&["add", "file", "deleted", ".gitignore", "link"]);
    let index = std::fs::read(w.project.join(".git/index")).unwrap();
    let (app, mut rx) = engine(&w, fixture("acp-approval-allowed.jsonl"));
    let thread = thread_of(&app, &w).await;
    app.send_message(&thread, say("go")).await.unwrap();
    let approval = until(&mut rx, is_approval).await;
    std::fs::write(w.project.join("file"), "after\n").unwrap();
    std::fs::remove_file(w.project.join("deleted")).unwrap();
    std::fs::remove_file(w.project.join("link")).unwrap();
    symlink("new-target", w.project.join("link")).unwrap();
    std::fs::write(w.project.join("ignored"), "changed\n").unwrap();
    std::fs::write(w.project.join("local-ignore"), "changed\n").unwrap();
    let AgentEvent::ApprovalRequest { request } = &approval.last().unwrap().event else {
        unreachable!()
    };
    app.answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    let events = until(&mut rx, is_end).await;
    let turn = events.last().unwrap().turn_id.clone();
    let reviews = app.review_turns(&thread).unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].turn_id, turn);
    assert_eq!(reviews[0].label, "go");
    assert!(reviews[0].available);
    let files = app.turn_diff_files(&thread, &turn).await.unwrap().unwrap();
    let file = files.iter().find(|file| file.path == "file").unwrap();
    assert_eq!(file.id, "66696c65");
    assert_eq!(file.status, "M");
    let content = app
        .turn_diff_file(&thread, &turn, &file.id)
        .await
        .unwrap()
        .unwrap();
    assert!(!content.binary);
    assert_eq!(content.hunks[0].split_rows.len(), 1);
    assert_eq!(
        (
            content.hunks[0].split_rows[0].left,
            content.hunks[0].split_rows[0].right
        ),
        (Some(0), Some(1))
    );
    assert!(
        content.hunks[0]
            .rows
            .iter()
            .any(|row| row.kind == hearth_engine::DiffRowKind::Delete
                && row.text == "before"
                && row.old_line == Some(1))
    );
    assert!(
        content.hunks[0]
            .rows
            .iter()
            .any(|row| row.kind == hearth_engine::DiffRowKind::Add
                && row.text == "after"
                && row.new_line == Some(1))
    );
    assert!(
        files
            .iter()
            .any(|file| file.path == "deleted" && file.status == "D")
    );
    let diff = app.turn_diff(&thread, &turn).await.unwrap().unwrap();
    let text = String::from_utf8(diff.clone()).unwrap();
    assert!(
        text.contains("-before")
            && text.contains("+after")
            && text.contains("-gone")
            && text.contains("+new-target")
    );
    assert!(!text.contains("ignored") && !text.contains("local-ignore"));
    assert_eq!(std::fs::read(w.project.join(".git/index")).unwrap(), index);
    drop(app);
    let (reopened, _) = engine(&w, fixture("acp-approval-allowed.jsonl"));
    assert_eq!(
        reopened.turn_diff(&thread, &turn).await.unwrap(),
        Some(diff)
    );
}

// Fails if an empty diff is confused with unavailable capture, or reply is lost.
#[tokio::test]
async fn snapshots_distinguish_empty_from_unavailable_without_losing_reply() {
    for scenario in ["empty", "non-git", "unsafe-index", "protected-root"] {
        let mut w = world();
        if scenario == "protected-root" {
            w.home = w.project.clone();
        }
        if scenario != "non-git" {
            assert!(
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&w.project)
                    .args(["init", "-q"])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        if scenario == "unsafe-index" {
            std::os::unix::fs::symlink("missing", w.project.join(".git/index")).unwrap();
        }
        let (engine, mut rx) = engine(&w, fixture("acp-approval-allowed.jsonl"));
        let thread = thread_of(&engine, &w).await;
        engine.send_message(&thread, say("go")).await.unwrap();
        let approval = until(&mut rx, is_approval).await;
        let AgentEvent::ApprovalRequest { request } = &approval.last().unwrap().event else {
            unreachable!()
        };
        engine
            .answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
            .await
            .unwrap();
        let events = until(&mut rx, is_end).await;
        let turn = &events.last().unwrap().turn_id;
        assert_eq!(
            engine.review_turns(&thread).unwrap()[0].available,
            scenario == "empty"
        );
        assert_eq!(
            engine.turn_diff_files(&thread, turn).await.unwrap(),
            (scenario == "empty").then(Vec::new)
        );
        let other = thread_of(&engine, &w).await;
        assert!(engine.turn_diff_files(&other, turn).await.is_err());
        assert_eq!(
            engine.turn_diff(&thread, turn).await.unwrap(),
            (scenario == "empty").then(Vec::new)
        );
        assert!(
            !engine.load_thread(&thread).unwrap().turns[0]
                .events
                .is_empty()
        );
    }
}

// Fails if renamed raw paths, binary changes, or missing newlines are lost.
#[tokio::test]
async fn review_files_preserve_renames_raw_paths_and_binary_notices() {
    use std::os::unix::ffi::OsStringExt;
    let w = world();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&w.project)
                .args(args)
                .status()
                .unwrap()
                .success()
        )
    };
    git(&["init", "-q"]);
    let (old_bytes, new_bytes): (&[u8], &[u8]) = if cfg!(target_os = "macos") {
        (b"old name", b"new name")
    } else {
        (b"old \xff", b"new \xfe")
    };
    let old = std::ffi::OsString::from_vec(old_bytes.to_vec());
    let new = std::ffi::OsString::from_vec(new_bytes.to_vec());
    std::fs::write(w.project.join(&old), "unchanged\n").unwrap();
    std::fs::write(w.project.join("binary"), b"before\0x").unwrap();
    std::fs::write(w.project.join("lines"), "old").unwrap();
    git(&["add", "."]);
    let (app, mut rx) = engine(&w, fixture("acp-approval-allowed.jsonl"));
    let thread = thread_of(&app, &w).await;
    app.send_message(&thread, say("go")).await.unwrap();
    let approval = until(&mut rx, is_approval).await;
    std::fs::rename(w.project.join(old), w.project.join(new)).unwrap();
    std::fs::write(w.project.join("binary"), b"after\0x").unwrap();
    std::fs::write(w.project.join("lines"), "new").unwrap();
    let AgentEvent::ApprovalRequest { request } = &approval.last().unwrap().event else {
        unreachable!()
    };
    app.answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    let events = until(&mut rx, is_end).await;
    let turn = &events.last().unwrap().turn_id;
    let files = app.turn_diff_files(&thread, turn).await.unwrap().unwrap();
    let renamed = files.iter().find(|f| f.status == "R").unwrap();
    if cfg!(target_os = "macos") {
        assert_eq!(renamed.id, "6e6577206e616d65");
        assert_eq!(renamed.path, "new name");
        assert_eq!(renamed.old_path.as_deref(), Some("old name"));
    } else {
        assert_eq!(renamed.id, "6e657720fe");
        assert_eq!(renamed.path, "new �");
        assert_eq!(renamed.old_path.as_deref(), Some("old �"));
    }
    assert!(
        !app.turn_diff_file(&thread, turn, &renamed.id)
            .await
            .unwrap()
            .unwrap()
            .binary
    );
    let binary = files.iter().find(|f| f.path == "binary").unwrap();
    assert!(
        app.turn_diff_file(&thread, turn, &binary.id)
            .await
            .unwrap()
            .unwrap()
            .binary
    );
    let lines = files.iter().find(|f| f.path == "lines").unwrap();
    let diff = app
        .turn_diff_file(&thread, turn, &lines.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        diff.hunks[0]
            .rows
            .iter()
            .filter(|r| r.kind == hearth_engine::DiffRowKind::Notice)
            .count(),
        2
    );
    assert_eq!(
        diff.hunks[0]
            .split_rows
            .iter()
            .filter(|row| row.notice.is_some())
            .count(),
        2
    );
}

// Fails if a file replaced by a directory includes its descendant's patch.
#[tokio::test]
async fn review_file_replaced_by_directory_reads_each_file_separately() {
    let w = world();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&w.project)
                .args(args)
                .status()
                .unwrap()
                .success()
        )
    };
    git(&["init", "-q"]);
    std::fs::write(w.project.join("foo"), "old file\n").unwrap();
    git(&["add", "."]);
    let (app, mut rx) = engine(&w, fixture("acp-approval-allowed.jsonl"));
    let thread = thread_of(&app, &w).await;
    app.send_message(&thread, say("go")).await.unwrap();
    let approval = until(&mut rx, is_approval).await;
    std::fs::remove_file(w.project.join("foo")).unwrap();
    std::fs::create_dir(w.project.join("foo")).unwrap();
    std::fs::write(w.project.join("foo/bar"), "new descendant\n").unwrap();
    git(&["add", "-A"]);
    let AgentEvent::ApprovalRequest { request } = &approval.last().unwrap().event else {
        unreachable!()
    };
    app.answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    let events = until(&mut rx, is_end).await;
    let turn = &events.last().unwrap().turn_id;
    let files = app.turn_diff_files(&thread, turn).await.unwrap().unwrap();
    for (path, kind, text) in [
        ("foo", hearth_engine::DiffRowKind::Delete, "old file"),
        ("foo/bar", hearth_engine::DiffRowKind::Add, "new descendant"),
    ] {
        let file = files.iter().find(|file| file.path == path).unwrap();
        let diff = app
            .turn_diff_file(&thread, turn, &file.id)
            .await
            .unwrap()
            .unwrap();
        let rows: Vec<_> = diff.hunks.iter().flat_map(|hunk| &hunk.rows).collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, kind);
        assert_eq!(rows[0].text, text);
    }
}

// Fails if archive loses a checkout or transcript, or permits sending before restore.
#[tokio::test]
async fn archived_thread_reopens_and_restores_without_losing_work() {
    let w = world();
    init_git(&w);
    let (first, mut rx) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = first.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = first
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let saved = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread.id)
        .unwrap();
    first
        .send_message(&thread.id, say("keep this"))
        .await
        .unwrap();
    first.cancel_turn(&thread.id).await.unwrap();
    until(&mut rx, is_end).await;
    assert!(first.archive_thread(&thread.id).await.unwrap().archived);
    drop(first);
    let (reopened, _rx) = engine(&w, fixture("acp-cancel.jsonl"));
    let snapshot = reopened.load_thread(&thread.id).unwrap();
    assert!(snapshot.thread.archived);
    assert_eq!(snapshot.thread.branch, thread.branch);
    assert_eq!(snapshot.turns[0].input, say("keep this"));
    assert!(Path::new(&saved.cwd).join("tracked").exists());
    assert!(reopened.list_threads(&project.id).unwrap()[0].archived);
    assert!(
        reopened
            .send_message(&thread.id, say("blocked"))
            .await
            .is_err()
    );
    assert!(!reopened.restore_thread(&thread.id).unwrap().archived);
    assert!(!reopened.restore_thread(&thread.id).unwrap().archived);
    reopened
        .send_message(&thread.id, say("restored"))
        .await
        .unwrap();
}

// Fails if a thread with a removed worktree can be restored or loses its history.
#[tokio::test]
async fn removed_worktree_cannot_be_restored_but_history_remains_accessible() {
    let w = world();
    init_git(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let saved = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread.id)
        .unwrap();
    engine.archive_thread(&thread.id).await.unwrap();
    git_in(&w.project, &["worktree", "remove", &saved.cwd]);
    let error = engine.restore_thread(&thread.id).unwrap_err();
    assert!(error.to_string().contains("worktree"));
    assert!(engine.load_thread(&thread.id).unwrap().thread.archived);
}

// Fails if cleanup removes the source, loses history, or silently deletes the branch.
#[tokio::test]
async fn clean_archive_cleanup_preserves_source_and_history_until_explicit_branch_deletion() {
    let w = world();
    init_git(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let saved = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread.id)
        .unwrap();
    engine.archive_thread(&thread.id).await.unwrap();
    engine.remove_thread_worktree(&thread.id, false).unwrap();
    assert!(!Path::new(&saved.cwd).exists());
    assert!(w.project.join("tracked").exists());
    assert!(engine.load_thread(&thread.id).unwrap().thread.archived);
    assert!(
        !git_in(
            &w.project,
            &["branch", "--list", thread.branch.as_deref().unwrap()]
        )
        .is_empty()
    );
    assert!(engine.remove_thread_worktree(&thread.id, false).is_err());
    let other = w.project.parent().unwrap().join("other-checkout");
    git_in(
        &w.project,
        &[
            "worktree",
            "add",
            other.to_str().unwrap(),
            thread.branch.as_deref().unwrap(),
        ],
    );
    assert!(engine.delete_thread_branch(&thread.id, false).is_err());
    assert!(other.join("tracked").exists());
    git_in(&w.project, &["worktree", "remove", other.to_str().unwrap()]);
    engine.delete_thread_branch(&thread.id, false).unwrap();
    assert!(
        git_in(
            &w.project,
            &["branch", "--list", thread.branch.as_deref().unwrap()]
        )
        .is_empty()
    );
}

// Fails if cleanup_state does not read the removal receipt, so the dialog offers finished steps.
#[tokio::test]
async fn cleanup_state_tracks_worktree_removal_then_branch_deletion() {
    let w = world();
    init_git(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    engine.archive_thread(&thread.id).await.unwrap();
    let state = engine.cleanup_state(&thread.id).unwrap().unwrap();
    assert!(!state.worktree_removed && !state.branch_deleted);
    engine.remove_thread_worktree(&thread.id, false).unwrap();
    let state = engine.cleanup_state(&thread.id).unwrap().unwrap();
    assert!(state.worktree_removed && !state.branch_deleted);
    engine.delete_thread_branch(&thread.id, false).unwrap();
    let state = engine.cleanup_state(&thread.id).unwrap().unwrap();
    assert!(state.worktree_removed && state.branch_deleted);
}

// Fails if a worktree holding uncommitted work is removed without discard, or discard keeps it.
#[tokio::test]
async fn cleanup_asks_before_removing_a_dirty_worktree_and_discard_removes_it() {
    let w = world();
    init_git(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let saved = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread.id)
        .unwrap();
    let worktree = Path::new(&saved.cwd);
    std::fs::write(worktree.join("tracked"), "changes").unwrap();
    std::fs::write(worktree.join("scratch.txt"), "new").unwrap();
    engine.archive_thread(&thread.id).await.unwrap();
    match engine.remove_thread_worktree(&thread.id, false).unwrap() {
        RemoveWorktreeOutcome::NeedsConfirm {
            files,
            more,
            hidden,
        } => {
            assert!(files.contains(&"tracked".to_owned()), "{files:?}");
            assert!(files.contains(&"scratch.txt".to_owned()), "{files:?}");
            assert_eq!((more, hidden), (0, 0));
        }
        other => panic!("expected a confirmation, got {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(worktree.join("tracked")).unwrap(),
        "changes"
    );
    assert_eq!(
        engine.remove_thread_worktree(&thread.id, true).unwrap(),
        RemoveWorktreeOutcome::Done
    );
    assert!(!worktree.exists());
    assert!(
        !git_in(
            &w.project,
            &["branch", "--list", thread.branch.as_deref().unwrap()]
        )
        .is_empty()
    );
}

// Fails if a worktree that is also an open project is removed, even with discard.
#[tokio::test]
async fn cleanup_refuses_a_worktree_that_is_an_open_project_even_with_discard() {
    let w = world();
    init_git(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let saved = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread.id)
        .unwrap();
    let nested = Path::new(&saved.cwd).join("nested");
    std::fs::create_dir(&nested).unwrap();
    engine.add_project(nested.to_str().unwrap()).unwrap();
    engine.archive_thread(&thread.id).await.unwrap();
    assert!(engine.remove_thread_worktree(&thread.id, true).is_err());
    assert!(Path::new(&saved.cwd).join("tracked").exists());
}

// Fails if an unmerged branch is deleted without discard, discard drops the tip, or discard
// deletes a branch another worktree has checked out.
#[tokio::test]
async fn cleanup_asks_before_deleting_an_unmerged_branch() {
    let w = world();
    init_git(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let saved = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread.id)
        .unwrap();
    let worktree = Path::new(&saved.cwd);
    let branch = thread.branch.clone().unwrap();
    std::fs::write(worktree.join("tracked"), "changes").unwrap();
    git_in(worktree, &["add", "tracked"]);
    git_in(
        worktree,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "unmerged",
        ],
    );
    engine.archive_thread(&thread.id).await.unwrap();
    assert_eq!(
        engine.remove_thread_worktree(&thread.id, false).unwrap(),
        RemoveWorktreeOutcome::Done
    );
    let tip = git_in(&w.project, &["rev-parse", &branch]);
    assert_eq!(
        engine.delete_thread_branch(&thread.id, false).unwrap(),
        DeleteBranchOutcome::NeedsConfirm {
            unmerged_commits: 1,
            tip: tip.clone()
        }
    );
    assert_eq!(git_in(&w.project, &["rev-parse", &branch]), tip);
    let other = w.project.parent().unwrap().join("other-checkout");
    git_in(
        &w.project,
        &["worktree", "add", other.to_str().unwrap(), &branch],
    );
    assert!(engine.delete_thread_branch(&thread.id, true).is_err());
    assert_eq!(git_in(&w.project, &["rev-parse", &branch]), tip);
    git_in(&w.project, &["worktree", "remove", other.to_str().unwrap()]);
    assert_eq!(
        engine.delete_thread_branch(&thread.id, true).unwrap(),
        DeleteBranchOutcome::Done { tip }
    );
    assert!(git_in(&w.project, &["branch", "--list", &branch]).is_empty());
}

// Fails if removal deletes a modified skip-worktree or assume-unchanged file without asking.
#[tokio::test]
async fn removal_reports_files_hidden_from_git_status_and_keeps_them_until_discard() {
    for flag in ["--skip-worktree", "--assume-unchanged"] {
        let w = world();
        init_git(&w);
        let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
        let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
        let thread = engine
            .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
            .await
            .unwrap();
        let saved = hearth_core::store::Store::open(&w.db)
            .unwrap()
            .get_thread(&thread.id)
            .unwrap();
        let worktree = Path::new(&saved.cwd);
        git_in(worktree, &["update-index", flag, "tracked"]);
        std::fs::write(worktree.join("tracked"), "hidden changes").unwrap();
        engine.archive_thread(&thread.id).await.unwrap();
        assert_eq!(
            engine.remove_thread_worktree(&thread.id, false).unwrap(),
            RemoveWorktreeOutcome::NeedsConfirm {
                files: vec![],
                more: 0,
                hidden: 1
            },
            "{flag}"
        );
        assert_eq!(
            std::fs::read_to_string(worktree.join("tracked")).unwrap(),
            "hidden changes",
            "{flag}"
        );
        assert_eq!(
            engine.remove_thread_worktree(&thread.id, true).unwrap(),
            RemoveWorktreeOutcome::Done,
            "{flag}"
        );
    }
}

// Fails if branch deletion leaves an external worktree on a deleted branch.
#[tokio::test]
async fn branch_deletion_restores_a_branch_an_external_checkout_took_meanwhile() {
    let w = world();
    init_git(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let branch = thread.branch.clone().unwrap();
    engine.archive_thread(&thread.id).await.unwrap();
    engine.remove_thread_worktree(&thread.id, false).unwrap();
    let tip = git_in(&w.project, &["rev-parse", &branch]);
    let linked = w.project.parent().unwrap().join("linked-checkout");
    git_in(
        &w.project,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            linked.to_str().unwrap(),
        ],
    );
    let hooks = w.home.join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let done = w.home.join("hook-done");
    let hook = hooks.join("reference-transaction");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\n[ \"$1\" = prepared ] || exit 0\n[ -e '{done}' ] && exit 0\ngrep -q 'refs/heads/{branch}' || exit 0\n: > '{done}'\ngit -C '{linked}' switch -q '{branch}' || exit 1\n",
            done = done.display(),
            linked = linked.display(),
            branch = branch,
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        w.home.join(".gitconfig"),
        format!("[core]\n hooksPath = {}\n", hooks.display()),
    )
    .unwrap();
    assert!(engine.delete_thread_branch(&thread.id, false).is_err());
    assert!(done.exists());
    assert_eq!(git_in(&w.project, &["rev-parse", &branch]), tip);
    assert_eq!(git_in(&linked, &["rev-parse", "HEAD"]), tip);
    assert!(git_in(&linked, &["status", "--porcelain"]).is_empty());
    assert!(engine.delete_thread_branch(&thread.id, false).is_err());
    assert_eq!(git_in(&w.project, &["rev-parse", &branch]), tip);
}

// Fails if archive can interrupt a running turn or pending approval.
#[tokio::test]
async fn archive_refuses_a_running_turn() {
    let w = world();
    let (engine, mut rx) = engine(&w, fixture("acp-approval-allowed.jsonl"));
    let thread = thread_of(&engine, &w).await;
    engine.send_message(&thread, say("go")).await.unwrap();
    until(&mut rx, is_approval).await;
    assert!(engine.archive_thread(&thread).await.is_err());
    assert!(!engine.load_thread(&thread).unwrap().thread.archived);
}

// Fails if the draft loses user input, leaks private data, or changes its source.
#[tokio::test]
async fn handoff_draft_preserves_input_and_reports_observed_events_without_mutation() {
    use hearth_core::store::{NewEvent, Store};
    use hearth_protocol::FileEditKind;

    let w = world();
    let (engine, mut rx) = engine_both(&w, fixture("acp-approval-allowed.jsonl"));
    let thread = thread_of(&engine, &w).await;
    let empty = engine
        .draft_handoff(&thread, AgentId::ClaudeCode)
        .await
        .unwrap();
    assert!(empty.text.contains("No conversation recorded."));
    let input = "First line\nKeep every detail, including this one.";
    engine.send_message(&thread, say(input)).await.unwrap();
    let approval = until(&mut rx, is_approval).await;
    let AgentEvent::ApprovalRequest { request } = &approval.last().unwrap().event else {
        unreachable!()
    };
    engine
        .answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    until(&mut rx, is_end).await;
    let turn = engine.load_thread(&thread).unwrap().turns[0]
        .turn_id
        .clone();
    let mut store = Store::open(&w.db).unwrap();
    let events = vec![
        AgentEvent::ReasoningDelta {
            text: "private thought marker".into(),
        },
        AgentEvent::FileEdit {
            tool_call_id: "edit".into(),
            path: "src/example.rs".into(),
            edit_kind: FileEditKind::Modify,
        },
        AgentEvent::CommandRun {
            tool_call_id: "command".into(),
            command: "cargo test".into(),
            exit_code: Some(1),
        },
        AgentEvent::CommandRun {
            tool_call_id: "pending".into(),
            command: "cargo check".into(),
            exit_code: None,
        },
    ];
    store
        .append_events(
            &turn,
            &events
                .into_iter()
                .map(|event| NewEvent {
                    event,
                    raw: Some(serde_json::json!({"secret": "raw wire marker"})),
                })
                .collect::<Vec<_>>(),
        )
        .unwrap();
    let before = engine.load_thread(&thread).unwrap();
    let sessions_before = store.latest_agent_session(&thread).unwrap().unwrap().id;
    let threads_before = engine.list_threads(&before.thread.project_id).unwrap();
    let drafted = engine
        .draft_handoff(&thread, AgentId::ClaudeCode)
        .await
        .unwrap();
    assert_eq!(drafted.thread_id, thread);
    assert_eq!(drafted.source_agent, AgentId::QwenCode);
    assert_eq!(drafted.target_agent, AgentId::ClaudeCode);
    let draft = drafted.text;
    assert!(draft.contains(input));
    assert!(draft.contains("done — appended"));
    assert!(draft.contains("src/example.rs"));
    assert!(draft.contains("cargo test (exit code 1)"));
    assert!(draft.contains("cargo check (exit status not recorded)"));
    assert!(!draft.contains("private thought marker"));
    assert!(!draft.contains("raw wire marker"));
    assert_eq!(engine.load_thread(&thread).unwrap(), before);
    assert_eq!(
        engine.list_threads(&before.thread.project_id).unwrap(),
        threads_before
    );
    assert_eq!(
        store.latest_agent_session(&thread).unwrap().unwrap().id,
        sessions_before
    );
}

fn engine_both(w: &World, qwen: PathBuf) -> (Engine, mpsc::UnboundedReceiver<ThreadEventPayload>) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude");
    let (tx, rx) = mpsc::unbounded_channel();
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![
                Registration {
                    id: AgentId::QwenCode,
                    label: "Qwen Code",
                    adapter: Arc::new(QwenAdapter(Arc::new(ReplayLauncher(qwen)))),
                },
                Registration {
                    id: AgentId::ClaudeCode,
                    label: "Claude Code",
                    adapter: Arc::new(claude_adapter(
                        w,
                        "allow",
                        &fixtures.join("approval-allowed.jsonl"),
                        None,
                    )),
                },
            ],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    (engine, rx)
}

/// Runs one approved Qwen turn so a thread has source history.
async fn finish_qwen_turn(
    engine: &Engine,
    rx: &mut mpsc::UnboundedReceiver<ThreadEventPayload>,
    thread: &ThreadId,
    text: &str,
) {
    engine.send_message(thread, say(text)).await.unwrap();
    let approval = until(rx, is_approval).await;
    let AgentEvent::ApprovalRequest { request } = &approval.last().unwrap().event else {
        unreachable!()
    };
    engine
        .answer_approval(thread, &request.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    until(rx, is_end).await;
}

// Fails if a draft starts a session or ignores the worktree's changed files.
#[tokio::test]
async fn handoff_draft_lists_worktree_changes_without_starting_a_session() {
    let w = world();
    init_git(&w);
    let (engine, _rx) = engine_both(&w, fixture("acp-cancel.jsonl"));
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into()))
        .await
        .unwrap();
    let store = hearth_core::store::Store::open(&w.db).unwrap();
    let saved = store.get_thread(&thread.id).unwrap();
    std::fs::write(Path::new(&saved.cwd).join("tracked"), "changed\n").unwrap();
    let session = store.latest_agent_session(&thread.id).unwrap().unwrap().id;

    let draft = engine
        .draft_handoff(&thread.id, AgentId::ClaudeCode)
        .await
        .unwrap();
    assert!(draft.text.contains("tracked"), "{}", draft.text);
    assert_eq!(
        store.latest_agent_session(&thread.id).unwrap().unwrap().id,
        session
    );
}

// Fails if hand-off loses source turns or does not switch the thread's agent.
#[tokio::test]
async fn handoff_switches_the_thread_agent_and_keeps_source_turns() {
    let w = world();
    let (engine, mut rx) = engine_both(&w, fixture("acp-approval-allowed.jsonl"));
    let thread = thread_of(&engine, &w).await;
    finish_qwen_turn(&engine, &mut rx, &thread, "source request").await;
    let cwd = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread)
        .unwrap()
        .cwd;

    let summary = engine
        .start_handoff(&thread, AgentId::ClaudeCode, "edited preamble".into())
        .await
        .unwrap();
    assert_eq!(summary.agent, AgentId::ClaudeCode);
    until(&mut rx, is_end).await;

    let snap = engine.load_thread(&thread).unwrap();
    assert_eq!(snap.turns.len(), 2);
    assert_eq!(snap.turns[0].input, say("source request"));
    assert_eq!(snap.turns[0].agent, AgentId::QwenCode);
    assert_eq!(snap.turns[1].input, say("edited preamble"));
    assert_eq!(snap.turns[1].agent, AgentId::ClaudeCode);
    drop(engine);
    let (reopened, _rx) = engine_both(&w, fixture("acp-approval-allowed.jsonl"));
    assert_eq!(
        reopened.load_thread(&thread).unwrap().thread.agent,
        AgentId::ClaudeCode
    );
    let after = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&thread)
        .unwrap();
    assert_eq!(after.cwd, cwd);
}

// Fails if hand-off starts when it must refuse.
#[tokio::test]
async fn handoff_refuses_invalid_requests() {
    #[derive(Clone, Copy, Debug)]
    enum Case {
        SameAgent,
        Archived,
        Empty,
        TurnAwaitingApproval,
    }
    for case in [
        Case::SameAgent,
        Case::Archived,
        Case::Empty,
        Case::TurnAwaitingApproval,
    ] {
        let w = world();
        let (engine, mut rx) = engine_both(&w, fixture("acp-approval-allowed.jsonl"));
        let thread = thread_of(&engine, &w).await;
        let (target, text) = match case {
            Case::SameAgent => (AgentId::QwenCode, "text"),
            Case::Empty => (AgentId::ClaudeCode, "  "),
            _ => (AgentId::ClaudeCode, "text"),
        };
        match case {
            Case::Archived => {
                hearth_core::store::Store::open(&w.db)
                    .unwrap()
                    .update_thread_status(&thread, hearth_core::store::ThreadStatus::Archived)
                    .unwrap();
            }
            Case::TurnAwaitingApproval => {
                engine.send_message(&thread, say("go")).await.unwrap();
                until(&mut rx, is_approval).await;
            }
            _ => {}
        }
        let before = hearth_core::store::Store::open(&w.db)
            .unwrap()
            .latest_agent_session(&thread)
            .unwrap()
            .unwrap();
        assert!(
            engine
                .start_handoff(&thread, target, text.into())
                .await
                .is_err(),
            "{case:?}"
        );
        let after = hearth_core::store::Store::open(&w.db)
            .unwrap()
            .latest_agent_session(&thread)
            .unwrap()
            .unwrap();
        assert_eq!(after.id, before.id, "{case:?}");
    }
}

fn usage_chunk(input: u32, output: u32) -> serde_json::Value {
    serde_json::json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"usage-session","update":{
        "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"},
        "_meta":{"usage":{"inputTokens":input,"outputTokens":output,"cachedReadTokens":3}}}}})
}

/// A qwen replay: one turn that reports usage once per entry of `chunks`.
fn usage_fixture(w: &World, chunks: &[(u32, u32)]) -> PathBuf {
    use serde_json::json;
    let models =
        json!({"currentModelId":"qwen-m","availableModels":[{"modelId":"qwen-m","name":"qwen-m"}]});
    let mut frames = vec![
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}),
        json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"usage-session","models":models}}),
    ];
    frames.extend(chunks.iter().map(|(i, o)| usage_chunk(*i, *o)));
    frames.push(json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}));
    let path = w.project.join("usage.jsonl");
    std::fs::write(
        &path,
        frames
            .iter()
            .map(|f| f.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    path
}

// Fails if usage is not attributed to the turn's own agent and model, a turn
// without usage drops out of the turn count, or a later usage event for the
// same turn is added to the earlier one instead of replacing it.
#[tokio::test]
async fn usage_is_attributed_per_agent_and_model_and_latest_event_wins() {
    let w = world();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![
                Registration {
                    id: AgentId::ClaudeCode,
                    label: "Claude Code",
                    adapter: Arc::new(claude_adapter(
                        &w,
                        "allow",
                        &fixtures.join("approval-allowed.jsonl"),
                        None,
                    )),
                },
                Registration {
                    id: AgentId::QwenCode,
                    label: "Qwen Code",
                    adapter: Arc::new(QwenAdapter(Arc::new(ReplayLauncher(usage_fixture(
                        &w,
                        &[(100, 5), (120, 40)],
                    ))))),
                },
            ],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    engine.list_agents().await;
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    for agent in [AgentId::ClaudeCode, AgentId::QwenCode] {
        let thread = engine
            .create_thread(&project.id, agent.clone())
            .await
            .unwrap()
            .id;
        engine.send_message(&thread, say("Replay")).await.unwrap();
        if agent == AgentId::ClaudeCode {
            let approval = until(&mut rx, is_approval).await;
            let AgentEvent::ApprovalRequest { request } = &approval.last().unwrap().event else {
                unreachable!()
            };
            engine
                .answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
                .await
                .unwrap();
        }
        until(&mut rx, is_end).await;
    }
    let rows = engine.usage_summary().unwrap();
    let by = |agent: AgentId| rows.iter().find(|r| r.agent == agent).unwrap();
    let qwen = by(AgentId::QwenCode);
    assert_eq!(
        (
            qwen.model.as_str(),
            qwen.turns,
            qwen.input_tokens,
            qwen.output_tokens,
            qwen.cache_read_tokens
        ),
        ("qwen-m", 1, 120, 40, 3)
    );
    let claude = by(AgentId::ClaudeCode);
    assert_eq!(
        (claude.model.as_str(), claude.turns),
        ("claude-haiku-5-5", 1)
    );
    assert!(claude.input_tokens > 0 && claude.output_tokens > 0);
}

// Fails if a stale preview is accepted, or loses staged edits after a hook rejects it.
#[tokio::test]
async fn staged_commit_preserves_reviewed_contents_and_refusals() {
    for scenario in ["commit", "stale", "hook"] {
        let w = world();
        init_git(&w);
        git_in(&w.project, &["config", "user.name", "Test"]);
        git_in(
            &w.project,
            &["config", "user.email", "test@example.invalid"],
        );
        let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
        let thread = thread_of(&engine, &w).await;
        std::fs::write(w.project.join("tracked"), "staged").unwrap();
        git_in(&w.project, &["add", "tracked"]);
        let review = engine.staged_review(&thread).unwrap();
        assert_eq!(review.files.len(), 1);
        assert_eq!(review.files[0].path, b"tracked");
        match scenario {
            "commit" => {}
            "stale" => {
                std::fs::write(w.project.join("tracked"), "changed").unwrap();
                git_in(&w.project, &["add", "tracked"]);
            }
            _ => {
                let hook = w.project.join(".git/hooks/pre-commit");
                std::fs::write(&hook, "#!/bin/sh\necho hook-refusal-reason\nexit 1\n").unwrap();
                std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let result = engine.commit_staged(&thread, &review, "test commit");
        if scenario == "commit" {
            let result = result.unwrap();
            assert_eq!(result.id, git_in(&w.project, &["rev-parse", "HEAD"]));
            assert_eq!(result.branch, review.branch);
            // Fails if an unchanged commit is flagged as hook-modified.
            assert!(!result.hooks_changed);
            assert_eq!(engine.push_review_required(&thread).unwrap(), None);
            assert_eq!(git_in(&w.project, &["show", "HEAD:tracked"]), "staged");
            assert_eq!(
                std::fs::read_to_string(w.project.join("tracked")).unwrap(),
                "staged"
            );
        } else {
            let error = result.unwrap_err();
            if scenario == "hook" {
                assert!(error.to_string().contains("hook-refusal-reason"));
            }
            let expected = if scenario == "stale" {
                "changed"
            } else {
                "staged"
            };
            assert_eq!(git_in(&w.project, &["show", ":tracked"]), expected);
            assert_eq!(git_in(&w.project, &["show", "HEAD:tracked"]), "base");
        }
    }
}

fn commit_all_world(w: &World) {
    init_git(w);
    git_in(&w.project, &["config", "user.name", "Test"]);
    git_in(
        &w.project,
        &["config", "user.email", "test@example.invalid"],
    );
}

// Fails if the review reads the index only: an unstaged edit and an untracked file must be
// listed and land in the commit, an ignored file must not, and review must not stage.
#[tokio::test]
async fn commit_takes_unstaged_and_untracked_changes_without_staging_on_review() {
    let w = world();
    commit_all_world(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&engine, &w).await;
    std::fs::write(w.project.join(".gitignore"), "ignored\n").unwrap();
    std::fs::write(w.project.join("tracked"), "edited").unwrap();
    std::fs::write(w.project.join("fresh"), "new").unwrap();
    std::fs::write(w.project.join("ignored"), "x").unwrap();
    let review = engine.staged_review(&thread).unwrap();
    let mut paths: Vec<_> = review.files.iter().map(|f| f.path.clone()).collect();
    paths.sort();
    assert_eq!(
        paths,
        vec![
            b".gitignore".to_vec(),
            b"fresh".to_vec(),
            b"tracked".to_vec()
        ]
    );
    // Fails if review writes the real index.
    assert_eq!(git_in(&w.project, &["diff", "--cached", "--name-only"]), "");
    engine.commit_staged(&thread, &review, "all").unwrap();
    assert_eq!(git_in(&w.project, &["show", "HEAD:tracked"]), "edited");
    assert_eq!(git_in(&w.project, &["show", "HEAD:fresh"]), "new");
    assert_eq!(
        git_in(&w.project, &["ls-tree", "-r", "--name-only", "HEAD"]),
        ".gitignore\nfresh\ntracked"
    );
}

// Fails if the review identity ignores unstaged content: an edit after review is stale.
#[tokio::test]
async fn commit_refuses_when_an_unstaged_edit_follows_the_review() {
    let w = world();
    commit_all_world(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&engine, &w).await;
    std::fs::write(w.project.join("tracked"), "first").unwrap();
    let review = engine.staged_review(&thread).unwrap();
    std::fs::write(w.project.join("tracked"), "second").unwrap();
    let error = engine.commit_staged(&thread, &review, "x").unwrap_err();
    assert!(error.to_string().contains("moved since the review"));
    assert_eq!(git_in(&w.project, &["show", "HEAD:tracked"]), "base");
    // Fails if `add -A` runs on the real index before the stale check.
    assert_eq!(git_in(&w.project, &["diff", "--cached", "--name-only"]), "");
}

// Fails if a clean checkout is reported as committable.
#[tokio::test]
async fn commit_with_no_changes_says_so() {
    let w = world();
    commit_all_world(&w);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&engine, &w).await;
    let review = engine.staged_review(&thread).unwrap();
    assert!(review.files.is_empty());
    let error = engine.commit_staged(&thread, &review, "x").unwrap_err();
    assert!(error.to_string().contains("no changes to commit"));
}

// Fails if a hook that re-stages a formatted file is not reported and marked for review.
#[tokio::test]
async fn commit_reports_hook_changes_and_requires_review() {
    let w = world();
    init_git(&w);
    git_in(&w.project, &["config", "user.name", "Test"]);
    git_in(
        &w.project,
        &["config", "user.email", "test@example.invalid"],
    );
    let hooks = w.home.join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    std::fs::write(
        &hook,
        "#!/bin/sh\nprintf formatted > tracked\ngit add tracked\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        w.home.join(".gitconfig"),
        format!("[core]\n hooksPath = {}\n", hooks.display()),
    )
    .unwrap();
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&engine, &w).await;
    std::fs::write(w.project.join("tracked"), "staged").unwrap();
    git_in(&w.project, &["add", "tracked"]);
    let review = engine.staged_review(&thread).unwrap();
    let result = engine
        .commit_staged(&thread, &review, "test commit")
        .unwrap();
    assert!(result.hooks_changed);
    assert_eq!(git_in(&w.project, &["show", "HEAD:tracked"]), "formatted");
    assert_eq!(
        engine.push_review_required(&thread).unwrap(),
        Some(result.id)
    );
}

fn configure_git_user(w: &World) {
    git_in(&w.project, &["config", "user.name", "Test"]);
    git_in(
        &w.project,
        &["config", "user.email", "test@example.invalid"],
    );
}

fn global_hook(w: &World, name: &str, body: &str) {
    let hooks = w.home.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join(name);
    std::fs::write(&hook, body).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        w.home.join(".gitconfig"),
        format!("[core]\n hooksPath = {}\n", hooks.display()),
    )
    .unwrap();
}

// Fails if a commit made during an in-progress merge is accepted.
#[tokio::test]
async fn commit_refused_while_merge_in_progress() {
    let w = world();
    init_git(&w);
    configure_git_user(&w);
    git_in(&w.project, &["checkout", "-q", "-b", "side"]);
    std::fs::write(w.project.join("other"), "side").unwrap();
    git_in(&w.project, &["add", "other"]);
    git_in(&w.project, &["commit", "-qm", "side"]);
    git_in(&w.project, &["checkout", "-q", "-"]);
    std::fs::write(w.project.join("tracked"), "main").unwrap();
    git_in(&w.project, &["add", "tracked"]);
    git_in(&w.project, &["commit", "-qm", "main"]);
    git_in(&w.project, &["merge", "--no-commit", "--no-ff", "side"]);
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&engine, &w).await;
    let review = engine.staged_review(&thread).unwrap();
    let before = git_in(&w.project, &["rev-parse", "HEAD"]);
    let error = engine
        .commit_staged(&thread, &review, "test commit")
        .unwrap_err();
    assert!(error.to_string().contains("merge is in progress"));
    assert_eq!(git_in(&w.project, &["rev-parse", "HEAD"]), before);
}

// Fails if a post-commit hook that moves HEAD leaves no review marker.
#[tokio::test]
async fn commit_with_moved_head_requires_review() {
    let w = world();
    init_git(&w);
    configure_git_user(&w);
    global_hook(&w, "post-commit", "#!/bin/sh\ngit reset --soft HEAD~1\n");
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&engine, &w).await;
    std::fs::write(w.project.join("tracked"), "staged").unwrap();
    git_in(&w.project, &["add", "tracked"]);
    let review = engine.staged_review(&thread).unwrap();
    engine
        .commit_staged(&thread, &review, "test commit")
        .unwrap_err();
    assert_eq!(
        engine.push_review_required(&thread).unwrap(),
        Some(git_in(&w.project, &["rev-parse", "HEAD"]))
    );
}

// Fails if another thread in the same checkout does not see the review marker.
#[tokio::test]
async fn review_marker_is_shared_by_threads_in_one_checkout() {
    let w = world();
    init_git(&w);
    configure_git_user(&w);
    global_hook(
        &w,
        "pre-commit",
        "#!/bin/sh\nprintf formatted > tracked\ngit add tracked\n",
    );
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let first = thread_of(&engine, &w).await;
    let second = thread_of(&engine, &w).await;
    std::fs::write(w.project.join("tracked"), "staged").unwrap();
    git_in(&w.project, &["add", "tracked"]);
    let review = engine.staged_review(&first).unwrap();
    let result = engine
        .commit_staged(&first, &review, "test commit")
        .unwrap();
    assert!(result.hooks_changed);
    assert_eq!(
        engine.push_review_required(&second).unwrap(),
        Some(result.id)
    );
}

// Fails if an archived thread can still commit.
#[tokio::test]
async fn archived_thread_cannot_commit() {
    let w = world();
    init_git(&w);
    git_in(&w.project, &["config", "user.name", "Test"]);
    git_in(
        &w.project,
        &["config", "user.email", "test@example.invalid"],
    );
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let thread = thread_of(&engine, &w).await;
    std::fs::write(w.project.join("tracked"), "staged").unwrap();
    git_in(&w.project, &["add", "tracked"]);
    let review = engine.staged_review(&thread).unwrap();
    engine.archive_thread(&thread).await.unwrap();
    assert!(
        engine
            .commit_staged(&thread, &review, "test commit")
            .is_err()
    );
    assert_eq!(git_in(&w.project, &["show", "HEAD:tracked"]), "base");
}

// Fails if a commit overlaps another thread's active turn in the same checkout.
#[tokio::test]
async fn commit_waits_for_another_thread_in_the_same_checkout() {
    let w = world();
    init_git(&w);
    git_in(&w.project, &["config", "user.name", "Test"]);
    git_in(
        &w.project,
        &["config", "user.email", "test@example.invalid"],
    );
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude/simple.jsonl");
    let gated = Arc::new(GatedClaude {
        adapter: claude_adapter(&w, "simple", &fixture, None),
        entered: Notify::new(),
        release: Notify::new(),
    });
    let (engine, mut events) = engine_with_claude(&w, gated.clone());
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let first = engine
        .create_thread(&project.id, AgentId::ClaudeCode)
        .await
        .unwrap()
        .id;
    let second = engine
        .create_thread(&project.id, AgentId::ClaudeCode)
        .await
        .unwrap()
        .id;
    std::fs::write(w.project.join("tracked"), "staged").unwrap();
    git_in(&w.project, &["add", "tracked"]);
    let review = engine.staged_review(&second).unwrap();
    let turn = tokio::spawn({
        let engine = engine.clone();
        async move { engine.send_message(&first, say("Replay")).await }
    });
    gated.entered.notified().await;
    assert!(
        engine
            .commit_staged(&second, &review, "test commit")
            .is_err()
    );
    gated.release.notify_one();
    turn.await.unwrap().unwrap();
    until(&mut events, is_end).await;
    engine
        .commit_staged(&second, &review, "test commit")
        .unwrap();
}

struct Ship {
    w: World,
    engine: Engine,
    thread: ThreadId,
    opened: Arc<std::sync::Mutex<Vec<String>>>,
    gh_dir: PathBuf,
}

const PR3: &str = "https://github.com/o/r/pull/3";
const PR7: &str = "https://github.com/o/r/pull/7";

const STUB_GH: &str = r#"#!/bin/sh
dir="${0%/*}"
printf '%s|' "$@" >> "$dir/gh.log"
echo >> "$dir/gh.log"
if [ "$1 $2" = "pr view" ]; then
  if [ -f "$dir/existing" ]; then cat "$dir/existing"; exit 0; fi
  echo "no pull requests found" >&2
  exit 1
fi
if [ "$1 $2" = "pr create" ]; then
  cat > "$dir/body.txt"
  cat "$dir/created"
  exit 0
fi
exit 2
"#;

/// A repo with a local bare `origin` (when `remote`), a stub `gh` and a
/// browser step that only records the link.
async fn ship_world(remote: bool) -> Ship {
    let w = world();
    init_git(&w);
    configure_git_user(&w);
    if remote {
        let bare = w.home.parent().unwrap().join("origin.git");
        std::fs::create_dir(&bare).unwrap();
        git_in(&bare, &["init", "--bare", "-q"]);
        git_in(
            &w.project,
            &["remote", "add", "origin", bare.to_str().unwrap()],
        );
    }
    let gh_dir = w.home.parent().unwrap().join("gh-stub");
    std::fs::create_dir(&gh_dir).unwrap();
    let gh = gh_dir.join("gh");
    std::fs::write(&gh, STUB_GH).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(gh_dir.join("created"), format!("{PR7}\n")).unwrap();
    let (engine, _) = engine(&w, fixture("acp-cancel.jsonl"));
    let opened = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = opened.clone();
    engine.set_ship_config(hearth_engine::ShipConfig {
        gh_program: Some(gh),
        open_url: Arc::new(move |url| {
            sink.lock().unwrap().push(url.to_owned());
            Ok(())
        }),
    });
    let thread = thread_of(&engine, &w).await;
    Ship {
        w,
        engine,
        thread,
        opened,
        gh_dir,
    }
}

fn remote_head(s: &Ship, branch: &str) -> String {
    let bare = s.w.home.parent().unwrap().join("origin.git");
    git_in(&bare, &["rev-parse", branch])
}

fn current_branch(s: &Ship) -> String {
    git_in(&s.w.project, &["symbolic-ref", "--short", "HEAD"])
}

// Fails if push does not reach the remote, does not set upstream, or a repeat push errors.
#[tokio::test]
async fn push_sends_branch_and_sets_upstream_and_repeats() {
    let s = ship_world(true).await;
    let branch = current_branch(&s);
    for _ in 0..2 {
        let result = s.engine.push_branch(&s.thread).unwrap();
        assert_eq!(result.remote, "origin");
        assert_eq!(result.branch, branch);
        assert_eq!(result.head, git_in(&s.w.project, &["rev-parse", "HEAD"]));
    }
    assert_eq!(
        remote_head(&s, &branch),
        git_in(&s.w.project, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git_in(
            &s.w.project,
            &["config", &format!("branch.{branch}.remote")]
        ),
        "origin"
    );
}

// Fails if a hook-changed commit can be pushed before it is reviewed, or the review does not clear it.
#[tokio::test]
async fn push_refused_while_hook_commit_unreviewed() {
    let s = ship_world(true).await;
    global_hook(
        &s.w,
        "pre-commit",
        "#!/bin/sh\nprintf formatted > tracked\ngit add tracked\n",
    );
    std::fs::write(s.w.project.join("tracked"), "staged").unwrap();
    git_in(&s.w.project, &["add", "tracked"]);
    let review = s.engine.staged_review(&s.thread).unwrap();
    let commit = s
        .engine
        .commit_staged(&s.thread, &review, "change")
        .unwrap();
    assert!(commit.hooks_changed);
    let error = s.engine.push_branch(&s.thread).unwrap_err();
    assert!(error.to_string().contains("Review the hook-changed commit"));
    let pending = s.engine.pending_push_review(&s.thread).unwrap().unwrap();
    assert_eq!(pending.commit, commit.id);
    assert_eq!(pending.files.len(), 1);
    assert_eq!(pending.files[0].path, b"tracked");
    // A stale id must not clear a marker that names another commit.
    assert!(
        s.engine
            .confirm_push_review(&s.thread, &"0".repeat(40))
            .is_err()
    );
    assert!(s.engine.push_branch(&s.thread).is_err());
    // Fails if another commit can bury the unreviewed hook-changed one.
    std::fs::write(s.w.project.join("tracked"), "more").unwrap();
    git_in(&s.w.project, &["add", "tracked"]);
    let review = s.engine.staged_review(&s.thread).unwrap();
    let error = s
        .engine
        .commit_staged(&s.thread, &review, "again")
        .unwrap_err();
    assert!(
        error.to_string().contains("before committing again"),
        "{error}"
    );
    s.engine.confirm_push_review(&s.thread, &commit.id).unwrap();
    assert_eq!(s.engine.pending_push_review(&s.thread).unwrap(), None);
    // Allowed once reviewed (the hook marks this new commit for review again).
    let again = s.engine.commit_staged(&s.thread, &review, "again").unwrap();
    s.engine.confirm_push_review(&s.thread, &again.id).unwrap();
    s.engine.push_branch(&s.thread).unwrap();
}

// Fails if push proceeds on a detached HEAD or without a remote.
#[tokio::test]
async fn push_refused_when_detached_or_without_remote() {
    for (remote, detach, expected) in [
        (true, true, "detached"),
        (false, false, "No remote named `origin`"),
    ] {
        let s = ship_world(remote).await;
        if detach {
            git_in(&s.w.project, &["checkout", "-q", "--detach"]);
        }
        let error = s.engine.push_branch(&s.thread).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
}

// Fails if a pull request can be opened for a branch whose latest commit is not on the remote.
#[tokio::test]
async fn open_pr_refused_before_push() {
    let s = ship_world(true).await;
    let error = s.engine.open_pr(&s.thread, "Title", "Body").unwrap_err();
    assert!(error.to_string().contains("Push this branch first"));
    s.engine.push_branch(&s.thread).unwrap();
    std::fs::write(s.w.project.join("tracked"), "newer").unwrap();
    git_in(&s.w.project, &["commit", "-qam", "newer"]);
    assert!(s.engine.open_pr(&s.thread, "Title", "Body").is_err());
    assert!(!s.gh_dir.join("gh.log").exists());
}

// Fails if an existing pull request is not reused, or a second one is created.
#[tokio::test]
async fn open_pr_reuses_existing_pull_request() {
    let s = ship_world(true).await;
    s.engine.push_branch(&s.thread).unwrap();
    std::fs::write(s.gh_dir.join("existing"), format!("OPEN\t{PR3}\n")).unwrap();
    let pr = s.engine.open_pr(&s.thread, "Title", "Body").unwrap();
    assert_eq!(pr.url, PR3);
    assert!(!pr.created);
    let log = std::fs::read_to_string(s.gh_dir.join("gh.log")).unwrap();
    assert!(!log.contains("pr|create"));
    assert_eq!(
        *s.opened.lock().unwrap(),
        vec!["https://github.com/o/r/pull/3"]
    );
}

// Fails if a closed or merged pull request is reused instead of creating a new one.
#[tokio::test]
async fn pr_closed_or_merged_existing_is_not_reused() {
    for state in ["MERGED", "CLOSED"] {
        let s = ship_world(true).await;
        s.engine.push_branch(&s.thread).unwrap();
        std::fs::write(s.gh_dir.join("existing"), format!("{state}\t{PR3}\n")).unwrap();
        let pr = s.engine.open_pr(&s.thread, "Title", "Body").unwrap();
        assert!(pr.created, "{state}");
        assert_eq!(pr.url, PR7);
    }
}

// Fails if a branch named like a git option can be pushed.
#[tokio::test]
async fn push_refused_for_branch_starting_with_dash() {
    let s = ship_world(true).await;
    git_in(&s.w.project, &["symbolic-ref", "HEAD", "refs/heads/-x"]);
    let error = s.engine.push_branch(&s.thread).unwrap_err();
    assert!(error.to_string().contains("starts with `-`"), "{error}");
}

// Fails if a push error repeats a password embedded in a URL that Git or a hook printed.
#[tokio::test]
async fn push_error_hides_remote_url_credentials() {
    let s = ship_world(true).await;
    // The reserved .invalid host never resolves; the hook only prints the URL and refuses.
    global_hook(
        &s.w,
        "pre-push",
        "#!/bin/sh\necho 'cannot reach ssh://user:secret@remote.invalid/x.git' >&2\nexit 1\n",
    );
    let error = s.engine.push_branch(&s.thread).unwrap_err().to_string();
    assert!(error.contains("ssh://***@remote.invalid"), "{error}");
    assert!(!error.contains("secret"), "{error}");
}

// Fails if the pushed ref is not the HEAD that was resolved before the push.
#[tokio::test]
async fn push_sends_the_reviewed_head_and_returns_it() {
    let s = ship_world(true).await;
    let before = git_in(&s.w.project, &["rev-parse", "HEAD"]);
    let result = s.engine.push_branch(&s.thread).unwrap();
    assert_eq!(result.head, before);
    assert_eq!(remote_head(&s, &result.branch), before);
}

// Fails if create drops the head branch, the title, or the body on stdin.
#[tokio::test]
async fn open_pr_creates_with_head_title_and_body_on_stdin() {
    let s = ship_world(true).await;
    let branch = current_branch(&s);
    s.engine.push_branch(&s.thread).unwrap();
    let pr = s
        .engine
        .open_pr(&s.thread, "My title", "Line one\nLine two")
        .unwrap();
    assert!(pr.created);
    assert_eq!(pr.url, "https://github.com/o/r/pull/7");
    let log = std::fs::read_to_string(s.gh_dir.join("gh.log")).unwrap();
    assert!(log.contains(&format!("pr|create|--head|{branch}|--title|My title|")));
    assert_eq!(
        std::fs::read_to_string(s.gh_dir.join("body.txt")).unwrap(),
        "Line one\nLine two"
    );
    assert_eq!(
        *s.opened.lock().unwrap(),
        vec!["https://github.com/o/r/pull/7"]
    );
}

// Fails if the browser step runs for a link that is not a GitHub pull request.
#[tokio::test]
async fn open_pr_browser_only_for_github_pull_links() {
    for (link, opens) in [
        (PR7, true),
        ("https://evil.invalid/o/r/pull/7", false),
        // The "/files" suffix is the rejected part.
        (format!("{PR7}/files").as_str(), false),
        ("https://github.com/./r/pull/7", false),
        ("https://github.com/o/../pull/7", false),
        ("file:///etc/passwd", false),
    ] {
        let s = ship_world(true).await;
        s.engine.push_branch(&s.thread).unwrap();
        std::fs::write(s.gh_dir.join("created"), format!("{link}\n")).unwrap();
        if link.starts_with("file:") {
            // The create step only trusts https links in gh's output.
            assert!(s.engine.open_pr(&s.thread, "T", "B").is_err());
        } else {
            s.engine.open_pr(&s.thread, "T", "B").unwrap();
        }
        assert_eq!(s.opened.lock().unwrap().len(), usize::from(opens), "{link}");
    }
}

// Fails if any thread can open a link Hearth did not itself get for that thread.
#[tokio::test]
async fn open_pull_request_opens_only_the_threads_own_link() {
    let s = ship_world(true).await;
    assert!(s.engine.open_pull_request(&s.thread).is_err());
    assert!(s.opened.lock().unwrap().is_empty());
    s.engine.push_branch(&s.thread).unwrap();
    s.engine.open_pr(&s.thread, "T", "B").unwrap();
    s.opened.lock().unwrap().clear();
    s.engine.open_pull_request(&s.thread).unwrap();
    assert_eq!(*s.opened.lock().unwrap(), vec![PR7.to_string()]);
    s.opened.lock().unwrap().clear();
    let other = ThreadId::new();
    assert!(s.engine.open_pull_request(&other).is_err());
    assert!(s.opened.lock().unwrap().is_empty());
}

// Fails if a missing gh gives anything but the install instruction.
#[tokio::test]
async fn open_pr_without_gh_says_how_to_install() {
    let s = ship_world(true).await;
    s.engine.push_branch(&s.thread).unwrap();
    s.engine.set_ship_config(hearth_engine::ShipConfig {
        gh_program: Some(s.gh_dir.join("missing")),
        ..Default::default()
    });
    let error = s.engine.open_pr(&s.thread, "T", "B").unwrap_err();
    assert!(error.to_string().contains("Install GitHub CLI (gh)"));
}

/// Wraps the Qwen adapter and keeps the MCP helper command each session was offered
/// and how many prompts reached the agent.
struct McpRecording {
    inner: QwenAdapter,
    offered: std::sync::Mutex<Vec<McpServerSpec>>,
    prompts: Arc<std::sync::atomic::AtomicUsize>,
}

/// Counts the prompts sent to the wrapped session.
struct CountingSession {
    inner: Arc<dyn AgentSession>,
    prompts: Arc<std::sync::atomic::AtomicUsize>,
}

impl AgentSession for CountingSession {
    fn prompt(&self, input: UserInput) -> AgentFuture<'_, Result<Box<dyn AgentStream>, String>> {
        self.prompts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.prompt(input)
    }
    fn reopen_after_forced_end(&self) -> bool {
        self.inner.reopen_after_forced_end()
    }
    fn turn_completed(&self) {
        self.inner.turn_completed();
    }
    fn is_own_mcp_request(&self, request: &ApprovalRequest, server: &str) -> bool {
        self.inner.is_own_mcp_request(request, server)
    }
    fn answer_approval<'a>(
        &'a self,
        request: &'a ApprovalRequest,
        decision: ApprovalDecision,
    ) -> AgentFuture<'a, Result<(), String>> {
        self.inner.answer_approval(request, decision)
    }
    fn cancel(&self) -> AgentFuture<'_, Result<(), String>> {
        self.inner.cancel()
    }
}

impl AgentAdapter for McpRecording {
    fn availability(&self) -> AgentFuture<'_, AgentStatus> {
        self.inner.availability()
    }

    fn open_session<'a>(
        &'a self,
        cwd: &'a Path,
        resume_id: Option<&'a str>,
        passthrough: &'a [String],
        mcp: Option<&'a McpServerSpec>,
        profile_dir: Option<&'a Path>,
    ) -> AgentFuture<'a, Result<OpenSession, String>> {
        self.offered.lock().unwrap().extend(mcp.cloned());
        let prompts = self.prompts.clone();
        let opened = self
            .inner
            .open_session(cwd, resume_id, passthrough, mcp, profile_dir);
        Box::pin(async move {
            let mut opened = opened.await?;
            opened.session = Arc::new(CountingSession {
                inner: opened.session,
                prompts,
            });
            Ok(opened)
        })
    }
}

/// Opens each new agent session on the next fixture (the last one repeats).
struct SequenceLauncher {
    fixtures: Vec<PathBuf>,
    opened: std::sync::atomic::AtomicUsize,
}

impl AgentLauncher for SequenceLauncher {
    fn spawn_config(&self, cwd: &Path, passthrough: &[String]) -> Result<SpawnConfig, String> {
        let n = self
            .opened
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let fixture = self.fixtures[n.min(self.fixtures.len() - 1)].clone();
        ReplayLauncher(fixture).spawn_config(cwd, passthrough)
    }
}

/// An engine with the MCP helper enabled and a worktree thread with one running turn.
async fn mcp_thread(
    w: &World,
) -> (
    Engine,
    Arc<McpRecording>,
    ThreadId,
    PathBuf,
    mpsc::UnboundedReceiver<ThreadEventPayload>,
) {
    mcp_thread_with(w, &["acp-cancel.jsonl"]).await
}

/// `mcp_thread`, the n-th agent session replaying `fixtures[n]`. The helper
/// reports ready as soon as the session is offered its command, as a real one does.
async fn mcp_thread_with(
    w: &World,
    fixtures: &[&str],
) -> (
    Engine,
    Arc<McpRecording>,
    ThreadId,
    PathBuf,
    mpsc::UnboundedReceiver<ThreadEventPayload>,
) {
    let (engine, adapter, thread, checkout, rx) = mcp_engine(w, fixtures).await;
    let ready = report_ready_when_offered(&adapter, None);
    // With no bridge the session is never offered the helper: the send ends first.
    let result = {
        let mut sent = std::pin::pin!(engine.send_message(&thread, say("count")));
        tokio::select! {
            result = &mut sent => result,
            () = ready => sent.await,
        }
    };
    result.unwrap();
    (engine, adapter, thread, checkout, rx)
}

/// Waits (by yielding, no clock) until the session was offered the helper, then
/// sends the ready line with `token` (the right one when `None`).
async fn report_ready_when_offered(adapter: &McpRecording, token: Option<&str>) {
    let spec = offered_spec(adapter).await;
    let reply = bridge_line(
        &spec,
        serde_json::json!({"token": token.map_or_else(|| token_of(&spec), str::to_owned), "ready": true}),
    )
    .await;
    assert_eq!(reply["ok"], token.is_none(), "{reply}");
}

async fn offered_spec(adapter: &McpRecording) -> McpServerSpec {
    loop {
        if let Some(spec) = adapter.offered.lock().unwrap().first().cloned() {
            return spec;
        }
        tokio::task::yield_now().await;
    }
}

/// An engine with the MCP helper enabled and a worktree thread; nothing sent yet.
async fn mcp_engine(
    w: &World,
    fixtures: &[&str],
) -> (
    Engine,
    Arc<McpRecording>,
    ThreadId,
    PathBuf,
    mpsc::UnboundedReceiver<ThreadEventPayload>,
) {
    mcp_engine_in(w, fixtures, Some("HEAD".into())).await
}

/// `mcp_engine`; `base: None` makes a thread that works in the project folder.
async fn mcp_engine_in(
    w: &World,
    fixtures: &[&str],
    base: Option<String>,
) -> (
    Engine,
    Arc<McpRecording>,
    ThreadId,
    PathBuf,
    mpsc::UnboundedReceiver<ThreadEventPayload>,
) {
    init_git(w);
    let adapter = Arc::new(McpRecording {
        inner: QwenAdapter(Arc::new(SequenceLauncher {
            fixtures: fixtures.iter().map(|f| fixture(f)).collect(),
            opened: Default::default(),
        })),
        offered: Default::default(),
        prompts: Default::default(),
    });
    let (tx, rx) = mpsc::unbounded_channel();
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![Registration {
                id: AgentId::QwenCode,
                label: "Qwen Code",
                adapter: adapter.clone(),
            }],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    engine.set_mcp_helper(
        "/opt/hearth/hearth-desktop".into(),
        vec!["--hearth-mcp".into()],
    );
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let thread = engine
        .create_thread_in(&project.id, AgentId::QwenCode, base)
        .await
        .unwrap();
    let checkout = PathBuf::from(
        hearth_core::store::Store::open(&w.db)
            .unwrap()
            .get_thread(&thread.id)
            .unwrap()
            .cwd,
    );
    (engine, adapter, thread.id, checkout, rx)
}

/// Talks to the bridge the way the helper does: one JSON line out, one back.
async fn ask_bridge(spec: &McpServerSpec, token: Option<&str>, tool: &str) -> serde_json::Value {
    ask_bridge_with(spec, token, tool, serde_json::json!({})).await
}

async fn ask_bridge_with(
    spec: &McpServerSpec,
    token: Option<&str>,
    tool: &str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    let request = serde_json::json!({
        "token": token.map_or_else(|| token_of(spec), str::to_owned),
        "tool": tool,
        "arguments": arguments,
    });
    bridge_line(spec, request).await
}

/// Sends one request line to the bridge and returns its one-line answer.
async fn bridge_line(spec: &McpServerSpec, request: serde_json::Value) -> serde_json::Value {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let value = |flag: &str| {
        let at = spec.args.iter().position(|a| a == flag).unwrap();
        spec.args[at + 1].clone()
    };
    let stream = tokio::net::UnixStream::connect(value("--socket"))
        .await
        .unwrap();
    let (read, mut write) = stream.into_split();
    write
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    BufReader::new(read).read_line(&mut line).await.unwrap();
    serde_json::from_str(&line).unwrap()
}

/// Yields until the engine has stored the turn and is at (or past) the prompt
/// step: from there to the prompt call there is no await, so a prompt that is
/// not held has been counted by the time this returns.
async fn until_turn_started(w: &World, thread: &ThreadId) {
    loop {
        let status = hearth_core::store::Store::open(&w.db)
            .unwrap()
            .get_thread(thread)
            .unwrap()
            .status;
        if status == hearth_core::store::ThreadStatus::Running {
            return;
        }
        tokio::task::yield_now().await;
    }
}

fn prompts_sent(adapter: &McpRecording) -> usize {
    adapter.prompts.load(std::sync::atomic::Ordering::SeqCst)
}

// Fails if the first prompt goes out before the helper reported ready (agents that
// register tools late would then miss Hearth's tools), or does not go once it did.
#[tokio::test]
async fn mcp_first_prompt_waits_for_the_ready_line() {
    let w = world();
    let (engine, adapter, thread, _, mut rx) = mcp_engine(&w, &["acp-cancel.jsonl"]).await;
    engine.set_mcp_ready_wait(Duration::from_secs(3600));
    engine.set_mcp_ready_settle(Duration::ZERO);
    let held = async {
        let spec = offered_spec(&adapter).await;
        until_turn_started(&w, &thread).await;
        ask_bridge(&spec, None, "thread_info").await;
        assert_eq!(
            prompts_sent(&adapter),
            0,
            "the prompt went out before ready"
        );
        report_ready_when_offered(&adapter, None).await;
    };
    let (sent, ()) = tokio::join!(engine.send_message(&thread, say("count")), held);
    sent.unwrap();
    assert_eq!(
        prompts_sent(&adapter),
        1,
        "the prompt did not go after ready"
    );
    until(&mut rx, |_| true).await;
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if a missing ready line holds the first prompt forever.
#[tokio::test]
async fn mcp_first_prompt_goes_after_the_bound_without_a_ready_line() {
    let w = world();
    let (engine, adapter, thread, _, mut rx) = mcp_engine(&w, &["acp-cancel.jsonl"]).await;
    engine.set_mcp_ready_wait(Duration::from_millis(50));
    engine.send_message(&thread, say("count")).await.unwrap();
    assert_eq!(prompts_sent(&adapter), 1);
    until(&mut rx, |_| true).await;
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if a ready line with the wrong token releases the wait, or Stop during the
// wait does not end it.
#[tokio::test]
async fn mcp_wrong_token_ready_line_does_not_release_and_stop_ends_the_wait() {
    let w = world();
    let (engine, adapter, thread, _, _rx) = mcp_engine(&w, &["acp-cancel.jsonl"]).await;
    engine.set_mcp_ready_wait(Duration::from_secs(3600));
    let held = async {
        until_turn_started(&w, &thread).await;
        report_ready_when_offered(&adapter, Some("wrong-token")).await;
        assert_eq!(
            prompts_sent(&adapter),
            0,
            "a wrong token released the prompt"
        );
        engine.cancel_turn(&thread).await.unwrap();
    };
    let (sent, ()) = tokio::join!(engine.send_message(&thread, say("count")), held);
    sent.unwrap();
    assert_eq!(prompts_sent(&adapter), 0, "Stop did not end the wait");
}

// Fails if the prompt goes out right at the ready line instead of after the settle
// (the settle is made endless here, so only Stop ends it).
#[tokio::test]
async fn mcp_first_prompt_waits_the_settle_after_the_ready_line() {
    let w = world();
    let (engine, adapter, thread, _, _rx) = mcp_engine(&w, &["acp-cancel.jsonl"]).await;
    engine.set_mcp_ready_wait(Duration::from_secs(3600));
    engine.set_mcp_ready_settle(Duration::from_secs(3600));
    let held = async {
        until_turn_started(&w, &thread).await;
        report_ready_when_offered(&adapter, None).await;
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        assert_eq!(prompts_sent(&adapter), 0, "the prompt skipped the settle");
        engine.cancel_turn(&thread).await.unwrap();
    };
    let (sent, ()) = tokio::join!(engine.send_message(&thread, say("count")), held);
    sent.unwrap();
    assert_eq!(prompts_sent(&adapter), 0);
}

fn token_of(spec: &McpServerSpec) -> String {
    spec.env
        .iter()
        .find(|(k, _)| k == "HEARTH_MCP_TOKEN")
        .map(|(_, v)| v.clone())
        .unwrap()
}

fn socket_of(spec: &McpServerSpec) -> PathBuf {
    let at = spec.args.iter().position(|a| a == "--socket").unwrap();
    PathBuf::from(&spec.args[at + 1])
}

// Fails if thread_info returns null branch/changes for a thread working in the project
// folder, or errors on a detached HEAD.
#[tokio::test]
async fn mcp_thread_info_reports_branch_and_uncommitted_changes_in_the_repo() {
    for detach in [false, true] {
        let w = world();
        let (engine, adapter, thread, checkout, _rx) =
            mcp_engine_in(&w, &["acp-cancel.jsonl"], None).await;
        std::fs::write(checkout.join("tracked"), "edited").unwrap();
        std::fs::write(checkout.join("staged"), "s").unwrap();
        git_in(&checkout, &["add", "staged"]);
        std::fs::write(checkout.join("loose"), "u").unwrap();
        let on_branch = git_in(&checkout, &["symbolic-ref", "--short", "HEAD"]);
        if detach {
            git_in(&checkout, &["checkout", "-q", "--detach"]);
        }
        let expected = (!detach).then_some(on_branch);
        let spec = in_repo_session(&engine, &adapter, &thread).await;
        let info = thread_info_of(&spec).await;
        assert!(info["worktree_path"].is_null());
        assert_eq!(info["branch"].as_str().map(str::to_owned), expected);
        let mut files: Vec<(String, String)> = info["changed_files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["path"].as_str().unwrap().to_owned(),
                    f["status"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        files.sort();
        let want = [("loose", "A"), ("staged", "A"), ("tracked", "M")]
            .map(|(p, s)| (p.to_owned(), s.to_owned()));
        assert_eq!(files, want, "{info}");
    }
}

async fn in_repo_session(
    engine: &Engine,
    adapter: &McpRecording,
    thread: &ThreadId,
) -> McpServerSpec {
    let ready = report_ready_when_offered(adapter, None);
    let (sent, ()) = tokio::join!(engine.send_message(thread, say("count")), ready);
    sent.unwrap();
    adapter.offered.lock().unwrap()[0].clone()
}

async fn thread_info_of(spec: &McpServerSpec) -> serde_json::Value {
    let reply = ask_bridge(spec, None, "thread_info").await;
    assert_eq!(reply["ok"], true, "{reply}");
    reply["result"].clone()
}

// Fails if thread_info runs git in a folder the file-access guard refuses
// (here the project path now resolves somewhere else).
#[tokio::test]
async fn mcp_thread_info_is_null_when_the_guard_refuses_the_checkout() {
    let w = world();
    let (engine, adapter, thread, checkout, _rx) =
        mcp_engine_in(&w, &["acp-cancel.jsonl"], None).await;
    std::fs::write(checkout.join("loose"), "u").unwrap();
    let spec = in_repo_session(&engine, &adapter, &thread).await;
    let moved = checkout.with_extension("moved");
    std::fs::rename(&checkout, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &checkout).unwrap();
    let info = thread_info_of(&spec).await;
    assert!(
        info["branch"].is_null() && info["changed_files"].is_null(),
        "{info}"
    );
}

// Fails if thread_info does not report the thread's worktree, branch and changed file,
// or the call is missing from the transcript.
#[tokio::test]
async fn mcp_thread_info_reports_the_worktree_and_is_logged() {
    let w = world();
    let (engine, adapter, thread, checkout, _rx) = mcp_thread(&w).await;
    std::fs::write(checkout.join("new"), "fresh\n").unwrap();
    let spec = adapter.offered.lock().unwrap()[0].clone();
    assert_eq!(spec.command, "/opt/hearth/hearth-desktop");
    assert_eq!(spec.args[0], "--hearth-mcp");
    // Fails if the token is on argv, where any same-user process can read it.
    let token = token_of(&spec);
    assert!(!token.is_empty() && !spec.args.iter().any(|a| a.contains(&token)));
    assert!(spec.name.starts_with("hearth_") && spec.name.len() == "hearth_".len() + 8);

    let reply = ask_bridge(&spec, None, "thread_info").await;
    assert_eq!(reply["ok"], true, "{reply}");
    let info = &reply["result"];
    assert_eq!(info["worktree_path"], checkout.to_str().unwrap());
    assert!(info["branch"].as_str().unwrap().starts_with("hearth/"));
    let files = info["changed_files"].as_array().unwrap();
    assert!(files.iter().any(|f| f["path"] == "new"), "{info}");

    let handoff = ask_bridge(&spec, None, "handoff").await;
    assert_eq!(handoff["ok"], false);

    let events = engine.load_thread(&thread).unwrap().turns[0].events.clone();
    let calls: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolStart { tool, .. } => Some(tool.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(calls, ["hearth.thread_info", "hearth.handoff"]);
    assert!(matches!(
        events.iter().find_map(|e| match e {
            AgentEvent::ToolEnd { status, .. } => Some(*status),
            _ => None,
        }),
        Some(hearth_protocol::ToolStatus::Completed)
    ));
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if a call with a wrong or empty token is answered, or is written to the transcript.
#[tokio::test]
async fn mcp_bridge_refuses_a_wrong_token() {
    let w = world();
    let (engine, adapter, thread, _, _rx) = mcp_thread(&w).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    for token in ["", "not-the-token"] {
        let reply = ask_bridge(&spec, Some(token), "thread_info").await;
        assert_eq!(
            reply,
            serde_json::json!({"ok": false, "error": "Not authorized."})
        );
    }
    let events = engine.load_thread(&thread).unwrap().turns[0].events.clone();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolStart { .. }))
    );
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if the socket is readable by others, or outlives the session (eviction or shutdown).
#[tokio::test]
async fn mcp_socket_is_private_and_removed_when_the_session_ends() {
    let w = world();
    let (engine, adapter, thread, _, mut rx) = mcp_thread(&w).await;
    let socket = socket_of(&adapter.offered.lock().unwrap()[0]);
    assert!(socket.starts_with(w.db.parent().unwrap().canonicalize().unwrap()));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&socket), 0o600);
    assert_eq!(mode(socket.parent().unwrap()), 0o700);

    engine.cancel_turn(&thread).await.unwrap();
    until(&mut rx, is_end).await;
    engine.archive_thread(&thread).await.unwrap();
    assert!(
        !socket.exists(),
        "socket left after the session was evicted"
    );

    engine.restore_thread(&thread).unwrap();
    engine.send_message(&thread, say("again")).await.unwrap();
    let second = socket_of(adapter.offered.lock().unwrap().last().unwrap());
    assert!(second.exists());
    engine.shutdown().await;
    assert!(!second.exists(), "socket left after the engine shut down");
}

// Fails if the config file an adapter wrote for the session (it holds the token) outlives it.
#[tokio::test]
async fn mcp_config_file_is_removed_when_the_session_ends() {
    let w = world();
    let (engine, adapter, thread, _, mut rx) = mcp_thread(&w).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    std::fs::write(&spec.config_path, "{}").unwrap();
    engine.cancel_turn(&thread).await.unwrap();
    until(&mut rx, is_end).await;
    engine.archive_thread(&thread).await.unwrap();
    assert!(!spec.config_path.exists());
}

// Fails if an agent's thread_info call cancels an open Changes review.
#[tokio::test]
async fn mcp_thread_info_leaves_an_open_changes_review_alone() {
    let w = world();
    let (engine, adapter, thread, checkout, _rx) = mcp_thread(&w).await;
    std::fs::write(checkout.join("new"), "fresh\n").unwrap();
    let review = engine
        .worktree_diff_files(&thread, &engine.start_worktree_review(&thread))
        .await
        .unwrap()
        .unwrap();
    let spec = adapter.offered.lock().unwrap()[0].clone();
    let reply = ask_bridge(&spec, None, "thread_info").await;
    assert_eq!(reply["ok"], true, "{reply}");
    let file = review.files.iter().find(|f| f.path == "new").unwrap();
    assert!(
        engine
            .worktree_diff_file(&thread, &review.id, &file.id)
            .await
            .unwrap()
            .is_some()
    );
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if a bridge that cannot be set up is silent instead of shown in the transcript.
#[tokio::test]
async fn unavailable_mcp_bridge_is_reported_in_the_transcript() {
    let w = world();
    // A file where the socket folder should be.
    std::fs::write(w.db.parent().unwrap().join("mcp"), "").unwrap();
    let (engine, adapter, thread, _, mut rx) = mcp_thread(&w).await;
    assert!(adapter.offered.lock().unwrap().is_empty());
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Error { .. })).await;
    let AgentEvent::Error { message } = &seen.last().unwrap().event else {
        unreachable!()
    };
    assert!(
        message.starts_with("Hearth's local tools are unavailable for this session: "),
        "{message}"
    );
    assert!(!message.contains(w.db.parent().unwrap().to_str().unwrap()));
    engine.cancel_turn(&thread).await.unwrap();
}

fn handoff_args(target: &str, task: &str, notes: &str) -> serde_json::Value {
    serde_json::json!({"target_agent": target, "task": task, "context_notes": notes})
}

/// The next event of another thread than `thread`.
async fn until_other_thread(
    rx: &mut mpsc::UnboundedReceiver<ThreadEventPayload>,
    thread: &ThreadId,
) -> ThreadId {
    loop {
        let p = tokio::time::timeout(Duration::from_secs(30), rx.recv())
            .await
            .expect("timed out waiting for the sub-thread")
            .expect("sink closed");
        if p.thread_id != *thread {
            return p.thread_id;
        }
    }
}

fn stored_threads(w: &World) -> Vec<hearth_core::store::Thread> {
    let store = hearth_core::store::Store::open(&w.db).unwrap();
    let project = store.list_projects().unwrap().remove(0);
    store.list_threads(&project.id).unwrap()
}

fn approval_in(events: &[ThreadEventPayload]) -> hearth_protocol::ApprovalRequest {
    match &events.last().unwrap().event {
        AgentEvent::ApprovalRequest { request } => request.clone(),
        other => panic!("not an approval: {other:?}"),
    }
}

// Fails if an approved hand-off is not one Hearth approval on the caller, a same-checkout
// sub-thread for the target with task and notes, and the child's final text as the reply.
#[tokio::test]
async fn handoff_runs_a_same_checkout_sub_thread_after_one_approval() {
    let w = world();
    let (engine, adapter, thread, checkout, mut rx) =
        mcp_thread_with(&w, &["acp-cancel.jsonl", "acp-handoff-child.jsonl"]).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    let call = tokio::spawn(async move {
        ask_bridge_with(
            &spec,
            None,
            "handoff",
            handoff_args("qwen-code", "Write the docs\nand the index", "use markdown"),
        )
        .await
    });
    let shown = until(&mut rx, is_approval).await;
    assert_eq!(shown.last().unwrap().thread_id, thread);
    let request = approval_in(&shown);
    assert_eq!(request.tool, "hearth.handoff");
    assert_eq!(request.title, "Hand off to Qwen Code");
    assert!(request.detail.contains("Write the docs") && request.detail.contains("use markdown"));
    let kinds: Vec<_> = request.options.iter().map(|o| o.kind).collect();
    assert_eq!(
        kinds,
        [
            hearth_protocol::ApprovalOptionKind::AllowOnce,
            hearth_protocol::ApprovalOptionKind::RejectOnce
        ]
    );
    assert!(
        engine
            .answer_approval(&thread, &request.id, ApprovalDecision::AllowForThread)
            .await
            .is_err()
    );
    engine
        .answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();

    let reply = call.await.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"], "child says done");

    let threads = stored_threads(&w);
    let child = threads
        .iter()
        .find(|t| t.parent_thread_id.as_deref() == Some(thread.0.as_str()))
        .expect("no sub-thread");
    let parent = threads.iter().find(|t| t.id == thread).unwrap();
    assert_eq!(child.cwd, checkout.to_str().unwrap());
    assert_eq!(child.worktree_path, parent.worktree_path);
    assert_eq!(child.branch, parent.branch);
    assert_eq!(child.title, "Hand-off: Write the docs");
    let snapshot = engine.load_thread(&child.id).unwrap();
    assert_eq!(snapshot.thread.agent, AgentId::QwenCode);
    assert_eq!(snapshot.thread.parent_thread_id.as_ref(), Some(&thread));
    let UserInput::Text { text } = &snapshot.turns[0].input;
    assert_eq!(
        text,
        "Write the docs\nand the index\n\nContext from Qwen Code:\nuse markdown"
    );

    let events = engine.load_thread(&thread).unwrap().turns[0].events.clone();
    let title = events.iter().find_map(|e| match e {
        AgentEvent::ToolStart { tool, title, .. } if tool == "hearth.handoff" => {
            Some(title.clone())
        }
        _ => None,
    });
    assert_eq!(
        title.as_deref(),
        Some("Hearth hand-off to qwen-code: Write the docs")
    );
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::ToolOutput { text, .. } if text == "child says done"
    )));
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if a declined hand-off still creates a sub-thread or is not logged as failed.
#[tokio::test]
async fn handoff_declined_creates_nothing_and_is_logged() {
    let w = world();
    let (engine, adapter, thread, _, mut rx) =
        mcp_thread_with(&w, &["acp-cancel.jsonl", "acp-handoff-child.jsonl"]).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    let call = tokio::spawn(async move {
        ask_bridge_with(
            &spec,
            None,
            "handoff",
            handoff_args("qwen-code", "Do it", ""),
        )
        .await
    });
    let request = approval_in(&until(&mut rx, is_approval).await);
    engine
        .answer_approval(&thread, &request.id, ApprovalDecision::Deny)
        .await
        .unwrap();
    let reply = call.await.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(
        reply["error"].as_str().unwrap().contains("declined"),
        "{reply}"
    );
    assert_eq!(stored_threads(&w).len(), 1);
    let events = engine.load_thread(&thread).unwrap().turns[0].events.clone();
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::ToolEnd {
            status: hearth_protocol::ToolStatus::Failed,
            ..
        }
    )));
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if cancelling the caller's turn leaves the sub-thread running, hangs the call, or
// loses the sub-thread's transcript.
#[tokio::test]
async fn handoff_cancel_of_the_caller_stops_the_sub_thread_and_keeps_it() {
    let w = world();
    let (engine, adapter, thread, _, mut rx) =
        mcp_thread_with(&w, &["acp-cancel.jsonl", "acp-cancel.jsonl"]).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    let call = tokio::spawn(async move {
        ask_bridge_with(
            &spec,
            None,
            "handoff",
            handoff_args("qwen-code", "Count", ""),
        )
        .await
    });
    let request = approval_in(&until(&mut rx, is_approval).await);
    engine
        .answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    let child = until_other_thread(&mut rx, &thread).await;
    engine.cancel_turn(&thread).await.unwrap();
    let reply = call.await.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(
        reply["error"].as_str().unwrap().contains("cancelled"),
        "{reply}"
    );
    let kept = engine.load_thread(&child).unwrap();
    assert!(matches!(
        kept.turns[0].events.last(),
        Some(AgentEvent::TurnEnd {
            stop_reason: StopReason::Cancelled
        })
    ));
    assert!(stored_threads(&w).iter().any(|t| t.id == child));
}

// Fails if an unknown agent or an empty task reaches the user as an approval.
#[tokio::test]
async fn handoff_with_bad_arguments_is_an_error_without_an_approval() {
    let w = world();
    let (engine, adapter, thread, _, _rx) = mcp_thread(&w).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    for (target, task) in [("nope", "Do it"), ("qwen-code", "  "), ("", "Do it")] {
        let reply = ask_bridge_with(&spec, None, "handoff", handoff_args(target, task, "")).await;
        assert_eq!(reply["ok"], false, "{target:?} {task:?}");
    }
    let events = engine.load_thread(&thread).unwrap().turns[0].events.clone();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ApprovalRequest { .. }))
    );
    assert_eq!(stored_threads(&w).len(), 1);
    engine.cancel_turn(&thread).await.unwrap();
}

/// Claude's replay adapter whose recorded permission request names `tool_template`
/// (`{name}` = the per-session name Hearth gave its MCP server), written when the
/// session opens.
struct NamedToolClaude {
    inner: ClaudeAdapter,
    fixture: PathBuf,
    source: String,
    tool_template: String,
    offered: std::sync::Mutex<Vec<McpServerSpec>>,
}

impl AgentAdapter for NamedToolClaude {
    fn availability(&self) -> AgentFuture<'_, AgentStatus> {
        self.inner.availability()
    }

    fn open_session<'a>(
        &'a self,
        cwd: &'a Path,
        resume_id: Option<&'a str>,
        passthrough: &'a [String],
        mcp: Option<&'a McpServerSpec>,
        profile_dir: Option<&'a Path>,
    ) -> AgentFuture<'a, Result<OpenSession, String>> {
        let name = mcp.map_or("none", |m| m.name.as_str());
        let tool = self.tool_template.replace("{name}", name);
        let edited = self
            .source
            .replace(
                "\"tool_name\": \"Edit\"",
                &format!("\"tool_name\": \"{tool}\""),
            )
            .replace(
                "\"tool_name\":\"Edit\"",
                &format!("\"tool_name\":\"{tool}\""),
            );
        assert_ne!(edited, self.source);
        std::fs::write(&self.fixture, edited).unwrap();
        self.offered.lock().unwrap().extend(mcp.cloned());
        self.inner
            .open_session(cwd, resume_id, passthrough, mcp, profile_dir)
    }
}

// Fails if Claude's prompt for one of this session's two exact Hearth tools is shown for
// approval (two gates) or not visible in the transcript, or if any other tool is auto-allowed:
// another tool of the server, a server with a longer name, or a server plainly named "hearth".
#[tokio::test]
async fn handoff_claude_auto_allows_only_hearths_exact_tools_and_shows_it() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude");
    let source = std::fs::read_to_string(fixtures.join("approval-allowed.jsonl")).unwrap();
    for (tool, automatic) in [
        ("mcp__{name}__handoff", true),
        ("mcp__{name}__thread_info", true),
        ("mcp__{name}__other", false),
        ("mcp__{name}__run", false),
        ("mcp__{name}x__handoff", false),
        ("mcp__hearth__handoff", false),
    ] {
        let w = world();
        let fixture_path = w.home.join("hearth-tool.jsonl");
        std::fs::write(&fixture_path, &source).unwrap();
        let adapter = Arc::new(NamedToolClaude {
            inner: claude_adapter(&w, "allow", &fixture_path, None),
            fixture: fixture_path,
            source: source.clone(),
            tool_template: tool.to_owned(),
            offered: Default::default(),
        });
        let (engine, mut rx) = engine_with_claude(&w, adapter.clone());
        engine.set_mcp_helper(
            "/opt/hearth/hearth-desktop".into(),
            vec!["--hearth-mcp".into()],
        );
        let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
        let thread = engine
            .create_thread(&project.id, AgentId::ClaudeCode)
            .await
            .unwrap()
            .id;
        engine.send_message(&thread, say("Replay")).await.unwrap();
        let name = adapter.offered.lock().unwrap()[0].name.clone();
        let hex = name.strip_prefix("hearth_").expect(&name);
        assert!(
            hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
            "{name}"
        );
        if automatic {
            let seen = until(&mut rx, is_end).await;
            let request = seen
                .iter()
                .find_map(|p| match &p.event {
                    AgentEvent::ApprovalRequest { request } => Some(request.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{tool}: the allowance is not in the transcript"));
            assert!(
                request
                    .title
                    .ends_with(" (allowed automatically: Hearth's own tool)"),
                "{tool}: {}",
                request.title
            );
            // Fails if the UI is not told the engine answered: the card would keep its buttons.
            let signal = seen
                .iter()
                .find_map(|p| p.approval_answer.clone())
                .unwrap_or_else(|| panic!("{tool}: no live answer signal"));
            assert_eq!(signal.approval_id, request.id, "{tool}");
            assert_eq!(signal.decision, ApprovalDecision::AllowOnce, "{tool}");
            // Fails if the snapshot drops decisions: after a reload the card would ask again.
            let snapshot = engine.load_thread(&thread).unwrap();
            let decided: Vec<_> = snapshot
                .turns
                .iter()
                .flat_map(|t| t.approvals.iter())
                .map(|a| (a.approval_id.clone(), a.decision))
                .collect();
            assert_eq!(
                decided,
                vec![(request.id.clone(), ApprovalDecision::AllowOnce)],
                "{tool}"
            );
        } else {
            let seen = until(&mut rx, is_approval).await;
            let request = approval_in(&seen);
            assert!(!request.title.contains("allowed automatically"), "{tool}");
            assert!(seen.iter().all(|p| p.approval_answer.is_none()), "{tool}");
            // Still waiting for the user: answering is what lets the turn end.
            engine
                .answer_approval(&thread, &request.id, ApprovalDecision::AllowOnce)
                .await
                .unwrap();
            until(&mut rx, is_end).await;
            // Fails if a user's own answer is missing from the snapshot.
            let snapshot = engine.load_thread(&thread).unwrap();
            assert!(
                snapshot
                    .turns
                    .iter()
                    .flat_map(|t| t.approvals.iter())
                    .any(|a| a.approval_id == request.id
                        && a.decision == ApprovalDecision::AllowOnce),
                "{tool}"
            );
        }
    }
}

// Fails if a hand-off keeps waiting (or can still be allowed and start a sub-thread) after
// its calling turn ended without a cancel.
#[tokio::test]
async fn handoff_pending_approval_is_declined_when_the_calling_turn_ends() {
    let w = world();
    let (engine, adapter, thread, _, mut rx) = mcp_thread_with(
        &w,
        &["acp-approval-allowed.jsonl", "acp-handoff-child.jsonl"],
    )
    .await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    let agents_own = approval_in(&until(&mut rx, is_approval).await);
    let call = tokio::spawn(async move {
        ask_bridge_with(
            &spec,
            None,
            "handoff",
            handoff_args("qwen-code", "Do it", ""),
        )
        .await
    });
    let ours = approval_in(&until(&mut rx, is_approval).await);
    assert_eq!(ours.tool, "hearth.handoff");
    // The agent's own request is answered, so the turn runs to its end.
    engine
        .answer_approval(&thread, &agents_own.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap();
    let reply = call.await.unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    let late = engine
        .answer_approval(&thread, &ours.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap_err();
    assert!(late.to_string().contains("no longer waiting"), "{late}");
    assert_eq!(stored_threads(&w).len(), 1);
}

// Fails if a second hand-off from one thread is accepted while the first is in flight.
#[tokio::test]
async fn handoff_second_concurrent_call_on_one_thread_is_refused() {
    let w = world();
    let (engine, adapter, thread, _, mut rx) =
        mcp_thread_with(&w, &["acp-cancel.jsonl", "acp-handoff-child.jsonl"]).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    let first_spec = spec.clone();
    let first = tokio::spawn(async move {
        ask_bridge_with(
            &first_spec,
            None,
            "handoff",
            handoff_args("qwen-code", "One", ""),
        )
        .await
    });
    let request = approval_in(&until(&mut rx, is_approval).await);
    let second =
        ask_bridge_with(&spec, None, "handoff", handoff_args("qwen-code", "Two", "")).await;
    assert_eq!(second["ok"], false);
    assert!(
        second["error"]
            .as_str()
            .unwrap()
            .contains("already in progress"),
        "{second}"
    );
    engine
        .answer_approval(&thread, &request.id, ApprovalDecision::Deny)
        .await
        .unwrap();
    assert_eq!(first.await.unwrap()["ok"], false);
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if a helper that went away leaves its hand-off waiting for an answer.
#[tokio::test]
async fn handoff_helper_disconnect_cancels_the_waiting_call() {
    use tokio::io::AsyncWriteExt;
    let w = world();
    let (engine, adapter, thread, _, mut rx) =
        mcp_thread_with(&w, &["acp-cancel.jsonl", "acp-handoff-child.jsonl"]).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    let mut stream = tokio::net::UnixStream::connect(socket_of(&spec))
        .await
        .unwrap();
    let request = serde_json::json!({
        "token": token_of(&spec),
        "tool": "handoff",
        "arguments": handoff_args("qwen-code", "Do it", ""),
    });
    stream
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    let ours = approval_in(&until(&mut rx, is_approval).await);
    drop(stream);
    // The call ends (and is logged as failed) once the bridge noticed.
    until(&mut rx, |e| {
        matches!(
            e,
            AgentEvent::ToolEnd {
                status: hearth_protocol::ToolStatus::Failed,
                ..
            }
        )
    })
    .await;
    let late = engine
        .answer_approval(&thread, &ours.id, ApprovalDecision::AllowOnce)
        .await
        .unwrap_err();
    assert!(late.to_string().contains("no longer waiting"), "{late}");
    assert_eq!(stored_threads(&w).len(), 1);
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if more than the connection cap is served at once, or a client that never sends
// a request keeps its slot.
#[tokio::test]
async fn mcp_bridge_caps_connections_and_drops_idle_ones() {
    let w = world();
    let (engine, adapter, thread, _, _rx) = mcp_thread(&w).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    let socket = socket_of(&spec);
    tokio::time::pause();
    let mut idle = Vec::new();
    for _ in 0..8 {
        idle.push(tokio::net::UnixStream::connect(&socket).await.unwrap());
    }
    // Let the bridge take the eight.
    tokio::task::yield_now().await;
    let refused = ask_bridge(&spec, None, "thread_info").await;
    assert_eq!(refused["ok"], false);
    assert!(
        refused["error"].as_str().unwrap().contains("Too many"),
        "{refused}"
    );

    tokio::time::advance(Duration::from_secs(11)).await;
    for mut stream in idle {
        use tokio::io::AsyncReadExt;
        let mut rest = Vec::new();
        assert_eq!(stream.read_to_end(&mut rest).await.unwrap(), 0);
    }
    let served = ask_bridge(&spec, None, "thread_info").await;
    assert_eq!(served["ok"], true, "{served}");
    tokio::time::resume();
    engine.cancel_turn(&thread).await.unwrap();
}

// Fails if a long data-dir path leaves the session without local tools.
#[tokio::test]
async fn mcp_bridge_works_when_the_data_dir_path_is_too_long_for_a_socket() {
    let mut w = world();
    let data =
        w.db.parent()
            .unwrap()
            .join("a-deeply-nested-data-folder-name-one")
            .join("a-deeply-nested-data-folder-name-two");
    std::fs::create_dir_all(&data).unwrap();
    w.db = data.join("hearth.db");
    let (engine, adapter, thread, _, mut rx) = mcp_thread(&w).await;
    let spec = adapter.offered.lock().unwrap()[0].clone();
    let socket = socket_of(&spec);
    assert!(
        !socket.starts_with(&data),
        "the socket stayed in the long data folder"
    );
    assert!(socket.as_os_str().len() <= 103);
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&socket), 0o600);
    assert_eq!(mode(socket.parent().unwrap()), 0o700);
    let reply = ask_bridge(&spec, None, "thread_info").await;
    assert_eq!(reply["ok"], true, "{reply}");

    engine.cancel_turn(&thread).await.unwrap();
    until(&mut rx, is_end).await;
    engine.shutdown().await;
    assert!(!socket.exists());
}

/// What a scripted drafting agent was asked and told.
#[derive(Default)]
struct DraftLog {
    /// `(resume id, MCP offered)` of each session opened.
    opened: std::sync::Mutex<Vec<(Option<String>, bool)>>,
    prompts: std::sync::Mutex<Vec<String>>,
    answers: std::sync::Mutex<Vec<ApprovalDecision>>,
    prompted: Notify,
}

/// An agent whose every session replies with `events`, then ends or hangs.
struct DraftAgent {
    events: Vec<AgentEvent>,
    hang: bool,
    log: Arc<DraftLog>,
}

struct DraftSession {
    events: Vec<AgentEvent>,
    hang: bool,
    log: Arc<DraftLog>,
}

struct DraftStream {
    events: std::collections::VecDeque<AgentEvent>,
    hang: bool,
}

impl AgentStream for DraftStream {
    fn poll_next(&mut self, _: &mut std::task::Context<'_>) -> std::task::Poll<Option<StreamItem>> {
        match self.events.pop_front() {
            Some(event) => std::task::Poll::Ready(Some(StreamItem::Event(AgentItem {
                event,
                raw: serde_json::Value::Null,
            }))),
            None if self.hang => std::task::Poll::Pending,
            None => std::task::Poll::Ready(None),
        }
    }
}

impl AgentAdapter for DraftAgent {
    fn availability(&self) -> AgentFuture<'_, AgentStatus> {
        Box::pin(async { AgentStatus::Ready })
    }

    fn open_session<'a>(
        &'a self,
        _cwd: &'a Path,
        resume_id: Option<&'a str>,
        _passthrough: &'a [String],
        mcp: Option<&'a McpServerSpec>,
        _profile_dir: Option<&'a Path>,
    ) -> AgentFuture<'a, Result<OpenSession, String>> {
        self.log
            .opened
            .lock()
            .unwrap()
            .push((resume_id.map(str::to_owned), mcp.is_some()));
        Box::pin(async move {
            Ok(OpenSession {
                session: Arc::new(DraftSession {
                    events: self.events.clone(),
                    hang: self.hang,
                    log: self.log.clone(),
                }),
                external_id: None,
                model: None,
            })
        })
    }
}

impl AgentSession for DraftSession {
    fn prompt(&self, input: UserInput) -> AgentFuture<'_, Result<Box<dyn AgentStream>, String>> {
        let UserInput::Text { text } = input;
        self.log.prompts.lock().unwrap().push(text);
        self.log.prompted.notify_one();
        let stream = DraftStream {
            events: self.events.clone().into(),
            hang: self.hang,
        };
        Box::pin(async move { Ok(Box::new(stream) as Box<dyn AgentStream>) })
    }

    fn turn_completed(&self) {}

    fn answer_approval<'a>(
        &'a self,
        _request: &'a ApprovalRequest,
        decision: ApprovalDecision,
    ) -> AgentFuture<'a, Result<(), String>> {
        self.log.answers.lock().unwrap().push(decision);
        Box::pin(async { Ok(()) })
    }

    fn cancel(&self) -> AgentFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
}

fn reply(text: &str) -> Vec<AgentEvent> {
    vec![
        AgentEvent::TextDelta { text: text.into() },
        AgentEvent::TurnEnd {
            stop_reason: StopReason::EndTurn,
        },
    ]
}

/// A git project with one extra commit and one staged change, and a thread whose agent is `agent`.
async fn draft_world(
    w: &World,
    events: Vec<AgentEvent>,
    hang: bool,
) -> (Engine, ThreadId, Arc<DraftLog>) {
    init_git(w);
    configure_git_user(w);
    std::fs::write(w.project.join("tracked"), "second").unwrap();
    git_in(&w.project, &["commit", "-qam", "feat: second"]);
    std::fs::write(w.project.join("tracked"), "staged edit").unwrap();
    git_in(&w.project, &["add", "tracked"]);
    let log = Arc::new(DraftLog::default());
    let (tx, _rx) = mpsc::unbounded_channel();
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![Registration {
                id: AgentId::QwenCode,
                label: "Qwen Code",
                adapter: Arc::new(DraftAgent {
                    events,
                    hang,
                    log: log.clone(),
                }),
            }],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    let thread = thread_of(&engine, w).await;
    (engine, thread, log)
}

// Fails if fences, quotes or blank lines leak into the subject or body, or the two kinds do not both draft.
#[tokio::test]
async fn ship_drafts_split_the_agents_reply_into_subject_and_body() {
    for (pull_request, reply_text) in [
        (
            false,
            "```\nfix(core): stop losing edits\n\nThe save path dropped the last write.\n```\n",
        ),
        (true, "\"feat: ship drafts\n\nAgents now draft the text.\""),
    ] {
        let w = world();
        let (engine, thread, _) = draft_world(&w, reply(reply_text), false).await;
        let draft = if pull_request {
            engine.draft_pull_request(&thread).await
        } else {
            engine.draft_commit_message(&thread).await
        }
        .unwrap();
        let expected = if pull_request {
            ("feat: ship drafts", "Agents now draft the text.")
        } else {
            (
                "fix(core): stop losing edits",
                "The save path dropped the last write.",
            )
        };
        assert_eq!((draft.title.as_str(), draft.body.as_str()), expected);
    }
}

// Fails if a draft is written into the thread's transcript or reuses the thread's own session.
#[tokio::test]
async fn ship_draft_leaves_no_turns_and_opens_a_fresh_session_without_mcp() {
    let w = world();
    let (engine, thread, log) = draft_world(&w, reply("chore: x"), false).await;
    engine.draft_commit_message(&thread).await.unwrap();
    assert!(engine.load_thread(&thread).unwrap().turns.is_empty());
    assert_eq!(*log.opened.lock().unwrap(), vec![(None, false)]);
}

// Fails if a tool permission asked for during a draft is allowed.
#[tokio::test]
async fn ship_draft_denies_every_permission_request() {
    let w = world();
    let mut events = vec![AgentEvent::ApprovalRequest {
        request: ApprovalRequest {
            id: ApprovalId("a1".into()),
            tool: "Bash".into(),
            title: "Run".into(),
            detail: "ls".into(),
            options: vec![],
        },
    }];
    events.extend(reply("chore: x"));
    let (engine, thread, log) = draft_world(&w, events, false).await;
    engine.draft_commit_message(&thread).await.unwrap();
    assert_eq!(*log.answers.lock().unwrap(), vec![ApprovalDecision::Deny]);
}

// Fails if the staged patch is sent to the agent without a bound.
#[tokio::test]
async fn ship_draft_truncates_a_huge_staged_patch() {
    let w = world();
    let (engine, thread, log) = draft_world(&w, reply("chore: x"), false).await;
    std::fs::write(w.project.join("tracked"), "line\n".repeat(20_000)).unwrap();
    git_in(&w.project, &["add", "tracked"]);
    engine.draft_commit_message(&thread).await.unwrap();
    let prompt = log.prompts.lock().unwrap()[0].clone();
    assert!(prompt.contains("[diff truncated]"));
    assert!(prompt.len() < 28 * 1024, "{} bytes", prompt.len());
}

// Fails if a second draft may start while one runs, or Stop does not end the first.
#[tokio::test]
async fn ship_draft_allows_one_at_a_time_and_stops_on_request() {
    let w = world();
    let (engine, thread, log) = draft_world(&w, vec![], true).await;
    let first = tokio::spawn({
        let engine = engine.clone();
        let thread = thread.clone();
        async move { engine.draft_commit_message(&thread).await }
    });
    log.prompted.notified().await;
    let second = engine.draft_pull_request(&thread).await.unwrap_err();
    assert!(second.to_string().contains("already in progress"));
    engine.cancel_ship_draft(&thread);
    let stopped = first.await.unwrap().unwrap_err();
    assert!(stopped.to_string().contains("stopped"));
}

/// A data folder with a seeded store: one project and a worktree thread whose
/// transcript holds a secret prompt and reply, plus an error and a refusal
/// whose messages carry a project path and a token.
struct Seeded {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    home: PathBuf,
    project: PathBuf,
    worktree: PathBuf,
}

fn seeded() -> Seeded {
    use hearth_core::store::{NewEvent, NewThread, Store, TurnRole};
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let (data, home) = (base.join("data"), base.join("home"));
    let (project, worktree) = (base.join("ProjectNameZ"), base.join("wt-keep"));
    for dir in [&data, &home, &project, &worktree] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(project.join("keep.txt"), "project file").unwrap();
    std::fs::write(worktree.join("keep.txt"), "worktree file").unwrap();
    let mut store = Store::open(&data.join("hearth.db")).unwrap();
    store
        .set_setting(
            &format!("push-review:{}/secretdir", worktree.display()),
            &serde_json::json!("abc"),
        )
        .unwrap();
    let p = store.add_project(&project, "ProjectNameZ").unwrap();
    let thread = store
        .create_thread_with_session(
            &p.id,
            NewThread {
                title: "SECRET_TITLE",
                cwd: worktree.to_str().unwrap(),
                worktree_path: Some(worktree.to_str().unwrap()),
                branch: Some("secret-branch"),
                ..NewThread::default()
            },
            &AgentId::QwenCode,
        )
        .unwrap();
    let session = store.latest_agent_session(&thread.id).unwrap().unwrap();
    let user = store
        .start_turn(&thread.id, &session.id, TurnRole::User, None)
        .unwrap();
    store
        .set_turn_input(&user.id, &say("SECRET_PROMPT"))
        .unwrap();
    let turn = store
        .start_turn(&thread.id, &session.id, TurnRole::Assistant, None)
        .unwrap();
    let event = |event| NewEvent { event, raw: None };
    store
        .append_events(
            &turn.id,
            &[
                event(AgentEvent::TextDelta {
                    text: "SECRET_REPLY".into(),
                }),
                event(AgentEvent::Error {
                    message: format!(
                        "SECRET_PHRASE failed in {}/src/lib.rs, notes.md and \"{}/dir with space/f.txt\" key abcdef0123456789abcdef0123456789",
                        project.display(),
                        base.display()
                    ),
                }),
                event(AgentEvent::TurnEnd {
                    stop_reason: StopReason::Refusal,
                }),
            ],
        )
        .unwrap();
    Seeded {
        _tmp: tmp,
        data,
        home,
        project,
        worktree,
    }
}

fn seeded_engine(s: &Seeded) -> Engine {
    let (tx, _rx) = mpsc::unbounded_channel();
    Engine::new(
        EngineConfig {
            db_path: Some(s.data.join("hearth.db")),
            home: s.home.clone(),
            roots: vec![s.data.clone()],
            agents: vec![],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap()
}

// Fails if the report leaks transcript text, a project or branch name, a path
// or a token, or loses the counts and the failures it exists to show.
#[tokio::test]
async fn diagnostics_report_has_counts_and_redacted_failures_only() {
    let s = seeded();
    let report = seeded_engine(&s).diagnostics_preview().await.unwrap();
    for secret in [
        "SECRET_PROMPT",
        "SECRET_REPLY",
        "SECRET_TITLE",
        "secret-branch",
        "ProjectNameZ",
        "SECRET_PHRASE",
        "notes.md",
        "dir with space",
        "secretdir",
        "lib.rs",
        "abcdef0123456789",
        s.project.to_str().unwrap(),
    ] {
        assert!(!report.contains(secret), "leaked {secret}:\n{report}");
    }
    for shown in [
        "Projects: 1",
        "Threads: 1 active, 0 archived",
        "Turns: 2",
        "push-review x1",
        "qwen-code error event",
        "qwen-code turn ended: refusal",
    ] {
        assert!(report.contains(shown), "missing {shown}:\n{report}");
    }
}

// Fails if the saved file is not under <data>/exports with mode 0600, differs
// from the previewed text, or Finder is not pointed at that exact file.
#[tokio::test]
async fn diagnostics_save_writes_the_preview_under_exports_and_reveals_it() {
    let s = seeded();
    let engine = seeded_engine(&s);
    let revealed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = revealed.clone();
    engine.set_diagnostics_config(hearth_engine::DiagnosticsConfig {
        reveal: Arc::new(move |path| {
            sink.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }),
        now: Arc::new(|| std::time::UNIX_EPOCH + Duration::from_secs(1_796_121_000)),
    });
    assert_eq!(
        engine.diagnostics_save().await.unwrap_err().to_string(),
        "Preview the report first."
    );
    let preview = engine.diagnostics_preview().await.unwrap();
    // The store changes after the user looked; the file must still be what they saw.
    engine.add_project(s.home.to_str().unwrap()).unwrap();
    let saved = PathBuf::from(engine.diagnostics_save().await.unwrap());
    let expected = s
        .data
        .join("exports/hearth-diagnostics-20261201-103000.txt");
    assert_eq!(saved, expected);
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), preview);
    let mode = std::fs::metadata(&saved).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(*revealed.lock().unwrap(), vec![expected]);
}

// Fails if delete leaves the data folder behind, touches a project folder or a
// worktree, or the summary does not list what stays.
#[tokio::test]
async fn delete_all_data_removes_only_the_data_folder() {
    let s = seeded();
    let engine = seeded_engine(&s);
    std::fs::write(s.data.join("extra.bin"), vec![0u8; 10]).unwrap();
    let summary = engine.data_summary().unwrap();
    assert_eq!(summary.data_dir, s.data.to_string_lossy());
    assert!(summary.size_bytes >= 10);
    assert_eq!(summary.projects, vec![s.project.to_string_lossy()]);
    assert_eq!(summary.worktrees, vec![s.worktree.to_string_lossy()]);
    engine.delete_all_data().await.unwrap();
    assert!(!s.data.exists());
    assert_eq!(
        std::fs::read_to_string(s.project.join("keep.txt")).unwrap(),
        "project file"
    );
    assert_eq!(
        std::fs::read_to_string(s.worktree.join("keep.txt")).unwrap(),
        "worktree file"
    );
}

// Fails if delete stops anything or removes anything when a project folder
// sits inside the data folder (it would delete the user's work).
#[tokio::test]
async fn delete_all_data_refuses_when_a_project_is_inside_the_data_folder() {
    let s = seeded();
    let engine = seeded_engine(&s);
    let inner = s.data.join("my-project");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(inner.join("work.txt"), "work").unwrap();
    engine.add_project(inner.to_str().unwrap()).unwrap();
    let err = engine.delete_all_data().await.unwrap_err();
    assert!(err.to_string().contains("Nothing was changed"), "{err}");
    assert_eq!(
        std::fs::read_to_string(inner.join("work.txt")).unwrap(),
        "work"
    );
    assert!(s.data.join("hearth.db").exists());
    assert_eq!(engine.list_projects().unwrap().len(), 2);
}

// Fails if remove leaves the project, its threads or their rows behind (a
// re-added folder would come back with the old threads), or touches the disk.
#[tokio::test]
async fn remove_project_deletes_records_and_leaves_the_disk() {
    let s = seeded();
    let engine = seeded_engine(&s);
    let project = engine.list_projects().unwrap().remove(0);
    let summary = engine.project_removal_summary(&project.id).unwrap();
    assert_eq!(summary.thread_count, 1);
    assert_eq!(summary.worktrees, vec![s.worktree.to_string_lossy()]);
    engine.remove_project(&project.id).await.unwrap();
    assert!(engine.list_projects().unwrap().is_empty());
    assert!(engine.list_threads(&project.id).unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(s.project.join("keep.txt")).unwrap(),
        "project file"
    );
    assert_eq!(
        std::fs::read_to_string(s.worktree.join("keep.txt")).unwrap(),
        "worktree file"
    );
    let fresh = engine.add_project(s.project.to_str().unwrap()).unwrap();
    assert_ne!(fresh.id, project.id);
    assert!(engine.list_threads(&fresh.id).unwrap().is_empty());
    assert!(engine.data_summary().unwrap().worktrees.is_empty());
}

// Fails if remove deletes under a live turn, or changes anything when it refuses.
#[tokio::test]
async fn remove_project_refuses_while_a_turn_runs() {
    let w = world();
    let (engine, mut rx) = engine(&w, fixture("acp-approval-allowed.jsonl"));
    let thread = thread_of(&engine, &w).await;
    engine.send_message(&thread, say("go")).await.unwrap();
    until(&mut rx, is_approval).await;
    let project = engine.list_projects().unwrap().remove(0);
    let err = engine.remove_project(&project.id).await.unwrap_err();
    assert!(err.to_string().contains("Stop the running thread"), "{err}");
    assert_eq!(engine.list_projects().unwrap().len(), 1);
    assert_eq!(engine.list_threads(&project.id).unwrap().len(), 1);
    engine.cancel_turn(&thread).await.unwrap();
}

// ---- agent profiles ----

fn spawn_log(w: &World) -> Vec<String> {
    std::fs::read_to_string(config_dir_log(w))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn profile(label: &str, dir: &str) -> hearth_engine::AgentProfile {
    hearth_engine::AgentProfile {
        id: String::new(),
        label: label.into(),
        config_dir: dir.into(),
    }
}

async fn run_one_turn(
    engine: &Engine,
    rx: &mut mpsc::UnboundedReceiver<ThreadEventPayload>,
    thread: &ThreadId,
) {
    engine.send_message(thread, say("go")).await.unwrap();
    until(rx, is_end).await;
}

fn simple_claude(w: &World) -> (Engine, mpsc::UnboundedReceiver<ThreadEventPayload>) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude/simple.jsonl");
    claude_engine(w, "simple", &fixture, None)
}

// Fails if a profile's folder is not handed to Claude for a profile session, or if the
// variable reaches a default-login session (from the setting, a leftover, or Hearth's own environment).
#[tokio::test]
async fn profile_session_gets_its_config_dir_and_the_default_login_gets_none() {
    let w = world();
    let (engine, mut rx) = simple_claude(&w);
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let saved = engine
        .save_agent_profiles(
            &AgentId::ClaudeCode,
            vec![profile("Work", "/elsewhere/claude-work")],
            None,
        )
        .unwrap();
    let work = saved.profiles[0].id.clone();

    let with_profile = engine
        .create_thread_in_parent(
            &project.id,
            AgentId::ClaudeCode,
            None,
            None,
            Some(work.clone()),
        )
        .await
        .unwrap();
    assert_eq!(with_profile.profile.as_ref().unwrap().label, "Work");
    run_one_turn(&engine, &mut rx, &with_profile.id).await;

    let default_login = engine
        .create_thread_in_parent(
            &project.id,
            AgentId::ClaudeCode,
            None,
            None,
            Some(String::new()),
        )
        .await
        .unwrap();
    assert!(default_login.profile.is_none());
    run_one_turn(&engine, &mut rx, &default_login.id).await;

    assert_eq!(spawn_log(&w), ["/elsewhere/claude-work", "UNSET"]);
}

// Fails if resuming a thread follows the current default profile instead of the profile its session started under.
#[tokio::test]
async fn profile_resume_uses_the_sessions_own_profile_after_the_default_changed() {
    let w = world();
    let (first, mut rx) = simple_claude(&w);
    let project = first.add_project(w.project.to_str().unwrap()).unwrap();
    let saved = first
        .save_agent_profiles(
            &AgentId::ClaudeCode,
            vec![profile("Work", "/p/work"), profile("Home", "/p/home")],
            None,
        )
        .unwrap();
    let (work, home) = (saved.profiles[0].id.clone(), saved.profiles[1].id.clone());
    let thread = first
        .create_thread_in_parent(&project.id, AgentId::ClaudeCode, None, None, Some(work))
        .await
        .unwrap()
        .id;
    run_one_turn(&first, &mut rx, &thread).await;
    first
        .save_agent_profiles(&AgentId::ClaudeCode, saved.profiles.clone(), Some(home))
        .unwrap();
    drop(first);

    // A new engine has no live session: the next send reopens the thread.
    let (reopened, mut rx) = simple_claude(&w);
    run_one_turn(&reopened, &mut rx, &thread).await;
    assert_eq!(spawn_log(&w), ["/p/work", "/p/work"]);
}

// Fails if a thread whose profile was deleted still starts the agent (under the default login) instead of refusing.
#[tokio::test]
async fn profile_removed_thread_refuses_to_send_and_spawns_nothing() {
    let w = world();
    let (engine, _rx) = simple_claude(&w);
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let saved = engine
        .save_agent_profiles(&AgentId::ClaudeCode, vec![profile("Work", "/p/work")], None)
        .unwrap();
    let thread = engine
        .create_thread_in_parent(
            &project.id,
            AgentId::ClaudeCode,
            None,
            None,
            Some(saved.profiles[0].id.clone()),
        )
        .await
        .unwrap();
    engine
        .save_agent_profiles(&AgentId::ClaudeCode, vec![], None)
        .unwrap();

    let error = engine
        .send_message(&thread.id, say("go"))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "This thread used a Claude Code profile that was removed. Choose a profile to continue."
    );
    assert!(spawn_log(&w).is_empty());
    let summary = engine.load_thread(&thread.id).unwrap().thread;
    let profile = summary.profile.unwrap();
    assert_eq!(profile.label, "Removed profile");
    assert!(profile.removed);
}

// Fails if an agent without the capability is offered profiles or is ever handed a profile folder.
#[tokio::test]
async fn profile_unsupported_agent_never_gets_a_folder_even_with_profiles_in_settings() {
    let w = world();
    let dirs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![Registration {
                id: AgentId::QwenCode,
                label: "Qwen Code",
                adapter: Arc::new(ProfileProbe {
                    inner: DraftAgent {
                        events: reply("ok"),
                        hang: false,
                        log: Arc::new(DraftLog::default()),
                    },
                    dirs: dirs.clone(),
                    supports: false,
                    version_note: None,
                }),
            }],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    assert!(!engine.list_agents().await[0].supports_profiles);
    assert!(
        engine
            .save_agent_profiles(&AgentId::QwenCode, vec![profile("X", "/p/x")], None)
            .is_err()
    );
    // Even a row written to the settings directly is ignored.
    hearth_core::store::Store::open(&w.db)
        .unwrap()
        .set_setting(
            "agents.qwen-code.profiles",
            &serde_json::json!([{ "id": "x1", "label": "X", "configDir": "/p/x" }]),
        )
        .unwrap();
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    assert!(
        engine
            .create_thread_in_parent(
                &project.id,
                AgentId::QwenCode,
                None,
                None,
                Some("x1".into())
            )
            .await
            .is_err()
    );
    let thread = engine
        .create_thread(&project.id, AgentId::QwenCode)
        .await
        .unwrap();
    assert!(thread.profile.is_none());
    run_one_turn(&engine, &mut rx, &thread.id).await;
    assert_eq!(*dirs.lock().unwrap(), [None::<PathBuf>]);
}

/// Wraps a scripted agent that has no profile capability and records the folder it was offered.
struct ProfileProbe {
    inner: DraftAgent,
    supports: bool,
    dirs: Arc<std::sync::Mutex<Vec<Option<PathBuf>>>>,
    /// Makes `availability` report this text as an unsupported version.
    version_note: Option<String>,
}

impl AgentAdapter for ProfileProbe {
    fn availability(&self) -> AgentFuture<'_, AgentStatus> {
        if let Some(version) = self.version_note.clone() {
            return Box::pin(async move { AgentStatus::Unsupported { version } });
        }
        self.inner.availability()
    }

    fn profile_env(&self) -> Option<&'static str> {
        self.supports.then_some("PROBE_DIR")
    }

    fn open_session<'a>(
        &'a self,
        cwd: &'a Path,
        resume_id: Option<&'a str>,
        passthrough: &'a [String],
        mcp: Option<&'a McpServerSpec>,
        profile_dir: Option<&'a Path>,
    ) -> AgentFuture<'a, Result<OpenSession, String>> {
        self.dirs
            .lock()
            .unwrap()
            .push(profile_dir.map(Path::to_path_buf));
        self.inner
            .open_session(cwd, resume_id, passthrough, mcp, profile_dir)
    }
}

// Fails if a bad profile is accepted or saved, or if saving touches the folder (here under a denylisted ~/.claude* path).
#[tokio::test]
async fn profile_save_validates_and_never_touches_the_folder() {
    let w = world();
    let (engine, _rx) = simple_claude(&w);
    let rows = |list: Vec<hearth_engine::AgentProfile>| {
        engine.save_agent_profiles(&AgentId::ClaudeCode, list, None)
    };
    for (name, bad) in [
        ("empty label", vec![profile("  ", "/p/a")]),
        (
            "duplicate label",
            vec![profile("Work", "/p/a"), profile("work", "/p/b")],
        ),
        ("relative path", vec![profile("A", "p/a")]),
        ("other user's home", vec![profile("A", "~bob/a")]),
        ("NUL", vec![profile("A", "/p/a\0b")]),
        ("newline", vec![profile("A", "/p/a\nb")]),
        ("tab", vec![profile("A", "/p/a\tb")]),
        ("dot-dot", vec![profile("A", "/p/../a")]),
        ("root", vec![profile("A", "/")]),
        ("bare home marker", vec![profile("A", "~/")]),
        (
            "the home folder",
            vec![profile("A", w.home.to_str().unwrap())],
        ),
    ] {
        assert!(rows(bad).is_err(), "{name} was accepted");
    }
    assert!(
        engine
            .agent_profiles(&AgentId::ClaudeCode)
            .unwrap()
            .profiles
            .is_empty()
    );

    let denied = w.home.join(".claude-work");
    let saved = rows(vec![profile("Work", "~/.claude-work")]).unwrap();
    assert_eq!(saved.profiles[0].config_dir, denied.to_str().unwrap());
    assert!(!denied.exists(), "saving created the folder");

    // A folder in use by a thread cannot be re-pointed; a rename is fine.
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    engine
        .create_thread_in_parent(
            &project.id,
            AgentId::ClaudeCode,
            None,
            None,
            Some(saved.profiles[0].id.clone()),
        )
        .await
        .unwrap();
    let mut moved = saved.profiles.clone();
    moved[0].config_dir = "/p/elsewhere".into();
    let error = rows(moved).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Profile Work is used by threads; add a new profile for another folder."
    );
    let mut renamed = saved.profiles.clone();
    renamed[0].label = "Office".into();
    assert_eq!(rows(renamed).unwrap().profiles[0].label, "Office");
}

// Fails if a profile switch drops the context (the new session gets no preamble), keeps the old
// session or profile, or lets the same profile "switch" to itself.
#[tokio::test]
async fn profile_switch_sends_the_preamble_first_under_the_new_profile_and_keeps_the_transcript() {
    let w = world();
    let log = Arc::new(DraftLog::default());
    let dirs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![Registration {
                id: AgentId::ClaudeCode,
                label: "Claude Code",
                adapter: Arc::new(ProfileProbe {
                    inner: DraftAgent {
                        events: reply("ok"),
                        hang: false,
                        log: log.clone(),
                    },
                    dirs: dirs.clone(),
                    supports: true,
                    version_note: None,
                }),
            }],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let saved = engine
        .save_agent_profiles(
            &AgentId::ClaudeCode,
            vec![profile("Work", "/p/work"), profile("Home", "/p/home")],
            None,
        )
        .unwrap();
    let (work, home) = (saved.profiles[0].id.clone(), saved.profiles[1].id.clone());
    let thread = engine
        .create_thread_in_parent(
            &project.id,
            AgentId::ClaudeCode,
            None,
            None,
            Some(work.clone()),
        )
        .await
        .unwrap()
        .id;
    engine
        .send_message(&thread, say("fix the parser"))
        .await
        .unwrap();
    until(&mut rx, is_end).await;

    assert!(
        engine
            .draft_profile_switch(&thread, Some(work))
            .await
            .is_err(),
        "same profile must be refused"
    );
    let draft = engine
        .draft_profile_switch(&thread, Some(home.clone()))
        .await
        .unwrap();
    assert!(draft.text.contains("fix the parser"));
    let switched = engine
        .start_profile_switch(&thread, Some(home.clone()), draft.text.clone())
        .await
        .unwrap();
    until(&mut rx, is_end).await;
    assert_eq!(switched.profile.unwrap().id, home);

    assert_eq!(engine.load_thread(&thread).unwrap().turns.len(), 2);
    assert_eq!(log.prompts.lock().unwrap().last().unwrap(), &draft.text);
    assert_eq!(
        *dirs.lock().unwrap(),
        [
            Some(PathBuf::from("/p/work")),
            Some(PathBuf::from("/p/home"))
        ]
    );
    let again = engine
        .create_thread(&project.id, AgentId::ClaudeCode)
        .await
        .unwrap();
    assert_eq!(
        again.profile.unwrap().id,
        home,
        "the switch is remembered as the project's last profile"
    );
}

// Fails if a thread that leaves an agent and comes back (a hand-off round trip) lands on the
// default or last-used profile instead of the profile it ran under before.
#[tokio::test]
async fn profile_round_trip_through_another_agent_returns_to_the_threads_profile() {
    let w = world();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let scripted = |supports| {
        Arc::new(ProfileProbe {
            inner: DraftAgent {
                events: reply("ok"),
                hang: false,
                log: Arc::new(DraftLog::default()),
            },
            dirs: Arc::default(),
            supports,
            version_note: None,
        })
    };
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![
                Registration {
                    id: AgentId::ClaudeCode,
                    label: "Claude Code",
                    adapter: scripted(true),
                },
                Registration {
                    id: AgentId::QwenCode,
                    label: "Qwen Code",
                    adapter: scripted(false),
                },
            ],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    let project = engine.add_project(w.project.to_str().unwrap()).unwrap();
    let saved = engine
        .save_agent_profiles(
            &AgentId::ClaudeCode,
            vec![profile("Work", "/p/work"), profile("Home", "/p/home")],
            Some(
                // The default differs from the thread's own profile.
                String::new(),
            ),
        )
        .unwrap();
    let work = saved.profiles[0].id.clone();
    let thread = engine
        .create_thread_in_parent(
            &project.id,
            AgentId::ClaudeCode,
            None,
            None,
            Some(work.clone()),
        )
        .await
        .unwrap()
        .id;
    engine.send_message(&thread, say("go")).await.unwrap();
    until(&mut rx, is_end).await;
    // Another thread moves the project's "last used" to the default login.
    engine
        .create_thread_in_parent(
            &project.id,
            AgentId::ClaudeCode,
            None,
            None,
            Some(String::new()),
        )
        .await
        .unwrap();

    engine
        .start_handoff(&thread, AgentId::QwenCode, "to qwen".into())
        .await
        .unwrap();
    until(&mut rx, is_end).await;
    let back = engine
        .start_handoff(&thread, AgentId::ClaudeCode, "back".into())
        .await
        .unwrap();
    until(&mut rx, is_end).await;
    assert_eq!(back.profile.unwrap().id, work);
}

// Fails if a profile folder typed by the user can reach the exported diagnostics (here through an
// agent's version text, outside the generic home and project redactions).
#[tokio::test]
async fn profile_folder_never_appears_in_the_diagnostics_export() {
    let w = world();
    let (tx, _rx) = mpsc::unbounded_channel();
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(w.db.clone()),
            home: w.home.clone(),
            roots: vec![],
            agents: vec![Registration {
                id: AgentId::ClaudeCode,
                label: "Claude Code",
                adapter: Arc::new(ProfileProbe {
                    inner: DraftAgent {
                        events: reply("ok"),
                        hang: false,
                        log: Arc::new(DraftLog::default()),
                    },
                    dirs: Arc::default(),
                    supports: true,
                    version_note: Some("2.0 /vol/prof-a/x".into()),
                }),
            }],
        },
        Arc::new(ChannelSink(tx)),
    )
    .unwrap();
    // The note is only visible to the report while the agent reports it; save needs `supports`.
    engine
        .save_agent_profiles(
            &AgentId::ClaudeCode,
            vec![profile("Work", "/vol/prof-a")],
            None,
        )
        .unwrap();
    let report = engine.diagnostics_preview().await.unwrap();
    assert!(!report.contains("prof-a"), "{report}");
    assert!(report.contains("unsupported version"), "{report}");
}
