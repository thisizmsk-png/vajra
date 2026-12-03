//! Script bridge: the only place that runs programs. Fixed executables, argv
//! arrays (never a shell string), a timeout that kills the process group, a
//! 1 MiB output cap and a scrubbed environment.

use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::gitsafe;

pub const OUTPUT_CAP: usize = 1024 * 1024;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Everything the app may run.
#[derive(Clone, Debug)]
pub enum Request {
    CampaignVerify { slug: String },
    /// `vajra-campaign.sh verify-digest` with four hex lines on stdin (no slug, no file): is this signature valid for
    /// these hashes. The core hashes the bytes it holds; the script stays the only holder of the key.
    VerifyDigest { input: Vec<u8> },
    /// `vajra-campaign.sh holds-key` with candidate content on stdin (no argument, no file): does it carry the HMAC key.
    /// Exit 0 no, 3 yes. The core asks before it sends content it read from git's object store; the script stays the
    /// only reader of the key (NFR-SEC-2).
    HoldsKey { content: Held },
    /// `jq -cS '[.features[] | {id, description}]'` over the held features.json on stdin: the exact canonicaliser the
    /// script uses for `featuresDefSha256`, with no file argument.
    FeaturesDef { features: Vec<u8> },
    CampaignProgress { slug: String, text: String },
    /// `check-evidence <path> [--head SHA] --json`, run in `repo`; or, for an
    /// archived bundle, `--archived <slug> --head <40-hex>` with no repo.
    CheckEvidence { path: PathBuf, head: Option<String>, archived: Option<String>, repo: Option<PathBuf> },
    KbSearch { query: String, k: u32, repo: PathBuf },
    /// J7 Memory inbox: `vajra_kb.py pending [--all] --json`, run in `repo` (read-only). Without `all`, only the store of
    /// `repo` itself (the one `forget` acts on there); with it, every store's pending records.
    KbPending { repo: PathBuf, all: bool },
    /// J7 Memory inbox: `atman.sh review` (read-only; prints Atman's pending route, skill and agent proposals).
    AtmanReview,
    /// J7 Rules: `vajra_kb.py export`, run in `cwd` (read-only; every record of `cwd`'s store, with its status). The
    /// global store is read from `/`, outside any repository, as the engine itself picks it.
    KbExport { cwd: PathBuf },
    /// J7 Rules: `vajra_kb.py show --json <id>`, run in `repo` (read-only; carries the `stale` flag, AC-7.2.3).
    KbShow { id: String, repo: PathBuf },
    Doctor,
    /// `args` starts with a read-only subcommand.
    Git { cwd: PathBuf, args: Vec<String> },
    // The run record (PR 6h, `bridge_record.rs`): fixed argv, every value checked against the script's own parser.
    CampaignCreate { slug: String, goal: String, features: Vec<Feature> },
    CampaignShow { slug: String },
    CampaignList,
    /// `/bin/ps -A -o command=`: the lock card asks only whether any `vajra-campaign.sh` runs now.
    ProcessList,
    CampaignPass { slug: String, feature: String, evidence: String },
    CampaignCheckpoint { slug: String, label: String },
    CampaignClose { slug: String, status: CloseStatus },
    /// `check` is the FNV-1a 32 of `base64` (`vajra-deliver.js` `fnv()`); the core recomputes it before spawning.
    CampaignReport { slug: String, bytes: usize, check: String, base64: String },
    /// `archive-evidence <slug> <dir> <head> <setup-json>` (E7): the signed bundle in `dir` and the setup commands that
    /// ran before it, kept in the campaign once a task closed on it (6i).
    /// `repo`: the evidence worktree, which the archive runs in. The engine reads the bundle as this repository's
    /// own walkthrough (codex on #270); every other campaign call runs in the record's own dir.
    CampaignArchiveEvidence { slug: String, dir: PathBuf, head: String, setup: Vec<String>, repo: PathBuf },
    /// `unlock <slug> --if-stale` (6h-e): the lock card's Repair.
    CampaignUnlockStale { slug: String },
    TasksAdd { slug: String, id: String, title: String, owner: String, deps: Vec<String>, files: Vec<String>, acceptance: Vec<String>, branch: String },
    TasksDep { slug: String, id: String, dep: String, remove: bool },
    TasksValidate { slug: String },
    /// `list --campaign <slug> --json`: the task graph read back for the core's ledger check.
    TasksList { slug: String },
    /// Always `--stacked`: deps close only on evidence, so without it every task with deps gets exit 3.
    TasksClaim { slug: String, id: String, worker: String, worktree: Option<PathBuf> },
    TasksReport { slug: String, id: String, status: TaskStatus, summary: Option<String> },
    /// Run in `repo`, as the workflow's write-back does.
    TasksClose { slug: String, id: String, evidence: PathBuf, head: String, commit: String, branch: String, base_commit: String, changed: Vec<String>, repo: PathBuf },
}

pub use super::bridge_record::{CloseStatus, Feature, TaskStatus, fnv32};

/// The most `holds-key` reads (the script's `HOLDS_KEY_CAP`); larger content is refused here, before anything runs.
pub const HOLDS_KEY_CAP: usize = 1 << 20;

/// The most a `holds-key` run may take. It sits on the diff request path, so a hung engine must not block the view for
/// the full default timeout. It must also stay well under a minute: the script sweeps a copy left by a killed run once
/// it is a minute old, which is safe only while no live run is that old.
pub const HOLDS_KEY_TIMEOUT: Duration = Duration::from_secs(10);

/// File content on its way to the `holds-key` check: never shown by `Debug` (requests are logged) and wiped when dropped.
/// Only this copy is wiped; the writer thread's buffer and the caller's blob are plain vectors (defence in depth only).
#[derive(Clone)]
pub struct Held(Vec<u8>);

impl Held {
    pub fn new(bytes: &[u8]) -> Self {
        Self(bytes.to_vec())
    }
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<{} bytes>", self.0.len())
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        for b in self.0.iter_mut() {
            // SAFETY: a valid, aligned, exclusive reference into the buffer.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

/// How long a campaign write gets after SIGTERM before SIGKILL (16.5a).
pub const KILL_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum BridgeError {
    /// The request failed validation; nothing was run.
    Invalid(String),
    Spawn(io::Error),
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BridgeError::Invalid(m) => write!(f, "invalid request: {m}"),
            BridgeError::Spawn(e) => write!(f, "spawn failed: {e}"),
        }
    }
}

impl std::error::Error for BridgeError {}

#[derive(Debug)]
pub struct Output {
    /// None when the process was killed (timeout) or died on a signal.
    pub code: Option<i32>,
    pub stdout: String,
    /// The same bytes, unconverted: for output whose names may not be UTF-8 (`git ... -z`).
    pub stdout_raw: Vec<u8>,
    pub stderr: String,
    pub truncated: bool,
    pub timed_out: bool,
}

impl Output {
    /// The run finished whole: no timeout, output cap or incomplete pipe read.
    pub fn whole(&self) -> bool {
        !self.truncated && !self.timed_out
    }

    /// The exit code, only when the run was whole. Read this, never `code`, to decide what a run meant: the exit
    /// code and text of a cut or killed run say nothing reliable.
    pub fn exit(&self) -> Option<i32> {
        if self.whole() { self.code } else { None }
    }

    /// stdout, only when the run was whole (a cut buffer can still parse as JSON and mean the wrong thing).
    pub fn stdout_whole(&self) -> Option<&str> {
        self.whole().then_some(self.stdout.as_str())
    }
}

#[derive(Clone, Debug)]
pub struct Bridge {
    /// Dir holding `vajra-campaign.sh`, `vajra_tasks.py`, `vajra_kb.py`, `vajra-doctor.sh`.
    pub scripts_dir: PathBuf,
    pub python: PathBuf,
    pub git: PathBuf,
    pub timeout: Duration,
    /// The HOME the scripts see. `None` passes the process HOME through; the app sets it to the home it was opened with.
    pub home: Option<PathBuf>,
    /// Where `jq` is looked for (the first that is a file). A field so a test can say "no jq on this machine".
    pub jq_candidates: Vec<PathBuf>,
    /// The cwd of the run record's campaign calls: the core's own empty git dir (`record::record_dir`), so the
    /// active pointer `create` sets is one no user session reads. A record campaign call is refused without it.
    pub record_cwd: Option<PathBuf>,
    /// Where an isolated git call makes its private common dir (`gitsafe`): a folder under the app's data dir, which no
    /// agent sandbox may write. `None`: every git call but `--version` is refused.
    pub git_scratch: Option<PathBuf>,
}

