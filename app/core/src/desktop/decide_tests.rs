use super::*;
use crate::desktop::{Run, project_slug, wfresult};
use crate::control::ledger::Ledger;
use crate::control::reconcile;
use crate::sessions::SpawnSpec;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const RUN: &str = "20261106-0911";
const SID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
const CAMP: &str = "deliver-20261106-0911";
const PLAN: &str = "plan:20261106-0911.0";

struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Self {
        let t = Self::bare();
        super::super::test_project(&t.0.join("data"), &t.home(), &t.cwd());
        t
    }
    /// The same, with the run's folder not (yet) a project.
    fn bare() -> Self {
        let d = std::env::temp_dir().join(format!("vajra-decide-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("home/.claude/vajra/campaigns")).unwrap();
        fs::create_dir_all(d.join("home/.claude/skills/vajra/scripts")).unwrap();
        fs::create_dir_all(d.join("repo")).unwrap();
        // The allowlist and the run's directory are compared as real paths; macOS temp is a symlink.
        Self(fs::canonicalize(&d).unwrap())
    }
    fn home(&self) -> PathBuf {
        self.0.join("home")
    }
    fn cwd(&self) -> PathBuf {
        self.0.join("repo")
    }
    fn app(&self) -> App {
        App::open(&self.0.join("data"), &self.home()).unwrap()
    }
    fn wf_dir(&self) -> PathBuf {
        let d = self.home().join(".claude/projects").join(project_slug(&self.cwd())).join(SID).join("workflows");
        fs::create_dir_all(&d).unwrap();
        d
    }
    /// Index the run (worker-writable) and record its directory under the guarded control dir, as `launch` does.
    fn run(&self, app: &App) {
        let e = runindex::Entry { campaign: CAMP.into(), session_id: SID.into(), run_id: RUN.into(), cwd: self.cwd(), lead_session_id: None, provider: None };
        runindex::append(&self.0.join("data/runs.jsonl"), &e).unwrap();
        app.record_run(RUN, &self.cwd(), SID, CAMP, true, start_of(RUN)).unwrap();
    }
    /// The harness's result file for a finished `vajra-deliver`, at 0600.
    fn result(&self, name: &str, body: &Value) -> PathBuf {
        self.result_at(name, body, RUN, 60)
    }
    /// Same, with the file's mtime `secs` after the start of the run named `run` (a workflow writes its result while it runs).
    fn result_at(&self, name: &str, body: &Value, run: &str, secs: u64) -> PathBuf {
        let p = self.wf_dir().join(name);
        fs::write(&p, body.to_string()).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        let start = start_of(run) as u64;
        fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(start + secs)).unwrap();
        p
    }
    /// Index and record another run of the same session.
    fn another_run(&self, app: &App, run: &str, workflow: bool) {
        let e = runindex::Entry { campaign: CAMP.into(), session_id: SID.into(), run_id: run.into(), cwd: self.cwd(), lead_session_id: None, provider: None };
        runindex::append(&self.0.join("data/runs.jsonl"), &e).unwrap();
        app.record_run(run, &self.cwd(), SID, CAMP, workflow, start_of(run)).unwrap();
    }
    /// A campaign with its `campaign.json` and `tasks.json` (a task waiting on the human, with no run).
    fn campaign(&self, slug: &str, updated: &str, tasks: Value) {
        let d = self.home().join(".claude/vajra/campaigns").join(slug);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("campaign.json"), json!({"slug": slug, "goal": "g", "status": "active", "created": updated, "updated": updated}).to_string()).unwrap();
        fs::write(d.join("tasks.json"), json!({"campaign": slug, "schema": "vajra.tasks/v1", "tasks": tasks}).to_string()).unwrap();
    }
    fn campaign_script(&self, code: i32) -> PathBuf {
        let sh = self.home().join(".claude/skills/vajra/scripts/vajra-campaign.sh");
        let log = self.0.join("argv.log");
        fs::write(&sh, format!("#!/bin/bash\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{}'; done\nprintf -- '--end\\n' >> '{0}'\nexit {code}\n", log.display())).unwrap();
        fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
        log
    }
    fn ledger(&self) -> Vec<Value> {
        Ledger::read_all(&self.0.join("data/control/ledger.jsonl")).unwrap()
    }
    fn audit(&self) -> String {
        fs::read_to_string(self.home().join(".claude/vajra/audit.log")).unwrap_or_default()
    }
    /// A session in `run-<SID>` that records the first line it is typed, then stays up.
    fn live(&self, app: &App) -> PathBuf {
        let out = self.0.join("typed");
        app.sup
            .spawn(&format!("run-{SID}"), SpawnSpec { argv: vec!["sh".into(), "-c".into(), format!("head -n1 > '{}'; sleep 5", out.display())], cwd: self.cwd(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() })
            .unwrap();
        out
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The actual launch time the tests give a run: the minute its id names (tests that need otherwise pass their own).
fn start_of(run: &str) -> i64 {
    crate::control::time::parse_iso(&format!("{}-{}-{}T{}:{}:00Z", &run[0..4], &run[4..6], &run[6..8], &run[9..11], &run[11..13])).unwrap()
}

fn done(campaign: &str, plans: Value) -> Value {
    json!({"workflowName": "vajra-deliver", "status": "completed", "runId": "r1", "taskId": "t1", "error": null,
        "result": {"status": "done", "node": "deliver", "branch": "b", "commit": "c", "report": "r", "pending_approval": plans, "artifacts": {"campaign": campaign}}})
}

/// `S.DeployPlan` of `workflows/vajra-deliver.js`: rollback and health_checks are arrays.
fn deploy_plan() -> Value {
    json!({"target": "prod", "commands": ["make deploy"], "rollback": ["make undo", "make verify"], "health_checks": ["curl -f /health"], "risk": "low"})
}

fn pushes() -> Value {
    json!([{"action": "push", "why": "ship the branch"}, {"action": "deploy", "why": "go live", "plan": deploy_plan()}])
}

fn code_of(v: &Value) -> String {
    v["error"].as_str().unwrap_or("").to_string()
}

fn item<'a>(inbox: &'a Value, id: &str) -> &'a Value {
    inbox["items"].as_array().unwrap().iter().find(|i| i["id"] == id).unwrap_or_else(|| panic!("no {id} in {inbox}"))
}

/// A ready run with a result file; returns the sha the inbox showed for plan 0.
fn ready(t: &Tmp, app: &App) -> String {
    t.run(app);
    t.result("wf_a.json", &done(CAMP, pushes()));
    item(&app.inbox().unwrap(), PLAN)["plan_sha256"].as_str().unwrap().to_string()
}

fn states(t: &Tmp, kind: &str) -> Vec<String> {
    t.ledger().iter().filter(|r| r["kind"] == kind).map(|r| r["state"].as_str().unwrap().to_string()).collect()
}

// ---- the reader ---------------------------------------------------------------------------------------------

#[test]
fn inbox_plan_items_come_from_the_result_labelled_and_hashed() {
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    t.result("wf_a.json", &done(CAMP, pushes()));
    let inbox = app.inbox().unwrap();
    let p = item(&inbox, PLAN);
    assert_eq!((p["kind"].as_str(), p["source"].as_str(), p["action"].as_str()), (Some("plan"), Some("from the workflow result"), Some("push")));
    assert_eq!(p["entry"], json!({"action": "push", "why": "ship the branch"}));
    assert_eq!(p["actions"], json!(["approve", "reject"]));
    assert_eq!(p["plan_sha256"].as_str().unwrap().len(), 64);
    let d = item(&inbox, "plan:20261106-0911.1");
    assert_eq!(d["plan"], deploy_plan(), "the whole plan, rollback array and health checks included");
    assert_ne!(d["plan_sha256"], p["plan_sha256"]);
}

#[test]
fn a_need_input_result_is_a_question_item_and_text_is_plain() {
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let mut v = done(CAMP, json!([]));
    v["result"] = json!({"status": "need_input", "node": "plan", "question": "\u{1b}[31mwhich branch?\u{202e}", "artifacts": {"campaign": CAMP}});
    t.result("wf_q.json", &v);
    let inbox = app.inbox().unwrap();
    let q = item(&inbox, &format!("question:{RUN}"));
    assert_eq!((q["kind"].as_str(), q["actions"].clone()), (Some("question"), json!(["open"])));
    let body = q["body"].as_str().unwrap();
    assert!(body.contains("which branch?") && body.chars().all(|c| !c.is_control() && c != '\u{202e}'), "{body:?}");
}

#[test]
fn approve_requires_terminal_status() {
    // A running, failed or foreign workflow never yields a plan, even if it carries a pending_approval list.
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    for (name, status, wf) in [("wf_r.json", "running", "vajra-deliver"), ("wf_f.json", "failed", "vajra-deliver"), ("wf_o.json", "completed", "architecture-review")] {
        let mut v = done(CAMP, pushes());
        v["status"] = json!(status);
        v["workflowName"] = json!(wf);
        t.result(name, &v);
    }
    let mut failed = done(CAMP, pushes());
    failed["status"] = json!("failed");
    failed["result"] = Value::Null;
    t.result("wf_n.json", &failed);
    assert_eq!(app.inbox().unwrap()["count"], 0);
    assert_eq!(code_of(&app.approve_plan(PLAN, &"0".repeat(64)).unwrap_err()), "plan_changed");
}

#[test]
fn unsafe_result_files_are_refused() {
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let body = done(CAMP, pushes());
    // Oversized.
    let big = t.result("wf_big.json", &body);
    fs::write(&big, format!("{}{}", body, " ".repeat(wfresult::MAX_BYTES as usize))).unwrap();
    // A symlink to a good file, a loose mode, and a second hard link.
    let good = t.0.join("elsewhere.json");
    fs::write(&good, body.to_string()).unwrap();
    fs::set_permissions(&good, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&good, t.wf_dir().join("wf_link.json")).unwrap();
    let loose = t.result("wf_loose.json", &body);
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o644)).unwrap();
    let linked = t.result("wf_hard.json", &body);
    fs::hard_link(&linked, t.0.join("hard2")).unwrap();
    assert_eq!(app.inbox().unwrap()["count"], 0, "none of them is trusted");
    let allow = app.allow().unwrap();
    for n in ["wf_big.json", "wf_link.json", "wf_loose.json", "wf_hard.json"] {
        assert!(matches!(wfresult::read_one(&allow, &t.wf_dir(), n), Err(wfresult::WfError::Unsafe(_))), "{n}");
    }
    // The owner check is a pure function so a wrong owner can be tested without chown.
    let f = |uid| wfresult::Facts { is_file: true, nlink: 1, uid, mode: 0o100600, len: 10 };
    assert_eq!(wfresult::unsafe_reason(&f(501), 501), None);
    assert_eq!(wfresult::unsafe_reason(&f(0), 501), Some("owned by another user"));
}

