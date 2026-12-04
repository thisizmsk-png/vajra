//! The bundled agents and skills as part of the consented engine install. Same fake-engine world as the flow tests
//! (no agent session ever runs the real installer): the fake bundle carries two agents and two skills.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::super::flow::{plan, run, session_check, Done, Machine, Offer, Prepared, Tools};
use super::super::pack::{raw_tgz, sha256_hex};
use super::super::place::{self, Place};
use super::super::{bundle, Pin as BuildPin};
use super::*;
use crate::bus::{Bus, Config};
use crate::providers::install::env::engine_env;
use crate::providers::install::marks::Marks;
use crate::providers::install::plan::Pin;
use crate::providers::install::run::{Ctx, Outcome};
use crate::sessions::Supervisor;

fn agents_missing(home: &Path, data: &Path) -> Option<MissingAgents> {
    super::agents_missing(home, data, None)
}

/// A fake installer that signs, and records which agents were there when it ran.
const GOOD: &str = "#!/bin/bash\nset -e\nV=\"$HOME/.claude/vajra\"\nmkdir -p \"$V\"\nchmod 700 \"$V\"\n[ -f \"$V/.hmac-key\" ] || { printf '%064d\\n' 0 > \"$V/.hmac-key\"; chmod 600 \"$V/.hmac-key\"; }\necho signed > \"$V/manifest.sig\"\nls \"$HOME/.claude/agents\" > \"$HOME/agents-seen\" 2>/dev/null || true\n";
const FAILS: &str = "#!/bin/bash\nexit 3\n";

struct World {
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    res: PathBuf,
    sup: Supervisor,
    pin: BuildPin,
}