const GIT_READ_ONLY: [&str; 7] = ["--version", "rev-parse", "merge-base", "status", "log", "diff", "ls-files"];
const GIT_BAD_FLAGS: [&str; 6] = ["--output", "--ext-diff", "--textconv", "--exec-path", "-c", "--open-files-in-pager"];

impl Bridge {
    pub fn new(scripts_dir: PathBuf) -> Self {
        Self {
            scripts_dir,
            python: PathBuf::from("/usr/bin/python3"),
            git: PathBuf::from("/usr/bin/git"),
            timeout: DEFAULT_TIMEOUT,
            home: None,
            jq_candidates: ["/usr/bin/jq", "/opt/homebrew/bin/jq", "/usr/local/bin/jq", "/bin/jq"].iter().map(PathBuf::from).collect(),
            record_cwd: None,
            git_scratch: None,
        }
    }

    pub fn with_home(mut self, home: PathBuf) -> Self {
        self.home = Some(home);
        self
    }

    /// Isolated git calls make their private dirs in `dir` (`git_scratch`).
    pub fn with_git_scratch(mut self, dir: PathBuf) -> Self {
        self.git_scratch = Some(dir);
        self
    }

    /// The `jq` the bridge would run, if any.
    pub fn find_jq(&self) -> Option<PathBuf> {
        self.jq_candidates.iter().find(|p| p.is_file()).cloned()
    }

    /// Build `(program, argv, cwd)` for a request, or refuse it.
    pub fn plan(&self, req: &Request) -> Result<(PathBuf, Vec<String>, Option<PathBuf>), BridgeError> {
        if let Some(planned) = self.plan_record(req) {
            return planned;
        }
        let script = |n: &str| self.scripts_dir.join(n);
        Ok(match req {
            Request::CampaignVerify { slug } => {
                (script("vajra-campaign.sh"), vec!["verify".into(), name(slug)?], None)
            }
            Request::VerifyDigest { .. } => (script("vajra-campaign.sh"), vec!["verify-digest".into()], None),
            Request::HoldsKey { content } => {
                if content.0.len() > HOLDS_KEY_CAP {
                    return Err(BridgeError::Invalid(format!("holds-key reads at most {HOLDS_KEY_CAP} bytes")));
                }
                (script("vajra-campaign.sh"), vec!["holds-key".into()], None)
            }
            Request::FeaturesDef { .. } => (
                self.find_jq().ok_or_else(|| BridgeError::Invalid("jq not found".into()))?,
                vec!["-cS".into(), "[.features[] | {id, description}]".into()],
                None,
            ),
            // The run record's bridge runs it in the record's own git dir, like its other campaign calls.
            Request::CampaignProgress { slug, text } => (
                script("vajra-campaign.sh"),
                vec!["progress".into(), super::bridge_record::text(text, super::bridge_record::PROGRESS_MAX, true)?, "--campaign".into(), name(slug)?],
                self.record_cwd.clone(),
            ),
            Request::CheckEvidence { path, head, archived, repo } => {
                if !path.is_absolute() {
                    return Err(BridgeError::Invalid("evidence path must be absolute".into()));
                }
                // An archived bundle is verified against one exact commit: a missing or abbreviated head is refused here, not
                // learned from the script's exit 2.
                if archived.is_some() && !head.as_deref().is_some_and(crate::sessions::argv::is_full_sha) {
                    return Err(BridgeError::Invalid("an archived evidence check needs a full 40-hex head".into()));
                }
                // `-I`: no user site-packages or `.pth` (HOME is passed in) runs inside a script that reads the key.
                let mut argv = vec![
                    "-I".into(),
                    script("vajra_tasks.py").to_string_lossy().into_owned(),
                    "check-evidence".into(),
                    path.to_string_lossy().into_owned(),
                ];
                if let Some(h) = head {
                    if !crate::sessions::argv::is_sha(h) {
                        return Err(BridgeError::Invalid(format!("bad head: {h:?}")));
                    }
                    argv.extend(["--head".into(), h.clone()]);
                }
                if let Some(slug) = archived {
                    argv.extend(["--archived".into(), name(slug)?]);
                }
                argv.push("--json".into());
                (self.python.clone(), argv, repo.clone())
            }
            Request::KbSearch { query, k, repo } => {
                if query.trim().is_empty() {
                    return Err(BridgeError::Invalid("empty query".into()));
                }
                (
                    self.python.clone(),
                    vec![
                        "-I".into(),
                        script("vajra_kb.py").to_string_lossy().into_owned(),
                        "search".into(),
                        "--format".into(),
                        "ids".into(),
                        "--k".into(),
                        k.to_string(),
                        "--".into(),
                        query.clone(),
                    ],
                    Some(repo.clone()),
                )
            }
            Request::KbPending { repo, all } => {
                let mut argv = vec!["-I".into(), script("vajra_kb.py").to_string_lossy().into_owned(), "pending".into()];
                if *all {
                    argv.push("--all".into());
                }
                argv.push("--json".into());
                (self.python.clone(), argv, Some(repo.clone()))
            }
            Request::AtmanReview => (script("atman.sh"), vec!["review".into()], None),
            Request::KbExport { cwd } => {
                if !cwd.is_absolute() {
                    return Err(BridgeError::Invalid("export runs in an absolute folder".into()));
                }
                (self.python.clone(), vec!["-I".into(), script("vajra_kb.py").to_string_lossy().into_owned(), "export".into()], Some(cwd.clone()))
            }
            Request::KbShow { id, repo } => {
                // Only a record id (`kb-` and 6 lower hex) ever reaches the script's argv.
                let ok = id.len() == 9 && id.starts_with("kb-") && id[3..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
                if !ok {
                    return Err(BridgeError::Invalid(format!("not a kb record id: {id:?}")));
                }
                (
                    self.python.clone(),
                    vec!["-I".into(), script("vajra_kb.py").to_string_lossy().into_owned(), "show".into(), "--json".into(), id.clone()],
                    Some(repo.clone()),
                )
            }
            Request::Doctor => (script("vajra-doctor.sh"), vec![], None),
            Request::Git { cwd, args } => {
                let sub = args.first().map(String::as_str).unwrap_or("");
                // `cat-file` only as `cat-file -t <rev>:<path>` or `cat-file blob <rev>:<path>`: one object read from
                // git's store, never the working tree, never a filter or textconv (no `--filters`, `--textconv`,
                // `--batch` or any other flag can be added), and replace refs are not followed.
                if sub == "cat-file" {
                    let ok = args.len() == 3
                        && matches!(args[1].as_str(), "-t" | "blob")
                        && !args[2].starts_with('-')
                        && args[2].split_once(':').is_some_and(|(rev, path)| {
                            // A full object id only (sha1 or sha256): no ref names, no `@{...}`, no `:/search`.
                            matches!(rev.len(), 40 | 64) && rev.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) && !path.is_empty()
                        });
                    if !ok {
                        return Err(BridgeError::Invalid("git cat-file is allowed only as -t or blob of one <full commit id>:<path>".into()));
                    }
                    let argv: Vec<String> =
                        ["--no-pager", "--no-replace-objects", "-c", "core.fsmonitor=", "cat-file"].iter().map(|s| s.to_string()).chain(args[1..].iter().cloned()).collect();
                    return Ok((self.git.clone(), argv, Some(cwd.clone())));
                }
                // `worktree` only as `worktree list --porcelain -z`: the one read-only form (US-1.4 import). No other
                // `worktree` verb (add, move, remove, prune, repair, lock) and no other flag.
                if sub == "worktree" {
                    if args.len() != 4 || args[1] != "list" || args[2] != "--porcelain" || args[3] != "-z" {
                        return Err(BridgeError::Invalid("git worktree is allowed only as list --porcelain -z".into()));
                    }
                    let mut argv = gitsafe::prefix();
                    argv.extend(args.iter().cloned());
                    return Ok((self.git.clone(), argv, Some(cwd.clone())));
                }
                if !GIT_READ_ONLY.contains(&sub) {
                    return Err(BridgeError::Invalid(format!("git subcommand not allowed: {sub}")));
                }
                if let Some(bad) = args.iter().find(|a| {
                    GIT_BAD_FLAGS.iter().any(|f| a == f || (f.starts_with("--") && a.starts_with(&format!("{f}="))))
                }) {
                    return Err(BridgeError::Invalid(format!("git flag not allowed: {bad}")));
                }
                // No repo-configured helper ever runs (`gitsafe`): `run` isolates the call from the repo's config, so
                // no filter, driver, hook or signer is defined; these flags are a second line for diff and log.
                let mut argv = gitsafe::prefix();
                argv.push(sub.to_string());
                if sub == "diff" || sub == "log" {
                    argv.extend(["--no-ext-diff".to_string(), "--no-textconv".to_string()]);
                }
                // A submodule is never entered: its own config, hooks and filters are not the core's to run (16.6).
                if sub == "diff" || sub == "status" {
                    argv.push("--ignore-submodules=all".to_string());
                }
                argv.extend(args.iter().skip(1).cloned());
                (self.git.clone(), argv, Some(cwd.clone()))
            }
            _ => unreachable!("plan_record answers every record request"),
        })
    }

