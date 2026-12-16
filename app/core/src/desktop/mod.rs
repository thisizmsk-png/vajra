//! The app's command layer: one `App` owns the bus, the PTY supervisor, the
//! control service and the read-only Vajra bridge, and answers each UI call.
//! `main.rs` only maps Tauri commands onto these methods.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::bus::{self, Bus, Config, Event, Subscriber};
use crate::control::service::{Actor, ControlError, Service, WorkerInfo};
use crate::adapter::{Engine, adapter_for};
use crate::control::ledger::Ledger;
use crate::ids;
use crate::lock;
use crate::crew::record::{JournalEntry, Meta, parse_journal, parse_meta};
use crate::crew::redact::Redactor;
use crate::crew::tailer::{Tailer, Transcript};
use crate::crew::tree::{self, Node, Signals, Status, Worker};
use crate::logging::Logger;
use crate::paths;
use crate::sessions::argv::{self, InvalidInput, RunInput};
use crate::sessions::{SpawnSpec, Supervisor};
use crate::vajra::allowlist::Allowlist;
use crate::vajra::bridge::{Bridge, BridgeError, Output, Request, parse_kb_hits};
use crate::vajra::preflight;
use crate::vajra::state::Reader;

/// Every command answers `Ok(value)` or `Err({error, detail?})`.
pub type Res = Result<Value, Value>;
/// Emits a `changed` payload to the UI (see `App::set_change_sink`).
pub type ChangeSink = Box<dyn Fn(Value) + Send + Sync>;

pub use arrivals::EventSink;

/// Bus events coalesce for this long before one `changed` is emitted.
const COALESCE: Duration = Duration::from_millis(150);
/// How long quit waits for the core tickets to end (their own kill, line and sweep) before the supervisor kills the rest.
const QUIT_TICKETS: Duration = Duration::from_secs(4);
/// Upper bound for one `tail` / `read_spill` page.
const MAX_PAGE: usize = 64 * 1024;
/// Most rows and text one `stream_window` call returns: a view shows tens of rows, so this is a ceiling, not a default.
const WINDOW_MAX_LINES: usize = 500;
const WINDOW_MAX_BYTES: usize = 1024 * 1024;
/// Largest worker meta file and workflow journal read whole (both are Claude Code files; over-limit ones are skipped).
const MAX_META_BYTES: u64 = 64 * 1024;
const MAX_JOURNAL_BYTES: u64 = 8 * 1024 * 1024;
/// Evidence checks run this many at a time, each for at most `EVIDENCE_TIMEOUT`.
const EVIDENCE_WORKERS: usize = 4;
const EVIDENCE_TIMEOUT: Duration = Duration::from_secs(4);
/// The whole of one `evidence_list` call (every batch together) may take this long. A campaign can hold 500 tasks, so
/// without it a slow check per task would occupy the request for many minutes; checks not started by then read `checking`
/// and the next call (the UI re-asks while any row is `checking`) continues from the cached verdicts.
const EVIDENCE_BUDGET: Duration = Duration::from_secs(5);
/// Verdicts kept for unchanged evidence (cleared when it grows past this).
const EVIDENCE_CACHE_MAX: usize = 512;
// A check must be able to get its full timeout inside one call's budget, or "checking" could never turn into a verdict.
const _: () = assert!(EVIDENCE_TIMEOUT.as_secs() <= EVIDENCE_BUDGET.as_secs());
/// A check that timed out or could not start is remembered as unverified this long, so a hung check is not re-run (and the
/// checks queued behind it starved) on every call.
/// The evidence file read for a criterion's detail, the output tail kept per failed command, and how many commands are listed.
const PROOF_FILE_MAX: u64 = 64 * 1024;
const PROOF_LOG_TAIL: u64 = 4 * 1024;
const PROOF_CMDS_MAX: usize = 50;
const PROOF_TEXT_MAX: usize = 2000;
/// How long the HEAD and cleanliness of a repo are reused between `evidence_list` calls (kept apart from the verdict cache,
/// so an edit turns a pass stale on the next call). Git gets at most this much of one call's budget.
const WORKTREE_STATE_TTL: Duration = Duration::from_secs(5);
/// What `vajra-verify-work.sh` leaves out of the tree id it records (its own walkthrough output: evidence, `cmd-N.log`,
/// `diff.patch`, `untracked.txt`). Keep in step with `EXCL` there, or the two tree ids stop matching.
const VERIFY_EXCLUDES: [&str; 1] = ["data/walkthroughs"];
/// A repo whose state could not be read (git failed or was slow) is not asked again for this long.
const WORKTREE_STATE_UNKNOWN_TTL: Duration = Duration::from_secs(30);
const WORKTREE_STATE_TIMEOUT: Duration = Duration::from_secs(2);
const EVIDENCE_FAILED_TTL: Duration = Duration::from_secs(60);
/// Evidence files larger than this are always re-checked (their bytes are the cache key).
const EVIDENCE_KEY_MAX: u64 = 16 * 1024;
/// A verdict for evidence checked in a repo depends on the repo's state, which the key cannot see: it is reused this long.
const EVIDENCE_LIVE_TTL: Duration = Duration::from_secs(5);
const PTY_ROWS: u16 = 40;
const PTY_COLS: u16 = 120;

/// Every git call the core makes runs this binary (see `vajra::gitw`).
const GIT: &str = "/usr/bin/git";

fn fail(code: &str, detail: impl std::fmt::Display) -> Value {
    json!({"error": code, "detail": detail.to_string()})
}

fn ctl<T>(r: Result<T, ControlError>) -> Result<T, Value> {
    r.map_err(|e| e.to_json())
}

fn invalid_input(e: InvalidInput) -> Value {
    invalid(e.field, e.reason)
}

/// A plain Codex Lead waiting for its first-turn read-back: what its `turn_context` must show, the marker that names its
/// session file, the user's Codex home it writes to, and when it launched.
#[derive(Clone, Debug)]
struct LeadCheck {
    want: crate::adapter::profiles::CodexWant,
    marker: PathBuf,
    codex_home: PathBuf,
    since: std::time::SystemTime,
    /// Passes still to run after the first `Applied` (#241 re-check L2): the check isn't dropped at once.
    after_applied: Option<u8>,
}

/// bhishma-326 L4: a Codex Lead's marker published before its spawn, not yet tied to a live stream. Dropped while still
/// armed (a failed launch, an early return or a panic), it takes the marker back out of `lead_markers`: the prune only
/// drops markers whose stream has ended, so an unbound one would otherwise excuse files for good.
struct PendingMarker<'a> {
    markers: &'a Mutex<HashMap<PathBuf, Option<String>>>,
    marker: std::cell::RefCell<Option<PathBuf>>,
}

impl<'a> PendingMarker<'a> {
    fn new(markers: &'a Mutex<HashMap<PathBuf, Option<String>>>) -> Self {
        Self { markers, marker: std::cell::RefCell::new(None) }
    }

    /// Publish `marker` as pending; it stays only if `bind` is called.
    fn publish(&self, marker: PathBuf) {
        lock(self.markers).insert(marker.clone(), None);
        *self.marker.borrow_mut() = Some(marker);
    }

    /// The Lead runs on `stream`: the marker is kept, tied to it, and pruned once that stream ends.
    fn bind(&self, stream: &str) {
        if let Some(m) = self.marker.borrow_mut().take() {
            lock(self.markers).insert(m, Some(stream.to_string()));
        }
    }
}

