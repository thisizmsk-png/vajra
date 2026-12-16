//! Import existing worktrees (US-1.4, ADR-11): read-only discovery of the repositories, worktrees and Claude Code
//! sessions already on this Mac, for the person to confirm one by one.
//!
//! Sources, each read by its own adapter, and nothing else:
//! - Repositories: `projects::discover` (the common code folders, the person's named folders and the existing projects'
//!   roots). It reads `.git` entries itself and never runs git.
//! - Worktrees: `git worktree list --porcelain -z` in each repository, run by the caller through the hardened bridge
//!   (`vajra::gitsafe`: the repository's own config is never read, no hook, filter or transport runs). Each listed path
//!   must be a real folder whose `.git` back-link names this same repository (`identity::resolve`), so a forged entry
//!   in the repository's `worktrees` dir cannot point the list at another folder. The branch of the main worktree
//!   comes from `git rev-parse --abbrev-ref HEAD`, the same way.
//! - Sessions: Claude Code transcripts, `<claude>/projects/<slug of the folder>/<session id>.jsonl`. Only the first
//!   `HEAD_BYTES` of a file are read, and from them only the `cwd`, `timestamp` and `sessionId` fields of the first
//!   `HEAD_LINES` lines; the message text is never kept. A session is listed only when its recorded `cwd` is one of the
//!   worktrees found (the slug alone is ambiguous: two folders can share one).
//!
//! Everything is bounded: repositories, worktrees, listed entries, sessions, bytes, lines and wall time. No symlink is
//! followed into a transcript folder or file, last activity comes from `stat` alone, and nothing is written: the
//! module has no write path at all. Recording a confirmed item is the caller's (`desktop::import`), into the app's own
//! data folder only.
//!
//! A layout this code does not know is never guessed at (AC-1.4.4): a repository whose worktree list does not parse,
//! or a transcript folder in which no file has the known shape, is reported `Unrecognised` and lists nothing.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::projects::discover;
use crate::projects::identity::{self, Guard};
use crate::projects::pinned::Pinned;

/// Repositories whose worktrees are listed (each costs a few git processes).
pub const MAX_REPOS: usize = 40;
/// Linked worktrees kept per repository.
pub const MAX_WORKTREES: usize = 64;
/// Entries read from one transcript folder.
pub const MAX_LISTED: usize = 2_000;
/// Sessions kept per worktree, newest first, and over the whole scan.
pub const MAX_SESSIONS_PER_WORKTREE: usize = 100;
pub const MAX_SESSIONS: usize = 500;
/// Bytes and lines read from the start of one transcript.
pub const HEAD_BYTES: usize = 64 * 1024;
pub const HEAD_LINES: usize = 40;
/// Wall time for one scan; a scan that runs over stops and says `truncated`.
pub const BUDGET: Duration = Duration::from_secs(30);

/// Whether a source's on-disk layout is one this code reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    Recognised,
    /// The source is not there at all (no transcript folder): nothing to read, nothing wrong.
    Absent,
    /// The source is there but not in a shape this code knows, or it is a link: nothing from it is listed.
    Unrecognised,
}

