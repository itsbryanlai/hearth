//! Data-path budget for opening a long thread (spec §7.1): `Store::load_thread` on 2,000 turns.

#[path = "harness.rs"]
mod harness;

use hearth_core::store::{NewEvent, NewThread, Store, TurnRole};
use hearth_protocol::{
    AgentEvent, AgentId, PermissionMode, StopReason, ToolKind, ToolStatus, UserInput,
};
use std::path::Path;
use std::time::Instant;

const TURNS: usize = 2000;

/// A fixed-seed generator so every run builds the same thread.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn build(db: &Path) -> hearth_protocol::ThreadId {
    let mut store = Store::open(db).unwrap();
    let project = store
        .add_project(Path::new("/bench/project"), "bench")
        .unwrap();
    let thread = store
        .create_thread(
            &project.id,
            NewThread {
                title: "bench",
                cwd: "/bench/project",
                ..Default::default()
            },
        )
        .unwrap();
    let session = store
        .start_agent_session(
            &thread.id,
            &AgentId::QwenCode,
            "bench-model",
            PermissionMode::Default,
            None,
        )
        .unwrap();
    let mut rng = Lcg(42);
    for i in 0..TURNS / 2 {
        let user = store
            .start_turn(&thread.id, &session, TurnRole::User, None)
            .unwrap();
        store
            .set_turn_input(
                &user.id,
                &UserInput::Text {
                    text: format!("request number {i}"),
                },
            )
            .unwrap();
        let turn = store
            .start_turn(&thread.id, &session, TurnRole::Assistant, None)
            .unwrap();
        let mut events = vec![NewEvent {
            event: AgentEvent::ReasoningDelta {
                text: "thinking about the request".into(),
            },
            raw: None,
        }];
        for chunk in 0..(3 + rng.next(5)) {
            let text = format!(
                "chunk {chunk} {}",
                "word ".repeat(20 + rng.next(60) as usize)
            );
            events.push(NewEvent {
                event: AgentEvent::TextDelta { text },
                raw: None,
            });
        }
        let call = format!("call-{i}");
        events.push(NewEvent {
            event: AgentEvent::ToolStart {
                tool_call_id: call.clone(),
                tool: "read".into(),
                tool_kind: ToolKind::Read,
                title: "Read a file".into(),
            },
            raw: None,
        });
        events.push(NewEvent {
            event: AgentEvent::ToolOutput {
                tool_call_id: call.clone(),
                text: "line\n".repeat(30),
            },
            raw: None,
        });
        events.push(NewEvent {
            event: AgentEvent::ToolEnd {
                tool_call_id: call,
                status: ToolStatus::Completed,
            },
            raw: None,
        });
        events.push(NewEvent {
            event: AgentEvent::TurnEnd {
                stop_reason: StopReason::EndTurn,
            },
            raw: None,
        });
        store.append_events(&turn.id, &events).unwrap();
    }
    thread.id
}

fn main() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("bench.db");
    let thread = build(&db);
    harness::measure("store.load_thread_2000_turns_ms", 2, 15, || {
        let store = Store::open(&db).unwrap();
        let start = Instant::now();
        let loaded = store.load_thread(&thread).unwrap();
        let ms = harness::ms_since(start);
        assert_eq!(loaded.turns.len(), TURNS, "every turn is loaded");
        assert!(
            loaded
                .turns
                .iter()
                .filter(|t| t.turn.role == TurnRole::Assistant)
                .all(|t| t.events.len() >= 7),
            "no events are dropped"
        );
        ms
    });
}
