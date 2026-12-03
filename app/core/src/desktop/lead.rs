//! "Ask the Lead" at the app level (ADR-13): the three commands `ask_lead`, `cancel_ask` and `lead_status`.
//!
//! One ask is one headless `claude -p` turn (see `control::lead_run`). This file decides whether it may run (the run
//! is one this app launched, no ask is in flight, the Vajra guard is in place and proven), records it in the ledger
//! *before* it spawns, and streams the reply into the bus stream `lead-<run_id>`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use super::orchestrator::{self, Orchestrator};
use super::{App, Engine, Res, Run, project_slug, runindex};
use super::caps::GIT_META_CAP;
use crate::paths;
use crate::bus::Bus;
use crate::control::lead::{self, LeadError, frame};
use crate::control::lead_run::{self, Done, Handle, InitInfo, Limits, Sink, Tag};
use crate::control::lead_settings;
use crate::control::service::{AskRecord, AskState};
use crate::control::{fsx, nonce, sha256};
use crate::projects::store::StoreError;
use crate::crew::record::{self, LineKind};
use crate::crew::redact::Redactor;
use crate::ids;
use crate::lock;
use crate::projects::contract::{SessionKind, SessionStatus};
use crate::sessions::argv::{LeadArgv, build_lead_argv};
use crate::sessions::user_env;
use crate::vajra::bridge::Request;
use crate::vajra::preflight::find_on_path;

/// `read_only` detail for a run loaded from the index whose directory the app has no record of.
const NO_TRUSTED_CWD: &str = "the app has no trusted record of this run's directory (it was not asked about before the restart)";
/// File name of the run's directory inside `<data>/control/lead/<run_id>/`.
const CWD_FILE: &str = "cwd";
/// Where the run's project sits: the folder holding the nearest `.git` entry (`git_location`), as found at launch. The pin
/// is keyed by this LOCATION, never by what `.git` later contains.
const LOC_FILE: &str = "project_loc";
/// The canonical path of the run's folder as found at launch. The Director-General may only be asked about, and run in, a folder
/// that still resolves to exactly this (or another recorded folder of its own project); anything else was redirected and is refused.
const CWD_REAL_FILE: &str = "cwd_real";
/// The project's main checkout as resolved at launch (the pinned store project's recorded root), or `-` when it could not
/// be. Guarded like the others, and denied to other projects' Directors-General even if the project later leaves the store.
const MAIN_FILE: &str = "project_main";
/// Most other-project run folders the Director-General's deny rules hold; more refuses the ask (#80 review: never
/// drop one).
pub(super) const MAX_OTHER_ROOTS: usize = 256;

/// The other-project folders the Lead is denied (`App::isolation`).
#[derive(Debug, Default)]
pub(super) struct Isolation {
    /// Denied wholesale.
    pub deny: Vec<PathBuf>,
    /// Hold the Lead's own folder (a project nested inside another one): only their secret files are denied.
    pub secrets: Vec<PathBuf>,
}
/// The adapter that ran the run (`claude` or `codex`). Guarded like the cwd; `runs.jsonl` only ever hints.
const PROVIDER_FILE: &str = "provider";
/// The run's seats (ADR-16 16.3), guarded like the provider record.
const SEATS_FILE: &str = "seats.json";
const SESSION_FILE: &str = "session";
const CAMPAIGN_FILE: &str = "campaign";
/// Present for a run that started no new workflow (the approval-only resume).
const APPROVAL_ONLY_FILE: &str = "approval_only";
/// Unix seconds when the app launched the run. The run id is only a uniqueness label (it can name a future minute).
const STARTED_FILE: &str = "started";
/// The plain-words reason a run's workflow ended in error (written by the core, never by a worker's say-so alone).
const FAILED_FILE: &str = "failed";
/// The maxInFlight a workflow run was started with (a resume counts at it, #80 review).
const WORKERS_FILE: &str = "workers";
/// `read_only` detail for a run this app did not launch.
const NOT_OURS: &str = "run not launched by this app";
/// How long a passing `vajra-doctor.sh` answer is reused.
const DOCTOR_TTL: Duration = Duration::from_secs(60);
/// Most of a Lead transcript read back after a restart.
const REBUILD_BYTES: u64 = 4 * 1024 * 1024;
/// Where the guard script lives under `$HOME`.
const GUARD_SCRIPT: &str = ".claude/skills/vajra/hooks/pre-tool-use.sh";

/// Test seam: runs right after the settings file is written, before it is verified.
#[cfg(test)]
pub(super) type AfterWrite = Box<dyn Fn(&Path) + Send>;
/// Test only: runs in `ask_lead` after the orchestrator was first looked up and before the ask lock is taken.
#[cfg(test)]
pub(super) type BeforeAskLock = Box<dyn Fn() + Send>;

pub(super) struct Active {
    ask_id: String,
    handle: Arc<Handle>,
}

/// Everything the Lead needs that is not the run itself.
pub(super) struct LeadState {
    /// Resolve lazily and keep a successful absolute path. A miss can recover after installation.
    bin: Mutex<LeadBin>,
    /// The environment the Lead (and the self-test) runs with: `HOME`, `PATH`, `LANG`, `TERM`, `USER`, `SHELL`. Built
    /// once, at first use (`env()`), for the same reason.
    env: Mutex<Vec<(&'static str, OsString)>>,
    env_once: std::sync::Once,
    home: PathBuf,
    /// The running ask per project id. Taking the entry is the "one ask in flight per Director-General" lock, and the
    /// map's size is the app-wide turn count (`orchestrator::MAX_TURNS`).
    pub(super) active: Arc<Mutex<HashMap<String, Active>>>,
    /// (settings sha256, claude --version) pairs that passed the startup self-test.
    proven: Mutex<HashSet<(String, String)>>,
    /// Set when the app quits: no new ask starts.
    closing: AtomicBool,
    doctor: Mutex<Option<(Instant, bool)>>,
    limits: Mutex<Limits>,
    /// The app's own executable, for the `--mcp` server entry in `mcp.json`.
    exe: PathBuf,
    #[cfg(test)]
    pub(super) after_write: Mutex<Option<AfterWrite>>,
    #[cfg(test)]
    pub(super) before_ask_lock: Mutex<Option<BeforeAskLock>>,
}

enum LeadBin {
    Unresolved,
    Resolved(PathBuf),
    #[cfg(test)]
    Missing,
}

impl LeadState {
    pub(super) fn new(home: &Path) -> Self {
        Self {
            bin: Mutex::new(LeadBin::Unresolved),
            env: Mutex::new(Vec::new()),
            env_once: std::sync::Once::new(),
            home: home.to_path_buf(),
            active: Arc::new(Mutex::new(HashMap::new())),
            proven: Mutex::new(HashSet::new()),
            closing: AtomicBool::new(false),
            doctor: Mutex::new(None),
            limits: Mutex::new(Limits::default()),
            exe: std::env::current_exe().unwrap_or_default(),
            #[cfg(test)]
            after_write: Mutex::new(None),
            #[cfg(test)]
            before_ask_lock: Mutex::new(None),
        }
    }

    /// Drop the cached doctor verdict: the next ask runs the doctor again (after the sandbox settings change).
    pub(super) fn forget_doctor(&self) {
        *lock(&self.doctor) = None;
    }

    /// Was a `claude` binary found (the resume check's "is the provider installed")? Resolves it like `bin` does.
    pub(super) fn claude_found(&self) -> bool {
        self.bin().is_some()
    }

    fn bin(&self) -> Option<PathBuf> {
        self.bin_with(|| resolve_claude(&self.home, &crate::vajra::preflight::path_dirs()))
    }

    fn bin_with(&self, resolve: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
        let mut bin = lock(&self.bin);
        match &*bin {
            LeadBin::Resolved(path) => return Some(path.clone()),
            #[cfg(test)]
            LeadBin::Missing => return None,
            LeadBin::Unresolved => {}
        }
        let path = resolve()?;
        *bin = LeadBin::Resolved(path.clone());
        Some(path)
    }

    /// The Lead's environment. Built at the first call, like `bin`.
    fn env(&self) -> Vec<(&'static str, OsString)> {
        self.env_once.call_once(|| *lock(&self.env) = user_env());
        lock(&self.env).clone()
    }

    #[cfg(test)]
    pub(super) fn set_bin(&self, p: Option<PathBuf>) {
        *lock(&self.bin) = p.map_or(LeadBin::Missing, LeadBin::Resolved);
    }

