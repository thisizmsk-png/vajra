use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use super::*;

static N: AtomicUsize = AtomicUsize::new(0);

/// The engine's shipped recommendation, read from the repository: the tests check against the real policy, never a copy.
fn shipped() -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/sandbox.json")).unwrap()
}

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let d = std::env::temp_dir().join(format!("vajra-sandbox-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home/.claude/skills/vajra/config")).unwrap();
        std::fs::create_dir_all(d.join("data")).unwrap();
        let d = std::fs::canonicalize(&d).unwrap();
        std::fs::write(d.join("home").join(POLICY), shipped()).unwrap();
        Home(d)
    }
    fn home(&self) -> PathBuf {
        self.0.join("home")
    }
    fn data(&self) -> PathBuf {
        self.0.join("data")
    }
    fn settings(&self) -> PathBuf {
        self.home().join(SETTINGS)
    }
    fn write_settings(&self, v: &Value) -> Vec<u8> {
        let b = serde_json::to_vec_pretty(v).unwrap();
        std::fs::write(self.settings(), &b).unwrap();
        b
    }
    fn read_settings(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.settings()).unwrap()).unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn prepared(h: &Home) -> Box<Prepared> {
    match plan(&h.home()) {
        Offer::Plan(p) => p,
        Offer::Manual(c) => panic!("manual: {c}"),
    }
}

fn manual(h: &Home) -> &'static str {
    match plan(&h.home()) {
        Offer::Plan(_) => panic!("expected manual"),
        Offer::Manual(c) => c,
    }
}

fn active() -> Doctor {
    Doctor::read("PASS  OS sandbox enabled\nPASS  Vajra Desktop app dir write-protected by the OS sandbox (denyWrite active)\n", Some(0))
}

fn inactive() -> Doctor {
    Doctor::read("WARN  Vajra Desktop denyWrite not active\n", Some(0))
}

/// Every leaf of `v` as (dotted path, value), with list entries under their list's path.
fn leaves(v: &Value, at: &str, out: &mut Vec<(String, Value)>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                leaves(x, &if at.is_empty() { k.clone() } else { format!("{at}.{k}") }, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| out.push((at.to_string(), x.clone()))),
        x => out.push((at.to_string(), x.clone())),
    }
}

#[test]
fn on_a_fresh_home_the_diff_is_exactly_the_engines_policy() {
    let h = Home::new();
    let p = prepared(&h);
    assert!(!p.plan.exists);
    let policy: Value = serde_json::from_slice(&shipped()).unwrap();
    // One change, adding the whole block, and the written file is exactly the policy's settings block.
    assert_eq!(p.plan.changes, vec![Change { path: "sandbox".into(), op: "add", before: None, after: policy["settings"]["sandbox"].clone() }]);
    assert_eq!(serde_json::from_slice::<Value>(&p.after).unwrap(), policy["settings"]);
    // The denyWrite entry on the app dir is part of it, from the engine's file.
    let deny = policy["settings"]["sandbox"]["filesystem"]["denyWrite"].as_array().unwrap();
    assert!(deny.iter().any(|d| d == "~/Library/Application Support/VajraDesktop"), "{deny:?}");
}

#[test]
fn against_existing_settings_each_change_is_one_policy_leaf_and_every_policy_leaf_is_covered() {
    let h = Home::new();
    h.write_settings(&json!({"sandbox": {"enabled": false, "filesystem": {"denyWrite": ["~/.claude/hooks", "/mine"]}}}));
    let p = prepared(&h);
    let policy: Value = serde_json::from_slice(&shipped()).unwrap();
    let mut want = Vec::new();
    leaves(&policy["settings"], "", &mut want);
    // Each change is a leaf of the policy (an added subtree counts by its leaves).
    let mut changed = Vec::new();
    for c in &p.plan.changes {
        leaves(&c.after, &c.path, &mut changed);
    }
    for x in &changed {
        assert!(want.contains(x), "{x:?} is not in the engine's policy");
    }
    // Every policy leaf is in the result; the one the user already had is not listed as a change.
    let mut after = Vec::new();
    leaves(&serde_json::from_slice(&p.after).unwrap(), "", &mut after);
    for x in &want {
        assert!(after.contains(x), "{x:?} missing from the result");
    }
    assert!(!changed.contains(&("sandbox.filesystem.denyWrite".into(), json!("~/.claude/hooks"))), "already there: not a change");
    assert!(p.plan.changes.contains(&Change { path: "sandbox.enabled".into(), op: "set", before: Some(json!(false)), after: json!(true) }));
}