    /// How long `req` may run: the bridge's timeout, but never longer than `HOLDS_KEY_TIMEOUT` for the key check.
    pub fn timeout_for(&self, req: &Request) -> Duration {
        match req {
            Request::HoldsKey { .. } => self.timeout.min(HOLDS_KEY_TIMEOUT),
            _ => self.timeout,
        }
    }

    pub fn run(&self, req: &Request) -> Result<Output, BridgeError> {
        let (program, argv, cwd) = self.plan(req)?;
        let stdin = match req {
            Request::VerifyDigest { input } => Some(input.as_slice()),
            Request::HoldsKey { content } => Some(content.0.as_slice()),
            Request::FeaturesDef { features } => Some(features.as_slice()),
            _ => None,
        };
        if let Request::Git { cwd: dir, args } = req {
            // Every git call but `--version` runs with the repo's config files unread (`gitsafe::isolate`), under one
            // deadline for the setup steps and the call.
            let deadline = Instant::now() + self.timeout;
            let iso = if !gitsafe::needs_isolation(args.first().map(String::as_str).unwrap_or("")) {
                None
            } else {
                match gitsafe::isolate(&self.git, dir, self.home.as_deref(), self.git_scratch.as_deref(), deadline) {
                    Ok(i) => Some(i),
                    Err(not_run) => return Ok(not_run),
                }
            };
            let env: Vec<(&str, &Path)> = match &iso {
                Some(i) => i.env(),
                None => gitsafe::base_env(),
            };
            let left = deadline.saturating_duration_since(Instant::now());
            return run_process_env(&program, &argv, cwd.as_deref(), left, self.home.as_deref(), None, &env);
        }
        let grace = req.is_campaign_write().then_some(KILL_GRACE);
        run_process_inner(&program, &argv, cwd.as_deref(), self.timeout_for(req), self.home.as_deref(), stdin, &[], bridge_path(), grace)
    }
}

impl Bridge {
    /// True when the repo's own config (any scope but the user's global one) defines a `clean`, `smudge` or `process`
    /// filter, or when that cannot be determined: `git add` would run that command, and a repo-configured helper must never
    /// run from the desktop (an agent can write the config and the attribute). Filters from the user's own global config are
    /// theirs and are not counted. Fails closed.
    pub fn repo_filters(&self, repo: &Path, timeout: Duration) -> bool {
        self.frozen_config(repo, timeout).is_none()
    }

    /// The repo's whole effective config, read ONCE (includes expanded), or `None` when it defines a filter outside the
    /// user's global config or cannot be read. `tree_id` gives exactly these entries to `git add` through a private git dir
    /// with no config file of its own (#113 review): a filter written into the repo's config after this read is never seen.
    /// Left out: the include directives (already expanded), the keys every command sets itself (`core.fsmonitor`,
    /// `core.hooksPath`), the repository layout ones (`core.worktree`, `core.bare`) and the format ones
    /// (`core.repositoryformatversion`, `extensions.*`, applied by `private_git_dir`).
    fn frozen_config(&self, repo: &Path, timeout: Duration) -> Option<FrozenConfig> {
        if timeout.is_zero() {
            return None;
        }
        let argv: Vec<String> = gitsafe::prefix().into_iter()
            .chain(["-C".to_string(), repo.to_string_lossy().into_owned()])
            .chain(["config", "--list", "--show-scope", "-z"].map(String::from))
            .collect();
        let out = run_process_env(&self.git, &argv, None, timeout, self.home.as_deref(), None, &[]).ok().filter(|o| o.exit() == Some(0) && !o.truncated)?;
        parse_frozen(&out.stdout)
    }

    /// The whole-tree id of `repo`'s working tree (tracked edits and untracked files included, `exclude`d paths, relative to `repo`, left out),
    /// computed the way `vajra-verify-work.sh` records `git.worktreeTree`: HEAD read into a throwaway index, `add -A`, `write-tree`.
    /// No hook runs: `core.hooksPath=/dev/null` on every command (writing the temporary index would otherwise fire a repo's
    /// `post-index-change`, and `-c` outranks a repo-configured `hooksPath`).
    /// The repo's index, working tree and object store are never written: every new object (a blob per modified or untracked
    /// file, then the trees) goes to a temp object dir (`GIT_OBJECT_DIRECTORY`) that is removed afterwards, while the repo's
    /// own objects are read through `GIT_ALTERNATE_OBJECT_DIRECTORIES`. The tree id is the same as if they were written
    /// there. `None` if any step fails, the total `timeout` runs out, or the repo's own config defines an executable filter
    /// (`repo_filters`: `add` would run it). Same git hardening as `Request::Git`.
    pub fn tree_id(&self, repo: &Path, exclude: &[&str]) -> Option<String> {
        self.snapshot(repo, exclude, None).map(|s| s.tree)
    }

    /// `tree_id`'s tree, plus what it leaves out by the ignore rules (bhishma M2 on 7c09e27): `add -A` honours the
    /// `.gitignore` files, the repo's `info/exclude` and the user's excludes file, so ignored files (installed
    /// dependencies, build output, `.env`) are never in the tree. Listed in the same private session, with the same
    /// excludes:
    /// - `ignored`: `ls-files --others --ignored --exclude-standard --directory`, an ignored folder as one entry,
    ///   for the evidence's count and hash;
    /// - `test_like`: the ignored files a test runner's default discovery collects (`TEST_LIKE`), outside the
    ///   folders every runner the repo could use skips (bhishma M2b on 93dc4ab): `node_modules`, a virtualenv with
    ///   its `pyvenv.cfg` when no jest, vitest or mocha config is tracked, and cargo's `target` with its
    ///   `CACHEDIR.TAG` when no pytest or JS runner config is tracked. A Go test file is refused anywhere but under the folders Go skips (`GO_SKIP`). A tracked runner
    ///   config that replaces the defaults (`RUNNER_CONFIGS`) drops every skip.
    ///
    /// `None` as for `tree_id`, and when a listing is cut at `OUTPUT_CAP`: never a partial answer.
    /// `commands`: the approved list, which decides the virtualenv and `target` skips (`runners_of`).
    pub fn worktree_snapshot(&self, repo: &Path, exclude: &[&str], commands: &[String]) -> Option<Snapshot> {
        self.snapshot(repo, exclude, Some(runners_of(commands)))
    }

