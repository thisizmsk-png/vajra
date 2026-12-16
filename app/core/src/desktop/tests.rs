use super::*;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

/// A temp dir holding `home/` and `data/`; removed on drop.
struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Self {
        Self::under(&std::env::temp_dir())
    }
    /// A home outside the system temp dir, for a plain Codex Lead: its profile may write the temp dir, and the gate
    /// refuses a write on a folder that holds the Vajra state folder (bhishma #303 M1). A real home is never inside it.
    fn outside_temp() -> Self {
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let tmp = Path::new("/tmp");
        let base = if real(tmp).starts_with(real(&std::env::temp_dir())) { Path::new(env!("CARGO_MANIFEST_DIR")).join("target") } else { tmp.to_path_buf() };
        Self::under(&base)
    }
    fn under(base: &Path) -> Self {
        let d = base.join(format!("vajra-main-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("home/.claude/vajra/campaigns")).unwrap();
        // FG-02c: a run starts only in a project's folder; `repo` is this test's project.
        test_project(&d.join("data"), &d.join("home"), &d.join("repo"));
        Self(d)
    }
    fn home(&self) -> PathBuf {
        self.0.join("home")
    }
    fn app(&self) -> App {
        let mut app = App::open(&self.0.join("data"), &self.home()).unwrap();
        // Provider CLIs are looked for in a temp dir holding fakes, never on the machine's real PATH.
        app.provider_dirs = Some(vec![self.fake_clis(&["claude", "codex"])]);
        app
    }
    /// A dir holding fake provider CLIs (version and a signed-in status); only the named ones exist.
    fn fake_clis(&self, names: &[&str]) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let d = self.0.join(format!("fakebin-{}", names.join("-")));
        fs::create_dir_all(&d).unwrap();
        for n in names {
            let body = "#!/bin/sh\ncase \"$1\" in --version) echo '2.0.1 (fake)';; auth) echo '{\"loggedIn\": true}';; login) echo 'Logged in';; esac\n";
            fs::write(d.join(n), body).unwrap();
            fs::set_permissions(d.join(n), fs::Permissions::from_mode(0o755)).unwrap();
        }
        d
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn code(v: &Value) -> &str {
    v["error"].as_str().unwrap_or("")
}

#[test]
fn crew_tails_worker_transcripts_into_streams_and_inspect() {
    // Review #8: the C5 tailer feeds per-worker streams and the Lead's inspect.
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let sub = t.home().join(".claude/projects").join(project_slug(&cwd)).join(sid).join("subagents");
    fs::create_dir_all(&sub).unwrap();
    let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/transcripts/session/subagents");
    for f in ["agent-aa870dd40540481f0.jsonl", "agent-aa870dd40540481f0.meta.json"] {
        fs::copy(fx.join(f), sub.join(f)).unwrap();
    }
    let stream = format!("run-{sid}");
    app.sup
        .spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() })
        .unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    app.crew("c", "20261105-1230").unwrap();
    let w = app.bus.tail("w-aa870dd40540481f0", 0, MAX_PAGE);
    assert!(w.lines.iter().any(|l| l.text.contains("step1")), "worker stream has transcript lines");
    let i = lock(&app.control).inspect_worker(Actor::Lead, "aa870dd40540481f0", 50).unwrap();
    let lines = i["lines"].as_array().unwrap();
    assert!(!lines.is_empty() && lines.iter().all(|l| l["untrusted"] == true), "{i}");
    assert_eq!(i["cwd"], "/repo");
    // A second crew call reads only new bytes: no duplicate lines.
    let n = app.bus.tail("w-aa870dd40540481f0", 0, MAX_PAGE).lines.len();
    app.crew("c", "20261105-1230").unwrap();
    assert_eq!(app.bus.tail("w-aa870dd40540481f0", 0, MAX_PAGE).lines.len(), n);
    app.sup.kill(&stream).unwrap();
}

#[test]
fn pages_are_capped_at_64_kib() {
    assert_eq!(MAX_PAGE, 64 * 1024);
}

/// A live classic run in `repo`, as `launch` leaves it: a session, a run entry and its recorded project.
fn live_run(t: &Tmp, app: &App, sid: &str, run_id: &str, argv: &[&str]) -> String {
    let stream = format!("run-{sid}");
    app.sup
        .spawn(&stream, SpawnSpec { argv: argv.iter().map(|a| a.to_string()).collect(), cwd: t.0.join("repo"), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() })
        .unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: run_id.into(), campaign: "c".into(), cwd: t.0.join("repo"), nonces: Redactor::default() });
    app.record_run(run_id, &t.0.join("repo"), sid, "c", true, 1).unwrap();
    stream
}

#[test]
fn a_live_run_can_be_stopped_and_then_stops_holding_its_project() {
    // The owner's G2 block: a live run held the project, the Runs list showed nothing, and there was no way to stop it.
    let t = Tmp::new();
    let app = t.app();
    let stream = live_run(&t, &app, "0f8fad5b-d9cb-469f-a165-70867728950e", "20261116-1840", &["sleep", "30"]);
    // ADR-15 D5a: the live run never holds its project; another start there passes the caps.
    app.within_caps(1).expect("a live run does not hold its project");
    assert_eq!(app.active_runs().unwrap()["count"], 1);
    let r = app.stop_run("20261116-1840").unwrap();
    assert_eq!(r["stopped"], 1);
    app.sup.wait(&stream, Duration::from_secs(5)).unwrap();
    assert_eq!(app.active_runs().unwrap()["count"], 0, "a stopped run is no longer active");
    app.within_caps(1).expect("and nothing is counted after it stopped");
}

#[test]
fn stop_returns_only_once_a_run_that_ignores_hangup_is_really_gone() {
    // A silent run that ignores SIGHUP is only ended by the forced kill after the grace; Stop must not report success
    // while the run is still live, with no extra wait from the caller (a silent exit emits no changed event).
    let t = Tmp::new();
    let app = t.app();
    live_run(&t, &app, "2c4a7e11-9f3b-4d5a-8b6c-1a2b3c4d5e6f", "20261116-1900", &["sh", "-c", "trap '' HUP; sleep 30"]);
    assert_eq!(app.active_runs().unwrap()["count"], 1);
    assert_eq!(app.stop_run("20261116-1900").unwrap()["stopped"], 1);
    assert_eq!(app.active_runs().unwrap()["count"], 0, "the stopped run is already gone when Stop returns");
}

#[test]
fn a_run_that_exited_holds_nothing_and_cannot_be_stopped() {
    // A crash or a quit leaves a stale record, not a hold: only a live session counts, and Stop refuses a dead run.
    let t = Tmp::new();
    let app = t.app();
    let stream = live_run(&t, &app, "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "20261116-1818", &["true"]);
    app.sup.wait(&stream, Duration::from_secs(5)).unwrap();
    assert_eq!(app.active_runs().unwrap()["count"], 0);
    let cwd = t.0.join("repo").to_string_lossy().to_string();
    let input = RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: None };
    assert_ne!(app.start_run(input, &cwd).err().map(|e| code(&e).to_string()).as_deref(), Some("run_held"), "a dead run is not counted");
    assert_eq!(app.stop_run("20261116-1818").unwrap_err()["error"], "not_found");
}

#[test]
fn stop_run_refuses_an_empty_malformed_or_unknown_run_id() {
    // An empty run id (a run still at its first phase has none in the overview) or any other string never reaches a process.
    let t = Tmp::new();
    let app = t.app();
    live_run(&t, &app, "0f8fad5b-d9cb-469f-a165-70867728950e", "20261116-1840", &["sleep", "30"]);
    for bad in ["", "x", "../../etc", "20261116-18400", "2026111-1840"] {
        assert_eq!(app.stop_run(bad).unwrap_err()["error"], "invalid_args", "{bad:?}");
    }
    assert_eq!(app.stop_run("20250101-0000").unwrap_err()["error"], "not_found", "a well-formed id that is not live");
    assert_eq!(app.active_runs().unwrap()["count"], 1, "nothing was stopped");
    app.stop_run("20261116-1840").unwrap();
}

/// Three session ids and run ids for the runs of one project (ADR-15 D5a tests).
const PSIDS: [&str; 3] = ["3d6f0a1e-5b7c-4e8d-9f01-2a3b4c5d6e7f", "4e7a1b2f-6c8d-4f9e-a012-3b4c5d6e7f80", "5f8b2c30-7d9e-4a0f-b123-4c5d6e7f8091"];
const PRUNS: [&str; 3] = ["20261201-0900", "20261201-0901", "20261201-0902"];

/// Launch run `i` of `PRUNS` in the test's own project folder, as `start_run` does after it picked the run id.
fn launch_in_repo(t: &Tmp, app: &App, i: usize) -> Res {
    let long = |_: &str| -> Result<Vec<String>, Value> { Ok(vec!["sleep".into(), "30".into()]) };
    app.launch_kind(PSIDS[i], PRUNS[i], &format!("deliver-{}", PRUNS[i]), &t.0.join("repo"), long, false, true, Engine::Claude, 2)
}

fn running(app: &App, i: usize) -> bool {
    app.sup.is_running(&format!("run-{}", PSIDS[i])).unwrap_or(false)
}

/// ADR-15 D5a (owner, 1 Dec 2026): two, then three runs start at once in ONE project; each has its own control
/// session and nonce, all are pinned to the same project, and none is held by the others.
#[test]
fn two_and_three_runs_in_one_project_start_and_run_at_once() {
    let t = Tmp::new();
    let app = t.app();
    launch_in_repo(&t, &app, 0).unwrap();
    launch_in_repo(&t, &app, 1).expect("a second run in the same project starts");
    assert_eq!(app.active_run_count(), 2);
    launch_in_repo(&t, &app, 2).expect("and a third");
    assert_eq!(app.active_run_count(), 3);
    assert!((0..3).all(|i| running(&app, i)), "all three run");
    {
        let svc = lock(&app.control);
        let nonces: std::collections::HashSet<String> = PSIDS.iter().map(|s| svc.nonce(s).expect("its own session").to_string()).collect();
        assert_eq!(nonces.len(), 3, "each run has its own steering nonce");
    }
    let projects: Vec<Option<String>> = PRUNS.iter().map(|r| app.pinned_project(r)).collect();
    assert!(projects[0].is_some() && projects.iter().all(|p| *p == projects[0]), "all pinned to the one project: {projects:?}");
    let listed = app.active_runs().unwrap();
    let mut ids: Vec<&str> = listed["runs"].as_array().unwrap().iter().map(|r| r["run_id"].as_str().unwrap()).collect();
    ids.sort();
    assert_eq!(ids, PRUNS.to_vec(), "the Runs list shows every live run of the project: {listed}");
    assert!(listed["runs"].as_array().unwrap().iter().all(|r| r["project"].as_str() == projects[0].as_deref()));
    // A past run's crew view never retargets the control service.
    let before = lock(&app.control).nonce(PSIDS[0]).map(str::to_string);
    let _ = app.crew("c-old", "20261101-0000");
    assert_eq!(lock(&app.control).nonce(PSIDS[0]).map(str::to_string), before);
    for sid in PSIDS {
        app.sup.kill(&format!("run-{sid}")).unwrap();
    }
}

/// ADR-15 D5a: stopping one run of a project leaves its sibling runs running, with their control sessions intact.
#[test]
fn stopping_one_run_of_a_project_leaves_the_others_untouched() {
    let t = Tmp::new();
    let app = t.app();
    for i in 0..3 {
        launch_in_repo(&t, &app, i).unwrap();
    }
    let nonce = |i: usize| lock(&app.control).nonce(PSIDS[i]).map(str::to_string);
    let (n0, n2) = (nonce(0), nonce(2));
    assert_eq!(app.stop_run(PRUNS[1]).unwrap()["stopped"], 1, "exactly the one run's session");
    assert!(!running(&app, 1));
    assert!(running(&app, 0) && running(&app, 2), "its siblings run on");
    app.reap_runs();
    assert!(!lock(&app.control).has_session(PSIDS[1]), "the stopped run's control session ended");
    assert_eq!((nonce(0), nonce(2)), (n0, n2), "the others keep their sessions and nonces");
    assert_eq!(app.active_run_count(), 2);
    // The stopped run can no longer be stopped; the others still can, one by one.
    assert_eq!(app.stop_run(PRUNS[1]).unwrap_err()["error"], "not_found");
    app.stop_run(PRUNS[0]).unwrap();
    assert!(running(&app, 2), "the last one still runs");
    app.stop_run(PRUNS[2]).unwrap();
    assert_eq!(app.active_run_count(), 0);
}

/// ADR-15 D5a: no two runs of one project share a path. Run ids picked in the same minute are distinct, and every path
/// a run writes is keyed by its run id: its branches (`vajra/<run>/`), campaign (`deliver-<run>`), guarded lead record,
/// core run folder and Run lead folder, and hash-chained run log. None is inside another run's.
#[test]
fn runs_of_one_project_never_share_a_worktree_branch_log_or_lead_folder() {
    let t = Tmp::new();
    let app = t.app();
    // Three starts in the same minute get three run ids (the id names every branch and the default campaign).
    let now = 1_796_115_600; // 2026-12-01 09:00 UTC
    let ids: Vec<String> = (0..3).map(|_| app.fresh_run_id(now).unwrap().1).collect();
    let unique: std::collections::HashSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), 3, "{ids:?}");
    for i in 0..3 {
        launch_in_repo(&t, &app, i).unwrap();
    }
    let data = t.0.join("data");
    let mut paths: Vec<(String, PathBuf)> = Vec::new();
    for r in PRUNS {
        let lead = data.join("control/lead").join(r);
        assert!(lead.is_dir(), "each run has its guarded record: {}", lead.display());
        paths.push((format!("branches of {r}"), PathBuf::from(format!("vajra/{r}/"))));
        paths.push((format!("campaign of {r}"), PathBuf::from(format!("deliver-{r}"))));
        paths.push((format!("record of {r}"), lead));
        paths.push((format!("run log of {r}"), app.run_log_dir(r).unwrap()));
        paths.push((format!("core run of {r}"), data.join("runs").join(r)));
        paths.push((format!("lead folder of {r}"), super::run_lead::lead_dir(&data, r)));
    }
    // Pairwise: no path of one run equals, or sits inside, a path of another run (same kind or not).
    for (i, (a, pa)) in paths.iter().enumerate() {
        for (b, pb) in &paths[i + 1..] {
            let (ra, rb) = (&a[a.len() - 13..], &b[b.len() - 13..]);
            if ra == rb {
                continue;
            }
            assert!(!pa.starts_with(pb) && !pb.starts_with(pa), "{a} ({}) and {b} ({}) collide", pa.display(), pb.display());
        }
    }
    // The run log is its own per run: opening one never touches another's folder.
    for r in PRUNS {
        let log = app.run_log(r).unwrap();
        drop(log);
    }
    let logs: Vec<PathBuf> = fs::read_dir(data.join("runlog")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(logs.len(), 3, "one log folder per run: {logs:?}");
    for sid in PSIDS {
        app.sup.kill(&format!("run-{sid}")).unwrap();
    }
}

/// ADR-15 D5a with PRs 300 and 308: the project's Director-General lists every live run of its project, can read each
/// run's Run lead, and sees no run of another project. After one run stops, it lists the rest.
#[test]
fn the_director_general_lists_and_reads_every_live_run_of_its_project() {
    use crate::control::service::ControlError;
    let t = Tmp::new();
    let app = t.app();
    for i in 0..3 {
        launch_in_repo(&t, &app, i).unwrap();
    }
    let other = repos(&t, &["elsewhere"]);
    app.launch_kind(SIDS[0], RUNS[0], "c-else", &other[0], sleeper, false, true, Engine::Claude, 1).unwrap();
    let p = app.pinned_project(PRUNS[0]).unwrap();
    let q = app.pinned_project(RUNS[0]).unwrap();
    assert_ne!(p, q);
    let listed = |app: &App, proj: &str| -> Vec<String> {
        let out = lock(&app.control).call_tool_for_project(proj, 1, "list_workers", &json!({})).unwrap();
        out["runs"].as_array().unwrap().iter().map(|r| r["run_id"].as_str().unwrap().to_string()).collect()
    };
    {
        let mut svc = lock(&app.control);
        svc.set_generation(&p, 1).unwrap();
        svc.set_generation(&q, 1).unwrap();
    }
    assert_eq!(listed(&app, &p), PRUNS.to_vec(), "every live run of the project, in order");
    assert_eq!(listed(&app, &q), vec![RUNS[0].to_string()], "another project's Director-General sees only its own");
    {
        let mut svc = lock(&app.control);
        for r in PRUNS {
            let got = svc.call_tool_for_project(&p, 1, "inspect_run_lead", &json!({"run_id": r})).unwrap();
            assert_eq!(got["run_id"], r, "it reads this run's Run lead: {got}");
        }
        assert!(matches!(svc.call_tool_for_project(&q, 1, "inspect_run_lead", &json!({"run_id": PRUNS[1]})), Err(ControlError::RunNotCurrent)));
        // One run by id.
        let one = svc.call_tool_for_project(&p, 1, "list_workers", &json!({"run_id": PRUNS[2]})).unwrap();
        assert_eq!(one["runs"].as_array().unwrap().len(), 1, "{one}");
    }
    app.stop_run(PRUNS[1]).unwrap();
    app.reap_runs();
    assert_eq!(listed(&app, &p), vec![PRUNS[0].to_string(), PRUNS[2].to_string()], "the stopped run drops out, the rest stay");
    for s in [PSIDS[0], PSIDS[2], SIDS[0]] {
        app.sup.kill(&format!("run-{s}")).unwrap();
    }
}


#[test]
fn project_slug_matches_claude_code() {
    assert_eq!(project_slug(Path::new("/Users/a/my.repo")), "-Users-a-my-repo");
}

// Nothing runs at rest: a bare wake returns at once with no payload (the UI is not told anything moved), and a wake
// mixed with lines still reports just the lines.
#[test]
fn a_bare_wake_returns_at_once_with_nothing_to_tell() {
    let t = Tmp::new();
    let app = t.app();
    let sub = app.bus.subscribe();
    app.bus.wake();
    let t0 = std::time::Instant::now();
    assert!(collect_changes(&sub, Duration::from_secs(5)).is_none());
    assert!(t0.elapsed() < Duration::from_secs(1), "a wake must not wait out the timeout");
    app.bus.wake();
    app.bus.push("s1", "a").unwrap();
    let p = collect_changes(&sub, Duration::from_secs(1)).unwrap();
    assert_eq!(p["streams"], json!(["s1"]));
}

// Given no live run, Then the loop waits on the bus with only the hour-long backstop; while a run is live and for
// AFTER_RUN after it ends, it looks every second and does its housekeeping.
#[test]
fn the_loop_is_at_rest_with_no_live_run_and_busy_while_and_just_after_one() {
    let t0 = std::time::Instant::now();
    let mut p = Pace::new(t0);
    let rest = t0 + AFTER_RUN;
    assert_eq!(p.next(false, rest), (false, IDLE_WAIT));
    assert_eq!(p.next(true, rest + Duration::from_secs(5)), (true, LIVE_WAIT));
    assert_eq!(p.next(false, rest + Duration::from_secs(6)), (true, LIVE_WAIT), "a run that just ended is still reaped");
    assert_eq!(p.next(false, rest + Duration::from_secs(5) + AFTER_RUN), (false, IDLE_WAIT));
    // At rest the loop wakes on its own only for a housekeeping tick, minutes apart, never on a per-second timer.
    assert!(IDLE_WAIT >= Duration::from_secs(60) && IDLE_WAIT <= Duration::from_secs(10 * 60));
}

#[test]
fn a_fresh_pace_does_housekeeping_on_its_first_turn_with_no_run_live() {
    // Launch: finished workers left from the last session are closed without waiting for a run to start.
    let t0 = std::time::Instant::now();
    let mut p = Pace::new(t0);
    assert_eq!(p.next(false, t0), (true, LIVE_WAIT));
    assert_eq!(p.next(false, t0 + AFTER_RUN - Duration::from_secs(1)), (true, LIVE_WAIT));
    assert_eq!(p.next(false, t0 + AFTER_RUN), (false, IDLE_WAIT), "then it rests");
}

#[test]
fn changes_coalesce_into_one_payload() {
    let t = Tmp::new();
    let app = t.app();
    let sub = app.bus.subscribe();
    assert!(collect_changes(&sub, Duration::from_millis(20)).is_none());
    app.bus.push("s1", "a").unwrap();
    app.bus.push("s2", "b").unwrap();
    app.bus.push("s1", "c").unwrap();
    let p = collect_changes(&sub, Duration::from_secs(1)).unwrap();
    assert_eq!(p["streams"], json!(["s1", "s2"]));
    assert_eq!(p["snapshot_needed"], json!(false));
    assert!(sub.is_empty());
}

#[test]
fn tail_and_read_spill_return_json_pages() {
    let t = Tmp::new();
    let app = t.app();
    app.bus.push("s", "one").unwrap();
    app.bus.push("s", "two").unwrap();
    let v = app.tail("s", 0, 1 << 20).unwrap();
    assert_eq!(v["head_seq"], json!(2));
    assert_eq!(v["lines"][1]["text"], json!("two"));
    assert_eq!(code(&app.tail("../x", 0, 10).unwrap_err()), "invalid_args");
    let p = app.read_spill("s", 0, 1024).unwrap();
    assert!(p["lines"].as_array().unwrap().is_empty());
    assert_eq!(code(&app.read_spill("a/b", 0, 10).unwrap_err()), "invalid_args");
}

#[test]
fn start_run_rejects_bad_input_before_creating_a_session() {
    let t = Tmp::new();
    let app = t.app();
    let input = |ask: &str| RunInput {
        ask: ask.into(),
        max_rounds: 2,
        base: "main".into(),
        max_in_flight: 4,
        campaign: None,
        provider: None,
    };
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    assert_eq!(code(&app.start_run(input("   "), &cwd).unwrap_err()), "invalid_args");
    assert_eq!(code(&app.start_run(input("do it"), "relative/dir").unwrap_err()), "invalid_args");
    assert!(!t.0.join("data/control/sessions").exists() || fs::read_dir(t.0.join("data/control/sessions")).unwrap().next().is_none());
    assert_eq!(app.active_runs().unwrap(), json!({"count": 0, "runs": []}));
}

#[test]
fn resume_run_validates_ids() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    let e = app.resume_run("bad id;rm", "deliver-x", &cwd, None).unwrap_err();
    assert_eq!(code(&e), "invalid_args");
    let e = app.resume_run("0f8fad5b-d9cb-469f-a165-70867728950e", "../x", &cwd, None).unwrap_err();
    assert_eq!(code(&e), "invalid_args");
}

#[test]
fn control_commands_act_as_the_human_and_fail_closed_without_a_session() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(code(&app.control_message("w1", "hi").unwrap_err()), "control_disabled");
    assert_eq!(code(&app.control_stop("w1", None).unwrap_err()), "control_disabled");
    assert_eq!(code(&app.confirm_stop("a000").unwrap_err()), "action_not_found");
    let l = app.ledger().unwrap();
    assert!(l["records"].is_array());
}

#[test]
fn take_over_on_an_unknown_stream_errors() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(code(&app.take_over("run-none", true).unwrap_err()), "session_error");
}

#[test]
fn campaigns_and_crew_read_through_the_allowlist() {
    let t = Tmp::new();
    let camp = t.home().join(".claude/vajra/campaigns/deliver-20261105-1810");
    fs::create_dir_all(&camp).unwrap();
    fs::write(
        camp.join("tasks.json"),
        serde_json::to_vec(&json!({"campaign": "deliver-20261105-1810", "schema": "vajra.tasks/v1",
            "tasks": [{"id": "t1", "owner_agent": "bhima", "status": "in_progress"}]}))
        .unwrap(),
    )
    .unwrap();
    let app = t.app();
    let c = with_badges(&app, false);
    assert!(c["campaigns"].as_array().unwrap().iter().any(|x| x["slug"] == "deliver-20261105-1810"));
    let tree = app.crew("deliver-20261105-1810", "20261105-1810").unwrap();
    assert!(tree["kind"].is_string());
    let s = tree.to_string();
    assert!(s.contains("in_progress"), "{s}");
    assert_eq!(code(&app.task("deliver-20261105-1810", "t9").unwrap_err()), "task_not_found");
}

#[test]
fn workers_are_discovered_from_the_session_subagents_dir() {
    let t = Tmp::new();
    let repo = t.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let sid = "11111111-2222-4333-8444-555555555555";
    let sub = t.home().join(".claude/projects").join(project_slug(&repo)).join(sid).join("subagents");
    fs::create_dir_all(sub.join("workflows/wf_1")).unwrap();
    fs::write(sub.join("agent-a1.meta.json"), r#"{"agentType":"bhima","description":"top"}"#).unwrap();
    fs::write(sub.join("workflows/wf_1/agent-a2.meta.json"), r#"{"agentType":"vajra:arjuna","description":"d"}"#).unwrap();
    fs::write(
        sub.join("workflows/wf_1/journal.jsonl"),
        "{\"type\":\"started\",\"agentId\":\"a2\",\"label\":\"task.t1.r1\",\"phase\":\"Execute\"}\n{\"type\":\"result\",\"agentId\":\"a2\"}\n",
    )
    .unwrap();
    let app = t.app();
    let run = Run { session_id: sid.into(), run_id: "20261105-1810".into(), campaign: "c".into(), cwd: repo, nonces: Redactor::default() };
    let ws = app.discover_workers(&run).unwrap();
    assert_eq!(ws.len(), 2);
    let a2 = ws.iter().find(|w| w.agent_id == "a2").unwrap();
    assert_eq!(a2.label, "task.t1.r1");
    assert_eq!(a2.status, Status::Done);
    assert_eq!(ws.iter().find(|w| w.agent_id == "a1").unwrap().status, Status::Unknown);
}

#[test]
fn missing_claude_dir_is_a_first_launch_not_an_error() {
    let t = Tmp::new();
    fs::remove_dir_all(t.home().join(".claude")).unwrap();
    let app = t.app();
    *lock(&app.test_check_rows) = None;
    assert!(app.list_campaigns().is_ok());
    let pre = app.preflight().unwrap();
    assert_eq!(pre["start_enabled"], false, "nothing is installed, so Start stays off");
    assert!(t.home().join(".claude").is_dir());
}

#[test]
fn a_dangling_claude_link_stays_an_error() {
    let t = Tmp::new();
    fs::remove_dir_all(t.home().join(".claude")).unwrap();
    std::os::unix::fs::symlink(t.home().join("nowhere"), t.home().join(".claude")).unwrap();
    let app = t.app();
    assert_eq!(code(&app.preflight().unwrap_err()), "claude_dir_missing");
    assert!(!t.home().join("nowhere").exists());
}

fn rss_kb() -> u64 {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

/// Perf probe, run by hand: `cargo test --release --bin vajra-desktop
/// synthetic_streams_memory -- --ignored --nocapture`. 10 streams x
/// 200 lines/s through the bus with one subscriber draining it the way
/// the `changed` emitter does. Fails if RSS growth passes the
/// NFR-PERF-2 budget (15 MB per stream).
#[test]
#[ignore]
fn synthetic_streams_memory() {
    let t = Tmp::new();
    let app = t.app();
    let sub = app.bus.subscribe();
    let before = rss_kb();
    let p = bus::synthetic::Producer::start(app.bus.clone(), 10, 200, 120);
    let end = std::time::Instant::now() + Duration::from_secs(30);
    let mut payloads = 0;
    while std::time::Instant::now() < end {
        if collect_changes(&sub, Duration::from_millis(200)).is_some() {
            payloads += 1;
        }
    }
    let after = rss_kb();
    let pushed = p.stop();
    let st = app.bus.stats();
    println!(
        "synthetic: pushed={pushed} payloads={payloads} rss_before_kb={before} rss_after_kb={after} delta_kb={} ring_bytes={} spill_bytes={}",
        after.saturating_sub(before),
        st.ring_bytes,
        st.spill_bytes
    );
    assert!(after.saturating_sub(before) <= 10 * 15 * 1024);
}

#[test]
fn node_json_is_recursive() {
    let leaf = Node {
        id: "w".into(),
        kind: tree::NodeKind::Worker,
        title: "Bhima".into(),
        engine_id: Some("bhima".into()),
        status: Status::Done,
        overlays: vec!["stopped"],
        provider: None,
        controls: None,
        diff: None,
        tokens: None,
        children: vec![],
    };
    let root = Node { id: "r".into(), kind: tree::NodeKind::Run, title: "Run".into(), engine_id: None, status: Status::InProgress, overlays: vec![], provider: None, controls: None, diff: None, tokens: None, children: vec![leaf] };
    let v = node_json(&root, &|_| None);
    assert_eq!(v["kind"], "run");
    assert_eq!(v["children"][0]["kind"], "worker");
    assert_eq!(v["children"][0]["overlays"], json!(["stopped"]));
    assert_eq!(v["children"][0]["provider"], Value::Null, "a worker that has not reported a model has no provider tag");
    assert!(v["children"][0].get("controls").is_none() && v["children"][0].get("diff").is_none(), "left out, not null");
}

#[test]
fn a_core_node_carries_its_controls_and_its_own_diff() {
    let leaf = Node {
        id: "core:r1.t1.r1".into(), kind: tree::NodeKind::Round, title: "round 1".into(), engine_id: None, status: Status::InProgress, overlays: vec![], provider: None,
        controls: Some(json!({"message": {"enabled": false}})), diff: Some(json!({"added": 2})), tokens: None, children: vec![],
    };
    let v = node_json(&leaf, &|_| Some(json!({"added": 99})));
    assert_eq!((v["controls"]["message"]["enabled"].as_bool(), v["diff"]["added"].as_u64()), (Some(false), Some(2)));
}

#[test]
fn a_node_carries_the_provider_the_worker_reported() {
    use crate::providers::effective::ProviderTag;
    let tag = ProviderTag::new("openrouter", "vendor/model-a", "gateway", None);
    let leaf = Node { id: "w".into(), kind: tree::NodeKind::Worker, title: "Bhima".into(), engine_id: Some("bhima".into()), status: Status::Done, overlays: vec![], provider: Some(tag), controls: None, diff: None, tokens: None, children: vec![] };
    assert_eq!(node_json(&leaf, &|_| None)["provider"], json!({"account": "openrouter", "label": "OpenRouter", "family": "vendor", "model": "vendor/model-a", "model_name": null, "billing": "gateway", "requested": null, "error": null}));
}

#[test]
fn a_spawn_failure_rolls_the_control_session_back() {
    // B4: start_session ran, then the PTY spawn failed; no session may stay live.
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    let argv = vec!["/nonexistent/vajra-no-such-binary".to_string()];
    let e = app.launch(sid, "20261105-1230", "c", Path::new(&cwd), |_| Ok(argv.clone()), false).unwrap_err();
    assert_eq!(code(&e), "spawn_failed");
    assert!(lock(&app.control).nonce(sid).is_none(), "the control session ended with the failed spawn");
    assert_eq!(app.active_run_count(), 0);
}

// Given the loop at rest (waiting on the bus with the minutes-long housekeeping backstop), When a run starts that prints nothing, Then
// the loop wakes at once and sees it live.
#[test]
fn a_run_start_wakes_a_loop_at_rest() {
    let t = Tmp::new();
    let app = t.app();
    let sub = app.bus.subscribe();
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    app.launch(sid, "20261105-1230", "c", Path::new(&cwd), |_| Ok(vec!["sleep".into(), "2".into()]), false).unwrap();
    let t0 = std::time::Instant::now();
    let _ = collect_changes(&sub, IDLE_WAIT);
    assert!(t0.elapsed() < Duration::from_secs(1), "the run's wake reaches the loop without waiting out the backstop");
    // A pace long past launch (at rest) turns busy as soon as the run is live.
    let mut pace = Pace::new(t0 - AFTER_RUN);
    assert_eq!(pace.next(false, t0), (false, IDLE_WAIT));
    assert_eq!(pace.next(app.active_run_count() > 0, std::time::Instant::now()), (true, LIVE_WAIT));
    app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5)).unwrap();
}

#[test]
fn an_exited_run_ends_its_control_session() {
    // B4: once the run's PTY exits, steering must not target its workers.
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    app.launch(sid, "20261105-1230", "c", Path::new(&cwd), |_| Ok(vec!["true".into()]), false).unwrap();
    assert!(lock(&app.control).nonce(sid).is_some());
    app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5)).unwrap();
    app.reap_runs();
    assert!(lock(&app.control).nonce(sid).is_none(), "end_session ran for the exited run");
    assert_eq!(app.active_run_count(), 0);
    assert_eq!(app.active_runs().unwrap()["count"], 0);
    // The finished run is still known, so its crew view keeps its workers.
    assert!(app.run_by_id("c", "20261105-1230").is_some(), "an exited run stays viewable");
}

#[test]
fn worker_transcripts_redact_the_rotated_nonce() {
    // B4 / thermo non-blocking: a transcript tailed before a resume must
    // redact the nonce the resume rotated to, not only the old one.
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let sub = t.home().join(".claude/projects").join(project_slug(&cwd)).join(sid).join("subagents");
    fs::create_dir_all(&sub).unwrap();
    let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/transcripts/session/subagents");
    fs::copy(fx.join("agent-aa870dd40540481f0.meta.json"), sub.join("agent-aa870dd40540481f0.meta.json")).unwrap();
    let first = fs::read_to_string(fx.join("agent-aa870dd40540481f0.jsonl")).unwrap();
    let first_line = first.lines().next().unwrap().to_string();
    fs::write(sub.join("agent-aa870dd40540481f0.jsonl"), format!("{first_line}\n")).unwrap();
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    app.crew("c", "20261105-1230").unwrap();
    lock(&app.control).resume_session(sid).unwrap();
    let rotated = lock(&app.control).nonce(sid).unwrap().to_string();
    // The worker now echoes the rotated nonce.
    let echo = first_line.replace("Run these Bash commands", &format!("steer {rotated} then run these Bash commands"));
    assert_ne!(echo, first_line);
    let mut f = fs::OpenOptions::new().append(true).open(sub.join("agent-aa870dd40540481f0.jsonl")).unwrap();
    std::io::Write::write_all(&mut f, format!("{echo}\n").as_bytes()).unwrap();
    app.crew("c", "20261105-1230").unwrap();
    let w = app.bus.tail("w-aa870dd40540481f0", 0, MAX_PAGE);
    assert!(w.lines.iter().any(|l| l.text.contains("[redacted]")), "{:?}", w.lines);
    assert!(w.lines.iter().all(|l| !l.text.contains(&rotated)), "rotated nonce leaked");
    app.sup.kill(&stream).unwrap();
}

/// The fixture worker's first transcript line under `cwd`'s project dir for `sid`.
fn seed_worker(t: &Tmp, cwd: &Path, sid: &str) -> (PathBuf, String) {
    let sub = t.home().join(".claude/projects").join(project_slug(cwd)).join(sid).join("subagents");
    fs::create_dir_all(&sub).unwrap();
    let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/transcripts/session/subagents");
    fs::copy(fx.join("agent-aa870dd40540481f0.meta.json"), sub.join("agent-aa870dd40540481f0.meta.json")).unwrap();
    let first = fs::read_to_string(fx.join("agent-aa870dd40540481f0.jsonl")).unwrap().lines().next().unwrap().to_string();
    let path = sub.join("agent-aa870dd40540481f0.jsonl");
    fs::write(&path, format!("{first}\n")).unwrap();
    (path, first)
}

fn append_echo(path: &Path, first: &str, nonce: &str) {
    let echo = first.replace("Run these Bash commands", &format!("steer {nonce} then run these Bash commands"));
    assert_ne!(echo, first);
    let mut f = fs::OpenOptions::new().append(true).open(path).unwrap();
    std::io::Write::write_all(&mut f, format!("{echo}\n").as_bytes()).unwrap();
}

#[test]
fn transcripts_stay_redacted_after_the_run_exits() {
    // Code-review R1: once the control session ends, a finished run's crew view
    // must still redact the nonce that run was launched with.
    let t = Tmp::new();
    let app = t.app();
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let (path, first) = seed_worker(&t, &cwd, sid);
    app.launch(sid, "20261105-1230", "c", &cwd, |_| Ok(vec!["true".into()]), false).unwrap();
    let nonce = lock(&app.control).nonce(sid).unwrap().to_string();
    app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5)).unwrap();
    app.reap_runs();
    assert!(lock(&app.control).nonce(sid).is_none());
    append_echo(&path, &first, &nonce);
    app.crew("c", "20261105-1230").unwrap();
    let w = app.bus.tail("w-aa870dd40540481f0", 0, MAX_PAGE);
    assert!(w.lines.iter().all(|l| !l.text.contains(&nonce)), "nonce leaked after the session ended");
    assert!(w.lines.iter().any(|l| l.text.contains("[redacted]")));
}

#[test]
fn a_reap_during_a_resume_keeps_the_new_session() {
    // Code-review R3: a UI poll that reaps between start_session and spawn must
    // not end the session the resume just took.
    let t = Tmp::new();
    let app = t.app();
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    app.launch(sid, "20261105-1230", "c", Path::new(&cwd), |_| Ok(vec!["true".into()]), false).unwrap();
    app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5)).unwrap();
    app.launch(sid, "20261105-1230", "c", Path::new(&cwd), |_| {
        app.reap_runs();
        Ok(vec!["sleep".into(), "5".into()])
    }, true).unwrap();
    assert!(lock(&app.control).nonce(sid).is_some(), "the resumed run is still steerable");
    app.sup.kill(&format!("run-{sid}")).unwrap();
}

#[test]
fn a_resumed_pty_redacts_the_launch_nonce_too() {
    // Optional: claude --resume replays the first prompt, which holds the old nonce.
    let t = Tmp::new();
    let app = t.app();
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    app.launch(sid, "20261105-1230", "c", Path::new(&cwd), |_| Ok(vec!["true".into()]), false).unwrap();
    let old = lock(&app.control).nonce(sid).unwrap().to_string();
    app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5)).unwrap();
    let echo = format!("printf 'replay {old}\\n'");
    app.launch(sid, "20261105-1230", "c", Path::new(&cwd), |_| Ok(vec!["/bin/sh".into(), "-c".into(), echo.clone()]), true).unwrap();
    app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5)).unwrap();
    let l = app.bus.tail(&format!("run-{sid}"), 0, MAX_PAGE);
    assert!(l.lines.iter().any(|x| x.text.contains("replay")), "{:?}", l.lines);
    assert!(l.lines.iter().all(|x| !x.text.contains(&old)), "old nonce shown on resume");
}

#[test]
fn start_run_resolves_a_branch_to_a_sha_through_git() {
    let t = Tmp::new();
    let app = t.app();
    let git = |a: &[&str]| {
        let o = std::process::Command::new("/usr/bin/git")
            .args(["-c", "user.email=t@t", "-c", "user.name=t"]).args(a).current_dir(&t.0).output().unwrap();
        assert!(o.status.success(), "{a:?}");
        String::from_utf8(o.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "base"]);
    let sha = git(&["rev-parse", "HEAD"]);
    assert_eq!(app.resolve_base(&t.0, "main").unwrap(), sha);
    assert_eq!(app.resolve_base(&t.0, &sha).unwrap(), sha);
    for bad in ["nope", "main..x", "-x"] {
        assert_eq!(code(&app.resolve_base(&t.0, bad).unwrap_err()), "invalid_args", "{bad}");
    }
}

#[test]
fn oversized_worker_meta_and_journal_are_skipped_not_loaded() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let sub = t.home().join(".claude/projects").join(project_slug(&cwd)).join(sid).join("subagents");
    fs::create_dir_all(&sub).unwrap();
    let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/transcripts/session/subagents");
    for f in ["agent-aa870dd40540481f0.jsonl", "agent-aa870dd40540481f0.meta.json"] {
        fs::copy(fx.join(f), sub.join(f)).unwrap();
    }
    // A journal over the cap with a VALID entry for the worker at its start: if it were read, the worker would take
    // the journal's label. It must be skipped by its size alone, so the label stays the meta file's.
    let journal = sub.join("journal.jsonl");
    fs::write(&journal, "{\"type\":\"started\",\"agentId\":\"aa870dd40540481f0\",\"label\":\"journal.only.label\",\"phase\":\"Execute\"}\n").unwrap();
    fs::OpenOptions::new().write(true).open(&journal).unwrap().set_len(9 * 1024 * 1024).unwrap();
    // A second worker whose meta file is over the cap is skipped.
    let big = sub.join("agent-bb870dd40540481f0.meta.json");
    fs::File::create(&big).unwrap().set_len(1024 * 1024).unwrap();
    let stream = format!("run-{sid}");
    app.sup
        .spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() })
        .unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    let run = lock(&app.runs).get(&stream).map(|r| (r.session_id.clone(), r.run_id.clone(), r.campaign.clone(), r.cwd.clone())).unwrap();
    let r = Run { session_id: run.0, run_id: run.1, campaign: run.2, cwd: run.3, nonces: Redactor::default() };
    let workers = app.discover_workers(&r).unwrap();
    let ids: Vec<&str> = workers.iter().map(|w| w.agent_id.as_str()).collect();
    assert_eq!(ids, vec!["aa870dd40540481f0"], "the normal worker is found; the oversized meta is skipped: {ids:?}");
    assert_ne!(workers[0].label, "journal.only.label", "an over-limit journal is not loaded");
    app.sup.kill(&stream).unwrap();
}

#[test]
fn two_runs_in_one_minute_get_distinct_ids_and_views_never_cross() {
    let t = Tmp::new();
    let app = t.app();
    let mk = |sid: &str, rid: &str, camp: &str| Run { session_id: sid.into(), run_id: rid.into(), campaign: camp.into(), cwd: t.0.clone(), nonces: Redactor::default() };
    let a = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let b = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    // Same minute, different campaigns (for example a resume and a fresh run): the lookup keys on both.
    lock(&app.runs).insert(format!("run-{a}"), mk(a, "20261105-1230", "deliver-old"));
    lock(&app.runs).insert(format!("run-{b}"), mk(b, "20261105-1230", "deliver-new"));
    for _ in 0..20 {
        assert_eq!(app.run_by_id("deliver-old", "20261105-1230").unwrap().1.session_id, a);
        assert_eq!(app.run_by_id("deliver-new", "20261105-1230").unwrap().1.session_id, b);
    }
    assert!(app.run_by_id("deliver-other", "20261105-1230").is_none());
    // A fresh run in a minute that is taken moves to the next free minute.
    let now = 1_793_881_859; // 2026-11-05 12:30:59 UTC
    assert_eq!(ids::run_id_at(now), "20261105-1230");
    let (t2, id2) = app.fresh_run_id(now).unwrap();
    assert_eq!(id2, "20261105-1231");
    assert_eq!(t2, now + 60);
    lock(&app.runs).insert("run-x".into(), mk("2b4e28ba-2fa1-41d2-883f-0016d3cca427", "20261105-1231", "deliver-20261105-1231"));
    assert_eq!(app.fresh_run_id(now).unwrap().1, "20261105-1232");
}

#[test]
fn inspect_returns_the_newest_output_once_more_than_16_kib_is_retained() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let sub = t.home().join(".claude/projects").join(project_slug(&cwd)).join(sid).join("subagents");
    fs::create_dir_all(&sub).unwrap();
    let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/transcripts/session/subagents");
    for f in ["agent-aa870dd40540481f0.jsonl", "agent-aa870dd40540481f0.meta.json"] {
        fs::copy(fx.join(f), sub.join(f)).unwrap();
    }
    let stream = format!("run-{sid}");
    app.sup
        .spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() })
        .unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    app.crew("c", "20261105-1230").unwrap();
    // 40 KiB of older output, then a unique final line: the oldest 16 KiB must not be what the Lead sees.
    for i in 0..400 {
        app.bus.push("w-aa870dd40540481f0", &format!("older line {i:04} {}", "x".repeat(90))).unwrap();
    }
    app.bus.push("w-aa870dd40540481f0", "FINAL-UNIQUE-QUESTION: which branch?").unwrap();
    app.crew("c", "20261105-1230").unwrap();
    let i = lock(&app.control).inspect_worker(Actor::Lead, "aa870dd40540481f0", 50).unwrap();
    let lines: Vec<&str> = i["lines"].as_array().unwrap().iter().filter_map(|l| l["text"].as_str()).collect();
    assert!(lines.iter().any(|l| l.contains("FINAL-UNIQUE-QUESTION")), "the newest line is returned: {lines:?}");
    assert!(!lines.iter().any(|l| l.contains("older line 0000")), "and not the oldest retained output");
    app.sup.kill(&stream).unwrap();
}

/// Plan #217 L2: run ids are predictable minutes, so an agent can make a future run's campaign folder first. Whatever
/// form it takes (a folder with planted files, a link to another folder, a dangling link, a plain file, a case
/// variant, or the outside-guard `-og` name), that id is never issued: the run moves to the next minute and the
/// planted entry is left as it was. The start checks again just before the launch, for one that appears after the pick.
#[test]
fn a_campaign_folder_made_before_a_run_never_becomes_that_runs() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    let app = t.app();
    let camps = t.home().join(".claude/vajra/campaigns");
    fs::create_dir_all(&camps).unwrap();
    let elsewhere = t.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let base = 1_793_881_800; // 2026-11-05 12:30:00 UTC
    type Plant = Box<dyn Fn(&Path)>;
    let cases: Vec<(&str, &str, Plant)> = vec![
        ("a folder with planted files", "", Box::new(|p: &Path| {
            fs::create_dir_all(p.join("checkpoints")).unwrap();
            fs::write(p.join("campaign.json"), "{}").unwrap();
            fs::write(p.join("state.sig"), "x").unwrap();
        })),
        ("a link to another folder", "", Box::new({ let e = elsewhere.clone(); move |p: &Path| symlink(&e, p).unwrap() })),
        ("a dangling link", "", Box::new(|p: &Path| symlink("/nonexistent/vajra-217", p).unwrap())),
        ("a plain file", "", Box::new(|p: &Path| fs::write(p, "x").unwrap())),
        ("the -og name", "-og", Box::new(|p: &Path| fs::create_dir_all(p).unwrap())),
    ];
    for (i, (what, suffix, plant)) in cases.iter().enumerate() {
        let now = base + 600 * i as u64;
        let taken = ids::run_id_at(now);
        let planted = camps.join(format!("deliver-{taken}{suffix}"));
        plant(&planted);
        let (t2, id) = app.fresh_run_id(now).unwrap();
        assert_ne!(id, taken, "{what}: the planted id is never issued");
        assert_eq!((t2, id.as_str()), (now + 60, ids::run_id_at(now + 60).as_str()), "{what}: the next minute");
        assert!(planted.symlink_metadata().is_ok(), "{what}: left as it was");
    }
    // A case variant names the same entry on this disk (case-insensitive), so it holds the id too.
    let now = base + 6000;
    let taken = ids::run_id_at(now);
    fs::create_dir_all(camps.join(format!("DELIVER-{taken}"))).unwrap();
    if camps.join(format!("deliver-{taken}")).symlink_metadata().is_ok() {
        assert_ne!(app.fresh_run_id(now).unwrap().1, taken, "a case variant holds the id");
    }
    // One that appears after the pick: the start refuses the id rather than launch into it.
    let now = base + 7200;
    let (t3, id) = app.fresh_run_id(now).unwrap();
    fs::create_dir_all(camps.join(format!("deliver-{id}"))).unwrap();
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    git_in(&cwd, &["init", "-q"]);
    let input = RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: None };
    let e = app.start_run_as(input, cwd.to_str().unwrap(), Some((t3, id.clone()))).unwrap_err();
    assert_eq!(code(&e), "run_id_taken", "{e}");
    assert!(lock(&app.runs).values().all(|r| r.run_id != id), "nothing launched under it");
}

/// The finding asked about (plan #217 follow-up, read-only): the Claude launch argv rebuilds its run id from a minute,
/// not from the id string. `start_run_as` passes it the minute `fresh_run_id` picked (one tuple with the id), never
/// the clock. So when the pick skips to a later minute (a taken one), or the clock rolls over between the pick and the
/// launch, the argv still carries the picked id, which is the id the core records and names its campaign after. This
/// builds the argv exactly as `start_run_as` does and fails if the two ever differ.
#[test]
fn the_claude_launch_argv_carries_the_run_id_the_core_picked() {
    let t = Tmp::new();
    let app = t.app();
    let camps = t.home().join(".claude/vajra/campaigns");
    fs::create_dir_all(&camps).unwrap();
    let now = 1_793_881_859; // 2026-11-05 12:30:59 UTC: one second before the minute rolls over
    fs::create_dir_all(camps.join(format!("deliver-{}", ids::run_id_at(now)))).unwrap();
    let (minute, run_id) = app.fresh_run_id(now).unwrap();
    assert_eq!(run_id, "20261105-1231", "the pick skipped the taken minute");
    let campaign = format!("deliver-{run_id}");
    let input = RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: None };
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    let argv = argv::build_run_argv_at(&input, &"a".repeat(32), minute, sid).unwrap();
    assert_eq!(argv[..3], ["claude", "--session-id", sid]);
    let json: Value = serde_json::from_str(argv.last().unwrap().strip_prefix("/vajra-deliver ").unwrap()).unwrap();
    assert_eq!(json["run_id"], run_id.as_str(), "the argv's run id is the picked one, not the clock's");
    assert_eq!(format!("deliver-{}", json["run_id"].as_str().unwrap()), campaign, "and names the same campaign");
    assert!(json.get("campaign").is_none(), "a fresh run lets the workflow name it deliver-<run_id>");
}

#[test]
fn two_resumes_of_one_campaign_get_distinct_run_ids() {
    // Review P1: a resume reused one identity, so its task ids and branches collided with the previous resume's.
    let t = Tmp::new();
    let app = t.app();
    let a = app.fresh_run_id(1_794_000_000).unwrap().1;
    // The first resume's run entry is replaced by the second; the issued set still remembers it.
    lock(&app.runs).clear();
    let b = app.fresh_run_id(1_794_000_000).unwrap().1;
    assert_ne!(a, b);
    assert!(ids::valid_run_id(&a) && ids::valid_run_id(&b));
}

#[test]
fn a_reap_in_progress_blocks_a_launch_until_it_finishes() {
    // Review P1: the launching guard used to drop before `reap_locked`, so a launch could install its session while an
    // earlier reap was still about to end "the old one". Hold the control lock so the reap stalls inside `reap_locked`,
    // and check the launch guard is still taken.
    let t = Tmp::new();
    let app = t.app();
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    app.launch(sid, "20261105-1230", "c", Path::new(&cwd), |_| Ok(vec!["true".into()]), false).unwrap();
    app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5)).unwrap();
    let held = lock(&app.control);
    std::thread::scope(|sc| {
        let reaper = sc.spawn(|| app.reap_runs());
        let mut blocked = false;
        for _ in 0..200 {
            if matches!(app.launching.try_lock(), Err(std::sync::TryLockError::WouldBlock)) {
                blocked = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(blocked, "the reap released the launch guard before it finished");
        drop(held);
        reaper.join().unwrap();
    });
    assert!(app.launching.try_lock().is_ok(), "the guard is released once the reap is done");
}

#[test]
fn the_core_refreshes_workers_and_transcripts_without_a_crew_view() {
    // Review P2: discovery and tailing used to run only when the UI asked for the crew tree, so a run nobody was
    // looking at had no steerable workers and stale inspect output.
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let (path, first) = seed_worker(&t, &cwd, sid);
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    assert!(lock(&app.control).inspect_worker(Actor::Lead, "aa870dd40540481f0", 50).is_err(), "unknown before any refresh");
    app.refresh_workers();
    assert!(lock(&app.control).inspect_worker(Actor::Lead, "aa870dd40540481f0", 50).is_ok(), "discovered without crew()");
    // New transcript output shows up on the next refresh, still without crew().
    let echo = first.replace("Run these Bash commands", "FRESH-MARKER then run these Bash commands");
    let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
    std::io::Write::write_all(&mut f, format!("{echo}\n").as_bytes()).unwrap();
    app.refresh_workers();
    let i = lock(&app.control).inspect_worker(Actor::Lead, "aa870dd40540481f0", 50).unwrap();
    assert!(i.to_string().contains("FRESH-MARKER"), "{i}");
    app.sup.kill(&stream).unwrap();
}

/// #300 review: a run started on Codex has no Claude session file under the app-made id. Its Run lead thread is
/// reported unavailable: the crew tree names no stream (the pane says so instead of waiting), inspect_run_lead says
/// `thread: unavailable` with no lines, and nothing is tailed, even when a file sits at the Claude path.
#[test]
fn a_codex_runs_run_lead_thread_is_reported_unavailable_not_empty() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let (_, first) = seed_worker(&t, &cwd, sid);
    let lead = t.home().join(".claude/projects").join(project_slug(&cwd)).join(format!("{sid}.jsonl"));
    fs::write(&lead, format!("{}\n", first.replace("Run these Bash commands", "LEAD-MARKER run these Bash commands"))).unwrap();
    app.record_run_provider("20261105-1230", Engine::Codex).unwrap();
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    app.refresh_workers();
    let i = lock(&app.control).inspect_run_lead(Actor::Lead, "20261105-1230", 50).unwrap();
    assert_eq!(i["thread"], "unavailable", "{i}");
    assert!(i["lines"].as_array().unwrap().is_empty() && !i.to_string().contains("LEAD-MARKER"), "{i}");
    assert!(app.bus.tail(&format!("rl-{sid}"), 0, MAX_PAGE).lines.is_empty());
    let tree = app.crew("c", "20261105-1230").unwrap();
    assert!(tree.get("lead_stream").is_none(), "{tree}");
    // The same run recorded on Claude is read as before.
    app.record_run_provider("20261105-1230", Engine::Claude).unwrap();
    app.refresh_workers();
    let i = lock(&app.control).inspect_run_lead(Actor::Lead, "20261105-1230", 50).unwrap();
    assert!(i.get("thread").is_none() && i.to_string().contains("LEAD-MARKER"), "{i}");
    assert_eq!(app.crew("c", "20261105-1230").unwrap()["lead_stream"], format!("rl-{sid}"));
    app.sup.kill(&stream).unwrap();
}

#[test]
fn the_core_tails_a_runs_own_run_lead_redacted_and_apart_from_its_workers() {
    // Part 2: the Director-General reads each run's Run lead. Its transcript (the main session's, beside `subagents`)
    // is tailed into `rl-<session_id>`, with the run's nonces and its control nonce redacted, and no worker lookup
    // ever finds it.
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let (_, first) = seed_worker(&t, &cwd, sid);
    let lead = t.home().join(".claude/projects").join(project_slug(&cwd)).join(format!("{sid}.jsonl"));
    fs::write(&lead, format!("{}\n", first.replace("Run these Bash commands", "LEAD-MARKER run these Bash commands"))).unwrap();
    let launch = "ab".repeat(16);
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    let mut nonces = Redactor::default();
    nonces.add(Some(&launch));
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    let control = lock(&app.control).nonce(sid).unwrap().to_string();
    append_echo(&lead, &first, &format!("{launch} {control}"));
    app.refresh_workers();
    let i = lock(&app.control).inspect_run_lead(Actor::Lead, "20261105-1230", 50).unwrap();
    let text = i.to_string();
    assert!(text.contains("LEAD-MARKER"), "{i}");
    assert!(text.contains("steer"), "the echo line is there: {i}");
    assert!(!text.contains(&launch) && !text.contains(&control), "{i}");
    let rl = app.bus.tail(&format!("rl-{sid}"), 0, MAX_PAGE);
    assert!(rl.lines.iter().any(|l| l.text.contains("LEAD-MARKER")));
    assert!(rl.lines.iter().all(|l| !l.text.contains(&launch) && !l.text.contains(&control)));
    // The stream carries only new bytes on the next refresh.
    let n = rl.lines.len();
    app.refresh_workers();
    assert_eq!(app.bus.tail(&format!("rl-{sid}"), 0, MAX_PAGE).lines.len(), n);
    // The lead is not a worker: not in the workers map, the worktree lookup, or the Lead's inspect.
    assert!(app.crew_worktree(sid).is_err() && app.crew_worktree(&format!("rl-{sid}")).is_err());
    assert!(lock(&app.control).inspect_worker(Actor::Lead, sid, 10).is_err());
    // The crew tree names the stream, so the UI never builds it.
    let tree = app.crew("c", "20261105-1230").unwrap();
    assert_eq!(tree["lead_stream"], format!("rl-{sid}"), "{tree}");
    app.sup.kill(&stream).unwrap();
}

/// bhishma on #300, L2: after an app restart the run's own redactor is empty, and the session's control nonce comes back
/// from its nonce file only. A resume then rotates it; the rotated-out nonce is still in the Run lead's transcript (its
/// slash command and every workflow input before the resume), so it stays redacted in the rl- stream and in the
/// Director-General's view of the Run lead.
#[test]
fn a_run_lead_keeps_its_pre_resume_nonce_redacted_after_a_restart() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let (_, first) = seed_worker(&t, &cwd, sid);
    let lead = t.home().join(".claude/projects").join(project_slug(&cwd)).join(format!("{sid}.jsonl"));
    fs::write(&lead, format!("{}\n", first.replace("Run these Bash commands", "LEAD-MARKER run these Bash commands"))).unwrap();
    // The app restarted: the session comes back from its nonce file, and nothing else remembers that nonce.
    let old = lock(&app.control).start_session(sid, "20261105-1230").unwrap().to_string();
    let new = lock(&app.control).resume_session(sid).unwrap().to_string();
    assert_ne!(old, new);
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    append_echo(&lead, &first, &format!("{old} {new}"));
    app.refresh_workers();
    let text = lock(&app.control).inspect_run_lead(Actor::Lead, "20261105-1230", 50).unwrap().to_string();
    assert!(text.contains("LEAD-MARKER"), "{text}");
    assert!(!text.contains(&old) && !text.contains(&new), "{text}");
    let rl = app.bus.tail(&format!("rl-{sid}"), 0, MAX_PAGE);
    assert!(rl.lines.iter().any(|l| l.text.contains("LEAD-MARKER")));
    assert!(rl.lines.iter().all(|l| !l.text.contains(&old) && !l.text.contains(&new)), "{:?}", rl.lines);
    app.sup.kill(&stream).unwrap();
}

/// bhishma on #300, L3: a Run lead's tool results can carry an environment dump. Credential fields and key-shaped
/// strings are cut from its rl- lines and from the Director-General's view; a commit id and a session id stay.
#[test]
fn a_run_lead_line_has_its_keys_and_credential_fields_scrubbed() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let (_, first) = seed_worker(&t, &cwd, sid);
    let lead = t.home().join(".claude/projects").join(project_slug(&cwd)).join(format!("{sid}.jsonl"));
    fs::write(&lead, format!("{}\n", first.replace("Run these Bash commands", "LEAD-MARKER run these Bash commands"))).unwrap();
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    let commit = "0123456789abcdef0123456789abcdef01234567";
    append_echo(&lead, &first, &format!("OPENAI_API_KEY=sk-FAKEkey0123456789 password: hunter2xyz commit {commit} session {sid}"));
    app.refresh_workers();
    let text = lock(&app.control).inspect_run_lead(Actor::Lead, "20261105-1230", 50).unwrap().to_string();
    assert!(text.contains("LEAD-MARKER") && text.contains("<redacted>"), "{text}");
    assert!(!text.contains("sk-FAKEkey0123456789") && !text.contains("hunter2xyz"), "{text}");
    assert!(text.contains(commit) && text.contains(sid), "ids stay readable: {text}");
    let rl = app.bus.tail(&format!("rl-{sid}"), 0, MAX_PAGE);
    assert!(rl.lines.iter().any(|l| l.text.contains("<redacted>")), "{:?}", rl.lines);
    assert!(rl.lines.iter().all(|l| !l.text.contains("sk-FAKEkey0123456789") && !l.text.contains("hunter2xyz")), "{:?}", rl.lines);
    app.sup.kill(&stream).unwrap();
}

/// bhishma on #300, L6: a Run lead's tailer is dropped once its run ends, after a last read, and a later crew view of
/// the ended run neither re-opens the file nor repeats its lines on the stream.
#[test]
fn an_ended_runs_run_lead_tailer_is_dropped_after_a_last_read() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let (_, first) = seed_worker(&t, &cwd, sid);
    let lead = t.home().join(".claude/projects").join(project_slug(&cwd)).join(format!("{sid}.jsonl"));
    fs::write(&lead, format!("{}\n", first.replace("Run these Bash commands", "LEAD-MARKER run these Bash commands"))).unwrap();
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    app.refresh_workers();
    assert!(lock(&app.lead_transcripts).contains_key(sid));
    // Two capped reads consume padding without finding a newline or emitting a line.
    let padding = " ".repeat(2 * crate::crew::tailer::READ_CAP as usize);
    let mut file = fs::OpenOptions::new().append(true).open(&lead).unwrap();
    std::io::Write::write_all(&mut file, format!("{padding}\n").as_bytes()).unwrap();
    append_echo(&lead, &first, "LAST-WORDS");
    app.sup.kill(&stream).unwrap();
    app.sup.wait(&stream, Duration::from_secs(5)).unwrap();
    app.reap_runs();
    assert!(lock(&app.lead_transcripts).contains_key(sid), "the first read still has a backlog");
    app.reap_runs();
    assert!(lock(&app.lead_transcripts).contains_key(sid), "the second read still has a backlog");
    app.reap_runs();
    assert!(!lock(&app.lead_transcripts).contains_key(sid), "the ended run's tailer is dropped");
    let rl = format!("rl-{sid}");
    let count = |m: &str| app.bus.tail(&rl, 0, MAX_PAGE).lines.iter().filter(|l| l.text.contains(m)).count();
    assert_eq!(count("LAST-WORDS"), 1, "the last read caught the final line");
    let before = count("LEAD-MARKER");
    assert!(before >= 1);
    assert_eq!(app.crew("c", "20261105-1230").unwrap()["lead_stream"], rl);
    assert!(!lock(&app.lead_transcripts).contains_key(sid), "a crew view does not re-open it");
    assert_eq!(count("LEAD-MARKER"), before, "nothing is repeated");
}

/// PR 340 review: a run ends, the reaper drops its Run lead tailer, then the run is resumed under the same session id
/// and stream. The new tailer starts where the dropped one stopped: no old line is pushed again, and new ones arrive.
#[test]
fn a_resumed_run_after_its_tailer_was_dropped_repeats_no_run_lead_line() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let (_, first) = seed_worker(&t, &cwd, sid);
    let lead = t.home().join(".claude/projects").join(project_slug(&cwd)).join(format!("{sid}.jsonl"));
    fs::write(&lead, format!("{}\n", first.replace("Run these Bash commands", "LEAD-MARKER run these Bash commands"))).unwrap();
    let stream = format!("run-{sid}");
    let spawn = || app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    spawn();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    app.refresh_workers();
    app.sup.kill(&stream).unwrap();
    app.sup.wait(&stream, Duration::from_secs(5)).unwrap();
    app.reap_runs();
    assert!(!lock(&app.lead_transcripts).contains_key(sid));
    // The resume: the same session id, back under the same run stream.
    spawn();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1300".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1300").unwrap();
    append_echo(&lead, &first, "AFTER-RESUME");
    app.refresh_workers();
    let rl = format!("rl-{sid}");
    let count = |m: &str| app.bus.tail(&rl, 0, MAX_PAGE).lines.iter().filter(|l| l.text.contains(m)).count();
    assert_eq!(count("AFTER-RESUME"), 1, "the resumed run's new line arrives once");
    // The marker line is also the start of the echo line, so count the seed line alone: it must still be there once.
    let seed = app.bus.tail(&rl, 0, MAX_PAGE).lines.iter().filter(|l| l.text.contains("LEAD-MARKER")).count();
    assert_eq!(seed, 1, "the old thread is not pushed again");
    app.sup.kill(&stream).unwrap();
}

/// bhishma on #300, L1: a Run lead transcript replaced by a symlink is never followed, even to a file the general
/// allowlist permits (the app data folder holds every session's nonce file). Nothing from it reaches the rl- stream or
/// the Director-General's view.
#[test]
fn a_run_lead_transcript_that_is_a_symlink_into_app_data_is_refused() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let (_, _) = seed_worker(&t, &cwd, sid);
    // A secret-looking file under the app data folder, which the general allowlist permits.
    let secret = app.data.join("control").join("planted-secret.txt");
    fs::create_dir_all(secret.parent().unwrap()).unwrap();
    fs::write(&secret, "SECRET-TOKEN-0123456789abcdef\n").unwrap();
    let lead = t.home().join(".claude/projects").join(project_slug(&cwd)).join(format!("{sid}.jsonl"));
    let _ = fs::remove_file(&lead);
    std::os::unix::fs::symlink(&secret, &lead).unwrap();
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    app.refresh_workers();
    let rl = app.bus.tail(&format!("rl-{sid}"), 0, MAX_PAGE);
    assert!(rl.lines.iter().all(|l| !l.text.contains("SECRET-TOKEN")), "{:?}", rl.lines);
    let i = lock(&app.control).inspect_run_lead(Actor::Lead, "20261105-1230", 50).unwrap();
    assert!(!i.to_string().contains("SECRET-TOKEN"), "{i}");
    // The narrow open refuses it directly too; a symlink to a projects-subtree file is refused the same way.
    let allow = app.allow().unwrap();
    assert!(allow.open_transcript(&lead).is_err());
    let other = t.home().join(".claude/projects").join(project_slug(&cwd)).join("other.jsonl");
    fs::write(&other, "{}\n").unwrap();
    let link2 = t.home().join(".claude/projects").join(project_slug(&cwd)).join("link2.jsonl");
    std::os::unix::fs::symlink(&other, &link2).unwrap();
    assert!(allow.open_transcript(&link2).is_err());
    assert!(allow.open_transcript(&other).is_ok(), "a plain transcript still opens");
    app.sup.kill(&stream).unwrap();
}

#[test]
fn task_metadata_is_derived_from_the_journal_label_and_resolves_task_calls() {
    // Review P2: every discovered worker used to publish task_id/round = None, so `t1` never resolved.
    assert_eq!(task_meta("20261105-1810", "task.t1.r2"), (Some("20261105-1810.t1".into()), Some(2)));
    assert_eq!(task_meta("20261105-1810", "verify.r1"), (None, None));
    assert_eq!(task_meta("20261105-1810", "kb.search"), (None, None));
    assert_eq!(task_meta("20261105-1810", "task."), (None, None));
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let sub = t.home().join(".claude/projects").join(project_slug(&cwd)).join(sid).join("subagents");
    fs::create_dir_all(sub.join("workflows/wf_1")).unwrap();
    fs::write(sub.join("workflows/wf_1/agent-a2.meta.json"), r#"{"agentType":"vajra:arjuna","description":"d"}"#).unwrap();
    fs::write(sub.join("workflows/wf_1/journal.jsonl"), "{\"type\":\"started\",\"agentId\":\"a2\",\"label\":\"task.t1.r2\",\"phase\":\"Execute\"}\n").unwrap();
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1810".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1810").unwrap();
    app.refresh_workers();
    let i = lock(&app.control).inspect_worker(Actor::Lead, "t1", 10).unwrap();
    assert_eq!(i["task_id"], "20261105-1810.t1", "{i}");
    assert_eq!(i["round"], 2, "{i}");
    app.sup.kill(&stream).unwrap();
}

// ---- verify_campaign (AC-1.2.1, AC-1.2.2) ------------------------------------------------------------------------

/// Plant a stand-in `vajra-campaign.sh` under the temp home; it records its argv and exits `code`.
fn fake_campaign_script(t: &Tmp, code: i32, stderr: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let log = t.0.join("argv.log");
    let sh = dir.join("vajra-campaign.sh");
    fs::write(
        &sh,
        format!("#!/bin/bash\necho \"$@\" >> '{log}'\necho '{stderr}' >&2\nexit {code}\n", log = log.display()),
    )
    .unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    log
}

#[test]
fn verify_campaign_exit_0_is_ok_and_runs_verify_with_the_slug() {
    let t = Tmp::new();
    let log = fake_campaign_script(&t, 0, "");
    let v = t.app().verify_campaign("my-camp").unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["slug"], "my-camp");
    assert_eq!(fs::read_to_string(log).unwrap().trim(), "verify my-camp");
}

#[test]
fn verify_campaign_exit_3_is_blocked_with_the_restore_command_for_the_latest_checkpoint() {
    let t = Tmp::new();
    fake_campaign_script(&t, 3, "signature INVALID");
    let ck = t.home().join(".claude/vajra/campaigns/my-camp/checkpoints");
    fs::create_dir_all(&ck).unwrap();
    for n in ["0001.json", "0002.json", "0010.json"] {
        fs::write(ck.join(n), "{}").unwrap();
    }
    let v = t.app().verify_campaign("my-camp").unwrap();
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["restore"], "vajra-campaign.sh resume my-camp --from-checkpoint 10", "{v}");
}

#[test]
fn verify_campaign_exit_3_without_checkpoints_has_no_restore_command() {
    let t = Tmp::new();
    fake_campaign_script(&t, 3, "signature INVALID");
    let v = t.app().verify_campaign("my-camp").unwrap();
    assert_eq!(v["ok"], false, "{v}");
    assert!(v["restore"].is_null(), "{v}");
}

#[test]
fn verify_campaign_other_exit_codes_are_an_error_not_a_pass() {
    let t = Tmp::new();
    fake_campaign_script(&t, 1, "no such campaign");
    let e = t.app().verify_campaign("my-camp").unwrap_err();
    assert_eq!(code(&e), "verify_failed", "{e}");
    assert!(e["detail"].as_str().unwrap().contains("no such campaign"), "{e}");
}

#[test]
fn verify_campaign_refuses_a_bad_slug_without_running_anything() {
    let t = Tmp::new();
    let log = fake_campaign_script(&t, 0, "");
    for bad in ["../x", "-rf", "", "a b", ".hidden"] {
        let e = t.app().verify_campaign(bad).unwrap_err();
        assert_eq!(code(&e), "invalid_args", "{bad}: {e}");
    }
    assert!(!log.exists(), "the script must not run for a bad slug");
}

// ---- list_campaigns integrity badges (AC-6.1.3) -------------------------------------------------

fn campaign(t: &Tmp, slug: &str, report: Option<&[u8]>) {
    let d = t.home().join(".claude/vajra/campaigns").join(slug);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("campaign.json"), format!(r#"{{"slug":"{slug}","goal":"g","status":"active","created":"c","updated":"u"}}"#)).unwrap();
    if let Some(r) = report {
        fs::write(d.join("report.md"), r).unwrap();
    }
}

fn runs(log: &Path) -> usize {
    fs::read_to_string(log).map(|s| s.lines().count()).unwrap_or(0)
}

#[test]
fn list_campaigns_marks_each_campaign_ok_failed_or_unknown() {
    for (exit, want) in [(0, "ok"), (3, "failed"), (1, "unknown")] {
        let t = Tmp::new();
        fake_campaign_script(&t, exit, "x");
        campaign(&t, "c1", None);
        let l = with_badges(&t.app(), false);
        assert_eq!(l["campaigns"][0]["integrity"], want, "exit {exit}: {l}");
    }
}

/// An app whose clock the test moves by hand (milliseconds).
fn app_with_clock(t: &Tmp) -> (App, Arc<std::sync::atomic::AtomicU64>) {
    let ms = Arc::new(std::sync::atomic::AtomicU64::new(1_000));
    let mut app = t.app();
    let m = ms.clone();
    app.clock = Arc::new(move || Duration::from_millis(m.load(std::sync::atomic::Ordering::SeqCst)));
    (app, ms)
}

#[test]
fn two_unchanged_listings_inside_the_ttl_verify_each_campaign_once() {
    let t = Tmp::new();
    let log = fake_campaign_script(&t, 0, "");
    campaign(&t, "c1", None);
    campaign(&t, "c2", None);
    let (app, _) = app_with_clock(&t);
    with_badges(&app, false);
    let l = with_badges(&app, false);
    assert_eq!(runs(&log), 2, "one verify per campaign; the second listing reuses the verdict");
    assert_eq!(l["campaigns"][0]["integrity"], "ok");
}

#[test]
fn a_verdict_older_than_the_ttl_is_verified_again() {
    let t = Tmp::new();
    let log = fake_campaign_script(&t, 0, "");
    campaign(&t, "c1", None);
    let (app, ms) = app_with_clock(&t);
    with_badges(&app, false);
    ms.fetch_add(4_999, std::sync::atomic::Ordering::SeqCst);
    with_badges(&app, false);
    assert_eq!(runs(&log), 1, "4.999 s: still inside the 5 s window");
    ms.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    with_badges(&app, false);
    assert_eq!(runs(&log), 2, "5 s: expired");
}

#[test]
fn refresh_verifies_again_inside_the_ttl() {
    let t = Tmp::new();
    let log = fake_campaign_script(&t, 0, "");
    campaign(&t, "c1", None);
    let (app, _) = app_with_clock(&t);
    with_badges(&app, false);
    with_badges(&app, true);
    assert_eq!(runs(&log), 2);
}

#[test]
fn a_burst_of_listings_for_one_campaign_shares_one_verify() {
    // `changed` events arrive together; the verify takes a while, and nobody starts a second one meanwhile.
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let log = t.0.join("burst.log");
    let sh = dir.join("vajra-campaign.sh");
    fs::write(&sh, format!("#!/bin/bash\necho v >> '{}'\nsleep 0.5\nexit 0\n", log.display())).unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    campaign(&t, "c1", None);
    let app = t.app();
    let got: Vec<Value> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8).map(|_| s.spawn(|| with_badges(&app, false)["campaigns"][0]["integrity"].clone())).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(got.iter().all(|v| v == "ok"), "{got:?}");
    assert_eq!(runs(&log), 1, "eight concurrent listings, one verify");
}

#[test]
fn unknown_is_never_reused() {
    let t = Tmp::new();
    let log = fake_campaign_script(&t, 1, "jq: not found");
    campaign(&t, "c1", None);
    let (app, _) = app_with_clock(&t);
    with_badges(&app, false);
    with_badges(&app, false);
    assert_eq!(runs(&log), 2, "an unknown verdict is retried on the next listing");
}

#[test]
fn verify_campaign_refreshes_that_campaigns_verdict() {
    let t = Tmp::new();
    fake_campaign_script(&t, 0, "");
    campaign(&t, "c1", Some(b"text"));
    let (app, _) = app_with_clock(&t);
    let verdict = |app: &App| with_badges(app, false)["campaigns"][0]["integrity"].clone();
    assert_eq!(verdict(&app), "ok");
    fake_campaign_script(&t, 3, "signature INVALID");
    assert_eq!(verdict(&app), "ok", "inside the window the listing still shows the earlier verdict");
    app.verify_campaign("c1").unwrap(); // the user asked: this is a fresh check and it updates the badge
    assert_eq!(verdict(&app), "failed");
}

/// A stand-in `verify` whose verdict depends on a signing-key file outside the campaign, like the real one: 0 when
/// ~/.claude/vajra/stand-in.key holds "K1", 3 otherwise.
fn key_dependent_script(t: &Tmp) {
    use std::os::unix::fs::PermissionsExt;
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let sh = dir.join("vajra-campaign.sh");
    fs::write(&sh, "#!/bin/bash\n[ \"$(cat \"$HOME/.claude/vajra/stand-in.key\" 2>/dev/null)\" = K1 ] && exit 0\nexit 3\n").unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_replaced_signing_key_shows_within_five_seconds_or_at_once_with_refresh() {
    // Stated staleness: the key is not part of any cache key (there is none), so after a replacement the badge may keep
    // the earlier verdict for up to the 5 s window; refresh=true, an expired window, and verify_campaign show it at once.
    let t = Tmp::new();
    key_dependent_script(&t);
    campaign(&t, "c1", None);
    let key = t.home().join(".claude/vajra/stand-in.key");
    fs::write(&key, "K1").unwrap();
    let (app, ms) = app_with_clock(&t);
    let step = |n: u64| { ms.fetch_add(n, std::sync::atomic::Ordering::SeqCst); };
    let verdict = |app: &App| with_badges(app, false)["campaigns"][0]["integrity"].clone();
    let fresh = |app: &App| with_badges(app, true)["campaigns"][0]["integrity"].clone();
    assert_eq!(verdict(&app), "ok");
    fs::write(&key, "K2").unwrap(); // install repair generates a new key; no campaign file is touched
    step(4_999);
    assert_eq!(verdict(&app), "ok", "4.999 s after the check the earlier verdict may still be shown (the bound)");
    step(1);
    assert_eq!(verdict(&app), "failed", "at 5 s the next listing reflects the replaced key, with no refresh");
    fs::write(&key, "K1").unwrap(); // the original key is restored
    assert_eq!(verdict(&app), "failed", "inside the window again: lags, within the bound");
    assert_eq!(fresh(&app), "ok", "refresh shows the restored key at once");
    fs::write(&key, "K2").unwrap();
    assert_eq!(verdict(&app), "ok", "lag again");
    app.verify_campaign("c1").unwrap();
    assert_eq!(verdict(&app), "failed", "a user-initiated verify shows it at once and updates the badge");
}

#[test]
fn a_verify_that_overruns_its_timeout_reads_unknown_never_ok() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let sh = dir.join("vajra-campaign.sh");
    fs::write(&sh, "#!/bin/bash\nsleep 5\nexit 0\n").unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    campaign(&t, "c1", None);
    let mut app = t.app();
    app.verify_timeout = Duration::from_millis(300);
    let started = std::time::Instant::now();
    assert_eq!(with_badges(&app, false)["campaigns"][0]["integrity"], "unknown");
    assert!(started.elapsed() < Duration::from_secs(4), "the listing waited for the full sleep");
}

#[test]
fn list_campaigns_reverifies_after_an_edit_even_when_the_mtime_is_restored() {
    // The badge is the trust signal: a same-size edit with the old mtime put back must not keep a cached "ok".
    let t = Tmp::new();
    fake_campaign_script(&t, 0, "");
    campaign(&t, "c1", Some(b"AAAA"));
    let app = t.app();
    assert_eq!(with_badges(&app, false)["campaigns"][0]["integrity"], "ok");
    let f = t.home().join(".claude/vajra/campaigns/c1/report.md");
    let old = fs::metadata(&f).unwrap().modified().unwrap();
    fs::write(&f, b"BBBB").unwrap(); // same size
    fs::OpenOptions::new().write(true).open(&f).unwrap().set_modified(old).unwrap();
    assert_eq!(fs::metadata(&f).unwrap().modified().unwrap(), old, "mtime restored");
    fake_campaign_script(&t, 3, "signature INVALID"); // the script now says the campaign is tampered
    assert_eq!(with_badges(&app, true)["campaigns"][0]["integrity"], "failed");
}

#[test]
fn a_hung_verify_does_not_block_other_reader_calls() {
    // list_campaigns runs on every `changed` event: a slow verify must not hold the reader lock.
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let go = t.0.join("go");
    let sh = dir.join("vajra-campaign.sh");
    fs::write(&sh, format!("#!/bin/bash\nwhile [ ! -f '{}' ]; do sleep 0.05; done\nexit 0\n", go.display())).unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    campaign(&t, "c1", None);
    let app = t.app();
    let reached = std::thread::scope(|s| {
        let lister = s.spawn(|| with_badges(&app, false));
        std::thread::sleep(Duration::from_millis(400)); // the lister is now inside verify
        let (tx, rx) = std::sync::mpsc::channel();
        let app = &app;
        s.spawn(move || {
            let _ = app.with_reader(|r| r.campaigns().map_err(|e| fail("io_error", e)));
            let _ = tx.send(());
        });
        let reached = rx.recv_timeout(Duration::from_secs(2)).is_ok();
        fs::write(&go, "").unwrap(); // release the verify either way, so the test cannot hang
        lister.join().unwrap();
        reached
    });
    assert!(reached, "another reader call waited behind a running verify");
}

/// A temp home with the real `vajra-campaign.sh` installed; None when jq or openssl is missing.
fn real_script_home() -> Option<(Tmp, impl Fn(&[&str]) -> std::process::Output)> {
    let have = |c: &str| std::process::Command::new("sh").args(["-c", &format!("command -v {c}")]).output().is_ok_and(|o| o.status.success());
    if !(have("jq") && have("openssl") && have("python3")) {
        return None;
    }
    let t = Tmp::new();
    let scripts = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&scripts).unwrap();
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/vajra-campaign.sh");
    fs::copy(&real, scripts.join("vajra-campaign.sh")).unwrap();
    let home = t.home();
    let run = move |args: &[&str]| std::process::Command::new("bash").arg(scripts.join("vajra-campaign.sh")).args(args).env("HOME", &home).output().unwrap();
    Some((t, run))
}

#[test]
fn an_unknown_verdict_clears_once_the_install_is_repaired() {
    // A check that could not run (script or jq missing) reads unknown; once the install is repaired the next listing is ok.
    let t = Tmp::new();
    fake_campaign_script(&t, 1, "jq: not found");
    campaign(&t, "c1", None);
    let app = t.app();
    assert_eq!(with_badges(&app, false)["campaigns"][0]["integrity"], "unknown");
    fake_campaign_script(&t, 0, ""); // the install is repaired; the campaign files are untouched
    assert_eq!(with_badges(&app, false)["campaigns"][0]["integrity"], "ok");
}

#[test]
fn list_campaigns_reverifies_when_a_symlinked_input_changes_its_target() {
    // verify follows links like features.json; a stamp of the link alone would keep a cached "ok" after the target
    // (another campaign's file) is edited in place.
    let t = Tmp::new();
    fake_campaign_script(&t, 0, "");
    campaign(&t, "c1", None);
    campaign(&t, "c2", None);
    let camps = t.home().join(".claude/vajra/campaigns");
    let target = camps.join("c2/features.json");
    fs::write(&target, r#"{"features":[]}"#).unwrap();
    std::os::unix::fs::symlink(&target, camps.join("c1/features.json")).unwrap();
    let app = t.app();
    let ok = |l: &Value, i: usize| l["campaigns"][i]["integrity"].clone();
    let l = with_badges(&app, false);
    assert_eq!((ok(&l, 0), ok(&l, 1)), (json!("ok"), json!("ok")));
    fs::write(&target, r#"{"features":[1]}"#).unwrap(); // edited in place, the link itself untouched
    fake_campaign_script(&t, 3, "signature INVALID");
    let l = with_badges(&app, true);
    assert_eq!(ok(&l, 0), "failed", "c1 follows the edited target: {l}");
}

#[test]
#[ignore = "measurement: cargo test --lib listing_latency -- --ignored --nocapture"]
fn listing_latency_with_the_real_script() {
    let Some((t, run)) = real_script_home() else { return };
    let app = t.app();
    let mut made = 0;
    for n in [1, 10, 30] {
        while made < n {
            made += 1;
            assert!(run(&["create", &format!("lat{made}"), "--goal", "g", "--feature", "ac-1|x"]).status.success());
        }
        let mut ms = Vec::new();
        for _ in 0..3 {
            let t0 = std::time::Instant::now();
            let l = with_badges(&app, false);
            ms.push(t0.elapsed().as_millis());
            assert!(l["campaigns"].as_array().unwrap().iter().all(|c| c["integrity"] == "ok"), "{l}");
        }
        println!("LATENCY campaigns={n} listing_ms={ms:?}");
    }
}

// ---- resume_targets: which session to resume for a campaign ---------------------------------------------------------

const SID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

fn launch_sleep(app: &App, sid: &str, run_id: &str, campaign: &str, cwd: &Path, rotate: bool) {
    app.launch(sid, run_id, campaign, cwd, |_| Ok(vec!["sleep".into(), "5".into()]), rotate).unwrap();
}

#[test]
fn a_launch_is_recorded_and_resume_targets_names_its_session_and_cwd() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    assert_eq!(app.resume_targets().unwrap()["targets"], json!({}));
    launch_sleep(&app, SID, "20261106-1000", "camp-a", &cwd, false);
    let r = app.resume_targets().unwrap();
    assert_eq!(r["targets"]["camp-a"]["session_id"], SID, "{r}");
    assert_eq!(r["targets"]["camp-a"]["cwd"], cwd.to_string_lossy().as_ref(), "{r}");
    assert_eq!(r["targets"]["camp-a"]["run_id"], "20261106-1000");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

/// V162-1: a classic run's harness is no Service root. Its workers run in its own process, so their shells (and any
/// script a hostile repo talks one into running) descend from it; as a root it served them the steering surface.
#[test]
fn a_classic_launch_records_no_service_root_for_its_harness() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    launch_sleep(&app, SID, "20261106-1000", "camp-a", &cwd, false);
    let stream = format!("run-{SID}");
    let pid = app.sup.pid(&stream).unwrap();
    assert!(!app.run_leads.is_service_root(pid), "the classic harness was recorded as a Service root");
    app.sup.kill(&stream).unwrap();
}

#[test]
fn the_record_survives_a_restart_and_a_resume_updates_the_run_id_only() {
    let t = Tmp::new();
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    {
        let app = t.app();
        launch_sleep(&app, SID, "20261106-1000", "camp-a", &cwd, false);
        app.sup.kill(&format!("run-{SID}")).unwrap();
    }
    let app = t.app(); // a new App over the same data dir: nothing is in memory
    let r = app.resume_targets().unwrap();
    assert_eq!(r["targets"]["camp-a"]["session_id"], SID, "{r}");
    launch_sleep(&app, SID, "20261106-1100", "camp-a", &cwd, true);
    let r = app.resume_targets().unwrap();
    assert_eq!(r["targets"]["camp-a"]["session_id"], SID);
    assert_eq!(r["targets"]["camp-a"]["run_id"], "20261106-1100");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn a_target_whose_directory_is_gone_is_not_offered() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    launch_sleep(&app, SID, "20261106-1000", "camp-a", &cwd, false);
    app.sup.kill(&format!("run-{SID}")).unwrap();
    fs::remove_dir_all(&cwd).unwrap();
    assert_eq!(app.resume_targets().unwrap()["targets"], json!({}));
}

// ---------------------------------------------------------------- worktree_info (S2c)

fn git(cwd: &Path, args: &[&str]) {
    let o = std::process::Command::new("git").arg("-C").arg(cwd).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// A repo with one worktree under `.claude/worktrees/w1`, a registered run for it and a seeded worker whose transcript cwd is `wt_cwd`.
fn crew_fixture(t: &Tmp, wt_cwd: &dyn Fn(&Path) -> PathBuf) -> (App, PathBuf, PathBuf) {
    let repo = t.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("f.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    let wt = repo.join(".claude/worktrees/w1");
    git(&repo, &["worktree", "add", "-q", "-b", "worker-1", wt.to_str().unwrap()]);
    fs::write(wt.join("f.txt"), "one\ntwo\n").unwrap();
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    let (path, first) = seed_worker(t, &repo, sid);
    let cwd = wt_cwd(&repo);
    fs::write(&path, format!("{}\n", first.replace("\"cwd\":\"/repo\"", &format!("\"cwd\":{}", serde_json::to_string(&cwd).unwrap())))).unwrap();
    let app = t.app();
    lock(&app.runs).insert("run-x".into(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: repo.clone(), nonces: Redactor::default() });
    app.crew("c", "20261105-1230").unwrap();
    (app, repo, wt)
}

#[test]
fn worktree_info_returns_the_crew_worktree_its_branch_and_base() {
    let t = Tmp::new();
    let (app, _repo, wt) = crew_fixture(&t, &|r| r.join(".claude/worktrees/w1"));
    let i = app.worktree_info("aa870dd40540481f0").unwrap();
    assert_eq!(i["worktree"], wt.canonicalize().unwrap().to_string_lossy().as_ref(), "{i}");
    assert_eq!(i["branch"], "worker-1", "{i}");
    assert_eq!(i["base"].as_str().map(str::len), Some(40), "{i}");
    let d = app.diff(i["worktree"].as_str().unwrap(), i["base"].as_str().unwrap()).unwrap();
    assert!(d["diff"].as_str().unwrap().contains("+two"), "{d}");
}

/// What `crew()` hands the diff cache for the fixture's worker.
fn diff_target(repo: &Path, stamp: u64) -> worker_diff::Target {
    worker_diff::Target { id: "aa870dd40540481f0".into(), cwd: repo.join(".claude/worktrees/w1").to_string_lossy().into_owned(), repo: repo.to_path_buf(), stamp }
}

/// Finds the worker's node in a crew payload.
fn find_node<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    if v["id"] == id {
        return Some(v);
    }
    v["children"].as_array()?.iter().find_map(|c| find_node(c, id))
}

#[test]
fn a_worker_node_carries_its_cached_diff_and_omits_the_field_otherwise() {
    let t = Tmp::new();
    let (app, repo, _wt) = crew_fixture(&t, &|r| r.join(".claude/worktrees/w1"));
    let id = "agent:aa870dd40540481f0";
    // Nothing counted yet: the field is absent (not null), and the rest of the node is as before.
    let before = app.crew("c", "20261105-1230").unwrap();
    let node = find_node(&before, id).expect("the worker is in the tree");
    assert!(node.get("diff").is_none(), "{node}");
    // Counted (off the snapshot path): the next snapshot carries it, in the shape the UI parses.
    app.worker_diffs.refresh(&app.bridge, &[diff_target(&repo, 1)]);
    let after = app.crew("c", "20261105-1230").unwrap();
    let d = &find_node(&after, id).unwrap()["diff"];
    assert_eq!((d["added"].as_u64(), d["removed"].as_u64(), d["files_total"].as_u64(), d["partial"].as_bool()), (Some(1), Some(0), Some(1), Some(false)), "{d}");
    assert_eq!(d["files"], json!(["f.txt"]));
    // Group nodes never get one.
    assert!(after.get("diff").is_none());
}

#[test]
fn a_snapshot_never_recounts_and_a_worker_is_counted_again_only_when_due() {
    let t = Tmp::new();
    let (app, repo, _wt) = crew_fixture(&t, &|r| r.join(".claude/worktrees/w1"));
    let wd = &app.worker_diffs;
    wd.refresh(&app.bridge, &[diff_target(&repo, 1)]);
    assert_eq!(wd.counts(), 1);
    // Snapshots read the cache and nothing else.
    for _ in 0..5 {
        app.crew("c", "20261105-1230").unwrap();
    }
    wd.wait_idle();
    assert_eq!(wd.counts(), 1, "building a snapshot did not count");
    // The same output stamp: not due, even long after.
    let later = std::time::Instant::now() + worker_diff::DIFF_TTL + Duration::from_secs(1);
    assert!(!wd.due(&diff_target(&repo, 1), later));
    // The output moved, but too soon: not due. Moved and past the throttle: due.
    assert!(!wd.due(&diff_target(&repo, 2), std::time::Instant::now()));
    assert!(wd.due(&diff_target(&repo, 2), later));
    wd.refresh(&app.bridge, &[diff_target(&repo, 1)]);
    assert_eq!(wd.counts(), 1, "refresh skips what is not due");
    // A worker never seen is due at once.
    let mut other = diff_target(&repo, 1);
    other.id = "someone-else".into();
    assert!(wd.due(&other, std::time::Instant::now()));
}

#[test]
fn a_running_runs_snapshot_starts_one_background_count_and_then_serves_it_from_the_cache() {
    let t = Tmp::new();
    let (app, repo, _wt) = crew_fixture(&t, &|r| r.join(".claude/worktrees/w1"));
    lock(&app.runs).clear();
    launch_sleep(&app, "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "20261105-1230", "c", &repo, false);
    let id = "agent:aa870dd40540481f0";
    app.crew("c", "20261105-1230").unwrap(); // starts the count and does not wait for it
    app.worker_diffs.wait_idle();
    for _ in 0..5 {
        app.crew("c", "20261105-1230").unwrap();
    }
    app.worker_diffs.wait_idle();
    assert_eq!(app.worker_diffs.counts(), 1, "one count, however many snapshots");
    let later = app.crew("c", "20261105-1230").unwrap();
    assert_eq!(find_node(&later, id).unwrap()["diff"]["added"], 1, "{later}");
    app.sup.kill("run-1b4e28ba-2fa1-41d2-883f-0016d3cca427").unwrap();
}

#[test]
fn an_agent_id_that_comes_back_with_another_worktree_is_counted_again_and_never_shows_the_old_count() {
    let t = Tmp::new();
    let (app, repo, _wt) = crew_fixture(&t, &|r| r.join(".claude/worktrees/w1"));
    let wd = &app.worker_diffs;
    wd.refresh(&app.bridge, &[diff_target(&repo, 1)]);
    assert_eq!(wd.get("aa870dd40540481f0").unwrap()["added"], 1);
    // The same id and the same output stamp, but another worktree: due at once, whatever the stamp and the throttle.
    let mut moved = diff_target(&repo, 1);
    moved.cwd = repo.join(".claude/worktrees/w2").to_string_lossy().into_owned();
    assert!(wd.due(&moved, std::time::Instant::now()));
    // A snapshot with the new identity no longer serves the old worktree's count; the new one is none (not a worktree).
    wd.forget_moved(&[moved.clone()]);
    assert!(wd.get("aa870dd40540481f0").is_none());
    wd.refresh(&app.bridge, &[moved]);
    assert!(wd.get("aa870dd40540481f0").is_none());
    assert_eq!(wd.counts(), 2);
    // A failed earlier result (None) does not pin the id either: another repo makes it due.
    let mut other_repo = diff_target(&repo, 1);
    other_repo.repo = t.0.join("elsewhere");
    assert!(wd.due(&other_repo, std::time::Instant::now()));
}

#[test]
fn a_round_still_counting_an_old_worktree_cannot_attach_its_result_to_the_moved_id() {
    let t = Tmp::new();
    let (app, repo, _wt) = crew_fixture(&t, &|r| r.join(".claude/worktrees/w1"));
    let wd = &app.worker_diffs;
    let old = diff_target(&repo, 1); // the round that is still running counts this one
    let mut new = diff_target(&repo, 1);
    new.cwd = repo.join(".claude/worktrees/w2").to_string_lossy().into_owned();
    // A snapshot sees the id at the new worktree while the old round has not finished.
    wd.forget_moved(&[new.clone()]);
    // The old round now finishes and offers its (real, non-empty) count.
    wd.refresh(&app.bridge, std::slice::from_ref(&old));
    assert_eq!(wd.counts(), 1);
    assert!(wd.get("aa870dd40540481f0").is_none(), "the old worktree's count was not stored under the id");
    assert!(wd.due(&new, std::time::Instant::now()), "and it does not delay the new worktree's count");
    // The same round for the worktree the id still names is stored as before.
    wd.forget_moved(std::slice::from_ref(&old));
    wd.refresh(&app.bridge, &[old]);
    assert_eq!(wd.get("aa870dd40540481f0").unwrap()["added"], 1);
}

#[test]
fn a_worker_outside_the_crew_worktrees_gets_no_diff() {
    let t = Tmp::new();
    let (app, repo, _wt) = crew_fixture(&t, &|r| r.join(".claude/worktrees/w1"));
    let mut outside = diff_target(&repo, 1);
    outside.cwd = repo.to_string_lossy().into_owned(); // the repo itself is not a crew worktree
    app.worker_diffs.refresh(&app.bridge, &[outside]);
    assert!(app.worker_diffs.get("aa870dd40540481f0").is_none());
    assert_eq!(app.worker_diffs.counts(), 1, "it was asked once and the answer (none) is remembered");
}

#[test]
fn diff_lists_untracked_files_apart_and_respects_ignore_rules() {
    let t = Tmp::new();
    let (app, repo, wt) = crew_fixture(&t, &|r| r.join(".claude/worktrees/w1"));
    git(&wt, &["checkout", "-q", "--", "f.txt"]); // only new work remains: nothing tracked differs from the base
    fs::write(wt.join("new file.rs"), "fn main() {}\n").unwrap();
    fs::create_dir_all(wt.join("sub")).unwrap();
    fs::write(wt.join("sub/also.txt"), "x").unwrap();
    fs::write(repo.join(".git/info/exclude"), "ignored.log\n").unwrap();
    fs::write(wt.join("ignored.log"), "x").unwrap();
    let i = app.worktree_info("aa870dd40540481f0").unwrap();
    let d = app.diff(i["worktree"].as_str().unwrap(), i["base"].as_str().unwrap()).unwrap();
    assert_eq!(d["diff"].as_str().unwrap().trim(), "", "tracked files are unchanged: {d}");
    let mut u: Vec<String> = d["untracked"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    u.sort();
    assert_eq!(u, vec!["new file.rs".to_string(), "sub/also.txt".to_string()], "{d}");
    assert_eq!(d["untracked_truncated"], false);
}

#[test]
fn worktree_info_refuses_a_cwd_outside_the_crew_worktrees() {
    let t = Tmp::new();
    let (app, repo, _wt) = crew_fixture(&t, &|r| r.to_path_buf()); // the repo itself, not a worktree
    assert_eq!(code(&app.worktree_info("aa870dd40540481f0").unwrap_err()), "not_a_crew_worktree");
    let _ = repo;
}

#[test]
fn worktree_info_refuses_a_symlink_that_leaves_the_worktrees_dir() {
    let t = Tmp::new();
    let (app, repo, _wt) = crew_fixture(&t, &|r| r.join(".claude/worktrees/evil"));
    let outside = t.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, repo.join(".claude/worktrees/evil")).unwrap();
    assert_eq!(code(&app.worktree_info("aa870dd40540481f0").unwrap_err()), "not_a_crew_worktree");
}

#[test]
fn worktree_info_rejects_a_bad_or_unknown_worker() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(code(&app.worktree_info("../x").unwrap_err()), "invalid_args");
    assert_eq!(code(&app.worktree_info("aa870dd40540481f0").unwrap_err()), "not_found");
}

// ---------------------------------------------------------------- evidence_list (S4a)

/// A stand-in `vajra_tasks.py check-evidence`: the verdict comes from the evidence file's name.
fn fake_tasks_script(t: &Tmp) {
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let body = "import json, sys\np = sys.argv[2]\n\
        if 'slow' in p:\n    import time; time.sleep(30)\n\
        if 'boom' in p:\n    print(json.dumps({'ok': False, 'error': 'unreadable'})); sys.exit(1)\n\
        if 'swap' in p:\n    open(p, 'w').write('{\"a\":\"BBB\"}')\n\
        import os\nif os.path.exists(p + '.swap-to'):\n    open(p, 'w').write(open(p + '.swap-to').read())\n\
        green = 'green' in p\n\
        try:\n    green = green and 'RED' not in open(p).read()\nexcept OSError:\n    pass\n\
        print(json.dumps({'ok': True, 'green': green, 'reasons': [] if green else ['a check failed']}))\n";
    fs::write(dir.join("vajra_tasks.py"), format!("#!/usr/bin/env python3\n{body}")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir.join("vajra_tasks.py"), fs::Permissions::from_mode(0o755)).unwrap();
}

fn ev_task(slug_dir: &Path, id: &str, status: &str, acceptance: &[&str], evidence: &str) -> Value {
    let ev = if evidence.is_empty() {
        Value::Null
    } else {
        let p = slug_dir.join("evidence").join(format!("{evidence}.json"));
        json!({"path": p, "sha256": "ab", "head": "a".repeat(40), "commands": 2})
    };
    json!({"id": id, "title": format!("Task {id}"), "owner_agent": "bhima", "deps": [], "acceptance": acceptance, "status": status, "attempts": 1, "evidence": ev})
}

fn campaign_with_tasks(t: &Tmp, tasks: Vec<Value>) -> (App, String) {
    fake_tasks_script(t);
    let slug = "deliver-20261105-1810";
    let camp = t.home().join(".claude/vajra/campaigns").join(slug);
    fs::create_dir_all(camp.join("evidence")).unwrap();
    let tasks: Vec<Value> = tasks.into_iter().map(|mut x| {
        if let Some(p) = x["evidence"]["path"].as_str().map(str::to_string).filter(|p| p.starts_with("/x/")) {
            x["evidence"]["path"] = json!(camp.canonicalize().unwrap().join("evidence").join(Path::new(&p).file_name().unwrap()).to_string_lossy());
        }
        x
    }).collect();
    fs::write(camp.join("tasks.json"), serde_json::to_vec(&json!({"campaign": slug, "schema": "vajra.tasks/v1", "tasks": tasks})).unwrap()).unwrap();
    (t.app(), slug.into())
}

fn row<'a>(r: &'a Value, task: &str, criterion: &str) -> &'a Value {
    r["rows"].as_array().unwrap().iter().find(|x| x["task"] == task && x["criterion"] == criterion).unwrap_or_else(|| panic!("no row {task}/{criterion} in {r}"))
}

#[test]
fn evidence_list_marks_each_criterion_pass_fail_not_run_or_unverified() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![
        ev_task(&d, "t1", "done", &["ac-1", "ac-2"], "green"),
        ev_task(&d, "t2", "done", &["ac-3"], "red"),
        ev_task(&d, "t3", "in_progress", &["ac-4"], ""),
        ev_task(&d, "t4", "done", &["ac-5"], "boom"),
        ev_task(&d, "t5", "done", &["ac-6"], ""),
    ]);
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "t1", "ac-1")["status"], "pass");
    assert_eq!(row(&r, "t1", "ac-2")["status"], "pass");
    assert_eq!(row(&r, "t2", "ac-3")["status"], "unverified", "evidence whose check is red is not a pass: {r}");
    assert_eq!(row(&r, "t3", "ac-4")["status"], "not_run");
    assert_eq!(row(&r, "t4", "ac-5")["status"], "unverified", "an unreadable check is never a pass");
    assert_eq!(row(&r, "t5", "ac-6")["status"], "not_run", "a closed task without evidence is never pass");
    assert_eq!(row(&r, "t1", "ac-1")["commands"], 2);
    assert!(row(&r, "t1", "ac-1")["head"].as_str().unwrap().len() == 40);
}

#[test]
fn a_failed_task_shows_fail_with_its_report() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let mut failed = ev_task(&d, "t1", "failed", &["ac-1"], "");
    failed["report"] = json!({"status": "failed", "summary": "tests red"});
    let (app, slug) = campaign_with_tasks(&t, vec![failed]);
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "t1", "ac-1")["status"], "fail");
    assert_eq!(row(&r, "t1", "ac-1")["report"], "tests red");
}

#[test]
fn a_failed_task_is_fail_even_when_its_evidence_checks_green() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let mut failed = ev_task(&d, "t1", "failed", &["ac-1"], "green");
    failed["report"] = json!({"status": "failed", "summary": "green evidence, but the task failed"});
    let (app, slug) = campaign_with_tasks(&t, vec![failed, ev_task(&d, "t2", "done", &["ac-2"], "green")]);
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "t1", "ac-1")["status"], "fail", "{r}");
    assert_eq!(row(&r, "t1", "ac-1")["report"], "green evidence, but the task failed");
    assert_eq!(row(&r, "t2", "ac-2")["status"], "pass", "a done task with green evidence still passes");
}

#[test]
fn evidence_checks_are_bounded_and_a_slow_one_is_unverified_not_a_hang() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let mut tasks: Vec<Value> = (0..9).map(|i| ev_task(&d, &format!("g{i}"), "done", &["ac"], "green")).collect();
    tasks.push(ev_task(&d, "s1", "done", &["ac"], "slow"));
    let (mut app, slug) = campaign_with_tasks(&t, tasks);
    app.evidence_timeout = Duration::from_millis(400);
    let start = std::time::Instant::now();
    let r = app.evidence_list(&slug).unwrap();
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    assert_eq!(row(&r, "s1", "ac")["status"], "unverified");
    assert_eq!(row(&r, "g8", "ac")["status"], "pass");
}

#[test]
fn evidence_list_has_a_total_budget_and_unchecked_tasks_read_checking() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let tasks: Vec<Value> = (0..40).map(|i| ev_task(&d, &format!("s{i}"), "done", &["ac"], "slow")).collect();
    let (mut app, slug) = campaign_with_tasks(&t, tasks);
    app.evidence_timeout = Duration::from_millis(400);
    app.evidence_budget = Duration::from_millis(700);
    let start = std::time::Instant::now();
    let r = app.evidence_list(&slug).unwrap();
    // Unbounded this is 10 batches x 400 ms = 4 s.
    assert!(start.elapsed() < Duration::from_millis(2500), "{:?}", start.elapsed());
    assert_eq!(row(&r, "s39", "ac")["status"], "checking", "{r}");
    assert!(r["pending"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(row(&r, "s0", "ac")["status"], "unverified", "a check that ran out its own full timeout is unverified, not checking");
    // The second batch started with 300 ms of budget left (< the 400 ms timeout): the budget cut it, so it is checking and counted.
    assert_eq!(row(&r, "s4", "ac")["status"], "checking", "{r}");
    assert_eq!(r["pending"].as_u64().unwrap(), 36, "{r}");
    // Budget-cut checks are not remembered (they get a real run next call).
    assert!(app.evidence_cache.lock().unwrap().values().all(|(_, until)| until.is_some()), "only the full-timeout failures are remembered, and only briefly");
}

#[test]
fn a_second_call_during_a_sweep_runs_no_checks_and_unchanged_evidence_is_not_rechecked() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let tasks: Vec<Value> = (0..3).map(|i| ev_task(&d, &format!("g{i}"), "done", &["ac"], "green")).collect();
    let (app, slug) = campaign_with_tasks(&t, tasks);
    // A sweep of this campaign is "running": a call (another change event) must not start a parallel one.
    app.sweeping.lock().unwrap().insert(slug.clone());
    let start = std::time::Instant::now();
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "g0", "ac")["status"], "checking", "{r}");
    assert!(start.elapsed() < Duration::from_millis(300));
    app.sweeping.lock().unwrap().remove(&slug);
    // The verdict cache keys on the evidence file's mtime and size, so the file has to exist.
    let ev_dir = t.home().join(".claude/vajra/campaigns").join(&slug).join("evidence");
    fs::write(ev_dir.join("green.json"), b"{}").unwrap();
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "g0", "ac")["status"], "pass", "{r}");
    // Verdicts are cached: while another sweep holds the campaign, the same tasks still answer `pass`.
    app.sweeping.lock().unwrap().insert(slug.clone());
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "g0", "ac")["status"], "pass", "{r}");
    assert_eq!(r["pending"], 0);
}

#[test]
fn a_rewritten_evidence_file_with_the_same_size_and_mtime_is_rechecked_not_served_from_the_cache() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "g0", "done", &["ac"], "green")]);
    let file = t.home().join(".claude/vajra/campaigns").join(&slug).join("evidence/green.json");
    fs::write(&file, br#"{"a":"GRN"}"#).unwrap();
    assert_eq!(row(&app.evidence_list(&slug).unwrap(), "g0", "ac")["status"], "pass");
    let mtime = fs::metadata(&file).unwrap().modified().unwrap();
    fs::write(&file, br#"{"a":"RED"}"#).unwrap(); // same size
    fs::OpenOptions::new().write(true).open(&file).unwrap().set_modified(mtime).unwrap(); // utimes restores the old mtime
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), mtime);
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "g0", "ac")["status"], "unverified", "the cache must not serve the old pass: {r}");
}

#[test]
fn a_hanging_check_ends_unverified_with_nothing_pending_and_is_not_re_run_every_call() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let tasks = vec![
        ev_task(&d, "h", "done", &["ac"], "slow"),
        ev_task(&d, "g1", "done", &["ac"], "green"),
        ev_task(&d, "g2", "done", &["ac"], "green"),
    ];
    let (mut app, slug) = campaign_with_tasks(&t, tasks);
    // The shipped relation: a check's own timeout fits inside the call's budget. All three checks run in one parallel
    // batch, so the green ones only need their own spawn to finish inside the timeout: a fixed-PATH `python3` (the macOS
    // shim) takes ~60 ms idle but went past a 400 ms timeout under a loaded machine, so give it real headroom (flake fix).
    app.evidence_timeout = Duration::from_secs(2);
    app.evidence_budget = Duration::from_millis(2500);
    let ev_dir = t.home().join(".claude/vajra/campaigns").join(&slug).join("evidence");
    fs::write(ev_dir.join("slow.json"), b"{}").unwrap();
    fs::write(ev_dir.join("green.json"), b"{}").unwrap();
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "h", "ac")["status"], "unverified", "{r}");
    assert_eq!(row(&r, "g1", "ac")["status"], "pass", "{r}");
    assert_eq!(r["pending"], 0, "{r}");
    // Remembered briefly: the next call does not spend the 2 s timeout on it again (half of it is a wide margin).
    let start = std::time::Instant::now();
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "h", "ac")["status"], "unverified", "{r}");
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
}

#[test]
fn a_verdict_is_not_cached_when_the_file_is_swapped_while_the_check_runs() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "w", "done", &["ac"], "green-swap")]);
    let file = t.home().join(".claude/vajra/campaigns").join(&slug).join("evidence/green-swap.json");
    fs::write(&file, br#"{"a":"AAA"}"#).unwrap();
    // The check script rewrites the file to BBB after the key was read from AAA: that verdict belongs to BBB.
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "w", "ac")["status"], "pass", "{r}");
    assert_eq!(fs::read(&file).unwrap(), br#"{"a":"BBB"}"#);
    assert!(app.evidence_cache.lock().unwrap().is_empty(), "no cache entry for a verdict whose key bytes changed");
}

/// A task with green LIVE evidence (outside the campaign's evidence dir) whose run repo is a real git repo at `head`.
fn live_evidence_repo(t: &Tmp, git_repo: bool, ev_in_repo: bool) -> (App, String, std::path::PathBuf, String) {
    let repo = t.home().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git").current_dir(&repo).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let mut head = "a".repeat(40);
    if git_repo {
        git(&["init", "-q"]);
        fs::write(repo.join("f.txt"), b"one").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "one"]);
        head = git(&["rev-parse", "HEAD"]);
    }
    let ev = if ev_in_repo { repo.join("data/walkthroughs/deliver-20261105-1810") } else { t.home().join("live-ev") };
    fs::create_dir_all(&ev).unwrap();
    fs::write(ev.join("green.json"), b"{}").unwrap();
    let mut task = ev_task(Path::new("/x"), "t1", "done", &["ac"], "green");
    task["evidence"]["path"] = json!(ev.join("green.json").to_string_lossy());
    task["evidence"]["head"] = json!(head);
    let (app, slug) = campaign_with_tasks(t, vec![task]);
    lock(&app.runs).insert("run-x".into(), Run { session_id: "s".into(), run_id: "20261105-1230".into(), campaign: slug.clone(), cwd: repo.clone(), nonces: Redactor::default() });
    (app, slug, repo, head)
}

fn status_of(app: &App, slug: &str) -> String {
    lock(&app.worktree_state).clear(); // the 5 s state cache would otherwise hide the edit
    app.evidence_list(slug).unwrap()["rows"][0]["status"].as_str().unwrap().to_string()
}

fn have_jq() -> bool {
    ["/usr/bin/jq", "/opt/homebrew/bin/jq", "/usr/local/bin/jq", "/bin/jq"].iter().any(|p| Path::new(p).is_file())
}

fn git_in(repo: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").current_dir(repo).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// Run the REAL `vajra-verify-work.sh` in `repo` (so `git.worktreeTree` is what production records) under slug `green-run`.
fn verify_work(repo: &Path) {
    verify_work_cmd(repo, "true");
}

fn verify_work_cmd(repo: &Path, cmd: &str) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/vajra-verify-work.sh");
    let o = std::process::Command::new("bash").current_dir(repo).arg(&script).args(["green-run", cmd]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

/// A repo with one commit, verified by the real script: its evidence is at `<repo>/data/walkthroughs/green-run/evidence.json`
/// (untracked, as in production), and a task points at it.
fn verified_repo(t: &Tmp) -> (App, String, std::path::PathBuf) {
    let (app, slug, repo, _head) = live_evidence_repo(t, true, false);
    verify_work(&repo);
    let ev = repo.join("data/walkthroughs/green-run/evidence.json");
    set_evidence_path(t, &slug, &ev);
    (app, slug, repo)
}

/// Point the campaign's only task at `path` (rewrites tasks.json).
fn set_evidence_path(t: &Tmp, slug: &str, path: &Path) {
    let f = t.home().join(".claude/vajra/campaigns").join(slug).join("tasks.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&f).unwrap()).unwrap();
    doc["tasks"][0]["evidence"]["path"] = json!(path.to_string_lossy());
    fs::write(&f, serde_json::to_vec(&doc).unwrap()).unwrap();
}

#[test]
fn evidence_is_stale_when_the_working_tree_differs_from_the_tree_it_was_verified_on() {
    if !have_jq() { eprintln!("skipped: no jq"); return; }
    let t = Tmp::new();
    let (app, slug, repo) = verified_repo(&t);
    assert_eq!(status_of(&app, &slug), "pass", "unchanged since verification");
    fs::write(repo.join("f.txt"), b"edited, not committed").unwrap();
    assert_eq!(status_of(&app, &slug), "stale", "a tracked edit, even uncommitted");
    git_in(&repo, &["checkout", "--", "f.txt"]);
    assert_eq!(status_of(&app, &slug), "pass", "back to the verified tree");
    fs::write(repo.join("new.txt"), b"x").unwrap();
    assert_eq!(status_of(&app, &slug), "stale", "an untracked file");
    fs::remove_file(repo.join("new.txt")).unwrap();
    assert_eq!(status_of(&app, &slug), "pass");
    // The run's own output and crew worktrees under the walkthrough dir are not edits.
    fs::write(repo.join("data/walkthroughs/green-run/extra.log"), b"ok").unwrap();
    assert_eq!(status_of(&app, &slug), "pass");
}

/// A `git` that behaves like the real one except that it fails `write-tree`: the repo is readable, HEAD is known, but the
/// current working tree's id cannot be computed (a timeout or an I/O failure in the real world).
fn git_without_write_tree(t: &Tmp) -> std::path::PathBuf {
    let real = String::from_utf8(std::process::Command::new("which").arg("git").output().unwrap().stdout).unwrap().trim().to_string();
    let p = t.home().join("no-write-tree-git.sh");
    fs::write(&p, format!("#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = write-tree ] && exit 1; done\nexec {real} \"$@\"\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

// Review on #53: with a recorded tree, `pass` means the trees were compared and match. A repo whose HEAD reads but whose
// current tree cannot be computed has not been compared, so the row is `unverified`, never `pass` on the commit alone.
#[test]
fn recorded_tree_with_an_uncomputable_current_tree_is_unverified_not_pass() {
    if !have_jq() { eprintln!("skipped: no jq"); return; }
    let t = Tmp::new();
    let (mut app, slug, repo) = verified_repo(&t);
    assert_eq!(status_of(&app, &slug), "pass", "baseline: the trees match");
    app.bridge.git = git_without_write_tree(&t);
    assert_eq!(status_of(&app, &slug), "unverified", "HEAD matches but the tree could not be compared");
    // A different commit with the tree uncomputable is not claimed stale either (nothing was compared).
    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
    assert_eq!(status_of(&app, &slug), "unverified");
}

// And evidence with no recorded tree still falls back to its commit when the tree cannot be computed (nothing to compare).
#[test]
fn evidence_without_a_recorded_tree_still_passes_on_its_commit_when_the_tree_cannot_be_computed() {
    let t = Tmp::new();
    let (mut app, slug, _repo, _head) = live_evidence_repo(&t, true, false);
    app.bridge.git = git_without_write_tree(&t);
    assert_eq!(status_of(&app, &slug), "pass");
}

#[test]
fn evidence_verified_on_an_uncommitted_tree_is_pass_and_survives_committing_that_same_tree() {
    if !have_jq() { eprintln!("skipped: no jq"); return; }
    let t = Tmp::new();
    let (app, slug, repo) = verified_repo(&t);
    // Typical: the agent edits, verifies, then commits. Evidence is for the dirty tree T1.
    fs::write(repo.join("f.txt"), b"work in progress").unwrap();
    verify_work(&repo);
    assert_eq!(status_of(&app, &slug), "pass", "verified on this dirty tree: current, not stale");
    git_in(&repo, &["commit", "-qam", "same tree, new commit"]);
    assert_eq!(status_of(&app, &slug), "pass", "HEAD moved but the tree is the verified one: still current");
    // The branch moves on to different content with the evidence bytes unchanged: stale.
    fs::write(repo.join("f.txt"), b"later change").unwrap();
    git_in(&repo, &["commit", "-qam", "different tree"]);
    assert_eq!(status_of(&app, &slug), "stale", "a different tree under unchanged evidence");
}

#[test]
fn evidence_with_no_recorded_tree_falls_back_to_its_commit() {
    let t = Tmp::new();
    let (app, slug, repo, _head) = live_evidence_repo(&t, true, false);
    assert_eq!(status_of(&app, &slug), "pass");
    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
    assert_eq!(status_of(&app, &slug), "stale", "no worktreeTree in the file: the commit decides");
}

/// #134 review: the filter probe and the tree share the call's one deadline. With every config read slow, a probe that
/// used most of the budget leaves the tree only the rest, so the repo state never runs past the deadline.
#[test]
fn a_slow_filter_probe_does_not_give_the_tree_a_fresh_budget() {
    let t = Tmp::new();
    let (mut app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    let real = String::from_utf8(std::process::Command::new("which").arg("git").output().unwrap().stdout).unwrap().trim().to_string();
    let p = t.home().join("slow-config-git.sh");
    // Only the filter probe's config read (`--show-scope`) is slow: the isolated HEAD read's own config read is not
    // the probe this test is about.
    fs::write(&p, format!("#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = --show-scope ] && sleep 2; done\nexec {real} \"$@\"\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    app.bridge.git = p;
    let budget = Duration::from_secs(3);
    let start = std::time::Instant::now();
    let st = app.worktree_state(&repo, None, start + budget);
    let took = start.elapsed();
    assert!(took < budget + Duration::from_secs(1), "the repo state ran {took:?} against a {budget:?} deadline");
    let (head, tree, filtered) = st.expect("HEAD still reads");
    assert_eq!(head.len(), 40);
    // `filtered` is not pinned: on a loaded machine the 2 s probe itself can outlast the budget, and a probe that runs out of
    // time fails closed as `filtered` (`repo_filters`). Either way the tree is not computed and the deadline holds.
    let _ = filtered;
    assert_eq!(tree, None, "the probe left too little time for the tree: not computed, never a guess");
}

#[test]
fn the_repo_state_reads_stop_at_the_calls_deadline() {
    let t = Tmp::new();
    let (app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    // Deadline already passed: git is not even started, nothing is remembered.
    assert!(app.worktree_state(&repo, None, std::time::Instant::now()).is_none());
    assert!(lock(&app.worktree_state).is_empty());
    let (head, tree, filtered) = app.worktree_state(&repo, None, std::time::Instant::now() + Duration::from_secs(10)).unwrap();
    assert_eq!(head.len(), 40);
    assert_eq!(tree.map(|t| t.len()), Some(40));
    assert!(!filtered);
}

#[test]
fn computing_the_tree_id_writes_nothing_to_the_repos_object_store() {
    let t = Tmp::new();
    let (app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    // A modified tracked file and an untracked one: `add -A` hashes both.
    fs::write(repo.join("f.txt"), b"changed").unwrap();
    fs::write(repo.join("new.txt"), vec![b'x'; 200_000]).unwrap();
    let before = git_in(&repo, &["count-objects", "-v"]);
    let tree = app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).expect("tree id");
    assert_eq!(tree.len(), 40);
    assert_eq!(git_in(&repo, &["count-objects", "-v"]), before, "loose objects or packs changed in the user's repo");
    // The id is real: the same content, written for real by `git add` into a temp index, gives the same tree.
    let idx = t.home().join("probe-index");
    let run = |args: &[&str]| {
        let o = std::process::Command::new("git").current_dir(&repo).env("GIT_INDEX_FILE", &idx).args(args).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    run(&["read-tree", "HEAD"]);
    run(&["add", "-A", "--", ".", ":(exclude)data/walkthroughs"]);
    assert_eq!(run(&["write-tree"]), tree);
}

/// #134 review: the walkthrough base is left out of the tree LITERALLY, by the verifier and here alike. A base named with a
/// glob character (`out/w*`) must not also leave out a neighbour it would match (`out/wx/`): that neighbour's edits count,
/// and the desktop's tree is still exactly the one `vajra-verify-work.sh` records.
#[test]
fn a_walkthrough_base_with_glob_characters_leaves_out_only_itself() {
    if !have_jq() { eprintln!("skipped: no jq"); return; }
    let t = Tmp::new();
    let (app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    let base = repo.join("out/w*");
    fs::create_dir_all(&base).unwrap();
    fs::create_dir_all(repo.join("out/wx")).unwrap();
    fs::write(repo.join("out/wx/n.txt"), b"one").unwrap();
    let verify = || {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/vajra-verify-work.sh");
        let o = std::process::Command::new("bash").current_dir(&repo).env("VAJRA_WALKTHROUGH_DIR", &base).arg(&script).args(["green-run", "true"]).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let doc: Value = serde_json::from_slice(&fs::read(base.join("green-run/evidence.json")).unwrap()).unwrap();
        doc["git"]["worktreeTree"].as_str().unwrap().to_string()
    };
    let base_s = base.to_string_lossy().into_owned();
    let recorded = verify();
    assert_eq!(app.bridge.tree_id(&repo, &[&base_s]).as_deref(), Some(recorded.as_str()), "the desktop's tree is the verifier's");
    fs::write(repo.join("out/wx/n.txt"), b"edited").unwrap();
    assert_ne!(app.bridge.tree_id(&repo, &[&base_s]).as_deref(), Some(recorded.as_str()), "a neighbour the glob would match still counts");
    assert_ne!(verify(), recorded, "and the verifier records it too");
    assert_eq!(app.bridge.tree_id(&repo, &[&base_s]), Some(verify()), "the two still agree after the edit");
}

/// #134 review: the repository's `info/exclude` and `info/attributes` are read by this process, so they cannot make the
/// tree id hang (a FIFO with no writer) or read without bound (a link to `/dev/zero`, an oversized file). Each is refused
/// quickly and the tree is not computed (the evidence then reads `unverified`); an ordinary info file is still honored.
#[test]
fn a_hostile_repo_info_file_never_hangs_or_floods_the_tree_id() {
    let t = Tmp::new();
    let (app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    let info = repo.join(".git/info");
    fs::create_dir_all(&info).unwrap();
    // An ordinary exclude is honored: an excluded untracked file does not change the tree.
    let base = app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).expect("tree id");
    fs::write(info.join("exclude"), b"ignored.txt\n").unwrap();
    fs::write(repo.join("ignored.txt"), b"x").unwrap();
    assert_eq!(app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).as_deref(), Some(base.as_str()), "info/exclude is still read");
    fs::remove_file(repo.join("ignored.txt")).unwrap();
    fs::remove_file(info.join("exclude")).unwrap();
    // Each hostile file, in a thread with a deadline: a hang fails the test instead of blocking the suite.
    let within = |what: &str| -> Option<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (b, r) = (app.bridge.clone(), repo.clone());
        std::thread::spawn(move || { let _ = tx.send(b.tree_id(&r, &VERIFY_EXCLUDES)); });
        rx.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| panic!("tree_id hung on {what}"))
    };
    let attrs = info.join("attributes");
    let c = std::ffi::CString::new(attrs.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert_eq!(within("a FIFO with no writer"), None);
    fs::remove_file(&attrs).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &attrs).unwrap();
    assert_eq!(within("a link to /dev/zero"), None);
    fs::remove_file(&attrs).unwrap();
    fs::write(info.join("exclude"), vec![b'#'; 2 << 20]).unwrap();
    assert_eq!(within("an oversized info/exclude"), None);
    fs::remove_file(info.join("exclude")).unwrap();
    assert_eq!(app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).as_deref(), Some(base.as_str()), "and the tree is computed again");
}

#[test]
fn the_tree_id_leaves_out_the_walkthrough_directory_the_evidence_was_written_under_like_the_verifier() {
    let t = Tmp::new();
    let (app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    let custom = repo.join("out/proofs");
    fs::create_dir_all(&custom).unwrap();
    let custom_s = custom.to_string_lossy().into_owned();
    let tree = |ex: &[&str]| app.bridge.tree_id(&repo, ex).expect("tree id");
    let base_custom = tree(&[&custom_s]);
    // The custom directory is inside the repo: the verifier leaves it out, so writing evidence there changes nothing.
    fs::write(custom.join("evidence.json"), b"{}").unwrap();
    assert_eq!(tree(&[&custom_s]), base_custom, "the custom output dir must be excluded like the verifier excludes it");
    // And it is the custom dir that is left out, not the default one: a file under data/walkthroughs now counts.
    fs::create_dir_all(repo.join("data/walkthroughs/x")).unwrap();
    fs::write(repo.join("data/walkthroughs/x/note.txt"), b"real change").unwrap();
    assert_ne!(tree(&[&custom_s]), base_custom, "data/walkthroughs is not the excluded dir for this evidence");
    // Left out by default when no base is known.
    assert_eq!(tree(&VERIFY_EXCLUDES), tree(&["data/walkthroughs"]));
    // A base outside the repo leaves nothing out (the verifier only excludes a directory inside the repository).
    let outside = t.home().join("elsewhere-walkthroughs");
    fs::create_dir_all(&outside).unwrap();
    let outside_s = outside.to_string_lossy().into_owned();
    assert_eq!(tree(&[&outside_s]), tree(&[]));
}

#[test]
fn a_tree_recorded_by_evidence_swapped_in_after_the_green_check_is_never_trusted() {
    let t = Tmp::new();
    let (app, slug, repo, _head) = live_evidence_repo(&t, true, true);
    let ev = repo.join("data/walkthroughs/deliver-20261105-1810/green.json");
    let rec = |tree: &str| serde_json::to_vec(&json!({"git": {"worktreeTree": tree}})).unwrap();
    // Evidence that honestly records the tree it was verified on: current.
    let a = app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).expect("tree A");
    fs::write(&ev, rec(&a)).unwrap();
    assert_eq!(status_of(&app, &slug), "pass");
    // A tracked edit makes tree B; the green check ran on evidence for A, and during that check the file is replaced with
    // unsigned JSON that records B. The verdict is about the bytes read before the check, so B must not be taken from the path.
    fs::write(repo.join("f.txt"), b"edited").unwrap();
    let b = app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).expect("tree B");
    assert_ne!(a, b);
    fs::write(format!("{}.swap-to", ev.display()), rec(&b)).unwrap();
    app.evidence_cache.lock().unwrap().clear();
    let got = status_of(&app, &slug);
    assert_ne!(got, "pass", "a tree read from a file swapped in after the check must not make the evidence current");
    assert_eq!(got, "unverified");
}

#[test]
fn large_evidence_is_bound_by_a_second_read_and_still_reads_current() {
    let t = Tmp::new();
    let (app, slug, repo, _head) = live_evidence_repo(&t, true, true);
    let ev = repo.join("data/walkthroughs/deliver-20261105-1810/green.json");
    let a = app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).expect("tree A");
    // Over the 16 KiB cache-key limit: no key, so the bytes are bound by reading the file again after the check.
    fs::write(&ev, serde_json::to_vec(&json!({"git": {"worktreeTree": a}, "pad": "x".repeat(40_000)})).unwrap()).unwrap();
    assert_eq!(status_of(&app, &slug), "pass");
    fs::write(repo.join("f.txt"), b"edited").unwrap();
    assert_eq!(status_of(&app, &slug), "stale");
}

#[test]
fn evidence_replaced_by_a_fifo_never_blocks_the_list_and_reads_unverified() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let t = Tmp::new();
    let (app, slug, repo, _head) = live_evidence_repo(&t, true, true);
    let ev = repo.join("data/walkthroughs/deliver-20261105-1810/green.json");
    fs::remove_file(&ev).unwrap();
    let c = CString::new(ev.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let (tx, rx) = std::sync::mpsc::channel();
    let app = std::sync::Arc::new(app);
    let a2 = app.clone();
    std::thread::spawn(move || { let _ = tx.send(a2.evidence_list(&slug).map(|v| v["rows"][0]["status"].as_str().unwrap_or("").to_string())); });
    let got = rx.recv_timeout(Duration::from_secs(5));
    // Release a reader stuck in open() so a failing run does not leave the thread behind.
    { use std::os::unix::fs::OpenOptionsExt; let _ = fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&ev); }
    let got = got.expect("evidence_list blocked on a FIFO standing in for the evidence file");
    assert_eq!(got.unwrap(), "unverified");
}

/// A "git" that never answers, to stand in for a slow repo.
fn slow_git(t: &Tmp) -> std::path::PathBuf {
    let p = t.home().join("slow-git.sh");
    fs::write(&p, "#!/bin/sh\nsleep 30\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn a_slow_repo_does_not_eat_a_checks_full_timeout_and_is_not_asked_again_on_the_next_call() {
    let t = Tmp::new();
    let (app, slug, _repo, _head) = live_evidence_repo(&t, true, false);
    let mut app = app;
    app.bridge.git = slow_git(&t);
    app.evidence_timeout = Duration::from_millis(400);
    app.evidence_budget = Duration::from_secs(5);
    let start = std::time::Instant::now();
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(r["rows"][0]["status"], "pass", "the check's verdict stands when git is too slow: {r}");
    assert!(start.elapsed() < Duration::from_millis(3500), "{:?}", start.elapsed());
    // The second call does not pay for the slow repo again.
    let start = std::time::Instant::now();
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(r["rows"][0]["status"], "pass", "{r}");
    assert!(start.elapsed() < Duration::from_millis(300), "second call re-ran the slow git: {:?}", start.elapsed());
}

#[test]
fn checks_run_before_the_repo_scan_so_a_slow_check_gets_its_full_timeout() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let (_a, _s, repo, _h) = live_evidence_repo(&t, true, false);
    let ev = t.home().join("live-ev/green.json");
    let mut live = ev_task(&d, "t1", "done", &["ac"], "green");
    live["evidence"]["path"] = json!(ev.to_string_lossy());
    let (mut app, slug) = campaign_with_tasks(&t, vec![live, ev_task(&d, "t2", "done", &["ac2"], "slow")]);
    lock(&app.runs).insert("run-x".into(), Run { session_id: "s".into(), run_id: "20261105-1230".into(), campaign: slug.clone(), cwd: repo, nonces: Redactor::default() });
    app.bridge.git = slow_git(&t);
    app.evidence_timeout = Duration::from_millis(2500);
    app.evidence_budget = Duration::from_secs(3);
    let r = app.evidence_list(&slug).unwrap();
    // With the scan first, the slow git would have used 2 s and left the check under 1 s of its 2.5 s: it would read "checking".
    assert_eq!(row(&r, "t2", "ac2")["status"], "unverified", "a check that ran its full timeout is unverified, not cut by the budget: {r}");
    assert_eq!(row(&r, "t1", "ac")["status"], "pass", "{r}");
}

#[test]
fn a_repo_git_cannot_read_keeps_the_checks_own_verdict_and_nothing_is_remembered() {
    let t = Tmp::new();
    let (app, slug, _repo, _head) = live_evidence_repo(&t, false, false);
    assert_eq!(status_of(&app, &slug), "pass", "not a git repo: not stale");
    // Git had its full time and could not read it: remembered as unknown, so it is not asked again for a while.
    assert!(lock(&app.worktree_state).values().all(|(_, st)| st.is_none()));
}

/// The promise is the product's own: one `evidence_list` call is bounded by `EVIDENCE_BUDGET`, and a big untracked tree
/// is still read inside it, so the answer is `stale` (the tree id was computed in time), not `unverified` (it ran out).
/// The test measures that number, not a tighter one of its own: alone the call takes about 0.4 s, but in the parallel
/// suite the wall clock also counts the CPU the other tests take, which a fixed 3 s limit kept missing at 3.0 to 3.2 s.
#[test]
fn a_big_untracked_tree_does_not_blow_the_budget() {
    if !have_jq() { eprintln!("skipped: no jq"); return; }
    let t = Tmp::new();
    let (app, slug, repo) = verified_repo(&t);
    assert_eq!(app.evidence_budget, EVIDENCE_BUDGET, "measured against the product's budget");
    let big = repo.join("node_modules_like");
    fs::create_dir_all(&big).unwrap();
    for i in 0..3000 {
        fs::write(big.join(format!("f{i}.js")), b"x").unwrap();
    }
    lock(&app.worktree_state).clear();
    let start = std::time::Instant::now();
    let r = app.evidence_list(&slug).unwrap();
    let took = start.elapsed();
    assert_eq!(r["rows"][0]["status"], "stale", "the tree was read inside the budget: {r}");
    assert!(took < EVIDENCE_BUDGET, "{took:?}");
}

fn detail_fixture(t: &Tmp, nonce: Option<&str>) -> (App, String, std::path::PathBuf) {
    let d = std::path::PathBuf::from("/x");
    let mut task = ev_task(&d, "t1", "failed", &["ac"], "evidence");
    task["report"] = json!({"status": "failed", "summary": format!("tests red {}", nonce.unwrap_or(""))});
    let (app, slug) = campaign_with_tasks(t, vec![task]);
    if let Some(n) = nonce {
        lock(&app.runs).insert("run-x".into(), Run { session_id: "s".into(), run_id: "20261105-1230".into(), campaign: slug.clone(), cwd: t.home().join("repo"), nonces: Redactor::new(Some(n)) });
    }
    let ev = t.home().join(".claude/vajra/campaigns").join(&slug).join("evidence");
    (app, slug, ev)
}

#[test]
fn evidence_detail_returns_each_command_its_exit_code_and_a_failed_ones_output_tail() {
    let t = Tmp::new();
    let (app, slug, ev) = detail_fixture(&t, None);
    fs::write(ev.join("evidence.json"), serde_json::to_vec(&json!({"commands": [
        {"cmd": "npm test", "exit": 1, "log": "cmd-1.log", "passed": false},
        {"cmd": "tsc --noEmit", "exit": 0, "log": "cmd-2.log", "passed": true},
        {"cmd": "evil", "exit": 1, "log": "../escape.log", "passed": false},
    ]})).unwrap()).unwrap();
    fs::write(ev.join("cmd-1.log"), format!("{}\x1b[31mFAIL src/a.test.ts\x1b[0m\n<script>alert(1)</script>\n", "noise\n".repeat(2000))).unwrap();
    fs::write(ev.join("cmd-2.log"), "all green\n").unwrap();
    fs::write(t.home().join(".claude/vajra/campaigns").join(&slug).join("escape.log"), "outside the evidence dir").unwrap();
    let r = app.evidence_detail(&slug, "t1").unwrap();
    let cmds = r["commands"].as_array().unwrap();
    assert_eq!(cmds.len(), 3, "{r}");
    assert_eq!(cmds[0]["cmd"], "npm test");
    assert_eq!(cmds[0]["exit_code"], 1);
    let tail = cmds[0]["output_tail"].as_str().unwrap();
    assert!(tail.contains("FAIL src/a.test.ts") && !tail.contains('\u{1b}'), "escapes stripped: {tail:?}");
    assert!(tail.contains("<script>alert(1)</script>"), "kept as inert text for the UI to render as text");
    assert!(tail.len() <= 4 * 1024 + 16, "tail is bounded: {}", tail.len());
    assert!(cmds[1]["output_tail"].is_null(), "a passing command carries no output");
    assert_eq!(cmds[2]["output_tail"], Value::Null, "a log name that climbs out is never read");
    assert_eq!(r["notes"], "tests red ");
}

#[test]
fn evidence_detail_redacts_a_planted_secret_from_commands_output_and_notes() {
    let t = Tmp::new();
    let secret = "STEERNONCE-9f8e7d6c5b";
    let (app, slug, ev) = detail_fixture(&t, Some(secret));
    fs::write(ev.join("evidence.json"), serde_json::to_vec(&json!({"commands": [
        {"cmd": format!("curl -H 'x: {secret}' host"), "exit": 1, "log": "cmd-1.log", "passed": false},
    ]})).unwrap()).unwrap();
    fs::write(ev.join("cmd-1.log"), format!("token={secret}\n")).unwrap();
    let r = app.evidence_detail(&slug, "t1").unwrap().to_string();
    assert!(!r.contains(secret), "secret leaked: {r}");
    assert!(r.contains("[redacted]"), "{r}");
}

#[test]
fn evidence_detail_bounds_the_evidence_file_and_refuses_a_link() {
    let t = Tmp::new();
    let (app, slug, ev) = detail_fixture(&t, None);
    fs::write(ev.join("evidence.json"), vec![b' '; 70 * 1024]).unwrap();
    let r = app.evidence_detail(&slug, "t1").unwrap();
    assert_eq!(r["truncated"], true, "{r}");
    assert_eq!(r["commands"].as_array().unwrap().len(), 0);
    fs::remove_file(ev.join("evidence.json")).unwrap();
    fs::write(ev.join("real.json"), br#"{"commands":[{"cmd":"x","exit":0}]}"#).unwrap();
    std::os::unix::fs::symlink(ev.join("real.json"), ev.join("evidence.json")).unwrap();
    let r = app.evidence_detail(&slug, "t1").unwrap();
    assert_eq!(r["commands"].as_array().unwrap().len(), 0, "a symlinked evidence file is not read: {r}");
    assert_eq!(code(&app.evidence_detail("../x", "t1").unwrap_err()), "invalid_args");
}

#[test]
fn evidence_list_rejects_a_bad_slug_and_reports_an_unknown_campaign() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(code(&app.evidence_list("../x").unwrap_err()), "invalid_args");
    assert_eq!(code(&app.evidence_list("nope").unwrap_err()), "not_found");
}

#[test]
fn evidence_outside_the_campaign_or_with_a_dotdot_path_is_unverified_without_running_a_check() {
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let mut task = ev_task(&d, "t1", "done", &["ac-1"], "green");
    task["evidence"]["path"] = json!("/tmp/green.json");
    let (app, slug) = campaign_with_tasks(&t, vec![task]);
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "t1", "ac-1")["status"], "unverified", "{r}");
}

#[test]
fn crew_nodes_carry_the_ui_role_name_next_to_the_engine_id() {
    use crate::crew::tree::{Node, NodeKind, Status};
    let n = Node { id: "agent:a1".into(), kind: NodeKind::Round, title: "round 1".into(), engine_id: Some("bhima".into()), status: Status::InProgress, overlays: vec![], provider: None, controls: None, diff: None, tokens: None, children: vec![] };
    let j = node_json(&n, &|_| None);
    assert_eq!(j["role"], "Backend", "{j}");
    assert_eq!(j["engine_id"], "bhima");
    let g = node_json(&Node { engine_id: None, ..n }, &|_| None);
    assert!(g["role"].is_null());
}

// ---------------------------------------------------------------- read_report (held bytes)

fn fnv32(s: &str) -> String {
    let mut h: u32 = 0x811c9dc5;
    for b in s.bytes() {
        h = (h ^ b as u32).wrapping_mul(0x01000193);
    }
    format!("{h:08x}")
}

fn real_campaign_with_report(run: &impl Fn(&[&str]) -> std::process::Output, text: &str) {
    assert!(run(&["create", "real1", "--goal", "g", "--feature", "ac-1|x"]).status.success());
    let b64 = String::from_utf8(
        std::process::Command::new("sh").args(["-c", &format!("printf '%s' '{text}' | openssl base64 -A")]).output().unwrap().stdout,
    )
    .unwrap();
    let saved = run(&["report", "--campaign", "real1", "--bytes", &text.len().to_string(), "--check", &fnv32(&b64), "--base64", &b64]);
    assert!(saved.status.success(), "{}", String::from_utf8_lossy(&saved.stderr));
}

fn camp_file(t: &Tmp, name: &str) -> std::path::PathBuf {
    t.home().join(".claude/vajra/campaigns/real1").join(name)
}

#[test]
fn read_report_returns_the_signed_report() {
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    let r = t.app().read_report("real1").unwrap();
    assert_eq!((r["integrity"].as_str(), r["text"].as_str()), (Some("ok"), Some("Delivered on branch b")), "{r}");
}

#[test]
fn read_report_refuses_a_report_edited_after_it_was_signed() {
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    fs::write(camp_file(&t, "report.md"), "Delivered on branch X").unwrap();
    let r = t.app().read_report("real1").unwrap();
    assert_eq!(r["integrity"], "integrity_failed", "{r}");
    assert!(r.get("text").is_none());
}

/// PR 261 review: the digest covers only the file contents, so an intact signed campaign and report copied into another
/// campaign's folder keep a valid signature. The held read must refuse it because the slug inside isn't the one asked
/// for, and its failure must not be settled back to ok.
#[test]
fn read_report_refuses_an_intact_campaign_copied_into_another_folder() {
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    let (from, to) = (camp_file(&t, ""), t.home().join(".claude/vajra/campaigns/real2"));
    fs::create_dir(&to).unwrap();
    for name in ["campaign.json", "features.json", "progress.md", "state.sig", "report.md"] {
        fs::copy(from.join(name), to.join(name)).unwrap();
    }
    let app = t.app();
    let r = app.read_report("real2").unwrap();
    assert_eq!(r["integrity"], "integrity_failed", "{r}");
    assert!(r.get("text").is_none(), "{r}");
    let badges = with_badges(&app, false);
    let copied = badges["campaigns"].as_array().unwrap().iter().find(|c| c["slug"] == "real2").cloned();
    assert_eq!(copied.map(|c| c["integrity"].clone()), Some(json!("failed")), "{badges}");
    assert_eq!(app.read_report("real1").unwrap()["integrity"], "ok", "the original still reads");
}

#[test]
fn nul_in_report_breaks_hash() {
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "ab");
    fs::write(camp_file(&t, "report.md"), b"a\0b").unwrap();
    assert_eq!(t.app().read_report("real1").unwrap()["integrity"], "integrity_failed");
}

#[test]
fn nul_in_signed_inputs_breaks_the_signature() {
    for name in ["campaign.json", "features.json", "progress.md"] {
        let Some((t, run)) = real_script_home() else { return };
        real_campaign_with_report(&run, "ab");
        let mut b = fs::read(camp_file(&t, name)).unwrap();
        b.insert(b.len() / 2, 0);
        fs::write(camp_file(&t, name), b).unwrap();
        assert_ne!(t.app().read_report("real1").unwrap()["integrity"], "ok", "{name}");
    }
}

#[test]
fn read_report_refuses_a_planted_report_without_a_recorded_hash() {
    let Some((t, run)) = real_script_home() else { return };
    assert!(run(&["create", "real1", "--goal", "g", "--feature", "ac-1|x"]).status.success());
    fs::write(camp_file(&t, "report.md"), "forged delivery report").unwrap();
    let r = t.app().read_report("real1").unwrap();
    assert_eq!(r["integrity"], "no_report", "{r}");
    assert!(r.get("text").is_none());
}

#[test]
fn report_is_symlink_to_valid_report() {
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    let real = camp_file(&t, "report.md");
    let moved = t.home().join("elsewhere.md");
    fs::rename(&real, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &real).unwrap();
    assert_eq!(t.app().read_report("real1").unwrap()["integrity"], "integrity_failed");
}

#[test]
fn files_rewritten_after_read_leave_the_verdict_and_text_on_the_held_bytes() {
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    let root = t.home().join(".claude/vajra/campaigns/real1");
    let between = || {
        for n in ["campaign.json", "features.json", "progress.md", "state.sig", "report.md"] {
            fs::write(root.join(n), b"rewritten after the read").unwrap();
        }
    };
    let r = t.app().read_report_with("real1", &|_| {}, &between).unwrap();
    assert_eq!((r["integrity"].as_str(), r["text"].as_str()), (Some("ok"), Some("Delivered on branch b")), "{r}");
}

#[test]
fn planted_report_swap_during_verify() {
    // Live files are tampered (report changed); a genuine copy is put back only while the check runs. The verdict
    // comes from the bytes read, so the tamper is still seen.
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    let report = camp_file(&t, "report.md");
    let genuine = fs::read(&report).unwrap();
    fs::write(&report, "Delivered on branch X").unwrap();
    let r2 = report.clone();
    let between = move || fs::write(&r2, &genuine).unwrap();
    let r = t.app().read_report_with("real1", &|_| {}, &between).unwrap();
    assert_eq!(r["integrity"], "integrity_failed", "{r}");
}

#[test]
fn duplicate_key_campaign_json_refused() {
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    let f = camp_file(&t, "campaign.json");
    let s = fs::read_to_string(&f).unwrap();
    assert!(s.contains("\"goal\""), "fixture has a goal key");
    fs::write(&f, s.replacen('{', "{\"goal\":\"dup\",", 1)).unwrap(); // goal now appears twice
    assert_eq!(t.app().read_report("real1").unwrap()["integrity"], "integrity_failed");
}

#[test]
fn held_verdict_equals_verify_over_the_tamper_corpus() {
    type Tamper = fn(&std::path::Path);
    let corpus: [(&str, Tamper); 6] = [
        ("clean", |_| {}),
        ("campaign byte", |d| { let f = d.join("campaign.json"); let mut b = fs::read(&f).unwrap(); b.push(b' '); fs::write(f, b).unwrap(); }),
        ("features byte", |d| { let f = d.join("features.json"); let mut b = fs::read(&f).unwrap(); b.push(b' '); fs::write(f, b).unwrap(); }),
        ("progress byte", |d| { let f = d.join("progress.md"); let mut b = fs::read(&f).unwrap_or_default(); b.push(b'x'); fs::write(f, b).unwrap(); }),
        ("sig flipped", |d| { let f = d.join("state.sig"); let s = fs::read_to_string(&f).unwrap(); let c = if s.starts_with('0') { "1" } else { "0" }; fs::write(f, format!("{c}{}", &s[1..])).unwrap(); }),
        ("sig removed", |d| fs::remove_file(d.join("state.sig")).unwrap()),
    ];
    for (name, tamper) in corpus {
        let Some((t, run)) = real_script_home() else { return };
        real_campaign_with_report(&run, "Delivered on branch b");
        tamper(&camp_file(&t, "").parent().unwrap().join("real1"));
        let app = t.app();
        let plain = app.verify_campaign("real1").map(|v| v["ok"] == true).unwrap_or(false);
        let held = app.read_report("real1").unwrap()["integrity"] == "ok";
        assert_eq!(held, plain, "{name}");
    }
}

#[test]
fn read_report_rejects_a_bad_slug_and_reports_a_missing_campaign() {
    let t = Tmp::new();
    assert_eq!(code(&t.app().read_report("../x").unwrap_err()), "invalid_args");
    assert_eq!(code(&t.app().read_report("nope").unwrap_err()), "not_found");
}

#[test]
fn sig_over_256_bytes_is_integrity_failed() {
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    fs::write(camp_file(&t, "state.sig"), vec![b'a'; 300]).unwrap();
    assert_eq!(t.app().read_report("real1").unwrap()["integrity"], "integrity_failed");
}

#[test]
fn verify_digest_never_opens_campaign_dir() {
    // After the read, the campaigns dir is made unreadable: the digest check and the features-def check must not
    // need it, so the verdict and text are unchanged.
    use std::os::unix::fs::PermissionsExt;
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    let dir = t.home().join(".claude/vajra/campaigns");
    let d2 = dir.clone();
    let between = move || fs::set_permissions(&d2, fs::Permissions::from_mode(0o000)).unwrap();
    let r = t.app().read_report_with("real1", &|_| {}, &between);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    let r = r.unwrap();
    assert_eq!((r["integrity"].as_str(), r["text"].as_str()), (Some("ok"), Some("Delivered on branch b")), "{r}");
}

#[test]
fn the_crew_tree_shows_message_pending_and_stopped_by_the_human_from_the_control_ledger() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let cwd = t.0.join("repo");
    fs::create_dir_all(&cwd).unwrap();
    let sub = t.home().join(".claude/projects").join(project_slug(&cwd)).join(sid).join("subagents");
    fs::create_dir_all(sub.join("workflows/wf_1")).unwrap();
    fs::write(sub.join("workflows/wf_1/agent-a2.meta.json"), r#"{"agentType":"vajra:arjuna","description":"d"}"#).unwrap();
    fs::write(sub.join("workflows/wf_1/journal.jsonl"), "{\"type\":\"started\",\"agentId\":\"a2\",\"label\":\"task.t1.r1\",\"phase\":\"Execute\"}\n").unwrap();
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    let overlays = |tree: &Value| -> Vec<String> {
        fn find<'a>(n: &'a Value, id: &str) -> Option<&'a Value> {
            if n["id"] == id { return Some(n) }
            n["children"].as_array()?.iter().find_map(|c| find(c, id))
        }
        find(tree, "agent:a2").map(|n| n["overlays"].as_array().unwrap().iter().map(|o| o.as_str().unwrap().to_string()).collect()).unwrap_or_else(|| panic!("worker missing: {tree}"))
    };
    assert!(overlays(&app.crew("c", "20261105-1230").unwrap()).is_empty());
    app.control_message("a2", "use the kit Button").unwrap();
    assert_eq!(overlays(&app.crew("c", "20261105-1230").unwrap()), vec!["message pending"]);
    app.control_stop("a2", None).unwrap();
    let o = overlays(&app.crew("c", "20261105-1230").unwrap());
    assert!(o.contains(&"stopped by the human".to_string()), "{o:?}");
    app.sup.kill(&stream).unwrap();
}


// ---- review follow-ups: explicit verify vs an in-flight listing check; unreadable campaigns ------------------------

/// First invocation: signal `started`, wait for `go`, then exit 0 (it saw the old, valid state). Any later one exits 3.
fn barrier_campaign_script(t: &Tmp) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let ctl = t.0.join("ctl");
    fs::create_dir_all(&ctl).unwrap();
    let sh = dir.join("vajra-campaign.sh");
    let body = format!(
        "#!/bin/bash\nif mkdir '{c}/first' 2>/dev/null; then\n  touch '{c}/started'\n  while [ ! -e '{c}/go' ]; do sleep 0.05; done\n  exit 0\nfi\necho 'signature INVALID' >&2\nexit 3\n",
        c = ctl.display()
    );
    fs::write(&sh, body).unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    ctl
}

#[test]
fn an_older_listing_check_cannot_overwrite_a_newer_explicit_verify() {
    let t = Tmp::new();
    let ctl = barrier_campaign_script(&t);
    campaign(&t, "c1", None);
    let app = Arc::new(t.app());
    // 1. A listing check starts against valid state and is held at the barrier.
    let a = { let app = app.clone(); std::thread::spawn(move || with_badges(&app, false)) };
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while !ctl.join("started").exists() {
        assert!(std::time::Instant::now() < end, "the listing check never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    // 2. The key is replaced; the user verifies explicitly. It must join the flight, not race past it.
    let b = { let app = app.clone(); std::thread::spawn(move || app.verify_campaign("c1").unwrap()) };
    std::thread::sleep(Duration::from_millis(300));
    assert!(!b.is_finished(), "an explicit verify waits for the campaign's running check, then runs its own");
    // 3. The old check finishes (exit 0), then the explicit one runs and fails.
    fs::write(ctl.join("go"), "").unwrap();
    let listed = a.join().unwrap();
    assert_eq!(listed["campaigns"][0]["integrity"], "ok");
    let v = b.join().unwrap();
    assert_eq!(v["ok"], false, "{v}");
    // 4. The badge shows the newer failure, not the older check's ok.
    assert_eq!(with_badges(&app, false)["campaigns"][0]["integrity"], "failed");
}

#[test]
fn a_campaign_the_reader_cannot_summarise_still_gets_an_integrity_verdict() {
    // campaign.json missing: plain verify exits 3, and the listing must say so instead of leaving the field out.
    let t = Tmp::new();
    fake_campaign_script(&t, 3, "signature INVALID");
    let d = t.home().join(".claude/vajra/campaigns/gone");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("progress.md"), "p").unwrap();
    campaign(&t, "bad", None);
    fs::write(t.home().join(".claude/vajra/campaigns/bad/campaign.json"), "{ truncated").unwrap();
    let l = with_badges(&t.app(), false);
    for s in ["gone", "bad"] {
        let c = l["campaigns"].as_array().unwrap().iter().find(|c| c["slug"] == s).unwrap_or_else(|| panic!("{s} missing: {l}"));
        assert!(c["error"].is_string(), "{s}: {c}");
        assert_eq!(c["integrity"], "failed", "{s}: {c}");
    }
}

#[test]
fn an_unreadable_campaign_whose_check_cannot_run_is_unknown_never_missing() {
    let t = Tmp::new();
    fake_campaign_script(&t, 1, "jq: not found");
    let d = t.home().join(".claude/vajra/campaigns/gone");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("progress.md"), "p").unwrap();
    let l = with_badges(&t.app(), false);
    assert_eq!(l["campaigns"][0]["integrity"], "unknown", "{l}");
}

#[test]
fn a_run_id_recorded_before_a_restart_is_not_issued_again() {
    // Campaign A was resumed in minute M by an earlier app life; it has no `deliver-M` directory. After a restart
    // in the same minute, campaign B must not get M: the Lead's run lookup and MCP binding key on the run id.
    let t = Tmp::new();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    std::fs::create_dir_all(t.0.join("data")).ok();
    let app = t.app();
    let entry = runindex::Entry { campaign: "deliver-old".into(), session_id: sid.into(), run_id: "20261105-1230".into(), cwd: t.0.clone(), lead_session_id: None, provider: None };
    runindex::append(&t.0.join("data").join("runs.jsonl"), &entry).ok();
    let now = 1_793_881_859; // 2026-11-05 12:30:59 UTC, minute 20261105-1230
    let (_, id) = app.fresh_run_id(now).unwrap();
    assert_ne!(id, "20261105-1230", "the persisted id is taken");
}

// ---- review #34 (P2): a report read and the shared integrity cache ----------------------------------------------

#[test]
fn an_older_report_read_cannot_overwrite_a_newer_explicit_verify() {
    // The report-read equivalent of `an_older_listing_check_cannot_overwrite_a_newer_explicit_verify`.
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    let app = t.app();
    let report = camp_file(&t, "report.md");
    // 1. The report read has held valid bytes. 2. While it is paused, the report is tampered with and the user
    // verifies explicitly: that newer check fails and caches "failed".
    let between = || {
        fs::write(&report, "Delivered on branch X").unwrap();
        let v = app.verify_campaign("real1").unwrap();
        assert_eq!(v["ok"], false, "the newer explicit verify sees the tamper: {v}");
    };
    // 3. The older read resumes: its held bytes are genuine, so it returns them...
    let r = app.read_report_with("real1", &|_| {}, &between).unwrap();
    assert_eq!((r["integrity"].as_str(), r["text"].as_str()), (Some("ok"), Some("Delivered on branch b")), "{r}");
    // 4. ...but its older "ok" must not replace the newer failure: the next listing keeps it.
    assert_eq!(with_badges(&app, false)["campaigns"][0]["integrity"], "failed");
}

#[test]
fn a_newer_report_failure_survives_an_older_listing_check_that_finishes_ok() {
    // The reverse order: a listing check starts against valid state and is held; a report read that starts later
    // fails; then the older listing check finishes with exit 0. The badge must keep the newer failure.
    let t = Tmp::new();
    let ctl = barrier_campaign_script(&t);
    campaign(&t, "c1", None); // only campaign.json: the held reader refuses it (required inputs missing)
    let app = Arc::new(t.app());
    let a = { let app = app.clone(); std::thread::spawn(move || with_badges(&app, false)) };
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while !ctl.join("started").exists() {
        assert!(std::time::Instant::now() < end, "the listing check never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(app.read_report("c1").unwrap()["integrity"], "integrity_failed");
    fs::write(ctl.join("go"), "").unwrap();
    assert_eq!(a.join().unwrap()["campaigns"][0]["integrity"], "ok", "the held listing check saw the old state");
    assert_eq!(with_badges(&app, false)["campaigns"][0]["integrity"], "failed");
}

#[test]
fn settle_orders_verdicts_by_ticket_and_never_loses_a_failure() {
    let t = Tmp::new();
    let app = t.app();
    let now = |app: &App| match lock(&app.verdicts).by_slug.get("c") {
        Some(Verdict::Fresh(_, v)) => *v,
        Some(Verdict::Flying(_)) => "flying",
        None => "none",
    };
    let (t1, t2, t3, t4) = (app.ticket(), app.ticket(), app.ticket(), app.ticket());
    assert!(t1 < t2 && t2 < t3 && t3 < t4, "tickets increase");
    app.settle("c", "failed", t2);
    app.settle("c", "ok", t1); // older success after a newer failure: dropped
    assert_eq!(now(&app), "failed");
    app.settle("c", "unknown", t1); // an older "could not run" cannot clear it either
    assert_eq!(now(&app), "failed");
    app.settle("c", "ok", t3); // a newer success replaces it (the repair shows)
    assert_eq!(now(&app), "ok");
    app.settle("c", "failed", t1); // an older failure still lands: fail closed
    assert_eq!(now(&app), "failed");
    app.settle("c", "ok", t4);
    assert_eq!(now(&app), "ok");
}

#[test]
fn a_listing_during_the_report_check_cannot_see_a_partial_success() {
    // review #34 (P2, 54a2df9): "ok" used to be published after the signature and features checks but before the
    // report check, so a listing at that moment reused it for a campaign whose recorded report was edited or
    // deleted (or cleared an already cached failure). Pause exactly there and list.
    for (tamper, cached_failure) in [("edit", false), ("edit", true), ("delete", false), ("delete", true)] {
        let Some((t, run)) = real_script_home() else { return };
        real_campaign_with_report(&run, "Delivered on branch b");
        let report = camp_file(&t, "report.md");
        if tamper == "edit" {
            fs::write(&report, "Delivered on branch X").unwrap();
        } else {
            fs::remove_file(&report).unwrap();
        }
        let app = t.app();
        if cached_failure {
            assert_eq!(app.verify_campaign("real1").unwrap()["ok"], false);
        }
        let seen = std::cell::RefCell::new(None);
        let seam = |st: &str| {
            if st == "check:report" {
                *seen.borrow_mut() = Some(with_badges(&app, false)["campaigns"][0]["integrity"].clone());
            }
        };
        let r = app.read_report_with("real1", &seam, &|| {}).unwrap();
        let case = format!("{tamper}, cached failure {cached_failure}");
        assert_eq!(r["integrity"], "integrity_failed", "{case}: {r}");
        assert_eq!(seen.into_inner(), Some(json!("failed")), "{case}: the listing at the report check must not see ok");
        assert_eq!(with_badges(&app, false)["campaigns"][0]["integrity"], "failed", "{case}");
    }
}

/// A filter the repo's own config defines, attached to every `.txt` file, that leaves a marker file if it ever runs.
fn plant_filter(repo: &Path, marker: &Path) {
    git_in(repo, &["config", "filter.evil.clean", &format!("sh -c 'touch {}; cat'", marker.display())]);
    fs::write(repo.join(".gitattributes"), b"*.txt filter=evil\n").unwrap();
}

#[test]
fn a_filter_in_the_repos_own_config_never_runs_while_listing_evidence() {
    if !have_jq() { eprintln!("skipped: no jq"); return; }
    let t = Tmp::new();
    let (app, slug, repo) = verified_repo(&t);
    assert_eq!(status_of(&app, &slug), "pass");
    let marker = t.home().join("filter-ran");
    plant_filter(&repo, &marker);
    fs::write(repo.join("f.txt"), b"modified so the clean filter would be applied").unwrap();
    // Listing (twice, with the state cache cleared each time) must not execute the filter...
    let first = status_of(&app, &slug);
    let second = status_of(&app, &slug);
    assert!(!marker.exists(), "the repo-configured clean filter ran during evidence_list");
    // ...and evidence that cannot be compared by tree is not shown as a pass.
    assert_eq!((first.as_str(), second.as_str()), ("unverified", "unverified"));
}

#[test]
fn tree_id_refuses_a_repo_that_configures_a_filter_and_still_serves_one_that_does_not() {
    let t = Tmp::new();
    let (app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    fs::write(repo.join("f.txt"), b"changed").unwrap();
    assert!(!app.bridge.repo_filters(&repo, Duration::from_secs(10)));
    assert!(app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).is_some());
    let marker = t.home().join("filter-ran");
    plant_filter(&repo, &marker);
    assert!(app.bridge.repo_filters(&repo, Duration::from_secs(10)));
    assert!(app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).is_none());
    assert!(!marker.exists(), "tree_id ran the filter");
    // smudge and process are filters too.
    git_in(&repo, &["config", "--unset", "filter.evil.clean"]);
    assert!(!app.bridge.repo_filters(&repo, Duration::from_secs(10)));
    git_in(&repo, &["config", "filter.evil.process", "sh -c true"]);
    assert!(app.bridge.repo_filters(&repo, Duration::from_secs(10)));
}

/// #113 review [P1]: the config is checked once, then `git add` must not read it again. A worker that adds a filter (and
/// the attribute selecting it) after the check and before the add must not get it run by the desktop.
#[test]
fn a_filter_added_between_the_config_check_and_the_add_never_runs() {
    let t = Tmp::new();
    let (app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    fs::write(repo.join("f.txt"), b"changed, so add would clean it").unwrap();
    let marker = t.home().join("filter-ran");
    let (r, m) = (repo.clone(), marker.clone());
    crate::vajra::bridge::BEFORE_ADD.with(|h| *h.borrow_mut() = Some(Box::new(move || plant_filter(&r, &m))));
    let tree = app.bridge.tree_id(&repo, &VERIFY_EXCLUDES);
    crate::vajra::bridge::BEFORE_ADD.with(|h| *h.borrow_mut() = None);
    assert!(!marker.exists(), "tree_id ran a filter added after its config check");
    // The snapshot is of the config as checked: the late filter is not defined in it, so the add stores the raw bytes.
    let want = {
        git_in(&repo, &["config", "--unset", "filter.evil.clean"]);
        app.bridge.tree_id(&repo, &VERIFY_EXCLUDES)
    };
    assert_eq!(tree, want, "the tree is the one of the checked config");
}

/// The private git dir keeps the repo's own `info/exclude` (copied): a file ignored there stays out of the tree, as for
/// verify-work in the repo itself.
#[test]
fn the_repos_info_exclude_still_decides_what_the_tree_leaves_out() {
    let t = Tmp::new();
    let (app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    let before = app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).expect("tree");
    fs::write(repo.join("scratch.log"), b"local only").unwrap();
    assert_ne!(app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).expect("tree"), before, "an untracked file is in the tree");
    let exclude = repo.join(git_in(&repo, &["rev-parse", "--git-path", "info/exclude"]));
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(&exclude, b"*.log\n").unwrap();
    assert_eq!(app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).expect("tree"), before, "ignored by info/exclude, as git add -A does");
}

#[test]
fn big_signed_evidence_is_still_compared_by_tree() {
    if !have_jq() { eprintln!("skipped: no jq"); return; }
    let t = Tmp::new();
    let (app, slug, repo, _head) = live_evidence_repo(&t, true, false);
    // verify-work records the full command string, so a valid signed file can be far over the 16 KiB cache limit.
    verify_work_cmd(&repo, &format!("true # {}", "x".repeat(40_000)));
    let ev = repo.join("data/walkthroughs/green-run/evidence.json");
    assert!(fs::metadata(&ev).unwrap().len() > 16 * 1024, "the fixture must exceed the cache limit");
    set_evidence_path(&t, &slug, &ev);
    assert_eq!(status_of(&app, &slug), "pass", "unchanged since verification");
    // HEAD does not move: only the working tree differs.
    fs::write(repo.join("f.txt"), b"edited, HEAD unchanged").unwrap();
    assert_eq!(status_of(&app, &slug), "stale", "a tracked edit must not hide behind a large evidence file");
    git_in(&repo, &["checkout", "--", "f.txt"]);
    fs::write(repo.join("new.txt"), b"x").unwrap();
    assert_eq!(status_of(&app, &slug), "stale", "an untracked file too");
}

#[test]
fn the_tree_is_computed_from_the_top_level_when_the_run_started_in_a_subdirectory() {
    if !have_jq() { eprintln!("skipped: no jq"); return; }
    let t = Tmp::new();
    let (app, slug, repo, _head) = live_evidence_repo(&t, true, false);
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/a.txt"), b"a").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-q", "-m", "src"]);
    // Evidence is captured from src (the run's cwd), on a tree with an uncommitted edit OUTSIDE src.
    fs::write(repo.join("f.txt"), b"uncommitted root edit").unwrap();
    verify_work(&repo.join("src"));
    set_evidence_path(&t, &slug, &repo.join("src/data/walkthroughs/green-run/evidence.json"));
    for r in lock(&app.runs).values_mut() { r.cwd = repo.join("src"); }
    assert_eq!(status_of(&app, &slug), "pass", "the same tree, compared from a subdirectory, is not stale");
    // An edit in a sibling/root file is seen from the subdirectory too.
    fs::write(repo.join("f.txt"), b"another root edit").unwrap();
    assert_eq!(status_of(&app, &slug), "stale");
}

// ---- #28: the list returns at once; each badge fills in from its own campaign_integrity call --------------------

/// The list as the UI sees it once every badge has filled in: the summaries, then one `campaign_integrity` per slug.
fn with_badges(app: &App, refresh: bool) -> Value {
    let mut l = app.list_campaigns_opt(refresh).unwrap();
    for c in l["campaigns"].as_array_mut().unwrap() {
        let slug = c["slug"].as_str().unwrap().to_string();
        c["integrity"] = app.campaign_integrity(&slug, refresh).unwrap()["integrity"].clone();
    }
    l
}

fn slow_campaign_script(t: &Tmp, secs: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let log = t.0.join("slow.log");
    let sh = dir.join("vajra-campaign.sh");
    fs::write(&sh, format!("#!/bin/bash\necho v >> '{}'\nsleep {secs}\nexit 0\n", log.display())).unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    log
}

#[test]
fn list_campaigns_answers_at_once_with_checking_and_starts_no_verify() {
    let t = Tmp::new();
    let log = slow_campaign_script(&t, "5");
    campaign(&t, "c1", None);
    campaign(&t, "c2", None);
    let started = std::time::Instant::now();
    let l = t.app().list_campaigns().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2), "the listing waited for a verify");
    for c in l["campaigns"].as_array().unwrap() {
        assert_eq!(c["integrity"], "checking", "{c}");
        assert_eq!(c["goal"], "g", "the summary is still there: {c}");
    }
    assert_eq!(runs(&log), 0, "listing must not run the verify script");
}

#[test]
fn a_fresh_cached_verdict_is_listed_and_refresh_lists_checking_again() {
    let t = Tmp::new();
    let log = fake_campaign_script(&t, 0, "");
    campaign(&t, "c1", None);
    let (app, ms) = app_with_clock(&t);
    assert_eq!(app.campaign_integrity("c1", false).unwrap()["integrity"], "ok");
    assert_eq!(app.list_campaigns().unwrap()["campaigns"][0]["integrity"], "ok", "inside the TTL");
    assert_eq!(app.list_campaigns_opt(true).unwrap()["campaigns"][0]["integrity"], "checking", "refresh asks again");
    ms.fetch_add(5_000, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(app.list_campaigns().unwrap()["campaigns"][0]["integrity"], "checking", "an expired verdict is not shown");
    assert_eq!(runs(&log), 1, "listing never verifies");
}

#[test]
fn campaign_integrity_answers_ok_failed_or_unknown_and_refuses_a_bad_slug() {
    for (exit, want) in [(0, "ok"), (3, "failed"), (1, "unknown")] {
        let t = Tmp::new();
        fake_campaign_script(&t, exit, "x");
        campaign(&t, "c1", None);
        let r = t.app().campaign_integrity("c1", false).unwrap();
        assert_eq!((r["slug"].as_str(), r["integrity"].as_str()), (Some("c1"), Some(want)), "exit {exit}: {r}");
    }
    let t = Tmp::new();
    let log = fake_campaign_script(&t, 0, "");
    for bad in ["../x", "", "a b", ".hidden"] {
        assert_eq!(code(&t.app().campaign_integrity(bad, false).unwrap_err()), "invalid_args", "{bad}");
    }
    // A name that looks like an option is a valid id but never reaches the script: it reads unknown.
    assert_eq!(t.app().campaign_integrity("-rf", false).unwrap()["integrity"], "unknown");
    assert_eq!(runs(&log), 0);
}

#[test]
fn a_failed_or_timed_out_verify_is_not_kept_as_a_verdict() {
    let t = Tmp::new();
    let log = fake_campaign_script(&t, 1, "jq: not found");
    campaign(&t, "c1", None);
    let (app, _) = app_with_clock(&t);
    assert_eq!(app.campaign_integrity("c1", false).unwrap()["integrity"], "unknown");
    assert_eq!(app.list_campaigns().unwrap()["campaigns"][0]["integrity"], "checking", "unknown is not listed as a verdict");
    fake_campaign_script(&t, 0, "");
    assert_eq!(app.campaign_integrity("c1", false).unwrap()["integrity"], "ok", "asked again, not served from a cached unknown");
    assert_eq!(runs(&log), 2);
}

#[test]
fn separate_integrity_calls_for_one_campaign_share_one_verify() {
    let t = Tmp::new();
    let log = slow_campaign_script(&t, "0.5");
    campaign(&t, "c1", None);
    let app = t.app();
    let got: Vec<Value> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8).map(|_| s.spawn(|| app.campaign_integrity("c1", false).unwrap()["integrity"].clone())).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(got.iter().all(|v| v == "ok"), "{got:?}");
    assert_eq!(runs(&log), 1, "eight calls, one verify in flight");
}

#[test]
fn integrity_calls_for_many_campaigns_never_run_more_than_four_verifies_at_once() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let log = t.0.join("overlap2.log");
    let sh = dir.join("vajra-campaign.sh");
    fs::write(&sh, format!("#!/bin/bash\necho s >> '{l}'\nsleep 0.4\necho e >> '{l}'\nexit 0\n", l = log.display())).unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    for i in 0..10 {
        campaign(&t, &format!("c{i}"), None);
    }
    let app = t.app();
    let got: Vec<Value> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..10).map(|i| { let app = &app; s.spawn(move || app.campaign_integrity(&format!("c{i}"), false).unwrap()["integrity"].clone()) }).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(got.iter().all(|v| v == "ok"), "{got:?}");
    let (mut cur, mut peak) = (0i32, 0i32);
    for line in fs::read_to_string(&log).unwrap().lines() {
        cur += if line == "s" { 1 } else { -1 };
        peak = peak.max(cur);
    }
    assert!((2..=4).contains(&peak), "peak concurrency {peak}");
}

#[test]
fn a_call_that_cannot_get_a_verify_slot_within_the_budget_reads_unknown_and_is_not_cached() {
    let t = Tmp::new();
    slow_campaign_script(&t, "1.5");
    for i in 0..5 {
        campaign(&t, &format!("c{i}"), None);
    }
    let mut app = t.app();
    app.verify_queue_budget = Duration::from_millis(200);
    let got: Vec<(usize, Value)> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..5).map(|i| { let app = &app; s.spawn(move || (i, app.campaign_integrity(&format!("c{i}"), false).unwrap()["integrity"].clone())) }).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let unknown: Vec<_> = got.iter().filter(|(_, v)| v == "unknown").collect();
    assert_eq!(unknown.len(), 1, "four hold slots, the fifth waits past its budget: {got:?}");
    assert_eq!(got.iter().filter(|(_, v)| v == "ok").count(), 4, "{got:?}");
    let slug = format!("c{}", unknown[0].0);
    assert_eq!(app.campaign_integrity(&slug, false).unwrap()["integrity"], "ok", "the queue timeout was not remembered as a verdict");
}

/// Review of #50: `list_campaigns(refresh=true)` is followed by the hook's `campaign_integrity(slug)` calls, which pass the
/// default `refresh=false`. A forced list refresh must still end in a new verify, not in the cached verdict.
#[test]
fn a_forced_list_refresh_reaches_the_hooks_default_calls_with_a_new_verify() {
    let t = Tmp::new();
    key_dependent_script(&t);
    campaign(&t, "c1", None);
    let key = t.home().join(".claude/vajra/stand-in.key");
    fs::write(&key, "K1").unwrap();
    let (app, _) = app_with_clock(&t);
    assert_eq!(app.campaign_integrity("c1", false).unwrap()["integrity"], "ok");
    fs::write(&key, "K2").unwrap(); // the verifier now says failed; the cached "ok" is 0 ms old
    let l = app.list_campaigns_opt(true).unwrap();
    assert_eq!(l["campaigns"][0]["integrity"], "checking");
    // What useCampaignIntegrity does for each "checking" row: the default refresh=false.
    assert_eq!(app.campaign_integrity("c1", false).unwrap()["integrity"], "failed", "the forced refresh verifies afresh");
    // The new verdict is cached again: further default calls reuse it.
    assert_eq!(app.campaign_integrity("c1", false).unwrap()["integrity"], "failed");
}

/// Review of #50: a forced list refresh that finds a verify already in flight must not be answered by that older
/// flight. The hook's follow-up (default `refresh=false`) has to end in a verify that started after the refresh.
#[test]
fn a_forced_list_refresh_during_a_running_verify_is_answered_by_a_newer_verify() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let sh = dir.join("vajra-campaign.sh");
    // Reads the key when it starts, then takes a while: the verdict reflects the key as of the start.
    let started = t.0.join("verify-started");
    fs::write(&sh, format!("#!/bin/bash\nk=$(cat \"$HOME/.claude/vajra/stand-in.key\" 2>/dev/null)\ntouch '{}'\nsleep 0.8\n[ \"$k\" = K1 ] && exit 0\nexit 3\n", started.display())).unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    campaign(&t, "c1", None);
    let key = t.home().join(".claude/vajra/stand-in.key");
    fs::write(&key, "K1").unwrap();
    let app = t.app();
    std::thread::scope(|s| {
        let old = s.spawn(|| app.campaign_integrity("c1", false).unwrap()["integrity"].clone());
        for _ in 0..500 { // the first verify has read K1 and is running once it says so
            if started.exists() { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(started.exists());
        fs::write(&key, "K2").unwrap();
        assert_eq!(app.list_campaigns_opt(true).unwrap()["campaigns"][0]["integrity"], "checking");
        // What the hook does for the "checking" row.
        assert_eq!(app.campaign_integrity("c1", false).unwrap()["integrity"], "failed", "not the pre-refresh flight's ok");
        assert_eq!(old.join().unwrap(), "ok", "the older flight itself still ends with what it saw");
    });
    // The newer verdict is the one kept.
    assert_eq!(app.campaign_integrity("c1", false).unwrap()["integrity"], "failed");
}

/// Review of #50: the verdict an older flight leaves behind must not be listed as fresh while a forced refresh is pending.
#[test]
fn a_verdict_settled_by_a_pre_refresh_verify_is_not_listed_while_the_refresh_is_pending() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    let started = t.0.join("verify-started2");
    let sh = dir.join("vajra-campaign.sh");
    fs::write(&sh, format!("#!/bin/bash\ntouch '{}'\nsleep 0.5\nexit 0\n", started.display())).unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
    campaign(&t, "c1", None);
    let app = t.app();
    std::thread::scope(|s| {
        let old = s.spawn(|| app.campaign_integrity("c1", false).unwrap()["integrity"].clone());
        for _ in 0..500 {
            if started.exists() { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(started.exists());
        assert_eq!(app.list_campaigns_opt(true).unwrap()["campaigns"][0]["integrity"], "checking");
        assert_eq!(old.join().unwrap(), "ok", "the older flight settles ok after the refresh was asked");
    });
    assert_eq!(app.list_campaigns().unwrap()["campaigns"][0]["integrity"], "checking", "not the pre-refresh ok");
    // The follow-up verify (after the floor) is listed again.
    assert_eq!(app.campaign_integrity("c1", false).unwrap()["integrity"], "ok");
    assert_eq!(app.list_campaigns().unwrap()["campaigns"][0]["integrity"], "ok");
}

#[test]
fn run_overview_scopes_a_campaign_with_two_runs_to_the_current_one() {
    let t = Tmp::new();
    let task = |id: &str, st: &str| json!({"id": id, "title": id, "owner_agent": "bhima", "status": st, "deps": []});
    let (app, slug) = campaign_with_tasks(&t, vec![task("r1.t1", "closed"), task("r2.t1", "in_progress"), task("r2.t2", "pending")]);
    let camp = t.home().join(".claude/vajra/campaigns").join(&slug);
    fs::write(camp.join("progress.md"), "- 2026-11-07T00:00:00Z run r1 round 1: 1/1 criteria passing; x\n- 2026-11-07T00:01:00Z resumed by vajra-deliver run r2\n").unwrap();
    let o = app.run_overview(&slug).unwrap();
    assert_eq!(o["run_id"], "r2", "the Crew link must name the run whose workers these are");
    let ids: Vec<&str> = o["graph"]["tasks"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["r2.t1", "r2.t2"]);
    assert_eq!(o["timeline"]["current"], "Execute", "the previous run's failed round is not carried into the resumed run");
}

#[test]
fn stream_window_serves_only_the_asked_rows_with_the_streams_bounds() {
    let t = Tmp::new();
    let app = t.app();
    for i in 1..=3_000u64 {
        app.bus.push("w-a", &format!("line {i}")).unwrap();
    }
    let newest = app.stream_window("w-a", None, 40, 64 * 1024).unwrap();
    let seqs = |v: &Value| v["lines"].as_array().unwrap().iter().map(|l| l["seq"].as_u64().unwrap()).collect::<Vec<_>>();
    assert_eq!(seqs(&newest), (2_961..=3_000).collect::<Vec<_>>());
    assert_eq!((newest["head_seq"].as_u64(), newest["first_seq"].as_u64()), (Some(3_000), Some(1)));
    assert_eq!((newest["at_end"].as_bool(), newest["at_start"].as_bool(), newest["gap"].as_bool()), (Some(true), Some(false), Some(false)));
    let mid = app.stream_window("w-a", Some(1_500), 40, 64 * 1024).unwrap();
    assert_eq!(seqs(&mid), (1_500..1_540).collect::<Vec<_>>());
    // Ceilings: a caller cannot ask for more than 500 rows, and a bad stream id is refused.
    assert_eq!(app.stream_window("w-a", Some(1), 100_000, usize::MAX).unwrap()["lines"].as_array().unwrap().len(), 500);
    assert_eq!(code(&app.stream_window("../x", None, 10, 10).unwrap_err()), "invalid_args");
    assert_eq!(app.stream_window("w-unknown", None, 10, 10).unwrap()["lines"], json!([]));
}

#[test]
fn a_run_id_with_a_guarded_record_is_never_reissued_after_the_index_is_lost() {
    // `runs.jsonl` is worker-writable. If it is emptied, a restarted app must still not hand out an id whose guarded
    // record (`control/lead/<id>/`) exists: `record_run` would overwrite its session and campaign but keep the old
    // Lead session id and approval-only marker, so the new run would resume another run's Lead.
    let t = Tmp::new();
    let run = "20261106-0911";
    let at = crate::control::time::parse_iso("2026-11-06T09:11:00Z").unwrap() as u64;
    {
        let app = t.app();
        app.record_run(run, &t.0, "0f8fad5b-d9cb-469f-a165-70867728950e", "deliver-x", true, at as i64).unwrap();
    }
    let _ = std::fs::remove_file(t.0.join("data/runs.jsonl"));
    let app = t.app();
    let (_, id) = app.fresh_run_id(at).unwrap();
    assert_ne!(id, run, "an id with a guarded record is taken");
}

#[test]
fn an_exhausted_run_id_search_never_falls_back_to_a_guarded_id() {
    // Review of #46 (P1): the guarded record holds the current minute and a forged index holds every other candidate
    // minute. The search must fail closed, never reissue the guarded id through a fallback.
    let t = Tmp::new();
    let run = "20261106-0911";
    let at = crate::control::time::parse_iso("2026-11-06T09:11:00Z").unwrap() as u64;
    {
        let app = t.app();
        app.record_run(run, &t.0, "0f8fad5b-d9cb-469f-a165-70867728950e", "deliver-x", true, at as i64).unwrap();
    }
    let index = t.0.join("data/runs.jsonl");
    let _ = std::fs::remove_file(&index);
    for k in 1..120u64 {
        let e = runindex::Entry { campaign: "deliver-forged".into(), session_id: "1f8fad5b-d9cb-469f-a165-70867728950e".into(), run_id: ids::run_id_at(at + 60 * k), cwd: t.0.clone(), lead_session_id: None, provider: None };
        runindex::append(&index, &e).unwrap();
    }
    let app = t.app();
    let got = app.fresh_run_id(at);
    assert_eq!(got.as_ref().map_err(code), Err("run_id_exhausted"), "the guarded id must not be reissued: {got:?}");
    // A launch fails closed too: nothing is spawned and the guarded record is not overwritten.
    assert!(!lock(&app.issued).contains(run));
    let rec = std::fs::read_to_string(t.0.join("data/control/lead").join(run).join("campaign")).unwrap();
    assert_eq!(rec.trim(), "deliver-x");
}

#[test]
fn a_run_started_in_a_subdirectory_is_current_against_evidence_the_real_verify_work_wrote_there() {
    if !have_jq() { eprintln!("skipped: no jq"); return; }
    let t = Tmp::new();
    let (app, slug, repo, _head) = live_evidence_repo(&t, true, false);
    let sub = repo.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("a.txt"), b"a").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-q", "-m", "sub"]);
    // The REAL verify-work, run from the subdirectory: its walkthrough dir is sub/data/walkthroughs and is the one excluded.
    verify_work(&sub);
    let ev = sub.join("data/walkthroughs/green-run/evidence.json");
    assert!(ev.is_file());
    set_evidence_path(&t, &slug, &ev);
    for r in lock(&app.runs).values_mut() { r.cwd = sub.clone(); }
    assert_eq!(status_of(&app, &slug), "pass", "the run's own output under sub/data/walkthroughs is not an edit");
    fs::write(sub.join("data/walkthroughs/green-run/extra.log"), b"more output").unwrap();
    assert_eq!(status_of(&app, &slug), "pass", "nor is later output there");
    // Real edits are still seen, inside the subdirectory and outside it.
    fs::write(sub.join("a.txt"), b"edited").unwrap();
    assert_eq!(status_of(&app, &slug), "stale");
    git_in(&repo, &["checkout", "--", "sub/a.txt"]);
    fs::write(repo.join("f.txt"), b"root edit").unwrap();
    assert_eq!(status_of(&app, &slug), "stale");
}

#[test]
fn no_git_hook_runs_while_the_tree_is_computed_not_even_through_a_repo_configured_hooks_path() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let (app, _slug, repo, _head) = live_evidence_repo(&t, true, false);
    fs::write(repo.join("f.txt"), b"modified so the index is rewritten").unwrap();
    let marker = t.home().join("hook-ran");
    let hook = |dir: &Path| {
        fs::create_dir_all(dir).unwrap();
        let p = dir.join("post-index-change");
        fs::write(&p, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    };
    // 1. The repo's own hooks dir.
    hook(&repo.join(".git/hooks"));
    // Sanity: git itself does run this hook when it writes an index, so the check below can fail.
    git_in(&repo, &["add", "-A"]);
    assert!(marker.exists(), "fixture: the post-index-change hook must fire for a plain git add");
    fs::remove_file(&marker).unwrap();
    fs::write(repo.join("f.txt"), b"modified again").unwrap();
    assert!(app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).is_some());
    assert!(!marker.exists(), "a hook in .git/hooks ran while computing the tree id");
    // 2. A hooks dir selected by the repo's own config (core.hooksPath), as an agent could set it.
    let dir = t.home().join("evil-hooks");
    hook(&dir);
    git_in(&repo, &["config", "core.hooksPath", &dir.to_string_lossy()]);
    fs::write(repo.join("f.txt"), b"modified a third time").unwrap();
    assert!(app.bridge.tree_id(&repo, &VERIFY_EXCLUDES).is_some());
    assert!(!marker.exists(), "a core.hooksPath hook ran while computing the tree id");
    // And through the Run view's own call.
    let _ = status_of(&app, "deliver-20261105-1810");
    assert!(!marker.exists(), "a hook ran during evidence_list");
}

/// #13 item 3: `evidence_request` decides between an archived bundle and a repo path with a lexical `starts_with`, so a
/// path that climbs out of the archive with `..` must never be treated as archived (nor handed to the checker at all).
#[test]
fn evidence_request_refuses_a_path_that_climbs_out_of_the_archive() {
    use crate::vajra::bridge::Request;
    let t = Tmp::new();
    let d = std::path::PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "t1", "done", &["ac-1"], "green")]);
    let archive = app.allow().unwrap().campaigns_dir().join(&slug).join("evidence");
    let task = |p: PathBuf| json!({"evidence": {"path": p, "head": "a".repeat(40)}});
    let inside = app.evidence_request(&slug, &task(archive.join("green.json")));
    assert!(matches!(inside, Some(Request::CheckEvidence { archived: Some(_), repo: None, .. })), "{inside:?}");
    // Lexically under the archive, physically somewhere else.
    for climbing in [archive.join("..").join("..").join("other").join("evidence").join("green.json"), archive.join("..").join("tasks.json")] {
        assert!(app.evidence_request(&slug, &task(climbing.clone())).is_none(), "{}", climbing.display());
    }
}

// ---------------------------------------------------------------- verify reasons (report and evidence)

fn campaign_script_body(t: &Tmp, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let sh = t.home().join(".claude/skills/vajra/scripts/vajra-campaign.sh");
    fs::write(&sh, format!("#!/bin/bash\n{body}\n")).unwrap();
    fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A signed real campaign, then `break_it` damages the install or the files; returns `read_report`'s answer.
fn report_after(timeout_ms: Option<u64>, break_it: impl Fn(&Tmp)) -> Option<Value> {
    let (t, run) = real_script_home()?;
    real_campaign_with_report(&run, "Delivered on branch b");
    break_it(&t);
    let mut app = t.app();
    if let Some(ms) = timeout_ms {
        app.verify_timeout = Duration::from_millis(ms);
    }
    Some(app.read_report("real1").unwrap())
}

#[test]
fn report_unknown_says_spawn_failed_when_the_script_is_missing() {
    let Some(r) = report_after(None, |t| fs::remove_file(t.home().join(".claude/skills/vajra/scripts/vajra-campaign.sh")).unwrap()) else { return };
    assert_eq!(r["integrity"], "unknown", "the old field stays: {r}");
    assert_eq!(r["reason"]["code"], "spawn_failed", "{r}");
}

#[test]
fn report_unknown_says_bad_exit_with_the_exit_code_and_the_scripts_message() {
    let Some(r) = report_after(None, |t| campaign_script_body(t, "echo 'verify-digest exploded' >&2\nexit 7")) else { return };
    assert_eq!(r["integrity"], "unknown", "{r}");
    assert_eq!(r["reason"]["code"], "bad_exit", "{r}");
    assert_eq!(r["reason"]["exit_code"], 7, "{r}");
    assert!(r["reason"]["detail"].as_str().unwrap().contains("exploded"), "{r}");
}

#[test]
fn report_unknown_says_timeout_when_the_check_overruns() {
    let Some(r) = report_after(Some(300), |t| campaign_script_body(t, "sleep 30")) else { return };
    assert_eq!(r["integrity"], "unknown", "{r}");
    assert_eq!(r["reason"]["code"], "timeout", "{r}");
}

#[test]
fn report_unknown_says_oversize_when_the_report_is_over_its_cap() {
    let Some(r) = report_after(None, |t| fs::write(camp_file(t, "report.md"), vec![b'x'; 70 * 1024]).unwrap()) else { return };
    assert_eq!(r["integrity"], "unknown", "{r}");
    assert_eq!(r["reason"]["code"], "oversize", "{r}");
    assert_eq!(r["reason"]["detail"], "report.md", "{r}");
}

#[test]
fn report_unknown_says_io_error_when_a_campaign_file_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt;
    // Root can read a mode-000 file, so this case only means something for an ordinary user.
    if unsafe { libc::getuid() } == 0 {
        return;
    }
    let Some(r) = report_after(None, |t| fs::set_permissions(camp_file(t, "progress.md"), fs::Permissions::from_mode(0o000)).unwrap()) else { return };
    assert_eq!(r["integrity"], "unknown", "{r}");
    assert_eq!(r["reason"]["code"], "io_error", "{r}");
    assert!(r["reason"].get("detail").is_none(), "no OS error text, it carries paths: {r}");
}

#[test]
fn bridge_failures_map_to_fixed_codes() {
    use crate::vajra::bridge::BridgeError;
    let spawn = BridgeError::Spawn(std::io::Error::from(std::io::ErrorKind::NotFound));
    assert_eq!(bridge_failure(&spawn), "spawn_failed");
    assert_eq!(bridge_failure(&BridgeError::Invalid("jq not found".into())), "jq_missing");
    assert_eq!(bridge_failure(&BridgeError::Invalid("bad name: \"x\"".into())), "io_error");
}

#[test]
fn reason_text_is_bounded_cleaned_and_free_of_the_home_path() {
    let home = Path::new("/Users/someone");
    let raw = format!("line one\x1b[31m /Users/someone/.claude/vajra/.hmac-key {}\nsecond line", "y".repeat(500));
    let d = reason_detail(&raw, home);
    assert!(d.chars().count() <= 200, "{}", d.len());
    assert!(!d.contains('\x1b') && !d.contains('\n'), "{d:?}");
    assert!(!d.contains("/Users/someone"), "{d}");
    assert!(d.starts_with("line one"), "{d}");
}

#[test]
fn report_reason_text_has_no_home_path() {
    let Some((t, run)) = real_script_home() else { return };
    real_campaign_with_report(&run, "Delivered on branch b");
    campaign_script_body(&t, "echo \"cannot open $HOME/.claude/vajra/x\" >&2\nexit 9");
    let r = t.app().read_report("real1").unwrap();
    let d = r["reason"]["detail"].as_str().unwrap();
    assert_eq!(d, "cannot open ~/.claude/vajra/x", "{r}");
}

#[test]
fn evidence_without_a_registered_run_says_no_run_registered() {
    let t = Tmp::new();
    let d = PathBuf::from("/x");
    let mut task = ev_task(&d, "t1", "done", &["ac-1"], "green");
    task["evidence"]["path"] = json!("/tmp/green.json"); // live evidence, not an archived bundle
    let (app, slug) = campaign_with_tasks(&t, vec![task]);
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "t1", "ac-1")["status"], "unverified", "the old field stays: {r}");
    assert_eq!(row(&r, "t1", "ac-1")["why"]["code"], "no_run_registered", "{r}");
}

#[test]
fn evidence_that_climbs_out_says_outside_campaign() {
    let t = Tmp::new();
    let d = PathBuf::from("/x");
    let mut task = ev_task(&d, "t1", "done", &["ac-1"], "green");
    task["evidence"]["path"] = json!("/tmp/../etc/green.json");
    let (app, slug) = campaign_with_tasks(&t, vec![task]);
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "t1", "ac-1")["why"]["code"], "outside_campaign", "{r}");
}

#[test]
fn evidence_keeps_the_scripts_reason_when_the_check_is_not_green() {
    let t = Tmp::new();
    let d = PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "t2", "done", &["ac-3"], "red")]);
    let r = app.evidence_list(&slug).unwrap();
    let w = &row(&r, "t2", "ac-3")["why"];
    assert_eq!((w["code"].as_str(), w["detail"].as_str()), (Some("refused"), Some("a check failed")), "{r}");
}

#[test]
fn evidence_says_bad_exit_when_the_check_itself_fails() {
    let t = Tmp::new();
    let d = PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "t4", "done", &["ac-5"], "boom")]);
    let r = app.evidence_list(&slug).unwrap();
    let w = &row(&r, "t4", "ac-5")["why"];
    assert_eq!((w["code"].as_str(), w["exit_code"].as_i64(), w["detail"].as_str()), (Some("bad_exit"), Some(1), Some("unreadable")), "{r}");
}

#[test]
fn evidence_says_timeout_for_a_check_that_ran_out_its_time() {
    let t = Tmp::new();
    let d = PathBuf::from("/x");
    let (mut app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "s1", "done", &["ac"], "slow")]);
    app.evidence_timeout = Duration::from_millis(400);
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "s1", "ac")["why"]["code"], "timeout", "{r}");
}

#[test]
fn evidence_says_spawn_failed_when_the_check_script_is_not_installed() {
    let t = Tmp::new();
    let d = PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "t1", "done", &["ac-1"], "green")]);
    fs::remove_file(t.home().join(".claude/skills/vajra/scripts/vajra_tasks.py")).unwrap();
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "t1", "ac-1")["status"], "unverified", "{r}");
    assert_eq!(row(&r, "t1", "ac-1")["why"]["code"], "spawn_failed", "{r}");
}

#[test]
fn evidence_why_survives_the_verdict_cache_and_is_absent_for_other_statuses() {
    let t = Tmp::new();
    let d = PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "t1", "done", &["ac-1"], "green"), ev_task(&d, "t2", "done", &["ac-3"], "red"), ev_task(&d, "t3", "in_progress", &["ac-4"], "")]);
    for _ in 0..2 {
        let r = app.evidence_list(&slug).unwrap();
        assert_eq!(row(&r, "t2", "ac-3")["why"]["code"], "refused", "the second call answers from the cache and still says why: {r}");
        assert!(row(&r, "t1", "ac-1").get("why").is_none_or(Value::is_null), "{r}");
        assert!(row(&r, "t3", "ac-4").get("why").is_none_or(Value::is_null), "{r}");
    }
}

#[test]
fn report_unknown_says_jq_missing_before_the_digest_script_runs() {
    // The campaign script dies on a missing jq before it dispatches verify-digest, so the digest step must not be the one to find out.
    let (t, run) = match real_script_home() { Some(x) => x, None => return };
    real_campaign_with_report(&run, "Delivered on branch b");
    let marker = t.0.join("ran-script");
    campaign_script_body(&t, &format!("touch '{}'\nexit 0", marker.display()));
    let mut app = t.app();
    app.bridge.jq_candidates.clear(); // no jq on this machine
    let r = app.read_report("real1").unwrap();
    assert_eq!(r["integrity"], "unknown", "{r}");
    assert_eq!(r["reason"]["code"], "jq_missing", "{r}");
    assert!(!marker.exists(), "jq is checked before any script runs");
}

#[test]
fn report_unknown_says_jq_missing_when_the_script_itself_reports_it() {
    // A jq the app found but the script's own PATH did not: the script's "jq is required" is a missing dependency, not a bad exit.
    let Some(r) = report_after(None, |t| campaign_script_body(t, "echo 'vajra-campaign: jq is required' >&2\nexit 1")) else { return };
    assert_eq!(r["integrity"], "unknown", "{r}");
    assert_eq!(r["reason"]["code"], "jq_missing", "{r}");
}

#[test]
fn report_unknown_says_oversize_when_the_scripts_output_hits_the_cap() {
    // Output cut at the bridge's cap is not a verifier failure: the exit code and the partial text say nothing reliable.
    let Some(r) = report_after(None, |t| campaign_script_body(t, "head -c 2200000 /dev/zero | tr '\\0' 'x'\nexit 7")) else { return };
    assert_eq!(r["integrity"], "unknown", "{r}");
    assert_eq!(r["reason"]["code"], "oversize", "{r}");
    assert!(r["reason"].get("exit_code").is_none(), "no exit code is reported for a cut run: {r}");
    assert!(r["reason"]["detail"].as_str().is_some_and(|d| d.contains("output")), "{r}");
}

#[test]
fn a_cut_verify_digest_that_exits_3_is_unknown_not_a_tamper() {
    let Some(r) = report_after(None, |t| campaign_script_body(t, "head -c 2200000 /dev/zero | tr '\\0' 'x'\nexit 3")) else { return };
    assert_eq!(r["integrity"], "unknown", "a cut exit 3 is not a tamper: {r}");
    assert_eq!(r["reason"]["code"], "oversize", "{r}");
}

#[test]
fn report_unknown_says_oversize_when_only_stderr_hits_the_cap() {
    let Some(r) = report_after(None, |t| campaign_script_body(t, "head -c 2200000 /dev/zero | tr '\\0' 'x' >&2\nexit 7")) else { return };
    assert_eq!(r["reason"]["code"], "oversize", "{r}");
}

#[test]
fn evidence_cut_output_that_still_parses_as_green_is_oversize_not_a_verdict() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let d = PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "t1", "done", &["ac-1"], "green")]);
    let py = t.home().join(".claude/skills/vajra/scripts/vajra_tasks.py");
    fs::write(&py, "#!/usr/bin/env python3\nimport sys\nsys.stdout.write('{\"green\": true}')\nsys.stderr.write('x' * 2200000)\nsys.exit(0)\n").unwrap();
    fs::set_permissions(&py, fs::Permissions::from_mode(0o755)).unwrap();
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "t1", "ac-1")["status"], "unverified", "{r}");
    assert_eq!(row(&r, "t1", "ac-1")["why"]["code"], "oversize", "{r}");
}

#[test]
fn evidence_says_oversize_when_the_check_output_hits_the_cap() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let d = PathBuf::from("/x");
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(&d, "t1", "done", &["ac-1"], "green")]);
    let py = t.home().join(".claude/skills/vajra/scripts/vajra_tasks.py");
    fs::write(&py, "#!/usr/bin/env python3\nimport sys\nsys.stdout.write('x' * 2200000)\nsys.exit(0)\n").unwrap();
    fs::set_permissions(&py, fs::Permissions::from_mode(0o755)).unwrap();
    let r = app.evidence_list(&slug).unwrap();
    assert_eq!(row(&r, "t1", "ac-1")["status"], "unverified", "{r}");
    assert_eq!(row(&r, "t1", "ac-1")["why"]["code"], "oversize", "{r}");
}

// ------------------------------------------------ output cut at the cap is never interpreted
// Every reader of a bridge `Output` goes through `Output::exit` / `stdout_whole` (or checks `truncated` first). Each test
// below makes the tool print a plausible, parseable answer and then overflow the cap on stderr, so the kept stdout and
// the exit code look right and only `truncated` says otherwise.

/// An executable that prints `answer` on stdout, floods stderr past the cap, and exits with `code`.
fn cut_exe(path: &Path, interpreter_line: &str, answer: &str, code: i32) {
    use std::os::unix::fs::PermissionsExt;
    let body = if interpreter_line.contains("python") {
        format!("{interpreter_line}\nimport sys\nsys.stdout.write({answer:?})\nsys.stderr.write('x' * 2200000)\nsys.exit({code})\n")
    } else {
        format!("{interpreter_line}\nprintf '%s' '{answer}'\nhead -c 2200000 /dev/zero | tr '\\0' 'x' >&2\nexit {code}\n")
    };
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn output_exit_and_stdout_whole_hide_a_cut_or_killed_run() {
    use crate::vajra::bridge::Output;
    let o = |truncated, timed_out| Output { code: Some(0), stdout: "{}".into(), stdout_raw: Vec::new(), stderr: String::new(), truncated, timed_out };
    assert_eq!((o(false, false).exit(), o(false, false).stdout_whole()), (Some(0), Some("{}")));
    // A killed run that still carries a status (3, the tamper code) is not read as that status.
    let killed = Output { code: Some(3), stdout: String::new(), stdout_raw: Vec::new(), stderr: String::new(), truncated: false, timed_out: true };
    assert_eq!(killed.exit(), None);
    for cut in [o(true, false), o(false, true), o(true, true)] {
        assert_eq!((cut.exit(), cut.stdout_whole()), (None, None), "{cut:?}");
    }
}

#[test]
fn a_cut_campaign_verify_that_exits_3_is_unknown_not_failed() {
    let t = Tmp::new();
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    cut_exe(&dir.join("vajra-campaign.sh"), "#!/bin/bash", "", 3);
    let app = t.app();
    assert_eq!(app.integrity_run("deliver-20261105-1810", true).0, "unknown");
}

#[test]
fn a_cut_task_evidence_check_gives_no_code_and_no_result() {
    let t = Tmp::new();
    let (app, slug) = campaign_with_tasks(&t, vec![ev_task(Path::new("/x"), "t1", "done", &["ac-1"], "green")]);
    cut_exe(&t.home().join(".claude/skills/vajra/scripts/vajra_tasks.py"), "#!/usr/bin/env python3", "{\"ok\": true, \"green\": true, \"reasons\": []}", 0);
    let r = app.task(&slug, "t1").unwrap();
    assert_eq!(r["evidence"]["truncated"], true, "{r}");
    assert!(r["evidence"]["code"].is_null() && r["evidence"]["result"].is_null(), "a cut check has no code and no result: {r}");
}

#[test]
fn a_cut_kb_search_returns_no_hits() {
    let t = Tmp::new();
    fs::create_dir_all(t.home().join(".claude/skills/vajra/scripts")).unwrap();
    cut_exe(&t.home().join(".claude/skills/vajra/scripts/vajra_kb.py"), "#!/usr/bin/env python3", "kb-abcdef fact a title\n", 0);
    let app = t.app();
    let r = app.kb_search("q", 5, t.home().to_str().unwrap()).unwrap();
    assert_eq!(r["truncated"], true, "{r}");
    assert!(r["hits"].as_array().unwrap().is_empty() && r["code"].is_null(), "a cut search lists nothing: {r}");
}

#[test]
fn a_cut_git_answer_is_not_a_base_a_head_or_a_worktree_fact() {
    let sha = "a".repeat(40);
    // resolve_base: a 40-hex answer from a cut run is not trusted.
    let t = Tmp::new();
    let mut app = t.app();
    app.bridge.git = t.home().join("cut-git.sh");
    cut_exe(&app.bridge.git, "#!/bin/sh", &sha, 0);
    assert!(app.resolve_base(&t.home(), "main").is_err());
    // worktree_state (evidence staleness) learns nothing from a cut head or status.
    assert_eq!(app.worktree_state(&t.home(), None, std::time::Instant::now() + Duration::from_secs(10)), None);
    // worktree_info: no branch and no base from a cut run.
    let t2 = Tmp::new();
    let (mut app2, _repo, _wt) = crew_fixture(&t2, &|r| r.join(".claude/worktrees/w1"));
    app2.bridge.git = t2.home().join("cut-git.sh");
    cut_exe(&app2.bridge.git, "#!/bin/sh", &sha, 0);
    let i = app2.worktree_info("aa870dd40540481f0").unwrap();
    assert!(i["branch"].is_null() && i["base"].is_null(), "{i}");
}

#[test]
fn a_cut_verify_run_never_resumes_and_a_cut_diff_stays_viewable() {
    let t = Tmp::new();
    let dir = t.home().join(".claude/skills/vajra/scripts");
    fs::create_dir_all(&dir).unwrap();
    for code in [0, 3] {
        cut_exe(&dir.join("vajra-campaign.sh"), "#!/bin/bash", "", code);
        let app = t.app();
        let e = app.verify_campaign("deliver-20261105-1810").unwrap_err();
        assert_eq!(code_of_err(&e), "verify_failed", "a cut exit {code} is neither ok nor a signature failure: {e}");
    }
    // diff stays viewable: a cut `git diff` keeps its code and partial text and says `truncated`, for the UI's notice.
    let mut app = t.app();
    // A real repo, so the isolated call finds a work tree (#299: found without running git) before the cut git runs.
    git_in(&t.home(), &["init", "-q"]);
    app.bridge.git = t.home().join("cut-git.sh");
    cut_exe(&app.bridge.git, "#!/bin/sh", "diff --git a/f b/f\n", 0);
    let d = app.diff(t.home().to_str().unwrap(), "main").unwrap();
    assert_eq!((d["truncated"].clone(), d["code"].clone()), (json!(true), json!(0)), "{d}");
    assert!(d["diff"].as_str().unwrap().starts_with("diff --git"), "{d}");
}

fn code_of_err(v: &Value) -> &str {
    v["error"].as_str().unwrap_or("")
}

/// ADR-15 2.6 step 1: with two runs live, each keeps its own control session, and the end of one ends only its own.
#[test]
fn two_live_runs_keep_their_own_control_sessions_and_reap_independently() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo");
    let (a, b) = ("1b4e28ba-2fa1-41d2-883f-0016d3cca427", "0f8fad5b-d9cb-469f-a165-70867728950e");
    for (sid, run, argv) in [(a, "20261108-0900", vec!["true".to_string()]), (b, "20261108-0901", vec!["sleep".into(), "5".into()])] {
        let stream = format!("run-{sid}");
        app.sup.spawn(&stream, SpawnSpec { argv, cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
        lock(&app.runs).insert(stream, Run { session_id: sid.into(), run_id: run.into(), campaign: format!("c-{run}"), cwd: cwd.clone(), nonces: Redactor::default() });
        lock(&app.control).start_session(sid, run).unwrap();
    }
    let nb = lock(&app.control).nonce(b).unwrap().to_string();
    assert_ne!(lock(&app.control).nonce(a).unwrap(), nb);
    app.sup.wait(&format!("run-{a}"), Duration::from_secs(5)).unwrap();
    app.reap_runs();
    let svc = lock(&app.control);
    assert!(!svc.has_session(a), "the exited run's session ended");
    assert_eq!(svc.nonce(b), Some(nb.as_str()), "the live run's session is untouched");
    drop(svc);
    app.refresh_workers(); // every live run is refreshed; must not panic or touch the ended one
    app.sup.kill(&format!("run-{b}")).unwrap();
}

/// Two folders, each its own project (a `.git` dir), under the test's temp dir.
fn repos(t: &Tmp, names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|n| {
        let d = t.0.join(n);
        fs::create_dir_all(d.join(".git")).unwrap();
        test_project(&t.0.join("data"), &t.home(), &d);
        d
    }).collect()
}

const SIDS: [&str; 3] = ["1b4e28ba-2fa1-41d2-883f-0016d3cca427", "0f8fad5b-d9cb-469f-a165-70867728950e", "7c9e6679-7425-40de-944b-e07fc1f90ae7"];
const RUNS: [&str; 3] = ["20261108-1000", "20261108-1001", "20261108-1002"];

fn sleeper(_: &str) -> Result<Vec<String>, Value> {
    Ok(vec!["sleep".into(), "5".into()])
}

/// ADR-15 D5 and D5a: the app-wide cap still holds, with a reason, whatever project the runs are in. Lowered to 2,
/// two runs in two projects go at once and a third is held until the setting allows it.
#[test]
fn two_projects_run_at_once_and_the_app_cap_holds_a_third() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["one", "two", "three"]);
    assert_eq!(app.run_limits().unwrap()["max_runs"], caps::DEFAULT_MAX_RUNS, "6 by default");
    app.set_run_limits(2).unwrap();
    // Two workers each, so the worker ceiling is not what holds the third run.
    let go = |i: usize, repo: &Path| app.launch_kind(SIDS[i], RUNS[i], &format!("c{i}"), repo, sleeper, false, true, Engine::Claude, 2);
    go(0, &r[0]).unwrap();
    go(1, &r[1]).unwrap();
    assert_eq!(app.active_run_count(), 2);
    {
        let svc = lock(&app.control);
        assert!(svc.has_session(SIDS[0]) && svc.has_session(SIDS[1]));
        assert_ne!(svc.nonce(SIDS[0]), svc.nonce(SIDS[1]));
        assert!(caps::project_key(&r[0]) != caps::project_key(&r[1]));
    }
    let held = go(2, &r[2]).unwrap_err();
    assert_eq!((code(&held), held["reason"].as_str()), ("run_held", Some("app_runs_full")), "{held}");
    assert!(held["detail"].as_str().is_some_and(|d| d.contains("the most the app runs at once (2)")), "{held}");
    assert!(!lock(&app.control).has_session(SIDS[2]), "a held start takes no control session");
    assert_eq!(app.active_run_count(), 2, "nothing running was stopped");
    assert_eq!(code(&app.set_run_limits(caps::MAX_MAX_RUNS + 1).unwrap_err()), "invalid_input");
    assert_eq!(code(&app.set_run_limits(0).unwrap_err()), "invalid_input");
    assert_eq!(app.set_run_limits(3).unwrap()["max_runs"], 3);
    go(2, &r[2]).unwrap();
    assert_eq!(app.active_run_count(), 3);
    // A lower cap never stops running work; it only holds new starts.
    app.set_run_limits(1).unwrap();
    assert_eq!(app.active_run_count(), 3);
    for s in SIDS {
        app.sup.kill(&format!("run-{s}")).unwrap();
    }
}

/// #176 review: a core run recorded started whose lead then fails to launch is recorded ended at once (`lead_lost`,
/// `start_failed`), so the next start's reconcile does not take it for a crash and call it `app_restarted`. The launch
/// fails before any harness runs: the lead's folder is taken by a file.
#[test]
fn a_core_run_whose_lead_fails_to_launch_is_recorded_ended_not_left_for_the_crash_reconcile() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["one"]);
    let p = app.launch_project(&r[0]).unwrap().1.id;
    let run = "20261112-0940";
    let seats = json!({"seats": [{"seat": "lead", "account": "codex"}, {"slot": "w1", "role": "backend", "account": "codex"}],
        "evidence_trust": "outside_guard", "campaign_slug": format!("deliver-{run}-og")});
    app.record_run_seats(run, &seats).unwrap();
    let runs = t.0.join("data/runs");
    fs::create_dir_all(runs.join(run)).unwrap();
    fs::write(runs.join(run).join("lead"), "not a folder").unwrap();
    let input = crate::sessions::argv::RunInput {
        ask: "a test ask long enough".into(), max_rounds: 1, base: "0123456789abcdef0123456789abcdef01234567".into(), max_in_flight: 1, campaign: None, provider: None,
    };
    let e = app.start_lead_run(&p, input, r[0].to_str().unwrap(), run).unwrap_err();
    assert_eq!(code(&e), "lead_failed", "{e}");
    assert!(runs.join(run).join("core.json").is_file(), "the start was recorded first");
    // The production launch attaches the run's hash-chained log before the protocol is shared (#301 review): its
    // per-worker and run token receipts are written there, and the UI reads them from it.
    let first = app.run_log_since(run, 0, 10);
    assert_eq!(first["entries"][0]["kind"], "run_started", "the launch attached the run log: {first}");
    let ended: Value = serde_json::from_slice(&fs::read(runs.join(run).join("ended.json")).expect("the failed start is closed")).unwrap();
    assert_eq!((ended["status"].as_str(), ended["reason"].as_str()), (Some("lead_lost"), Some(super::lead_start::START_FAILED)));
    let left = super::recover::reconcile(&t.0.join("data"), &crate::owned::Ledger::new(crate::owned::ledger_path(&t.0.join("data"))));
    assert!(left.runs.is_empty(), "the reconcile has nothing to call app_restarted: {:?}", left.runs);
    assert_eq!(app.active_run_count(), 0, "nothing was left counted in the caps");
}

/// 6i: Start builds the run's gate with its delivery phase from `seats.json`'s evidence trust and campaign. A seats
/// file without them can't be delivered, so the run never starts: refused before any lead launches, and recorded
/// ended rather than left for the crash reconcile.
#[test]
fn a_core_run_whose_seats_name_no_evidence_trust_never_starts() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["one"]);
    let p = app.launch_project(&r[0]).unwrap().1.id;
    for (run, extra) in [("20261112-0941", json!({"campaign_slug": "deliver-20261112-0941"})), ("20261112-0942", json!({"evidence_trust": "guarded"}))] {
        let mut seats = json!({"seats": [{"seat": "lead", "account": "codex"}, {"slot": "w1", "role": "backend", "account": "codex"}]});
        seats.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        app.record_run_seats(run, &seats).unwrap();
        let input = crate::sessions::argv::RunInput {
            ask: "a test ask long enough".into(), max_rounds: 1, base: "0123456789abcdef0123456789abcdef01234567".into(), max_in_flight: 1, campaign: None, provider: None,
        };
        let e = app.start_lead_run(&p, input, r[0].to_str().unwrap(), run).unwrap_err();
        assert_eq!(code(&e), "io", "{e}");
        assert!(e["detail"].as_str().unwrap().contains("name no"), "{e}");
        let runs = t.0.join("data/runs");
        let ended: Value = serde_json::from_slice(&fs::read(runs.join(run).join("ended.json")).expect("closed")).unwrap();
        assert_eq!(ended["status"], "lead_lost");
        assert!(!runs.join(run).join("lead").exists(), "no lead was launched");
    }
    assert_eq!(app.active_run_count(), 0);
}

/// #175 review, revised by ADR-15 D5a: a core run (a seated proposal's, under its lead) counts in the app-wide run caps
/// beside classic runs. Neither kind holds the other in the same project any more; the app-wide cap counts both
/// kinds. A core run's count is released when it ends.
#[test]
fn core_and_classic_runs_share_the_run_caps() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["one", "two", "three"]);
    let id = |repo: &Path| app.launch_project(repo).unwrap().1.id;
    let p0 = id(&r[0]);
    let input = || crate::sessions::argv::RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "main".into(), max_in_flight: 2, campaign: None, provider: None };
    let held = |e: Value| (code(&e).to_string(), e["reason"].as_str().unwrap_or_default().to_string());
    app.set_run_limits(3).unwrap();

    // A live core run in project one.
    app.hold_core_run("20261112-0900", &p0, 2);
    assert_eq!(app.active_run_count(), 1);
    // core/core: a second seated start in the same project passes the caps (it fails later here only because this test
    // recorded no seats for it).
    let e = app.start_lead_run(&p0, input(), r[0].to_str().unwrap(), "20261112-0901").unwrap_err();
    assert_ne!(code(&e), "run_held", "another core run in the project never holds it: {e}");
    // core/classic: a classic start in that project starts.
    let classic = |i: usize, repo: &Path| app.launch_kind(SIDS[i], RUNS[i], &format!("c{i}"), repo, sleeper, false, true, Engine::Claude, 2);
    classic(0, &r[0]).expect("a classic run beside a core run in one project");
    classic(1, &r[1]).unwrap();
    assert_eq!(app.active_run_count(), 3);
    // The app cap (3 here) counts both kinds: a fourth start is held, in any project.
    let fourth = held(classic(2, &r[0]).unwrap_err());
    assert_eq!(fourth, ("run_held".to_string(), "app_runs_full".to_string()));
    // The core run ends: its count is released, and the start goes.
    app.end_core_run("20261112-0900");
    assert_eq!(app.active_run_count(), 2);
    classic(2, &r[2]).unwrap();
    for s in &SIDS {
        app.sup.kill(&format!("run-{s}")).unwrap();
    }
}

/// ADR-15 D5: the worker ceiling (24) counts every concurrent run's maxInFlight, in any project or the same one; a lone
/// run is never held by it.
#[test]
fn the_worker_ceiling_holds_a_second_run_that_would_go_over() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["one", "two"]);
    assert_eq!(caps::WORKER_CEILING, 24);
    app.launch_kind(SIDS[0], RUNS[0], "c0", &r[0], sleeper, false, true, Engine::Claude, 16).unwrap();
    let held = app.launch_kind(SIDS[1], RUNS[1], "c1", &r[1], sleeper, false, true, Engine::Claude, 12).unwrap_err();
    assert_eq!(held["reason"], "workers_full", "{held}");
    assert!(held["detail"].as_str().is_some_and(|d| d.contains("to 8 or less")), "{held}");
    let same = app.launch_kind(SIDS[1], RUNS[1], "c1", &r[0], sleeper, false, true, Engine::Claude, 12).unwrap_err();
    assert_eq!(same["reason"], "workers_full", "the ceiling holds in the same project too: {same}");
    app.launch_kind(SIDS[1], RUNS[1], "c1", &r[1], sleeper, false, true, Engine::Claude, 8).unwrap();
    for s in &SIDS[..2] {
        app.sup.kill(&format!("run-{s}")).unwrap();
    }
    // With both ended, a lone run may use more than the ceiling (today's 1 to 16 range).
    app.sup.wait(&format!("run-{}", SIDS[0]), Duration::from_secs(5)).unwrap();
    app.sup.wait(&format!("run-{}", SIDS[1]), Duration::from_secs(5)).unwrap();
    app.launch_kind(SIDS[2], RUNS[2], "c2", &r[0], sleeper, false, true, Engine::Claude, 16).unwrap();
    app.sup.kill(&format!("run-{}", SIDS[2])).unwrap();
}

#[test]
fn a_launched_run_belongs_to_its_projects_director_general() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["alpha", "beta"]);
    app.launch_kind(SIDS[0], RUNS[0], "c0", &r[0], sleeper, false, true, Engine::Claude, 2).unwrap();
    app.launch_kind(SIDS[1], RUNS[1], "c1", &r[1], sleeper, false, true, Engine::Claude, 2).unwrap();
    let (pa, pb) = (test_project(&t.0.join("data"), &t.home(), &r[0]), test_project(&t.0.join("data"), &t.home(), &r[1]));
    assert_ne!(pa, pb);
    assert_eq!(std::fs::read_to_string(t.0.join("data/control/lead").join(RUNS[0]).join("project")).unwrap(), pa, "pinned in the guarded record");
    {
        let mut svc = lock(&app.control);
        svc.set_generation(&pa, 1).unwrap();
        let idle = test_project(&t.0.join("data"), &t.home(), &t.0.join("gamma"));
        svc.set_generation(&idle, 1).unwrap();
        svc.set_generation("k_00000000000000000000000000000000", 1).unwrap();
        for p in [pa.as_str(), idle.as_str(), "k_00000000000000000000000000000000"] {
            svc.begin_owner_turn(p, "01JD0000000000000000000000");
        }
        // Alpha's Director-General has a live session in scope (an unknown worker is "not found"); a project with no
        // live run has none at all (control is off for it), so nothing falls back to every session.
        let msg = json!({"worker": "nobody", "text": "x"});
        assert!(matches!(svc.call_tool_for_project(&pa, 1, "message_worker", &msg), Err(crate::control::service::ControlError::WorkerNotFound)));
        assert!(matches!(svc.call_tool_for_project(&idle, 1, "message_worker", &msg), Err(crate::control::service::ControlError::ControlDisabled)));
        // FG-02c: a stand-in id is no store project, so its calls are refused outright.
        assert!(matches!(svc.call_tool_for_project("k_00000000000000000000000000000000", 1, "message_worker", &msg), Err(crate::control::service::ControlError::ProjectMissing)));
    }
    for s in &SIDS[..2] {
        app.sup.kill(&format!("run-{s}")).unwrap();
    }
}

#[test]
fn terminal_roots_are_the_run_dirs_of_runs_this_app_started_not_the_worker_writable_index() {
    let t = Tmp::new();
    let app = t.app();
    // The fixture's own project (`repo`) is the one registered root; no run has started.
    let project = app.terminal_roots();
    assert_eq!(project.len(), 1, "{project:?}");
    let (a, b) = (t.home().join("repo-a"), t.home().join("repo-b"));
    for (k, cwd) in [("s1", &a), ("s2", &a), ("s3", &b)] {
        lock(&app.runs).insert(k.into(), Run { session_id: k.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    }
    let mut want = vec![a.clone(), b];
    want.extend(project);
    want.sort();
    assert_eq!(app.terminal_roots(), want);
    // A line a worker appends to runs.jsonl names a dir; it grants nothing.
    fs::write(t.0.join("data/runs.jsonl"), format!("{{\"campaign\":\"c\",\"session_id\":\"x\",\"run_id\":\"20261105-1231\",\"cwd\":\"{}\"}}\n", t.home().join("elsewhere").display())).unwrap();
    assert!(!app.terminal_roots().iter().any(|r| r.ends_with("elsewhere")));
}

/// N-03 / V162-3: a registered project opens a terminal before any run started in it. The roots come from the app's
/// project store; a folder that is no project, an archived project, a sibling that shares a prefix, and a root a
/// worker names in the run index stay refused. A worker worktree below a registered root is allowed, as for a run root.
#[test]
fn a_registered_project_opens_a_terminal_with_no_run_and_nothing_else_does() {
    use crate::terminal::policy::place;
    let t = Tmp::new();
    let app = t.app();
    let data = t.0.join("data");
    let repo = t.0.join("repo-p");
    let pid = test_project(&data, &t.home(), &repo);
    assert!(lock(&app.runs).is_empty(), "no run has started");
    let roots = app.terminal_roots();
    assert_eq!(roots.len(), 2, "the fixture's project and this one: {roots:?}");
    assert!(place(&repo, &roots).is_ok(), "the project's own folder opens");
    let wt = repo.join(".claude/worktrees/w1");
    fs::create_dir_all(&wt).unwrap();
    assert!(place(&wt, &roots).is_ok(), "a recorded worker worktree of the project opens");
    // Deeper folders, siblings with a shared prefix and unrelated folders do not.
    let deep = repo.join("src");
    let sibling = t.0.join("repo-p-evil");
    let other = t.0.join("other");
    for d in [&deep, &sibling, &other] {
        fs::create_dir_all(d).unwrap();
        assert!(place(d, &roots).is_err(), "{} must stay refused", d.display());
    }
    // A worker-written index line grants nothing.
    fs::write(data.join("runs.jsonl"), format!("{{\"campaign\":\"c\",\"session_id\":\"x\",\"run_id\":\"20261105-1231\",\"cwd\":\"{}\"}}\n", other.display())).unwrap();
    assert!(place(&other, &app.terminal_roots()).is_err());
    // Putting the project away takes its root away.
    app.projects.archive(&pid, None).unwrap();
    assert_eq!(app.terminal_roots().len(), 1);
    assert!(place(&repo, &app.terminal_roots()).is_err());
}

/// FG-02c (decision Q1, 3.1 test 3 and 3.4 test 18): a run starts only in a project's folder. Elsewhere it is refused
/// with the add action and the folder, and leaves no control session, no stream and no record; an archived project
/// is refused too. A run that starts gets a `kind: run` line in its project's sessions, parented to the orchestrator.
#[test]
fn a_run_starts_only_in_an_active_project_and_is_recorded_under_its_orchestrator() {
    let t = Tmp::new();
    let app = t.app();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let loose = t.0.join("loose");
    fs::create_dir_all(&loose).unwrap();
    let e = app.launch(sid, "20261105-1230", "c", &loose, |_| Ok(vec!["true".into()]), false).unwrap_err();
    assert_eq!((code(&e), e["action"].as_str(), e["path"].as_str()), ("not_a_project", Some("add_project"), loose.to_str()), "{e}");
    assert!(!lock(&app.control).has_session(sid) && lock(&app.runs).is_empty(), "nothing started");
    assert!(!t.0.join("data/control/lead/20261105-1230").exists(), "no run record");
    let archived = test_project(&t.0.join("data"), &t.home(), &loose);
    app.projects.archive(&archived, None).unwrap();
    assert_eq!(code(&app.launch(sid, "20261105-1230", "c", &loose, |_| Ok(vec!["true".into()]), false).unwrap_err()), "project_archived");
    // In the project: pinned, and recorded as a run of its orchestrator.
    let repo = t.0.join("repo");
    let pid = test_project(&t.0.join("data"), &t.home(), &repo);
    app.launch(sid, "20261105-1230", "deliver-x", &repo, |_| Ok(vec!["true".into()]), false).unwrap();
    assert_eq!(fs::read_to_string(t.0.join("data/control/lead/20261105-1230/project")).unwrap(), pid);
    let log = app.projects.sessions(&pid).unwrap().sessions;
    let run = log.iter().find(|s| s.kind == crate::projects::contract::SessionKind::Run).expect("a run line");
    let orch = fs::read_to_string(t.0.join("data/control/projects").join(&pid).join("orchestrator/record")).unwrap();
    assert_eq!((run.run_id.as_deref(), run.campaign.as_deref(), run.parent.as_deref()), (Some("20261105-1230"), Some("deliver-x"), Some(orch.as_str())));
    assert_eq!(run.provider, "claude", "a Claude launch is recorded as claude");
    let _ = app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5));
}

// ---- FG-09: the provider a run starts and resumes on

const PSID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

fn input_for(provider: Option<&str>) -> RunInput {
    RunInput { ask: "do it, please".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: provider.map(str::to_string) }
}

#[test]
fn g12_a_provider_that_is_not_installed_is_refused_and_no_other_one_is_tried() {
    let t = Tmp::new();
    let mut app = t.app();
    app.provider_dirs = Some(vec![t.fake_clis(&["claude"])]); // claude is there, codex is not
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    let e = app.start_run(input_for(Some("codex")), &cwd).unwrap_err();
    assert_eq!(code(&e), "provider_not_installed", "{e}");
    let e = app.resume_run(PSID, "deliver-x", &cwd, Some("codex")).unwrap_err();
    assert_eq!(code(&e), "provider_not_installed", "{e}");
    assert_eq!(app.active_runs().unwrap(), json!({"count": 0, "runs": []}), "nothing was started on claude instead");
    assert!(!t.0.join("data/runs.jsonl").exists());
}

#[test]
fn an_unknown_provider_is_invalid_not_defaulted() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    for bad in ["gemini", "", "Claude", "claude "] {
        let e = app.start_run(input_for(Some(bad)), &cwd).unwrap_err();
        assert_eq!(code(&e), "invalid_args", "{bad:?}: {e}");
    }
}

#[test]
fn a_claude_run_is_recorded_and_offered_for_resume_but_a_codex_run_is_not() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    assert_eq!(app.chosen_engine(None).unwrap(), Engine::Claude, "no preference means claude");
    assert_eq!(app.chosen_engine(Some("codex")).unwrap(), Engine::Codex);
    app.launch_engine(Engine::Claude, PSID, "20261108-1200", "deliver-claude", Path::new(&cwd), |_| Ok(vec!["true".into()]), false, caps::DEFAULT_RUN_WORKERS).unwrap();
    let other = "1a8fad5b-d9cb-469f-a165-70867728950f";
    // `true` exits at once on an idle machine, but under load its PTY can still be open, and a second launch is refused
    // while a run is active. Wait (bounded) for the first run to finish instead of assuming it already has.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while app.active_run_count() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(app.active_run_count(), 0, "the first run never finished");
    app.launch_engine(Engine::Codex, other, "20261108-1201", "deliver-codex", Path::new(&cwd), |_| Ok(vec!["true".into()]), false, caps::DEFAULT_RUN_WORKERS).unwrap();
    let idx = fs::read_to_string(t.0.join("data/runs.jsonl")).unwrap();
    assert!(idx.contains("\"provider\":\"codex\""), "the run is still recorded with its provider");
    // The project's session log records each run on the provider it actually launched on (#103 review), not a fixed claude.
    let pid = app.projects.find_by_path(Path::new(&cwd)).unwrap().expect("the run's project").id;
    let log = app.projects.sessions(&pid).unwrap().sessions;
    let run_line = |run: &str| log.iter().find(|s| s.kind == crate::projects::contract::SessionKind::Run && s.run_id.as_deref() == Some(run)).map(|s| s.provider.clone());
    assert_eq!(run_line("20261108-1201").as_deref(), Some("codex"), "the Codex run's session line: {log:?}");
    assert_eq!(run_line("20261108-1200").as_deref(), Some("claude"), "the Claude run's session line: {log:?}");
    let targets = app.resume_targets().unwrap();
    assert_eq!(targets["targets"]["deliver-claude"]["provider"], "claude");
    assert!(targets["targets"].get("deliver-codex").is_none(), "the app-made id means nothing to codex resume: {targets}");
    // A worker rewrites the Codex row to say claude: the guarded record still wins, so it is not offered on Claude.
    let flipped = idx.replace("\"provider\":\"codex\"", "\"provider\":\"claude\"");
    assert_ne!(flipped, idx);
    fs::write(t.0.join("data/runs.jsonl"), flipped).unwrap();
    let targets = app.resume_targets().unwrap();
    assert!(targets["targets"].get("deliver-codex").is_none(), "an edited index row cannot move a Codex run onto Claude: {targets}");
    let e = app.resume_run(other, "deliver-codex", &cwd, Some("claude")).unwrap_err();
    assert_eq!(code(&e), "provider_mismatch", "{e}");
    // And a direct resume of it is refused, never handed to `codex resume <app uuid>`.
    let e = app.resume_run(other, "deliver-codex", &cwd, Some("codex")).unwrap_err();
    assert_eq!(code(&e), "provider_cannot_resume", "{e}");
    // A line written before providers existed reads as claude; an unknown id in the index is not believed.
    let mut f = fs::OpenOptions::new().append(true).open(t.0.join("data/runs.jsonl")).unwrap();
    let line = |c: &str, p: Option<&str>| json!({"campaign": c, "session_id": "2b8fad5b-d9cb-469f-a165-70867728950f", "run_id": "20261108-1202", "cwd": cwd, "provider": p}).to_string();
    std::io::Write::write_all(&mut f, format!("{}\n{}\n", line("old", None), line("forged", Some("evil"))).as_bytes()).unwrap();
    let targets = app.resume_targets().unwrap();
    assert_eq!(targets["targets"]["old"]["provider"], "claude");
    assert_eq!(targets["targets"]["forged"]["provider"], "claude");
}

#[test]
fn provider_list_answers_the_contract_from_the_machines_clis_without_touching_a_real_home() {
    let t = Tmp::new();
    let mut app = t.app();
    app.provider_dirs = Some(vec![t.fake_clis(&["claude"])]);
    let v = app.provider_list().unwrap();
    let l = crate::providers::contract::parse_provider_list(v.to_string().as_bytes()).unwrap();
    let by = |id: &str| l.providers.iter().find(|p| p.id == id).unwrap();
    assert!(by("claude").installed && !by("codex").installed);
    assert_eq!(by("claude").login.state, crate::providers::contract::LoginState::SignedIn);
}

#[test]
fn the_login_check_runs_only_when_provider_list_is_called_and_is_cached_otherwise() {
    let t = Tmp::new();
    let app = t.app();
    let counter = t.0.join("auth-runs");
    let d = t.0.join("counting");
    fs::create_dir_all(&d).unwrap();
    let script = format!("#!/bin/sh\ncase \"$1\" in --version) echo '2.0.1';; auth) echo x >> '{}'; echo '{{\"loggedIn\": true}}';; esac\n", counter.display());
    fs::write(d.join("claude"), script).unwrap();
    fs::set_permissions(d.join("claude"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut app = app;
    app.provider_dirs = Some(vec![d]);
    assert!(app.provider_cached().is_none());
    let runs = || fs::read_to_string(&counter).map(|s| s.lines().count()).unwrap_or(0);
    // Reading state and cache any number of times runs nothing.
    for _ in 0..5 {
        app.project_state("p_x", None).unwrap();
        let _ = app.provider_cached();
    }
    assert_eq!(runs(), 0);
    app.provider_list().unwrap();
    assert_eq!(runs(), 1);
    for _ in 0..5 {
        app.project_state("p_x", None).unwrap();
    }
    assert_eq!(runs(), 1, "no idle work");
    assert_eq!(app.provider_cached().unwrap().providers[0].login.state, crate::providers::contract::LoginState::SignedIn);
}


// ---- #80 review: a run's project is the one pinned at launch, never re-read from the worker-writable `.git`

/// A `.git` the project store accepts (HEAD and objects), and a linked worktree of it with its back-link, as git makes.
fn store_git(dir: &Path) {
    fs::create_dir_all(dir.join(".git/objects")).unwrap();
    fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
}

fn store_worktree(repo: &Path, wt: &Path, name: &str) {
    let gd = repo.join(".git/worktrees").join(name);
    fs::create_dir_all(&gd).unwrap();
    fs::create_dir_all(wt).unwrap();
    fs::write(gd.join("commondir"), "../..\n").unwrap();
    fs::write(gd.join("gitdir"), format!("{}\n", wt.join(".git").display())).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", gd.display())).unwrap();
}

#[test]
fn a_rewritten_active_worktree_git_neither_frees_its_project_nor_holds_another() {
    let t = Tmp::new();
    let app = t.app();
    let (a, b, wt) = (t.0.join("a"), t.0.join("b"), t.0.join("a-wt"));
    store_git(&a);
    store_git(&b);
    store_worktree(&a, &wt, "a-wt");
    let (pa, pb) = (test_project(&t.0.join("data"), &t.home(), &a), test_project(&t.0.join("data"), &t.home(), &b));
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: wt.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: wt.clone(), nonces: Redactor::default() });
    app.record_run("20261105-1230", &wt, sid, "c", true, 1).unwrap(); // pinned to A at launch
    assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some(pa.as_str()));
    // A worker of the active run re-links its worktree to B (a full, back-linked worktree of B).
    store_worktree(&b, &wt, "a-wt");
    assert_eq!(app.projects.find_by_path(&wt).unwrap().map(|p| p.id), Some(pb.clone()), "the rewrite took: the folder now looks like B's");
    assert_eq!(app.launch_project(&wt).unwrap().1.id, pa, "a resume in the worktree keeps A");
    // ADR-15 D5a: no project is held, but the run still belongs to A (its Director-General and the Runs list), never B.
    assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some(pa.as_str()), "the pin stays A");
    let live = app.active_runs().unwrap();
    assert_eq!(live["runs"][0]["project"], pa, "listed under A: {live}");
    app.within_caps(1).expect("nothing is held");
    app.sup.kill(&stream).unwrap();
}

/// #104 review [P1]: two store projects registered as folders of one checkout (neither has its own `.git`) share the
/// checkout's location. Through the launch path (`launch_project`, then the record it writes), a run in A neither holds B
/// nor gives B's launches A's pin, and once both have runs each still launches as itself. A replaced root refuses.
#[test]
fn store_projects_sharing_one_git_location_launch_as_themselves() {
    let t = Tmp::new();
    let app = t.app();
    let c = t.0.join("checkout");
    store_git(&c);
    let (a, b) = (c.join("a"), c.join("b"));
    fs::create_dir_all(b.join("sub")).unwrap();
    fs::create_dir_all(&a).unwrap();
    let (pa, pb) = (test_project(&t.0.join("data"), &t.home(), &a), test_project(&t.0.join("data"), &t.home(), &b));
    let loc = fs::canonicalize(&c).unwrap();
    let (sa, sb) = ("0f8fad5b-d9cb-469f-a165-70867728950e", "1b4e28ba-2fa1-41d2-883f-0016d3cca427");
    // A run of A, launched and running.
    let (la, p) = app.launch_project(&a).unwrap();
    assert_eq!((la.clone(), p.id.clone()), (loc.clone(), pa.clone()));
    app.within_caps(1).unwrap();
    app.record_run_pinned("20261105-1230", &a, &la, Some(&p.id), sa, "c", true, 1).unwrap();
    let stream = format!("run-{sa}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: a.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sa.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: a.clone(), nonces: Redactor::default() });
    // A launch in B is B's, and B is not busy with A's run.
    let (lb, p) = app.launch_project(&b).unwrap();
    assert_eq!((lb.clone(), p.id.clone()), (loc.clone(), pb.clone()), "B's launch is B's, not A's pin at the shared location");
    app.within_caps(1).expect("A's run does not hold B (nor A, D5a)");
    assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some(pa.as_str()), "A's run is pinned to A");
    app.record_run_pinned("20261105-1231", &b, &lb, Some(&p.id), sb, "d", true, 1).unwrap();
    assert_eq!(app.pinned_project("20261105-1231").as_deref(), Some(pb.as_str()), "B's run is pinned to B");
    // Both have runs at the location: neither refuses as inconsistent, and each launches as itself.
    assert_eq!(app.launch_project(&a).unwrap().1.id, pa);
    assert_eq!(app.launch_project(&b).unwrap().1.id, pb);
    assert_eq!(app.launch_project(&b.join("sub")).unwrap().1.id, pb, "a subfolder of B is B's");
    assert_eq!(code(&app.launch_project(&c).unwrap_err()), "not_a_project", "the checkout itself is neither project");
    app.sup.kill(&stream).unwrap();
    // B's folder replaced (moved away, a new directory made in its place): B's pin does not carry to it.
    fs::rename(&b, c.join("b-old")).unwrap();
    fs::create_dir_all(&b).unwrap();
    assert_eq!(code(&app.launch_project(&b).unwrap_err()), "project_membership_inconsistent", "a replaced root refuses");
    assert_eq!(app.launch_project(&a).unwrap().1.id, pa, "A is untouched by it");
    // A pin of a project rooted elsewhere that disagrees with A's claims the whole location (as a worktree's repository
    // would), so A's launches refuse too: fail closed.
    let other = test_project(&t.0.join("data"), &t.home(), &t.0.join("other"));
    app.record_run_pinned("20261105-1232", &a, &loc, Some(&other), "2c8fad5b-d9cb-469f-a165-70867728950e", "e", true, 1).unwrap();
    assert_eq!(code(&app.launch_project(&a).unwrap_err()), "project_membership_inconsistent");
}

/// #104 review [P2]: a pin names a project, not a path. Launch once in a plain project, stop, move its folder away and make
/// a new directory at the same path: neither a start nor a resume there runs under the old project, and nothing of the
/// session's control state changes. A `.git` rewrite in the real folder still keeps the pin; a symlink in its place refuses.
#[test]
fn a_directory_made_where_a_projects_root_was_neither_starts_nor_resumes_under_it() {
    let t = Tmp::new();
    let app = t.app();
    let a = t.0.join("work/a");
    let pa = test_project(&t.0.join("data"), &t.home(), &a);
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let (loc, p) = app.launch_project(&a).unwrap();
    assert_eq!(p.id, pa);
    app.record_run_pinned("20261105-1230", &a, &loc, Some(&p.id), sid, "c", true, 1).unwrap();
    // A `.git` written into the real folder afterwards changes nothing.
    fs::create_dir_all(a.join(".git")).unwrap();
    assert_eq!(app.launch_project(&a).unwrap().1.id, pa, "a .git rewrite keeps the pin");
    fs::remove_dir_all(a.join(".git")).unwrap();
    // The folder is moved away and a different directory is made at its path.
    fs::rename(&a, t.0.join("work/a-old")).unwrap();
    fs::create_dir_all(&a).unwrap();
    assert_eq!(code(&app.launch_project(&a).unwrap_err()), "project_membership_inconsistent", "the location string alone does not authorize it");
    let cwd = a.to_string_lossy().to_string();
    let e = app.resume_run(sid, "c", &cwd, None).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "{e}");
    let input = RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: None };
    assert_eq!(code(&app.start_run(input, &cwd).unwrap_err()), "project_membership_inconsistent");
    assert!(lock(&app.control).nonce(sid).is_none(), "no control session was started or rotated");
    assert!(!app.sup.is_running(&format!("run-{sid}")).unwrap_or(false), "nothing was spawned");
    // A symlink to the original folder in its place is not the recorded root either.
    fs::remove_dir_all(&a).unwrap();
    std::os::unix::fs::symlink(t.0.join("work/a-old"), &a).unwrap();
    assert_eq!(code(&app.launch_project(&a).unwrap_err()), "project_membership_inconsistent", "a symlinked root refuses");
    // Moved back, it is the project's again.
    fs::remove_file(&a).unwrap();
    fs::rename(t.0.join("work/a-old"), &a).unwrap();
    assert_eq!(app.launch_project(&a).unwrap().1.id, pa, "the original folder back in place launches");
}

/// #104 review [P1], nested: a project registered at a folder inside a pinned checkout project is its own once registered.
/// The checkout's pin does not take the inner project's launches, and the checkout's own folders keep the checkout's pin.
#[test]
fn a_store_project_inside_a_pinned_checkout_project_launches_as_itself() {
    let t = Tmp::new();
    let app = t.app();
    let c = t.0.join("checkout");
    store_git(&c);
    let inner = c.join("inner");
    fs::create_dir_all(inner.join("src")).unwrap();
    fs::create_dir_all(c.join("lib")).unwrap();
    let pc = test_project(&t.0.join("data"), &t.home(), &c);
    let (loc, p) = app.launch_project(&inner).unwrap();
    assert_eq!(p.id, pc, "before it is registered, the inner folder is the checkout's");
    app.record_run_pinned("20261105-1230", &inner, &loc, Some(&p.id), "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    let pi = test_project(&t.0.join("data"), &t.home(), &inner);
    assert_eq!(app.launch_project(&inner.join("src")).unwrap().1.id, pi, "registered, the inner folder is its own project");
    assert_eq!(app.launch_project(&c.join("lib")).unwrap().1.id, pc, "the checkout's other folders keep its pin");
    assert_eq!(app.launch_project(&c).unwrap().1.id, pc);
}

#[test]
fn an_active_run_with_no_recorded_project_holds_every_start() {
    let t = Tmp::new();
    let app = t.app();
    let elsewhere = test_project(&t.0.join("data"), &t.home(), &t.0.join("elsewhere"));
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: t.0.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: t.0.clone(), nonces: Redactor::default() });
    let _ = elsewhere;
    let e = app.within_caps(1).unwrap_err();
    assert_eq!(code(&e), "project_not_recorded", "{e}");
    app.sup.kill(&stream).unwrap();
}

#[test]
fn a_symlink_alias_of_a_pinned_folder_reuses_its_pinned_project_after_a_git_rewrite() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    let app = t.app();
    let (a, b, wt, alias) = (t.0.join("a"), t.0.join("b"), t.0.join("a-wt"), t.0.join("a-wt-alias"));
    store_git(&a);
    store_git(&b);
    store_worktree(&a, &wt, "a-wt");
    symlink(&wt, &alias).unwrap();
    let (pa, pb) = (test_project(&t.0.join("data"), &t.home(), &a), test_project(&t.0.join("data"), &t.home(), &b));
    app.record_run("20261105-1230", &wt, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    // A worker re-links the worktree to B.
    store_worktree(&b, &wt, "a-wt");
    assert_eq!(app.projects.find_by_path(&alias).unwrap().map(|p| p.id), Some(pb), "the rewrite took, seen through the alias");
    assert_eq!(app.launch_project(&alias).unwrap().1.id, pa, "a resume through the alias keeps A");
    assert_eq!(app.launch_project(&wt).unwrap().1.id, pa);
}

#[test]
fn recorded_runs_of_one_folder_that_disagree_on_its_project_refuse_the_launch() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    let app = t.app();
    let (a, alias) = (t.0.join("a"), t.0.join("a-alias"));
    fs::create_dir_all(a.join(".git")).unwrap();
    symlink(&a, &alias).unwrap();
    test_project(&t.0.join("data"), &t.home(), &a);
    let other = test_project(&t.0.join("data"), &t.home(), &t.0.join("other"));
    app.record_run("20261105-1230", &a, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    app.record_run_as("20261105-1231", &alias, Some(&other), "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "c", true, 1).unwrap();
    let e = app.launch_project(&a).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "{e}");
}

/// #80 codex P1a, on the store id: a start in a SUBFOLDER of a pinned folder takes the folder's pinned project, not the
/// one a worker re-linked its worktree `.git` to. The cap and the other project's deny rules both follow the pin.
#[test]
fn a_subfolder_of_a_pinned_folder_keeps_its_pinned_project_after_a_git_rewrite() {
    let t = Tmp::new();
    let app = t.app();
    let (a, b, wt) = (t.0.join("a"), t.0.join("b"), t.0.join("a-wt"));
    store_git(&a);
    store_git(&b);
    store_worktree(&a, &wt, "a-wt");
    fs::create_dir_all(wt.join("src")).unwrap();
    let (pa, pb) = (test_project(&t.0.join("data"), &t.home(), &a), test_project(&t.0.join("data"), &t.home(), &b));
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: wt.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: wt.clone(), nonces: Redactor::default() });
    app.record_run("20261105-1230", &wt, sid, "c", true, 1).unwrap();
    app.record_run("20261105-1229", &b, "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap();
    assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some(pa.as_str()));
    // A worker of A's run re-links A's worktree to B.
    store_worktree(&b, &wt, "a-wt");
    assert_eq!(app.projects.find_by_path(&wt.join("src")).unwrap().map(|p| p.id), Some(pb.clone()), "the rewrite took, seen from the subfolder");
    let p = app.launch_project(&wt.join("src")).unwrap().1;
    assert_eq!(p.id, pa, "a start in a subfolder keeps A");
    app.within_caps(1).expect("ADR-15 D5a: A's live run does not hold a second run of A");
    // The subfolder's run is recorded under A, so B's Director-General still has A's folders denied.
    app.record_run_as("20261105-1231", &wt.join("src"), Some(&p.id), "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "e", true, 1).unwrap();
    let denied = app.other_project_roots(&asking(&app, &pb), &b).unwrap();
    let real: Vec<PathBuf> = denied.iter().map(|d| fs::canonicalize(d).unwrap_or_else(|_| d.clone())).collect();
    for want in [wt.join("src"), wt.clone(), a.clone()] {
        assert!(real.contains(&fs::canonicalize(&want).unwrap()), "{want:?} not denied: {denied:?}");
    }
    app.sup.kill(&stream).unwrap();
}

/// The ancestor rule takes only a Git project's pin: a run in a plain (non-Git) project folder does not absorb a repo
/// that is its own project inside it.
#[test]
fn a_plain_folders_pin_is_not_taken_by_a_repo_inside_it() {
    let t = Tmp::new();
    let app = t.app();
    let (plain, inner) = (t.0.join("notes"), t.0.join("notes/tool"));
    fs::create_dir_all(&plain).unwrap();
    store_git(&inner);
    let pp = test_project(&t.0.join("data"), &t.home(), &plain);
    let pi = app.projects.add(&inner, true).unwrap().project().id.clone();
    app.record_run("20261105-1230", &plain, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some(pp.as_str()));
    assert_eq!(app.launch_project(&inner).unwrap().1.id, pi, "the repo is its own project");
    // A plain subfolder with no record of its own is looked up in the store as usual (which finds the plain project).
    fs::create_dir_all(plain.join("sub")).unwrap();
    assert_eq!(app.launch_project(&plain.join("sub")).unwrap().1.id, pp);
}

/// A record with a project location but no store pin (an FG-02a/b record, before the store).
fn without_pin(app: &App, run: &str) {
    fs::remove_file(app.data.join("control/lead").join(run).join(super::orchestrator::PROJECT_FILE)).unwrap();
}

/// The shipped build's format: cwd, session, campaign and started, nothing about projects.
fn main_format(app: &App, run: &str) {
    let old = app.data.join("control/lead").join(run);
    for f in [super::orchestrator::PROJECT_FILE, "project_loc", "project_main", "cwd_real"] {
        let _ = fs::remove_file(old.join(f));
    }
}

/// #80 review (main format), on the store id: a run record written by the shipped build must not block a new launch in that
/// folder or anywhere near it; it pins nothing, is never migrated or written to, and the new launch pins the folder.
#[test]
fn a_main_format_record_does_not_block_a_new_launch_in_its_folder_and_is_left_untouched() {
    let t = Tmp::new();
    let app = t.app();
    let (a, far) = (t.0.join("a"), t.0.join("far"));
    store_git(&a);
    store_git(&far);
    fs::create_dir_all(a.join("src")).unwrap();
    let pa = test_project(&t.0.join("data"), &t.home(), &a);
    let pf = test_project(&t.0.join("data"), &t.home(), &far);
    app.record_run("20261105-1230", &a, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    main_format(&app, "20261105-1230");
    let old = app.data.join("control/lead/20261105-1230");
    let files = || { let mut v: Vec<_> = fs::read_dir(&old).unwrap().flatten().map(|e| e.file_name()).collect(); v.sort(); v };
    let before = files();
    for (folder, want) in [(&a, &pa), (&a.join("src"), &pa), (&far, &pf)] {
        assert_eq!(&app.launch_project(folder).expect("not blocked by the old record").1.id, want, "{folder:?}");
    }
    assert_eq!(before, files(), "the old record was neither migrated nor written to");
    // After the new launch is recorded, the Director-General can still be asked: the old record of the same folder is not an ambiguity.
    app.record_run("20261105-1240", &a, "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "c", true, 2).unwrap();
    assert!(app.other_project_roots("20261105-1240", &a).is_ok(), "the old record of the same folder does not refuse the ask");
}

/// #80 review (main format), on the store id: an old record for folder X pins nothing, but X is still some project's folder:
/// another project's Director-General is denied it, as it is any other project's.
#[test]
fn a_main_format_record_still_denies_its_folder_to_another_projects_lead() {
    let t = Tmp::new();
    let app = t.app();
    let (x, b) = (t.0.join("x"), t.0.join("b"));
    store_git(&b);
    fs::create_dir_all(x.join("src")).unwrap();
    test_project(&t.0.join("data"), &t.home(), &b);
    app.record_run("20261105-1230", &x, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    main_format(&app, "20261105-1230");
    app.record_run("20261105-1240", &b, "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 2).unwrap();
    let denied = app.other_project_roots("20261105-1240", &b).unwrap();
    assert!(denied.contains(&x), "the old record's folder stays denied to another project's Director-General: {denied:?}");
}

/// #80 codex P1b, on the store id: a record with a project location but no store pin, and one with a pre-store `k_` stand-in
/// pin, are migrated once from their guarded location, so a fresh start in a previously used folder works.
#[test]
fn an_old_record_without_a_store_pin_is_migrated_once_and_a_fresh_start_works() {
    let t = Tmp::new();
    let app = t.app();
    let a = t.0.join("a");
    store_git(&a);
    let pa = test_project(&t.0.join("data"), &t.home(), &a);
    app.record_run("20261105-1230", &a, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    without_pin(&app, "20261105-1230");
    assert_eq!(app.pinned_project("20261105-1230"), None, "no store pin yet");
    assert_eq!(app.launch_project(&a).expect("the old record is recognised, not refused").1.id, pa);
    assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some(pa.as_str()), "written back under the guard");
    assert_eq!(app.launch_project(&a).unwrap().1.id, pa, "and stable on the next call");
    // A pre-store stand-in pin that its folder still gives migrates the same way.
    let k = super::orchestrator::project_ref(&a).0;
    fs::write(app.data.join("control/lead/20261105-1230").join(super::orchestrator::PROJECT_FILE), &k).unwrap();
    assert_eq!(app.launch_project(&a).unwrap().1.id, pa);
    assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some(pa.as_str()));
}

/// #104 review [P2]: an old record is migrated from its OWN guarded folder, never from the Git location it shares with
/// another store project. A pre-store stand-in run (and an unpinned one) in `checkout/team`, with the checkout and the
/// team folder registered separately: a launch anywhere at that location writes the team's id into the old record, as
/// `store_identity` resolves it, and each folder still launches as its own project.
#[test]
fn an_old_record_in_a_registered_subfolder_is_migrated_to_that_subfolders_project() {
    for standin in [true, false] {
        let t = Tmp::new();
        let app = t.app();
        let c = t.0.join("checkout");
        store_git(&c);
        let team = c.join("team");
        fs::create_dir_all(c.join("lib")).unwrap();
        let pc = test_project(&t.0.join("data"), &t.home(), &c);
        let pt = test_project(&t.0.join("data"), &t.home(), &team);
        app.record_run("20261105-1230", &team, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
        let rec = app.data.join("control/lead/20261105-1230").join(super::orchestrator::PROJECT_FILE);
        if standin {
            fs::write(&rec, super::orchestrator::project_ref(&team).0).unwrap();
            assert_eq!(app.store_identity("20261105-1230"), Ok(Some(pt.clone())), "the stand-in resolves to the team");
        } else {
            without_pin(&app, "20261105-1230");
        }
        assert_eq!(app.launch_project(&c.join("lib")).unwrap().1.id, pc, "standin {standin}: the checkout's folder is the checkout's");
        assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some(pt.as_str()), "standin {standin}: the old record keeps the team");
        assert_eq!(app.launch_project(&team).unwrap().1.id, pt);
        assert_eq!(app.launch_project(&c).unwrap().1.id, pc);
    }
}

#[test]
fn an_old_record_that_conflicts_or_is_malformed_still_refuses() {
    let fresh = || {
        let t = Tmp::new();
        let app = t.app();
        let a = t.0.join("a");
        store_git(&a);
        test_project(&t.0.join("data"), &t.home(), &a);
        app.record_run("20261105-1230", &a, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
        without_pin(&app, "20261105-1230");
        (t, app, a)
    };
    let refused = |app: &App, a: &Path| code(&app.launch_project(a).unwrap_err()).to_string();
    // Conflict: an old record, and a pinned record of the same folder under another project.
    let (t, app, a) = fresh();
    let other = test_project(&t.0.join("data"), &t.home(), &t.0.join("other"));
    app.record_run_as("20261105-1231", &a, Some(&other), "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "c", true, 1).unwrap();
    assert_eq!(refused(&app, &a), "project_membership_inconsistent");
    // Malformed: a cwd record with no session and no pin is not the base format.
    let (_t, app, a) = fresh();
    fs::remove_file(app.data.join("control/lead/20261105-1230/session")).unwrap();
    assert_eq!(refused(&app, &a), "project_membership_inconsistent");
    // A pin file that is neither a store id nor a stand-in, and a stand-in the folder does not give.
    let pin = |app: &App, v: &str| fs::write(app.data.join("control/lead/20261105-1230").join(super::orchestrator::PROJECT_FILE), v).unwrap();
    let (_t, app, a) = fresh();
    pin(&app, "garbage");
    assert_eq!(refused(&app, &a), "project_membership_inconsistent");
    let (_t, app, a) = fresh();
    pin(&app, "k_0123456789abcdef0123456789abcdef");
    assert_eq!(refused(&app, &a), "project_membership_inconsistent");
    assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some("k_0123456789abcdef0123456789abcdef"), "nothing was overwritten");
}

/// #80 codex P1 (round 2), on the store id: the first run was in a SUBFOLDER of a worktree. Its location is the worktree's
/// `.git`, so a later start in the worktree's root or in a sibling folder keeps that pin too, even after a worker re-linked
/// the worktree to another project.
#[test]
fn a_run_first_pinned_in_a_subfolder_keeps_the_whole_project_after_a_git_rewrite() {
    let t = Tmp::new();
    let app = t.app();
    let (a, b, wt) = (t.0.join("a"), t.0.join("b"), t.0.join("a-wt"));
    store_git(&a);
    store_git(&b);
    store_worktree(&a, &wt, "a-wt");
    for d in [wt.join("src"), wt.join("tests")] {
        fs::create_dir_all(d).unwrap();
    }
    let (pa, pb) = (test_project(&t.0.join("data"), &t.home(), &a), test_project(&t.0.join("data"), &t.home(), &b));
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: wt.join("src"), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: wt.join("src"), nonces: Redactor::default() });
    app.record_run("20261105-1230", &wt.join("src"), sid, "c", true, 1).unwrap(); // A, first started in a-wt/src
    app.record_run("20261105-1229", &b, "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap(); // B, finished
    assert_eq!(app.pinned_project("20261105-1230").as_deref(), Some(pa.as_str()));
    store_worktree(&b, &wt, "a-wt");
    assert_eq!(app.projects.find_by_path(&wt.join("tests")).unwrap().map(|p| p.id), Some(pb.clone()), "the rewrite took");
    for (n, dir) in [wt.clone(), wt.join("tests")].into_iter().enumerate() {
        let p = app.launch_project(&dir).unwrap().1;
        assert_eq!(p.id, pa, "{}: a start here keeps A", dir.display());
        app.within_caps(1).unwrap_or_else(|e| panic!("{}: ADR-15 D5a, A's run does not hold another A run: {e}", dir.display()));
        app.record_run_as(&format!("20261105-123{}", n + 1), &dir, Some(&p.id), "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "e", true, 1).unwrap();
    }
    let denied = app.other_project_roots(&asking(&app, &pb), &b).unwrap();
    let real: Vec<PathBuf> = denied.iter().map(|d| fs::canonicalize(d).unwrap_or_else(|_| d.clone())).collect();
    for want in [wt.clone(), wt.join("tests"), wt.join("src"), a.clone()] {
        assert!(real.contains(&fs::canonicalize(&want).unwrap()), "{want:?} not denied: {denied:?}");
    }
    app.sup.kill(&stream).unwrap();
}

/// #80 round 4, on the store id: genuinely nested repositories (their own `.git`, their own store projects) are separate:
/// neither held busy by the other, and the outer Director-General denies the inner project's folder.
#[test]
fn nested_repos_with_their_own_git_stay_separate_projects() {
    let t = Tmp::new();
    let app = t.app();
    let (outer, inner) = (t.0.join("outer"), t.0.join("outer/inner"));
    store_git(&outer);
    store_git(&inner);
    let po = test_project(&t.0.join("data"), &t.home(), &outer);
    let pi = test_project(&t.0.join("data"), &t.home(), &inner);
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "5".into()], cwd: outer.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: outer.clone(), nonces: Redactor::default() });
    app.record_run("20261105-1230", &outer, sid, "c", true, 1).unwrap();
    let p = app.launch_project(&inner).unwrap().1;
    assert_eq!(p.id, pi, "the inner repo is its own project");
    assert_ne!(p.id, po);
    app.within_caps(1).expect("the outer run does not hold the inner project");
    app.record_run_as("20261105-1231", &inner, Some(&p.id), "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap();
    assert_eq!(app.launch_project(&inner).unwrap().1.id, pi, "and it stays so on the next launch");
    assert_eq!(app.launch_project(&outer).unwrap().1.id, po);
    let denied = app.other_project_roots(&asking(&app, &po), &outer).unwrap();
    let real: Vec<PathBuf> = denied.iter().map(|d| fs::canonicalize(d).unwrap_or_else(|_| d.clone())).collect();
    assert!(real.contains(&fs::canonicalize(&inner).unwrap()), "the outer Director-General denies the inner project: {denied:?}");
    app.sup.kill(&stream).unwrap();
}

/// #80 residual, on the store id: a NEW `.git` location found inside an already-pinned project's tree is admitted as its
/// own project only when it is a self-contained nested repo or a submodule of the enclosing project. A pointer into
/// anything else is refused and never pinned.
/// The newest recorded run pinned to store project `pid`: the run a Director-General of that project is asked through.
fn asking(app: &App, pid: &str) -> String {
    app.recorded_runs().into_iter().find(|r| app.pinned_project(r).as_deref() == Some(pid)).expect("a recorded run of the project")
}

fn pinned_a_and_b(t: &Tmp) -> (App, PathBuf, PathBuf, String, String) {
    let app = t.app();
    let (a, b) = (t.0.join("a"), t.0.join("b"));
    store_git(&a);
    store_git(&b);
    fs::create_dir_all(b.join(".git/worktrees/x")).unwrap();
    fs::create_dir_all(a.join("sub")).unwrap();
    let (pa, pb) = (test_project(&t.0.join("data"), &t.home(), &a), test_project(&t.0.join("data"), &t.home(), &b));
    app.record_run("20261105-1230", &a, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    app.record_run("20261105-1229", &b, "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap();
    (app, a, b, pa, pb)
}

#[test]
fn a_planted_git_pointer_into_another_project_under_a_pinned_tree_is_refused_and_never_pinned() {
    let t = Tmp::new();
    let (app, a, b, pa, pb) = pinned_a_and_b(&t);
    fs::write(a.join("sub/.git"), format!("gitdir: {}\n", b.join(".git/worktrees/x").display())).unwrap();
    let e = app.launch_project(&a.join("sub")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "{e}");
    assert_eq!(app.launch_project(&a).unwrap().1.id, pa, "A's pin is unchanged");
    let denied = app.other_project_roots(&asking(&app, &pb), &b).unwrap();
    let real: Vec<PathBuf> = denied.iter().map(|d| fs::canonicalize(d).unwrap_or_else(|_| d.clone())).collect();
    assert!(real.contains(&fs::canonicalize(&a).unwrap()), "B's Director-General still denies A: {denied:?}");
}

#[test]
fn a_symlinked_or_redirected_git_under_a_pinned_tree_is_refused() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    let (app, a, b, _, _) = pinned_a_and_b(&t);
    symlink(b.join(".git"), a.join("sub/.git")).unwrap();
    let e = app.launch_project(&a.join("sub")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "symlink: {e}");
    // A real directory whose commondir redirects elsewhere is not self-contained.
    fs::create_dir_all(a.join("cd/.git")).unwrap();
    fs::write(a.join("cd/.git/commondir"), format!("{}\n", b.join(".git").display())).unwrap();
    let e = app.launch_project(&a.join("cd")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "commondir: {e}");
    // A gitdir file whose target does not resolve.
    fs::create_dir_all(a.join("gone")).unwrap();
    fs::write(a.join("gone/.git"), "gitdir: /no/such/place\n").unwrap();
    let e = app.launch_project(&a.join("gone")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "unresolvable: {e}");
    // The enclosing Git project's `.git` removed: its subfolder is now a location with no `.git`, which never escapes.
    fs::create_dir_all(a.join("plain")).unwrap();
    fs::rename(a.join(".git"), t.0.join("a-git-moved")).unwrap();
    let e = app.launch_project(&a.join("plain")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "removed .git: {e}");
}

#[test]
fn a_self_contained_nested_clone_and_a_real_submodule_are_their_own_projects() {
    let t = Tmp::new();
    let (app, a, _, pa, _) = pinned_a_and_b(&t);
    store_git(&a.join("clone"));
    let pc = test_project(&t.0.join("data"), &t.home(), &a.join("clone"));
    let p = app.launch_project(&a.join("clone")).expect("a self-contained nested repo").1;
    assert_eq!(p.id, pc);
    assert_ne!(p.id, pa);
    // A submodule: its gitdir file points into the enclosing project's own common dir.
    fs::create_dir_all(a.join(".git/modules/sub/objects")).unwrap();
    fs::write(a.join(".git/modules/sub/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(a.join("sub/.git"), "gitdir: ../.git/modules/sub\n").unwrap();
    let ps = test_project(&t.0.join("data"), &t.home(), &a.join("sub"));
    let p = app.launch_project(&a.join("sub")).expect("a submodule of the enclosing project").1;
    assert_eq!(p.id, ps);
    assert_ne!(p.id, pa, "the submodule is its own project");
}

/// #104 review [P1]: the outer project has a run; a project registered at a subfolder (no `.git` of its own) of an admitted
/// nested checkout is that subfolder's project on its FIRST launch there, whether or not the checkout is registered too,
/// never the checkout's project and never `not_a_project`. The checkout's other folders stay the checkout's.
#[test]
fn a_first_launch_in_a_registered_subfolder_of_a_nested_checkout_is_the_subfolders_project() {
    for clone_registered in [true, false] {
        let t = Tmp::new();
        let (app, a, _, pa, _) = pinned_a_and_b(&t);
        let clone = a.join("clone");
        store_git(&clone);
        let team = clone.join("team");
        fs::create_dir_all(team.join("src")).unwrap();
        fs::create_dir_all(clone.join("lib")).unwrap();
        let pc = clone_registered.then(|| test_project(&t.0.join("data"), &t.home(), &clone));
        let pt = test_project(&t.0.join("data"), &t.home(), &team);
        let (loc, p) = app.launch_project(&team.join("src")).expect("the registered subfolder");
        assert_eq!((loc.clone(), p.id.clone()), (fs::canonicalize(&clone).unwrap(), pt.clone()), "clone registered: {clone_registered}");
        assert_ne!(p.id, pa);
        app.within_caps(1).unwrap();
        app.record_run_pinned("20261105-1240", &team.join("src"), &loc, Some(&p.id), "3c8fad5b-d9cb-469f-a165-70867728950e", "t", true, 1).unwrap();
        assert_eq!(app.launch_project(&team).unwrap().1.id, pt, "and again once it has a run");
        match pc {
            Some(pc) => assert_eq!(app.launch_project(&clone.join("lib")).unwrap().1.id, pc, "the checkout's other folders are the checkout's"),
            None => assert_eq!(code(&app.launch_project(&clone.join("lib")).unwrap_err()), "not_a_project"),
        }
    }
    // A registered subfolder of a submodule of the enclosing project, the same way.
    let t = Tmp::new();
    let (app, a, _, _, _) = pinned_a_and_b(&t);
    fs::create_dir_all(a.join(".git/modules/sub/objects")).unwrap();
    fs::write(a.join(".git/modules/sub/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(a.join("sub/.git"), "gitdir: ../.git/modules/sub\n").unwrap();
    let ps = test_project(&t.0.join("data"), &t.home(), &a.join("sub"));
    let pt = test_project(&t.0.join("data"), &t.home(), &a.join("sub/team"));
    assert_eq!(app.launch_project(&a.join("sub/team")).unwrap().1.id, pt);
    assert_eq!(app.launch_project(&a.join("sub")).unwrap().1.id, ps);
}

/// #80 round 5: the submodule target passes the "inside A's common dir" check, but a `commondir` file there would redirect
/// the key to another project. It is refused anywhere on the resolution path, and the pinned key is the validated target.
#[test]
fn an_internal_gitdir_whose_commondir_points_at_another_project_is_refused() {
    let t = Tmp::new();
    let (app, a, b, pa, pb) = pinned_a_and_b(&t);
    fs::create_dir_all(a.join(".git/modules/fake")).unwrap();
    fs::write(a.join(".git/modules/fake/commondir"), format!("{}\n", b.join(".git").display())).unwrap();
    fs::write(a.join("sub/.git"), "gitdir: ../.git/modules/fake\n").unwrap();
    let e = app.launch_project(&a.join("sub")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "{e}");
    assert_eq!(app.launch_project(&a).unwrap().1.id, pa, "A's pin is unchanged");
    let denied = app.other_project_roots(&asking(&app, &pb), &b).unwrap();
    let real: Vec<PathBuf> = denied.iter().map(|d| fs::canonicalize(d).unwrap_or_else(|_| d.clone())).collect();
    assert!(real.contains(&fs::canonicalize(&a).unwrap()), "B's deny roots are intact: {denied:?}");
    // A commondir further up the resolution path (on the modules dir itself) is refused too.
    fs::create_dir_all(a.join(".git/modules/deep/inner")).unwrap();
    fs::write(a.join(".git/modules/deep/commondir"), format!("{}\n", b.join(".git").display())).unwrap();
    fs::create_dir_all(a.join("sub2")).unwrap();
    fs::write(a.join("sub2/.git"), "gitdir: ../.git/modules/deep/inner\n").unwrap();
    let e = app.launch_project(&a.join("sub2")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "path: {e}");
}

#[test]
fn a_submodules_pinned_key_is_the_validated_target() {
    let t = Tmp::new();
    let (app, a, _, pa, _) = pinned_a_and_b(&t);
    fs::create_dir_all(a.join(".git/modules/sub")).unwrap();
    fs::write(a.join("sub/.git"), "gitdir: ../.git/modules/sub\n").unwrap();
    // An admitted submodule that is not in the store is not a project: never the enclosing project by an ancestor walk.
    let e = app.launch_project(&a.join("sub")).unwrap_err();
    assert_eq!(code(&e), "not_a_project", "{e}");
    let ps = test_project(&t.0.join("data"), &t.home(), &a.join("sub"));
    let (loc, p) = app.launch_project(&a.join("sub")).unwrap();
    assert_eq!((loc, p.id.clone()), (fs::canonicalize(a.join("sub")).unwrap(), ps));
    assert_ne!(p.id, pa);
}

/// #80 round 5 (second finding): the location and key checked at launch are the pair that is recorded, and the record is
/// written before the process starts, so a `.git` created later cannot change what was pinned.
#[test]
fn the_checked_location_is_what_is_recorded_even_if_a_git_appears_afterwards() {
    let t = Tmp::new();
    let app = t.app();
    let (a, b) = (t.0.join("a"), t.0.join("b"));
    store_git(&a);
    store_git(&b);
    fs::create_dir_all(a.join("src")).unwrap();
    let pa = test_project(&t.0.join("data"), &t.home(), &a);
    test_project(&t.0.join("data"), &t.home(), &b);
    let (loc, p) = app.launch_project(&a.join("src")).unwrap();
    assert_eq!((loc.clone(), p.id.clone()), (fs::canonicalize(&a).unwrap(), pa.clone()));
    // After the identity was chosen, the launched process plants a nearer .git.
    fs::create_dir_all(a.join("src/.git")).unwrap();
    app.record_run_pinned("20261105-1230", &a.join("src"), &loc, Some(&p.id), "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    let rec = fs::read_to_string(app.data.join("control/lead/20261105-1230/project_loc")).unwrap();
    assert_eq!(Path::new(rec.trim()), loc, "the checked location is what was recorded");
    fs::remove_dir_all(a.join(".git")).unwrap();
    fs::write(a.join(".git"), format!("gitdir: {}\n", b.join(".git").display())).unwrap();
    assert_eq!(app.launch_project(&a).unwrap().1.id, pa, "a start at A still gets the project that was checked");
}

/// vajra-13: a run in a plain (non-Git) folder such as HOME must not block starts in a plain subfolder under it; the
/// subfolder is its own plain location. A Git enclosing project still refuses an unadmitted nested location.
#[test]
fn a_plain_folder_pin_does_not_block_a_plain_subfolder_but_a_git_pin_still_refuses_one() {
    let t = Tmp::new();
    let app = t.app();
    // A plain folder like HOME (the fixture's HOME itself is refused by the store, so a stand-in).
    let home = t.0.join("plain-home");
    fs::create_dir_all(home.join("notes")).unwrap();
    let ph = test_project(&t.0.join("data"), &t.home(), &home);
    app.record_run("20261105-1230", &home, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    let (loc, p) = app.launch_project(&home.join("notes")).expect("a plain subfolder of a plain pinned folder is allowed");
    assert_eq!(loc, fs::canonicalize(home.join("notes")).unwrap(), "it is its own plain location");
    assert_eq!(p.id, ph, "looked up in the store as usual");
    // A worktree of another repo under the plain folder is not constrained by its pin either.
    let other = t.0.join("other");
    store_git(&other);
    let po = test_project(&t.0.join("data"), &t.home(), &other);
    store_worktree(&other, &home.join("wt"), "wt");
    assert_eq!(app.launch_project(&home.join("wt")).unwrap().1.id, po);
    // A Git enclosing project still refuses a nested location it does not admit.
    let t2 = Tmp::new();
    let (app2, a, _, _, _) = pinned_a_and_b(&t2);
    fs::write(a.join("sub/.git"), "gitdir: /no/such/place\n").unwrap();
    assert_eq!(code(&app2.launch_project(&a.join("sub")).unwrap_err()), "project_membership_inconsistent");
}

/// #82 review (P1): an external worktree reached through a symlink inside the main checkout is a run folder whose canonical path
/// is NOT covered by the checkout. It keeps its secret-file deny rules (supplied and canonical forms both reach the generator).
#[test]
fn an_external_worktree_reached_through_a_symlink_keeps_its_secret_file_rules() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    let app = t.app();
    let (repo, wt) = (t.0.join("repo"), t.0.join("repo-wt"));
    store_git(&repo);
    store_worktree(&repo, &wt, "wt");
    let pr = test_project(&t.0.join("data"), &t.home(), &repo);
    let link = repo.join("wt-link");
    symlink(&wt, &link).unwrap();
    app.record_run_pinned("20261105-1230", &repo, &repo, Some(&pr), "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    app.record_run_pinned("20261105-1231", &link, &wt, Some(&pr), "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap();
    let folders = app.own_project_folders(&asking(&app, &pr), &repo).unwrap();
    let rules = crate::control::lead_settings::deny_rules_for(&t.home(), &folders, &t.0.join("data"), &[]).unwrap();
    let real_wt = fs::canonicalize(&wt).unwrap();
    let want = format!("{}/**/.env)", real_wt.to_string_lossy().trim_start_matches('/'));
    assert!(rules.iter().any(|r| r.ends_with(&want)), "the external worktree's .env stays denied: {want} in {rules:?}");
}

/// #82 review (P1): a worktree run launched in a SUBFOLDER (`/repo-wt/src`) guards the whole checkout root, so a root-level or sibling
/// `.env` is denied too, not only the run's own subfolder.
#[test]
fn a_worktree_run_started_in_a_subfolder_guards_the_whole_checkout_root() {
    let t = Tmp::new();
    let app = t.app();
    let (repo, wt) = (t.0.join("repo"), t.0.join("repo-wt"));
    store_git(&repo);
    store_worktree(&repo, &wt, "wt");
    fs::create_dir_all(wt.join("src")).unwrap();
    fs::create_dir_all(wt.join("docs")).unwrap();
    let pr = test_project(&t.0.join("data"), &t.home(), &repo);
    let (real_repo, real_wt) = (fs::canonicalize(&repo).unwrap(), fs::canonicalize(&wt).unwrap());
    app.record_run_pinned("20261105-1230", &repo, &real_repo, Some(&pr), "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    app.record_run_pinned("20261105-1231", &wt.join("src"), &real_wt, Some(&pr), "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap();
    let folders = app.own_project_folders("20261105-1230", &repo).unwrap();
    assert!(folders.contains(&real_wt) || folders.contains(&wt), "the checkout root is guarded: {folders:?}");
    let rules = crate::control::lead_settings::deny_rules_for(&t.home(), &folders, &t.0.join("data"), &[]).unwrap();
    let want = format!("{}/**/.env)", real_wt.to_string_lossy().trim_start_matches('/'));
    assert!(rules.iter().any(|r| r.ends_with(&want)), "root-level and sibling secrets of the worktree are denied: {want} in {rules:?}");
}

/// #82 review (P2): a finished run no longer makes the Director-General "running"; the normal reaper is what ends it.
#[test]
fn a_finished_run_stops_the_director_general_reading_running_after_the_normal_reaper() {
    let t = Tmp::new();
    let app = t.app();
    let p = test_project(&t.0.join("data"), &t.home(), &t.0.join("repo"));
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "30".into()], cwd: t.0.join("repo"), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: t.0.join("repo"), nonces: Redactor::default() });
    app.record_run("20261105-1230", &t.0.join("repo"), sid, "c", true, 1).unwrap();
    assert!(app.running_in_project(&p));
    app.sup.kill(&stream).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while app.sup.is_running(&stream).unwrap_or(false) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    app.reap_runs();
    assert!(lock(&app.runs).contains_key(&stream), "the entry stays for the crew view");
    assert!(!app.running_in_project(&p), "but the project is no longer running");
}

/// #82 review (P2), on the store id: a submodule first launched from a subfolder and then from its root pins the same
/// project, whose root is the checkout root the store recorded, never the subfolder.
#[test]
fn a_submodule_first_launched_from_a_subfolder_pins_its_checkout_root() {
    let t = Tmp::new();
    let app = t.app();
    let (parent, child) = (t.0.join("parent"), t.0.join("parent/child"));
    fs::create_dir_all(parent.join(".git/modules/child")).unwrap();
    fs::create_dir_all(child.join("src")).unwrap();
    let pc = test_project(&t.0.join("data"), &t.home(), &child);
    let loc = fs::canonicalize(&child).unwrap();
    app.record_run_pinned("20261105-1230", &child.join("src"), &loc, Some(&pc), "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    app.record_run_pinned("20261105-1231", &child, &loc, Some(&pc), "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap();
    for run in ["20261105-1230", "20261105-1231"] {
        assert_eq!(app.pinned_project(run).as_deref(), Some(pc.as_str()), "{run}");
    }
    assert_eq!(fs::canonicalize(app.projects.get(&pc).unwrap().root).unwrap(), loc, "the root is the checkout, not the subfolder");
}

/// #80 round 6: a pinned common dir that was replaced by a symlink is no longer the project it was pinned as; it cannot admit a
/// new location, so a planted `gitdir:` into another project's common dir is refused.
#[test]
fn a_redirected_pinned_common_dir_cannot_admit_a_new_location() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    let (app, a, b, _, pb) = pinned_a_and_b(&t);
    fs::remove_dir_all(a.join(".git")).unwrap();
    symlink(b.join(".git"), a.join(".git")).unwrap();
    fs::write(a.join("sub/.git"), format!("gitdir: {}\n", b.join(".git").display())).unwrap();
    // Re-canonicalized, A's stored common dir would now be B's, and the planted pointer would land the folder in B.
    let e = app.launch_project(&a.join("sub")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "{e}");
    let denied = app.other_project_roots(&asking(&app, &pb), &b).unwrap();
    let real: Vec<PathBuf> = denied.iter().map(|d| fs::canonicalize(d).unwrap_or_else(|_| d.clone())).collect();
    assert!(denied.contains(&a) || real.contains(&fs::canonicalize(&t.0).unwrap().join("a")), "B's deny roots still cover A: {denied:?}");
}

/// #80 round 6 (P2): a legitimate linked worktree nested under an already-pinned repo (`.claude/worktrees/w`, whose git dir has
/// the normal `commondir` of `../..`) is admitted and pinned to the enclosing project, through the real launch path.
#[test]
fn a_linked_worktree_nested_under_its_pinned_repo_is_admitted_with_the_repos_key() {
    let t = Tmp::new();
    let (app, a, b, pa, _) = pinned_a_and_b(&t);
    let wt = a.join(".claude/worktrees/w");
    store_worktree(&a, &wt, "w");
    let (loc, p) = app.launch_project(&wt).expect("a worktree of the enclosing project");
    assert_eq!(p.id, pa, "it is the enclosing project");
    assert_eq!(loc, fs::canonicalize(&wt).unwrap());
    // A worktree whose commondir redirects to another project is still refused.
    let bad = a.join(".claude/worktrees/bad");
    store_worktree(&a, &bad, "bad");
    fs::write(a.join(".git/worktrees/bad/commondir"), format!("{}\n", b.join(".git").display())).unwrap();
    let e = app.launch_project(&bad).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "{e}");
}

/// #80 review (P2): a linked worktree of a SUBMODULE, started outside the submodule checkout but inside the pinned superproject, is its
/// own project keyed by the submodule's common dir. A `commondir` that leaves the enclosing common dir, lands on another module that
/// does not hold the worktree's git dir, or names a module that itself redirects, is still refused.
#[test]
fn a_linked_worktree_of_a_submodule_inside_the_pinned_superproject_is_admitted_under_the_submodules_key() {
    let t = Tmp::new();
    let (app, a, b, pa, _) = pinned_a_and_b(&t);
    let module = a.join(".git/modules/sub");
    fs::create_dir_all(module.join("worktrees/w")).unwrap();
    fs::write(module.join("worktrees/w/commondir"), "../..\n").unwrap();
    let wt = a.join("sub-wt");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", module.join("worktrees/w").display())).unwrap();
    // The submodule's worktree is its own store project (registered at its folder), never the superproject.
    let pw = test_project(&t.0.join("data"), &t.home(), &wt);
    let (loc, p) = app.launch_project(&wt).expect("a worktree of a submodule of the enclosing project");
    assert_eq!(p.id, pw, "it is the submodule's project, not the superproject's");
    assert_ne!(p.id, pa);
    assert_eq!(loc, fs::canonicalize(&wt).unwrap());
    // Redirects are refused: to another project, to a sibling module that does not hold the worktree's git dir, and to a module whose own
    // `commondir` redirects.
    fs::create_dir_all(a.join(".git/modules/other")).unwrap();
    fs::create_dir_all(a.join(".git/modules/hop")).unwrap();
    fs::write(a.join(".git/modules/hop/commondir"), format!("{}\n", b.join(".git").display())).unwrap();
    for (n, redirect) in [b.join(".git"), a.join(".git/modules/other"), a.join(".git/modules/hop")].into_iter().enumerate() {
        let gd = module.join(format!("worktrees/r{n}"));
        fs::create_dir_all(&gd).unwrap();
        fs::write(gd.join("commondir"), format!("{}\n", redirect.display())).unwrap();
        let bad = a.join(format!("bad-wt{n}"));
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join(".git"), format!("gitdir: {}\n", gd.display())).unwrap();
        let e = app.launch_project(&bad).unwrap_err();
        assert_eq!(code(&e), "project_membership_inconsistent", "{redirect:?}: {e}");
    }
}

/// #80 round 6 (P1): another project's Lead denies the other run's pinned location too, so a submodule launched from a subfolder
/// has its checkout root denied, not only the subfolder.
#[test]
fn another_leads_deny_roots_include_a_submodules_pinned_location_not_just_the_run_subfolder() {
    let t = Tmp::new();
    let app = t.app();
    let (sup, sub, b) = (t.0.join("super"), t.0.join("super/sub"), t.0.join("b"));
    fs::create_dir_all(sup.join(".git/modules/sub")).unwrap();
    fs::create_dir_all(sub.join("src")).unwrap();
    store_git(&b);
    let pb = test_project(&t.0.join("data"), &t.home(), &b);
    let loc = fs::canonicalize(&sub).unwrap();
    // A run of a project the store does not hold (no pin), launched from the submodule's subfolder.
    app.record_run_pinned("20261105-1230", &sub.join("src"), &loc, None, "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    app.record_run("20261105-1229", &b, "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap();
    let denied = app.other_project_roots(&asking(&app, &pb), &b).unwrap();
    assert!(denied.contains(&loc), "the submodule's checkout root is denied to B's Director-General: {denied:?}");
}

/// #80 round 7: resuming a session that is already running, with another project's folder, is refused before any control state
/// changes: its nonce, control session and process stay exactly as they were.
#[test]
fn resuming_a_live_session_into_another_project_is_refused_before_touching_its_control_state() {
    let t = Tmp::new();
    let app = t.app();
    let (a, b) = (t.0.join("a"), t.0.join("b"));
    fs::create_dir_all(a.join(".git")).unwrap();
    fs::create_dir_all(b.join(".git")).unwrap();
    test_project(&t.0.join("data"), &t.home(), &b);
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let stream = format!("run-{sid}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["sleep".into(), "30".into()], cwd: a.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: "20261105-1230".into(), campaign: "c".into(), cwd: a.clone(), nonces: Redactor::default() });
    app.record_run("20261105-1230", &a, sid, "c", true, 1).unwrap();
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    let nonce = lock(&app.control).nonce(sid).map(str::to_string);
    assert!(nonce.is_some());
    let e = app.launch_engine(Engine::Claude, sid, "20261105-1231", "c", &b, |_| Ok(vec!["sleep".into(), "30".into()]), true, caps::DEFAULT_RUN_WORKERS).unwrap_err();
    assert_eq!(code(&e), "session_running", "{e}");
    assert!(lock(&app.control).has_session(sid), "the control session is intact");
    assert_eq!(lock(&app.control).nonce(sid).map(str::to_string), nonce, "the nonce was not rotated");
    assert!(app.sup.is_running(&stream).unwrap(), "the original process still runs");
    app.sup.kill(&stream).unwrap();
}

/// #80 round 7 (P1): a submodule whose first app run is from an OUTSIDE linked worktree still has its main checkout pinned and
/// denied to other Leads; when that checkout cannot be resolved the asking Lead is refused rather than left unprotected.
#[test]
fn a_submodule_run_from_an_outside_worktree_still_denies_the_main_checkout_to_other_leads() {
    let t = Tmp::new();
    let app = t.app();
    let (sup, sub, wt, b) = (t.0.join("super"), t.0.join("super/sub"), t.0.join("sub-wt"), t.0.join("b"));
    let git = sup.join(".git/modules/sub");
    fs::create_dir_all(git.join("worktrees/wt")).unwrap();
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&wt).unwrap();
    store_git(&b);
    fs::write(sub.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", git.join("worktrees/wt").display())).unwrap();
    fs::write(git.join("worktrees/wt/commondir"), "../..\n").unwrap();
    let ps = test_project(&t.0.join("data"), &t.home(), &sub);
    test_project(&t.0.join("data"), &t.home(), &b);
    let loc = fs::canonicalize(&wt).unwrap();
    // The submodule's first run is from an outside worktree; its main checkout is pinned at launch from the store.
    app.record_run_pinned("20261105-1230", &wt, &loc, Some(&ps), "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    app.record_run("20261105-1229", &b, "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap();
    // The project then leaves the store: its checkout is still denied, from the launch-time record alone.
    let rec = t.0.join("data/projects").join(&ps);
    if rec.is_dir() { fs::remove_dir_all(&rec).unwrap() } else { fs::remove_file(&rec).unwrap() }
    assert!(app.projects.get(&ps).is_err(), "gone from the store");
    let denied = app.other_project_roots("20261105-1229", &b).unwrap();
    let real: Vec<PathBuf> = denied.iter().map(|d| fs::canonicalize(d).unwrap_or_else(|_| d.clone())).collect();
    assert!(real.contains(&fs::canonicalize(&sub).unwrap()), "the submodule's main checkout is denied: {denied:?}");
    // A later run whose main checkout could not be resolved at launch (its pin unreadable in the store): the earlier run of the
    // same project knew the checkout, so that knowledge repairs this one; with none left, the asking Director-General is refused.
    app.record_run_pinned("20261105-1232", &wt, &loc, Some(&ps), "2c8fad5b-d9cb-469f-a165-70867728950e", "e", true, 1).unwrap();
    assert_eq!(fs::read_to_string(app.data.join("control/lead/20261105-1232/project_main")).unwrap(), "-");
    assert!(app.other_project_roots("20261105-1229", &b).is_ok(), "any guarded record of the project resolves it");
    fs::write(app.data.join("control/lead/20261105-1230/project_main"), "-").unwrap();
    assert!(app.other_project_roots("20261105-1229", &b).is_err(), "an unprotectable checkout refuses the Director-General");
}

/// #82 review: a run whose `project_loc` record EXISTS but cannot be read leaves its checkout root unknown, so the ask is refused rather
/// than guarding only the run's subfolder. A record with no location at all (the shipped format) is not that case.
#[test]
fn an_unreadable_project_loc_of_an_own_run_refuses_instead_of_leaving_the_root_uncovered() {
    let t = Tmp::new();
    let app = t.app();
    let (repo, wt) = (t.0.join("repo"), t.0.join("repo-wt"));
    store_git(&repo);
    store_worktree(&repo, &wt, "wt");
    fs::create_dir_all(wt.join("src")).unwrap();
    let pr = test_project(&t.0.join("data"), &t.home(), &repo);
    let (real_repo, real_wt) = (fs::canonicalize(&repo).unwrap(), fs::canonicalize(&wt).unwrap());
    app.record_run_pinned("20261105-1230", &repo, &real_repo, Some(&pr), "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    app.record_run_pinned("20261105-1231", &wt.join("src"), &real_wt, Some(&pr), "1b4e28ba-2fa1-41d2-883f-0016d3cca427", "d", true, 1).unwrap();
    assert!(app.own_project_folders("20261105-1230", &repo).is_ok());
    let loc = app.data.join("control/lead/20261105-1231/project_loc");
    fs::write(&loc, "not-an-absolute-path").unwrap();
    let e = app.own_project_folders("20261105-1230", &repo).unwrap_err();
    assert!(format!("{e:?}").contains("GuardMissing"), "{e:?}");
    // No location file at all: the shipped format pins nothing, and the run's own folder is still guarded.
    fs::remove_file(&loc).unwrap();
    assert!(app.own_project_folders("20261105-1230", &repo).is_ok());
}

/// #82 review (P1): the same fixture seen from the OWN project: the Director-General's root is the outside worktree, and the recorded
/// main checkout (`super/sub`, which no run was launched in) gets the secret-file rules too.
#[test]
fn a_submodule_run_from_an_outside_worktree_guards_its_own_main_checkouts_secrets() {
    let t = Tmp::new();
    let app = t.app();
    let (sup, sub, wt) = (t.0.join("super"), t.0.join("super/sub"), t.0.join("sub-wt"));
    let git = sup.join(".git/modules/sub");
    fs::create_dir_all(git.join("worktrees/wt")).unwrap();
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&wt).unwrap();
    fs::write(git.join("config"), "[core]\n\tworktree = ../../../sub\n").unwrap();
    fs::write(sub.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", git.join("worktrees/wt").display())).unwrap();
    fs::write(git.join("worktrees/wt/commondir"), "../..\n").unwrap();
    let ps = test_project(&t.0.join("data"), &t.home(), &sub);
    let loc = fs::canonicalize(&wt).unwrap();
    app.record_run_pinned("20261105-1230", &wt, &loc, Some(&ps), "0f8fad5b-d9cb-469f-a165-70867728950e", "c", true, 1).unwrap();
    let folders = app.own_project_folders("20261105-1230", &wt).unwrap();
    let real_sub = fs::canonicalize(&sub).unwrap();
    assert!(folders.contains(&real_sub), "the recorded main checkout is guarded: {folders:?}");
    let rules = crate::control::lead_settings::deny_rules_for(&t.home(), &folders, &t.0.join("data"), &[]).unwrap();
    let want = format!("{}/**/.env)", real_sub.to_string_lossy().trim_start_matches('/'));
    assert!(rules.iter().any(|r| r.ends_with(&want)), "the main checkout's .env is denied: {want} in {rules:?}");
}

/// #80 sweep, class (a): the guarded records are written before any control state changes, so a record that cannot be written
/// refuses the launch with the session's nonce and control session exactly as they were.
#[test]
fn a_record_that_cannot_be_written_refuses_a_resume_before_the_nonce_rotates() {
    let t = Tmp::new();
    let app = t.app();
    let a = t.0.join("a");
    fs::create_dir_all(a.join(".git")).unwrap();
    test_project(&t.0.join("data"), &t.home(), &a);
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    lock(&app.control).start_session(sid, "20261105-1230").unwrap();
    let nonce = lock(&app.control).nonce(sid).map(str::to_string);
    app.record_run("20261105-1230", &a, sid, "c", true, 1).unwrap(); // makes control/lead
    fs::write(app.data.join("control/lead/20261105-1231"), b"in the way").unwrap(); // the next run's record dir cannot be created
    let e = app.launch_engine(Engine::Claude, sid, "20261105-1231", "c", &a, |_| Ok(vec!["sleep".into(), "30".into()]), true, caps::DEFAULT_RUN_WORKERS).unwrap_err();
    assert_eq!(code(&e), "io", "{e}");
    assert!(lock(&app.control).has_session(sid), "the control session is intact");
    assert_eq!(lock(&app.control).nonce(sid).map(str::to_string), nonce, "the nonce was not rotated");
}

/// #80 sweep, class (b): a resume runs in the guarded record's folder. The folder the caller names comes from the worker-writable
/// index, so a different one is refused before anything starts.
#[test]
fn a_resume_into_a_different_folder_than_the_guarded_record_is_refused() {
    let t = Tmp::new();
    let app = t.app();
    let (a, b) = (t.0.join("a"), t.0.join("b"));
    fs::create_dir_all(a.join(".git")).unwrap();
    fs::create_dir_all(b.join(".git")).unwrap();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    app.record_run("20261105-1230", &a, sid, "c", true, 1).unwrap();
    // The index (worker-writable) is made to say this session lives in b.
    let line = runindex::Entry { campaign: "c".into(), session_id: sid.into(), run_id: "20261105-1230".into(), cwd: b.clone(), lead_session_id: None, provider: None };
    runindex::append(&app.data.join("runs.jsonl"), &line).unwrap();
    let e = app.resume_run(sid, "c", &b.to_string_lossy(), None).unwrap_err();
    assert_eq!(code(&e), "resume_cwd_mismatch", "{e}");
    // The index line can name any run id: a forged, unused one must not slip past the guarded membership.
    let forged = runindex::Entry { campaign: "c".into(), session_id: sid.into(), run_id: "20261105-1299".into(), cwd: b.clone(), lead_session_id: None, provider: None };
    runindex::append(&app.data.join("runs.jsonl"), &forged).unwrap();
    let e = app.resume_run(sid, "c", &b.to_string_lossy(), None).unwrap_err();
    assert_eq!(code(&e), "resume_cwd_mismatch", "forged run id: {e}");
    assert!(!lock(&app.control).has_session(sid), "and no control state was created");
}

/// #80 review (P1): a resume compares against the folder pinned at LAUNCH (`cwd_real`), never a re-resolution of the recorded path.
/// A session recorded in a/src, whose folder is then renamed and replaced by a symlink to another project b, must not resume into b
/// (by b's own path, or by the old path that now leads there); no record or control state is written.
#[test]
fn a_resume_after_the_recorded_folder_is_replaced_by_a_symlink_to_another_project_is_refused() {
    let t = Tmp::new();
    let app = t.app();
    let (a, b) = (t.0.join("a"), t.0.join("b"));
    fs::create_dir_all(a.join(".git")).unwrap();
    fs::create_dir_all(a.join("src")).unwrap();
    fs::create_dir_all(b.join(".git")).unwrap();
    let sid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    app.record_run("20261105-1230", &a.join("src"), sid, "c", true, 1).unwrap();
    fs::rename(a.join("src"), a.join("src.old")).unwrap();
    std::os::unix::fs::symlink(&b, a.join("src")).unwrap();
    let line = runindex::Entry { campaign: "c".into(), session_id: sid.into(), run_id: "20261105-1230".into(), cwd: b.clone(), lead_session_id: None, provider: None };
    runindex::append(&app.data.join("runs.jsonl"), &line).unwrap();
    let records = || fs::read_dir(app.data.join("control/lead")).unwrap().count();
    let before = records();
    for ask in [b.clone(), a.join("src")] {
        let e = app.resume_run(sid, "c", &ask.to_string_lossy(), None).unwrap_err();
        assert_eq!(code(&e), "resume_cwd_mismatch", "{ask:?}: {e}");
    }
    assert_eq!(records(), before, "no run record was written");
    assert!(!lock(&app.control).has_session(sid), "and no control state was created");
}

/// #80 round 8 (P2): every read of repository-controlled Git metadata is bounded (64 KiB) and never follows a link or blocks on
/// a FIFO; an oversized or non-regular file is a refusal, not a truncation. Each oversized file here is otherwise valid, so an
/// unbounded read would accept it.
#[test]
fn oversized_or_non_regular_git_metadata_is_refused_not_read() {
    let t = Tmp::new();
    let (app, a, _, _, _) = pinned_a_and_b(&t);
    let pad = " ".repeat(200 * 1024);
    // An oversized nested `.git` file whose first line is a valid submodule gitdir.
    fs::create_dir_all(a.join(".git/modules/sub")).unwrap();
    fs::write(a.join("sub/.git"), format!("gitdir: ../.git/modules/sub{pad}\n")).unwrap();
    let e = app.launch_project(&a.join("sub")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "oversized .git: {e}");
    // An oversized commondir on a linked worktree that would otherwise be admitted.
    let wt = a.join(".claude/worktrees/w");
    store_worktree(&a, &wt, "w");
    fs::write(a.join(".git/worktrees/w/commondir"), format!("../..{pad}\n")).unwrap();
    let e = app.launch_project(&wt).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "oversized commondir: {e}");
    // A FIFO as the nested `.git` and as a commondir is refused without blocking.
    let fifo = |p: &Path| {
        let c = std::ffi::CString::new(p.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    };
    fs::create_dir_all(a.join("pipe")).unwrap();
    fifo(&a.join("pipe/.git"));
    let e = app.launch_project(&a.join("pipe")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "fifo .git: {e}");
    fs::create_dir_all(a.join(".git/modules/fifo")).unwrap();
    fifo(&a.join(".git/modules/fifo/commondir"));
    fs::create_dir_all(a.join("sub3")).unwrap();
    fs::write(a.join("sub3/.git"), "gitdir: ../.git/modules/fifo\n").unwrap();
    let e = app.launch_project(&a.join("sub3")).unwrap_err();
    assert_eq!(code(&e), "project_membership_inconsistent", "fifo commondir: {e}");
}

/// #80 sweep: a first launch at a location outside any pinned tree reads its `.git` once; metadata that exists but cannot be
/// read (oversized, a FIFO, a link) refuses, and is never read as "a separate project" (which would mis-key its runs, records and preferences).
#[test]
fn unreadable_git_metadata_at_a_first_launch_refuses_instead_of_keying_a_separate_project() {
    let big = " ".repeat(200 * 1024);
    let fifo = |p: &Path| {
        let c = std::ffi::CString::new(p.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    };
    for case in ["big-commondir", "fifo-commondir", "big-gitfile", "fifo-gitfile", "symlinked-git"] {
        let t = Tmp::new();
        let app = t.app();
        let (a, wt) = (t.0.join("a"), t.0.join("a-wt"));
        store_git(&a);
        store_worktree(&a, &wt, "w");
        let pa = test_project(&t.0.join("data"), &t.home(), &a);
        let cd = a.join(".git/worktrees/w/commondir");
        match case {
            "big-commondir" => fs::write(&cd, format!("../..{big}\n")).unwrap(),
            "fifo-commondir" => {
                fs::remove_file(&cd).unwrap();
                fifo(&cd);
            }
            "big-gitfile" => fs::write(wt.join(".git"), format!("gitdir: {}{big}\n", a.join(".git/worktrees/w").display())).unwrap(),
            "fifo-gitfile" => {
                fs::remove_file(wt.join(".git")).unwrap();
                fifo(&wt.join(".git"));
            }
            _ => {
                fs::remove_file(wt.join(".git")).unwrap();
                std::os::unix::fs::symlink(a.join(".git"), wt.join(".git")).unwrap();
            }
        }
        // On the store id, a first launch outside any pinned tree is the store's lookup of the folder: the worktree is never
        // given a separate project of its own, whatever its unreadable metadata says.
        let r = app.launch_project(&wt);
        assert!(r.as_ref().map_or(true, |(_, p)| p.id == pa), "{case}: never a separate project: {r:?}");
    }
}

/// #80 sweep: a guarded record of the folder that exists but cannot be read (cwd, location, or the directory of runs itself)
/// refuses the launch. It is never skipped, which would pin the folder afresh and could give it another project.
#[test]
fn an_unreadable_guarded_record_refuses_a_launch_instead_of_re_pinning_the_folder() {
    use std::os::unix::fs::PermissionsExt;
    for what in ["cwd", "project_loc", "LIST"] {
        let t = Tmp::new();
        let (app, a, _, _, _) = pinned_a_and_b(&t);
        assert!(app.launch_project(&a).is_ok(), "{what}: healthy first");
        let lead = app.data.join("control/lead");
        if what == "LIST" {
            fs::set_permissions(&lead, fs::Permissions::from_mode(0o300)).unwrap();
        } else {
            for r in ["20261105-1230", "20261105-1229"] {
                let f = lead.join(r).join(what);
                let _ = fs::remove_file(&f);
                fs::create_dir(&f).unwrap();
            }
        }
        let r = app.launch_project(&a);
        let _ = fs::set_permissions(&lead, fs::Permissions::from_mode(0o700));
        assert!(r.is_err(), "{what}: refused, not re-pinned: {r:?}");
    }
}

/// D3: a pasted key goes into the store once and never comes back out. A sentinel is fed through every key command; it
/// must not appear in a reply, an error, the fake `security`'s argv or environment, or any file the app writes.
#[test]
fn provider_keys_never_echo_the_key() {
    use crate::providers::keychain::tests::{FakeBin, SENTINEL};
    let t = Tmp::new();
    let mut app = t.app();
    let bin = FakeBin::new();
    app.keys = bin.keys();
    let mut out = Vec::new();
    let mut seen = |r: &Res| out.push(format!("{r:?} {}", serde_json::to_string(r.as_ref().unwrap_or_else(|e| e)).unwrap()));

    let r = app.provider_key_saved("openrouter");
    assert_eq!(r, Ok(json!({"account": "openrouter", "saved": false})));
    seen(&r);
    let r = app.provider_key_save("openrouter", SENTINEL.into());
    assert_eq!(r, Ok(json!({"account": "openrouter", "saved": true})));
    seen(&r);
    let r = app.provider_key_save("openrouter", SENTINEL.into());
    assert_eq!(r.as_ref().unwrap_err()["error"], "already_saved");
    seen(&r);
    let r = app.provider_key_replace("openrouter", SENTINEL.into());
    assert_eq!(r, Ok(json!({"account": "openrouter", "saved": true})));
    seen(&r);
    for (account, key) in [("openrouter", format!("{SENTINEL}\n")), ("claude", SENTINEL.to_string()), (SENTINEL, SENTINEL.to_string())] {
        let r = app.provider_key_save(account, key.clone());
        assert_eq!(r.as_ref().unwrap_err()["error"], "invalid_args");
        seen(&r);
        seen(&app.provider_key_replace(account, key));
        seen(&app.provider_key_remove(account));
        seen(&app.provider_key_saved(account));
    }
    let r = app.provider_key_remove("openrouter");
    assert_eq!(r, Ok(json!({"account": "openrouter", "saved": false})));
    seen(&r);

    for o in &out {
        assert!(!o.contains("SENTINEL"), "{o}");
    }
    assert!(!bin.log("argv.log").contains("SENTINEL"));
    assert!(!bin.log("env.log").contains("SENTINEL"));
    assert!(bin.log("stdin.log").contains(SENTINEL), "the key went in through stdin");
    // Nothing the app wrote (logs, receipts, state) holds it.
    fn walk(d: &Path, hits: &mut Vec<PathBuf>) {
        for e in fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, hits);
            } else if fs::read(&p).is_ok_and(|b| b.windows(SENTINEL.len()).any(|w| w == SENTINEL.as_bytes())) {
                hits.push(p);
            }
        }
    }
    let mut hits = Vec::new();
    walk(&t.0, &mut hits);
    assert!(hits.is_empty(), "{hits:?}");
}

/// A test build's default store points at a `security` that does not exist, so no test can reach the real Keychain.
#[test]
fn a_test_app_never_reaches_the_real_keychain() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(app.provider_key_saved("openrouter").unwrap_err()["error"], "keychain_unavailable");
}

struct CountingUsage(std::sync::Arc<AtomicUsize>);
impl crate::providers::usage::UsageSource for CountingUsage {
    fn accounts(&self) -> Vec<String> {
        vec!["openrouter".into()]
    }
    fn key_info(&self, _: &str) -> Option<Vec<u8>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Some(br#"{"data":{"label":"LABEL-CANARY","usage":8.4,"limit":10.0,"limit_remaining":1.6}}"#.to_vec())
    }
}

#[test]
fn provider_usage_calls_out_only_while_the_page_is_open_and_at_most_once_a_minute() {
    let t = Tmp::new();
    let mut app = t.app();
    // Nothing stored: every CLI login reads "Not reported" and nothing can call out.
    let none = app.provider_usage(true).unwrap();
    assert_eq!(none["schema"], "vajra.provider_usage/1");
    assert!(none["usage"].as_array().unwrap().iter().all(|u| u["source"] == "none" && u["windows"].as_array().unwrap().is_empty()));

    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    app.usage_source = Box::new(CountingUsage(calls.clone()));
    // Page closed and no run: the cache is read, no call is made (this is also the project_state path).
    let closed = app.provider_usage(false).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(closed["usage"][2]["source"], "none");
    // Page open: one call; a second open inside the minute reuses it.
    let open = app.provider_usage(true).unwrap();
    app.provider_usage(true).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!((open["usage"][2]["account"].clone(), open["usage"][2]["windows"][0]["used_pct"].clone(), open["usage"][2]["windows"][0]["warn"].clone()), (json!("openrouter"), json!(84), json!(true)));
    assert!(!open.to_string().contains("CANARY"));
    // Page closed again: the last answer, still one call.
    assert_eq!(app.provider_usage_cached().usage[2].source, "gateway_key");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

const STORED_KEY: &str = "SENTINELnotakey-0123456789abcdef";

/// An app whose Keychain store and usage source both go through a fake `security` (never the real Keychain).
fn key_app(t: &Tmp, bin: &crate::providers::keychain::tests::FakeBin) -> App {
    key_app_answering(t, bin, "exit 22")
}

/// `key_app` with a transfer tool that runs `curl_body` after reading its stdin (the key command's output).
fn key_app_answering(t: &Tmp, bin: &crate::providers::keychain::tests::FakeBin, curl_body: &str) -> App {
    use crate::providers::usage::{CurlSource, KeychainKeys};
    let mut app = t.app();
    app.keys = bin.keys();
    // The transfer tool is a fake that fails: a test never makes a network call.
    let fake = bin.0.join("fake-transfer");
    fs::write(&fake, format!("#!/bin/sh\n/bin/cat >/dev/null\n{curl_body}\n")).unwrap();
    fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // The usage side runs its own fake `security` over the same store: it understands a trailing `-w` and logs to usage-argv.log.
    let sec = bin.0.join("usage-security");
    let d = bin.0.display();
    fs::write(&sec, format!("#!/bin/sh\nD='{d}'\necho \"$*\" >> \"$D/usage-argv.log\"\n[ \"$1\" = find-generic-password ] || exit 1\nshift\nsvc=; w=\nwhile [ $# -gt 0 ]; do case $1 in -s) svc=$2; shift 2;; -w) w=1; shift;; *) shift;; esac; done\n[ -f \"$D/store/$svc\" ] || exit 44\n[ -n \"$w\" ] && /bin/cat \"$D/store/$svc\"\nexit 0\n")).unwrap();
    fs::set_permissions(&sec, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    app.usage_source = Box::new(CurlSource::new(Box::new(KeychainKeys::new(&sec, &bin.0))).with_curl(fake));
    app
}

fn usage_rows(state: &Value) -> Vec<String> {
    state["usage"]["usage"].as_array().unwrap().iter().map(|u| u["account"].as_str().unwrap().to_string()).collect()
}

#[test]
fn saving_and_removing_a_key_advance_the_revision_so_a_subscriber_drops_the_removed_keys_usage() {
    let bin = crate::providers::keychain::tests::FakeBin::new();
    let t = Tmp::new();
    let app = key_app(&t, &bin);
    let events = std::sync::Arc::new(Mutex::new(Vec::<Value>::new()));
    let sink = events.clone();
    app.set_change_sink(Box::new(move |p| sink.lock().unwrap().push(p)));
    let rev0 = app.project_state("p_usage", None).unwrap()["rev"].as_u64().unwrap();

    // Saving a key adds the account to the usage view at once, without the Providers page: the revision moves, the UI is
    // told, and a subscriber holding the old revision gets a full answer with the new row.
    app.provider_key_save("openrouter", STORED_KEY.into()).unwrap();
    assert_eq!(events.lock().unwrap().len(), 1);
    let saved = app.project_state("p_usage", Some(rev0)).unwrap();
    assert_eq!(saved["unchanged"], false);
    assert_eq!(usage_rows(&saved), ["claude", "codex", "openrouter"]);
    let rev1 = saved["rev"].as_u64().unwrap();
    assert_eq!(app.project_state("p_usage", Some(rev1)).unwrap()["unchanged"], true);

    // Removing it takes the row away the same way, even though the list was cached a moment ago.
    app.provider_key_remove("openrouter").unwrap();
    assert_eq!(events.lock().unwrap().len(), 2);
    let removed = app.project_state("p_usage", Some(rev1)).unwrap();
    assert_eq!(removed["unchanged"], false, "the subscriber must not keep the removed key's usage");
    assert_eq!(usage_rows(&removed), ["claude", "codex"]);
    // The key never appears in the answer, the log of calls or the environment.
    assert!(!removed.to_string().contains("SENTINEL") && !bin.log("argv.log").contains("SENTINEL") && !bin.log("env.log").contains("SENTINEL"));
}

#[test]
fn replacing_a_key_drops_its_figures_and_says_so_but_a_refused_save_changes_nothing() {
    let bin = crate::providers::keychain::tests::FakeBin::new();
    let t = Tmp::new();
    let app = key_app_answering(&t, &bin, r#"echo '{"data":{"usage":8.4,"limit":10.0,"limit_remaining":1.6}}'"#);
    let events = std::sync::Arc::new(Mutex::new(Vec::<Value>::new()));
    let sink = events.clone();
    app.set_change_sink(Box::new(move |p| sink.lock().unwrap().push(p)));
    app.provider_key_save("openrouter", STORED_KEY.into()).unwrap();
    // The page is open: the figures are read and cached.
    app.provider_usage(true).unwrap();
    let shown = app.project_state("p_usage", None).unwrap();
    assert_eq!(shown["usage"]["usage"][2]["source"], "gateway_key");
    let (rev, told) = (shown["rev"].as_u64().unwrap(), events.lock().unwrap().len());

    // A second Save is refused: the key is as it was, so the figures stay and nothing is published.
    assert_eq!(app.provider_key_save("openrouter", STORED_KEY.into()).unwrap_err()["error"], "already_saved");
    assert_eq!(events.lock().unwrap().len(), told);
    let same = app.project_state("p_usage", Some(rev)).unwrap();
    assert_eq!(same["unchanged"], true);
    assert_eq!(app.provider_usage_cached().usage[2].source, "gateway_key", "a refused Save kept the cached figures");

    // Replacing the key keeps the account list but drops the old key's figures; that is a change and is published.
    app.provider_key_replace("openrouter", "another-key-0123456789abcdef".into()).unwrap();
    assert_eq!(events.lock().unwrap().len(), told + 1);
    let replaced = app.project_state("p_usage", Some(rev)).unwrap();
    assert_eq!(replaced["unchanged"], false, "a subscriber must not keep the old key's figures");
    assert_eq!(replaced["usage"]["usage"][2]["source"], "none");
}

fn openrouter_row(app: &App) -> Value {
    let accounts = app.provider_accounts().unwrap();
    accounts["accounts"].as_array().unwrap().iter().find(|a| a["id"] == "openrouter").expect("the OpenRouter account is listed").clone()
}

#[test]
fn settings_lists_the_stored_key_account_and_its_saved_state_follows_save_replace_and_remove() {
    let bin = crate::providers::keychain::tests::FakeBin::new();
    let t = Tmp::new();
    let app = key_app(&t, &bin);
    // No key yet: the row is there (so Settings can offer Add key), with nothing saved.
    let row = openrouter_row(&app);
    assert_eq!((row["credential"]["source"].clone(), row["credential"]["saved"].clone(), row["state"].clone()), (json!("api_key"), json!(false), json!("key_missing")));
    assert_eq!((row["label"].clone(), row["harness"].clone(), row["billing"]["kind"].clone()), (json!("OpenRouter"), json!("codex"), json!("gateway")));
    // The command takes `account_id`-style args from the UI: Save, Replace and Remove all move the row.
    app.provider_key_save("openrouter", STORED_KEY.into()).unwrap();
    assert_eq!((openrouter_row(&app)["credential"]["saved"].clone(), openrouter_row(&app)["state"].clone()), (json!(true), json!("key_saved")));
    app.provider_key_replace("openrouter", "another-key-0123456789abcdef".into()).unwrap();
    assert_eq!(openrouter_row(&app)["state"], "key_saved");
    app.provider_key_remove("openrouter").unwrap();
    assert_eq!((openrouter_row(&app)["credential"]["saved"].clone(), openrouter_row(&app)["state"].clone()), (json!(false), json!("key_missing")));
    // Nothing in any answer carries a key.
    assert!(!app.provider_accounts().unwrap().to_string().contains("another-key") && !app.provider_accounts().unwrap().to_string().contains("SENTINEL"));
    // The CLI accounts are still first.
    assert_eq!(app.provider_accounts().unwrap()["accounts"][0]["id"], "claude");
}

#[test]
fn a_keychain_that_cannot_be_asked_reads_as_cannot_tell_not_as_no_key() {
    let t = Tmp::new();
    let mut app = t.app();
    // The default test store cannot reach the real Keychain: asking fails, and the row must not claim "no key".
    app.provider_dirs = Some(vec![]);
    let row = openrouter_row(&app);
    assert_eq!(row["state"], "cannot_tell");
}

#[test]
fn cached_reads_never_run_security_and_an_active_read_finds_the_key_and_says_so() {
    let bin = crate::providers::keychain::tests::FakeBin::new();
    fs::write(bin.0.join("store/vajra.provider.openrouter"), "x").unwrap();
    let t = Tmp::new();
    let app = key_app(&t, &bin);
    let events = std::sync::Arc::new(Mutex::new(Vec::<Value>::new()));
    let sink = events.clone();
    app.set_change_sink(Box::new(move |p| sink.lock().unwrap().push(p)));
    let rev0 = app.project_state("p_usage", None).unwrap()["rev"].as_u64().unwrap();

    // Page closed: project_state and the cached usage read never look at the Keychain, however often they are asked.
    for _ in 0..3 {
        app.provider_usage_cached();
        app.provider_usage(false).unwrap();
        assert_eq!(usage_rows(&app.project_state("p_usage", None).unwrap()), ["claude", "codex"], "the stored key is not known until a lookup");
    }
    assert_eq!(bin.log("usage-argv.log"), "", "no security call on the cached path");
    assert!(events.lock().unwrap().is_empty());

    // Page open: the account list is looked up, the new row is a change, and the revision moves.
    app.provider_usage(true).unwrap();
    assert!(bin.log("usage-argv.log").starts_with("find-generic-password -s vajra.provider.openrouter"));
    // The lookup never asks for the password; the one `-w` call is the endpoint read's key command, with the fixed argv.
    let calls = bin.log("usage-argv.log");
    assert!(!calls.lines().next().unwrap().contains(" -w"), "{calls}");
    assert!(calls.lines().skip(1).all(|l| l == "find-generic-password -s vajra.provider.openrouter -a openrouter -w"), "{calls}");
    assert_eq!(events.lock().unwrap().len(), 1);
    assert_eq!(usage_rows(&app.project_state("p_usage", Some(rev0)).unwrap()), ["claude", "codex", "openrouter"]);
}

#[test]
fn discovering_accounts_at_start_does_not_block_project_state_while_security_is_slow() {
    use crate::providers::usage::{CurlSource, KeychainKeys};
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let sec = t.0.join("slow-security");
    fs::write(&sec, "#!/bin/sh\n/bin/sleep 2\nexit 0\n").unwrap();
    fs::set_permissions(&sec, fs::Permissions::from_mode(0o755)).unwrap();
    let mut app = t.app();
    app.usage_source = Box::new(CurlSource::new(Box::new(KeychainKeys::new(&sec, &t.0))));
    std::thread::scope(|s| {
        // What the app does once at start, on its own thread.
        let discovery = s.spawn(|| app.discover_usage_accounts());
        std::thread::sleep(Duration::from_millis(300));
        let started = std::time::Instant::now();
        let state = app.project_state("p_usage", None).unwrap();
        app.provider_usage_cached();
        assert!(started.elapsed() < Duration::from_millis(1000), "project_state waited for the Keychain: {:?}", started.elapsed());
        assert_eq!(usage_rows(&state), ["claude", "codex"], "no account is known until discovery finishes");
        discovery.join().unwrap();
    });
    // Once it finishes the account shows, and a subscriber is told.
    assert_eq!(usage_rows(&app.project_state("p_usage", None).unwrap()), ["claude", "codex", "openrouter"]);
}

#[test]
fn a_changed_usage_advances_the_project_revision_and_says_so_and_an_unchanged_one_does_not() {
    let t = Tmp::new();
    let mut app = t.app();
    let events = std::sync::Arc::new(Mutex::new(Vec::<Value>::new()));
    let sink = events.clone();
    app.set_change_sink(Box::new(move |p| sink.lock().unwrap().push(p)));
    app.usage_source = Box::new(CountingUsage(std::sync::Arc::new(AtomicUsize::new(0))));
    let rev0 = app.project_state("p_usage", None).unwrap()["rev"].as_u64().unwrap();

    // The page is closed: nothing is read, nothing changes, the short answer stays short.
    app.provider_usage(false).unwrap();
    assert_eq!(app.project_state("p_usage", Some(rev0)).unwrap()["unchanged"], true);
    assert!(events.lock().unwrap().is_empty());

    // The first real read changes what is shown: the revision moves, the UI is told, and the next read is a full answer
    // that carries the new usage.
    app.provider_usage(true).unwrap();
    let full = app.project_state("p_usage", Some(rev0)).unwrap();
    assert_eq!(full["unchanged"], false);
    let rev1 = full["rev"].as_u64().unwrap();
    assert!(rev1 > rev0);
    assert_eq!(full["usage"]["usage"][2]["windows"][0]["used_pct"], 84);
    assert_eq!(events.lock().unwrap().len(), 1);
    assert_eq!(events.lock().unwrap()[0]["projects"][0], json!({"project_id": "p_usage", "rev": rev1}));

    // The same figures again (inside the minute, so the cache): no new revision, no event, the short answer.
    app.provider_usage(true).unwrap();
    assert_eq!(app.project_state("p_usage", Some(rev1)).unwrap()["unchanged"], true);
    assert_eq!(events.lock().unwrap().len(), 1);
}

// ---------------------------------------------------------------- closing finished workers (closeout)

const CLOSE_W: &str = "aa870dd40540481f0";

/// The fixture worker, marked finished in the run's journal (the way the crew view learns a worker is done).
fn finish_worker(t: &Tmp) {
    let sub = fs::read_dir(t.home().join(".claude/projects")).unwrap().flatten().flat_map(|p| fs::read_dir(p.path()).unwrap().flatten()).next().unwrap().path().join("subagents");
    fs::write(sub.join("journal.jsonl"), format!("{{\"type\":\"started\",\"agentId\":\"{CLOSE_W}\",\"label\":\"task.t1.r1\"}}\n{{\"type\":\"result\",\"agentId\":\"{CLOSE_W}\"}}\n")).unwrap();
}

/// A finished worker whose branch is pushed to a bare remote with the tree clean, then `dirty` edits on top.
fn closeout_fixture(t: &Tmp, pushed: bool, dirty: bool) -> (App, PathBuf) {
    let (app, _repo, wt) = crew_fixture(t, &|r| r.join(".claude/worktrees/w1"));
    finish_worker(t);
    if pushed {
        let remote = t.0.join("remote.git");
        git(&t.0, &["init", "-q", "--bare", remote.to_str().unwrap()]);
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "work"]);
        git(&wt, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&wt, &["push", "-q", "-u", "origin", "worker-1"]);
    } else if !dirty {
        git(&wt, &["checkout", "-q", "--", "f.txt"]);
    }
    if pushed && dirty {
        fs::write(wt.join("f.txt"), "edited again\n").unwrap();
        fs::write(wt.join("new.txt"), "n\n").unwrap();
    }
    (app, wt)
}

/// The user terminals of a worktree, faked: how many are busy, whether releasing fails, and what was released.
struct FakeTerms {
    busy: u32,
    fail: bool,
    released: Mutex<Vec<PathBuf>>,
}

impl FakeTerms {
    fn idle() -> Self {
        Self { busy: 0, fail: false, released: Mutex::new(Vec::new()) }
    }
    fn busy(n: u32) -> Self {
        Self { busy: n, ..Self::idle() }
    }
}

impl closeout::WorktreeTerminals for FakeTerms {
    fn busy(&self, _: &Path) -> u32 {
        self.busy
    }
    fn release(&self, wt: &Path) -> Result<(), String> {
        if self.fail {
            return Err("terminal would not close".into());
        }
        lock(&self.released).push(wt.to_path_buf());
        Ok(())
    }
}

#[test]
fn a_finished_clean_pushed_worker_is_closed_released_and_remembered() {
    let t = Tmp::new();
    let (app, wt) = closeout_fixture(&t, true, false);
    let terms = FakeTerms::idle();
    let r = app.close_worker(CLOSE_W, None, &terms).unwrap();
    assert_eq!(r["closed"], true, "{r}");
    assert_eq!(*lock(&terms.released), vec![wt.canonicalize().unwrap()], "its worktree's terminals are released");
    assert!(app.worker_closed(CLOSE_W));
    assert_eq!(app.close_worker(CLOSE_W, None, &terms).unwrap()["already"], true);
    assert_eq!(lock(&terms.released).len(), 1, "closing twice releases once");
    assert!(closeout::Store::open(&app.data).is_closed(CLOSE_W), "the closed set survives a restart");
    assert_eq!(app.closeout_status("c", "20261105-1230", &FakeTerms::idle()).unwrap()["workers"][0]["state"], "closed");
}

#[test]
fn a_worker_with_unsaved_work_is_kept_with_exact_counts_until_the_human_confirms_those_counts() {
    let t = Tmp::new();
    let (app, wt) = closeout_fixture(&t, true, true);
    let terms = FakeTerms::idle();
    let e = app.close_worker(CLOSE_W, None, &terms).unwrap_err();
    assert_eq!((code(&e), e["changed_files"].as_u64(), e["unpushed_commits"].as_u64(), e["no_upstream"].as_bool()), ("unsaved_work", Some(2), Some(0), Some(false)), "{e}");
    assert!(lock(&terms.released).is_empty() && !app.worker_closed(CLOSE_W));
    let st = app.closeout_status("c", "20261105-1230", &FakeTerms::idle()).unwrap();
    assert_eq!((st["workers"][0]["state"].as_str(), st["workers"][0]["changed_files"].as_u64()), (Some("unsaved_work"), Some(2)), "{st}");
    // Counts that no longer match what the human saw: nothing is closed, the fresh counts come back.
    let stale = app.close_worker(CLOSE_W, Some((9, 9, 0, false)), &terms).unwrap_err();
    assert_eq!((code(&stale), stale["changed_files"].as_u64()), ("unsaved_work_changed", Some(2)));
    assert!(!app.worker_closed(CLOSE_W));
    app.close_worker(CLOSE_W, Some((2, 0, 0, false)), &terms).unwrap();
    assert!(app.worker_closed(CLOSE_W));
    assert!(wt.join("new.txt").exists(), "closing deletes nothing on disk");
}

#[test]
fn no_upstream_counts_as_unpushed_and_a_commit_ahead_of_upstream_is_counted() {
    let t = Tmp::new();
    let (app, wt) = closeout_fixture(&t, false, false);
    let e = app.close_worker(CLOSE_W, None, &FakeTerms::idle()).unwrap_err();
    assert_eq!((code(&e), e["no_upstream"].as_bool(), e["changed_files"].as_u64()), ("unsaved_work", Some(true), Some(0)), "{e}");
    let t2 = Tmp::new();
    let (app2, wt2) = closeout_fixture(&t2, true, false);
    fs::write(wt2.join("g.txt"), "g\n").unwrap();
    git(&wt2, &["add", "."]);
    git(&wt2, &["commit", "-q", "-m", "ahead"]);
    let e2 = app2.close_worker(CLOSE_W, None, &FakeTerms::idle()).unwrap_err();
    assert_eq!((e2["unpushed_commits"].as_u64(), e2["changed_files"].as_u64(), e2["no_upstream"].as_bool()), (Some(1), Some(0), Some(false)), "{e2}");
    drop((wt, app));
}

#[test]
fn a_worker_that_is_not_finished_is_never_closed_even_when_forced() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, false);
    fs::remove_file(fs::read_dir(t.home().join(".claude/projects")).unwrap().flatten().flat_map(|p| fs::read_dir(p.path()).unwrap().flatten()).next().unwrap().path().join("subagents/journal.jsonl")).unwrap();
    let e = app.close_worker(CLOSE_W, Some((0, 0, 0, false)), &FakeTerms::idle()).unwrap_err();
    assert_eq!(code(&e), "working", "{e}");
    assert!(!app.worker_closed(CLOSE_W));
}

#[test]
fn a_failed_release_leaves_the_worker_open() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, false);
    let e = app.close_worker(CLOSE_W, None, &FakeTerms { fail: true, ..FakeTerms::idle() }).unwrap_err();
    assert_eq!(code(&e), "release_failed", "{e}");
    assert!(!app.worker_closed(CLOSE_W));
}

#[test]
fn close_finished_closes_what_is_safe_and_lists_what_it_kept_and_why() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, true);
    let r = app.close_finished(&FakeTerms::idle(), false).unwrap();
    assert_eq!(r["closed"].as_array().unwrap().len(), 0, "{r}");
    let s = &r["skipped"][0];
    assert_eq!((s["worker"].as_str(), s["reason"].as_str(), s["changed_files"].as_u64()), (Some(CLOSE_W), Some("unsaved_work"), Some(2)), "{r}");
    let t2 = Tmp::new();
    let (app2, _) = closeout_fixture(&t2, true, false);
    let r2 = app2.close_finished(&FakeTerms::idle(), false).unwrap();
    assert_eq!((r2["closed"].as_array().unwrap().len(), r2["skipped"].as_array().unwrap().len()), (1, 0), "{r2}");
}

#[test]
fn a_closed_worker_is_not_tailed_any_more() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, false);
    app.close_worker(CLOSE_W, None, &FakeTerms::idle()).unwrap();
    let stream = worker_stream(CLOSE_W);
    let before = app.bus.tail(&stream, 0, MAX_PAGE).head_seq;
    let path = fs::read_dir(t.home().join(".claude/projects")).unwrap().flatten().flat_map(|p| fs::read_dir(p.path()).unwrap().flatten()).next().unwrap().path().join(format!("subagents/agent-{CLOSE_W}.jsonl"));
    let first = fs::read_to_string(&path).unwrap().lines().next().unwrap().to_string();
    append_echo(&path, &first, "n");
    app.crew("c", "20261105-1230").unwrap();
    assert_eq!(app.bus.tail(&stream, 0, MAX_PAGE).head_seq, before);
}

#[test]
fn a_worktree_with_a_busy_terminal_keeps_its_worker_open_until_close_anyway_confirms_the_count() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, false);
    // Git is clean and pushed, but two terminals there are running something: kept, with the count and its own reason.
    let two = FakeTerms::busy(2);
    let e = app.close_worker(CLOSE_W, None, &two).unwrap_err();
    assert_eq!((code(&e), e["busy_terminals"].as_u64(), e["changed_files"].as_u64()), ("terminal_busy", Some(2), Some(0)), "{e}");
    let r = app.close_finished(&two, false).unwrap();
    assert_eq!((r["closed"].as_array().unwrap().len(), r["skipped"][0]["reason"].as_str(), r["skipped"][0]["busy_terminals"].as_u64()), (0, Some("terminal_busy"), Some(2)), "{r}");
    let st = app.closeout_status("c", "20261105-1230", &two).unwrap();
    assert_eq!((st["workers"][0]["state"].as_str(), st["workers"][0]["busy_terminals"].as_u64()), (Some("terminal_busy"), Some(2)), "{st}");
    assert!(lock(&two.released).is_empty() && !app.worker_closed(CLOSE_W), "nothing was hung up");
    // Close anyway with a stale busy count refuses and returns the fresh one; the confirmed count closes it.
    let stale = app.close_worker(CLOSE_W, Some((0, 0, 1, false)), &two).unwrap_err();
    assert_eq!((code(&stale), stale["busy_terminals"].as_u64()), ("unsaved_work_changed", Some(2)), "{stale}");
    app.close_worker(CLOSE_W, Some((0, 0, 2, false)), &two).unwrap();
    assert!(app.worker_closed(CLOSE_W) && lock(&two.released).len() == 1);
}

#[test]
fn an_idle_terminal_does_not_keep_a_clean_pushed_worker_open() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, false);
    let r = app.close_finished(&FakeTerms::idle(), false).unwrap();
    assert_eq!((r["closed"].as_array().unwrap().len(), r["skipped"].as_array().unwrap().len()), (1, 0), "{r}");
}

/// The fixture repo registered as a project, and its `auto_close_finished` override set (the global value stays default ON).
fn project_with_auto_close(app: &App, repo: &Path, value: bool) {
    let id = app.projects.add(repo, true).unwrap().project().id.clone();
    let patch = serde_json::from_value(json!({"auto_close_finished": value})).unwrap();
    let rev = app.preferences_read(None).unwrap()["rev"].as_u64().unwrap();
    lock(&app.preferences).update(Some(&id), rev, patch, false).unwrap();
}

#[test]
fn the_automatic_pass_follows_the_run_projects_own_setting_and_the_button_ignores_it() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, false);
    project_with_auto_close(&app, &t.0.join("repo"), false);
    // The global value is ON, but this project turned it off: the automatic pass leaves its finished worker alone.
    assert_eq!(app.closeout_auto(&FakeTerms::idle()), 0);
    assert!(!app.worker_closed(CLOSE_W));
    // The button is the human's own choice and still closes it.
    assert_eq!(app.close_finished(&FakeTerms::idle(), false).unwrap()["closed"].as_array().unwrap().len(), 1);
}

#[test]
fn a_project_that_keeps_the_setting_on_is_closed_by_the_automatic_pass_even_when_global_is_off() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, false);
    let off = serde_json::from_value(json!({"auto_close_finished": false})).unwrap();
    lock(&app.preferences).update(None, 0, off, false).unwrap();
    project_with_auto_close(&app, &t.0.join("repo"), true);
    assert_eq!(app.closeout_auto(&FakeTerms::idle()), 1, "the project's opt-in beats the global off");
    assert!(app.worker_closed(CLOSE_W));
}

#[test]
fn a_folder_no_project_holds_follows_the_global_setting() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, false);
    assert_eq!(app.closeout_auto(&FakeTerms::idle()), 1, "global default ON");
    let t2 = Tmp::new();
    let (app2, _wt2) = closeout_fixture(&t2, true, false);
    let off = serde_json::from_value(json!({"auto_close_finished": false})).unwrap();
    lock(&app2.preferences).update(None, 0, off, false).unwrap();
    assert_eq!(app2.closeout_auto(&FakeTerms::idle()), 0, "global off");
}

#[test]
fn close_anyway_refuses_when_only_the_upstream_changed_since_it_was_confirmed() {
    let t = Tmp::new();
    let (app, _wt) = closeout_fixture(&t, true, true);
    // Confirmed: 2 changed files, 0 unpushed, 0 busy, and the branch HAS an upstream. Then it loses it.
    git(&_wt, &["branch", "--unset-upstream"]);
    let terms = FakeTerms::idle();
    let e = app.close_worker(CLOSE_W, Some((2, 0, 0, false)), &terms).unwrap_err();
    // The unchanged counts alone would have matched; the changed upstream state must not.
    let now = app.close_worker(CLOSE_W, None, &terms).unwrap_err();
    assert_eq!(now["no_upstream"], true, "{now}");
    assert!(code(&e) == "unsaved_work_changed" && e["no_upstream"] == true && !app.worker_closed(CLOSE_W), "{e}");
    assert!(lock(&terms.released).is_empty());
}

#[path = "board_tests.rs"]
mod board_cards;

#[path = "proof_app_tests.rs"]
mod proof_app;
#[path = "proof_ledger_tests.rs"]
mod proof_ledger;

/// #80 optional: a finished run's worker count is forgotten when it is reaped, not only on the next start, so a long
/// session of runs that start and finish keeps the map bounded by the runs still going.
#[test]
fn reaping_forgets_finished_runs_worker_counts() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo");
    for i in 0..6u32 {
        let sid = format!("1b4e28ba-2fa1-41d2-883f-0016d3cca4{i:02}");
        app.launch(&sid, &format!("20261105-12{i:02}"), "c", &cwd, |_| Ok(vec!["true".into()]), false).unwrap();
        app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5)).unwrap();
        app.reap_runs();
        assert!(lock(&app.run_workers).is_empty(), "after run {i}: {:?}", lock(&app.run_workers));
    }
}

/// #80 optional: a bad maxInFlight is `invalid_args` even next to a running run (never `workers_full`), from
/// `start_run` and at the caps door itself.
#[test]
fn a_bad_max_in_flight_is_invalid_args_before_any_cap() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo");
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca499";
    app.launch_kind(sid, "20261105-1259", "c", &cwd, |_| Ok(vec!["sleep".into(), "5".into()]), false, true, Engine::Claude, 16).unwrap();
    for bad in [0u32, 17, 99] {
        let input = RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "main".into(), max_in_flight: bad, campaign: None, provider: None };
        assert_eq!(code(&app.start_run(input, cwd.to_str().unwrap()).unwrap_err()), "invalid_args", "{bad}");
        let other = "1b4e28ba-2fa1-41d2-883f-0016d3cca498";
        assert_eq!(code(&app.launch_kind(other, "20261105-1258", "c", &cwd, |_| Ok(vec!["true".into()]), false, true, Engine::Claude, bad).unwrap_err()), "invalid_args", "caps door: {bad}");
    }
    let _ = app.sup.kill(&format!("run-{sid}"));
}

/// #80 optional: a resumed run is counted at the maxInFlight it was started with (read from its guarded record), not
/// at the default, so a resume cannot push the app past the worker ceiling.
#[test]
fn a_resumed_run_counts_its_original_max_in_flight() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["one", "two"]);
    app.launch_kind(SIDS[0], RUNS[0], "c0", &r[0], |_| Ok(vec!["true".into()]), false, true, Engine::Claude, 16).unwrap();
    app.sup.wait(&format!("run-{}", SIDS[0]), Duration::from_secs(5)).unwrap();
    app.reap_runs();
    assert_eq!(app.original_workers(SIDS[0], "c0"), 16);
    app.launch_kind(SIDS[1], RUNS[1], "c1", &r[1], sleeper, false, true, Engine::Claude, 12).unwrap();
    // 16 (the resumed run as started) + 12 is over the ceiling of 24; counted at the default 4 (4 + 12) it would not be.
    const { assert!(16 + 12 > caps::WORKER_CEILING && caps::DEFAULT_RUN_WORKERS + 12 <= caps::WORKER_CEILING) };
    let held = app.resume_run(SIDS[0], "c0", r[0].to_str().unwrap(), None).unwrap_err();
    assert_eq!((code(&held), held["reason"].as_str()), ("run_held", Some("workers_full")), "{held}");
    // A run recorded before this record existed, or one the guarded record does not vouch for, counts at the default.
    assert_eq!(app.original_workers(SIDS[2], "c0"), caps::DEFAULT_RUN_WORKERS);
    assert_eq!(app.original_workers(SIDS[0], "c-other"), caps::DEFAULT_RUN_WORKERS);
    app.sup.kill(&format!("run-{}", SIDS[1])).unwrap();
}

/// #109 review: the run's maxInFlight is recorded before anything spawns; if that guarded write fails the launch is
/// refused, nothing runs and no control session is left behind (a resume can never fall back to the default count).
#[test]
fn a_failed_worker_count_record_refuses_the_launch_before_spawn() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["one"]);
    // A directory where the record goes: the atomic write cannot replace it.
    let dir = app.data.join("control/lead").join(RUNS[0]);
    fs::create_dir_all(dir.join("workers")).unwrap();
    let spawned = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s2 = spawned.clone();
    let e = app
        .launch_kind(SIDS[0], RUNS[0], "c0", &r[0], move |_| { s2.store(true, Ordering::SeqCst); Ok(vec!["sleep".into(), "5".into()]) }, false, true, Engine::Claude, 6)
        .unwrap_err();
    assert_eq!(code(&e), "io", "{e}");
    assert!(!spawned.load(Ordering::SeqCst), "argv was built, so the spawn was reached");
    assert!(!app.sup.is_running(&format!("run-{}", SIDS[0])).unwrap_or(false));
    assert!(lock(&app.control).nonce(SIDS[0]).is_none(), "no control session left behind");
    assert!(runindex::entries(&app.data.join("runs.jsonl")).is_empty(), "no index line for a run that never started");
}

#[test]
fn one_click_setup_offers_nothing_for_an_unverified_source_and_runs_nothing() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(code(&app.setup_plan("nope").unwrap_err()), "unknown_harness");
    let v = app.setup_plan("codex").unwrap();
    assert_eq!(v["manual"], "source_not_verified", "{v}");
    assert!(v.get("plan").is_none());
    let token = app.setup_consent("codex", &"a".repeat(64)).unwrap();
    let token = token["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 32);
    assert_eq!(code(&app.setup_consent("codex", "not-a-hash").unwrap_err()), "bad_hash");
    assert_eq!(code(&app.setup_run("codex", &token).unwrap_err()), "source_not_verified");
    assert!(!t.home().join(".claude/vajra/audit.log").exists() || !fs::read_to_string(t.home().join(".claude/vajra/audit.log")).unwrap().contains("setup id="), "nothing ran, nothing audited");
    assert!(!format!("{:?}", app.consents).contains(&token));
}

/// D7, bhishma C7: with the catalog verified (bhishma, 2026-12-01) the Engine row offers one click, and a plan, consent
/// or run that the flow's own checks refuse still creates nothing under HOME.
#[test]
fn the_engine_install_is_gated_in_plan_consent_and_run() {
    let t = Tmp::new();
    let app = t.app();
    app.set_resources(t.home().join("no-resources"));
    let v = app.setup_plan("engine").unwrap();
    // The catalog now carries the security review's sign-off, so the gate is open: the refusal comes from the flow's own
    // checks (here: no bundled engine and no terminal registry wired), never from `source_not_verified`.
    assert!(crate::providers::catalog::catalog().unwrap().engine_scripts.verified());
    assert_ne!(v["manual"], "source_not_verified", "{v}");
    assert_eq!(v["id"], "engine");
    assert!(v.get("plan").is_none(), "{v}");
    assert_ne!(code(&app.setup_run("engine", &"b".repeat(32)).unwrap_err()), "source_not_verified", "an unconsented token is refused by the flow");
    assert!(!t.home().join(".claude/.vajra-install").exists(), "no work area was made");
    assert!(!t.home().join(".claude/skills/vajra").exists(), "nothing was installed");
    let l = app.setup_list().unwrap();
    assert_eq!(l["engine"]["one_click"], true, "{l}");
    assert_eq!(l["engine"]["state"], "missing", "{l}");
}

/// Red team G2 M1: with one-click off, the Terminal line the Engine row and the checks show installs from the engine
/// bundled in the app, not from a skills-folder copy a clean Mac doesn't have, and never ends in a Claude Code command.
#[test]
fn the_terminal_line_installs_from_the_bundled_engine_on_a_clean_mac() {
    use crate::providers::install::engine::{manual, Pin};
    let t = Tmp::new();
    let _ = fs::remove_dir_all(t.home().join(".claude/skills/vajra"));
    let app = t.app();
    *lock(&app.test_check_rows) = None;
    let res = Path::new(env!("CARGO_MANIFEST_DIR")).join("gen");
    app.set_resources(res.clone());
    let fallback = crate::providers::catalog::catalog().unwrap().engine_scripts.manual_command.clone();
    let want = manual::line(&t.home(), Some(&res), &Pin::built(), &fallback).command;
    let l = app.setup_list().unwrap();
    assert_eq!(l["engine"]["command"], want.as_str(), "{l}");
    if Pin::built().tree_ok {
        assert!(want.starts_with("echo '") && want.contains("shasum -a 256 -c") && want.contains(&res.join("engine/engine.tgz").display().to_string()), "{want}");
        assert_eq!((&l["engine"]["line"], &l["engine"]["reason"]), (&json!("bundled"), &Value::Null), "{l}");
    } else {
        // Walkthrough F2: an unpinned build (the engine pack differs from its manifest) shows no line, never the
        // catalog's, which names a skills-folder copy a clean Mac doesn't have.
        assert_eq!(want, "", "{want}");
        assert_eq!((&l["engine"]["line"], &l["engine"]["reason"]), (&Value::Null, &json!("no_bundled_engine")), "{l}");
    }
    let pre = app.preflight().unwrap();
    let workflow = pre["rows"].as_array().unwrap().iter().find(|r| r["name"] == "workflow").unwrap();
    assert_eq!(workflow["fix"], want.as_str(), "{workflow}");
    // Review on #302: with no line, the failed row still says what to do, by a code the screen words.
    let reason = if want.is_empty() { json!("no_bundled_engine") } else { Value::Null };
    assert_eq!(workflow.get("fix_reason").cloned().unwrap_or(Value::Null), reason, "{workflow}");
    // bhishma on #283: a folder left at the skills folder with no installer gets no line (it could only fail) and a
    // plain reason.
    fs::create_dir_all(t.home().join(".claude/skills/vajra/workflows")).unwrap();
    let l = app.setup_list().unwrap();
    assert_eq!(l["engine"]["command"], "", "{l}");
    assert_eq!((&l["engine"]["line"], &l["engine"]["reason"]), (&Value::Null, &json!("leftover_folder")), "{l}");
    let pre = app.preflight().unwrap();
    let workflow = pre["rows"].as_array().unwrap().iter().find(|r| r["name"] == "workflow").unwrap();
    assert_eq!((&workflow["fix"], &workflow["fix_reason"]), (&json!(""), &json!("leftover_folder")), "{workflow}");
    // A copy with its own installer: the catalog's line runs it.
    fs::create_dir_all(t.home().join(".claude/skills/vajra/scripts")).unwrap();
    fs::write(t.home().join(".claude/skills/vajra/scripts/install.sh"), "#!/bin/bash\n").unwrap();
    let l = app.setup_list().unwrap();
    assert_eq!(l["engine"]["command"], fallback.as_str(), "{l}");
    assert_eq!((&l["engine"]["line"], &l["engine"]["reason"]), (&json!("skills_copy"), &Value::Null), "{l}");
}

fn app_with_placement_bundle(t: &Tmp) -> App {
    use crate::providers::install::engine::{bundle, pack, Pin};
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(t.home().join(".claude/vajra"), fs::Permissions::from_mode(0o700)).unwrap();
    let mut app = t.app();
    let root = t.0.join("restore-bundle-source");
    let mut files = std::collections::BTreeMap::new();
    for (name, contents) in [
        ("package.json", r#"{"version":"0.6.2"}"#),
        ("bundled-agents/arjuna.md", "arjuna"),
        ("bundled-agents/bhima.md", "bhima"),
        ("bundled-skills/spec/SKILL.md", "# spec"),
        ("workflows/vajra-deliver.js", "agentType: 'arjuna'"),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
        files.insert(name, pack::sha256_hex(contents.as_bytes()));
    }
    fs::write(root.join("manifest.json"), json!({ "files": files }).to_string()).unwrap();
    let packed = pack::pack(&root).unwrap();
    let resources = t.0.join("restore-resources");
    let resource = resources.join(bundle::RESOURCE);
    fs::create_dir_all(resource.parent().unwrap()).unwrap();
    fs::write(resource, packed.tgz).unwrap();
    app.set_resources(resources);
    app.restore_bundle_pin = Some(Pin {
        sha256: packed.sha256, version: packed.version, tree_ok: packed.tree_ok,
        unpacked: packed.unpacked, files: packed.files, release: false,
    });
    app
}

/// bhishma L4, L7 and L8 on #332: Setup names an engine-placed skill that changed or an agent that is gone, and the
/// owner's choice writes only the app's record (nothing in Claude Code's folders).
#[test]
fn setup_names_changed_placed_entries_and_the_owner_keeps_or_offers_them() {
    use crate::providers::install::engine::placed;
    let t = Tmp::under(&std::env::temp_dir().canonicalize().unwrap());
    let app = app_with_placement_bundle(&t);
    let skill = t.home().join(".claude/skills/spec");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "my edits").unwrap();
    let hash = crate::providers::install::engine::pack::sha256_hex(b"# spec");
    let record = json!({ "agents": { "bhima.md": { "sha256": hash } }, "skills": { "spec": { "contents": { "SKILL.md": hash } } } });
    fs::write(t.0.join("data").join(placed::FILE), record.to_string()).unwrap();
    let l = app.setup_list().unwrap();
    assert_eq!(l["engine"]["placed"], json!([{ "kind": "agent", "name": "bhima.md", "state": "removed" }, { "kind": "skill", "name": "spec", "state": "changed" }]), "{l}");
    app.setup_placed("skill", "spec", "keep").unwrap();
    app.setup_placed("agent", "bhima.md", "offer").unwrap();
    assert_eq!(app.setup_list().unwrap()["engine"]["placed"], json!([]));
    assert_eq!(fs::read_to_string(skill.join("SKILL.md")).unwrap(), "my edits", "the folder is never touched");
    for (kind, name, action, want) in [
        ("tool", "spec", "keep", "bad_request"),
        ("skill", "spec", "delete", "bad_request"),
        ("skill", "../spec", "keep", "bad_request"),
        ("skill", ".hidden", "keep", "bad_request"),
        ("agent", "bhima.md", "keep", "not_found"),
    ] {
        assert_eq!(code(&app.setup_placed(kind, name, action).unwrap_err()), want, "{kind} {name} {action}");
    }
}

#[test]
fn setup_offers_an_acknowledged_agent_before_fresh_engine_install() {
    use crate::providers::install::engine::placed;
    let t = Tmp::under(&std::env::temp_dir().canonicalize().unwrap());
    let app = app_with_placement_bundle(&t);
    let data = t.0.join("data");
    fs::write(data.join(placed::FILE), r#"{"agents":{"arjuna.md":{"mine":true},"legacy.md":{"mine":true}}}"#).unwrap();
    let engine = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(engine["state"], "missing");
    assert_eq!(engine["agents_missing"], Value::Null);
    assert_eq!(engine["placed"], json!([]));
    assert_eq!(engine["agents_to_restore"], json!(["arjuna.md"]));
    app.setup_placed("agent", "arjuna.md", "offer").unwrap();
    let record = placed::load(&data);
    assert!(!record.agents.contains_key("arjuna.md"));
    assert!(record.agents["legacy.md"].mine);
    assert_eq!(app.setup_list().unwrap()["engine"]["agents_to_restore"], json!([]));
}

#[test]
fn setup_preserves_restore_for_a_missing_required_agent_with_an_occupied_destination() {
    use crate::providers::install::engine::{place, placed};
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    let t = Tmp::under(&std::env::temp_dir().canonicalize().unwrap());
    let app = app_with_placement_bundle(&t);
    let data = t.0.join("data");
    let skill = t.home().join(".claude/skills/vajra");
    let agents = t.home().join(".claude/agents");
    fs::create_dir_all(skill.join("bundled-agents")).unwrap();
    fs::create_dir_all(skill.join("workflows")).unwrap();
    fs::create_dir_all(&agents).unwrap();
    let info = fs::metadata(&skill).unwrap();
    let marker = json!({ "version": "0.6.2", "tgz_sha256": "fixture" });
    fs::write(skill.join(place::MARKER), marker.to_string()).unwrap();
    let record = json!({ "version": "0.6.2", "tgz_sha256": "fixture", "dev": info.dev(), "ino": info.ino() });
    fs::write(data.join(place::RECORD), record.to_string()).unwrap();
    fs::write(skill.join("bundled-agents/arjuna.md"), "bundled").unwrap();
    fs::write(skill.join("workflows/flow.js"), "agentType: 'arjuna'").unwrap();
    fs::write(data.join(placed::FILE), r#"{"agents":{"arjuna.md":{"mine":true}}}"#).unwrap();
    let destination = agents.join("arjuna.md");
    symlink(agents.join("absent"), &destination).unwrap();
    let engine = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(engine["agents_missing"], 1);
    assert_eq!(engine["agents_occupied"], json!(["arjuna.md"]));
    assert_eq!(engine["agents_to_restore"], json!([]));
    let error = app.setup_placed("agent", "arjuna.md", "offer").unwrap_err();
    assert_eq!(code(&error), "agent_destination_occupied");
    assert!(placed::load(&data).agents["arjuna.md"].mine);
    fs::remove_file(&destination).unwrap();
    fs::set_permissions(&agents, fs::Permissions::from_mode(0o500)).unwrap();
    let read_only = app.setup_list().unwrap()["engine"].clone();
    let error = app.setup_placed("agent", "arjuna.md", "offer").unwrap_err();
    fs::set_permissions(&agents, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(read_only["agents_missing"], 1);
    assert_eq!(read_only["agents_occupied"], json!(["arjuna.md"]));
    assert_eq!(read_only["agents_to_restore"], json!([]));
    assert_eq!(code(&error), "agent_destination_occupied");
    assert!(placed::load(&data).agents["arjuna.md"].mine);
    assert_eq!(app.setup_list().unwrap()["engine"]["required_agents_to_restore"], json!(["arjuna.md"]));

    let skills = skill.parent().unwrap();
    let writable = fs::metadata(skills).unwrap().permissions();
    fs::set_permissions(skills, fs::Permissions::from_mode(0o500)).unwrap();
    assert!(crate::providers::install::engine::extras::agent_destination_vacant(&t.home(), "arjuna.md"));
    let blocked = app.setup_list().unwrap()["engine"].clone();
    let error = app.setup_placed("agent", "arjuna.md", "offer").unwrap_err();
    fs::set_permissions(skills, writable).unwrap();
    assert_eq!(blocked["agents_missing"], 1);
    assert_eq!(blocked["agents_occupied"], json!(["arjuna.md"]));
    assert_eq!(blocked["agents_to_restore"], json!([]));
    assert_eq!(blocked["required_agents_to_restore"], json!([]));
    assert_eq!(blocked["placed"], json!([]));
    assert_eq!(code(&error), "engine_destination_not_writable");
    assert!(placed::load(&data).agents["arjuna.md"].mine);
    let ready = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(ready["agents_occupied"], json!([]));
    assert_eq!(ready["agents_to_restore"], json!(["arjuna.md"]));

    let workflows = skill.join("workflows");
    let saved_workflows = t.home().join("saved-workflows");
    fs::rename(&workflows, &saved_workflows).unwrap();
    let damaged = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(damaged["agents_missing"], 1);
    assert_eq!(damaged["placed"], json!([]));
    assert_eq!(damaged["agents_to_restore"], json!(["arjuna.md"]));
    assert_eq!(damaged["agents_manual_restore"], json!([]));
    app.setup_placed("agent", "arjuna.md", "offer").unwrap();
    assert!(!placed::load(&data).agents.contains_key("arjuna.md"));
    fs::rename(&saved_workflows, &workflows).unwrap();
    fs::write(data.join(placed::FILE), r#"{"agents":{"arjuna.md":{"mine":true}}}"#).unwrap();

    let source = skill.join("bundled-agents/arjuna.md");
    fs::remove_file(&source).unwrap();
    fs::write(data.join(placed::FILE), r#"{"agents":{"arjuna.md":{"mine":true},"bhima.md":{"mine":true}}}"#).unwrap();
    let incomplete = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(incomplete["agents_missing"], 1, "only the recorded agent required by the workflow counts in Welcome");
    assert_eq!(incomplete["placed"], json!([]));
    assert_eq!(incomplete["agents_to_restore"], json!(["arjuna.md", "bhima.md"]));
    assert_eq!(incomplete["required_agents_to_restore"], json!(["arjuna.md"]));
    fs::remove_dir(source.parent().unwrap()).unwrap();
    let missing_directory = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(missing_directory["agents_missing"], 1);
    assert_eq!(missing_directory["required_agents_to_restore"], json!(["arjuna.md"]));
    app.setup_placed("agent", "arjuna.md", "offer").unwrap();
    assert!(!placed::load(&data).agents.contains_key("arjuna.md"));
    let scheduled = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(scheduled["agents_missing"], 1, "Welcome still needs the scheduled agent");
    assert_eq!(scheduled["required_agents_to_restore"], json!([]), "Add back was already chosen");
    assert_eq!(scheduled["agents_to_restore"], json!(["bhima.md"]));
    app.setup_placed("agent", "bhima.md", "offer").unwrap();
    assert_eq!(app.setup_list().unwrap()["engine"]["agents_missing"], 1, "the optional scheduled agent does not block Welcome");
    fs::write(&destination, "restored").unwrap();
    assert_eq!(app.setup_list().unwrap()["engine"]["agents_missing"], 0);
    fs::remove_file(&destination).unwrap();
    fs::create_dir(source.parent().unwrap()).unwrap();
    fs::write(&source, "bundled").unwrap();
    fs::write(data.join(placed::FILE), r#"{"agents":{"arjuna.md":{"mine":true}}}"#).unwrap();

    fs::create_dir(skill.join(".git")).unwrap();
    let git_copy = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(git_copy["agents_missing"], 1);
    assert_eq!(git_copy["required_agents_manual_restore"], json!(["arjuna.md"]));
    assert_eq!(git_copy["agents_to_restore"], json!([]));
    let error = app.setup_placed("agent", "arjuna.md", "offer").unwrap_err();
    assert_eq!(code(&error), "engine_agent_restore_manual");
    assert!(placed::load(&data).agents["arjuna.md"].mine);
    fs::remove_dir(skill.join(".git")).unwrap();
    app.setup_placed("agent", "arjuna.md", "offer").unwrap();
    assert!(!placed::load(&data).agents.contains_key("arjuna.md"));
}

#[test]
fn setup_placed_audit_refuses_linked_directories_and_logs() {
    use crate::providers::install::engine::placed;
    use std::os::unix::fs::{PermissionsExt, symlink};

    let t = Tmp::under(&std::env::temp_dir().canonicalize().unwrap());
    let app = app_with_placement_bundle(&t);
    let data = t.0.join("data");
    let record = json!({ "agents": { "arjuna.md": {}, "bhima.md": {} }, "skills": { "spec": {} } });
    fs::write(data.join(placed::FILE), record.to_string()).unwrap();
    let state = t.home().join(".claude/vajra");
    let outside_dir = t.0.join("outside-state");
    fs::rename(&state, &outside_dir).unwrap();
    let outside_log = outside_dir.join("audit.log");
    fs::write(&outside_log, "untouched\n").unwrap();
    fs::set_permissions(&outside_log, fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&outside_dir, &state).unwrap();

    app.setup_placed("skill", "spec", "keep").unwrap();
    assert!(placed::load(&data).skills["spec"].mine);
    assert_eq!(fs::read_to_string(&outside_log).unwrap(), "untouched\n");
    assert_eq!(fs::metadata(&outside_log).unwrap().permissions().mode() & 0o777, 0o644);

    fs::remove_file(&state).unwrap();
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    let log = state.join("audit.log");
    fs::hard_link(&outside_log, &log).unwrap();
    app.setup_placed("agent", "bhima.md", "keep").unwrap();
    assert!(placed::load(&data).agents["bhima.md"].mine);
    assert_eq!(fs::read_to_string(&outside_log).unwrap(), "untouched\n");
    assert_eq!(fs::metadata(&outside_log).unwrap().permissions().mode() & 0o777, 0o644);

    fs::remove_file(&log).unwrap();
    app.setup_placed("agent", "arjuna.md", "offer").unwrap();
    assert!(fs::read_to_string(&log).unwrap().contains("SETUP desktop-control reason=\"setup id=engine placed kind=agent action=offer\""));
    assert_eq!(fs::metadata(&log).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn setup_does_not_wait_for_a_pinned_bundle_fifo() {
    use crate::providers::install::engine::{bundle, placed};

    let t = Tmp::under(&std::env::temp_dir().canonicalize().unwrap());
    let app = app_with_placement_bundle(&t);
    fs::write(t.0.join("data").join(placed::FILE), r#"{"skills":{"spec":{"mine":true}}}"#).unwrap();
    let resource = t.0.join("restore-resources").join(bundle::RESOURCE);
    fs::remove_file(&resource).unwrap();
    let path = std::ffi::CString::new(resource.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: the terminated path points into the test directory.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(app.setup_list()); });
    let setup = rx.recv_timeout(Duration::from_secs(20)).expect("Setup waited for a bundle FIFO writer").unwrap();
    assert_eq!(setup["engine"]["placement_repair_allowed"], false);
    assert_eq!(setup["engine"]["skills_manual_restore"], json!(["spec"]));
}

#[test]
fn setup_does_not_wait_for_an_ownership_record_fifo() {
    use crate::providers::install::engine::place;

    let t = Tmp::under(&std::env::temp_dir().canonicalize().unwrap());
    let app = t.app();
    fs::create_dir_all(t.home().join(".claude/skills/vajra")).unwrap();
    let fifo = t.0.join("data").join(place::RECORD);
    let path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: the path is terminated and points into the test directory.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(app.setup_list()); });
    let setup = rx.recv_timeout(Duration::from_secs(20)).expect("Setup waited for a FIFO writer").unwrap();
    assert_eq!(setup["engine"]["placement_repair_allowed"], false);
}

#[test]
fn user_owned_engine_keeps_a_removed_skills_record_and_offers_manual_restore() {
    use crate::providers::install::engine::{bundle, place, placed};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let t = Tmp::under(&std::env::temp_dir().canonicalize().unwrap());
    let mut app = app_with_placement_bundle(&t);
    let data = t.0.join("data");
    let checkout = t.home().join(".claude/skills/vajra");
    fs::create_dir_all(checkout.join(".git")).unwrap();
    fs::create_dir_all(checkout.join("bundled-skills/spec")).unwrap();
    fs::write(data.join(placed::FILE), r#"{"skills":{"spec":{}}}"#).unwrap();
    let engine = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(engine["placement_repair_allowed"], false);
    assert_eq!(engine["skills_manual_restore"], json!(["spec"]));
    let error = app.setup_placed("skill", "spec", "offer").unwrap_err();
    assert_eq!(code(&error), "engine_skill_restore_manual");
    assert!(placed::load(&data).skills.contains_key("spec"));
    app.setup_placed("skill", "spec", "keep").unwrap();
    let engine = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(engine["placed"], json!([]));
    assert_eq!(engine["skills_manual_restore"], json!(["spec"]));

    fs::remove_dir(checkout.join(".git")).unwrap();
    let info = fs::metadata(&checkout).unwrap();
    let marker = json!({ "version": "0.6.2", "tgz_sha256": "fixture" });
    fs::write(checkout.join(place::MARKER), marker.to_string()).unwrap();
    let record = json!({ "version": "0.6.2", "tgz_sha256": "fixture", "dev": info.dev(), "ino": info.ino() });
    fs::write(data.join(place::RECORD), record.to_string()).unwrap();
    let engine = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(engine["placed"], json!([]));
    assert_eq!(engine["skills_to_restore"], json!(["spec"]));

    fs::write(data.join(placed::FILE), r#"{"skills":{"legacy-spec":{"mine":true},"spec":{"mine":true}}}"#).unwrap();
    let engine = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(engine["skills_to_restore"], json!(["spec"]));
    assert_eq!(engine["skills_manual_restore"], json!(["legacy-spec"]));
    assert_eq!(code(&app.setup_placed("skill", "legacy-spec", "offer").unwrap_err()), "engine_skill_restore_manual");
    assert!(placed::load(&data).skills["legacy-spec"].mine);
    fs::write(data.join(placed::FILE), r#"{"skills":{"spec":{"mine":true}}}"#).unwrap();

    app.restore_bundle_pin.as_mut().unwrap().tree_ok = false;
    let engine = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(engine["placement_repair_allowed"], false);
    assert_eq!(engine["skills_to_restore"], json!([]));
    assert_eq!(engine["skills_manual_restore"], json!(["spec"]));
    assert_eq!(code(&app.setup_placed("skill", "spec", "offer").unwrap_err()), "engine_skill_restore_manual");
    assert!(placed::load(&data).skills["spec"].mine);
    app.restore_bundle_pin.as_mut().unwrap().tree_ok = true;

    let destination = t.home().join(".claude/skills/spec");
    fs::create_dir(&destination).unwrap();
    let error = app.setup_placed("skill", "spec", "offer").unwrap_err();
    assert_eq!(code(&error), "skill_destination_occupied");
    assert!(placed::load(&data).skills["spec"].mine);
    fs::remove_dir(&destination).unwrap();

    let skills = checkout.parent().unwrap();
    let physical = t.home().join("real-skills");
    fs::rename(skills, &physical).unwrap();
    std::os::unix::fs::symlink(&physical, skills).unwrap();
    let engine = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(engine["placed"], json!([]));
    assert_eq!(engine["placement_repair_allowed"], false);
    assert_eq!(engine["skills_manual_restore"], json!(["spec"]));
    assert_eq!(code(&app.setup_placed("skill", "spec", "offer").unwrap_err()), "engine_skill_restore_manual");
    assert!(placed::load(&data).skills["spec"].mine);
    std::os::unix::fs::symlink("missing", &destination).unwrap();
    assert_eq!(app.setup_list().unwrap()["engine"]["skills_manual_restore"], json!([]));
    fs::remove_file(&destination).unwrap();
    fs::remove_file(skills).unwrap();
    fs::rename(&physical, skills).unwrap();

    let writable = fs::metadata(skills).unwrap().permissions();
    fs::set_permissions(skills, fs::Permissions::from_mode(0o500)).unwrap();
    let read_only = app.setup_list().unwrap()["engine"].clone();
    let error = app.setup_placed("skill", "spec", "offer").unwrap_err();
    fs::set_permissions(skills, writable).unwrap();
    assert_eq!(read_only["skills_to_restore"], json!([]));
    assert_eq!(read_only["skills_occupied"], json!(["spec"]));
    assert_eq!(read_only["placed"], json!([]));
    assert_eq!(read_only["skills_manual_restore"], json!([]));
    assert_eq!(code(&error), "skill_destination_occupied");
    assert!(placed::load(&data).skills["spec"].mine);

    let writable = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(writable["skills_to_restore"], json!(["spec"]));
    assert_eq!(writable["skills_occupied"], json!([]));

    let workflow = t.home().join(".claude/workflows/vajra-deliver.js");
    fs::create_dir_all(workflow.parent().unwrap()).unwrap();
    let dotfiles_workflow = t.home().join("dotfiles-workflow.js");
    fs::write(&dotfiles_workflow, "agentType: 'arjuna'").unwrap();
    std::os::unix::fs::symlink(&dotfiles_workflow, &workflow).unwrap();
    let linked = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(linked["placement_repair_block"], json!("workflows_link"));
    assert_eq!(linked["skills_to_restore"], json!([]));
    assert_eq!(linked["skills_occupied"], json!(["spec"]));
    assert_eq!(code(&app.setup_placed("skill", "spec", "offer").unwrap_err()), "workflows_link");
    assert!(placed::load(&data).skills["spec"].mine);
    assert_eq!(fs::read_to_string(&dotfiles_workflow).unwrap(), "agentType: 'arjuna'");
    fs::remove_file(&workflow).unwrap();
    assert_eq!(app.setup_list().unwrap()["engine"]["skills_to_restore"], json!(["spec"]));

    let workflows = workflow.parent().unwrap();
    let writable = fs::metadata(workflows).unwrap().permissions();
    fs::write(&workflow, "old workflow").unwrap();
    fs::set_permissions(workflows, fs::Permissions::from_mode(0o500)).unwrap();
    let stale = app.setup_list().unwrap()["engine"].clone();
    let error = app.setup_placed("skill", "spec", "offer").unwrap_err();
    fs::set_permissions(workflows, writable.clone()).unwrap();
    assert_eq!(stale["placement_repair_block"], json!("workflows_not_writable"));
    assert_eq!(stale["skills_occupied"], json!(["spec"]));
    assert_eq!(stale["skills_to_restore"], json!([]));
    assert_eq!(code(&error), "workflows_not_writable");
    assert!(placed::load(&data).skills["spec"].mine);
    assert_eq!(fs::read_to_string(&workflow).unwrap(), "old workflow");

    fs::write(&workflow, "agentType: 'arjuna'").unwrap();
    fs::set_permissions(workflows, fs::Permissions::from_mode(0o500)).unwrap();
    let matching = app.setup_list().unwrap()["engine"].clone();
    fs::set_permissions(workflows, writable).unwrap();
    assert_eq!(matching["placement_repair_block"], Value::Null);
    assert_eq!(matching["skills_occupied"], json!([]));
    assert_eq!(matching["skills_to_restore"], json!(["spec"]));

    let resources = t.0.join("restore-resources");
    let pin = app.restore_bundle_pin.as_ref().unwrap();
    let engine = bundle::load(&resources, pin).unwrap();
    let destination = place::Place::open(&t.home(), &data, place::uid()).unwrap();
    let staged = destination.stage(&engine, &pin.sha256).unwrap();
    let journal = destination.swap_in(&staged, &destination.found()).unwrap();
    let journal = destination.save_before(&journal, place::Before {
        workflows: [("vajra-deliver.js".into(), Some(b"older workflow".to_vec()))].into(),
        sig: None, flag: false, added: Default::default(),
    }).unwrap();
    let writable = fs::metadata(workflows).unwrap().permissions();
    fs::set_permissions(workflows, fs::Permissions::from_mode(0o500)).unwrap();
    let pending = app.setup_list().unwrap()["engine"].clone();
    let error = app.setup_placed("skill", "spec", "offer").unwrap_err();
    fs::set_permissions(workflows, writable).unwrap();
    assert_eq!(pending["placement_repair_block"], json!("workflows_not_writable"));
    assert_eq!(pending["skills_occupied"], json!(["spec"]));
    assert_eq!(pending["skills_to_restore"], json!([]));
    assert_eq!(code(&error), "workflows_not_writable");
    assert!(placed::load(&data).skills["spec"].mine);
    assert_eq!(app.setup_list().unwrap()["engine"]["skills_to_restore"], json!(["spec"]));
    destination.roll_back(&journal).unwrap();

    let state = t.home().join(".claude/vajra");
    let physical_state = t.home().join("real-vajra-state");
    fs::rename(&state, &physical_state).unwrap();
    std::os::unix::fs::symlink(&physical_state, &state).unwrap();
    let unsafe_state = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(unsafe_state["placement_repair_block"], json!("engine_state_unsafe"));
    assert_eq!(unsafe_state["skills_to_restore"], json!([]));
    assert_eq!(unsafe_state["skills_occupied"], json!(["spec"]));
    assert_eq!(code(&app.setup_placed("skill", "spec", "offer").unwrap_err()), "engine_state_unsafe");
    assert!(placed::load(&data).skills["spec"].mine);
    fs::remove_file(&state).unwrap();
    fs::rename(&physical_state, &state).unwrap();
    assert_eq!(app.setup_list().unwrap()["engine"]["skills_to_restore"], json!(["spec"]));

    let staging = t.home().join(".claude").join(place::WORK);
    let writable = fs::metadata(&staging).unwrap().permissions();
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o500)).unwrap();
    let read_only = app.setup_list().unwrap()["engine"].clone();
    let error = app.setup_placed("skill", "spec", "offer").unwrap_err();
    fs::set_permissions(&staging, writable).unwrap();
    assert_eq!(read_only["placement_repair_block"], json!("engine_staging_not_writable"));
    assert_eq!(read_only["skills_occupied"], json!(["spec"]));
    assert_eq!(read_only["skills_to_restore"], json!([]));
    assert_eq!(code(&error), "engine_staging_not_writable");
    assert!(placed::load(&data).skills["spec"].mine);
    assert_eq!(app.setup_list().unwrap()["engine"]["skills_to_restore"], json!(["spec"]));

    fs::rename(skills, &physical).unwrap();
    let claude = skills.parent().unwrap();
    let writable = fs::metadata(claude).unwrap().permissions();
    fs::set_permissions(claude, fs::Permissions::from_mode(0o500)).unwrap();
    let blocked = app.setup_list().unwrap()["engine"].clone();
    let error = app.setup_placed("skill", "spec", "offer").unwrap_err();
    fs::set_permissions(claude, writable).unwrap();
    assert_eq!(blocked["skills_to_restore"], json!([]));
    assert_eq!(blocked["skills_occupied"], json!(["spec"]));
    assert_eq!(code(&error), "skill_destination_occupied");
    assert!(placed::load(&data).skills["spec"].mine);
    let ready = app.setup_list().unwrap()["engine"].clone();
    assert_eq!(ready["skills_to_restore"], json!(["spec"]));
    assert_eq!(ready["skills_occupied"], json!([]));

    app.setup_placed("skill", "spec", "offer").unwrap();
    assert!(!placed::load(&data).skills.contains_key("spec"));
}

// ---------------------------------------------------------------- ADR 16.6 at startup

/// A stored baseline copy with no anchor: `take_or_load` calls it tampered, so the app opens with agents off.
pub(super) fn break_baseline(data: &Path) {
    let d = data.join("control/git-baseline");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("global.config"), "[user]\n\tname = x\n").unwrap();
}

#[test]
fn the_app_opens_holding_the_git_baseline_and_builds_no_worker_runtime_until_asked() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(app.workers.agents_allowed(), Ok(()), "taken in open, before anything could launch");
    assert!(!app.workers.runtime_built(), "an idle app holds no runtime");
    drop(app);
    // The next open loads the same baseline.
    let again = t.app();
    assert_eq!(again.workers.agents_allowed(), Ok(()));
    assert_eq!(again.worker_disk().unwrap()["copies"], 0);
    assert_eq!(again.worker_clean_up().unwrap()["removed"], json!([]));
    assert!(!again.workers.runtime_built(), "Settings' disk line and Clean up build nothing");
    let pf = again.preflight().unwrap();
    assert!(!pf["rows"].as_array().unwrap().iter().any(|r| r["name"] == "Git settings for agents"), "{pf}");
}

#[test]
fn a_second_app_on_the_same_data_folder_refuses_every_launch_and_frees_it_when_the_first_quits() {
    let t = Tmp::new();
    let first = t.app();
    assert!(!first.other_instance());
    let second = t.app();
    assert!(second.other_instance());
    assert_eq!(second.swept_report()["other_instance"], true);
    let sid = "6ec0bd7f-11c0-43da-975e-2a8ad9ebae0c";
    let e = second.launch(sid, "20261105-1230", "c", &t.0.join("repo"), |_| Ok(vec!["true".into()]), false).unwrap_err();
    assert_eq!(code(&e), "agents_off", "{e}");
    assert!(e["detail"].as_str().unwrap().starts_with("Agents are off: another Vajra Desktop is open"), "{e}");
    assert_eq!(code(&second.worker_runtime(|| unreachable!("a second instance builds no runtime")).err().unwrap()), "agents_off");
    assert_eq!(first.workers.agents_allowed(), Ok(()), "the first app keeps its agents");
    drop(second);
    // bhishma Low: a worker unlinks and replaces lock files in both folders while the first app runs; a third app is
    // still refused (the locks are on the folders, which stay).
    let work = crate::vajra::gitw::work_root(&t.home());
    for f in [t.0.join("data/instance.lock"), work.join(".instance.lock")] {
        let _ = fs::remove_file(&f);
        fs::write(&f, "").unwrap();
    }
    assert!(t.app().other_instance(), "an unlinked and replaced lock file frees nothing");
    drop(first);
    let next = t.app();
    assert!(!next.other_instance(), "the locks end with the app that held them");
    assert_eq!(next.workers.agents_allowed(), Ok(()));
}

#[test]
fn a_broken_baseline_still_opens_the_app_but_refuses_every_launch_with_a_plain_line() {
    let t = Tmp::new();
    break_baseline(&t.0.join("data"));
    let app = t.app();
    let sid = "6ec0bd7f-11c0-43da-975e-2a8ad9ebae0b";
    let e = app.launch(sid, "20261105-1230", "c", &t.0.join("repo"), |_| Ok(vec!["true".into()]), false).unwrap_err();
    assert_eq!(code(&e), "agents_off", "{e}");
    assert!(e["detail"].as_str().unwrap().starts_with("Agents are off: the saved copy of your git settings"), "{e}");
    assert!(!app.sup.is_running(&format!("run-{sid}")).unwrap_or(false), "nothing spawned");
    assert!(lock(&app.control).nonce(sid).is_none(), "no control session was opened");
    assert_eq!(code(&app.worker_runtime(|| unreachable!("no runtime is built while agents are off")).err().unwrap()), "agents_off");
    let pf = app.preflight().unwrap();
    let row = pf["rows"].as_array().unwrap().iter().find(|r| r["name"] == "Git settings for agents").cloned().expect("the row");
    assert_eq!((row["ok"].clone(), pf["start_enabled"].clone()), (json!(false), json!(false)), "{pf}");
    assert_eq!(row["fix"], "", "a restart can't fix a tampered copy, so the row doesn't suggest one");
}

#[test]
fn with_no_developer_tools_startup_never_runs_git_and_offers_the_installer() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let (data, home) = (t.0.join("data"), t.home());
    // A git that leaves a mark when it runs: on a Mac without the tools, `/usr/bin/git` would open Apple's dialog.
    let git = t.0.join("fake-git");
    fs::write(&git, format!("#!/bin/sh\ntouch '{}'\nexit 1\n", t.0.join("git-ran").display())).unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let none = [t.0.join("no-tools")];
    let host = worker_host::WorkerHost::open(&git, &data, &home, None, &none, true);
    assert!(!t.0.join("git-ran").exists(), "git was never run");
    assert!(host.agents_allowed().unwrap_err().starts_with("Agents are off: git isn't installed."));
    assert_eq!(host.install_action(), Some(worker_host::INSTALL_DEV_TOOLS));
    let row = host.preflight_row().unwrap();
    assert_eq!((row["action"].as_str(), row["action_label"].as_str()), (Some("install_dev_tools"), Some("Install developer tools")), "{row}");
    // With the tools there, the same git is run for the take (so the check is what kept it from running above).
    fs::create_dir_all(t.0.join("tools/usr/bin")).unwrap();
    fs::write(t.0.join("tools/usr/bin/git"), "").unwrap();
    let host = worker_host::WorkerHost::open(&git, &data, &home, None, &[t.0.join("tools")], true);
    assert!(t.0.join("git-ran").exists());
    assert_eq!(host.install_action(), None, "a failed take is not a missing install");
}

#[test]
fn install_dev_tools_is_refused_while_git_is_installed() {
    let t = Tmp::new();
    let app = t.app();
    assert!(worker_host::git_installed(&worker_host::dev_roots()), "this machine has the tools");
    assert_eq!(code(&app.install_dev_tools().unwrap_err()), "not_needed");
}

/// #175 review: a core run's Claude lead and its Claude workers are launched with the resolved claude executable, never
/// the app's `~/.claude` folder.
#[test]
fn a_core_runs_claude_lead_and_workers_get_the_claude_executable_not_the_claude_folder() {
    let t = Tmp::new();
    fs::create_dir_all(t.home().join(".claude")).unwrap();
    let app = t.app();
    let want = t.fake_clis(&["claude", "codex"]).join("claude");
    let (lead, workers) = app.core_harness_bins();
    assert_eq!(lead, want, "the lead's argv[0]");
    assert_eq!(workers, want, "the workers' claude");
    assert!(lead.is_file() && !lead.ends_with(".claude"), "{}", lead.display());
}

#[test]
fn the_lead_shutdown_with_no_leads_ends_nothing_and_after_it_no_run_lead_starts() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(app.shutdown_leads(Duration::from_millis(100)), super::lead_start::LeadShutdown::default());
    let input = crate::sessions::argv::RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "main".into(), max_in_flight: 1, campaign: None, provider: None };
    let e = app.start_lead_run("p", input, t.0.to_str().unwrap(), "20261112-0930").unwrap_err();
    assert_eq!(e["error"], "quitting", "a quitting app refuses before it reads anything: {e}");
}

#[test]
fn opening_the_app_after_a_crash_kills_the_earlier_lifes_recorded_lead_first() {
    let t = Tmp::new();
    let data = t.0.join("data");
    fs::create_dir_all(&data).unwrap();
    let mark = "feedfacefeedfacefeedfacefeedface";
    let kid = super::recover::tests::marked_kid(mark);
    let pid = kid.0.id();
    let mut lead = kid;
    let lead = &mut lead.0;
    let o = crate::owned::Owner { pid, stamp: crate::procid::start_stamp(pid).unwrap(), cwd: "/tmp".into(), kind: crate::owned::Kind::Lead, run: Some("20261112-0930".into()), ticket: None, tries: 0, mark: Some(mark.into()) };
    crate::owned::Ledger::new(crate::owned::ledger_path(&data)).record(o).unwrap();
    let app = t.app();
    let gone = (0..150).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        lead.try_wait().unwrap().is_some()
    });
    if !gone {
        let _ = lead.kill();
    }
    let _ = lead.wait();
    assert!(gone, "App::open killed it before returning");
    assert_eq!(app.swept_report()["crash_reconcile"]["killed"], 1);
}

#[test]
fn a_second_app_on_the_same_data_folder_kills_nothing_and_starts_no_agent() {
    use std::os::unix::process::CommandExt;
    let t = Tmp::new();
    let first = t.app();
    let mut c = std::process::Command::new("/bin/sleep");
    c.arg("60");
    // SAFETY: setsid is async-signal-safe and has no preconditions.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut lead = c.spawn().unwrap();
    let pid = lead.id();
    // The first app's live lead, as its supervisor records it.
    let o = crate::owned::Owner { pid, stamp: crate::procid::start_stamp(pid).unwrap(), cwd: "/tmp".into(), kind: crate::owned::Kind::Lead, run: Some("20261112-0930".into()), ticket: None, tries: 0, mark: Some("feedface".into()) };
    first.owned_ledger().record(o).unwrap();
    let second = t.app();
    std::thread::sleep(Duration::from_millis(300));
    let alive = lead.try_wait().unwrap().is_none();
    let _ = lead.kill();
    let _ = lead.wait();
    assert!(alive, "the first app's live lead is not the second app's crash to clean up");
    assert_eq!(second.swept_report()["crash_reconcile"]["other_instance"], true);
    let spec = crate::sessions::SpawnSpec { argv: vec!["/bin/true".into()], cwd: t.0.clone(), rows: 24, cols: 80, redact: Default::default(), extra_env: vec![] };
    assert!(matches!(second.sup.spawn("lead-x", spec), Err(crate::sessions::SessionError::Ledger(_))), "and it starts no agent");
}

/// 6c-3 pruning at app start: a stale control session dir goes; one the run index names (a run that may be resumed,
/// whatever its harness or folder) and a Lead's recorded session stay. An index that can't be read whole prunes nothing.
#[test]
fn app_start_prunes_stale_control_dirs_and_keeps_every_indexed_session() {
    let t = Tmp::new();
    let control = t.0.join("data/control");
    let (stale, run, lead) = ("11111111-1111-4111-8111-111111111111", "22222222-2222-4222-8222-222222222222", "33333333-3333-4333-8333-333333333333");
    for d in [stale, run, lead] {
        fs::create_dir_all(control.join(d).join("queue")).unwrap();
    }
    fs::create_dir_all(control.join("lead/r1")).unwrap();
    fs::write(control.join("lead/r1/lead_session"), lead).unwrap();
    let line = json!({"campaign": "c1", "session_id": run, "run_id": "r1", "cwd": "/nonexistent/gone", "provider": "codex"});
    fs::write(t.0.join("data/runs.jsonl"), format!("{line}\n")).unwrap();
    drop(t.app());
    assert!(!control.join(stale).exists(), "the stale dir went");
    assert!(control.join(run).is_dir() && control.join(lead).is_dir(), "indexed and Lead sessions stay");

    // An index over the cap (or unreadable) is not read in part: nothing is pruned.
    fs::create_dir_all(control.join(stale)).unwrap();
    fs::remove_file(t.0.join("data/runs.jsonl")).unwrap();
    fs::create_dir_all(t.0.join("data/runs.jsonl")).unwrap();
    drop(t.app());
    assert!(control.join(stale).is_dir(), "an index that can't be read prunes nothing");
}

/// #179 codex P1: a run's guarded record keeps its control dir even when a worker drops the run from `runs.jsonl` (or
/// removes the index). Its nonce and an acknowledged stop file survive the start. A guarded record that can't be read
/// whole (here a link in its place) prunes nothing at all.
#[test]
fn app_start_keeps_a_guarded_runs_session_dir_whatever_the_index_says() {
    let t = Tmp::new();
    let control = t.0.join("data/control");
    let (run_sid, stale) = ("55555555-5555-4555-8555-555555555555", "66666666-6666-4666-8666-666666666666");
    for d in [run_sid, stale] {
        fs::create_dir_all(control.join(d).join("queue")).unwrap();
    }
    fs::write(control.join(run_sid).join("nonce"), "n").unwrap();
    fs::write(control.join(run_sid).join("queue/stop-aa870dd40540481f0.json"), "{}").unwrap();
    fs::create_dir_all(control.join("lead/r2")).unwrap();
    fs::write(control.join("lead/r2/session"), run_sid).unwrap();
    // The index names no run at all: the worker removed it.
    let _ = fs::remove_file(t.0.join("data/runs.jsonl"));
    drop(t.app());
    assert!(control.join(run_sid).join("nonce").is_file(), "the guarded run's nonce stays");
    assert!(control.join(run_sid).join("queue/stop-aa870dd40540481f0.json").is_file(), "and its acknowledged stop");
    assert!(!control.join(stale).exists(), "a dir no record names still goes");

    // A link in a run record's place: the keep set can't be read reliably, so nothing is pruned.
    fs::create_dir_all(control.join(stale)).unwrap();
    fs::create_dir_all(control.join("lead/r3")).unwrap();
    std::os::unix::fs::symlink(control.join("lead/r2/session"), control.join("lead/r3/session")).unwrap();
    drop(t.app());
    assert!(control.join(stale).is_dir(), "an unreadable guarded record prunes nothing");
}

/// #179 review: a guarded record whose bytes are not a canonical session id (invalid UTF-8, which a lossy decode would
/// turn into a name matching no dir, or any other text) can't say which dir it keeps, so the start prunes nothing.
#[test]
fn app_start_prunes_nothing_when_a_guarded_record_is_not_a_session_id() {
    let t = Tmp::new();
    let control = t.0.join("data/control");
    let stale = "66666666-6666-4666-8666-666666666666";
    let _ = fs::remove_file(t.0.join("data/runs.jsonl"));
    fs::create_dir_all(control.join("lead/r2")).unwrap();
    for bad in [b"5555\xff5555-5555-4555-8555-555555555555".as_slice(), b"not-a-session".as_slice(), b"".as_slice()] {
        fs::create_dir_all(control.join(stale).join("queue")).unwrap();
        fs::write(control.join(stale).join("nonce"), "n").unwrap();
        fs::write(control.join("lead/r2/session"), bad).unwrap();
        drop(t.app());
        assert!(control.join(stale).join("nonce").is_file(), "record {bad:?} prunes nothing");
    }
    // A canonical id (with the trailing newline a hand edit leaves) is trusted again, and the dir it doesn't name goes.
    fs::write(control.join("lead/r2/session"), "55555555-5555-4555-8555-555555555555\n").unwrap();
    drop(t.app());
    assert!(!control.join(stale).exists(), "a valid record restores pruning");
}

/// 6c-3 pruning with the instance lock: a second app on the same data folder prunes nothing, since the dir it can't
/// place may be the first app's live session's. The first app's next start, alone, does prune it.
#[test]
fn a_second_app_prunes_no_control_dir() {
    let t = Tmp::new();
    let control = t.0.join("data/control");
    let first = t.app();
    let live = "44444444-4444-4444-8444-444444444444";
    fs::create_dir_all(control.join(live).join("queue")).unwrap();
    drop(t.app());
    assert!(control.join(live).is_dir(), "a second app leaves the first app's session dir");
    drop(first);
    drop(t.app());
    assert!(!control.join(live).exists(), "an app holding the folder prunes it");
}

/// A plain Codex Lead started through `start_run`, on a fake codex that records its argv and stays up (so the read-back
/// has a live Lead to end). Returns the app, its stream and the check the launch registered.
fn codex_lead(t: &Tmp) -> (App, String, LeadCheck) {
    use std::os::unix::fs::PermissionsExt;
    let mut app = t.app();
    let d = t.0.join("fakebin-codex-lead");
    fs::create_dir_all(&d).unwrap();
    let argv_log = t.0.join("lead-argv");
    // The argv is written to a temp name and renamed into place, so the log appears whole or not at all. Under full-suite
    // load a test that saw `> file` create the file could read it before `printf` filled it (the flake: an argv of "-c").
    let body = format!(
        "#!/bin/sh\ncase \"$1\" in --version) echo '0.166.0 (fake)';; login) echo 'Logged in';; *) printf '%s\\n' \"$@\" > '{log}.part' && mv '{log}.part' '{log}'; exec sleep 30;; esac\n",
        log = argv_log.display()
    );
    fs::write(d.join("codex"), body).unwrap();
    fs::set_permissions(d.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
    app.provider_dirs = Some(vec![d]);
    let input = RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: Some("codex".into()) };
    let r = app.start_run(input, &t.0.join("repo").to_string_lossy()).unwrap();
    let stream = r["stream"].as_str().unwrap().to_string();
    let c = lock(&app.lead_checks).get(&stream).cloned().expect("a Codex Lead registers its first-turn read-back");
    // A deadline, not a fixed count of short sleeps: a loaded machine can take seconds to exec the fake.
    let t0 = std::time::Instant::now();
    while !argv_log.is_file() && t0.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let argv = fs::read_to_string(&argv_log).unwrap_or_else(|e| panic!("the fake codex never wrote its argv within 20 s: {e}"));
    assert!(argv.contains(&format!("\"{}\"=\"none\"", c.marker.display())), "the marker is a deny entry of the launch: {argv}");
    assert!(!argv.lines().any(|l| l == "-s" || l == "--sandbox" || l.starts_with("--sandbox=")), "{argv}");
    assert!(c.want.deny.contains(&c.marker) && c.codex_home == t.home().join(".codex") && !c.want.network);
    (app, stream, c)
}

/// Write a session file for the Lead's project into the temp home's Codex folder, with one `turn_context` whose
/// file-system entries are `entries` and whose sandbox is `sandbox` (S12's shapes).
fn lead_rollout(t: &Tmp, c: &LeadCheck, name: &str, sandbox: &str, entries: &str) {
    let day = t.home().join(".codex/sessions/2026/11/13");
    fs::create_dir_all(&day).unwrap();
    let cwd = c.want.cwd.display();
    let text = format!(
        "{{\"type\":\"session_meta\",\"payload\":{{\"cwd\":\"{cwd}\",\"originator\":\"codex-tui\"}}}}\n{{\"type\":\"turn_context\",\"payload\":{{\"cwd\":\"{cwd}\",\"approval_policy\":\"never\",\"sandbox_policy\":{sandbox},\"file_system_sandbox_policy\":{entries}}}}}\n"
    );
    fs::write(day.join(format!("rollout-2026-11-13T16-38-01-{name}.jsonl")), text).unwrap();
}

/// The entries the Lead's profile shows when it is in force: `/` read, each deny dir (the marker too) denied, the
/// project and the temp dir writable.
fn lead_entries(c: &LeadCheck) -> String {
    let mut es = vec![r#"{"path":{"type":"path","path":"/"},"access":"read"}"#.to_string()];
    es.extend(c.want.deny.iter().map(|d| format!(r#"{{"path":{{"type":"path","path":"{}"}},"access":"deny"}}"#, d.display())));
    es.extend([&c.want.cwd, &c.want.ticket_tmp].iter().map(|d| format!(r#"{{"path":{{"type":"path","path":"{}"}},"access":"write"}}"#, d.display())));
    format!(r#"{{"kind":"restricted","entries":[{}]}}"#, es.join(","))
}

/// bhishma MUST (S12): a plain Codex Lead whose first turn ran with a sandbox flag beating its profile (S12's observed
/// `danger-full-access`, no file-system policy) is ended, and says why on its stream.
#[test]
fn a_codex_lead_a_sandbox_flag_beat_is_ended_fail_closed() {
    let t = Tmp::outside_temp();
    let (app, stream, c) = codex_lead(&t);
    let sub = app.bus.subscribe();
    app.check_codex_leads();
    assert!(app.sup.is_running(&stream).unwrap(), "no session file yet: the Lead runs on, waiting for its first turn");
    assert!(lock(&app.lead_checks).contains_key(&stream));
    lead_rollout(&t, &c, "flag", r#"{"type":"danger-full-access"}"#, "null");
    app.check_codex_leads();
    let t0 = std::time::Instant::now();
    while app.sup.is_running(&stream).unwrap_or(false) && t0.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!app.sup.is_running(&stream).unwrap(), "the Lead is ended");
    assert!(!lock(&app.lead_checks).contains_key(&stream));
    let said = collect_changes(&sub, Duration::from_secs(1)).map(|p| p.to_string()).unwrap_or_default();
    assert!(said.contains(&stream), "the reason is pushed on the Lead's own stream: {said}");
}

/// The Lead's own session file shows its profile in force (S12: the same with the user's own `sandbox_mode`): it runs
/// on and is not looked at again. An earlier session of the user's own, made before the launch, is never a candidate.
#[test]
fn a_codex_lead_whose_profile_shows_runs_on() {
    let t = Tmp::outside_temp();
    let (app, stream, c) = codex_lead(&t);
    lead_rollout(&t, &c, "ours", r#"{"type":"workspace-write","network_access":false,"exclude_tmpdir_env_var":true,"exclude_slash_tmp":true}"#, &lead_entries(&c));
    // #241 re-check L2: Applied, then `LEAD_RECHECKS` more passes before the check is dropped.
    for _ in 0..=crate::desktop::LEAD_RECHECKS {
        app.check_codex_leads();
        assert!(app.sup.is_running(&stream).unwrap(), "the profile is in force");
    }
    assert!(!lock(&app.lead_checks).contains_key(&stream), "decided after its re-checks");
    app.sup.kill(&stream).unwrap();
}

/// bhishma #174 L2: the read-back is what proves the deny. A first turn that shows the profile otherwise in force, but
/// with no deny entry at all for the Vajra state folder (the one holding the signing key), ends the Lead. (A `read`
/// entry for it is `a_codex_lead_with_a_readable_vajra_dir_is_ended`.)
#[test]
fn a_codex_lead_whose_deny_is_missing_is_ended() {
    let t = Tmp::outside_temp();
    let (app, stream, c) = codex_lead(&t);
    // The Vajra state folder, first in the deny list (`vajra_deny_dirs`).
    let state = &c.want.deny[0];
    assert!(state.ends_with(".claude/vajra"), "{state:?}");
    let denied = format!(r#"{{"path":{{"type":"path","path":"{}"}},"access":"deny"}},"#, state.display());
    let entries = lead_entries(&c);
    assert!(entries.contains(&denied), "{entries}");
    lead_rollout(&t, &c, "open", LEAD_SANDBOX, &entries.replace(&denied, ""));
    app.check_codex_leads();
    assert!(lead_ended(&app, &stream), "the Lead is ended");
    assert!(!lock(&app.lead_checks).contains_key(&stream));
}

/// Wait up to 20 s for the Lead on `stream` to end; true if it did.
fn lead_ended(app: &App, stream: &str) -> bool {
    let t0 = std::time::Instant::now();
    while app.sup.is_running(stream).unwrap_or(false) && t0.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    !app.sup.is_running(stream).unwrap_or(false)
}

const LEAD_SANDBOX: &str = r#"{"type":"workspace-write","network_access":false,"exclude_tmpdir_env_var":true,"exclude_slash_tmp":true}"#;

/// PR 326 review (ADR-15 D5a): two plain Codex Leads in one project, and the sibling B is stopped before A's first turn
/// is read back. B's marked session file is still in A's window; it must stay excused, so A runs on.
#[test]
fn a_stopped_sibling_codex_lead_never_ends_a_pending_one() {
    let t = Tmp::outside_temp();
    let (app, a, ca) = codex_lead(&t);
    let input = RunInput { ask: "a second test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: Some("codex".into()) };
    let r = app.start_run(input, &t.0.join("repo").to_string_lossy()).unwrap();
    let b = r["stream"].as_str().unwrap().to_string();
    assert_ne!(a, b);
    let cb = lock(&app.lead_checks).get(&b).cloned().expect("the sibling registers its own read-back");
    assert_ne!(ca.marker, cb.marker, "each Lead has its own marker");
    // B's first turn lands (marked by B's marker only), then B is stopped before A's turn shows.
    lead_rollout(&t, &cb, "sibling", LEAD_SANDBOX, &lead_entries(&cb));
    app.sup.kill(&b).unwrap();
    assert!(lead_ended(&app, &b));
    app.check_codex_leads();
    assert!(app.sup.is_running(&a).unwrap(), "a stopped sibling's file never ends a healthy Lead");
    assert!(lock(&app.lead_checks).contains_key(&a), "A still waits for its own first turn");
    // A's own turn then shows its profile in force: A runs on through its re-checks.
    lead_rollout(&t, &ca, "ours", LEAD_SANDBOX, &lead_entries(&ca));
    for _ in 0..=crate::desktop::LEAD_RECHECKS {
        app.check_codex_leads();
        assert!(app.sup.is_running(&a).unwrap(), "A's profile is in force");
    }
    assert!(!lock(&app.lead_checks).contains_key(&a));
    // No check is pending now, so the ended sibling's marker drops out and excuses nothing more.
    app.check_codex_leads();
    assert!(!lock(&app.lead_markers).contains_key(&cb.marker));
    app.sup.kill(&a).unwrap();
}

/// bhishma-332 L1: the core re-runs the Start checks; the window's disabled button is not the only guard. Each failing
/// required check refuses a start by name with its fix, before any control session opens or anything is launched.
#[test]
fn start_run_is_refused_by_each_failing_start_check() {
    let t = Tmp::new();
    let app = t.app();
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    let input = || RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: None };
    let names: Vec<String> = super::passing_check_rows().into_iter().map(|r| r.name).collect();
    for name in &names {
        let mut rows = super::passing_check_rows();
        let r = rows.iter_mut().find(|r| &r.name == name).unwrap();
        (r.ok, r.detail, r.fix) = (false, "broken".into(), format!("fix {name}"));
        *lock(&app.test_check_rows) = Some(rows);
        let e = app.start_run(input(), &cwd).unwrap_err();
        assert_eq!((code(&e), e["check"].as_str(), e["fix"].as_str()), ("start_checks_failed", Some(name.as_str()), Some(format!("fix {name}").as_str())), "{e}");
        assert_eq!(e["detail"], format!("{name}: broken"), "{e}");
    }
    assert!(lock(&app.runs).is_empty(), "nothing was started");
    assert!(lock(&app.control).nonce(PSID).is_none() && lock(&app.lead_markers).is_empty(), "no control session, no marker");
}

/// bhishma on #337, L3: the gate reads the real Start checks when no test rows stand in. This temp home has no engine
/// installed, so a start is refused on exactly the first required row `preflight` itself reports as failing.
#[test]
fn start_run_reads_the_real_start_checks() {
    let t = Tmp::new();
    let app = t.app();
    *lock(&app.test_check_rows) = None;
    let pf = app.preflight().unwrap();
    assert_eq!(pf["start_enabled"], false, "{pf}");
    let first = pf["rows"].as_array().unwrap().iter().find(|r| r["ok"] != true && r["advisory"] != true).cloned().unwrap();
    let input = RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: None };
    let e = app.start_run(input, &t.0.join("repo").to_string_lossy()).unwrap_err();
    assert_eq!((code(&e), &e["check"], &e["fix"]), ("start_checks_failed", &first["name"], &first["fix"]), "{e}");
    assert!(lock(&app.runs).is_empty());
}

#[test]
fn setup_requires_effective_hooks_without_changing_the_classic_launch_gate() {
    let t = Tmp::new();
    let app = t.app();
    let target = t.0.join("linked-settings.json");
    fs::write(&target, r#"{"disableAllHooks":true}"#).unwrap();
    std::os::unix::fs::symlink(&target, t.home().join(".claude/settings.json")).unwrap();

    let setup = app.setup_preflight(None).unwrap();
    let hooks = setup["rows"].as_array().unwrap().iter().find(|row| row["name"] == "hooks registered").unwrap();
    assert_eq!(hooks["ok"], false, "{setup}");
    assert!(hooks["detail"].as_str().unwrap().contains("disabled all hooks"), "{setup}");
    assert_eq!(setup["start_enabled"], false, "{setup}");
    assert_eq!(app.preflight().unwrap()["start_enabled"], true);
    assert_eq!(app.start_gate(GateKind::Classic), Ok(()));
}

#[test]
fn setup_reports_invalid_cleanup_period_even_with_matching_hooks() {
    let t = Tmp::new();
    let app = t.app();
    let mut settings: Value = serde_json::from_slice(crate::providers::install::sandbox::Pinned::BUILT.hooks).unwrap();
    let path = t.home().join(".claude/settings.json");
    let check = || {
        let report = app.setup_preflight(None).unwrap();
        report["rows"].as_array().unwrap().iter().find(|row| row["name"] == "hooks registered").unwrap().clone()
    };
    for invalid in [json!("30"), json!(0), json!(-1), json!(1.5)] {
        settings["cleanupPeriodDays"] = invalid;
        fs::write(&path, settings.to_string()).unwrap();
        let hooks = check();
        assert_eq!(hooks["ok"], false, "{settings}");
        assert_eq!(hooks["checked"], false);
        assert_eq!(hooks["fix_reason"], "user_hook_settings_unread");
        assert!(hooks["detail"].as_str().unwrap().contains("whole number of at least 1"));
    }
    assert_eq!(app.start_gate(GateKind::Classic), Ok(()));

    for valid in [json!(1), json!(1.0), json!(30)] {
        settings["cleanupPeriodDays"] = valid;
        fs::write(&path, settings.to_string()).unwrap();
        assert_eq!(check()["ok"], true, "{settings}");
    }
}

#[test]
fn setup_does_not_clear_a_stale_post_tool_matcher_on_linked_settings() {
    let t = Tmp::new();
    let app = t.app();
    let stock = crate::providers::install::sandbox::Pinned::BUILT.hooks;
    let mut stale: Value = serde_json::from_slice(stock).unwrap();
    stale["hooks"]["PostToolUse"][0]["matcher"] = json!("StaleMatcher");
    let path = t.home().join(".claude/settings.json");
    let target = t.0.join("dotfiles-settings.json");
    let check = || {
        let report = app.setup_preflight(None).unwrap();
        report["rows"].as_array().unwrap().iter().find(|row| row["name"] == "hooks registered").unwrap().clone()
    };
    fs::write(&path, stale.to_string()).unwrap();
    assert_eq!(check()["ok"], false);
    fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let row = check();
    assert_eq!(row["ok"], false, "{row}");
    assert!(row["detail"].as_str().unwrap().contains("matchers or handlers"));
    fs::write(&target, stock).unwrap();
    assert_eq!(check()["ok"], true);
    assert_eq!(crate::providers::install::sandbox::current(&t.home()).unwrap_err(), "settings_link");
}

#[test]
fn setup_checks_the_selected_projects_local_guard_override() {
    let t = Tmp::new();
    let app = t.app();
    let roots = repos(&t, &["guard-off", "guard-on"]);
    let off = app.launch_project(&roots[0]).unwrap().1.id;
    let on = app.launch_project(&roots[1]).unwrap().1.id;
    let settings = roots[0].join(".claude");
    fs::create_dir_all(&settings).unwrap();
    let check = |id| {
        let report = app.setup_preflight(Some(id)).unwrap();
        report["rows"].as_array().unwrap().iter().find(|r| r["name"] == "hooks registered").unwrap().clone()
    };
    let user_file = t.home().join(".claude/settings.json");
    let mut user: Value = serde_json::from_slice(crate::providers::install::sandbox::Pinned::BUILT.hooks).unwrap();
    let remote = t.home().join(".claude/remote-settings.json");
    let shared = settings.join("settings.json");
    let local = settings.join("settings.local.json");
    let cases = [
        // Managed, project-local, project-shared, user, and expected failure source in descending priority.
        (None, None, None, false, None),
        (None, None, None, true, Some("disabled all hooks")),
        (None, None, Some(true), false, Some("settings.json sets disableAllHooks")),
        (None, Some(true), Some(false), false, Some("settings.local.json sets disableAllHooks")),
        (None, Some(false), Some(true), false, Some("cannot confirm Claude Code accepted")),
        (None, Some(false), Some(true), true, Some("cannot confirm Claude Code accepted")),
        (None, Some(false), Some(false), false, None),
        (None, None, Some(false), true, Some("disabled all hooks")),
        (Some(false), Some(true), Some(true), true, None),
        (Some(true), Some(false), Some(false), false, Some("administrator")),
    ];
    for (managed, project_local, project_shared, user_off, failure) in cases {
        for (path, flag) in [(&remote, managed), (&local, project_local), (&shared, project_shared)] {
            fs::write(path, json!({"disableAllHooks": flag}).to_string()).unwrap();
        }
        user["disableAllHooks"] = json!(user_off);
        fs::write(&user_file, user.to_string()).unwrap();
        let row = check(&off);
        assert_eq!(row["ok"], failure.is_none(), "{managed:?}/{project_local:?}/{project_shared:?}/{user_off}: {row}");
        if let Some(detail) = failure {
            assert!(row["detail"].as_str().unwrap().contains(detail), "{row}");
        } else if user_off {
            assert_eq!(row["hooks_enabled_override"], true, "{row}");
        }
    }
    fs::write(&remote, r#"{"disableAllHooks":"false"}"#).unwrap();
    fs::write(&local, r#"{"disableAllHooks":false,"cleanupPeriodDays":"bad"}"#).unwrap();
    user["disableAllHooks"] = json!(true);
    fs::write(&user_file, user.to_string()).unwrap();
    fs::write(&shared, r#"{"disableAllHooks":false}"#).unwrap();
    assert_eq!(check(&off)["fix_reason"], "user_hook_settings");
    user["disableAllHooks"] = json!(false);
    fs::write(&user_file, user.to_string()).unwrap();
    fs::write(&shared, r#"{"disableAllHooks":true}"#).unwrap();
    let row = check(&off);
    assert_eq!(row["fix_reason"], "project_hook_settings_unread");
    assert_eq!(row["checked"], false);
    assert!(row["detail"].as_str().unwrap().contains("settings.local.json"));
    fs::write(&local, r#"{"disableAllHooks":true}"#).unwrap();
    assert_eq!(check(&off)["fix_reason"], "project_hook_settings");
    assert_eq!(check(&on)["ok"], true);
    let mut rows = super::passing_check_rows();
    rows.iter_mut().find(|r| r.name == "hooks registered").unwrap().ok = false;
    *lock(&app.test_check_rows) = Some(rows);
    assert_eq!(check(&off)["fix_reason"], "project_hook_settings");
    *lock(&app.test_check_rows) = Some(super::passing_check_rows());
    assert_eq!(app.start_gate(GateKind::Classic), Ok(()));
}

#[test]
fn setup_honors_managed_hooks_enabled_over_the_user_setting() {
    let t = Tmp::new();
    let app = t.app();
    let mut settings: Value = serde_json::from_slice(crate::providers::install::sandbox::Pinned::BUILT.hooks).unwrap();
    settings["disableAllHooks"] = json!(true);
    fs::write(t.home().join(".claude/settings.json"), settings.to_string()).unwrap();
    fs::write(t.home().join(".claude/remote-settings.json"), r#"{"disableAllHooks":false}"#).unwrap();
    let report = app.setup_preflight(None).unwrap();
    let row = report["rows"].as_array().unwrap().iter().find(|row| row["name"] == "hooks registered").unwrap();
    assert_eq!(row["ok"], true, "{row}");
    assert_eq!(row["hooks_enabled_override"], true, "{row}");
}

#[test]
fn setup_hooks_report_administrator_recovery_under_managed_policy() {
    let t = Tmp::new();
    let app = t.app();
    fs::write(t.home().join(".claude/settings.json"), crate::providers::install::sandbox::Pinned::BUILT.hooks).unwrap();
    fs::write(t.home().join(".claude/remote-settings.json"), r#"{"allowManagedHooksOnly":true}"#).unwrap();
    let setup = app.setup_preflight(None).unwrap();
    let row = setup["rows"].as_array().unwrap().iter().find(|row| row["name"] == "hooks registered").unwrap();
    assert_eq!(row["ok"], false, "{row}");
    assert_eq!(row["fix_reason"], "managed_hook_policy", "{row}");
    assert!(row["detail"].as_str().unwrap().contains("administrator"), "{row}");
    assert_eq!(app.start_gate(GateKind::Classic), Ok(()));
}

/// #337 review and bhishma L1/L2: the seated launch path checks, under its lock, only the rows its seats' harnesses use.
/// A Codex-only run starts past failing classic rows, is refused on git, and a Claude Code seat brings the claude row in.
#[test]
fn a_seated_launch_checks_only_the_rows_its_harnesses_use() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["one"]);
    let p = app.launch_project(&r[0]).unwrap().1.id;
    let input = || crate::sessions::argv::RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "0123456789abcdef0123456789abcdef01234567".into(), max_in_flight: 1, campaign: None, provider: None };
    let failing = |names: &[&str]| {
        let mut rows = super::passing_check_rows();
        for row in rows.iter_mut().filter(|row| names.contains(&row.name.as_str())) {
            row.ok = false;
        }
        rows
    };
    let seated = |run: &str, worker: &str| {
        app.record_run_seats(run, &json!({"seats": [{"seat": "lead", "account": "codex"}, {"slot": "w1", "role": "backend", "account": worker}],
            "evidence_trust": "outside_guard", "campaign_slug": format!("deliver-{run}-og")})).unwrap();
        // The lead's folder is taken by a file, so a launch that passes the checks fails right after, before any harness runs.
        fs::create_dir_all(t.0.join("data/runs").join(run)).unwrap();
        fs::write(t.0.join("data/runs").join(run).join("lead"), "not a folder").unwrap();
    };
    seated("20261112-0950", "codex");
    *lock(&app.test_check_rows) = Some(failing(&["claude", "vajra doctor", "hooks registered", "workflow", "jq", "python3", "openssl"]));
    let e = app.start_lead_run(&p, input(), r[0].to_str().unwrap(), "20261112-0950").unwrap_err();
    assert_eq!(code(&e), "lead_failed", "past the checks to the launch itself: {e}");
    seated("20261112-0951", "codex");
    *lock(&app.test_check_rows) = Some(failing(&["git"]));
    let e = app.start_lead_run(&p, input(), r[0].to_str().unwrap(), "20261112-0951").unwrap_err();
    assert_eq!((code(&e), e["check"].as_str()), ("start_checks_failed", Some("git")), "{e}");
    seated("20261112-0952", "claude");
    *lock(&app.test_check_rows) = Some(failing(&["claude"]));
    let e = app.start_lead_run(&p, input(), r[0].to_str().unwrap(), "20261112-0952").unwrap_err();
    assert_eq!((code(&e), e["check"].as_str()), ("start_checks_failed", Some("claude")), "a Claude Code seat needs the claude row: {e}");
    assert!(!t.0.join("data/runs/20261112-0951/core.json").exists() && !t.0.join("data/runs/20261112-0952/core.json").exists(), "a refused start records nothing");
}

/// bhishma on #337 (M1): every name the seated gate requires is a real preflight row, so a typo cannot disable a check;
/// and the sandbox row is advisory, so a seated Claude Code start with the sandbox off is allowed.
#[test]
fn the_seated_gate_names_real_rows_and_the_sandbox_row_stays_advisory() {
    // Every row the preflight can show: the real checks, plus the two shown only when they fail, made to fail here (a
    // projects folder that is a symbolic link, and agents off).
    let t = Tmp::new();
    break_baseline(&t.0.join("data"));
    let elsewhere = t.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::rename(t.0.join("data/projects"), t.0.join("projects-moved")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, t.0.join("data/projects")).unwrap();
    let broken = t.app();
    *lock(&broken.test_check_rows) = None;
    let pf = broken.preflight().unwrap();
    let names: Vec<String> = pf["rows"].as_array().unwrap().iter().filter_map(|r| r["name"].as_str().map(String::from)).collect();
    for n in super::SEATED_ROWS.iter().chain(super::CLAUDE_SEAT_ROWS.iter()) {
        assert!(names.iter().any(|m| m == n), "{n} is not a preflight row: {names:?}");
    }
    assert!(names.iter().any(|m| m == "sandbox"), "{names:?}");
    drop(broken);
    let t = Tmp::new();
    let app = t.app();
    // A seated Claude Code start with the sandbox off and every other row passing is allowed.
    let mut rows = super::passing_check_rows();
    rows.push(crate::vajra::preflight::Row { name: "sandbox".into(), ok: false, detail: "Off".into(), fix: "/sandbox".into(), advisory: true, checked: true });
    *lock(&app.test_check_rows) = Some(rows);
    assert_eq!(app.start_gate(super::GateKind::Seated(&[crate::adapter::Engine::Claude])), Ok(()));
}

/// bhishma on #337, L1: a resume launches a harness too, so it is refused by a failing Start check like a start is.
#[test]
fn resume_run_is_refused_while_a_start_check_fails() {
    let t = Tmp::new();
    let app = t.app();
    let mut rows = super::passing_check_rows();
    rows.iter_mut().find(|r| r.name == "hooks registered").unwrap().ok = false;
    *lock(&app.test_check_rows) = Some(rows);
    let e = app.resume_run(PSID, "deliver-x", &t.0.join("repo").to_string_lossy(), None).unwrap_err();
    assert_eq!((code(&e), e["check"].as_str()), ("start_checks_failed", Some("hooks registered")), "{e}");
    assert!(lock(&app.control).nonce(PSID).is_none(), "no control session was started or rotated");
    assert!(!app.sup.is_running(&format!("run-{PSID}")).unwrap_or(false), "nothing spawned");
}

/// bhishma-332 L1: an advisory check that does not pass (the OS sandbox off) never stops a start the checks allow.
#[test]
fn a_start_passes_the_core_checks_with_only_an_advisory_row_failing() {
    let t = Tmp::outside_temp();
    let (app, a, _) = codex_lead(&t);
    let mut rows = super::passing_check_rows();
    rows.push(crate::vajra::preflight::Row { name: "OS sandbox".into(), ok: false, detail: "Off".into(), fix: "/sandbox".into(), advisory: true, checked: true });
    *lock(&app.test_check_rows) = Some(rows);
    let input = RunInput { ask: "a second test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: Some("codex".into()) };
    let r = app.start_run(input, &t.0.join("repo").to_string_lossy()).unwrap();
    let b = r["stream"].as_str().unwrap().to_string();
    for s in [&a, &b] {
        app.sup.kill(s).unwrap();
    }
}

/// bhishma-326 L4: a launch that panics after publishing its marker and before tying it to a stream leaves no marker
/// behind; a live Lead's own marker stays.
#[test]
fn a_codex_lead_launch_that_panics_leaves_no_marker_behind() {
    let t = Tmp::outside_temp();
    let (app, a, ca) = codex_lead(&t);
    let input = RunInput { ask: "a second test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: Some("codex".into()) };
    let cwd = t.0.join("repo").to_string_lossy().into_owned();
    super::PANIC_AFTER_MARKER.with(|p| p.set(true));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.start_run(input, &cwd)));
    assert!(r.is_err(), "the launch panicked");
    let markers = lock(&app.lead_markers).clone();
    assert_eq!(markers.len(), 1, "only the live Lead's marker is left: {markers:?}");
    assert_eq!(markers.get(&ca.marker), Some(&Some(a.clone())), "{markers:?}");
    app.sup.kill(&a).unwrap();
}

/// PR 326 review (codex): a sibling Lead launched while A's read-back pass is between reading its pending checks and
/// scanning the session files. B's marker is published before B is spawned and the siblings are read after the scan,
/// so B's file (already written when A's scan runs) is excused and A runs on.
#[test]
fn a_codex_lead_launched_during_a_read_back_pass_never_ends_the_pending_one() {
    let t = Tmp::outside_temp();
    let (app, a, ca) = codex_lead(&t);
    let b: Arc<Mutex<Option<(String, LeadCheck)>>> = Arc::new(Mutex::new(None));
    let (b2, t2) = (b.clone(), t.0.clone());
    let home = t.home();
    *lock(&app.lead_scan_hook) = Some(Box::new(move |app: &App| {
        // Mid-pass: the pending checks are read; B starts now, and its first turn lands before A's scan.
        let input = RunInput { ask: "a second test ask long enough".into(), max_rounds: 1, base: "ea73cb05d639b945e21c667e17103e56404861a8".into(), max_in_flight: 1, campaign: None, provider: Some("codex".into()) };
        let r = app.start_run(input, &t2.join("repo").to_string_lossy()).unwrap();
        let s = r["stream"].as_str().unwrap().to_string();
        let cb = lock(&app.lead_checks).get(&s).cloned().unwrap();
        let day = home.join(".codex/sessions/2026/11/13");
        fs::create_dir_all(&day).unwrap();
        let cwd = cb.want.cwd.display();
        let text = format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"cwd\":\"{cwd}\",\"originator\":\"codex-tui\"}}}}\n{{\"type\":\"turn_context\",\"payload\":{{\"cwd\":\"{cwd}\",\"approval_policy\":\"never\",\"sandbox_policy\":{LEAD_SANDBOX},\"file_system_sandbox_policy\":{}}}}}\n",
            lead_entries(&cb)
        );
        fs::write(day.join("rollout-2026-11-13T16-38-01-mid.jsonl"), text).unwrap();
        *lock(&b2) = Some((s, cb));
    }));
    app.check_codex_leads();
    let (bs, cb) = lock(&b).take().expect("the sibling launched mid-pass");
    assert_ne!(ca.marker, cb.marker);
    assert!(app.sup.is_running(&a).unwrap(), "a sibling launched mid-pass never ends a healthy Lead");
    assert!(lock(&app.lead_checks).contains_key(&a), "A still waits for its own first turn");
    for s in [&a, &bs] {
        app.sup.kill(s).unwrap();
    }
}

/// #241 re-check L2: after Applied, an unmarked first turn in the project that shows up on a re-check pass ends the Lead
/// (a forged marked file can't buy the real unmarked one time once it lands).
#[test]
fn a_codex_lead_an_unmarked_turn_after_applied_ends_it() {
    let t = Tmp::outside_temp();
    let (app, stream, c) = codex_lead(&t);
    lead_rollout(&t, &c, "ours", LEAD_SANDBOX, &lead_entries(&c));
    app.check_codex_leads();
    assert!(app.sup.is_running(&stream).unwrap() && lock(&app.lead_checks).contains_key(&stream), "Applied, still re-checking");
    lead_rollout(&t, &c, "late", r#"{"type":"danger-full-access"}"#, "null");
    app.check_codex_leads();
    assert!(lead_ended(&app, &stream), "an unmarked turn after Applied ends the Lead");
}

/// #241 re-check L2: after Applied, the marked file vanishing ends the Lead.
#[test]
fn a_codex_lead_whose_marked_file_vanishes_after_applied_is_ended() {
    let t = Tmp::outside_temp();
    let (app, stream, c) = codex_lead(&t);
    lead_rollout(&t, &c, "ours", LEAD_SANDBOX, &lead_entries(&c));
    app.check_codex_leads();
    assert!(app.sup.is_running(&stream).unwrap());
    fs::remove_file(t.home().join(".codex/sessions/2026/11/13/rollout-2026-11-13T16-38-01-ours.jsonl")).unwrap();
    app.check_codex_leads();
    assert!(lead_ended(&app, &stream), "the marked file vanished");
}

/// #241 re-check L1: more session files since the launch than one pass reads ends the Lead, even with a passing marked
/// file among the newest: seventeen files of other folders (skipped kinds) plus the Lead's own.
#[test]
fn a_codex_lead_whose_window_overflows_the_file_cap_is_ended() {
    let t = Tmp::outside_temp();
    let (app, stream, c) = codex_lead(&t);
    let day = t.home().join(".codex/sessions/2026/11/13");
    fs::create_dir_all(&day).unwrap();
    for i in 0..=crate::providers::effective::LEAD_FILES_CAP {
        fs::write(day.join(format!("rollout-2026-11-13T16-30-{i:02}-other{i:02}.jsonl")), "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/elsewhere\"}}\n").unwrap();
    }
    lead_rollout(&t, &c, "ours", LEAD_SANDBOX, &lead_entries(&c));
    app.check_codex_leads();
    assert!(lead_ended(&app, &stream), "a cap overflow fails closed");
}

/// #241 L2: no sessions folder in the Codex home at all: before `LEAD_NO_SESSIONS_WAIT` the Lead waits; past it, it is
/// ended with the reason, instead of running unchecked for the full `LEAD_PROOF_WAIT`.
#[test]
fn a_codex_lead_whose_sessions_land_elsewhere_is_ended_after_a_minute() {
    let t = Tmp::outside_temp();
    let (app, stream, _c) = codex_lead(&t);
    let _ = fs::remove_dir_all(t.home().join(".codex/sessions"));
    app.check_codex_leads();
    assert!(app.sup.is_running(&stream).unwrap(), "inside the first minute the Lead waits");
    let back = std::time::SystemTime::now() - crate::desktop::LEAD_NO_SESSIONS_WAIT - Duration::from_secs(1);
    lock(&app.lead_checks).get_mut(&stream).unwrap().since = back;
    let sub = app.bus.subscribe();
    app.check_codex_leads();
    assert!(lead_ended(&app, &stream), "past a minute with no sessions folder, the Lead ends");
    let said = collect_changes(&sub, Duration::from_secs(1)).map(|p| p.to_string()).unwrap_or_default();
    assert!(said.contains(&stream), "the end is pushed on the Lead's own stream: {said}");
}

/// The marker shows but a Vajra dir is readable: ended with the check's reason.
#[test]
fn a_codex_lead_with_a_readable_vajra_dir_is_ended() {
    let t = Tmp::outside_temp();
    let (app, stream, c) = codex_lead(&t);
    let open = lead_entries(&c).replacen(r#""access":"deny""#, r#""access":"read""#, 1);
    lead_rollout(&t, &c, "open", r#"{"type":"workspace-write","network_access":false,"exclude_tmpdir_env_var":true,"exclude_slash_tmp":true}"#, &open);
    app.check_codex_leads();
    let t0 = std::time::Instant::now();
    while app.sup.is_running(&stream).unwrap_or(false) && t0.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!app.sup.is_running(&stream).unwrap(), "a readable Vajra dir ends the Lead");
}

#[test]
fn a_live_user_terminal_counts_as_the_engine_being_in_use() {
    use std::sync::atomic::AtomicBool;
    let t = Tmp::new();
    let app = t.app();
    app.set_resources(t.home().join("res"));
    assert!(app.with_engine(|m| (m.busy)()).unwrap(), "no terminal registry wired fails closed: the engine is in use");
    let live = Arc::new(AtomicBool::new(true));
    let l = live.clone();
    app.set_terminals_live(Arc::new(move || l.load(Ordering::SeqCst)));
    assert!(app.with_engine(|m| (m.busy)()).unwrap(), "a live terminal makes the engine busy");
    live.store(false, Ordering::SeqCst);
    assert!(!app.with_engine(|m| (m.busy)()).unwrap(), "once every terminal ends the engine is free");
}

#[test]
fn a_terminal_opening_and_an_engine_install_exclude_each_other() {
    let t = Tmp::new();
    let app = t.app();
    {
        let _open = app.terminal_open_guard().expect("no install runs, so a terminal may open");
        assert!(app.engine_excl.try_write().is_err(), "an install cannot start while a terminal opens");
    }
    {
        let _install = app.engine_excl.try_write().unwrap();
        assert!(app.terminal_open_guard().is_none(), "no terminal opens while the engine is replaced");
    }
    assert!(app.terminal_open_guard().is_some());
}

/// Codex P1 on #213: no run launches while the engine install holds its exclusion, classic or seated, and an install
/// can't take it while a launch is between its checks and the run being counted.
#[test]
fn no_run_launches_while_the_engine_is_installed() {
    let t = Tmp::new();
    let app = t.app();
    let r = repos(&t, &["one"]);
    let p0 = app.launch_project(&r[0]).unwrap().1.id;
    let input = crate::sessions::argv::RunInput { ask: "a test ask long enough".into(), max_rounds: 1, base: "main".into(), max_in_flight: 2, campaign: None, provider: None };
    {
        let _install = app.engine_excl.try_write().unwrap();
        let e = app.launch_kind(SIDS[0], RUNS[0], "c0", &r[0], sleeper, false, true, Engine::Claude, 2).unwrap_err();
        assert_eq!(code(&e), "engine_installing", "{e}");
        let e = app.start_lead_run(&p0, input, r[0].to_str().unwrap(), "20261112-0901").unwrap_err();
        assert_eq!(code(&e), "engine_installing", "{e}");
    }
    assert!(!app.sup.is_running(&format!("run-{}", SIDS[0])).unwrap_or(false), "nothing was launched");
    // A launch holds its share until it returns: an install can't start in between.
    let _launch = app.engine_quiet().unwrap();
    assert!(app.engine_excl.try_write().is_err());
}

/// A dir holding a fake `claude` that records each start in `ran` beside it. `swap`: a seam that renames a copy over
/// it (the same bytes, a new inode) right before the supervisor's pin recheck; otherwise a seam that does nothing.
pub(super) fn pinned_fake_claude(dir: &Path, swap: bool) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(dir).unwrap();
    let bin = dir.join("claude");
    fs::write(&bin, format!("#!/bin/sh\necho ran >> '{}'\n", dir.join("ran").display())).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let seam: Box<dyn Fn(&Path) + Send> = if swap {
        Box::new(|p: &Path| {
            let tmp = p.with_extension("swap");
            fs::copy(p, &tmp).unwrap();
            fs::rename(&tmp, p).unwrap();
        })
    } else {
        Box::new(|_: &Path| {})
    };
    lock(&crate::sessions::BEFORE_PIN_RECHECK).push((bin.clone(), seam));
    bin
}

/// #186 L1: a classic Claude launch runs the `claude` it resolved, as an absolute argv[0]. Renamed over between that
/// choice and the exec, it is refused with `claude_changed`, never run, and the run's control session is ended. The
/// same launch with nothing swapped runs the resolved file.
#[test]
fn a_classic_claude_launch_whose_binary_is_swapped_before_the_exec_is_refused() {
    let sid = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
    let t = Tmp::new();
    let mut app = t.app();
    let bin = pinned_fake_claude(&t.0.join("pinbin"), true);
    app.provider_dirs = Some(vec![bin.parent().unwrap().to_path_buf()]);
    let cwd = t.0.join("repo");
    let e = app.launch(sid, "20261105-1230", "c", &cwd, |_| Ok(vec!["claude".into(), "--session-id".into(), sid.into()]), false).unwrap_err();
    assert_eq!(code(&e), "claude_changed", "{e}");
    assert!(!t.0.join("pinbin/ran").exists(), "the swapped file never ran");
    assert!(lock(&app.control).nonce(sid).is_none(), "the refused launch left no control session");

    let t = Tmp::new();
    let mut app = t.app();
    let bin = pinned_fake_claude(&t.0.join("pinbin"), false);
    app.provider_dirs = Some(vec![bin.parent().unwrap().to_path_buf()]);
    let cwd = t.0.join("repo");
    app.launch(sid, "20261105-1230", "c", &cwd, |_| Ok(vec!["claude".into(), "--session-id".into(), sid.into()]), false).unwrap();
    app.sup.wait(&format!("run-{sid}"), Duration::from_secs(5)).unwrap();
    assert!(t.0.join("pinbin/ran").exists(), "an unchanged file is the one that runs");
}