impl Drop for PendingMarker<'_> {
    fn drop(&mut self) {
        if let Some(m) = self.marker.get_mut().take() {
            lock(self.markers).remove(&m);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests only: the next Codex Lead launch on this thread panics right after publishing its marker.
    pub(crate) static PANIC_AFTER_MARKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How long a plain Codex Lead may run before its first turn is read back. It may wait on the user first (Codex asks
/// whether to trust a new folder), so this is generous; past it, a Lead whose session file never showed is ended.
/// Test seam run mid read-back pass (see `App::lead_scan_hook`).
#[cfg(test)]
type LeadScanHook = Box<dyn Fn(&App) + Send>;

pub const LEAD_PROOF_WAIT: Duration = Duration::from_secs(10 * 60);

/// #241 L2: with no sessions folder in the Codex home at all, the Lead's session file is landing somewhere the core
/// doesn't look (a layout change, or a sessions folder moved by the user's config). A minute is enough for Codex to have
/// made the folder; past it, the Lead is ended with that reason instead of running unchecked for `LEAD_PROOF_WAIT`.
pub const LEAD_NO_SESSIONS_WAIT: Duration = Duration::from_secs(60);

/// #241 re-check L2: after `Applied`, the read-back keeps looking this many more passes (about a second each). Any
/// unmarked first turn in the project, a cap overflow, or the marked file vanishing or failing, then ends the Lead.
/// Narrows the race against a same-user process outside the sandbox; it is still a race, not a proof.
pub const LEAD_RECHECKS: u8 = 5;

/// A run session started (or resumed) by this app.
#[derive(Clone, Debug)]
struct Run {
    session_id: String,
    run_id: String,
    campaign: String,
    cwd: PathBuf,
    /// Every nonce this run was launched or resumed with: its transcripts and
    /// a replayed resume may show any of them, after its session ended too.
    nonces: Redactor,
}

/// Untracked file names `diff` lists.
const UNTRACKED_MAX: usize = 200;
/// Most integrity verifies running at once, across every `campaign_integrity` call.
const VERIFY_SLOTS: usize = 4;
/// Longest a verify waits for a free slot (the total budget for a call); past it the call reads "unknown" and starts nothing.
const VERIFY_QUEUE_BUDGET: Duration = Duration::from_secs(15);
/// How long a real verdict is reused. The badge is a trust signal, so the window is short; it bounds the verify
/// processes started by a burst of `changed` events to one per campaign per window (and `refresh` skips it).
const VERDICT_TTL: Duration = Duration::from_secs(5);

/// One in-flight verify, shared by every caller that asks for the same campaign while it runs.
type Flight = Arc<(Mutex<Option<&'static str>>, Condvar)>;
enum Verdict {
    Fresh(Duration, &'static str),
    Flying(Flight),
}

/// The integrity cache. Every check (a listing or explicit verify, or a report read) takes a ticket from
/// `App::tickets` when it starts, before it reads anything, and `last` keeps the newest ticket that settled per
/// campaign. A check that started before the newest settled one can add a failure but never replace a verdict with
/// "ok" or clear it: an older success must not hide a newer failure, and a failure is never lost to ordering.
#[derive(Default)]
struct Verdicts {
    by_slug: HashMap<String, Verdict>,
    last: HashMap<String, u64>,
    /// A forced list refresh asked for a verify that starts after this ticket. Until one settles, nothing older may
    /// answer for the campaign: not a kept verdict, not a verify that was already running when the refresh was asked.
    floor: HashMap<String, u64>,
}

/// Ends a flight even if the verify panics, so waiters are never left hanging.
struct FlightGuard<'a> {
    app: &'a App,
    slug: &'a str,
    flight: Flight,
    done: bool,
}
impl Drop for FlightGuard<'_> {
    fn drop(&mut self) {
        if !self.done {
            // Forget only this flight; a newer verdict that replaced it stays.
            let mut m = lock(&self.app.verdicts);
            if matches!(m.by_slug.get(self.slug), Some(Verdict::Flying(f)) if Arc::ptr_eq(f, &self.flight)) {
                m.by_slug.remove(self.slug);
            }
            drop(m);
            *lock(&self.flight.0) = Some("unknown");
            self.flight.1.notify_all();
        }
    }
}
/// A taken verify slot; freed when dropped, even if the verify panics.
struct VerifySlot<'a>(&'a (Mutex<usize>, Condvar));
impl Drop for VerifySlot<'_> {
    fn drop(&mut self) {
        *lock(&self.0 .0) += 1;
        self.0 .1.notify_one();
    }
}
const LIST_VERIFY_TIMEOUT: Duration = Duration::from_secs(10);

enum Outcome {
    /// The check ran: green or not, with why it was not (`None` when green).
    Verdict(bool, Option<Value>),
    TimedOut,
    /// The check could not start; the code is a `reason` code.
    Failed(&'static str),
}

/// The `git.worktreeTree` recorded in an evidence file (regular file, at most 16 KiB), if there is one.
/// What the evidence file says about the tree it was verified on. Reading failures are not "no tree": a file that cannot be
/// read (too large, unreadable, not JSON) says nothing about its tree, so freshness is unknown, never assumed.
enum RecordedTree {
    /// `git.worktreeTree`.
    Id(String),
    /// A readable evidence file with no recorded tree (older evidence): the commit decides.
    None,
    /// The file could not be read within the bound.
    Unreadable,
}

/// `check-evidence` itself reads at most this much of an evidence file (vajra_tasks.py / vajra_kb.py: 5,000,000 bytes).
const EVIDENCE_READ_MAX: u64 = 5_000_000;

/// Open `path` for reading only if it is a regular file, deciding on the OPENED handle: never following a symlink at the last
/// component (`O_NOFOLLOW`) and never blocking on a FIFO or device (`O_NONBLOCK`; a FIFO opened this way is refused by the
/// type check). A separate check of the path followed by an open of the path would let a swap in between redirect the read to
/// another file or block it for good.
fn open_regular(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    f.metadata().ok()?.is_file().then_some(f)
}

/// The evidence file's bytes (a regular file, at most `EVIDENCE_READ_MAX`), or `None` when it cannot be read within that bound.
fn evidence_snapshot(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(open_regular(path)?, EVIDENCE_READ_MAX + 1), &mut bytes).ok()?;
    (bytes.len() as u64 <= EVIDENCE_READ_MAX).then_some(bytes)
}

/// The tree an evidence file's bytes record. Parsed from bytes the caller has already bound to a check's verdict, never from the path.
fn evidence_tree(bytes: Option<&[u8]>) -> RecordedTree {
    let read = || -> Option<RecordedTree> {
        let doc: Value = serde_json::from_slice(bytes?).ok()?;
        Some(match doc.get("git").and_then(|g| g.get("worktreeTree")).and_then(Value::as_str).filter(|t| !t.is_empty()) {
            Some(t) => RecordedTree::Id(t.to_string()),
            None => RecordedTree::None,
        })
    };
    read().unwrap_or(RecordedTree::Unreadable)
}

/// What one read of a run repo learned: HEAD, the working tree's id, and whether the repo's own config defines a filter
/// (then the tree is not computed).
type RepoState = (String, Option<String>, bool);

/// A run repo and the walkthrough base directory its evidence sits under (what is left out of the tree).
type StateKey = (PathBuf, Option<PathBuf>);
/// Per repo and walkthrough base: when `RepoState` was read and what it was (`None`: the read failed).
type WorktreeCache = HashMap<StateKey, (std::time::Instant, Option<RepoState>)>;
type EvKey = (PathBuf, Vec<u8>, Option<String>, Option<String>, Option<PathBuf>);

pub const SETUP_PLAN_SCHEMA: &str = "vajra.setup_plan/1";

pub struct App {
    preferences: Mutex<crate::preferences::Store>,
    data: PathBuf,
    home: PathBuf,
    claude: PathBuf,
    /// Where provider CLIs are looked for; `None` is the user's resolved PATH. Tests point it at a temp dir.
    provider_dirs: Option<Vec<PathBuf>>,
    /// Tests only: the write-ledger answer for the proof label, until 6h's ledger is wired (`proof_app::ledger_of`).
    #[cfg(test)]
    proof_ledger: Option<proof::Ledger>,
    #[cfg(test)]
    plain_codex_own_gate: bool,
    /// Tests: the engine and tool rows the Start checks read, in place of running `claude`, the doctor and PATH lookups.
    /// Passing by default in unit tests so a test start reaches its launch; `None` runs the real checks (a bench build's
    /// default). The projects and git-settings rows are never replaced. Absent from a release build: only `cfg(test)` and
    /// the off-by-default `bench` feature (the profile harness) compile it.
    #[cfg(any(test, feature = "bench"))]
    test_check_rows: Mutex<Option<Vec<preflight::Row>>>,
    /// N20 (bhishma M1 on #226): the asks this app made and the answers a person gave, per run, for the app's lifetime
    /// only. The file is display; a consume needs this too, so a record written by hand (or kept over a restart) is void.
    /// Shared with the evidence ticket's `ApprovalDesk` (6i), never copied.
    approvals: Arc<Mutex<HashMap<String, evidence_approval::Held>>>,
    /// The last `provider_list` answer. `project_state` reads this and never runs a CLI: the status commands run only
    /// when `provider_list` is called (Settings > Providers open, Recheck, before a Start).
    provider_cache: Mutex<Option<crate::providers::contract::ProviderList>>,
    /// Stored API keys (D3): write-once, no read-back. Tests replace it with one over a fake `security`.
    keys: crate::providers::keychain::Keys,
    /// Usage meters: the last answer per account, the rate limit, and where a gateway key's usage is read from.
    usage: crate::providers::usage::Meter,
    usage_source: Box<dyn crate::providers::usage::UsageSource>,
    pub bus: Arc<Bus>,
    pub sup: Arc<Supervisor>,
    pub control: Arc<Mutex<Service>>,
    /// The live runs whose leads call `vajra-run` tools over the socket (ADR-16 16.5); never behind `control`.
    pub run_leads: Arc<crate::control::runreg::RunRegistry>,
    /// The leads of the core runs (6d2c), each watched on its own thread.
    lead_runs: Arc<lead_start::LeadRuns>,
    /// The ownership ledger: user shells, and every lead and worker the supervisor starts (6d2d). Shared with `main`'s
    /// terminals, so there is one writer.
    owned: Arc<crate::owned::Ledger>,
    /// What the start-up reconcile did.
    reconciled: recover::Reconciled,
    /// Held for the app's life (data folder, worktree folder). `None`: another app instance holds one of them.
    _instance: Option<(instance::Held, instance::Held)>,
    bridge: Bridge,
    /// Longest one campaign's integrity check may run while listing; a check that overruns reads "unknown".
    verify_timeout: Duration,
    /// Free verify slots (see `VERIFY_SLOTS`) and the longest a call waits for one.
    verify_slots: (Mutex<usize>, Condvar),
    verify_queue_budget: Duration,
    /// slug -> a real verdict with the time it was taken, or the verify now running for it. "unknown" is never kept.
    verdicts: Mutex<Verdicts>,
    /// Integrity-check tickets, taken when a check starts (see `Verdicts`).
    tickets: std::sync::atomic::AtomicU64,
    verdict_ttl: Duration,
    /// Monotonic time since start; tests replace it.
    clock: Arc<dyn Fn() -> Duration + Send + Sync>,
    /// `None` until `~/.claude` exists.
    reader: Mutex<Option<Reader>>,
    /// By bus stream id.
    runs: Arc<Mutex<HashMap<String, Run>>>,
    /// Worker transcripts by agent id, tailed into stream `w-<agent_id>`.
    transcripts: Mutex<HashMap<String, Transcript>>,
    /// Each run's own Run lead transcript by session id, tailed into stream `rl-<session_id>`. Apart from
    /// `transcripts`, so no worker lookup ever finds one.
    lead_transcripts: Mutex<HashMap<String, Transcript>>,
    /// Held from the caps check until the run is recorded, so two Start clicks
    /// (or two projects at once) cannot both pass the check on the same count.
    launching: Mutex<()>,
    /// The run caps (ADR-15 D5); in memory until the settings store (FG-08) persists them.
    limits: Mutex<caps::RunLimits>,
    /// Each launched run's `maxInFlight`, by stream, for the worker ceiling.
    run_workers: Mutex<HashMap<String, u32>>,
    /// Each running plain Codex Lead whose first turn isn't read back yet, by stream (bhishma MUST, S12).
    lead_checks: Mutex<HashMap<String, LeadCheck>>,
    /// The marker of every plain Codex Lead this app launched, with its stream once known: a project runs many runs at
    /// once (ADR-15 D5a), and one Lead's session file in the project must not read as an unmarked session to another
    /// Lead's read-back. A marker is published here before its Lead is spawned (stream `None` until the launch returns),
    /// and a read-back takes its sibling markers only after its scan, so a sibling's file is never seen without its
    /// marker (PR 326 review).
    lead_markers: Mutex<HashMap<PathBuf, Option<String>>>,
    /// Test seam: runs inside `check_codex_leads` after the pending checks are read and before the session files are
    /// scanned, so a test can launch a sibling Lead in that window.
    #[cfg(test)]
    lead_scan_hook: Mutex<Option<LeadScanHook>>,
    /// Each core run's record, by run id: live until its protocol finalizes, so it is never listed as an orphan
    /// between tickets (6h).
    live_records: Mutex<HashMap<String, std::sync::Weak<record::CoreRecord>>>,
    /// Each core run's open log, by run id (W2): `run_log_since` reads the held one, so it sees what is written.
    live_logs: Mutex<HashMap<String, std::sync::Weak<runlog_store::RunLog>>>,
    /// Every anchor this app session sent to a run's signed record, by run id, kept for the app's life (W2, bhishma F4):
    /// only these confirm an anchor, and a reopened log must still hold the last one.
    log_anchors: Arc<Mutex<HashMap<String, Vec<runlog::Anchor>>>>,
    /// Workers closed once finished (see `closeout`); persisted.
    closeout: closeout::Store,
    /// Run ids this process handed out. A resume replaces its run's entry, so `runs` alone would forget one.
    issued: Mutex<std::collections::HashSet<String>>,
    /// ADR-13: the Lead chat (asks, the guard, the claude binary).
    lead: lead::LeadState,
    /// Plan id -> the `plan_sha256` the last `inbox` call showed for it. `approve_plan` needs it to match.
    shown: Mutex<HashMap<String, String>>,
    /// Plan ids being decided right now: one decision per plan at a time.
    deciding: Mutex<std::collections::HashSet<String>>,
    pub log: Option<Arc<Logger>>,
    /// How long one evidence check may run before its criterion reads `unverified`.
    evidence_timeout: Duration,
    /// Total time one `evidence_list` call may spend running checks.
    evidence_budget: Duration,
    /// Verdicts of finished checks, keyed on the evidence file's exact bytes plus head, mode and repo, so a rewritten file
    /// (whatever it does to size or mtime) is always re-checked. Archived bundles depend on nothing else and are kept; a
    /// verdict from a live repo expires after `EVIDENCE_LIVE_TTL`.
    evidence_cache: Mutex<HashMap<EvKey, (bool, Option<std::time::Instant>)>>,
    /// Why each non-green verdict in `evidence_cache` was not green (same key, same lifetime), so a cached answer says why too.
    evidence_why: Mutex<HashMap<EvKey, Value>>,
    /// Moves on every write to `evidence_cache` or `worktree_state`: the board's cards read both (#107 review).
    board_inputs_gen: std::sync::atomic::AtomicU64,
    /// project_id -> the last board `project_state` built and the stamp of what it read (see `board::Cached`).
    board_cache: Mutex<HashMap<String, board::Cached>>,
    /// How many boards were built (tests count rebuilds).
    board_builds: std::sync::atomic::AtomicU64,
    /// Tests: how long a board build takes (to put a cache deadline inside one).
    #[cfg(test)]
    board_build_pause: Mutex<Duration>,
    /// `(HEAD, dirty)` of a run repo, from `git rev-parse HEAD` and `git status`; only successful reads are kept.
    worktree_state: Mutex<WorktreeCache>,
    /// Each worker's `+N −M`, counted off the snapshot path (see `worker_diff`).
    worker_diffs: Arc<worker_diff::WorkerDiffs>,
    /// Campaigns with an evidence sweep running: a second call (a change event) answers from the cache instead of starting another.
    sweeping: Mutex<std::collections::HashSet<String>>,
    /// ADR-15: the project records under `<data>/projects`.
    projects: Arc<crate::projects::store::Store>,
    /// Role defaults and the launch checks for proposal seats; the service holds the same one.
    seat_env: Arc<seat_env::SeatEnv>,
    /// Action receipts and per-project revisions (see `state`).
    acts: Mutex<state::Hub>,
    /// Where receipt-driven `changed` events go (see `state::set_change_sink`).
    sink: Mutex<Option<ChangeSink>>,
    /// New-item notifications (`inbox_new`), coalesced over 5 s (see `arrivals`).
    events: Arc<arrivals::Hub>,
    /// One-click install consents (ADR-17 rule 4): tokens in memory only, one run per harness at a time.
    consents: crate::providers::install::consent::Consents,
    /// The app bundle's resources folder (Tauri's resource dir), where the packed engine is (D7). `None` until the
    /// window sets it; the engine install is then not offered (`engine_not_bundled`).
    resources: Mutex<Option<PathBuf>>,
    #[cfg(test)]
    restore_bundle_pin: Option<crate::providers::install::engine::Pin>,
    /// D7 (Codex P1 on #213): an engine install and a user terminal's open exclude each other in this app. The install
    /// holds it for writing for its whole run; an open holds it for reading while it starts the shell. Neither waits.
    engine_excl: std::sync::RwLock<()>,
    /// D7: whether any user terminal is live or opening. Set by main.rs, which owns the terminal registry.
    terminals_live: Mutex<Option<Arc<dyn Fn() -> bool + Send + Sync>>>,
    /// ADR 16.6: the global git baseline (taken first thing in `open`) and the worker runtime, built on first use.
    workers: Arc<worker_host::WorkerHost>,
}

impl App {
    /// Open everything under `data` (the app data dir) for the user whose
    /// home is `home`. Nothing under `home` is written.
    pub fn open(data: &Path, home: &Path) -> std::io::Result<Self> {
        // A test build never reaches the real Keychain: its default `security` path does not exist.
        let security = Path::new(if cfg!(test) { "/nonexistent/vajra-test/security" } else { crate::providers::keychain::SECURITY });
        paths::ensure_private_dir(data)?;
        // bhishma #303 M1: the folders every Codex profile must deny, set before anything can start one.
        crate::adapter::codex_gate::require_denied(home, data);
        // Before anything else (6d2d): the leads and workers an earlier life's crash left running are killed, each re-proved
        // by its recorded pid and start stamp, and their tickets and runs are written ended. Shells wait for the human.
        let owned = Arc::new(crate::owned::Ledger::new(crate::owned::ledger_path(data)));
        // Only the one app that holds the data folder reconciles, and only it starts agents: a second instance (a
        // development build beside the installed app) would otherwise take the first one's live agents for a crash's.
        // Two locks: the data folder's (its ledger) and the shared worktree folder's (every app on this account puts its
        // workers there, whatever its data folder, and the 6c-3 sweep kills what it finds there).
        let instance = instance::InstanceLock::take_both(data, home);
        let sole = instance.is_some();
        let reconciled = if sole { recover::reconcile(data, &owned) } else { recover::Reconciled { other_instance: true, ..Default::default() } };
        // First, before anything that could launch an agent exists: `main` serves the socket and opens the window only
        // after `open` returns. A failure here turns agents off and still opens the app.
        let xdg = if cfg!(test) { None } else { std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) };
        let workers = Arc::new(worker_host::WorkerHost::open(Path::new(GIT), data, home, xdg.as_deref(), &worker_host::dev_roots(), instance.is_some()));
        let logs = paths::logs_dir(data);
        let log = Logger::open(&logs).ok().map(Arc::new);
        let control_log = Logger::open(&logs.join("control")).ok();
        let claude = home.join(".claude");
        let bus = Arc::new(Bus::open(&data.join("spill"), Config::default())?);
        // A second instance settles nothing in the shared control ledger: its pending stops are the first app's live ones.
        let mut svc = Service::open_with(data, claude.join("vajra/audit.log"), control_log, instance.is_some())?;
        // A refused projects folder (a symlink, a file) no longer stops the launch (#77 follow-up): the store opens
        // refusing, and preflight and every project command say what is wrong and what to do.
        let projects = Arc::new(crate::projects::store::Store::open(data, home)?);
        {
            // FG-02c: every Director-General call is refused while its project is archived or gone from the store.
            let store = projects.clone();
            svc.set_project_gate(Box::new(move |pid: &str| orchestrator::project_gate(&store, pid)));
        }
        let seat_env = Arc::new(seat_env::SeatEnv::new(data, home, crate::providers::keychain::Keys::cli(security, home)));
        svc.set_seat_policy(seat_env.clone());
        svc.set_seats_enabled(seat_env.route());
        svc.set_core_workers(workers.clone());
        // Before any agent: control dirs no session needs any more (an earlier life's core workers, finished runs) go.
        // Every session an index line names is kept, whatever its harness or folder, so a run that may be resumed keeps
        // its steering dir. The index is worker-writable, so a forged line can only keep a dir, never remove one. Only
        // the app holding the instance locks prunes: a second one would remove the first app's live sessions' dirs.
        if let Some(keep) = instance.as_ref().and_then(|_| control_keep(data)) {
            svc.prune_control_dirs(&keep);
        }
        let acts = Mutex::new(state::Hub::open(data)?);
        Ok(Self {
            workers,
            seat_env,
            projects,
            preferences: Mutex::new(crate::preferences::Store::new(data.to_path_buf())),
            acts,
            sink: Mutex::new(None),
            events: Default::default(),
            data: data.to_path_buf(),
            home: home.to_path_buf(),
            lead: lead::LeadState::new(home),
            shown: Mutex::new(HashMap::new()),
            deciding: Mutex::new(Default::default()),
            _instance: instance,
            // Isolated git calls make their private dirs under the data dir, which no agent sandbox may write.
            bridge: Bridge::new(claude.join("skills/vajra/scripts")).with_home(home.to_path_buf()).with_git_scratch(data.join("git-scratch")),
            verify_timeout: LIST_VERIFY_TIMEOUT,
            verify_slots: (Mutex::new(VERIFY_SLOTS), Condvar::new()),
            verify_queue_budget: VERIFY_QUEUE_BUDGET,
            verdicts: Mutex::new(Verdicts::default()),
            tickets: std::sync::atomic::AtomicU64::new(0),
            verdict_ttl: VERDICT_TTL,
            clock: {
                let t0 = std::time::Instant::now();
                Arc::new(move || t0.elapsed())
            },
            reader: Mutex::new(None),
            claude,
            provider_dirs: None,
            #[cfg(test)]
            proof_ledger: None,
            #[cfg(test)]
            plain_codex_own_gate: PLAIN_CODEX_OWN_GATE,
            #[cfg(test)]
            test_check_rows: Mutex::new(Some(passing_check_rows())),
            #[cfg(all(feature = "bench", not(test)))]
            test_check_rows: Mutex::new(None),
            approvals: Arc::new(Mutex::new(HashMap::new())),
            provider_cache: Mutex::new(None),
            keys: crate::providers::keychain::Keys::cli(security, home),
            usage: Default::default(),
            // Metered accounts are the ones with a stored key; the key reaches curl only through the `security` command's
            // stdout pipe. With no key stored there is nothing to meter and no outbound call.
            usage_source: Box::new(crate::providers::usage::CurlSource::new(Box::new(crate::providers::usage::KeychainKeys::new(security, home)))),
            sup: {
                let sup = Arc::new(Supervisor::new(bus.clone(), log.clone()));
                if sole {
                    // Every lead and worker is recorded before its spawn returns; one that can't be is refused.
                    sup.set_ledger(owned.clone());
                } else {
                    sup.refuse_spawns(instance::OTHER_INSTANCE);
                }
                sup
            },
            owned,
            reconciled,
            bus,
            control: Arc::new(Mutex::new(svc)),
            run_leads: crate::control::runreg::RunRegistry::new(),
            lead_runs: Arc::default(),
            runs: Arc::new(Mutex::new(HashMap::new())),
            evidence_timeout: EVIDENCE_TIMEOUT,
            evidence_budget: EVIDENCE_BUDGET,
            evidence_cache: Mutex::new(HashMap::new()),
            evidence_why: Mutex::new(HashMap::new()),
            board_inputs_gen: std::sync::atomic::AtomicU64::new(0),
            board_cache: Mutex::new(HashMap::new()),
            board_builds: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            board_build_pause: Mutex::new(Duration::ZERO),
            worktree_state: Mutex::new(HashMap::new()),
            worker_diffs: Arc::new(worker_diff::WorkerDiffs::default()),
            sweeping: Mutex::new(std::collections::HashSet::new()),
            transcripts: Mutex::new(HashMap::new()),
            lead_transcripts: Mutex::new(HashMap::new()),
            launching: Mutex::new(()),
            limits: Mutex::new(caps::RunLimits::default()),
            run_workers: Mutex::new(HashMap::new()),
            lead_checks: Mutex::new(HashMap::new()),
            lead_markers: Mutex::new(HashMap::new()),
            #[cfg(test)]
            lead_scan_hook: Mutex::new(None),
            live_records: Mutex::new(HashMap::new()),
            live_logs: Mutex::new(HashMap::new()),
            log_anchors: Default::default(),
            closeout: closeout::Store::open(data),
            consents: Default::default(),
            resources: Mutex::new(None),
            #[cfg(test)]
            restore_bundle_pin: None,
            engine_excl: Default::default(),
            terminals_live: Mutex::new(None),
            issued: Mutex::new(Default::default()),
            log,
        })
    }

    /// The ownership ledger, shared with the terminals.
    pub fn owned_ledger(&self) -> Arc<crate::owned::Ledger> {
        self.owned.clone()
    }

    pub fn note(&self, event: &'static str, fields: &[(&'static str, u64)]) {
        if let Some(l) = &self.log {
            let _ = l.log(event, fields);
        }
    }

    /// On a Mac that has never run Claude Code `~/.claude` does not exist yet. That is a normal first launch, not an
    /// error: the empty folder is made (the one Claude Code makes itself) and the checks then say what is not installed.
    /// Only a truly absent path is created; a dangling link or a file stays an error.
    fn allow(&self) -> Result<Allowlist, Value> {
        if matches!(std::fs::symlink_metadata(&self.claude), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            std::fs::create_dir_all(&self.claude).map_err(|e| fail("claude_dir_missing", e))?;
        }
        Allowlist::new(&self.claude, &self.data).map_err(|e| fail("claude_dir_missing", e))
    }

    fn with_reader<T>(&self, f: impl FnOnce(&mut Reader) -> Result<T, Value>) -> Result<T, Value> {
        let mut g = lock(&self.reader);
        if g.is_none() {
            *g = Some(Reader::new(self.allow()?));
        }
        f(g.as_mut().expect("reader set above"))
    }

    /// The run a UI view names. A minute-level run id alone is not an identity, so the campaign must match too: two
    /// runs can never be confused for one another here.
    fn run_by_id(&self, slug: &str, run_id: &str) -> Option<(String, Run)> {
        lock(&self.runs).iter().find(|(_, r)| r.run_id == run_id && r.campaign == slug).map(|(k, r)| (k.clone(), r.clone()))
    }

    /// The first minute at or after `now` that no known run and no campaign on disk uses. The workflow takes a
    /// `YYYYMMDD-HHMM` run id (it names branches and the default campaign), so uniqueness comes from the choice of minute.
    /// If the next 120 minutes are all taken (a forged index can fill them) nothing is issued: there is no fallback to
    /// a used id, because reusing one would hand a new run another run's guarded record.
    fn fresh_run_id(&self, now: u64) -> Result<(u64, String), Value> {
        let on_disk: Vec<String> = self.with_reader(|r| Ok(r.campaigns().unwrap_or_default())).unwrap_or_default();
        // Run ids of earlier app lives: after a restart in the same minute, an older campaign's id is still taken.
        let indexed = runindex::run_ids(&self.data.join("runs.jsonl"));
        // The guarded run record (`control/lead/<id>/`) counts too: the index is worker-writable and can be emptied, and
        // reusing an id would keep that record's Lead session and approval-only marker for a different run.
        let recorded = |id: &str| self.data.join("control").join("lead").join(id).symlink_metadata().is_ok();
        // `deliver-{id}` is the workflow's default campaign name (`CAMPAIGN = RESUME || deliver-${RUN}` in workflows/vajra-deliver.js).
        let used = |id: &str| lock(&self.runs).values().any(|r| r.run_id == id) || lock(&self.issued).contains(id) || indexed.contains(id) || on_disk.iter().any(|c| c == &format!("deliver-{id}")) || recorded(id) || self.campaign_name_held(id);
        let pick = (0..120u64)
            .map(|k| now + 60 * k)
            .map(|t| (t, ids::run_id_at(t)))
            .find(|(_, id)| !used(id))
            .ok_or_else(|| fail("run_id_exhausted", "no unused run id in the next 120 minutes; check runs.jsonl"))?;
        lock(&self.issued).insert(pick.1.clone());
        Ok(pick)
    }

    /// Plan #217 L2: is either campaign name a run under `id` would get (`deliver-<id>`, or `deliver-<id>-og` for an
    /// outside-guard run) already present in the campaigns folder, in any form? Read without following a link
    /// (`symlink_metadata`), so a plain file, a dangling link, a link to anywhere and a folder with planted files all
    /// count, and so does a case variant (the disk is case-insensitive). Run ids are predictable minutes, so an agent can
    /// make a future run's folder before the run exists; such an id is never issued, and the workflow only ever creates
    /// its campaign folder fresh (its init refuses one that exists). The core never creates the folder itself: the
    /// workflow's init must be the one to. An unreadable campaigns folder counts as held (fail closed).
    fn campaign_name_held(&self, id: &str) -> bool {
        let Ok(allow) = self.allow() else { return true };
        let dir = allow.campaigns_dir();
        let held = |name: String| match dir.join(name).symlink_metadata() {
            Ok(_) => true,
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        };
        held(format!("deliver-{id}")) || held(format!("deliver-{id}-og"))
    }

    // ---------------------------------------------------------------- start

    /// bhishma-332 L1: the Start checks, enforced in the core, read from the same rows `preflight` gives the window and
    /// only those the launch `kind` uses. A launch is refused naming the first required check that failed and its fix.
    /// The window's disabled button is only a hint; the Director-General never starts or resumes runs either way. Called
    /// under the launching lock by both launch paths (`launch_kind`, `start_lead_run`), so the check and the spawn are
    /// one step (bhishma on #337, L2).
    pub(super) fn start_gate(&self, kind: GateKind<'_>) -> Result<(), Value> {
        gate_verdict(&self.preflight()?, kind)
    }

    /// The engine and tool rows of the Start checks (`preflight::run_with`).
    fn check_rows(&self, allow: &Allowlist, install: &str, setup: bool) -> Vec<preflight::Row> {
        #[cfg(any(test, feature = "bench"))]
        if let Some(rows) = lock(&self.test_check_rows).clone() {
            return rows;
        }
        preflight::run_for(allow, &self.bridge, &preflight::path_dirs(), install, setup.then_some(self.home.as_path()))
    }

    /// Bench only (the `bench` feature, never in a release build): the profile harness runs a stand-in agent in a temp
    /// home with no engine, so its Start checks read all-passing engine and tool rows. The projects and git rows stay real.
    #[cfg(feature = "bench")]
    pub fn bench_pass_start_checks(&self) {
        *lock(&self.test_check_rows) = Some(passing_check_rows());
    }

    pub fn preflight(&self) -> Res {
        self.preflight_for(false)
    }

    fn preflight_for(&self, setup: bool) -> Res {
        use crate::providers::install::engine::manual::Source;
        let allow = self.allow()?;
        let line = self.engine_line();
        let rows = self.check_rows(&allow, &line.command, setup);
        let mut out = preflight_json(&rows, self.projects_row());
        // With no line to paste (walkthrough F2), a failed engine row says what to do instead, in plain words the
        // screen picks by this code; an empty fix alone would leave the user stuck (review on #302).
        if let (Source::Leftover | Source::Unavailable, Some(list)) = (line.source, out["rows"].as_array_mut()) {
            for r in list.iter_mut().filter(|r| r["ok"] == false && r["fix"] == "" && ENGINE_ROWS.contains(&r["name"].as_str().unwrap_or(""))) {
                r["fix_reason"] = json!(line.source.wire());
            }
        }
        let agents_off = match (self.workers.preflight_row(), out["rows"].as_array_mut()) {
            (Some(row), Some(list)) => {
                list.push(row);
                out["start_enabled"] = json!(false);
                true
            }
            _ => false,
        };
        if !setup {
            out["start_for"] = start_for(&out, agents_off, self.plain_codex_own_gate());
        }
        Ok(out)
    }

    /// Setup also checks user and selected project settings. Classic launch and Home keep their existing preflight.
    pub fn setup_preflight(&self, project_id: Option<&str>) -> Res {
        use crate::providers::install::sandbox;
        let mut report = self.preflight_for(true)?;
        let Some(row) = report["rows"].as_array_mut().and_then(|rows| rows.iter_mut().find(|row| row["name"] == "hooks registered")) else {
            return Ok(report);
        };
        let hooks_enabled_override = match sandbox::setup_hooks_override(&self.home, project_id, &|id| self.check_setup_project_hooks(id)) {
            Ok(enabled) => enabled,
            Err(error) => {
                row["ok"] = json!(false);
                row["checked"] = json!(!matches!(error.code, "project_hook_settings_unread" | "managed_hook_policy_unread"));
                row["detail"] = json!(error.detail);
                row["fix_reason"] = json!(error.code);
                report["start_enabled"] = json!(false);
                return Ok(report);
            }
        };
        if row["ok"] != true {
            return Ok(report);
        }
        if hooks_enabled_override {
            row["hooks_enabled_override"] = json!(true);
        }
        if let Err(error) = sandbox::check_effective_hooks(&self.home, hooks_enabled_override) {
            row["ok"] = json!(false);
            row["checked"] = json!(error.code != "user_hook_settings_unread");
            row["detail"] = json!(error.detail);
            row["fix_reason"] = json!(error.code);
            report["start_enabled"] = json!(false);
        }
        Ok(report)
    }

    fn check_setup_project_hooks(&self, id: &str) -> Result<(), crate::providers::install::sandbox::SetupHookError> {
        let project = self.projects.get(id).map_err(|_| crate::providers::install::sandbox::SetupHookError { code: "project_hook_settings_unread", detail: "Could not read the selected project.".into() })?;
        crate::providers::install::sandbox::check_setup_project_hooks(&self.home, Path::new(&project.root))
    }

    fn plain_codex_own_gate(&self) -> bool {
        #[cfg(test)]
        return self.plain_codex_own_gate;
        #[cfg(not(test))]
        PLAIN_CODEX_OWN_GATE
    }

    /// The worker runtime (6d dispatches through it), built the first time it is asked for. Refused while agents are off.
    pub fn worker_runtime(&self, cfg: impl FnOnce() -> workers::Config) -> Result<&workers::WorkerRuntime, Value> {
        let runs = self.runs.clone();
        let on_repo = move |common: &Path| -> Vec<String> {
            let Some(root) = common.parent().map(|r| r.canonicalize().unwrap_or_else(|_| r.to_path_buf())) else { return Vec::new() };
            // Copied out first: no path is resolved under the runs lock.
            let live: Vec<(String, PathBuf)> = lock(&runs).iter().map(|(stream, r)| (stream.clone(), r.cwd.clone())).collect();
            live.into_iter().filter(|(_, cwd)| cwd.canonicalize().unwrap_or_else(|_| cwd.clone()).starts_with(&root)).map(|(s, _)| s).collect()
        };
        let control = self.control.clone();
        let hooks = move || workers::Hooks {
            on_dispatch: None,
            // A ticket that ended can't be stopped: a Lead's stop still waiting for the human is refused. On its own
            // thread, since a human Stop ends a queued ticket while it holds the control lock.
            on_outcome: Some(Box::new(move |v: &workers::TicketView| {
                let (control, id, sid) = (control.clone(), v.id.clone(), v.harness_session.clone());
                std::thread::spawn(move || lock(&control).core_ticket_ended(&id, sid.as_deref()));
            })),
        };
        // A Claude task worker's steering channel: its own control dir and nonce, opened before it starts (16.7).
        let steer_control = self.control.clone();
        let cfg = move || {
            let mut c = cfg();
            c.steer.get_or_insert_with(|| Arc::new(move |sid: &str| lock(&steer_control).open_core_session(sid).ok()));
            c
        };
        self.workers.runtime(&self.sup, &self.bus, on_repo, hooks, cfg)
    }

    /// Labs for `project`: `{"available": <developer build>, "on": <on for this project>}`.
    pub fn labs_get(&self, project: &str) -> Res {
        let labs = self.seat_env.labs();
        Ok(json!({"available": labs::LABS_BUILD, "on": labs.on(project)}))
    }

    /// The human's Labs switch for `project`. Takes effect for the Director-General's next conversation's tool list,
    /// and at once for the seat checks.
    pub fn labs_set(&self, project: &str, on: bool) -> Res {
        self.active_project(project).map_err(|e| e.to_json())?;
        self.seat_env.labs().set(project, on).map_err(|code| fail(code, "Labs can't be changed for this project"))?;
        self.note(if on { "labs_on" } else { "labs_off" }, &[]);
        self.labs_get(project)
    }

    /// The preflight row's "Install developer tools": Apple's installer, only while git is missing (the human's click).
    pub fn install_dev_tools(&self) -> Res {
        if self.workers.install_action().is_none() {
            return Err(fail("not_needed", "git is already installed"));
        }
        let child = crate::spawnlock::spawn(
            std::process::Command::new("/usr/bin/xcode-select")
                .arg("--install")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        )
        .map_err(|e| fail("spawn_failed", e))?;
        // It returns once the dialog is up; reaped off the caller.
        std::thread::spawn(move || {
            let mut child = child;
            let _ = child.wait();
        });
        Ok(json!({"started": true}))
    }

    /// Settings: the disk the worker copies use (a walk; builds nothing).
    pub fn worker_disk(&self) -> Res {
        Ok(self.workers.disk_use())
    }

    /// Settings' Clean up: removes only copies that are clean now (see `WorkerRuntime::clean_up`).
    pub fn worker_clean_up(&self) -> Res {
        let done = self.workers.clean_up();
        Ok(json!({"removed": done.removed, "disk": self.workers.disk_use()}))
    }

    /// Clean up through the receipt engine: the human's click only, deduped by its action id.
    pub fn act_worker_clean_up(&self, env: &Envelope) -> Value {
        self.act(env, crate::control::receipt::Caller::Ui, true, "worker_clean_up", "workers:clean_up", None::<u64>, || self.worker_clean_up())
    }

    pub fn list_campaigns(&self) -> Res {
        self.list_campaigns_opt(false)
    }

    /// `refresh` re-verifies every campaign now, whatever the last verdict's age.
    pub fn list_campaigns_opt(&self, refresh: bool) -> Res {
        // Summaries are read under the reader lock; the verify subprocesses run after it is released, so a slow
        // or hung verify cannot block any other reader call.
        let mut list: Vec<Value> = self.with_reader(|r| {
            let slugs = r.campaigns().map_err(|e| fail("io_error", e))?;
            Ok(slugs
                .iter()
                .map(|s| match r.campaign(s) {
                    Ok(c) => json!({
                        "slug": s, "goal": c.goal, "status": c.status,
                        "created": c.created, "updated": c.updated,
                        "passing": c.passing, "total": c.total,
                        "last_integration": c.last_integration.map(|i| json!({"branch": i.branch, "sha": i.sha, "from": i.from})),
                        "checkpoints": c.checkpoints,
                    }),
                    // A campaign dir the reader cannot summarise is still listed.
                    Err(e) => json!({"slug": s, "error": e.to_string()}),
                })
                .collect())
        })?;
        // The listing never verifies: a campaign whose last verdict is still fresh shows it, every other one reads
        // "checking" and the UI asks `campaign_integrity` for it (so one slow verify cannot hold the list up).
        for c in list.iter_mut() {
            let slug = c["slug"].as_str().unwrap_or_default().to_string();
            if refresh {
                // The follow-up `campaign_integrity` calls carry no refresh flag, so the forced refresh has to reach them
                // through the cache: drop the kept verdict (a verify already running stays, and is waited for).
                self.forget_fresh(&slug);
            }
            c["integrity"] = json!(if refresh { "checking" } else { self.cached_integrity(&slug).unwrap_or("checking") });
        }
        Ok(json!({"campaigns": list}))
    }

    /// ADR-15 D5, revised by D5a (owner, 1 Dec 2026): may a run with `workers` start now? `max_runs` in the app and the
    /// worker ceiling across concurrent runs; another run in the same project never holds it. Over a cap the start is
    /// held with a reason (`run_held`), never queued. The control service keeps each session apart (per-session nonce,
    /// dirs, workers) and every path a run writes is keyed by its own run id, which is what makes concurrent runs safe,
    /// also in one project; the caps bound what runs at once.
    ///
    /// Every live run must still have its pinned project (the guarded record, never the worker-writable `.git`): the
    /// Director-General and the Runs list place each run by it, so a live run with none refuses the start, fail closed.
    fn within_caps(&self, workers: u32) -> Result<(), Value> {
        // A worker count no start may ask for is a bad request, never a full ceiling (#80 review).
        if !(1..=16).contains(&workers) {
            return Err(invalid("maxInFlight", "must be 1 to 16"));
        }
        self.reap_locked();
        let active: Vec<caps::Active> = {
            let runs = lock(&self.runs);
            let per = lock(&self.run_workers);
            let mut v = Vec::new();
            for (s, r) in runs.iter().filter(|(s, _)| self.sup.is_running(s).unwrap_or(false)) {
                let Some(project) = self.pinned_project(&r.run_id).filter(|p| crate::projects::contract::valid_project_id(p)).map(PathBuf::from) else {
                    return Err(fail("project_not_recorded", "a run in progress has no recorded project, so a new start cannot be checked against it"));
                };
                v.push(caps::Active { project, workers: per.get(s).copied().unwrap_or(caps::DEFAULT_RUN_WORKERS), run_id: Some(r.run_id.clone()).filter(|id| !id.is_empty()) });
            }
            v
        };
        // Core runs (a seated proposal's, under its lead) count beside classic runs, so neither kind can start over the other.
        let active: Vec<caps::Active> = active.into_iter().chain(self.lead_runs.active()).collect();
        let limits = *lock(&self.limits);
        caps::check(limits, &active, workers).map_err(|h| h.to_json())
    }

    /// The run caps and their bounds.
    pub fn run_limits(&self) -> Res {
        Ok(lock(&self.limits).to_json())
    }

    /// Set the app-wide run cap (1 to 4). Running work is never stopped: a lower cap only holds new starts.
    pub fn set_run_limits(&self, max_runs: u32) -> Res {
        let l = caps::RunLimits::with_max_runs(max_runs)?;
        *lock(&self.limits) = l;
        Ok(l.to_json())
    }

    /// Runs in progress: classic runs whose PTY is still open, and core runs whose lead is still watched.
    pub fn active_run_count(&self) -> usize {
        lock(&self.runs).keys().filter(|s| self.sup.is_running(s).unwrap_or(false)).count() + self.lead_runs.active().len()
    }

    /// App quit (`RunEvent::Exit`), in order: the Director-General's asks end; every core run's lead is refused new
    /// runs, killed and never restarted (`shutdown_leads`), so no lead calls `dispatch_worker` or `integrate` while its
    /// tickets end; every core ticket ends `abandoned` (`app_quit`) with its line written and its descendants swept;
    /// then every supervisor session is killed and reaped. Bounded: a lead not gone within `LEAD_SHUTDOWN_WAIT`, or a
    /// ticket not done within `QUIT_TICKETS`, is left to the supervisor's kill.
    pub fn quit(&self) {
        self.shutdown_lead();
        self.shutdown_leads(Self::LEAD_SHUTDOWN_WAIT);
        self.workers.quit(QUIT_TICKETS);
        self.sup.shutdown();
    }

    /// The lifecycle report's `swept`: `at_startup` (an earlier app life's workers, killed before any agent could start)
    /// and `after_attempts` (descendants that left their worker's group, killed when its attempt ended).
    pub fn swept_report(&self) -> Value {
        let s = self.workers.startup_swept();
        let (killed, survived) = self.workers.runtime_swept();
        json!({"at_startup": s, "after_attempts": {"killed": killed, "survived": survived}, "other_instance": self.other_instance(), "crash_reconcile": self.reconciled})
    }

    /// After a clean quit: the ledger's shell records are dropped (every shell was reaped, nothing to recover). Only
    /// the app holding the instance locks does this. A second instance's quit leaves the first app's ledger alone,
    /// and does not rewrite it in a race with that app's records.
    pub fn clear_ledger_on_quit(&self) {
        if !self.other_instance() {
            self.owned.clear();
        }
    }

    /// Another app instance holds this data folder or the account's worktree folder: this one sweeps nothing and
    /// starts no agent.
    pub fn other_instance(&self) -> bool {
        self._instance.is_none()
    }

    /// The control watcher and the Lead socket, started only by the app holding the instance locks (#177 review). A
    /// second app on the same data folder would tick the first app's live pending actions (recording refusals, expiries
    /// and acks in the shared ledger, twice when both settle the same ack), and binding would unlink the first app's
    /// socket so its Director-General's tool calls reach a service with none of its sessions. `None`: nothing started,
    /// the socket left as it was. A bind failure is noted and the watcher still runs.
    pub fn serve_control(&self) -> Option<crate::control::service::Watcher> {
        if self.other_instance() {
            self.note("control_not_served_other_instance", &[]);
            return None;
        }
        let watcher = crate::control::service::spawn_watcher(self.control.clone(), Duration::from_secs(1));
        match crate::control::socket::bind(&crate::control::socket_path(&self.data)) {
            Ok(listener) => {
                let svc = self.control.clone();
                // The run leads' vajra-run calls are routed to this registry, never behind `control` (ADR-16 16.5).
                let runs = self.run_leads.clone();
                // SAFETY: getuid has no preconditions and cannot fail.
                let uid = unsafe { libc::getuid() };
                std::thread::spawn(move || crate::control::socket::serve(listener, svc, runs, uid));
            }
            Err(e) => {
                eprintln!("vajra-desktop: control socket: {e}");
                self.note("control_socket_failed", &[]);
            }
        }
        Some(watcher)
    }

    /// The active run groups for diagnostics: stream id and the pid of the group leader.
    pub fn active_run_diags(&self) -> Vec<crate::lifecycle_report::RunDiag> {
        let mut v: Vec<_> = lock(&self.runs)
            .keys()
            .filter(|s| self.sup.is_running(s).unwrap_or(false))
            .filter_map(|s| Some(crate::lifecycle_report::RunDiag { stream: s.clone(), pid: self.sup.pid(s).ok()? }))
            .collect();
        v.sort_by(|a, b| a.stream.cmp(&b.stream));
        v
    }

    /// End the control session once its run's PTY exited, so the Lead cannot
    /// queue to its workers (their messages expire). The run stays in `runs`:
    /// its crew view still reads its workers.
    pub fn reap_runs(&self) {
        self.check_codex_leads();
        // A launch in flight owns the session it just took; it reaps itself.
        // The guard stays bound until `reap_locked` returns, so a launch cannot install a session in between. The same
        // guard covers failure detection: a resume installs its session under this lock, so it cannot put a fresh
        // process under a stream between the snapshot of the old run and the kill, and the kill never lands on it.
        let _guard = match self.launching.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::WouldBlock) => return,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        };
        self.end_errored_runs();
        self.reap_locked();
    }

    /// A live run whose workflow has returned an error result (an ask it refuses, say) is doing nothing: its session
    /// sits at the prompt and would hold the project for ever. Record the reason, then end the session so the hold is
    /// released. The result file is worker-writable (it sits in the user's Claude projects folder, not the app's guarded
    /// one), so a forged one can end that run's own session and leave a false reason, and nothing else: the folder is
    /// per session, so it can never end another run. That is no new capability: a worker that can write there with the
    /// sandbox off can already signal its own session. Tracked for later: also require the session to have been quiet.
    pub(super) fn end_errored_runs(&self) {
        let live: Vec<(String, Run)> = lock(&self.runs).iter().filter(|(s, _)| self.sup.is_running(s).unwrap_or(false)).map(|(s, r)| (s.clone(), r.clone())).collect();
        if live.is_empty() {
            return;
        }
        let Ok(allow) = self.allow() else { return };
        for (stream, r) in live {
            let Some(since) = self.read_run_started(&r.run_id) else { continue };
            let e = runindex::Entry { campaign: r.campaign.clone(), session_id: r.session_id.clone(), run_id: r.run_id.clone(), cwd: r.cwd.clone(), lead_session_id: None, provider: None };
            if let Ok(Some(msg)) = wfresult::failed_for(&allow, &self.workflows_dir(&e), since) {
                self.write_run_failure(&r.run_id, &msg);
                let _ = self.sup.kill(&stream);
            }
        }
    }

    /// Runs this app started whose workflow ended in error, newest last, with the reason in plain words.
    pub fn run_failures(&self) -> Res {
        self.reap_runs();
        let mut out: Vec<Value> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        // The index is worker-writable: it only says WHICH run ids to look at. The campaign comes from the guarded run
        // record (a row with none is skipped), so an index line can never move one run's failure onto another's view.
        // Newest first: the first run seen for a campaign is its CURRENT attempt (a resume keeps the campaign and gets a
        // fresh run id). Only that attempt's failure is listed, so a later attempt that is running or succeeded hides an
        // earlier failure. This covers every engine, resumable or not, unlike the resume targets.
        let mut campaigns = std::collections::HashSet::new();
        for e in runindex::entries(&self.data.join("runs.jsonl")).into_iter().rev().take(50) {
            if !crate::ids::valid_run_id(&e.run_id) || !seen.insert(e.run_id.clone()) {
                continue;
            }
            let Some((_, _, campaign, _)) = self.read_run_record(&e.run_id) else { continue };
            if !campaigns.insert(campaign.clone()) {
                continue;
            }
            let Some(m) = self.read_run_failure(&e.run_id) else { continue };
            out.push(json!({"run_id": e.run_id, "campaign": campaign, "message": m, "project": self.pinned_project(&e.run_id)}));
        }
        out.reverse();
        Ok(json!({"runs": out}))
    }

    /// bhishma MUST (S12): each running plain Codex Lead's first turn is read back like a worker's. Its own session file
    /// (named by the launch's marker) must show the Vajra dirs denied under the profile, or the Lead is ended, with the
    /// reason on its stream. A Lead whose first turn never shows within `LEAD_PROOF_WAIT` is ended too. Runs on every
    /// busy tick (`LIVE_WAIT`), so a failing Lead runs at most about that long after its first turn starts.
    pub fn check_codex_leads(&self) {
        use crate::adapter::profiles::{LeadVerdict, codex_lead_verdict_among};
        let pending: Vec<(String, LeadCheck)> = lock(&self.lead_checks).iter().map(|(s, c)| (s.clone(), c.clone())).collect();
        // ADR-15 D5a: the markers of the other live plain Codex Leads, whose own session files may sit in the same
        // project. A Lead that ended keeps its marker while any read-back is still pending (PR 326 review): a pending
        // Lead's window can still list the ended sibling's session file, and without its marker that file would read as
        // unmarked and end a healthy Lead. Once no check is pending, ended Leads drop out and excuse no file.
        // A marker whose launch is still in flight (no stream yet) is never pruned.
        if pending.is_empty() {
            lock(&self.lead_markers).retain(|_, s| s.as_deref().is_none_or(|s| self.sup.is_running(s).unwrap_or(false)));
        }
        #[cfg(test)]
        if let Some(h) = lock(&self.lead_scan_hook).take() {
            h(self);
        }
        for (stream, c) in pending {
            if !self.sup.is_running(&stream).unwrap_or(false) {
                lock(&self.lead_checks).remove(&stream);
                continue;
            }
            use crate::providers::effective::{LEAD_FILES_CAP, lead_rollouts};
            let found = lead_rollouts(&c.codex_home, c.since);
            // Siblings are read after the scan (PR 326 review): a Lead's marker is published before it is spawned, so
            // any sibling session file the scan saw already has its marker here, even one launched mid-pass.
            let siblings: Vec<PathBuf> = lock(&self.lead_markers).keys().filter(|p| **p != c.marker).cloned().collect();
            let waited = |d: Duration| c.since.elapsed().is_ok_and(|e| e >= d);
            let verdict = if found.created > LEAD_FILES_CAP {
                // #241 re-check L1: fail closed. A Lead launch has no reason to see this many new Codex sessions in its
                // read-back window, and judging only the newest would let a flood push the Lead's real file out of view.
                LeadVerdict::NotApplied(format!("more than {LEAD_FILES_CAP} Codex sessions started since the Lead did, so its own session can't be picked out to check its Vajra profile"))
            } else {
                match codex_lead_verdict_among(&found.files, &c.want, &c.marker, &siblings) {
                    // After Applied, a pass that no longer finds the marked file means it vanished or changed.
                    LeadVerdict::Pending if c.after_applied.is_some() => {
                        LeadVerdict::NotApplied("the Lead's Codex session file vanished or changed right after its Vajra profile was shown in force".into())
                    }
                    LeadVerdict::Pending if !found.sessions_seen && waited(LEAD_NO_SESSIONS_WAIT) => LeadVerdict::NotApplied(
                        "Codex keeps its session files somewhere Vajra doesn't look (no sessions folder in the Codex home), so the Lead's Vajra profile can't be shown in force".into(),
                    ),
                    LeadVerdict::Pending if waited(LEAD_PROOF_WAIT) => {
                        LeadVerdict::NotApplied("the Lead's Codex session file never showed its first turn, so its Vajra profile can't be shown in force".into())
                    }
                    v => v,
                }
            };
            match verdict {
                LeadVerdict::Pending => {}
                LeadVerdict::Applied => {
                    let mut checks = lock(&self.lead_checks);
                    match c.after_applied {
                        None => {
                            if let Some(e) = checks.get_mut(&stream) {
                                e.after_applied = Some(LEAD_RECHECKS);
                            }
                            drop(checks);
                            self.note("lead_profile_applied", &[]);
                        }
                        Some(0) | Some(1) => {
                            checks.remove(&stream);
                        }
                        Some(n) => {
                            if let Some(e) = checks.get_mut(&stream) {
                                e.after_applied = Some(n - 1);
                            }
                        }
                    }
                }
                LeadVerdict::NotApplied(why) => {
                    lock(&self.lead_checks).remove(&stream);
                    let _ = self.sup.kill(&stream);
                    let _ = self.bus.push(&stream, &format!("\r\nVajra ended this Codex Lead ({}): {why}\r\n", crate::adapter::profiles::PROFILE_NOT_APPLIED));
                    self.note("lead_profile_not_applied", &[]);
                }
            }
        }
    }

    fn reap_locked(&self) {
        let ended: Vec<String> = lock(&self.runs)
            .iter()
            .filter(|(s, _)| !self.sup.is_running(s).unwrap_or(false))
            .map(|(_, r)| r.session_id.clone())
            .collect();
        let mut svc = lock(&self.control);
        for id in ended {
            if svc.has_session(&id) {
                svc.end_session(&id);
            }
        }
        drop(svc);
        // Forget the worker counts of runs that ended, here and not only on the next start (#80 review), so the map is
        // bounded by the runs still going. The run itself stays in `runs` for its crew view.
        let runs = lock(&self.runs);
        lock(&self.run_workers).retain(|s, _| runs.contains_key(s) && self.sup.is_running(s).unwrap_or(false));
    }

    /// Take the control session, build the argv with its nonce, spawn. A
    /// failed build or spawn ends the session again, so nothing is left live.
    pub fn launch(
        &self,
        session_id: &str,
        run_id: &str,
        campaign: &str,
        cwd: &Path,
        argv: impl FnOnce(&str) -> Result<Vec<String>, Value>,
        rotate: bool,
    ) -> Res {
        self.launch_engine(Engine::Claude, session_id, run_id, campaign, cwd, argv, rotate, caps::DEFAULT_RUN_WORKERS)
    }

    /// `launch` for the chosen provider: the session is recorded with it so a later resume knows which CLI ran it.
    #[allow(clippy::too_many_arguments)]
    pub fn launch_engine(
        &self,
        engine: Engine,
        session_id: &str,
        run_id: &str,
        campaign: &str,
        cwd: &Path,
        argv: impl FnOnce(&str) -> Result<Vec<String>, Value>,
        rotate: bool,
        workers: u32,
    ) -> Res {
        self.launch_kind(session_id, run_id, campaign, cwd, argv, rotate, true, engine, workers)
    }

    /// `workflow` is false only for the approval-only resume (ADR-14), which starts no new `vajra-deliver`: its run id
    /// is not a workflow identity, so plan ids keep naming the run of the workflow that produced the plan.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn launch_kind(
        &self,
        session_id: &str,
        run_id: &str,
        campaign: &str,
        cwd: &Path,
        argv: impl FnOnce(&str) -> Result<Vec<String>, Value>,
        rotate: bool,
        workflow: bool,
        engine: Engine,
        workers: u32,
    ) -> Res {
        // ADR 16.6: no agent launches without the startup git baseline.
        self.workers.refuse()?;
        let _one = lock(&self.launching);
        let _quiet = self.engine_quiet()?;
        // bhishma-332 L1 and bhishma on #337 (L1, L2): the Start checks, under the launching lock so the check and the
        // spawn are one step. Every launch of this engine passes here: a start, a resume and the approval-only resume.
        // A Claude launch is the classic engine's; a plain Codex one is checked by its own harness (D2, `GateKind::plain`).
        self.start_gate(GateKind::plain(engine, self.plain_codex_own_gate()))?;
        // A session whose process is already running is never launched again: `start_session` would replace its live control
        // session and `resume_session` would rotate its nonce before the spawn is refused, leaving the original run without
        // its control session. Checked under the launching lock, before anything is read or changed (#80 review).
        if self.sup.is_running(&format!("run-{session_id}")).unwrap_or(false) {
            return Err(fail("session_running", "this session is already running; stop it before starting it again"));
        }
        // FG-02c (decision Q1): a run starts only in a project's folder; nothing makes one silently. The run's project: pinned
        // before any worker of it can touch the repo's `.git` (#80 review). Another run in it never holds this one (D5a).
        let (loc, project) = self.launch_project(cwd)?;
        self.within_caps(workers)?;
        // Before any control state changes: which adapter this run is on, and the guarded record with the exact (location,
        // project) checked above. If either cannot be written the launch is refused with the session's control state and
        // nonce untouched: a resume never guesses the provider from the worker-writable index, and a run without its pin
        // could never be held to its project (#80 review).
        if self.record_run_provider(run_id, engine).is_err() {
            return Err(fail("io", "could not record the run's provider"));
        }
        if self.record_run_pinned(run_id, cwd, &loc, Some(&project.id), session_id, campaign, workflow, ids::unix_now() as i64).is_err() {
            return Err(fail("io", "could not record the run's project"));
        }
        // A resume of this campaign counts at the same maxInFlight (#80 review). Written before anything spawns and refused
        // on failure: without it a resume would count at the default and could pass the worker ceiling (#109 review).
        if workflow && self.record_run_workers(run_id, workers).is_err() {
            return Err(fail("io", "could not record the run's worker count"));
        }
        // The nonce this session had before a resume rotates it: after an app restart only the session's nonce file
        // still knows it, and the Run lead's transcript carries it (bhishma on #300, L2). Kept in the run's redactor.
        let mut before: Option<String> = None;
        let nonce = {
            let mut svc = lock(&self.control);
            ctl(svc.start_session(session_id, run_id))?;
            if rotate {
                before = svc.nonce(session_id).map(str::to_string);
            }
            // The run's project's Director-General sees and steers it (ADR-15 2.3).
            if let Err(e) = svc.set_project(session_id, &project.id) {
                svc.end_session(session_id);
                return Err(e.to_json());
            }
            let n = if rotate { ctl(svc.resume_session(session_id)) } else { Ok(svc.nonce(session_id).unwrap_or_default()) };
            match n {
                Ok(n) => n.to_string(),
                Err(e) => {
                    svc.end_session(session_id);
                    return Err(e);
                }
            }
        };
        let stream = format!("run-{session_id}");
        let mut nonces = lock(&self.runs).get(&stream).map(|r| r.nonces.clone()).unwrap_or_default();
        nonces.add(before.as_deref());
        nonces.add(Some(&nonce));
        let mut framed = false;
        let spawned = argv(&nonce).and_then(|mut argv| {
            // A Run lead can take a Director-General relay only when it was told how to read one (bhishma steer verdict
            // M6, M7): a Claude launch whose argv carries the fixed framing. Read from the argv itself, so the flag can
            // never say "framed" for a launch that was not.
            framed = engine == Engine::Claude && argv.windows(2).any(|w| w[0] == "--append-system-prompt" && w[1] == argv::RUN_LEAD_FRAMING);
            // #186 L1: a Claude launch (a classic run, its resume, an approve-resume) runs the file chosen here. The bare
            // word is resolved once, on the dirs the supervisor's PATH is made of, pinned, and passed as an absolute
            // argv[0]; the supervisor checks the pin again right before the exec. Identity only, no version gate.
            let pin = if engine == Engine::Claude && argv.first().map(String::as_str) == Some("claude") {
                let dirs = self.provider_dirs.clone().unwrap_or_else(crate::vajra::preflight::path_dirs);
                let bin = crate::vajra::preflight::find_on_path("claude", &dirs).ok_or_else(|| fail("spawn_failed", "claude was not found on your PATH"))?;
                let pin = crate::sessions::BinPin::of(&bin).map_err(|e| fail("spawn_failed", e))?;
                argv[0] = bin.to_str().ok_or_else(|| fail("spawn_failed", "the claude path is not UTF-8"))?.to_string();
                Some(pin)
            } else {
                None
            };
            let spec = SpawnSpec { argv, cwd: cwd.to_path_buf(), rows: PTY_ROWS, cols: PTY_COLS, redact: nonces.clone(), extra_env: Vec::new() };
            let r = match pin {
                Some(pin) => self.sup.spawn_pinned(&stream, spec, pin),
                None => self.sup.spawn(&stream, spec),
            };
            r.map_err(|e| fail(if e == crate::sessions::SessionError::BinaryChanged { crate::adapter::profiles::CLAUDE_CHANGED.reason } else { "spawn_failed" }, e))
        });
        if let Err(e) = spawned {
            lock(&self.control).end_session(session_id);
            return Err(e);
        }
        lock(&self.control).set_steerable(session_id, framed);
        // V162-1: a classic run's harness is no Service root. The app gives it no `--mcp` server, and its workers run in
        // its own process, so their shells descend from it: as a root it served every worker tool the steering surface,
        // and one prompt-injected worker could message, redirect or stop its siblings. Nothing in its tree is served.
        lock(&self.run_workers).insert(stream.clone(), workers);
        lock(&self.runs).insert(
            stream.clone(),
            Run { session_id: session_id.into(), run_id: run_id.into(), campaign: campaign.into(), cwd: cwd.to_path_buf(), nonces },
        );
        // The app's loop may be at rest, waiting on the bus with no timer: tell it a run is live now.
        self.bus.wake();
        // Remember which session ran this campaign, so it can be resumed into the same session after a restart.
        let entry = runindex::Entry { campaign: campaign.into(), session_id: session_id.into(), run_id: run_id.into(), cwd: cwd.to_path_buf(), lead_session_id: None, provider: Some(engine.id().to_string()) };
        if runindex::append(&self.data.join("runs.jsonl"), &entry).is_err() {
            self.note("run_index_failed", &[]);
        }
        self.note_run(&project, run_id, campaign, engine);
        Ok(json!({"stream": stream, "session_id": session_id, "run_id": run_id, "campaign": campaign}))
    }

    /// The session and directory to resume each campaign this app started: `claude --resume` needs the prior session
    /// id, and campaign state does not hold it. A campaign started elsewhere (a terminal) is simply absent, and so is
    /// one whose directory no longer exists.
    pub fn resume_targets(&self) -> Res {
        let targets: serde_json::Map<String, Value> = runindex::latest(&self.data.join("runs.jsonl"))
            .into_iter()
            .filter(|(_, e)| e.cwd.is_dir())
            // Only a provider that can resume is offered: a Codex run's app-made id means nothing to `codex resume`.
            .map(|(k, e)| {
                // The guarded record decides; the index line's own `provider` is a worker-writable hint and is not used.
                let engine = self.read_run_provider(&e.run_id).unwrap_or(Engine::Claude);
                (k, engine, e)
            })
            .filter(|(_, engine, _)| adapter_for(*engine).capabilities().resume)
            .map(|(k, engine, e)| (k, json!({"session_id": e.session_id, "run_id": e.run_id, "cwd": e.cwd.to_string_lossy(), "provider": engine.id()})))
            .collect();
        Ok(json!({"targets": targets}))
    }

    /// The provider a start or resume runs on: the id the caller passed (the effective `agent` preference), else
    /// `claude`. A provider that is unknown or not installed is refused. There is never a fallback to another one,
    /// and a login that cannot be checked does not block (the CLI itself says if it is signed out).
    fn chosen_engine(&self, requested: Option<&str>) -> Result<Engine, Value> {
        let id = requested.unwrap_or("claude");
        let engine = Engine::from_id(id).ok_or_else(|| invalid("provider", "must be claude or codex"))?;
        if !self.provider_probe().installed(engine) {
            return Err(fail("provider_not_installed", format!("{id} is not installed; install it or choose another provider")));
        }
        Ok(engine)
    }

    /// The absolute codex binary a Codex Lead launches (bhishma #216 Low 1: never the bare word looked up again).
    fn codex_for_lead(&self) -> Result<PathBuf, Value> {
        use crate::providers::detect::Probe;
        self.provider_probe().find("codex").ok_or_else(|| fail("provider_not_installed", "codex is not installed; install it or choose another provider"))
    }

    fn provider_probe(&self) -> crate::providers::detect::System {
        crate::providers::detect::System::new(self.provider_dirs.clone().unwrap_or_else(preflight::path_dirs)).with_home(self.home.clone())
    }

    /// `provider_list` (`vajra.providers/1`): every adapter with its install state, version, capabilities and the
    /// CLI's own login check. Read-only; a missing or broken CLI is a row, not an error.
    pub fn provider_list(&self) -> Res {
        let l = crate::providers::detect::list(&self.provider_probe());
        let v = serde_json::to_value(&l).map_err(|e| fail("internal", e))?;
        *lock(&self.provider_cache) = Some(l);
        Ok(v)
    }

    /// `setup_list` (`vajra.harness_setup/1`): Settings > Providers > Set up. Each catalog harness's state (installed,
    /// installed but not runnable yet, broken, or the vendor's own install steps) and the engine-scripts row. Read-only:
    /// it runs `--version` only, installs nothing, and stores no output.
    pub fn setup_list(&self) -> Res {
        // A folder created since the app started (a new Homebrew or npm bin) is found without a restart. Rate limited and
        // single-flight in `userpath`; a test that pins `provider_dirs` never runs a login shell.
        if self.provider_dirs.is_none() {
            crate::userpath::refresh(&self.home);
        }
        let engine = self.allow().ok().is_some_and(|a| a.resolve(&a.workflow_path()).is_ok()) && self.bridge.scripts_dir.join("vajra-doctor.sh").is_file();
        let marks = crate::providers::install::marks::Marks::at(&self.data);
        let mut l = crate::providers::setup::list_marked(&self.provider_probe(), engine, &marks);
        use crate::providers::install::engine::{extras, flow, placed};
        l.engine = crate::providers::setup::engine_row(engine, flow::installing(&self.home), flow::interrupted(&self.data), &marks);
        use crate::providers::install::engine::manual::Source;
        let line = self.engine_line();
        l.engine.command = line.command;
        let repair = self.placement_restore_bundle();
        let shipped = repair.as_ref().map(|(shipped, _)| shipped);
        let repair_block = repair.as_ref().and_then(|(_, block)| *block);
        if let Some(missing) = extras::agents_missing(&self.home, &self.data, shipped) {
            l.engine.agents_missing = Some(missing.count);
            l.engine.agents_to_restore = missing.restore;
            l.engine.required_agents_to_restore = missing.required_restore;
            l.engine.agents_occupied = missing.occupied;
            l.engine.agents_manual_restore = missing.manual_restore;
            l.engine.required_agents_manual_restore = missing.required_manual_restore;
        } else if let Some(bundle) = shipped {
            (l.engine.agents_to_restore, l.engine.agents_occupied) =
                extras::recorded_agent_restores(&self.home, &self.data, bundle);
        }
        l.engine.placement_repair_allowed = shipped.is_some();
        l.engine.placement_repair_block = repair_block;
        for (restore, manual) in [
            (&mut l.engine.agents_to_restore, &mut l.engine.agents_manual_restore),
            (&mut l.engine.required_agents_to_restore, &mut l.engine.required_agents_manual_restore),
        ] {
            let (available, unavailable) = std::mem::take(restore).into_iter()
                .partition(|name| shipped.is_some_and(|bundle| bundle.agents.contains_key(name)));
            *restore = available;
            manual.extend(unavailable);
        }
        if !l.engine.agents_to_restore.is_empty() && (repair_block.is_some() || !placed::engine_destination_writable(&self.home)) {
            l.engine.agents_occupied.append(&mut l.engine.agents_to_restore);
            l.engine.agents_occupied.sort();
            l.engine.agents_occupied.dedup();
            l.engine.required_agents_to_restore.clear();
        }
        let (available, unavailable) = placed::missing_skills(&self.home, &self.data).into_iter()
            .partition::<Vec<_>, _>(|name| shipped.is_some_and(|bundle| bundle.skills.contains_key(name)));
        (l.engine.skills_to_restore, l.engine.skills_occupied) = available.into_iter()
            .partition(|name| repair_block.is_none() && placed::skill_destination_vacant(&self.home, name));
        l.engine.skills_manual_restore = unavailable;
        l.engine.placed = placed::status(&self.home, &self.data);
        (l.engine.line, l.engine.reason) = match line.source {
            Source::Bundled | Source::SkillsCopy => (Some(line.source.wire()), None),
            Source::Leftover | Source::Unavailable => (None, (!l.engine.installed).then_some(line.source.wire())),
        };
        serde_json::to_value(l).map_err(|e| fail("internal", e))
    }

    /// The Terminal line that installs the engine by hand (red team G2 M1): from the engine bundled in this app when
    /// the build pinned it and nothing is at the skills folder yet, the catalog's command when a copy with an installer
    /// is already there, else no line (walkthrough F2).
    fn engine_line(&self) -> crate::providers::install::engine::manual::Line {
        let fallback = crate::providers::catalog::catalog().map_or_else(|_| preflight::INSTALL_CMD.to_string(), |c| c.engine_scripts.manual_command.clone());
        let resources = lock(&self.resources).clone();
        crate::providers::install::engine::manual::line(&self.home, resources.as_deref(), &crate::providers::install::engine::Pin::built(), &fallback)
    }

    /// Set the app bundle's resources folder (where the packed engine is). The window does this once at start.
    pub fn set_resources(&self, dir: PathBuf) {
        *lock(&self.resources) = Some(dir);
    }

    /// D7, bhishma C7: the engine install is on only once the security review verified it in the catalog. Checked by
    /// `setup_plan`, `setup_consent` and `setup_run` alike, in the core.
    fn engine_gate() -> bool {
        crate::providers::catalog::catalog().is_ok_and(|c| c.engine_scripts.verified())
    }

    fn placement_restore_bundle(&self) -> Option<(crate::providers::install::engine::extras::Shipped, Option<&'static str>)> {
        use crate::providers::install::engine::{bundle, extras, flow, place, workflows, Pin};
        if !Self::engine_gate() {
            return None;
        }
        let uid = place::uid();
        let destination = place::Place::open_existing(&self.home, &self.data, uid).ok()?;
        if matches!(destination.found(), place::Found::UserCopy) {
            return None;
        }
        let resources = lock(&self.resources).clone()?;
        let built_pin = Pin::built();
        let pin = &built_pin;
        #[cfg(test)]
        let pin = self.restore_bundle_pin.as_ref().unwrap_or(pin);
        let engine = bundle::load(&resources, pin).ok()?;
        let repair_block = flow::state_safe(&self.home, uid)
            .and_then(|()| destination.check_staging())
            .and_then(|()| destination.workflows_snapshot(uid, &workflows::shipped(&engine)).map(|_| ()))
            .err();
        Some((extras::shipped(&engine), repair_block))
    }

    /// The terminal registry's liveness check (main.rs owns the registry). D7: the engine install counts a live user
    /// terminal as the engine being in use.
    pub fn set_terminals_live(&self, live: Arc<dyn Fn() -> bool + Send + Sync>) {
        *lock(&self.terminals_live) = Some(live);
    }

    /// Held by a user terminal while it opens. None while an engine install runs: the open is refused, so no shell
    /// starts on an engine that is being replaced (Codex P1 on #213).
    pub fn terminal_open_guard(&self) -> Option<std::sync::RwLockReadGuard<'_, ()>> {
        match self.engine_excl.try_read() {
            Ok(g) => Some(g),
            Err(std::sync::TryLockError::Poisoned(p)) => Some(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    /// A run launch's share of the engine exclusion (Codex P1 on #213): held from the launch's checks until the run
    /// is counted, so an engine install can't start between them, and no run launches while an install runs.
    pub(super) fn engine_quiet(&self) -> Result<std::sync::RwLockReadGuard<'_, ()>, Value> {
        self.terminal_open_guard().ok_or_else(|| fail("engine_installing", "the engine is being installed; start again when Set up finishes"))
    }

    /// Fails closed: with no terminal registry wired the engine cannot see user terminals, so it counts as in use.
    fn terminals_live(&self) -> bool {
        let live = lock(&self.terminals_live).clone();
        live.is_none_or(|f| f())
    }

    /// Hand `f` the engine install's view of this app: the home, data and resources folders, the compiled-in pin, the
    /// system tools and what counts as busy (C8: an active run, any live session but a Setup one, an open campaign, a
    /// live user terminal).
    fn with_engine<R>(&self, f: impl FnOnce(&crate::providers::install::engine::flow::Machine) -> R) -> Result<R, &'static str> {
        use crate::providers::install::engine::{flow, Pin};
        let resources = lock(&self.resources).clone().ok_or("engine_not_bundled")?;
        let (pin, tools) = (Pin::built(), flow::Tools::system());
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let busy = || self.active_run_count() > 0 || self.sup.any_running_besides_setup() || flow::campaign_open(&self.home) || self.terminals_live();
        Ok(f(&flow::Machine { home: &self.home, data: &self.data, resources: &resources, pin: &pin, tools: &tools, uid, busy: &busy }))
    }

    /// `setup_plan` for the engine: the plan, or why it is Install it yourself. Read only.
    fn engine_plan(&self) -> Res {
        use crate::providers::install::engine::flow;
        let manual = |code: &str| serde_json::json!({ "schema": SETUP_PLAN_SCHEMA, "id": flow::ID, "manual": code });
        if !Self::engine_gate() {
            return Ok(manual("source_not_verified"));
        }
        Ok(match self.with_engine(flow::plan) {
            Ok(flow::Offer::Plan(p)) => serde_json::json!({ "schema": SETUP_PLAN_SCHEMA, "id": flow::ID, "plan": serde_json::to_value(&p.plan).map_err(|e| fail("internal", e))? }),
            Ok(flow::Offer::Manual(code)) | Err(code) => manual(code),
        })
    }

    /// `setup_run` for the engine: one run at a time, the plan recomputed and required to hash the same as the consent,
    /// then the install under the engine env (HOME pinned, the four root PATH folders only), streamed on `setup-engine`.
    fn engine_run(&self, token: &str) -> Res {
        use crate::providers::install::{engine::flow, env, marks::Marks, run};
        if !Self::engine_gate() {
            return Err(fail("source_not_verified", "the engine install is Install it yourself"));
        }
        let _running = self.consents.begin(flow::ID).map_err(|e| fail(e.code(), "setup refused"))?;
        // No user terminal may open while the engine is replaced; one that is opening now makes this refuse instead.
        let _excl = match self.engine_excl.try_write() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err(fail("engine_in_use", "a terminal is opening")),
        };
        let audit = self.claude.join("vajra/audit.log");
        let done = self
            .with_engine(|m| {
                let prep = match flow::plan(m) {
                    flow::Offer::Plan(p) => p,
                    flow::Offer::Manual(code) => return Err(code),
                };
                self.consents.take(token, flow::ID, &prep.plan.hash, std::time::Instant::now()).map_err(|e| e.code())?;
                let env = env::engine_env(m.home, |k| std::env::var_os(k));
                let marks = Marks::at(m.data);
                let ctx = run::Ctx { sup: &self.sup, env: &env, marks: &marks, audit: &audit, timeout: flow::TIMEOUT, current: &|| None };
                let check = flow::session_check(&env);
                Ok(flow::run(m, &ctx, &prep, &check))
            })
            .and_then(|r| r)
            .map_err(|c| fail(c, "setup refused"))?;
        Ok(serde_json::json!({ "stream": run::stream(flow::ID), "report": done.report, "case": done.case, "backup": done.backup, "kept_skills": done.kept_skills, "kept_agents": done.kept_agents }))
    }

    /// `setup_placed`: the owner's choice on an agent or skill Setup names as changed or removed since an engine
    /// install placed it (bhishma L4, L7, L8). `keep`: it is theirs, Setup stops naming it, and it is never offered
    /// again. `offer`: allow the next install to offer it if it is missing. Updates the app's record and audits
    /// the choice when the Vajra audit log is safe to open.
    pub fn setup_placed(&self, kind: &str, name: &str, action: &str) -> Res {
        use crate::providers::install::engine::{extras, fsat::Dir, place, placed};
        let which = placed::Which::parse(kind).ok_or_else(|| fail("bad_request", "kind is agent or skill"))?;
        let keep = match action {
            "keep" => true,
            "offer" => false,
            _ => return Err(fail("bad_request", "action is keep or offer")),
        };
        if name.is_empty() || name.len() > 256 || name.starts_with('.') || name.contains(['/', '\0']) {
            return Err(fail("bad_request", "not an entry name"));
        }
        if !keep {
            let repair = self.placement_restore_bundle();
            let available = repair.as_ref().is_some_and(|(bundle, _)| match which {
                placed::Which::Agent => bundle.agents.contains_key(name),
                placed::Which::Skill => bundle.skills.contains_key(name),
            });
            if !available {
                return Err(match which {
                    placed::Which::Agent => fail("engine_agent_restore_manual", "Restore this agent manually from your verified engine copy."),
                    placed::Which::Skill => fail("engine_skill_restore_manual", "Restore this skill manually from your verified engine copy."),
                });
            }
            if let Some((_, Some(reason))) = repair {
                let detail = match reason {
                    "engine_state_unsafe" => "Check that the Vajra signing state is a private directory before choosing Add back.",
                    "engine_staging_not_writable" => "Make sure the Vajra staging folder or its existing parent is writable before choosing Add back.",
                    "workflows_link" => "Clear the linked or non-regular Vajra workflow before choosing Add back.",
                    "workflows_not_writable" => "Make sure the workflows folder or its existing parent is writable before choosing Add back.",
                    _ => "Make sure the installed Vajra workflows are accessible before choosing Add back.",
                };
                return Err(fail(reason, detail));
            }
        }
        if !keep && which == placed::Which::Agent {
            if !placed::engine_destination_writable(&self.home) {
                return Err(fail("engine_destination_not_writable", "Make sure the skills folder or its existing parent is writable before choosing Add back."));
            }
            if !extras::agent_destination_vacant(&self.home, name) {
                return Err(fail("agent_destination_occupied", "Make sure the agent path is clear and its folder is writable before choosing Add back."));
            }
        }
        if !keep && which == placed::Which::Skill && !placed::skill_destination_vacant(&self.home, name) {
            return Err(fail("skill_destination_occupied", "Make sure the skill path is clear and its folder is writable before choosing Add back."));
        }
        let found = placed::decide(&self.data, which, name, keep).map_err(|e| fail("io", e))?;
        if !found {
            return Err(fail("not_found", "not an entry Vajra placed"));
        }
        let line = format!("setup id=engine placed kind={kind} action={action}");
        let log = Dir::open_path(&self.home, place::uid())
            .and_then(|home| home.open_dir_path(&[".claude", "vajra"]))
            .and_then(|state| state.open_append("audit.log"));
        if let Ok(log) = log {
            let _ = crate::control::audit::append_line_to(log, "SETUP", &line, std::time::SystemTime::now());
        }
        Ok(serde_json::json!({ "ok": true }))
    }

    /// `setup_plan` (`vajra.setup_plan/1`): the one-click plan for catalog harness `id` (ADR-17 rule 3: the exact
    /// command, source, version, tools, target, needs_admin, notes, scope registry and dependencies), or `manual` with
    /// why it is "Install it yourself". Installs nothing; npm's pack folder is private and removed before this answers.
    pub fn setup_plan(&self, id: &str) -> Res {
        use crate::providers::install::flow;
        if id == crate::providers::install::engine::flow::ID {
            return self.engine_plan();
        }
        let h = crate::providers::catalog::find(id).ok_or_else(|| fail("unknown_harness", "not a catalog harness"))?;
        let answer = |r: Result<Value, &str>| match r {
            Ok(plan) => serde_json::json!({ "schema": SETUP_PLAN_SCHEMA, "id": id, "plan": plan }),
            Err(code) => serde_json::json!({ "schema": SETUP_PLAN_SCHEMA, "id": id, "manual": code }),
        };
        // An unverified source never resolves a tool or runs anything.
        if !h.verified() {
            return Ok(answer(Err("source_not_verified")));
        }
        let offer = flow::offer(h, &flow::Machine::this(&self.home));
        Ok(answer(offer.and_then(|o| serde_json::to_value(&o.plan).map_err(|_| "internal"))))
    }

    /// `setup_consent`: the user clicked Install on the plan whose hash is `hash`. A single-use token bound to {id,
    /// hash}, valid for two minutes; it is never logged or stored.
    pub fn setup_consent(&self, id: &str, hash: &str) -> Res {
        if id == crate::providers::install::engine::flow::ID {
            if !Self::engine_gate() {
                return Err(fail("source_not_verified", "the engine install is Install it yourself"));
            }
        } else {
            crate::providers::catalog::find(id).ok_or_else(|| fail("unknown_harness", "not a catalog harness"))?;
        }
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(fail("bad_hash", "a plan hash is 64 hex digits"));
        }
        Ok(serde_json::json!({ "token": self.consents.mint(id, hash, std::time::Instant::now()) }))
    }

    /// `setup_run`: install `id` with consent `token`. The plan is recomputed and must hash the same; the install
    /// streams on `setup-<id>`, is checked on every exit, rolled back or marked Broken, and audited. Blocks until done.
    pub fn setup_run(&self, id: &str, token: &str) -> Res {
        use crate::providers::install::{flow, run};
        if id == crate::providers::install::engine::flow::ID {
            return self.engine_run(token);
        }
        let h = crate::providers::catalog::find(id).ok_or_else(|| fail("unknown_harness", "not a catalog harness"))?;
        if !h.verified() {
            return Err(fail("source_not_verified", "this harness is Install it yourself"));
        }
        // Read after the install too (a repair counts only if the program runs), so the PATH is refreshed first and
        // the probe is built fresh: a newly linked binary must be found.
        let current = || {
            crate::userpath::refresh(&self.home);
            crate::providers::setup::current(h, &self.provider_probe())
        };
        let audit = self.claude.join("vajra/audit.log");
        let paths = flow::Paths { data: &self.data, audit: &audit };
        let r = flow::run(h, &flow::Machine::this(&self.home), &self.consents, token, &self.sup, paths, &current).map_err(|c| fail(c, "setup refused"))?;
        // The new binary is found without a restart.
        crate::userpath::refresh(&self.home);
        Ok(serde_json::json!({ "stream": run::stream(id), "report": r }))
    }

    /// The CLI's own sign-in for `id`, for a user terminal: only for a catalog harness that is installed and reports a
    /// version. Vajra never sees the token.
    pub fn setup_sign_in_command(&self, id: &str) -> Result<crate::providers::setup::SignInCommand, Value> {
        crate::providers::setup::sign_in(id, &self.provider_probe()).map_err(|e| fail(e.code(), e))
    }

    /// `provider_accounts` (`vajra.provider_accounts/1`): one record per way of running agents, each CLI under its own
    /// login, with the billing the CLI reports and a warning when its own config holds an API key setting that would
    /// bill instead. Read-only; no key, token or config value leaves the machine or this call.
    pub fn provider_accounts(&self) -> Res {
        // Each stored-key account says only whether a key is there (the store has no getter); a Keychain that cannot be
        // asked reads as unknown. This runs when Settings asks, never on the idle path.
        let list = crate::providers::detect::accounts_with_keys(&self.provider_probe(), &|id| self.keys.saved(id).ok());
        serde_json::to_value(list).map_err(|e| fail("internal", e))
    }

    /// `provider_key_saved`: whether a key is stored for `account`. The only thing the core can tell about a key.
    pub fn provider_key_saved(&self, account: &str) -> Res {
        key_state(account, self.keys.saved(account))
    }

    /// `provider_key_save`: store a pasted key once. A second Save is refused (`already_saved`); use Replace.
    pub fn provider_key_save(&self, account: &str, key: String) -> Res {
        let r = crate::providers::keychain::Key::new(key).and_then(|k| self.keys.save(account, k));
        self.key_changed(account, r.is_ok());
        key_state(account, r.map(|()| true))
    }

    /// `provider_key_replace`: overwrite the stored key (or store the first one).
    pub fn provider_key_replace(&self, account: &str, key: String) -> Res {
        let r = crate::providers::keychain::Key::new(key).and_then(|k| self.keys.replace(account, k));
        self.key_changed(account, r.is_ok());
        key_state(account, r.map(|()| true))
    }

    /// `provider_key_remove`: delete the stored key; removing one that is not there is fine.
    pub fn provider_key_remove(&self, account: &str) -> Res {
        let r = self.keys.remove(account).map(|()| false);
        self.key_changed(account, r.is_ok());
        key_state(account, r)
    }

    /// A key was saved, replaced or removed (`ok`: the operation succeeded). The account's old figures are forgotten only
    /// when it did, since a refused or failed one left the key as it was. The metered accounts are looked up again either
    /// way (a failed Replace has already deleted the old key), and if what is shown changed the revisions advance and the
    /// UI is told, so a subscriber does not keep a removed key's usage. What was shown is taken BEFORE the figures are
    /// forgotten: replacing a key keeps the account list, and only the dropped figures differ.
    fn key_changed(&self, account: &str, ok: bool) {
        self.rediscover(ok.then_some(account));
    }

    /// Look the metered accounts up again, forgetting `forget`'s figures in between, and publish a change in what the usage
    /// view shows. The "before" is read first, so dropped figures count as a change even when the account list is the same.
    fn rediscover(&self, forget: Option<&str>) {
        let before = self.provider_usage_cached().fingerprint();
        if let Some(account) = forget {
            self.usage.forget(account);
        }
        self.usage_source.refresh(true);
        if self.provider_usage_cached().fingerprint() != before {
            self.emit_projects(self.bump_all_projects());
        }
    }

    /// Look up which accounts have a stored key (this runs `security`, so never on a cache read) and publish a change in
    /// what the usage view shows. The app calls it once on a background thread at start, so the row appears shortly after
    /// launch without opening the Providers page.
    pub fn discover_usage_accounts(&self) {
        self.rediscover(None);
    }

    /// `provider_usage` (`vajra.provider_usage/1`): each account's use as its own source reports it, or "Not reported".
    /// `page_open` is true while Settings > Providers is open. A key endpoint is called only when that is true or a run is
    /// active, and at most once a minute per account; otherwise the last answer is returned and no call is made.
    pub fn provider_usage(&self, page_open: bool) -> Res {
        // What `project_state` serves now, against what this read leaves in the cache.
        let before = self.provider_usage_cached().fingerprint();
        let active = page_open || self.active_run_count() > 0;
        if active {
            // Account discovery runs here, after `before` was taken from the cache, so a changed account list is a change.
            self.usage_source.refresh(false);
        }
        let now = self.usage_snapshot(active);
        // Only a real change advances the revisions: `project_state` then answers in full with the new usage, and the UI is
        // told through the usual `changed` event. A read that changes nothing (a cache hit, the same figures) moves nothing.
        if now.fingerprint() != before {
            self.emit_projects(self.bump_all_projects());
        }
        serde_json::to_value(now).map_err(|e| fail("internal", e))
    }

    /// The last usage answers, for `project_state`. Never calls out.
    pub(super) fn provider_usage_cached(&self) -> crate::providers::usage::UsageList {
        self.usage_snapshot(false)
    }

    fn usage_snapshot(&self, active: bool) -> crate::providers::usage::UsageList {
        use crate::providers::usage::{Usage, UsageList, USAGE_SCHEMA};
        let (now, read_at) = (std::time::Instant::now(), crate::control::time::iso_secs(std::time::SystemTime::now()));
        // The CLI logins report no windows today, so they read "Not reported".
        let mut usage: Vec<Usage> = ["claude", "codex"].iter().map(|a| Usage::not_reported(a)).collect();
        usage.extend(self.usage_source.accounts().iter().map(|a| self.usage.read(a, active, now, &read_at, self.usage_source.as_ref())));
        UsageList { schema: USAGE_SCHEMA.into(), usage }
    }

    /// The last `provider_list` answer, or `None` before the first. Never runs a process.
    pub fn provider_cached(&self) -> Option<crate::providers::contract::ProviderList> {
        lock(&self.provider_cache).clone()
    }

    /// The workflow takes only a commit sha, so a branch or ref is resolved
    /// through the read-only git bridge first.
    fn resolve_base(&self, cwd: &Path, base: &str) -> Result<String, Value> {
        if argv::is_sha(base) {
            return Ok(base.to_string());
        }
        let args = vec!["rev-parse".into(), "--verify".into(), "--quiet".into(), format!("{base}^{{commit}}")];
        let out = self.bridge.run(&Request::Git { cwd: cwd.to_path_buf(), args }).map_err(|e| fail("io_error", e))?;
        let sha = out.stdout.trim();
        if out.exit() == Some(0) && argv::is_full_sha(sha) {
            Ok(sha.to_string())
        } else {
            Err(invalid("base", "is not a branch or commit in this repository"))
        }
    }

    pub fn start_run(&self, input: RunInput, cwd: &str) -> Res {
        self.start_run_as(input, cwd, None)
    }

    /// `start_run`, optionally under a run id (and its minute) the caller already took with `fresh_run_id`, so the
    /// guarded `seats.json` written before the start names the run that starts.
    pub(super) fn start_run_as(&self, mut input: RunInput, cwd: &str, taken: Option<(u64, String)>) -> Res {
        // Every start reads the project store (the run's project): a refused projects folder says so first (#106 review).
        self.projects_usable()?;
        let cwd = repo_dir(cwd)?;
        argv::validate(&input).map_err(invalid_input)?;
        input.base = self.resolve_base(&cwd, &input.base)?;
        let (now, run_id) = match taken {
            Some(t) => t,
            None => self.fresh_run_id(ids::unix_now())?,
        };
        // Plan #217 L2: checked again just before the launch, for the window since the pick. A fresh run's folder is
        // always the workflow's own new one, never one made beforehand (a resume names its existing campaign).
        if input.campaign.is_none() && self.campaign_name_held(&run_id) {
            return Err(fail("run_id_taken", "a campaign folder for this run id appeared before the start; start again"));
        }
        let session_id = ids::uuid_v4().map_err(|e| fail("io_error", e))?;
        let campaign = input.campaign.clone().unwrap_or_else(|| format!("deliver-{run_id}"));
        let workers = input.max_in_flight;
        let engine = self.chosen_engine(input.provider.as_deref())?;
        let check: std::cell::RefCell<Option<LeadCheck>> = std::cell::RefCell::new(None);
        let pending = PendingMarker::new(&self.lead_markers);
        let r = self.launch_engine(engine, &session_id, &run_id, &campaign, &cwd, |n| {
            if engine == Engine::Claude {
                argv::build_run_argv_at(&input, n, now, &session_id).map_err(invalid_input)
            } else {
                use crate::adapter::profiles;
                // bhishma #216 H1: a Codex Lead never runs without the Vajra dirs denied.
                let mut deny = profiles::vajra_deny_dirs(&self.home, &self.data);
                let profile = profiles::codex_profile_name().map_err(|e| fail("io_error", e))?;
                let real = |p: &Path| p.canonicalize().map_err(|e| fail("io_error", e));
                let (project, tmp, data) = (real(&cwd)?, real(&std::env::temp_dir())?, real(&self.data)?);
                // bhishma MUST (S12): the launch's marker names its session file for the first-turn read-back.
                let marker = profiles::codex_lead_marker(&data, &profile);
                deny.push(marker.clone());
                // Other Leads may run in this project too (ADR-15 D5a): each has its own marker, and each read-back skips
                // only the files its live siblings' markers name (`lead_markers`).
                let codex = self.codex_for_lead()?;
                let a = profiles::codex_run_lead_argv(&codex, &input.ask, &profile, &deny, &project, &tmp).map_err(invalid_input)?;
                // The pty supervisor passes no CODEX_HOME (`sessions::ENV_ALLOW`), so the Lead's Codex writes under ~/.codex.
                let want = profiles::CodexWant { cwd: project, ticket_tmp: tmp, network: false, deny };
                // Published before the spawn (PR 326 review): a sibling's read-back that sees this Lead's file sees
                // its marker too.
                pending.publish(marker.clone());
                #[cfg(test)]
                if PANIC_AFTER_MARKER.with(|p| p.replace(false)) {
                    panic!("test: a panic between publishing the marker and binding it");
                }
                *check.borrow_mut() = Some(LeadCheck { want, marker, codex_home: self.home.join(".codex"), since: std::time::SystemTime::now(), after_applied: None });
                Ok(a)
            }
        }, false, workers);
        let c = check.into_inner();
        let stream = r.as_ref().ok().and_then(|r| r["stream"].as_str().map(str::to_string));
        // A failed launch leaves `pending` armed: its drop takes the marker out, since no Lead runs under it.
        if let (Some(c), Some(stream)) = (c, stream) {
            pending.bind(&stream);
            lock(&self.lead_checks).insert(stream, c);
        }
        drop(pending);
        let r = r?;
        self.note("run_started", &[]);
        Ok(r)
    }

    /// ADR-9 resume: `claude --resume <session_id>` continuing the campaign
    /// through `/vajra-deliver` with a rotated steering nonce (design 5).
    /// The folder the guarded records say `session_id` runs in: `Ok(None)` when no record names it (a legacy session), `Err` when
    /// records of the same session name different folders (the membership is inconsistent, so nothing resumes).
    fn guarded_session_folder(&self, session_id: &str) -> Result<Option<PathBuf>, Value> {
        let real = |p: PathBuf| std::fs::canonicalize(&p).unwrap_or(p);
        let mut found: Option<PathBuf> = None;
        for run in self.recorded_runs() {
            let Some((cwd, sid, _, _)) = self.read_run_record(&run) else { continue };
            if sid != session_id {
                continue;
            }
            // The folder pinned at launch, as stored: re-resolving a recorded path through today's filesystem would follow a symlink
            // planted since. A record from before `cwd_real` existed has nothing better than its own path.
            let cwd = self.read_run_cwd_real(&run).unwrap_or_else(|| real(cwd));
            match &found {
                Some(f) if *f != cwd => return Err(fail("project_membership_inconsistent", "earlier runs of this session were recorded in different folders")),
                Some(_) => {}
                None => found = Some(cwd),
            }
        }
        Ok(found)
    }

    pub fn resume_run(&self, session_id: &str, campaign: &str, cwd: &str, provider: Option<&str>) -> Res {
        self.projects_usable()?;
        let cwd = repo_dir(cwd)?;
        if !ids::valid_session_id(session_id) {
            return Err(invalid("session_id", "must be a canonical uuid"));
        }
        if !bus::valid_stream_id(campaign) {
            return Err(invalid("campaign", "not a campaign slug"));
        }
        // The folder is the guarded records': the one the caller names came from the worker-writable index, and the index's run id
        // is as forgeable as its cwd, so membership is looked up in the guarded records by SESSION, not by the index's run id. A
        // session recorded in a folder is never resumed into another. A session with no guarded record at all is a legacy one
        // (launched before records existed) and is resumed where the caller says.
        if let Some(gcwd) = self.guarded_session_folder(session_id)? {
            // The stored launch-time folder is compared as it is; only the folder the caller names is resolved.
            if gcwd != std::fs::canonicalize(&cwd).unwrap_or_else(|_| cwd.clone()) {
                return Err(fail("resume_cwd_mismatch", "this session was started in a different folder; resume it there"));
            }
        }
        // ADR-9 item 5: every resume is a new run with a fresh UTC id, never the id of an earlier resume.
        let (_, run_id) = self.fresh_run_id(ids::unix_now())?;
        let run_id = run_id.as_str();
        // The run this session belongs to, from the index (a lookup hint) and its guarded provider record: a request for
        // a different provider than the one that ran it is refused, never run on the other.
        let recorded = runindex::latest(&self.data.join("runs.jsonl")).get(campaign).filter(|e| e.session_id == session_id).and_then(|e| self.read_run_provider(&e.run_id));
        if let (Some(rec), Some(asked)) = (recorded, provider) {
            if rec.id() != asked {
                return Err(fail("provider_mismatch", format!("that run was started on {}, not {asked}", rec.id())));
            }
        }
        let engine = self.chosen_engine(provider.or(recorded.map(Engine::id)))?;
        let adapter = adapter_for(engine);
        if !adapter.capabilities().resume {
            return Err(fail("provider_cannot_resume", format!("{} cannot resume a run", engine.id())));
        }
        // Counted at the maxInFlight the campaign's run was started with, not the default (#80 review).
        let workers = self.original_workers(session_id, campaign);
        let r = self.launch_engine(engine, session_id, run_id, campaign, &cwd, |n| {
            adapter.resume_argv(session_id, run_id, campaign, n).map_err(invalid_input)
        }, true, workers)?;
        self.note("run_resumed", &[]);
        Ok(r)
    }

    // ---------------------------------------------------------------- crew

    /// The crew tree for a run. Workers are read from the run session's
    /// `subagents` dir (meta files and workflow journals) when the app knows
    /// the session; the control service is told about them so steering can
    /// address them.
    pub fn crew(&self, slug: &str, run_id: &str) -> Res {
        let run = self.run_by_id(slug, run_id);
        let running = run.as_ref().is_some_and(|(s, _)| self.sup.is_running(s).unwrap_or(false));
        let workers = match &run {
            Some((_, r)) => self.discover_workers(r)?,
            None => Vec::new(),
        };
        let ctx: HashMap<String, (Option<String>, Vec<String>)> = if running {
            let tr = lock(&self.transcripts);
            workers
                .iter()
                .map(|w| {
                    // The newest retained output, not the oldest: an inspector needs the current failure or question.
                    let recent = self.bus.recent(&worker_stream(&w.agent_id), INSPECT_BYTES);
                    let cwd = tr.get(&w.agent_id).and_then(|t| t.cwd()).map(str::to_string);
                    (w.agent_id.clone(), (cwd, recent.iter().map(|l| l.text.to_string()).collect()))
                })
                .collect()
        } else {
            HashMap::new()
        };
        // Only the live run's workers are steering targets; viewing a past run
        // never retargets the control service.
        if let (true, Some((_, r))) = (running, &run) {
            self.publish_workers(&r.session_id, run_id, &workers, &ctx);
        }
        let run_status = if running { Status::InProgress } else { Status::Unknown };
        let lead = run.as_ref().map(|_| run_status);
        // Overlays come from the live control session only; a past run shows none.
        let signals = match (&run, running) {
            (Some((_, r)), true) => lock(&self.control).signals(&r.session_id),
            _ => Signals::default(),
        };
        // The core's own workers come from the app's runtime, when one was built (#151).
        let core = self.workers.core_workers(run_id);
        let node = self.with_reader(|r| Ok(tree::snapshot(r, slug, run_id, lead, run_status, &workers, &core, &signals)))?;
        // The counts come from the cache; due workers are handed to a background thread, never counted here.
        if let (true, Some((_, r))) = (running, &run) {
            let targets = workers
                .iter()
                .filter_map(|w| {
                    let cwd = ctx.get(&w.agent_id)?.0.clone()?;
                    let stamp = self.bus.tail(&worker_stream(&w.agent_id), u64::MAX, 1).head_seq;
                    Some(worker_diff::Target { id: w.agent_id.clone(), cwd, repo: r.cwd.clone(), stamp })
                })
                .collect();
            self.refresh_worker_diffs(targets);
        }
        let mut out = node_json(&node, &|id| self.worker_diffs.get(id));
        // The run's own Run lead transcript, tailed like a worker's: the root (the Run lead's node) names its stream.
        // A run on another provider has no Claude session file to tail: no stream is named, so the pane says the thread
        // is not available instead of waiting on a stream that never fills (#300 review).
        if let Some((_, r)) = &run
            && self.run_lead_readable(r)
            && self.pump_run_lead(r).is_ok()
        {
            out["lead_stream"] = json!(run_lead_stream(&r.session_id));
        }
        Ok(out)
    }

    /// Count the workers that are due on a background thread; returns at once.
    fn refresh_worker_diffs(&self, targets: Vec<worker_diff::Target>) {
        self.worker_diffs.refresh_in_background(&self.bridge, targets);
    }

    fn publish_workers(&self, session_id: &str, run_id: &str, workers: &[Worker], ctx: &HashMap<String, (Option<String>, Vec<String>)>) {
        let infos = workers
            .iter()
            .map(|w| {
                let (cwd, lines) = ctx.get(&w.agent_id).cloned().unwrap_or_default();
                let (task_id, round) = task_meta(run_id, &w.label);
                WorkerInfo {
                    worker: w.clone(),
                    task_id,
                    title: Some(w.label.clone()),
                    round,
                    live: !matches!(w.status, Status::Done | Status::Failed),
                    last_activity: None,
                    cwd,
                    lines,
                }
            })
            .collect();
        lock(&self.control).set_workers(session_id, infos);
        self.workers_published();
    }

    /// Keep the control service's workers and the transcript tails current for every live run, without any UI view
    /// asking: steering and MCP inspect must work while the crew view is closed. Called by the core's own poll loop.
    pub fn refresh_workers(&self) {
        let live: Vec<Run> = lock(&self.runs).iter().filter(|(s, _)| self.sup.is_running(s).unwrap_or(false)).map(|(_, r)| r.clone()).collect();
        for run in live {
            self.refresh_run_workers(&run);
        }
    }

    fn refresh_run_workers(&self, run: &Run) {
        let Ok(workers) = self.discover_workers(run) else { return };
        let ctx: HashMap<String, (Option<String>, Vec<String>)> = {
            let tr = lock(&self.transcripts);
            workers
                .iter()
                .map(|w| {
                    let recent = self.bus.recent(&worker_stream(&w.agent_id), INSPECT_BYTES);
                    let cwd = tr.get(&w.agent_id).and_then(|t| t.cwd()).map(str::to_string);
                    (w.agent_id.clone(), (cwd, recent.iter().map(|l| l.text.to_string()).collect()))
                })
                .collect()
        };
        self.publish_workers(&run.session_id, &run.run_id, &workers, &ctx);
        // bhishma steer verdict M2: no Director-General relay lands while a plan of this run waits for the owner. Read
        // the same guarded way the plan inbox reads it. The live-approval refusal in `approve_plan` is the backstop.
        let entry = runindex::Entry {
            campaign: run.campaign.clone(),
            session_id: run.session_id.clone(),
            run_id: run.run_id.clone(),
            cwd: run.cwd.clone(),
            lead_session_id: None,
            provider: None,
        };
        let waiting = self.waiting(&entry).is_some_and(|w| !w.plans.is_empty());
        lock(&self.control).set_plan_waiting(&run.session_id, waiting);
        if !self.run_lead_readable(run) {
            lock(&self.control).set_run_lead_unreadable(&run.session_id);
        } else if self.pump_run_lead(run).is_ok() {
            let recent = self.bus.recent(&run_lead_stream(&run.session_id), INSPECT_BYTES);
            lock(&self.control).set_run_lead(&run.session_id, recent.iter().map(|l| l.text.to_string()).collect());
        }
    }

    /// Whether the app can read this run's Run lead thread: only a Claude run's, whose session file is named by the
    /// app-made session id. The guarded provider record decides (as for `resume_targets`); a run with no record (one
    /// from an older build) ran on Claude. A Codex run writes its own rollout, which this tail never reads.
    fn run_lead_readable(&self, run: &Run) -> bool {
        self.read_run_provider(&run.run_id).unwrap_or(Engine::Claude) == Engine::Claude
    }

    /// Tail the run's own Run lead transcript (the main session's, beside its `subagents` folder) into its stream, new
    /// bytes only, through the allowlist and redacted with the run's nonces and its control nonce, like a worker's.
    fn pump_run_lead(&self, run: &Run) -> Result<(), Value> {
        let allow = self.allow()?;
        let stream = run_lead_stream(&run.session_id);
        if !bus::valid_stream_id(&stream) {
            return Err(invalid("session_id", "not a stream id"));
        }
        let path = self.claude.join("projects").join(project_slug(&run.cwd)).join(format!("{}.jsonl", run.session_id));
        let mut red = run.nonces.clone();
        // Every live control nonce and the retired ones (bhishma on #300, L2): a nonce a resume rotated out after an
        // app restart is known to nothing else, and the Run lead's transcript still holds it.
        red.absorb(&lock(&self.control).redactor());
        let mut map = lock(&self.lead_transcripts);
        let tr = map.entry(run.session_id.clone()).or_insert_with(|| Transcript::new(Tailer::new(allow, path), Redactor::default()));
        tr.absorb(&red);
        if let Err(e) = tr.pump(&self.bus, &stream) {
            self.note("transcript_read_failed", &[("kind", e.kind() as u64)]);
        }
        Ok(())
    }

    fn discover_workers(&self, run: &Run) -> Result<Vec<Worker>, Value> {
        let allow = self.allow()?;
        let dir = self
            .claude
            .join("projects")
            .join(project_slug(&run.cwd))
            .join(&run.session_id)
            .join("subagents");
        // These files are Claude Code's, outside our control, and journals grow during a run: an over-limit file is
        // skipped (and counted), never loaded; the read itself is also bounded in case it grows after the size check.
        let read = |p: &Path, cap: u64| -> Option<String> {
            use std::io::Read;
            let f = allow.open_allowlisted(p).ok()?;
            if f.metadata().ok()?.len() > cap {
                self.note("worker_file_too_large", &[("limit", cap)]);
                return None;
            }
            let mut s = String::new();
            f.take(cap + 1).read_to_string(&mut s).ok()?;
            (s.len() as u64 <= cap).then_some(s)
        };
        let mut dirs = vec![dir.clone()];
        if let Ok(rd) = std::fs::read_dir(dir.join("workflows")) {
            dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
        let mut red = run.nonces.clone();
        {
            red.add(lock(&self.control).nonce(&run.session_id));
        }
        let mut out = Vec::new();
        for d in dirs {
            let journal = read(&d.join("journal.jsonl"), MAX_JOURNAL_BYTES).map(|s| parse_journal(&s)).unwrap_or_default();
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            let mut metas: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            metas.sort();
            for p in metas {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let Some(id) = name.strip_prefix("agent-").and_then(|n| n.strip_suffix(".meta.json")) else { continue };
                let Some(meta) = read(&p, MAX_META_BYTES).and_then(|s| parse_meta(&s)) else { continue };
                let j = journal.iter().rev().find(|j| j.agent_id == id);
                out.push(self.pump_worker(&allow, &red, &d.join(format!("agent-{id}.jsonl")), id, &meta, j));
            }
        }
        Ok(out)
    }

    /// Tail one worker transcript into its stream (new bytes only) and build its node.
    fn pump_worker(&self, allow: &Allowlist, red: &Redactor, path: &Path, id: &str, meta: &Meta, j: Option<&JournalEntry>) -> Worker {
        let mut map = lock(&self.transcripts);
        // A closed worker is no longer tailed: no file reads, no new stream lines. Its record stays for the history view.
        if self.worker_closed(id) {
            return tree::worker_from(id, meta, j, map.get(id));
        }
        let tr = map
            .entry(id.to_string())
            .or_insert_with(|| Transcript::new(Tailer::new(allow.clone(), path.to_path_buf()), Redactor::default()));
        tr.absorb(red);
        let stream = worker_stream(id);
        if bus::valid_stream_id(&stream)
            && let Err(e) = tr.pump(&self.bus, &stream)
        {
            self.note("transcript_read_failed", &[("kind", e.kind() as u64)]);
        }
        tree::worker_from(id, meta, j, Some(tr))
    }

    pub fn tail(&self, stream: &str, after_seq: u64, max_bytes: usize) -> Res {
        if !bus::valid_stream_id(stream) {
            return Err(invalid("stream", "not a stream id"));
        }
        let t = self.bus.tail(stream, after_seq, max_bytes.clamp(1, MAX_PAGE));
        Ok(json!({
            "lines": lines_json(&t.lines), "gap": t.gap, "head_seq": t.head_seq,
            "spill_start": t.spill_start, "spill_end": t.spill_end,
        }))
    }

    pub fn read_spill(&self, stream: &str, offset: u64, max_bytes: usize) -> Res {
        if !bus::valid_stream_id(stream) {
            return Err(invalid("stream", "not a stream id"));
        }
        let p = self.bus.read_spill(stream, offset, max_bytes.clamp(1, MAX_PAGE)).map_err(|e| fail("io_error", e))?;
        Ok(json!({"lines": lines_json(&p.lines), "next_offset": p.next_offset, "gap": p.gap, "end": p.end}))
    }

    /// The `max_lines` (at most 1000) lines just before `before_seq`, for "Load earlier": adjacent to the reader's window,
    /// whatever the size of the spill.
    pub fn read_spill_before(&self, stream: &str, before_seq: u64, max_lines: usize) -> Res {
        if !bus::valid_stream_id(stream) {
            return Err(invalid("stream", "not a stream id"));
        }
        let p = self.bus.read_spill_before(stream, before_seq, max_lines.clamp(1, 1000)).map_err(|e| fail("io_error", e))?;
        Ok(json!({"lines": lines_json(&p.lines), "at_start": p.at_start, "gap": p.gap}))
    }

    /// The rows a stream view is showing and nothing else (#45): up to `max_lines` (at most 500) starting at seq `from`,
    /// or the newest ones when `from` is null, within `max_bytes` (at most 1 MiB) of text. `head_seq` and `first_seq` size
    /// the scrollbar; `at_start`, `at_end` and `gap` tell the view what lies beyond the window and what was lost.
    pub fn stream_window(&self, stream: &str, from: Option<u64>, max_lines: usize, max_bytes: usize) -> Res {
        if !bus::valid_stream_id(stream) {
            return Err(invalid("stream", "not a stream id"));
        }
        let w = self.bus.window(stream, from, max_lines.clamp(1, WINDOW_MAX_LINES), max_bytes.clamp(1, WINDOW_MAX_BYTES)).map_err(|e| fail("io_error", e))?;
        Ok(json!({
            "lines": lines_json(&w.lines), "head_seq": w.head_seq, "first_seq": w.first_seq,
            "at_start": w.at_start, "at_end": w.at_end, "gap": w.gap,
        }))
    }

    pub fn task(&self, slug: &str, task_id: &str) -> Res {
        let snap = self.with_reader(|r| Ok(r.tasks(slug)))?;
        let found = snap
            .value
            .as_ref()
            .and_then(|v| v.get("tasks"))
            .and_then(Value::as_array)
            .and_then(|ts| ts.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(task_id)))
            .cloned();
        let Some(task) = found else { return Err(fail("task_not_found", task_id)) };
        let evidence = match self.evidence_request(slug, &task) {
            None => Value::Null,
            Some(req) => match self.bridge.run(&req) {
                // A cut or killed run has no result and no code: its exit code and partial text mean nothing.
                Ok(o) => json!({"code": o.exit(), "result": o.stdout_whole().and_then(|s| serde_json::from_str::<Value>(s.trim()).ok()), "truncated": o.truncated}),
                Err(e) => json!({"code": null, "error": e.to_string()}),
            },
        };
        Ok(json!({"task": task, "stale": snap.stale, "evidence": evidence}))
    }

    /// S4c: the Run view's phase timeline and task graph in one read-only call (AC-4.1.x, AC-4.2.x).
    pub fn run_overview(&self, slug: &str) -> Res {
        if !bus::valid_stream_id(slug) {
            return Err(invalid("slug", "not a campaign slug"));
        }
        let (snap, progress) = self.with_reader(|r| Ok((r.tasks(slug), r.progress(slug).unwrap_or_default())))?;
        let tasks: Option<&[Value]> = snap.value.as_ref().and_then(|v| v.get("tasks")).and_then(Value::as_array).map(Vec::as_slice);
        // `tasks.json` holds every run's tasks: the graph and the Crew link are for the current run only.
        let (run_id, scoped) = runview::scope(&progress, tasks);
        let tl = runview::timeline(&progress, tasks);
        Ok(json!({
            "slug": slug,
            "run_id": run_id,
            "stale": snap.stale,
            "timeline": runview::timeline_json(&tl),
            "graph": runview::graph(&run_id, scoped.as_deref().unwrap_or(&[])),
        }))
    }

    /// S4a: every acceptance criterion of a campaign with its proof status, in one call.
    /// `pass` = the task's signed evidence checks green; `unverified` = evidence exists but its check is red, unreadable,
    /// timed out or cannot be located (never counted as pass); `checking` = its check has not run yet (over the call's time
    /// budget, or another sweep is running); `fail` = the task failed; `not_run` = no evidence yet
    /// (a closed task without evidence is also `not_run`, never pass). Checks run at most `EVIDENCE_WORKERS` at a time and the whole call is bounded by `EVIDENCE_BUDGET`.
    /// The recorded commands, exit codes and output come from `evidence_detail`, per task; the list carries only the count.
    pub fn evidence_list(&self, slug: &str) -> Res {
        self.evidence_list_with(slug, true)
    }

    /// `evidence_list`, or with `checks` false the same rows from what is already known: no check is started and no
    /// git is run, so a criterion not checked yet (or whose repo state is not cached) reads `checking`, never pass.
    pub(super) fn evidence_list_with(&self, slug: &str, checks: bool) -> Res {
        if !bus::valid_stream_id(slug) {
            return Err(invalid("slug", "not a campaign slug"));
        }
        // The budget covers the whole call, the repo-state reads included.
        let deadline = std::time::Instant::now() + self.evidence_budget;
        let snap = self.with_reader(|r| Ok(r.tasks(slug)))?;
        let Some(tasks) = snap.value.as_ref().and_then(|v| v.get("tasks")).and_then(Value::as_array) else {
            return Err(fail("not_found", "no tasks for this campaign"));
        };
        // The key is the evidence file's exact bytes (small files only) with head, mode and repo: nothing a writer can leave
        // unchanged while changing what the check sees. A file too large or unreadable is never cached.
        let key = |req: &Request| -> Option<EvKey> {
            let Request::CheckEvidence { path, head, archived, repo } = req else { return None };
            let f = open_regular(path)?;
            if f.metadata().ok()?.len() > EVIDENCE_KEY_MAX {
                return None;
            }
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(f, EVIDENCE_KEY_MAX + 1), &mut bytes).ok()?;
            (bytes.len() as u64 <= EVIDENCE_KEY_MAX).then(|| (path.clone(), bytes, head.clone(), archived.clone(), repo.clone()))
        };
        let mut verdict: HashMap<usize, bool> = HashMap::new();
        let mut why: HashMap<usize, Value> = HashMap::new();
        let mut repo_of: HashMap<usize, PathBuf> = HashMap::new();
        let mut jobs: Vec<(usize, Request, Option<EvKey>)> = Vec::new();
        // The evidence bytes each green verdict is bound to: read once per task before its check, and used for the recorded
        // tree only if the file is shown unchanged around the check (the verdict is about those bytes, not about the path).
        let mut snaps: HashMap<usize, Vec<u8>> = HashMap::new();
        let mut bound: HashMap<usize, bool> = HashMap::new();
        {
            let cache = self.evidence_cache.lock().unwrap_or_else(|e| e.into_inner());
            let cached_why = self.evidence_why.lock().unwrap_or_else(|e| e.into_inner());
            for (i, t) in tasks.iter().enumerate() {
                let Some(req) = self.evidence_request(slug, t) else {
                    // Evidence that cannot be checked here (outside the campaign, `..` path, no repo) is unverified, not pending.
                    if t.get("evidence").is_some_and(|e| !e.is_null()) {
                        verdict.insert(i, false);
                        why.insert(i, reason(self.evidence_skip_code(t), None, None));
                    }
                    continue;
                };
                if let Request::CheckEvidence { repo: Some(r), .. } = &req {
                    repo_of.insert(i, r.clone());
                }
                // A FIFO or device standing in for the evidence file would only block the check until its timeout: it is not evidence.
                if let Request::CheckEvidence { path, .. } = &req {
                    use std::os::unix::fs::FileTypeExt;
                    if std::fs::symlink_metadata(path).is_ok_and(|m| { let ft = m.file_type(); ft.is_fifo() || ft.is_socket() || ft.is_char_device() || ft.is_block_device() }) {
                        verdict.insert(i, false);
                        why.insert(i, reason("io_error", None, None));
                        continue;
                    }
                }
                let k = key(&req);
                if let Request::CheckEvidence { path, .. } = &req {
                    if let Some(s) = evidence_snapshot(path) { snaps.insert(i, s); }
                }
                let hit = k.as_ref().and_then(|k| cache.get(k)).filter(|(_, until)| until.is_none_or(|u| u > std::time::Instant::now()));
                match hit {
                    Some((v, _)) => {
                        // A cached verdict belongs to the key's bytes: the tree may be read only from a snapshot equal to them.
                        bound.insert(i, k.as_ref().is_some_and(|k| snaps.get(&i).is_some_and(|s| *s == k.1)));
                        verdict.insert(i, *v);
                        if !*v {
                            if let Some(w) = k.as_ref().and_then(|k| cached_why.get(k)) {
                                why.insert(i, w.clone());
                            }
                        }
                    }
                    None => jobs.push((i, req, k)),
                }
            }
        }
        // Only one sweep per campaign at a time: while one runs, another call answers from the cache and leaves the rest `checking`.
        let claimed = checks && self.sweeping.lock().unwrap_or_else(|e| e.into_inner()).insert(slug.to_string());
        struct Release<'a>(&'a Mutex<std::collections::HashSet<String>>, String, bool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                if self.2 { self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1); }
            }
        }
        let _release = Release(&self.sweeping, slug.to_string(), claimed);
        for batch in jobs.chunks(EVIDENCE_WORKERS) {
            if !claimed {
                break;
            }
            // Out of budget: the checks not yet started read `checking` (never pass).
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            let mut bridge = self.bridge.clone();
            bridge.timeout = self.evidence_timeout.min(left);
            let (home, installed) = (self.home.as_path(), bridge.scripts_dir.join("vajra_tasks.py").is_file());
            // A check cut short by the remaining budget (not by its own full timeout) did not get a fair run: `checking`, not `unverified`.
            let cut_by_budget = left < self.evidence_timeout;
            let got: Vec<(usize, Outcome)> = std::thread::scope(|sc| {
                let hs: Vec<_> = batch
                    .iter()
                    .map(|(i, req, _)| {
                        let b = &bridge;
                        sc.spawn(move || {
                            let out = if !installed {
                                Outcome::Failed("spawn_failed")
                            } else {
                                match b.run(req) {
                                    Err(e) => Outcome::Failed(bridge_failure(&e)),
                                    Ok(o) if o.timed_out => Outcome::TimedOut,
                                    Ok(o) => evidence_outcome(&o, home),
                                }
                            };
                            (*i, out)
                        })
                    })
                    .collect();
                hs.into_iter().filter_map(|h| h.join().ok()).collect()
            });
            let mut cache = self.evidence_cache.lock().unwrap_or_else(|e| e.into_inner());
            let mut cached_why = self.evidence_why.lock().unwrap_or_else(|e| e.into_inner());
            if cache.len() > EVIDENCE_CACHE_MAX {
                cache.clear();
                cached_why.clear();
            }
            for (i, out) in got {
                // Cut short by the budget (not by its own full timeout): no verdict yet, so `checking`, and it is not remembered.
                if matches!(out, Outcome::TimedOut) && cut_by_budget {
                    continue;
                }
                let (green, remember, w) = match out {
                    Outcome::Verdict(g, w) => (g, true, w),
                    Outcome::TimedOut => (false, false, Some(reason("timeout", None, None))),
                    Outcome::Failed(code) => (false, false, Some(reason(code, None, None))),
                };
                verdict.insert(i, green);
                if let Some(w) = w.clone() {
                    why.insert(i, w);
                }
                // The script opened the file after the snapshot: the verdict covers the snapshot's bytes only if the file is
                // the same now (a small file by its key, a large one by a second read).
                if let Some((_, req, k)) = jobs.iter().find(|j| j.0 == i) {
                    let same = match (k, snaps.get(&i)) {
                        (Some(k), Some(s)) => key(req).as_ref() == Some(k) && *s == k.1,
                        (None, Some(s)) => matches!(req, Request::CheckEvidence { path, .. } if evidence_snapshot(path).as_ref() == Some(s)),
                        _ => false,
                    };
                    bound.insert(i, same);
                }
                // Remember it only if the file still holds the bytes the key was made from: the script opened it after the
                // key was read, so a swapped file would otherwise store this verdict under the wrong content.
                let Some(k) = jobs.iter().find(|j| j.0 == i).and_then(|j| j.2.clone()) else { continue };
                let req = &jobs.iter().find(|j| j.0 == i).expect("job").1;
                if key(req).as_ref() != Some(&k) {
                    continue;
                }
                let until = if remember {
                    k.3.is_none().then(|| std::time::Instant::now() + EVIDENCE_LIVE_TTL)
                } else {
                    Some(std::time::Instant::now() + EVIDENCE_FAILED_TTL)
                };
                match w {
                    Some(w) if !green => { cached_why.insert(k.clone(), w); }
                    _ => { cached_why.remove(&k); }
                }
                cache.insert(k, (green, until));
            }
            self.board_inputs_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        // The checks ran first (the first batch gets its full timeout). Now, within what is left of the budget, the state of each
        // run repo that a passing check depends on: read once per call, reused for 5 s, and a repo that could not be read is
        // remembered as unknown for 30 s so a slow one is not paid for on every call.
        // The walkthrough base directory an evidence file sits under: `<base>/<slug>/evidence.json`.
        let base_of = |i: usize| -> Option<PathBuf> {
            let p = tasks.get(i)?.get("evidence")?.get("path")?.as_str()?;
            Path::new(p).parent()?.parent().map(Path::to_path_buf)
        };
        let mut repos: HashMap<StateKey, Option<RepoState>> = HashMap::new();
        let mut unknown: std::collections::HashSet<StateKey> = Default::default();
        for (i, r) in &repo_of {
            let k = (r.clone(), base_of(*i));
            if verdict.get(i) == Some(&true) && !repos.contains_key(&k) && !unknown.contains(&k) {
                if checks {
                    let st = self.worktree_state(r, k.1.as_deref(), deadline);
                    repos.insert(k, st);
                } else {
                    // Cache-only (the board): only a known state counts. A cached failed read (`Some(None)`) is as unknown as
                    // no entry, so a green live verdict reads `checking`, never a pass the repo state could not confirm (#107
                    // review). A full `evidence_list` call keeps its rule: a check's verdict stands when git cannot be read.
                    match self.worktree_state_cached(&k) {
                        Some(Some(st)) => { repos.insert(k, Some(st)); }
                        _ => { unknown.insert(k); }
                    }
                }
            }
        }
        let mut pending = 0usize;
        let mut rows = Vec::new();
        for (i, t) in tasks.iter().enumerate() {
            let id = t.get("id").and_then(Value::as_str).unwrap_or("");
            let has_evidence = t.get("evidence").is_some_and(|e| !e.is_null());
            let task_status = t.get("status").and_then(Value::as_str).unwrap_or("");
            // A task marked failed is `fail` whatever its evidence says; only then does evidence decide pass or unverified.
            let status = if task_status == "failed" {
                "fail"
            } else if has_evidence {
                match verdict.get(&i) {
                    // Cache-only and the repo's state is not known: not yet a pass.
                    Some(true) if repo_of.get(&i).is_some_and(|r| unknown.contains(&(r.clone(), base_of(i)))) => { pending += 1; "checking" }
                    Some(true) => {
                        // Green evidence is current while the working tree is the tree it was verified on (POS-1.3): a tracked
                        // edit, an untracked file or a moved branch that changes the tree makes it stale; a different commit with
                        // the same tree does not. Evidence without a recorded tree falls back to its commit. If git could not be
                        // read the check's verdict stands.
                        let ev = t.get("evidence");
                        let want_head = ev.and_then(|e| e.get("head")).and_then(Value::as_str);
                        // Read from the bytes the verdict is bound to, never from the path again: a file swapped after the check cannot supply the tree.
                        let recorded = if ev.and_then(|e| e.get("path")).is_none() { RecordedTree::None }
                            else if bound.get(&i) == Some(&true) { evidence_tree(snaps.get(&i).map(Vec::as_slice)) }
                            else { RecordedTree::Unreadable };
                        let unreadable = matches!(recorded, RecordedTree::Unreadable);
                        let want_tree = match recorded { RecordedTree::Id(t) => Some(t), _ => None };
                        let state = repo_of.get(&i).and_then(|r| repos.get(&(r.clone(), base_of(i)))).and_then(Option::as_ref);
                        let stale = !unreadable && state.is_some_and(|(head, tree, _)| match (&want_tree, tree) {
                            (Some(w), Some(c)) => w != c,
                            (Some(_), None) => false,
                            (None, _) => want_head.is_some_and(|w| w != head),
                        });
                        // With a recorded tree, `pass` means the trees were compared and match. A repo with its own executable
                        // filter cannot be compared without running it, and a current tree that could not be computed (a timeout
                        // or an I/O failure) has not been compared at all: HEAD alone does not show the working tree is the one
                        // verified. Neither is `pass`, and neither is claimed stale.
                        let filtered = want_tree.is_some() && state.is_some_and(|(_, _, f)| *f);
                        let tree_unavailable = want_tree.is_some() && state.is_some_and(|(_, tree, _)| tree.is_none());
                        // Cache-only (the board): live evidence with neither a recorded tree nor a head cannot be held against the
                        // repo, so it is not a pass there (#107 review sweep).
                        let nothing_to_compare = !checks && want_tree.is_none() && want_head.is_none() && !unreadable && repo_of.contains_key(&i);
                        // Evidence whose tree cannot be read is never assumed current either (a green check proves the file, not the tree).
                        if stale { "stale" }
                        else if filtered || tree_unavailable || (unreadable && state.is_some()) { "unverified" }
                        else if nothing_to_compare { pending += 1; "checking" }
                        else { "pass" }
                    }
                    Some(false) => "unverified",
                    None => { pending += 1; "checking" }
                }
            } else {
                "not_run"
            };
            let ev = t.get("evidence").filter(|e| !e.is_null());
            let report = t.get("report").and_then(|r| r.get("summary")).and_then(Value::as_str);
            let criteria: Vec<Value> = t.get("acceptance").and_then(Value::as_array).cloned().unwrap_or_default();
            for c in criteria {
                rows.push(json!({
                    "task": id,
                    "title": t.get("title"),
                    "owner": t.get("owner_agent"),
                    "criterion": c,
                    "status": status,
                    "why": if status == "unverified" { why.get(&i).cloned() } else { None },
                    "head": ev.and_then(|e| e.get("head")),
                    "path": ev.and_then(|e| e.get("path")),
                    "commands": ev.and_then(|e| e.get("commands")),
                    "report": report,
                }));
            }
        }
        Ok(json!({"slug": slug, "stale": snap.stale, "pending": pending, "rows": rows}))
    }

    /// The proof behind one task's evidence, for the Run detail: each recorded command with its exit code and, for a failed
    /// one, the tail of its output, plus the verifier's notes. Read from the evidence file (at most 64 KiB; a larger one is
    /// reported `truncated` with no commands) and from `cmd-N.log` files next to it (plain sibling file names only, regular
    /// files only, the last 4 KiB). All text is cleaned (escapes stripped) and redacted with the nonces of this campaign's
    /// runs before it leaves the core, and is shown as plain text.
    pub fn evidence_detail(&self, slug: &str, task_id: &str) -> Res {
        if !bus::valid_stream_id(slug) {
            return Err(invalid("slug", "not a campaign slug"));
        }
        let snap = self.with_reader(|r| Ok(r.tasks(slug)))?;
        let task = snap
            .value
            .as_ref()
            .and_then(|v| v.get("tasks"))
            .and_then(Value::as_array)
            .and_then(|ts| ts.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(task_id)))
            .cloned();
        let Some(task) = task else { return Err(fail("task_not_found", task_id)) };
        let mut red = Redactor::default();
        for r in lock(&self.runs).values().filter(|r| r.campaign == slug) {
            red.absorb(&r.nonces);
        }
        let text = |s: &str, max: usize| -> String {
            let cut: String = s.chars().take(max).collect();
            cut.split('\n').map(|l| red.clean(l)).collect::<Vec<_>>().join("\n")
        };
        let notes = task.get("report").and_then(|r| r.get("summary")).and_then(Value::as_str).map(|n| text(n, PROOF_TEXT_MAX));
        let mut out = json!({"task": task_id, "commands": [], "notes": notes, "truncated": false});
        // The same path rules as the check (no `..`, an archived bundle or the run repo); anything else shows no commands.
        let Some(Request::CheckEvidence { path, .. }) = self.evidence_request(slug, &task) else { return Ok(out) };
        // Each file is opened once, as a regular file, and read from that handle.
        let Some(evf) = open_regular(&path) else { return Ok(out) };
        let read_tail = |p: &Path, max: u64| -> Option<String> {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = open_regular(p)?;
            let len = f.metadata().ok()?.len();
            f.seek(SeekFrom::Start(len.saturating_sub(max))).ok()?;
            let mut b = Vec::new();
            f.take(max).read_to_end(&mut b).ok()?;
            Some(String::from_utf8_lossy(&b).into_owned())
        };
        if evf.metadata().map(|m| m.len()).unwrap_or(0) > PROOF_FILE_MAX {
            out["truncated"] = json!(true);
            return Ok(out);
        }
        let mut raw = Vec::new();
        if std::io::Read::read_to_end(&mut std::io::Read::take(evf, PROOF_FILE_MAX + 1), &mut raw).is_err() || raw.len() as u64 > PROOF_FILE_MAX {
            out["truncated"] = json!(true);
            return Ok(out);
        }
        let Some(doc) = serde_json::from_slice::<Value>(&raw).ok() else { return Ok(out) };
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let cmds: Vec<Value> = doc
            .get("commands")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .take(PROOF_CMDS_MAX)
                    .map(|c| {
                        let exit = c.get("exit").and_then(Value::as_i64);
                        let passed = c.get("passed").and_then(Value::as_bool).unwrap_or(exit == Some(0));
                        let log = c.get("log").and_then(Value::as_str).filter(|n| {
                            !n.is_empty() && n.len() <= 64 && !n.contains(['/', '\\']) && *n != "." && *n != ".."
                        });
                        let tail = if passed { None } else { log.map(|n| dir.join(n)).and_then(|p| read_tail(&p, PROOF_LOG_TAIL)).map(|t| text(&t, PROOF_LOG_TAIL as usize)) };
                        json!({
                            "cmd": c.get("cmd").and_then(Value::as_str).map(|s| text(s, PROOF_TEXT_MAX)),
                            "exit_code": exit,
                            "passed": passed,
                            "output_tail": tail,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out["commands"] = json!(cmds);
        Ok(out)
    }

    /// The cached repo state for `key`, if it is still fresh: `None` when nothing is cached (never runs git).
    fn worktree_state_cached(&self, key: &StateKey) -> Option<Option<RepoState>> {
        let g = lock(&self.worktree_state);
        let (at, st) = g.get(key)?;
        let ttl = if st.is_some() { WORKTREE_STATE_TTL } else { WORKTREE_STATE_UNKNOWN_TTL };
        (at.elapsed() < ttl).then(|| st.clone())
    }

    /// `(HEAD, tree id)` of `repo`: the commit, and the whole-tree id of its working tree (tracked edits and untracked
    /// files, the run's own `data/walkthroughs` output left out) computed as `vajra-verify-work.sh` records
    /// `git.worktreeTree`. The tree is `None` when it cannot be computed in time. `None` overall when git fails or times
    /// out: the caller then shows the check's own verdict, never `stale`, and nothing is remembered. Both reads count
    /// against the call's `deadline`.
    fn worktree_state(&self, repo: &Path, base: Option<&Path>, deadline: std::time::Instant) -> Option<RepoState> {
        let key = (repo.to_path_buf(), base.map(Path::to_path_buf));
        if let Some((at, st)) = lock(&self.worktree_state).get(&key) {
            let ttl = if st.is_some() { WORKTREE_STATE_TTL } else { WORKTREE_STATE_UNKNOWN_TTL };
            if at.elapsed() < ttl {
                return st.clone();
            }
        }
        let budget = deadline.saturating_duration_since(std::time::Instant::now());
        if budget.is_zero() {
            return None; // no time to ask: nothing learned, nothing remembered
        }
        let read = || {
            let mut bridge = self.bridge.clone();
            bridge.timeout = WORKTREE_STATE_TIMEOUT.min(deadline.saturating_duration_since(std::time::Instant::now()));
            if bridge.timeout.is_zero() {
                return None;
            }
            let head = bridge
                .run(&Request::Git { cwd: repo.to_path_buf(), args: vec!["rev-parse".into(), "HEAD".into()] })
                .ok()
                .filter(|o| o.exit() == Some(0))?
                .stdout
                .trim()
                .to_string();
            // The tree id gets what is left of the call's budget (it is one total timeout inside `tree_id`).
            bridge.timeout = deadline.saturating_duration_since(std::time::Instant::now());
            // A repo whose own config defines a filter is never asked for its tree (`add` would run the filter).
            let filtered = bridge.repo_filters(repo, bridge.timeout);
            // Left out of the tree: the walkthrough base directory the evidence was written under (the verifier excludes
            // whatever `VAJRA_WALKTHROUGH_DIR` pointed at), else the default.
            let base_str = base.map(|b| b.to_string_lossy().into_owned());
            let excludes: Vec<&str> = match &base_str { Some(b) => vec![b.as_str()], None => VERIFY_EXCLUDES.to_vec() };
            // One deadline for the probe and the tree: what the config read used comes out of the tree's time, so a slow
            // probe cannot hand `tree_id` a fresh budget (#134 review). No time left: the tree is not computed (`unverified`).
            bridge.timeout = deadline.saturating_duration_since(std::time::Instant::now());
            let tree = if filtered || bridge.timeout.is_zero() { None } else { bridge.tree_id(repo, &excludes) };
            Some((head, tree, filtered))
        };
        let st = read();
        // Remember a failure only if git had its full time to answer: running out of the call's budget says nothing about the repo.
        if st.is_some() || budget >= WORKTREE_STATE_TIMEOUT {
            lock(&self.worktree_state).insert(key, (std::time::Instant::now(), st.clone()));
            self.board_inputs_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        st
    }

    /// Why `evidence_request` gave nothing for a task that has evidence.
    fn evidence_skip_code(&self, task: &Value) -> &'static str {
        let Some(path) = task.get("evidence").and_then(|e| e.get("path")).and_then(Value::as_str) else { return "io_error" };
        if Path::new(path).components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            "outside_campaign"
        } else if self.allow().is_err() {
            "io_error"
        } else {
            "no_run_registered"
        }
    }

    /// An archived bundle (under the campaign's evidence dir) is checked
    /// without a repo; live evidence is checked in the repo of the run that
    /// made it. `None` when the task has no evidence path or no repo is known.
    fn evidence_request(&self, slug: &str, task: &Value) -> Option<Request> {
        let ev = task.get("evidence")?;
        let path = PathBuf::from(ev.get("path")?.as_str()?);
        let head = ev.get("head").and_then(Value::as_str).map(String::from);
        let archive_dir = self.allow().ok()?.campaigns_dir().join(slug).join("evidence");
        // `starts_with` is lexical: a path that climbs out with `..` is never treated as archived.
        let climbs = path.components().any(|c| matches!(c, std::path::Component::ParentDir));
        if climbs {
            return None;
        }
        if path.starts_with(&archive_dir) {
            return Some(Request::CheckEvidence { path, head, archived: Some(slug.into()), repo: None });
        }
        let repo = lock(&self.runs).values().find(|r| r.campaign == slug)?.cwd.clone();
        Some(Request::CheckEvidence { path, head, archived: None, repo: Some(repo) })
    }

    /// `(worktree, run repo)` of a worker, both resolved; refused for anything that is not a crew worktree.
    pub(super) fn crew_worktree(&self, worker: &str) -> Result<(PathBuf, PathBuf), Value> {
        if !bus::valid_stream_id(&worker_stream(worker)) {
            return Err(invalid("worker", "not a worker id"));
        }
        let cwd = lock(&self.transcripts).get(worker).map(|t| t.cwd().map(str::to_string));
        let Some(cwd) = cwd else { return Err(fail("not_found", "no such worker")) };
        let refuse = || fail("not_a_crew_worktree", "the worker has no crew worktree");
        let wt = cwd.map(PathBuf::from).and_then(|p| p.canonicalize().ok()).ok_or_else(refuse)?;
        let repo = lock(&self.runs)
            .values()
            .map(|r| r.cwd.clone())
            .find(|r| {
                r.canonicalize().is_ok_and(|r| {
                    wt.strip_prefix(r.join(".claude/worktrees")).is_ok_and(|rest| rest.components().next().is_some())
                })
            })
            .ok_or_else(refuse)?;
        if !wt.is_dir() {
            return Err(refuse());
        }
        Ok((wt, repo))
    }

    /// The Worktree and Diff tabs' header for a worker: its worktree path, branch and the base to diff against. Read-only.
    /// Limited to crew worktrees: the worker's transcript cwd, resolved through links, must be a directory strictly under
    /// `<repo>/.claude/worktrees/` of a run this app started. Anything else (the repo itself, a link out) is refused,
    /// so the tab can never be pointed at an arbitrary directory. `base` is the merge-base of the worktree's HEAD and
    /// the run repo's HEAD.
    pub fn worktree_info(&self, worker: &str) -> Res {
        let (wt, repo) = self.crew_worktree(worker)?;
        let git = |dir: &Path, args: &[&str]| -> Option<String> {
            let o = self.bridge.run(&Request::Git { cwd: dir.to_path_buf(), args: args.iter().map(|a| a.to_string()).collect() }).ok()?;
            (o.exit() == Some(0)).then(|| o.stdout.trim().to_string())
        };
        let branch = git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let base = git(&repo, &["rev-parse", "HEAD"]).and_then(|h| git(&wt, &["merge-base", "HEAD", &h]));
        Ok(json!({"worker": worker, "worktree": wt.to_string_lossy(), "branch": branch, "base": base}))
    }

    pub fn diff(&self, cwd_str: &str, base: &str) -> Res {
        let cwd = repo_dir(cwd_str)?;
        if base.is_empty() || base.starts_with('-') || base.len() > 255 {
            return Err(invalid("base", "must be a ref or commit"));
        }
        let o = self
            .bridge
            .run(&Request::Git { cwd, args: vec!["diff".into(), base.into(), "--".into()] })
            .map_err(|e| fail("git_failed", e))?;
        // `git diff <base>` leaves out files git does not track yet, so a worker's brand-new files are listed apart
        // (names only, ignore rules respected), instead of the tab calling an added-files-only change "no changes".
        let mut untracked: Vec<String> = Vec::new();
        let mut untracked_truncated = false;
        // The diff itself is not interpreted: the client gets `code`, `truncated` and `timed_out` and shows a cut diff with its notice.
        if o.code == Some(0) && !o.timed_out {
            if let Ok(u) = self.bridge.run(&Request::Git {
                cwd: repo_dir(cwd_str)?,
                args: ["ls-files", "--others", "--exclude-standard", "-z"].map(String::from).to_vec(),
            }) {
                if u.code == Some(0) && !u.timed_out {
                    // A list cut at the cap is a prefix; its last name may be half a path, so it is dropped.
                    let mut all: Vec<&str> = u.stdout.split('\0').filter(|p| !p.is_empty()).collect();
                    if u.truncated {
                        all.pop();
                    }
                    untracked_truncated = u.truncated || all.len() > UNTRACKED_MAX;
                    untracked = all.into_iter().take(UNTRACKED_MAX).map(String::from).collect();
                }
            }
        }
        Ok(json!({"code": o.code, "diff": o.stdout, "truncated": o.truncated, "timed_out": o.timed_out,
                  "untracked": untracked, "untracked_truncated": untracked_truncated}))
    }

    // ---------------------------------------------------------------- control

    pub fn control_message(&self, worker: &str, text: &str) -> Res {
        ctl(lock(&self.control).message_worker(Actor::Human, worker, text))
    }

    /// `control_message` that refuses unless the worker is still on attempt `expect`, checked under the control lock.
    pub(super) fn control_message_expecting(&self, worker: &str, text: &str, expect: Option<u64>) -> Res {
        ctl(lock(&self.control).message_worker_expecting(Actor::Human, worker, text, expect))
    }

    pub fn control_redirect(&self, worker: &str, text: &str) -> Res {
        ctl(lock(&self.control).redirect_worker(Actor::Human, worker, text))
    }

    pub fn control_stop(&self, worker: &str, reason: Option<&str>) -> Res {
        ctl(lock(&self.control).stop_worker(Actor::Human, worker, reason))
    }

    /// `control_stop` that refuses unless the worker is still on attempt `expect`, checked under the control lock.
    pub(super) fn control_stop_expecting(&self, worker: &str, reason: Option<&str>, expect: Option<u64>) -> Res {
        ctl(lock(&self.control).stop_worker_expecting(Actor::Human, worker, reason, expect))
    }

    pub fn confirm_stop(&self, action_id: &str) -> Res {
        ctl(lock(&self.control).confirm_stop(Actor::Human, action_id))
    }

    /// The owner sends a Director-General message to a Run lead that no owner chat message covered (bhishma steer
    /// verdict M3). The run is checked again first.
    pub fn confirm_relay(&self, action_id: &str) -> Res {
        ctl(lock(&self.control).confirm_relay(Actor::Human, action_id))
    }

    /// The owner drops such a message: nothing reaches the Run lead.
    pub fn cancel_relay(&self, action_id: &str) -> Res {
        ctl(lock(&self.control).cancel_relay(Actor::Human, action_id))
    }

    /// The Director-General's messages to Run leads, with their state (M4): by project for its chat's cards, or by run
    /// for that run's Run lead pane. Exactly one of the two.
    pub fn relays(&self, project_id: Option<&str>, run_id: Option<&str>) -> Res {
        match (project_id, run_id) {
            (Some(p), None) if crate::ids::valid_project_ref(p) => Ok(lock(&self.control).relays(p)),
            (None, Some(r)) if crate::ids::valid_run_id(r) => Ok(lock(&self.control).run_relays(r)),
            _ => Err(invalid("project_id", "give a project id or a run id")),
        }
    }

    pub fn cancel_stop(&self, action_id: &str) -> Res {
        ctl(lock(&self.control).cancel_stop(Actor::Human, action_id))
    }

    pub fn resume_worker(&self, worker: &str) -> Res {
        ctl(lock(&self.control).resume_worker(Actor::Human, worker))
    }

    pub fn ledger(&self) -> Res {
        let path = self.data.join("control/ledger.jsonl");
        let recs = Ledger::read_all(&path).map_err(|e| fail("io_error", e))?;
        Ok(json!({"records": recs}))
    }

    pub fn kb_search(&self, query: &str, k: u32, repo: &str) -> Res {
        let repo = repo_dir(repo)?;
        let o = self
            .bridge
            .run(&Request::KbSearch { query: query.into(), k: k.clamp(1, 50), repo })
            .map_err(|e| fail("kb_failed", e))?;
        // A cut buffer is not parsed: partial JSON could name the wrong hits.
        let hits: Vec<Value> =
            parse_kb_hits(o.stdout_whole().unwrap_or_default()).into_iter().map(|h| json!({"id": h.id, "kind": h.kind, "title": h.title})).collect();
        Ok(json!({"hits": hits, "code": o.exit(), "truncated": o.truncated}))
    }

    /// A real verdict still inside `verdict_ttl`, or `None` (a verify running, none taken, expired, or "unknown").
    /// Forget a kept verdict so the next check of `slug` verifies again. A verify in flight is left alone.
    fn forget_fresh(&self, slug: &str) {
        let floor = self.ticket();
        let mut m = lock(&self.verdicts);
        if matches!(m.by_slug.get(slug), Some(Verdict::Fresh(..))) {
            m.by_slug.remove(slug);
        }
        m.floor.insert(slug.to_string(), floor);
    }

    fn cached_integrity(&self, slug: &str) -> Option<&'static str> {
        let m = lock(&self.verdicts);
        // A forced refresh is pending: whatever an older verify left behind is not shown (see `Verdicts::floor`).
        if m.floor.contains_key(slug) {
            return None;
        }
        match m.by_slug.get(slug) {
            Some(&Verdict::Fresh(at, v)) if (self.clock)().saturating_sub(at) < self.verdict_ttl => Some(v),
            _ => None,
        }
    }

    /// #28: one campaign's badge, `{slug, integrity}` with integrity `ok`, `failed` or `unknown`. The UI asks once per
    /// listed campaign. At most `VERIFY_SLOTS` verifies run at once across all calls, one per campaign (a second call
    /// for the same campaign waits for the first); a call that cannot get a slot within the budget, a verify that
    /// fails to run and one that overruns its timeout all read `unknown`, which is never kept as a verdict.
    pub fn campaign_integrity(&self, slug: &str, refresh: bool) -> Res {
        if !bus::valid_stream_id(slug) {
            return Err(invalid("slug", "not a campaign slug"));
        }
        Ok(json!({"slug": slug, "integrity": self.integrity_of(slug, refresh)}))
    }

    /// "ok", "failed" (signature invalid, exit 3) or "unknown" (the check could not run, or overran
    /// `verify_timeout`). A real verdict is reused for `verdict_ttl`; callers that arrive while a verify for the same
    /// campaign is running wait for it instead of starting another. `refresh` skips the reuse and, if a verify is
    /// already running, waits for it and then runs its own (that one may have started before the change).
    fn integrity_of(&self, slug: &str, refresh: bool) -> &'static str {
        self.integrity_run(slug, refresh).0
    }

    /// `integrity_of` plus, when this call ran the verify itself, its result (callers that only waited get `None`).
    /// An explicit `verify_campaign` goes through here with `refresh`, so it shares the campaign's flight: it waits for
    /// a running check and then runs its own, and an older check can never overwrite the verdict it settled.
    fn integrity_run(&self, slug: &str, refresh: bool) -> (&'static str, Option<Result<crate::vajra::bridge::Output, crate::vajra::bridge::BridgeError>>) {
        if !bus::valid_stream_id(slug) {
            return ("unknown", None);
        }
        let flight: Flight = loop {
            let mut m = lock(&self.verdicts);
            // A pending forced list refresh makes this call a refresh too (the follow-up calls carry no flag).
            let refresh = refresh || m.floor.contains_key(slug);
            let waiting = match m.by_slug.get(slug) {
                Some(&Verdict::Fresh(at, v)) if !refresh && (self.clock)().saturating_sub(at) < self.verdict_ttl => return (v, None),
                Some(Verdict::Flying(f)) => Some(f.clone()),
                _ => None,
            };
            if let Some(f) = waiting {
                drop(m);
                let mut got = lock(&f.0);
                while got.is_none() {
                    got = f.1.wait(got).unwrap_or_else(|e| e.into_inner());
                }
                if !refresh && !lock(&self.verdicts).floor.contains_key(slug) {
                    return (got.unwrap_or("unknown"), None);
                }
                continue;
            }
            let f: Flight = Arc::new((Mutex::new(None), Condvar::new()));
            m.by_slug.insert(slug.to_string(), Verdict::Flying(f.clone()));
            break f;
        };
        let mut guard = FlightGuard { app: self, slug, flight, done: false };
        // Only the call that owns the flight takes a slot; a budget overrun drops the guard, which ends the flight as
        // "unknown" and keeps nothing.
        let Some(_slot) = self.take_verify_slot() else { return ("unknown", None) };
        let ticket = self.ticket();
        let mut bridge = self.bridge.clone();
        bridge.timeout = self.verify_timeout;
        let res = bridge.run(&Request::CampaignVerify { slug: slug.into() });
        let verdict = match res.as_ref().ok().and_then(|o| o.exit()) {
            Some(0) => "ok",
            Some(3) => "failed",
            _ => "unknown",
        };
        self.settle(slug, verdict, ticket);
        *lock(&guard.flight.0) = Some(verdict);
        guard.flight.1.notify_all();
        guard.done = true;
        (verdict, Some(res))
    }

    fn take_verify_slot(&self) -> Option<VerifySlot<'_>> {
        let deadline = std::time::Instant::now() + self.verify_queue_budget;
        let mut free = lock(&self.verify_slots.0);
        while *free == 0 {
            let left = deadline.checked_duration_since(std::time::Instant::now())?;
            free = self.verify_slots.1.wait_timeout(free, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        *free -= 1;
        Some(VerifySlot(&self.verify_slots))
    }

    /// A fresh ticket for an integrity check that is about to read the campaign (strictly increasing).
    fn ticket(&self) -> u64 {
        self.tickets.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
    }

    /// Remember the verdict of the check that took `ticket` (or forget the slug when it could not run).
    /// A check that started before the newest one already settled may only add "failed": its "ok" or "unknown"
    /// is dropped, so a stale success never replaces a newer failure. A "failed" always lands (fail closed): at
    /// worst it shows for one TTL after a repair, and an explicit verify or `refresh` clears it.
    fn settle(&self, slug: &str, verdict: &'static str, ticket: u64) {
        let mut m = lock(&self.verdicts);
        if m.floor.get(slug).is_some_and(|f| ticket > *f) {
            m.floor.remove(slug); // this check read the campaign after the refresh was asked for
        }
        let last = m.last.get(slug).copied().unwrap_or(0);
        if ticket < last && verdict != "failed" {
            return;
        }
        m.last.insert(slug.to_string(), last.max(ticket));
        if verdict == "unknown" {
            m.by_slug.remove(slug);
        } else {
            m.by_slug.insert(slug.to_string(), Verdict::Fresh((self.clock)(), verdict));
        }
    }

    /// AC-1.2.1 / AC-1.2.2: `vajra-campaign.sh verify <slug>` before a resume. Exit 0 is `ok`; exit 3 (signature
    /// invalid) is `ok: false` with the restore command for the newest checkpoint listed; any other result is an
    /// error, never a pass. Read-only: it never touches the HMAC key itself, the script does the check.
    pub fn verify_campaign(&self, slug: &str) -> Res {
        if !bus::valid_stream_id(slug) {
            return Err(invalid("slug", "not a campaign slug"));
        }
        let o = match self.integrity_run(slug, true).1 {
            Some(Ok(o)) => o,
            Some(Err(crate::vajra::bridge::BridgeError::Invalid(_))) => return Err(invalid("slug", "not a campaign slug")),
            Some(Err(e)) => return Err(fail("verify_failed", e)),
            None => return Err(fail("verify_failed", "no result")),
        };
        match o.exit() {
            Some(0) => Ok(json!({"slug": slug, "ok": true})),
            Some(3) => {
                let newest = self
                    .with_reader(|r| r.checkpoints(slug).map_err(|e| fail("io_error", e)))
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|n| n.strip_suffix(".json")?.parse::<u32>().ok())
                    .max();
                let restore = newest.map(|n| format!("vajra-campaign.sh resume {slug} --from-checkpoint {n}"));
                Ok(json!({"slug": slug, "ok": false, "restore": restore}))
            }
            _ if o.truncated => Err(fail("verify_failed", "output over the cap")),
            code => Err(fail("verify_failed", format!("exit {code:?}: {}", o.stderr.trim()))),
        }
    }

    /// AC-6.1.2 / AC-6.1.3: the stored delivery report as text, from held bytes. Every input is read once
    /// (`vajra::held`); the signature, `featuresDefSha256` and `reportSha256` are all checked against those bytes,
    /// and the text returned is exactly the held report. The script only answers "is this sig valid for these
    /// hashes" (`verify-digest`), so it stays the only HMAC key holder. Result `{slug, integrity, text?}` where
    /// integrity is `ok`, `no_report`, `integrity_failed`, `not_text` or `unknown` (too large / could not run).
    pub fn read_report(&self, slug: &str) -> Res {
        self.read_report_with(slug, &|_| {}, &|| {}).map(|mut v| {
            if let Some(m) = v.as_object_mut() {
                m.remove(VERIFIED_KEY);
            }
            v
        })
    }

    /// `seam` is passed to the held reader and is also called with `"check:report"` right before the report check;
    /// `between` runs after the read and before the digest check (tests). A symlinked `campaigns` dir is refused by
    /// the held reader (`O_NOFOLLOW`), so every report read there settles `failed`: that fails closed on purpose.
    pub(crate) fn read_report_with(&self, slug: &str, seam: &dyn Fn(&str), between: &dyn Fn()) -> Res {
        use crate::control::sha256::hex_digest;
        use crate::vajra::held::{self, HeldError};
        if !bus::valid_stream_id(slug) {
            return Err(invalid("slug", "not a campaign slug"));
        }
        let verdict = |integrity: &str, text: Option<String>| {
            let mut v = json!({"slug": slug, "integrity": integrity});
            if let Some(t) = text {
                v["text"] = json!(t);
            }
            Ok(v)
        };
        // `integrity: "unknown"` plus a `reason` (a fixed code, see `reason`): which of the six ways the check could not run.
        let unknown = |why: Value| -> Res { Ok(json!({"slug": slug, "integrity": "unknown", "reason": why})) };
        let home = self.home.as_path();
        // Taken before anything is read, so this check is ordered against every other one (see `Verdicts`).
        let ticket = self.ticket();
        let allow = self.allow().map_err(|e| fail("io_error", e))?;
        let (dir, key) = (allow.campaigns_dir().to_path_buf(), allow.key_path());
        let h = match held::read_campaign(&dir, slug, &key, seam) {
            Ok(h) => h,
            Err(HeldError::NotFound) => return Err(fail("not_found", "no such campaign")),
            Err(HeldError::Failed(_)) | Err(HeldError::TooLarge("state.sig")) => {
                self.settle(slug, "failed", ticket);
                return verdict("integrity_failed", None);
            }
            Err(HeldError::TooLarge(name)) => return unknown(reason("oversize", Some(name.to_string()), None)),
            // The OS error text carries paths, so only the code is sent.
            Err(HeldError::Io(_)) => return unknown(reason("io_error", None, None)),
        };
        between();
        let bad = |this: &Self| {
            this.settle(slug, "failed", ticket);
            verdict("integrity_failed", None)
        };
        if !held::json_without_duplicate_keys(&h.campaign) || !held::json_without_duplicate_keys(&h.features) {
            return bad(self);
        }
        let (Ok(campaign), Ok(features)) =
            (serde_json::from_slice::<Value>(&h.campaign), serde_json::from_slice::<Value>(&h.features))
        else {
            return bad(self);
        };
        if !features.get("features").is_some_and(Value::is_array) {
            return bad(self);
        }
        // The digest covers only the file contents, so an intact signed campaign copied into another campaign's folder
        // keeps a valid signature. The slug it carries must be the one asked for, as the script's verify requires.
        if campaign.get("slug").and_then(Value::as_str) != Some(slug) {
            return bad(self);
        }
        let sig: Vec<u8> = h.sig.iter().copied().filter(|b| !matches!(b, b' ' | b'\r' | b'\n')).collect();
        if sig.len() != 64 || !sig.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return bad(self);
        }
        let sig = String::from_utf8_lossy(&sig).into_owned();
        let input = format!(
            "campaign {}\nfeatures {}\nprogress {}\nsig {}\n",
            hex_digest(&h.campaign),
            hex_digest(&h.features),
            hex_digest(&h.progress),
            sig
        );
        let mut bridge = self.bridge.clone();
        bridge.timeout = self.verify_timeout;
        // The campaign script dies on a missing jq ("jq is required", exit 1) before it dispatches verify-digest, so a
        // missing jq has to be found here, not left to look like a bad exit of the digest step.
        if bridge.find_jq().is_none() {
            return unknown(reason("jq_missing", None, None));
        }
        let o = match bridge.run(&Request::VerifyDigest { input: input.as_bytes().to_vec() }) {
            Ok(o) => o,
            Err(e) => return unknown(reason(bridge_failure(&e), None, None)),
        };
        // A run cut at the cap or killed by the timeout says nothing reliable about its exit code: a cut exit 3 must
        // not record a tamper. `exit()` is None for both, which falls to the reason below.
        match o.exit() {
            Some(0) => {}
            Some(3) => return bad(self),
            _ => return unknown(output_failure(&o, home)),
        }
        // featuresDefSha256: the exact canonicaliser the script uses, fed the held bytes. Output cut at the bridge's
        // cap would hash short and read as a tamper where plain `verify` says ok, so a truncated run is "unknown".
        let def = match bridge.run(&Request::FeaturesDef { features: h.features.clone() }) {
            Ok(o) if o.exit() == Some(0) => o.stdout.replace('\n', ""),
            Ok(o) if o.truncated && !o.timed_out && o.code == Some(0) => return unknown(reason("oversize", Some("features output".into()), None)),
            Ok(o) => return unknown(output_failure(&o, home)),
            Err(e) => return unknown(reason(bridge_failure(&e), None, None)),
        };
        if campaign.get("featuresDefSha256").and_then(Value::as_str) != Some(hex_digest(def.as_bytes()).as_str()) {
            return bad(self);
        }
        // "ok" is published once, only after every check that applies has passed (plain `verify` also fails a
        // recorded report that is missing or edited), so a concurrent listing can never see a partial success.
        seam("check:report");
        // The record hash (6i export): the sha256 of the exact digest lines the script just accepted, so a reader on this
        // Mac can match an export to the record it came from. It carries no key material.
        // `VERIFIED_KEY`: the campaign, features and progress exactly as checked here, for the proof label and its
        // write-ledger check (6i). `read_report` drops it.
        let progress = String::from_utf8_lossy(&h.progress).into_owned();
        let record = |v: Res| {
            v.map(|mut v| {
                v["record_sha256"] = json!(hex_digest(input.as_bytes()));
                v[VERIFIED_KEY] = json!({"campaign": campaign, "features": features, "progress": progress});
                v
            })
        };
        let want = campaign.get("reportSha256").and_then(Value::as_str).unwrap_or("");
        if want.is_empty() {
            self.settle(slug, "ok", ticket);
            return record(verdict("no_report", None));
        }
        let Some(report) = h.report else { return bad(self) };
        if hex_digest(&report) != want {
            return bad(self);
        }
        self.settle(slug, "ok", ticket);
        record(match String::from_utf8(report) {
            Ok(t) => verdict("ok", Some(t)),
            Err(_) => verdict("not_text", None),
        })
    }

    pub fn take_over(&self, stream: &str, on: bool) -> Res {
        self.sup.set_take_over(stream, on).map_err(|e| fail("session_error", e))?;
        Ok(json!({"stream": stream, "take_over": on}))
    }

    /// The repository roots a terminal may open in: the roots of the projects the owner registered (the app's own
    /// project store, written only by the project commands the window calls; never `runs.jsonl` or any other index a
    /// worker can write), and the run directories of the runs this app started or resumed in this process (the
    /// in-memory map). An archived project is put away and opens nothing. Each root's own `.claude/worktrees/*` folders
    /// are allowed too (see `terminal::policy::place`), which is where this app records every worker worktree. A store
    /// that cannot be read adds nothing: the run roots still stand.
    pub fn terminal_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = lock(&self.runs).values().map(|r| r.cwd.clone()).collect();
        if let Ok(l) = self.projects.list(false) {
            roots.extend(l.projects.iter().map(|p| PathBuf::from(&p.root)));
        }
        roots.sort();
        roots.dedup();
        roots
    }

    /// Stop a run this app started: end its session (SIGHUP, then SIGKILL after the grace) by its run id. Only a run that
    /// is live in this app can be stopped: any other id (finished, unknown, malformed) is refused, so it never reaches
    /// another process. The run leaves `active_runs` and stops holding its project once the session has exited.
    pub fn stop_run(&self, run_id: &str) -> Res {
        if !crate::ids::valid_run_id(run_id) {
            return Err(invalid("run_id", "not a run id"));
        }
        self.reap_runs();
        let sessions: Vec<String> = lock(&self.runs)
            .iter()
            .filter(|(s, r)| r.run_id == run_id && self.sup.is_running(s).unwrap_or(false))
            .map(|(s, _)| s.clone())
            .collect();
        if sessions.is_empty() {
            return Err(fail("not_found", "that run is not running in this app"));
        }
        for s in &sessions {
            self.sup.kill(s).map_err(|e| fail("io_error", e))?;
        }
        // `kill` returns after SIGKILL without waiting for the reader to reap the child: wait here, bounded, so Stop
        // never reports success for a run that is still listed as live. A session that is gone is stopped.
        for s in &sessions {
            if matches!(self.sup.wait(s, STOP_WAIT), Ok(None)) {
                return Err(fail("still_running", "the run did not end; try Stop again"));
            }
        }
        self.reap_runs();
        Ok(json!({"run_id": run_id, "stopped": sessions.len()}))
    }

    pub fn active_runs(&self) -> Res {
        self.reap_runs();
        let runs = lock(&self.runs).clone();
        let mut active: Vec<Value> = runs
            .iter()
            .filter(|(s, _)| self.sup.is_running(s).unwrap_or(false))
            .map(|(s, r)| json!({"stream": s, "session_id": r.session_id, "run_id": r.run_id, "campaign": r.campaign, "project": self.pinned_project(&r.run_id)}))
            .collect();
        active.sort_by(|a, b| a["stream"].as_str().cmp(&b["stream"].as_str()));
        Ok(json!({"count": active.len(), "runs": active}))
    }
}

