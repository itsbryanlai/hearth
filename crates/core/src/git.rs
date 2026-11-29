//! Local Git worktree operations. Commands never use a shell or a remote.
use crate::fsguard::FsGuard;
use hearth_protocol::ThreadId;
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedFile {
    pub status: String,
    pub path: Vec<u8>,
}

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
    /// True when Git hooks made the commit differ from the reviewed staged changes.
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

fn local_command(cwd: &Path, home: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(cwd);
    command
}

pub fn staged_review(cwd: &Path, home: &Path) -> Result<StagedReview, String> {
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
    let output = local_command(cwd, home)
        .args([
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--no-ext-diff",
        ])
        .output()
        .map_err(|e| format!("Cannot run Git: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "Cannot review staged changes: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let identity = output.stdout;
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
    for (name, label) in [
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ] {
        if git(cwd, home, &["rev-parse", "-q", "--verify", name]).is_ok() {
            return Err(format!(
                "A {label} is in progress in this checkout; finish or abort it in a terminal, then review again."
            )
            .into());
        }
    }
    let current = staged_review(cwd, home)?;
    if current.files.is_empty() {
        return Err("There are no staged changes to commit.".into());
    }
    if &current != review {
        return Err("The staged review is stale; review the changes again.".into());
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

pub fn remove_worktree(
    project: &Path,
    home: &Path,
    path: &Path,
    selected: Option<&Path>,
    branch: &str,
) -> Result<String, String> {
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
    if !git(
        &path,
        home,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored",
        ],
    )?
    .is_empty()
    {
        return Err("Worktree contains uncommitted or ignored files; removal refused.".into());
    }
    // assume-unchanged and skip-worktree files are invisible to `status`.
    if git(&path, home, &["ls-files", "-v", "-z"])?
        .split('\0')
        .any(|entry| {
            entry
                .chars()
                .next()
                .is_some_and(|tag| tag.is_ascii_lowercase() || tag == 'S')
        })
    {
        return Err("Worktree has files hidden from Git status; removal refused.".into());
    }
    let project = project_root(project, home)?;
    let path = path.to_str().ok_or("Worktree path is not valid UTF-8")?;
    git(&project, home, &["worktree", "remove", "--", path])?;
    Ok(tip)
}

pub fn delete_worktree_branch(
    project: &Path,
    home: &Path,
    path: &Path,
    selected: Option<&Path>,
    branch: &str,
    tip: &str,
) -> Result<(), String> {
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
    git(
        &project,
        home,
        &["merge-base", "--is-ancestor", tip, "HEAD"],
    )
    .map_err(|_| "Branch contains work not merged into the source checkout.".to_owned())?;
    let reference = format!("refs/heads/{branch}");
    let occupied = format!("branch {reference}");
    if git(&project, home, &["worktree", "list", "--porcelain", "-z"])?
        .split('\0')
        .any(|field| field == occupied)
    {
        return Err("Branch is used by another worktree.".into());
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
    Ok(())
}