impl World {
    fn new(tag: &str, installer: &str) -> World {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!("vajra-extras-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, data, res) = (root.join("home"), root.join("data"), root.join("res"));
        for d in [&root, &home, &data, &res] {
            std::fs::create_dir_all(d).unwrap();
            private(d, 0o700);
        }
        let bus = Arc::new(Bus::open(&data.join("spill"), Config::default()).unwrap());
        let mut w = World { root, home, data, res, sup: Supervisor::new(bus, None), pin: BuildPin { sha256: String::new(), version: String::new(), tree_ok: true, unpacked: 0, files: 0, release: false } };
        w.bundle(installer);
        w
    }

    fn bundle(&mut self, installer: &str) {
        let check = "#!/bin/bash\n[ \"$(cat \"$HOME/.claude/vajra/manifest.sig\" 2>/dev/null)\" = signed ]\n";
        let files: Vec<(&str, Vec<u8>, u32)> = vec![
            ("package.json", br#"{"version":"0.6.2"}"#.to_vec(), 0o644),
            ("scripts/install.sh", installer.as_bytes().to_vec(), 0o755),
            ("scripts/vajra-campaign.sh", b"echo campaign".to_vec(), 0o755),
            ("scripts/vajra-verify-work.sh", b"echo verify".to_vec(), 0o755),
            ("scripts/vajra_tasks.py", b"# tasks".to_vec(), 0o644),
            ("scripts/vajra_kb.py", b"# kb".to_vec(), 0o644),
            ("hooks/session-start.sh", check.as_bytes().to_vec(), 0o755),
            ("workflows/vajra-deliver.js", br#"const roster = ["bhima"];"#.to_vec(), 0o644),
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
        self.pin = BuildPin { sha256: sha256_hex(&tgz), version: "0.6.2".into(), tree_ok: true, unpacked, files: all.len(), release: false };
    }

    fn tools(&self) -> Tools {
        Tools { bash: "/bin/bash".into(), jq: "/bin/bash".into(), openssl: "/bin/bash".into(), clt: true }
    }

    fn plan(&self) -> Prepared {
        let tools = self.tools();
        let b = || false;
        match plan(&Machine { home: &self.home, data: &self.data, resources: &self.res, pin: &self.pin, tools: &tools, uid: place::uid(), busy: &b }) {
            Offer::Plan(p) => *p,
            Offer::Manual(r) => panic!("manual: {r}"),
        }
    }

    fn run(&self, p: &Prepared) -> Done {
        let tools = self.tools();
        let b = || false;
        let m = Machine { home: &self.home, data: &self.data, resources: &self.res, pin: &self.pin, tools: &tools, uid: place::uid(), busy: &b };
        let env = engine_env(&self.home, |k| std::env::var_os(k).filter(|_| ["USER", "LANG"].contains(&k)));
        let current = || None;
        let marks = Marks::at(&self.data);
        let ctx = Ctx { sup: &self.sup, env: &env, marks: &marks, audit: &self.data.join("audit.log"), timeout: Duration::from_secs(20), current: &current };
        let check = session_check(&env);
        run(&m, &ctx, p, &check)
    }

    fn agents(&self) -> PathBuf {
        self.home.join(".claude/agents")
    }
    fn skills(&self) -> PathBuf {
        self.home.join(".claude/skills")
    }
    fn place(&self) -> Place {
        Place::open(&self.home, &self.data, place::uid()).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn private(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn adds(p: &Prepared) -> (Vec<String>, Vec<String>) {
    match &p.plan.pin {
        Pin::Engine { agents, skills, .. } => (agents.clone(), skills.clone()),
        other => panic!("not an engine pin: {other:?}"),
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// The point of the change: one consented install leaves the agents and skills the workflows call in place, before the
/// engine's own installer runs (so its check finds them), and the consent named exactly what was added.
#[test]
fn a_fresh_install_adds_the_bundled_agents_and_skills_and_the_plan_names_them() {
    let w = World::new("fresh", GOOD);
    let p = w.plan();
    assert_eq!(adds(&p), (vec!["arjuna.md".to_string(), "bhima.md".to_string()], vec!["spec".to_string(), "testing".to_string()]));
    assert!(p.plan.notes.contains(&"adds_agents_skills"), "{:?}", p.plan.notes);
    let d = w.run(&p);
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::Installed, None), "{:?}", d.report);
    assert_eq!(std::fs::read(w.agents().join("arjuna.md")).unwrap(), b"# arjuna");
    assert_eq!(std::fs::read(w.agents().join("bhima.md")).unwrap(), b"# bhima");
    assert_eq!(std::fs::read(w.skills().join("spec/SKILL.md")).unwrap(), b"# spec");
    assert_eq!(std::fs::read(w.skills().join("testing/SKILL.md")).unwrap(), b"# testing");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(w.skills().join("spec/scripts/run.sh")).unwrap().permissions().mode() & 0o777, 0o755, "a script keeps its mode");
    assert_eq!(std::fs::metadata(w.skills().join("spec")).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(std::fs::read_to_string(w.home.join("agents-seen")).unwrap(), "arjuna.md\nbhima.md\n", "the agents were there when the installer ran");
    assert!(w.place().strays().is_empty(), "nothing left in the work area: {:?}", w.place().strays());
    // Installed again: nothing is missing, so the plan adds nothing and says so in its hash.
    let again = w.plan();
    assert_eq!(adds(&again), (Vec::new(), Vec::new()));
    assert!(!again.plan.notes.contains(&"adds_agents_skills"));
    assert_ne!(again.plan.hash, p.plan.hash);
}

/// Add what is absent, replace nothing: the user's own agent and skill of the same names are byte for byte untouched,
/// and are not in what the consent names.
#[test]
fn an_agent_or_skill_the_user_already_has_is_never_replaced() {
    let w = World::new("keep", GOOD);
    std::fs::create_dir_all(w.agents()).unwrap();
    std::fs::write(w.agents().join("arjuna.md"), "my own arjuna").unwrap();
    std::fs::create_dir_all(w.skills().join("spec")).unwrap();
    std::fs::write(w.skills().join("spec/SKILL.md"), "my own spec").unwrap();
    let p = w.plan();
    assert_eq!(adds(&p), (vec!["bhima.md".to_string()], vec!["testing".to_string()]));
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert_eq!(std::fs::read_to_string(w.agents().join("arjuna.md")).unwrap(), "my own arjuna");
    assert_eq!(std::fs::read_to_string(w.skills().join("spec/SKILL.md")).unwrap(), "my own spec");
    assert_eq!(names(&w.skills().join("spec")), ["SKILL.md"], "nothing was merged into the user's skill");
    assert_eq!(std::fs::read(w.agents().join("bhima.md")).unwrap(), b"# bhima");
    assert!(w.skills().join("testing/SKILL.md").is_file());
}

#[test]
fn a_read_only_agents_folder_is_excluded_from_the_install_plan() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new("read-only-agents", GOOD);
    std::fs::create_dir_all(w.agents()).unwrap();
    std::fs::set_permissions(w.agents(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let blocked = w.plan();
    std::fs::set_permissions(w.agents(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(adds(&blocked).0.is_empty());
    assert_eq!(adds(&w.plan()).0, ["arjuna.md", "bhima.md"]);
}

/// A failed install is rolled back exactly: what it added is gone, what the user had stays.
#[test]
fn a_failed_install_takes_away_exactly_what_it_added() {
    let w = World::new("undo", FAILS);
    std::fs::create_dir_all(w.agents()).unwrap();
    std::fs::write(w.agents().join("arjuna.md"), "my own arjuna").unwrap();
    std::fs::write(w.agents().join("notes.md"), "mine").unwrap();
    std::fs::create_dir_all(w.skills().join("mine")).unwrap();
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::RolledBack, Some("install_failed")), "{:?}", d.report);
    assert_eq!(names(&w.agents()), ["arjuna.md", "notes.md"]);
    assert_eq!(std::fs::read_to_string(w.agents().join("arjuna.md")).unwrap(), "my own arjuna");
    assert_eq!(names(&w.skills()), ["mine"], "the engine and both added skills are gone");
    assert!(w.place().strays().is_empty(), "{:?}", w.place().strays());
}

/// A failure right after everything was placed is undone the same way.
#[test]
fn a_failure_after_placing_is_undone() {
    let w = World::new("fault", GOOD);
    FAULT_AFTER_PLACE.with(|f| f.set(true));
    let d = w.run(&w.plan());
    assert_eq!(d.report.outcome, Outcome::RolledBack, "{:?}", d.report);
    assert!(names(&w.agents()).is_empty(), "{:?}", names(&w.agents()));
    assert!(names(&w.skills()).is_empty(), "{:?}", names(&w.skills()));
    assert!(w.place().strays().is_empty(), "{:?}", w.place().strays());
}

/// A crash after the agents and skills were placed (the journal names them): the next consented run takes them away
/// before it does anything else, so a retry that then fails leaves nothing behind.
#[test]
fn a_crash_after_placing_is_recovered_by_the_next_consented_run() {
    let mut w = World::new("crash", GOOD);
    let p = w.plan();
    {
        let place = w.place();
        let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
        let j = place.swap_in(&staged, &p.found).unwrap();
        let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
        place.save_before(&j, place::Before { workflows: [("vajra-deliver.js".to_string(), None)].into(), sig: None, flag: false, added: added.clone() }).unwrap();
        super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
        assert!(w.agents().join("arjuna.md").is_file() && w.skills().join("spec/SKILL.md").is_file());
    }
    w.bundle(FAILS);
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::RolledBack, Some("install_failed")), "{:?}", d.report);
    assert!(names(&w.agents()).is_empty(), "{:?}", names(&w.agents()));
    assert!(names(&w.skills()).is_empty(), "{:?}", names(&w.skills()));
    assert!(w.place().strays().is_empty(), "{:?}", w.place().strays());
}

/// The retry consent describes the state recovery leaves, rather than the interrupted placement.
#[test]
fn a_successful_crash_retry_restores_all_consented_extras() {
    let w = World::new("crash-success", GOOD);
    let p = w.plan();
    let place = w.place();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    let j = place.swap_in(&staged, &p.found).unwrap();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    place.save_before(&j, place::Before { workflows: [("vajra-deliver.js".to_string(), None)].into(), sig: None, flag: false, added: added.clone() }).unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    let retry = w.plan();
    assert_eq!(adds(&retry), adds(&p), "recovery-owned additions must be included in consent");
    assert_eq!(w.run(&retry).report.outcome, Outcome::Installed);
    assert_eq!(std::fs::read(w.agents().join("arjuna.md")).unwrap(), b"# arjuna");
    assert_eq!(std::fs::read(w.agents().join("bhima.md")).unwrap(), b"# bhima");
    assert_eq!(std::fs::read(w.skills().join("spec/SKILL.md")).unwrap(), b"# spec");
    assert_eq!(std::fs::read(w.skills().join("testing/SKILL.md")).unwrap(), b"# testing");
    assert!(place.journal().is_none());
}

#[test]
fn crash_recovery_preserves_changed_skill_trees_and_finishes() {
    for (installer, outcome) in [(GOOD, Outcome::Installed), (FAILS, Outcome::RolledBack)] {
        for change in ["edit", "add", "remove", "link", "empty-dir", "pycache"] {
            let w = World::new(&format!("crash-changed-{change}-{outcome:?}"), installer);
            let p = w.plan();
            let place = w.place();
            let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
            let j = place.swap_in(&staged, &p.found).unwrap();
            let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
            place.save_before(&j, place::Before { workflows: [("vajra-deliver.js".to_string(), None)].into(), sig: None, flag: false, added: added.clone() }).unwrap();
            super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
            let root = w.skills().join("spec");
            match change {
                "edit" => std::fs::write(root.join("SKILL.md"), "my edits").unwrap(),
                "add" => std::fs::write(root.join("notes.md"), "my notes").unwrap(),
                "remove" => std::fs::remove_file(root.join("SKILL.md")).unwrap(),
                "link" => {
                    std::fs::remove_file(root.join("SKILL.md")).unwrap();
                    std::fs::write(w.root.join("outside"), "outside").unwrap();
                    std::os::unix::fs::symlink(w.root.join("outside"), root.join("SKILL.md")).unwrap();
                }
                "empty-dir" => std::fs::create_dir(root.join("notes")).unwrap(),
                "pycache" => {
                    std::fs::create_dir(root.join("__pycache__")).unwrap();
                    std::fs::write(root.join("__pycache__/cached.pyc"), b"user cache").unwrap();
                }
                _ => unreachable!(),
            }
            let retry = w.plan();
            assert!(!adds(&retry).1.contains(&"spec".to_string()), "a changed skill is not a recovery-owned addition");
            let d = w.run(&retry);
            assert_eq!(d.report.outcome, outcome, "{change}: {:?}", d.report);
            assert!(place.journal().is_none(), "completed recovery clears the journal");
            assert_eq!(d.kept_skills, ["spec"], "the result names the user-owned folder");
            assert_eq!(w.run(&w.plan()).report.outcome, outcome, "a later install is not blocked");
            assert!(root.is_dir(), "{change}: preserve the changed directory");
            match change {
                "edit" => assert_eq!(std::fs::read(root.join("SKILL.md")).unwrap(), b"my edits"),
                "add" => assert_eq!(std::fs::read(root.join("notes.md")).unwrap(), b"my notes"),
                "remove" => assert!(!root.join("SKILL.md").exists()),
                "link" => assert!(root.join("SKILL.md").is_symlink()),
                "empty-dir" => assert!(root.join("notes").is_dir()),
                "pycache" => assert_eq!(std::fs::read(root.join("__pycache__/cached.pyc")).unwrap(), b"user cache"),
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn a_legacy_journal_cannot_authorise_removing_a_placed_skill_without_content_evidence() {
    let w = World::new("legacy-journal", GOOD);
    let p = w.plan();
    let place = w.place();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    let mut json = serde_json::to_value(&added).unwrap();
    for skill in json["skills"].as_array_mut().unwrap() {
        skill.as_object_mut().unwrap().remove("contents");
    }
    let legacy: Added = serde_json::from_value(json).unwrap();
    let mut kept = Kept::default();
    assert!(remove(&place.claude, &place.skills, &place.work, place::uid(), &legacy, &mut kept));
    assert_eq!(kept.skills, ["spec", "testing"]);
    assert_eq!(std::fs::read(w.skills().join("spec/SKILL.md")).unwrap(), b"# spec");
    assert_eq!(std::fs::read(w.skills().join("testing/SKILL.md")).unwrap(), b"# testing");
}

#[test]
fn a_skill_created_by_the_owner_after_staging_is_only_reported_for_this_recovery() {
    let w = World::new("crash-owner-skill", GOOD);
    let p = w.plan();
    let place = w.place();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    let journal = place.swap_in(&staged, &p.found).unwrap();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    place.save_before(&journal, place::Before { workflows: Default::default(), sig: None, flag: false, added }).unwrap();

    let skill = w.skills().join("spec");
    std::fs::create_dir(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "my own spec").unwrap();
    let d = w.run(&w.plan());
    assert_eq!(d.report.outcome, Outcome::Installed);
    assert_eq!(d.kept_skills, ["spec"]);
    assert_eq!(std::fs::read_to_string(skill.join("SKILL.md")).unwrap(), "my own spec");
    assert!(placed_states(&w).is_empty());

    std::fs::remove_dir_all(skill).unwrap();
    assert_eq!(adds(&w.plan()).1, ["spec"]);
}

#[test]
fn recovery_distinguishes_completed_skill_renames_from_collisions_before_the_snapshot() {
    use super::super::placed;

    for attempt_collision in [false, true] {
        let w = World::new(&format!("crash-placement-evidence-{attempt_collision}"), GOOD);
        let p = w.plan();
        let place = w.place();
        let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
        let journal = place.swap_in(&staged, &p.found).unwrap();
        let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
        place.save_before(&journal, place::Before { workflows: Default::default(), sig: None, flag: false, added: added.clone() }).unwrap();

        let other = w.skills().join("testing");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("SKILL.md"), "my own testing").unwrap();
        if attempt_collision {
            super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
        } else {
            let spec = &added.skills[0];
            assert_eq!(spec.name, "spec");
            place.work.rename(&spec.staged, &place.skills, &spec.name, Rename::Exclusive).unwrap();
        }
        let spec = w.skills().join("spec");
        std::fs::rename(&spec, w.root.join("original-spec")).unwrap();
        std::fs::create_dir(&spec).unwrap();
        std::fs::write(spec.join("SKILL.md"), "my replacement").unwrap();

        let record = w.data.join(placed::FILE);
        std::fs::create_dir(&record).unwrap();
        assert_eq!(w.run(&w.plan()).report.reason, Some("rollback_failed"));
        std::fs::remove_dir(&record).unwrap();
        let done = w.run(&w.plan());
        assert_eq!(done.report.outcome, Outcome::Installed);
        assert_eq!(done.kept_skills, ["spec", "testing"]);
        assert_eq!(placed_states(&w), [("skill", "spec".to_string(), "changed")]);
        assert_eq!(std::fs::read_to_string(other.join("SKILL.md")).unwrap(), "my own testing");

        std::fs::remove_dir_all(spec).unwrap();
        std::fs::remove_dir_all(other).unwrap();
        assert_eq!(adds(&w.plan()).1, ["testing"]);
    }
}

#[test]
fn rollback_reports_an_identical_replacement_until_the_owner_acknowledges_it() {
    use super::super::placed::{self, Which};

    let installer = r#"#!/bin/bash
set -e
skill="$HOME/.claude/skills/spec"
test -f "$skill/SKILL.md"
cp "$HOME/../data/engine_journal.json" "$HOME/journal-at-launch"
mv "$skill" "$HOME/original-spec"
cp -R "$HOME/original-spec" "$skill"
exit 3
"#;
    let w = World::new("failed-installer-replaced-skill", installer);
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason, d.report.exit), (Outcome::RolledBack, Some("install_failed"), Some(3)));
    assert_eq!(d.kept_skills, ["spec"]);
    let skill = w.skills().join("spec");
    assert_eq!(std::fs::read_to_string(skill.join("SKILL.md")).unwrap(), "# spec");
    assert_eq!(placed_states(&w), [("skill", "spec".to_string(), "changed")]);
    let at_launch: place::Journal = serde_json::from_slice(&std::fs::read(w.home.join("journal-at-launch")).unwrap()).unwrap();
    assert_eq!(at_launch.phase, place::Phase::Swapped);
    assert!(at_launch.placements.unwrap().skills.contains_key("spec"));
    assert!(placed::decide(&w.data, Which::Skill, "spec", true).unwrap());
    assert!(placed_states(&w).is_empty());
    std::fs::remove_dir_all(skill).unwrap();
    assert!(!adds(&w.plan()).1.contains(&"spec".to_string()));
}

#[test]
fn a_user_agent_installed_after_a_crash_survives_a_failed_retry_even_with_identical_bytes() {
    let mut w = World::new("crash-user-agent", GOOD);
    let p = w.plan();
    let place = w.place();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    let j = place.swap_in(&staged, &p.found).unwrap();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    place.save_before(&j, place::Before { workflows: [("vajra-deliver.js".to_string(), None)].into(), sig: None, flag: false, added }).unwrap();
    assert!(place.strays().is_empty(), "journal-owned staging is not a stray");
    std::fs::create_dir_all(w.agents()).unwrap();
    std::fs::write(w.agents().join("arjuna.md"), b"# arjuna").unwrap();
    w.bundle(FAILS);
    let retry = w.plan();
    let d = w.run(&retry);
    assert_eq!(d.report.outcome, Outcome::RolledBack, "{:?}", d.report);
    assert_eq!(std::fs::read(w.agents().join("arjuna.md")).unwrap(), b"# arjuna", "the user owns this identical file");
    assert!(!adds(&retry).0.contains(&"arjuna.md".to_string()), "the consent must not claim a user-owned file");
    assert!(w.place().strays().is_empty(), "unused staged agents are discarded");
}

#[test]
fn an_identical_agent_appearing_after_staging_is_never_owned_by_rollback() {
    let w = World::new("agent-placement-race", GOOD);
    let p = w.plan();
    let place = w.place();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    std::fs::create_dir_all(w.agents()).unwrap();
    std::fs::write(w.agents().join("arjuna.md"), b"# arjuna").unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    let mut kept = Kept::default();
    assert!(remove(&place.claude, &place.skills, &place.work, place::uid(), &added, &mut kept));
    assert_eq!(std::fs::read(w.agents().join("arjuna.md")).unwrap(), b"# arjuna");
    assert!(kept.agents.is_empty(), "a file that was never this install's is not reported as kept");
    assert!(place.strays().is_empty(), "unused staged agents are discarded");
}

#[test]
fn a_hash_only_legacy_agent_journal_cannot_authorise_unlinking_an_identical_file() {
    let w = World::new("legacy-agent", GOOD);
    let p = w.plan();
    let place = w.place();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    let mut json = serde_json::to_value(&added).unwrap();
    for (name, bytes) in &p.shipped.agents {
        json["agents"][name] = sha256_hex(bytes).into();
    }
    let legacy: Added = serde_json::from_value(json).unwrap();
    assert!(remove(&place.claude, &place.skills, &place.work, place::uid(), &legacy, &mut Kept::default()));
    assert_eq!(std::fs::read(w.agents().join("arjuna.md")).unwrap(), b"# arjuna");
    assert_eq!(std::fs::read(w.agents().join("bhima.md")).unwrap(), b"# bhima");
}

#[test]
fn an_unchanged_skill_that_cannot_be_removed_still_reports_failed_rollback() {
    let w = World::new("unchanged-removal-failed", GOOD);
    let p = w.plan();
    let place = w.place();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    private(&w.skills(), 0o555);
    let mut kept = Kept::default();
    let complete = remove(&place.claude, &place.skills, &place.work, place::uid(), &added, &mut kept);
    private(&w.skills(), 0o755);
    assert!(!complete, "an unchanged tree's failed removal is a rollback failure");
    assert!(kept.skills.is_empty() && kept.agents.is_empty(), "not a changed user-owned folder");
    assert!(w.skills().join("spec/SKILL.md").is_file());
}

/// A crash between staging and placing leaves the staged skills in the work area: recovery removes them too.
#[test]
fn a_crash_before_placing_leaves_no_staged_skill_behind() {
    let w = World::new("staged", GOOD);
    let p = w.plan();
    {
        let place = w.place();
        let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
        let j = place.swap_in(&staged, &p.found).unwrap();
        let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
        place.save_before(&j, place::Before { workflows: [("vajra-deliver.js".to_string(), None)].into(), sig: None, flag: false, added }).unwrap();
        assert!(place.strays().is_empty(), "a staged skill the journal names is not a leftover: {:?}", place.strays());
    }
    let d = w.run(&w.plan());
    assert_eq!(d.report.outcome, Outcome::Installed, "{:?}", d.report);
    assert!(w.skills().join("spec/SKILL.md").is_file());
    assert!(w.place().strays().is_empty(), "{:?}", w.place().strays());
}

/// Rollback removes only what is still what the install wrote: an agent edited since, or a skill folder replaced
/// since, is someone else's now and stays.
#[test]
fn removal_leaves_anything_that_changed_since_it_was_placed() {
    let w = World::new("changed", GOOD);
    let p = w.plan();
    let place = w.place();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    std::fs::write(w.agents().join("arjuna.md"), "edited since").unwrap();
    std::fs::remove_dir_all(w.skills().join("spec")).unwrap();
    std::fs::create_dir_all(w.skills().join("spec")).unwrap();
    std::fs::write(w.skills().join("spec/SKILL.md"), "replaced since").unwrap();
    let mut kept = Kept::default();
    assert!(remove(&place.claude, &place.skills, &place.work, place::uid(), &added, &mut kept));
    assert_eq!(kept.agents, ["arjuna.md"]);
    assert_eq!(kept.skills, ["spec"], "the rollback notice includes the replacement folder");
    assert_eq!(names(&w.agents()), ["arjuna.md"]);
    assert_eq!(std::fs::read_to_string(w.agents().join("arjuna.md")).unwrap(), "edited since");
    assert_eq!(names(&w.skills()), ["spec"]);
    assert_eq!(std::fs::read_to_string(w.skills().join("spec/SKILL.md")).unwrap(), "replaced since");
}

/// An agents folder that is a link is the user's to manage: the install writes nothing through it, adds no agents,
/// and still installs the engine. An agent name that is a link is never written through either.
#[test]
fn nothing_is_written_through_a_link() {
    let w = World::new("link", GOOD);
    let elsewhere = w.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(w.home.join(".claude")).unwrap();
    private(&w.home.join(".claude"), 0o700);
    std::os::unix::fs::symlink(&elsewhere, w.agents()).unwrap();
    let p = w.plan();
    assert_eq!(adds(&p).0, Vec::<String>::new(), "no agents are added to a folder the user manages");
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert!(names(&elsewhere).is_empty(), "{:?}", names(&elsewhere));

    let w = World::new("link-name", GOOD);
    let target = w.root.join("target.md");
    std::fs::write(&target, "outside").unwrap();
    std::fs::create_dir_all(w.agents()).unwrap();
    std::os::unix::fs::symlink(&target, w.agents().join("arjuna.md")).unwrap();
    let p = w.plan();
    assert_eq!(adds(&p).0, ["bhima.md"], "a name that is taken, even by a link, is not added");
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "outside");
}

/// Only plain agent files and skill folders are picked from the bundle: nothing nested under the agents folder,
/// nothing hidden, and never a skill named like the engine's own folder.
#[test]
fn only_plain_agents_and_skills_are_shipped() {
    let file = |name: &str| bundle::File { name: name.to_string(), mode: 0o644, bytes: b"x".to_vec() };
    let engine = Engine {
        files: ["bundled-agents/arjuna.md", "bundled-agents/sub/x.md", "bundled-agents/.hidden.md", "bundled-agents/notes.txt", "bundled-skills/spec/SKILL.md", "bundled-skills/vajra/SKILL.md", "bundled-skills/.x/SKILL.md", "bundled-skills/loose.md", "scripts/install.sh"].into_iter().map(file).collect(),
        manifest: Default::default(),
        version: "0.6.2".into(),
    };
    let s = shipped(&engine);
    assert_eq!(s.agents.keys().collect::<Vec<_>>(), ["arjuna.md"]);
    assert_eq!(s.skills.keys().collect::<Vec<_>>(), ["spec"]);
}

/// The Set up list's count follows links, so a user who keeps the agents folder elsewhere is not told they are missing.
#[test]
fn the_absent_count_follows_links() {
    let w = World::new("count", GOOD);
    let all = || ["arjuna.md".to_string(), "bhima.md".to_string()];
    assert_eq!(agents_absent(&w.home, all()).len(), 2);
    let elsewhere = w.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("arjuna.md"), "x").unwrap();
    std::fs::create_dir_all(w.home.join(".claude")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, w.agents()).unwrap();
    assert_eq!(agents_absent(&w.home, all()), ["bhima.md"]);
}

/// What the Set up list reports: unknown with no engine, the count the installed engine's own agents are short by
/// after install it is zero. An acknowledged removal counts as missing and still has a targeted restore action.
#[test]
fn the_setup_list_count_is_unknown_without_an_engine_and_zero_after_an_install() {
    let w = World::new("setup-count", GOOD);
    assert_eq!(agents_missing(&w.home, &w.data), None);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    assert_eq!(agents_missing(&w.home, &w.data), Some(MissingAgents::default()));
    std::fs::remove_file(w.agents().join("bhima.md")).unwrap();
    std::fs::remove_dir_all(w.skills().join("spec")).unwrap();
    use super::super::placed::{self, Which};
    assert!(placed::decide(&w.data, Which::Agent, "bhima.md", true).unwrap());
    assert_eq!(agents_missing(&w.home, &w.data), Some(MissingAgents { count: 1, restore: vec!["bhima.md".into()], required_restore: vec!["bhima.md".into()], ..MissingAgents::default() }));
    assert!(!placed_states(&w).iter().any(|(_, name, _)| name == "bhima.md"));
    let update = w.plan();
    assert!(adds(&update).0.is_empty(), "a deleted agent is not re-offered on the next install");
    assert_eq!(w.run(&update).report.outcome, Outcome::Installed);
    assert!(!w.agents().join("bhima.md").exists());
    // The installed listing is incomplete, but the workflow still needs the recorded agent.
    std::fs::remove_dir_all(w.skills().join("vajra/bundled-agents")).unwrap();
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    assert!(placed::decide(&w.data, Which::Agent, "arjuna.md", true).unwrap());
    let before_offer = w.plan();
    assert!(adds(&before_offer).0.is_empty());
    let before = super::agents_missing(&w.home, &w.data, Some(&before_offer.shipped)).unwrap();
    assert_eq!(before.count, 1);
    assert_eq!(before.required_restore, ["bhima.md"]);

    assert!(placed::decide(&w.data, Which::Agent, "bhima.md", false).unwrap());
    let reloaded = super::agents_missing(&w.home, &w.data, Some(&before_offer.shipped)).unwrap();
    assert_eq!(reloaded.count, 1);
    assert!(reloaded.required_restore.is_empty());
    let repair = w.plan();
    assert_ne!(repair.plan.hash, before_offer.plan.hash);
    assert_eq!(adds(&repair).0, ["bhima.md"]);
    assert!(adds(&repair).1.is_empty());
    assert_eq!(w.run(&repair).report.outcome, Outcome::Installed);
    assert!(w.agents().join("bhima.md").is_file());
    assert!(!w.agents().join("arjuna.md").exists());
    let repaired = super::agents_missing(&w.home, &w.data, Some(&repair.shipped)).unwrap();
    assert_eq!(repaired.count, 0);
    assert_eq!(repaired.restore, ["arjuna.md"]);
    assert!(!w.skills().join("spec").exists());
}

#[test]
fn acknowledged_optional_agent_stays_restorable_without_blocking_welcome() {
    let w = World::new("optional-agent", GOOD);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    assert!(placed::decide(&w.data, placed::Which::Agent, "arjuna.md", true).unwrap());
    assert_eq!(agents_missing(&w.home, &w.data), Some(MissingAgents { restore: vec!["arjuna.md".into()], ..MissingAgents::default() }));
}

#[test]
fn saved_vajra_workflows_can_make_an_acknowledged_agent_required() {
    let w = World::new("saved-workflow-agent", GOOD);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    assert!(placed::decide(&w.data, placed::Which::Agent, "arjuna.md", true).unwrap());
    let workflows = w.home.join(".claude/workflows");
    std::fs::write(workflows.join("personal.js"), "agentType: 'arjuna'").unwrap();
    assert_eq!(agents_missing(&w.home, &w.data).unwrap().count, 0);
    std::fs::write(workflows.join("vajra-deliver.js"), "agentType: 'arjuna'").unwrap();
    let active = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(active.count, 1);
    assert_eq!(active.required_restore, ["arjuna.md"]);
    assert_eq!(active.restore, ["arjuna.md"]);
}

#[test]
fn linked_saved_workflows_count_dependencies_without_allowing_repair_writes() {
    let w = World::new("linked-saved-workflow", GOOD);
    let install = w.plan();
    assert_eq!(w.run(&install).report.outcome, Outcome::Installed);
    let workflow = w.home.join(".claude/workflows/vajra-deliver.js");
    let dotfiles = w.home.join("dotfiles");
    std::fs::create_dir(&dotfiles).unwrap();
    let target = dotfiles.join("deliver.js");
    std::fs::rename(&workflow, &target).unwrap();
    std::os::unix::fs::symlink("../../dotfiles/deliver.js", &workflow).unwrap();
    let retired = workflow.with_file_name("vajra-retired.js");
    std::os::unix::fs::symlink("../../dotfiles/retired.js", &retired).unwrap();
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    assert!(placed::decide(&w.data, placed::Which::Agent, "arjuna.md", true).unwrap());
    let optional = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(optional.count, 0);
    assert!(optional.required_restore.is_empty());
    assert_eq!(optional.restore, ["arjuna.md"]);

    std::fs::create_dir(dotfiles.join("retired.js")).unwrap();
    assert_eq!(agents_missing(&w.home, &w.data).unwrap().required_restore, ["arjuna.md"]);
    std::fs::remove_dir(dotfiles.join("retired.js")).unwrap();
    std::fs::write(&target, "agentType: 'arjuna'").unwrap();
    let required = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(required.count, 1);
    assert_eq!(required.required_restore, ["arjuna.md"]);
    let destination = Place::open_existing(&w.home, &w.data, place::uid()).unwrap();
    assert_eq!(destination.workflows_snapshot(place::uid(), &install.want), Err("workflows_link"));
}

#[test]
fn linked_saved_workflow_directory_keeps_optional_removals_unblocked() {
    let w = World::new("linked-saved-workflows-dir", GOOD);
    let install = w.plan();
    assert_eq!(w.run(&install).report.outcome, Outcome::Installed);
    let workflows = w.home.join(".claude/workflows");
    let physical = w.home.join("dotfiles/workflows");
    std::fs::create_dir(physical.parent().unwrap()).unwrap();
    std::fs::rename(&workflows, &physical).unwrap();
    std::os::unix::fs::symlink("../dotfiles/workflows", &workflows).unwrap();
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    assert!(placed::decide(&w.data, placed::Which::Agent, "arjuna.md", true).unwrap());
    let optional = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(optional.count, 0);
    assert_eq!(optional.restore, ["arjuna.md"]);
    assert!(optional.required_restore.is_empty());

    std::fs::write(physical.join("vajra-deliver.js"), "agentType: 'arjuna'").unwrap();
    let required = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(required.count, 1);
    assert_eq!(required.required_restore, ["arjuna.md"]);
    let destination = Place::open_existing(&w.home, &w.data, place::uid()).unwrap();
    assert_eq!(destination.workflows_snapshot(place::uid(), &install.want), Err("not_writable"));
}

#[test]
fn linked_claude_configuration_counts_only_required_agent_removals() {
    let w = World::new("linked-claude-agents", GOOD);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let configured = w.home.join(".claude");
    let physical = w.home.join("real-claude");
    std::fs::rename(&configured, &physical).unwrap();
    std::os::unix::fs::symlink("real-claude", &configured).unwrap();
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    assert!(placed::decide(&w.data, placed::Which::Agent, "arjuna.md", true).unwrap());

    let optional = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(optional.count, 0);
    assert_eq!(optional.manual_restore, ["arjuna.md"]);
    assert!(optional.required_manual_restore.is_empty());
    assert!(optional.restore.is_empty());
    assert!(!engine_allows_placement_repair(&w.home, &w.data));

    let workflow = physical.join("workflows/vajra-deliver.js");
    std::fs::write(&workflow, "agentType: 'arjuna'").unwrap();
    let required = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(required.count, 1);
    assert_eq!(required.required_manual_restore, ["arjuna.md"]);
}

#[test]
fn linked_agents_folder_routes_required_removals_to_manual_restore() {
    let w = World::new("linked-agents-folder", GOOD);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let target = w.home.join("real-agents");
    std::fs::rename(w.agents(), &target).unwrap();
    std::os::unix::fs::symlink(&target, w.agents()).unwrap();
    for name in ["arjuna.md", "bhima.md"] {
        std::fs::remove_file(target.join(name)).unwrap();
        assert!(placed::decide(&w.data, placed::Which::Agent, name, true).unwrap());
    }
    assert_eq!(
        agents_missing(&w.home, &w.data),
        Some(MissingAgents {
            count: 1,
            manual_restore: vec!["arjuna.md".into(), "bhima.md".into()],
            required_manual_restore: vec!["bhima.md".into()],
            ..MissingAgents::default()
        }),
    );
    assert!(adds(&w.plan()).0.is_empty());
    assert!(placed::load(&w.data).agents.contains_key("bhima.md"));
}

#[test]
fn linked_skills_folder_counts_only_required_agent_removals() {
    let w = World::new("linked-skills-folder", GOOD);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let physical_skills = w.home.join("real-skills");
    std::fs::rename(w.skills(), &physical_skills).unwrap();
    std::os::unix::fs::symlink(&physical_skills, w.skills()).unwrap();

    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    assert!(placed::decide(&w.data, placed::Which::Agent, "arjuna.md", true).unwrap());
    let optional = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(optional.count, 0);
    assert_eq!(optional.manual_restore, ["arjuna.md"]);
    assert!(optional.required_manual_restore.is_empty());

    std::fs::remove_file(w.agents().join("bhima.md")).unwrap();
    let required = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(required.count, 1);
    assert_eq!(required.required_manual_restore, ["bhima.md"]);
    assert!(required.restore.is_empty());
    assert!(!engine_allows_placement_repair(&w.home, &w.data));
}

#[test]
fn switching_to_a_linked_checkout_counts_only_required_agent_removals() {
    let w = World::new("linked-checkout-agents", GOOD);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let installed = w.skills().join("vajra");
    let checkout = w.home.join("checkout");
    std::fs::rename(&installed, &checkout).unwrap();
    std::os::unix::fs::symlink("../../checkout", &installed).unwrap();
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    assert!(placed::decide(&w.data, placed::Which::Agent, "arjuna.md", true).unwrap());
    let optional = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(optional.count, 0);
    assert_eq!(optional.manual_restore, ["arjuna.md"]);
    assert!(optional.required_manual_restore.is_empty());

    let real_projects = w.home.join("real-projects");
    std::fs::create_dir(&real_projects).unwrap();
    let physical_checkout = real_projects.join("checkout");
    std::fs::rename(&checkout, &physical_checkout).unwrap();
    std::os::unix::fs::symlink(&real_projects, w.home.join("Projects")).unwrap();
    std::fs::remove_file(&installed).unwrap();
    std::os::unix::fs::symlink("../../Projects/checkout", &installed).unwrap();
    assert_eq!(agents_missing(&w.home, &w.data), Some(optional));

    std::fs::remove_file(w.agents().join("bhima.md")).unwrap();
    let missing = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(missing.count, 1);
    assert_eq!(missing.manual_restore, ["arjuna.md", "bhima.md"]);
    assert_eq!(missing.required_manual_restore, ["bhima.md"]);
    assert!(missing.restore.is_empty());
    assert!(placed::load(&w.data).agents.contains_key("bhima.md"));

    let workflow = physical_checkout.join("workflows/vajra-deliver.js");
    let linked_workflow = w.home.join("workflow.js");
    std::fs::rename(&workflow, &linked_workflow).unwrap();
    std::os::unix::fs::symlink(&linked_workflow, &workflow).unwrap();
    let unreadable = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(unreadable.count, 2);
    assert_eq!(unreadable.manual_restore, ["arjuna.md", "bhima.md"]);
}

#[test]
fn repair_passes_only_intentionally_omitted_agents_to_installer_guidance() {
    use super::super::placed::{self, Which};

    let installer = format!("{GOOD}\nprintf '%s' \"${{VAJRA_DESKTOP_OMITTED_AGENTS-unset}}\" > \"$HOME/installer-omissions\"\n");
    let w = World::new("repair-agent-guidance", &installer);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    std::fs::remove_file(w.agents().join("bhima.md")).unwrap();
    assert!(placed::decide(&w.data, Which::Agent, "bhima.md", false).unwrap());

    let repair = w.plan();
    assert_eq!(adds(&repair).0, ["bhima.md"]);
    assert_eq!(w.run(&repair).report.outcome, Outcome::Installed);
    assert_eq!(std::fs::read_to_string(w.home.join("installer-omissions")).unwrap(), "arjuna.md");
    assert!(!w.agents().join("arjuna.md").exists());
    assert!(w.agents().join("bhima.md").is_file());
}

#[test]
fn repair_plan_survives_replacement_before_either_placement_record_check() {
    use super::super::{fsat, placed};

    fn replace(path: &std::path::Path) {
        if path.file_name() == Some(placed::FILE.as_ref()) {
            fsat::OPEN_REGULAR_PROBE.with(|hook| hook.set(None));
            std::fs::rename(path.with_extension("replacement"), path).unwrap();
        }
    }

    let w = World::new("placement-record-replaced", GOOD);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    let expected = w.plan();
    assert!(adds(&expected).0.is_empty());
    let path = w.data.join(placed::FILE);
    let mut replacement = placed::load(&w.data);
    for before_validation in [false, true] {
        replacement.agents.get_mut("bhima.md").unwrap().mine = before_validation;
        std::fs::write(path.with_extension("replacement"), serde_json::to_vec(&replacement).unwrap()).unwrap();
        fsat::OPEN_REGULAR_PROBE.with(|hook| hook.set(Some(if before_validation {
            |path, verified| { if !verified { replace(path); } }
        } else {
            |path, verified| { if verified { replace(path); } }
        })));
        let retry = w.plan();
        assert!(!path.with_extension("replacement").exists());
        assert_eq!(retry.plan.hash, expected.plan.hash);
        assert!(adds(&retry).0.is_empty());
    }
}

fn placed_states(w: &World) -> Vec<(&'static str, String, &'static str)> {
    super::super::placed::status(&w.home, &w.data).into_iter().map(|i| (i.kind, i.name, i.state)).collect()
}

#[test]
fn committed_recovery_retries_the_placement_record() {
    use super::super::placed;

    let w = World::new("record-committed", GOOD);
    let record = w.data.join(placed::FILE);
    std::fs::create_dir(&record).unwrap();
    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::Failed, Some("io")));
    assert!(w.place().committed());

    assert_ne!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    assert!(w.place().committed(), "a failed retry must keep the placement evidence");
    std::fs::remove_dir(&record).unwrap();
    std::fs::write(w.agents().join("arjuna.md"), "my edits").unwrap();
    std::fs::remove_dir_all(w.skills().join("spec")).unwrap();

    let p = w.plan();
    assert_eq!(adds(&p), (Vec::new(), Vec::new()), "the retry has no new entries to place");
    assert_eq!(w.run(&p).report.outcome, Outcome::Installed);
    assert!(w.place().journal().is_none());

    assert_eq!(placed_states(&w), [("agent", "arjuna.md".to_string(), "changed"), ("skill", "spec".to_string(), "removed")]);
    assert_eq!(adds(&w.plan()), (Vec::new(), Vec::new()));
}

#[test]
fn setup_can_restore_a_removed_skill_before_commit_writes_the_placement_record() {
    use super::super::placed::{self, Which};

    let w = World::new("pending-placement-setup", GOOD);
    place::FAULT_COMMIT_STEP.with(|fault| fault.set(2));
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Failed);
    assert!(w.place().committed());
    assert!(!w.data.join(placed::FILE).exists());
    std::fs::remove_dir_all(w.skills().join("spec")).unwrap();
    std::fs::remove_file(w.agents().join("bhima.md")).unwrap();

    assert!(engine_allows_placement_repair(&w.home, &w.data));
    assert!(placed::skill_destination_vacant(&w.home, "spec"));
    assert_eq!(placed::missing_skills(&w.home, &w.data), ["spec"]);
    assert_eq!(agents_missing(&w.home, &w.data).unwrap().required_restore, ["bhima.md"]);
    assert_eq!(placed_states(&w), [("agent", "bhima.md".into(), "removed"), ("skill", "spec".into(), "removed")]);
    assert!(adds(&w.plan()).1.is_empty());

    assert!(placed::decide(&w.data, Which::Agent, "bhima.md", true).unwrap());
    assert!(placed::decide(&w.data, Which::Skill, "spec", false).unwrap());
    assert!(placed_states(&w).is_empty());
    assert!(placed::missing_skills(&w.home, &w.data).is_empty());
    assert!(!placed::decide(&w.data, Which::Skill, "spec", false).unwrap());
    let repair = w.plan();
    assert_eq!(adds(&repair), (Vec::new(), vec!["spec".into()]));
    assert_eq!(w.run(&repair).report.outcome, Outcome::Installed);
    assert!(w.skills().join("spec/SKILL.md").is_file());
    assert!(!w.agents().join("bhima.md").exists());
    assert!(placed::load(&w.data).agents["bhima.md"].mine);
}

#[test]
fn add_back_survives_replaying_a_committed_journal() {
    use super::super::placed::{self, Which};

    let w = World::new("record-add-back", GOOD);
    place::FAULT_COMMIT_STEP.with(|fault| fault.set(3));
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Failed);
    assert!(w.place().committed());
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    std::fs::remove_dir_all(w.skills().join("spec")).unwrap();
    assert!(placed::decide(&w.data, Which::Agent, "arjuna.md", false).unwrap());
    assert!(placed::decide(&w.data, Which::Skill, "spec", false).unwrap());

    let retry = w.plan();
    assert_eq!(adds(&retry), (vec!["arjuna.md".into()], vec!["spec".into()]));
    place::FAULT_COMMIT_STEP.with(|fault| fault.set(3));
    assert_ne!(w.run(&retry).report.outcome, Outcome::Installed);
    assert!(w.place().committed());
    assert!(placed_states(&w).is_empty(), "replay respects both add-back choices");

    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    assert!(w.agents().join("arjuna.md").is_file());
    assert!(w.skills().join("spec/SKILL.md").is_file());
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    std::fs::remove_dir_all(w.skills().join("spec")).unwrap();
    assert_eq!(placed_states(&w), [("agent", "arjuna.md".to_string(), "removed"), ("skill", "spec".to_string(), "removed")]);
    assert_eq!(adds(&w.plan()), (Vec::new(), Vec::new()), "successful placement consumes the choice");
}

#[test]
fn a_failed_placement_snapshot_restores_the_old_engine_and_keeps_recovery_evidence() {
    use std::os::unix::fs::MetadataExt;

    let w = World::new("placement-snapshot-no-space", GOOD);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let engine = w.skills().join("vajra");
    let previous = std::fs::metadata(&engine).unwrap().ino();
    std::fs::remove_dir_all(w.skills().join("spec")).unwrap();
    assert!(placed::decide(&w.data, placed::Which::Skill, "spec", false).unwrap());
    let repair = w.plan();
    assert_eq!(adds(&repair).1, ["spec"]);

    place::FAULT_PLACEMENT_SAVE.with(|fault| fault.set(true));
    let failed = w.run(&repair);
    place::FAULT_PLACEMENT_SAVE.with(|fault| fault.set(false));
    assert_eq!((failed.report.outcome, failed.report.reason), (Outcome::Broken, Some("rollback_failed")));
    assert_eq!(std::fs::metadata(&engine).unwrap().ino(), previous);
    let journal = w.place().journal().unwrap();
    assert!(journal.placements.is_none());
    assert_eq!(journal.before.unwrap().added.skills[0].name, "spec");
    assert!(w.skills().join("spec/SKILL.md").is_file());

    let retry = w.plan();
    assert_eq!(adds(&retry).1, ["spec"]);
    assert_eq!(w.run(&retry).report.outcome, Outcome::Installed);
    assert!(w.place().journal().is_none());
    assert!(w.skills().join("spec/SKILL.md").is_file());
    assert!(placed::load(&w.data).skills.contains_key("spec"));
}

#[test]
fn rollback_recovery_retries_the_kept_record() {
    use super::super::placed;

    let w = World::new("record-kept-retry", GOOD);
    let p = w.plan();
    let place = w.place();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    let journal = place.swap_in(&staged, &p.found).unwrap();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    place.save_before(&journal, place::Before { workflows: Default::default(), sig: None, flag: false, added: added.clone() }).unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    std::fs::write(w.skills().join("spec/SKILL.md"), "my edits").unwrap();
    std::fs::write(w.agents().join("arjuna.md"), "my edits").unwrap();
    let record = w.data.join(placed::FILE);
    std::fs::create_dir(&record).unwrap();

    let d = w.run(&w.plan());
    assert_eq!((d.report.outcome, d.report.reason), (Outcome::Broken, Some("rollback_failed")));
    assert!(place.journal().is_some());
    std::fs::remove_dir_all(w.skills().join("spec")).unwrap();
    std::fs::remove_dir(&record).unwrap();

    assert_eq!(placed_states(&w), [("agent", "arjuna.md".into(), "changed"), ("skill", "spec".into(), "removed")]);
    assert_eq!(placed::missing_skills(&w.home, &w.data), ["spec"]);
    assert!(engine_allows_placement_repair(&w.home, &w.data));
    assert!(placed::skill_destination_vacant(&w.home, "spec"));
    let p = w.plan();
    assert!(!adds(&p).1.contains(&"spec".to_string()));
    assert!(placed::decide(&w.data, placed::Which::Skill, "spec", false).unwrap());
    assert!(placed::missing_skills(&w.home, &w.data).is_empty());
    assert!(!placed::decide(&w.data, placed::Which::Skill, "spec", false).unwrap());
    let repair = w.plan();
    assert!(adds(&repair).1.contains(&"spec".to_string()));
    assert_eq!(w.run(&repair).report.outcome, Outcome::Installed);
    assert!(place.journal().is_none());
    assert!(w.skills().join("spec/SKILL.md").is_file());
    assert_eq!(placed_states(&w), [("agent", "arjuna.md".to_string(), "changed")]);
}

#[test]
fn rollback_records_kept_placements_even_when_the_journal_rewrite_fails() {
    let w = World::new("kept-journal-write-failure", GOOD);
    let p = w.plan();
    let place = w.place();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    let journal = place.swap_in(&staged, &p.found).unwrap();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    let journal = place.save_before(&journal, place::Before { workflows: Default::default(), sig: None, flag: false, added: added.clone() }).unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    place.save_placements(&journal, &added).unwrap();
    std::fs::write(w.skills().join("spec/SKILL.md"), "my edits").unwrap();

    let obstruction = w.data.join(format!("{}.tmp", place::JOURNAL));
    std::fs::create_dir(&obstruction).unwrap();
    let failed = w.run(&w.plan());
    assert_eq!((failed.report.outcome, failed.report.reason), (Outcome::Broken, Some("rollback_failed")));
    assert_eq!(failed.kept_skills, ["spec"]);
    assert!(place.journal().unwrap().kept.skills.is_empty());
    assert!(placed::load(&w.data).skills.contains_key("spec"));

    std::fs::remove_dir_all(w.skills().join("spec")).unwrap();
    std::fs::remove_dir(&obstruction).unwrap();
    assert_eq!(placed_states(&w), [("skill", "spec".into(), "removed")]);
    let retry = w.plan();
    assert!(!adds(&retry).1.contains(&"spec".to_string()));
    assert_eq!(w.run(&retry).report.outcome, Outcome::Installed);
    assert!(place.journal().is_none());
    assert!(!w.skills().join("spec").exists());
}

#[test]
fn rollback_preserves_an_acknowledged_skill_after_a_journal_write_failure() {
    let w = World::new("kept-journal-acknowledgment", GOOD);
    let p = w.plan();
    let place = w.place();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    let journal = place.swap_in(&staged, &p.found).unwrap();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    let journal = place.save_before(&journal, place::Before { workflows: Default::default(), sig: None, flag: false, added: added.clone() }).unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    place.save_placements(&journal, &added).unwrap();
    let skill = w.skills().join("spec/SKILL.md");
    let original = std::fs::read(&skill).unwrap();
    std::fs::write(&skill, "my edits").unwrap();

    let obstruction = w.data.join(format!("{}.tmp", place::JOURNAL));
    std::fs::create_dir(&obstruction).unwrap();
    let failed = w.run(&w.plan());
    assert_eq!((failed.report.outcome, failed.report.reason), (Outcome::Broken, Some("rollback_failed")));
    assert_eq!(failed.kept_skills, ["spec"]);
    assert!(place.journal().unwrap().kept.skills.is_empty());
    assert!(placed::load(&w.data).skills.contains_key("spec"));

    assert!(placed::decide(&w.data, placed::Which::Skill, "spec", true).unwrap());
    std::fs::write(&skill, &original).unwrap();
    std::fs::remove_dir(&obstruction).unwrap();
    assert!(placed_states(&w).is_empty());
    let retry = w.plan();
    assert!(!adds(&retry).1.contains(&"spec".to_string()));
    assert_eq!(w.run(&retry).report.outcome, Outcome::Installed);
    assert!(place.journal().is_none());
    assert_eq!(std::fs::read(skill).unwrap(), original);
    assert!(placed_states(&w).is_empty());
}

/// bhishma L8 and L4: a committed install records exactly what it placed (never the user's own entries of the same
/// names), Setup names an edit, and a deleted skill is not re-offered.
#[test]
fn an_install_records_only_what_it_placed_and_setup_names_later_edits() {
    let w = World::new("record", GOOD);
    std::fs::create_dir_all(w.agents()).unwrap();
    std::fs::write(w.agents().join("arjuna.md"), "my own arjuna").unwrap();
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed);
    let r = super::super::placed::load(&w.data);
    assert_eq!(r.agents.keys().collect::<Vec<_>>(), ["bhima.md"], "the user's own arjuna is not Vajra's");
    assert_eq!(r.skills.keys().collect::<Vec<_>>(), ["spec", "testing"]);
    assert!(placed_states(&w).is_empty());
    std::fs::write(w.agents().join("arjuna.md"), "edited again").unwrap();
    std::fs::write(w.skills().join("spec/SKILL.md"), "my edits").unwrap();
    std::fs::write(w.agents().join("bhima.md"), "my bhima").unwrap();
    std::fs::remove_dir_all(w.skills().join("testing")).unwrap();
    assert_eq!(placed_states(&w), [("agent", "bhima.md".to_string(), "changed"), ("skill", "spec".to_string(), "changed"), ("skill", "testing".to_string(), "removed")]);
    assert_eq!(adds(&w.plan()), (Vec::new(), Vec::new()), "the deleted skill is not offered again");
}

