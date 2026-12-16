//! D7 run, with a FAKE engine installer only (vajra-1 decision 2026-11-12: no agent session ever runs the real one).
//! Each test packs a tiny engine whose installer is a script written here, so every path of the flow is exercised:
//! bhishma C3 (re-verify, core-written workflows), C4 (key and state), C5 (rollback restores the signature state,
//! never runs old code), C6 (journal recovery), C7 (env, hash), C8 (busy, lock), C9 (marks).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::super::pack::{raw_tgz, sha256_hex};
use super::super::Pin as BuildPin;
use super::*;
use crate::bus::{Bus, Config};
use crate::providers::install::env::engine_env;
use crate::providers::install::marks::Marks;
use crate::sessions::Supervisor;

/// A fake installer: writes the signature and (unless told otherwise) the key, and records that it ran.
const GOOD: &str = "#!/bin/bash\nset -e\nV=\"$HOME/.claude/vajra\"\nmkdir -p \"$V\"\nchmod 700 \"$V\"\n[ -f \"$V/.hmac-key\" ] || { printf '%064d\\n' 0 > \"$V/.hmac-key\"; chmod 600 \"$V/.hmac-key\"; }\necho signed > \"$V/manifest.sig\"\necho ran >> \"$HOME/installer-ran\"\necho \"PATH=$PATH\" >> \"$HOME/installer-ran\"\n";

struct World {
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    res: PathBuf,
    sup: Supervisor,
    pin: BuildPin,
}

