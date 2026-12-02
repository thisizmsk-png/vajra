use super::*;
use crate::control::service::WorkerInfo;
use crate::crew::redact::Redactor;
use crate::crew::tree::{Status, Worker};
use crate::sessions::SpawnSpec;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const SID: &str = "6f1c2d3e-4b5a-4c7d-8e9f-0a1b2c3d4e5f";
const RUN: &str = "20261201-0900";
static N: AtomicUsize = AtomicUsize::new(0);

/// A temp `home/` and `data/`, removed on drop. Never the owner's real Vajra data.
struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Self {
        let d = std::env::temp_dir().join(format!("vajra-prompt-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("home/.claude/vajra/campaigns")).unwrap();
        Self(d)
    }
    fn app(&self) -> App {
        App::open(&self.0.join("data"), &self.0.join("home")).unwrap()
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One live classic worker on task t1 of the fixture run; returns its key.
fn seed_worker(app: &App, sid: &str) -> String {
    let w = WorkerInfo {
        worker: Worker { agent_id: "aa870dd40540481f0".into(), engine_id: "bhima".into(), label: "task.t1.r1".into(), prompt_first_line: None, branch: None, status: Status::InProgress, provider: None },
        task_id: Some(format!("{RUN}.t1")),
        title: None,
        round: Some(1),
        live: true,
        last_activity: None,
        cwd: None,
        lines: vec![],
    };
    lock(&app.control).set_workers(sid, vec![w]);
    "aa870dd40540481f0".into()
}

#[test]
fn a_permission_prompt_at_the_end_of_the_output_is_a_wait() {
    let lines = ["Working on task t1", " Bash command ", "   git push origin feature", " Do you want to proceed?", " ❯ 1. Yes", "   2. Yes, and do not ask again", "   3. No, and tell Claude what to do differently (esc)"];
    assert_eq!(waiting_prompt(&lines), Some(PromptKind::Permission));
}

#[test]
fn the_folder_trust_prompt_is_told_apart() {
    let lines = ["│ Do you trust the files in this folder?", "│ /src/api", "│ ❯ 1. Yes, proceed", "│   2. No, exit"];
    assert_eq!(waiting_prompt(&lines), Some(PromptKind::FolderTrust));
}

#[test]
fn a_prompt_that_was_answered_and_scrolled_away_is_not_a_wait() {
    let mut lines: Vec<String> = [" Do you want to proceed?", " ❯ 1. Yes", "   2. No"].map(String::from).to_vec();
    lines.extend((0..12).map(|i| format!("step {i} done")));
    assert_eq!(waiting_prompt(&lines), None);
    let one_line_on = [" Do you want to proceed?", " ❯ 1. Yes", "   2. No", "answered: 1"];
    assert_eq!(waiting_prompt(&one_line_on), None, "a line printed after the choices means it was answered");
}

#[test]
fn a_numbered_list_without_the_question_is_not_a_wait() {
    assert_eq!(waiting_prompt(&["Plan:", "1. Yes we add the limit", "2. Then the tests"]), None);
    assert_eq!(waiting_prompt(&["Do you want to proceed?", "1. No"]), None, "the first choice is Yes");
    assert_eq!(waiting_prompt::<&str>(&[]), None);
}

fn fixture_session(t: &Tmp, app: &App) -> String {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/prompt/permission-session.sh");
    let cwd = t.0.join("repo");
    std::fs::create_dir_all(&cwd).unwrap();
    let stream = format!("run-{SID}");
    app.sup.spawn(&stream, SpawnSpec { argv: vec!["/bin/sh".into(), script.to_string_lossy().into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(stream.clone(), super::super::Run { session_id: SID.into(), run_id: RUN.into(), campaign: "deliver-push".into(), cwd, nonces: Redactor::default() });
    stream
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// P-01: a run session that prints a permission prompt raises one inbox item that names the run's stream and carries
/// none of the terminal's text; keys reach it only after Take over, and the item leaves once the prompt is answered.
#[test]
fn a_run_stopped_at_a_prompt_is_in_the_inbox_and_only_take_over_can_answer_it() {
    let t = Tmp::new();
    let app = t.app();
    let stream = fixture_session(&t, &app);
    until("the prompt is seen", || app.prompt_waits().len() == 1);
    let inbox = app.inbox().unwrap();
    let item = inbox["items"].as_array().unwrap().iter().find(|i| i["kind"] == "prompt").cloned().expect("a prompt item");
    assert_eq!(item["id"], format!("prompt:{RUN}"));
    assert_eq!(item["stream"], stream);
    assert_eq!(item["campaign"], "deliver-push");
    assert_eq!(item["prompt"], "permission");
    assert_eq!(item["actions"], json!(["take_over"]));
    let shown = item.to_string();
    assert!(!shown.contains("git push") && !shown.contains("Do you want"), "no terminal text in the item: {shown}");

    assert_eq!(app.run_input(&stream, "1\r", false).unwrap_err()["error"], "session_error", "read only until Take over");
    assert_eq!(app.run_input(&stream, "1", true).unwrap_err()["error"], "session_error", "a paste too");
    app.take_over(&stream, true).unwrap();
    app.run_input(&stream, "1\r", false).unwrap();
    until("the answer reached the session", || app.bus.recent(&stream, 4096).iter().any(|l| l.text.contains("answered: 1")));
    until("the item left", || app.prompt_waits().is_empty());
    app.take_over(&stream, false).unwrap();
    assert_eq!(app.run_input(&stream, "x", false).unwrap_err()["error"], "session_error", "read only again after hand back");
    app.sup.kill(&stream).unwrap();
}

#[test]
fn run_input_refuses_anything_but_a_run_this_app_started() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(app.run_input("run-nope", "1", false).unwrap_err()["error"], "invalid_args");
    assert_eq!(app.run_input("w-aa870dd40540481f0", "1", false).unwrap_err()["error"], "invalid_args", "never a worker stream");
    let stream = fixture_session(&t, &app);
    app.take_over(&stream, true).unwrap();
    assert_eq!(app.run_input(&stream, "", false).unwrap_err()["error"], "invalid_args");
    assert_eq!(app.run_input(&stream, &"y".repeat(INPUT_MAX + 1), false).unwrap_err()["error"], "invalid_args");
    assert_eq!(app.run_input(&stream, &"y".repeat(INPUT_MAX + 1), true).unwrap_err()["error"], "invalid_args", "a paste is capped too");
    assert_eq!(app.run_input(&stream, "\x1b\x07\r", true).unwrap_err()["error"], "invalid_args", "a paste of only control bytes");
    let sent = app.run_input(&stream, "ok\x1b[2J", true).unwrap();
    assert_eq!(sent["bytes"], "\x1b[200~ok[2J\x1b[201~".len(), "a paste goes out wrapped and cleaned");
    app.sup.kill(&stream).unwrap();
}

/// bhishma-331 L1: a paste reaches the terminal as one bracketed paste with no control bytes of its own, so it cannot
/// press keys, end the paste early or send an escape sequence to the run's terminal.
#[test]
fn a_paste_is_wrapped_and_loses_every_control_byte() {
    assert_eq!(paste_bytes("yes").as_deref(), Some("\x1b[200~yes\x1b[201~"));
    assert_eq!(paste_bytes("a\tb\nc").as_deref(), Some("\x1b[200~a\tb\nc\x1b[201~"), "tab and newline stay");
    assert_eq!(paste_bytes("line\r\n").as_deref(), Some("\x1b[200~line\n\x1b[201~"), "no carriage return to submit with");
    assert_eq!(paste_bytes("x\x1b[201~\r1\r").as_deref(), Some("\x1b[200~x[201~1\x1b[201~"), "cannot close the paste early");
    assert_eq!(paste_bytes("a\u{9b}31mb\u{3}\u{7f}").as_deref(), Some("\x1b[200~a31mb\x1b[201~"), "no C1 CSI, Ctrl-C or delete");
    assert_eq!(paste_bytes("\x1b\x07\r"), None);
}

/// bhishma-331 L2: the main window's page load turns every Take over off, so a UI reload never leaves a terminal
/// taking keys that no banner shows.
#[test]
fn releasing_take_overs_turns_every_one_off() {
    let t = Tmp::new();
    let app = t.app();
    let stream = fixture_session(&t, &app);
    assert_eq!(app.release_take_overs(), 0, "none on, none released");
    app.take_over(&stream, true).unwrap();
    app.run_input(&stream, "1", false).unwrap();
    assert_eq!(app.release_take_overs(), 1);
    assert!(!app.sup.take_over(&stream).unwrap());
    assert_eq!(app.run_input(&stream, "1", false).unwrap_err()["error"], "session_error", "read only after a reload");
    app.sup.kill(&stream).unwrap();
}

/// bhishma-331 L5: with two runs taken over, one release turns both off and both are read only after it.
#[test]
fn releasing_take_overs_turns_off_every_taken_over_run() {
    let t = Tmp::new();
    let app = t.app();
    let first = fixture_session(&t, &app);
    let sid = "7a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
    let second = format!("run-{sid}");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/prompt/permission-session.sh");
    let cwd = t.0.join("repo");
    app.sup.spawn(&second, SpawnSpec { argv: vec!["/bin/sh".into(), script.to_string_lossy().into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    lock(&app.runs).insert(second.clone(), super::super::Run { session_id: sid.into(), run_id: "20261201-0901".into(), campaign: "deliver-second".into(), cwd, nonces: Redactor::default() });
    for s in [&first, &second] {
        app.take_over(s, true).unwrap();
        assert!(app.sup.take_over(s).unwrap(), "{s} is taken over");
    }
    assert_eq!(app.release_take_overs(), 2, "both are released");
    for s in [&first, &second] {
        assert!(!app.sup.take_over(s).unwrap(), "{s} ends with Take over off");
        assert_eq!(app.run_input(s, "1", false).unwrap_err()["error"], "session_error", "{s} is read only");
    }
    assert_eq!(app.release_take_overs(), 0, "nothing is left on");
    for s in [&first, &second] {
        app.sup.kill(s).unwrap();
    }
}

/// P-03: a Director-General stop request waits in the inbox with the worker it names; confirm or decline takes it out.
#[test]
fn a_held_director_general_stop_is_an_inbox_item_until_the_human_decides() {
    let t = Tmp::new();
    let app = t.app();
    let stream = fixture_session(&t, &app);
    let mut svc = lock(&app.control);
    svc.start_session(SID, RUN).unwrap();
    drop(svc);
    let w = seed_worker(&app, SID);
    let asked = lock(&app.control).call_tool_for_run(Some(RUN), "stop_worker", &json!({"worker": w, "reason": "looping on the same test"})).unwrap();
    assert_eq!(asked["state"], "awaiting_human_confirm", "{asked}");
    let action = asked["action_id"].as_str().unwrap().to_string();
    let items = app.inbox().unwrap();
    let item = items["items"].as_array().unwrap().iter().find(|i| i["kind"] == "stop_request").cloned().expect("a stop item");
    assert_eq!(item["id"], format!("stop:{action}"));
    assert_eq!(item["action_id"], action);
    assert_eq!(item["campaign"], "deliver-push");
    assert_eq!(item["body"], "looping on the same test");
    assert_eq!(item["actions"], json!(["confirm_stop", "cancel_stop"]));
    app.cancel_stop(&action).unwrap();
    let after = app.inbox().unwrap();
    assert!(after["items"].as_array().unwrap().iter().all(|i| i["kind"] != "stop_request"), "declined: gone");
    app.sup.kill(&stream).unwrap();
}
