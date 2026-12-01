//! What a project folder is, canonically (ADR-15 section 1.2): the realpath, the device and inode (APFS is
//! case-insensitive, so a path compare is not enough), and the git common dir, which a worktree shares with its main
//! repository. Nothing here runs `git` or any repo script: the common dir is read from the `.git` entry itself, so a
//! hostile repository cannot execute anything by being added.

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::contract::RootKey;

/// A `.git` file or a `commondir` file is one short line; anything longer is not one.
const GIT_FILE_CAP: usize = 4096;

#[derive(Debug)]
pub enum IdentityError {
    NotFound,
    NotADirectory,
    /// The folder is one a project must never be (the filesystem root, the home folder, the Claude config folder, the app's
    /// own data, or something that contains them). The reason is a short plain phrase for the UI.
    Refused(&'static str),
    Io(io::Error),
}

impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "folder not found"),
            Self::NotADirectory => write!(f, "not a folder"),
            Self::Refused(why) => write!(f, "{why}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<io::Error> for IdentityError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::NotFound { Self::NotFound } else { Self::Io(e) }
    }
}

/// The folders that are never a project, whatever the owner picks.
#[derive(Debug, Clone)]
pub struct Guard {
    pub home: PathBuf,
    pub data: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub root: PathBuf,
    pub key: RootKey,
}

/// The canonical identity of the folder `picked`.
///
/// The project root is the folder picked, except for a git worktree: a worktree belongs to its main repository's
/// project, so its root is the main repository's folder (when the common dir is a `.git` directory beside it).
pub fn resolve(picked: &Path, guard: &Guard) -> Result<Resolved, IdentityError> {
    let canon = fs::canonicalize(picked)?;
    if !fs::metadata(&canon)?.is_dir() {
        return Err(IdentityError::NotADirectory);
    }
    let common = git_common_dir(&canon);
    // A worktree's project root is the main repo's folder, if that folder still exists.
    let root = match &common {
        Some(c) if c.file_name().is_some_and(|n| n == ".git") && c != &canon.join(".git") => {
            c.parent().filter(|p| p.is_dir()).map_or(canon.clone(), Path::to_path_buf)
        }
        _ => canon,
    };
    refuse(&root, guard)?;
    let meta = fs::metadata(&root)?;
    Ok(Resolved { key: RootKey { dev: meta.dev(), ino: meta.ino(), git_common_dir: common.map(|c| c.to_string_lossy().into_owned()) }, root })
}

fn refuse(root: &Path, g: &Guard) -> Result<(), IdentityError> {
    // The config folder may be a symlink: the root was canonicalised, so compare against where it really lives too.
    let claude = g.home.join(".claude");
    let claude_real = fs::canonicalize(&claude).unwrap_or_else(|_| claude.clone());
    if root.parent().is_none() {
        return Err(IdentityError::Refused("the filesystem root cannot be a project"));
    }
    if root.starts_with(&g.home) && g.home.starts_with(root) {
        return Err(IdentityError::Refused("the home folder cannot be a project; pick a folder inside it"));
    }
    if g.home.starts_with(root) {
        return Err(IdentityError::Refused("a folder that contains your home folder cannot be a project"));
    }
    if [&claude, &claude_real].iter().any(|c| root.starts_with(c) || c.starts_with(root)) {
        return Err(IdentityError::Refused("the Claude config folder cannot be a project"));
    }
    if root.starts_with(&g.data) || g.data.starts_with(root) {
        return Err(IdentityError::Refused("Vajra's own data folder cannot be a project"));
    }
    Ok(())
}

/// The git common dir of the repository whose root is `dir`, read from `dir/.git` without running anything, and only
/// when git's own bookkeeping agrees. `dir/.git` is the folder's own claim and anyone can write one, so:
/// - a `.git` directory inside `dir` is its own common dir;
/// - a `.git` file (`gitdir: <path>`) counts only as a linked worktree: the target must be `<common>/worktrees/<name>`,
///   its `commondir` must lead to that `<common>`, and the `gitdir` file git keeps inside it must name this folder's
///   `.git` file (the back-link). A `.git` file or symlink that merely points at some other repository fails this and
///   is treated as no git repo, so it can neither move the project root nor match another project.
///
/// A directory only counts when it is shaped like a git dir (`HEAD` and `objects`).
pub fn git_common_dir(dir: &Path) -> Option<PathBuf> {
    let dotgit = dir.join(".git");
    let meta = fs::symlink_metadata(&dotgit).ok()?;
    let common = if meta.is_dir() {
        fs::canonicalize(&dotgit).ok()?
    } else if meta.is_file() {
        linked_worktree_common(dir, &dotgit)?
    } else {
        return None; // a symlink or anything else is only a claim
    };
    looks_like_git_dir(&common).then_some(common)
}

/// The git dir of a work tree, without running git: the folder's own `.git` directory, or for a linked worktree the
/// `worktrees/<id>` dir its `.git` file names, only when the back-link holds. `None` for anything else.
pub fn git_dir(dir: &Path) -> Option<PathBuf> {
    let dotgit = dir.join(".git");
    let meta = fs::symlink_metadata(&dotgit).ok()?;
    let gd = if meta.is_dir() {
        fs::canonicalize(&dotgit).ok()?
    } else if meta.is_file() {
        linked_worktree_common(dir, &dotgit)?;
        fs::canonicalize(dir.join(read_small(&dotgit)?.trim().strip_prefix("gitdir:")?.trim())).ok()?
    } else {
        return None;
    };
    gd.join("HEAD").is_file().then_some(gd)
}

/// The common dir a `.git` file really links to, or `None` unless the back-link holds.
fn linked_worktree_common(dir: &Path, dotgit: &Path) -> Option<PathBuf> {
    let line = read_small(dotgit)?;
    let target = line.trim().strip_prefix("gitdir:")?.trim();
    let gitdir = fs::canonicalize(dir.join(target)).ok()?;
    let common = fs::canonicalize(gitdir.join(read_small(&gitdir.join("commondir"))?.trim())).ok()?;
    let in_worktrees = gitdir.parent()?;
    if in_worktrees.file_name()? != "worktrees" || in_worktrees.parent()? != common {
        return None;
    }
    let back = fs::canonicalize(read_small(&gitdir.join("gitdir"))?.trim()).ok()?;
    (back == fs::canonicalize(dotgit).ok()?).then_some(common)
}

fn looks_like_git_dir(p: &Path) -> bool {
    p.join("HEAD").is_file() && p.join("objects").is_dir()
}

/// A small text file, read without following a final symlink and capped.
fn read_small(path: &Path) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    f.take(GIT_FILE_CAP as u64 + 1).read_to_end(&mut buf).ok()?;
    if buf.len() > GIT_FILE_CAP {
        return None;
    }
    String::from_utf8(buf).ok()
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
