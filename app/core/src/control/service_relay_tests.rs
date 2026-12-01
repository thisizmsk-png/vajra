//! The Director-General relays the owner's words to a run's Run lead (`message_run_lead`). One test per condition of
//! bhishma's steer verdict (M1 to M6; M7 is pinned in the argv tests) and per mitigation vajra-1 approved: (a) no relay
//! before the run has live task workers, (b) a resume clears the core-worker marker inside the nonce rotation.

use super::*;
use crate::crew::tree::{Status, Worker};
use std::fs;

const A: &str = "62278db8-d6e8-48f7-b03e-14d8a8c989f2";
const B: &str = "8c1f4e2a-3b5d-4c6e-9f70-0a1b2c3d4e5f";
const RUN_A: &str = "20261108-0900";
const RUN_B: &str = "20261108-0901";
const PA: &str = "k_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PB: &str = "k_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ASK: &str = "01JD0000000000000000000000";

fn worker(agent: &str, label: &str, status: Status, cwd: &Path) -> WorkerInfo {
    WorkerInfo {
        worker: Worker {
            agent_id: agent.into(),
            engine_id: "bhima".into(),
            label: label.into(),
            prompt_first_line: None,
            branch: None,
            status,
            provider: None,
        },
        task_id: Some("t1".into()),
        title: None,
        round: Some(1),
        live: true,
        last_activity: None,
        cwd: Some(cwd.to_string_lossy().into_owned()),
        lines: vec![],
    }
}

/// Run A (project PA) and run B (project PB), both steerable, each with one live task worker. PA's Director-General is
/// on generation 1 and in an owner turn.
fn setup() -> (Service, PathBuf) {
    let dir = std::env::temp_dir().join(format!("vajra-relay-{}-{}", std::process::id(), nonce::random_hex(4).unwrap()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("wa")).unwrap();
    fs::create_dir_all(dir.join("wb")).unwrap();
    let mut s = Service::open(&dir, dir.join("audit.log"), None).unwrap();
    for (sid, run, p, w) in [(A, RUN_A, PA, "wa"), (B, RUN_B, PB, "wb")] {
        s.start_session(sid, run).unwrap();
        s.set_project(sid, p).unwrap();
        s.set_steerable(sid, true);
        s.set_workers(sid, vec![worker(&format!("{}0000aaaa0000a", &sid[..4]), "task.t1.r1", Status::InProgress, &dir.join(w))]);
    }
    s.set_generation(PA, 1).unwrap();
    s.begin_owner_turn(PA, ASK);
    (s, dir)
}

fn relay(s: &mut Service, run: &str, text: &str) -> Result<Value> {
    s.call_tool_for_project(PA, 1, "message_run_lead", &json!({"run_id": run, "text": text}))
}

fn queue(dir: &Path, sid: &str) -> Vec<Value> {
    let q = dir.join("control").join(sid).join("queue");
    let mut names: Vec<_> = fs::read_dir(&q).map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default();
    names.sort();
    names.into_iter().filter(|p| p.extension().is_some_and(|e| e == "json")).map(|p| serde_json::from_slice(&fs::read(p).unwrap()).unwrap()).collect()
}

fn ledger(dir: &Path) -> Vec<Value> {
    Ledger::read_all(&dir.join("control/ledger.jsonl")).unwrap()
}

fn refused(r: Result<Value>) -> &'static str {
    match r {
        Err(ControlError::RelayRefused(why)) => why,
        other => panic!("expected relay_refused, got {other:?}"),
    }
}