    fn snapshot(&self, repo: &Path, exclude: &[&str], runners: Option<Runners>) -> Option<Snapshot> {
        let start = Instant::now();
        // The one read of the config this snapshot uses; the steps below never read the repo's config files again.
        let frozen = self.frozen_config(repo, self.timeout)?;
        let dir = std::env::temp_dir().join(format!("vajra-tree-{}-{}", std::process::id(), start.elapsed().as_nanos() ^ rand_tag()));
        private_dir(&dir)?;
        let idx = dir.join("index");
        let objects = dir.join("objects");
        let gitdir = dir.join("git");
        let repo_objects: std::cell::RefCell<Option<PathBuf>> = std::cell::RefCell::new(None);
        // Every step runs from the repository's top level, as verify-work does (`--show-toplevel`): the run's cwd may be a
        // subdirectory, and `add -A -- .` from there would leave dirty files elsewhere at their HEAD content.
        let top: std::cell::RefCell<PathBuf> = std::cell::RefCell::new(repo.to_path_buf());
        let result = (|| {
            let git = |args: &[&str], with_index: bool| -> Option<Output> {
                let left = self.timeout.checked_sub(start.elapsed()).filter(|d| !d.is_zero())?;
                let argv: Vec<String> = gitsafe::prefix().into_iter()
                    .chain(["-C".to_string(), top.borrow().to_string_lossy().into_owned()])
                    .chain(args.iter().map(|a| a.to_string()))
                    .collect();
                let alt = repo_objects.borrow().clone();
                let work = top.borrow().clone();
                // The index steps run on the private git dir: the repo's own config, `info/` and hooks are not read, only
                // the frozen config entries (command scope), with no system or global file either.
                let mut env: Vec<(String, std::ffi::OsString)> = match (with_index, alt.as_deref()) {
                    (true, Some(alt)) => vec![
                        ("GIT_DIR".into(), gitdir.clone().into()),
                        ("GIT_WORK_TREE".into(), work.into()),
                        ("GIT_INDEX_FILE".into(), idx.clone().into()),
                        ("GIT_OBJECT_DIRECTORY".into(), objects.clone().into()),
                        ("GIT_ALTERNATE_OBJECT_DIRECTORIES".into(), alt.into()),
                        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
                        ("GIT_CONFIG_COUNT".into(), frozen.entries.len().to_string().into()),
                    ],
                    (true, None) => return None,
                    _ => vec![],
                };
                if with_index {
                    for (i, (k, v)) in frozen.entries.iter().enumerate() {
                        env.push((format!("GIT_CONFIG_KEY_{i}"), k.into()));
                        env.push((format!("GIT_CONFIG_VALUE_{i}"), v.into()));
                    }
                }
                let env: Vec<(&str, &Path)> = env.iter().map(|(k, v)| (k.as_str(), Path::new(v))).collect();
                run_process_env(&self.git, &argv, None, left, self.home.as_deref(), None, &env).ok().filter(|o| o.exit() == Some(0))
            };
            let root = git(&["rev-parse", "--show-toplevel"], false)?.stdout.trim().to_string();
            *top.borrow_mut() = Path::new(&root).canonicalize().ok().filter(|p| p.is_absolute())?;
            // The repo's object dir as an absolute path (`--git-path` answers relative to the top level for a plain checkout).
            let found = git(&["rev-parse", "--git-path", "objects"], false)?.stdout.trim().to_string();
            let found = if Path::new(&found).is_absolute() { PathBuf::from(found) } else { top.borrow().join(found) };
            *repo_objects.borrow_mut() = Some(found.canonicalize().ok()?);
            private_dir(&objects)?;
            // The repo's ignore and attribute files under its git dir decide which files are added and how, as for
            // verify-work; copied (they name filters but define none: the definitions are the frozen config's).
            let mut info: Vec<(&str, Vec<u8>)> = Vec::new();
            for name in ["exclude", "attributes"] {
                let p = git(&["rev-parse", "--git-path", &format!("info/{name}")], false)?.stdout.trim().to_string();
                let p = if Path::new(&p).is_absolute() { PathBuf::from(p) } else { top.borrow().join(p) };
                // Repo-controlled: read without following a link, blocking on a FIFO or growing without bound; a file
                // that is refused fails the tree closed (the caller then shows `unverified`), never a guess (#134 review).
                if let Some(b) = read_info_file(&p).ok()? {
                    info.push((name, b));
                }
            }
            private_git_dir(&gitdir, &frozen, &info)?;
            if let Some(head) = git(&["rev-parse", "--verify", "-q", "HEAD"], false) {
                let head = head.stdout.trim().to_string();
                git(&["read-tree", &head], true)?;
            }
            let mut add = vec!["add".to_string(), "-A".into(), "--".into(), ".".into()];
            // verify-work excludes its walkthrough base directory only when that directory lies inside the repository (its
            // `case "$BASE_ABS/" in "$TOP"/*`), as a path relative to the top level. The same rule here: an `exclude` entry is an
            // absolute directory or one relative to the run's directory (`repo`), and one outside the repository leaves nothing out.
            // Both exclude the directory LITERALLY (`literal` magic): a base whose name holds `*`, `?` or `[` never leaves out a
            // neighbour it would match as a glob, whose edits would then be missing from both trees (#134 review).
            let top_dir = top.borrow().clone();
            let excluded: Vec<String> = exclude
                .iter()
                .filter_map(|d| {
                    let abs = if Path::new(d).is_absolute() { PathBuf::from(d) } else { repo.join(d) };
                    let abs = abs.canonicalize().unwrap_or(abs);
                    abs.strip_prefix(&top_dir).ok().filter(|r| !r.as_os_str().is_empty()).map(|r| format!(":(exclude,literal){}", r.display()))
                })
                .collect();
            add.extend(excluded.iter().cloned());
            let add: Vec<&str> = add.iter().map(String::as_str).collect();
            #[cfg(test)]
            BEFORE_ADD.with(|h| if let Some(f) = h.borrow().as_ref() { f() });
            git(&add, true)?;
            let tree = git(&["write-tree"], true)?.stdout.trim().to_string();
            if tree.len() < 40 {
                return None;
            }
            let Some(runners) = runners else {
                return Some(Snapshot { tree, ..Snapshot::default() });
            };
            let names = |o: Output| -> Vec<String> { o.stdout_raw.split(|b| *b == 0).filter(|n| !n.is_empty()).map(|n| String::from_utf8_lossy(n).into_owned()).collect() };
            // The runner configs as this tree has them: listed from the session's index and read from its blobs, so
            // they are the very files the tree compare binds. More than `MAX_CONFIGS` drops every skip (fail safe).
            let rules = (|| -> Option<SkipRules> {
                let mut r = SkipRules::default();
                let mut seen = 0usize;
                for (i, (globs, keys, collect)) in RUNNER_CONFIGS.iter().enumerate() {
                    let mut a: Vec<String> = ["ls-files", "-z", "--cached", "--"].map(String::from).to_vec();
                    a.extend(globs.iter().map(|g| format!(":(glob){g}")));
                    let files = names(git(&a.iter().map(String::as_str).collect::<Vec<_>>(), true)?);
                    seen += files.len();
                    if seen > MAX_CONFIGS {
                        return Some(SkipRules::NONE);
                    }
                    for f in files {
                        let body = git(&["cat-file", "blob", &format!(":{f}")], true)?.stdout_raw;
                        let text = String::from_utf8_lossy(&body);
                        let base = Path::new(&f).file_name().and_then(|n| n.to_str()).unwrap_or_default();
                        // Whether this file configures a runner at all: a pyproject.toml, setup.cfg or tox.ini only
                        // when it mentions pytest, a package.json only when it mentions a JS runner.
                        let runner = match base {
                            "pyproject.toml" | "setup.cfg" | "tox.ini" => text.contains("pytest"),
                            "package.json" => ["\"jest\"", "\"vitest\"", "\"mocha\""].iter().any(|k| text.contains(k)),
                            _ => true,
                        };
                        let py = i == 0;
                        if py {
                            r.py_config |= runner;
                            if runner {
                                r.py_text.push_str(&text);
                                r.py_text.push('\n');
                            }
                        } else {
                            r.js_config |= runner;
                        }
                        if keys.split('|').any(|k| text.contains(k)) {
                            r.overridden = true;
                        }
                        // Matched as plain text anywhere in the file, so a key in a comment counts too: refusing more
                        // is the safe side.
                        if collect.split('|').any(|k| text.contains(k)) {
                            if py {
                                r.py_custom = true;
                            } else {
                                r.js_custom = true;
                            }
                        }
                    }
                }
                Some(r)
            })();
            let mut list: Vec<String> = ["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory", "--", "."].map(String::from).to_vec();
            list.extend(excluded.iter().cloned());
            let listed = git(&list.iter().map(String::as_str).collect::<Vec<_>>(), true)?;
            let ignored_sha256 = crate::control::sha256::hex_digest(&listed.stdout_raw);
            let ignored = names(listed);
            // A config that can't be read drops every skip: refusing more is the safe side.
            let rules = rules.unwrap_or(SkipRules::NONE);
            // bhishma M2b on 93dc4ab: a folder is left out only where every runner the repo could use skips it.
            // - Go (`go test ./...`) skips only dot, underscore, testdata and vendor folders: its own listing.
            // - The others: `node_modules` (jest, vitest, pytest); a folder holding `pyvenv.cfg` (pytest's own
            //   virtualenv test) when no jest, vitest or mocha config is tracked (they don't skip virtualenvs); and a
            //   `target` holding cargo's `CACHEDIR.TAG` when no runner config but cargo's is tracked.
            // - None at all when a tracked runner config replaces the runners' defaults.
            let mut skip: Vec<String> = Vec::new();
            if !rules.overridden {
                skip.push(":(exclude,glob)**/node_modules/**".into());
                for entry in ignored.iter().filter_map(|e| e.strip_suffix('/')) {
                    let d = top_dir.join(entry);
                    let has = |f: &str| std::fs::symlink_metadata(d.join(f)).is_ok_and(|m| m.is_file());
                    let name = Path::new(entry).file_name().and_then(|n| n.to_str()).unwrap_or_default();
                    // bhishma M1 on cd9525a: decided by the runners the approved commands could start (pytest, jest
                    // and the rest run with no config at all, and the marker files can be planted), never by a
                    // config alone. A command Vajra can't place keeps both folders in.
                    // Codex P1 on #256: nor when pytest is told to collect there, by a flag, a path into the folder
                    // or a tracked config that names it.
                    let named = runners.py_paths.iter().any(|p| p == name || p.starts_with(&format!("{name}/")) || p == entry || p.starts_with(&format!("{entry}/")));
                    let configured = rules.py_text.contains("collect-in-virtualenv") || (!name.is_empty() && rules.py_text.contains(name));
                    let venv = has("pyvenv.cfg") && !runners.js && !runners.unknown && !rules.js_config && !runners.py_open && !named && !configured;
                    let cargo = name == "target" && has("CACHEDIR.TAG") && !runners.python && !runners.js && !runners.unknown && !rules.py_config && !rules.js_config;
                    if venv || cargo {
                        skip.push(format!(":(exclude,literal){entry}"));
                    }
                }
            }
            let listing = |globs: &[String], extra: &[String]| -> Option<Vec<String>> {
                let mut a: Vec<String> = ["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--"].map(String::from).to_vec();
                a.extend(globs.iter().cloned());
                a.extend(extra.iter().cloned());
                a.extend(excluded.iter().cloned());
                Some(names(git(&a.iter().map(String::as_str).collect::<Vec<_>>(), true)?))
            };
            // A config that names its own test files makes every source file of that language collectable (codex P1
            // on #256): every ignored one outside `node_modules` is listed, with the folder skips above.
            let mut custom_skip = vec![":(exclude,glob)**/node_modules/**".to_string()];
            custom_skip.extend(skip.iter().filter(|s| !s.contains("node_modules")).cloned());
            let mut custom: Vec<&str> = Vec::new();
            if rules.py_custom {
                custom.extend(PY_SOURCES);
            }
            if rules.js_custom {
                custom.extend(JS_SOURCES);
            }
            let others: Vec<String> = TEST_LIKE.iter().map(|g| format!(":(glob){g}")).collect();
            let mut test_like = listing(&others, &skip)?.into_iter().filter(|p| !p.ends_with("_test.go")).collect::<Vec<_>>();
            let go_skip: Vec<String> = GO_SKIP.iter().map(|g| format!(":(exclude,glob){g}")).collect();
            test_like.extend(listing(&[":(glob)**/*_test.go".to_string()], &go_skip)?);
            if !custom.is_empty() {
                let sources: Vec<String> = custom.iter().map(|g| format!(":(glob){g}")).collect();
                test_like.extend(listing(&sources, &custom_skip)?);
            }
            test_like.sort();
            test_like.dedup();
            Some(Snapshot { tree, ignored, ignored_sha256, test_like })
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    /// The tree of commit `commit`, read from the git dir `git_dir` alone (bhishma M3 on 7c09e27): `GIT_DIR` set, so
    /// no `.git` file or folder is looked up; replace objects off, so `refs/replace` can't swap the commit; and the
    /// raw object's own hash must be `commit`, so whatever git's object lookup did, the bytes are that commit's.
    /// `None` when any of it fails.
    pub fn commit_tree(&self, git_dir: &Path, commit: &str) -> Option<String> {
        if !(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) {
            return None;
        }
        let raw = self.pinned_git(git_dir, &["cat-file", "commit", commit], None)?.stdout_raw;
        let hashed = self.pinned_git(git_dir, &["hash-object", "-t", "commit", "--no-filters", "--stdin"], Some(&raw))?;
        if hashed.stdout.trim() != commit {
            return None;
        }
        let first = raw.split(|b| *b == b'\n').next()?;
        let tree = std::str::from_utf8(first.strip_prefix(b"tree ")?).ok()?;
        (tree.len() == 40 && tree.bytes().all(|b| b.is_ascii_hexdigit())).then(|| tree.to_string())
    }

    /// Whether `tree` (a tree id from `commit_tree`) has an entry at `rel`, read the same pinned way. `None` when git
    /// can't answer.
    pub fn tree_has(&self, git_dir: &Path, tree: &str, rel: &str) -> Option<bool> {
        let o = self.pinned_git(git_dir, &["ls-tree", "-z", "--name-only", tree, "--", rel], None)?;
        Some(!o.stdout_raw.is_empty())
    }

    /// The submodule entries (mode 160000, gitlinks) anywhere in `tree`, read the same pinned way. `None` when git can't
    /// answer. The tree records only a submodule's commit, so nothing inside its folder can be compared.
    pub fn gitlinks(&self, git_dir: &Path, tree: &str) -> Option<Vec<String>> {
        let o = self.pinned_git(git_dir, &["ls-tree", "-r", "-z", "--full-tree", tree], None)?;
        let mut links = Vec::new();
        for rec in o.stdout_raw.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let tab = rec.iter().position(|b| *b == b'\t')?;
            if rec.starts_with(b"160000 ") {
                links.push(String::from_utf8_lossy(&rec[tab + 1..]).into_owned());
            }
        }
        Some(links)
    }

    /// Git on `git_dir` alone, with replace objects off and no fsmonitor or hook; exit 0 only.
    fn pinned_git(&self, git_dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Option<Output> {
        let argv: Vec<String> = gitsafe::prefix().into_iter().chain(["--no-replace-objects"].iter().chain(args).map(|a| a.to_string())).collect();
        let env = [("GIT_DIR", git_dir), ("GIT_NO_REPLACE_OBJECTS", Path::new("1")), ("GIT_CONFIG_GLOBAL", Path::new("/dev/null"))];
        run_process_env(&self.git, &argv, Some(git_dir), self.timeout, self.home.as_deref(), stdin, &env).ok().filter(|o| o.exit() == Some(0))
    }
}

/// `Bridge::worktree_snapshot`'s answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub tree: String,
    /// The ignored entries, an ignored folder as one entry ending in `/`.
    pub ignored: Vec<String>,
    /// sha256 of that listing's exact bytes (NUL-separated, git's order).
    pub ignored_sha256: String,
    /// Ignored files a test runner would collect by default.
    pub test_like: Vec<String>,
}

/// Names test runners collect by default: pytest (`conftest.py`, `test_*.py`, `*_test.py`), Go (`*_test.go`), jest,
/// vitest and mocha (`*.test.*`, `*.spec.*`, `__tests__`), and anything in a test folder (cargo's `tests/`, the
/// common `test/` and `spec/`).
pub const TEST_LIKE: [&str; 10] =
    ["**/conftest.py", "**/test_*.py", "**/*_test.py", "**/*_test.go", "**/*.test.*", "**/*.spec.*", "**/__tests__/**", "**/tests/**", "**/test/**", "**/spec/**"];

/// The most tracked runner config files read; past it no folder is left out of the test-like check.
const MAX_CONFIGS: usize = 200;

/// The folders `go test ./...` itself skips: names starting with a dot or an underscore, `testdata` and `vendor`.
pub const GO_SKIP: [&str; 4] = ["**/.*/**", "**/_*/**", "**/testdata/**", "**/vendor/**"];

/// Which test runners the approved commands could start (bhishma M1 on cd9525a).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Runners {
    /// pytest itself: `pytest`, `py.test` or `python -m pytest`.
    pub python: bool,
    /// A pytest command has an argument that could make it collect inside a virtualenv (codex P1 on #256): any flag
    /// but the harmless ones in `PY_SAFE_FLAGS` (so `--collect-in-virtualenv`, `-c`, `--rootdir`, `-p` and the rest),
    /// or a path that is absolute, climbs with `..` or has a glob. Drops every virtualenv skip.
    pub py_open: bool,
    /// The relative paths pytest commands name (a test id's `::` part dropped): a virtualenv one of them is in, or
    /// is, isn't skipped.
    pub py_paths: Vec<String>,
    /// jest, vitest or mocha itself.
    pub js: bool,
    /// Anything else that isn't a known non-runner. A launcher (tox, nox, uv, poetry, npm, npx, pnpm, yarn, bun), a
    /// package script, `make`, a shell or a script runs whatever its config says, so it could start either runner.
    pub unknown: bool,
}

const PY_RUNNERS: [&str; 2] = ["pytest", "py.test"];
/// pytest flags that change only output or when it stops, never what it collects. `-k` and `-m` take an expression
/// as the next word.
const PY_SAFE_FLAGS: [&str; 20] = [
    "-q", "-qq", "-v", "-vv", "-vvv", "-x", "-s", "-l", "-ra", "-rA", "-rf", "-rs", "-rN", "--no-header", "--strict-markers", "--exitfirst",
    "--quiet", "--verbose", "-k", "-m",
];
/// pytest `--name=value` flags that are as harmless as `PY_SAFE_FLAGS`.
const PY_SAFE_VALUED: [&str; 4] = ["--tb=", "--color=", "--maxfail=", "--durations="];

/// Places one pytest command's arguments into `r` (codex P1 on #256): anything not known harmless opens the
/// virtualenvs.
fn pytest_args(r: &mut Runners, args: &[&str]) {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if *a == "-k" || *a == "-m" {
            it.next();
        } else if a.starts_with('-') {
            if !PY_SAFE_FLAGS.contains(a) && !PY_SAFE_VALUED.iter().any(|p| a.starts_with(p)) {
                r.py_open = true;
            }
        } else {
            let path = a.split("::").next().unwrap_or(a).trim_start_matches("./").trim_end_matches('/');
            if path.starts_with('/') || path.split('/').any(|s| s == "..") || path.contains(['*', '?', '[', '{', '~', '\'', '"', '\\']) {
                r.py_open = true;
            } else if !path.is_empty() && path != "." {
                r.py_paths.push(path.to_string());
            }
        }
    }
}
const JS_RUNNERS: [&str; 3] = ["jest", "vitest", "mocha"];
/// Commands that start no Python or JS test runner: the Rust and Go toolchains and plain file tools. Not `make` or
/// `git`, which run whatever a Makefile or an alias says.
const OTHER_TOOLS: [&str; 14] = ["cargo", "rustc", "go", "true", "false", "test", "echo", "grep", "ls", "cat", "diff", "cmp", "wc", "rg"];