// -------------------------------------------------------------------- helpers

/// How long `stop_run` waits for a killed session to be reaped before it says the run is still going.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// Recent transcript bytes kept for the Lead's `inspect_worker`.
const INSPECT_BYTES: usize = 16 * 1024;

fn worker_stream(agent_id: &str) -> String {
    format!("w-{agent_id}")
}

/// The stream a run's own Run lead transcript is tailed into. `run-` is the run's terminal and `lead-` a
/// Director-General's; agent ids are hex, so `rl-` never meets a worker's key in the transcript map either.
fn run_lead_stream(session_id: &str) -> String {
    format!("rl-{session_id}")
}

/// Longest reason text sent to the UI.
const REASON_DETAIL_MAX: usize = 200;

/// A verification step that could not give a verdict. `code` is one of a fixed set chosen here (`spawn_failed`, `timeout`,
/// `bad_exit`, `jq_missing`, `oversize`, `io_error`, and for evidence also `refused`, `no_run_registered`,
/// `outside_campaign`); `detail` is bounded, single-line text (see `reason_detail`) and is untrusted: show it as text only.
fn reason(code: &str, detail: Option<String>, exit_code: Option<i32>) -> Value {
    let mut v = json!({"code": code});
    if let Some(d) = detail.filter(|d| !d.is_empty()) {
        v["detail"] = json!(d);
    }
    if let Some(c) = exit_code {
        v["exit_code"] = json!(c);
    }
    v
}