#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub session_id: String,
    pub cwd: String,
    /// The first `timestamp` in the transcript, as written there.
    pub started: Option<String>,
    /// The transcript's modification time, in seconds since the epoch.
    pub last_activity: Option<u64>,
    /// Already in the app's own run index.
    pub known: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Worktree {
    pub path: String,
    /// The branch checked out, `None` when detached or unknown.
    pub branch: Option<String>,
    pub detached: bool,
    /// The repository's own folder.
    pub main: bool,
    /// The newest of the worktree's index, HEAD and HEAD log, in seconds since the epoch.
    pub last_activity: Option<u64>,
    pub sessions: Vec<Session>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Repo {
    pub root: String,
    pub name: String,
    /// Already a project in the app.
    pub project: bool,
    /// Whether its worktree list was read. `Unrecognised`: only the main folder is listed.
    pub layout: Layout,
    pub last_activity: Option<u64>,
    pub worktrees: Vec<Worktree>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Layouts {
    pub git: Layout,
    pub transcripts: Layout,
}

#[derive(Debug, Clone, Serialize)]
pub struct Scan {
    pub repos: Vec<Repo>,
    pub layout: Layouts,
    /// A bound was reached: more may exist.
    pub truncated: bool,
}

/// Runs one read-only git command in a folder; `Some(stdout)` only on exit 0 with the whole output.
pub type Git<'a> = &'a dyn Fn(&Path, &[&str]) -> Option<Vec<u8>>;

pub struct Inputs<'a> {
    pub guard: &'a Guard,
    /// The Claude config folder (`~/.claude`).
    pub claude: &'a Path,
    /// Folders to look in besides the common code folders: the person's named ones and the existing projects' roots.
    pub extra: &'a [PathBuf],
    pub is_project: &'a dyn Fn(&Path) -> bool,
    pub known_session: &'a dyn Fn(&str) -> bool,
    pub git: Git<'a>,
}

/// Discover, read only. See the module doc.
pub fn scan(i: &Inputs) -> Scan {
    let start = Instant::now();
    let d = discover::discover(i.guard, i.extra, &|_| false);
    let mut truncated = d.truncated || d.found.len() > MAX_REPOS;
    let projects_dir = i.claude.join("projects");
    let mut tr = Transcripts::open(&projects_dir);
    let mut git = Layout::Recognised;
    let mut repos = Vec::new();
    for f in d.found.into_iter().take(MAX_REPOS) {
        if start.elapsed() > BUDGET {
            truncated = true;
            break;
        }
        let root = f.root;
        let (layout, mut worktrees) = worktrees_of(&root, i.guard, i.git, &mut truncated);
        if layout != Layout::Recognised {
            git = Layout::Unrecognised;
        }
        for wt in &mut worktrees {
            if start.elapsed() > BUDGET {
                truncated = true;
                break;
            }
            wt.sessions = tr.sessions_in(Path::new(&wt.path), i.known_session, &mut truncated);
        }
        let last_activity = worktrees.iter().filter_map(|w| w.last_activity).chain(worktrees.iter().flat_map(|w| w.sessions.iter().filter_map(|s| s.last_activity))).max();
        repos.push(Repo { project: (i.is_project)(&root), root: root.to_string_lossy().into_owned(), name: f.name, layout, last_activity, worktrees });
    }
    Scan { repos, layout: Layouts { git, transcripts: tr.layout() }, truncated }
}

/// The main worktree and the linked ones `git worktree list` names, each checked against the repository.
fn worktrees_of(root: &Path, guard: &Guard, git: Git, truncated: &mut bool) -> (Layout, Vec<Worktree>) {
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"]).and_then(|o| String::from_utf8(o).ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let detached = branch.as_deref() == Some("HEAD");
    let main = Worktree {
        path: root.to_string_lossy().into_owned(),
        branch: branch.filter(|b| b != "HEAD"),
        detached,
        main: true,
        last_activity: activity(root),
        sessions: Vec::new(),
    };
    let mut out = vec![main];
    let Some(records) = git(root, &["worktree", "list", "--porcelain", "-z"]).as_deref().and_then(parse_porcelain) else {
        return (Layout::Unrecognised, out);
    };
    for r in records {
        let Ok(canon) = fs::canonicalize(&r.path) else { continue };
        if canon == root || out.iter().any(|w| Path::new(&w.path) == canon) {
            continue; // the main folder, listed above, or a repeat
        }
        // The `.git` back-link must name this repository, and the folder must be one a project may be.
        if !identity::resolve(&canon, guard).is_ok_and(|r| r.root == root) {
            continue;
        }
        if out.len() > MAX_WORKTREES {
            *truncated = true;
            break;
        }
        out.push(Worktree { path: canon.to_string_lossy().into_owned(), branch: r.branch, detached: r.detached, main: false, last_activity: activity(&canon), sessions: Vec::new() });
    }
    (Layout::Recognised, out)
}

#[derive(Debug, PartialEq, Eq)]
struct Record {
    path: PathBuf,
    branch: Option<String>,
    detached: bool,
}

/// `worktree list --porcelain -z`: records of NUL-ended attribute lines, each record ended by one more NUL. `None` when
/// the output is not that shape (a git that changed it): the caller lists no linked worktree rather than guess.
fn parse_porcelain(out: &[u8]) -> Option<Vec<Record>> {
    let text = std::str::from_utf8(out).ok()?;
    let body = text.strip_suffix("\0\0")?;
    let mut records = Vec::new();
    for rec in body.split("\0\0") {
        let mut fields = rec.split('\0');
        let path = PathBuf::from(fields.next()?.strip_prefix("worktree ")?);
        if !path.is_absolute() {
            return None;
        }
        let (mut branch, mut detached) = (None, false);
        for f in fields {
            if let Some(b) = f.strip_prefix("branch ") {
                branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            } else if f == "detached" {
                detached = true;
            }
        }
        records.push(Record { path, branch, detached });
    }
    Some(records)
}

fn secs(m: &fs::Metadata) -> Option<u64> {
    m.modified().ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// The newest of a worktree's index, HEAD and HEAD log: `stat` only, nothing opened.
fn activity(worktree: &Path) -> Option<u64> {
    let gd = identity::git_dir(worktree)?;
    ["index", "HEAD", "logs/HEAD"].iter().filter_map(|n| fs::symlink_metadata(gd.join(n)).ok()).filter(|m| m.is_file()).filter_map(|m| secs(&m)).max()
}

/// Claude Code's folder name for a working folder: every character but an ASCII letter or digit becomes `-`.
pub fn slug(cwd: &Path) -> String {
    cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The fields read from a transcript line. Every other field (the message itself) is skipped by the parser, not kept.
#[derive(Deserialize)]
struct Line {
    cwd: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
}

/// What the start of one transcript says: its recorded working folder and first timestamp.
#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    pub cwd: PathBuf,
    pub started: Option<String>,
    pub last_activity: Option<u64>,
}

/// Read the start of a transcript (no-follow, capped). `None` when it is not a regular file or not in the known shape:
/// a line with a string `cwd` among the first `HEAD_LINES`, and no `sessionId` other than the file's own.
pub fn read_head(path: &Path, session_id: &str) -> Option<Head> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    head_of(f, session_id)
}

/// `read_head` on a transcript opened inside a held slug folder (bhishma-319 L3).
fn read_head_in(dir: &Pinned, session_id: &str) -> Option<Head> {
    head_of(dir.open_file(&format!("{session_id}.jsonl")).ok()?, session_id)
}

/// A slug folder under the canonical transcripts folder, opened once and never through a link (bhishma-319 L3): it is
/// then listed and read only through that descriptor, so swapping it for a link after the check redirects nothing.
fn open_slug(base: &Path, slug: &str) -> Option<Pinned> {
    let d = Pinned::open(base, false).ok()?.child(slug, false).ok()?;
    #[cfg(test)]
    tests::after_slug_open(&base.join(slug));
    Some(d)
}

fn head_of(f: fs::File, session_id: &str) -> Option<Head> {
    let meta = f.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut buf = Vec::with_capacity(HEAD_BYTES.min(meta.len() as usize));
    f.take(HEAD_BYTES as u64).read_to_end(&mut buf).ok()?;
    if buf.len() == HEAD_BYTES {
        // Cut mid-line: drop the partial last line.
        let end = buf.iter().rposition(|b| *b == b'\n').unwrap_or(0);
        buf.truncate(end);
    }
    let mut started = None;
    for raw in buf.split(|b| *b == b'\n').take(HEAD_LINES) {
        let Ok(l) = serde_json::from_slice::<Line>(raw) else { continue };
        if l.session_id.as_deref().is_some_and(|s| s != session_id) {
            return None;
        }
        if started.is_none() {
            started = l.timestamp;
        }
        if let Some(cwd) = l.cwd.filter(|c| Path::new(c).is_absolute()) {
            return Some(Head { cwd: PathBuf::from(cwd), started, last_activity: secs(&meta) });
        }
    }
    None
}

/// The transcript adapter, with its counters for the layout verdict.
struct Transcripts {
    dir: Option<PathBuf>,
    refused: bool,
    examined: usize,
    recognised: usize,
    total: usize,
}

impl Transcripts {
    fn open(dir: &Path) -> Self {
        let (dir, refused) = match fs::symlink_metadata(dir) {
            Err(_) => (None, false),
            // A real folder only: a link could point the reads anywhere.
            Ok(m) if m.is_dir() => (fs::canonicalize(dir).ok(), false),
            Ok(_) => (None, true),
        };
        Self { dir, refused, examined: 0, recognised: 0, total: 0 }
    }

    fn layout(&self) -> Layout {
        if self.refused || (self.examined > 0 && self.recognised == 0) {
            Layout::Unrecognised
        } else if self.dir.is_none() {
            Layout::Absent
        } else {
            Layout::Recognised
        }
    }

    /// The sessions whose recorded `cwd` is `worktree`, newest first.
    fn sessions_in(&mut self, worktree: &Path, known: &dyn Fn(&str) -> bool, truncated: &mut bool) -> Vec<Session> {
        let Some(base) = self.dir.clone() else { return Vec::new() };
        let Ok(canon) = fs::canonicalize(worktree) else { return Vec::new() };
        let mut slugs = vec![slug(worktree), slug(&canon)];
        slugs.dedup();
        let mut out: Vec<Session> = Vec::new();
        for s in slugs {
            let Some(d) = open_slug(&base, &s) else { continue };
            let Ok((names, more)) = d.raw_names_up_to(MAX_LISTED) else { continue };
            if more {
                *truncated = true;
            }
            for name in names {
                if self.total >= MAX_SESSIONS {
                    *truncated = true;
                    break;
                }
                let Some(id) = std::str::from_utf8(&name).ok().and_then(|n| n.strip_suffix(".jsonl")) else { continue };
                if !crate::ids::valid_session_id(id) || out.iter().any(|x| x.session_id == id) {
                    continue;
                }
                // Opened inside the held folder, no-follow: a linked transcript fails the open and is skipped, not read;
                // a FIFO or other non-file is refused by the open too.
                let Ok(f) = d.open_file(&format!("{id}.jsonl")) else { continue };
                self.examined += 1;
                let Some(h) = head_of(f, id) else { continue };
                self.recognised += 1;
                if fs::canonicalize(&h.cwd).ok().as_deref() != Some(canon.as_path()) {
                    continue;
                }
                self.total += 1;
                out.push(Session { session_id: id.to_string(), cwd: canon.to_string_lossy().into_owned(), started: h.started, last_activity: h.last_activity, known: known(id) });
            }
        }
        out.sort_by(|a, b| b.last_activity.cmp(&a.last_activity).then_with(|| a.session_id.cmp(&b.session_id)));
        if out.len() > MAX_SESSIONS_PER_WORKTREE {
            out.truncate(MAX_SESSIONS_PER_WORKTREE);
            *truncated = true;
        }
        out
    }
}

/// A session the person confirmed, checked again from disk (the window's word is not trusted): a canonical session id,
/// a folder that is a git work tree a project may be, and a transcript under that folder's slug that records it as its
/// `cwd`. The canonical folder on success.
pub fn verify_session(claude: &Path, guard: &Guard, session_id: &str, cwd: &Path) -> Result<PathBuf, &'static str> {
    if !crate::ids::valid_session_id(session_id) {
        return Err("not a session id");
    }
    if !cwd.is_absolute() {
        return Err("the folder must be an absolute path");
    }
    let canon = fs::canonicalize(cwd).map_err(|_| "the folder is gone")?;
    identity::resolve(&canon, guard).map_err(|_| "the folder can't be a project folder")?;
    if identity::git_common_dir(&canon).is_none() {
        return Err("the folder is not a git work tree");
    }
    let base = claude.join("projects");
    if !fs::symlink_metadata(&base).is_ok_and(|m| m.is_dir()) {
        return Err("no Claude Code transcripts were found");
    }
    let mut slugs = vec![slug(cwd), slug(&canon)];
    slugs.dedup();
    for s in slugs {
        let Some(d) = open_slug(&base, &s) else { continue };
        if let Some(h) = read_head_in(&d, session_id) {
            if fs::canonicalize(&h.cwd).ok().as_deref() == Some(canon.as_path()) {
                return Ok(canon);
            }
        }
    }
    Err("no transcript of this session was found in that folder")
}

#[cfg(test)]
mod tests;