/// What `commands` could start, word by word: each command is split on shell separators, and each part's first word
/// (after `env` and `VAR=value` settings, and with any folder stripped) is placed. `python` and `python3` are placed
/// by what they run: `-m pytest` is pytest; any other script, `-c` or `-m` could be anything. A `$` could expand to
/// anything. When in doubt, `unknown`.
pub fn runners_of(commands: &[String]) -> Runners {
    let mut r = Runners::default();
    for c in commands {
        for part in c.split(['&', '|', ';', '\n', '(', ')', '`']).map(str::trim).filter(|p| !p.is_empty()) {
            if part.contains('$') {
                r.unknown = true;
            }
            // A variable set before the program reaches it (the runner clears the rest of the environment), and
            // PYTEST_ADDOPTS or PYTEST_PLUGINS can do whatever a flag can (codex on #256): noted, and any one before
            // pytest opens the virtualenvs.
            let mut assigned = false;
            let mut words = part.split_whitespace().skip_while(|w| {
                let lead = *w == "env" || w.contains('=');
                assigned |= lead && *w != "env";
                lead
            });
            let Some(first) = words.next() else { continue };
            let prog = first.rsplit('/').next().unwrap_or(first);
            let rest: Vec<&str> = words.collect();
            if PY_RUNNERS.contains(&prog) {
                r.python = true;
                r.py_open |= assigned;
                pytest_args(&mut r, &rest);
            } else if JS_RUNNERS.contains(&prog) {
                r.js = true;
            } else if prog.starts_with("python") {
                match rest.as_slice() {
                    ["-m", "pytest" | "py.test", args @ ..] => {
                        r.python = true;
                        r.py_open |= assigned;
                        pytest_args(&mut r, args);
                    }
                    _ => r.unknown = true,
                }
            } else if !OTHER_TOOLS.contains(&prog) {
                r.unknown = true;
            }
        }
    }
    r
}

