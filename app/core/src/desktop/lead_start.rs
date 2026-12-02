//! Start for a proposal with seats (ADR-16 16.5, 6d2c): the core run. The seats come from the guarded `seats.json`
//! `prepare_seats` just wrote; the run gets its own `RunProtocol` over the worker runtime (with the 6d1 stub gate, so
//! it ends at best `not_verified` until 6g), a registry entry, and a `RunLead` whose watch runs on its own thread. A
//! proposal without seats never comes here: it starts exactly as before.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::run_lead::{LeadEnv, LeadSeat, RunLead, Shutdown, READ_BACK_TIMEOUT, SHUTDOWN_WAIT};
use super::delivery::{CoreSteps, CoreStepsConfig, Delivery, DeliveryConfig};
use super::phases::{CoreGate, GateConfig};
use super::proof::Trust;
use super::record::RunRecord;
use super::runproto::{CoreWorkers, Limits, RoundGate, RunConfig, RunProtocol, SystemClock};

/// A core run's round gate (with its delivery phase) and the record it writes.
type GateAndRecord = (Arc<dyn RoundGate>, Arc<dyn RunRecord>);
use super::{fail, lock, workers, App};
use crate::adapter::profiles::{self, RoleKind};
use crate::control::service::WorkerSeat;
use crate::crew::redact::Redactor;
use crate::sessions::argv::RunInput;

/// The end reason of a core run recorded started whose lead never launched.
pub(super) const START_FAILED: &str = "start_failed";

/// The live run leads, by run id. `closing` is set, under the map's lock, when the app starts to quit: from then on
/// no lead is added.
#[derive(Default)]
pub struct LeadRuns(std::sync::Mutex<Leads>);

#[derive(Default)]
pub struct Leads {
    runs: HashMap<String, RunLead>,
    /// What each live core run counts as for the run caps (ADR-15 D5): its project and worker ceiling. Taken under
    /// `App::launching` before the lead starts, and dropped exactly when the run leaves `runs`.
    held: HashMap<String, super::caps::Active>,
    closing: bool,
}

impl Leads {
    fn forget(&mut self, run: &str) {
        self.runs.remove(run);
        self.held.remove(run);
    }
}

impl LeadRuns {
    /// The live core runs, as the run caps count them beside classic runs.
    pub(super) fn active(&self) -> Vec<super::caps::Active> {
        lock(&self.0).held.values().cloned().collect()
    }
}

/// What `shutdown_leads` did: `ended` leads are gone (stopped within the wait, or already exited); `left` holds the
/// run ids whose lead was killed but still live at the deadline.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LeadShutdown {
    pub ended: usize,
    pub left: Vec<String>,
}