/// bhishma L7 and L8: a changed skill or agent that a crash recovery keeps as the user's stays named in Setup after
/// the install result is gone, until the owner keeps it as theirs.
#[test]
fn what_a_recovery_keeps_is_recorded_until_the_owner_keeps_it() {
    let w = World::new("record-kept", GOOD);
    let p = w.plan();
    let place = w.place();
    let staged = place.stage(&p.engine, &w.pin.sha256).unwrap();
    let j = place.swap_in(&staged, &p.found).unwrap();
    let added = stage(&place.work, &p.shipped, &p.adds).unwrap();
    place.save_before(&j, place::Before { workflows: [("vajra-deliver.js".to_string(), None)].into(), sig: None, flag: false, added: added.clone() }).unwrap();
    super::place(&place.claude, &place.skills, &place.work, place::uid(), &added).unwrap();
    std::fs::write(w.skills().join("spec/SKILL.md"), "my edits").unwrap();
    std::fs::write(w.agents().join("arjuna.md"), "my arjuna").unwrap();
    let d = w.run(&w.plan());
    assert_eq!(d.report.outcome, Outcome::Installed, "{:?}", d.report);
    assert_eq!((d.kept_agents.as_slice(), d.kept_skills.as_slice()), (["arjuna.md".to_string()].as_slice(), ["spec".to_string()].as_slice()));
    assert_eq!(placed_states(&w), [("agent", "arjuna.md".to_string(), "changed"), ("skill", "spec".to_string(), "changed")]);
    assert_eq!(w.run(&w.plan()).report.outcome, Outcome::Installed, "a later install is not blocked");
    assert_eq!(placed_states(&w).len(), 2, "still named after the result is gone");
    assert!(super::super::placed::decide(&w.data, super::super::placed::Which::Skill, "spec", true).unwrap());
    assert!(super::super::placed::decide(&w.data, super::super::placed::Which::Agent, "arjuna.md", true).unwrap());
    assert!(placed_states(&w).is_empty());
    assert_eq!(std::fs::read_to_string(w.skills().join("spec/SKILL.md")).unwrap(), "my edits", "the owner's edits are never touched");
}

