//! Diagnostics export and "Delete all Hearth data" (spec 6.1, items 5 and 6).
//!
//! The report holds versions, agent status, counts, setting families and when
//! turns failed: never an error message, a
//! prompt, a reply, tool output, a file or project name, or an environment
//! value. It is shown before it is saved, and written only to the data folder.
//! Nothing leaves the machine.

use super::{Engine, Inner, ThreadWork, lock};
use crate::api::{DataSummary, EngineError};
use hearth_core::fsguard::FsGuard;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// How many recent failures the report lists.
const FAILURE_LIMIT: usize = 50;
/// A run of token-like characters this long is replaced.
const TOKEN_RUN: usize = 24;

type Reveal = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;
type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// How a saved report is shown to the user, and what time it is. Replaceable
/// for tests, like [`ShipConfig`](super::ShipConfig).
#[derive(Clone)]
pub struct DiagnosticsConfig {
    pub reveal: Reveal,
    pub now: Clock,
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self {
            reveal: Arc::new(|path| {
                std::process::Command::new("/usr/bin/open")
                    .arg("-R")
                    .arg(path)
                    .status()
                    .map_err(|e| e.to_string())?
                    .success()
                    .then_some(())
                    .ok_or_else(|| "Cannot show the file in Finder.".to_owned())
            }),
            now: Arc::new(SystemTime::now),
        }
    }
}

impl Engine {
    /// Replaces the Finder step and the clock (tests).
    pub fn set_diagnostics_config(&self, config: DiagnosticsConfig) {
        *lock(&self.inner.diagnostics) = config;
    }

    /// Builds the report and keeps it, so a save writes what was shown.
    pub async fn diagnostics_preview(&self) -> Result<String, EngineError> {
        let text = self.build_report().await?;
        *lock(&self.inner.previewed) = Some(text.clone());
        Ok(text)
    }

    /// Writes the previewed report to `<data>/exports`, mode
    /// 0600, shows it in Finder and returns its path.
    pub async fn diagnostics_save(&self) -> Result<String, EngineError> {
        let data = self.data_dir()?;
        // What the user saw is what is written; nothing is saved unseen.
        let text = lock(&self.inner.previewed)
            .take()
            .ok_or_else(|| EngineError("Preview the report first.".into()))?;
        let config = lock(&self.inner.diagnostics).clone();
        let stamp = utc_stamp((config.now)());
        let path = write_export(&data, &self.inner.home, &stamp, &text)?;
        // The file is saved either way; a failed Finder step only loses the reveal.
        let _ = (config.reveal)(&path);
        Ok(path.to_string_lossy().into_owned())
    }

    /// What "Delete all Hearth data" removes and what it leaves.
    pub fn data_summary(&self) -> Result<DataSummary, EngineError> {
        let data = self.data_dir()?;
        let guard = FsGuard::new([data.clone()], self.inner.home.clone());
        let (projects, worktrees) = self.checkouts()?;
        Ok(DataSummary {
            data_dir: data.to_string_lossy().into_owned(),
            size_bytes: folder_size(&guard, &data),
            projects,
            worktrees,
        })
    }

    /// Refuses, changing nothing, when the data folder cannot be deleted
    /// safely: a link, one that holds the home folder, or one that holds a
    /// project folder or a worktree. Returns the folder.
    pub fn check_delete_all_data(&self) -> Result<PathBuf, EngineError> {
        let data = self.data_dir()?;
        let canonical = check_data_dir(&data, &self.inner.home)?;
        let (projects, worktrees) = self.checkouts()?;
        for path in projects.iter().chain(&worktrees) {
            let path = Path::new(path);
            let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            if path.starts_with(&canonical) {
                return Err(EngineError(
                    "A project folder or worktree is inside Hearth's data folder, so deleting it would delete your work. Nothing was changed."
                        .into(),
                ));
            }
        }
        Ok(data)
    }