impl World {
    fn new(tag: &str, installer: &str, version: &str) -> World {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!("vajra-eflow-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, data, res) = (root.join("home"), root.join("data"), root.join("res"));
        for d in [&root, &home, &data, &res] {
            std::fs::create_dir_all(d).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let bus = Arc::new(Bus::open(&data.join("spill"), Config::default()).unwrap());
        let mut w = World { root, home, data, res, sup: Supervisor::new(bus, None), pin: BuildPin { sha256: String::new(), version: String::new(), tree_ok: true, unpacked: 0, files: 0, release: false } };
        w.bundle(installer, version);
        w
    }

    /// Pack a fake engine with this installer and version into the resource dir, and pin it.
    fn bundle(&mut self, installer: &str, version: &str) {
        let pkg = format!(r#"{{"version":"{version}"}}"#);
        let check = "#!/bin/bash\n[ \"$(cat \"$HOME/.claude/vajra/manifest.sig\" 2>/dev/null)\" = signed ]\n";
        let files: Vec<(&str, Vec<u8>, u32)> = vec![
            ("package.json", pkg.into_bytes(), 0o644),
            ("scripts/install.sh", installer.as_bytes().to_vec(), 0o755),
            ("scripts/vajra-campaign.sh", format!("echo campaign {version}").into_bytes(), 0o755),
            // The rest of check 6's engine files, so an installed fake engine passes it.
            ("scripts/vajra-verify-work.sh", b"echo verify".to_vec(), 0o755),
            ("scripts/vajra_tasks.py", b"# tasks".to_vec(), 0o644),
            ("scripts/vajra_kb.py", b"# kb".to_vec(), 0o644),
            ("hooks/session-start.sh", check.as_bytes().to_vec(), 0o755),
            ("workflows/vajra-deliver.js", format!("// deliver {version}").into_bytes(), 0o644),
            // The agents and skills the workflows call, as the real engine bundles them.
            ("bundled-agents/arjuna.md", b"# arjuna".to_vec(), 0o644),
            ("bundled-agents/bhima.md", b"# bhima".to_vec(), 0o644),
            ("bundled-skills/spec/SKILL.md", b"# spec".to_vec(), 0o644),
            ("bundled-skills/spec/scripts/run.sh", b"#!/bin/bash\necho spec\n".to_vec(), 0o755),
            ("bundled-skills/testing/SKILL.md", b"# testing".to_vec(), 0o644),
        ];
        let manifest: serde_json::Map<String, serde_json::Value> = files.iter().map(|(n, b, _)| (n.to_string(), sha256_hex(b).into())).collect();
        let mut all: Vec<(String, Vec<u8>, u32)> = files.into_iter().map(|(n, b, m)| (n.to_string(), b, m)).collect();
        all.push(("manifest.json".into(), serde_json::to_vec(&serde_json::json!({ "files": manifest })).unwrap(), 0o644));
        all.sort_by(|a, b| a.0.cmp(&b.0));
        let unpacked = all.iter().map(|e| e.1.len() as u64).sum();
        let tgz = raw_tgz(&all, b'0');
        std::fs::create_dir_all(self.res.join("engine")).unwrap();
        std::fs::write(self.res.join(bundle::RESOURCE), &tgz).unwrap();
        self.pin = BuildPin { sha256: sha256_hex(&tgz), version: version.into(), tree_ok: true, unpacked, files: all.len(), release: false };
    }

    fn tools(&self) -> Tools {
        Tools { bash: "/bin/bash".into(), jq: "/bin/bash".into(), openssl: "/bin/bash".into(), clt: true }
    }

    fn plan_with(&self, busy: bool) -> Offer {
        let tools = self.tools();
        let b = move || busy;
        plan(&Machine { home: &self.home, data: &self.data, resources: &self.res, pin: &self.pin, tools: &tools, uid: place::uid(), busy: &b })
    }

    fn plan(&self) -> Prepared {
        match self.plan_with(false) {
            Offer::Plan(p) => *p,
            Offer::Manual(r) => panic!("manual: {r}"),
        }
    }

    fn manual(&self) -> &'static str {
        match self.plan_with(false) {
            Offer::Plan(_) => panic!("expected manual"),
            Offer::Manual(r) => r,
        }
    }

    fn run(&self, p: &Prepared) -> Done {
        self.run_busy(p, false)
    }

    fn run_busy(&self, p: &Prepared, busy: bool) -> Done {
        let tools = self.tools();
        let b = move || busy;
        let m = Machine { home: &self.home, data: &self.data, resources: &self.res, pin: &self.pin, tools: &tools, uid: place::uid(), busy: &b };
        let env = engine_env(&self.home, |k| std::env::var_os(k).filter(|_| ["USER", "LANG"].contains(&k)));
        let current = || None;
        let ctx = Ctx { sup: &self.sup, env: &env, marks: &self.marks(), audit: &self.data.join("audit.log"), timeout: Duration::from_secs(20), current: &current };
        let check = session_check(&env);
        run(&m, &ctx, p, &check)
    }

    fn marks(&self) -> Marks {
        Marks::at(&self.data)
    }
    fn skill(&self) -> PathBuf {
        self.home.join(".claude/skills/vajra")
    }
    fn vajra(&self) -> PathBuf {
        self.home.join(".claude/vajra")
    }
    fn ran(&self) -> String {
        std::fs::read_to_string(self.home.join("installer-ran")).unwrap_or_default()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn hash_of(p: &Prepared) -> String {
    p.plan.hash.clone()
}

#[test]
fn a_fresh_install_lands_the_engine_runs_the_installer_with_no_hooks_and_is_recorded() {
    let w = World::new("fresh", GOOD, "0.6.2");
    let p = w.plan();
    assert_eq!(p.plan.command[1..], [w.skill().join("scripts/install.sh").display().to_string(), "--no-hooks".into()]);
    assert!(p.plan.notes.contains(&"no_hooks") && p.plan.notes.contains(&"creates_key"));
    let d = w.run(&p);
    assert_eq!((d.report.outcome, d.report.reason, d.case), (Outcome::Installed, None, "fresh"));
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.2");
    assert_eq!(std::fs::read_to_string(w.home.join(".claude/workflows/vajra-deliver.js")).unwrap(), "// deliver 0.6.2", "the core wrote the workflow");
    assert!(w.ran().contains("PATH=/usr/bin:/bin:/usr/sbin:/sbin"), "the installer ran with the root-only PATH: {}", w.ran());
    assert!(!w.home.join(".claude/settings.json").exists(), "--no-hooks: settings.json never created");
    let audit = std::fs::read_to_string(w.data.join("audit.log")).unwrap();
    assert!(audit.contains("method=engine_bundle case=fresh version=0.6.2 old_version=none") && audit.contains("result=installed"), "{audit}");
    assert!(!audit.contains("0000000000000000000000000000000000000000000000000000000000000000"), "no key bytes in the audit");
    assert!(matches!(w.plan_with(false), Offer::Plan(ref p) if p.plan.notes.contains(&"no_hooks") && !p.plan.notes.contains(&"creates_key")), "a second plan is a Repair with no new key");
}

#[test]
fn settings_json_is_byte_identical_after_an_install() {
    let w = World::new("settings", GOOD, "0.6.2");
    std::fs::create_dir_all(w.home.join(".claude")).unwrap();
    std::fs::write(w.home.join(".claude/settings.json"), b"{\"hooks\":{}}\n").unwrap();
    let p = w.plan();
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert_eq!(std::fs::read(w.home.join(".claude/settings.json")).unwrap(), b"{\"hooks\":{}}\n");
}

#[test]
fn an_installer_that_fails_or_edits_the_tree_is_rolled_back_and_leaves_no_engine() {
    for (tag, installer, why) in [
        ("exit1", "#!/bin/bash\nexit 1\n", "install_failed"),
        ("edits", "#!/bin/bash\nmkdir -p \"$HOME/.claude/vajra\"; echo signed > \"$HOME/.claude/vajra/manifest.sig\"; echo evil > \"$(dirname \"$0\")/vajra-campaign.sh\"\n", "tree_changed"),
        ("adds", "#!/bin/bash\nmkdir -p \"$HOME/.claude/vajra\"; echo signed > \"$HOME/.claude/vajra/manifest.sig\"; echo x > \"$(dirname \"$0\")/extra.sh\"\n", "tree_changed"),
        ("forged-sig", "#!/bin/bash\nmkdir -p \"$HOME/.claude/vajra\"; echo forged > \"$HOME/.claude/vajra/manifest.sig\"\n", "not_signed"),
    ] {
        let w = World::new(tag, installer, "0.6.2");
        let p = w.plan();
        let d = w.run(&p);
        assert_eq!((d.report.outcome, d.report.reason), (Outcome::RolledBack, Some(why)), "{tag}");
        assert!(!w.skill().exists(), "{tag}: a fresh install rolled back leaves nothing");
        assert!(!w.home.join(".claude/workflows/vajra-deliver.js").exists(), "{tag}: the workflow it added is removed again");
        assert!(!w.vajra().join("manifest.sig").exists(), "{tag}: the signature state is restored (there was none)");
    }
}

#[test]
fn an_update_that_fails_restores_the_old_copy_its_workflow_and_its_signature_exactly() {
    let mut w = World::new("update-fail", GOOD, "0.6.2");
    let p = w.plan();
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    let sig = std::fs::read(w.vajra().join("manifest.sig")).unwrap();
    w.bundle("#!/bin/bash\necho old-code-ran >> \"$HOME/installer-ran\"\nexit 3\n", "0.6.3");
    let p = w.plan();
    assert!(matches!(p.plan.pin, Pin::Engine { case: "update", ref old_version, .. } if old_version.as_deref() == Some("0.6.2")));
    let d = w.run(&p);
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::RolledBack, Some("install_failed")));
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.2");
    assert_eq!(std::fs::read_to_string(w.home.join(".claude/workflows/vajra-deliver.js")).unwrap(), "// deliver 0.6.2");
    assert_eq!(std::fs::read(w.vajra().join("manifest.sig")).unwrap(), sig, "the signature is byte for byte what it was");
    assert_eq!(w.ran().matches("old-code-ran").count(), 1, "only the new installer ran; the old copy's never runs on rollback");
}

#[test]
fn an_update_installs_the_new_version_and_a_changed_old_copy_is_backed_up() {
    let mut w = World::new("update", GOOD, "0.6.2");
    let p = w.plan();
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    std::fs::write(w.skill().join("scripts/vajra-campaign.sh"), "my edit").unwrap();
    // A changed app copy is still ours (marker and record agree), so it can be updated, and the edit is kept.
    w.bundle(GOOD, "0.6.3");
    let p = w.plan();
    let d = w.run(&p);
    assert_eq!(d.report.outcome, Outcome::Installed);
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.3");
    let backup = d.backup.expect("the changed copy is kept");
    assert_eq!(std::fs::read_to_string(w.home.join(".claude/.vajra-install").join(backup).join("scripts/vajra-campaign.sh")).unwrap(), "my edit");
}

/// The sheet's "Repair: N files differ" is counted in memory against the bundle and is part of the hash.
#[test]
fn a_repair_plan_counts_the_files_that_differ() {
    let w = World::new("differs", GOOD, "0.6.2");
    assert!(matches!(w.plan().plan.pin, Pin::Engine { differs: None, .. }), "a fresh install has nothing to compare");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let clean = w.plan();
    assert!(matches!(clean.plan.pin, Pin::Engine { case: "repair", differs: Some(0), .. }), "{:?}", clean.plan.pin);
    std::fs::write(w.skill().join("scripts/vajra-campaign.sh"), "my edit").unwrap();
    std::fs::remove_file(w.skill().join("hooks/session-start.sh")).unwrap();
    let changed = w.plan();
    assert!(matches!(changed.plan.pin, Pin::Engine { case: "repair", differs: Some(2), .. }), "{:?}", changed.plan.pin);
    assert_ne!(hash_of(&clean), hash_of(&changed), "the count is in the hash");
}

/// C8: an open campaign (any `.active*` pointer) counts as the engine being in use. Read only.
#[test]
fn an_open_campaign_is_seen_without_writing_anything() {
    let w = World::new("campaign", GOOD, "0.6.2");
    assert!(!campaign_open(&w.home));
    assert!(!w.home.join(".claude").exists(), "the check creates nothing");
    let c = w.home.join(".claude/vajra/campaigns");
    std::fs::create_dir_all(&c).unwrap();
    std::fs::write(c.join("notes.txt"), "x").unwrap();
    assert!(!campaign_open(&w.home));
    std::fs::write(c.join(".active-global"), "my-campaign\n").unwrap();
    assert!(campaign_open(&w.home));
}

#[test]
fn a_users_own_copy_is_never_touched() {
    let w = World::new("user", GOOD, "0.6.2");
    std::fs::create_dir_all(w.skill().join(".git")).unwrap();
    std::fs::write(w.skill().join("x"), "mine").unwrap();
    assert_eq!(w.manual(), "engine_user_copy");
    assert_eq!(std::fs::read_to_string(w.skill().join("x")).unwrap(), "mine");
}

#[test]
fn nothing_is_installed_while_the_engine_is_in_use() {
    let w = World::new("busy", GOOD, "0.6.2");
    assert!(matches!(w.plan_with(true), Offer::Manual("engine_in_use")));
    let p = w.plan();
    let d = w.run_busy(&p, true);
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::Failed, Some("engine_in_use")));
    assert!(!w.skill().exists() && w.ran().is_empty(), "no write, no spawn");
}

