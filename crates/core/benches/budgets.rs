//! Data-path budget for opening a long thread (spec §7.1): `Store::load_thread` on 2,000 turns.

#[path = "harness.rs"]
mod harness;

use hearth_core::store::{NewThread, Store, TurnRole};
use hearth_protocol::{AgentId, PermissionMode};
use std::path::Path;
use std::time::Instant;

const TURNS: usize = 2000;

#[path = "seed/mod.rs"]
mod seed;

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
    seed::add_turns(
        &mut store,
        &thread.id,
        &session,
        TURNS / 2,
        &mut seed::Lcg(42),
    );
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