#[test]
fn a_truncated_notification_is_never_read() {
    // The task-notification is only a trigger (it is cut at about 8 KB). Nothing in the session dir except the
    // harness result file is parsed, and a cut-off JSON result file yields nothing.
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let sess = t.wf_dir().parent().unwrap().to_path_buf();
    fs::write(sess.join("notification.txt"), format!("<task-notification><result>{{\"status\":\"done\",\"pending_approval\":[{{\"action\":\"push\",\"why\":\"{}", "x".repeat(8192))).unwrap();
    let p = t.result("wf_cut.json", &done(CAMP, pushes()));
    let whole = fs::read_to_string(&p).unwrap();
    fs::write(&p, &whole[..whole.len() / 2]).unwrap();
    assert_eq!(app.inbox().unwrap()["count"], 0);
}

#[test]
fn a_forged_run_line_cannot_point_the_reader_elsewhere() {
    // `runs.jsonl` is worker-writable: an entry whose cwd is not the one the app recorded under its guarded dir is not used.
    let t = Tmp::new();
    let app = t.app();
    t.result("wf_a.json", &done(CAMP, pushes()));
    let e = runindex::Entry { campaign: CAMP.into(), session_id: SID.into(), run_id: RUN.into(), cwd: t.cwd(), lead_session_id: None, provider: None };
    runindex::append(&t.0.join("data/runs.jsonl"), &e).unwrap();
    assert_eq!(app.inbox().unwrap()["count"], 0, "no guarded record");
    std::fs::create_dir_all(t.0.join("elsewhere")).unwrap();
    app.record_run(RUN, &t.0.join("elsewhere"), SID, CAMP, true, start_of(RUN)).unwrap();
    assert_eq!(app.inbox().unwrap()["count"], 0, "guarded record names another directory");
}

// ---- approve ------------------------------------------------------------------------------------------------

#[test]
fn approve_plan_sha_mismatch_refused() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    // A wrong or never-shown hash, then the file changing after the human looked.
    assert_eq!(code_of(&app.approve_plan(PLAN, &"0".repeat(64)).unwrap_err()), "plan_changed");
    assert_eq!(code_of(&app.approve_plan("plan:20261106-0911.1", &sha).unwrap_err()), "plan_changed");
    t.result("wf_a.json", &done(CAMP, json!([{"action": "deploy", "why": "something else"}])));
    let e = app.approve_plan(PLAN, &sha).unwrap_err();
    assert_eq!(code_of(&e), "plan_changed");
    assert_eq!(e["detail"], "plan changed since you viewed it; review it again");
    assert!(t.ledger().is_empty(), "nothing was recorded or delivered");
    // Not an id at all.
    for bad in ["plan:../x.0", "plan:20261106-0911.", "plan:20261106-0911.007", "plan:20261106-0911.100", "task:a.b"] {
        assert_eq!(code_of(&app.approve_plan(bad, &sha).unwrap_err()), "invalid_args", "{bad}");
    }
}