#[cfg(test)]
thread_local! {
    /// Fail `launch_lead` at its start: the launch error paths after the log holds RunStarted (#301 R4) that a test
    /// can't reach with a real lead (an env, path or watch-thread failure, a quit racing the launch).
    pub(super) static FAIL_LAUNCH_AFTER_LOG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn quitting() -> Value {
    fail("quitting", "the app is quitting; no new run starts")
}

/// The recorded lead seat and worker seats of a run, as `seats.json` holds them.
fn seats_of(doc: &Value) -> Result<(LeadSeat, Vec<WorkerSeat>), Value> {
    let bad = || fail("io", "the run's recorded seats are not readable");
    let text = |v: &Value, k: &str| v[k].as_str().map(String::from);
    let mut lead = None;
    let mut out = Vec::new();
    for s in doc["seats"].as_array().ok_or_else(bad)? {
        let account = text(s, "account").ok_or_else(bad)?;
        if s["seat"] == "lead" {
            lead = Some(LeadSeat { account, model: text(s, "model"), effort: text(s, "effort") });
            continue;
        }
        out.push(WorkerSeat {
            slot: text(s, "slot").ok_or_else(bad)?,
            role: text(s, "role").ok_or_else(bad)?,
            task: text(s, "task").unwrap_or_default(),
            account,
            model: text(s, "model"),
            effort: text(s, "effort"),
            security: s["security"].as_bool().unwrap_or(false),
            network: s["network"].as_bool().unwrap_or(false),
            why: text(s, "why").unwrap_or_default(),
            source: text(s, "source").unwrap_or_default(),
        });
    }
    Ok((lead.ok_or_else(bad)?, out))
}

/// The writer roles that have seats: the only owner roles a plan may name (the charter's roster).
fn writer_roles(seats: &[WorkerSeat]) -> Vec<String> {
    let mut r: Vec<String> = seats.iter().filter(|s| RoleKind::of_role(&s.role) == Some(RoleKind::Worker)).map(|s| s.role.clone()).collect();
    r.sort();
    r.dedup();
    r
}

impl App {
    /// The absolute codex binary on the user's PATH (or the test dirs).
    fn codex_bin(&self) -> PathBuf {
        let dirs = self.provider_dirs.clone().unwrap_or_else(crate::vajra::preflight::path_dirs);
        crate::vajra::preflight::find_on_path("codex", &dirs).unwrap_or_else(|| PathBuf::from("codex"))
    }

    /// The absolute claude binary, resolved as the Director-General's is (`lead::resolve_claude`: PATH or the test dirs,
    /// then the installers' places). Never `self.claude`, which is the `~/.claude` folder. Not found is the bare name,
    /// so a launch fails as "not found" instead of trying to run a folder.
    fn claude_bin(&self) -> PathBuf {
        let dirs = self.provider_dirs.clone().unwrap_or_else(crate::vajra::preflight::path_dirs);
        super::lead::resolve_claude(&self.home, &dirs).unwrap_or_else(|| PathBuf::from("claude"))
    }

    /// The worker runtime for core runs, built once (the first core run's project gives the account caps).
    fn core_runtime(&self, project: &str) -> Result<workers::WorkerRuntime, Value> {
        use crate::control::service::SeatPolicy;
        let (data, home) = (self.data.clone(), self.home.clone());
        let codex = self.codex_bin();
        let claude = self.claude_bin();
        let caps = self.seat_env.agents(project).map(|a| a.account_caps).unwrap_or_default();
        let rt = self.worker_runtime(move || workers::Config {
            tools: profiles::WriterTools::load(&home.join(".claude/skills/vajra/bundled-agents")),
            codex_home: home.join(".codex"),
            home,
            data,
            codex,
            claude,
            account_caps: caps,
            worker_timeout: workers::WORKER_TIMEOUT,
            poll: Duration::from_millis(500),
            clock: None,
            redact: Redactor::default(),
            steer: None,
        })?;
        Ok(rt.clone())
    }

    /// What a core run's lead is launched with: the harness binaries are the resolved executables.
    fn lead_env(&self, project: &str, repo: &std::path::Path) -> Result<LeadEnv, Value> {
        Ok(LeadEnv {
            data: self.data.clone(), home: self.home.clone(), exe: std::env::current_exe().map_err(|e| fail("io", e))?,
            socket: crate::control::socket_path(&self.data), codex: self.codex_bin(),
            claude: self.claude_bin(), user_codex_home: self.home.join(".codex"), repos: vec![repo.to_path_buf()], others: self.other_roots(project),
            read_back_timeout: READ_BACK_TIMEOUT,
        })
    }

    /// Test hook: the binaries a core run's lead and its workers would be given.
    #[cfg(test)]
    pub(super) fn core_harness_bins(&self) -> (PathBuf, PathBuf) {
        let env = self.lead_env("p", std::path::Path::new("/tmp")).unwrap();
        (env.claude, self.claude_bin())
    }

    /// Every other project's folder, denied wholesale in a Claude lead's flag file.
    fn other_roots(&self, own: &str) -> Vec<PathBuf> {
        self.projects.list(true).map(|l| l.projects.into_iter().filter(|p| p.id != own).map(|p| PathBuf::from(p.root)).collect()).unwrap_or_default()
    }

    /// Start a seated proposal's run: `run` is the id `prepare_seats` took, its seats already recorded.
    pub(super) fn start_lead_run(&self, project: &str, input: RunInput, cwd: &str, run: &str) -> Result<Value, Value> {
        if lock(&self.lead_runs.0).closing {
            return Err(quitting());
        }
        self.projects_usable()?;
        // ADR-15 D5 and D5a, as for a classic start (`launch_kind`): one launch at a time, and the app-wide caps checked
        // (`max_runs`, the worker ceiling) over classic and core runs together. Held until this run is counted. Other runs
        // in the same project never hold it: each run's worktrees, branches and log are keyed by its own run id.
        let _one = lock(&self.launching);
        let _quiet = self.engine_quiet()?;
        self.within_caps(input.max_in_flight)?;
        let repo = super::repo_dir(cwd)?;
        let base = self.resolve_base(&repo, &input.base)?;
        let doc = self.read_run_seats(run).ok().flatten().ok_or_else(|| fail("io", "the run's seats were not recorded"))?;
        let (lead_seat, seats) = seats_of(&doc)?;
        // bhishma on #337 (L1, L2): the Start checks this run's harnesses need, under the launching lock with the spawn.
        let harnesses: Vec<crate::adapter::Engine> = std::iter::once(&lead_seat.account).chain(seats.iter().map(|s| &s.account)).filter_map(|a| crate::providers::launch::harness_of(a)).collect();
        self.start_gate(super::GateKind::Seated(&harnesses))?;
        let engine = crate::providers::launch::harness_of(&lead_seat.account).ok_or_else(|| fail("harness_unsupported", "the lead's account has no harness"))?;
        if let Err(u) = profiles::profile(engine, RoleKind::Lead).supported {
            return Err(json!({"error": "harness_unsupported", "reason": u.reason, "detail": u.detail}));
        }
        let rt = self.core_runtime(project)?;
        let gw = rt.gitw().clone();
        // Before the lead exists: what it was started on, so a crash reconcile and the resume check can read it back.
        super::recover::record_started(&self.data, run, project, &repo, &lead_seat.account).map_err(|e| fail("io", e))?;
        let launched = self.launch_recorded(project, input, run, repo, base, lead_seat, seats, rt, gw);
        if launched.is_err() {
            // Recorded started, never launched: closed here, so the next start does not take it for a crash.
            let _ = super::recover::record_ended(&self.data, run, "lead_lost", START_FAILED);
        }
        launched
    }

    /// `start_lead_run` after the start is recorded. Every error return leaves nothing running.
    #[allow(clippy::too_many_arguments)]
    fn launch_recorded(
        &self, project: &str, input: RunInput, run: &str, repo: PathBuf, base: String, lead_seat: LeadSeat, seats: Vec<WorkerSeat>,
        rt: workers::WorkerRuntime, gw: Arc<crate::vajra::gitw::Gitw>,
    ) -> Result<Value, Value> {
        let roles = writer_roles(&seats);
        let (gate, record) = self.delivering_gate(project, run, &repo, &seats, &rt, &gw)?;
        let cfg = RunConfig {
            project: project.into(), run: run.into(), repo: repo.clone(), base, ask: input.ask.clone(), seats, max_in_flight: input.max_in_flight,
            limits: Limits { rounds: input.max_rounds, ..Limits::default() }, redact: Redactor::default(),
        };
        let (data, id) = (self.data.clone(), run.to_string());
        let store: super::runproto::PlanStore = Arc::new(move |plan| super::recover::record_plan(&data, &id, plan));
        // The run's hash-chained log, anchored into the record; attached before the protocol is shared. An open failure
        // refuses the launch, so no run goes without the log its receipts are written to.
        let log = self.run_log(run).map_err(|e| fail("io", e))?;
        let proto = RunProtocol::new(cfg, Arc::new(CoreWorkers { rt, gw }), gate, Arc::new(SystemClock::default())).with_record(record).with_log(log, None).with_plan_store(store);
        // #301 R4: the log now holds RunStarted. A launch that fails from here ends the run in its log too (lead_lost,
        // with the error's code) and waits for the last anchor, so no RunStarted is left with nothing after it signed.
        let ended = proto.clone();
        let launched = self.launch_lead(project, input, run, repo, roles, lead_seat, proto);
        if let Err(e) = &launched {
            ended.lead_refused(&format!("the launch failed: {}", e["error"].as_str().unwrap_or("unknown")));
            ended.flush_record();
        }
        launched
    }

    /// `launch_recorded` once the run's protocol and log exist: register, start and watch the lead.
    #[allow(clippy::too_many_arguments)]
    fn launch_lead(
        &self, project: &str, input: RunInput, run: &str, repo: PathBuf, roles: Vec<String>, lead_seat: LeadSeat, proto: RunProtocol,
    ) -> Result<Value, Value> {
        #[cfg(test)]
        if FAIL_LAUNCH_AFTER_LOG.with(|f| f.replace(false)) {
            return Err(fail("io", "a test failed the launch after the log was attached"));
        }
        // The first launch writes the run's token and rotates this placeholder, which no client holds.
        self.run_leads.register(run, proto.clone(), crate::control::sha256::digest(crate::control::nonce::random_hex(32).map_err(|e| fail("io", e))?.as_bytes()));
        let env = self.lead_env(project, &repo)?;
        let root = repo.to_str().ok_or_else(|| fail("not_found", "the project's folder is not a UTF-8 path"))?.to_string();
        let lead = RunLead::new(run, &root, &input.ask, input.max_rounds, roles, lead_seat, env, proto, self.run_leads.clone(), self.sup.clone(), self.bus.clone())
            .map_err(|e| fail("harness_unsupported", e.0))?;
        if let Err(e) = lead.start() {
            self.run_leads.remove(run);
            return Err(fail("lead_failed", e.0));
        }
        {
            let mut l = lock(&self.lead_runs.0);
            if l.closing {
                // The quit began while this lead launched: it never joins the map, so it is stopped here.
                drop(l);
                lead.shutdown(SHUTDOWN_WAIT);
                self.run_leads.remove(run);
                return Err(quitting());
            }
            l.runs.insert(run.to_string(), lead.clone());
            l.held.insert(run.to_string(), super::caps::Active { project: PathBuf::from(project), workers: input.max_in_flight, run_id: None });
        }
        let (reg, id, runs, w, data) = (self.run_leads.clone(), run.to_string(), self.lead_runs_handle(), lead.clone(), self.data.clone());
        let watching = std::thread::Builder::new().name(format!("lead-{run}")).spawn(move || {
            w.watch();
            // How it ended, so the next start does not take it for a run a crash cut short.
            let (status, why) = w.ended();
            let status = status.map(|s| serde_json::to_value(s).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default());
            // The status is the code; the lead's own words stay in the log, never in the record the IPC reads.
            let _ = why;
            let _ = super::recover::record_ended(&data, &id, status.as_deref().unwrap_or("stopped"), "");
            reg.remove(&id);
            if let Some(r) = runs.upgrade() {
                lock(&r.0).forget(&id);
            }
        });
        if let Err(e) = watching {
            // No watch means no read-back and no N9: the lead does not run unwatched.
            lead.shutdown(SHUTDOWN_WAIT);
            lock(&self.lead_runs.0).forget(run);
            self.run_leads.remove(run);
            return Err(fail("io", e));
        }
        Ok(json!({"run_id": run, "core": true}))
    }

    /// The run's round gate with its delivery phase (6i), and the run's record it writes. The gate runs verify and
    /// the reviews on the run's own seats through the worker runtime, then, on a pass, the evidence ticket: the
    /// approval desk this app holds, the core's git writer, the evidence runner with the engine's
    /// `vajra-verify-work.sh`, and the record. Nothing here changes how any session is launched.
    fn delivering_gate(
        &self, project: &str, run: &str, repo: &std::path::Path, seats: &[WorkerSeat], rt: &workers::WorkerRuntime, gw: &Arc<crate::vajra::gitw::Gitw>,
    ) -> Result<GateAndRecord, Value> {
        let doc = self.read_run_seats(run).ok().flatten().ok_or_else(|| fail("io", "the run's seats were not recorded"))?;
        let trust = doc["evidence_trust"].as_str().and_then(Trust::parse).ok_or_else(|| fail("io", "the run's seats name no evidence trust"))?;
        let slug = doc["campaign_slug"].as_str().ok_or_else(|| fail("io", "the run's seats name no campaign"))?.to_string();
        let record = self.core_record(run, false).map_err(|e| fail("io", e))?;
        let state_dir = crate::vajra::allowlist::Allowlist::new(&self.claude, &self.data).map_err(|e| fail("io", e.to_string()))?.vajra_dir();
        let steps = CoreSteps::new(CoreStepsConfig {
            desk: self.approval_desk(), record: Arc::clone(&record), bridge: self.bridge.clone(), gw: Arc::clone(gw), repo: repo.to_path_buf(),
            project: project.into(), run: run.into(), script: self.bridge.scripts_dir.join("vajra-verify-work.sh"), home: self.home.clone(),
            data: self.data.clone(), state_dir, tool_path: crate::userpath::current(),
        });
        let delivery = Delivery::new(DeliveryConfig { run: run.into(), slug, trust }, Arc::new(steps));
        let cfg = GateConfig { project: project.into(), repo: repo.to_path_buf(), seats: seats.to_vec(), defaults: Vec::new(), redact: Redactor::default() };
        let gate = CoreGate::new(cfg, Arc::new(rt.clone())).with_delivery(Arc::new(delivery));
        Ok((Arc::new(gate), record))
    }

    fn lead_runs_handle(&self) -> std::sync::Weak<LeadRuns> {
        Arc::downgrade(&self.lead_runs)
    }

    /// The quit sequence's lead step (agreed with the quit owner): refuse new runs, then kill every run lead's
    /// process group at once and wait at most `wait` in total for them to go. Each is cleared from the registry and
    /// never restarted. Workers are not touched here; the worker runtime's own quit ends them.
    pub fn shutdown_leads(&self, wait: Duration) -> LeadShutdown {
        let leads: Vec<(String, RunLead)> = {
            let mut l = lock(&self.lead_runs.0);
            l.closing = true;
            l.runs.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        };
        // Side by side, so the whole step takes at most `wait`, however many leads there are.
        let results: Vec<(String, Shutdown)> = std::thread::scope(|s| {
            let waits: Vec<_> = leads.iter().map(|(run, l)| (run.clone(), s.spawn(move || l.shutdown(wait)))).collect();
            waits.into_iter().map(|(run, h)| (run, h.join().unwrap_or(Shutdown::StillRunning))).collect()
        });
        let mut out = LeadShutdown::default();
        for (run, r) in results {
            match r {
                Shutdown::StillRunning => out.left.push(run),
                Shutdown::Stopped | Shutdown::NotRunning => out.ended += 1,
            }
        }
        out.left.sort();
        out
    }

    /// Every ended core run, newest first, each with whether it can be resumed and, if not, why (6d2d, item e2).
    pub fn core_runs(&self) -> Result<Value, Value> {
        let installed = |account: &str| match crate::providers::launch::harness_of(account) {
            Some(crate::adapter::Engine::Codex) => self.codex_bin().is_absolute(),
            Some(crate::adapter::Engine::Claude) => self.lead.claude_found(),
            None => false,
        };
        let lead_ok = |account: &str| crate::providers::launch::harness_of(account).is_some_and(|e| profiles::profile(e, RoleKind::Lead).supported.is_ok());
        let seats = |run: &str| self.read_run_seats(run);
        let env = super::recover::ResumeEnv { seats: &seats, installed: &installed, lead_ok: &lead_ok };
        Ok(json!({"runs": super::recover::core_runs(&self.data, &env)}))
    }

    /// Test hook: `lead` joins the live run leads as `start_lead_run` adds one, so the quit sequence can be tested
    /// against a rig's lead.
    #[cfg(test)]
    pub(super) fn adopt_lead_run(&self, run: &str, lead: RunLead) {
        lock(&self.lead_runs.0).runs.insert(run.to_string(), lead);
    }

    /// Test hook: a live core run for `project` with `workers`, as the run caps count it, until `end_core_run`.
    #[cfg(test)]
    pub(super) fn hold_core_run(&self, run: &str, project: &str, workers: u32) {
        lock(&self.lead_runs.0).held.insert(run.to_string(), super::caps::Active { project: PathBuf::from(project), workers, run_id: None });
    }

    /// Test hook: the core run ended, as its watch thread forgets it.
    #[cfg(test)]
    pub(super) fn end_core_run(&self, run: &str) {
        lock(&self.lead_runs.0).forget(run);
    }

    /// The default wait for `shutdown_leads`.
    pub const LEAD_SHUTDOWN_WAIT: Duration = SHUTDOWN_WAIT;
}
