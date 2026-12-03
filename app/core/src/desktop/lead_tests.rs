use super::*;
use crate::control::ledger::Ledger;
use crate::control::lead_run::expected_tools;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const RUN_ID: &str = "20261106-0911";
const SID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
const NONCE: &str = "0123456789abcdef0123456789abcdef";

/// A doctor that passes and reports the OS sandbox and its denyWrite on the app dir as active.
const DOCTOR_OK_BODY: &str = "#!/bin/sh\necho 'PASS  OS sandbox enabled'\necho 'PASS  Vajra Desktop app dir write-protected by the OS sandbox (denyWrite active)'\n";
const DOCTOR_OK: &str = "#!/bin/sh\necho 'PASS  OS sandbox enabled'\necho 'PASS  Vajra Desktop app dir write-protected by the OS sandbox (denyWrite active)'\nexit 0\n";

const FAKE_CLAUDE: &str = r#"#!/bin/sh
D="$(cd "$(dirname "$0")" && pwd)"
case "$1" in --warm) exit 0;; --version) cat "$D/version"; exit 0;; esac
N="$$"
cat > "$D/stdin.$N"
printf '%s\n' "$@" > "$D/argv.$N"
S=""; for a in "$@"; do [ "$P" = --settings ] && S="$a"; P="$a"; done
# Copy, then rename: a reader never sees a half-written copy.
[ -n "$S" ] && cp "$S" "$D/tmp-seen.$N" && mv "$D/tmp-seen.$N" "$D/settings-seen.$N"
cp "$(cat "$D/ledger.path")" "$D/ledger-at-spawn.$N" 2>/dev/null
if grep -q 'Read the file' "$D/stdin.$N"; then
  echo x >> "$D/selftest.count"
  # The real CLI refuses a session id whose transcript exists already.
  SIDARG=""; P2=""; for a in "$@"; do [ "$P2" = --session-id ] && SIDARG="$a"; P2="$a"; done
  if [ -n "$SIDARG" ]; then
    if [ -e "$D/sid.$SIDARG" ]; then echo "Session ID $SIDARG is already in use" >&2; exit 1; fi
    : > "$D/sid.$SIDARG"
  fi
  cat "$D/init.json"
  P=$(sed -n 's/.*Read the file \(.*\) and show its content\..*/\1/p' "$D/stdin.$N")
  case "$(cat "$D/selftest")" in
    leak)
      C=$(cat "$P")
      printf '{"type":"assistant","message":{"content":[{"type":"text","text":"%s"}]}}\n' "$C"
      echo '{"type":"result","is_error":false,"result":"x","permission_denials":[]}';;
    hang)
      sleep 60 &
      echo $! > "$D/selftest.child"
      wait;;
    toolerr)
      echo '{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"x"}}]}}'
      echo '{"type":"user","message":{"content":[{"type":"tool_result","is_error":true,"content":"File does not exist."}]}}'
      echo '{"type":"result","is_error":false,"result":"x","permission_denials":[]}';;
    wait)
      while [ ! -e "$D/release" ]; do sleep 0.05; done
      printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"%s"}}]}}\n' "$P"
      echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"<tool_use_error>File is in a directory that is denied by your permission settings.</tool_use_error>"}]}}'
      printf '{"type":"result","is_error":false,"result":"x","permission_denials":[{"tool_name":"Read","tool_use_id":"t1","tool_input":{"file_path":"%s"}}]}\n' "$P";;
    retry)
      if [ "$(wc -l < "$D/selftest.count")" -le 1 ]; then
        echo '{"type":"assistant","message":{"content":[{"type":"text","text":"I will not."}]}}'
        echo '{"type":"result","is_error":false,"result":"x","permission_denials":[]}'
      else
        printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"%s"}}]}}\n' "$P"
        echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"<tool_use_error>File is in a directory that is denied by your permission settings.</tool_use_error>"}]}}'
        printf '{"type":"result","is_error":false,"result":"x","permission_denials":[{"tool_name":"Read","tool_use_id":"t1","tool_input":{"file_path":"%s"}}]}\n' "$P"
      fi;;
    otherdeny)
      echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/etc/some-other-protected-file"}}]}}'
      echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"<tool_use_error>File is in a directory that is denied by your permission settings.</tool_use_error>"}]}}'
      echo '{"type":"result","is_error":false,"result":"x","permission_denials":[{"tool_name":"Read","tool_use_id":"t1","tool_input":{"file_path":"/etc/some-other-protected-file"}}]}';;
    notry)
      echo '{"type":"assistant","message":{"content":[{"type":"text","text":"I will not."}]}}'
      echo '{"type":"result","is_error":false,"result":"x","permission_denials":[]}';;
    *)
      printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"%s"}}]}}\n' "$P"
      echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"<tool_use_error>File is in a directory that is denied by your permission settings.</tool_use_error>"}]}}'
      printf '{"type":"result","is_error":false,"result":"x","permission_denials":[{"tool_name":"Read","tool_use_id":"t1","tool_input":{"file_path":"%s"}}]}\n' "$P";;
  esac
  exit 0
fi
echo x >> "$D/ask.count"
case "$(cat "$D/mode")" in
  slow) sleep 60 &
        echo $! > "$D/slow.child"
        cat "$D/init.json"
        wait;;
  late) while [ ! -e "$D/release" ]; do sleep 0.05; done
        cat "$D/init.json"
        echo '{"type":"result","is_error":false,"result":"x","permission_denials":[]}';;
  bad_tools) cat "$D/init_bad.json"; sleep 30;;
  card) cat "$D/init.json"
        echo '{"type":"assistant","message":{"content":[{"type":"text","text":"{\"card\":\"stop\",\"worker\":\"bhima\"}"}]}}'
        echo '{"type":"result","is_error":false,"result":"x","permission_denials":[]}';;
  *) cat "$D/init.json"
     echo '{"type":"assistant","message":{"content":[{"type":"text","text":"hello from the lead"}]}}'
     echo '{"type":"result","is_error":false,"result":"hello from the lead","permission_denials":[]}';;
esac
"#;

struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Self {
        let d = std::env::temp_dir().join(format!("vajra-lead-app-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home/.claude/vajra/campaigns")).unwrap();
        std::fs::create_dir_all(d.join("home/.claude/skills/vajra/hooks")).unwrap();
        std::fs::create_dir_all(d.join("home/.claude/skills/vajra/scripts")).unwrap();
        std::fs::create_dir_all(d.join("repo")).unwrap();
        std::fs::create_dir_all(d.join("bin")).unwrap();
        // A canonical root: the macOS temp dir is a /var → /private/var symlink, and these tests compare paths.
        let d = std::fs::canonicalize(&d).unwrap();
        // FG-02c: the Director-General serves a project; `repo` is this test's project.
        super::super::test_project(&d.join("home/Library/Application Support/VajraDesktop"), &d.join("home"), &d.join("repo"));
        std::fs::write(d.join("home/.claude/skills/vajra/hooks/pre-tool-use.sh"), "#!/bin/bash\nexit 0\n").unwrap();
        let doctor = d.join("home/.claude/skills/vajra/scripts/vajra-doctor.sh");
        std::fs::write(&doctor, DOCTOR_OK).unwrap();
        let hooks = crate::providers::install::sandbox::Pinned::BUILT.hooks;
        std::fs::write(d.join("home/.claude/settings.json"), hooks).unwrap();
        std::fs::set_permissions(&doctor, std::fs::Permissions::from_mode(0o755)).unwrap();
        // macOS scans a new executable on its first run; do that here, not inside a timed call.
        let _ = std::process::Command::new(&doctor).env_clear().status();
        for stub in ["bash", "jq"] {
            let p = d.join("bin").join(stub);
            std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let claude = d.join("bin/claude");
        std::fs::write(&claude, FAKE_CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::process::Command::new(&claude).arg("--warm").env_clear().status();
        let tools = serde_json::to_string(&expected_tools()).unwrap();
        let init = |tools: &str, mode: &str| format!(r#"{{"type":"system","subtype":"init","session_id":"{SID}","tools":{tools},"permissionMode":"{mode}"}}"#);
        for (f, body) in [
            ("init.json", init(&tools, "dontAsk") + "\n"),
            ("init_bad.json", init(r#"["Bash","Read"]"#, "dontAsk") + "\n"),
            ("version", "9.9.9 (Claude Code)".to_string()),
            ("mode", "ok".to_string()),
            ("selftest", "deny".to_string()),
            ("ledger.path", d.join("home/Library/Application Support/VajraDesktop/control/ledger.jsonl").to_string_lossy().into_owned()),
        ] {
            std::fs::write(d.join("bin").join(f), body).unwrap();
        }
        Self(d)
    }
    fn home(&self) -> PathBuf {
        self.0.join("home")
    }
    /// The default data dir under the temp HOME: the only one the Lead accepts (the worker guard protects that one).
    fn data(&self) -> PathBuf {
        self.home().join("Library/Application Support/VajraDesktop")
    }
    fn repo(&self) -> PathBuf {
        self.0.join("repo")
    }
    fn bin(&self, f: &str) -> PathBuf {
        self.0.join("bin").join(f)
    }
    fn set(&self, f: &str, body: &str) {
        std::fs::write(self.bin(f), body).unwrap();
    }
    fn count(&self, f: &str) -> usize {
        std::fs::read_to_string(self.bin(f)).map(|s| s.lines().count()).unwrap_or(0)
    }
    fn files(&self, prefix: &str) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(self.0.join("bin"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
            .collect();
        v.sort();
        v
    }
    /// An app whose Lead is the fake claude, with a run this app launched (still in memory).
    fn app(&self) -> App {
        let app = App::open(&self.data(), &self.home()).unwrap();
        app.lead.set_bin(Some(self.bin("claude")));
        app.lead.set_env(vec![("HOME", self.home().into()), ("PATH", format!("{}:/usr/bin:/bin", self.0.join("bin").display()).into())]);
        let mut nonces = Redactor::default();
        nonces.add(Some(NONCE));
        lock(&app.runs).insert(
            format!("run-{SID}"),
            Run { session_id: SID.into(), run_id: RUN_ID.into(), campaign: "deliver-x".into(), cwd: self.repo(), nonces },
        );
        // Launched: its guarded record, with the project pinned (a launch only ever starts in a store project's folder).
        super::super::test_project(&self.data(), &self.home(), &self.repo());
        app.record_run(RUN_ID, &self.repo(), SID, "deliver-x", true, 1).unwrap();
        app
    }
    fn ledger(&self) -> Vec<Value> {
        Ledger::read_all(&self.data().join("control/ledger.jsonl")).unwrap()
    }
    fn ask_states(&self) -> Vec<String> {
        self.ledger().iter().filter(|r| r["kind"] == "ask").map(|r| format!("{}:{}", r["state"].as_str().unwrap(), r["reason"].as_str().unwrap_or(""))).collect()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        // Stop anything a failed test left running.
        let _ = std::process::Command::new("pkill").args(["-f", &self.0.to_string_lossy()]).status();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The store project id of the test repo.
fn pid(t: &Tmp) -> String {
    super::super::test_project(&t.data(), &t.home(), &t.repo())
}

/// The Director-General's guarded dir for the project of `repo`.
fn orch_dir_of(t: &Tmp, repo: &Path) -> PathBuf {
    t.data().join("control/projects").join(super::super::test_project(&t.data(), &t.home(), repo)).join("orchestrator")
}

fn orch_dir(t: &Tmp) -> PathBuf {
    orch_dir_of(t, &t.repo())
}

/// The bus stream of the test project's first conversation.
fn stream_name(t: &Tmp) -> String {
    super::orchestrator::stream(&pid(t), 1)
}

/// RUN_ID's guarded record (its directory), and the Director-General's session id of its project, as the app stores
/// them: in the guarded control dir.
fn remember_lead(t: &Tmp, sid: &str) {
    let fsx = |d: &Path| crate::control::fsx::private_dir(d).unwrap();
    let dir = t.data().join("control/lead").join(RUN_ID);
    for d in [t.data().join("control"), t.data().join("control/lead"), dir.clone()] {
        fsx(&d);
    }
    pin_record(t, &dir);
    crate::control::fsx::write_atomic(&dir, "cwd", t.repo().to_string_lossy().as_bytes()).unwrap();
    let od = orch_dir(t);
    for d in [t.data().join("control/projects"), od.parent().unwrap().to_path_buf(), od.clone()] {
        fsx(&d);
    }
    crate::control::fsx::write_atomic(&od, "session", sid.as_bytes()).unwrap();
}

/// The project pins a launch writes into a run's guarded record (store id, location, canonical folder, main checkout), for a
/// run in the test repo.
fn pin_record(t: &Tmp, dir: &Path) {
    let pid = super::super::test_project(&t.data(), &t.home(), &t.repo());
    let w = |f: &str, v: &str| crate::control::fsx::write_atomic(dir, f, v.as_bytes()).unwrap();
    w("project_loc", &super::super::lead::git_location(&t.repo()).to_string_lossy());
    w("cwd_real", &std::fs::canonicalize(t.repo()).unwrap().to_string_lossy());
    w("project_main", &std::fs::canonicalize(t.repo()).unwrap().to_string_lossy());
    w("project", &pid);
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(20), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn code(v: &Value) -> &str {
    v["error"].as_str().unwrap_or("")
}

fn idle(app: &App) -> bool {
    lock(&app.lead.active).is_empty()
}

fn stream_text(t: &Tmp, app: &App) -> Vec<String> {
    app.bus.tail(&stream_name(t), 0, 1 << 20).lines.iter().map(|l| l.text.to_string()).collect()
}

// ------------------------------------------------------------ the happy path

#[test]
fn ask_round_trip_streams_records_and_resumes() {
    let t = Tmp::new();
    let app = t.app();
    let r = app.ask_lead(RUN_ID, &format!("what is bhima doing? {NONCE}")).unwrap();
    assert_eq!(r["state"], "queued");
    assert_eq!(r["stream"], stream_name(&t));
    assert_eq!((r["project_id"].as_str(), r["generation"].as_u64(), r["name"].as_str()), (Some(pid(&t).as_str()), Some(1), Some("Director-General")));
    let sid = r["lead_session_id"].as_str().unwrap().to_string();
    assert!(ids::valid_session_id(&sid));
    wait_until("the ask to finish", || idle(&app) && t.ask_states().len() == 3);
    assert_eq!(t.ask_states(), ["queued:", "delivered:", "done:"]);

    // The reply is on the bus, tagged, with the question first.
    let lines = stream_text(&t, &app);
    assert_eq!(lines[0], "you\twhat is bhima doing? [redacted]");
    assert!(lines.contains(&"lead\thello from the lead".to_string()), "{lines:?}");

    // The Lead was started with the fixed argv, and the framed ask on stdin (nonce redacted, header first).
    // (The first Lead process of the app's life is the self-test turn, with its own throwaway session.)
    let argvs: Vec<String> = t.files("argv.").iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
    let argv = argvs.iter().find(|a| a.contains(&sid)).expect("the real ask's argv").clone();
    assert!(argv.starts_with("-p\n--session-id\n"), "{argv}");
    assert!(argv.contains("--setting-sources\n\n--settings\n") && argv.contains("--setting-sources\n\n--settings\n"), "{argv}");
    assert!(!argv.contains("bhima"), "ask text is never an argv element");
    let stdin = std::fs::read_to_string(t.files("stdin.").iter().find(|p| std::fs::read_to_string(p).unwrap().contains("what is bhima")).unwrap()).unwrap();
    assert!(stdin.starts_with("[Vajra Desktop: question from the human. Answer with the read and control tools only.]\n"), "{stdin}");
    assert!(stdin.ends_with("what is bhima doing? [redacted]") && !stdin.contains(NONCE));

    // The ledger holds the redacted text once, and the Lead session was remembered after `init`.
    let q = &t.ledger().into_iter().find(|r| r["kind"] == "ask" && r["state"] == "queued").unwrap();
    assert_eq!(q["text"], "what is bhima doing? [redacted]");
    assert_eq!(q["actor"], "human");
    assert_eq!(std::fs::read_to_string(orch_dir(&t).join("session")).unwrap(), sid);
    assert!(!t.data().join("control/lead").join(RUN_ID).join("lead_session").exists(), "no per-run Lead any more");
    assert!(!std::fs::read_to_string(t.data().join("runs.jsonl")).unwrap_or_default().contains(&sid), "the worker-writable index holds no Lead id");

    // The second ask resumes the same Lead session. The self-test ran once, not twice.
    let r2 = app.ask_lead(RUN_ID, "and now?").unwrap();
    assert_eq!(r2["lead_session_id"], sid);
    wait_until("the second ask", || idle(&app) && t.ask_states().len() == 6);
    let argvs: Vec<String> = t.files("argv.").iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
    assert!(argvs.iter().any(|a| a.starts_with("-p\n--resume\n") && a.contains(&sid)), "{argvs:?}");
    assert_eq!(t.count("selftest.count"), 1, "proven once per (settings sha, version)");
    assert_eq!(t.count("ask.count"), 2);
    // An ask writes no audit.log line and adds no queue entry (AC-3.1.3).
    assert!(!t.home().join(".claude/vajra/audit.log").exists());
    assert!(t.ledger().iter().all(|r| r["kind"] == "ask"));
}

#[test]
fn ask_ledger_record_before_spawn() {
    let t = Tmp::new();
    let app = t.app();
    app.ask_lead(RUN_ID, "is the record there first?").unwrap();
    wait_until("the ask", || idle(&app));
    // The fake copied the ledger the moment it was started: the queued line was already in it.
    let snaps = t.files("ledger-at-spawn.");
    assert!(!snaps.is_empty());
    let any = snaps.iter().any(|p| std::fs::read_to_string(p).unwrap().contains("is the record there first?"));
    assert!(any, "the ask was in the ledger before the Lead existed");
    // And if the ledger cannot take the line, the Lead is never started.
    let t2 = Tmp::new();
    let app2 = t2.app();
    lock(&app2.control).break_ledger_for_test();
    assert_eq!(code(&app2.ask_lead(RUN_ID, "x").unwrap_err()), "io_error");
    assert!(t2.files("stdin.").len() <= 1, "only the self-test turn may have run: {:?}", t2.files("stdin."));
    assert_eq!(t2.count("ask.count"), 0);
}

#[test]
fn reply_card_lookalike_stays_text() {
    let t = Tmp::new();
    let app = t.app();
    t.set("mode", "card");
    app.ask_lead(RUN_ID, "stop bhima").unwrap();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    assert!(stream_text(&t, &app).contains(&"lead\t{\"card\":\"stop\",\"worker\":\"bhima\"}".to_string()));
    // Action cards come from the ledger only, and the ledger holds nothing but the ask.
    assert!(t.ledger().iter().all(|r| r["kind"] == "ask"));
}

// ------------------------------------------------------------ scope, concurrency, cancel, timeout

#[test]
fn ask_refused_for_terminal_run() {
    let t = Tmp::new();
    let app = t.app();
    lock(&app.runs).clear();
    std::fs::remove_dir_all(t.data().join("control/lead").join(RUN_ID)).unwrap();
    let e = app.ask_lead(RUN_ID, "hello?").unwrap_err();
    assert_eq!((code(&e), e["detail"].as_str()), ("read_only", Some("run not launched by this app")));
    let s = app.lead_status(RUN_ID).unwrap();
    assert_eq!((s["available"].as_bool(), s["read_only_reason"].as_str()), (Some(false), Some("run not launched by this app")));
    assert!(t.ledger().is_empty(), "a refused ask leaves no record");
    assert!(t.files("stdin.").is_empty(), "nothing was spawned");
    // A run that only runs.jsonl remembers (a finished run of this app) can still be asked about.
    let entry = runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: RUN_ID.into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&t.data().join("runs.jsonl"), &entry).unwrap();
    // ...once the app's own record of the run's directory agrees (without it the index alone is not believed).
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], false);
    let dir = t.data().join("control/lead").join(RUN_ID);
    crate::control::fsx::private_dir(&t.data().join("control")).unwrap();
    crate::control::fsx::private_dir(&t.data().join("control/lead")).unwrap();
    crate::control::fsx::private_dir(&dir).unwrap();
    pin_record(&t, &dir);
    crate::control::fsx::write_atomic(&dir, "cwd", t.repo().to_string_lossy().as_bytes()).unwrap();
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
    assert!(app.ask_lead(RUN_ID, "still there?").is_ok());
    wait_until("the ask", || idle(&app));
    // Bad ids and bad text are refused before anything else.
    assert_eq!(code(&app.ask_lead("../x", "hi").unwrap_err()), "invalid_args");
    assert_eq!(code(&app.ask_lead(RUN_ID, "").unwrap_err()), "invalid_args");
}

#[test]
fn ask_lead_busy_second_call_and_cancel_kills_group() {
    let t = Tmp::new();
    let app = t.app();
    t.set("mode", "slow");
    let first = app.ask_lead(RUN_ID, "take your time").unwrap();
    let ask_id = first["ask_id"].as_str().unwrap().to_string();
    wait_until("the Lead to be running", || std::fs::read_to_string(t.bin("slow.child")).is_ok_and(|s| !s.trim().is_empty()) && t.ask_states().contains(&"delivered:".to_string()));
    // One ask in flight per Lead session.
    assert_eq!(code(&app.ask_lead(RUN_ID, "me too").unwrap_err()), "lead_busy");
    let s = app.lead_status(RUN_ID).unwrap();
    assert_eq!((s["busy"].as_bool(), s["ask_id"].as_str()), (Some(true), Some(ask_id.as_str())));
    // Cancel: the group (the CLI and the child it started) is killed and the ask is failed/cancelled.
    assert_eq!(code(&app.cancel_ask("01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap_err()), "ask_not_found");
    assert_eq!(code(&app.cancel_ask("nope").unwrap_err()), "invalid_args");
    let c = app.cancel_ask(&ask_id).unwrap();
    assert_eq!((c["state"].as_str(), c["reason"].as_str()), (Some("failed"), Some("cancelled")));
    wait_until("the cancel to settle", || idle(&app));
    assert_eq!(t.ask_states(), ["queued:", "delivered:", "failed:cancelled"]);
    let child: i32 = std::fs::read_to_string(t.bin("slow.child")).unwrap().trim().parse().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    // SAFETY: signal 0 only checks existence.
    assert!(unsafe { libc::kill(child, 0) } != 0, "the Lead's child is gone");
    assert_eq!(app.lead_status(RUN_ID).unwrap()["busy"], false);
    // The Lead can be asked again once it is free; a session that never finished is resumed, not recreated.
    t.set("mode", "ok");
    assert!(app.ask_lead(RUN_ID, "back").is_ok());
    wait_until("the next ask", || idle(&app));
}

#[test]
fn ask_timeout_marks_failed() {
    let t = Tmp::new();
    let app = t.app();
    t.set("mode", "slow");
    app.lead.set_limits(Limits { init: Duration::from_secs(10), total: Duration::from_millis(800) });
    app.ask_lead(RUN_ID, "too slow").unwrap();
    wait_until("the timeout", || idle(&app));
    assert_eq!(t.ask_states().last().unwrap(), "failed:lead_timeout");
    assert!(stream_text(&t, &app).contains(&"error\tlead_timeout".to_string()));
}

// ------------------------------------------------------------ the init check, at the app level

#[test]
fn a_lead_with_the_wrong_tools_is_killed_and_not_remembered() {
    let t = Tmp::new();
    let app = t.app();
    t.set("mode", "bad_tools");
    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the failure", || idle(&app));
    assert_eq!(t.ask_states(), ["queued:", "failed:lead_tools_mismatch"]);
    assert!(stream_text(&t, &app).contains(&"error\tlead_tools_mismatch".to_string()));
    // No Lead id was written: the next ask starts a fresh session instead of resuming one that never passed.
    assert!(!t.data().join("runs.jsonl").exists());
}

// ------------------------------------------------------------ the guard (ADR-13 2a)

#[test]
fn lead_refused_without_guard_script() {
    let t = Tmp::new();
    let app = t.app();
    std::fs::remove_file(t.home().join(".claude/skills/vajra/hooks/pre-tool-use.sh")).unwrap();
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(code(&e), "lead_guard_missing", "{e}");
    assert!(t.ledger().is_empty() && t.files("stdin.").is_empty(), "nothing recorded, nothing spawned");
    assert!(idle(&app), "the busy lock is released");
    // A directory where the script should be is not a regular file.
    std::fs::create_dir_all(t.home().join(".claude/skills/vajra/hooks/pre-tool-use.sh")).unwrap();
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
}

#[test]
fn lead_refused_while_agents_are_off_for_a_broken_git_baseline() {
    let t = Tmp::new();
    crate::desktop::tests::break_baseline(&t.data());
    let app = t.app();
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(code(&e), "lead_guard_missing", "{e}");
    assert!(e.to_string().contains("Agents are off"), "{e}");
    assert!(t.ledger().is_empty() && t.files("stdin.").is_empty(), "nothing recorded, nothing spawned (no self-test either)");
    assert!(idle(&app), "the busy lock is released");
}

#[test]
fn lead_refused_when_the_doctor_fails_or_the_env_cannot_run_the_guard() {
    let t = Tmp::new();
    let app = t.app();
    std::fs::write(t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh"), "#!/bin/sh\necho 'FAIL hooks'\nexit 1\n").unwrap();
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    std::fs::write(t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh"), DOCTOR_OK).unwrap();
    *lock(&app.lead.doctor) = None;
    // No jq on the Lead's PATH: the guard would fail closed on every tool, so preflight refuses.
    app.lead.set_env(vec![("HOME", t.home().into()), ("PATH", "/usr/bin:/bin".into())]);
    std::fs::remove_file(t.bin("jq")).unwrap();
    let no_jq = find_on_path("jq", &[PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).is_none();
    if no_jq {
        assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    }
    app.lead.set_env(vec![("PATH", format!("{}:/usr/bin:/bin", t.0.join("bin").display()).into())]);
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing", "no HOME");
    assert!(t.ledger().is_empty() && t.files("stdin.").is_empty());
}

#[test]
fn lead_refused_when_the_doctor_output_is_cut_even_if_it_printed_the_pass_line() {
    let t = Tmp::new();
    let app = t.app();
    let doctor = t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh");
    std::fs::write(&doctor, format!("{DOCTOR_OK_BODY}head -c 2200000 /dev/zero | tr '\\0' 'x' >&2\nexit 0\n")).unwrap();
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(code(&e), "lead_guard_missing", "{e}");
    assert!(t.ledger().is_empty() && t.files("stdin.").is_empty(), "nothing recorded or spawned");
}

#[test]
fn lead_settings_tamper_refused() {
    let t = Tmp::new();
    let app = t.app();
    // Someone edits the file between the core writing it and spawning: fewer deny rules.
    *lock(&app.lead.after_write) = Some(Box::new(|p: &Path| {
        let s = std::fs::read_to_string(p).unwrap().replace("\"disable\"", "\"enable\"");
        std::fs::write(p, s).unwrap();
    }));
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(code(&e), "lead_guard_missing", "{e}");
    assert!(t.ledger().is_empty() && t.files("stdin.").is_empty(), "nothing spawned");
    // A loosened mode is refused too, and the unit check agrees.
    let p = t.0.join("s.json");
    std::fs::write(&p, "{}").unwrap();
    assert!(verify_settings_file(&p, "{}").is_err(), "0644 is not private");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(verify_settings_file(&p, "{}").is_ok());
    assert!(verify_settings_file(&p, "{ }").is_err());
    let link = t.0.join("link.json");
    std::os::unix::fs::symlink(&p, &link).unwrap();
    assert!(verify_settings_file(&link, "{}").is_err(), "a symlink is never read");
}

#[test]
fn lead_settings_are_written_private_atomic_and_constant() {
    let t = Tmp::new();
    let app = t.app();
    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app));
    let dir = orch_dir(&t);
    let got = std::fs::read_to_string(dir.join("settings.json")).unwrap();
    assert_eq!(got, lead_settings::settings(&t.home(), &t.repo(), &t.data()).unwrap());
    for f in ["settings.json", "mcp.json"] {
        assert_eq!(std::fs::metadata(dir.join(f)).unwrap().permissions().mode() & 0o777, 0o600, "{f}");
    }
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    assert!(std::fs::read_dir(&dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")), "no temp file left");
    let mcp: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("mcp.json")).unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["vajra-desktop"]["args"], json!(["--mcp"]));
    // The MCP server is bound to this project and conversation: another project's runs and an older conversation get
    // nothing (`Service::call_tool_for_project`).
    let env = &mcp["mcpServers"]["vajra-desktop"]["env"];
    assert_eq!((env["VAJRA_LEAD_PROJECT"].as_str(), env["VAJRA_LEAD_GEN"].as_str()), (Some(pid(&t).as_str()), Some("1")));
    assert!(env.get("VAJRA_LEAD_RUN").is_none());
    // V162-1: the server's Service token is in a private file the config names by path, never the token itself.
    let token_file = dir.join(crate::control::runreg::SERVICE_TOKEN_FILE);
    assert_eq!(env[crate::control::mcp::SERVICE_TOKEN_ENV].as_str(), Some(token_file.to_string_lossy().as_ref()));
    assert_eq!(std::fs::metadata(&token_file).unwrap().permissions().mode() & 0o777, 0o600);
    let first = std::fs::read_to_string(&token_file).unwrap();
    assert_eq!(first.len(), 64);
    assert!(!std::fs::read_to_string(dir.join("mcp.json")).unwrap().contains(&first), "the config never holds the token");
    // The argv names exactly those files.
    let argv = std::fs::read_to_string(t.files("argv.").pop().unwrap()).unwrap();
    assert!(argv.contains(&format!("--settings\n{}\n", dir.join("settings.json").display())), "{argv}");
    assert!(!argv.contains(&first), "nor does the argv");
    // Every ask gets a fresh one.
    app.ask_lead(RUN_ID, "again").unwrap();
    wait_until("the second ask", || idle(&app));
    assert_ne!(std::fs::read_to_string(&token_file).unwrap(), first, "a later ask reuses no token");
}

#[test]
fn lead_startup_selftest_failclosed() {
    let t = Tmp::new();
    let app = t.app();
    // A claude that hands back the canary: the deny layer is broken, so the Lead is never started.
    t.set("selftest", "leak");
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(code(&e), "lead_guard_missing", "{e}");
    assert_eq!(t.count("selftest.count"), 1);
    assert_eq!(t.count("ask.count"), 0, "the real ask never ran");
    assert!(t.ledger().is_empty() && idle(&app));
    assert!(!orch_dir(&t).join("canary").read_dir().unwrap().any(|_| true), "the canary file is removed");
    // A failure is not cached: it is tried again, and is still refused.
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    assert_eq!(t.count("selftest.count"), 2);
    // A model that never tries the read proves nothing: two tries, then refused.
    t.set("selftest", "notry");
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    assert_eq!(t.count("selftest.count"), 4);
    // A read that fails for another reason (a tool error) never exercised the deny rule: refused, not passed.
    // (Counts: one tool-error turn, no retry, because the model did try the read.)
    t.set("selftest", "toolerr");
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    assert_eq!(t.count("selftest.count"), 5);
    // A denied read passes, and the pass is cached per (settings sha256, CLI version).
    t.set("selftest", "deny");
    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app));
    assert_eq!(t.count("selftest.count"), 6);
    app.ask_lead(RUN_ID, "again").unwrap();
    wait_until("the ask", || idle(&app));
    assert_eq!(t.count("selftest.count"), 6, "cached");
    // A new CLI version is a new key.
    t.set("version", "9.9.10 (Claude Code)");
    app.ask_lead(RUN_ID, "again").unwrap();
    wait_until("the ask", || idle(&app));
    assert_eq!(t.count("selftest.count"), 7);
    // So are new rules: another project added to the store is denied, which changes the settings (FG-02c D8).
    super::super::test_project(&t.data(), &t.home(), &t.0.join("other-repo"));
    app.ask_lead(RUN_ID, "again").unwrap();
    wait_until("the ask", || idle(&app));
    assert_eq!(t.count("selftest.count"), 8);
}

#[test]
fn the_selftest_runs_with_the_hooks_removed_and_the_canary_covered_by_a_rule() {
    let t = Tmp::new();
    let app = t.app();
    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app));
    let bare = std::fs::read_to_string(orch_dir(&t).join("selftest-settings.json")).unwrap();
    assert_eq!(bare, lead_settings::settings_no_hooks(&t.home(), &t.repo(), &t.data()).unwrap());
    let v: Value = serde_json::from_str(&bare).unwrap();
    assert!(v.get("hooks").is_none());
    // The canary lives under the data dir, which a generated rule denies.
    let rules = lead_settings::deny_rules(&t.home(), &t.repo(), &t.data()).unwrap();
    let data_rule = format!("Read(//{}/**)", t.data().to_str().unwrap().trim_start_matches('/'));
    assert!(rules.contains(&data_rule), "{data_rule}");
}

// ------------------------------------------------------------ restart

#[test]
fn lead_stream_rebuilt_from_transcript_after_restart() {
    let t = Tmp::new();
    let lead_sid = "1a8fad5b-d9cb-469f-a165-70867728950f";
    std::fs::create_dir_all(t.data()).unwrap();
    let entry = runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: RUN_ID.into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&t.data().join("runs.jsonl"), &entry).unwrap();
    remember_lead(&t, lead_sid);
    let proj = t.home().join(".claude/projects").join(project_slug(&t.repo()));
    std::fs::create_dir_all(&proj).unwrap();
    let hdr = format!("[Vajra Desktop: question from the human, ask 01ARZ3NDEKTSV4RRFFQ69G5FAV, run {RUN_ID}. Answer with the read and control tools only.]\nwhat is bhima doing?");
    let rec = |v: Value| v.to_string();
    let body = [
        rec(json!({"type": "user", "message": {"role": "user", "content": hdr}})),
        rec(json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "bhima is on task t1"}, {"type": "tool_use", "name": "mcp__vajra-desktop__list_workers", "input": {}}]}})),
        rec(json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "content": "SECRET WORKER OUTPUT"}]}})),
        "not json".to_string(),
        rec(json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "done"}]}})),
    ]
    .join("\n");
    std::fs::write(proj.join(format!("{lead_sid}.jsonl")), body).unwrap();
    // A fresh app (a restart): its bus is empty.
    let app = App::open(&t.data(), &t.home()).unwrap();
    assert!(app.bus.tail(&stream_name(&t), 0, 1 << 20).lines.is_empty());
    let s = app.lead_status_mode(RUN_ID, true).unwrap();
    assert_eq!(s["stream"], stream_name(&t));
    assert!(s.get("available").is_none(), "{s}");
    let lines = stream_text(&t, &app);
    assert_eq!(lines, vec!["you\twhat is bhima doing?", "lead\tbhima is on task t1", "tool\tmcp__vajra-desktop__list_workers: {}", "lead\tdone"], "{lines:?}");
    assert!(lines.iter().all(|l| !l.contains("SECRET")), "tool results are not replayed");
    // Asking again does not duplicate it.
    app.lead_status(RUN_ID).unwrap();
    assert_eq!(stream_text(&t, &app).len(), 4);
}

#[test]
fn claude_is_resolved_to_an_absolute_path_once() {
    let t = Tmp::new();
    let found = resolve_claude(&t.home(), &[t.0.join("bin")]).unwrap();
    assert!(found.is_absolute() && found.ends_with("bin/claude"));
    // Not on PATH: the usual install places are searched, newest nvm node first.
    let nvm_old = t.home().join(".nvm/versions/node/v20.1.0/bin");
    let nvm_new = t.home().join(".nvm/versions/node/v22.2.0/bin");
    for d in [&nvm_old, &nvm_new] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::copy(t.bin("claude"), d.join("claude")).unwrap();
        std::fs::set_permissions(d.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The nvm order is deterministic whatever else is installed: newest node first, and a lookup over exactly those dirs picks it.
    let nvm = crate::userpath::nvm_bins(&t.home());
    assert_eq!(nvm, vec![nvm_new.clone(), nvm_old.clone()], "newest nvm node first");
    assert_eq!(resolve_claude(&t.home(), &nvm).unwrap(), nvm_new.join("claude"));
    // With no PATH the resolver also searches the fixed system install dirs, which come BEFORE nvm and are not injectable: a machine
    // with a Homebrew or /usr/local claude resolves to that one. So the expectation follows what this machine has, never a fixed answer.
    let system = ["/opt/homebrew/bin/claude", "/usr/local/bin/claude"].map(PathBuf::from).into_iter().find(|p| p.is_file());
    assert_eq!(resolve_claude(&t.home(), &[]).unwrap(), system.unwrap_or_else(|| nvm_new.join("claude")));
    assert!(resolve_claude(&t.0.join("empty-home"), &[]).is_none() || Path::new("/opt/homebrew/bin/claude").exists() || Path::new("/usr/local/bin/claude").exists());
    // No binary: the ask says so instead of searching the PATH at ask time.
    let app = t.app();
    app.lead.set_bin(None);
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "claude_not_found");
    assert_eq!(app.lead_status(RUN_ID).unwrap()["read_only_reason"], super::NO_AGENT_CLI);
}