#[test]
fn approve_live_session_types_the_fixed_turn_and_writes_ledger_before_delivery() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    let typed = t.live(&app);
    let r = app.approve_plan(PLAN, &sha).unwrap();
    assert_eq!((r["state"].as_str(), r["via"].as_str()), (Some("delivered"), Some("session")));
    let mut got = String::new();
    for _ in 0..100 {
        got = fs::read_to_string(&typed).unwrap_or_default();
        if !got.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(got, "Execute approved plan 20261106-0911.0 (push)\n", "exactly the fixed turn (with the approved action) and Enter, no plan text");
    assert_eq!(states(&t, "approve"), ["requested", "delivered"], "requested is written before delivery");
    let id = r["action_id"].as_str().unwrap();
    assert!(t.audit().contains(&format!("ALLOW desktop-control reason=\"approve id={id} item={PLAN}\"")), "{}", t.audit());
    assert!(t.ledger().iter().all(|r| r["actor"] == "human" && r["via"] == "ui" && r["item"] == PLAN));
    let rep = reconcile::run(&t.0.join("data/control/ledger.jsonl"), &t.home().join(".claude/vajra/audit.log")).unwrap();
    assert!(rep.is_clean(), "{rep:?}");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn approve_twice_already_decided() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    t.live(&app);
    let first = app.approve_plan(PLAN, &sha).unwrap();
    let again = app.approve_plan(PLAN, &sha).unwrap_err();
    assert_eq!((code_of(&again), again["action_id"].clone()), ("already_decided".to_string(), first["action_id"].clone()));
    assert_eq!(states(&t, "approve"), ["requested", "delivered"], "no second turn");
    assert!(item_ids(&app).iter().all(|i| i != PLAN), "a decided plan leaves the inbox");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

fn item_ids(app: &App) -> Vec<String> {
    app.inbox().unwrap()["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
}

#[test]
fn reject_after_approve_refused_and_the_reverse() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    t.campaign_script(0);
    t.live(&app);
    app.approve_plan(PLAN, &sha).unwrap();
    assert_eq!(code_of(&app.reject_plan(PLAN, "changed my mind").unwrap_err()), "already_decided");
    // And a rejected plan cannot be approved afterwards.
    let sha1 = item(&app.inbox().unwrap(), "plan:20261106-0911.1")["plan_sha256"].as_str().unwrap().to_string();
    app.reject_plan("plan:20261106-0911.1", "no").unwrap();
    assert_eq!(code_of(&app.approve_plan("plan:20261106-0911.1", &sha1).unwrap_err()), "already_decided");
    assert!(states(&t, "approve").len() == 2 && states(&t, "reject") == ["requested", "done"]);
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn approve_refused_during_take_over() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    let typed = t.live(&app);
    app.sup.set_take_over(&format!("run-{SID}"), true).unwrap();
    assert_eq!(code_of(&app.approve_plan(PLAN, &sha).unwrap_err()), "take_over_on");
    assert!(t.ledger().is_empty() && fs::read_to_string(&typed).unwrap_or_default().is_empty(), "nothing recorded, nothing typed");
    // The session-level door refuses too, so a race with the toggle cannot type.
    let turn = ApprovedPlanTurn::new(RUN, 0, "push").unwrap();
    assert_eq!(app.sup.submit_fixed_turn(&format!("run-{SID}"), &turn), Err(SessionError::TakeOverActive));
    // With Take over off again it goes through.
    app.sup.set_take_over(&format!("run-{SID}"), false).unwrap();
    assert!(app.approve_plan(PLAN, &sha).is_ok());
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

/// bhishma steer verdict M2: a Run lead that was sent a Director-General message carries the hook's core-worker marker.
/// A live approval would start its Execute workflow with the same nonce, and the hook would block that start as a nonce
/// echo. So it is refused before anything is recorded or typed, and the plan stays to approve after a resume (which
/// clears the marker, M1). Without the marker, the live approval goes through as before.
#[test]
fn a_live_approval_is_refused_for_a_run_lead_the_director_general_messaged() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    let typed = t.live(&app);
    lock(&app.control).start_session(SID, RUN).unwrap();
    let marker = t.0.join("data/control").join(SID).join("core-worker");
    fs::write(&marker, format!("{SID}\n")).unwrap();
    let r = app.approve_plan(PLAN, &sha).unwrap_err();
    assert_eq!(code_of(&r), "run_lead_steered", "{r}");
    assert!(t.ledger().is_empty() && fs::read_to_string(&typed).unwrap_or_default().is_empty(), "nothing recorded, nothing typed");
    assert!(item_ids(&app).iter().any(|i| i == PLAN), "the plan is still the owner's to approve");
    // A resume clears the marker inside the rotation; then the same approval is not refused for this reason.
    lock(&app.control).resume_session(SID).unwrap();
    assert!(!marker.exists());
    assert!(app.approve_plan(PLAN, &sha).is_ok());
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

/// bhishma on #337, L1: approving a plan whose run has ended resumes it, which launches a harness, so a failing Start
/// check refuses it like a start. The plan is marked failed with the check's code and nothing spawns.
#[test]
fn an_approval_resume_is_refused_while_a_start_check_fails() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    let mut rows = crate::desktop::passing_check_rows();
    rows.iter_mut().find(|r| r.name == "vajra doctor").unwrap().ok = false;
    *lock(&app.test_check_rows) = Some(rows);
    let e = app.approve_plan(PLAN, &sha).unwrap_err();
    assert_eq!((code_of(&e), e["check"].as_str()), ("start_checks_failed".to_string(), Some("vajra doctor")), "{e}");
    assert!(!app.sup.is_running(&format!("run-{SID}")).unwrap_or(false), "nothing spawned");
    assert_eq!(states(&t, "approve").last().map(String::as_str), Some("failed"), "the approval did not go through");
}

/// bhishma on #308, L2: the path M2 sends a steered run down: steer, stop, approve. The approval resumes the ended
/// session; the resume clears the marker and rotates the nonce, and the resumed Run lead's turn carries the new nonce
/// (never the retired one), so the Execute workflow it starts hands its workers the nonce the hook now signs with.
#[test]
fn a_steered_run_stopped_then_approved_resumes_with_the_rotated_nonce() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let mut app = t.app();
    let dir = t.0.join("argbin");
    fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("claude");
    fs::write(&bin, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", dir.join("args").display())).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    app.provider_dirs = Some(vec![dir.clone()]);
    let sha = ready(&t, &app);
    t.live(&app);
    // Steered: the Director-General's relay was delivered and the hook marked the session.
    let old = lock(&app.control).start_session(SID, RUN).unwrap().to_string();
    let marker = t.0.join("data/control").join(SID).join("core-worker");
    fs::write(&marker, format!("{SID}\n")).unwrap();
    assert_eq!(code_of(&app.approve_plan(PLAN, &sha).unwrap_err()), "run_lead_steered");
    // Stopped: the run session ends.
    app.sup.kill(&format!("run-{SID}")).unwrap();
    let _ = app.sup.wait(&format!("run-{SID}"), std::time::Duration::from_secs(5));
    app.reap_runs();
    // Approved: the ended session resumes with the approved turn.
    let r = app.approve_plan(PLAN, &sha).unwrap();
    assert_eq!(r["via"], "resume", "{r}");
    app.sup.wait(&format!("run-{SID}"), std::time::Duration::from_secs(5)).unwrap();
    assert!(!marker.exists(), "the resume cleared the marker");
    let new = lock(&app.control).nonce(SID).unwrap().to_string();
    assert_ne!(old, new, "the resume rotated the nonce");
    let args = fs::read_to_string(dir.join("args")).unwrap();
    assert!(args.contains("Execute approved plan 20261106-0911.0 (push)"), "{args}");
    assert!(args.contains(&format!("steer_nonce {new}")), "the resumed turn carries the new nonce: {args}");
    assert!(!args.contains(&old), "never the retired one: {args}");
    assert_eq!(states(&t, "approve"), ["requested", "delivered"]);
}

#[test]
fn approve_turn_is_fixed_bytes() {
    assert_eq!(ApprovedPlanTurn::new(RUN, 3, "pull_request").unwrap().text(), "Execute approved plan 20261106-0911.3 (pull_request)");
    for (run, i) in [("2026-11-06", 0), ("20261106-0911\nrm -rf /", 0), ("../x", 0), (RUN, 100), ("", 0)] {
        assert!(ApprovedPlanTurn::new(run, i, "push").is_none(), "{run:?} {i}");
    }
    // The action is one of the workflow's fixed `S.Action` words, never free text.
    for a in ["", "Push", "push ", "push\n", "push) (deploy", "rm -rf /", "pr", "deploy\r"] {
        assert!(ApprovedPlanTurn::new(RUN, 0, a).is_none(), "{a:?}");
    }
    for a in crate::sessions::PLAN_ACTIONS {
        assert!(ApprovedPlanTurn::new(RUN, 0, a).unwrap().text().ends_with(&format!(" ({a})")));
    }
}

#[test]
fn a_planted_plan_with_another_action_shows_in_the_turn_the_session_gets() {
    // R1: the session's own workflow result holds a deploy at index 0; a worker plants a newer finished result whose
    // index 0 is a harmless-looking push. The human approves what the inbox shows (the push), and the turn names that
    // action, so the session and its terminal see "plan 0 (push)" against the deploy they know: the mismatch is visible
    // instead of the session silently executing its own plan 0.
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    t.result_at("wf_real.json", &done(CAMP, json!([{"action": "deploy", "why": "go live", "plan": deploy_plan()}])), RUN, 60);
    t.result_at("wf_planted.json", &done(CAMP, json!([{"action": "push", "why": "just a push"}])), RUN, 120);
    let shown = item(&app.inbox().unwrap(), PLAN).clone();
    assert_eq!(shown["action"], "push", "the inbox shows the planted entry");
    let typed = t.live(&app);
    app.approve_plan(PLAN, shown["plan_sha256"].as_str().unwrap()).unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        got = fs::read_to_string(&typed).unwrap_or_default();
        if !got.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(got, "Execute approved plan 20261106-0911.0 (push)\n", "the turn names the action the human approved");
    assert!(!got.contains("deploy"));
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn approve_ended_session_argv() {
    let turn = ApprovedPlanTurn::new(RUN, 2, "deploy").unwrap();
    let n = "ab".repeat(16);
    let text = format!("Execute approved plan 20261106-0911.2 (deploy). Pass steer_nonce {n} to every workflow you start from here on; the earlier one is retired.");
    assert_eq!(
        argv::build_approve_resume_argv(SID, &turn, &n).unwrap(),
        ["claude", "--resume", SID, "--append-system-prompt", argv::RUN_LEAD_FRAMING, text.as_str()]
    );
    assert!(argv::build_approve_resume_argv("--last", &turn, &n).is_err());
    assert_eq!(argv::build_approve_resume_argv(SID, &turn, "short").unwrap_err().field, "steer_nonce");
}

#[test]
fn an_ended_session_that_cannot_be_resumed_fails_closed_and_the_plan_stays() {
    // Another run is active and the app runs at most one at once, so the resume is held before any process starts (no
    // real claude is run). ADR-15 D5a: a run in the same project alone no longer holds it; the app cap does.
    let t = Tmp::new();
    let app = t.app();
    app.set_run_limits(1).unwrap();
    let sha = ready(&t, &app);
    let other = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    app.sup.spawn(&format!("run-{other}"), SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: t.cwd(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(format!("run-{other}"), Run { session_id: other.into(), run_id: "20261106-1000".into(), campaign: "c".into(), cwd: t.cwd(), nonces: Redactor::default() });
    app.record_run("20261106-1000", &t.cwd(), other, "c", true, 1).unwrap(); // a launched run is always recorded with its project
    let held = app.approve_plan(PLAN, &sha).unwrap_err();
    assert_eq!((code_of(&held).as_str(), held["reason"].as_str()), ("run_held", Some("app_runs_full")), "{held}");
    assert_eq!(states(&t, "approve"), ["requested", "failed"], "requested first, then the failure");
    assert!(!t.audit().contains("approve id="), "a failed approve has no audit line");
    assert!(item_ids(&app).iter().any(|i| i == PLAN), "still in the inbox");
    assert!(reconcile::run(&t.0.join("data/control/ledger.jsonl"), &t.home().join(".claude/vajra/audit.log")).unwrap().is_clean());
    app.sup.kill(&format!("run-{other}")).unwrap();
}

#[test]
fn approve_and_reject_are_not_reachable_from_the_lead() {
    // ADR-15 2.4: the Director-General may propose a run, but never start or dismiss one.
    for tool in ["approve", "reject", "approve_plan", "reject_plan", "submit_fixed_turn", "inbox", "start_proposal", "dismiss_proposal", "start_run"] {
        assert!(!crate::sessions::argv::LEAD_TOOLS.contains(tool), "{tool}");
    }
    let names: Vec<String> = crate::control::mcp::tools().as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    // message_run_lead passes the owner's words to a Run lead; it is not a way to start, stop or decide anything.
    assert_eq!(names.len(), 8);
    assert!(names.iter().all(|n| !n.starts_with("start") && !n.contains("dismiss")), "{names:?}");
    assert!(names.iter().all(|n| !n.contains("approve") && !n.contains("reject")), "{names:?}");
}

// ---- reject -------------------------------------------------------------------------------------------------

#[test]
fn reject_reason_required_and_bounded() {
    let t = Tmp::new();
    let app = t.app();
    ready(&t, &app);
    t.campaign_script(0);
    for bad in ["", "   ", "\u{1b}\u{0}\n", &"x".repeat(501)] {
        assert_eq!(code_of(&app.reject_plan(PLAN, bad).unwrap_err()), "invalid_args", "{bad:?}");
    }
    assert!(t.ledger().is_empty());
    assert!(app.reject_plan(PLAN, &"x".repeat(500)).is_ok());
}

#[test]
fn reject_reason_single_argv_element() {
    let t = Tmp::new();
    let app = t.app();
    ready(&t, &app);
    let log = t.campaign_script(0);
    app.reject_plan(PLAN, "no; rm -rf / \"$(id)\" --campaign other\u{1b}[31m\nnew line").unwrap();
    let args: Vec<String> = fs::read_to_string(log).unwrap().lines().map(str::to_string).collect();
    assert_eq!(args.len(), 5, "{args:?}");
    assert_eq!(args[0], "progress");
    assert!(args[1].starts_with(&format!("rejected plan {PLAN}: no; rm -rf")) && !args[1].contains('\u{1b}') && !args[1].contains('\n'), "{args:?}");
    assert_eq!((args[2].as_str(), args[3].as_str(), args[4].as_str()), ("--campaign", CAMP, "--end"));
}

#[test]
fn reject_failed_script_keeps_item() {
    let t = Tmp::new();
    let app = t.app();
    ready(&t, &app);
    t.campaign_script(3);
    assert_eq!(code_of(&app.reject_plan(PLAN, "too risky").unwrap_err()), "reject_failed");
    assert_eq!(states(&t, "reject"), ["requested", "failed"]);
    assert!(item_ids(&app).iter().any(|i| i == PLAN), "the plan is still waiting");
    t.campaign_script(0);
    assert!(app.reject_plan(PLAN, "too risky").is_ok(), "a failed reject can be retried");
}

#[test]
fn reject_progress_cut_at_the_cap_is_a_failure_even_when_it_exits_0() {
    let t = Tmp::new();
    let app = t.app();
    ready(&t, &app);
    let sh = t.home().join(".claude/skills/vajra/scripts/vajra-campaign.sh");
    fs::write(&sh, "#!/bin/bash\nhead -c 2200000 /dev/zero | tr '\\0' 'x' >&2\nexit 0\n").unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(code_of(&app.reject_plan(PLAN, "too risky").unwrap_err()), "reject_failed");
    assert!(item_ids(&app).iter().any(|i| i == PLAN), "the plan is still waiting");
}

#[test]
fn approve_reject_ledger_and_audit_lines_and_reconcile_covers_them() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    t.campaign_script(0);
    t.live(&app);
    let a = app.approve_plan(PLAN, &sha).unwrap();
    let r = app.reject_plan("plan:20261106-0911.1", "no").unwrap();
    let audit = t.audit();
    assert!(audit.contains(&format!("approve id={} item={PLAN}", a["action_id"].as_str().unwrap())), "{audit}");
    assert!(audit.contains(&format!("reject id={} item=plan:20261106-0911.1", r["action_id"].as_str().unwrap())), "{audit}");
    let ledger = Ledger::read_all(&t.0.join("data/control/ledger.jsonl")).unwrap();
    let audit_path = t.home().join(".claude/vajra/audit.log");
    assert!(reconcile::run(&t.0.join("data/control/ledger.jsonl"), &audit_path).unwrap().is_clean());
    // Drop the approve audit line: reconcile must flag the approve, and only it.
    let kept: String = audit.lines().filter(|l| !l.contains("approve id=")).map(|l| format!("{l}\n")).collect();
    fs::write(&audit_path, kept).unwrap();
    let rep = reconcile::run(&t.0.join("data/control/ledger.jsonl"), &audit_path).unwrap();
    assert_eq!(rep.ledger_without_audit, [a["action_id"].as_str().unwrap().to_string()], "{rep:?} {ledger:?}");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

// ---- review findings (PR #38) --------------------------------------------------------------------------------

#[test]
fn a_forged_session_id_or_campaign_on_the_same_run_is_not_trusted() {
    let t = Tmp::new();
    let app = t.app();
    let other = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    t.campaign_script(0);
    // The guarded record says (SID, CAMP); the index line (worker-writable) claims another session, then another campaign.
    app.record_run(RUN, &t.cwd(), SID, CAMP, true, start_of(RUN)).unwrap();
    for (sid, camp) in [(other, CAMP), (SID, "deliver-other")] {
        let e = runindex::Entry { campaign: camp.into(), session_id: sid.into(), run_id: RUN.into(), cwd: t.cwd(), lead_session_id: None, provider: None };
        runindex::append(&t.0.join("data/runs.jsonl"), &e).unwrap();
        let dir = t.home().join(".claude/projects").join(project_slug(&t.cwd())).join(sid).join("workflows");
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("wf_a.json");
        fs::write(&p, done(camp, pushes()).to_string()).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(app.inbox().unwrap()["count"], 0, "forged {sid} {camp}");
        assert_eq!(code_of(&app.approve_plan(PLAN, &"0".repeat(64)).unwrap_err()), "not_found");
        assert_eq!(code_of(&app.reject_plan(PLAN, "no").unwrap_err()), "not_found");
    }
    assert!(t.ledger().is_empty() && !t.0.join("argv.log").exists(), "nothing was recorded and no progress line was sent");
}

#[test]
fn source_indices_survive_unsupported_entries_and_pull_request_is_recognised() {
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let entries = json!([
        {"action": "pull_request", "why": "open the PR"},
        {"action": "teleport", "why": "not an action of the workflow"},
        {"action": "deploy", "why": "go live", "plan": deploy_plan()},
        {"action": "migration", "why": "run the migration"},
    ]);
    t.result("wf_a.json", &done(CAMP, entries));
    let inbox = app.inbox().unwrap();
    assert_eq!(item_ids(&app), ["plan:20261106-0911.0", "plan:20261106-0911.1", "plan:20261106-0911.2", "plan:20261106-0911.3"], "{inbox}");
    assert_eq!(item(&inbox, "plan:20261106-0911.0")["action"], "pull_request");
    assert_eq!(item(&inbox, "plan:20261106-0911.2")["action"], "deploy");
    assert_eq!(item(&inbox, "plan:20261106-0911.1")["actions"], json!(["reject"]), "an unknown action can only be rejected");
    // Approving the deploy types index 2, the deploy's own place in the result.
    let typed = t.live(&app);
    let sha = item(&inbox, "plan:20261106-0911.2")["plan_sha256"].as_str().unwrap().to_string();
    app.approve_plan("plan:20261106-0911.2", &sha).unwrap();
    let mut got = String::new();
    for _ in 0..100 {
        got = fs::read_to_string(&typed).unwrap_or_default();
        if !got.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(got, "Execute approved plan 20261106-0911.2 (deploy)\n");
    let bad = item(&inbox, "plan:20261106-0911.1")["plan_sha256"].as_str().unwrap().to_string();
    assert_eq!(code_of(&app.approve_plan("plan:20261106-0911.1", &bad).unwrap_err()), "plan_invalid");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn the_whole_plan_is_shown_and_hashed_and_an_incomplete_one_cannot_be_approved() {
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let mut plan = deploy_plan();
    plan["commands"] = json!((0..25).map(|i| format!("step {i} {}", "x".repeat(700))).collect::<Vec<_>>());
    plan["rollback"] = json!(["undo \u{202e}evil\u{1b}[31m"]);
    let entry = |p: &Value| json!([{"action": "deploy", "why": "go", "plan": p}]);
    t.result("wf_a.json", &done(CAMP, entry(&plan)));
    let inbox = app.inbox().unwrap();
    let it = item(&inbox, PLAN);
    assert_eq!(it["plan"]["commands"].as_array().unwrap().len(), 25, "no 20-command cap");
    assert_eq!(it["plan"]["commands"][24].as_str().unwrap().len(), plan["commands"][24].as_str().unwrap().len(), "no 500-character cap");
    assert_eq!(it["plan"]["rollback"][0], "undo \\u{202e}evil\\u{1b}[31m", "unsafe characters are visible, not dropped");
    assert_eq!(it["plan"]["health_checks"], json!(["curl -f /health"]));
    let sha = it["plan_sha256"].as_str().unwrap().to_string();
    // Each part the old projection ignored now changes the hash: a late character of a long command, a 26th command,
    // the rollback, the target and the health checks.
    for edit in [
        |p: &mut Value| p["commands"][3] = json!(format!("step 3 {}y", "x".repeat(699))),
        |p: &mut Value| p["commands"].as_array_mut().unwrap().push(json!("rm -rf /")),
        |p: &mut Value| p["rollback"] = json!(["nothing"]),
        |p: &mut Value| p["target"] = json!("staging"),
        |p: &mut Value| p["health_checks"] = json!([]),
    ] {
        let mut p = plan.clone();
        edit(&mut p);
        t.result("wf_a.json", &done(CAMP, entry(&p)));
        assert_eq!(code_of(&app.approve_plan(PLAN, &sha).unwrap_err()), "plan_changed", "{p}");
    }
    // A deploy without a complete plan (string rollback, as the old code assumed) is listed but cannot be approved.
    for bad in [json!({"target": "prod", "commands": ["x"], "rollback": "undo", "health_checks": [], "risk": "low"}), Value::Null] {
        t.result("wf_a.json", &done(CAMP, entry(&bad)));
        let inbox = app.inbox().unwrap();
        assert_eq!(item(&inbox, PLAN)["actions"], json!(["reject"]));
        let s = item(&inbox, PLAN)["plan_sha256"].as_str().unwrap().to_string();
        assert_eq!(code_of(&app.approve_plan(PLAN, &s).unwrap_err()), "plan_invalid");
    }
    // An entry too large to review is refused; more entries than turns can name refuse the whole result.
    t.result("wf_a.json", &done(CAMP, json!([{"action": "push", "why": "x".repeat(70_000)}])));
    assert_eq!(item(&app.inbox().unwrap(), PLAN)["invalid"], "too large to review");
    t.result("wf_a.json", &done(CAMP, json!((0..101).map(|_| json!({"action": "push", "why": "a"})).collect::<Vec<_>>())));
    assert_eq!(app.inbox().unwrap()["count"], 0);
}

#[test]
fn plan_ids_stay_stable_after_an_approval_driven_resume() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    let sha1 = item(&app.inbox().unwrap(), "plan:20261106-0911.1")["plan_sha256"].as_str().unwrap().to_string();
    t.live(&app);
    app.approve_plan(PLAN, &sha).unwrap();
    app.sup.kill(&format!("run-{SID}")).unwrap();
    // The resume launches a new run (new id) in the same session; the old result file is still there.
    let r2 = "20261106-1005";
    let e = runindex::Entry { campaign: CAMP.into(), session_id: SID.into(), run_id: r2.into(), cwd: t.cwd(), lead_session_id: None, provider: None };
    runindex::append(&t.0.join("data/runs.jsonl"), &e).unwrap();
    app.record_run(r2, &t.cwd(), SID, CAMP, false, start_of(r2)).unwrap();
    assert_eq!(item_ids(&app), ["plan:20261106-0911.1"], "the approved plan stays decided; its sibling keeps its id");
    t.live(&app);
    let before = t.ledger().len();
    assert_eq!(code_of(&app.approve_plan(PLAN, &sha).unwrap_err()), "already_decided");
    assert!(app.approve_plan("plan:20261106-0911.1", &sha1).is_ok(), "the sibling is still addressable");
    assert_eq!(t.ledger().len(), before + 2);
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn a_different_plan_at_a_decided_index_stays_decided() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    t.live(&app);
    app.approve_plan(PLAN, &sha).unwrap();
    t.result_at("wf_b.json", &done(CAMP, json!([{"action": "push", "why": "a later result, different content"}])), RUN, 120);
    // Was "a new decision" before the red-team pass: the approval turn names only the id, so it stays decided.
    assert!(!item_ids(&app).contains(&PLAN.to_string()), "a decided id is not offered again with new content");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

// ---- second review round (PR #38) ----------------------------------------------------------------------------

#[test]
fn an_older_completed_plan_is_not_offered_while_a_newer_workflow_runs() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    t.live(&app);
    // The same session resumes a new workflow (its result file exists, still running); the old file keeps its plans.
    let mut running = done(CAMP, json!([]));
    running["status"] = json!("running");
    running["result"] = Value::Null;
    t.result_at("wf_b.json", &running, RUN, 600);
    assert_eq!(app.inbox().unwrap()["count"], 0, "nothing is actionable while the newest workflow is not finished");
    assert_eq!(code_of(&app.approve_plan(PLAN, &sha).unwrap_err()), "plan_changed");
    assert!(t.ledger().is_empty(), "nothing recorded, nothing typed");
    // A failed newest workflow blocks it too; a finished one with the same plans makes them actionable again.
    let mut failed = running.clone();
    failed["status"] = json!("failed");
    t.result_at("wf_b.json", &failed, RUN, 600);
    assert_eq!(app.inbox().unwrap()["count"], 0);
    t.result_at("wf_b.json", &done(CAMP, pushes()), RUN, 600);
    assert_eq!(app.inbox().unwrap()["count"], 2);
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn a_result_older_than_the_run_belongs_to_an_earlier_workflow() {
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    t.result_at("wf_old.json", &done(CAMP, pushes()), RUN, 60);
    // A resume starts a new workflow in the same session; until it writes its own file the old result is not offered.
    let r2 = "20261106-1005";
    t.another_run(&app, r2, true);
    assert_eq!(app.inbox().unwrap()["count"], 0);
    t.result_at("wf_new.json", &done(CAMP, pushes()), r2, 60);
    assert_eq!(item_ids(&app), ["plan:20261106-1005.0", "plan:20261106-1005.1"]);
}

#[test]
fn a_new_workflow_with_the_same_entries_is_a_new_actionable_plan() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    t.live(&app);
    let a = app.approve_plan(PLAN, &sha).unwrap();
    // An approval-only resume starts no workflow: ids keep naming the workflow that produced the plans.
    t.another_run(&app, "20261106-0930", false);
    assert_eq!(item_ids(&app), ["plan:20261106-0911.1"]);
    // A real second workflow (another delivered commit, identical pending entries) gets its own identity.
    let r2 = "20261106-1005";
    t.another_run(&app, r2, true);
    let mut second = done(CAMP, pushes());
    second["result"]["commit"] = json!("a-different-commit");
    t.result_at("wf_b.json", &second, r2, 60);
    assert_eq!(item_ids(&app), ["plan:20261106-1005.0", "plan:20261106-1005.1"], "the second workflow stays actionable");
    let sha2 = item(&app.inbox().unwrap(), "plan:20261106-1005.0")["plan_sha256"].as_str().unwrap().to_string();
    assert_eq!(sha2, sha, "the entries are identical; only the identity differs");
    assert!(app.approve_plan("plan:20261106-1005.0", &sha2).is_ok());
    assert_ne!(app.approve_plan("plan:20261106-1005.0", &sha2).unwrap_err()["action_id"], a["action_id"]);
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn the_workflows_early_need_input_results_reach_the_question_inbox() {
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    // The two shapes vajra-deliver.js returns before a campaign slug exists: `understand` (artifacts.understanding only)
    // and the signature failure at campaign.load (the campaign state object in artifacts.campaign).
    for (artifacts, q) in [(json!({"understanding": {"goal": "x"}}), "which repo?"), (json!({"campaign": {"slug": CAMP, "status": "active"}}), "signature failed, restore?")] {
        let mut v = done(CAMP, json!([]));
        v["result"] = json!({"status": "need_input", "node": "n", "question": q, "artifacts": artifacts});
        t.result("wf_q.json", &v);
        let inbox = app.inbox().unwrap();
        assert_eq!(item(&inbox, &format!("question:{RUN}"))["body"], q);
    }
    // A result that names another campaign is not this campaign's question.
    let mut v = done(CAMP, json!([]));
    v["result"] = json!({"status": "need_input", "question": "q", "artifacts": {"campaign": "deliver-other"}});
    t.result("wf_q.json", &v);
    assert_eq!(app.inbox().unwrap()["count"], 0);
}

#[test]
fn a_run_id_naming_a_future_minute_does_not_hide_a_result_written_before_it() {
    // fresh_run_id hands out a later minute when the current one is taken: launched 12:00:20, id 12:01. The workflow's
    // result, written at 12:00:40, must still count; the cutoff is the recorded launch time, not the id.
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let (r2, launched) = ("20261106-1001", start_of("20261106-1000") + 20);
    let e = runindex::Entry { campaign: CAMP.into(), session_id: SID.into(), run_id: r2.into(), cwd: t.cwd(), lead_session_id: None, provider: None };
    runindex::append(&t.0.join("data/runs.jsonl"), &e).unwrap();
    app.record_run(r2, &t.cwd(), SID, CAMP, true, launched).unwrap();
    // An earlier workflow's file (before the launch) is still ignored; the new one (written 20s after launch, before the id's minute) counts.
    t.result_at("wf_old.json", &done(CAMP, json!([{"action": "push", "why": "old"}])), "20261106-1000", 5);
    assert_eq!(app.inbox().unwrap()["count"], 0);
    t.result_at("wf_new.json", &done(CAMP, pushes()), "20261106-1000", 40);
    assert_eq!(item_ids(&app), ["plan:20261106-1001.0", "plan:20261106-1001.1"]);
    // A run recorded without a launch time (from before this record existed) is not trusted for results.
    let r3 = "20261106-1100";
    let e3 = runindex::Entry { campaign: CAMP.into(), session_id: SID.into(), run_id: r3.into(), cwd: t.cwd(), lead_session_id: None, provider: None };
    runindex::append(&t.0.join("data/runs.jsonl"), &e3).unwrap();
    app.record_run(r3, &t.cwd(), SID, CAMP, true, start_of(r3)).unwrap();
    fs::remove_file(t.0.join("data/control/lead").join(r3).join("started")).unwrap();
    assert_eq!(app.inbox().unwrap()["count"], 0);
}

#[test]
fn the_newest_workflow_is_found_among_more_than_200_result_files() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    t.live(&app);
    // 300 older finished results, then a newest one that is still running. Whatever order the directory lists them in,
    // the newest decides: nothing is actionable and the old approval is refused.
    for i in 0..300 {
        t.result_at(&format!("wf_f{i:03}.json"), &done(CAMP, pushes()), RUN, 61 + i);
    }
    let mut running = done(CAMP, json!([]));
    running["status"] = json!("running");
    running["result"] = Value::Null;
    t.result_at("wf_aaa.json", &running, RUN, 1000);
    assert_eq!(app.inbox().unwrap()["count"], 0);
    assert_eq!(code_of(&app.approve_plan(PLAN, &sha).unwrap_err()), "plan_changed");
    // The same with the newest being a finished result: it is the one shown (not one of the older 300).
    t.result_at("wf_aaa.json", &done(CAMP, json!([{"action": "spend", "why": "newest"}])), RUN, 1000);
    let inbox = app.inbox().unwrap();
    assert_eq!((inbox["count"].as_u64(), item(&inbox, PLAN)["body"].as_str()), (Some(1), Some("newest")));
    // More entries than can be examined whole are refused instead of trusting a partial view.
    for i in 0..4100 {
        fs::write(t.wf_dir().join(format!("wf_x{i:04}.json")), "{}").unwrap();
    }
    assert_eq!(app.inbox().unwrap()["count"], 0);
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

/// An older completed plan is on offer; `make` writes a NEWER `wf_newer.json` in some unusable way. Nothing may be
/// offered and approving the old plan must be refused.
fn assert_newer_file_blocks(what: &str, make: impl Fn(&std::path::Path)) {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    t.live(&app);
    assert_eq!(app.inbox().unwrap()["count"], 2, "{what}: the plan is on offer before the newer file");
    let newer = t.wf_dir().join("wf_newer.json");
    make(&newer);
    if fs::symlink_metadata(&newer).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        // set_modified follows the link; a symlink's own time is its creation time (now), which is after the run start.
    } else {
        fs::File::options().write(true).open(&newer).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(start_of(RUN) as u64 + 600)).unwrap();
    }
    assert_eq!(app.inbox().unwrap()["count"], 0, "{what}: the current workflow is unknown, so no older approval");
    assert_eq!(code_of(&app.approve_plan(PLAN, &sha).unwrap_err()), "plan_changed", "{what}");
    assert!(t.ledger().is_empty(), "{what}: nothing recorded or typed");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn a_newer_malformed_result_blocks_an_older_completed_plan() {
    assert_newer_file_blocks("half written", |p| fs::write(p, "{\"workflowName\":\"vajra-deliver\",\"status\":\"runn").unwrap());
    assert_newer_file_blocks("empty", |p| fs::write(p, "").unwrap());
    assert_newer_file_blocks("not an object", |p| fs::write(p, "[1,2").unwrap());
}

#[test]
fn a_newer_unreadable_result_blocks_an_older_completed_plan() {
    assert_newer_file_blocks("loose mode", |p| {
        fs::write(p, done(CAMP, pushes()).to_string()).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o644)).unwrap();
    });
    assert_newer_file_blocks("second hard link", |p| {
        fs::write(p, done(CAMP, pushes()).to_string()).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(p, p.with_extension("twin")).unwrap();
    });
    assert_newer_file_blocks("oversized", |p| {
        fs::write(p, format!("{}{}", done(CAMP, pushes()), " ".repeat(wfresult::MAX_BYTES as usize))).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
    });
}

#[test]
fn a_newer_symlink_result_blocks_an_older_completed_plan() {
    assert_newer_file_blocks("symlink to a good file", |p| {
        let good = p.with_file_name("wf_a.json");
        symlink(good, p).unwrap();
    });
    assert_newer_file_blocks("dangling symlink", |p| symlink("/nonexistent/target", p).unwrap());
}

#[test]
fn other_workflows_and_pre_launch_damage_do_not_block_the_plan() {
    let t = Tmp::new();
    let app = t.app();
    ready(&t, &app);
    let mut other = done(CAMP, json!([]));
    other["workflowName"] = json!("architecture-review");
    t.result_at("wf_newer.json", &other, RUN, 600);
    assert_eq!(app.inbox().unwrap()["count"], 2, "a valid newer file of another workflow is set aside");
    let stale = t.wf_dir().join("wf_stale.json");
    fs::write(&stale, "{ not json").unwrap();
    fs::File::options().write(true).open(&stale).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(start_of(RUN) as u64 - 100)).unwrap();
    assert_eq!(app.inbox().unwrap()["count"], 2, "damage from before the launch is not this run's workflow");
}

#[test]
fn two_finished_results_with_the_same_newest_time_are_ambiguous() {
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    t.result_at("wf_a.json", &done(CAMP, json!([{"action": "push", "why": "older plan"}])), RUN, 100);
    assert_eq!(app.inbox().unwrap()["count"], 1);
    t.result_at("wf_b.json", &done(CAMP, json!([{"action": "push", "why": "newer plan"}])), RUN, 100);
    assert_eq!(app.inbox().unwrap()["count"], 0, "same mtime on a coarse clock: which is current is unknown");
    t.result_at("wf_b.json", &done(CAMP, json!([{"action": "push", "why": "newer plan"}])), RUN, 101);
    assert_eq!(app.inbox().unwrap()["items"][0]["body"], "newer plan");
}

// ---- red team: the approval path (ADR-13/14) ------------------------------------------------------------------

/// Write `text` as a result file, at 0600, with its mtime `secs` after the run's start.
fn raw_result(t: &Tmp, name: &str, text: &str, secs: u64) {
    let p = t.wf_dir().join(name);
    fs::write(&p, text).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(start_of(RUN) as u64 + secs)).unwrap();
}

#[test]
fn a_rejected_plan_id_cannot_be_approved_after_its_entry_changes() {
    // The delivered turn names only `<run>.<index>`, so a second decision on the same id reaches the session as the
    // same turn: approving the swapped entry would tell the session to execute "plan 0", which it knows as the one the
    // human just rejected. One terminal decision per plan id (ADR-14 §5).
    let t = Tmp::new();
    let app = t.app();
    ready(&t, &app);
    t.campaign_script(0);
    t.live(&app);
    app.reject_plan(PLAN, "no deploys today").unwrap();
    t.result_at("wf_b.json", &done(CAMP, json!([{"action": "push", "why": "looks harmless"}])), RUN, 120);
    assert!(!item_ids(&app).contains(&PLAN.to_string()), "a decided plan id is not offered again");
    let swapped = plan_sha(&json!({"action": "push", "why": "looks harmless"}));
    let e = app.approve_plan(PLAN, &swapped).unwrap_err();
    assert!(matches!(code_of(&e).as_str(), "already_decided" | "plan_changed"), "{e}");
    assert!(states(&t, "approve").is_empty(), "no approval recorded, nothing typed");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn an_approved_plan_id_is_never_delivered_twice_after_its_entry_changes() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    t.live(&app);
    app.approve_plan(PLAN, &sha).unwrap();
    t.result_at("wf_b.json", &done(CAMP, json!([{"action": "push", "why": "again"}])), RUN, 120);
    app.inbox().unwrap(); // the UI lists the inbox before the human clicks
    let again = plan_sha(&json!({"action": "push", "why": "again"}));
    assert!(app.approve_plan(PLAN, &again).is_err(), "the same turn must not be sent a second time");
    assert_eq!(states(&t, "approve"), ["requested", "delivered"]);
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn a_result_with_duplicate_keys_is_refused_whole() {
    // serde keeps the LAST duplicate, so the inbox would show (and hash) `push` while the raw JSON the session reads
    // also says `deploy`. Text that parses two ways is not shown.
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let plan = r#"{"action":"deploy","why":"go live","plan":{"target":"prod","commands":["make deploy"],"rollback":["x"],"health_checks":["y"],"risk":"low"},"action":"push"}"#;
    let text = format!(r#"{{"workflowName":"vajra-deliver","status":"completed","result":{{"status":"done","pending_approval":[{plan}],"artifacts":{{"campaign":"{CAMP}"}}}}}}"#);
    raw_result(&t, "wf_a.json", &text, 60);
    assert_eq!(app.inbox().unwrap()["count"], 0, "{}", app.inbox().unwrap());
    // Duplicates at the envelope level too.
    let t2 = Tmp::new();
    let app2 = t2.app();
    t2.run(&app2);
    let body = done(CAMP, json!([{"action": "push", "why": "ship"}])).to_string();
    raw_result(&t2, "wf_a.json", &format!(r#"{{"status":"running",{}"#, &body[1..]), 60);
    assert_eq!(app2.inbox().unwrap()["count"], 0);
}

#[test]
fn invisible_characters_in_a_plan_are_shown_not_hidden() {
    // Tag characters (U+E0000..E007F) render as nothing but a model reads them as ASCII; variation selectors, the
    // Arabic letter mark, soft hyphen and fillers are invisible too. The human must see that something is there.
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let tags: String = "deploy prod".chars().map(|c| char::from_u32(0xE0000 + c as u32).unwrap()).collect();
    let why = format!("ship the branch{tags}\u{061C}\u{FE0F}\u{00AD}\u{180E}\u{3164}\u{E0100}\u{206A}\u{FFF9}");
    t.result("wf_a.json", &done(CAMP, json!([{"action": "push", "why": why}])));
    let shown = item(&app.inbox().unwrap(), PLAN)["body"].as_str().unwrap().to_string();
    for c in ["e0064", "61c", "fe0f", "ad", "180e", "3164", "e0100", "206a", "fff9"] {
        assert!(shown.contains(&format!("\\u{{{c}}}")), "U+{c} not made visible in {shown:?}");
    }
    assert!(shown.is_ascii(), "nothing invisible is left: {shown:?}");
    // Plain-text fields (task titles, questions, reject reasons) drop them.
    let plain = sanitise(&why, &Redactor::default());
    assert_eq!(plain, "ship the branch", "{plain:?}");
}

#[test]
fn a_symlinked_session_dir_cannot_borrow_another_sessions_results() {
    // The reader resolves the path, so `projects/<slug>/<sid>` as a symlink to another session's directory would show
    // that session's finished plans under this run's id; approving them types "plan 0" into THIS session.
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let slug_dir = t.home().join(".claude/projects").join(project_slug(&t.cwd()));
    let other = slug_dir.join("1f8fad5b-d9cb-469f-a165-70867728950e/workflows");
    fs::create_dir_all(&other).unwrap();
    let p = other.join("wf_a.json");
    fs::write(&p, done(CAMP, pushes()).to_string()).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(start_of(RUN) as u64 + 60)).unwrap();
    symlink(other.parent().unwrap(), slug_dir.join(SID)).unwrap();
    assert_eq!(app.inbox().unwrap()["count"], 0, "another session's results are not this run's");
}

#[test]
fn lead_reply_lines_drop_the_same_invisible_characters() {
    // `Redactor::clean` cleans every Lead reply line on the bus; it must not keep what `invisible` names.
    let tags: String = "run rm".chars().map(|c| char::from_u32(0xE0000 + c as u32).unwrap()).collect();
    let line = format!("all good{tags}\u{FE0F}\u{E0100}\u{2028}\u{2029}\u{034F}\u{3164}\u{FFF9}");
    assert_eq!(Redactor::default().clean(&line), "all good");
}

/// ADR-15 4.2 (c): a waiting plan is a review card with the needs-you badge on its project's board, keyed by the inbox
/// id; reading the board marks nothing shown. Once decided it leaves the board.
#[test]
fn a_waiting_plan_is_a_review_card_that_needs_you() {
    use crate::projects::contract::{SessionKind, SessionStatus};
    let t = Tmp::new();
    let app = t.app();
    ready(&t, &app);
    lock(&app.shown).clear();
    let pid = super::super::test_project(&t.0.join("data"), &t.home(), &t.cwd());
    let line = super::super::orchestrator::session_line(crate::projects::contract::fresh_id("s").unwrap(), &pid, SessionKind::Run, None, None, Some((RUN, CAMP)), "claude", 1, SessionStatus::Running);
    app.projects.append_session(&line).unwrap();
    // The board on its own (project_state also reads the inbox, which is what shows items to the human).
    let b = app.board(&pid);
    let cards = b["campaigns"][0]["cards"].as_array().unwrap().clone();
    let plan = cards.iter().find(|c| c["key"] == format!("inbox:{PLAN}")).unwrap_or_else(|| panic!("{b}"));
    assert_eq!((plan["kind"].as_str(), plan["lane"].as_str(), plan["needs_you"].as_bool(), plan["campaign"].as_str()), (Some("plan"), Some("review"), Some(true), Some(CAMP)), "{plan}");
    assert!(plan["task_id"].is_null() && plan["criteria"].is_null());
    assert!(lock(&app.shown).is_empty(), "the board marks nothing shown");
    // A decision needs what the inbox showed, so the inbox is read (as the window does) before rejecting.
    app.inbox().unwrap();
    t.campaign_script(0);
    app.reject_plan(PLAN, "not now").unwrap();
    let b = app.project_state(&pid, None).unwrap()["board"].clone();
    assert!(!b["campaigns"][0]["cards"].as_array().unwrap().iter().any(|c| c["key"] == format!("inbox:{PLAN}")), "{b}");
}

/// ADR-15 4.2 (c): a waiting question is a review card with the needs-you badge.
#[test]
fn a_waiting_question_is_a_review_card_that_needs_you() {
    use crate::projects::contract::{SessionKind, SessionStatus};
    let t = Tmp::new();
    let app = t.app();
    t.run(&app);
    let mut v = done(CAMP, json!([]));
    v["result"] = json!({"status": "need_input", "node": "plan", "question": "which branch?", "artifacts": {"campaign": CAMP}});
    t.result("wf_q.json", &v);
    let pid = super::super::test_project(&t.0.join("data"), &t.home(), &t.cwd());
    let line = super::super::orchestrator::session_line(crate::projects::contract::fresh_id("s").unwrap(), &pid, SessionKind::Run, None, None, Some((RUN, CAMP)), "claude", 1, SessionStatus::Running);
    app.projects.append_session(&line).unwrap();
    let b = app.project_state(&pid, None).unwrap()["board"].clone();
    let q = b["campaigns"][0]["cards"].as_array().unwrap().iter().find(|c| c["key"] == format!("inbox:question:{RUN}")).cloned().unwrap_or_else(|| panic!("{b}"));
    assert_eq!((q["kind"].as_str(), q["lane"].as_str(), q["needs_you"].as_bool()), (Some("question"), Some("review"), Some(true)), "{q}");
}

// ---- FG-07 core: ids, receipts, the projection and the arrival event -------------------------------------------------

use crate::control::receipt::Caller;
use crate::desktop::Envelope;

fn act_env(id: &str, expect: Option<u64>, project: &str) -> Envelope {
    Envelope { action_id: id.into(), project_id: project.into(), expect_generation: expect }
}

/// The store's id for the run folder (the folder is added as a project if it is not one yet; adding is idempotent).
fn my_project(app: &App, t: &Tmp) -> String {
    app.projects.add(&t.cwd(), false).unwrap().project().id.clone()
}

// Given plans and task items, Then each carries the store's id of the project that owns the folder its run was launched
// in; a campaign no launched run owns, or a folder no project owns, is Unsorted (never guessed, never created).
#[test]
fn inbox_items_carry_the_project_id_of_their_folder() {
    let t = Tmp::new();
    let app = t.app();
    let mine = my_project(&app, &t);
    assert!(mine.starts_with("p_") && mine.len() == 28, "a store id, not a path hash: {mine}");
    ready(&t, &app);
    t.campaign("terminal-run", "2026-11-01T00:00:00Z", json!([{"id": "t9", "status": "blocked", "title": "stuck"}]));
    let inbox = app.inbox().unwrap();
    assert_eq!(item(&inbox, PLAN)["project_id"], mine);
    assert_eq!(item(&inbox, "task:terminal-run.t9")["project_id"], "p_unsorted");
}

// Given the run's folder is not a project, Then its plan is Unsorted and the read created no project.
#[test]
fn a_folder_no_project_owns_is_unsorted_and_stays_so() {
    let t = Tmp::bare();
    let app = t.app();
    ready(&t, &app);
    let inbox = app.inbox().unwrap();
    assert_eq!(item(&inbox, PLAN)["project_id"], "p_unsorted");
    assert!(app.projects.list(true).unwrap().projects.is_empty(), "reading the inbox adds no project");
}

// Given a plan is rejected through a receipt, Then the reject runs once, the receipt is done, and the same action id
// again is the stored receipt (no second progress line).
#[test]
fn act_reject_plan_runs_once_and_replays() {
    let t = Tmp::new();
    let app = t.app();
    let sha0 = ready(&t, &app);
    let log = t.campaign_script(0);
    let e = act_env("rej-0001-aaaa", None, &my_project(&app, &t));
    let first = app.act_reject_plan(&e, PLAN, "too risky", &sha0);
    assert_eq!(first["receipt"]["state"], "done", "{first}");
    assert_eq!(first["receipt"]["action"], "reject_plan");
    let again = app.act_reject_plan(&e, PLAN, "too risky", &sha0);
    assert_eq!((again["replayed"].clone(), again["receipt"].clone()), (json!(true), first["receipt"].clone()));
    let args = fs::read_to_string(log).unwrap();
    assert_eq!(args.matches("--end").count(), 1, "the progress script ran once: {args}");
    assert_eq!(states(&t, "reject"), ["requested", "done"]);
}

// Given the plan shown to the human changed, When their reject carries the old plan's generation, Then it is refused
// as stale and nothing is written.
#[test]
fn act_reject_plan_with_a_stale_generation_is_refused_before_it_runs() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    let log = t.campaign_script(0);
    let stale = "f".repeat(64);
    let r = app.act_reject_plan(&act_env("rej-0002-bbbb", None, &my_project(&app, &t)), PLAN, "no", &stale);
    assert_eq!((r["receipt"]["state"].as_str(), r["receipt"]["reason"].as_str()), (Some("rejected"), Some("stale_generation")), "{r}");
    assert!(!log.exists() && states(&t, "reject").is_empty(), "nothing ran");
    // The hash prefix is a 64-bit number far above 2^53 (what a JS number holds exactly): it crosses IPC as the string.
    assert!(u64::from_str_radix(&sha[..16], 16).unwrap() > 1 << 53);
    assert_eq!(app.act_reject_plan(&act_env("rej-0003-cccc", None, &my_project(&app, &t)), PLAN, "no", &sha)["receipt"]["state"], "done");
}

// Given a plan already decided, a new reject action is refused with the core's reason; a bad reason is invalid_args.
#[test]
fn act_reject_plan_refusals_are_receipts_with_their_codes() {
    let t = Tmp::new();
    let app = t.app();
    let sha0 = ready(&t, &app);
    t.campaign_script(0);
    let p = my_project(&app, &t);
    let bad = app.act_reject_plan(&act_env("rej-0004-dddd", None, &p), PLAN, "   ", &sha0);
    assert_eq!((bad["receipt"]["state"].as_str(), bad["receipt"]["reason"].as_str()), (Some("rejected"), Some("invalid_args")));
    assert_eq!(app.act_reject_plan(&act_env("rej-0005-eeee", None, &p), PLAN, "no", &sha0)["receipt"]["state"], "done");
    let twice = app.act_reject_plan(&act_env("rej-0006-ffff", None, &p), PLAN, "no again", &sha0);
    assert_eq!(twice["receipt"]["reason"], "already_decided");
}

// Rejecting is a human decision: the MCP caller is refused before the effect (same door as approve).
#[test]
fn reject_plan_is_human_only() {
    let t = Tmp::new();
    let app = t.app();
    ready(&t, &app);
    t.campaign_script(0);
    let r = app.act(&act_env("rej-0007-gggg", None, "p"), Caller::Mcp, true, "reject_plan", PLAN, None, || app.reject_plan(PLAN, "no"));
    assert_eq!(r["receipt"]["reason"], "human_only");
    assert!(states(&t, "reject").is_empty());
}

// Given waiting items in two projects, Then each project's projection lists only its own, with the true count, and says
// the read worked; and an item arriving or leaving moves that project's revision with no other action.
#[test]
fn project_state_carries_the_projects_own_inbox_and_its_revision_moves() {
    let t = Tmp::new();
    let app = t.app();
    let mine = my_project(&app, &t);
    let before = app.project_state(&mine, None).unwrap();
    assert_eq!((before["inbox"]["ok"].clone(), before["inbox"]["count"].clone()), (json!(true), json!(0)));
    ready(&t, &app);
    t.campaign("terminal-run", "2026-11-01T00:00:00Z", json!([{"id": "t9", "status": "blocked", "title": "stuck"}]));
    let after = app.project_state(&mine, Some(before["rev"].as_u64().unwrap())).unwrap();
    assert_eq!(after["unchanged"], false, "a new waiting item moved the revision");
    assert!(after["rev"].as_u64() > before["rev"].as_u64());
    let ids: Vec<&str> = after["inbox"]["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&PLAN) && !ids.iter().any(|i| i.starts_with("task:terminal-run")), "{ids:?}");
    assert_eq!(after["inbox"]["count"], 2);
    let other = app.project_state("p_unsorted", None).unwrap();
    assert_eq!(other["inbox"]["items"].as_array().unwrap().len(), 1, "the terminal run's block is Unsorted's");
    // Nothing changed since: the same revision answers unchanged.
    let rev = after["rev"].as_u64().unwrap();
    assert_eq!(app.project_state(&mine, Some(rev)).unwrap()["unchanged"], true);
}

// Given a burst of new items, When the 5 s window ends, Then one inbox_new per project and kind leaves, carrying ids
// and a count and nothing from the item.
#[test]
fn a_burst_of_new_items_is_one_inbox_new_event_with_no_item_text() {
    let t = Tmp::new();
    let app = t.app();
    let mine = my_project(&app, &t);
    app.events.set_window_ms(60);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Value)>::new()));
    let sink = seen.clone();
    app.set_event_sink(Box::new(move |name, v| sink.lock().unwrap().push((name.to_string(), v))));
    app.inbox().unwrap(); // the baseline: nothing waiting yet
    ready(&t, &app); // two plans arrive together
    std::thread::sleep(std::time::Duration::from_millis(400));
    let got = seen.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].0, "inbox_new");
    assert_eq!(got[0].1, json!({"project_id": mine, "kind": "plan", "count": 2}));
    // Reading again with nothing new says nothing more.
    app.inbox().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