/// What the tracked runner configs say, for `worktree_snapshot`'s test-like check (bhishma M2b on 93dc4ab).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkipRules {
    /// The tracked pytest configs' text, joined (each capped by the read): a virtualenv whose name is in it (a
    /// `testpaths` or `addopts` entry) isn't skipped, nor any when it says `collect-in-virtualenv` (codex P1 on #256).
    pub py_text: String,
    /// A tracked config replaces a runner's default skips (pytest `norecursedirs`; jest `testPathIgnorePatterns`,
    /// `roots`, `testMatch` or `testRegex`; vitest `exclude`; mocha `spec`): no folder is left out.
    pub overridden: bool,
    /// A pytest config is tracked: pytest doesn't skip `target`.
    pub py_config: bool,
    /// A jest, vitest or mocha config is tracked: they skip neither `target` nor a virtualenv.
    pub js_config: bool,
    /// A tracked pytest config names its own test files (`python_files`) or files to run (`addopts`): any Python file
    /// could be collected, so every ignored one outside `node_modules` is test-like (codex P1 on #256).
    pub py_custom: bool,
    /// A tracked jest, vitest or mocha config names its own test files (`testMatch`, `testRegex`, `include`, `spec`):
    /// every ignored JS or TS source outside `node_modules` is test-like.
    pub js_custom: bool,
}

impl SkipRules {
    const NONE: SkipRules = SkipRules { py_text: String::new(), overridden: true, py_config: true, js_config: true, py_custom: true, js_custom: true };
}

/// The tracked config files each runner reads; the keys in them that replace its default skips; and the keys that
/// replace or add to the names it collects (codex P1 on #256, bhishma M2 on cd9525a), or name files to run outright
/// (pytest `addopts`).
pub const RUNNER_CONFIGS: [(&[&str], &str, &str); 5] = [
    (&["**/pytest.ini", "**/pyproject.toml", "**/setup.cfg", "**/tox.ini"], "norecursedirs", "python_files|addopts"),
    (&["**/jest.config.*"], "testPathIgnorePatterns|roots|testMatch|testRegex", "testMatch|testRegex"),
    (&["**/package.json"], "testPathIgnorePatterns|\"roots\"|testMatch|testRegex|\"spec\"", "testMatch|testRegex|\"spec\""),
    (&["**/vitest.config.*", "**/vite.config.*", "**/vitest.workspace.*"], "exclude", "include"),
    (&["**/.mocharc*"], "spec", "spec"),
];

/// Every Python file: what pytest could collect once a tracked config names its own test files.
const PY_SOURCES: [&str; 1] = ["**/*.py"];
/// Every JS and TS source: what jest, vitest or mocha could collect once a tracked config names its own test files.
const JS_SOURCES: [&str; 8] = ["**/*.js", "**/*.jsx", "**/*.mjs", "**/*.cjs", "**/*.ts", "**/*.tsx", "**/*.mts", "**/*.cts"];

/// A repo config as read once by `frozen_config`: the entries `git add` gets, and the repository format.
#[derive(Debug, Default)]
struct FrozenConfig {
    entries: Vec<(String, String)>,
    /// `extensions.objectformat` (`sha1` or `sha256`), when the repo sets it.
    object_format: Option<String>,
}

/// Parse `git config --list --show-scope -z` (`scope NUL key LF value NUL`, or `scope NUL key NUL` for a key with no
/// value). `None` on a filter command outside the global scope, an object format this code does not know, or bad output.
fn parse_frozen(out: &str) -> Option<FrozenConfig> {
    let mut f = FrozenConfig::default();
    let mut parts = out.split('\0');
    while let Some(scope) = parts.next() {
        if scope.is_empty() {
            // The final NUL leaves one empty piece; anything after it is bad output.
            return parts.next().is_none().then_some(f);
        }
        let item = parts.next()?;
        let (key, value) = match item.split_once('\n') {
            Some((k, v)) => (k, v),
            None => (item, "true"),
        };
        let lower = key.to_ascii_lowercase();
        let (section, rest) = lower.split_once('.')?;
        let name = rest.rsplit('.').next()?;
        if section == "filter" && matches!(name, "clean" | "smudge" | "process") && scope != "global" {
            return None;
        }
        match (section, rest) {
            ("include" | "includeif", _) => continue,
            ("core", "fsmonitor" | "hookspath" | "worktree" | "bare" | "repositoryformatversion") => continue,
            ("extensions", "objectformat") => {
                let v = value.to_ascii_lowercase();
                if v != "sha1" && v != "sha256" {
                    return None;
                }
                f.object_format = Some(v);
                continue;
            }
            ("extensions", _) => continue,
            _ => {}
        }
        f.entries.push((key.to_string(), value.to_string()));
    }
    Some(f)
}

/// A git dir of the app's own under the snapshot's temp dir (mode 0700): `HEAD`, `refs/`, an `objects/` placeholder
/// (`GIT_OBJECT_DIRECTORY` is the real one), `info/` with the copied files, and a config file holding only the
/// repository format. No hooks dir.
fn private_git_dir(gitdir: &Path, frozen: &FrozenConfig, info: &[(&str, Vec<u8>)]) -> Option<()> {
    private_dir(gitdir)?;
    for d in ["refs", "objects", "info"] {
        private_dir(&gitdir.join(d))?;
    }
    std::fs::write(gitdir.join("HEAD"), b"ref: refs/heads/vajra-tree\n").ok()?;
    let config = match &frozen.object_format {
        Some(fmt) => format!("[core]\n\trepositoryformatversion = 1\n[extensions]\n\tobjectformat = {fmt}\n"),
        None => "[core]\n\trepositoryformatversion = 0\n".to_string(),
    };
    std::fs::write(gitdir.join("config"), config).ok()?;
    for (name, bytes) in info {
        std::fs::write(gitdir.join("info").join(name), bytes).ok()?;
    }
    Some(())
}

