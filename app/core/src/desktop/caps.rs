//! Run caps (ADR-15 2.6 step 5, owner decision D5, revised by D5a on 1 Dec 2026): app-wide only.
//!
//! - **No per-project cap (D5a).** A project runs any number of runs at once. Each run is isolated by its run id:
//!   its branches (`vajra/<run>/...`), worktrees, campaign, run log, lead folder and control session are its own, so
//!   two runs in one repo never write the same file (ADR-15 D5a lists each resource).
//! - **At most `max_runs` active runs in the app**: 6 by default, a setting from 1 to 16.
//! - **A worker ceiling of 24 across concurrent runs**, on top of each run's own `maxInFlight`: six default runs (4
//!   workers each) fit. A run started while no other run is active is never held by the ceiling, so one run keeps
//!   today's 1 to 16 range.
//!
//! A start over a cap is **held with a reason**: it is refused with `run_held`, a reason code and plain words. It is
//! never queued behind the user's back and nothing that is running is stopped.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Default and maximum for the app-wide run cap (D5a: high enough that it never feels like the old one-per-project hold).
pub const DEFAULT_MAX_RUNS: u32 = 6;
pub const MAX_MAX_RUNS: u32 = 16;
/// Workers across all concurrent runs: `DEFAULT_MAX_RUNS` runs at `DEFAULT_RUN_WORKERS` each.
pub const WORKER_CEILING: u32 = 24;
/// What a resumed run counts against the ceiling: the workflow's own `maxInFlight` default.
pub const DEFAULT_RUN_WORKERS: u32 = 4;
/// The `.git` file and `commondir` are tiny; anything bigger is not git's.
/// The most of any Git metadata file (`.git`, `commondir`, `config`) that is ever read; a larger one is refused, not truncated.
pub(super) const GIT_META_CAP: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunLimits {
    pub max_runs: u32,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self { max_runs: DEFAULT_MAX_RUNS }
    }
}

impl RunLimits {
    pub fn with_max_runs(max_runs: u32) -> Result<Self, Value> {
        if (1..=MAX_MAX_RUNS).contains(&max_runs) {
            Ok(Self { max_runs })
        } else {
            Err(json!({"error": "invalid_input", "field": "max_runs", "detail": format!("must be 1 to {MAX_MAX_RUNS}")}))
        }
    }
    pub fn to_json(self) -> Value {
        // No `runs_per_project`: D5a removed that cap, and a reader that still looks for it finds none rather than a 1.
        json!({"max_runs": self.max_runs, "max_max_runs": MAX_MAX_RUNS, "worker_ceiling": WORKER_CEILING})
    }
}

/// One active run, as the caps see it. `project` is the store id pinned at launch: the caps no longer compare it
/// (D5a), but every live run must still have one (`within_caps` refuses a start next to a run without its record).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
    pub project: PathBuf,
    pub workers: u32,
    /// The run's id when it is a classic run that `stop_run` can end; `None` for a core run under a lead.
    pub run_id: Option<String>,
}

/// Why a start is held. `code` is stable for the UI; `detail` is shown as is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub code: &'static str,
    pub detail: String,
}

impl Held {
    pub fn to_json(&self) -> Value {
        json!({"error": "run_held", "reason": self.code, "detail": self.detail})
    }
}

/// May a run with `workers` start next to `active`? Checked in order: the app's run count, then the worker ceiling.
/// Which project the runs are in plays no part (D5a): another run in the same project never holds a start.
pub fn check(limits: RunLimits, active: &[Active], workers: u32) -> Result<(), Held> {
    let n = active.len() as u32;
    if n >= limits.max_runs {
        return Err(Held {
            code: "app_runs_full",
            detail: format!("{n} runs are going, the most the app runs at once ({}). It can start when one finishes.", limits.max_runs),
        });
    }
    let used: u32 = active.iter().map(|a| a.workers).sum();
    if n > 0 && used.saturating_add(workers) > WORKER_CEILING {
        let free = WORKER_CEILING.saturating_sub(used);
        let detail = if free == 0 {
            format!("All {WORKER_CEILING} workers are in use by other runs. It can start when a run finishes.")
        } else {
            format!("{used} of {WORKER_CEILING} workers are in use by other runs. Lower this run's workers to {free} or less, or wait for a run to finish.")
        };
        return Err(Held { code: "workers_full", detail });
    }
    Ok(())
}