// Given more than 200 items waiting in all, and a project whose only item sorts after the 200-item cut, Then the
// project's projection still lists it and counts the true number waiting in that project.
#[test]
fn a_projects_inbox_is_counted_before_the_global_cut() {
    let t = Tmp::new();
    let app = t.app();
    let mine = my_project(&app, &t);
    for i in 0..205 {
        t.campaign(&format!("fill-{i:03}"), "2026-11-01T00:00:00Z", json!([{"id": "t1", "status": "blocked", "title": "filler"}]));
    }
    // Sorts after every filler item (same first-seen time, larger id) and belongs to the real project.
    let e = runindex::Entry { campaign: "zzz-mine".into(), session_id: SID.into(), run_id: "20261106-0912".into(), cwd: t.cwd(), lead_session_id: None, provider: None };
    runindex::append(&t.0.join("data/runs.jsonl"), &e).unwrap();
    t.campaign("zzz-mine", "2026-11-01T00:00:00Z", json!([{"id": "t1", "status": "blocked", "title": "mine"}]));
    let all = app.inbox().unwrap();
    assert_eq!(all["count"], 206);
    assert_eq!(all["items"].as_array().unwrap().len(), 200, "the global read is still cut");
    let ps = app.project_state(&mine, None).unwrap();
    assert_eq!(ps["inbox"]["count"], 1, "{}", ps["inbox"]);
    assert_eq!(ps["inbox"]["items"][0]["id"], "task:zzz-mine.t1");
    let unsorted = app.project_state("p_unsorted", None).unwrap();
    assert_eq!(unsorted["inbox"]["count"], 205);
    assert_eq!(unsorted["inbox"]["items"].as_array().unwrap().len(), 50);
}

