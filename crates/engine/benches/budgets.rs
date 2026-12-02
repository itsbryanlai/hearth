//! Data-path budgets (spec §7.1) for the engine: the Changes panel's diff calls on a 5,000-line
//! change, and live event latency while a fake agent streams 200 deltas per second.

#[path = "../../core/benches/harness.rs"]
mod harness;

use hearth_engine::agents::{
    AgentAdapter, AgentFuture, AgentItem, AgentSession, AgentStream, McpServerSpec, OpenSession,
    Registration, StreamItem,
};
use hearth_engine::{AgentStatus, Engine, EngineConfig, EventSink, ThreadEventPayload};
use hearth_protocol::{
    AgentEvent, AgentId, ApprovalDecision, ApprovalRequest, StopReason, UserInput,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

const DIFF_LINES: usize = 5000;
const RATE: u64 = 200;
/// Width of the zero-padded delta number each streamed delta carries.
const IDX_WIDTH: usize = 8;

/// What the fake agent and the sink share for one engine.
struct Shared {
    base: Instant,
    /// Nanoseconds after `base` at which delta `i` left the agent (0 = not yet).
    emitted: Vec<AtomicU64>,
    latencies_ms: Mutex<Vec<f64>>,
    received: AtomicU64,
    ended: Notify,
}

impl EventSink for Shared {
    fn emit(&self, payload: ThreadEventPayload) {
        let now = self.base.elapsed().as_nanos() as u64;
        match payload.event {
            AgentEvent::TextDelta { text } => {
                let mut lat = self.latencies_ms.lock().unwrap();
                for chunk in text.as_bytes().chunks(IDX_WIDTH) {
                    let idx: usize = std::str::from_utf8(chunk).unwrap().parse().unwrap();
                    let seen = self.received.fetch_add(1, Ordering::SeqCst) as usize;
                    assert_eq!(idx, seen, "deltas arrive once, in order");
                    let left = self.emitted[idx].load(Ordering::SeqCst);
                    lat.push(now.saturating_sub(left) as f64 / 1e6);
                }
            }
            AgentEvent::TurnEnd { .. } => self.ended.notify_one(),
            _ => {}
        }
    }
}

struct BenchAgent {
    shared: Arc<Shared>,
}
struct BenchSession {
    cwd: PathBuf,
    shared: Arc<Shared>,
}

impl AgentAdapter for BenchAgent {
    fn availability(&self) -> AgentFuture<'_, AgentStatus> {
        Box::pin(async { AgentStatus::Ready })
    }

    fn open_session<'a>(
        &'a self,
        cwd: &'a Path,
        _resume_id: Option<&'a str>,
        _passthrough: &'a [String],
        _mcp: Option<&'a McpServerSpec>,
        _profile_dir: Option<&'a Path>,
    ) -> AgentFuture<'a, Result<OpenSession, String>> {
        Box::pin(async move {
            Ok(OpenSession {
                session: Arc::new(BenchSession {
                    cwd: cwd.to_path_buf(),
                    shared: self.shared.clone(),
                }),
                external_id: None,
                model: None,
            })
        })
    }
}

enum Plan {
    /// Write the 5,000-line file, then end the turn.
    Edit,
    Stream(Duration),
}

struct Paced {
    shared: Arc<Shared>,
    plan: Plan,
    next: usize,
    total: usize,
    tick: Option<tokio::time::Interval>,
    ended: bool,
}

fn item(event: AgentEvent) -> Poll<Option<StreamItem>> {
    Poll::Ready(Some(StreamItem::Event(AgentItem {
        event,
        raw: serde_json::Value::Null,
    })))
}

impl AgentStream for Paced {
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<StreamItem>> {
        if self.next < self.total {
            let tick = self.tick.get_or_insert_with(|| {
                let Plan::Stream(period) = self.plan else {
                    unreachable!()
                };
                tokio::time::interval(period)
            });
            if tick.poll_tick(cx).is_pending() {
                return Poll::Pending;
            }
            let i = self.next;
            self.next += 1;
            let nanos = self.shared.base.elapsed().as_nanos() as u64;
            self.shared.emitted[i].store(nanos.max(1), Ordering::SeqCst);
            return item(AgentEvent::TextDelta {
                text: format!("{i:0IDX_WIDTH$}"),
            });
        }
        if self.ended {
            return Poll::Ready(None);
        }
        self.ended = true;
        item(AgentEvent::TurnEnd {
            stop_reason: StopReason::EndTurn,
        })
    }
}

impl AgentSession for BenchSession {
    fn prompt(&self, input: UserInput) -> AgentFuture<'_, Result<Box<dyn AgentStream>, String>> {
        let UserInput::Text { text } = input;
        let plan = if text == "edit" {
            let body: String = (0..DIFF_LINES)
                .map(|i| format!("line {i} of the generated file\n"))
                .collect();
            std::fs::write(self.cwd.join("big.txt"), body).unwrap();
            Plan::Edit
        } else {
            Plan::Stream(Duration::from_nanos(1_000_000_000 / RATE))
        };
        let total = if matches!(plan, Plan::Stream(_)) {
            self.shared.emitted.len()
        } else {
            0
        };
        let stream = Paced {
            shared: self.shared.clone(),
            plan,
            next: 0,
            total,
            tick: None,
            ended: false,
        };
        Box::pin(async move { Ok(Box::new(stream) as Box<dyn AgentStream>) })
    }

    fn turn_completed(&self) {}

    fn answer_approval<'a>(
        &'a self,
        _request: &'a ApprovalRequest,
        _decision: ApprovalDecision,
    ) -> AgentFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn cancel(&self) -> AgentFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
}