fn bridge_failure(e: &BridgeError) -> &'static str {
    match e {
        BridgeError::Spawn(_) => "spawn_failed",
        BridgeError::Invalid(m) if m == "jq not found" => "jq_missing",
        BridgeError::Invalid(_) => "io_error",
    }
}

/// First non-empty line of `raw`, control characters dropped, the home directory shown as `~`, at most
/// `REASON_DETAIL_MAX` characters. The reason text of a script can name paths; the home is the part that identifies the user.
fn reason_detail(raw: &str, home: &Path) -> String {
    let mut line = raw.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    for h in [Some(home.to_path_buf()), home.canonicalize().ok()].into_iter().flatten() {
        let h = h.to_string_lossy().into_owned();
        if h.len() > 1 {
            line = line.replace(&h, "~");
        }
    }
    line.chars().filter(|c| !c.is_control()).take(REASON_DETAIL_MAX).collect()
}

/// A script that ran but did not give an answer: `timeout`, or `bad_exit` with its exit code and the first line of its
/// stderr (or the `error` of its JSON stdout).
fn output_failure(o: &Output, home: &Path) -> Value {
    if o.timed_out {
        return reason("timeout", None, None);
    }
    // Output cut at the bridge's cap: the exit code and the partial text of a cut run say nothing reliable.
    if o.truncated {
        return reason("oversize", Some("script output over the cap".into()), None);
    }
    let from_stdout = || serde_json::from_str::<Value>(o.stdout.trim()).ok().and_then(|v| v.get("error").and_then(Value::as_str).map(String::from));
    // The script's own missing-dependency message is a missing jq, not an unexplained exit.
    if o.stderr.contains("jq is required") {
        return reason("jq_missing", None, None);
    }
    let text = if o.stderr.trim().is_empty() { from_stdout().unwrap_or_default() } else { o.stderr.clone() };
    reason("bad_exit", Some(reason_detail(&text, home)), o.code)
}