#[test]
fn every_unrelated_setting_is_kept() {
    let h = Home::new();
    let mine = json!({
        "model": "my-model",
        "env": {"MY_VAR": "1"},
        "hooks": {"PreToolUse": [{"hooks": [{"command": "x"}]}]},
        "permissions": {"allow": ["Bash(ls)"]},
        "sandbox": {"excludedCommands": ["docker"], "filesystem": {"denyRead": ["~/secret"]}, "network": {"allowedDomains": ["example.org"]}},
    });
    h.write_settings(&mine);
    let p = prepared(&h);
    let after: Value = serde_json::from_slice(&p.after).unwrap();
    let mut kept = Vec::new();
    leaves(&mine, "", &mut kept);
    let mut now = Vec::new();
    leaves(&after, "", &mut now);
    for x in &kept {
        assert!(now.contains(x), "{x:?} was dropped");
    }
    assert_eq!(after["hooks"], mine["hooks"]);
    assert_eq!(after["permissions"], mine["permissions"]);
    // A list keeps the user's entries first and gains the policy's.
    assert_eq!(after["sandbox"]["network"]["allowedDomains"][0], "example.org");
}

#[test]
fn a_value_of_another_shape_is_refused_not_overwritten() {
    let h = Home::new();
    h.write_settings(&json!({"sandbox": {"filesystem": ["not", "an", "object"]}}));
    assert_eq!(manual(&h), "settings_conflict");
    h.write_settings(&json!({"sandbox": true}));
    assert_eq!(manual(&h), "settings_conflict");
}

#[test]
fn a_settings_file_that_is_a_link_or_not_json_is_refused() {
    let h = Home::new();
    let elsewhere = h.0.join("dotfiles.json");
    std::fs::write(&elsewhere, "{}").unwrap();
    std::os::unix::fs::symlink(&elsewhere, h.settings()).unwrap();
    assert_eq!(manual(&h), "settings_link");
    std::fs::remove_file(h.settings()).unwrap();
    std::fs::write(h.settings(), "[1,2]").unwrap();
    assert_eq!(manual(&h), "settings_unreadable");
    std::fs::write(h.settings(), "{ not json").unwrap();
    assert_eq!(manual(&h), "settings_unreadable");
}

#[test]
fn no_engine_or_a_linked_or_unknown_policy_is_not_offered() {
    let h = Home::new();
    std::fs::remove_file(h.home().join(POLICY)).unwrap();
    assert_eq!(manual(&h), "engine_missing");
    // A policy reached through a linked config folder is not the installed engine's.
    let other = h.0.join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("sandbox.json"), shipped()).unwrap();
    std::fs::remove_dir(h.home().join(".claude/skills/vajra/config")).unwrap();
    std::os::unix::fs::symlink(&other, h.home().join(".claude/skills/vajra/config")).unwrap();
    assert_eq!(manual(&h), "policy_unreadable");
    std::fs::remove_file(h.home().join(".claude/skills/vajra/config")).unwrap();
    std::fs::create_dir_all(h.home().join(".claude/skills/vajra/config")).unwrap();
    let mut v: Value = serde_json::from_slice(&shipped()).unwrap();
    v["schemaVersion"] = json!(2);
    std::fs::write(h.home().join(POLICY), serde_json::to_vec(&v).unwrap()).unwrap();
    assert_eq!(manual(&h), "policy_unsupported");
}

#[test]
fn the_hash_binds_the_file_and_changes_with_it() {
    let h = Home::new();
    h.write_settings(&json!({"model": "a"}));
    let a = prepared(&h).plan.hash;
    assert_eq!(prepared(&h).plan.hash, a, "stable for the same file");
    h.write_settings(&json!({"model": "b"}));
    assert_ne!(prepared(&h).plan.hash, a, "an edit to an unrelated key still changes what would be written");
}

#[test]
fn once_applied_there_is_nothing_left_to_change() {
    let h = Home::new();
    h.write_settings(&json!({"model": "a"}));
    let r = apply(&h.home(), &h.data(), &prepared(&h), 1, &active);
    assert_eq!(r.outcome, "applied");
    assert!(prepared(&h).plan.changes.is_empty());
}