struct World {
    _tmp: tempfile::TempDir,
    db: PathBuf,
    project: PathBuf,
    engine: Engine,
    shared: Arc<Shared>,
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new(hearth_core::git::program())
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Bench",
            "-c",
            "user.email=bench@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn world(deltas: usize) -> World {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let (home, project) = (base.join("home"), base.join("project"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    git(&project, &["init", "-q"]);
    std::fs::write(project.join("tracked"), "base\n").unwrap();
    git(&project, &["add", "tracked"]);
    git(&project, &["commit", "-qm", "base"]);
    let shared = Arc::new(Shared {
        base: Instant::now(),
        emitted: (0..deltas).map(|_| AtomicU64::new(0)).collect(),
        latencies_ms: Mutex::new(Vec::new()),
        received: AtomicU64::new(0),
        ended: Notify::new(),
    });
    let db = base.join("hearth.db");
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(db.clone()),
            home,
            roots: vec![],
            agents: vec![Registration {
                id: AgentId::QwenCode,
                label: "Bench",
                adapter: Arc::new(BenchAgent {
                    shared: shared.clone(),
                }),
            }],
        },
        shared.clone(),
    )
    .unwrap();
    World {
        _tmp: tmp,
        db,
        project,
        engine,
        shared,
    }
}

fn say(text: &str) -> UserInput {
    UserInput::Text { text: text.into() }
}

fn rows(diff: &hearth_engine::FileDiff) -> usize {
    diff.hunks.iter().map(|h| h.rows.len()).sum()
}

fn bench_diffs(rt: &tokio::runtime::Runtime) {
    let w = world(0);
    let e = &w.engine;
    let project = e.add_project(w.project.to_str().unwrap()).unwrap();

    // Turn diff: the agent adds a 5,000-line file during a turn.
    let thread = rt
        .block_on(e.create_thread(&project.id, AgentId::QwenCode))
        .unwrap()
        .id;
    rt.block_on(async {
        e.send_message(&thread, say("edit")).await.unwrap();
        w.shared.ended.notified().await;
    });
    let turn = e.review_turns(&thread).unwrap()[0].turn_id.clone();
    harness::measure("diff.turn_5000_lines_ms", 2, 25, || {
        rt.block_on(async {
            let start = Instant::now();
            let files = e.turn_diff_files(&thread, &turn).await.unwrap().unwrap();
            let file = files.iter().find(|f| f.path == "big.txt").unwrap();
            let diff = e
                .turn_diff_file(&thread, &turn, &file.id)
                .await
                .unwrap()
                .unwrap();
            let ms = harness::ms_since(start);
            assert_eq!(
                rows(&diff),
                DIFF_LINES,
                "the turn diff has every added line"
            );
            ms
        })
    });

    // Whole-worktree diff: the same change sits in a thread's worktree.
    let wt = rt
        .block_on(e.create_thread_in(&project.id, AgentId::QwenCode, Some("HEAD".into())))
        .unwrap();
    let cwd = hearth_core::store::Store::open(&w.db)
        .unwrap()
        .get_thread(&wt.id)
        .unwrap()
        .cwd;
    let body: String = (0..DIFF_LINES)
        .map(|i| format!("line {i} of the generated file\n"))
        .collect();
    std::fs::write(Path::new(&cwd).join("big.txt"), body).unwrap();
    harness::measure("diff.worktree_5000_lines_ms", 2, 25, || {
        rt.block_on(async {
            let start = Instant::now();
            let review = e
                .worktree_diff_files(&wt.id, &e.start_worktree_review(&wt.id))
                .await
                .unwrap()
                .unwrap();
            let file = review.files.iter().find(|f| f.path == "big.txt").unwrap();
            let diff = e
                .worktree_diff_file(&wt.id, &review.id, &file.id)
                .await
                .unwrap()
                .unwrap();
            let ms = harness::ms_since(start);
            assert_eq!(
                rows(&diff),
                DIFF_LINES,
                "the worktree diff has every added line"
            );
            ms
        })
    });
}

fn bench_stream(rt: &tokio::runtime::Runtime) {
    let seconds: u64 = std::env::var("BENCH_STREAM_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    let total = (seconds * RATE) as usize;
    let w = world(total);
    let project = w.engine.add_project(w.project.to_str().unwrap()).unwrap();
    rt.block_on(async {
        let thread = w
            .engine
            .create_thread(&project.id, AgentId::QwenCode)
            .await
            .unwrap()
            .id;
        w.engine.send_message(&thread, say("stream")).await.unwrap();
        w.shared.ended.notified().await;
    });
    assert_eq!(
        w.shared.received.load(Ordering::SeqCst) as usize,
        total,
        "no delta is lost"
    );
    let lat = w.shared.latencies_ms.lock().unwrap();
    harness::record("engine.stream_200tps_event_latency_ms", "ms", &lat);
}

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    bench_diffs(&rt);
    bench_stream(&rt);
}
