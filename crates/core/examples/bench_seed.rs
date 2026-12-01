//! Seeds the data a native window benchmark opens: one project on a throwaway git repo, a
//! 2,000-turn thread, a worktree thread whose worktree holds a 5,000-line change, and five
//! ordinary threads, plus an empty thread the probe reports its results into. Uses the store's public API, so the schema is always the current one.
//!
//! Usage: `cargo run --release -p hearth-core --example bench_seed -- <home> <work> <data-dir>`
//! `<home>` is the HOME the app will run with, `<work>` an empty directory for the repo, and
//! `<data-dir>` the app's data directory (it receives `hearth.db`).

#[path = "../benches/seed/mod.rs"]
mod seed;

use hearth_core::git;
use hearth_core::store::{NewThread, Store};
use hearth_protocol::{AgentId, PermissionMode};
use std::path::{Path, PathBuf};
use std::process::Command;

fn run_git(dir: &Path, home: &Path, args: &[&str]) {
    let out = Command::new(hearth_core::git::program())
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Bench",
            "-c",
            "user.email=bench@example.invalid",
        ])
        .args(args)
        .env("HOME", home)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn main() {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [home, work, data] = args.as_slice() else {
        panic!("usage: bench_seed <home> <work> <data-dir>");
    };
    let work = work.canonicalize().expect("work dir exists");
    let project_dir = work.join("project");
    std::fs::create_dir_all(&project_dir).unwrap();
    run_git(&project_dir, home, &["init", "-q"]);
    std::fs::write(project_dir.join("tracked"), "base\n").unwrap();
    run_git(&project_dir, home, &["add", "tracked"]);
    run_git(&project_dir, home, &["commit", "-qm", "base"]);

    std::fs::create_dir_all(data).unwrap();
    let mut store = Store::open(&data.join("hearth.db")).unwrap();
    let project = store.add_project(&project_dir, "bench").unwrap();
    let cwd = project_dir.to_string_lossy().into_owned();
    let mut rng = seed::Lcg(42);
    let mut thread = |store: &mut Store, title: &str, new: NewThread<'_>, pairs: usize| {
        let t = store
            .create_thread(&project.id, NewThread { title, ..new })
            .unwrap();
        let session = store
            .start_agent_session(
                &t.id,
                &AgentId::QwenCode,
                "bench-model",
                PermissionMode::Default,
                None,
            )
            .unwrap();
        seed::add_turns(store, &t.id, &session, pairs, &mut rng);
    };
    let plain = || NewThread {
        title: "",
        cwd: &cwd,
        ..Default::default()
    };

    thread(&mut store, "bench long 2000", plain(), 1000);

    let tree = git::create_in(&project_dir, home, "HEAD", None).expect("worktree");
    let tree_cwd = tree.path.to_string_lossy().into_owned();
    thread(
        &mut store,
        "bench worktree",
        NewThread {
            title: "",
            cwd: &tree_cwd,
            worktree_path: Some(&tree_cwd),
            branch: Some(&tree.branch),
            base_ref: Some(&tree.base),
            ..Default::default()
        },
        3,
    );
    let body: String = (0..5000)
        .map(|i| format!("line {i} of the generated file\n"))
        .collect();
    std::fs::write(tree.path.join("big.txt"), body).unwrap();

    for n in 1..=5 {
        thread(&mut store, &format!("bench plain {n}"), plain(), 4);
    }
    // The probe reports its numbers by sending them as messages here (see scripts/bench/probe.js).
    thread(&mut store, "bench results", plain(), 0);
    println!("seeded {}", data.join("hearth.db").display());
}
