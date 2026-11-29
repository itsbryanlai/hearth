//! The GitHub CLI steps of shipping a branch. Hearth runs the `gh` the user has
//! signed in to; it never reads gh's config and makes no request itself.
use crate::git::{network_command, redact_credentials};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

const MISSING: &str = "Install GitHub CLI (gh) and run `gh auth login` in Terminal.";

/// `program_override` is the dev hook (a stub for tests); a missing file there
/// counts as no gh. Otherwise the same directories the agent adapters search.
pub fn find_gh(
    home: &Path,
    program_override: Option<&Path>,
    path_env: Option<OsString>,
) -> Result<PathBuf, String> {
    if let Some(program) = program_override {
        return if program.is_file() {
            Ok(program.to_owned())
        } else {
            Err(MISSING.into())
        };
    }
    let mut dirs = vec![
        home.join(".local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ];
    if let Some(path) = path_env {
        dirs.extend(std::env::split_paths(&path).filter(|dir| dir.is_absolute()));
    }
    dirs.iter()
        .map(|dir| dir.join("gh"))
        .find(|path| path.is_file())
        .ok_or_else(|| MISSING.to_owned())
}

/// Only `https://github.com/<owner>/<repo>/pull/<number>` is ever opened.
pub fn is_pr_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://github.com/") else {
        return false;
    };
    let name = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    let parts: Vec<&str> = rest.split('/').collect();
    matches!(parts.as_slice(), [owner, repo, "pull", number]
        if name(owner) && name(repo) && !matches!(*owner, "." | "..") && !matches!(*repo, "." | "..") && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

/// The open pull request gh already knows for `branch`, if any.
pub fn existing_pr(gh: &Path, cwd: &Path, home: &Path, branch: &str) -> Option<String> {
    let output = network_command(gh, cwd, home)
        .env("GH_PROMPT_DISABLED", "1")
        .args([
            "pr",
            "view",
            branch,
            "--json",
            "url,state",
            "--jq",
            r#"[.state, .url] | @tsv"#,
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    // A closed or merged pull request is history; the branch needs a new one.
    let text = String::from_utf8_lossy(&output.stdout);
    let mut fields = text.split_whitespace();
    let (state, url) = (fields.next()?, fields.next()?);
    (state == "OPEN").then(|| url.to_owned())
}

pub fn create_pr(
    gh: &Path,
    cwd: &Path,
    home: &Path,
    branch: &str,
    title: &str,
    body: &str,
) -> Result<String, String> {
    let mut child = network_command(gh, cwd, home)
        .env("GH_PROMPT_DISABLED", "1")
        .args([
            "pr",
            "create",
            "--head",
            branch,
            "--title",
            title,
            "--body-file",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot run gh: {e}"))?;
    let sent = child
        .stdin
        .take()
        .ok_or("Cannot send the description to gh")?
        .write_all(body.as_bytes());
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    sent.map_err(|e| format!("Cannot send the description to gh: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "gh could not create the pull request: {}",
            redact_credentials(String::from_utf8_lossy(&output.stderr).trim())
        ));
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("https://"))
        .map(str::to_owned)
        .ok_or_else(|| "gh did not print a pull request link.".to_owned())
}