/// Why a task dispatch waits in its seat's queue (16.9, Q7). A dispatch is never refused for a cap, and these words
/// are not the run-start "held" words: the ticket waits, and starts on its own when a worker frees up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Every worker of the app-wide ceiling is busy (leads don't count).
    Ceiling,
    /// The account has as many live workers as its `agents.account_caps` entry allows.
    Account { account: String, cap: u32 },
}

impl Wait {
    pub fn code(&self) -> &'static str {
        match self {
            Wait::Ceiling => "workers_busy",
            Wait::Account { .. } => "account_busy",
        }
    }

    /// The queue card's words.
    pub fn detail(&self) -> String {
        match self {
            Wait::Ceiling => format!("Waiting for a worker: all {WORKER_CEILING} are busy. It starts when one finishes."),
            Wait::Account { account, cap } => format!("Waiting for {account}: it already runs {cap} workers, the most you set for it. It starts when one finishes."),
        }
    }
}

/// May one more worker start on `account` now? `live` holds the account of every live worker across all runs (never a
/// lead: `max_runs` bounds those). `account_caps` is the user's `agents.account_caps`; an account with no entry has no
/// cap of its own (no default, Q7).
pub fn dispatch_check(live: &[&str], account: &str, account_caps: &std::collections::BTreeMap<String, u32>) -> Result<(), Wait> {
    if live.len() as u32 >= WORKER_CEILING {
        return Err(Wait::Ceiling);
    }
    if let Some(&cap) = account_caps.get(account) {
        if live.iter().filter(|a| **a == account).count() as u32 >= cap {
            return Err(Wait::Account { account: account.to_string(), cap });
        }
    }
    Ok(())
}

/// The project a run directory belongs to: its git common dir (canonical), so a repo and each of its worktrees map
/// to the same key. Found by reading `.git` (a dir, or a `gitdir:` file) and a worktree's `commondir` file, walking up
/// from `cwd`. Nothing is executed. A folder outside any repo is its own project (its canonical path).
#[cfg(test)]
pub fn project_key(cwd: &Path) -> PathBuf {
    let start = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut dir = start.as_path();
    loop {
        if let Some(key) = key_of_entry(dir, &start) {
            return key;
        }
        match dir.parent() {
            Some(p) => dir = p,
            None => return start,
        }
    }
}

/// The project key of the `.git` entry directly in `dir` (one look, no walking up): `Ok(None)` if `dir` holds none,
/// `fallback` for a `.git` file that names no git dir. A `.git` that exists but cannot be read as what it claims to be
/// (oversized, a FIFO or other special file, a link, an unreadable `commondir`) is `Err(())`, never a guess: reading it as
/// "a separate project" would key a worktree of a project as a project of its own.
pub fn try_key_of_entry(dir: &Path, fallback: &Path) -> Result<Option<PathBuf>, ()> {
    let dot = dir.join(".git");
    match std::fs::symlink_metadata(&dot) {
        Ok(m) if m.is_dir() => Ok(Some(canon(&dot))),
        Ok(m) if m.is_file() => {
            let body = read_small(&dot).ok_or(())?;
            let Some(gitdir) = body.trim().strip_prefix("gitdir:").map(|g| g.trim().to_string()) else { return Ok(Some(fallback.to_path_buf())) };
            let gitdir = dir.join(gitdir);
            let cd = gitdir.join("commondir");
            let common = match std::fs::symlink_metadata(&cd) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => gitdir,
                Err(_) => return Err(()),
                Ok(_) => gitdir.join(read_small(&cd).ok_or(())?.trim()),
            };
            Ok(Some(canon(&common)))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(()),
    }
}