#[test]
fn a_relay_in_an_owner_turn_is_one_session_entry_from_the_director_general() {
    let (mut s, dir) = setup();
    let out = relay(&mut s, RUN_A, "please prioritise the docs task").unwrap();
    assert_eq!(out["state"], "queued");
    let q = queue(&dir, A);
    assert_eq!(q.len(), 1);
    // The hook matches a main session only on exactly {"session": <its id>}, and labels lead-via-desktop as relayed.
    assert_eq!(q[0]["match"], json!({"session": A}));
    assert_eq!((q[0]["source"].as_str(), q[0]["kind"].as_str()), (Some("lead-via-desktop"), Some("message")));
    assert!(queue(&dir, B).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn m3_outside_an_owner_turn_nothing_is_queued_and_the_owner_confirms_or_cancels() {
    let (mut s, dir) = setup();
    s.end_owner_turn(PA, ASK);
    let held = relay(&mut s, RUN_A, "from a wake-up, not the owner").unwrap();
    assert_eq!(held["state"], "awaiting_human_confirm", "{held}");
    assert!(queue(&dir, A).is_empty(), "nothing is queued until the owner confirms");
    let id = held["action_id"].as_str().unwrap().to_string();
    // Only the owner may confirm or cancel.
    assert!(matches!(s.confirm_relay(Actor::Lead, &id), Err(ControlError::NotPermitted)));
    assert!(matches!(s.cancel_relay(Actor::Lead, &id), Err(ControlError::NotPermitted)));
    let sent = s.confirm_relay(Actor::Human, &id).unwrap();
    assert_eq!(sent["state"], "queued");
    assert_eq!(queue(&dir, A).len(), 1);
    // A held relay the owner cancels never reaches anyone.
    let (mut s2, dir2) = setup();
    s2.end_owner_turn(PA, ASK);
    let held = relay(&mut s2, RUN_A, "drop me").unwrap();
    let id2 = held["action_id"].as_str().unwrap();
    assert_eq!(s2.cancel_relay(Actor::Human, id2).unwrap()["state"], "refused");
    assert!(queue(&dir2, A).is_empty());
    assert!(matches!(s2.confirm_relay(Actor::Human, id2), Err(ControlError::ActionNotFound)), "a cancelled relay cannot be revived");
    // Only the turn that began is ended: a stale end leaves a newer turn's token.
    s2.begin_owner_turn(PA, "01JD0000000000000000000002");
    s2.end_owner_turn(PA, ASK);
    assert_eq!(relay(&mut s2, RUN_A, "newer turn").unwrap()["state"], "queued");
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&dir2);
}

#[test]
fn m3_one_relay_per_run_per_owner_turn() {
    let (mut s, dir) = setup();
    relay(&mut s, RUN_A, "first").unwrap();
    // Settle the first as delivered, so M5's one-pending rule is not what refuses the second.
    let id = ledger(&dir).last().unwrap()["action_id"].as_str().unwrap().to_string();
    fs::write(dir.join("control").join(A).join("acks").join(format!("{id}.json")), json!({"action_id": id}).to_string()).unwrap();
    for f in fs::read_dir(dir.join("control").join(A).join("queue")).unwrap() {
        fs::remove_file(f.unwrap().path()).unwrap();
    }
    s.tick();
    assert_eq!(refused(relay(&mut s, RUN_A, "second")), relay::ONE_PER_TURN);
    // The next owner message may relay again.
    s.end_owner_turn(PA, ASK);
    s.begin_owner_turn(PA, "01JD0000000000000000000002");
    assert_eq!(relay(&mut s, RUN_A, "next turn").unwrap()["state"], "queued");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn m4_every_relay_is_a_ledger_line_with_its_owner_turn_and_a_card() {
    let (mut s, dir) = setup();
    let out = relay(&mut s, RUN_A, "ship the docs first").unwrap();
    let id = out["action_id"].as_str().unwrap();
    let rec = ledger(&dir).into_iter().find(|r| r["action_id"] == id).unwrap();
    assert_eq!(rec["kind"], "relay");
    assert_eq!((rec["project"].as_str(), rec["owner_turn"].as_str()), (Some(PA), Some(ASK)));
    assert_eq!((rec["run_id"].as_str(), rec["session_id"].as_str(), rec["worker"].as_str()), (Some(RUN_A), Some(A), Some(RUN_LEAD_KEY)));
    assert_eq!(rec["text_sha256"], sha256::hex_digest(b"ship the docs first"));
    assert_eq!((rec["actor"].as_str(), rec["via"].as_str()), (Some("lead"), Some("mcp")));
    // The audit line names the action, so reconcile joins it.
    let audit = fs::read_to_string(dir.join("audit.log")).unwrap();
    assert!(audit.contains(&format!("mcp message_run_lead id={id}")), "{audit}");
    // The owner's card shows target, exact text and state; another project sees none of it.
    let cards = s.relays(PA);
    let c = &cards["relays"][0];
    assert_eq!((c["run_id"].as_str(), c["text"].as_str(), c["state"].as_str()), (Some(RUN_A), Some("ship the docs first"), Some("queued")));
    assert!(s.relays(PB)["relays"].as_array().unwrap().is_empty());
    // An expiry shows on the card as not delivered, never as sent (L5).
    s.ttl = Duration::from_secs(0);
    s.tick();
    let c = &s.relays(PA)["relays"][0];
    assert_eq!(c["state"], "not_delivered", "{c}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn m5_one_undelivered_relay_per_run_capped_and_redacted() {
    let (mut s, dir) = setup();
    let nonce_a = s.nonce(A).unwrap().to_string();
    relay(&mut s, RUN_A, &format!("carry {nonce_a} please")).unwrap();
    let q = queue(&dir, A);
    assert!(!q[0]["text"].as_str().unwrap().contains(&nonce_a), "the nonce is redacted before queueing: {}", q[0]);
    assert!(!fs::read_to_string(dir.join("control/ledger.jsonl")).unwrap().contains(&nonce_a));
    // A second one is refused while the first is undelivered, even in a new owner turn.
    s.end_owner_turn(PA, ASK);
    s.begin_owner_turn(PA, "01JD0000000000000000000002");
    assert_eq!(refused(relay(&mut s, RUN_A, "again")), relay::ONE_PENDING);
    assert_eq!(queue(&dir, A).len(), 1);
    // 4000 characters at most, and never empty.
    for t in ["".to_string(), "x".repeat(4001)] {
        assert!(matches!(relay(&mut s, RUN_B, &t), Err(ControlError::InvalidArgs(_)) | Err(ControlError::RunNotCurrent)));
        assert!(matches!(relay(&mut s, RUN_A, &t), Err(ControlError::InvalidArgs(_))), "{}", t.len());
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn m6_only_the_own_projects_live_steerable_runs_and_only_a_director_general() {
    let (mut s, dir) = setup();
    // Another project's run, or no run, is refused alike and writes nothing.
    for run in [RUN_B, "20261108-0999"] {
        assert!(matches!(relay(&mut s, run, "x"), Err(ControlError::RunNotCurrent)), "{run}");
    }
    for args in [json!({"run_id": "../x", "text": "x"}), json!({"run_id": RUN_A}), json!({"run_id": RUN_A, "text": "x", "worker": "t1"})] {
        assert!(matches!(s.call_tool_for_project(PA, 1, "message_run_lead", &args), Err(ControlError::InvalidArgs(_))), "{args}");
    }
    // A stale conversation cannot relay.
    s.set_generation(PA, 2).unwrap();
    assert!(matches!(relay(&mut s, RUN_A, "x"), Err(ControlError::StaleLeadGeneration)));
    s.set_generation(PA, 1).unwrap();
    // A run's own Lead, or the human, never relays through this tool: it is not a tool for a run-bound call.
    assert!(matches!(s.call_tool_for_run(Some(RUN_A), "message_run_lead", &json!({"run_id": RUN_A, "text": "x"})), Err(ControlError::UnknownTool)));
    assert!(matches!(s.message_run_lead(Actor::Human, RUN_A, "x"), Err(ControlError::NotPermitted)));
    // A Run lead the app did not frame (codex, core route, or started before this build) cannot take one.
    s.set_steerable(A, false);
    assert_eq!(refused(relay(&mut s, RUN_A, "x")), relay::NOT_STEERABLE);
    assert!(queue(&dir, A).is_empty() && queue(&dir, B).is_empty());
    // Archiving the project retires a queued relay and a held one.
    s.set_steerable(A, true);
    relay(&mut s, RUN_A, "queued then archived").unwrap();
    s.retire_project_relays(PA);
    assert!(queue(&dir, A).is_empty(), "the queued entry moved to expired");
    assert_eq!(s.relays(PA)["relays"][0]["state"], "not_delivered");
    // Ending the session retires it too.
    s.begin_owner_turn(PA, ASK);
    relay(&mut s, RUN_A, "queued then ended").unwrap();
    s.end_session(A);
    assert!(queue(&dir, A).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mitigation_a_no_relay_until_the_run_has_a_live_task_worker() {
    let (mut s, dir) = setup();
    let wa = dir.join("wa");
    // No worker yet: the Run lead has not started its Execute workflow, so a relay could block that start.
    s.set_workers(A, vec![]);
    assert_eq!(refused(relay(&mut s, RUN_A, "x")), relay::NO_LIVE_WORKERS);
    // Only finished workers (plan-phase ones done, for example) do not count.
    s.set_workers(A, vec![worker("aaaa0000aaaa0000a", "task.t1.r1", Status::Done, &wa)]);
    assert_eq!(refused(relay(&mut s, RUN_A, "x")), relay::NO_LIVE_WORKERS);
    // A live subagent that is not a task worker does not count either.
    s.set_workers(A, vec![worker("aaaa0000aaaa0000a", "planner", Status::InProgress, &wa)]);
    assert_eq!(refused(relay(&mut s, RUN_A, "x")), relay::NO_LIVE_WORKERS);
    assert!(queue(&dir, A).is_empty());
    // A live task worker opens the gate.
    s.set_workers(A, vec![worker("aaaa0000aaaa0000a", "task.t1.r1", Status::InProgress, &wa)]);
    assert_eq!(relay(&mut s, RUN_A, "x").unwrap()["state"], "queued");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn m2_no_relay_while_a_plan_waits_and_a_held_relay_is_checked_again_on_confirm() {
    let (mut s, dir) = setup();
    s.set_plan_waiting(A, true);
    assert_eq!(refused(relay(&mut s, RUN_A, "x")), relay::PLAN_WAITING);
    s.set_plan_waiting(A, false);
    // Held outside an owner turn, then the run's workers finish: the owner's confirm is refused and recorded.
    s.end_owner_turn(PA, ASK);
    let held = relay(&mut s, RUN_A, "held").unwrap();
    let id = held["action_id"].as_str().unwrap().to_string();
    s.set_workers(A, vec![]);
    assert_eq!(refused(s.confirm_relay(Actor::Human, &id)), relay::NO_LIVE_WORKERS);
    assert!(queue(&dir, A).is_empty());
    assert_eq!(s.relays(PA)["relays"][0]["state"], "refused");
    assert!(matches!(s.confirm_relay(Actor::Human, &id), Err(ControlError::ActionNotFound)));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn m1_and_mitigation_b_resume_retires_relays_sweeps_the_queue_and_clears_the_marker_before_rotating() {
    let (mut s, dir) = setup();
    let root = dir.join("control").join(A);
    // Run B's relay is held for the owner (its Director-General has no owner turn); run A's is queued.
    s.set_generation(PB, 1).unwrap();
    let held = s.call_tool_for_project(PB, 1, "message_run_lead", &json!({"run_id": RUN_B, "text": "held"})).unwrap();
    assert_eq!(held["state"], "awaiting_human_confirm");
    relay(&mut s, RUN_A, "before the resume").unwrap();
    // The hook marked the session on delivery; and a stray entry the ledger never knew (a crash between publish and
    // record) is also in the queue. A worker's entry (matched by agent id) is left to its own action's expiry.
    fs::write(root.join(CORE_MARKER), format!("{A}\n")).unwrap();
    let stray = json!({"v": 1, "action_id": "a_stray", "kind": "message", "match": {"session": A}, "source": "lead-via-desktop", "text": "x",
                       "created": "2026-01-01T00:00:00Z", "expires": "2099-01-01T00:00:00Z"});
    fs::write(root.join("queue").join("999999-a_stray.json"), stray.to_string()).unwrap();
    let worker_entry = json!({"v": 1, "action_id": "a_wrk", "kind": "message", "match": {"agent_id": "aaaa0000aaaa0000a"}, "text": "x"});
    fs::write(root.join("queue").join("999998-a_wrk.json"), worker_entry.to_string()).unwrap();
    let before = s.nonce(A).unwrap().to_string();
    let after = s.resume_session(A).unwrap().to_string();
    assert_ne!(before, after, "the nonce rotated");
    assert!(!root.join(CORE_MARKER).exists(), "the marker is gone, so the resumed Run lead's workflow start is not blocked");
    let left = queue(&dir, A);
    assert!(left.iter().all(|e| e["match"].get("session").is_none()), "no entry naming the session is left to re-mark it: {left:?}");
    assert_eq!(left.len(), 1, "a worker's entry is not the sweep's to move");
    assert!(root.join("expired").join("999999-a_stray.json").exists());
    // The relay sent before the resume expired, and the ledger says so.
    assert_eq!(s.relays(PA)["relays"][0]["state"], "not_delivered");
    // Another session's held relay is untouched by A's resume.
    assert_eq!(s.relays(PB)["relays"][0]["state"], "awaiting_human_confirm");
    // A marker that cannot be removed refuses the resume (the app then does not spawn).
    fs::create_dir_all(root.join(CORE_MARKER).join("x")).unwrap();
    assert!(s.resume_session(A).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_live_plan_approval_sees_a_steered_run_lead() {
    let (mut s, dir) = setup();
    assert!(!s.run_lead_marked(A));
    relay(&mut s, RUN_A, "x").unwrap();
    // The hook marks the session when it next sees the queued entry.
    fs::write(dir.join("control").join(A).join(CORE_MARKER), format!("{A}\n")).unwrap();
    assert!(s.run_lead_marked(A));
    s.resume_session(A).unwrap();
    assert!(!s.run_lead_marked(A));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_held_relay_from_before_a_restart_is_refused() {
    let (mut s, dir) = setup();
    s.end_owner_turn(PA, ASK);
    let held = relay(&mut s, RUN_A, "held").unwrap();
    let id = held["action_id"].as_str().unwrap().to_string();
    drop(s);
    let s2 = Service::open(&dir, dir.join("audit.log"), None).unwrap();
    let last = ledger(&dir).into_iter().rev().find(|r| r["action_id"] == id).unwrap();
    assert_eq!((last["state"].as_str(), last["reason"].as_str()), (Some("refused"), Some("app_restarted")));
    drop(s2);
    let _ = fs::remove_dir_all(&dir);
}

/// bhishma on #300, L4: the Director-General's message_worker and redirect_worker follow the relay's owner-turn rule.
/// Outside an owner turn nothing is queued; inside one, each worker takes at most one. A run's own Lead is gated too
/// (V162-1), on its own run's turn.
#[test]
fn a_director_general_steers_a_worker_only_in_an_owner_turn_once_per_worker() {
    let (mut s, dir) = setup();
    let w = "62270000aaaa0000a";
    let call = |s: &mut Service, tool: &str| s.call_tool_for_project(PA, 1, tool, &json!({"worker": w, "text": "x"}));
    call(&mut s, "message_worker").unwrap();
    assert_eq!(refused(call(&mut s, "redirect_worker")), relay::ONE_PER_WORKER);
    assert_eq!(refused(call(&mut s, "message_worker")), relay::ONE_PER_WORKER);
    // A failed call does not spend the worker's turn: only a sent one counts.
    s.begin_owner_turn(PA, "01JD0000000000000000000002");
    assert!(matches!(s.call_tool_for_project(PA, 1, "message_worker", &json!({"worker": w, "text": ""})), Err(ControlError::InvalidArgs(_))));
    call(&mut s, "redirect_worker").unwrap();
    s.end_owner_turn(PA, "01JD0000000000000000000002");
    for tool in ["message_worker", "redirect_worker"] {
        assert_eq!(refused(call(&mut s, tool)), relay::NO_OWNER_TURN, "{tool}");
    }
    assert_eq!(queue(&dir, A).len(), 2);
    let _ = fs::remove_dir_all(&dir);
}

/// V162-1: a run-bound caller (a run's own Lead, or anything under a run-bound Service root) is no longer an unmetered
/// steerer. Outside an owner turn for its run, message_worker and redirect_worker are refused and nothing is queued,
/// bound or unbound; the project's Director-General turn does not cover it; its own turn lets it steer each worker
/// once, and ends when that turn ends.
#[test]
fn a_runs_own_lead_steers_a_worker_only_in_its_runs_owner_turn_once_per_worker() {
    let (mut s, dir) = setup();
    // One live session, so an unbound call is served for it (with two it is refused before any gate).
    s.end_session(B);
    let w = "62270000aaaa0000a";
    let bound = |s: &mut Service, tool: &str| s.call_tool_for_run(Some(RUN_A), tool, &json!({"worker": w, "text": "x"}));
    let unbound = |s: &mut Service, tool: &str| s.call_tool_for_run(None, tool, &json!({"worker": w, "text": "x"}));
    for tool in ["message_worker", "redirect_worker"] {
        assert_eq!(refused(bound(&mut s, tool)), relay::NO_OWNER_TURN, "bound {tool}");
        assert_eq!(refused(unbound(&mut s, tool)), relay::NO_OWNER_TURN, "unbound {tool}");
    }
    assert!(queue(&dir, A).is_empty(), "a refused steer queues nothing");
    // The Director-General's owner turn is its project's budget, not the run's.
    s.begin_owner_turn(PA, "01JD0000000000000000000003");
    assert_eq!(refused(bound(&mut s, "message_worker")), relay::NO_OWNER_TURN);
    s.end_owner_turn(PA, "01JD0000000000000000000003");
    // Its own run's turn: once per worker, by any of the worker's names.
    s.begin_run_owner_turn(RUN_A, "01JD0000000000000000000004");
    s.begin_run_owner_turn("20261111-0959", "01JD0000000000000000000005");
    bound(&mut s, "redirect_worker").unwrap();
    assert_eq!(refused(bound(&mut s, "message_worker")), relay::ONE_PER_WORKER);
    assert_eq!(refused(unbound(&mut s, "message_worker")), relay::ONE_PER_WORKER, "unbound spends the same run's turn");
    // Only the turn that began ends it.
    s.end_run_owner_turn(RUN_A, "01JD0000000000000000000099");
    assert_eq!(refused(bound(&mut s, "message_worker")), relay::ONE_PER_WORKER);
    s.end_run_owner_turn(RUN_A, "01JD0000000000000000000004");
    assert_eq!(refused(bound(&mut s, "message_worker")), relay::NO_OWNER_TURN);
    assert_eq!(queue(&dir, A).len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// Full-app review V02: confirming a held relay is a retryable transition on one action id. These pin the three
/// promises: a failure before publication keeps the held relay, a retry delivers it exactly once, and the card says
/// where the relay really is at every step.
fn held(s: &mut Service, text: &str) -> String {
    s.end_owner_turn(PA, ASK);
    let out = relay(s, RUN_A, text).unwrap();
    assert_eq!(out["state"], "awaiting_human_confirm", "{out}");
    out["action_id"].as_str().unwrap().to_string()
}

fn card(s: &Service, id: &str) -> Value {
    s.relays(PA)["relays"].as_array().unwrap().iter().find(|c| c["action_id"] == id).cloned().unwrap()
}

fn queued_lines(dir: &Path, id: &str) -> usize {
    ledger(dir).iter().filter(|r| r["action_id"] == id && r["state"] == "queued").count()
}

/// The owner's Send works now, then the hook claims and acks it: one entry, one delivered line, one delivered card.
/// `queued`: the queued lines expected so far (a failed attempt whose queued line landed, then its hold line, is two).
fn retry_delivers_once(s: &mut Service, dir: &Path, id: &str, queued: usize) {
    assert_eq!(s.confirm_relay(Actor::Human, id).unwrap()["state"], "queued");
    let q = queue(dir, A);
    assert_eq!(q.len(), 1, "one entry for the action: {q:?}");
    assert_eq!(q[0]["action_id"], id);
    assert_eq!(queued_lines(dir, id), queued);
    let c = card(s, id);
    assert_eq!((c["state"].as_str(), c["owner_turn"].as_str(), c["reason"].as_str()), (Some("queued"), Some("owner_confirmed"), None), "{c}");
    let root = dir.join("control").join(A);
    fs::write(root.join("acks").join(format!("{id}.json")), json!({"action_id": id}).to_string()).unwrap();
    for f in fs::read_dir(root.join("queue")).unwrap() {
        fs::remove_file(f.unwrap().path()).unwrap();
    }
    s.tick();
    assert_eq!(card(s, id)["state"], "delivered");
    // A repeated Send after it went through is the same receipt, never a second entry.
    assert_eq!(s.confirm_relay(Actor::Human, id).unwrap(), json!({"action_id": id, "state": "delivered"}));
    assert!(queue(dir, A).is_empty());
    let deliveries = ledger(dir).iter().filter(|r| r["action_id"] == id && r["state"] == "delivered").count();
    assert_eq!(deliveries, 1);
}

#[test]
fn v02_a_ledger_failure_while_confirming_keeps_the_held_relay_and_a_retry_delivers_it_once() {
    let (mut s, dir) = setup();
    let id = held(&mut s, "ship the docs first");
    // The queued line is the first write of a confirmation: it fails.
    s.ledger_fail_after_for_test(Some(0));
    assert!(matches!(s.confirm_relay(Actor::Human, &id), Err(ControlError::Io(_))));
    s.ledger_fail_after_for_test(None);
    assert!(queue(&dir, A).is_empty(), "nothing reached the Run lead");
    assert_eq!(queued_lines(&dir, &id), 0);
    let c = card(&s, &id);
    assert_eq!((c["state"].as_str(), c["reason"].as_str()), (Some("awaiting_human_confirm"), Some("publish_failed")), "{c}");
    retry_delivers_once(&mut s, &dir, &id, 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn v02_a_queue_write_failure_while_confirming_keeps_the_held_relay_and_a_retry_delivers_it_once() {
    use std::os::unix::fs::PermissionsExt;
    // The second case also fails the ledger line that puts the relay back on hold: the card still says held.
    for back_line_fails in [false, true] {
        let (mut s, dir) = setup();
        let id = held(&mut s, "ship the docs first");
        let q = dir.join("control").join(A).join("queue");
        fs::set_permissions(&q, fs::Permissions::from_mode(0o500)).unwrap();
        if back_line_fails {
            s.ledger_fail_after_for_test(Some(1));
        }
        let r = s.confirm_relay(Actor::Human, &id);
        fs::set_permissions(&q, fs::Permissions::from_mode(0o700)).unwrap();
        s.ledger_fail_after_for_test(None);
        assert!(matches!(r, Err(ControlError::Io(_))), "{r:?}");
        assert!(queue(&dir, A).is_empty(), "nothing reached the Run lead");
        let back = ledger(&dir).into_iter().rev().find(|r| r["action_id"] == id).unwrap();
        if back_line_fails {
            assert_eq!(back["state"], "queued", "the queued line landed, the hold line did not");
        } else {
            assert_eq!((back["state"].as_str(), back["reason"].as_str()), (Some("awaiting_human_confirm"), Some("publish_failed")));
        }
        let c = card(&s, &id);
        assert_eq!((c["state"].as_str(), c["reason"].as_str()), (Some("awaiting_human_confirm"), Some("publish_failed")), "{c}");
        // The tick neither expires it early nor settles it from the stray queued line.
        s.tick();
        assert_eq!(card(&s, &id)["state"], "awaiting_human_confirm");
        // The retry adds its own queued line; the delivery is still one.
        if back_line_fails {
            assert_eq!(queued_lines(&dir, &id), 1);
            assert_eq!(s.confirm_relay(Actor::Human, &id).unwrap()["state"], "queued");
            assert_eq!(queue(&dir, A).len(), 1);
            assert_eq!(queued_lines(&dir, &id), 2);
        } else {
            retry_delivers_once(&mut s, &dir, &id, 2);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn v02_an_entry_an_earlier_attempt_left_on_disk_is_not_published_again() {
    let (mut s, dir) = setup();
    let id = held(&mut s, "ship the docs first");
    // A write reported as failed after its rename landed: the entry is on disk while the relay is still held.
    let root = dir.join("control").join(A);
    let stray = json!({"v": 1, "action_id": id, "kind": "message", "source": "lead-via-desktop", "match": {"session": A}, "text": "ship the docs first"});
    fs::write(root.join("queue").join(format!("000001-{id}.json")), stray.to_string()).unwrap();
    retry_delivers_once(&mut s, &dir, &id, 1);
    // The same when the hook had already claimed and acked it: recorded once and settled as delivered.
    let (mut s, dir2) = setup();
    let id = held(&mut s, "and the tests");
    let root = dir2.join("control").join(A);
    fs::write(root.join("acks").join(format!("{id}.json")), json!({"action_id": id}).to_string()).unwrap();
    assert_eq!(s.confirm_relay(Actor::Human, &id).unwrap()["state"], "queued");
    assert!(queue(&dir2, A).is_empty(), "nothing written a second time");
    s.tick();
    assert_eq!(card(&s, &id)["state"], "delivered");
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&dir2);
}

#[test]
fn v02_a_failed_confirmation_keeps_the_hold_time_limit_and_the_owner_can_still_cancel() {
    let (mut s, dir) = setup();
    let id = held(&mut s, "first");
    s.ledger_fail_after_for_test(Some(0));
    assert!(s.confirm_relay(Actor::Human, &id).is_err());
    s.ledger_fail_after_for_test(None);
    assert_eq!(s.cancel_relay(Actor::Human, &id).unwrap()["state"], "refused");
    assert!(matches!(s.confirm_relay(Actor::Human, &id), Err(ControlError::ActionNotFound)), "a cancelled relay cannot be revived");
    // A retry does not restart the clock: the hold still ends at its own time limit.
    let id = relay(&mut s, RUN_A, "second").unwrap()["action_id"].as_str().unwrap().to_string();
    s.ledger_fail_after_for_test(Some(0));
    assert!(s.confirm_relay(Actor::Human, &id).is_err());
    s.ledger_fail_after_for_test(None);
    s.ttl = Duration::from_secs(0);
    s.tick();
    assert_eq!((card(&s, &id)["state"].as_str(), card(&s, &id)["reason"].as_str()), (Some("refused"), Some("expired")));
    assert!(matches!(s.confirm_relay(Actor::Human, &id), Err(ControlError::ActionNotFound)));
    assert!(queue(&dir, A).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

/// bhishma on #308, N1: the once-per-worker count is per resolved worker. One worker answers to its agent id, the
/// `agent:` form, its task id and its engine id; after one name was used in an owner turn, every other is refused.
#[test]
fn a_second_name_for_the_same_worker_in_one_owner_turn_is_refused() {
    let (mut s, dir) = setup();
    let call = |s: &mut Service, tool: &str, w: &str| s.call_tool_for_project(PA, 1, tool, &json!({"worker": w, "text": "x"}));
    call(&mut s, "message_worker", "t1").unwrap();
    for name in ["62270000aaaa0000a", "agent:62270000aaaa0000a", "bhima", "t1"] {
        for tool in ["message_worker", "redirect_worker"] {
            assert_eq!(refused(call(&mut s, tool, name)), relay::ONE_PER_WORKER, "{tool} {name}");
        }
    }
    assert_eq!(queue(&dir, A).len(), 1);
    let _ = fs::remove_dir_all(&dir);
}