/// What `check-evidence` said: green, refused (its `reasons[0]`), or did not answer.
fn evidence_outcome(o: &Output, home: &Path) -> Outcome {
    // A cut response cannot give a verdict, even if what was kept happens to parse.
    if o.truncated {
        return Outcome::Verdict(false, Some(output_failure(o, home)));
    }
    let parsed = serde_json::from_str::<Value>(o.stdout.trim()).ok();
    match (o.code, parsed) {
        (Some(0), Some(v)) if v.get("green").and_then(Value::as_bool) == Some(true) => Outcome::Verdict(true, None),
        (Some(0), Some(v)) => {
            let first = v.get("reasons").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str).unwrap_or("");
            Outcome::Verdict(false, Some(reason("refused", Some(reason_detail(first, home)), None)))
        }
        _ => Outcome::Verdict(false, Some(output_failure(o, home))),
    }
}

/// The answer of every `provider_key_*` command: a `KeyState` or a fixed error. Never echoes input.
fn key_state(account: &str, r: Result<bool, crate::providers::keychain::Error>) -> Res {
    match r {
        Ok(saved) => serde_json::to_value(crate::providers::contract::KeyState { account: account.into(), saved }).map_err(|e| fail("internal", e)),
        Err(e) => Err(fail(e.code(), e.detail())),
    }
}