#[test]
fn hard_linked_saved_workflow_keeps_optional_removals_unblocked() {
    let w = World::new("hard-linked-saved-workflow", GOOD);
    let install = w.plan();
    assert_eq!(w.run(&install).report.outcome, Outcome::Installed);
    let workflow = w.home.join(".claude/workflows/vajra-deliver.js");
    let target = w.home.join("dotfiles-deliver.js");
    std::fs::hard_link(&workflow, &target).unwrap();
    std::fs::remove_file(w.agents().join("arjuna.md")).unwrap();
    assert!(placed::decide(&w.data, placed::Which::Agent, "arjuna.md", true).unwrap());
    let optional = agents_missing(&w.home, &w.data).unwrap();
    assert_eq!(optional.count, 0);
    assert_eq!(optional.restore, ["arjuna.md"]);
    assert!(optional.required_restore.is_empty());

    std::fs::write(&target, "agentType: 'arjuna'").unwrap();
    assert_eq!(
        agents_missing(&w.home, &w.data).unwrap().required_restore,
        ["arjuna.md"]
    );
    let destination = Place::open_existing(&w.home, &w.data, place::uid()).unwrap();
    assert_eq!(
        destination.workflows_snapshot(place::uid(), &install.want),
        Err("workflows_link")
    );
}