    /// Ends every turn and session, closes the store and removes the data
    /// folder. Project folders and worktrees are not touched.
    pub async fn delete_all_data(&self) -> Result<(), EngineError> {
        let data = self.check_delete_all_data()?;
        let running: Vec<_> = lock(&self.inner.work)
            .iter()
            .filter(|(_, work)| matches!(work, ThreadWork::Turn(_)))
            .map(|(thread, _)| thread.clone())
            .collect();
        for thread in running {
            let _ = self.cancel_turn(&thread).await;
        }
        self.shutdown().await;
        #[cfg(unix)]
        for (_, review) in std::mem::take(&mut *lock(&self.inner.reviews)) {
            super::retire_review(Some(review));
        }
        // Closing the database releases its files before they are removed.
        *lock(&self.inner.store) = hearth_core::store::Store::open_in_memory()?;
        #[cfg(unix)]
        super::bridge::remove_stale_sockets(&data, &self.inner.home);
        #[cfg(unix)]
        super::bridge::remove_fallback_dir(&data, &self.inner.home);
        remove_data_dir(&data, &self.inner.home)
    }

    fn data_dir(&self) -> Result<PathBuf, EngineError> {
        self.inner
            .snapshot_parent
            .clone()
            .ok_or_else(|| EngineError("Hearth has no data folder.".into()))
    }

    /// Project folders and the worktrees Hearth made, as stored.
    fn checkouts(&self) -> Result<(Vec<String>, Vec<String>), EngineError> {
        let store = lock(&self.inner.store);
        let mut projects = Vec::new();
        let mut worktrees = Vec::new();
        for project in store.list_projects()? {
            for thread in store.list_threads(&project.id)? {
                if let Some(path) = thread.worktree_path
                    && !worktrees.contains(&path)
                {
                    worktrees.push(path);
                }
            }
            projects.push(project.path);
        }
        Ok((projects, worktrees))
    }

    async fn build_report(&self) -> Result<String, EngineError> {
        let agents = self.list_agents().await;
        let macos = macos_version().await;
        let now = lock(&self.inner.diagnostics).now.clone();
        let data = self.inner.snapshot_parent.clone();
        let (projects, worktrees) = self.checkouts()?;
        let facts = lock(&self.inner.store).diagnostic_facts(FAILURE_LIMIT)?;
        let db_size = db_size(&self.inner);
        let redactor = Redactor::new(&self.inner.home, data.as_deref(), &projects, &worktrees)
            .with_profile_dirs(&self.profile_dirs());

        let mut out = String::new();
        let mut line = |text: String| {
            out.push_str(&text);
            out.push('\n');
        };
        line("Hearth diagnostics".into());
        line(format!("Created: {}", utc_iso((now)())));
        line(format!("Hearth version: {}", hearth_core::version()));
        line(format!("macOS: {macos}"));
        line(format!("Architecture: {}", std::env::consts::ARCH));
        line(String::new());
        line("Agents".into());
        for agent in &agents {
            let status = match &agent.status {
                crate::api::AgentStatus::Ready => "ready".to_owned(),
                crate::api::AgentStatus::Missing => "not found".to_owned(),
                crate::api::AgentStatus::Unsupported { version } => {
                    format!("unsupported version {}", redactor.redact(version))
                }
            };
            line(format!("- {}: {status}", String::from(agent.id.clone())));
        }
        line(String::new());
        line("Data".into());
        line(format!("Projects: {}", facts.projects));
        line(format!(
            "Threads: {} active, {} archived",
            facts.active_threads, facts.archived_threads
        ));
        line(format!("Turns: {}", facts.turns));
        line(format!("Events: {}", facts.events));
        line(format!("Database size: {db_size} bytes"));
        line(String::new());
        line("Settings in use".into());
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for key in &facts.setting_keys {
            *kinds.entry(setting_family(key)).or_default() += 1;
        }
        if kinds.is_empty() {
            line("(none)".into());
        }
        for (shape, n) in kinds {
            line(format!("- {shape} x{n}"));
        }
        line(String::new());
        line(format!(
            "Recent failures (newest first, up to {FAILURE_LIMIT})"
        ));
        if facts.failures.is_empty() {
            line("(none)".into());
        }
        for failure in &facts.failures {
            let what = if failure.kind == "error event" {
                "error event".to_owned()
            } else {
                format!("turn ended: {}", failure.kind)
            };
            line(format!(
                "{} {} {}",
                utc_iso(UNIX_EPOCH + std::time::Duration::from_millis(failure.at_ms.max(0) as u64)),
                redactor.redact(&failure.agent),
                redactor.redact(&what)
            ));
        }
        Ok(out)
    }
}