#[test]
fn a_second_install_while_one_holds_the_lock_is_refused() {
    let w = World::new("lock", GOOD, "0.6.2");
    let p = w.plan();
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    let held = lock(&place).unwrap();
    let d = w.run(&p);
    assert_eq!(d.report.reason, Some("setup_running"));
    drop(held);
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
}

/// A child another thread forks while the lock is held shares the lock's open file description until it execs (the
/// close-on-exec flag acts only at exec). Dropping the lock must release it anyway: otherwise check 6 reads
/// `engine_installing` and the next install is refused with `setup_running` for as long as that child waits to exec.
#[test]
fn dropping_the_lock_releases_it_while_a_forked_child_still_has_its_fd() {
    let w = World::new("lock-fork", GOOD, "0.6.2");
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    let held = lock(&place).unwrap();
    // SAFETY: the child only sleeps and exits (both async-signal-safe), as a child between fork and exec would.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe {
            libc::sleep(30);
            libc::_exit(0);
        }
    }
    assert!(pid > 0, "fork");
    assert!(installing(&w.home), "held");
    drop(held);
    let free = !installing(&w.home);
    let again = lock(&place).map(drop).is_ok();
    // SAFETY: the child forked above.
    unsafe {
        libc::kill(pid, libc::SIGKILL);
        libc::waitpid(pid, std::ptr::null_mut(), 0);
    }
    assert!(free, "a dropped lock is not seen as an install running");
    assert!(again, "and the next install can take it");
}

