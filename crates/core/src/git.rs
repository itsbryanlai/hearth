//! Local Git worktree operations. Commands never use a shell or a remote.
use crate::fsguard::FsGuard;
use hearth_protocol::ThreadId;
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
    pub base: String,
}

fn git(cwd: &Path, home: &Path, args: &[&str]) -> Result<String, String> {
    let output = local_command(cwd, home)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// One file of the changes to commit: a raw diff status and the path bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedFile {
    pub status: String,
    pub path: Vec<u8>,
}

/// A review of every uncommitted change (the name is historical). `staged_identity`
/// is the raw diff of the content a commit would hold, so any later edit changes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedReview {
    pub branch: String,
    pub head: Option<String>,
    pub files: Vec<StagedFile>,
    pub staged_identity: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitResult {
    pub branch: String,
    pub id: String,
    /// True when Git hooks made the commit differ from the reviewed changes.
    pub hooks_changed: bool,
}

/// A refused or suspect commit. `committed` holds the id when Git did create a
/// commit, so the caller can still require a review of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitError {
    pub message: String,
    pub committed: Option<String>,
}

impl From<String> for CommitError {
    fn from(message: String) -> Self {
        Self {
            message,
            committed: None,
        }
    }
}

impl From<&str> for CommitError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

/// The Git executable to spawn. On macOS `/usr/bin/git` is a shim that looks up the
/// developer tools on every start, which costs more than many Git commands; the
/// real binary sits next to the exec path the shim reports. Resolved once per
/// process; any surprise falls back to the PATH name `git`.
pub fn program() -> &'static OsStr {
    static PROGRAM: std::sync::OnceLock<OsString> = std::sync::OnceLock::new();
    let resolved = PROGRAM.get_or_init(|| {
        resolve_program(
            cfg!(target_os = "macos"),
            std::env::var_os("PATH").as_deref(),
            file_mode,
            || {
                let out = Command::new(SHIM)
                    .env_clear()
                    .arg("--exec-path")
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .ok()?;
                out.status
                    .success()
                    .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            },
        )
    });
    // A toolchain switched or removed mid-session: use the PATH name for this call.
    if resolved != "git" && file_mode(Path::new(resolved)).is_none_or(|mode| mode & 0o111 == 0) {
        return OsStr::new("git");
    }
    resolved
}

/// The permission bits of a regular file (symlinks followed), or `None`.
fn file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).ok()?;
    meta.is_file().then(|| meta.permissions().mode())
}

const SHIM: &str = "/usr/bin/git";

fn resolve_program(
    macos: bool,
    path: Option<&OsStr>,
    file_mode: impl Fn(&Path) -> Option<u32>,
    exec_path: impl FnOnce() -> Option<String>,
) -> OsString {
    let fallback = OsString::from("git");
    if !macos {
        return fallback;
    }
    let first = std::env::split_paths(path.unwrap_or_default())
        .map(|dir| dir.join("git"))
        .find(|candidate| file_mode(candidate).is_some());
    if first.as_deref() != Some(Path::new(SHIM)) {
        return fallback;
    }
    let Some(exec) = exec_path() else {
        return fallback;
    };
    let exec = Path::new(&exec);
    if !exec.is_absolute() {
        return fallback;
    }
    match exec
        .parent()
        .and_then(Path::parent)
        .map(|prefix| prefix.join("bin/git"))
    {
        Some(real) if file_mode(&real).is_some_and(|mode| mode & 0o111 != 0) => {
            real.into_os_string()
        }
        _ => fallback,
    }
}

/// Switches off a repo-configured fsmonitor program for this command and any git it
/// starts (`gh` does): the repo config is writable by the agent, and git would run
/// the program on status, diff and add. Environment config outranks repo config
/// (git 2.31 or newer).
pub fn disable_repo_fsmonitor(command: &mut Command) -> &mut Command {
    command
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.fsmonitor")
        .env("GIT_CONFIG_VALUE_0", "false")
}

fn local_command(cwd: &Path, home: &Path) -> Command {
    let mut command = Command::new(program());
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(cwd)
        // Works on every git; the env form below needs git 2.31 or newer.
        .args(["-c", "core.fsmonitor=false"]);
    disable_repo_fsmonitor(&mut command);
    command
}

