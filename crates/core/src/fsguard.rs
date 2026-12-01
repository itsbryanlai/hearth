//! The file-access guard. Every file read in this crate goes through
//! [`FsGuard::check`]: paths are canonicalized (so `..` and symlinks are
//! resolved first), must sit inside an allowed root, and must never touch the
//! agent credential and config locations in the home directory.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// A path that passed [`FsGuard::check`]: absolute, symlink-free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalPath(PathBuf);

impl CanonicalPath {
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

/// Why a path was refused.
#[derive(Debug)]
pub enum Denied {
    /// The path is in the credential/config denylist (even inside a root).
    Denylist(PathBuf),
    /// The path is not inside any allowed root.
    OutsideRoots(PathBuf),
    /// The path could not be canonicalized (missing, unreadable).
    Unresolvable(PathBuf, io::ErrorKind),
}

impl fmt::Display for Denied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Denylist(p) => write!(f, "{} is a protected location", p.display()),
            Self::OutsideRoots(p) => write!(f, "{} is outside the allowed folders", p.display()),
            Self::Unresolvable(p, k) => write!(f, "cannot resolve {}: {k}", p.display()),
        }
    }
}

impl std::error::Error for Denied {}

/// Error from the guarded read helpers.
#[derive(Debug)]
pub enum FsError {
    Denied(Denied),
    Io(io::Error),
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Denied(d) => d.fmt(f),
            Self::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for FsError {}

impl From<Denied> for FsError {
    fn from(d: Denied) -> Self {
        Self::Denied(d)
    }
}

impl From<io::Error> for FsError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[cfg(unix)]
pub enum SnapshotEntry {
    File(std::fs::File, bool),
    Symlink(Vec<u8>),
}

pub struct FsGuard {
    roots: Vec<PathBuf>,
    /// Both the canonical and the literal home, so a denylist entry that does
    /// not exist on disk is still matched.
    homes: Vec<PathBuf>,
}

/// Canonical path; when it does not exist, the nearest existing ancestor is
/// canonicalized and the remaining components are rejoined.
pub fn canonical_lenient(path: &Path) -> PathBuf {
    if let Ok(c) = path.canonicalize() {
        return c;
    }
    let mut rest = Vec::new();
    let mut base = path;
    while let Some(parent) = base.parent() {
        if let Some(name) = base.file_name() {
            rest.push(name.to_owned());
        }
        if let Ok(c) = parent.canonicalize() {
            return rest.iter().rev().fold(c, |acc, n| acc.join(n));
        }
        base = parent;
    }
    path.to_path_buf()
}

impl FsGuard {
    /// `roots`: project dirs, worktrees, the data dir. Roots that do not exist
    /// yet are kept as given. `home` is the user's home directory.
    pub fn new(roots: impl IntoIterator<Item = PathBuf>, home: PathBuf) -> Self {
        let roots = roots
            .into_iter()
            .map(|r| r.canonicalize().unwrap_or(r))
            .collect();
        let mut homes = vec![home.clone()];
        if let Ok(c) = home.canonicalize()
            && c != home
        {
            homes.push(c);
        }
        Self { roots, homes }
    }

    /// Allows one more root (a project the user added).
    pub fn add_root(&mut self, root: &Path) {
        let root = canonical_lenient(root);
        if !self.roots.contains(&root) {
            self.roots.push(root);
        }
    }

    /// Drops a root. Roots are stored canonical, so the path is resolved the
    /// same way, even when the directory no longer exists.
    pub fn remove_root(&mut self, root: &Path) {
        let canonical = canonical_lenient(root);
        self.roots
            .retain(|existing| existing != root && *existing != canonical);
    }