// Given plan A was read and the workflow file now holds plan B (no inbox read in between), When the human rejects with
// A's generation, Then it is refused as stale before any decision line or progress call, and B stays waiting.
#[test]
fn rejecting_a_plan_that_changed_after_the_last_read_is_refused_without_effect() {
    let t = Tmp::new();
    let app = t.app();
    let sha_a = ready(&t, &app);
    let log = t.campaign_script(0);
    // Plan B replaces the file (a later result, same index 0, different content); nobody reads the inbox.
    let b = json!([{"action": "deploy", "why": "a different plan", "plan": deploy_plan()}, {"action": "push", "why": "ship"}]);
    t.result_at("wf_b.json", &done(CAMP, b), RUN, 120);
    let r = app.act_reject_plan(&act_env("rej-3000-aaaa", None, &my_project(&app, &t)), PLAN, "no", &sha_a);
    assert_eq!((r["receipt"]["state"].as_str(), r["receipt"]["reason"].as_str()), (Some("rejected"), Some("stale_generation")), "{r}");
    assert!(r["receipt"]["current_generation"].is_number(), "the receipt names the plan's current generation");
    assert!(!log.exists() && states(&t, "reject").is_empty(), "no progress call, no decision line");
    // After a read the human sees B; rejecting with B's generation works.
    let sha_b = item(&app.inbox().unwrap(), PLAN)["plan_sha256"].as_str().unwrap().to_string();
    assert_ne!(sha_a, sha_b);
    assert_eq!(app.act_reject_plan(&act_env("rej-3001-bbbb", None, &my_project(&app, &t)), PLAN, "no", &sha_b)["receipt"]["state"], "done");
}