/// A setting key reduced to its family: the text before the first `:` or `.`.
/// The rest of a key can name a thread, a checkout path or a branch.
fn setting_family(key: &str) -> &str {
    key.split([':', '.']).next().unwrap_or_default()
}

fn db_size(inner: &Inner) -> u64 {
    let Some(db) = inner.db_path.as_ref() else {
        return 0;
    };
    ["", "-wal", "-shm"]
        .iter()
        .filter_map(|suffix| {
            let mut name = db.clone().into_os_string();
            name.push(suffix);
            std::fs::symlink_metadata(name).ok()
        })
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

async fn macos_version() -> String {
    let output = tokio::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .env_clear()
        .stdin(std::process::Stdio::null())
        .output()
        .await;
    match output {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout).trim().to_owned();
            if text.is_empty() {
                "unknown".into()
            } else {
                text
            }
        }
        _ => "unknown".into(),
    }
}

/// Bytes under `dir`, links not followed. Unreadable parts count as zero.
fn folder_size(guard: &FsGuard, dir: &Path) -> u64 {
    let Ok(entries) = guard.read_dir(dir) else {
        return 0;
    };
    entries
        .iter()
        .map(|path| match std::fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() => folder_size(guard, path),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

fn write_export(data: &Path, home: &Path, stamp: &str, text: &str) -> Result<PathBuf, EngineError> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let guard = FsGuard::new([data.to_path_buf()], home.to_path_buf());
    let dir = data.join("exports");
    if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("The exports folder is a link.".into());
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .and_then(|()| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)))
        .map_err(|_| EngineError("Cannot create the exports folder.".into()))?;
    let dir = guard
        .try_check(&dir)
        .map_err(|_| EngineError("The exports folder is not allowed.".into()))?;
    for attempt in 0..100 {
        let name = if attempt == 0 {
            format!("hearth-diagnostics-{stamp}.txt")
        } else {
            format!("hearth-diagnostics-{stamp}-{attempt}.txt")
        };
        let path = dir.as_path().join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(text.as_bytes())
                    .map_err(|_| EngineError("Cannot write the report.".into()))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("Cannot write the report.".into()),
        }
    }
    Err("Cannot find a free file name for the report.".into())
}