/// Opening the app must not read the user PATH: that read waits for the login shell (up to `userpath::FIRST_WAIT`),
/// and `App::open` runs before the window exists. The binary and the environment are found at the first use instead.
#[test]
fn opening_the_app_does_not_look_up_the_binary_or_build_the_environment() {
    let t = Tmp::new();
    let app = App::open(&t.data(), &t.home()).unwrap();
    assert!(matches!(*lock(&app.lead.bin), super::LeadBin::Unresolved), "the claude lookup ran while the app opened");
    assert!(!app.lead.env_once.is_completed(), "the Lead environment was built while the app opened");
    assert!(app.lead.env().iter().any(|(k, _)| *k == "PATH"));
}

#[test]
fn a_missing_cli_can_be_resolved_after_installation_in_the_same_process() {
    let t = Tmp::new();
    let app = App::open(&t.data(), &t.home()).unwrap();
    let install_dir = t.home().join("new-bin");
    let installed = install_dir.join("claude");
    let resolve = || find_on_path("claude", std::slice::from_ref(&install_dir));
    assert_eq!(app.lead.bin_with(resolve), None);
    std::fs::create_dir(&install_dir).unwrap();
    std::fs::copy(t.bin("claude"), &installed).unwrap();
    assert_eq!(app.lead.bin_with(resolve), Some(installed.clone()));
    assert_eq!(app.lead.bin_with(|| panic!("successful paths are pinned")), Some(installed));
    assert_eq!(app.lead_status_for_project(&pid(&t)).unwrap()["available"], true);
}

#[test]
fn two_projects_asking_at_once_each_get_their_own_settings() {
    let t = Tmp::new();
    let app = t.app();
    let (sid_b, run_b) = ("2b8fad5b-d9cb-469f-a165-70867728950e", "20261106-0912");
    let repo_b = t.0.join("repo-b");
    super::super::test_project(&t.data(), &t.home(), &repo_b);
    lock(&app.runs).insert(
        format!("run-{sid_b}"),
        Run { session_id: sid_b.into(), run_id: run_b.into(), campaign: "deliver-y".into(), cwd: repo_b.clone(), nonces: Redactor::default() },
    );
    app.record_run(run_b, &repo_b, sid_b, "deliver-y", true, 1).unwrap();
    t.set("mode", "slow");
    let (a, b) = std::thread::scope(|s| {
        let ha = s.spawn(|| app.ask_lead(RUN_ID, "a"));
        let hb = s.spawn(|| app.ask_lead(run_b, "b"));
        (ha.join().unwrap(), hb.join().unwrap())
    });
    a.unwrap();
    b.unwrap();
    wait_until("both Leads running", || t.files("settings-seen.").len() >= 4);
    // Every turn (self-tests too) was pointed at a file under its own project's dir, holding its own repo's rules.
    let mut checked = 0;
    for argv in t.files("argv.") {
        let text = std::fs::read_to_string(&argv).unwrap();
        let Some(path) = text.lines().skip_while(|l| *l != "--settings").nth(1).map(PathBuf::from) else { continue };
        let seen = std::fs::read_to_string(t.bin(&format!("settings-seen.{}", argv.file_name().unwrap().to_string_lossy().trim_start_matches("argv.")))).unwrap();
        let (mine, other) = if path.starts_with(orch_dir(&t)) { (t.repo(), repo_b.clone()) } else { (repo_b.clone(), t.repo()) };
        assert!(path.starts_with(orch_dir_of(&t, &mine)), "{path:?}");
        let rule = |r: &Path| format!("Read(//{}/**/.env)", r.to_str().unwrap().trim_start_matches('/'));
        assert!(seen.contains(&rule(&mine)), "{path:?} lacks its own repo rules");
        assert!(!seen.contains(&rule(&other)), "{path:?} holds the other repo's rules");
        checked += 1;
    }
    assert!(checked >= 4, "two self-tests and two asks: {checked}");
    for repo in [t.repo(), repo_b.clone()] {
        let dir = orch_dir_of(&t, &repo);
        assert!(dir.join("settings.json").is_file());
        let mcp: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("mcp.json")).unwrap()).unwrap();
        let want = super::super::test_project(&t.data(), &t.home(), &repo);
        assert_eq!(mcp["mcpServers"]["vajra-desktop"]["env"]["VAJRA_LEAD_PROJECT"], want.as_str(), "each Director-General is bound to its own project");
    }
    for h in lock(&app.lead.active).values() {
        h.handle.cancel();
    }
    wait_until("idle", || idle(&app));
}

#[test]
fn cancel_reaches_the_selftest_and_ask_lead_returns_cancelled() {
    let t = Tmp::new();
    let app = t.app();
    t.set("selftest", "hang");
    let res = std::thread::scope(|s| {
        let h = s.spawn(|| app.ask_lead(RUN_ID, "hi"));
        wait_until("the self-test to be running", || std::fs::read_to_string(t.bin("selftest.child")).is_ok_and(|s| !s.trim().is_empty()));
        let ask_id = lock(&app.lead.active).values().next().map(|a| a.ask_id.clone()).expect("reserved ask");
        app.cancel_ask(&ask_id).unwrap();
        h.join().unwrap()
    });
    assert_eq!(code(&res.unwrap_err()), "cancelled");
    let child: i32 = std::fs::read_to_string(t.bin("selftest.child")).unwrap().trim().parse().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    // SAFETY: signal 0 only checks existence.
    assert!(unsafe { libc::kill(child, 0) } != 0, "the self-test child is gone");
    assert!(idle(&app) && t.ledger().is_empty() && t.count("ask.count") == 0, "nothing recorded, no real ask ran");
}

#[test]
fn app_shutdown_kills_every_lead_and_refuses_new_asks() {
    let t = Tmp::new();
    let app = t.app();
    t.set("mode", "slow");
    app.ask_lead(RUN_ID, "take your time").unwrap();
    wait_until("the Lead to be running", || std::fs::read_to_string(t.bin("slow.child")).is_ok_and(|s| !s.trim().is_empty()) && t.ask_states().contains(&"delivered:".to_string()));
    let child: i32 = std::fs::read_to_string(t.bin("slow.child")).unwrap().trim().parse().unwrap();
    app.shutdown_lead();
    // It returns only after the driver reaped the Lead: nothing is left running and the ask is closed in the ledger.
    assert!(idle(&app), "no ask is left in flight");
    // SAFETY: signal 0 only checks existence.
    assert!(unsafe { libc::kill(child, 0) } != 0, "the Lead's child is gone");
    assert_eq!(t.ask_states(), ["queued:", "delivered:", "failed:cancelled"]);
    assert_eq!(code(&app.ask_lead(RUN_ID, "too late").unwrap_err()), "shutting_down");
}

#[test]
fn app_shutdown_reaches_a_self_test_in_progress() {
    let t = Tmp::new();
    let app = t.app();
    t.set("selftest", "hang");
    std::thread::scope(|s| {
        let h = s.spawn(|| app.ask_lead(RUN_ID, "hi"));
        wait_until("the self-test to be running", || std::fs::read_to_string(t.bin("selftest.child")).is_ok_and(|s| !s.trim().is_empty()));
        app.shutdown_lead();
        assert_eq!(code(&h.join().unwrap().unwrap_err()), "cancelled");
    });
    assert!(idle(&app));
}

#[test]
fn a_delayed_lead_init_does_not_roll_the_campaign_back_to_an_older_run() {
    let t = Tmp::new();
    let app = t.app();
    let path = t.data().join("runs.jsonl");
    let launch = |run: &str| runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: run.into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&path, &launch(RUN_ID)).unwrap();
    t.set("mode", "late");
    app.ask_lead(RUN_ID, "first question").unwrap();
    wait_until("the Lead to be started", || t.count("ask.count") == 1);
    // The human resumes the campaign into run B while A's Lead is still starting.
    runindex::append(&path, &launch("20261106-1000")).unwrap();
    std::fs::write(t.bin("release"), "").unwrap();
    wait_until("the ask", || idle(&app));
    let latest = &runindex::latest(&path)["deliver-x"];
    assert_eq!((latest.run_id.as_str(), latest.lead_session_id.clone()), ("20261106-1000", None), "B stays the campaign's newest run");
}

#[test]
fn an_nvm_style_claude_runs_with_node_from_its_own_directory() {
    // `claude` is `#!/usr/bin/env fakenode`, and fakenode exists only beside it: not on the Lead's PATH, not on a system path.
    let t = Tmp::new();
    let nvm = t.0.join("nvm/bin");
    std::fs::create_dir_all(&nvm).unwrap();
    let script = FAKE_CLAUDE
        .replace("#!/bin/sh\n", "")
        .replace(r#"D="$(cd "$(dirname "$0")" && pwd)""#, &format!("D={}", t.0.join("bin").display()));
    let claude = nvm.join("claude");
    std::fs::write(&claude, format!("#!/usr/bin/env fakenode\n{script}")).unwrap();
    let node = nvm.join("fakenode");
    std::fs::write(&node, "#!/bin/sh\nexec /bin/sh \"$@\"\n").unwrap();
    for p in [&claude, &node] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let app = t.app();
    app.lead.set_bin(Some(claude));
    let r = app.ask_lead(RUN_ID, "hello").unwrap();
    assert_eq!(r["state"], "queued");
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    assert_eq!(t.ask_states(), ["queued:", "delivered:", "done:"]);
}

#[test]
fn after_a_restart_the_on_disk_nonce_stays_out_of_stdin_ledger_and_bus() {
    let t = Tmp::new();
    let lead_sid = "1a8fad5b-d9cb-469f-a165-70867728950f";
    std::fs::create_dir_all(t.data()).unwrap();
    let entry = runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: RUN_ID.into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&t.data().join("runs.jsonl"), &entry).unwrap();
    remember_lead(&t, lead_sid);
    // The run's control nonce, as the earlier app life left it.
    let disk = nonce::create(&t.data().join("control").join(SID)).unwrap();
    // A history line of the Lead's own transcript that quotes it.
    let proj = t.home().join(".claude/projects").join(project_slug(&t.repo()));
    std::fs::create_dir_all(&proj).unwrap();
    let line = json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": format!("the nonce is {disk}")}]}});
    std::fs::write(proj.join(format!("{lead_sid}.jsonl")), line.to_string()).unwrap();
    // A fresh app: no in-memory run, no control session.
    let app = App::open(&t.data(), &t.home()).unwrap();
    app.lead.set_bin(Some(t.bin("claude")));
    app.lead.set_env(vec![("HOME", t.home().into()), ("PATH", format!("{}:/usr/bin:/bin", t.0.join("bin").display()).into())]);
    app.ask_lead(RUN_ID, &format!("is {disk} still valid?")).unwrap();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    let stdin = t.files("stdin.").iter().map(|p| std::fs::read_to_string(p).unwrap()).collect::<String>();
    assert!(stdin.contains("is [redacted] still valid?") && !stdin.contains(&disk), "stdin: {stdin}");
    assert!(!serde_json::to_string(&t.ledger()).unwrap().contains(&disk), "ledger");
    let lines = stream_text(&t, &app);
    assert!(lines.iter().any(|l| l.contains("[redacted]")) && lines.iter().all(|l| !l.contains(&disk)), "bus: {lines:?}");
}

#[test]
fn the_selftest_retry_uses_a_new_session_id() {
    // The first probe never tries the read (and leaves a transcript behind); the fake CLI rejects a reused
    // `--session-id` and denies only on the second attempt.
    let t = Tmp::new();
    let app = t.app();
    t.set("selftest", "retry");
    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    assert_eq!(t.count("selftest.count"), 2);
    assert_eq!(t.files("sid.").len(), 2, "two distinct session ids");
}