/// `try_key_of_entry` with an unreadable entry read as none: for tests only.
#[cfg(test)]
pub fn key_of_entry(dir: &Path, fallback: &Path) -> Option<PathBuf> {
    try_key_of_entry(dir, fallback).ok().flatten()
}

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn read_small(p: &Path) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    // O_NONBLOCK so a planted FIFO cannot hang the open; the type and size are checked on the descriptor, and at most cap+1 bytes are read.
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(p).ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || m.len() > GIT_META_CAP {
        return None;
    }
    let mut buf = Vec::new();
    f.take(GIT_META_CAP + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > GIT_META_CAP {
        return None;
    }
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vajra-caps-{tag}-{}-{}", std::process::id(), crate::control::nonce::random_hex(4).unwrap()));
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    fn act(p: &str, w: u32) -> Active {
        Active { project: PathBuf::from(p), workers: w, run_id: Some(format!("run-{p}")) }
    }

    /// `n` live runs, all in project `p`, `w` workers each.
    fn same(p: &str, n: usize, w: u32) -> Vec<Active> {
        (0..n).map(|i| Active { project: PathBuf::from(p), workers: w, run_id: Some(format!("run-{i}")) }).collect()
    }

    #[test]
    fn a_hold_names_no_holder_run() {
        // D5a: no hold is about one project's run any more, so none names a run to stop.
        let full = check(RunLimits::with_max_runs(1).unwrap(), &[act("/r/a/.git", 4)], 1).unwrap_err().to_json();
        assert_eq!((full["error"].as_str(), full["reason"].as_str()), (Some("run_held"), Some("app_runs_full")));
        assert!(full.get("holder_run_id").is_none(), "{full}");
        let workers = check(RunLimits::default(), &same("/r/a/.git", 1, WORKER_CEILING), 1).unwrap_err().to_json();
        assert!(workers.get("holder_run_id").is_none(), "{workers}");
    }

    #[test]
    fn many_runs_in_one_project_start_up_to_the_app_cap() {
        // D5a (owner, 1 Dec 2026): another run in the same project never holds a start; only the app-wide caps do.
        for n in 1..DEFAULT_MAX_RUNS as usize {
            assert!(check(RunLimits::default(), &same("/r/a/.git", n, 1), 1).is_ok(), "{n} live runs in the project");
        }
        let e = check(RunLimits::default(), &same("/r/a/.git", DEFAULT_MAX_RUNS as usize, 1), 1).unwrap_err();
        assert_eq!(e.code, "app_runs_full", "the app cap, never a project hold");
        assert!(!e.detail.contains("project"), "{}", e.detail);
    }

    #[test]
    fn six_runs_by_default_and_the_setting_goes_up_to_sixteen() {
        assert_eq!((DEFAULT_MAX_RUNS, MAX_MAX_RUNS), (6, 16));
        let six = same("/r/a/.git", 6, 1);
        assert_eq!(check(RunLimits::default(), &six, 1).unwrap_err().code, "app_runs_full");
        let top = RunLimits::with_max_runs(MAX_MAX_RUNS).unwrap();
        assert!(check(top, &six, 1).is_ok());
        let full = same("/r/a/.git", MAX_MAX_RUNS as usize, 1);
        assert_eq!(check(top, &full, 1).unwrap_err().code, "app_runs_full");
        for bad in [0, MAX_MAX_RUNS + 1, 99] {
            assert!(RunLimits::with_max_runs(bad).is_err(), "{bad}");
        }
        assert_eq!(RunLimits::with_max_runs(1).unwrap().max_runs, 1);
        let j = RunLimits::default().to_json();
        assert!(j.get("runs_per_project").is_none(), "no per-project cap is reported: {j}");
        assert_eq!((j["max_runs"].as_u64(), j["worker_ceiling"].as_u64()), (Some(6), Some(24)));
    }

    #[test]
    fn the_worker_ceiling_holds_a_second_run_but_never_a_lone_one() {
        assert!(check(RunLimits::default(), &[], 16).is_ok(), "a run alone keeps today's range");
        let used = WORKER_CEILING - 2;
        let e = check(RunLimits::default(), &[act("/r/a/.git", used)], 4).unwrap_err();
        assert_eq!(e.code, "workers_full");
        assert!(e.detail.contains("to 2 or less"), "{}", e.detail);
        assert!(check(RunLimits::default(), &[act("/r/a/.git", used)], 2).is_ok());
        // The same in one project: the ceiling counts every run, whatever its project.
        assert_eq!(check(RunLimits::default(), &same("/r/a/.git", 2, used / 2), 4).unwrap_err().code, "workers_full");
    }

    #[test]
    fn a_dispatch_over_a_cap_waits_with_queue_words_never_held_words() {
        let none = std::collections::BTreeMap::new();
        let caps: std::collections::BTreeMap<String, u32> = [("codex".to_string(), 2)].into();
        assert!(dispatch_check(&["codex", "claude"], "codex", &caps).is_ok());
        let w = dispatch_check(&["codex", "codex"], "codex", &caps).unwrap_err();
        assert_eq!((w.code(), w.clone()), ("account_busy", Wait::Account { account: "codex".into(), cap: 2 }));
        assert!(dispatch_check(&["codex", "codex"], "claude", &caps).is_ok(), "a cap is per account");
        let below = vec!["codex"; WORKER_CEILING as usize - 1];
        assert!(dispatch_check(&below, "codex", &none).is_ok(), "no default account cap");
        // Caps hold across mixed providers: the ceiling counts every live worker.
        let mixed: Vec<&str> = ["codex", "claude", "gateway-a"].iter().copied().cycle().take(WORKER_CEILING as usize).collect();
        assert_eq!(dispatch_check(&mixed, "gateway-b", &none).unwrap_err().code(), "workers_busy");
        for w in [Wait::Ceiling, Wait::Account { account: "codex".into(), cap: 2 }] {
            assert!(w.detail().starts_with("Waiting for") && !w.detail().contains("can start"), "{}", w.detail());
        }
    }

    #[test]
    fn six_default_runs_fit_because_leads_are_outside_the_ceiling() {
        // Six runs of 4 workers each, each with its lead: the sixth start is not held.
        assert!(check(RunLimits::default(), &same("/r/a/.git", 5, DEFAULT_RUN_WORKERS), DEFAULT_RUN_WORKERS).is_ok());
        let e = check(RunLimits::default(), &[act("/r/a/.git", WORKER_CEILING)], 1).unwrap_err();
        assert!(e.detail.contains("workers") && !e.detail.contains("lead"), "the held words name only workers: {}", e.detail);
    }

    #[test]
    fn a_repo_and_its_worktrees_are_one_project() {
        let d = tmp("wt");
        let repo = d.join("repo");
        std::fs::create_dir_all(repo.join(".git/worktrees/w1")).unwrap();
        std::fs::create_dir_all(repo.join("src/deep")).unwrap();
        std::fs::write(repo.join(".git/worktrees/w1/commondir"), "../..\n").unwrap();
        let wt = repo.join(".claude/worktrees/w1");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", repo.join(".git/worktrees/w1").display())).unwrap();
        let key = project_key(&repo);
        assert_eq!(key, repo.join(".git"));
        assert_eq!(project_key(&repo.join("src/deep")), key, "a subfolder is the same project");
        assert_eq!(project_key(&wt), key, "a worktree is its repo's project");
        let other = d.join("other");
        std::fs::create_dir_all(other.join(".git")).unwrap();
        assert_ne!(project_key(&other), key);
        let plain = d.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(project_key(&plain), plain, "outside a repo the folder is its own project");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_symlinked_path_to_the_same_repo_is_the_same_project() {
        let d = tmp("ln");
        std::fs::create_dir_all(d.join("repo/.git")).unwrap();
        std::os::unix::fs::symlink(d.join("repo"), d.join("alias")).unwrap();
        assert_eq!(project_key(&d.join("alias")), project_key(&d.join("repo")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