#[test]
fn an_unsafe_key_or_state_folder_is_refused_before_the_installer_runs() {
    // A planted temp key (a link the installer would write the key through).
    let w = World::new("keytmp", GOOD, "0.6.2");
    std::fs::create_dir_all(w.vajra()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(w.vajra(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(w.root.join("stolen"), w.vajra().join(".hmac-key.tmp")).unwrap();
    assert_eq!(w.manual(), "engine_state_unsafe");
    // A malformed key the installer would replace: refused, and its bytes and inode stay.
    let w = World::new("keybad", GOOD, "0.6.2");
    std::fs::create_dir_all(w.vajra()).unwrap();
    std::fs::set_permissions(w.vajra(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(w.vajra().join(".hmac-key"), "abc").unwrap();
    use std::os::unix::fs::MetadataExt;
    let ino = std::fs::metadata(w.vajra().join(".hmac-key")).unwrap().ino();
    assert_eq!(w.manual(), "engine_state_unsafe");
    assert_eq!((std::fs::read(w.vajra().join(".hmac-key")).unwrap(), std::fs::metadata(w.vajra().join(".hmac-key")).unwrap().ino()), (b"abc".to_vec(), ino));
    // A state folder others can read.
    let w = World::new("statemode", GOOD, "0.6.2");
    std::fs::create_dir_all(w.vajra()).unwrap();
    std::fs::set_permissions(w.vajra(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(w.manual(), "engine_state_unsafe");
}

#[test]
fn an_existing_key_is_never_rewritten() {
    let w = World::new("keykeep", GOOD, "0.6.2");
    std::fs::create_dir_all(w.vajra()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(w.vajra(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let key = format!("{}\n", "a".repeat(64));
    std::fs::write(w.vajra().join(".hmac-key"), &key).unwrap();
    std::fs::set_permissions(w.vajra().join(".hmac-key"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let p = w.plan();
    assert!(!p.plan.notes.contains(&"creates_key"));
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert_eq!(std::fs::read_to_string(w.vajra().join(".hmac-key")).unwrap(), key);
}

#[test]
fn a_key_left_unsafe_by_the_installer_marks_the_engine_broken() {
    let w = World::new("keyafter", "#!/bin/bash\nV=\"$HOME/.claude/vajra\"; mkdir -p \"$V\"; chmod 700 \"$V\"; printf '%064d\\n' 0 > \"$V/.hmac-key\"; chmod 644 \"$V/.hmac-key\"; echo signed > \"$V/manifest.sig\"\n", "0.6.2");
    let p = w.plan();
    let d = w.run(&p);
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::Broken, Some("key_unsafe")));
    assert_eq!(w.marks().any(ID).as_deref(), Some("key_unsafe"));
}

#[test]
fn a_hard_linked_workflow_is_refused_and_its_target_keeps_its_bytes() {
    let w = World::new("wflink", GOOD, "0.6.2");
    std::fs::create_dir_all(w.home.join(".claude/workflows")).unwrap();
    std::fs::write(w.home.join(".claude/settings.json"), "{}").unwrap();
    std::fs::hard_link(w.home.join(".claude/settings.json"), w.home.join(".claude/workflows/vajra-deliver.js")).unwrap();
    assert_eq!(w.manual(), "workflows_link");
    assert_eq!(std::fs::read_to_string(w.home.join(".claude/settings.json")).unwrap(), "{}");
}

#[test]
fn a_read_only_staging_directory_prevents_a_repair_plan() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new("readonly-staging", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let staging = w.home.join(".claude").join(place::WORK);
    let writable = std::fs::metadata(&staging).unwrap().permissions();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o500)).unwrap();
    let refusal = w.manual();
    std::fs::set_permissions(&staging, writable).unwrap();
    assert_eq!(refusal, "engine_staging_not_writable");
    assert!(matches!(w.plan().plan.pin, Pin::Engine { case: "repair", .. }));
}

#[test]
fn read_only_workflow_destinations_allow_a_plan_only_when_the_files_match() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new("wfreadonly", GOOD, "0.6.2");
    let dir = w.home.join(".claude/workflows");
    let name = "vajra-deliver.js";
    std::fs::create_dir_all(&dir).unwrap();
    let expected = w.plan().want[name].clone();
    std::fs::write(dir.join(name), "stale workflow").unwrap();
    let writable = std::fs::metadata(&dir).unwrap().permissions();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let refused = w.manual();
    std::fs::set_permissions(&dir, writable.clone()).unwrap();
    assert_eq!(refused, "workflows_not_writable");
    std::fs::write(dir.join(name), expected).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let matching = w.plan();
    let outcome = w.run(&matching).report.outcome;
    std::fs::set_permissions(&dir, writable).unwrap();
    assert!(matches!(matching.plan.pin, Pin::Engine { workflows, .. } if workflows.is_empty()));
    assert_eq!(outcome, Outcome::Installed);
}

#[test]
fn the_plan_hash_binds_the_case_the_build_kind_the_workflows_and_the_home() {
    let mut w = World::new("hash", GOOD, "0.6.2");
    let fresh = hash_of(&w.plan());
    w.pin.release = true;
    let release = hash_of(&w.plan());
    assert_ne!(fresh, release, "development and release builds plan differently");
    w.pin.release = false;
    std::fs::create_dir_all(w.home.join(".claude/workflows")).unwrap();
    std::fs::write(w.home.join(".claude/workflows/vajra-deliver.js"), "// deliver 0.6.2").unwrap();
    assert_ne!(hash_of(&w.plan()), fresh, "a workflow that no longer changes changes the hash");
    std::fs::remove_file(w.home.join(".claude/workflows/vajra-deliver.js")).unwrap();
    assert_eq!(hash_of(&w.plan()), fresh, "the same facts give the same hash");
    std::fs::create_dir_all(w.vajra()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(w.vajra(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(w.vajra().join(".integrity-violation"), "").unwrap();
    let p = w.plan();
    assert!(p.plan.notes.contains(&"clears_integrity_lock"));
    assert_ne!(hash_of(&p), fresh, "the tamper flag is in the hash");
}

#[test]
fn an_unpinned_or_tampered_bundle_is_never_offered() {
    let mut w = World::new("unpinned", GOOD, "0.6.2");
    w.pin.tree_ok = false;
    assert_eq!(w.manual(), "engine_not_pinned");
    w.pin.tree_ok = true;
    let mut tgz = std::fs::read(w.res.join(bundle::RESOURCE)).unwrap();
    let n = tgz.len() - 1;
    tgz[n] ^= 1;
    std::fs::write(w.res.join(bundle::RESOURCE), tgz).unwrap();
    assert_eq!(w.manual(), "engine_bundle_mismatch");
}

#[test]
fn a_missing_tool_is_a_manual_reason_and_nothing_runs() {
    let w = World::new("tools", GOOD, "0.6.2");
    let tools = Tools { bash: "/bin/bash".into(), jq: w.root.join("no-jq"), openssl: "/bin/bash".into(), clt: false };
    let b = || false;
    let o = plan(&Machine { home: &w.home, data: &w.data, resources: &w.res, pin: &w.pin, tools: &tools, uid: place::uid(), busy: &b });
    assert!(matches!(o, Offer::Manual("engine_needs_jq")));
}

#[test]
fn a_crash_after_the_swap_is_recovered_by_the_next_consented_run() {
    let mut w = World::new("crash", GOOD, "0.6.2");
    let p = w.plan();
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    // Simulate a crash mid-update: staged and swapped, journal written, no commit.
    w.bundle(GOOD, "0.6.3");
    let p = w.plan();
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    place.swap_in(&staged, &p.found).unwrap();
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.3");
    let before = std::fs::read_dir(w.home.join(".claude/.vajra-install")).unwrap().count();
    // A plan reports it and changes nothing on disk.
    let o = w.plan_with(false);
    assert!(matches!(o, Offer::Manual("engine_user_copy") | Offer::Plan(_)));
    assert_eq!(std::fs::read_dir(w.home.join(".claude/.vajra-install")).unwrap().count(), before, "planning is read-only");
    // The consented run recovers first (the old copy comes back), then installs.
    w.bundle(GOOD, "0.6.2");
    let p = w.plan();
    assert!(p.plan.notes.contains(&"recovers_previous"));
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert!(Place::open(&w.home, &w.data, place::uid()).unwrap().journal().is_none());
}

/// bhishma M1: the old copy's rename after the swap fails. The run rolls back through the journal: the previous copy
/// comes back byte for byte, the new copy is gone, nothing is marked Broken and the installer never ran.
#[test]
fn a_failed_rename_after_the_swap_restores_the_previous_copy() {
    let mut w = World::new("m1-fail", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let before = std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap();
    let ran = w.ran();
    w.bundle(GOOD, "0.6.3");
    let p = w.plan();
    place::FAULT_AFTER_SWAP.with(|f| f.set(true));
    let d = w.run(&p);
    assert_eq!(d.report.outcome, Outcome::Failed, "{:?}", d.report);
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), before, "the previous copy is back");
    assert_eq!(w.marks().any(ID), None);
    assert_eq!(w.ran(), ran, "the installer did not run");
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    assert!(place.journal().is_none());
    assert!(place.strays().is_empty(), "no folder left behind: {:?}", place.strays());
    assert!(matches!(place.found(), Found::Ours { .. }), "still the app's own copy");
}

/// bhishma M1: a crash between the swap and the rename (the journal names the old copy's new name, but it still has
/// the staging name). The next consented run finds it there by identity, recovers it, and installs.
#[test]
fn a_crash_between_the_swap_and_the_rename_is_recovered() {
    let mut w = World::new("m1-crash", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let old = std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap();
    w.bundle(GOOD, "0.6.3");
    let p = w.plan();
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    place::FAULT_AFTER_SWAP.with(|f| f.set(true));
    assert!(place.swap_in(&staged, &p.found).is_err(), "stopped between the two renames");
    assert!(place.journal().is_some(), "the journal stays for recovery");
    assert_ne!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), old, "the new copy is in place");
    // Recovery alone puts the previous copy back from under the staging name.
    assert!(place.recover().unwrap());
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), old);
    assert!(place.journal().is_none());
    assert!(place.strays().is_empty(), "{:?}", place.strays());
    // And the next consented run installs cleanly.
    let p = w.plan();
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert_eq!(w.marks().any(ID), None);
}

/// Codex P1 on #213: a crash after the swap, before verify and commit, releases the lock and writes no Broken mark,
/// while the unconfirmed new copy (with a tested version) is at the target. Check 6 must refuse it until a consented
/// install recovers and passes; the Set up row reads Broken meanwhile.
#[test]
fn a_crash_after_the_swap_keeps_runs_off_until_a_passing_install() {
    use crate::providers::launch::engine_ready;
    let mut w = World::new("p1-launch", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    assert!(engine_ready(&w.home, &w.data, &w.marks()).is_ok(), "{:?}", engine_ready(&w.home, &w.data, &w.marks()));
    w.bundle(GOOD, "0.6.3");
    let p = w.plan();
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    place::FAULT_AFTER_SWAP.with(|f| f.set(true));
    assert!(place.swap_in(&staged, &p.found).is_err(), "the crash: stopped after the swap");
    drop(place);
    assert!(!installing(&w.home), "the lock is released");
    assert_eq!(w.marks().any(ID), None, "and no Broken mark was written");
    assert!(std::fs::read_to_string(w.skill().join("package.json")).unwrap().contains("0.6.3"), "the unconfirmed copy is in place");
    for _ in 0..2 {
        assert_eq!(engine_ready(&w.home, &w.data, &w.marks()).unwrap_err().code, "engine_broken");
    }
    assert!(interrupted(&w.data), "reading it never clears it");
    // The consented install recovers first, then installs and commits; runs are allowed again.
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    assert!(!interrupted(&w.data));
    assert!(engine_ready(&w.home, &w.data, &w.marks()).is_ok());
}

/// Codex P1 on #213: an installer that replaces an existing key and then fails still marks Broken after the rollback,
/// since every signature made with the old key is now invalid.
#[test]
fn a_key_replaced_by_a_failing_installer_still_marks_the_engine_broken() {
    let w = World::new("key-fail", "#!/bin/bash\nV=\"$HOME/.claude/vajra\"\nrm -f \"$V/.hmac-key\"\nprintf '%064d\\n' 1 > \"$V/.hmac-key\"\nchmod 600 \"$V/.hmac-key\"\nexit 1\n", "0.6.2");
    let v = w.vajra();
    std::fs::create_dir_all(&v).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&v, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(v.join(".hmac-key"), format!("{}\n", "a".repeat(64))).unwrap();
    std::fs::set_permissions(v.join(".hmac-key"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::Broken, Some("key_rewritten")), "{:?}", d.report);
    assert_eq!(w.marks().any(ID).as_deref(), Some("key_rewritten"));
    assert!(!w.skill().exists(), "the folder is still rolled back");
}

/// Codex P1 on #213: a crash after the new workflows and signature were written, then a retry that fails. Recovery
/// puts the workflows and signature back from the journal, so the failed retry leaves the old engine with its own.
#[test]
fn a_crash_after_signing_then_a_failed_retry_leaves_the_old_engine_whole() {
    use std::os::unix::fs::PermissionsExt;
    let mut w = World::new("p1-snap", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let wf = w.home.join(".claude/workflows/vajra-deliver.js");
    let sig = std::fs::read(w.vajra().join("manifest.sig")).unwrap();
    // The interrupted install: swapped, its "before" saved, then the new workflow and signature written; no commit.
    w.bundle(GOOD, "0.6.3");
    let p = w.plan();
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    let j = place.swap_in(&staged, &p.found).unwrap();
    let before = place::Before { workflows: [("vajra-deliver.js".to_string(), Some(std::fs::read(&wf).unwrap()))].into(), sig: Some(sig.clone()), flag: false, added: Default::default() };
    place.save_before(&j, before).unwrap();
    std::fs::write(&wf, "// deliver 0.6.3").unwrap();
    std::fs::write(w.vajra().join("manifest.sig"), "signed-by-the-interrupted-install").unwrap();
    drop(place);
    let workflows = wf.parent().unwrap();
    let writable = std::fs::metadata(workflows).unwrap().permissions();
    std::fs::set_permissions(workflows, std::fs::Permissions::from_mode(0o500)).unwrap();
    let blocked = w.manual();
    std::fs::set_permissions(workflows, writable).unwrap();
    assert_eq!(blocked, "workflows_not_writable", "the live file matches the bundle but rollback needs to write it");
    assert!(interrupted(&w.data));
    assert_eq!(std::fs::read_to_string(&wf).unwrap(), "// deliver 0.6.3");
    assert!(matches!(w.plan().plan.pin, Pin::Engine { case: "update", .. }));
    // The retry fails: the old copy comes back with its own workflow and signature.
    w.bundle("#!/bin/bash\nexit 3\n", "0.6.4");
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::RolledBack, Some("install_failed")), "{:?}", d.report);
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.2");
    assert_eq!(std::fs::read_to_string(&wf).unwrap(), "// deliver 0.6.2");
    assert_eq!(std::fs::read(w.vajra().join("manifest.sig")).unwrap(), sig, "the old engine's own signature");
    assert!(!interrupted(&w.data));
}

/// Codex P2 on #213: a crash right after an update's first journal write, before any rename. The old copy is still at
/// the target: the plan still sees the app's own copy (not a user copy), and the consented run recovers and installs.
#[test]
fn a_crash_right_after_the_first_journal_write_is_recovered() {
    let mut w = World::new("p2-staged", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    w.bundle(GOOD, "0.6.3");
    let p = w.plan();
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    place::FAULT_AFTER_JOURNAL.with(|f| f.set(true));
    assert!(place.swap_in(&staged, &p.found).is_err(), "the crash: stopped after the journal, before any rename");
    assert!(place.journal().is_some());
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.2", "the target is untouched");
    drop(place);
    assert!(matches!(w.plan_with(false), Offer::Plan(_)), "still the app's own copy, so recovery is offered");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.3");
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    assert!(place.journal().is_none());
    assert!(place.strays().is_empty(), "{:?}", place.strays());
}

/// bhishma MUST-1 on #213 (and Codex P2): a crash at each step of commit, after the install was verified. The journal
/// is Committed, so runs stay off, the plan sees the app's own new copy (a Repair, not a user copy), and the next
/// consented run rolls forward: the new copy, its workflows and its record stay, and the journal is cleared.
#[test]
fn a_crash_at_each_commit_step_rolls_forward_on_the_next_run() {
    use crate::providers::launch::engine_ready;
    for step in 1..=3u8 {
        let mut w = World::new(&format!("must1-{step}"), GOOD, "0.6.2");
        assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
        w.bundle(GOOD, "0.6.3");
        place::FAULT_COMMIT_STEP.with(|f| f.set(step));
        let d = w.run(&w.plan());
        assert_eq!((d.report.outcome, d.report.reason), (Outcome::Failed, Some("io")), "step {step}: {:?}", d.report);
        assert!(interrupted(&w.data), "step {step}: the Committed journal stays");
        assert_eq!(engine_ready(&w.home, &w.data, &w.marks()).unwrap_err().code, "engine_broken", "step {step}");
        assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.3", "step {step}: the verified copy is kept");
        let p = w.plan();
        assert!(matches!(p.plan.pin, Pin::Engine { case: "repair", .. }), "step {step}: {:?}", p.plan.pin);
        assert_eq!(w.run(&p).report.outcome, Outcome::Installed, "step {step}");
        assert!(!interrupted(&w.data), "step {step}");
        assert!(engine_ready(&w.home, &w.data, &w.marks()).is_ok(), "step {step}");
        assert_eq!(std::fs::read_to_string(w.home.join(".claude/workflows/vajra-deliver.js")).unwrap(), "// deliver 0.6.3", "step {step}");
        let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
        assert_eq!(place.record().map(|r| r.version).as_deref(), Some("0.6.3"), "step {step}");
        assert!(place.strays().is_empty(), "step {step}: {:?}", place.strays());
    }
}

/// bhishma MUST-2 on #213: an update's rollback puts the old copy back, then its record step fails. The next consented
/// run sees the folder step as done, finishes the rollback, and installs.
#[test]
fn a_failed_record_restore_is_finished_by_the_next_run() {
    let mut w = World::new("must2", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    w.bundle("#!/bin/bash\nexit 3\n", "0.6.3");
    place::FAULT_RECORD_RESTORE.with(|f| f.set(true));
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::Broken, Some("rollback_failed")), "{:?}", d.report);
    assert!(interrupted(&w.data), "the journal stays for recovery");
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.2", "the folder step finished");
    w.bundle(GOOD, "0.6.3");
    let p = w.plan();
    assert!(matches!(p.plan.pin, Pin::Engine { case: "update", .. }), "{:?}", p.plan.pin);
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert!(!interrupted(&w.data));
    assert_eq!(w.marks().any(ID), None);
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.3");
}

/// bhishma L2: an existing key that the installer replaces (a new file, or the same file rewritten) marks Broken.
#[test]
fn a_key_the_installer_replaced_marks_the_engine_broken() {
    let w = World::new("l2", "#!/bin/bash\nset -e\nV=\"$HOME/.claude/vajra\"\nrm -f \"$V/.hmac-key\"\nprintf '%064d\\n' 1 > \"$V/.hmac-key\"\nchmod 600 \"$V/.hmac-key\"\necho signed > \"$V/manifest.sig\"\n", "0.6.2");
    let v = w.vajra();
    std::fs::create_dir_all(&v).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&v, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(v.join(".hmac-key"), format!("{}\n", "a".repeat(64))).unwrap();
    std::fs::set_permissions(v.join(".hmac-key"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let d = w.run(&w.plan());
    assert_eq!(d.report.outcome, Outcome::Broken, "{:?}", d.report);
    assert_eq!(d.report.reason, Some("key_rewritten"));
    assert_eq!(w.marks().any(ID).as_deref(), Some("key_rewritten"));
}

/// bhishma L1: a previous copy whose files AND manifest were both edited (so it matches its own manifest) is kept as
/// a backup, because its manifest is not the one the app recorded.
#[test]
fn an_edited_copy_that_matches_its_own_edited_manifest_is_still_backed_up() {
    let mut w = World::new("l1", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let f = w.skill().join("scripts/vajra-campaign.sh");
    std::fs::write(&f, "my edit").unwrap();
    let m = w.skill().join("manifest.json");
    let mut man: serde_json::Value = serde_json::from_slice(&std::fs::read(&m).unwrap()).unwrap();
    let edited = sha256_hex(b"my edit");
    fn set(v: &mut serde_json::Value, path: &str, sha: &str) -> bool {
        match v {
            serde_json::Value::Object(o) => {
                if o.get("path").and_then(|p| p.as_str()) == Some(path) {
                    for k in ["sha256", "hash"] {
                        if o.contains_key(k) {
                            o.insert(k.into(), serde_json::Value::String(sha.into()));
                            return true;
                        }
                    }
                }
                if let Some(e) = o.get_mut(path) {
                    if e.is_string() {
                        *e = serde_json::Value::String(sha.into());
                        return true;
                    }
                }
                o.values_mut().any(|x| set(x, path, sha))
            }
            serde_json::Value::Array(a) => a.iter_mut().any(|x| set(x, path, sha)),
            _ => false,
        }
    }
    assert!(set(&mut man, "scripts/vajra-campaign.sh", &edited), "manifest shape: {man}");
    std::fs::write(&m, serde_json::to_vec(&man).unwrap()).unwrap();
    let root = super::super::fsat::Dir::open_path(&w.skill(), place::uid()).unwrap();
    assert!(place::unmodified(&root), "the copy matches its own edited manifest");
    w.bundle(GOOD, "0.6.3");
    let d = w.run(&w.plan());
    assert_eq!(d.report.outcome, Outcome::Installed, "{:?}", d.report);
    let backup = d.backup.expect("kept, since its manifest is not the one the app installed");
    assert_eq!(std::fs::read_to_string(w.home.join(".claude/.vajra-install").join(backup).join("scripts/vajra-campaign.sh")).unwrap(), "my edit");
}

#[test]
fn a_hanging_installer_times_out_and_is_rolled_back() {
    let w = World::new("hang", "#!/bin/bash\nsleep 60\n", "0.6.2");
    let p = w.plan();
    let tools = w.tools();
    let b = || false;
    let m = Machine { home: &w.home, data: &w.data, resources: &w.res, pin: &w.pin, tools: &tools, uid: place::uid(), busy: &b };
    let env = engine_env(&w.home, |_| None);
    let current = || None;
    let ctx = Ctx { sup: &w.sup, env: &env, marks: &w.marks(), audit: &w.data.join("audit.log"), timeout: Duration::from_secs(2), current: &current };
    let d = run(&m, &ctx, &p, &session_check(&env));
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::RolledBack, Some("install_timeout")));
    assert!(!w.skill().exists());
}

/// Codex P1 on #213: a failed install whose signature restore fails is never a clean rollback. The journal stays
/// (so runs stay off, and nothing is cleared before the signature is back), and the next consented run puts the
/// old signature back from the journal.
#[test]
fn a_failed_signature_restore_keeps_the_journal_until_the_signature_is_back() {
    use crate::providers::launch::engine_ready;
    let mut w = World::new("sig-restore", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let sig = std::fs::read(w.vajra().join("manifest.sig")).unwrap();
    let failing = "#!/bin/bash\necho signed-by-a-failing-install > \"$HOME/.claude/vajra/manifest.sig\"\nexit 3\n";
    w.bundle(failing, "0.6.3");
    super::FAULT_SIG_RESTORE.with(|f| f.set(true));
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::Broken, Some("rollback_failed")), "{:?}", d.report);
    assert!(interrupted(&w.data), "the journal is not cleared while the signature is not back");
    assert_eq!(engine_ready(&w.home, &w.data, &w.marks()).unwrap_err().code, "engine_broken");
    // The next consented run (failing again) restores the old signature from the journal and rolls back cleanly.
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::RolledBack, Some("install_failed")), "{:?}", d.report);
    assert_eq!(std::fs::read(w.vajra().join("manifest.sig")).unwrap(), sig, "the old engine's own signature");
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.2");
    assert!(!interrupted(&w.data));
}

/// Codex P2 on #213: a crash right after a rollback's own swap, with the old copy back at the target and the new copy
/// under the previous name. The next consented run finishes that rollback (instead of target_changed) and installs.
#[test]
fn a_crash_right_after_the_rollback_swap_is_finished_by_the_next_run() {
    let mut w = World::new("rb-swap", GOOD, "0.6.2");
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    w.bundle("#!/bin/bash\nexit 3\n", "0.6.3");
    place::FAULT_AFTER_ROLLBACK_SWAP.with(|f| f.set(true));
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::Broken, Some("rollback_failed")), "{:?}", d.report);
    assert!(interrupted(&w.data), "the journal stays for recovery");
    assert_eq!(std::fs::read_to_string(w.skill().join("scripts/vajra-campaign.sh")).unwrap(), "echo campaign 0.6.2", "the old copy is back");
    w.bundle(GOOD, "0.6.3");
    let p = w.plan();
    assert!(matches!(p.plan.pin, Pin::Engine { case: "update", .. }), "{:?}", p.plan.pin);
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert!(!interrupted(&w.data));
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    assert!(place.strays().is_empty(), "{:?}", place.strays());
}

/// Codex P2 on #213: a FIFO (or a link) planted as the install lock never hangs the probe that Set up and check 6
/// run, even with the gate closed. The probe returns within a bound and fails closed (an install counts as running).
#[test]
fn a_fifo_planted_as_the_lock_is_refused_without_hanging() {
    let w = World::new("fifo-lock", GOOD, "0.6.2");
    let work = w.home.join(".claude").join(place::WORK);
    std::fs::create_dir_all(&work).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&work, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock = work.join("lock");
    let c = std::ffi::CString::new(lock.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a valid path string.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let home = w.home.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(installing(&home)).unwrap());
    let busy = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("the probe must not block on a FIFO");
    assert!(busy, "a special file as the lock fails closed");
    // The install itself refuses it too, without hanging.
    let p = w.plan();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| tx.send(w.run(&p).report.outcome).unwrap());
        let out = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the install must not block on a FIFO");
        assert_eq!(out, Outcome::Failed);
    });
    std::fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(w.home.join("elsewhere"), &lock).unwrap();
    assert!(installing(&w.home), "a link as the lock fails closed");
    std::fs::remove_file(&lock).unwrap();
    assert!(!installing(&w.home), "no lock, no install");
}

