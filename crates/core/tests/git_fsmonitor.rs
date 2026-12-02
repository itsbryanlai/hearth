#![cfg(unix)]
use hearth_core::git;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn sh(repo: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .arg("-C")
        .arg(repo)
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

// Fails if any git Hearth starts honours a repo-configured core.fsmonitor program.
#[test]
fn repo_fsmonitor_program_never_runs_for_hearth_git_commands() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let home = base.join("home");
    fs::create_dir(&home).unwrap();
    let repo = base.join("repo");
    fs::create_dir(&repo).unwrap();
    sh(&repo, &["init", "-q"]);
    fs::write(repo.join("a.txt"), "x\n").unwrap();
    sh(&repo, &["add", "a.txt"]);
    let marker = base.join("marker");
    let hook = base.join("fsm.sh");
    fs::write(
        &hook,
        format!("#!/bin/sh\necho ran >> '{}'\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    sh(&repo, &["config", "core.fsmonitor", hook.to_str().unwrap()]);

    // Sanity: a plain git runs it, so this test can fail.
    sh(&repo, &["status"]);
    assert!(
        marker.exists(),
        "plain git should run the fsmonitor program"
    );
    fs::remove_file(&marker).unwrap();

    git::staged_review(&repo, &home).expect("staged review runs");
    let _ = git::uncommitted_changes_command(&repo, &home)
        .output()
        .unwrap();
    let _ = git::network_command("git", &repo, &home)
        .args(["status"])
        .output()
        .unwrap();
    assert!(!marker.exists(), "repo fsmonitor program ran");
}