/// Parses `diff --raw -z --no-renames` output into files.
fn parse_raw_files(identity: &[u8]) -> Result<Vec<StagedFile>, String> {
    let mut parts = identity.split(|b| *b == 0);
    let mut files = Vec::new();
    while let Some(record) = parts.next() {
        if record.is_empty() {
            break;
        }
        let path = parts
            .next()
            .ok_or("Unsupported staged Git metadata; resolve the index and retry.")?;
        let status = record
            .rsplit(|b| *b == b' ')
            .next()
            .ok_or("Unsupported staged Git metadata")?;
        let status = std::str::from_utf8(status).map_err(|_| "Unsupported staged Git metadata")?;
        if status.len() != 1 || !matches!(status, "A" | "M" | "D" | "T") {
            return Err("Unsupported staged Git metadata; resolve the index and retry.".into());
        }
        files.push(StagedFile {
            status: status.into(),
            path: path.to_vec(),
        });
    }
    Ok(files)
}

fn refuse_operation_in_progress(cwd: &Path, home: &Path) -> Result<(), String> {
    for (name, label) in [
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ] {
        if git(cwd, home, &["rev-parse", "-q", "--verify", name]).is_ok() {
            return Err(format!(
                "A {label} is in progress in this checkout; finish or abort it in a terminal, then review again."
            ));
        }
    }
    Ok(())
}

/// The command that prints the checkout's branch (empty output or failure: detached).
/// The caller runs it, so it can bound the wait. A repo-configured fsmonitor program
/// is switched off: the repo config is writable by the agent.
pub fn current_branch_command(cwd: &Path, home: &Path) -> Command {
    let mut command = local_command(cwd, home);
    command.args(["symbolic-ref", "--quiet", "--short", "HEAD"]);
    command
}

/// The command that lists uncommitted changes (staged, unstaged, untracked and not
/// ignored); read-only (no optional index lock) and with fsmonitor switched off.
pub fn uncommitted_changes_command(cwd: &Path, home: &Path) -> Command {
    let mut command = local_command(cwd, home);
    command.args([
        "--no-optional-locks",
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--no-renames",
    ]);
    command
}

/// Parses the output of [`uncommitted_changes_command`] into `(status, path)`.
/// Status is one letter as in a worktree diff: `A` (also untracked), `M`, `D`.
pub fn parse_uncommitted_changes(stdout: &[u8]) -> Vec<(String, String)> {
    let mut files = Vec::new();
    for record in stdout.split(|b| *b == 0) {
        if record.len() < 4 {
            continue;
        }
        let (x, y) = (record[0], record[1]);
        let path = String::from_utf8_lossy(&record[3..]).into_owned();
        let status = match (x, y) {
            (b'?', _) | (b'A', _) => "A",
            (b'D', _) | (_, b'D') => "D",
            _ => "M",
        };
        files.push((status.to_owned(), path));
    }
    files
}

/// Makes each temporary index name unique within the process.
static NEXT_INDEX: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A throwaway index holding HEAD plus every uncommitted change (staged, unstaged and
/// untracked, never ignored files), so the user's real index is not written. It
/// lives under the checkout's git dir and is removed when dropped.
struct ChangesIndex {
    path: PathBuf,
}

impl ChangesIndex {
    fn build(cwd: &Path, home: &Path) -> Result<Self, String> {
        let rel = git(
            cwd,
            home,
            &[
                "rev-parse",
                "--git-path",
                &format!(
                    "hearth-review-index-{}-{}",
                    std::process::id(),
                    NEXT_INDEX.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                ),
            ],
        )?;
        let path = if Path::new(&rel).is_absolute() {
            PathBuf::from(rel)
        } else {
            cwd.join(rel)
        };
        let index = Self { path };
        let has_head = local_command(cwd, home)
            .args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .output()
            .map_err(|e| format!("Cannot run Git: {e}"))?
            .status
            .success();
        if has_head {
            index.run(cwd, home, &["read-tree", "HEAD"])?;
        }
        index.run(cwd, home, &["add", "-A"])?;
        Ok(index)
    }

    fn command(&self, cwd: &Path, home: &Path) -> Command {
        let mut command = local_command(cwd, home);
        command.env("GIT_INDEX_FILE", &self.path);
        command
    }

    fn run(&self, cwd: &Path, home: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
        let output = self
            .command(cwd, home)
            .args(args)
            .output()
            .map_err(|e| format!("Cannot run Git: {e}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
        }
        Ok(output.stdout)
    }
}

impl Drop for ChangesIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(self.path.with_extension("lock"));
    }
}