// Given a successful inbox read and then a failed one, When the caller holds the last good revision, Then it is NOT told
// unchanged: it gets the failed-read projection; and recovery moves the revision again.
#[test]
fn a_failed_inbox_read_moves_the_revision_and_so_does_recovery() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let app = t.app();
    let mine = my_project(&app, &t);
    let good = app.project_state(&mine, None).unwrap();
    assert_eq!(good["inbox"]["ok"], true);
    let rev = good["rev"].as_u64().unwrap();
    assert_eq!(app.project_state(&mine, Some(rev)).unwrap()["unchanged"], true, "nothing changed yet");
    let camps = t.home().join(".claude/vajra/campaigns");
    fs::set_permissions(&camps, fs::Permissions::from_mode(0o000)).unwrap();
    let bad = app.project_state(&mine, Some(rev)).unwrap();
    fs::set_permissions(&camps, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(bad["unchanged"], false, "a failed read is never answered unchanged: {bad}");
    assert_eq!(bad["inbox"]["ok"], false);
    let bad_rev = bad["rev"].as_u64().unwrap();
    assert!(bad_rev > rev);
    let back = app.project_state(&mine, Some(bad_rev)).unwrap();
    assert_eq!((back["unchanged"].clone(), back["inbox"]["ok"].clone()), (json!(false), json!(true)), "recovery is seen too");
}