#[cfg(test)]
thread_local! {
    /// Tests: run between the config check and `git add` in `tree_id` (a worker rewriting the config in that window).
    pub(crate) static BEFORE_ADD: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

/// The most of a repository's `info/exclude` or `info/attributes` that `tree_id` reads; a larger one is refused.
const INFO_FILE_MAX: u64 = 1 << 20;

/// A repository's info file, read so that the repository cannot block or grow this process through it: opened read-only
/// with `O_NOFOLLOW | O_NONBLOCK` (never through a symbolic link at the last component, never waiting on a FIFO), the
/// OPENED handle must be a regular file, and at most `INFO_FILE_MAX` bytes are read. `Ok(None)`: there is no such file.
/// `Err`: refused (a link, a FIFO or device, too large, unreadable).
fn read_info_file(p: &Path) -> Result<Option<Vec<u8>>, ()> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if !f.metadata().map_err(|_| ())?.is_file() {
        return Err(());
    }
    let mut b = Vec::new();
    f.take(INFO_FILE_MAX + 1).read_to_end(&mut b).map_err(|_| ())?;
    if b.len() as u64 > INFO_FILE_MAX {
        return Err(());
    }
    Ok(Some(b))
}

/// Create `path` readable by its owner alone (mode 0700, before any object is written into it): `git add` stores the
/// repository's modified and untracked file contents there, and the umask alone would leave it open to other local users.
fn private_dir(path: &Path) -> Option<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path).ok()
}

fn rand_tag() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

/// Slugs and task ids: `[A-Za-z0-9][A-Za-z0-9._-]*`, so never an option.
fn name(s: &str) -> Result<String, BridgeError> {
    let ok = s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && s.len() <= 128;
    if ok { Ok(s.to_string()) } else { Err(BridgeError::Invalid(format!("bad name: {s:?}"))) }
}

/// The fixed PATH every bridged program runs with (NFR-SEC-2). `vajra-campaign.sh` holds the HMAC key and calls
/// `openssl`, `jq`, `awk`, `tr` and `mktemp` by bare name, and a same-uid worker can write user dirs such as
/// `~/.local/bin`, so a bridged program never sees a user dir ahead of these. Never the resolved login-shell PATH.
pub const BASE_PATH: [&str; 6] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin", "/opt/homebrew/bin", "/usr/local/bin"];

/// `BASE_PATH` as one PATH value: what every `Request` runs with.
pub fn bridge_path() -> std::ffi::OsString {
    BASE_PATH.join(":").into()
}

/// The claude version check's PATH: the user's resolved dirs in their own order, which is the order the PTY sessions and
/// the Lead give `claude` (`userpath::joined`), so an npm `claude`'s `#!/usr/bin/env node` picks the same `node` here
/// as at run time; then any system dir they lack. Relative entries are dropped (never the cwd). Keyless only: it is
/// never used for a script that holds or is given the HMAC key.
pub fn probe_path(user: &[PathBuf]) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in user.iter().cloned().chain(BASE_PATH.map(PathBuf::from)) {
        if d.is_absolute() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    std::env::join_paths(&dirs).unwrap_or_else(|_| bridge_path())
}

fn scrubbed_env(cmd: &mut Command, home: Option<&Path>, path: std::ffi::OsString) {
    cmd.env_clear();
    cmd.env("PATH", path);
    cmd.env("LC_ALL", "C.UTF-8");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_CONFIG_NOSYSTEM", "1");
    if let Some(home) = home.map(|h| h.as_os_str().to_owned()).or_else(|| std::env::var_os("HOME")) {
        cmd.env("HOME", home);
    }
}

/// Read `r` fully, keeping at most `cap` bytes and draining the rest so the
/// child never blocks on a full pipe.
fn read_capped(mut r: impl Read, cap: usize) -> (Vec<u8>, bool) {
    let (mut kept, mut over) = (Vec::new(), false);
    let mut buf = [0u8; 8192];
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return (kept, true),
        };
        let room = cap.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
        over |= n > room;
    }
    (kept, over)
}

fn kill_group(pid: u32) {
    // SAFETY: killpg on a pgid this process created; failure (ESRCH) is fine.
    unsafe { libc::killpg(pid as i32, libc::SIGKILL) };
}