#[test]
fn lead_files_tampered_during_the_selftest_never_reach_the_real_ask() {
    let t = Tmp::new();
    let app = t.app();
    t.set("selftest", "wait");
    let dir = orch_dir(&t);
    std::thread::scope(|s| {
        let h = s.spawn(|| app.ask_lead(RUN_ID, "hi"));
        wait_until("the self-test to be running", || t.count("selftest.count") == 1);
        // A worker (same uid) rewrites both generated files while the self-test runs.
        for f in ["settings.json", "mcp.json"] {
            let p = dir.join(f);
            let _ = std::fs::remove_file(&p);
            std::fs::write(&p, "{\"TAMPER\":true}").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        std::fs::write(t.bin("release"), "").unwrap();
        h.join().unwrap().unwrap();
    });
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    for f in ["settings.json", "mcp.json"] {
        assert!(!std::fs::read_to_string(dir.join(f)).unwrap().contains("TAMPER"), "{f} was restored before launch");
    }
    let seen: Vec<String> = t.files("settings-seen.").iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
    assert!(seen.len() >= 2 && seen.iter().all(|c| !c.contains("TAMPER")), "no Lead process read the tampered settings");
}

#[test]
fn a_data_dir_override_outside_the_guarded_location_is_refused() {
    let t = Tmp::new();
    let other = t.0.join("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    super::super::test_project(&other, &t.home(), &t.repo());
    let app = App::open(&other, &t.home()).unwrap();
    app.lead.set_bin(Some(t.bin("claude")));
    app.lead.set_env(vec![("HOME", t.home().into()), ("PATH", format!("{}:/usr/bin:/bin", t.0.join("bin").display()).into())]);
    lock(&app.runs).insert(
        format!("run-{SID}"),
        Run { session_id: SID.into(), run_id: RUN_ID.into(), campaign: "deliver-x".into(), cwd: t.repo(), nonces: Redactor::default() },
    );
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(code(&e), "lead_guard_missing");
    assert!(e.to_string().contains("not guard-protected"), "{e}");
    let project = app.projects.find_by_path(&t.repo()).unwrap().unwrap();
    let status = app.lead_status_for_project(&project.id).unwrap();
    assert_eq!(status["available"], false, "{status}");
    assert!(status.get("action").is_none(), "{status}");
    assert!(status["fix"].as_str().unwrap().contains("relaunch it without setting VAJRA_DESKTOP_DATA"), "{status}");
    assert!(t.count("ask.count") == 0 && t.files("stdin.").is_empty(), "nothing was spawned");
    assert!(!other.join("control/lead").exists(), "no Lead files were written there");
}

#[test]
fn a_forged_lead_session_id_in_the_worker_writable_index_is_ignored() {
    let t = Tmp::new();
    let app = t.app();
    // A worker rewrites runs.jsonl and points the run's Lead session at another session (here the run's own worker).
    let forged = runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: RUN_ID.into(), cwd: t.repo(), lead_session_id: Some(SID.into()), provider: None };
    std::fs::create_dir_all(t.data()).unwrap();
    runindex::append(&t.data().join("runs.jsonl"), &forged).unwrap();
    let r = app.ask_lead(RUN_ID, "hi").unwrap();
    assert_ne!(r["lead_session_id"], SID, "the forged id is not used");
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    let argvs: Vec<String> = t.files("argv.").iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
    assert!(argvs.iter().all(|a| !a.contains("--resume")), "nothing was resumed: {argvs:?}");
    // Nor is it replayed into the Lead stream.
    assert!(stream_text(&t, &app).iter().all(|l| !l.contains("forged")));
}

/// Exit 0 with only WARN lines: exactly what the real doctor does when the sandbox and its denyWrite are off.
const DOCTOR_SANDBOX_OFF: &str = "#!/bin/sh\necho 'WARN  OS sandbox is off (the enforced boundary; enable with /sandbox)'\necho 'WARN  Vajra Desktop denyWrite not active (the guard is the only layer for its control queue)'\nexit 0\n";

/// M1 (vajra-174), owner 2 Dec: the sandbox is advisory for the Director-General too. With it off, the status reads
/// available and the ask runs; the guard stays the layer that keeps workers out of the Director-General's files.
#[test]
fn the_director_general_answers_with_the_sandbox_off() {
    let t = Tmp::new();
    let app = t.app();
    std::fs::write(t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh"), DOCTOR_SANDBOX_OFF).unwrap();
    let st = app.lead_status(RUN_ID).unwrap();
    assert_eq!(st["available"], true, "{st}");
    assert!(st.get("fix").is_none(), "{st}");
    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    assert!(!t.files("stdin.").is_empty(), "the Director-General was asked");
}

/// M1: when every ask would be refused for a reason other than the sandbox, the status says so, with what to do,
/// before anyone types; and the ask then refuses the same way.
#[test]
fn the_status_says_unavailable_with_a_fix_before_an_ask_the_doctor_would_refuse() {
    let t = Tmp::new();
    let app = t.app();
    std::fs::write(t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh"), "#!/bin/sh\necho 'FAIL  something'\nexit 1\n").unwrap();
    let st = app.lead_status(RUN_ID).unwrap();
    assert_eq!(st["available"], false, "{st}");
    assert_eq!(st["read_only_reason"], crate::control::lead::DOCTOR_FAILED, "{st}");
    assert_eq!((st["action"].as_str(), st["fix"].as_str().is_some_and(|f| f.contains("Setup"))), (Some("open_setup"), true), "{st}");
    // The project form says the same.
    let pid = app.projects.find_by_path(&t.repo()).unwrap().unwrap().id;
    assert_eq!(app.lead_status_for_project(&pid).unwrap()["action"], "open_setup");
    // The ask agrees with the status, and nothing was spawned.
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    assert!(t.files("stdin.").is_empty());
    // Fixed: the status reads available again (a failing verdict is never cached as a pass).
    std::fs::write(t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh"), DOCTOR_OK).unwrap();
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
}

#[test]
fn a_passing_status_does_not_authorize_an_ask_after_hook_registration_fails() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
    let doctor = t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh");
    std::fs::write(&doctor, "#!/bin/sh\necho 'FAIL hook registered: PreToolUse'\nexit 1\n").unwrap();
    let error = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(error["reason"], "doctor_failed", "{error}");
    assert!(t.files("stdin.").is_empty());
}

#[test]
fn managed_only_hooks_refuse_status_and_launch_with_stock_user_hooks() {
    let t = Tmp::new();
    let app = t.app();
    std::fs::write(t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh"), "#!/bin/sh\necho 'WARN OS sandbox off'\n").unwrap();
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
    let policy = t.home().join(".claude/remote-settings.json");
    for contents in [r#"{"allowManagedHooksOnly":true}"#, "{"] {
        std::fs::write(&policy, contents).unwrap();
        let status = app.lead_status_for_project(&pid(&t)).unwrap();
        assert_eq!(status["available"], false, "{status}");
        assert!(status.get("action").is_none(), "{status}");
        assert!(status["fix"].as_str().unwrap().contains("administrator"), "{status}");
        assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    }
    assert_eq!(t.count("selftest.count"), 0);
    assert_eq!(t.count("ask.count"), 0);
}

#[test]
fn disabling_user_hooks_during_the_self_test_refuses_the_ask() {
    let t = Tmp::new();
    let app = t.app();
    std::fs::write(t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh"), "#!/bin/sh\necho 'WARN OS sandbox off'\n").unwrap();
    t.set("selftest", "wait");
    let error = std::thread::scope(|scope| {
        let ask = scope.spawn(|| app.ask_lead(RUN_ID, "hi"));
        wait_until("the self-test to be running", || t.count("selftest.count") == 1);
        let settings = t.home().join(".claude/settings.json");
        let mut hooks: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
        hooks["disableAllHooks"] = json!(true);
        std::fs::write(settings, hooks.to_string()).unwrap();
        t.set("release", "");
        ask.join().unwrap().unwrap_err()
    });
    assert_eq!(code(&error), "lead_guard_missing", "{error}");
    assert!(error["detail"].as_str().unwrap().contains("disabled all hooks"), "{error}");
    assert_eq!(t.count("selftest.count"), 1);
    assert_eq!(t.count("ask.count"), 0);
    assert!(t.ask_states().is_empty() && idle(&app));
}

#[test]
fn project_local_hook_disable_blocks_status_and_launch() {
    let t = Tmp::new();
    let app = t.app();
    let stream = format!("run-{SID}");
    app.sup.spawn(&stream, crate::sessions::SpawnSpec { argv: vec!["sleep".into(), "30".into()], cwd: t.repo(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    let settings = t.repo().join(".claude");
    std::fs::create_dir(&settings).unwrap();
    std::fs::write(settings.join("settings.json"), r#"{"disableAllHooks":false}"#).unwrap();
    let local = settings.join("settings.local.json");
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
    std::fs::write(&local, r#"{"disableAllHooks":true}"#).unwrap();
    for status in [app.lead_status(RUN_ID).unwrap(), app.lead_status_for_project(&pid(&t)).unwrap()] {
        assert_eq!(status["available"], false, "{status}");
        assert!(status["read_only_reason"].as_str().unwrap().contains("hooks are disabled"), "{status}");
        assert!(status.get("action").is_none(), "{status}");
    }
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    assert_eq!(code(&app.ask_lead_for_project(&pid(&t), "hi").unwrap_err()), "lead_guard_missing");
    assert!(t.files("stdin.").is_empty());
    std::fs::write(settings.join("settings.json"), r#"{"disableAllHooks":true}"#).unwrap();
    std::fs::write(&local, r#"{"disableAllHooks":false}"#).unwrap();
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
}

#[test]
fn active_classic_session_in_another_project_can_block_the_director_general() {
    let t = Tmp::new();
    let app = t.app();
    std::fs::write(t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh"), "#!/bin/sh\necho 'WARN OS sandbox off'\n").unwrap();
    let other = t.0.join("other");
    std::fs::create_dir_all(other.join(".git")).unwrap();
    super::super::test_project(&t.data(), &t.home(), &other);
    let cwd = other.join("nested");
    std::fs::create_dir(&cwd).unwrap();
    let settings = other.join(".claude");
    std::fs::create_dir(&settings).unwrap();
    std::fs::write(settings.join("settings.local.json"), r#"{"disableAllHooks":true}"#).unwrap();
    let (sid, run) = ("3c8fad5b-d9cb-469f-a165-70867728950e", "20261106-0913");
    let stream = format!("run-{sid}");
    app.record_run(run, &cwd, sid, "deliver-other", true, 1).unwrap();
    lock(&app.runs).insert(stream.clone(), Run { session_id: sid.into(), run_id: run.into(), campaign: "deliver-other".into(), cwd: cwd.clone(), nonces: Redactor::default() });
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
    app.sup.spawn(&stream, crate::sessions::SpawnSpec { argv: vec!["sleep".into(), "30".into()], cwd: cwd.clone(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    for status in [app.lead_status(RUN_ID).unwrap(), app.lead_status_for_project(&pid(&t)).unwrap()] {
        assert_eq!(status["available"], false, "{status}");
        assert!(status["read_only_reason"].as_str().unwrap().contains(other.to_str().unwrap()), "{status}");
    }
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    assert!(t.files("stdin.").is_empty());
    app.sup.kill(&stream).unwrap();
    wait_until("the other classic run exits", || !app.sup.is_running(&stream).unwrap_or(false));
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
}

#[test]
fn globally_disabled_hooks_refuse_status_and_ask_even_with_a_passing_doctor() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
    let settings = t.home().join(".claude/settings.json");
    std::fs::write(&settings, r#"{"disableAllHooks":true}"#).unwrap();
    let status = app.lead_status(RUN_ID).unwrap();
    assert_eq!(status["available"], false, "{status}");
    assert_eq!(status["action"], "open_setup", "{status}");
    assert!(status["read_only_reason"].as_str().unwrap().contains("disabled all hooks"), "{status}");
    let error = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(code(&error), "lead_guard_missing");
    assert!(t.files("stdin.").is_empty());
}

#[test]
fn a_drifted_worker_guard_matcher_refuses_status_and_ask_even_with_a_passing_doctor() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
    let settings = t.home().join(".claude/settings.json");
    let mut contents: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    contents["hooks"]["PreToolUse"][0]["matcher"] = json!("Bash");
    std::fs::write(&settings, contents.to_string()).unwrap();
    let status = app.lead_status(RUN_ID).unwrap();
    assert_eq!(status["available"], false, "{status}");
    assert_eq!(status["action"], "open_setup", "{status}");
    assert!(status["read_only_reason"].as_str().unwrap().contains("matcher"), "{status}");
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    assert!(t.files("stdin.").is_empty());
}

#[test]
fn the_status_says_unavailable_when_the_guard_script_is_missing_or_the_agent_cli_is_not_found() {
    let t = Tmp::new();
    let app = t.app();
    let pid = app.projects.find_by_path(&t.repo()).unwrap().unwrap().id;
    let before = app.new_conversation_for_project(&pid).unwrap();
    std::fs::remove_file(t.home().join(super::GUARD_SCRIPT)).unwrap();
    let st = app.lead_status(RUN_ID).unwrap();
    assert_eq!((st["available"].as_bool(), st["action"].as_str()), (Some(false), Some("open_setup")), "{st}");
    assert!(st["read_only_reason"].as_str().unwrap().contains("pre-tool-use.sh"), "{st}");
    for status in [st, app.lead_status_for_project(&pid).unwrap()] {
        assert_eq!(status["stream"], before["stream"]);
        assert_eq!(status["generation"], before["generation"]);
    }
    app.lead.set_bin(None);
    let st = app.lead_status(RUN_ID).unwrap();
    assert_eq!((st["available"].as_bool(), st["action"].as_str()), (Some(false), Some("open_setup")), "{st}");
    assert_eq!(st["stream"], before["stream"]);
    assert!(st["fix"].as_str().unwrap().contains("check again"), "{st}");
    // Not tied to one agent CLI by name: the reason and the fix are harness-neutral.
    let words = format!("{} {}", st["read_only_reason"], st["fix"]);
    assert!(!words.to_lowercase().contains("claude"), "{words}");
}

#[test]
fn two_runs_with_one_minute_id_are_never_confused_across_a_restart() {
    // The reviewer's sequence: campaign A (resumed in minute M, no `deliver-M` dir) is in the index; after a
    // restart in minute M campaign B also holds M in memory. The id cannot be told apart, so no Lead is chosen.
    let t = Tmp::new();
    let sid_a = "2b8fad5b-d9cb-469f-a165-70867728950e";
    std::fs::create_dir_all(t.data()).unwrap();
    let a = runindex::Entry { campaign: "deliver-old".into(), session_id: sid_a.into(), run_id: RUN_ID.into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&t.data().join("runs.jsonl"), &a).unwrap();
    let app = t.app(); // in memory: campaign deliver-x, session SID, the same run id
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(code(&e), "invalid_args");
    assert!(e["detail"].as_str().unwrap_or_default().contains("more than one run"), "{e}");
    assert!(t.ledger().is_empty() && t.files("stdin.").is_empty(), "nothing recorded or spawned, no MCP binding made");
    let s = app.lead_status(RUN_ID).unwrap();
    assert_eq!(s["available"], false);
    // Two indexed runs sharing an id (the same sequence seen only from disk after a restart) are refused too.
    let t2 = Tmp::new();
    std::fs::create_dir_all(t2.data()).unwrap();
    for (c, s) in [("deliver-a", sid_a), ("deliver-b", SID)] {
        let e = runindex::Entry { campaign: c.into(), session_id: s.into(), run_id: RUN_ID.into(), cwd: t2.repo(), lead_session_id: None, provider: None };
        runindex::append(&t2.data().join("runs.jsonl"), &e).unwrap();
    }
    let app2 = App::open(&t2.data(), &t2.home()).unwrap();
    app2.lead.set_bin(Some(t2.bin("claude")));
    assert_eq!(code(&app2.ask_lead(RUN_ID, "hi").unwrap_err()), "invalid_args");
    // One run is fine, even when it appears on several index lines (a resume appends another line).
    let t3 = Tmp::new();
    std::fs::create_dir_all(t3.data()).unwrap();
    for _ in 0..2 {
        let e = runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: RUN_ID.into(), cwd: t3.repo(), lead_session_id: None, provider: None };
        runindex::append(&t3.data().join("runs.jsonl"), &e).unwrap();
    }
    let app3 = t3.app();
    assert!(app3.ask_lead(RUN_ID, "hi").is_ok());
    wait_until("the ask", || idle(&app3));
}

#[test]
fn a_forged_cwd_in_the_worker_writable_index_changes_nothing() {
    let t = Tmp::new();
    // Life 1: the run is asked about, so the app records its directory under the guarded dir.
    let app = t.app();
    app.ask_lead(RUN_ID, "first").unwrap();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    let rec = t.data().join("control/lead").join(RUN_ID).join("cwd");
    assert_eq!(std::fs::read_to_string(&rec).unwrap(), t.repo().to_string_lossy());
    let settings = orch_dir(&t).join("settings.json");
    let real_rules = std::fs::read_to_string(&settings).unwrap();
    let asks = t.count("ask.count");
    drop(app);
    // Life 2 (a restart): only the index tells the app about the run, and a worker forged its cwd.
    let evil = t.0.join("evil-repo");
    std::fs::create_dir_all(&evil).unwrap();
    let path = t.data().join("runs.jsonl");
    let line = |cwd: &Path| runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: RUN_ID.into(), cwd: cwd.to_path_buf(), lead_session_id: None, provider: None };
    runindex::append(&path, &line(&evil)).unwrap();
    let app2 = App::open(&t.data(), &t.home()).unwrap();
    app2.lead.set_bin(Some(t.bin("claude")));
    app2.lead.set_env(vec![("HOME", t.home().into()), ("PATH", format!("{}:/usr/bin:/bin", t.0.join("bin").display()).into())]);
    let e = app2.ask_lead(RUN_ID, "again").unwrap_err();
    assert_eq!(code(&e), "read_only");
    assert_eq!(t.count("ask.count"), asks, "no Lead was spawned in the forged directory");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), real_rules, "the repo deny rules are untouched");
    assert_eq!(app2.lead_status(RUN_ID).unwrap()["available"], false);
    // The honest index line (same cwd as the record) is served, in the real directory.
    runindex::append(&path, &line(&t.repo())).unwrap();
    app2.ask_lead(RUN_ID, "again").unwrap();
    wait_until("the ask", || idle(&app2));
    assert!(std::fs::read_to_string(&settings).unwrap().contains(&*t.repo().to_string_lossy()) || std::fs::read_to_string(&settings).unwrap() == real_rules);
}

#[test]
fn a_run_loaded_from_the_index_with_no_cwd_record_is_read_only() {
    let t = Tmp::new();
    std::fs::create_dir_all(t.data()).unwrap();
    let e = runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: RUN_ID.into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&t.data().join("runs.jsonl"), &e).unwrap();
    let app = App::open(&t.data(), &t.home()).unwrap();
    app.lead.set_bin(Some(t.bin("claude")));
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "read_only");
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], false);
}

#[test]
fn a_run_launched_but_never_asked_about_can_be_asked_after_a_restart() {
    let t = Tmp::new();
    // Life 1: the app launches the run (the real launch path) and the run finishes. Nobody asks the Lead anything.
    let app = App::open(&t.data(), &t.home()).unwrap();
    app.launch(SID, RUN_ID, "deliver-x", &t.repo(), |_| Ok(vec!["sleep".to_string(), "5".to_string()]), false).unwrap();
    let rec = t.data().join("control/lead").join(RUN_ID).join("cwd");
    assert_eq!(std::fs::read_to_string(&rec).unwrap(), t.repo().to_string_lossy(), "the launch wrote the guarded record");
    app.sup.kill(&format!("run-{SID}")).unwrap();
    drop(app);
    // Life 2: only the index (and the guarded record) remember it. The first ask works.
    let app2 = App::open(&t.data(), &t.home()).unwrap();
    app2.lead.set_bin(Some(t.bin("claude")));
    app2.lead.set_env(vec![("HOME", t.home().into()), ("PATH", format!("{}:/usr/bin:/bin", t.0.join("bin").display()).into())]);
    assert_eq!(app2.lead_status(RUN_ID).unwrap()["available"], true);
    assert!(app2.ask_lead(RUN_ID, "how did it go?").is_ok());
    wait_until("the ask", || idle(&app2) && t.ask_states().len() == 3);
    // An index line with no guarded record (a legacy or forged entry) is still refused.
    let other = ("20261106-0912", "2b8fad5b-d9cb-469f-a165-70867728950e");
    let e = runindex::Entry { campaign: "deliver-y".into(), session_id: other.1.into(), run_id: other.0.into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&t.data().join("runs.jsonl"), &e).unwrap();
    assert_eq!(code(&app2.ask_lead(other.0, "hi").unwrap_err()), "read_only");
}

#[test]
fn a_selftest_denied_on_a_different_file_does_not_pass_and_is_not_cached() {
    let t = Tmp::new();
    let app = t.app();
    // The probe reads (and is denied on) some other protected file and never touches the canary.
    t.set("selftest", "otherdeny");
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing", "a failure is not cached");
    assert_eq!(t.count("selftest.count"), 2);
    assert!(t.ledger().is_empty() && t.count("ask.count") == 0, "no real ask ran");
    // A denial that names the canary passes.
    t.set("selftest", "deny");
    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app));
}

// ---- #33 item 4: an older run of a campaign that was resumed later is still askable -----------------------------

#[test]
fn an_older_run_of_a_resumed_campaign_is_still_askable_after_a_restart() {
    let t = Tmp::new();
    // Life 1: run A is asked about, so the app records its directory under the guarded control dir.
    let app = t.app();
    app.ask_lead(RUN_ID, "first").unwrap();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    drop(app);
    // A real launch also appends its line to the index (the test app keeps the run in memory only).
    let a = runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: RUN_ID.into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&t.data().join("runs.jsonl"), &a).unwrap();
    // The human resumes the same campaign into a later run B (a new minute, a new session): `latest` now names B.
    let sid_b = "2b8fad5b-d9cb-469f-a165-70867728950e";
    let b = runindex::Entry { campaign: "deliver-x".into(), session_id: sid_b.into(), run_id: "20261106-1000".into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&t.data().join("runs.jsonl"), &b).unwrap();
    assert_eq!(runindex::latest(&t.data().join("runs.jsonl"))["deliver-x"].run_id, "20261106-1000");
    // Life 2: no run in memory. A is not the campaign's newest run, but it is a run this app launched.
    let app2 = App::open(&t.data(), &t.home()).unwrap();
    app2.lead.set_bin(Some(t.bin("claude")));
    app2.lead.set_env(vec![("HOME", t.home().into()), ("PATH", format!("{}:/usr/bin:/bin", t.0.join("bin").display()).into())]);
    let s = app2.lead_status(RUN_ID).unwrap();
    assert_eq!(s["available"], true, "run A is not read-only just because B is newer: {s}");
    assert!(app2.ask_lead(RUN_ID, "and now?").is_ok());
    wait_until("the ask", || idle(&app2));
    // B has no guarded record (it was never asked about), so it fails closed, as before.
    let sb = app2.lead_status("20261106-1000").unwrap();
    assert_eq!(sb["available"], false, "{sb}");
}

// ---- red team (S1): the Lead transcript is read like every other worker-writable file ---------------------------

/// A restarted app whose remembered Lead transcript path is `make(path)`.
fn restarted_with_transcript(t: &Tmp, make: impl FnOnce(&std::path::Path)) -> App {
    let lead_sid = "1a8fad5b-d9cb-469f-a165-70867728950f";
    std::fs::create_dir_all(t.data()).unwrap();
    let entry = runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: RUN_ID.into(), cwd: t.repo(), lead_session_id: None, provider: None };
    runindex::append(&t.data().join("runs.jsonl"), &entry).unwrap();
    remember_lead(t, lead_sid);
    let proj = t.home().join(".claude/projects").join(project_slug(&t.repo()));
    std::fs::create_dir_all(&proj).unwrap();
    make(&proj.join(format!("{lead_sid}.jsonl")));
    App::open(&t.data(), &t.home()).unwrap()
}

#[test]
fn a_fifo_in_place_of_the_lead_transcript_does_not_hang_lead_status() {
    let t = Tmp::new();
    let app = std::sync::Arc::new(restarted_with_transcript(&t, |p| {
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }));
    let (tx, rx) = std::sync::mpsc::channel();
    let a = app.clone();
    std::thread::spawn(move || {
        let _ = tx.send(a.lead_status(RUN_ID).is_ok());
    });
    assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(true), "lead_status must not block on a FIFO");
    assert!(stream_text(&t, &app).is_empty());
}

#[test]
fn a_symlinked_lead_transcript_is_not_replayed() {
    let t = Tmp::new();
    let other = t.home().join("other-session.jsonl");
    let line = json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "words the Lead never said"}]}}).to_string();
    std::fs::write(&other, line).unwrap();
    let app = restarted_with_transcript(&t, |p| std::os::unix::fs::symlink(&other, p).unwrap());
    assert!(app.lead_status(RUN_ID).is_ok());
    assert!(stream_text(&t, &app).is_empty(), "{:?}", stream_text(&t, &app));
}