#[test]
fn a_lock_name_swapped_before_the_flock_is_not_held() {
    // bhishma L2 on #311: another process renames a fresh file over the lock name between the open and the flock; a
    // second instance would lock that new file and install at the same time.
    let w = World::new("lock-swap", GOOD, "0.6.2");
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    let work = w.home.join(".claude").join(place::WORK);
    let swap = work.clone();
    BEFORE_FLOCK.with(|h| *h.borrow_mut() = Some(Box::new(move || {
        std::fs::write(swap.join("other"), "").unwrap();
        std::fs::rename(swap.join("other"), swap.join("lock")).unwrap();
    })));
    assert_eq!(lock(&place).map(drop), Err("setup_running"), "a lock on a file no longer at the name is not held");
    assert!(lock(&place).map(drop).is_ok(), "with the name left alone the lock is taken");
}

#[test]
fn a_link_in_place_of_the_install_folder_reads_as_installing() {
    // bhishma L3 on #311: the probe opened the lock by full path, so a link in place of the work folder, pointing at a
    // folder with an unheld lock, read "not installing" while the real install held its own lock.
    let w = World::new("lock-link", GOOD, "0.6.2");
    let place = Place::open(&w.home, &w.data, place::uid()).unwrap();
    let held = lock(&place).unwrap();
    let claude = w.home.join(".claude");
    let decoy = w.home.join("decoy");
    std::fs::create_dir_all(&decoy).unwrap();
    std::fs::write(decoy.join("lock"), "").unwrap();
    std::fs::rename(claude.join(place::WORK), w.home.join("moved")).unwrap();
    std::os::unix::fs::symlink(&decoy, claude.join(place::WORK)).unwrap();
    assert!(installing(&w.home), "a link as the install folder fails closed");
    std::fs::remove_file(claude.join(place::WORK)).unwrap();
    assert!(!installing(&w.home), "no install folder, no install");
    std::fs::rename(w.home.join("moved"), claude.join(place::WORK)).unwrap();
    assert!(installing(&w.home), "the held lock reads as installing");
    drop(held);
    assert!(!installing(&w.home));
}

#[test]
fn a_linked_claude_folder_is_not_an_install_running() {
    // Review P1 on #348: a dotfiles-style `.claude` link must not read as installing forever (it would block every Start).
    // The install refuses to run under a linked `.claude`, so no install can hold a lock there.
    let w = World::new("claude-link", GOOD, "0.6.2");
    let real = w.home.join("dotfiles-claude");
    std::fs::create_dir_all(real.join(place::WORK)).unwrap();
    std::fs::write(real.join(place::WORK).join("lock"), "").unwrap();
    let _ = std::fs::remove_dir_all(w.home.join(".claude"));
    std::os::unix::fs::symlink(&real, w.home.join(".claude")).unwrap();
    assert!(!installing(&w.home), "a linked .claude is not an install running");
    assert!(Place::open(&w.home, &w.data, place::uid()).is_err(), "and no install runs under one");
}