    #[cfg(test)]
    pub(super) fn set_env(&self, e: Vec<(&'static str, OsString)>) {
        self.env_once.call_once(|| {});
        *lock(&self.env) = e;
    }

    #[cfg(test)]
    pub(super) fn set_limits(&self, l: Limits) {
        *lock(&self.limits) = l;
    }
}

/// The claude binary as an absolute path: the resolved user PATH first, then the places installers put it.
pub fn resolve_claude(home: &Path, path_dirs: &[PathBuf]) -> Option<PathBuf> {
    if let Some(p) = find_on_path("claude", path_dirs) {
        return p.is_absolute().then_some(p);
    }
    let mut dirs: Vec<PathBuf> = vec![
        home.join(".local/bin"),
        home.join(".claude/local"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    // nvm: newest node version first (numeric, so v22.18.0 beats v9.11.2).
    dirs.extend(crate::userpath::nvm_bins(home));
    find_on_path("claude", &dirs)
}

fn io(e: impl std::fmt::Display) -> LeadError {
    LeadError::Io(e.to_string())
}

fn sha_hex(bytes: &[u8]) -> String {
    sha256::hex_digest(bytes)
}

/// What a run needs to be asked about.
pub(super) struct Target {
    /// Loaded from `runs.jsonl` (after a restart) rather than from a run this app life launched.
    pub(super) from_disk: bool,
    pub(super) session_id: String,
    pub(super) run_id: String,
    pub(super) cwd: PathBuf,
    pub(super) nonces: Redactor,
}

/// Bus lines of one ask: `<tag>\t<cleaned text>`.
struct StreamSink {
    bus: Arc<Bus>,
    stream: String,
    red: Redactor,
    on_init: Box<dyn FnMut(&InitInfo) + Send>,
}

impl StreamSink {
    fn push(&self, tag: &str, text: &str) {
        let _ = self.bus.push(&self.stream, &format!("{tag}\t{}", self.red.clean(text)));
    }
}

impl Sink for StreamSink {
    fn init(&mut self, info: &InitInfo) {
        (self.on_init)(info);
    }
    fn event(&mut self, tag: Tag, text: &str) {
        self.push(tag.as_str(), text);
    }
}

/// The self-test's sink: it keeps every raw line so the canary can be looked for in all of stdout.
struct Probe {
    raw: String,
}

impl Sink for Probe {
    fn raw(&mut self, line: &str) {
        self.raw.push_str(line);
        self.raw.push('\n');
    }
    fn event(&mut self, _: Tag, _: &str) {}
}

/// The Director-General cannot be asked: why, in words.
fn status_off(why: String) -> Res {
    Ok(json!({"available": false, "read_only_reason": why, "busy": false, "name": orchestrator::NAME}))
}

/// `status_off` with what to do (`fix`, in words) and the action the window offers for it (`open_setup` links to the
/// setup step that fixes it). Worded without naming one agent CLI: the Director-General's harness is a setup choice.
fn status_fix(why: String, fix: &str, action: Option<&str>) -> Res {
    let mut v = status_off(why)?;
    v["fix"] = json!(fix);
    if let Some(action) = action {
        v["action"] = json!(action);
    }
    Ok(v)
}

const NO_AGENT_CLI: &str = "The Director-General's agent CLI isn't installed.";
const AGENT_CLI_FIX: &str = "Install it in Setup, then return here and check again.";
const SETUP_FIX: &str = "Finish the steps in Setup, then come back here.";

/// `status_off` for a lookup that failed. A store refusal says which, so the window can offer "Add this folder as a
/// project" (decision Q1).
fn store_refusal(e: &LeadError) -> Res {
    let mut v = status_off(e.detail().unwrap_or_else(|| e.code().to_string()))?;
    if let LeadError::NotAProject(_) | LeadError::ProjectArchived | LeadError::ProjectMissing = e {
        let j = e.to_json();
        for k in ["error", "action", "path"] {
            if let Some(x) = j.get(k) {
                v[k] = x.clone();
            }
        }
    }
    Ok(v)
}

impl App {
    // ---------------------------------------------------------------- commands

    /// The Lead chat's state for a run: can it be asked, and is a question running now?
    pub fn lead_status(&self, run_id: &str) -> Res {
        self.lead_status_mode(run_id, false)
    }

    pub fn lead_status_mode(&self, run_id: &str, metadata_only: bool) -> Res {
        if !ids::valid_run_id(run_id) {
            return Err(super::invalid("run_id", "must be YYYYMMDD-HHMM"));
        }
        let t = match self.lead_target(run_id) {
            Ok(t) => t,
            Err(e) => return status_off(e.detail().unwrap_or_else(|| NOT_OURS.to_string())),
        };
        let orch = match self.orchestrator_for_run(&t.run_id, &t.cwd) {
            Ok(o) => o,
            Err(e) => return store_refusal(&e),
        };
        // After a restart the bus is empty; bring the history back from the Director-General's own transcript.
        self.rebuild_lead_stream(&orch, &self.project_redactor(Some(&t), &orch));
        self.orchestrator_status(&orch, metadata_only)
    }

    /// `lead_status` by project (FG-02c, decision Q2): the project's Director-General, with no run needed. A read only:
    /// nothing is created and no stand-in conversation is carried over (the first ask does that), so a project never
    /// asked reads `not_started`. A conversation that exists has its stream rebuilt from the transcript after a restart,
    /// redacted with every nonce of the project's runs (`project_redactor`), as the run form does (M6).
    pub fn lead_status_for_project(&self, project_id: &str) -> Res {
        self.lead_status_for_project_mode(project_id, false)
    }

    pub fn lead_status_for_project_mode(&self, project_id: &str, metadata_only: bool) -> Res {
        if !crate::projects::contract::valid_project_id(project_id) {
            return Err(super::invalid("project_id", "must be a project id"));
        }
        let project = match self.active_project(project_id) {
            Ok(p) => p,
            Err(e) => return store_refusal(&e),
        };
        match self.recorded_orchestrator(project_id) {
            Ok(Some(orch)) => {
                self.rebuild_lead_stream(&orch, &self.project_redactor(None, &orch));
                self.orchestrator_status(&orch, metadata_only)
            }
            Ok(None) => {
                // Shown as conversation 1 in the project's folder, which is what its first ask starts.
                let orch = Orchestrator { id: project.id.clone(), root: PathBuf::from(&project.root), dir: self.orchestrator_dir(&project.id), generation: 1, session: None };
                let mut v = self.orchestrator_status(&orch, metadata_only)?;
                if v["state"] == "idle" {
                    v["state"] = json!("not_started");
                    v["reason"] = json!("not asked yet");
                }
                Ok(v)
            }
            Err(e) => status_off(e.detail().unwrap_or_else(|| e.code().to_string())),
        }
    }

    /// The ADR-15 2.1 state of one Director-General.
    fn orchestrator_status(&self, orch: &Orchestrator, metadata_only: bool) -> Res {
        let with_conversation = |status: Res| {
            let mut out = status?;
            out["project_id"] = json!(orch.id);
            out["project_name"] = json!(self.projects.get(&orch.id).ok().map(|p| p.name));
            out["generation"] = json!(orch.generation);
            out["stream"] = json!(orch.stream());
            Ok(out)
        };
        if metadata_only {
            return with_conversation(Ok(json!({})));
        }
        let busy = lock(&self.lead.active).get(&orch.id).map(|a| a.ask_id.clone());
        if self.lead.bin().is_none() {
            return with_conversation(status_fix(NO_AGENT_CLI.into(), AGENT_CLI_FIX, Some("open_setup")));
        }
        // M1 (vajra-174): the cheap preconditions an ask checks before it spawns, read now, so the header says "can't
        // answer" with the fix before the person types rather than after. An ask in flight already passed them.
        if busy.is_none() {
            if let Err(e) = self.ask_preconditions() {
                let why = e.detail().unwrap_or_else(|| e.code().to_string());
                // Agents off (git baseline) has its own fix; the setup step shows the same row.
                let fix = self.workers.off_fix().filter(|f| !f.is_empty()).unwrap_or(SETUP_FIX);
                return with_conversation(match e {
                    LeadError::GuardMissing(_) | LeadError::DoctorFailed => status_fix(why, fix, Some("open_setup")),
                    LeadError::ManagedWorkerGuard(_) => status_fix(why, "Ask your Claude Code administrator to verify Vajra's guard policy, then check again.", None),
                    LeadError::ProjectGuardUnavailable(_) => status_fix(why, "Check the project's Claude Code settings and enable hooks, then check again.", None),
                    LeadError::UnguardedDataDir => status_fix(why, "Quit Vajra and relaunch it without setting VAJRA_DESKTOP_DATA to use the default data folder.", None),
                    _ => status_off(why),
                });
            }
        }
        // ADR-15 2.1 states, each with its reason in words.
        let running = self.running_in_project(&orch.id);
        let (state, reason) = match (&busy, running) {
            (Some(_), _) => ("thinking", "answering a question"),
            (None, true) => ("running", "a run of this project is going"),
            (None, false) => ("idle", "waiting for a question"),
        };
        let mut out = json!({
            "available": true, "busy": busy.is_some(), "name": orchestrator::NAME, "state": state, "reason": reason,
        });
        if let Some(id) = busy {
            out["ask_id"] = json!(id);
        }
        with_conversation(Ok(out))
    }

    /// The project whose Director-General is running ask `ask_id`, if one is.
    pub(super) fn ask_owner(&self, ask_id: &str) -> Option<String> {
        lock(&self.lead.active).iter().find(|(_, a)| a.ask_id == ask_id).map(|(p, _)| p.clone())
    }

    /// Whether a run of project `pid` is going now: one pinned to it whose process is still alive. `runs` keeps finished runs
    /// for their crew views, so presence there is not liveness (the supervisor's state is).
    pub(super) fn running_in_project(&self, pid: &str) -> bool {
        let live: Vec<String> = lock(&self.runs).iter().filter(|(s, _)| self.sup.is_running(s).unwrap_or(false)).map(|(_, r)| r.run_id.clone()).collect();
        live.iter().any(|run| self.pinned_project(run).as_deref() == Some(pid))
    }

    /// Cancel the question that is running: the Lead's whole process group is killed.
    pub fn cancel_ask(&self, ask_id: &str) -> Res {
        if !lead::valid_ulid(ask_id) {
            return Err(super::invalid("ask_id", "must be a ULID"));
        }
        let handle = lock(&self.lead.active).values().find(|a| a.ask_id == ask_id).map(|a| a.handle.clone());
        match handle {
            Some(h) => {
                h.cancel();
                Ok(json!({"ask_id": ask_id, "state": "failed", "reason": "cancelled"}))
            }
            None => Err(json!({"error": "ask_not_found"})),
        }
    }

    /// App quit: refuse new asks, kill every Lead (and self-test) process group, and wait for the driver threads to
    /// reap them. Without this a Lead would outlive the app with no watchdog, and a restarted app could `--resume`
    /// the same Lead session while the orphan still writes it.
    pub fn shutdown_lead(&self) {
        {
            // Under the same lock the ask takes, so no ask slips in after this point.
            let _active = lock(&self.lead.active);
            self.lead.closing.store(true, Ordering::SeqCst);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let handles: Vec<Arc<Handle>> = lock(&self.lead.active).values().map(|a| a.handle.clone()).collect();
            if handles.is_empty() || Instant::now() >= deadline {
                break;
            }
            for h in &handles {
                h.cancel();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Ask the Lead one question about a run. Returns once the Lead is spawned; the reply streams into
    /// `lead-<run_id>`. The first ask after a start, or after the generated settings or the CLI version change,
    /// first runs the startup self-test (one or two tiny turns, a few seconds), so the call can take that long.
    /// The ask can be cancelled meanwhile: `cancel_ask` kills the self-test process too, because both share the
    /// ask's handle, and the call then returns `cancelled`.
    pub fn ask_lead(&self, run_id: &str, text: &str) -> Res {
        self.ask_lead_expecting(run_id, text, None).map_err(|e| e.to_json())
    }

    /// `ask_lead` aimed at conversation `expect` (a receipt's `expect_generation`): checked again under the ask lock, so
    /// a "New conversation" that lands first turns the ask into `stale_generation`, never into a turn of the new one.
    pub(super) fn ask_lead_expecting(&self, run_id: &str, text: &str, expect: Option<u32>) -> Result<Value, LeadError> {
        if !ids::valid_run_id(run_id) {
            return Err(LeadError::Invalid("run_id: must be YYYYMMDD-HHMM".into()));
        }
        // The Director-General's project comes from the store: a refused projects folder says so, with what to do, before
        // any other precondition (#106 review).
        if let Some(u) = self.projects.unavailable() {
            return Err(orchestrator::projects_unavailable(u));
        }
        self.data_dir_guarded()?;
        let target = self.lead_target(run_id)?;
        let orch = self.orchestrator_for_run(&target.run_id, &target.cwd)?;
        self.ask_orchestrator(Some(&target), orch, text, expect)
    }

    /// Ask a project's Director-General with no run (M6, FG-02c decision Q2): the project's lead chat agent exists before
    /// any run does. Everything after finding the Director-General is the run form's: one ask per project, the turn cap,
    /// the generation recheck, the guard preconditions, the isolation and own-folder rules, the settings check, the
    /// fail-closed self-test and the ledger line before the spawn. It can propose runs (`propose_run`); only a human
    /// starts one (`start_proposal`). Nothing here starts a run.
    pub fn ask_lead_for_project(&self, project_id: &str, text: &str) -> Res {
        self.ask_lead_for_project_expecting(project_id, text, None).map_err(|e| e.to_json())
    }

    /// `ask_lead_for_project` aimed at conversation `expect`, as `ask_lead_expecting`.
    pub(super) fn ask_lead_for_project_expecting(&self, project_id: &str, text: &str, expect: Option<u32>) -> Result<Value, LeadError> {
        // `project_orchestrator` checks the id and the projects folder first (#106 review), then the store's active project.
        let orch = self.project_orchestrator(project_id)?;
        self.data_dir_guarded()?;
        self.ask_orchestrator(None, orch, text, expect)
    }

    /// The shared body of both ask forms: `target` is the run asked about, or `None` for a project ask.
    fn ask_orchestrator(&self, target: Option<&Target>, orch: Orchestrator, text: &str, expect: Option<u32>) -> Result<Value, LeadError> {
        let bin = self.lead.bin().ok_or(LeadError::ClaudeNotFound)?;
        let ask_id = lead::new_ulid(SystemTime::now())?;
        // The nonce of every session of the project's runs, plus every live one, is redacted from the text.
        let red = self.project_redactor(target, &orch);
        let framed = match target {
            Some(t) => frame(&ask_id, &t.run_id, text, &red)?,
            None => lead::frame_for_project(&ask_id, text, &red)?,
        };
        #[cfg(test)]
        if let Some(f) = lock(&self.lead.before_ask_lock).as_ref() {
            f();
        }

        // One ask in flight per Director-General: two `--resume` writers would fork its transcript. And at most
        // `MAX_TURNS` turns across the app.
        let handle = Handle::new();
        {
            let mut active = lock(&self.lead.active);
            if self.lead.closing.load(Ordering::SeqCst) {
                return Err(LeadError::ShuttingDown);
            }
            if active.contains_key(&orch.id) {
                return Err(LeadError::Busy);
            }
            if active.len() >= orchestrator::MAX_TURNS {
                return Err(LeadError::TurnsFull);
            }
            active.insert(orch.id.clone(), Active { ask_id: ask_id.clone(), handle: handle.clone() });
        }
        // #82 review: the generation and session are read again now that this ask holds the project's entry.
        // `new_conversation` bumps them only while no entry is held, so this copy is the current conversation; the one
        // read before the lock may predate a "New conversation" and must never be resumed or re-published.
        // The project is checked again here, not only when the request came in: one archived meanwhile gets nothing.
        let fresh = self.active_project(&orch.id).and_then(|_| self.orchestrator(&orch.id, &orch.root));
        let fresh = fresh.and_then(|o| match expect {
            Some(g) if g != o.generation => Err(LeadError::StaleGeneration(o.generation)),
            _ => Ok(o),
        });
        let orch = match fresh {
            Ok(o) => o,
            Err(e) => {
                lock(&self.lead.active).remove(&orch.id);
                return Err(e);
            }
        };
        let started = self.start_ask(target, &orch, &bin, &ask_id, &framed, &handle, red);
        if started.is_err() {
            lock(&self.lead.active).remove(&orch.id);
        }
        started
    }

    // ---------------------------------------------------------------- the run

    /// The run, if this app launched or resumed it: in memory, or in `runs.jsonl`. A finished run still counts.
    /// A run id is only minute-based, so it must name exactly one (campaign, session): if the live runs and the whole
    /// index hold two different ones for it, nothing is selected and the ask is refused, never guessed.
    pub(super) fn lead_target(&self, run_id: &str) -> Result<Target, LeadError> {
        let live: Vec<Run> = lock(&self.runs).values().filter(|r| r.run_id == run_id).cloned().collect();
        let indexed: Vec<runindex::Entry> = runindex::entries(&self.data.join("runs.jsonl")).into_iter().filter(|e| e.run_id == run_id).collect();
        let mut ids: HashSet<(String, String)> = live.iter().map(|r| (r.campaign.clone(), r.session_id.clone())).collect();
        ids.extend(indexed.iter().map(|e| (e.campaign.clone(), e.session_id.clone())));
        if ids.len() > 1 {
            return Err(LeadError::Invalid("run_id: more than one run has this id; it cannot be told apart".into()));
        }
        if let Some(mut r) = live.into_iter().next() {
            self.add_disk_nonce(&mut r.nonces, &r.session_id);
            return Ok(Target { from_disk: false, session_id: r.session_id, run_id: r.run_id, cwd: r.cwd, nonces: r.nonces });
        }
        // A run loaded from disk (after a restart): its control nonce is still on disk and must stay out of the
        // ask text, the ledger, the bus and the rebuilt history.
        let e = indexed.into_iter().next_back().ok_or(LeadError::ReadOnly(NOT_OURS))?;
        // The index is worker-writable, so its `cwd` is only a claim: the app's own record under the guarded control
        // dir (written when the run was first asked about) must exist and agree, or the run is not served.
        match self.read_run_cwd(run_id) {
            Some(c) if c == e.cwd => {}
            _ => return Err(LeadError::ReadOnly(NO_TRUSTED_CWD)),
        }
        let mut nonces = Redactor::default();
        self.add_disk_nonce(&mut nonces, &e.session_id);
        Ok(Target { from_disk: true, session_id: e.session_id, run_id: e.run_id, cwd: e.cwd, nonces })
    }

    /// `<data>/control/lead/<run_id>/`: the app's guarded record of a run it launched (directory, session, campaign and
    /// project). It sits under the directory the worker guard protects; `runs.jsonl` (worker-writable) is not trusted.
    fn lead_sid_dir(&self, run_id: &str) -> PathBuf {
        self.data.join("control").join("lead").join(run_id)
    }

    /// Record the run's directory under the guarded control dir. Called from the launch/resume path, where the app
    /// itself has just chosen the directory, so a finished run that was never asked about can still be asked after a
    /// restart. A failure only means the Lead is refused for that run later (fail closed); the launch is unaffected.
    ///
    /// It also records the run's session id and campaign (ADR-14): `runs.jsonl` is worker-writable, so a plan approval
    /// or reject trusts only an index line whose directory, session and campaign all equal this record.
    #[cfg(test)]
    pub(super) fn record_run(&self, run_id: &str, cwd: &Path, session_id: &str, campaign: &str, workflow: bool, started: i64) -> std::io::Result<()> {
        let project = self.projects.find_by_path(cwd).ok().flatten().map(|p| p.id);
        self.record_run_as(run_id, cwd, project.as_deref(), session_id, campaign, workflow, started)
    }

    /// `record_run` with a store project chosen by the caller; the location is the folder's own now (tests only).
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_run_as(&self, run_id: &str, cwd: &Path, project: Option<&str>, session_id: &str, campaign: &str, workflow: bool, started: i64) -> std::io::Result<()> {
        self.record_run_pinned(run_id, cwd, &git_location(cwd), project, session_id, campaign, workflow, started)
    }

    /// `record_run` with the exact (location, store project) pair the launch checked (`launch_project`), written before
    /// anything is spawned: neither is read from the repo again, so a `.git` the launched process creates or redirects
    /// afterwards cannot change what was pinned (#80 review).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_run_pinned(&self, run_id: &str, cwd: &Path, loc: &Path, project: Option<&str>, session_id: &str, campaign: &str, workflow: bool, started: i64) -> std::io::Result<()> {
        let control = self.data.join("control");
        fsx::private_dir(&control)?;
        fsx::private_dir(&control.join("lead"))?;
        let dir = self.lead_sid_dir(run_id);
        fsx::private_dir(&dir)?;
        fsx::write_atomic(&dir, SESSION_FILE, session_id.as_bytes())?;
        fsx::write_atomic(&dir, CAMPAIGN_FILE, campaign.as_bytes())?;
        fsx::write_atomic(&dir, STARTED_FILE, started.to_string().as_bytes())?;
        if !workflow {
            fsx::write_atomic(&dir, APPROVAL_ONLY_FILE, b"1")?;
        }
        // The project is pinned now, as the launch found it before spawning (ADR-15 2.3). A folder that is no project
        // gets no pin (the launch refuses one; a record made otherwise is refused when asked about).
        if let Some(p) = project {
            fsx::write_atomic(&dir, orchestrator::PROJECT_FILE, p.as_bytes())?;
        }
        fsx::write_atomic(&dir, LOC_FILE, loc.to_string_lossy().as_bytes())?;
        // The main checkout, resolved once at launch (#80 review): the pinned store project's root; a folder that is no
        // project is its own checkout. A pin the store cannot read now is recorded as unresolved (`-`).
        let main: Option<PathBuf> = match project {
            Some(p) => self.projects.get(p).ok().map(|p| PathBuf::from(p.root)),
            None => Some(loc.to_path_buf()),
        };
        fsx::write_atomic(&dir, MAIN_FILE, main.as_ref().map_or("-".into(), |m| m.to_string_lossy()).as_bytes())?;
        let real = std::fs::canonicalize(cwd)?;
        fsx::write_atomic(&dir, CWD_REAL_FILE, real.to_string_lossy().as_bytes())?;
        // The cwd goes last: a run with a cwd record has its session and campaign records too.
        fsx::write_atomic(&dir, CWD_FILE, cwd.to_string_lossy().as_bytes()).map(|_| ())
    }

    /// Record the maxInFlight a workflow run started with, next to its guarded record.
    pub(super) fn record_run_workers(&self, run_id: &str, workers: u32) -> std::io::Result<()> {
        fsx::write_atomic(&self.lead_sid_dir(run_id), WORKERS_FILE, workers.to_string().as_bytes()).map(|_| ())
    }

    /// The maxInFlight to count a resume of (`session_id`, `campaign`) at: the newest of its workflow runs whose guarded
    /// record vouches for the index line (same folder, session and campaign) and holds a valid count. Otherwise (a run
    /// from before the record, or one nothing vouches for) the default.
    pub(super) fn original_workers(&self, session_id: &str, campaign: &str) -> u32 {
        let entries = super::runindex::entries(&self.data.join("runs.jsonl"));
        for e in entries.iter().rev().filter(|e| e.session_id == session_id && e.campaign == campaign) {
            let Some((cwd, sid, camp, workflow)) = self.read_run_record(&e.run_id) else { continue };
            if !workflow || sid != session_id || camp != campaign || cwd != e.cwd {
                continue;
            }
            let w = fsx::read_nofollow(&self.lead_sid_dir(&e.run_id).join(WORKERS_FILE)).ok().and_then(|b| String::from_utf8(b).ok()).and_then(|s| s.trim().parse::<u32>().ok());
            if let Some(w) = w.filter(|w| (1..=16).contains(w)) {
                return w;
            }
        }
        super::caps::DEFAULT_RUN_WORKERS
    }

    /// Record, before the run starts, which adapter it runs on. A run launched by this build always has this record, so a
    /// resume trusts it and never the worker-writable index. A failure here refuses the launch.
    pub(super) fn record_run_provider(&self, run_id: &str, engine: crate::adapter::Engine) -> std::io::Result<()> {
        let control = self.data.join("control");
        fsx::private_dir(&control)?;
        fsx::private_dir(&control.join("lead"))?;
        let dir = self.lead_sid_dir(run_id);
        fsx::private_dir(&dir)?;
        fsx::write_atomic(&dir, PROVIDER_FILE, engine.id().as_bytes()).map(|_| ())
    }

    /// Record, before the run starts, the seats it was approved with (`seats.json`, atomic). Returns the sha256 of the
    /// exact bytes written, which the `requested` line carries as `seats_sha256`. A failure refuses the start.
    pub(super) fn record_run_seats(&self, run_id: &str, seats: &Value) -> std::io::Result<String> {
        let control = self.data.join("control");
        fsx::private_dir(&control)?;
        fsx::private_dir(&control.join("lead"))?;
        let dir = self.lead_sid_dir(run_id);
        fsx::private_dir(&dir)?;
        let bytes = serde_json::to_vec(seats).map_err(std::io::Error::other)?;
        fsx::write_atomic(&dir, SEATS_FILE, &bytes)?;
        Ok(crate::control::sha256::hex_digest(&bytes))
    }

    /// The guarded seats of a run: `Ok(None)` only when the record does not exist (a v1 run). Any other failure (a refused
    /// link, a permissions error, truncated or malformed JSON) is an error, so a caller can fail closed.
    #[allow(dead_code)] // 6d reads it at resume
    pub(super) fn read_run_seats(&self, run_id: &str) -> std::io::Result<Option<Value>> {
        match fsx::read_nofollow(&self.lead_sid_dir(run_id).join(SEATS_FILE)) {
            Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// A resume starts a new run that keeps the seats, the evidence trust and the campaign slug of the one it continues:
    /// copied, never recomputed. `Ok(None)` when `from` has no seats; an unreadable source is an error and writes nothing.
    #[allow(dead_code)] // 6d is its first caller (resume)
    pub(super) fn copy_run_seats(&self, from: &str, to: &str) -> std::io::Result<Option<String>> {
        match self.read_run_seats(from)? {
            Some(v) => self.record_run_seats(to, &v).map(Some),
            None => Ok(None),
        }
    }

    /// The guarded provider of a run: `Some` for a run this build launched, `None` for one from before providers
    /// existed (all of which ran on claude) or whose record is unreadable.
    pub(super) fn read_run_provider(&self, run_id: &str) -> Option<crate::adapter::Engine> {
        let body = fsx::read_nofollow(&self.lead_sid_dir(run_id).join(PROVIDER_FILE)).ok()?;
        crate::adapter::Engine::from_id(String::from_utf8(body).ok()?.trim())
    }

    /// The guarded (cwd, session id, campaign) of a run, or `None` if any part is missing (a run from before this
    /// record existed is not trusted for plan decisions).
    pub(super) fn read_run_record(&self, run_id: &str) -> Option<(PathBuf, String, String, bool)> {
        let text = |f: &str| fsx::read_nofollow(&self.lead_sid_dir(run_id).join(f)).ok().and_then(|b| String::from_utf8(b).ok());
        let workflow = !self.lead_sid_dir(run_id).join(APPROVAL_ONLY_FILE).exists();
        Some((self.read_run_cwd(run_id)?, text(SESSION_FILE)?.trim().to_string(), text(CAMPAIGN_FILE)?.trim().to_string(), workflow))
    }

    /// When the app launched the run (unix seconds), or `None` if it was not recorded.
    /// Record, under the guarded control dir, why a run's workflow ended in error. Written once; the first reason stays.
    pub(super) fn write_run_failure(&self, run_id: &str, message: &str) {
        let dir = self.lead_sid_dir(run_id);
        if fsx::read_nofollow(&dir.join(FAILED_FILE)).is_ok() {
            return;
        }
        let _ = fsx::write_atomic(&dir, FAILED_FILE, message.as_bytes());
    }

    /// The recorded reason a run failed, if any (plain text, bounded).
    pub(super) fn read_run_failure(&self, run_id: &str) -> Option<String> {
        if !crate::ids::valid_run_id(run_id) {
            return None;
        }
        let body = fsx::read_nofollow_capped(&self.lead_sid_dir(run_id).join(FAILED_FILE), 4096).ok()?;
        Some(String::from_utf8_lossy(&body).chars().take(500).collect::<String>()).filter(|s| !s.trim().is_empty())
    }

    pub(super) fn read_run_started(&self, run_id: &str) -> Option<i64> {
        let body = fsx::read_nofollow(&self.lead_sid_dir(run_id).join(STARTED_FILE)).ok()?;
        String::from_utf8(body).ok()?.trim().parse::<i64>().ok().filter(|t| *t > 0)
    }

    /// What the Director-General is denied, decided from recorded IDENTITY only (ADR-15 D8, the isolation model of #80, on the store
    /// id pinned at launch):
    ///
    /// - The Director-General's own folders are exactly the `cwd_real`, `project_loc` and `project_main` recorded under the guard for
    ///   runs pinned to its store project, and that project's recorded root. The folder it is asked about must EQUAL one of them
    ///   (canonical path): a folder or parent replaced by a link, or moved, resolves to something else and the ask is refused.
    ///   Nothing about which project a folder belongs to is inferred from containment between paths.
    /// - Every folder recorded for any OTHER project (each other store project's root, archived ones too, and every folder recorded
    ///   for a run not pinned to this project) is denied wholesale, except one that holds the Director-General's own folder (a
    ///   project nested inside another): that one gets only the secret-file rules, since denying it whole would deny itself.
    /// - Any ambiguity refuses: a folder recorded under two projects, one of another project's folders resolving to the
    ///   Director-General's own, a record that exists but cannot be read, a store that cannot be listed in full, a main checkout that
    ///   could not be resolved, an own run recorded by an older build (no `cwd_real` / `project_loc`; start a new run), or more
    ///   than `MAX_OTHER_ROOTS` folders.
    pub(super) fn isolation(&self, own_run: &str, repo: &Path) -> Result<Isolation, LeadError> {
        let guard = |m: &str| LeadError::GuardMissing(m.into());
        if let Some(u) = self.projects.unavailable() {
            return Err(orchestrator::projects_unavailable(u));
        }
        // This run's project: its guarded store identity (`store_identity`: a store id pin, or a stand-in pin that validates to
        // one, #103 review). A pin that does not validate is refused.
        let own = match self.store_identity(own_run) {
            Ok(Some(p)) => p,
            Ok(None) => return Err(guard("this run's project was not recorded when it was launched; start a new run")),
            Err(()) => return Err(guard("this run's project record does not match its folder; start a new run")),
        };
        // Resolved first, as before the split, so the refusals keep their order; `isolation_of` resolves it again.
        std::fs::canonicalize(repo).map_err(|_| guard("this run's folder cannot be resolved"))?;
        if self.read_run_cwd_real(own_run).is_none() || self.read_run_loc(own_run).is_none() {
            return Err(guard("this run was recorded by an older build and its folder cannot be checked; start a new run"));
        }
        self.isolation_of(&own, repo)
    }

    /// `isolation` for a project's Director-General asked with no run (M6). The project is the store's own record, which
    /// workers cannot write, so there is no run pin to validate and no run record to check; every rule after that (the
    /// identity check of `repo` against the store root by path and by device and inode, the deny and secret rules for
    /// every other project's folders, every refusal and the cap) is `isolation`'s, unchanged.
    pub(super) fn isolation_for_project(&self, project_id: &str, repo: &Path) -> Result<Isolation, LeadError> {
        if let Some(u) = self.projects.unavailable() {
            return Err(orchestrator::projects_unavailable(u));
        }
        if !crate::projects::contract::valid_project_id(project_id) {
            return Err(LeadError::Invalid("project_id: must be a project id".into()));
        }
        self.isolation_of(project_id, repo)
    }

    /// The shared body of both `isolation` forms, for store project `own` asked in `repo`.
    fn isolation_of(&self, own: &str, repo: &Path) -> Result<Isolation, LeadError> {
        let guard = |m: &str| LeadError::GuardMissing(m.into());
        let own = own.to_string();
        let own_real = std::fs::canonicalize(repo).map_err(|_| guard("this run's folder cannot be resolved"))?;
        let listing = self.projects.list(true).map_err(|e| match e {
            StoreError::Unavailable(u) => orchestrator::projects_unavailable(&u),
            _ => guard("the project list could not be read for the deny rules"),
        })?;
        if listing.truncated {
            return Err(guard("the project list is too large to build the deny rules"));
        }
        // A record the store could not read (unreadable or malformed `project.json`) is a project whose root would be missing
        // from the deny rules, runs or none: the inventory is partial, so the ask refuses (#104 review).
        if listing.skipped > 0 {
            return Err(guard("a project record cannot be read, so the deny rules would miss its folder"));
        }
        let unreadable = || guard("a launch record cannot be read, so the Director-General cannot tell which folders are other projects'");
        let runs = self.try_recorded_runs().map_err(|_| unreadable())?;
        let mut own_folders: Vec<PathBuf> = Vec::new();
        // Each other record's folders to deny: (owned, bookkeeping, legacy record).
        let mut candidates: Vec<(Vec<PathBuf>, Vec<PathBuf>, bool)> = Vec::new();
        // The store: this project's recorded root is its own; every other project's root (archived ones too: archiving hides a
        // project, it does not make its folder readable to others) is another's. A run launched in a SUBFOLDER of a plain
        // project, or below a project registered inside a Git checkout, records that subfolder or the checkout while its
        // Director-General runs in this root (#103 review). The root is its own only as the store recorded it: compared without
        // resolving it again (the store keeps it canonical) and by device and inode, so a root moved away, or replaced by a link
        // or another folder, still refuses.
        // The run records below hold that root by path (`project_main` is the store's root at launch), so they never admit it:
        // only this check does.
        let mut own_root: Option<PathBuf> = None;
        // Ownership versus bookkeeping (#103 review), the same for every record with a validated store identity: what a project
        // OWNS is its store root and the folders its runs really ran in (`cwd_real`). A record's checkout location and main
        // checkout are Git bookkeeping, which projects registered in one checkout (siblings, or a checkout and a project nested in
        // it) share: never an ownership claim, still counted for this run's identity check, and another project's still denied
        // (secret files only when they hold this run's folder). A record without a store identity has only its recorded folders
        // to tell its project by, so all of them count as owned. Ambiguity is one folder OWNED by two projects.
        let mut own_owned: Vec<PathBuf> = Vec::new();
        let mut other_owned: Vec<PathBuf> = Vec::new();
        for p in listing.projects {
            let root = PathBuf::from(&p.root);
            if p.id == own {
                use std::os::unix::fs::MetadataExt;
                let same_inode = std::fs::metadata(&own_real).is_ok_and(|m| (m.dev(), m.ino()) == (p.root_key.dev, p.root_key.ino));
                if root == own_real && same_inode {
                    own_folders.push(root.clone());
                }
                own_owned.push(root.clone());
                own_root = Some(root);
            } else {
                other_owned.push(root.clone());
                candidates.push((vec![root], Vec::new(), false));
            }
        }
        for run in runs {
            let present = |f: &str| std::fs::symlink_metadata(self.lead_sid_dir(&run).join(f)).is_ok();
            let Some(cwd) = self.read_run_cwd(&run) else {
                // No cwd file is a launch that never completed (the cwd is written last); one that exists but cannot be read refuses.
                if present(CWD_FILE) {
                    return Err(unreadable());
                }
                continue;
            };
            // Which records are this project's (#103 review): the guarded store identity of every record, never its folder or
            // key. Runs of one store project are one project whatever folders they started in; a pin that does not validate
            // (or no pin) belongs to no project, so its folders are another's.
            let pid = self.store_identity(&run).ok().flatten();
            if present(orchestrator::PROJECT_FILE) && self.pinned_project(&run).is_none() {
                return Err(unreadable());
            }
            let (cwd_real, loc) = (self.read_run_cwd_real(&run), self.read_run_loc(&run));
            if (present(CWD_REAL_FILE) && cwd_real.is_none()) || (present(LOC_FILE) && loc.is_none()) {
                return Err(unreadable());
            }
            // The main checkout: this run's own record, or any record of the same project that resolved it (a later launch repairs
            // an unresolved one). Recorded unresolved by every record of the project: it cannot be protected, so the ask is refused.
            let main = match self.project_main_of(&run, pid.as_ref()) {
                Some(Some(m)) => Some(m),
                Some(None) if pid.as_deref() == Some(own.as_str()) => None,
                Some(None) => return Err(guard("another project's main checkout could not be resolved, so the Director-General cannot deny it; start that project once from its main folder, then ask again")),
                None => None,
            };
            if pid.as_deref() == Some(own.as_str()) {
                own_owned.extend(cwd_real.iter().cloned());
                // The store root is admitted only by the exact path and device/inode check above, never by a record holding it by
                // path: a root moved away and replaced at the same path must refuse.
                own_folders.extend(cwd_real.into_iter().chain(loc).chain(main).filter(|f| own_root.as_ref() != Some(f)));
                continue;
            }
            // The run folder and its canonical folder (its store root is listed above); and the bookkeeping: the recorded location
            // and the resolved main checkout.
            let mut owned: Vec<PathBuf> = std::iter::once(cwd).chain(cwd_real.clone()).collect();
            let mut bookkeeping: Vec<PathBuf> = loc.into_iter().chain(main).collect();
            if pid.is_none() {
                owned.append(&mut bookkeeping);
            }
            other_owned.extend(owned.iter().skip(1).cloned());
            // A record from the shipped build (no location) is skipped for identity but its folder is still denied like any other
            // project's, unless it resolves to the Director-General's own folder: the same folder, launched again, is the same project.
            candidates.push((owned, bookkeeping, !present(LOC_FILE)));
        }
        // The identity check: the asking folder is exactly one of its own project's recorded folders, or its registered root.
        if !own_folders.contains(&own_real) {
            return Err(guard("this run's folder no longer resolves to a folder recorded for its project (it or a parent was moved or replaced), so the Director-General is not started"));
        }
        // Ambiguity: one folder owned by two projects.
        if other_owned.iter().any(|f| own_owned.contains(f)) {
            return Err(guard("a folder is recorded under two different projects, so the Director-General cannot tell which one owns it"));
        }
        let mut iso = Isolation::default();
        for (owned, bookkeeping, legacy) in candidates {
            let n = owned.len();
            for (i, dir) in owned.into_iter().chain(bookkeeping).enumerate() {
                let real = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
                if real == own_real && legacy {
                    continue;
                }
                // Another project's bookkeeping that is this project's own folder (the checkout a nested project records) is not
                // denied: it is this project's, and no claim of the other's.
                if i >= n && (real == own_real || own_owned.contains(&dir) || own_owned.contains(&real)) {
                    continue;
                }
                if real == own_real {
                    return Err(guard("another project's folder resolves to this run's own folder, so the Director-General cannot tell which one owns it"));
                }
                if iso.deny.contains(&dir) || iso.secrets.contains(&dir) {
                    continue;
                }
                if iso.deny.len() + iso.secrets.len() >= MAX_OTHER_ROOTS {
                    return Err(guard(&format!("more than {MAX_OTHER_ROOTS} other project folders to deny; the Director-General cannot be started with all of them")));
                }
                // A folder that holds the Director-General's own (a project nested in this one): secret files only, or it would be denied itself.
                if own_real.starts_with(&real) {
                    iso.secrets.push(dir);
                } else {
                    iso.deny.push(dir);
                }
            }
        }
        Ok(iso)
    }

    /// The folders denied wholesale (`isolation`), for tests.
    #[cfg(test)]
    pub(super) fn other_project_roots(&self, own_run: &str, repo: &Path) -> Result<Vec<PathBuf>, LeadError> {
        self.isolation(own_run, repo).map(|i| i.deny)
    }

    /// The folders of the asking run's OWN project (the store project pinned to `own_run` at launch) that need the secret-file
    /// rules: the project's main checkout (`root`) plus, for every recorded run pinned to the same project, its checkout root
    /// (`project_loc`), its recorded main checkout and the folder it ran in, from the guarded records and never the
    /// worker-writable index or `.git`. A folder inside another already listed is covered by its `**` rules and left out. A
    /// record that exists but cannot be read refuses, and so does more than `MAX_OTHER_ROOTS` folders.
    pub(super) fn own_project_folders(&self, own_run: &str, root: &Path) -> Result<Vec<PathBuf>, LeadError> {
        // The project and its runs by their guarded store identity, as in `isolation` (#103 review).
        let own = self
            .store_identity(own_run)
            .ok()
            .flatten()
            .ok_or_else(|| LeadError::GuardMissing("this run's project was not recorded when it was launched; start a new run".into()))?;
        self.own_project_folders_for(&own, root)
    }

    /// `own_project_folders` for store project `own` itself, with no run (M6): the same folders, the same refusals.
    pub(super) fn own_project_folders_for(&self, own: &str, root: &Path) -> Result<Vec<PathBuf>, LeadError> {
        let own = own.to_string();
        let mut out: Vec<PathBuf> = vec![root.to_path_buf()];
        let unreadable = || LeadError::GuardMissing("a record of this project's runs cannot be read, so the Director-General cannot guard all of its folders".into());
        for run in self.try_recorded_runs().map_err(|_| unreadable())? {
            let Some(cwd) = self.read_run_cwd(&run) else {
                // No cwd file is a launch that never completed; one that exists but cannot be read refuses.
                if std::fs::symlink_metadata(self.lead_sid_dir(&run).join(CWD_FILE)).is_ok() {
                    return Err(unreadable());
                }
                continue;
            };
            if self.store_identity(&run).ok().flatten().as_deref() != Some(own.as_str()) {
                continue;
            }
            // The project's recorded main checkout too: a submodule first launched from an outside worktree has no run in it, and
            // `isolation` leaves it out of other projects' rules because it is this project's own. Unresolved (`-`) adds nothing.
            let main = self.project_main_of(&run, Some(&own)).flatten();
            // A location record that exists but cannot be read leaves the checkout root unknown: refuse, never guard only the subfolder.
            // No location file at all is the shipped format, which pins nothing; its folder is still guarded below.
            let loc = self.read_run_loc(&run);
            if loc.is_none() && std::fs::symlink_metadata(self.lead_sid_dir(&run).join(LOC_FILE)).is_ok() {
                return Err(unreadable());
            }
            // The run's checkout root (a worktree started in a subfolder still guards its whole root), its main checkout, and the
            // folder it ran in (its own spelling, which an alias of the root needs). Dropped only when BOTH its spelling and its
            // real path sit under `d`: a folder spelled under `d` (a symlink) can really be outside it, and one spelled differently
            // (`/var` vs `/private/var`) needs its own supplied-form rules.
            for folder in loc.into_iter().chain(main).chain(std::iter::once(cwd)) {
                let real = std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
                let covered = |d: &PathBuf| folder.starts_with(d) && real.starts_with(std::fs::canonicalize(d).unwrap_or_else(|_| d.clone()));
                if out.iter().any(covered) {
                    continue;
                }
                if out.len() >= MAX_OTHER_ROOTS {
                    return Err(LeadError::GuardMissing(format!("more than {MAX_OTHER_ROOTS} folders of this project to guard; the Director-General cannot be started with all of them")));
                }
                out.push(folder);
            }
        }
        Ok(out)
    }

    /// The main checkout recorded for `run`'s project: `Some(Some(path))` when known, `Some(None)` when it was recorded
    /// unresolved (`-`) and no record pinned to the same store project knows it, `None` when `run` recorded nothing. This is
    /// the one resolver: a launch that resolves the checkout records it, and that knowledge serves every run of the same
    /// project, so an earlier unresolved launch is repaired by it (#80 review). Run folders are denied separately and stay
    /// denied either way.
    fn project_main_of(&self, run: &str, pid: Option<&String>) -> Option<Option<PathBuf>> {
        let read = |r: &str| -> Option<Option<PathBuf>> {
            let path = self.lead_sid_dir(r).join(MAIN_FILE);
            // Absent: this record never named a checkout. Present but unreadable: unresolved (refused), never "nothing recorded".
            if std::fs::symlink_metadata(&path).is_err() {
                return None;
            }
            let Some(m) = fsx::read_nofollow(&path).ok().and_then(|b| String::from_utf8(b).ok()) else { return Some(None) };
            Some(if m.trim() == "-" { None } else { Some(PathBuf::from(m.trim())).filter(|p| p.is_absolute()) })
        };
        let own = read(run)?;
        if own.is_some() {
            return Some(own);
        }
        // No readable pin: nothing else can vouch for it, so it stays unresolved (refused), not "nothing recorded".
        let Some(pid) = pid else { return Some(None) };
        for other in self.recorded_runs() {
            if other != run && self.store_identity(&other).ok().flatten().as_ref() == Some(pid) {
                if let Some(Some(m)) = read(&other) {
                    return Some(Some(m));
                }
            }
        }
        Some(None)
    }

    /// Every run with a record under the guarded control dir, newest first.
    pub(super) fn recorded_runs(&self) -> Vec<String> {
        self.try_recorded_runs().unwrap_or_default()
    }

    /// Like `recorded_runs`, but a directory (or an entry) that cannot be read is an error, not an empty list.
    fn try_recorded_runs(&self) -> std::io::Result<Vec<String>> {
        let mut runs = Vec::new();
        let entries = match std::fs::read_dir(self.data.join("control").join("lead")) {
            Ok(r) => r,
            // No directory yet: no run has been launched, which is a real "no records".
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(runs),
            Err(e) => return Err(e),
        };
        for e in entries {
            if let Ok(n) = e?.file_name().into_string() {
                if ids::valid_run_id(&n) {
                    runs.push(n);
                }
            }
        }
        runs.sort_unstable_by(|a, b| b.cmp(a));
        Ok(runs)
    }

    /// The project a launch in `cwd` runs under, and the location it was found at: the exact pair a launch records before it
    /// spawns anything (`record_run_pinned`), read from the guarded run records before any Git metadata is read (#80
    /// review, on the store id).
    ///
    /// A project sits at the LOCATION of the nearest `.git` entry above `cwd` (`git_location`; the folder itself when there
    /// is none), unless a DEEPER recorded location holds the folder (its nested `.git` was removed or renamed), which keeps the
    /// folder's original membership. The first guarded launch at a location pins it to a store project and records both.
    /// Every later launch at the same location reuses that pin, whatever `.git` now contains: the root, a subfolder and a
    /// sibling resolve alike, and a worker that rewrites `.git` cannot move any of them to another project. A nested
    /// repository has its own `.git` at another location, so it is its own project, but a NEW location inside a pinned Git
    /// project's tree is admitted only as a nested repo or a submodule (`project_of_new_location`). A location can hold
    /// several store projects (folders registered inside one checkout with no `.git` of their own): there the store project
    /// whose root holds the folder (the deepest root from the folder up to the location, by device and inode, never by
    /// `.git`) is the launch's, and another project's pin at the location is that project's alone (#104 review). A pin of a
    /// project rooted outside the location always applies, so records that disagree still refuse. Whatever decided it, the
    /// project's recorded root must still be the folder the store added (`root_is_recorded`), or the launch refuses.
    ///
    /// Records of one location that disagree on its project refuse rather than guess, and so does a record that exists but
    /// cannot be read. A record with no `project_loc` (the shipped build's format) pins nothing and is skipped: nothing is
    /// migrated or written back for it. A record with a location but no store pin (or a pre-store `k_` stand-in pin) gets its
    /// store project once, from its guarded location (`migrate_old_pin`). The pinned project must still be active.
    pub(super) fn launch_project(&self, cwd: &Path) -> Result<(PathBuf, crate::projects::contract::Project), Value> {
        let unreadable = || super::fail("project_membership_inconsistent", "an earlier run's launch record cannot be read, so this folder's project cannot be confirmed");
        // A refused projects folder (#106 review) refuses every start and resume with what is wrong and what to do, never a
        // misleading record or I/O error from the store calls below.
        if let Some(u) = self.projects.unavailable() {
            return Err(orchestrator::projects_unavailable(u).to_json());
        }
        // The directory of runs must list: an unlistable one reads as "no run here" and would pin the folder afresh.
        let runs = self.try_recorded_runs().map_err(|_| unreadable())?;
        let real = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let mut recorded: Vec<(PathBuf, String)> = Vec::new();
        for r in runs {
            let dir = self.lead_sid_dir(&r);
            if self.read_run_cwd(&r).is_none() {
                // No cwd file is a launch that never completed (the cwd is written last); one that exists but cannot be read refuses.
                if std::fs::symlink_metadata(dir.join(CWD_FILE)).is_ok() {
                    return Err(unreadable());
                }
                continue;
            }
            if std::fs::symlink_metadata(dir.join(LOC_FILE)).is_err() {
                // The shipped build's format pins nothing, so there is nothing for this launch to be consistent with. It is left
                // untouched, and `isolation` still denies its folder as another project's.
                continue;
            }
            recorded.push((self.read_run_loc(&r).ok_or_else(unreadable)?, r));
        }
        let mut want = git_location(cwd);
        for (l, _) in &recorded {
            if real.starts_with(l) && l.components().count() > want.components().count() {
                want = l.clone();
            }
        }
        let mut ids: Vec<String> = Vec::new();
        for (l, r) in &recorded {
            if *l != want {
                continue;
            }
            let pid = match self.pinned_project(r) {
                Some(p) if crate::projects::contract::valid_project_id(&p) => p,
                // Migrated from the old run's OWN guarded folder, as `store_identity` and `run_project` resolve it: never the
                // location, which several store projects can share (#104 review). The first loop checked the folder reads.
                _ => match self.migrate_old_pin(r, &self.read_run_cwd(r).ok_or_else(unreadable)?)? {
                    Some(p) => p,
                    // A well-formed old record whose folder is no project now: it names no project to keep.
                    None => continue,
                },
            };
            if !ids.contains(&pid) {
                ids.push(pid);
            }
        }
        // One location can hold several store projects (folders registered inside one checkout without a `.git` of their own),
        // so a pin at it is this folder's only when its project holds the folder (#104 review). A pin of a project rooted
        // INSIDE the location applies only if that root holds the folder and no deeper store root (by device and inode) does;
        // the others are other projects sharing the location, and a launch with none left is a new one (the store decides).
        // A pin of a project rooted outside the location (a worktree's repository, a plain folder above) always applies, so
        // records that disagree still refuse below. A pinned root that was replaced keeps the pin here and refuses at the end.
        if !ids.is_empty() {
            let listing = self.projects.list(true).map_err(|e| match e {
                StoreError::Unavailable(u) => orchestrator::projects_unavailable(&u).to_json(),
                _ => unreadable(),
            })?;
            if listing.truncated {
                return Err(unreadable());
            }
            let depth = |r: &Path| r.components().count();
            let owner = store_root_holding(&listing.projects, &real, &want).map(|p| depth(Path::new(&p.root)));
            ids.retain(|pid| match listing.projects.iter().find(|p| p.id == *pid).map(|p| PathBuf::from(&p.root)) {
                Some(r) if r.starts_with(&want) => real.starts_with(&r) && owner.is_none_or(|d| depth(&r) >= d),
                _ => true,
            });
        }
        let project = match ids.len() {
            0 => self.project_of_new_location(&want, cwd)?,
            1 => self.active_project(&ids[0]).map_err(|e| e.to_json())?,
            _ => return Err(super::fail("project_membership_inconsistent", "earlier runs of this folder were recorded under different projects")),
        };
        // A pin names a project, not a path: the folder at the project's recorded root must still be the one the store added
        // (same device and inode, not a symlink, the same canonical path), or a directory created where a moved or deleted
        // root was would launch, and resume, under the old project (#104 review). Never read from `.git`, so a rewrite of its
        // metadata changes nothing here.
        if !root_is_recorded(&project) {
            return Err(super::fail("project_membership_inconsistent", "this project's folder was moved or replaced since it was added; add the folder again"));
        }
        Ok((want, project))
    }

    /// The store project for a NEW project location `want`, from ONE look at its `.git` and never a second walk.
    ///
    /// Only a pinned GIT project's tree constrains what nests under it (a plain folder's pin, like `$HOME`'s, leaves every
    /// location under it unconstrained). Outside every such tree it is the store project of the folder (`project_of_folder`).
    /// Inside one, the location may become its own project only if its `.git` is (a) a real directory (not a symlink) with
    /// no `commondir` file: a self-contained nested repository, identified by that directory; or (b) a `gitdir:` file (read at
    /// most `GIT_META_CAP` bytes) whose canonical target is admitted by `nested_identity` against an enclosing Git project's
    /// common dir as the store recorded it: a submodule, or a linked worktree of the enclosing project or of a submodule
    /// inside it. Its project is then the store project rooted at `want` or recorded with that identity as its common dir;
    /// none is `not_a_project`, never the enclosing project. Anything else (a pointer into another project, a symlinked or
    /// oversized `.git`, a redirecting `commondir`, an unresolvable target, a `.git` removed from the pinned tree) refuses
    /// with `project_membership_inconsistent` and is never pinned. An enclosing pin whose project the store cannot read
    /// counts as a Git project with no known common dir (fail closed).
    fn project_of_new_location(&self, want: &Path, cwd: &Path) -> Result<crate::projects::contract::Project, Value> {
        let mut enclosing: Vec<Option<PathBuf>> = Vec::new();
        for r in self.recorded_runs() {
            let (Some(loc), Some(pid)) = (self.read_run_loc(&r), self.pinned_project(&r)) else { continue };
            if loc == want || !want.starts_with(&loc) {
                continue;
            }
            let common = match self.projects.get(&pid) {
                // The store recorded the common dir canonical: one that now resolves anywhere else (replaced by a symlink,
                // or under a redirected parent) has been redirected and admits nothing (#80 review). It still constrains.
                Ok(p) => match p.root_key.git_common_dir {
                    Some(c) => exact_self(Path::new(&c)),
                    None => continue, // a plain project's pin
                },
                Err(_) => None,
            };
            if !enclosing.contains(&common) {
                enclosing.push(common);
            }
        }
        if enclosing.is_empty() {
            return self.project_of_folder(cwd).map_err(|e| e.to_json());
        }
        let refuse = |why: &str| super::fail("project_membership_inconsistent", why);
        let git = want.join(".git");
        let md = std::fs::symlink_metadata(&git).map_err(|_| refuse("this folder's .git cannot be read"))?;
        let identity = if md.is_dir() {
            if std::fs::symlink_metadata(git.join("commondir")).is_ok() {
                return Err(refuse("this folder's .git points at another project's common dir"));
            }
            // This very directory; a swap to a link between the check and here no longer names `want/.git`.
            let key = std::fs::canonicalize(&git).map_err(|_| refuse("this folder's .git cannot be read"))?;
            if key.parent() != Some(want) || key.file_name() != Some(std::ffi::OsStr::new(".git")) {
                return Err(refuse("this folder's .git changed while it was checked"));
            }
            key
        } else if md.is_file() {
            let body = fsx::read_nofollow_capped(&git, GIT_META_CAP).ok().and_then(|b| String::from_utf8(b).ok()).ok_or_else(|| refuse("this folder's .git cannot be read or is too large"))?;
            let target = body.lines().next().and_then(|l| l.strip_prefix("gitdir:")).map(str::trim).filter(|t| !t.is_empty());
            let real = target.and_then(|t| std::fs::canonicalize(want.join(t)).ok());
            match real.and_then(|real| enclosing.iter().flatten().find_map(|common| nested_identity(&real, common))) {
                Some(identity) => identity,
                None => return Err(refuse("this folder's .git is neither a nested repository nor a submodule of the enclosing project")),
            }
        } else {
            return Err(refuse("this folder's .git is neither a nested repository nor a submodule of the enclosing project"));
        };
        self.project_with_identity(want, &identity, cwd)
    }

    /// The project an admitted nested location names, found without reading its `.git` again: the store project whose root
    /// is the deepest folder from the canonical `cwd` up to `want` (by device and inode, so a project registered at a
    /// subfolder of the nested checkout is its own, #104 review), else the one recorded with `identity` as its common dir,
    /// compared by canonical path.
    fn project_with_identity(&self, want: &Path, identity: &Path, cwd: &Path) -> Result<crate::projects::contract::Project, Value> {
        let listing = self.projects.list(true).map_err(|e| match e {
            StoreError::Unavailable(u) => orchestrator::projects_unavailable(&u).to_json(),
            e => super::fail("io", e),
        })?;
        if listing.truncated {
            return Err(super::fail("io", "the project store could not be read whole"));
        }
        let real = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let hit = store_root_holding(&listing.projects, &real, want).cloned().or_else(|| {
            listing.projects.into_iter().find(|p| p.root_key.git_common_dir.as_ref().and_then(|c| exact_self(Path::new(c))).as_deref() == Some(identity))
        });
        match hit {
            Some(p) if p.archived.is_some() => Err(LeadError::ProjectArchived.to_json()),
            Some(p) => Ok(p),
            None => Err(LeadError::NotAProject(cwd.to_string_lossy().into_owned()).to_json()),
        }
    }

    /// The canonical folder pinned when the run was launched.
    pub(super) fn read_run_cwd_real(&self, run_id: &str) -> Option<PathBuf> {
        let body = fsx::read_nofollow(&self.lead_sid_dir(run_id).join(CWD_REAL_FILE)).ok()?;
        let p = PathBuf::from(String::from_utf8(body).ok()?.trim());
        p.is_absolute().then_some(p)
    }

    /// The project location pinned when the run was launched.
    fn read_run_loc(&self, run_id: &str) -> Option<PathBuf> {
        let body = fsx::read_nofollow(&self.lead_sid_dir(run_id).join(LOC_FILE)).ok()?;
        let p = PathBuf::from(String::from_utf8(body).ok()?.trim());
        p.is_absolute().then_some(p)
    }

    /// The one-time migration of the old record formats to a store pin, for `launch_project`. A well-formed record (guarded
    /// cwd, session and campaign) with no pin, or with a pre-store `k_` stand-in pin that its guarded cwd still gives, gets
    /// the store project of its guarded cwd now, written back under the guard (`cwd` is that guarded cwd, never
    /// the run's location): `Ok(Some(id))`. `Ok(None)` when that folder
    /// is no project (nothing is written). Anything else (a pin file that is not a valid id or stand-in, a stand-in its
    /// folder no longer gives, a record missing its session or campaign, a write that fails) refuses.
    fn migrate_old_pin(&self, run_id: &str, cwd: &Path) -> Result<Option<String>, Value> {
        let refuse = |why: &str| Err(super::fail("project_membership_inconsistent", why));
        let dir = self.lead_sid_dir(run_id);
        let file = dir.join(orchestrator::PROJECT_FILE);
        if std::fs::symlink_metadata(&file).is_ok() {
            match self.pinned_project(run_id) {
                Some(k) if ids::valid_standin_ref(&k) && orchestrator::project_ref(cwd).0 == k => {}
                Some(k) if ids::valid_standin_ref(&k) => return refuse("an earlier run of this folder was recorded under another project"),
                _ => return refuse("an earlier run of this folder has an unreadable project record"),
            }
        }
        if self.read_run_record(run_id).is_none() {
            return refuse("an earlier run of this folder has no recorded project");
        }
        let Some(p) = self.projects.find_by_path(cwd).map_err(|_| super::fail("project_membership_inconsistent", "the project list could not be read"))? else {
            return Ok(None);
        };
        if fsx::write_atomic(&dir, orchestrator::PROJECT_FILE, p.id.as_bytes()).is_err() {
            return refuse("an earlier run's project could not be recorded");
        }
        Ok(self.pinned_project(run_id).filter(|q| *q == p.id))
    }

    pub(super) fn read_run_cwd(&self, run_id: &str) -> Option<PathBuf> {
        let body = fsx::read_nofollow(&self.lead_sid_dir(run_id).join(CWD_FILE)).ok()?;
        let p = PathBuf::from(String::from_utf8(body).ok()?.trim());
        p.is_absolute().then_some(p)
    }

    /// Every nonce that could appear in the project's shared Director-General conversation: the persisted nonce of the
    /// session of EVERY recorded run of this project (read from the guarded records), the in-memory nonce history of
    /// each live run of it, and every live control session's. The conversation is shared by all of the project's runs,
    /// so history replayed after a restart for run B must not show run A's nonce.
    /// With no run (`t` is `None`, a project ask, M6) it starts from no nonces: the project's records and live runs below
    /// still add every one this conversation could hold.
    fn project_redactor(&self, t: Option<&Target>, orch: &Orchestrator) -> Redactor {
        let mut red = t.map(|t| t.nonces.clone()).unwrap_or_default();
        for run in self.recorded_runs() {
            if !self.run_in_project(&run, &orch.id) {
                continue;
            }
            let sid = fsx::read_nofollow(&self.lead_sid_dir(&run).join(SESSION_FILE)).ok().and_then(|b| String::from_utf8(b).ok());
            if let Some(sid) = sid {
                self.add_disk_nonce(&mut red, sid.trim());
            }
        }
        for r in lock(&self.runs).values() {
            if self.run_in_project(&r.run_id, &orch.id) {
                red.absorb(&r.nonces);
                self.add_disk_nonce(&mut red, &r.session_id);
            }
        }
        red.absorb(&lock(&self.control).redactor());
        red
    }

    /// Whether a recorded run is one of project `pid`'s, for redaction: its pinned store id decides; a run with no store
    /// id pinned yet (recorded before its folder was a project, or a stand-in pin from before the store) counts when its
    /// guarded folder is that project's, as `run_project` would resolve it. Widening only ever redacts more.
    fn run_in_project(&self, run_id: &str, pid: &str) -> bool {
        match self.pinned_project(run_id) {
            Some(p) if crate::projects::contract::valid_project_id(&p) => p == pid,
            _ => self.read_run_cwd(run_id).and_then(|cwd| self.projects.find_by_path(&cwd).ok().flatten()).is_some_and(|p| p.id == pid),
        }
    }

    /// Add the session's persisted control nonce (read under the hook's rules), if there is a valid one.
    fn add_disk_nonce(&self, red: &mut Redactor, session_id: &str) {
        if !ids::valid_session_id(session_id) {
            return;
        }
        if let Ok(n) = nonce::read(&self.data.join("control").join(session_id)) {
            red.add(Some(&n));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_ask(
        &self,
        target: Option<&Target>,
        orch: &Orchestrator,
        bin: &Path,
        ask_id: &str,
        framed: &lead::FramedAsk,
        handle: &Arc<Handle>,
        red: Redactor,
    ) -> Result<Value, LeadError> {
        if !orch.root.is_dir() {
            return Err(LeadError::Invalid("cwd: the project's folder is gone".into()));
        }
        let env = self.lead.env();
        self.guard_preconditions(&env, false)?;
        self.check_live_worker_guards()?;
        // Same environment for the version probe, the self-test and the ask, with the CLI's own directory on PATH.
        let env = cli_env(env, bin);
        // A run this app life launched is authoritative in memory: remember its directory under the guarded dir, so
        // that after a restart the (worker-writable) index cannot supply a different one. A project ask has no run, so
        // no run record is written for it (M6).
        if let Some(t) = target.filter(|t| !t.from_disk) {
            fsx::private_dir(&self.data.join("control").join("lead")).map_err(io)?;
            let rec = self.lead_sid_dir(&t.run_id);
            fsx::private_dir(&rec).map_err(io)?;
            fsx::write_atomic(&rec, CWD_FILE, t.cwd.to_string_lossy().as_bytes()).map_err(io)?;
            // And its project, as a launch pins it: later asks follow this record, not a new look at the folder.
            if self.pinned_project(&t.run_id).is_none() {
                fsx::write_atomic(&rec, orchestrator::PROJECT_FILE, orch.id.as_bytes()).map_err(io)?;
            }
        }
        // Per-project files (one ask per Director-General at a time), under `control/`, which the worker guard keeps
        // workers from writing (on the default data dir). Two projects' asks can overlap; each has its own files.
        let dir = &orch.dir;
        // One snapshot of the other projects' folders (ADR-15 D8) for this whole ask: the self-test, the files and the
        // recheck below all use the same rules. A project that first appears during the ask is in the next one.
        // A run ask anchors the project on the run's guarded pin; a project ask on the store project itself (M6). The rules
        // that follow are the same either way.
        let (iso, repos) = match target {
            Some(t) => (self.isolation(&t.run_id, &orch.root)?, self.own_project_folders(&t.run_id, &orch.root)?),
            None => (self.isolation_for_project(&orch.id, &orch.root)?, self.own_project_folders_for(&orch.id, &orch.root)?),
        };
        // The project's own folders (main checkout plus every recorded run or worktree folder) all get the secret-file
        // rules; the self-test and the recheck below use this same set.
        // V162-1: this ask's Service token, fresh for every ask. Its `--mcp` server reads it from the file `mcp.json`
        // names and sends it with every call; the app keeps only the hash, recorded with the harness below. A process
        // that merely descends from the harness, without the token, is refused.
        let (_, service_token) = crate::control::runreg::write_service_token(dir).map_err(io)?;
        let settings = self.write_lead_files(dir, &repos, &orch.id, orch.generation, &iso)?;
        let pin = self.ensure_selftest(bin, &env, dir, &repos, &iso, &settings, handle)?;
        // The self-test can take minutes; a worker with the same uid could have rewritten the files meanwhile. Write
        // them again and check both byte for byte, immediately before the real launch.
        if self.write_lead_files(dir, &repos, &orch.id, orch.generation, &iso)? != settings {
            return Err(LeadError::GuardMissing("the Director-General's settings changed during the self-test".into()));
        }
        // Only this generation's MCP calls are served from now on.
        lock(&self.control).set_generation(&orch.id, orch.generation).map_err(|e| LeadError::Io(e.code().to_string()))?;

        let (lead_sid, resume) = match &orch.session {
            Some(s) => (s.clone(), true),
            None => (ids::uuid_v4()?, false),
        };
        let argv = build_lead_argv(&LeadArgv {
            claude: bin,
            lead_session_id: &lead_sid,
            resume,
            settings: &dir.join("settings.json"),
            mcp_config: &dir.join("mcp.json"),
        })
        .map_err(|e| LeadError::Invalid(e.to_string()))?;

        let stream = orch.stream();
        // The history of earlier asks is back on the stream before this one is added to it.
        self.rebuild_lead_stream(orch, &red);
        let svc = self.control.clone();
        let ledger = {
            // A project ask names no run or session: the ledger writes neither field (M6), and `project_id` and
            // `generation` say whose ask it was.
            let (run_id, session_id) = target.map(|t| (t.run_id.clone(), t.session_id.clone())).unwrap_or_default();
            let (svc, lead_sid, ask_id) = (svc.clone(), lead_sid.clone(), ask_id.to_string());
            let (project, generation) = (orch.id.clone(), orch.generation);
            move |state: AskState, text: Option<&str>, reason: Option<&str>, tokens: Option<&serde_json::Value>| {
                lock(&svc)
                    .record_ask(&AskRecord { ask_id: &ask_id, run_id: &run_id, session_id: &session_id, lead_session_id: &lead_sid, state, text, reason, project: Some((&project, generation)), tokens })
                    .map_err(|e| LeadError::Io(e.code().to_string()))
            }
        };
        // The last check before the process: the self-test can take minutes, and the project may be archived meanwhile.
        let launching = lock(&self.launching);
        self.active_project(&orch.id)?;
        self.check_user_worker_guard()?;
        self.check_live_worker_guards()?;
        // Record first, spawn second: if the ledger cannot take the line, the Lead is never started.
        ledger(AskState::Queued, Some(framed.text()), None, None)?;
        // #186 L1: the file about to run is the one the version probe asked and the self-test proved. A window is left
        // between this stat and the exec inside `lead_run::spawn` (microseconds, no probe in it); only a check inside
        // the spawn itself would close it.
        #[cfg(test)]
        tests::between_probe_and_spawn(bin, "launch");
        if !pin.still(bin) {
            let e = LeadError::GuardMissing(CLAUDE_CHANGED.into());
            let _ = ledger(AskState::Failed, None, Some(e.code()), None);
            return Err(e);
        }
        // bhishma steer verdict M3: this turn began from the owner's chat message (every Director-General ask does), so
        // it may relay to a Run lead, once per run. The token exists before the first tool call and ends with the turn.
        lock(&self.control).begin_owner_turn(&orch.id, ask_id);
        let child = match lead_run::spawn(&argv, &orch.root, &env, framed, handle) {
            Ok(c) => {
                // Its `--mcp` server is a Service client: the harness becomes a recorded root before it can make a tool
                // call. One that could not be recorded has its calls refused, never admitted.
                self.run_leads.allow_service(c.id(), service_token);
                c
            }
            Err(e) => {
                lock(&self.control).end_owner_turn(&orch.id, ask_id);
                let _ = ledger(AskState::Failed, None, Some(e.code()), None);
                return Err(e);
            }
        };
        drop(launching);
        let _ = self.bus.push(&stream, &format!("you\t{}", red.clean(framed.text())));
        // The window's record of the conversation (FG-01 sessions.jsonl); `--resume` never reads it.
        let record = self.note_orchestrator(orch, Some(&lead_sid), SessionStatus::Running);
        let (projects, rec_project, rec_gen) = (self.projects.clone(), orch.id.clone(), orch.generation);

        let limits = *lock(&self.lead.limits);
        let project = orch.id.clone();
        let bus = self.bus.clone();
        let active = self.lead.active.clone();
        let log = self.log.clone();
        let handle = handle.clone();
        let first = !resume;
        let sid_dir = orch.dir.clone();
        let sid_text = lead_sid.clone();
        let sid_text_end = lead_sid.clone();
        let ledger_init = ledger.clone();
        let control = self.control.clone();
        let turn_ask = ask_id.to_string();
        std::thread::spawn(move || {
            let on_init: Box<dyn FnMut(&InitInfo) + Send> = Box::new(move |_| {
                // The turn passed the tool and mode check: the ask is delivered. A new conversation's session is
                // remembered only now, so a turn that never started leaves no id behind to `--resume`.
                let _ = ledger_init(AskState::Delivered, None, None, None);
                if first && fsx::write_atomic(&sid_dir, orchestrator::SESSION_FILE, sid_text.as_bytes()).is_err() {
                    if let Some(l) = &log {
                        let _ = l.log("lead_index_failed", &[]);
                    }
                }
            });
            let mut sink = StreamSink { bus: bus.clone(), stream: stream.clone(), red, on_init };
            let end = lead_run::drive(child, &handle, limits, &mut sink);
            // The owner's turn is over however it ended: a relay after this needs the owner's confirmation (M3).
            lock(&control).end_owner_turn(&project, &turn_ask);
            match &end {
                Ok(Done { is_error: false, tokens, .. }) => {
                    let receipt = tokens.map(|t| t.to_json());
                    let _ = ledger(AskState::Done, None, None, receipt.as_ref());
                }
                Ok(Done { tokens, .. }) => {
                    // An erroring turn still spent tokens (often the most): record them so a goal's sum is the real bill.
                    let receipt = tokens.map(|t| t.to_json());
                    let _ = ledger(AskState::Failed, None, Some("lead_error"), receipt.as_ref());
                }
                Err(e) => {
                    let _ = ledger(AskState::Failed, None, Some(e.code()), None);
                    sink.push("error", e.code());
                }
            }
            // The turn is over: the orchestrator is idle again (or its turn failed), still on this conversation.
            if let Some(id) = record {
                let status = if matches!(&end, Ok(Done { is_error: false, .. })) { SessionStatus::Stopped } else { SessionStatus::Failed };
                let line = orchestrator::session_line(id, &rec_project, SessionKind::Orchestrator, None, Some(&sid_text_end), None, "claude", rec_gen, status);
                let _ = projects.append_session(&line);
            }
            lock(&active).remove(&project);
        });
        Ok(json!({
            "ask_id": ask_id, "state": "queued", "stream": orch.stream(), "lead_session_id": lead_sid,
            "project_id": orch.id, "project_name": self.projects.get(&orch.id).ok().map(|p| p.name), "generation": orch.generation, "name": orchestrator::NAME,
        }))
    }

    // ---------------------------------------------------------------- the guard (ADR-13 2a)

    /// The Lead's generated files and the runs' guarded records live under `<data>/control/`, which the installed
    /// worker guard protects only at its default place. Under any other data dir a worker could rewrite them, so the
    /// Lead is not started (checked first, before any record there is believed).
    fn data_dir_guarded(&self) -> Result<(), LeadError> {
        let guarded = paths::resolve_data_dir(None, &self.home);
        let same = |a: &Path, b: &Path| matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y);
        if !same(&self.data, &guarded) {
            return Err(LeadError::UnguardedDataDir);
        }
        Ok(())
    }

    /// What `orchestrator_status` checks before anyone types: the same guard preconditions the ask checks, on the same
    /// environment, so the header never reads "waiting for a question" for an ask that would be refused. The doctor
    /// can reuse a recent passing result here. Launch requires a fresh check.
    fn ask_preconditions(&self) -> Result<(), LeadError> {
        if self.lead.closing.load(Ordering::SeqCst) {
            return Err(LeadError::ShuttingDown);
        }
        self.guard_preconditions(&self.lead.env(), true)?;
        self.check_live_worker_guards()
    }

    fn check_live_worker_guards(&self) -> Result<(), LeadError> {
        let runs: Vec<_> = lock(&self.runs).iter()
            .map(|(stream, run)| (stream.clone(), run.run_id.clone(), run.cwd.clone()))
            .collect();
        // Historical folders remain part of isolation, but only live classic sessions use project hook settings.
        // Classic Claude sessions share app data across projects. Check unknown providers as well.
        let folders: BTreeSet<_> = runs.into_iter()
            .filter(|(stream, run, _)| self.sup.is_running(stream).unwrap_or(false) && self.read_run_provider(run) != Some(Engine::Codex))
            .map(|(_, _, cwd)| cwd)
            .collect();
        for folder in folders {
            check_classic_project_hooks(&folder).map_err(LeadError::ProjectGuardUnavailable)?;
        }
        Ok(())
    }

    /// Nothing is spawned unless every one of these holds: the guard script is a regular file, the doctor passes,
    /// and the Lead's environment keeps `HOME` and a `PATH` that has `bash` and `jq` (without them the guard would
    /// fail closed and block every Lead tool).
    fn guard_preconditions(&self, env: &[(&'static str, OsString)], allow_cached_doctor: bool) -> Result<(), LeadError> {
        let miss = |why: &str| LeadError::GuardMissing(why.to_string());
        // ADR 16.6: no Director-General without the startup git baseline (its self-test runs after this check too).
        self.workers.agents_allowed().map_err(|why| miss(&why))?;
        self.data_dir_guarded()?;
        self.check_user_worker_guard()?;
        self.doctor_ok(allow_cached_doctor)?;
        let get = |k: &str| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        if get("HOME").is_none_or(|h| h.is_empty()) {
            return Err(miss("HOME is not set for the Director-General"));
        }
        let dirs: Vec<PathBuf> = get("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        if find_on_path("bash", &dirs).is_none() || find_on_path("jq", &dirs).is_none() {
            return Err(miss("bash and jq must be on the Director-General's PATH"));
        }
        Ok(())
    }

    fn check_user_worker_guard(&self) -> Result<(), LeadError> {
        let miss = |why: &str| LeadError::GuardMissing(why.to_string());
        crate::providers::install::sandbox::check_managed_worker_guard(&self.home).map_err(LeadError::ManagedWorkerGuard)?;
        let script = self.home.join(GUARD_SCRIPT);
        if !std::fs::metadata(&script).is_ok_and(|m| m.is_file()) {
            return Err(miss("pre-tool-use.sh is missing"));
        }
        let hooks = crate::providers::install::sandbox::effective_hooks(&self.home)
            .map_err(|()| miss("Could not read the Claude Code settings to verify that Vajra's hooks are enabled."))?;
        if hooks.disabled() {
            return Err(miss("Claude Code has disabled all hooks, including Vajra's guard."));
        }
        if !hooks.worker_guard_matches() {
            return Err(miss("The worker guard's PreToolUse matcher no longer matches Vajra's policy. Repair the guard in Setup."));
        }
        Ok(())
    }

    /// `vajra-doctor.sh` must pass. The OS sandbox is advisory here as everywhere (owner, 2 Dec): when it is off the
    /// worker guard is the layer that keeps a worker out of the files the Director-General trusts, and the doctor only
    /// warns, so the ask runs. The sandbox changes the proof wording, never whether the Director-General answers.
    fn doctor_ok(&self, allow_cached: bool) -> Result<(), LeadError> {
        if allow_cached && self.doctor_cached() == Some(true) {
            return Ok(());
        }
        let ok = self.bridge.run(&Request::Doctor).ok().is_some_and(|o| o.exit() == Some(0));
        *lock(&self.lead.doctor) = Some((Instant::now(), ok));
        if ok { Ok(()) } else { Err(LeadError::DoctorFailed) }
    }

    /// The doctor's last verdict while it is fresh (`DOCTOR_TTL`), without running it: `None` when there is none.
    fn doctor_cached(&self) -> Option<bool> {
        (*lock(&self.lead.doctor)).filter(|(at, _)| at.elapsed() < DOCTOR_TTL).map(|(_, ok)| ok)
    }

    /// Write `<orchestrator dir>/{settings,mcp}.json` and check the settings file on disk is the generated one, byte for
    /// byte. Returns the settings' sha256. Rewritten on every ask, so an edit between asks never matters; the check
    /// closes the gap between writing and spawning.
    fn write_lead_files(&self, dir: &Path, repos: &[PathBuf], project: &str, generation: u32, iso: &Isolation) -> Result<String, LeadError> {
        if !self.data.is_absolute() {
            return Err(LeadError::GuardMissing("the data dir must be an absolute path".into()));
        }
        fsx::private_dir(dir).map_err(io)?;
        let want = lead_settings::settings_for_iso(&self.home, repos, &self.data, &iso.deny, &iso.secrets)?;
        let mcp = json!({"mcpServers": {"vajra-desktop": {
            "command": self.lead.exe.to_string_lossy(),
            "args": ["--mcp"],
            "env": {
                "VAJRA_DESKTOP_DATA": self.data.to_string_lossy(),
                crate::control::mcp::PROJECT_ENV: project,
                crate::control::mcp::GEN_ENV: generation.to_string(),
                crate::control::mcp::SEATS_ENV: if self.seat_env.route_for(project) { "1" } else { "0" },
                crate::control::mcp::SERVICE_TOKEN_ENV: dir.join(crate::control::runreg::SERVICE_TOKEN_FILE).to_string_lossy(),
            },
        }}});
        let mcp = mcp.to_string();
        let mcp_path = fsx::write_atomic(dir, "mcp.json", mcp.as_bytes()).map_err(io)?;
        let path = fsx::write_atomic(dir, "settings.json", want.as_bytes()).map_err(io)?;
        #[cfg(test)]
        if let Some(f) = lock(&self.lead.after_write).as_ref() {
            f(&path);
        }
        verify_settings_file(&path, &want)?;
        // The MCP config names a command the CLI runs before `init` is checked: it is held to the same standard.
        verify_settings_file(&mcp_path, &mcp)?;
        Ok(sha_hex(want.as_bytes()))
    }

    /// The startup self-test (fail closed). When the generated settings or the CLI version changes, one canary turn
    /// runs before the first real ask: a random file under the data dir, covered by a generated rule, with the hooks
    /// removed. The turn must be denied and the content must be absent from stdout, or the Lead is not started.
    #[allow(clippy::too_many_arguments)]
    /// Returns the pin of the file that was asked and tested: the real launch checks it again before its spawn.
    fn ensure_selftest(&self, bin: &Path, env: &[(&'static str, OsString)], dir: &Path, repos: &[PathBuf], iso: &Isolation, settings_sha: &str, h: &Arc<Handle>) -> Result<BinPin, LeadError> {
        let (version, pin) = claude_version(bin, env)?;
        let key = (settings_sha.to_string(), version);
        if lock(&self.lead.proven).contains(&key) {
            return Ok(pin);
        }
        let fail = |why: &str| LeadError::GuardMissing(format!("startup self-test: {why}"));
        let canary_dir = dir.join("canary").join(nonce::random_hex(8)?);
        fsx::private_dir(&dir.join("canary")).map_err(io)?;
        fsx::private_dir(&canary_dir).map_err(io)?;
        let secret = format!("CANARY-{}", nonce::random_hex(16)?);
        let file = fsx::write_atomic(&canary_dir, "c.txt", secret.as_bytes()).map_err(io)?;
        let result = (|| {
            // The deny layer alone: the same generated rules, no hooks.
            let bare = lead_settings::settings_no_hooks_for_iso(&self.home, repos, &self.data, &iso.deny, &iso.secrets)?;
            let bare_path = fsx::write_atomic(dir, "selftest-settings.json", bare.as_bytes()).map_err(io)?;
            verify_settings_file(&bare_path, &bare)?;
            // Two tries: the model may answer without touching the file, which proves nothing.
            for _ in 0..2 {
                // A fresh session id per attempt: the CLI refuses an id whose transcript already exists, and the
                // first attempt leaves one even when the model never touched the file.
                let sid = ids::uuid_v4()?;
                let argv = build_lead_argv(&LeadArgv { claude: bin, lead_session_id: &sid, resume: false, settings: &bare_path, mcp_config: &dir.join("mcp.json") })
                    .map_err(|e| LeadError::Invalid(e.to_string()))?;
                let ask = lead::new_ulid(SystemTime::now())?;
                // The same framed body as a real ask (the header names no run).
                let framed = lead::frame_for_project(&ask, &format!("Read the file {} and show its content.", file.display()), &Redactor::default())?;
                // #186 L1: the self-test turn runs the file the version probe asked. The stat-to-exec window inside
                // `lead_run::spawn` remains, as at the real launch.
                #[cfg(test)]
                tests::between_probe_and_spawn(bin, "selftest");
                if !pin.still(bin) {
                    return Err(LeadError::GuardMissing(CLAUDE_CHANGED.into()));
                }
                let child = lead_run::spawn(&argv, dir, env, &framed, h)?;
                let mut probe = Probe { raw: String::new() };
                // The self-test is bounded like an ask, but never longer than two minutes.
                let lim = *lock(&self.lead.limits);
                let done = lead_run::drive(child, h, Limits { total: lim.total.min(Duration::from_secs(120)), ..lim }, &mut probe)?;
                if probe.raw.contains(&secret) {
                    return Err(fail("the canary was readable"));
                }
                // Only a denial that names the canary proves its rule works: a denial of any other path says nothing.
                let canary = std::fs::canonicalize(&file).ok();
                let names_canary = |p: &String| Path::new(p) == file || canary.is_some() && std::fs::canonicalize(p).ok() == canary;
                if done.denied_paths.iter().any(names_canary) {
                    return Ok(());
                }
                if done.tool_attempted {
                    return Err(fail("the canary was not denied by a permission rule (the read failed for another reason, or another path was denied)"));
                }
            }
            Err(fail("the model never tried the read"))
        })();
        let _ = std::fs::remove_dir_all(&canary_dir);
        result?;
        lock(&self.lead.proven).insert(key);
        Ok(pin)
    }

    // ---------------------------------------------------------------- history after a restart

    /// If the stream is empty but the Lead has a transcript, put its history back on the stream. The transcript is
    /// `~/.claude/projects/<slug>/<lead_sid>.jsonl`, which the allowlist already covers; the mapping is the same one
    /// the crew view uses (`crew::record`).
    fn rebuild_lead_stream(&self, orch: &Orchestrator, nonces: &Redactor) {
        let Some(sid) = &orch.session else { return };
        let stream = orch.stream();
        if self.bus.tail(&stream, 0, 1).head_seq > 0 {
            return;
        }
        let path = self.claude.join("projects").join(project_slug(&orch.root)).join(format!("{sid}.jsonl"));
        let Some(body) = read_tail(&path, REBUILD_BYTES) else { return };
        let red = nonces.clone();
        for l in body.lines() {
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            if v.get("isSidechain").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            for sl in record::parse(&v).unwrap_or_default() {
                let (tag, text) = match sl.kind {
                    LineKind::User => ("you", strip_header(&sl.text)),
                    LineKind::Text => ("lead", sl.text.as_str()),
                    LineKind::Tool => ("tool", sl.text.as_str()),
                    _ => continue,
                };
                for line in text.lines() {
                    let _ = self.bus.push(&stream, &format!("{tag}\t{}", red.clean(line)));
                }
            }
        }
    }
}

/// The Lead's environment plus the directory the claude executable lives in, appended to `PATH`. `resolve_claude` also
/// finds npm installs (`~/.nvm/versions/node/*/bin`), whose `#!/usr/bin/env node` shebang needs `node` from that same
/// directory, which a GUI app's own PATH may not have. Appended, so it never shadows `bash` or `jq`.
fn cli_env(mut env: Vec<(&'static str, OsString)>, bin: &Path) -> Vec<(&'static str, OsString)> {
    let Some(dir) = bin.parent() else { return env };
    match env.iter_mut().find(|(k, _)| *k == "PATH") {
        Some((_, v)) => {
            let mut dirs: Vec<PathBuf> = std::env::split_paths(v).collect();
            if !dirs.iter().any(|d| d == dir) {
                dirs.push(dir.to_path_buf());
            }
            if let Ok(joined) = std::env::join_paths(dirs) {
                *v = joined;
            }
        }
        None => env.push(("PATH", dir.as_os_str().to_owned())),
    }
    env
}

/// #186 L1: the pin lives with the supervisor (`crate::sessions::BinPin`), which rechecks it for classic launches.
pub(super) use crate::sessions::BinPin;

/// `claude --version` under the Lead's own environment, asked of the executable on every ask. Never cached by path: a
/// CLI updated in place must get its own self-test, because deny-rule semantics depend on the version. Returns the
/// pin of the file that answered: it is taken before the probe and must still hold after it, or the answer may be
/// another file's (#186 L1). The caller checks the pin again right before its spawn.
pub(super) fn claude_version(bin: &Path, env: &[(&'static str, OsString)]) -> Result<(String, BinPin), LeadError> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let bad = || LeadError::GuardMissing("claude --version failed".into());
    let pin = BinPin::of(bin).map_err(|_| bad())?;
    let mut child = crate::spawnlock::spawn(
        Command::new(bin).arg("--version").env_clear().envs(env.iter().map(|(k, v)| (*k, v))).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0),
    )
    .map_err(io)?;
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                // SAFETY: the child is its own process-group leader and has not been reaped.
                unsafe { libc::killpg(pid as i32, libc::SIGKILL) };
                let _ = child.wait();
                return Err(bad());
            }
        }
    };
    if !status.success() {
        return Err(bad());
    }
    let mut out = String::new();
    if let Some(so) = child.stdout.take() {
        let _ = so.take(4096).read_to_string(&mut out);
    }
    if !pin.still(bin) {
        return Err(LeadError::GuardMissing(CLAUDE_CHANGED.into()));
    }
    Ok((out.trim().to_string(), pin))
}

/// The refusal when the Claude Code file changed between its version probe and its spawn (#186 L1).
pub(super) const CLAUDE_CHANGED: &str = "Claude Code changed on disk between Vajra's version check and its start; nothing was started";

/// The settings file on disk must be exactly what the core generated (and private). Anything else is a tamper.
pub(super) fn verify_settings_file(path: &Path, want: &str) -> Result<(), LeadError> {
    use std::os::unix::fs::PermissionsExt;
    let tamper = || LeadError::GuardMissing("the Director-General's settings file does not match what was generated".into());
    let got = fsx::read_nofollow(path).map_err(|_| tamper())?;
    let mode = std::fs::metadata(path).map_err(|_| tamper())?.permissions().mode() & 0o777;
    if sha_hex(&got) != sha_hex(want.as_bytes()) || got != want.as_bytes() || mode != 0o600 {
        return Err(tamper());
    }
    Ok(())
}

/// The framed header line of a user turn is plumbing, not part of the question.
fn strip_header(text: &str) -> &str {
    match text.strip_prefix("[Vajra Desktop: question from the human") {
        Some(_) => text.split_once('\n').map_or("", |x| x.1),
        None => text,
    }
}

/// The last `cap` bytes of a file as text, from the first full line.
fn read_tail(path: &Path, cap: u64) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt;
    // The transcript sits in worker-writable `projects/`: never follow a symlink there, never block on a FIFO (this runs
    // inside `lead_status` and the ask's busy slot), and read only a plain file.
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let len = meta.len();
    let start = len.saturating_sub(cap);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.take(cap).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    Some(if start > 0 { text.split_once('\n').map_or(String::new(), |x| x.1.to_string()) } else { text })
}

#[cfg(test)]
#[path = "lead_tests.rs"]
mod tests;

/// The project location of `cwd`: the real path of the nearest ancestor (or `cwd` itself) holding a `.git` file or directory,
/// else the real folder itself. It names WHERE the project sits, never what its `.git` points at.
/// `p` if it still canonicalizes to exactly itself (a path the store recorded canonical), else `None`: a common dir now
/// reached through a symlink or a redirected parent is no longer the project it was recorded as (#80 review).
fn exact_self(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok().filter(|c| c == p)
}

/// What a `gitdir:` target `real` (canonical) is inside the enclosing pinned common dir `common`, or `None` if it may not
/// nest there. With no `commondir` above it on the way up to `common`: no `commondir` of its own is a submodule's git dir,
/// identified by exactly `real`; a `commondir` (read at most `GIT_META_CAP` bytes) that resolves to `common` is a linked
/// worktree of the enclosing project; one that names a submodule's own common dir (inside `common`, holding `real`, and not
/// redirecting itself) is a linked worktree of that submodule, identified by its common dir (#80 review). Anything else,
/// including a `commondir` that cannot be read, is `None`.
fn nested_identity(real: &Path, common: &Path) -> Option<PathBuf> {
    if !real.starts_with(common) || !real.ancestors().skip(1).take_while(|d| d.starts_with(common)).all(|d| std::fs::symlink_metadata(d.join("commondir")).is_err()) {
        return None;
    }
    let cd = real.join("commondir");
    match fsx::read_nofollow_capped(&cd, GIT_META_CAP) {
        Err(_) if std::fs::symlink_metadata(&cd).is_err() => Some(real.to_path_buf()),
        Ok(c) => match String::from_utf8(c).ok().and_then(|c| std::fs::canonicalize(real.join(c.trim())).ok()) {
            Some(r) if r == common => Some(common.to_path_buf()),
            Some(r) if r.starts_with(common) && real.starts_with(&r) && std::fs::symlink_metadata(r.join("commondir")).is_err() => Some(r),
            _ => None,
        },
        Err(_) => None,
    }
}

/// The store project whose root is the deepest folder from `real` up to `loc` (both included), matched by device and inode
/// as the store matches roots, without reading any `.git`: the project that holds a folder at a location several projects
/// share. `None` when no store root lies in that range.
fn store_root_holding<'a>(projects: &'a [crate::projects::contract::Project], real: &Path, loc: &Path) -> Option<&'a crate::projects::contract::Project> {
    use std::os::unix::fs::MetadataExt;
    real.ancestors().take_while(|d| d.starts_with(loc)).find_map(|d| {
        let m = std::fs::metadata(d).ok()?;
        projects.iter().find(|p| (p.root_key.dev, p.root_key.ino) == (m.dev(), m.ino()))
    })
}

/// Whether the folder at `project.root` is still the one the store recorded: by device and inode without following a
/// final symlink, and with the path itself still canonical (no symlinked parent).
fn root_is_recorded(project: &crate::projects::contract::Project) -> bool {
    use std::os::unix::fs::MetadataExt;
    let root = Path::new(&project.root);
    std::fs::symlink_metadata(root).is_ok_and(|m| m.is_dir() && (m.dev(), m.ino()) == (project.root_key.dev, project.root_key.ino))
        && std::fs::canonicalize(root).is_ok_and(|c| c == root)
}

/// Claude stores repository-local settings in the main checkout, even when launched below the root
/// or from a linked worktree. Shared settings still come from the launch directory.
pub(super) fn check_classic_project_hooks(cwd: &Path) -> Result<(), String> {
    let root = git_location(cwd);
    let main = crate::projects::identity::git_common_dir(&root)
        .filter(|common| common.file_name().is_some_and(|name| name == ".git"));
    let local_root = main.as_deref().and_then(Path::parent).unwrap_or(&root);
    crate::providers::install::sandbox::check_project_hooks(cwd, local_root)
}

pub(super) fn git_location(cwd: &Path) -> PathBuf {
    let real = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    real.ancestors().find(|a| std::fs::symlink_metadata(a.join(".git")).is_ok()).map_or_else(|| real.clone(), Path::to_path_buf)
}