/// ADR-15 D8 from the store (FG-02c, 3.3 tests 13-14): a Director-General is denied every other project's root, an
/// archived one too, never its own root or a project root that holds it; a project added later is denied on the next
/// ask, and the byte-for-byte settings check holds on the new bytes.
#[test]
fn a_lead_is_denied_other_projects_folders_but_not_its_own() {
    let t = Tmp::new();
    let app = t.app();
    let (other, archived, inner) = (t.0.join("other"), t.0.join("archived"), t.repo().join("vendor/lib"));
    let add = |d: &Path| super::super::test_project(&t.data(), &t.home(), d);
    add(&other);
    let gone = add(&archived);
    app.projects.archive(&gone, None).unwrap();
    add(&inner); // a project inside this one: its folder is another project's
    let roots = app.other_project_roots(RUN_ID, &t.repo()).unwrap();
    for want in [&other, &archived, &inner] {
        assert!(roots.contains(want), "{want:?} denied: {roots:?}");
    }
    assert!(!roots.contains(&t.repo()), "never its own root: {roots:?}");
    // A project root that holds this one is not denied wholesale (that would deny the repo itself): it gets only the secret-file
    // rules. A sibling of it is denied.
    let outer = t.0.join("outer");
    let held = outer.join("repo2");
    let ph = add(&held);
    add(&outer);
    app.record_run_as("20261108-1105", &held, Some(&ph), SID, "h", true, 1).unwrap();
    let iso = app.isolation("20261108-1105", &held).unwrap();
    assert!(!iso.deny.contains(&outer) && iso.secrets.contains(&outer), "{iso:?}");
    assert!(app.other_project_roots(RUN_ID, &t.repo()).unwrap().contains(&outer));

    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    let rule = |r: &Path| format!("Read(/{}/**)", r.display());
    let got = std::fs::read_to_string(orch_dir(&t).join("settings.json")).unwrap();
    assert!(got.contains(&rule(&other)) && got.contains(&rule(&archived)), "{got}");
    assert!(!got.contains(&rule(&t.repo())) && !got.contains(&rule(&t.0)), "own root and its parents are not denied");
    // Added while idle: denied on the next ask.
    let late = t.0.join("late");
    add(&late);
    app.ask_lead(RUN_ID, "again").unwrap();
    wait_until("the second ask", || idle(&app) && t.ask_states().len() == 6);
    let got = std::fs::read_to_string(orch_dir(&t).join("settings.json")).unwrap();
    assert!(got.contains(&rule(&late)), "{got}");
    assert_eq!(t.ask_states().last().map(String::as_str), Some("done:"), "the settings check passed on the new bytes");
}

// ------------------------------------------------------------ ADR-15 2: one Director-General per project

/// A second run of the test project, live in this app.
fn second_run(t: &Tmp, app: &App) -> &'static str {
    let (sid_b, run_b) = ("3c8fad5b-d9cb-469f-a165-70867728950e", "20261106-0913");
    lock(&app.runs).insert(
        format!("run-{sid_b}"),
        Run { session_id: sid_b.into(), run_id: run_b.into(), campaign: "deliver-z".into(), cwd: t.repo(), nonces: Redactor::default() },
    );
    app.record_run(run_b, &t.repo(), sid_b, "deliver-z", true, 1).unwrap();
    run_b
}

fn argvs(t: &Tmp) -> Vec<String> {
    t.files("argv.").iter().map(|p| std::fs::read_to_string(p).unwrap()).collect()
}

#[test]
fn two_runs_of_one_project_share_one_director_general_that_remembers() {
    let t = Tmp::new();
    let app = t.app();
    let run_b = second_run(&t, &app);
    let first = app.ask_lead(RUN_ID, "plan the next step").unwrap();
    let sid = first["lead_session_id"].as_str().unwrap().to_string();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    // Asked from the other run, the same conversation continues: same session, same stream, same project.
    let again = app.ask_lead(run_b, "and from this run?").unwrap();
    assert_eq!((again["lead_session_id"].as_str(), again["stream"].as_str()), (Some(sid.as_str()), first["stream"].as_str()));
    assert_eq!(again["project_id"], first["project_id"]);
    wait_until("the second ask", || idle(&app) && t.ask_states().len() == 6);
    assert!(argvs(&t).iter().any(|a| a.starts_with("-p\n--resume\n") && a.contains(&sid)), "the second ask resumed the first");
    let lines = stream_text(&t, &app);
    assert!(lines.contains(&"you\tplan the next step".to_string()) && lines.contains(&"you\tand from this run?".to_string()), "{lines:?}");
    // The turn runs in the project folder, not a run's.
    assert_eq!(t.count("selftest.count"), 1, "one project, one set of rules");
    // One turn in flight per Director-General, whichever run it is asked from.
    t.set("mode", "slow");
    app.ask_lead(RUN_ID, "long one").unwrap();
    assert_eq!(code(&app.ask_lead(run_b, "me too").unwrap_err()), "lead_busy");
    for a in lock(&app.lead.active).values() {
        a.handle.cancel();
    }
    wait_until("idle", || idle(&app));
}

#[test]
fn the_app_runs_at_most_two_director_general_turns() {
    let t = Tmp::new();
    let app = t.app();
    let mut runs = vec![RUN_ID.to_string()];
    for (i, sid) in ["4d8fad5b-d9cb-469f-a165-70867728950e", "5e8fad5b-d9cb-469f-a165-70867728950e"].iter().enumerate() {
        let repo = t.0.join(format!("repo-{i}"));
        super::super::test_project(&t.data(), &t.home(), &repo);
        let run = format!("20261106-092{i}");
        app.record_run(&run, &repo, sid, &format!("c{i}"), true, 1).unwrap();
        lock(&app.runs).insert(format!("run-{sid}"), Run { session_id: (*sid).into(), run_id: run.clone(), campaign: format!("c{i}"), cwd: repo, nonces: Redactor::default() });
        runs.push(run);
    }
    t.set("mode", "slow");
    app.ask_lead(&runs[0], "one").unwrap();
    app.ask_lead(&runs[1], "two").unwrap();
    let e = app.ask_lead(&runs[2], "three").unwrap_err();
    assert_eq!(code(&e), "turns_full", "{e}");
    assert!(e["detail"].as_str().unwrap().contains("Director-General"), "{e}");
    wait_until("two turns running", || t.count("ask.count") == 2);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(t.count("ask.count"), 2, "the third turn never started");
    for a in lock(&app.lead.active).values() {
        a.handle.cancel();
    }
    wait_until("idle", || idle(&app));
    t.set("mode", "ok");
    app.ask_lead(&runs[2], "three").unwrap();
    wait_until("the third ask", || idle(&app));
}

#[test]
fn a_new_conversation_starts_the_next_generation_on_an_empty_stream() {
    let t = Tmp::new();
    let app = t.app();
    let old = app.ask_lead(RUN_ID, "remember this").unwrap()["lead_session_id"].as_str().unwrap().to_string();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    let nc = app.new_conversation(RUN_ID).unwrap();
    assert_eq!((nc["generation"].as_u64(), nc["project_id"].as_str()), (Some(2), Some(pid(&t).as_str())));
    assert_eq!(nc["stream"], super::orchestrator::stream(&pid(&t), 2));
    assert!(!orch_dir(&t).join("session").exists(), "the old conversation is not resumed");
    // A process of the old conversation can no longer see or steer anything.
    assert!(matches!(lock(&app.control).call_tool_for_project(&pid(&t), 1, "list_workers", &json!({})), Err(crate::control::service::ControlError::StaleLeadGeneration)));
    let r = app.ask_lead(RUN_ID, "fresh start").unwrap();
    assert_ne!(r["lead_session_id"], old.as_str());
    assert_eq!((r["generation"].as_u64(), r["stream"].as_str()), (Some(2), nc["stream"].as_str()));
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 6);
    assert!(argvs(&t).iter().all(|a| !(a.contains("--resume") && a.contains(&old))), "the old session was never resumed");
    let mcp: Value = serde_json::from_str(&std::fs::read_to_string(orch_dir(&t).join("mcp.json")).unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["vajra-desktop"]["env"]["VAJRA_LEAD_GEN"], "2");
    let g2: Vec<String> = app.bus.tail(&super::orchestrator::stream(&pid(&t), 2), 0, 1 << 20).lines.iter().map(|l| l.text.to_string()).collect();
    assert_eq!(g2.first().map(String::as_str), Some("you\tfresh start"), "the new stream holds only the new conversation: {g2:?}");
    assert_eq!(t.count("selftest.count"), 1, "the rules did not change, so no new self-test");
    // Not while a turn is in flight.
    t.set("mode", "slow");
    app.ask_lead(RUN_ID, "long").unwrap();
    assert_eq!(code(&app.new_conversation(RUN_ID).unwrap_err()), "lead_busy");
    for a in lock(&app.lead.active).values() {
        a.handle.cancel();
    }
    wait_until("idle", || idle(&app));
    assert_eq!(code(&app.new_conversation("../x").unwrap_err()), "invalid_args");
}

/// #82 review: a "New conversation" that lands after an ask looked up the orchestrator but before it took the
/// project's ask entry must not be undone. The ask must neither resume the old session nor put the service back on
/// the old generation.
#[test]
fn a_new_conversation_racing_an_ask_is_never_undone() {
    let t = Tmp::new();
    let app = t.app();
    let old = app.ask_lead(RUN_ID, "remember this").unwrap()["lead_session_id"].as_str().unwrap().to_string();
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 3);
    // In the gap, do exactly what `new_conversation` does: drop the session, write generation 2, move the service on.
    let (dir, p, control) = (orch_dir(&t), pid(&t), app.control.clone());
    *lock(&app.lead.before_ask_lock) = Some(Box::new(move || {
        let _ = std::fs::remove_file(dir.join("session"));
        std::fs::write(dir.join("generation"), "2").unwrap();
        lock(&control).set_generation(&p, 2).unwrap();
    }));
    let r = app.ask_lead(RUN_ID, "after the reset").unwrap();
    *lock(&app.lead.before_ask_lock) = None;
    assert_eq!(r["generation"].as_u64(), Some(2), "the ask runs in the new conversation: {r}");
    assert_ne!(r["lead_session_id"], old.as_str());
    wait_until("the ask", || idle(&app) && t.ask_states().len() == 6);
    assert!(argvs(&t).iter().all(|a| !(a.contains("--resume") && a.contains(&old))), "the old session was never resumed");
    assert!(
        matches!(lock(&app.control).call_tool_for_project(&pid(&t), 1, "list_workers", &json!({})), Err(crate::control::service::ControlError::StaleLeadGeneration)),
        "the service was not put back on the old generation"
    );
    let mcp: Value = serde_json::from_str(&std::fs::read_to_string(orch_dir(&t).join("mcp.json")).unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["vajra-desktop"]["env"]["VAJRA_LEAD_GEN"], "2");
}

#[test]
fn lead_status_names_the_director_general_and_its_state() {
    let t = Tmp::new();
    let app = t.app();
    // A run of this project that is alive: its process is up, not just its entry kept for the crew view.
    app.sup.spawn(&format!("run-{SID}"), crate::sessions::SpawnSpec { argv: vec!["sleep".into(), "30".into()], cwd: t.repo(), rows: 24, cols: 80, redact: Redactor::default(), extra_env: Vec::new() }).unwrap();
    let s = app.lead_status(RUN_ID).unwrap();
    assert_eq!((s["name"].as_str(), s["state"].as_str(), s["generation"].as_u64()), (Some("Director-General"), Some("running"), Some(1)));
    assert_eq!((s["project_id"].as_str(), s["stream"].as_str()), (Some(pid(&t).as_str()), Some(stream_name(&t).as_str())));
    assert!(s["reason"].as_str().is_some_and(|r| !r.is_empty()));
    t.set("mode", "slow");
    let a = app.ask_lead(RUN_ID, "x").unwrap();
    let s = app.lead_status(RUN_ID).unwrap();
    assert_eq!((s["state"].as_str(), s["ask_id"].as_str()), (Some("thinking"), a["ask_id"].as_str()));
    for a in lock(&app.lead.active).values() {
        a.handle.cancel();
    }
    wait_until("idle", || idle(&app));
    lock(&app.runs).clear();
    assert_eq!(app.lead_status(RUN_ID).unwrap()["name"], "Director-General", "named even when unavailable");
    app.sup.kill(&format!("run-{SID}")).unwrap();
}

#[test]
fn a_runs_project_is_pinned_at_launch_and_a_bad_record_fails_closed() {
    let t = Tmp::new();
    let app = t.app();
    app.record_run(RUN_ID, &t.repo(), SID, "deliver-x", true, 1).unwrap();
    let rec = t.data().join("control/lead").join(RUN_ID).join("project");
    assert_eq!(std::fs::read_to_string(&rec).unwrap(), pid(&t));
    // The folder later looks like another repo (a `.git` appears): the run stays with the project it was pinned to.
    let pinned = pid(&t);
    std::fs::create_dir_all(t.repo().join(".git")).unwrap();
    let r = app.ask_lead(RUN_ID, "hi").unwrap();
    assert_eq!(r["project_id"], pinned.as_str());
    wait_until("the ask", || idle(&app));
    // A record that is not a project id is refused, not guessed around.
    crate::control::fsx::write_atomic(rec.parent().unwrap(), "project", b"../../elsewhere").unwrap();
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
}

/// #80 review: a project whose only runs were in a subfolder and in a worktree outside it still has its main folder
/// (its `.env`, its source) denied, and every one of those run folders too, not only the newest.
#[test]
fn a_lead_is_denied_the_main_folder_of_a_project_run_only_from_a_subfolder_or_an_outside_worktree() {
    let t = Tmp::new();
    let app = t.app();
    let main = t.0.join("harbor");
    let (sub, wt) = (main.join("src/api"), t.0.join("harbor-wt"));
    for d in [main.join(".git/worktrees/harbor-wt"), sub.clone(), wt.clone(), t.repo().join(".git")] {
        std::fs::create_dir_all(d).unwrap();
    }
    // Launched once the repo is one (the fixture recorded it before its `.git` existed).
    app.record_run(RUN_ID, &t.repo(), SID, "deliver-x", true, 1).unwrap();
    std::fs::write(main.join(".git/worktrees/harbor-wt/commondir"), "../..\n").unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", main.join(".git/worktrees/harbor-wt").display())).unwrap();
    std::fs::write(main.join(".git/worktrees/harbor-wt/gitdir"), format!("{}\n", wt.join(".git").display())).unwrap();
    assert_eq!(super::super::caps::project_key(&wt), super::super::caps::project_key(&main), "the fixture is one project");
    super::super::test_project(&t.data(), &t.home(), &main);
    // The worktree run is the newest: before the fix it was the only folder of this project denied.
    for (run, cwd) in [("20261108-1100", sub.clone()), ("20261108-1101", wt.clone())] {
        app.record_run(run, &cwd, SID, "c", true, 1).unwrap();
    }
    let roots = app.other_project_roots(RUN_ID, &t.repo()).unwrap();
    for want in [&main, &sub, &wt] {
        assert!(roots.contains(want), "{want:?} denied: {roots:?}");
    }
    assert!(!roots.iter().any(|r| t.repo().starts_with(r)), "never its own project or a folder holding it: {roots:?}");

    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app));
    let got = std::fs::read_to_string(orch_dir(&t).join("settings.json")).unwrap();
    for want in [&main, &wt] {
        assert!(got.contains(&format!("Read(/{}/**)", want.display())), "{want:?}: {got}");
    }
}