#[test]
fn apply_backs_up_writes_atomically_and_keeps_the_doctors_verdict() {
    let h = Home::new();
    let old = h.write_settings(&json!({"model": "a"}));
    let p = prepared(&h);
    let r = apply(&h.home(), &h.data(), &p, 42, &active);
    assert_eq!(r.outcome, "applied", "{r:?}");
    assert!(r.doctor.as_ref().unwrap().active);
    let backup = PathBuf::from(r.backup.unwrap());
    assert_eq!(backup, h.data().join(BACKUPS).join("settings-42.json"));
    assert_eq!(std::fs::read(&backup).unwrap(), old, "the backup is the old file, byte for byte");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read(h.settings()).unwrap(), p.after);
    assert_eq!(h.read_settings()["model"], "a");
    // No temp file is left beside the settings.
    let names: Vec<_> = std::fs::read_dir(h.home().join(".claude")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(names.iter().all(|n| !n.to_string_lossy().ends_with(".tmp")), "{names:?}");
}

#[test]
fn a_failing_doctor_rolls_back_to_the_exact_old_bytes() {
    let h = Home::new();
    let old = h.write_settings(&json!({"model": "a", "z": [1, 2]}));
    let r = apply(&h.home(), &h.data(), &prepared(&h), 1, &inactive);
    assert_eq!((r.outcome, r.reason), ("rolled_back", Some("doctor_failed")));
    assert_eq!(std::fs::read(h.settings()).unwrap(), old);
    assert!(!r.doctor.unwrap().active);
}

#[test]
fn a_failing_doctor_on_a_fresh_home_leaves_no_settings_file() {
    let h = Home::new();
    let r = apply(&h.home(), &h.data(), &prepared(&h), 1, &inactive);
    assert_eq!(r.outcome, "rolled_back");
    assert!(r.backup.is_none());
    assert!(std::fs::symlink_metadata(h.settings()).is_err());
}

#[test]
fn a_save_during_the_doctor_is_preserved_with_a_conflict_and_the_backup_retained() {
    for existed in [false, true] {
        for save in ["in_place", "atomic", "identical_replacement", "deleted", "link"] {
            let h = Home::new();
            let before = existed.then(|| h.write_settings(&json!({"model": "before"})));
            let p = prepared(&h);
            let newer = if save == "identical_replacement" { p.after.clone() } else { b"{\"model\":\"newer save\"}\n".to_vec() };
            let external = h.0.join("external-settings.json");
            std::fs::write(&external, &newer).unwrap();
            let doctor = || {
                match save {
                    "in_place" => std::fs::write(h.settings(), &newer).unwrap(),
                    "atomic" | "identical_replacement" => { fsx::write_atomic(&h.home().join(".claude"), "settings.json", &newer).unwrap(); }
                    "deleted" => std::fs::remove_file(h.settings()).unwrap(),
                    "link" => {
                        std::fs::remove_file(h.settings()).unwrap();
                        std::os::unix::fs::symlink(&external, h.settings()).unwrap();
                    }
                    _ => unreachable!(),
                }
                inactive()
            };
            let r = apply(&h.home(), &h.data(), &p, 77, &doctor);
            if save == "deleted" {
                assert!(!h.settings().exists(), "the external deletion stays");
            } else {
                assert_eq!(std::fs::read(h.settings()).unwrap(), newer, "{existed} {save}: preserve the external save");
                assert_eq!(h.settings().is_symlink(), save == "link");
            }
            assert_eq!((r.outcome, r.reason), ("broken", Some("settings_changed")), "{existed} {save}");
            match before {
                Some(bytes) => assert_eq!(std::fs::read(r.backup.unwrap()).unwrap(), bytes, "keep the original backup"),
                None => assert!(r.backup.is_none()),
            }
        }
    }
}