/// `read_report_with`'s internal answer: the campaign and progress bytes its check verified (never sent to the UI).
pub(super) const VERIFIED_KEY: &str = "_verified";

fn invalid(field: &str, reason: &str) -> Value {
    json!({"error": "invalid_args", "detail": format!("{field}: {reason}")})
}



/// An existing absolute directory.
fn repo_dir(s: &str) -> Result<PathBuf, Value> {
    let p = PathBuf::from(s);
    if !p.is_absolute() || !p.is_dir() {
        return Err(invalid("cwd", "must be an existing absolute directory"));
    }
    Ok(p)
}


/// Claude Code's project dir name for a cwd: every non-alphanumeric is `-`.
fn project_slug(cwd: &Path) -> String {
    cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The largest run index the start-up prune reads whole; a bigger one skips the prune.
const PRUNE_INDEX_CAP: u64 = 64 << 20;

/// The control session dirs start-up pruning keeps besides the live ones: every session the whole run index names
/// (launch and Lead sessions), and every Lead session recorded under `<control>/lead/<run>/lead_session`. `None` when
/// the index can't be read whole: then nothing is pruned (a missed name would remove a dir a resume needs).
fn control_keep(data: &Path) -> Option<std::collections::HashSet<String>> {
    let mut keep = std::collections::HashSet::new();
    for e in runindex::entries_all(&data.join("runs.jsonl"), PRUNE_INDEX_CAP).ok()? {
        keep.insert(e.session_id);
        keep.extend(e.lead_session_id);
    }
    // The guarded run records keep their sessions whatever the index says (#179 codex P1): a worker that drops a run
    // from `runs.jsonl` must not get its control dir, nonce and acknowledged stops deleted. Each run's own session
    // (`session`, written by `record_run_pinned`) and its Lead's (`lead_session`) are kept. A record that exists but
    // can't be read whole (a link, an oversized file, an unreadable entry) prunes nothing at all, and neither does one
    // that isn't exactly a canonical session id once trimmed (#179 review): a lossy decode of invalid UTF-8, or any
    // other text, would keep a name that matches no dir while the real session's dir was deleted.
    let lead = data.join("control").join("lead");
    match std::fs::read_dir(&lead) {
        Ok(rd) => {
            for d in rd {
                let d = d.ok()?;
                for name in ["session", "lead_session"] {
                    match crate::control::fsx::read_nofollow_capped(&d.path().join(name), 256) {
                        Ok(b) => {
                            let id = String::from_utf8(b).ok()?;
                            let id = id.trim();
                            if !ids::valid_session_id(id) {
                                return None;
                            }
                            keep.insert(id.to_string());
                        }
                        // No such record, or the entry is no run dir: nothing to keep from it.
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ENOTDIR) => {}
                        Err(_) => return None,
                    }
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    Some(keep)
}

fn lines_json(lines: &[bus::Line]) -> Vec<Value> {
    lines.iter().map(|l| json!({"seq": l.seq, "text": &*l.text})).collect()
}

fn node_json(n: &Node, diff_of: &dyn Fn(&str) -> Option<Value>) -> Value {
    let mut v = json!({
        "id": n.id,
        "kind": format!("{:?}", n.kind).to_lowercase(),
        "title": n.title,
        "engine_id": n.engine_id,
        // The name the UI shows for the role (AC-2.1.3); the engine id is only a secondary field.
        "role": n.engine_id.as_deref().map(crate::crew::names::ui_name),
        "status": n.status.as_str(),
        "overlays": n.overlays,
        "provider": n.provider,
        "children": n.children.iter().map(|c| node_json(c, diff_of)).collect::<Vec<_>>(),
    });
    // A worker's change count, once counted; the field is left out (not null) while there is none. A core worker's
    // count comes with its ticket.
    if let Some(diff) = n.diff.clone().or_else(|| n.id.strip_prefix("agent:").and_then(diff_of)) {
        v["diff"] = diff;
    }
    if let Some(c) = &n.controls {
        v["controls"] = c.clone();
    }
    // A core worker's token use, as its CLI reported it; left out while it has reported none.
    if let Some(t) = &n.tokens {
        v["tokens"] = t.clone();
    }
    v
}

/// Wait up to `wait` for bus events, coalesce for `COALESCE`, and return the
/// `changed` payload, or `None` when nothing happened.
pub fn collect_changes(sub: &Subscriber, wait: Duration) -> Option<Value> {
    let first = sub.recv_timeout(wait)?;
    // A bare wake changes nothing the UI shows: the loop just looks again, at once.
    if first == Event::Wake && sub.is_empty() {
        return None;
    }
    std::thread::sleep(COALESCE);
    let mut streams = BTreeSet::new();
    let mut snapshot_needed = false;
    let mut add = |e: Event| match e {
        Event::Line { stream, .. } => {
            streams.insert(stream.to_string());
        }
        Event::SnapshotNeeded => snapshot_needed = true,
        Event::Wake => {}
    };
    add(first);
    while let Some(e) = sub.try_recv() {
        add(e);
    }
    if streams.is_empty() && !snapshot_needed {
        return None;
    }
    Some(json!({"streams": streams, "snapshot_needed": snapshot_needed}))
}

/// How often the app's loop looks at live runs (worker refresh, run reaping, App Nap).
pub const LIVE_WAIT: Duration = Duration::from_secs(1);
/// With nothing running the loop waits on the bus, waking on its own only this often: one housekeeping turn (a finished
/// worker that became safe to close, say its branch was pushed, is closed then), never a per-second timer.
pub const IDLE_WAIT: Duration = Duration::from_secs(5 * 60);
/// After the last run ends, housekeeping (automatic close of finished workers, reaping) goes on this long.
pub const AFTER_RUN: Duration = Duration::from_secs(120);

/// The app loop's pace: busy while a run is live and for `AFTER_RUN` after the last one ended, else at rest.
pub struct Pace {
    last_live: Option<Instant>,
}

impl Pace {
    /// A fresh pace starts busy: launch gets one `AFTER_RUN` window of housekeeping, so finished workers left from the
    /// last session are closed without waiting for a run.
    pub fn new(now: Instant) -> Self {
        Pace { last_live: Some(now) }
    }

    /// Whether this turn does housekeeping, and how long the next wait is.
    pub fn next(&mut self, live: bool, now: Instant) -> (bool, Duration) {
        if live {
            self.last_live = Some(now);
        }
        let busy = self.last_live.is_some_and(|t| now.saturating_duration_since(t) < AFTER_RUN);
        (busy, if busy { LIVE_WAIT } else { IDLE_WAIT })
    }
}

mod worker_diff;
pub mod workers;
mod claude_canary;
pub mod plan;
pub mod record;
mod record_app;
pub mod record_ledger;
pub mod runproto;
pub mod charter;
pub mod run_lead;
mod lead_start;
mod recover;
pub mod labs;
pub mod verify;
pub mod phases;
pub mod runlog;
pub mod runlog_store;
mod runlog_app;
pub use runlog_app::answered as run_log_answered;
#[cfg(test)]
mod runlog_tests;
pub mod worker_host;
mod instance;
mod arrivals;
pub(crate) mod caps;
mod closeout;
pub use closeout::WorktreeTerminals;
pub use proposals::StartOptions;
mod orchestrator;
mod proposals;
mod seat_env;
pub mod seat_start;
mod inbox;
pub mod prompt_wait;
mod projects;
mod import;
pub mod files;
#[cfg(test)]
mod files_tests;
mod wfresult;
mod decide;
mod lead;
mod sandbox;
mod board;
mod lead_acts;
mod runindex;
pub mod memory;
mod runview;
pub mod proof;
mod proof_app;
pub mod evidence_approval;
pub mod delivery;
mod state;
pub use state::Envelope;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod state_tests;

/// The preflight answer: the checks' rows, then a refused projects folder's row. A refused projects folder is shown
/// (what, where, what to do) and holds up starting a run: every start reads the project store to find the run's project
/// (FG-02c), so it would only be refused (#106 review).
/// The preflight rows whose fix is the engine's Terminal line (`preflight::run_with`'s `install`).
const ENGINE_ROWS: [&str; 3] = ["vajra doctor", "hooks registered", "workflow"];

/// Which launch the Start checks are read for (bhishma on #337 L1, Claude review on #337).
#[derive(Clone, Copy, Debug)]
pub(crate) enum GateKind<'a> {
    /// The classic engine (`launch_kind`: a start, a resume, an approval's resume): every required row.
    Classic,
    /// A seated run on its seats' own harnesses (`start_lead_run`): the projects folder, the git settings and git, plus
    /// the rows of the harnesses its seats run; never the classic engine's own rows (doctor, hooks, workflow, its tools).
    Seated(&'a [Engine]),
}

/// Owner decision D2 (2 Dec, recorded by vajra-1): a start with no worker picks on Codex (a plain Codex Run lead) is
/// checked like a seated Codex run, by its own harness's rows, never the classic engine's (the claude row, the doctor,
/// hooks, the workflow): a Codex-only Mac can start runs. Its confinement is its own launch's (`codex_run_lead_argv`
/// and the read-back); a missing codex is still refused by the launch. Set false to put plain Codex starts back
/// behind the classic gate.
pub(crate) const PLAIN_CODEX_OWN_GATE: bool = true;

impl GateKind<'static> {
    /// The checks for a start with no worker picks on `engine` (`launch_kind`: a start, a resume, an approval's resume).
    pub(crate) fn plain(engine: Engine, codex_own_gate: bool) -> Self {
        match engine {
            Engine::Codex if codex_own_gate => GateKind::Seated(&[Engine::Codex]),
            _ => GateKind::Classic,
        }
    }
}

/// The engines a start with no worker picks can run on, as `preflight` reports them (`start_for`).
const PLAIN_ENGINES: [Engine; 2] = [Engine::Claude, Engine::Codex];

/// The rows every seated run needs, whatever its harnesses.
const SEATED_ROWS: [&str; 3] = ["Projects folder", "Git settings for agents", "git"];
/// The rows a seated run needs when one of its seats runs Claude Code.
///
/// bhishma on #337 (M1), no policy change: the `sandbox` row is advisory for every start, classic and seated, the same
/// as on the Start screen, so it is not listed here and never blocks a launch; requiring it is an open owner decision.
/// A Claude Code seat also skips the doctor and hooks rows: the seat's own settings register the guard hook with
/// `onFailure: block`, so a missing guard fails closed. Every name in these lists must be a real preflight row (a test
/// pins it), so a typo cannot silently drop a check.
const CLAUDE_SEAT_ROWS: [&str; 1] = ["claude"];

/// The gate's answer on a `preflight` result for a launch of `kind`: `Ok` or `start_checks_failed`, naming the first
/// failing required row of that kind, its detail and its fix. Advisory rows never block.
fn gate_verdict(pf: &Value, kind: GateKind<'_>) -> Result<(), Value> {
    let rows = pf["rows"].as_array().map(Vec::as_slice).unwrap_or_default();
    let needed = |r: &&Value| match kind {
        GateKind::Classic => true,
        GateKind::Seated(harnesses) => {
            let n = r["name"].as_str().unwrap_or("");
            SEATED_ROWS.contains(&n) || (harnesses.contains(&Engine::Claude) && CLAUDE_SEAT_ROWS.contains(&n))
        }
    };
    if let Some(row) = rows.iter().filter(needed).find(|r| r["ok"] != true && r["advisory"] != true) {
        let name = row["name"].as_str().unwrap_or("a check");
        let mut e = fail("start_checks_failed", format!("{name}: {}", row["detail"].as_str().unwrap_or("did not pass")));
        e["check"] = json!(name);
        e["fix"] = row["fix"].clone();
        return Err(e);
    }
    // Fail closed: a classic answer that is not enabled with no failing row named is still refused.
    if matches!(kind, GateKind::Classic) && pf["start_enabled"] != true {
        return Err(fail("start_checks_failed", "the Start checks did not pass; check again in Settings"));
    }
    Ok(())
}

/// `start_for`: whether a start with no worker picks on each engine would pass the gate now, by engine id, worked out
/// by the same `gate_verdict` the launch runs, so the window can never enable a Start the core refuses or hold one it
/// allows. `start_enabled` stays the classic answer. Agents off (the startup git baseline) holds every engine.
fn start_for(pf: &Value, agents_off: bool, codex_own_gate: bool) -> Value {
    let m: serde_json::Map<String, Value> = PLAIN_ENGINES.iter().map(|e| (e.id().to_string(), json!(!agents_off && gate_verdict(pf, GateKind::plain(*e, codex_own_gate)).is_ok()))).collect();
    Value::Object(m)
}

fn preflight_json(rows: &[preflight::Row], projects_row: Option<Value>) -> Value {
    let mut ok = preflight::start_enabled(rows);
    let mut out: Vec<Value> = rows.iter().map(|r| json!({"name": r.name, "ok": r.ok, "detail": r.detail, "fix": r.fix, "advisory": r.advisory, "checked": r.checked})).collect();
    if let Some(row) = projects_row {
        out.push(row);
        ok = false;
    }
    json!({"rows": out, "start_enabled": ok})
}

/// Tests and the bench: engine and tool rows that all pass (`App::test_check_rows`' default in unit tests).
#[cfg(any(test, feature = "bench"))]
pub(crate) fn passing_check_rows() -> Vec<preflight::Row> {
    ["claude", "vajra doctor", "hooks registered", "git", "python3", "jq", "openssl", "workflow"]
        .into_iter()
        .map(|n| preflight::Row { name: n.into(), ok: true, detail: "ok".into(), fix: String::new(), advisory: false, checked: true })
        .collect()
}

/// Tests: make `dir` (created if needed) a project in the store under `data`, as the window's "Add project" does.
/// Returns its `p_` id. Idempotent: the same folder again is the same project.
#[cfg(test)]
pub(crate) fn test_project(data: &Path, home: &Path, dir: &Path) -> String {
    std::fs::create_dir_all(dir).unwrap();
    paths::ensure_private_dir(data).unwrap();
    crate::projects::store::Store::open(data, home).unwrap().add(dir, true).unwrap().project().id.clone()
}

/// The namespaced task id (`<run_id>.<task>`) and round of a workflow label such as `task.t1.r2`; `(None, None)` for
/// a label that names no task (`verify.r1`, `kb.search`). The workflow namespaces ids as `${RUN}.${id}`.
fn task_meta(run_id: &str, label: &str) -> (Option<String>, Option<u32>) {
    let mut parts = label.split('.');
    if parts.next() != Some("task") {
        return (None, None);
    }
    let Some(id) = parts.next().filter(|t| !t.is_empty()) else { return (None, None) };
    let round = parts.rev().find_map(|p| p.strip_prefix('r').and_then(|n| n.parse().ok()));
    (Some(format!("{run_id}.{id}")), round)
}

mod preferences;