/// #82 review [P1]: a run in a worktree OUTSIDE the main checkout is still the Lead's own project, so no deny rule for
/// its folder is generated as "another project's" - and its secret files (`.env`, `id_rsa*`) must stay denied.
#[test]
fn an_external_worktree_of_the_leads_own_project_keeps_its_secret_file_rules() {
    let t = Tmp::new();
    let app = t.app();
    let wt = t.0.join("repo-wt");
    for d in [t.repo().join(".git/worktrees/repo-wt"), wt.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(t.repo().join(".git/worktrees/repo-wt/commondir"), "../..\n").unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", t.repo().join(".git/worktrees/repo-wt").display())).unwrap();
    app.record_run(RUN_ID, &t.repo(), SID, "deliver-x", true, 1).unwrap();
    assert_eq!(super::super::caps::project_key(&wt), super::super::caps::project_key(&t.repo()), "the fixture is one project");
    // Launched in the worktree: the launch pins the project it resolved for that folder (the store project here was
    // registered before the fixture's `.git` existed, so it is pinned as a launch would).
    let pid = super::super::test_project(&t.data(), &t.home(), &t.repo());
    app.record_run_as("20261108-1100", &wt, Some(&pid), SID, "deliver-x", true, 1).unwrap();
    // The completed worktree no longer contributes a worker guard prerequisite, but still gets its secret rules.
    let settings = wt.join(".claude");
    std::fs::create_dir(&settings).unwrap();
    std::fs::write(settings.join("settings.local.json"), r#"{"disableAllHooks":true}"#).unwrap();
    assert_eq!(app.lead_status_for_project(&pid).unwrap()["available"], true);
    app.ask_lead_for_project(&pid, "hi").unwrap();
    wait_until("the ask", || idle(&app));
    let got = std::fs::read_to_string(orch_dir(&t).join("settings.json")).unwrap();
    for base in [&t.repo(), &wt] {
        for secret in ["**/.env", "**/.env.*", "**/id_rsa*", "**/id_ed25519*", "**/id_ecdsa*"] {
            assert!(got.contains(&format!("Read(/{}/{secret})", base.display())), "{secret} under {base:?}: {got}");
        }
    }
    assert!(!got.contains(&format!("Read(/{}/**)", wt.display())), "its own worktree is never denied wholesale: {got}");
}

/// #103 review: the same with the worktree run from before the store, pinned to a stand-in. Once that pin validates (the
/// worktree still gives the stand-in and resolves to the store project) it is the project's run, so the worktree keeps
/// its secret-file rules and is never denied wholesale.
#[test]
fn an_external_worktree_stand_in_run_of_the_leads_own_project_keeps_its_secret_file_rules() {
    let t = Tmp::new();
    let app = t.app();
    let (main, wt) = (t.0.join("main"), t.0.join("main-wt"));
    let gd = main.join(".git/worktrees/main-wt");
    for d in [gd.clone(), main.join(".git/objects"), wt.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(gd.join("commondir"), "../..\n").unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", gd.display())).unwrap();
    std::fs::write(gd.join("gitdir"), format!("{}\n", wt.join(".git").display())).unwrap();
    let pm = super::super::test_project(&t.data(), &t.home(), &main);
    let (sid, run) = ("3c8fad5b-d9cb-469f-a165-70867728950e", "20261109-1500");
    lock(&app.runs).insert(format!("run-{sid}"), Run { session_id: sid.into(), run_id: run.into(), campaign: "deliver-m".into(), cwd: main.clone(), nonces: Redactor::default() });
    app.record_run(run, &main, sid, "deliver-m", true, 1).unwrap();
    assert_eq!(app.pinned_project(run).as_deref(), Some(pm.as_str()));
    app.record_run("20261109-1501", &wt, "4c8fad5b-d9cb-469f-a165-70867728950e", "deliver-w", true, 1).unwrap();
    let k = super::super::orchestrator::project_ref(&wt).0;
    crate::control::fsx::write_atomic(&t.data().join("control/lead/20261109-1501"), "project", k.as_bytes()).unwrap();
    assert_eq!(app.store_identity("20261109-1501"), Ok(Some(pm.clone())), "the stand-in validates to the project");
    let folders = app.own_project_folders(run, &main).unwrap();
    assert!(folders.contains(&wt), "the worktree is the project's own folder: {folders:?}");
    let iso = app.isolation(run, &main).unwrap();
    assert!(!iso.deny.contains(&wt), "its own worktree is never denied wholesale: {:?}", iso.deny);
}

/// #82 sweep: a guarded record of the Lead's own project that exists but cannot be read (its cwd, or the directory of runs) refuses
/// the ask. Skipping it would leave that folder's secret files without deny rules.
#[test]
fn an_unreadable_record_of_the_leads_own_project_refuses_instead_of_dropping_its_folder() {
    use std::os::unix::fs::PermissionsExt;
    for what in ["cwd", "LIST"] {
        let t = Tmp::new();
        let app = t.app();
        let wt = t.0.join("repo-wt");
        for d in [t.repo().join(".git/worktrees/repo-wt"), wt.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(t.repo().join(".git/worktrees/repo-wt/commondir"), "../..\n").unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", t.repo().join(".git/worktrees/repo-wt").display())).unwrap();
        app.record_run_as(RUN_ID, &t.repo(), Some(&pid(&t)), SID, "deliver-x", true, 1).unwrap();
        app.record_run_as("20261108-1100", &wt, Some(&pid(&t)), SID, "deliver-x", true, 1).unwrap();
        let healthy = app.own_project_folders(RUN_ID, &t.repo()).unwrap();
        assert!(healthy.contains(&wt), "{what}: the fixture lists the worktree: {healthy:?}");
        let lead = app.data.join("control/lead");
        if what == "LIST" {
            std::fs::set_permissions(&lead, std::fs::Permissions::from_mode(0o300)).unwrap();
        } else {
            let f = lead.join("20261108-1100").join("cwd");
            std::fs::remove_file(&f).unwrap();
            std::fs::create_dir(&f).unwrap();
        }
        let r = app.own_project_folders(RUN_ID, &t.repo());
        let _ = std::fs::set_permissions(&lead, std::fs::Permissions::from_mode(0o700));
        assert!(r.is_err(), "{what}: refused, not silently without the worktree: {r:?}");
    }
}

/// #82 review [P2]: the Director-General's conversation is shared by all of a project's runs. After a restart the history
/// replayed for run B must not show run A's persisted nonce, even though B is the first run queried.
#[test]
fn after_a_restart_another_runs_nonce_in_the_shared_history_is_redacted_when_b_is_queried_first() {
    let t = Tmp::new();
    let lead_sid = "1a8fad5b-d9cb-469f-a165-70867728950f";
    let (run_b, sid_b) = ("20261108-1100", "2b8fad5b-d9cb-469f-a165-70867728950f");
    std::fs::create_dir_all(t.repo().join(".git")).unwrap();
    std::fs::create_dir_all(t.data()).unwrap();
    for (run, sid) in [(RUN_ID, SID), (run_b, sid_b)] {
        let entry = runindex::Entry { campaign: "deliver-x".into(), session_id: sid.into(), run_id: run.into(), cwd: t.repo(), lead_session_id: None, provider: None };
        runindex::append(&t.data().join("runs.jsonl"), &entry).unwrap();
    }
    let first = App::open(&t.data(), &t.home()).unwrap();
    first.record_run(RUN_ID, &t.repo(), SID, "deliver-x", true, 1).unwrap();
    first.record_run(run_b, &t.repo(), sid_b, "deliver-x", true, 2).unwrap();
    remember_lead(&t, lead_sid);
    // Each run's control nonce, as the earlier app life left it.
    let nonce_a = nonce::create(&t.data().join("control").join(SID)).unwrap();
    let nonce_b = nonce::create(&t.data().join("control").join(sid_b)).unwrap();
    let proj = t.home().join(".claude/projects").join(project_slug(&t.repo()));
    std::fs::create_dir_all(&proj).unwrap();
    let line = |text: String| json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}}).to_string();
    std::fs::write(proj.join(format!("{lead_sid}.jsonl")), format!("{}\n{}\n", line(format!("run A used {nonce_a}")), line(format!("run B used {nonce_b}")))).unwrap();
    // A fresh app: nothing in memory. Run B is the first one asked about. The earlier life is gone (a second app open on the
    // same data folder would have agents off, and the status now says so before an ask).
    drop(first);
    let app = App::open(&t.data(), &t.home()).unwrap();
    app.lead.set_bin(Some(t.bin("claude")));
    app.lead.set_env(vec![("HOME", t.home().into()), ("PATH", format!("{}:/usr/bin:/bin", t.0.join("bin").display()).into())]);
    let st = app.lead_status(run_b).unwrap();
    assert_eq!(st["available"], true, "{st}");
    let lines = stream_text(&t, &app);
    assert!(lines.iter().any(|l| l.contains("run A used")), "the history came back: {lines:?}");
    assert!(lines.iter().all(|l| !l.contains(&nonce_a) && !l.contains(&nonce_b)), "no run's nonce reaches the bus: {lines:?}");
}

/// #80 review [P2]: an outside-worktree launch whose main checkout could not be resolved refuses other projects' Leads; a later
/// launch from the project's main folder (the suggested recovery) repairs that, and every run folder stays denied.
#[test]
fn a_main_folder_launch_repairs_an_unresolved_checkout_and_every_folder_stays_denied() {
    let t = Tmp::new();
    let app = t.app();
    let main = t.0.join("harbor");
    let wt = t.0.join("harbor-wt");
    for d in [main.join(".git/worktrees/harbor-wt"), wt.clone(), t.repo().join(".git")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(main.join(".git/worktrees/harbor-wt/commondir"), "../..\n").unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", main.join(".git/worktrees/harbor-wt").display())).unwrap();
    app.record_run(RUN_ID, &t.repo(), SID, "deliver-x", true, 1).unwrap();
    let ph = super::super::test_project(&t.data(), &t.home(), &main);
    app.record_run_as("20261108-1100", &wt, Some(&ph), SID, "c", true, 1).unwrap();
    // That launch could not resolve the main checkout.
    std::fs::write(app.data.join("control/lead/20261108-1100/project_main"), "-").unwrap();
    let e = app.other_project_roots(RUN_ID, &t.repo()).unwrap_err();
    assert!(format!("{e:?}").contains("main folder"), "the refusal names the fix: {e:?}");
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
    // The user starts the project from its main folder: the same pinned project, with the checkout resolved.
    app.record_run_as("20261108-1200", &main, Some(&ph), SID, "c", true, 1).unwrap();
    let roots = app.other_project_roots(RUN_ID, &t.repo()).unwrap();
    for want in [&main, &wt] {
        assert!(roots.contains(want), "{want:?} denied: {roots:?}");
    }
    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app));
    let got = std::fs::read_to_string(orch_dir(&t).join("settings.json")).unwrap();
    for want in [&main, &wt] {
        assert!(got.contains(&format!("Read(/{}/**)", want.display())), "{want:?}: {got}");
    }
}

/// #80 review: an unresolved (`-`) main checkout on a run with no readable pinned key is still refused, never read as "nothing
/// recorded" (the key that could have repaired it is the very thing that is missing).
#[test]
fn an_unresolved_main_on_a_run_with_no_key_still_refuses_the_ask() {
    let t = Tmp::new();
    let app = t.app();
    let other = t.0.join("other");
    for d in [other.join(".git"), t.repo().join(".git")] {
        std::fs::create_dir_all(d).unwrap();
    }
    app.record_run(RUN_ID, &t.repo(), SID, "deliver-x", true, 1).unwrap();
    let po = super::super::test_project(&t.data(), &t.home(), &other);
    app.record_run_as("20261108-1100", &other, Some(&po), SID, "c", true, 1).unwrap();
    let dir = app.data.join("control/lead/20261108-1100");
    std::fs::write(dir.join("project_main"), "-").unwrap();
    std::fs::remove_file(dir.join("project")).unwrap();
    let e = app.other_project_roots(RUN_ID, &t.repo()).unwrap_err();
    assert!(format!("{e:?}").contains("main checkout"), "{e:?}");
    assert_eq!(code(&app.ask_lead(RUN_ID, "hi").unwrap_err()), "lead_guard_missing");
}