#[test]
fn a_change_after_backup_refuses_the_stale_consented_settings() {
    for existed in [false, true] {
        for change in ["saved", "malformed", "deleted"] {
            if !existed && change == "deleted" { continue; }
            let h = Home::new();
            let before = existed.then(|| h.write_settings(&json!({"model": "before"})));
            let p = prepared(&h);
            let newer = if change == "malformed" { b"partial external save".to_vec() } else { b"{\"model\":\"newer\"}".to_vec() };
            let path = h.settings();
            let saved = newer.clone();
            AFTER_BACKUP.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
                if change == "deleted" { std::fs::remove_file(path).unwrap(); }
                else { std::fs::write(path, saved).unwrap(); }
            })));
            let ran = std::cell::Cell::new(false);
            let r = apply(&h.home(), &h.data(), &p, 88, &|| { ran.set(true); active() });
            if change == "deleted" { assert!(!h.settings().exists()); }
            else { assert_eq!(std::fs::read(h.settings()).unwrap(), newer, "{existed} {change}: keep the newer save"); }
            assert_eq!(r.reason, Some("settings_changed"));
            assert!(!ran.get(), "a stale consent never writes or starts the doctor");
            match before {
                Some(bytes) => assert_eq!(std::fs::read(r.backup.unwrap()).unwrap(), bytes),
                None => assert!(r.backup.is_none()),
            }
        }
    }
}

#[test]
fn a_fresh_settings_publish_cannot_replace_a_file_created_after_the_recheck() {
    let h = Home::new();
    let p = prepared(&h);
    assert!(p.before.is_none());
    let path = h.settings();
    fsx::BEFORE_ATOMIC_PUBLISH.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
        std::fs::write(path, b"{\"model\":\"newer\"}").unwrap();
    })));
    let ran = std::cell::Cell::new(false);
    let r = apply(&h.home(), &h.data(), &p, 89, &|| { ran.set(true); active() });
    assert_eq!(std::fs::read(h.settings()).unwrap(), b"{\"model\":\"newer\"}");
    assert_eq!(r.reason, Some("settings_changed"));
    assert!(!ran.get());
    assert!(r.backup.is_none());
}

#[test]
fn a_failing_write_rolls_back_and_never_runs_the_doctor() {
    let h = Home::new();
    let old = h.write_settings(&json!({"model": "a"}));
    let p = prepared(&h);
    // The settings folder can't take a new file: the write fails.
    use std::os::unix::fs::PermissionsExt;
    let dir = h.home().join(".claude");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let ran = std::cell::Cell::new(false);
    let r = apply(&h.home(), &h.data(), &p, 1, &|| {
        ran.set(true);
        active()
    });
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(r.reason, Some("write_failed"));
    assert!(!ran.get());
    assert_eq!(std::fs::read(h.settings()).unwrap(), old);
}

#[test]
fn no_backup_means_no_write() {
    let h = Home::new();
    let old = h.write_settings(&json!({"model": "a"}));
    let p = prepared(&h);
    // The backup folder's place is taken by a file.
    std::fs::write(h.data().join(BACKUPS), "x").unwrap();
    let r = apply(&h.home(), &h.data(), &p, 1, &active);
    assert_eq!((r.outcome, r.reason), ("rolled_back", Some("backup_failed")));
    assert_eq!(std::fs::read(h.settings()).unwrap(), old);
}

#[test]
fn a_link_planted_after_the_plan_is_not_written_through() {
    let h = Home::new();
    h.write_settings(&json!({"model": "a"}));
    let p = prepared(&h);
    let target = h.0.join("target.json");
    std::fs::write(&target, "{}").unwrap();
    std::fs::remove_file(h.settings()).unwrap();
    std::os::unix::fs::symlink(&target, h.settings()).unwrap();
    let r = apply(&h.home(), &h.data(), &p, 1, &active);
    assert_eq!(r.reason, Some("settings_link"));
    assert_eq!(std::fs::read(&target).unwrap(), b"{}");
    assert!(std::fs::symlink_metadata(h.settings()).unwrap().file_type().is_symlink());
}

#[test]
fn the_doctor_reads_only_its_pass_line_as_active() {
    assert!(rule_active("PASS  Vajra Desktop app dir write-protected by the OS sandbox (denyWrite active)"));
    assert!(!rule_active("WARN  Vajra Desktop denyWrite not active (... denyWrite active)"));
    let d = Doctor::read("PASS  hook registered\nWARN  OS sandbox is off\x1b[31m\n", Some(1));
    assert_eq!(d.lines, vec!["WARN  OS sandbox is off[31m".to_string()]);
    assert!(!d.active);
}