/// The canonical data folder when it is safe to delete: a real folder (not a
/// link), not the home folder or anything above it.
fn check_data_dir(data: &Path, home: &Path) -> Result<PathBuf, EngineError> {
    let meta = std::fs::symlink_metadata(data)
        .map_err(|_| EngineError("Hearth's data folder cannot be read.".into()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("Hearth's data folder is a link, not a folder.".into());
    }
    let canonical = data
        .canonicalize()
        .map_err(|_| EngineError("Hearth's data folder cannot be read.".into()))?;
    let homes = [Some(home.to_path_buf()), home.canonicalize().ok()];
    if canonical.parent().is_none()
        || homes
            .iter()
            .flatten()
            .any(|h| h.starts_with(&canonical) || h.starts_with(data))
    {
        return Err("Refusing to delete a folder that holds your home folder.".into());
    }
    FsGuard::new([canonical.clone()], home.to_path_buf())
        .try_check(data)
        .map_err(|_| EngineError("Hearth's data folder is not allowed.".into()))?;
    Ok(canonical)
}

/// Removes the configured data folder after [`check_data_dir`]. Links inside
/// are removed, not followed.
fn remove_data_dir(data: &Path, home: &Path) -> Result<(), EngineError> {
    check_data_dir(data, home)?;
    std::fs::remove_dir_all(data)
        .map_err(|e| EngineError(format!("Cannot delete the data folder: {}", e.kind())))
}

/// Replaces what identifies the user's machine and work with placeholders.
pub(super) struct Redactor {
    /// Known folders, longest first, so a project inside the home folder is
    /// named as the project.
    roots: Vec<(String, String)>,
}

impl Redactor {
    pub(super) fn new(
        home: &Path,
        data: Option<&Path>,
        projects: &[String],
        worktrees: &[String],
    ) -> Self {
        let mut roots: Vec<(String, String)> = Vec::new();
        let mut add = |path: &Path, label: String| {
            let literal = path.to_string_lossy().into_owned();
            if literal.len() > 1 {
                roots.push((literal, label.clone()));
            }
            if let Ok(canonical) = path.canonicalize() {
                let canonical = canonical.to_string_lossy().into_owned();
                if canonical.len() > 1 {
                    roots.push((canonical, label));
                }
            }
        };
        for (n, worktree) in worktrees.iter().enumerate() {
            add(Path::new(worktree), format!("<worktree {}>", n + 1));
        }
        for (n, project) in projects.iter().enumerate() {
            add(Path::new(project), format!("<project {}>", n + 1));
        }
        if let Some(data) = data {
            add(data, "<hearth data>".into());
        }
        add(home, "~".into());
        roots.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
        Self { roots }
    }

    /// Adds profile folders as typed. Literal text only: the folders are never
    /// opened or canonicalized.
    pub(super) fn with_profile_dirs(mut self, dirs: &[String]) -> Self {
        for (n, dir) in dirs.iter().enumerate() {
            let literal = dir.trim_end_matches('/');
            if literal.len() > 1 {
                self.roots
                    .push((literal.to_owned(), format!("<profile folder {}>", n + 1)));
            }
        }
        self.roots
            .sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
        self
    }

    pub(super) fn redact(&self, text: &str) -> String {
        redact_runs(&redact_emails(&self.redact_paths(text)))
    }

    fn redact_paths(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        'scan: while let Some(first) = rest.chars().next() {
            for (root, label) in &self.roots {
                if let Some(after) = rest.strip_prefix(root.as_str())
                    && after
                        .chars()
                        .next()
                        .is_none_or(|c| c == '/' || !is_name_char(c))
                {
                    // Whatever lies below a known folder names files: drop it.
                    if after.starts_with('/') {
                        out.push_str(label);
                        if label == "~" {
                            out.push_str("/<path>");
                        }
                        rest = skip_path(after);
                    } else {
                        out.push_str(label);
                        rest = after;
                    }
                    continue 'scan;
                }
            }
            if [
                "file://",
                "/Users/",
                "/private/",
                "/var/",
                "/Volumes/",
                "/tmp/",
                "/opt/",
                "/home/",
                "/etc/",
                "/Applications/",
            ]
            .iter()
            .any(|p| rest.starts_with(p))
            {
                out.push_str("<path>");
                rest = skip_path(rest.strip_prefix("file://").unwrap_or(rest));
                continue;
            }
            out.push(first);
            rest = &rest[first.len_utf8()..];
        }
        out
    }
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn is_path_end(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '`' | '<' | '>' | ')' | ']' | '}' | ',' | ';' | ':' | '|' | '\\'
        )
}

/// `text` without its leading path (up to a space or closing mark).
fn skip_path(text: &str) -> &str {
    text.find(is_path_end).map_or("", |i| &text[i..])
}

fn is_email_local(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-')
}

fn is_email_domain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-')
}