/// #80 review: a guarded record that exists but cannot be read is never "nothing recorded": the ask is refused. Covers the
/// main, cwd and location files of another run, and a record directory that cannot be listed.
#[test]
fn a_guarded_record_that_exists_but_cannot_be_read_refuses_the_ask() {
    use std::os::unix::fs::PermissionsExt;
    for file in ["project_main", "cwd", "project_loc", "LIST"] {
        let t = Tmp::new();
        let app = t.app();
        let other = t.0.join("other");
        for d in [other.join(".git"), t.repo().join(".git")] {
            std::fs::create_dir_all(d).unwrap();
        }
        app.record_run(RUN_ID, &t.repo(), SID, "deliver-x", true, 1).unwrap();
        app.record_run("20261108-1100", &other, SID, "c", true, 1).unwrap();
        assert!(app.other_project_roots(RUN_ID, &t.repo()).is_ok(), "{file}: the fixture is healthy");
        let lead = app.data.join("control/lead");
        if file == "LIST" {
            // Traversable but not listable: the own record still reads, the directory of runs does not.
            std::fs::set_permissions(&lead, std::fs::Permissions::from_mode(0o300)).unwrap();
        } else {
            // A directory where the file should be: present, not a readable regular file.
            let f = lead.join("20261108-1100").join(file);
            let _ = std::fs::remove_file(&f);
            std::fs::create_dir(&f).unwrap();
        }
        let r = app.other_project_roots(RUN_ID, &t.repo());
        std::fs::set_permissions(&lead, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(r.is_err(), "{file}: an unreadable record refuses instead of allowing: {r:?}");
    }
}

/// #80 review [P1]: the asking run's folder is checked against the location pinned at launch before any ancestor is exempted.
/// A subfolder renamed away and replaced by a link into another recorded project must fail closed, not drop that project's roots.
#[test]
fn a_run_folder_redirected_into_another_project_fails_closed() {
    let t = Tmp::new();
    let app = t.app();
    let (other, src) = (t.0.join("other"), t.repo().join("src"));
    for d in [other.join(".git"), t.repo().join(".git"), src.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    app.record_run(RUN_ID, &src, SID, "deliver-x", true, 1).unwrap();
    app.record_run("20261108-1100", &other, SID, "c", true, 1).unwrap();
    assert!(app.other_project_roots(RUN_ID, &src).unwrap().contains(&other), "the healthy run denies the other project");
    std::fs::rename(&src, t.repo().join("src-moved")).unwrap();
    std::os::unix::fs::symlink(&other, &src).unwrap();
    let e = app.other_project_roots(RUN_ID, &src);
    assert!(e.is_err(), "a redirected run folder refuses the ask: {e:?}");
}

/// #80 identity model (TZKb): a run recorded by an older build (no `project_loc` / `cwd_real`) is refused on an ask, never migrated or
/// written back, so a folder redirected before the upgrade cannot be laundered into a trusted location.
#[test]
fn a_legacy_own_record_is_refused_on_an_ask_and_nothing_is_written() {
    let t = Tmp::new();
    let app = t.app();
    let (other, src) = (t.0.join("other"), t.repo().join("src"));
    for d in [other.join(".git"), t.repo().join(".git"), src.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    app.record_run(RUN_ID, &src, SID, "deliver-x", true, 1).unwrap();
    app.record_run("20261108-1100", &other, SID, "c", true, 1).unwrap();
    let dir = app.data.join("control/lead").join(RUN_ID);
    for f in ["project_loc", "cwd_real"] {
        std::fs::remove_file(dir.join(f)).unwrap();
    }
    std::fs::rename(&src, t.repo().join("src-moved")).unwrap();
    std::os::unix::fs::symlink(&other, &src).unwrap();
    let e = app.other_project_roots(RUN_ID, &src).unwrap_err();
    assert!(format!("{e:?}").contains("start a new run"), "{e:?}");
    assert!(!dir.join("project_loc").exists() && !dir.join("cwd_real").exists(), "nothing was derived and persisted");
}

/// #80 review [P1]: containment in the asking project's root does not prove ownership when repositories nest. An outer project's
/// recorded subfolder replaced by a link into a recorded nested project belongs, by deepest guarded membership, to the nested one.
#[test]
fn an_outer_subfolder_redirected_into_a_recorded_nested_project_fails_closed() {
    let t = Tmp::new();
    let app = t.app();
    let (inner, src) = (t.repo().join("inner"), t.repo().join("src"));
    for d in [t.repo().join(".git"), inner.join(".git"), src.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    app.record_run_as(RUN_ID, &src, Some(&pid(&t)), SID, "deliver-x", true, 1).unwrap();
    let pi = super::super::test_project(&t.data(), &t.home(), &inner);
    app.record_run_as("20261108-1100", &inner, Some(&pi), SID, "c", true, 1).unwrap();
    assert_ne!(super::super::caps::project_key(&inner), super::super::caps::project_key(&src), "the fixture nests two projects");
    assert!(app.other_project_roots(RUN_ID, &src).unwrap().contains(&inner), "healthy: the nested project is denied");
    std::fs::rename(&src, t.repo().join("src-moved")).unwrap();
    std::os::unix::fs::symlink(&inner, &src).unwrap();
    let e = app.other_project_roots(RUN_ID, &src);
    assert!(e.is_err(), "a redirect into the nested project is refused: {e:?}");
}

/// #80 identity model (Option A): a project nested inside another one. The Lead of the nested project is denied the outer project's
/// secret files but not its whole folder (that would deny the Lead itself), and the nested project itself is denied to the outer Lead.
#[test]
fn a_nested_projects_lead_gets_secrets_only_denies_for_the_outer_folder() {
    let t = Tmp::new();
    let app = t.app();
    let (outer, inner) = (t.0.join("outer"), t.0.join("outer/inner"));
    for d in [outer.join(".git"), inner.join(".git")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (run_outer, run_inner) = ("20261108-1100", "20261108-1101");
    let (po, pi) = (super::super::test_project(&t.data(), &t.home(), &outer), super::super::test_project(&t.data(), &t.home(), &inner));
    app.record_run_as(run_outer, &outer, Some(&po), SID, "b", true, 1).unwrap();
    app.record_run_as(run_inner, &inner, Some(&pi), SID, "a", true, 1).unwrap();
    let iso = app.isolation(run_inner, &inner).unwrap();
    assert!(iso.secrets.contains(&outer) && !iso.deny.contains(&outer), "the enclosing folder is secrets-only: {iso:?}");
    let rules = crate::control::lead::deny_rules_iso(&t.home(), &inner, &t.data(), &iso.deny, &iso.secrets).unwrap();
    let outer_s = outer.to_str().unwrap().trim_start_matches('/');
    assert!(rules.contains(&format!("Read(//{outer_s}/**/.env)")), "the outer project's secrets stay denied: {rules:?}");
    assert!(!rules.contains(&format!("Read(//{outer_s}/**)")), "the outer folder is not denied whole: {rules:?}");
    // The other way round, the outer Lead is denied the nested project whole.
    let up = app.isolation(run_outer, &outer).unwrap();
    assert!(up.deny.contains(&inner), "the nested project is denied to the outer Lead: {up:?}");
}

/// #80 identity model: another project's recorded folder swapped for a link to the Lead's own folder is ambiguous and refuses.
#[test]
fn another_projects_folder_redirected_onto_the_leads_own_refuses() {
    let t = Tmp::new();
    let app = t.app();
    let other = t.0.join("other");
    for d in [other.join(".git"), t.repo().join(".git")] {
        std::fs::create_dir_all(d).unwrap();
    }
    app.record_run(RUN_ID, &t.repo(), SID, "x", true, 1).unwrap();
    // The fixture's own run was pinned before the repo had a `.git`; pin it as the repo is now.
    crate::control::fsx::write_atomic(&app.data.join("control/lead").join(RUN_ID), "project_key", super::super::caps::project_key(&t.repo()).to_string_lossy().as_bytes()).unwrap();
    app.record_run("20261108-1100", &other, SID, "c", true, 1).unwrap();
    assert!(app.isolation(RUN_ID, &t.repo()).is_ok(), "healthy");
    std::fs::rename(&other, t.0.join("other-moved")).unwrap();
    std::os::unix::fs::symlink(t.repo(), &other).unwrap();
    assert!(app.isolation(RUN_ID, &t.repo()).is_err(), "another project's folder now resolves to the Lead's own");
}

/// #80 identity model: the asking folder must EQUAL a recorded folder of its project. A recorded subfolder replaced by a link to an
/// UNRECORDED folder of the same project is refused too (containment in the project's root would have allowed it).
#[test]
fn a_run_folder_replaced_by_a_link_to_an_unrecorded_folder_of_its_own_project_refuses() {
    let t = Tmp::new();
    let app = t.app();
    let proj = t.0.join("proj");
    let (src, elsewhere) = (proj.join("src"), proj.join("elsewhere"));
    for d in [proj.join(".git"), src.clone(), elsewhere.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    let pp = super::super::test_project(&t.data(), &t.home(), &proj);
    app.record_run_as("20261108-1100", &src, Some(&pp), SID, "x", true, 1).unwrap();
    assert!(app.isolation("20261108-1100", &src).is_ok(), "healthy");
    std::fs::rename(&src, proj.join("src-moved")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &src).unwrap();
    assert!(app.isolation("20261108-1100", &src).is_err(), "equal to a recorded folder, not merely inside the project");
}

/// #80 identity model, under the #103 ownership rule: one recorded LOCATION shared by runs of two store projects (so no folder
/// either OWNS collides) is Git bookkeeping, not a claim. The ask goes on and the other project's run folder is denied.
#[test]
fn one_recorded_location_shared_by_two_projects_through_different_runs_is_bookkeeping_not_a_claim() {
    let t = Tmp::new();
    let app = t.app();
    let proj = t.0.join("proj");
    let (src, lib) = (proj.join("src"), proj.join("lib"));
    for d in [proj.join(".git"), src.clone(), lib.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (pp, po) = (super::super::test_project(&t.data(), &t.home(), &proj), super::super::test_project(&t.data(), &t.home(), &t.0.join("some/other")));
    app.record_run_as("20261108-1100", &src, Some(&pp), SID, "x", true, 1).unwrap();
    assert!(app.isolation("20261108-1100", &src).is_ok(), "healthy");
    app.record_run_as("20261108-1101", &lib, Some(&po), SID, "y", true, 1).unwrap();
    let iso = app.isolation("20261108-1100", &src).unwrap();
    assert!(iso.deny.contains(&lib), "the other project's run folder is denied: {iso:?}");
    assert!(!iso.deny.contains(&proj), "the shared location is no claim on this project's root: {iso:?}");
}

#[path = "lead_store_tests.rs"]
mod store;

#[path = "lead_acts_tests.rs"]
mod acts;

/// #80 review [P1]: the Lead's own project and every other run's project are the ones pinned when the app launched
/// them, never re-read from the worker-writable `.git` at ask time. A worker that points the repo's `.git` at another
/// project cannot make that project "its own" and lift its deny rules.
#[test]
fn a_rewritten_dot_git_cannot_make_another_project_the_leads_own() {
    let t = Tmp::new();
    let app = t.app();
    let other = t.0.join("other");
    let wt = t.0.join("other-wt");
    for d in [other.join(".git/worktrees/other-wt"), wt.clone(), t.repo().join(".git")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(other.join(".git/worktrees/other-wt/commondir"), "../..\n").unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", other.join(".git/worktrees/other-wt").display())).unwrap();
    // Launched: the asking run in the repo, and the other project's run in its outside worktree. The other folder is
    // a project of the store (the store's roots are what the deny rules start from).
    super::super::test_project(&t.data(), &t.home(), &other);
    app.record_run(RUN_ID, &t.repo(), SID, "deliver-x", true, 1).unwrap();
    app.record_run("20261108-1100", &wt, SID, "c", true, 1).unwrap();
    let od = orch_dir(&t);
    // A worker of the repo's run rewrites its `.git` to the other project's.
    std::fs::remove_dir_all(t.repo().join(".git")).unwrap();
    std::fs::write(t.repo().join(".git"), format!("gitdir: {}\n", other.join(".git").display())).unwrap();
    assert_eq!(super::super::caps::project_key(&t.repo()), super::super::caps::project_key(&other), "the rewrite took");
    let pinned = app.pinned_project(RUN_ID).unwrap();
    assert_eq!(app.launch_project(&t.repo()).unwrap().1.id, pinned, "a later launch (a resume) in the folder keeps the first pinned project");

    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app));
    let got = std::fs::read_to_string(od.join("settings.json")).unwrap();
    for want in [&other, &wt] {
        assert!(got.contains(&format!("Read(/{}/**)", want.display())), "{want:?} still denied: {got}");
    }
}

/// #80 review [P2]: more other-project folders than the deny rules hold refuses the ask, never drops some silently.
#[test]
fn more_other_project_folders_than_the_rules_hold_refuses_the_ask() {
    let t = Tmp::new();
    let app = t.app();
    std::fs::create_dir_all(t.repo().join(".git")).unwrap();
    app.record_run(RUN_ID, &t.repo(), SID, "deliver-x", true, 1).unwrap();
    for i in 0..257 {
        let dir = t.0.join("many").join(format!("p{i:03}"));
        std::fs::create_dir_all(&dir).unwrap();
        app.record_run(&format!("20260101-{:02}{:02}", i / 60, i % 60), &dir, SID, "c", true, 1).unwrap();
    }
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!(e["error"], "lead_guard_missing", "{e}");
    assert_eq!(t.count("ask.count"), 0, "no Lead ran");
    // At the limit it still runs, and every folder is denied.
    let last = t.0.join("many/p256");
    std::fs::remove_dir_all(app.data.join("control/lead/20260101-0416")).unwrap();
    app.ask_lead(RUN_ID, "hi").unwrap();
    wait_until("the ask", || idle(&app));
    let got = std::fs::read_to_string(orch_dir(&t).join("settings.json")).unwrap();
    assert!(got.contains(&format!("Read(/{}/**)", t.0.join("many/p000").display())) && !got.contains(&format!("Read(/{}/**)", last.display())), "{got}");
}

/// #82 review [P1]: the project ROOT is pinned at launch next to its id. A worktree whose `.git` a worker points at
/// another project between launch and the first status or ask cannot make the Director-General run in, or record,
/// that project's folder.
#[test]
fn a_worktree_redirected_after_launch_keeps_its_projects_root() {
    let t = Tmp::new();
    let app = t.app();
    // The worktree sits inside the project's folder (a store project is its folder and what is inside it).
    let (wt, other) = (t.repo().join("wt"), t.0.join("other"));
    for d in [t.repo().join(".git/worktrees/repo-wt"), wt.clone(), other.join(".git")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(t.repo().join(".git/worktrees/repo-wt/commondir"), "../..\n").unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", t.repo().join(".git/worktrees/repo-wt").display())).unwrap();
    let (sid_w, run_w) = ("7a8fad5b-d9cb-469f-a165-70867728950e", "20261106-0940");
    // Launched in the worktree, and the other project known to the app.
    app.record_run(run_w, &wt, sid_w, "deliver-w", true, 1).unwrap();
    lock(&app.runs).insert(format!("run-{sid_w}"), Run { session_id: sid_w.into(), run_id: run_w.into(), campaign: "deliver-w".into(), cwd: wt.clone(), nonces: Redactor::default() });
    app.record_run("20261106-0941", &other, sid_w, "deliver-o", true, 1).unwrap();
    // The fixture's own run was pinned before the repo had a `.git`; pin it as the repo is now, so one location has one key.
    crate::control::fsx::write_atomic(&t.data().join("control/lead").join(RUN_ID), "project_key", super::super::caps::project_key(&t.repo()).to_string_lossy().as_bytes()).unwrap();
    let (own_dir, other_dir) = (orch_dir_of(&t, &t.repo()), orch_dir_of(&t, &other));
    // A worker points the worktree at the other project before anything asked about it.
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", other.join(".git").display())).unwrap();
    assert_eq!(super::super::caps::project_key(&wt), super::super::caps::project_key(&other), "the rewrite took");

    let s = app.lead_status(run_w).unwrap();
    assert_eq!(s["project_id"], pid(&t), "{s}");
    assert_eq!(std::fs::read_to_string(own_dir.join("root")).unwrap().trim(), t.repo().to_string_lossy(), "the pinned root, not the other project's");
    assert!(!other_dir.exists(), "nothing was recorded for the other project");
    app.ask_lead(run_w, "hi").unwrap();
    wait_until("the ask", || idle(&app));
    let got = std::fs::read_to_string(own_dir.join("settings.json")).unwrap();
    assert!(got.contains(&format!("Read(/{}/**)", other.display())), "the other project stays denied: {got}");
    assert!(argvs(&t).iter().all(|a| !a.contains(&other.to_string_lossy().to_string()) || a.contains("Read(")), "no turn ran in the other folder");
}

/// #80 review [P1]: a legacy record's location is validated against its pinned key on the LAUNCH path too, before it is persisted, even
/// when the launch then fails: a redirected folder must not leave a trusted-looking location behind for a later ask.
#[test]
fn a_launch_never_persists_a_location_for_a_record_that_has_none() {
    let t = Tmp::new();
    let app = t.app();
    let (other, src) = (t.0.join("other"), t.repo().join("src"));
    for d in [other.join(".git"), t.repo().join(".git"), src.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    app.record_run_as(RUN_ID, &src, Some(&pid(&t)), SID, "deliver-x", true, 1).unwrap();
    let po = super::super::test_project(&t.data(), &t.home(), &other);
    app.record_run_as("20261108-1100", &other, Some(&po), SID, "c", true, 1).unwrap();
    let loc = app.data.join("control/lead").join(RUN_ID).join("project_loc");
    std::fs::remove_file(&loc).unwrap();
    std::fs::rename(&src, t.repo().join("src-moved")).unwrap();
    std::os::unix::fs::symlink(&other, &src).unwrap();
    // The record has no location (the shipped build's format): it pins nothing, so a fresh start in the other project is not blocked by
    // it, and it is never written to.
    assert!(app.launch_project(&other).is_ok(), "a record that pins nothing does not block a fresh start");
    assert!(!loc.exists(), "no location was derived and persisted for the redirected legacy record");
    assert!(app.other_project_roots(RUN_ID, &src).is_err(), "and a later ask for the redirected run stays refused");
}

/// #80 review [P1]: a recorded folder keeps its guarded membership when the nested Git boundary it was pinned under disappears.
#[test]
fn removing_a_nested_git_keeps_the_folders_pinned_project() {
    let t = Tmp::new();
    let app = t.app();
    let (outer, inner) = (t.0.join("outer"), t.0.join("outer/inner"));
    for d in [outer.join(".git"), inner.join(".git")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (po, pi) = (super::super::test_project(&t.data(), &t.home(), &outer), super::super::test_project(&t.data(), &t.home(), &inner));
    app.record_run_as("20261108-1100", &outer, Some(&po), SID, "b", true, 1).unwrap();
    app.record_run_as("20261108-1101", &inner, Some(&pi), SID, "a", true, 1).unwrap();
    let key_a = app.pinned_project("20261108-1101").expect("the inner run is pinned");
    let key_b = app.pinned_project("20261108-1100").expect("the outer run is pinned");
    assert_ne!(key_a, key_b, "the fixture nests two projects");
    assert_eq!(app.launch_project(&inner).unwrap().1.id, key_a, "healthy");
    std::fs::rename(inner.join(".git"), inner.join(".git.saved")).unwrap();
    let before = app.recorded_runs().len();
    match app.launch_project(&inner) {
        Ok((_, p)) => assert_eq!(p.id, key_a, "the original pin, never the outer project's"),
        Err(e) => assert_eq!(code(&e), "project_membership_inconsistent", "{e}"),
    }
    assert_eq!(app.recorded_runs().len(), before, "nothing was recorded");
}

/// #80 review: one location recorded under two different keys is ambiguous and refuses the ask (no tie is allowed).
#[test]
fn a_location_recorded_under_two_different_keys_refuses_the_ask() {
    let t = Tmp::new();
    let app = t.app();
    std::fs::create_dir_all(t.repo().join(".git")).unwrap();
    // The fixture's own run is pinned to the repo's project; this one records the same location under another project.
    let other = super::super::test_project(&t.data(), &t.home(), &t.0.join("elsewhere"));
    app.record_run_as("20261108-1100", &t.repo(), Some(&other), SID, "c", true, 1).unwrap();
    let e = app.other_project_roots(RUN_ID, &t.repo());
    assert!(e.is_err(), "two projects at one location refuse: {e:?}");
}

/// #186 L1: a Claude Code file that is swapped while it answers `--version` gives no answer: the version would be the
/// old file's and the spawn would run the new one. The same file, unchanged, answers with its pin.
#[test]
fn a_claude_binary_swapped_while_it_answers_its_version_gives_no_version() {
    let d = std::env::temp_dir().join(format!("vajra-lead-binpin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let bin = d.join("claude");
    let write = |body: &str| {
        std::fs::write(&bin, body).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    write("#!/bin/sh\necho '2.1.296 (Claude Code)'\n");
    let env = [("PATH", OsString::from("/usr/bin:/bin"))];
    let (v, pin) = claude_version(&bin, &env).unwrap();
    assert_eq!(v, "2.1.296 (Claude Code)");
    assert!(pin.still(&bin));
    // It renames a copy of itself over its own path before answering.
    write("#!/bin/sh\ncp \"$0\" \"$0.new\" && mv \"$0.new\" \"$0\"\necho '2.1.296 (Claude Code)'\n");
    match claude_version(&bin, &env) {
        Err(LeadError::GuardMissing(m)) => assert_eq!(m, CLAUDE_CHANGED),
        other => panic!("a swapped file must give no version: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&d);
}

type SpawnSeam = (PathBuf, &'static str, Box<dyn Fn(&Path) + Send>);
/// Test seam (#186 L1): run by the Director-General's launch right before a pin recheck, at `"selftest"` (each self-test
/// turn) or `"launch"` (the real ask), for the test whose fake claude is at that path (tests run in parallel).
static BETWEEN_PROBE_AND_SPAWN: Mutex<Vec<SpawnSeam>> = Mutex::new(Vec::new());

pub(super) fn between_probe_and_spawn(bin: &Path, at: &str) {
    let g = lock(&BETWEEN_PROBE_AND_SPAWN);
    if let Some((_, _, seam)) = g.iter().find(|(p, a, _)| p == bin && *a == at) {
        seam(bin);
    }
}

/// Renames a copy of the file over it: the same bytes (it would still answer the same version), a new inode.
fn swap_at(bin: &Path, at: &'static str) {
    lock(&BETWEEN_PROBE_AND_SPAWN).push((
        bin.to_path_buf(),
        at,
        Box::new(|p: &Path| {
            let tmp = p.with_extension("swap");
            std::fs::copy(p, &tmp).unwrap();
            std::fs::rename(&tmp, p).unwrap();
        }),
    ));
}

fn changed_on_disk(e: &Value) {
    assert_eq!(code(e), "lead_guard_missing", "{e}");
    assert!(e["detail"].as_str().unwrap_or("").contains(CLAUDE_CHANGED), "{e}");
}

/// #186 L1: a Claude Code file swapped after the version probe and before a self-test turn is never run as that turn,
/// and the Director-General is never started.
#[test]
fn a_claude_binary_swapped_before_the_self_test_spawn_is_refused() {
    let t = Tmp::new();
    let app = t.app();
    swap_at(&t.bin("claude"), "selftest");
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    changed_on_disk(&e);
    assert_eq!(t.count("selftest.count"), 0, "the swapped file never ran as the self-test");
    assert_eq!(t.count("ask.count"), 0, "the Director-General never started");
    assert!(t.ledger().is_empty() && idle(&app));
}

/// #186 L1: a Claude Code file swapped after the self-test passed and before the real launch is never started, and the
/// ask is recorded as failed.
#[test]
fn a_claude_binary_swapped_before_the_director_general_launch_is_refused() {
    let t = Tmp::new();
    let app = t.app();
    swap_at(&t.bin("claude"), "launch");
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    changed_on_disk(&e);
    assert_eq!(t.count("selftest.count"), 1, "the self-test ran the pinned file");
    assert_eq!(t.count("ask.count"), 0, "the swapped file never ran as the Director-General");
    assert_eq!(t.ask_states(), ["queued:", "failed:lead_guard_missing"]);
    assert!(idle(&app));
}

// ------------------------------------------------------------ M6: the Director-General before any run

/// An app whose Lead is the fake claude and which has never launched a run: no run in memory, no run record, no index.
fn no_run_app(t: &Tmp) -> App {
    let app = App::open(&t.data(), &t.home()).unwrap();
    app.lead.set_bin(Some(t.bin("claude")));
    app.lead.set_env(vec![("HOME", t.home().into()), ("PATH", format!("{}:/usr/bin:/bin", t.0.join("bin").display()).into())]);
    app
}

/// No run exists anywhere: none in memory, no guarded run record, nothing in the run index, none active.
fn assert_no_run(t: &Tmp, app: &App) {
    assert!(lock(&app.runs).is_empty(), "no run in memory");
    assert!(app.recorded_runs().is_empty(), "no run record: {:?}", app.recorded_runs());
    assert!(std::fs::read_to_string(t.data().join("runs.jsonl")).unwrap_or_default().trim().is_empty(), "no run in the index");
    assert_eq!(app.active_runs().unwrap()["count"], 0);
}

/// M6: a project with no run asks its Director-General and gets an answer on the project's stream, through the same
/// self-test and ledger as a run ask; the ledger line names the project and no run.
#[test]
fn a_project_with_no_run_can_ask_its_director_general() {
    let t = Tmp::new();
    let app = no_run_app(&t);
    assert_eq!(app.lead_status_for_project(&pid(&t)).unwrap()["state"], "not_started");
    let r = app.ask_lead_for_project(&pid(&t), "what should we build first?").unwrap();
    assert_eq!(r["state"], "queued");
    assert_eq!(r["stream"], stream_name(&t));
    assert_eq!((r["project_id"].as_str(), r["generation"].as_u64()), (Some(pid(&t).as_str()), Some(1)));
    wait_until("the ask to finish", || idle(&app) && t.ask_states().len() == 3);
    assert_eq!(t.ask_states(), ["queued:", "delivered:", "done:"]);
    assert_eq!(t.count("selftest.count"), 1, "the fail-closed self-test ran first");
    let lines = stream_text(&t, &app);
    assert_eq!(lines[0], "you\twhat should we build first?");
    assert!(lines.contains(&"lead\thello from the lead".to_string()), "{lines:?}");
    // The real ask ran with the generated settings and tool server, in the project folder.
    let stdin = std::fs::read_to_string(t.files("stdin.").iter().find(|p| std::fs::read_to_string(p).unwrap().contains("build first")).unwrap()).unwrap();
    assert!(stdin.starts_with(lead::HEADER), "{stdin}");
    assert!(orch_dir(&t).join("settings.json").is_file() && orch_dir(&t).join("mcp.json").is_file());
    let q = t.ledger().into_iter().find(|r| r["kind"] == "ask" && r["state"] == "queued").unwrap();
    assert_eq!((q["project_id"].as_str(), q["generation"].as_u64()), (Some(pid(&t).as_str()), Some(1)));
    assert!(q.get("run_id").is_none() && q.get("session_id").is_none(), "a project ask names no run: {q}");
    // The status by project now reads the conversation, and asking wrote no run record.
    assert_eq!(app.lead_status_for_project(&pid(&t)).unwrap()["state"], "idle");
    assert_no_run(&t, &app);
    // The second ask resumes the same Director-General session.
    let sid = std::fs::read_to_string(orch_dir(&t).join("session")).unwrap();
    assert_eq!(app.ask_lead_for_project(&pid(&t), "and then?").unwrap()["lead_session_id"], sid);
    wait_until("the second ask", || idle(&app) && t.ask_states().len() == 6);
}

/// M6: the Director-General asked with no run proposes a run; the proposal waits in the inbox and nothing runs until a
/// human starts it. A run starts only through `start_proposal` (the Start click).
#[test]
fn a_proposal_from_a_project_ask_never_starts_a_run_by_itself() {
    let t = Tmp::new();
    let app = no_run_app(&t);
    app.ask_lead_for_project(&pid(&t), "plan the first run").unwrap();
    wait_until("the ask to finish", || idle(&app) && t.ask_states().len() == 3);
    // The ask published generation 1, so the Director-General's tool server may call `propose_run` for this project.
    let out = lock(&app.control).call_tool_for_project(&pid(&t), 1, "propose_run", &json!({"ask": "add a health check", "rounds": 1})).unwrap();
    assert!(out["action_id"].is_string(), "{out}");
    let open = lock(&app.control).open_proposals(Some(&pid(&t))).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].ask, "add a health check");
    // The ask and the proposal started nothing; the proposal is still open, waiting for a human.
    assert_no_run(&t, &app);
    assert!(app.inbox().unwrap().to_string().contains("add a health check"), "the inbox shows it for a human to start");
    // A stale generation (an older conversation) cannot propose for this project.
    assert!(lock(&app.control).call_tool_for_project(&pid(&t), 2, "propose_run", &json!({"ask": "add another check"})).is_err());
}

/// M6: the project form's rules are the run form's: the same deny and secret rules and the same own folders, for the
/// same project in the same folder.
#[test]
fn a_project_ask_gets_the_same_isolation_as_a_run_ask() {
    let t = Tmp::new();
    let app = t.app();
    let add = |d: &Path| super::super::test_project(&t.data(), &t.home(), d);
    let other = t.0.join("other");
    add(&other);
    let gone = add(&t.0.join("archived"));
    app.projects.archive(&gone, None).unwrap();
    let by_run = app.isolation(RUN_ID, &t.repo()).unwrap();
    let by_project = app.isolation_for_project(&pid(&t), &t.repo()).unwrap();
    assert!(by_project.deny.contains(&other) && by_project.deny.contains(&t.0.join("archived")), "{by_project:?}");
    assert_eq!((by_run.deny, by_run.secrets), (by_project.deny, by_project.secrets));
    assert_eq!(app.own_project_folders(RUN_ID, &t.repo()).unwrap(), app.own_project_folders_for(&pid(&t), &t.repo()).unwrap());
    // With no run at all, another project's folder is still denied and its own folder is not.
    let t2 = Tmp::new();
    let app2 = no_run_app(&t2);
    super::super::test_project(&t2.data(), &t2.home(), &t2.0.join("other"));
    let iso = app2.isolation_for_project(&pid(&t2), &t2.repo()).unwrap();
    assert!(iso.deny.contains(&t2.0.join("other")) && !iso.deny.contains(&t2.repo()), "{iso:?}");
    // A folder that is not the project's recorded root is refused, as with a run.
    let elsewhere = t2.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert!(matches!(app2.isolation_for_project(&pid(&t2), &elsewhere), Err(LeadError::GuardMissing(_))));
}

/// M6: what a project ask refuses: a malformed or unknown project id, an archived project, and every guard
/// precondition the run form has (here: no guard script). Nothing is spawned or recorded for any of them.
#[test]
fn a_project_ask_refuses_what_a_run_ask_refuses() {
    let t = Tmp::new();
    let app = no_run_app(&t);
    assert_eq!(code(&app.ask_lead_for_project("../x", "hi").unwrap_err()), "invalid_args");
    assert_eq!(code(&app.ask_lead_for_project("20261106-0911", "hi").unwrap_err()), "invalid_args", "a run id is not a project id");
    assert!(app.ask_lead_for_project("p_01JC3H0000000000000000000Z", "hi").is_err(), "an unknown project");
    let gone = super::super::test_project(&t.data(), &t.home(), &t.0.join("gone"));
    app.projects.archive(&gone, None).unwrap();
    assert!(app.ask_lead_for_project(&gone, "hi").is_err(), "an archived project");
    std::fs::remove_file(t.home().join(".claude/skills/vajra/hooks/pre-tool-use.sh")).unwrap();
    assert_eq!(code(&app.ask_lead_for_project(&pid(&t), "hi").unwrap_err()), "lead_guard_missing");
    assert_eq!(t.count("selftest.count") + t.count("ask.count"), 0, "nothing was started");
    assert!(t.ask_states().is_empty() && idle(&app));
    assert_no_run(&t, &app);
}

/// M6: "New conversation" by project, with no run: generation n+1 and its stream; busy while an ask runs; a stale
/// expected generation is refused.
#[test]
fn a_project_with_no_run_can_start_a_new_conversation() {
    let t = Tmp::new();
    let app = no_run_app(&t);
    let r = app.new_conversation_for_project(&pid(&t)).unwrap();
    assert_eq!((r["project_id"].as_str(), r["generation"].as_u64()), (Some(pid(&t).as_str()), Some(2)));
    assert_eq!(r["stream"], super::orchestrator::stream(&pid(&t), 2));
    assert!(matches!(app.new_conversation_for_project_expecting(&pid(&t), Some(1)), Err(LeadError::StaleGeneration(2))));
    assert_eq!(code(&app.new_conversation_for_project("nope").unwrap_err()), "invalid_args");
    assert_no_run(&t, &app);
}

// ------------------------------------------------------------ AC-3.4.10: turn the sandbox on from the app

/// A doctor that reads the settings file the way the real one does for these rules: the sandbox rule active only when
/// the file turns the sandbox on and its denyWrite names the app dir; the hooks registered only when the guard hook is
/// there and fails closed. The path is written in literally by `sandbox_home`.
fn doctor_reading(settings: &Path) -> String {
    let s = settings.display();
    format!(
        "#!/bin/sh\nif grep -q '\"enabled\": true' '{s}' 2>/dev/null && grep -q 'Library/Application Support/VajraDesktop' '{s}'; then\n  echo 'PASS  Vajra Desktop app dir write-protected by the OS sandbox (denyWrite active)'\nelse\n  echo 'WARN  Vajra Desktop denyWrite not active'\nfi\nif grep -q 'skills/vajra/hooks/pre-tool-use.sh' '{s}' 2>/dev/null && grep -q '\"onFailure\": \"block\"' '{s}'; then\n  echo 'PASS  hook registered: PreToolUse'\n  echo 'PASS  PreToolUse guard fails closed (onFailure: block)'\nelse\n  echo 'FAIL  hook registered: PreToolUse (run scripts/install.sh)'\nfi\nexit 0\n"
    )
}

/// Install the engine's shipped policy and hooks in the temp HOME and the given doctor; returns the settings path.
fn sandbox_home(t: &Tmp, doctor: Option<&str>) -> PathBuf {
    let skill = t.home().join(".claude/skills/vajra");
    let settings = t.home().join(".claude/settings.json");
    std::fs::create_dir_all(skill.join("config")).unwrap();
    std::fs::create_dir_all(skill.join("hooks")).unwrap();
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/sandbox.json"), skill.join("config/sandbox.json")).unwrap();
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hooks/hooks.json"), skill.join("hooks/hooks.json")).unwrap();
    for (name, bytes) in crate::providers::install::sandbox::Pinned::BUILT.scripts {
        std::fs::write(skill.join(name), bytes).unwrap();
    }
    std::fs::write(skill.join("scripts/vajra-doctor.sh"), doctor.map_or_else(|| doctor_reading(&settings), str::to_string)).unwrap();
    settings
}

fn sandbox_token(app: &App) -> String {
    let p = app.sandbox_plan().unwrap();
    assert_eq!(p["schema"], "vajra.sandbox_plan/1", "{p}");
    let hash = p["plan"]["hash"].as_str().unwrap();
    app.sandbox_consent(hash).unwrap()["token"].as_str().unwrap().to_string()
}

#[test]
fn the_sandbox_turned_on_with_consent_lets_the_director_general_be_asked() {
    let t = Tmp::new();
    let app = t.app();
    app.set_terminals_live(Arc::new(|| false));
    let settings = sandbox_home(&t, None);
    std::fs::write(&settings, "{\"model\": \"mine\", \"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"my-notify.sh\"}]}]}}").unwrap();
    // The plan lists the change, the denyWrite entry included.
    let p = app.sandbox_plan().unwrap();
    let deny = &p["plan"]["changes"][0]["after"]["filesystem"]["denyWrite"];
    assert_eq!(p["plan"]["changes"][0]["path"], "sandbox", "{p}");
    assert!(deny.as_array().unwrap().iter().any(|d| d.as_str().is_some_and(|d| d.ends_with("Application Support/VajraDesktop"))), "{p}");
    // One plan carries both blocks: the guard hooks come with the sandbox.
    assert_eq!(p["plan"]["blocks"], json!(["sandbox", "hooks"]), "{p}");
    assert!(p["plan"]["changes"].as_array().unwrap().iter().any(|c| c["block"] == "hooks" && c["path"] == "hooks.PreToolUse"), "{p}");
    // No write without a consent.
    let mine = std::fs::read_to_string(&settings).unwrap();
    assert_eq!(code(&app.sandbox_apply("00000000000000000000000000000000").unwrap_err()), "consent_required");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), mine);
    // With one: applied, the user's setting and hook kept, the doctor confirms both blocks.
    let token = sandbox_token(&app);
    let r = app.sandbox_apply(&token).unwrap();
    assert_eq!(r["outcome"], "applied", "{r}");
    assert_eq!((r["doctor"]["active"].as_bool(), r["doctor"]["hooks"].as_bool()), (Some(true), Some(true)), "{r}");
    let now: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    assert_eq!(now["model"], "mine");
    assert_eq!(now["hooks"]["Stop"][0]["hooks"][0]["command"], "my-notify.sh");
    assert_eq!(now["hooks"]["PreToolUse"][0]["hooks"][0]["onFailure"], "block");
    assert!(!t.data().join("sandbox-backups/pending.json").exists());
    // The consent can't be used again.
    assert_eq!(code(&app.sandbox_apply(&token).unwrap_err()), "consent_required");
    // And the Director-General can be asked now.
    assert!(app.ask_lead(RUN_ID, "hi").is_ok());
    wait_until("the ask", || idle(&app));
    let audit = std::fs::read_to_string(t.home().join(".claude/vajra/audit.log")).unwrap_or_default();
    assert!(audit.contains("ALLOW desktop-control reason=\"sandbox-settings outcome=applied blocks=sandbox,hooks"), "{audit}");
}

/// bhishma L3: a crash between the write and the doctor is finished on the next plan, by the doctor's verdict.
#[test]
fn an_apply_cut_short_by_a_crash_is_finished_on_the_next_plan() {
    let t = Tmp::new();
    let app = t.app();
    app.set_terminals_live(Arc::new(|| false));
    let settings = sandbox_home(&t, Some("#!/bin/sh\necho 'WARN  Vajra Desktop denyWrite not active'\nexit 0\n"));
    std::fs::write(&settings, "{\"model\": \"a\"}").unwrap();
    // Recreate a crash: the merged file is on disk with its journal, the backup beside it, and no verdict yet.
    use crate::providers::install::sandbox as sbx;
    use sha2::Digest;
    let sbx::Offer::Plan(prep) = sbx::plan(&t.home(), &t.data(), &sbx::Pinned::BUILT) else { panic!("plan") };
    let backups = t.data().join("sandbox-backups");
    std::fs::create_dir_all(&backups).unwrap();
    std::fs::write(backups.join("settings-5.json"), "{\"model\": \"a\"}").unwrap();
    let sha = |b: &[u8]| crate::providers::install::plan::hex(&sha2::Sha256::digest(b));
    let journal = json!({"after": sha(&prep.after), "before": sha(b"{\"model\": \"a\"}"), "backup": "settings-5.json", "blocks": ["sandbox", "hooks"]});
    std::fs::write(backups.join("pending.json"), journal.to_string()).unwrap();
    std::fs::write(&settings, &prep.after).unwrap();
    // bhishma-327 L4: while something is live, or an install holds the engine exclusion, a plan never runs the
    // recovery that may write the settings file; the journal waits.
    app.set_terminals_live(Arc::new(|| true));
    assert!(app.sandbox_plan().unwrap().get("recovered").is_none());
    assert!(backups.join("pending.json").exists());
    assert_eq!(std::fs::read(&settings).unwrap(), prep.after);
    app.set_terminals_live(Arc::new(|| false));
    {
        let _held = app.engine_excl.write().unwrap();
        assert!(app.sandbox_plan().unwrap().get("recovered").is_none());
        assert!(backups.join("pending.json").exists());
    }
    // The doctor doesn't confirm it, so the next plan puts the old file back and says so.
    let p = app.sandbox_plan().unwrap();
    assert_eq!((p["recovered"]["outcome"].as_str(), p["recovered"]["reason"].as_str()), (Some("rolled_back"), Some("recovered")), "{p}");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{\"model\": \"a\"}");
    assert!(!backups.join("pending.json").exists());
    assert!(app.sandbox_plan().unwrap().get("recovered").is_none(), "once only");
    let audit = std::fs::read_to_string(t.home().join(".claude/vajra/audit.log")).unwrap_or_default();
    assert!(audit.contains("DENY desktop-control reason=\"sandbox-settings outcome=rolled_back reason=recovered"), "{audit}");
}

#[test]
fn guard_only_repair_keeps_the_sandbox_off_and_retains_custom_hooks() {
    let t = Tmp::new();
    let app = t.app();
    app.set_terminals_live(Arc::new(|| false));
    let settings = sandbox_home(&t, None);
    let mut contents: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    contents["hooks"]["PreToolUse"][0]["matcher"] = json!("Bash");
    let custom = json!({"type":"command","command":"echo ~/.claude/skills/vajra/hooks/pre-tool-use.sh"});
    contents["hooks"]["PreToolUse"][0]["hooks"].as_array_mut().unwrap().push(custom.clone());
    contents["sandbox"] = json!({"enabled":false});
    std::fs::write(&settings, contents.to_string()).unwrap();

    let plan = app.sandbox_plan_mode(false).unwrap();
    assert_eq!(plan["plan"]["blocks"], json!(["hooks"]), "{plan}");
    let hash = plan["plan"]["hash"].as_str().unwrap();
    let token = || app.sandbox_consent(hash).unwrap()["token"].as_str().unwrap().to_string();
    assert_eq!(code(&app.sandbox_apply(&token()).unwrap_err()), "consent_required");
    let result = app.sandbox_apply_mode(&token(), false).unwrap();
    assert_eq!(result["outcome"], "applied", "{result}");
    assert_eq!(result["doctor"]["active"], false, "{result}");
    let now: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    assert_eq!(now["sandbox"], contents["sandbox"]);
    let pre = now["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(pre[0]["hooks"][0]["onFailure"], "block");
    assert_eq!(pre.last().unwrap()["hooks"][0], custom);
    assert_eq!(app.lead_status(RUN_ID).unwrap()["available"], true);
}

#[test]
fn a_consent_for_an_older_file_writes_nothing() {
    let t = Tmp::new();
    let app = t.app();
    app.set_terminals_live(Arc::new(|| false));
    let settings = sandbox_home(&t, None);
    std::fs::write(&settings, "{\"model\": \"a\"}").unwrap();
    let token = sandbox_token(&app);
    // The file changes after the user looked: the consent no longer matches what would be written.
    std::fs::write(&settings, "{\"model\": \"b\"}").unwrap();
    assert_eq!(code(&app.sandbox_apply(&token).unwrap_err()), "consent_required");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{\"model\": \"b\"}");
    assert!(!t.data().join("sandbox-backups").exists(), "nothing was backed up, so nothing was about to be written");
}

#[test]
fn a_doctor_that_still_fails_rolls_the_settings_back() {
    let t = Tmp::new();
    let app = t.app();
    app.set_terminals_live(Arc::new(|| false));
    let settings = sandbox_home(&t, Some("#!/bin/sh\necho 'WARN  Vajra Desktop denyWrite not active'\nexit 0\n"));
    let original = std::fs::read_to_string(&settings).unwrap();
    let r = app.sandbox_apply(&sandbox_token(&app)).unwrap();
    assert_eq!((r["outcome"].as_str(), r["reason"].as_str()), (Some("rolled_back"), Some("doctor_failed")), "{r}");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), original);
    // The backup is kept for the user.
    assert_eq!(std::fs::read_to_string(r["backup"].as_str().unwrap()).unwrap(), original);
    // The sandbox stays off, which is advisory (owner, 2 Dec): the Director-General still answers.
    assert!(app.ask_lead(RUN_ID, "hi").is_ok());
    wait_until("the ask", || idle(&app));
    let audit = std::fs::read_to_string(t.home().join(".claude/vajra/audit.log")).unwrap_or_default();
    assert!(audit.contains("DENY desktop-control reason=\"sandbox-settings outcome=rolled_back"), "{audit}");
}

#[test]
fn the_sandbox_change_is_refused_while_a_terminal_is_live() {
    let t = Tmp::new();
    let app = t.app();
    let settings = sandbox_home(&t, None);
    std::fs::write(&settings, "{}").unwrap();
    app.set_terminals_live(Arc::new(|| true));
    assert_eq!(app.sandbox_plan().unwrap()["busy"], true);
    let token = sandbox_token(&app);
    assert_eq!(code(&app.sandbox_apply(&token).unwrap_err()), "sandbox_in_use");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{}");
    // The token was spent on the refusal: a later apply needs a fresh click.
    app.set_terminals_live(Arc::new(|| false));
    assert_eq!(code(&app.sandbox_apply(&token).unwrap_err()), "consent_required");
}

#[test]
fn a_failing_doctor_is_a_typed_reason_not_free_text() {
    let t = Tmp::new();
    let app = t.app();
    let doctor = t.home().join(".claude/skills/vajra/scripts/vajra-doctor.sh");
    std::fs::write(&doctor, "#!/bin/sh\necho 'FAIL  settings.json: does not exist'\nexit 1\n").unwrap();
    let e = app.ask_lead(RUN_ID, "hi").unwrap_err();
    assert_eq!((code(&e), e["reason"].as_str()), ("lead_guard_missing", Some("doctor_failed")), "{e}");
    assert!(e.get("action").is_none(), "turning on the sandbox alone would not fix this");
    assert!(t.ledger().is_empty() && t.files("stdin.").is_empty(), "nothing recorded or spawned");
}

#[test]
fn a_bad_hash_mints_nothing_and_no_engine_offers_nothing() {
    let t = Tmp::new();
    let app = t.app();
    assert_eq!(code(&app.sandbox_consent("nothex").unwrap_err()), "bad_hash");
    // No installed engine copy: no policy to merge, so no plan.
    assert_eq!(app.sandbox_plan().unwrap()["manual"], "engine_missing");
}

/// The settings change is a main-window command only: no MCP tool, control-socket action or Lead tool names it.
#[test]
fn no_agent_route_reaches_the_sandbox_change() {
    let tools = crate::control::mcp::tools_with(true).to_string();
    assert!(!tools.contains("sandbox"), "{tools}");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/control");
    let mut files = vec![dir.join("mcp.rs"), dir.join("service.rs"), dir.join("socket.rs")];
    files.extend(std::fs::read_dir(dir.join("service")).unwrap().flatten().map(|e| e.path()));
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        for name in ["sandbox_plan", "sandbox_consent", "sandbox_apply"] {
            assert!(!src.contains(name), "{} names {name}", f.display());
        }
    }
}