pub fn run_process(
    program: &Path,
    argv: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<Output, BridgeError> {
    run_process_with_home(program, argv, cwd, timeout, None)
}

pub fn run_process_with_home(
    program: &Path,
    argv: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
    home: Option<&Path>,
) -> Result<Output, BridgeError> {
    run_process_full(program, argv, cwd, timeout, home, None)
}

/// As `run_process_with_home`, optionally feeding `stdin` (written on its own thread so a child that stops reading
/// can never block the caller; the pipe is closed when the bytes are written).
pub fn run_process_full(
    program: &Path,
    argv: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
    home: Option<&Path>,
    stdin: Option<&[u8]>,
) -> Result<Output, BridgeError> {
    run_process_env(program, argv, cwd, timeout, home, stdin, &[])
}

/// As `run_process_full`, with extra environment variables on top of the scrubbed environment.
#[allow(clippy::too_many_arguments)]
pub fn run_process_env(
    program: &Path,
    argv: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
    home: Option<&Path>,
    stdin: Option<&[u8]>,
    env: &[(&str, &Path)],
) -> Result<Output, BridgeError> {
    // The fixed system PATH only: every `Request` (the key-holding campaign script among them) runs through here.
    run_process_inner(program, argv, cwd, timeout, home, stdin, env, bridge_path(), None)
}

/// As `run_process`, on `probe_path(path)`: the user's dirs in their runtime order, then the system dirs. For the
/// claude version check only (an npm `claude` must find the same `node` it runs with); never for a script that holds
/// or is given the HMAC key.
pub fn run_process_on_path(
    program: &Path,
    argv: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
    path: &[PathBuf],
) -> Result<Output, BridgeError> {
    run_process_inner(program, argv, cwd, timeout, None, None, &[], probe_path(path), None)
}

/// `grace`: on timeout, SIGTERM the group and wait this long before the SIGKILL (a campaign write's lock trap).
#[allow(clippy::too_many_arguments)]
fn run_process_inner(
    program: &Path,
    argv: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
    home: Option<&Path>,
    stdin: Option<&[u8]>,
    env: &[(&str, &Path)],
    path: std::ffi::OsString,
    grace: Option<Duration>,
) -> Result<Output, BridgeError> {
    let mut cmd = Command::new(program);
    cmd.args(argv).stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    scrubbed_env(&mut cmd, home, path);
    for (k, v) in env {
        cmd.env(k, v);
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    run_built(cmd, stdin, timeout, grace)
}

/// Run `program` with exactly `env` (nothing inherited), the same timeout, output cap and group kill as every other
/// run. For the setup helpers (ADR-17 17b), whose env is the Setup profile: tool dirs, the base PATH and the proxy and
/// CA variables, never a key.
pub fn run_process_exact(program: &Path, argv: &[std::ffi::OsString], cwd: &Path, timeout: Duration, env: &[(&str, std::ffi::OsString)]) -> Result<Output, BridgeError> {
    let mut cmd = Command::new(program);
    cmd.args(argv).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.env_clear();
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.current_dir(cwd);
    run_built(cmd, None, timeout, None)
}

/// Spawn a built command in its own process group, feed `stdin`, keep at most `OUTPUT_CAP` of each stream, and kill the
/// group at `timeout` (after a SIGTERM and `grace` first, when given).
fn run_built(mut cmd: Command, stdin: Option<&[u8]>, timeout: Duration, grace: Option<Duration>) -> Result<Output, BridgeError> {
    cmd.process_group(0);
    let mut child = crate::spawnlock::spawn(&mut cmd).map_err(BridgeError::Spawn)?;
    let pid = child.id();
    let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let bytes = bytes.to_vec();
        thread::spawn(move || {
            use std::io::Write;
            let _ = pipe.write_all(&bytes); // a child that exits early closes the pipe; that is not an error here
        });
    }
    let t_out = thread::spawn(move || read_capped(out, OUTPUT_CAP));
    let t_err = thread::spawn(move || read_capped(err, OUTPUT_CAP));

    let start = Instant::now();
    let (mut code, mut timed_out) = (None, false);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                code = status.code();
                break;
            }
            Ok(None) if start.elapsed() >= timeout => {
                timed_out = true;
                if let Some(g) = grace {
                    // SAFETY: killpg on a pgid this process created; failure (ESRCH) is fine.
                    unsafe { libc::killpg(pid as i32, libc::SIGTERM) };
                    let t = Instant::now();
                    while t.elapsed() < g && matches!(child.try_wait(), Ok(None)) {
                        thread::sleep(Duration::from_millis(10));
                    }
                }
                break;
            }
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(_) => break,
        }
    }
    // Kill leftovers (and on timeout the child itself) so the pipes close.
    kill_group(pid);
    let _ = child.wait();
    let (so, to) = t_out.join().unwrap_or_else(|_| (Vec::new(), true));
    let (se, te) = t_err.join().unwrap_or_else(|_| (Vec::new(), true));
    Ok(Output {
        code,
        stdout: String::from_utf8_lossy(&so).into_owned(),
        stdout_raw: so,
        stderr: String::from_utf8_lossy(&se).into_owned(),
        truncated: to || te,
        timed_out,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KbHit {
    pub id: String,
    pub kind: String,
    pub title: String,
}

/// One line of `vajra_kb.py search --format ids`, matching design 4.1:
/// `^kb-[0-9a-f]{6}\s+(decision|fact|lesson|delivery|pitfall)\s+\S.*$`.
pub fn parse_kb_line(line: &str) -> Option<KbHit> {
    let hex = line.strip_prefix("kb-")?.get(..6)?;
    if !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let rest = &line[9..];
    let after_id = rest.trim_start();
    if after_id.len() == rest.len() {
        return None; // \s+ needs at least one space
    }
    let kind_end = after_id.find(char::is_whitespace)?;
    let kind = &after_id[..kind_end];
    if !["decision", "fact", "lesson", "delivery", "pitfall"].contains(&kind) {
        return None;
    }
    let title = after_id[kind_end..].trim_start();
    if title.is_empty() {
        return None;
    }
    Some(KbHit { id: format!("kb-{hex}"), kind: kind.to_string(), title: title.to_string() })
}

/// Hits from search output. Non-matching lines are dropped; empty output
/// means "no results".
pub fn parse_kb_hits(stdout: &str) -> Vec<KbHit> {
    stdout.lines().filter_map(parse_kb_line).collect()
}

#[cfg(test)]
mod pipe_capture_tests {
    use super::read_capped;
    use std::io::{self, Read};

    struct BrokenPipe;

    impl Read for BrokenPipe {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn a_read_failure_marks_retained_output_incomplete() {
        let bytes = b"PASS guard fails closed\n";
        let (output, incomplete) = read_capped(bytes.as_slice().chain(BrokenPipe), 1024);
        assert_eq!(output, bytes);
        assert!(incomplete);
    }
}

#[cfg(test)]
mod private_dir_tests {
    use super::private_dir;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_private_dir_is_owner_only_even_under_an_open_umask() {
        let base = std::env::temp_dir().join(format!("vajra-private-dir-{}", std::process::id()));
        // SAFETY: umask only changes this process's creation mask; restored right after the directory exists.
        let old = unsafe { libc::umask(0) };
        let made = private_dir(&base);
        unsafe { libc::umask(old) };
        assert!(made.is_some());
        let mode = std::fs::metadata(&base).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir(&base);
        assert_eq!(mode, 0o700, "a directory that holds repository contents must not be readable by other users");
        // A plain create_dir under the same umask would have left it open: that is what this guards.
    }
}

#[cfg(test)]
mod frozen_config_tests {
    use super::parse_frozen;

    #[test]
    fn a_filter_outside_the_global_scope_refuses_and_a_global_one_is_kept() {
        assert!(parse_frozen("local\0filter.evil.clean\ncat\0").is_none());
        assert!(parse_frozen("worktree\0filter.evil.process\nx\0").is_none());
        assert!(parse_frozen("command\0FILTER.Evil.Smudge\nx\0").is_none(), "keys compare without case");
        assert!(parse_frozen("unknown\0filter.evil.clean\nx\0").is_none(), "a scope git cannot name is not the user's");
        let f = parse_frozen("global\0filter.lfs.clean\ngit-lfs clean -- %f\0").unwrap();
        assert_eq!(f.entries, vec![("filter.lfs.clean".to_string(), "git-lfs clean -- %f".to_string())]);
    }

    #[test]
    fn includes_layout_and_forced_keys_are_left_out_and_formats_are_checked() {
        let f = parse_frozen(
            "local\0include.path\n/tmp/x\0local\0includeif.gitdir:/x.path\n/y\0local\0core.hookspath\n/h\0local\0core.fsmonitor\n/m\0\
             local\0core.worktree\n/w\0local\0core.bare\nfalse\0local\0core.repositoryformatversion\n1\0local\0extensions.worktreeconfig\ntrue\0\
             local\0extensions.objectformat\nsha256\0local\0core.autocrlf\ninput\0local\0x.flag\0",
        )
        .unwrap();
        assert_eq!(f.object_format.as_deref(), Some("sha256"));
        assert_eq!(f.entries, vec![("core.autocrlf".to_string(), "input".to_string()), ("x.flag".to_string(), "true".to_string())]);
        assert!(parse_frozen("local\0extensions.objectformat\nmd5\0").is_none());
        assert!(parse_frozen("local\0core.autocrlf\ninput\0trailing").is_none(), "output not ending in NUL is refused");
        assert!(parse_frozen("").unwrap().entries.is_empty());
    }
}

#[cfg(test)]
mod runners_tests {
    use super::{runners_of, Runners};

    fn of(commands: &[&str]) -> Runners {
        runners_of(&commands.iter().map(|c| c.to_string()).collect::<Vec<_>>())
    }

    fn is(r: Runners, python: bool, js: bool, unknown: bool) -> bool {
        r.python == python && r.js == js && r.unknown == unknown
    }

    #[test]
    fn runners_are_placed_from_the_approved_commands_and_anything_unplaced_is_unknown() {
        // bhishma M1 on cd9525a.
        assert!(is(of(&["cargo build", "cargo test --workspace", "go test ./..."]), false, false, false));
        assert!(is(of(&["pytest -q", "/usr/bin/py.test", "python3 -m pytest", "env CI=1 python -m pytest"]), true, false, false));
        assert!(is(of(&["jest --ci", "node_modules/.bin/vitest run", "FORCE_COLOR=0 mocha"]), false, true, false));
        assert!(is(of(&["cargo test && pytest", "cargo test; npx jest"]), true, false, true), "npx is a launcher");
        assert!(is(of(&["cargo test | jest"]), false, true, false), "every part of a pipe is placed");
        for unknown in [
            "tox -e py", "nox", "uv run pytest", "poetry run pytest", "npm test", "pnpm test", "yarn test", "bun test",
            "npx jest", "make check", "git test", "sh -c 'pytest'", "bash run.sh", "./run-checks.sh", "python run.py",
            "python -c 'import pytest'", "python -m unittest", "python", "$RUNNER", "cargo test $(echo x)", "(jest)x`y`",
        ] {
            assert!(of(&[unknown]).unknown, "{unknown} could start anything");
        }
        assert!(is(of(&[]), false, false, false));
    }

    #[test]
    fn pytest_arguments_that_could_reach_a_virtualenv_open_it_and_its_paths_are_kept() {
        // Codex P1 on #256.
        for open in ["pytest --collect-in-virtualenv", "pytest -c x.ini", "pytest --rootdir=.", "pytest /abs", "pytest ../up", "pytest 'a*'", "python -m pytest -p x"] {
            assert!(of(&[open]).py_open, "{open}");
        }
        // A variable set before pytest, with and without env (codex on #256, a MUST on 36d88796).
        for open in [
            "PYTEST_ADDOPTS=--collect-in-virtualenv pytest", "env PYTEST_ADDOPTS=--collect-in-virtualenv pytest", "PYTEST_PLUGINS=evil pytest",
            "env PYTEST_PLUGINS=evil python3 -m pytest", "CI=1 pytest", "cargo test && FOO=1 py.test",
        ] {
            assert!(of(&[open]).py_open, "{open}");
        }
        let r = of(&["pytest -q -x --tb=short -k 'smoke' -m slow ./tests/ unit/test_a.py::test_b", "python3 -m pytest -ra .", "env pytest", "CI=1 cargo test"]);
        assert!(!r.py_open);
        assert_eq!(r.py_paths, ["tests", "unit/test_a.py"]);
    }
}