fn redact_emails(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let (before, after) = (&rest[..at], &rest[at + 1..]);
        let local_start = before
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_email_local(*c))
            .last()
            .map(|(i, _)| i);
        let domain = &after[..after.find(|c| !is_email_domain(c)).unwrap_or(after.len())];
        match local_start {
            Some(start) if domain.trim_end_matches('.').contains('.') => {
                out.push_str(&before[..start]);
                out.push_str("<email>");
                rest = &after[domain.len()..];
            }
            _ => {
                out.push_str(&rest[..=at]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Replaces hex, base64 and other secret-looking runs.
fn redact_runs(text: &str) -> String {
    let token_char =
        |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '_' | '=' | '-');
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if run.chars().count() >= TOKEN_RUN {
            out.push_str("<redacted>");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if token_char(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// `20261201-103000`
fn utc_stamp(at: SystemTime) -> String {
    let (y, mo, d, h, mi, s) = utc_parts(at);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// `2026-12-01T10:30:00Z`
fn utc_iso(at: SystemTime) -> String {
    let (y, mo, d, h, mi, s) = utc_parts(at);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

fn utc_parts(at: SystemTime) -> (i64, u32, u32, u32, u32, u32) {
    let secs = at
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        (rem % 3600 / 60) as u32,
        (rem % 60) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redactor() -> Redactor {
        Redactor::new(
            Path::new("/Users/pat"),
            Some(Path::new(
                "/Users/pat/Library/Application Support/app.hearth",
            )),
            &["/Users/pat/work/secret-project".to_owned()],
            &["/Users/pat/work/.hearth-worktrees/secret-project/wt1".to_owned()],
        )
    }

    // Fails if any home path, project root, worktree, data dir, other absolute
    // path, token-like run or email survives into the report.
    #[test]
    fn diagnostics_redaction_leaves_no_path_token_or_email() {
        let cases = [
            (
                "open /Users/pat/notes.txt now",
                "open ~/<path> now",
                "notes",
            ),
            (
                "in /Users/pat/work/secret-project/src/lib.rs:12",
                "in <project 1>:12",
                "secret",
            ),
            (
                "at /Users/pat/work/.hearth-worktrees/secret-project/wt1/a.rs",
                "at <worktree 1>",
                "wt1",
            ),
            (
                "db /Users/pat/Library/Application Support/app.hearth/hearth.db",
                "db <hearth data>",
                "hearth.db",
            ),
            (
                "tmp /private/var/folders/xy/T/file",
                "tmp <path>",
                "folders",
            ),
            ("tmp /var/folders/xy/T/file", "tmp <path>", "folders"),
            ("at /tmp/build/x.log", "at <path>", "build"),
            (
                "see /opt/tool/bin /home/bob/f /etc/hosts",
                "see <path> <path> <path>",
                "hosts",
            ),
            ("run /Applications/Foo.app/x", "run <path>", "Foo"),
            (
                "open file:///Users/pat/secret.txt now",
                "open <path> now",
                "secret",
            ),
            (
                "key abcdef0123456789abcdef0123456789 end",
                "key <redacted> end",
                "abcdef01",
            ),
            (
                "mail pat.lai+x@example.co.uk sent",
                "mail <email> sent",
                "example",
            ),
            ("see /Users/patrick/x", "see <path>", "patrick"),
            ("plain text stays", "plain text stays", ""),
        ];
        let r = redactor();
        for (input, expected, leak) in cases {
            let got = r.redact(input);
            assert_eq!(got, expected, "input: {input}");
            assert!(
                leak.is_empty() || !got.contains(leak),
                "leaked {leak:?} in {got}"
            );
        }
        assert_eq!(r.redact("home /Users/pat ok"), "home ~ ok");
    }

    struct NullSink;
    impl crate::api::EventSink for NullSink {
        fn emit(&self, _: crate::api::ThreadEventPayload) {}
    }

    // Fails if delete leaves this data folder's fallback socket folder behind
    // (it is made when the data folder's path is too long for a socket).
    #[tokio::test]
    async fn delete_all_removes_the_fallback_socket_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let (data, home) = (base.join("data"), base.join("home"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let engine = Engine::new(
            crate::engine::EngineConfig {
                db_path: Some(data.join("hearth.db")),
                home,
                roots: vec![],
                agents: vec![],
            },
            Arc::new(NullSink),
        )
        .unwrap();
        let fallback = crate::engine::bridge::fallback_dir(&data.canonicalize().unwrap());
        std::fs::create_dir_all(&fallback).unwrap();
        std::fs::write(fallback.join("a.sock"), "").unwrap();
        std::fs::write(fallback.join("a.mcp.json"), "{}").unwrap();
        engine.delete_all_data().await.unwrap();
        assert!(!data.exists());
        assert!(!fallback.exists(), "fallback socket folder left behind");
    }

    // Fails if the data folder can be removed through a link or when it is
    // (or holds) the home folder.
    #[test]
    fn delete_all_refuses_a_link_and_the_home_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let (real, home) = (base.join("real"), base.join("home"));
        std::fs::create_dir_all(&real).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(remove_data_dir(&link, &home).is_err());
        assert!(remove_data_dir(&home, &home).is_err());
        assert!(remove_data_dir(&base, &home).is_err());
        assert!(real.exists() && home.exists());
    }
}