const RAW_DIFF_ARGS: [&str; 7] = [
    "diff",
    "--cached",
    "--raw",
    "-z",
    "--no-abbrev",
    "--no-renames",
    "--no-ext-diff",
];

/// Reviews every uncommitted change in the checkout as the content a commit would
/// hold (the "changes to commit"). The real index is not touched.
pub fn staged_review(cwd: &Path, home: &Path) -> Result<StagedReview, String> {
    review_changes(cwd, home, false)
}

/// The review of what the real index holds (used by commit right after `add -A`).
fn staged_review_of_index(cwd: &Path, home: &Path) -> Result<StagedReview, String> {
    review_changes(cwd, home, true)
}

fn review_changes(cwd: &Path, home: &Path, real_index: bool) -> Result<StagedReview, String> {
    let branch = git(cwd, home, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map_err(|_| {
        "Checkout is detached or Git is unavailable; select a branch and try again.".to_owned()
    })?;
    let output = local_command(cwd, home)
        .args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .output()
        .map_err(|e| format!("Cannot run Git: {e}"))?;
    let head = if output.status.success() {
        Some(
            String::from_utf8(output.stdout)
                .map_err(|e| e.to_string())?
                .trim()
                .to_owned(),
        )
    } else if output.status.code() == Some(1) {
        None
    } else {
        return Err(format!(
            "Cannot read HEAD: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    };
    let identity = if real_index {
        let output = local_command(cwd, home)
            .args(RAW_DIFF_ARGS)
            .output()
            .map_err(|e| format!("Cannot run Git: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "Cannot review the changes: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        output.stdout
    } else {
        ChangesIndex::build(cwd, home)?
            .run(cwd, home, &RAW_DIFF_ARGS)
            .map_err(|e| format!("Cannot review the changes: {e}"))?
    };
    let files = parse_raw_files(&identity)?;
    Ok(StagedReview {
        branch,
        head,
        files,
        staged_identity: identity,
    })
}

pub fn commit_staged(
    cwd: &Path,
    home: &Path,
    review: &StagedReview,
    message: &str,
) -> Result<CommitResult, CommitError> {
    if message.trim().is_empty() {
        return Err("Enter a commit message.".into());
    }
    refuse_operation_in_progress(cwd, home)?;
    // Check staleness against a temporary index first, so a refusal leaves the real
    // index untouched; then stage everything and check again (guards a late edit).
    let preview = staged_review(cwd, home)?;
    if preview.files.is_empty() {
        return Err("There are no changes to commit.".into());
    }
    if &preview != review {
        return Err("The changes moved since the review; review them again.".into());
    }
    git(cwd, home, &["add", "-A"])?;
    let current = staged_review_of_index(cwd, home)?;
    if current.files.is_empty() {
        return Err("There are no changes to commit.".into());
    }
    if &current != review {
        return Err("The changes moved since the review; review them again.".into());
    }
    let mut child = local_command(cwd, home)
        .args(["commit", "-F", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot run Git: {e}"))?;
    let write_result = child
        .stdin
        .take()
        .ok_or("Cannot send the commit message to Git")?
        .write_all(message.as_bytes());
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    write_result.map_err(|e| format!("Cannot send the commit message to Git: {e}"))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let details = [stdout.trim(), stderr.trim()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!("Git refused the commit: {details}").into());
    }
    let id = git(cwd, home, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let created = |message: String| CommitError {
        message,
        committed: Some(id.clone()),
    };
    let branch =
        git(cwd, home, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map_err(created)?;
    let parents = git(cwd, home, &["rev-list", "--parents", "-n", "1", &id]).map_err(created)?;
    let mut fields = parents.split_whitespace();
    let recorded_id = fields.next();
    let parent = fields.next();
    if branch != review.branch
        || recorded_id != Some(id.as_str())
        || parent != review.head.as_deref()
        || fields.next().is_some()
    {
        return Err(created("Git reported success, but the branch or commit parents changed; inspect the checkout before continuing.".into()));
    }
    // Same record format as the reviewed `diff --cached --raw -z`; a hook that
    // re-staged or reformatted files makes the commit's own change set differ.
    let committed = local_command(cwd, home)
        .args([
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--no-ext-diff",
            "--no-commit-id",
            "--root",
            &id,
        ])
        .output()
        .map_err(|e| created(format!("Cannot run Git: {e}")))?;
    if !committed.status.success() {
        return Err(created(format!(
            "Committed {id}, but could not verify it against the review: {}",
            String::from_utf8_lossy(&committed.stderr).trim()
        )));
    }
    let hooks_changed = committed.stdout != review.staged_identity;
    Ok(CommitResult {
        branch,
        id,
        hooks_changed,
    })
}

/// A hook-changed commit that must be looked at before it is pushed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushReview {
    pub commit: String,
    pub files: Vec<StagedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushResult {
    pub remote: String,
    pub branch: String,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrDraft {
    pub title: String,
    pub body: String,
}

/// A command for a step that may touch the network (git push, gh). It gets a
/// cleared environment plus only what an already signed-in tool needs; Hearth
/// never reads those values itself.
pub fn network_command(program: impl AsRef<OsStr>, cwd: &Path, home: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(cwd);
    disable_repo_fsmonitor(&mut command);
    for name in ["USER", "SSH_AUTH_SOCK"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

/// Replaces `scheme://userinfo@` with `scheme://***@` so a remote URL that
/// embeds credentials never reaches an error message.
pub fn redact_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(i) => {
                out.push_str("***");
                rest = &tail[i..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

fn current_branch(cwd: &Path, home: &Path) -> Result<String, String> {
    let branch = git(cwd, home, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map_err(|_| "Checkout is detached; select a branch and try again.".to_owned())?;
    if branch.starts_with('-') {
        return Err(format!(
            "Branch `{branch}` starts with `-` and cannot be pushed; rename it in a terminal first."
        ));
    }
    Ok(branch)
}

fn head_commit(cwd: &Path, home: &Path) -> Result<String, String> {
    git(cwd, home, &["rev-parse", "--verify", "HEAD^{commit}"])
        .map_err(|_| "This branch has no commits yet.".to_owned())
}

/// The branch's configured remote, else `origin`; it must exist.
fn remote_for(cwd: &Path, home: &Path, branch: &str) -> Result<String, String> {
    let key = format!("branch.{branch}.remote");
    let remote = git(cwd, home, &["config", "--get", &key])
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "origin".to_owned());
    if remote.starts_with('-') || remote == "." {
        return Err(format!("Remote `{remote}` cannot be used to push."));
    }
    git(cwd, home, &["remote", "get-url", &remote])
        .map_err(|_| format!("No remote named `{remote}`; add one in a terminal first."))?;
    Ok(remote)
}

pub fn commit_files(cwd: &Path, home: &Path, commit: &str) -> Result<Vec<StagedFile>, String> {
    if commit.len() < 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Not a commit id.".into());
    }
    let output = local_command(cwd, home)
        .args([
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--no-ext-diff",
            "--no-commit-id",
            "--root",
            commit,
        ])
        .output()
        .map_err(|e| format!("Cannot run Git: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "Cannot read commit {commit}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_raw_files(&output.stdout)
}

pub fn push_branch(cwd: &Path, home: &Path) -> Result<PushResult, String> {
    refuse_operation_in_progress(cwd, home)?;
    let branch = current_branch(cwd, home)?;
    let head = head_commit(cwd, home)?;
    let remote = remote_for(cwd, home, &branch)?;
    // Push exactly the commit that was resolved (and reviewed), not whatever HEAD is later.
    let refspec = format!("{head}:refs/heads/{branch}");
    let output = network_command(program(), cwd, home)
        .args(["push", &remote, &refspec])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Cannot run Git: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let details = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(format!(
            "Git could not push: {}",
            redact_credentials(details)
        ));
    }
    git(
        cwd,
        home,
        &[
            "branch",
            &format!("--set-upstream-to={remote}/{branch}"),
            &branch,
        ],
    )
    .map_err(|e| {
        format!(
            "Pushed, but Git could not set the upstream: {}",
            redact_credentials(&e)
        )
    })?;
    Ok(PushResult {
        remote,
        branch,
        head,
    })
}

pub fn pr_draft(cwd: &Path, home: &Path) -> Result<PrDraft, String> {
    head_commit(cwd, home)?;
    let title = git(cwd, home, &["log", "-1", "--format=%s", "HEAD"])?;
    let body = git(cwd, home, &["log", "-1", "--format=%b", "HEAD"])?;
    Ok(PrDraft { title, body })
}

/// What an agent is shown to draft a commit message: every uncommitted change with
/// its status and the patch, cut to `limit` bytes. The real index is not touched.
pub fn staged_context(cwd: &Path, home: &Path, limit: usize) -> Result<String, String> {
    let index = ChangesIndex::build(cwd, home)?;
    let text = |args: &[&str]| -> Result<String, String> {
        Ok(String::from_utf8_lossy(&index.run(cwd, home, args)?)
            .trim()
            .to_owned())
    };
    let files = text(&[
        "diff",
        "--cached",
        "--no-ext-diff",
        "--no-textconv",
        "--name-status",
    ])?;
    if files.is_empty() {
        return Err("There are no changes to describe.".into());
    }
    let patch = text(&["diff", "--cached", "--no-ext-diff", "--no-textconv"])?;
    Ok(format!(
        "Changed files:\n{files}\n\nPatch:\n{}",
        truncate_text(&patch, limit)
    ))
}

/// What an agent is shown to draft a pull request: the commit messages and the
/// `--stat` of the commits ahead of `base` (else of the upstream default
/// branch, else of HEAD alone), cut to `limit` bytes.
pub fn branch_context(
    cwd: &Path,
    home: &Path,
    base: Option<&str>,
    limit: usize,
) -> Result<String, String> {
    head_commit(cwd, home)?;
    let usable = |name: &str| {
        let spec = format!("{name}^{{commit}}");
        git(cwd, home, &["rev-parse", "--verify", "--quiet", &spec]).is_ok()
    };
    let base = base
        .filter(|name| *name != "HEAD" && usable(name))
        .map(str::to_owned)
        .or_else(|| {
            git(
                cwd,
                home,
                &[
                    "symbolic-ref",
                    "--quiet",
                    "--short",
                    "refs/remotes/origin/HEAD",
                ],
            )
            .ok()
            .filter(|name| usable(name))
        })
        .or_else(|| usable("HEAD~1").then(|| "HEAD~1".to_owned()))
        .ok_or("There are no commits on this branch to describe.")?;
    let range = format!("{base}..HEAD");
    let log = git(cwd, home, &["log", "--no-color", "--format=%s%n%b", &range])?;
    if log.is_empty() {
        return Err("There are no commits ahead of the base to describe.".into());
    }
    let stat = git(
        cwd,
        home,
        &["diff", "--no-ext-diff", "--no-textconv", "--stat", &range],
    )?;
    Ok(format!(
        "Commits ahead of {base}:\n{log}\n\nChanged files:\n{}",
        truncate_text(&stat, limit)
    ))
}

/// `text` cut at a character boundary to at most `limit` bytes, with a note when cut.
fn truncate_text(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[diff truncated]", &text[..end])
}

/// The branch to open a PR for, once the remote branch holds exactly HEAD.
pub fn pr_branch(cwd: &Path, home: &Path) -> Result<String, String> {
    let branch = current_branch(cwd, home)?;
    let head = head_commit(cwd, home)?;
    let remote = remote_for(cwd, home, &branch)?;
    let tracking = format!("refs/remotes/{remote}/{branch}^{{commit}}");
    let pushed = git(cwd, home, &["rev-parse", "--verify", "--quiet", &tracking]).ok();
    if pushed.as_deref() != Some(head.as_str()) {
        return Err("Push this branch first; the remote does not have your latest commit.".into());
    }
    Ok(branch)
}

fn check_root(path: &Path, home: &Path) -> Result<PathBuf, String> {
    let guard = FsGuard::new([path.to_path_buf()], home.to_path_buf());
    Ok(guard
        .try_check(path)
        .map_err(|e| e.to_string())?
        .as_path()
        .to_path_buf())
}

pub fn project_root(project: &Path, home: &Path) -> Result<PathBuf, String> {
    let project = check_root(project, home)?;
    let guard = FsGuard::new([project.clone()], home.to_path_buf());
    if !guard.git_metadata(&project, &guard)? {
        return Err("This project has no Git metadata.".into());
    }
    let root = git(&project, home, &["rev-parse", "--show-toplevel"])?;
    if guard
        .try_check(Path::new(&root))
        .map_err(|e| e.to_string())?
        .as_path()
        != project
    {
        return Err("The project must be the root of its Git repository.".into());
    }
    let common = git(&project, home, &["rev-parse", "--git-common-dir"])?;
    guard
        .try_check(&project.join(common))
        .map_err(|_| "Git common metadata is outside the project".to_owned())?;
    Ok(project)
}

pub fn base(project: &Path, home: &Path) -> Result<String, String> {
    let project = project_root(project, home)?;
    git(&project, home, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    Ok(git(
        &project,
        home,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
    )
    .unwrap_or_else(|_| "HEAD".into()))
}

fn parent(project: &Path) -> Result<PathBuf, String> {
    let sibling = project.parent().ok_or("Project has no parent directory")?;
    let name = project.file_name().ok_or("Project has no name")?;
    Ok(sibling.join(".hearth-worktrees").join(name))
}

pub fn create(project: &Path, home: &Path, requested_base: &str) -> Result<Worktree, String> {
    create_in(project, home, requested_base, None)
}

pub fn create_in(
    project: &Path,
    home: &Path,
    requested_base: &str,
    selected: Option<&Path>,
) -> Result<Worktree, String> {
    let project = project_root(project, home)?;
    let revision = format!("{requested_base}^{{commit}}");
    let base = git(
        &project,
        home,
        &["rev-parse", "--verify", "--end-of-options", &revision],
    )?;
    let default_parent = parent(&project)?;
    let top = selected.unwrap_or(default_parent.parent().ok_or("Invalid destination")?);
    let parent = top.join(project.file_name().ok_or("Project has no name")?);
    let guard = FsGuard::new([project.clone()], home.to_path_buf());
    for dir in [top, parent.as_path()] {
        guard.worktree_component(&project, top, dir, selected.is_none() || dir != top, false)?;
    }
    let slug = ThreadId::new().0;
    let branch = format!("hearth/{slug}");
    let path = parent.join(&slug);
    guard.worktree_component(&project, top, &path, false, true)?;
    let path_text = path.to_str().ok_or("Worktree path is not valid UTF-8")?;
    git(
        &project,
        home,
        &["worktree", "add", "-b", &branch, path_text, &base],
    )
    .map_err(|e| {
        format!(
            "{e}; check for a partially created worktree at {} or branch {branch}",
            path.display()
        )
    })?;
    let path = validate_in(&project, home, &path, selected).map_err(|e| {
        format!(
            "{e}; worktree may need manual cleanup at {} on {branch}",
            path.display()
        )
    })?;
    Ok(Worktree { path, branch, base })
}

pub fn validate(project: &Path, home: &Path, path: &Path) -> Result<PathBuf, String> {
    validate_in(project, home, path, None)
}

pub fn validate_in(
    project: &Path,
    home: &Path,
    path: &Path,
    selected: Option<&Path>,
) -> Result<PathBuf, String> {
    let project = project_root(project, home)?;
    let default_parent = parent(&project)?;
    let top = selected.unwrap_or(default_parent.parent().ok_or("Invalid destination")?);
    let parent = top.join(project.file_name().ok_or("Project has no name")?);
    let guard = FsGuard::new([project.clone()], home.to_path_buf());
    for dir in [top, parent.as_path(), path] {
        guard.worktree_component(&project, top, dir, false, false)?;
    }
    let canonical = check_root(path, home)?;
    let expected_parent = check_root(&parent, home)?;
    if canonical.parent() != Some(expected_parent.as_path()) || path != canonical {
        return Err("Worktree is outside its expected directory".into());
    }
    let worktree_guard = FsGuard::new([canonical.clone()], home.to_path_buf());
    if !worktree_guard.git_metadata(&canonical, &guard)? {
        return Err("Worktree Git metadata is missing.".into());
    }
    let common = |cwd: &Path| -> Result<PathBuf, String> {
        let value = git(cwd, home, &["rev-parse", "--git-common-dir"])?;
        Ok(guard
            .try_check(&cwd.join(value))
            .map_err(|_| "Git common metadata is outside the project".to_owned())?
            .as_path()
            .to_path_buf())
    };
    if common(&project)? != common(&canonical)?
        || git(&canonical, home, &["rev-parse", "--show-toplevel"])? != canonical.to_string_lossy()
    {
        return Err("Worktree does not belong to this project".into());
    }
    Ok(canonical)
}

/// Files that removing a worktree would delete, found before anything is removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirtyWorktree {
    /// The first paths (relative to the worktree), at most [`DIRTY_FILE_LIMIT`].
    pub files: Vec<String>,
    /// Paths beyond `files`.
    pub more: usize,
    /// Files marked assume-unchanged or skip-worktree, which `status` does not show.
    pub hidden: usize,
}

pub const DIRTY_FILE_LIMIT: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveOutcome {
    Removed { tip: String },
    NeedsConfirm(DirtyWorktree),
}

/// Removes a Hearth worktree. A worktree with uncommitted, ignored or hidden files is left alone
/// and reported unless `discard` is set; every other check applies either way.
pub fn remove_worktree(
    project: &Path,
    home: &Path,
    path: &Path,
    selected: Option<&Path>,
    branch: &str,
    discard: bool,
) -> Result<RemoveOutcome, String> {
    let path = validate_in(project, home, path, selected)
        .map_err(|error| format!("Worktree is missing or invalid: {error}"))?;
    let slug = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid worktree path")?;
    if branch != format!("hearth/{slug}")
        || git(&path, home, &["symbolic-ref", "--short", "HEAD"])? != branch
    {
        return Err("Branch does not match the recorded worktree.".into());
    }
    let tip = git(&path, home, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    // Not `git()`: its output is trimmed, which would eat the first entry's leading space.
    let status = {
        let output = local_command(&path, home)
            .args([
                "status",
                "--porcelain",
                "-z",
                "--untracked-files=all",
                "--ignored",
            ])
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
        }
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let mut paths = Vec::new();
    let mut entries = status.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        let renamed = entry.starts_with(['R', 'C']);
        paths.push(entry.get(3..).unwrap_or(entry).to_owned());
        if renamed {
            entries.next();
        }
    }
    // assume-unchanged and skip-worktree files are invisible to `status`.
    let hidden = git(&path, home, &["ls-files", "-v", "-z"])?
        .split('\0')
        .filter(|entry| {
            entry
                .chars()
                .next()
                .is_some_and(|tag| tag.is_ascii_lowercase() || tag == 'S')
        })
        .count();
    if (!paths.is_empty() || hidden > 0) && !discard {
        let more = paths.len().saturating_sub(DIRTY_FILE_LIMIT);
        paths.truncate(DIRTY_FILE_LIMIT);
        return Ok(RemoveOutcome::NeedsConfirm(DirtyWorktree {
            files: paths,
            more,
            hidden,
        }));
    }
    let project = project_root(project, home)?;
    let path = path.to_str().ok_or("Worktree path is not valid UTF-8")?;
    let mut args = vec!["worktree", "remove"];
    if discard {
        args.push("--force");
    }
    args.extend(["--", path]);
    git(&project, home, &args)?;
    Ok(RemoveOutcome::Removed { tip })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteBranchOutcome {
    Deleted {
        tip: String,
    },
    NeedsConfirm {
        unmerged_commits: usize,
        tip: String,
    },
}

pub fn delete_worktree_branch(
    project: &Path,
    home: &Path,
    path: &Path,
    selected: Option<&Path>,
    branch: &str,
    tip: &str,
    discard: bool,
) -> Result<DeleteBranchOutcome, String> {
    let project = project_root(project, home)?;
    let default_parent = parent(&project)?;
    let top = selected.unwrap_or(default_parent.parent().ok_or("Invalid destination")?);
    let expected_parent = top.join(project.file_name().ok_or("Project has no name")?);
    let guard = FsGuard::new([project.clone()], home.to_path_buf());
    for dir in [top, expected_parent.as_path()] {
        guard.worktree_component(&project, top, dir, false, false)?;
    }
    guard
        .worktree_component(&project, top, path, false, true)
        .map_err(|_| "Worktree still exists or its path is invalid.".to_owned())?;
    let slug = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid worktree path")?;
    if branch != format!("hearth/{slug}") {
        return Err("Branch does not match the recorded worktree.".into());
    }
    let revision = format!("refs/heads/{branch}^{{commit}}");
    if git(
        &project,
        home,
        &["rev-parse", "--verify", "--end-of-options", &revision],
    )? != tip
    {
        return Err("Branch changed since worktree removal.".into());
    }
    let reference = format!("refs/heads/{branch}");
    let occupied = format!("branch {reference}");
    if git(&project, home, &["worktree", "list", "--porcelain", "-z"])?
        .split('\0')
        .any(|field| field == occupied)
    {
        return Err("Branch is used by another worktree.".into());
    }
    if !discard
        && git(
            &project,
            home,
            &["merge-base", "--is-ancestor", tip, "HEAD"],
        )
        .is_err()
    {
        let range = format!("HEAD..{tip}");
        let unmerged_commits = git(&project, home, &["rev-list", "--count", &range])?
            .parse()
            .map_err(|_| "Could not count unmerged commits.".to_owned())?;
        return Ok(DeleteBranchOutcome::NeedsConfirm {
            unmerged_commits,
            tip: tip.to_owned(),
        });
    }
    git(&project, home, &["update-ref", "-d", &reference, tip])?;
    // Another checkout can switch to the branch while its ref is locked for deletion and leave
    // that worktree on a missing ref. Recreate the ref (create-only) and keep the branch.
    if git(&project, home, &["worktree", "list", "--porcelain", "-z"])?
        .split('\0')
        .any(|field| field == occupied)
    {
        let zero = "0".repeat(tip.len());
        return match git(&project, home, &["update-ref", &reference, tip, &zero]) {
            Ok(_) => Err("Branch was in use by another worktree and was kept.".into()),
            Err(error) => Err(format!(
                "Branch {branch} was checked out elsewhere while it was deleted and could not be restored ({error}). Recreate it with: git branch {branch} {tip}"
            )),
        };
    }
    Ok(DeleteBranchOutcome::Deleted {
        tip: tip.to_owned(),
    })
}

#[cfg(test)]
mod program_tests {
    use super::*;

    // Fails if the shim is bypassed when it is not the first git, or if a missing,
    // non-executable or relative-path answer is not rejected in favour of plain `git`.
    #[test]
    fn resolves_the_real_git_only_behind_the_macos_shim() {
        const REAL: &str = "/Library/Developer/CommandLineTools/usr/bin/git";
        const EXEC: &str = "/Library/Developer/CommandLineTools/usr/libexec/git-core";
        type Files<'a> = &'a [(&'a str, u32)];
        // (macos, PATH, files with modes, exec-path answer, expected)
        type Case<'a> = (bool, &'a str, Files<'a>, Option<&'a str>, &'a str);
        let cases: [Case<'_>; 8] = [
            (
                true,
                "/usr/bin:/bin",
                &[(SHIM, 0o755), (REAL, 0o755)],
                Some(EXEC),
                REAL,
            ),
            (
                true,
                "/opt/homebrew/bin:/usr/bin",
                &[
                    ("/opt/homebrew/bin/git", 0o755),
                    (SHIM, 0o755),
                    (REAL, 0o755),
                ],
                Some(EXEC),
                "git",
            ),
            (true, "/usr/bin", &[(SHIM, 0o755)], Some(EXEC), "git"),
            (
                true,
                "/usr/bin",
                &[(SHIM, 0o755), (REAL, 0o755)],
                None,
                "git",
            ),
            (
                false,
                "/usr/bin",
                &[(SHIM, 0o755), (REAL, 0o755)],
                Some(EXEC),
                "git",
            ),
            (true, "/bin", &[], Some(EXEC), "git"),
            (
                true,
                "/usr/bin",
                &[(SHIM, 0o755), (REAL, 0o755)],
                Some("libexec/git-core"),
                "git",
            ),
            (
                true,
                "/usr/bin",
                &[(SHIM, 0o755), (REAL, 0o644)],
                Some(EXEC),
                "git",
            ),
        ];
        for (macos, path, files, answer, expected) in cases {
            let got = resolve_program(
                macos,
                Some(OsStr::new(path)),
                |p| {
                    files
                        .iter()
                        .find(|(f, _)| Path::new(f) == p)
                        .map(|(_, mode)| *mode)
                },
                || answer.map(str::to_owned),
            );
            assert_eq!(got, OsString::from(expected), "PATH={path} macos={macos}");
        }
    }
}