    /// Check one component of a project's sibling worktree directory without
    /// enrolling its parent as a readable root.
    pub fn worktree_component(
        &self,
        project: &Path,
        top: &Path,
        path: &Path,
        create: bool,
        absent: bool,
    ) -> Result<(), String> {
        let project = self.try_check(project).map_err(|e| e.to_string())?;
        let project = project.as_path();
        if !top.is_absolute() || top.starts_with(project) || self.in_denylist(top) {
            return Err("Invalid worktree parent".into());
        }
        let parent = top.join(project.file_name().ok_or("Project has no name")?);
        if parent.starts_with(project) {
            return Err("Worktree destination is inside the project".into());
        }
        if path != top && path != parent && path.parent() != Some(parent.as_path()) {
            return Err("Invalid worktree destination".into());
        }
        let canonical_parent = path
            .parent()
            .ok_or("Invalid destination")?
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if canonical_parent != path.parent().ok_or("Invalid destination")? {
            return Err("Redirected worktree path refused".into());
        }
        if self.in_denylist(path) || self.in_denylist(&canonical_parent) {
            return Err("Worktree destination is protected".into());
        }
        match std::fs::symlink_metadata(path) {
            Ok(_) if absent => return Err("Worktree destination already exists".into()),
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!("Symlink refused: {}", path.display()));
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(format!("Not a directory: {}", path.display()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
                std::fs::create_dir(path).map_err(|e| e.to_string())?
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && absent => return Ok(()),
            Err(e) => return Err(e.to_string()),
        }
        let canonical = path.canonicalize().map_err(|e| e.to_string())?;
        if canonical != path || self.in_denylist(&canonical) {
            return Err("Worktree destination is protected".into());
        }
        Ok(())
    }

    /// Resolve Git's metadata and common directory before Git can inspect them.
    /// Both must be inside the owning project's existing allowlist.
    pub fn git_metadata(&self, cwd: &Path, owner: &FsGuard) -> Result<bool, String> {
        Ok(self.git_metadata_dirs(cwd, owner)?.is_some())
    }

    pub fn git_metadata_dirs(
        &self,
        cwd: &Path,
        owner: &FsGuard,
    ) -> Result<Option<(PathBuf, PathBuf)>, String> {
        let cwd = self.try_check(cwd).map_err(|e| e.to_string())?;
        let dotgit = cwd.as_path().join(".git");
        let meta = match std::fs::symlink_metadata(&dotgit) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        if meta.file_type().is_symlink() {
            return Err("Git metadata symlinks are not supported for worktrees.".into());
        }
        let gitdir = if meta.is_dir() {
            dotgit
        } else if meta.is_file() {
            let contents = self.read_to_string(&dotgit).map_err(|e| e.to_string())?;
            let target = contents
                .trim()
                .strip_prefix("gitdir: ")
                .ok_or("Invalid Git metadata file")?;
            cwd.as_path().join(target)
        } else {
            return Err("Invalid Git metadata".into());
        };
        let protected = || {
            "Git metadata outside the project is not supported for new worktrees. Work in repo remains available.".to_owned()
        };
        let gitdir = owner.try_check(&gitdir).map_err(|_| protected())?;
        let common_file = gitdir.as_path().join("commondir");
        let common = match std::fs::symlink_metadata(&common_file) {
            Ok(meta) if meta.is_file() => {
                let common = owner
                    .read_to_string(&common_file)
                    .map_err(|_| protected())?;
                owner
                    .try_check(&gitdir.as_path().join(common.trim()))
                    .map_err(|_| protected())?
                    .as_path()
                    .to_path_buf()
            }
            Ok(_) => return Err("Invalid Git common directory metadata".into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => gitdir.as_path().to_path_buf(),
            Err(e) => return Err(e.to_string()),
        };
        Ok(Some((gitdir.as_path().to_path_buf(), common)))
    }

    /// The verdict without the debug panic. Prefer [`FsGuard::check`].
    pub fn try_check(&self, path: &Path) -> Result<CanonicalPath, Denied> {
        let canon = path
            .canonicalize()
            .map_err(|e| Denied::Unresolvable(path.to_path_buf(), e.kind()))?;
        if self.in_denylist(&canon) || self.in_denylist(path) {
            return Err(Denied::Denylist(canon));
        }
        if self.roots.iter().any(|r| canon.starts_with(r)) {
            Ok(CanonicalPath(canon))
        } else {
            Err(Denied::OutsideRoots(canon))
        }
    }

    /// Canonicalize and allow, or deny. A denylist hit panics under
    /// `debug_assertions` (it means a caller tried to reach a credential).
    pub fn check(&self, path: &Path) -> Result<CanonicalPath, Denied> {
        let verdict = self.try_check(path);
        if let Err(Denied::Denylist(p)) = &verdict {
            debug_assert!(false, "file-access guard: denylisted path {}", p.display());
        }
        verdict
    }

    /// Read a file or final symlink beneath an allowed directory without following links.
    /// Each parent is opened relative to an already-open directory.
    #[cfg(unix)]
    pub fn read_snapshot_entry(
        &self,
        root: &Path,
        relative: &Path,
    ) -> Result<SnapshotEntry, FsError> {
        use rustix::fs::{Mode, OFlags, open, openat, readlinkat};
        use std::os::unix::fs::PermissionsExt;
        use std::path::Component;

        let checked = self.try_check(root)?;
        if checked.as_path().as_os_str() != root.as_os_str() {
            return Err(FsError::Denied(Denied::OutsideRoots(root.to_path_buf())));
        }
        let root = checked;
        let normalized: std::path::PathBuf = relative.components().collect();
        if normalized.as_os_str() != relative.as_os_str() {
            return Err(FsError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "noncanonical relative path",
            )));
        }
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(FsError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid relative path",
            )));
        }
        let path = root.as_path().join(relative);
        if self.in_denylist(&path) {
            return Err(FsError::Denied(Denied::Denylist(path)));
        }
        let mut dir = open(
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
        let mut parts = path
            .components()
            .filter_map(|c| match c {
                Component::Normal(p) => Some(p),
                _ => None,
            })
            .peekable();
        while let Some(part) = parts.next() {
            let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
            if parts.peek().is_some() {
                flags |= OFlags::DIRECTORY;
            }
            match openat(&dir, part, flags, Mode::empty()) {
                Ok(next) => dir = next,
                Err(error) if parts.peek().is_none() => {
                    return readlinkat(&dir, part, Vec::new())
                        .map(|link| SnapshotEntry::Symlink(link.into_bytes()))
                        .map_err(|_| FsError::Io(io::Error::from(error)));
                }
                Err(error) => return Err(io::Error::from(error).into()),
            }
        }
        let file = std::fs::File::from(dir);
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(FsError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not an ordinary file",
            )));
        }
        Ok(SnapshotEntry::File(
            file,
            meta.permissions().mode() & 0o111 != 0,
        ))
    }

    /// Copy a Git object directory without following any source symlinks.
    #[cfg(unix)]
    pub fn copy_git_objects(&self, source: &Path, destination: &Path) -> Result<(), String> {
        use rustix::fs::{Dir, Mode, OFlags, open, openat};
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        let checked = self.try_check(source).map_err(|e| e.to_string())?;
        if checked.as_path() != source || !self.allows_snapshot_traversal(source) {
            return Err("redirected object directory".into());
        }
        let mut fd = open(
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| e.to_string())?;
        for part in source.components() {
            if let std::path::Component::Normal(name) = part {
                fd = openat(
                    &fd,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| e.to_string())?;
            }
        }
        #[derive(Clone, Copy)]
        enum Part {
            Root,
            Info,
            Pack,
            Loose,
        }
        fn hex(bytes: &[u8]) -> bool {
            bytes
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        }
        fn copy(fd: rustix::fd::OwnedFd, target: &Path, part: Part) -> Result<(), String> {
            let mut dir = Dir::new(fd).map_err(|e| e.to_string())?;
            while let Some(entry) = dir.next() {
                let entry = entry.map_err(|e| e.to_string())?;
                let bytes = entry.file_name().to_bytes();
                let subdir = match part {
                    Part::Root if bytes == b"info" => Some(Part::Info),
                    Part::Root if bytes == b"pack" => Some(Part::Pack),
                    Part::Root if bytes.len() == 2 && hex(bytes) => Some(Part::Loose),
                    Part::Info if bytes == b"alternates" || bytes == b"http-alternates" => {
                        return Err("source object alternates are unsupported".into());
                    }
                    Part::Pack if bytes.ends_with(b".promisor") => {
                        return Err("promisor object stores are unsupported".into());
                    }
                    _ => None,
                };
                let object_file = match part {
                    Part::Loose => bytes.len() == 38 && hex(bytes),
                    Part::Pack => {
                        (bytes.len() == 50 && bytes.ends_with(b".pack")
                            || bytes.len() == 49 && bytes.ends_with(b".idx"))
                            && bytes.starts_with(b"pack-")
                            && hex(&bytes[5..45])
                    }
                    _ => false,
                };
                if subdir.is_none() && !object_file {
                    continue;
                }
                let name = std::ffi::OsStr::from_bytes(bytes);
                let parent = dir.fd().map_err(|e| e.to_string())?;
                let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
                let child =
                    openat(parent, name, flags, Mode::empty()).map_err(|e| e.to_string())?;
                let mut file = std::fs::File::from(child);
                let metadata = file.metadata().map_err(|e| e.to_string())?;
                let dest = target.join(name);
                if let Some(part) = subdir {
                    if !metadata.is_dir() {
                        return Err("invalid object directory".into());
                    }
                    if !matches!(part, Part::Info) {
                        std::fs::create_dir(&dest).map_err(|e| e.to_string())?;
                    }
                    copy(file.into(), &dest, part)?;
                } else if metadata.is_file() {
                    let space = rustix::fs::statvfs(target).map_err(|e| e.to_string())?;
                    let available = space.f_bavail.saturating_mul(space.f_frsize);
                    // Leave space for unrelated operations while copying the private object store.
                    const HEADROOM: u64 = 128 * 1024 * 1024;
                    if metadata.len() > available.saturating_sub(HEADROOM) {
                        return Err("insufficient space for source objects".into());
                    }
                    let mut out = std::fs::File::create(dest).map_err(|e| e.to_string())?;
                    let copied = io::copy(
                        &mut std::io::Read::take(&mut file, metadata.len()),
                        &mut out,
                    )
                    .map_err(|e| e.to_string())?;
                    let after = file.metadata().map_err(|e| e.to_string())?;
                    if copied != metadata.len()
                        || after.len() != metadata.len()
                        || after.mtime() != metadata.mtime()
                        || after.mtime_nsec() != metadata.mtime_nsec()
                        || after.ctime() != metadata.ctime()
                        || after.ctime_nsec() != metadata.ctime_nsec()
                    {
                        return Err("source object changed during copy".into());
                    }
                } else {
                    return Err("unsupported object entry".into());
                }
            }
            Ok(())
        }
        copy(fd, destination, Part::Root)
    }

    pub fn read_to_string(&self, path: &Path) -> Result<String, FsError> {
        let p = self.check(path)?;
        Ok(std::fs::read_to_string(p.as_path())?)
    }

    /// Entries of a directory, as paths under the canonical directory.
    /// Symlinked entries are listed, not followed; reading one goes through
    /// `check` again.
    pub fn read_dir(&self, path: &Path) -> Result<Vec<PathBuf>, FsError> {
        let p = self.check(path)?;
        let mut out = Vec::new();
        for entry in std::fs::read_dir(p.as_path())? {
            out.push(entry?.path());
        }
        out.sort();
        Ok(out)
    }

    /// Whether a checkout traversal can encounter a protected home descendant.
    pub fn allows_snapshot_traversal(&self, root: &Path) -> bool {
        !self.homes.iter().any(|home| {
            home.starts_with(root)
                || home.join(".config/gh").starts_with(root)
                || home.join("Library/Keychains").starts_with(root)
        })
    }

    fn in_denylist(&self, path: &Path) -> bool {
        self.homes.iter().any(|home| {
            let Ok(rest) = path.strip_prefix(home) else {
                return false;
            };
            let mut it = rest.components().map(|c| c.as_os_str().to_string_lossy());
            let first = it.next();
            let second = it.next();
            match first.as_deref() {
                Some(n) if n.starts_with(".claude") => true,
                Some(".qwen" | ".codex" | ".ssh") => true,
                Some(".config") => second.as_deref() == Some("gh"),
                Some("Library") => second.as_deref() == Some("Keychains"),
                _ => false,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Env {
        _tmp: tempfile::TempDir,
        home: PathBuf,
        project: PathBuf,
        guard: FsGuard,
    }

    fn env() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let home = base.join("home");
        let project = base.join("project");
        for d in [".qwen", ".ssh", ".config/gh"] {
            fs::create_dir_all(home.join(d)).unwrap();
            fs::write(home.join(d).join("secret"), "s").unwrap();
        }
        fs::write(home.join(".claude.json"), "s").unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("ok.txt"), "hello").unwrap();
        fs::write(base.join("outside.txt"), "x").unwrap();
        // Symlink inside the project that points into ~/.qwen.
        std::os::unix::fs::symlink(home.join(".qwen"), project.join("link")).unwrap();
        // A project root that is the home dir itself would contain the denylist.
        let guard = FsGuard::new([project.clone(), home.clone()], home.clone());
        Env {
            _tmp: tmp,
            home,
            project,
            guard,
        }
    }

    // Fails if removing a root given through a symlink leaves the canonical
    // root allowed (a removed project folder would stay readable).
    #[test]
    fn remove_root_resolves_the_path_like_add_root() {
        let mut e = env();
        let alias = e.project.parent().unwrap().join("alias");
        std::os::unix::fs::symlink(&e.project, &alias).unwrap();
        assert!(e.guard.try_check(&e.project.join("ok.txt")).is_ok());
        e.guard.remove_root(&alias);
        assert!(e.guard.try_check(&e.project.join("ok.txt")).is_err());
    }

    // Fails if the fallback for a deleted directory compares the literal path
    // instead of resolving the symlinked prefix the stored root went through.
    #[test]
    fn remove_root_of_a_deleted_directory_through_a_symlinked_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let (real, alias) = (base.join("real"), base.join("alias"));
        fs::create_dir_all(real.join("wt")).unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let mut guard = FsGuard::new([], base.join("home"));
        guard.add_root(&alias.join("wt"));
        fs::write(real.join("wt/f"), "x").unwrap();
        assert!(guard.try_check(&real.join("wt/f")).is_ok());
        fs::remove_dir_all(real.join("wt")).unwrap();
        guard.remove_root(&alias.join("wt"));
        fs::create_dir_all(real.join("wt")).unwrap();
        fs::write(real.join("wt/f"), "x").unwrap();
        assert!(guard.try_check(&real.join("wt/f")).is_err());
    }

    // Fails if allowed files are refused, files outside the roots or `..`
    // escapes are let through, or any denylist entry (including via symlink
    // or inside an allowed root) is let through.
    #[test]
    fn verdicts() {
        let e = env();
        let outside = e.project.join("../outside.txt");
        let cases: Vec<(&str, PathBuf, &str)> = vec![
            ("allowed file", e.project.join("ok.txt"), "ok"),
            (
                "outside roots",
                e.project.parent().unwrap().join("outside.txt"),
                "outside",
            ),
            ("dotdot escape", outside, "outside"),
            (
                "symlink into ~/.qwen",
                e.project.join("link/secret"),
                "deny",
            ),
            ("~/.claude.json", e.home.join(".claude.json"), "deny"),
            ("~/.ssh in allowed root", e.home.join(".ssh/secret"), "deny"),
            (
                "~/.config/gh in allowed root",
                e.home.join(".config/gh/secret"),
                "deny",
            ),
        ];
        for (name, path, want) in cases {
            let got = match e.guard.try_check(&path) {
                Ok(_) => "ok",
                Err(Denied::OutsideRoots(_)) => "outside",
                Err(Denied::Denylist(_)) => "deny",
                Err(Denied::Unresolvable(..)) => "unresolvable",
            };
            assert_eq!(got, want, "{name}");
        }
    }

    // Fails if the read helper bypasses the guard.
    #[test]
    fn read_helpers_go_through_check() {
        let e = env();
        assert_eq!(
            e.guard.read_to_string(&e.project.join("ok.txt")).unwrap(),
            "hello"
        );
        assert!(matches!(
            e.guard.read_to_string(&e.project.join("../outside.txt")),
            Err(FsError::Denied(Denied::OutsideRoots(_)))
        ));
        assert_eq!(e.guard.read_dir(&e.project).unwrap().len(), 2);
    }

    // Fails if a denylist hit does not panic under debug_assertions.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "denylisted")]
    fn denylist_hit_panics_in_debug() {
        let e = env();
        let _ = e.guard.check(&e.home.join(".claude.json"));
    }
}