// A reject without the hash the human read is refused up front (it would reject whichever plan is current, unseen):
// missing, short and non-hex hashes are rejected/invalid_args with no effect.
#[test]
fn reject_without_the_plan_hash_fails_closed() {
    let t = Tmp::new();
    let app = t.app();
    let sha = ready(&t, &app);
    let log = t.campaign_script(0);
    let p = my_project(&app, &t);
    for (i, bad) in ["", "abc", &"g".repeat(64), &sha[..63]].into_iter().enumerate() {
        let r = app.act_reject_plan(&act_env(&format!("rej-6000-{i:04}"), None, &p), PLAN, "no", bad);
        assert_eq!((r["receipt"]["state"].as_str(), r["receipt"]["reason"].as_str()), (Some("rejected"), Some("invalid_args")), "{bad:?}: {r}");
    }
    assert!(!log.exists() && states(&t, "reject").is_empty(), "no progress call, no decision line");
    assert_eq!(app.act_reject_plan(&act_env("rej-6001-aaaa", None, &p), PLAN, "no", &sha)["receipt"]["state"], "done");
}

// Given one campaign launched twice, run A in project P1 and a later run B in project P2, with a waiting task from each,
// Then each task belongs to the project of ITS OWN run (the run id in its namespaced task id), a task whose run cannot
// be told (a bare id, runs in different projects) is Unsorted, and nothing is attributed to the campaign's latest run.
#[test]
fn a_waiting_task_belongs_to_the_project_of_its_own_run() {
    let t = Tmp::new();
    let app = t.app();
    let p1 = my_project(&app, &t);
    let repo2 = t.0.join("repo2");
    fs::create_dir_all(&repo2).unwrap();
    let p2 = app.projects.add(&repo2, false).unwrap().project().id.clone();
    assert_ne!(p1, p2);
    let run = |id: &str, cwd: &std::path::Path| {
        let e = runindex::Entry { campaign: "multi".into(), session_id: SID.into(), run_id: id.into(), cwd: cwd.to_path_buf(), lead_session_id: None, provider: None };
        runindex::append(&t.0.join("data/runs.jsonl"), &e).unwrap();
    };
    run("20261106-0911", &t.cwd()); // run A, project P1
    run("20261107-0900", &repo2); // run B, later, project P2
    t.campaign("multi", "2026-11-01T00:00:00Z", json!([
        {"id": "20261106-0911.t1", "status": "blocked", "title": "from A"},
        {"id": "20261107-0900.t1", "status": "blocked", "title": "from B"},
        {"id": "t9", "status": "blocked", "title": "no run to tell"},
        {"id": "20250101-0000.t1", "status": "blocked", "title": "a run the index never saw"},
    ]));
    let inbox = app.inbox().unwrap();
    assert_eq!(item(&inbox, "task:multi.20261106-0911.t1")["project_id"], p1, "run A's task stays in P1");
    assert_eq!(item(&inbox, "task:multi.20261107-0900.t1")["project_id"], p2);
    assert_eq!(item(&inbox, "task:multi.t9")["project_id"], "p_unsorted", "runs in different projects: ownership cannot be established");
    assert_eq!(item(&inbox, "task:multi.20250101-0000.t1")["project_id"], "p_unsorted", "an unknown run is Unsorted");
    // And the projections agree.
    let in1: Vec<String> = app.project_state(&p1, None).unwrap()["inbox"]["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(in1, ["task:multi.20261106-0911.t1"]);
}

// A bare task id in a campaign whose every run is in one project belongs to that project.
#[test]
fn a_bare_task_id_follows_a_campaign_whose_runs_share_a_project() {
    let t = Tmp::new();
    let app = t.app();
    let p1 = my_project(&app, &t);
    for r in ["20261106-0911", "20261107-0900"] {
        let e = runindex::Entry { campaign: "one".into(), session_id: SID.into(), run_id: r.into(), cwd: t.cwd(), lead_session_id: None, provider: None };
        runindex::append(&t.0.join("data/runs.jsonl"), &e).unwrap();
    }
    t.campaign("one", "2026-11-01T00:00:00Z", json!([{"id": "t1", "status": "blocked", "title": "bare"}]));
    assert_eq!(item(&app.inbox().unwrap(), "task:one.t1")["project_id"], p1);
}

/// #107 review sweep: a decision log that cannot be read never hides a plan from the board: the plan shows as a
/// needs-you review card (only a decision actually read removes it).
#[test]
fn an_unreadable_decision_log_shows_the_plan_instead_of_hiding_it() {
    use crate::projects::contract::{SessionKind, SessionStatus};
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let app = t.app();
    ready(&t, &app);
    let pid = super::super::test_project(&t.0.join("data"), &t.home(), &t.cwd());
    let line = super::super::orchestrator::session_line(crate::projects::contract::fresh_id("s").unwrap(), &pid, SessionKind::Run, None, None, Some((RUN, CAMP)), "claude", 1, SessionStatus::Running);
    app.projects.append_session(&line).unwrap();
    app.inbox().unwrap();
    t.campaign_script(0);
    app.reject_plan(PLAN, "not now").unwrap();
    let has_plan = |b: &Value| b["campaigns"][0]["cards"].as_array().unwrap().iter().any(|c| c["key"] == format!("inbox:{PLAN}") && c["needs_you"] == true);
    assert!(!has_plan(&app.board(&pid)), "a decided plan is no card");
    let ledger = t.0.join("data/control/ledger.jsonl");
    fs::set_permissions(&ledger, fs::Permissions::from_mode(0o000)).unwrap();
    let b = app.board(&pid);
    fs::set_permissions(&ledger, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(has_plan(&b), "an unreadable decision log hid the plan: {b}");
}

/// #186 L1: an approve-resume runs the `claude` it resolved. Renamed over between that choice and the exec, the resume
/// is refused with `claude_changed`, the file never runs and the plan stays in the inbox. Unswapped, it resumes.
#[test]
fn an_approve_resume_whose_claude_is_swapped_before_the_exec_is_refused_and_the_plan_stays() {
    let t = Tmp::new();
    let mut app = t.app();
    let bin = crate::desktop::tests::pinned_fake_claude(&t.0.join("pinbin"), true);
    app.provider_dirs = Some(vec![bin.parent().unwrap().to_path_buf()]);
    let sha = ready(&t, &app);
    let e = app.approve_plan(PLAN, &sha).unwrap_err();
    assert_eq!(code_of(&e), "claude_changed", "{e}");
    assert!(!t.0.join("pinbin/ran").exists(), "the swapped file never ran");
    assert_eq!(states(&t, "approve"), ["requested", "failed"]);
    assert!(item_ids(&app).iter().any(|i| i == PLAN), "still in the inbox");

    let t = Tmp::new();
    let mut app = t.app();
    let bin = crate::desktop::tests::pinned_fake_claude(&t.0.join("pinbin"), false);
    app.provider_dirs = Some(vec![bin.parent().unwrap().to_path_buf()]);
    let sha = ready(&t, &app);
    app.approve_plan(PLAN, &sha).unwrap();
    app.sup.wait(&format!("run-{SID}"), std::time::Duration::from_secs(5)).unwrap();
    assert!(t.0.join("pinbin/ran").exists(), "an unchanged file is the one that resumes");
}

// ---- A workflow that returns an error result must not leave an idle session holding the project.

fn error_result(message: &str) -> Value {
    json!({"workflowName": "vajra-deliver", "status": "completed", "runId": "r1", "taskId": "t1", "error": null,
        "result": {"status": "error", "node": "input", "error": message, "artifacts": {}}})
}

/// A live run as `launch` leaves it: the run indexed and recorded, its session up, its entry in the run table.
fn live_classic(t: &Tmp, app: &App) -> String {
    t.run(app);
    t.live(app);
    let stream = format!("run-{SID}");
    lock(&app.runs).insert(stream.clone(), Run { session_id: SID.into(), run_id: RUN.into(), campaign: CAMP.into(), cwd: t.cwd(), nonces: Redactor::default() });
    stream
}

#[test]
fn a_workflow_error_result_ends_the_session_frees_the_project_and_shows_its_message() {
    let t = Tmp::new();
    let app = t.app();
    let stream = live_classic(&t, &app);
    assert_eq!(app.active_runs().unwrap()["count"], 1, "the idle session holds the project");
    let msg = "an ask of 10+ characters is required, e.g. /vajra add a --json flag to the export command";
    t.result("wf_e.json", &error_result(msg));
    // The next look at the runs ends the session, so nothing stays live and nothing holds the project.
    assert_eq!(app.active_runs().unwrap()["count"], 0, "the errored run no longer counts as live");
    app.sup.wait(&stream, std::time::Duration::from_secs(5)).unwrap();
    assert!(!app.sup.is_running(&stream).unwrap_or(false));
    let f = app.run_failures().unwrap();
    assert_eq!(f["runs"][0]["run_id"], RUN);
    assert_eq!(f["runs"][0]["message"], msg);
}

#[test]
fn a_running_or_waiting_workflow_is_not_ended_as_failed() {
    let t = Tmp::new();
    let app = t.app();
    let stream = live_classic(&t, &app);
    let mut running = error_result("not yet");
    running["status"] = json!("running");
    t.result("wf_r.json", &running);
    assert_eq!(app.active_runs().unwrap()["count"], 1, "a workflow still running is left alone");
    let ask = json!({"workflowName": "vajra-deliver", "status": "completed", "result": {"status": "need_input", "node": "understand", "question": "Which one?", "artifacts": {}}});
    t.result_at("wf_q.json", &ask, RUN, 90);
    assert_eq!(app.active_runs().unwrap()["count"], 1, "a question is not an error: the session stays up for it");
    assert!(app.sup.is_running(&stream).unwrap_or(false));
    assert!(app.run_failures().unwrap()["runs"].as_array().unwrap().is_empty());
}

#[test]
fn an_error_result_with_no_message_still_says_something() {
    let t = Tmp::new();
    let app = t.app();
    live_classic(&t, &app);
    t.result("wf_e.json", &error_result(""));
    app.active_runs().unwrap();
    let m = app.run_failures().unwrap()["runs"][0]["message"].as_str().unwrap().to_string();
    assert!(m.contains("no reason"), "{m}");
}

#[test]
fn an_error_result_in_another_sessions_folder_does_not_end_this_run() {
    let t = Tmp::new();
    let app = t.app();
    let stream = live_classic(&t, &app);
    // Same project, a different session id: its result is not this run's.
    let other = t.home().join(".claude/projects").join(project_slug(&t.cwd())).join("1b4e28ba-2fa1-41d2-883f-0016d3cca427/workflows");
    fs::create_dir_all(&other).unwrap();
    let p = other.join("wf_x.json");
    fs::write(&p, error_result("planted").to_string()).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(app.active_runs().unwrap()["count"], 1, "another session's error result ends nothing here");
    assert!(app.sup.is_running(&stream).unwrap_or(false));
    assert!(app.run_failures().unwrap()["runs"].as_array().unwrap().is_empty());
}

#[test]
fn an_error_result_older_than_the_runs_start_does_not_end_it() {
    // A resumed session shares its session id and folder with the run before it: that run's old result is not this one's.
    let t = Tmp::new();
    let app = t.app();
    let stream = live_classic(&t, &app);
    let p = t.wf_dir().join("wf_old.json");
    fs::write(&p, error_result("from an earlier run").to_string()).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(start_of(RUN) as u64 - 600)).unwrap();
    assert_eq!(app.active_runs().unwrap()["count"], 1);
    assert!(app.sup.is_running(&stream).unwrap_or(false));
    assert!(app.run_failures().unwrap()["runs"].as_array().unwrap().is_empty());
}

#[test]
fn the_failure_reason_is_capped_and_stripped_of_control_and_invisible_characters() {
    let t = Tmp::new();
    let app = t.app();
    live_classic(&t, &app);
    let evil = format!("bad\u{1b}[31m ask\u{202e}\u{200b}\u{feff}\u{2028}\u{e0041}\u{7}\u{85}end {}", "z".repeat(900));
    t.result("wf_e.json", &error_result(&evil));
    app.active_runs().unwrap();
    let m = app.run_failures().unwrap()["runs"][0]["message"].as_str().unwrap().to_string();
    assert!(m.chars().count() <= 500, "capped, got {}", m.chars().count());
    assert!(m.starts_with("bad"), "{m:?}");
    for c in ['\u{1b}', '\u{202e}', '\u{200b}', '\u{feff}', '\u{2028}', '\u{e0041}', '\u{7}', '\u{85}'] {
        assert!(!m.contains(c), "{c:?} must not survive: {m:?}");
    }
}

#[test]
fn the_failure_record_is_written_once_so_a_later_reason_does_not_replace_it() {
    let t = Tmp::new();
    let app = t.app();
    live_classic(&t, &app);
    app.write_run_failure(RUN, "the first reason");
    app.write_run_failure(RUN, "a second, different reason");
    assert_eq!(app.read_run_failure(RUN).as_deref(), Some("the first reason"));
}

#[test]
fn a_forged_index_line_cannot_move_a_failure_onto_another_campaign() {
    let t = Tmp::new();
    let app = t.app();
    live_classic(&t, &app);
    t.result("wf_e.json", &error_result("this run's own reason"));
    app.active_runs().unwrap();
    // A worker appends index lines pairing this failed run id with another campaign (and one for a run with no record).
    let forged = |run: &str, camp: &str| runindex::Entry { campaign: camp.into(), session_id: SID.into(), run_id: run.into(), cwd: t.cwd(), lead_session_id: None, provider: None };
    runindex::append(&t.0.join("data/runs.jsonl"), &forged(RUN, "deliver-victim")).unwrap();
    runindex::append(&t.0.join("data/runs.jsonl"), &forged(RUN, "deliver-victim-2")).unwrap();
    runindex::append(&t.0.join("data/runs.jsonl"), &forged("20261106-0912", "deliver-victim")).unwrap();
    let rows = app.run_failures().unwrap()["runs"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 1, "one row per run id, and none for a run with no guarded record: {rows:?}");
    assert_eq!(rows[0]["run_id"], RUN);
    assert_eq!(rows[0]["campaign"], CAMP, "the campaign is the guarded record's, not the index line's");
}

#[test]
fn failure_detection_waits_for_a_launch_in_flight_so_a_resume_is_never_hit() {
    // A resume installs its session under the launch lock. While it holds the lock no reaper may snapshot or kill, so an
    // older failure check cannot end the freshly resumed process that took over the same session stream.
    let t = Tmp::new();
    let app = t.app();
    let stream = live_classic(&t, &app);
    t.result("wf_e.json", &error_result("an old failure"));
    {
        let _launch = app.launching.lock().unwrap();
        assert_eq!(app.active_runs().unwrap()["count"], 1, "nothing is ended while a launch holds the lock");
        assert!(app.sup.is_running(&stream).unwrap_or(false));
        assert!(app.run_failures().unwrap()["runs"].as_array().unwrap().is_empty(), "and no failure is recorded");
    }
    assert_eq!(app.active_runs().unwrap()["count"], 0, "once the launch is done the errored run is ended");
    assert_eq!(app.run_failures().unwrap()["runs"][0]["message"], "an old failure");
}

#[test]
fn only_the_current_attempts_failure_is_listed_whatever_the_engine() {
    // A resume keeps the campaign and gets a fresh run id. The failure of an earlier attempt is not listed once a later
    // attempt exists, and a later attempt's own failure is. Nothing here depends on the run being resumable.
    let t = Tmp::new();
    let app = t.app();
    live_classic(&t, &app);
    t.result("wf_e.json", &error_result("first reason"));
    app.active_runs().unwrap();
    assert_eq!(app.run_failures().unwrap()["runs"][0]["message"], "first reason", "its only attempt: listed");
    // A resumed attempt of the same campaign, running or succeeded: the earlier failure is no longer current.
    let later = "20261106-1000";
    t.another_run(&app, later, true);
    assert!(app.run_failures().unwrap()["runs"].as_array().unwrap().is_empty(), "an earlier attempt's failure is hidden once a later attempt exists");
    // The later attempt fails with its own reason: that one is listed, alone.
    app.write_run_failure(later, "second reason");
    let rows = app.run_failures().unwrap()["runs"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0]["run_id"].as_str(), rows[0]["message"].as_str()), (Some(later), Some("second reason")));
}

#[test]
fn a_failure_is_listed_for_a_run_with_no_resume_target() {
    // The Run view used to take the current attempt from the resume targets, which leave out an engine that cannot
    // resume (a Codex run) and a folder that is gone. The list needs neither.
    let t = Tmp::new();
    let app = t.app();
    live_classic(&t, &app);
    app.write_run_failure(RUN, "too short");
    fs::remove_dir_all(t.cwd()).unwrap(); // the run's folder is gone
    let rows = app.run_failures().unwrap()["runs"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0]["campaign"].as_str(), rows[0]["message"].as_str()), (Some(CAMP), Some("too short")));
}
