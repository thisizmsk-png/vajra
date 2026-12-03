//! The record of placed agents and skills, read and written on its own (the install flow's use of it is covered in
//! the extras tests).

use std::path::PathBuf;

use super::*;

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!("vajra-placed-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home/.claude/agents", "home/.claude/skills/spec/scripts", "data"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("home/.claude/agents/arjuna.md"), "# arjuna").unwrap();
        std::fs::write(root.join("home/.claude/skills/spec/SKILL.md"), "# spec").unwrap();
        std::fs::write(root.join("home/.claude/skills/spec/scripts/run.py"), "print(1)").unwrap();
        Tmp(root)
    }
    fn home(&self) -> PathBuf {
        self.0.join("home")
    }
    fn data(&self) -> PathBuf {
        self.0.join("data")
    }
    fn spec(&self) -> PathBuf {
        self.0.join("home/.claude/skills/spec")
    }
    /// Record arjuna and spec as they are now.
    fn record(&self) {
        let contents: BTreeMap<String, Option<String>> = [
            ("SKILL.md".to_string(), Some(sha256_hex(b"# spec"))),
            ("scripts".to_string(), None),
            ("scripts/run.py".to_string(), Some(sha256_hex(b"print(1)"))),
        ]
        .into();
        update(&self.data(), |r| {
            r.agents.insert("arjuna.md".into(), Entry { sha256: Some(sha256_hex(b"# arjuna")), ..Entry::default() });
            r.skills.insert("spec".into(), Entry { contents: Some(contents), ..Entry::default() });
            Ok(())
        })
        .unwrap();
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn states(t: &Tmp) -> Vec<(&'static str, String, &'static str)> {
    status(&t.home(), &t.data()).into_iter().map(|i| (i.kind, i.name, i.state)).collect()
}

#[test]
fn an_unchanged_placed_entry_is_not_named() {
    let t = Tmp::new("same");
    t.record();
    assert!(states(&t).is_empty());
}

#[test]
fn separate_processes_preserve_both_placement_updates() {
    use std::os::fd::AsRawFd;
    use std::process::Command;
    use std::time::{Duration, Instant};

    const CHILD_DATA: &str = "VAJRA_TEST_PLACEMENT_LOCK_DATA";
    if let Some(data) = std::env::var_os(CHILD_DATA) {
        let data = PathBuf::from(data);
        let lock = std::fs::OpenOptions::new().read(true).write(true).open(data.join("engine_placed.lock")).unwrap();
        // SAFETY: the descriptor stays open for the probe. The other process must hold the lock here.
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, -1);
        assert_eq!(std::io::Error::last_os_error().kind(), std::io::ErrorKind::WouldBlock);
        std::fs::write(data.join("child-ready"), []).unwrap();
        assert!(decide(&data, Which::Skill, "spec", false).unwrap());
        return;
    }

    let t = Tmp::new("placement-lock");
    t.record();
    let mut child = update(&t.data(), |record| {
        record.agents.get_mut("arjuna.md").unwrap().mine = true;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "providers::install::engine::placed::tests::separate_processes_preserve_both_placement_updates"])
            .env(CHILD_DATA, t.data()).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !t.data().join("child-ready").exists() {
            assert!(child.try_wait().unwrap().is_none(), "the child could not verify the held lock");
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("the child did not reach the lock probe");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(child)
    }).unwrap();
    assert!(child.wait().unwrap().success());

    let record = load(&t.data());
    assert!(record.agents["arjuna.md"].mine);
    assert!(!record.skills.contains_key("spec"));
    assert!(record.add_back_skills.contains_key("spec"));
}

#[test]
fn linked_parent_directories_are_named_as_changed() {
    let t = Tmp::new("parent-links");
    t.record();
    for (name, expected) in [
        ("agents", ("agent", "arjuna.md".to_string(), "changed")),
        ("skills", ("skill", "spec".to_string(), "changed")),
    ] {
        let dir = t.home().join(".claude").join(name);
        let moved = t.0.join(name);
        std::fs::rename(&dir, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &dir).unwrap();
        assert_eq!(states(&t), [expected]);
        std::fs::remove_file(&dir).unwrap();
        std::fs::rename(moved, dir).unwrap();
    }
    let claude = t.home().join(".claude");
    let moved = t.0.join("claude");
    std::fs::rename(&claude, &moved).unwrap();
    std::os::unix::fs::symlink(moved, claude).unwrap();
    assert_eq!(states(&t), [("agent", "arjuna.md".to_string(), "changed"), ("skill", "spec".to_string(), "changed")]);
}

#[test]
fn a_python_cache_folder_is_not_an_edit_but_any_other_change_is() {
    let t = Tmp::new("changes");
    t.record();
    std::fs::create_dir(t.spec().join("scripts/__pycache__")).unwrap();
    std::fs::write(t.spec().join("scripts/__pycache__/run.pyc"), "cache").unwrap();
    assert!(states(&t).is_empty(), "running the skill's own script is not a change (bhishma L7)");
    for (change, undo) in [
        (Box::new(|p: &std::path::Path| std::fs::write(p.join("SKILL.md"), "mine").unwrap()) as Box<dyn Fn(&std::path::Path)>, Box::new(|p: &std::path::Path| std::fs::write(p.join("SKILL.md"), "# spec").unwrap()) as Box<dyn Fn(&std::path::Path)>),
        (Box::new(|p: &std::path::Path| std::fs::write(p.join("notes.md"), "x").unwrap()), Box::new(|p: &std::path::Path| std::fs::remove_file(p.join("notes.md")).unwrap())),
        (Box::new(|p: &std::path::Path| std::fs::create_dir(p.join("__pycache__x")).unwrap()), Box::new(|p: &std::path::Path| std::fs::remove_dir(p.join("__pycache__x")).unwrap())),
        (Box::new(|p: &std::path::Path| std::fs::write(p.join("__pycache__"), "a file, not the cache folder").unwrap()), Box::new(|p: &std::path::Path| std::fs::remove_file(p.join("__pycache__")).unwrap())),
        (
            Box::new(|p: &std::path::Path| {
                std::fs::remove_file(p.join("SKILL.md")).unwrap();
                std::os::unix::fs::symlink(p.join("scripts/run.py"), p.join("SKILL.md")).unwrap();
            }),
            Box::new(|p: &std::path::Path| {
                std::fs::remove_file(p.join("SKILL.md")).unwrap();
                std::fs::write(p.join("SKILL.md"), "# spec").unwrap();
            }),
        ),
    ] {
        change(&t.spec());
        assert_eq!(states(&t), [("skill", "spec".to_string(), "changed")]);
        undo(&t.spec());
        assert!(states(&t).is_empty());
    }
}

#[test]
fn a_changed_or_linked_agent_is_named_and_a_gone_one_reads_removed() {
    let t = Tmp::new("agent");
    t.record();
    let a = t.home().join(".claude/agents/arjuna.md");
    std::fs::write(&a, "edited").unwrap();
    assert_eq!(states(&t), [("agent", "arjuna.md".to_string(), "changed")]);
    std::fs::remove_file(&a).unwrap();
    std::os::unix::fs::symlink(t.spec().join("SKILL.md"), &a).unwrap();
    assert_eq!(states(&t), [("agent", "arjuna.md".to_string(), "changed")], "a link is never followed");
    std::fs::remove_file(&a).unwrap();
    std::fs::remove_dir_all(t.spec()).unwrap();
    assert_eq!(states(&t), [("agent", "arjuna.md".to_string(), "removed"), ("skill", "spec".to_string(), "removed")]);
}

#[test]
fn keep_as_mine_stops_naming_it_and_offer_again_forgets_it() {
    let t = Tmp::new("decide");
    t.record();
    std::fs::write(t.spec().join("SKILL.md"), "mine").unwrap();
    std::fs::remove_file(t.home().join(".claude/agents/arjuna.md")).unwrap();
    assert_eq!(states(&t).len(), 2);
    assert!(decide(&t.data(), Which::Skill, "spec", true).unwrap());
    assert_eq!(states(&t), [("agent", "arjuna.md".to_string(), "removed")]);
    assert!(load(&t.data()).skills["spec"].mine, "kept as the owner's, still recorded so it is never offered again");
    assert!(decide(&t.data(), Which::Agent, "arjuna.md", false).unwrap());
    assert!(states(&t).is_empty());
    assert!(!load(&t.data()).agents.contains_key("arjuna.md"), "forgotten, so the next install may offer it");
    assert!(!decide(&t.data(), Which::Agent, "arjuna.md", true).unwrap(), "an unrecorded name is refused");
    assert!(!decide(&t.data(), Which::Agent, "spec", true).unwrap(), "the kinds are separate lists");
}

#[test]
fn an_unreadable_record_reads_as_empty_and_a_write_replaces_it() {
    let t = Tmp::new("bad");
    std::fs::write(t.data().join(FILE), "not json").unwrap();
    assert_eq!(load(&t.data()), Record::default());
    assert!(status(&t.home(), &t.data()).is_empty());
    t.record();
    assert_eq!(load(&t.data()).agents.len(), 1);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(t.data().join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
    // A link at the record's name is not read.
    std::fs::remove_file(t.data().join(FILE)).unwrap();
    std::os::unix::fs::symlink(t.spec().join("SKILL.md"), t.data().join(FILE)).unwrap();
    assert_eq!(load(&t.data()), Record::default());
}

#[test]
fn placement_state_rejects_fifos_and_files_over_the_byte_limit() {
    use std::os::unix::ffi::OsStrExt;

    let t = Tmp::new("read-placement-state");
    t.record();
    let record = t.data().join(FILE);
    let mut bytes = std::fs::read(&record).unwrap();
    bytes.resize(MAX_RECORD as usize, b' ');
    std::fs::write(&record, &bytes).unwrap();
    assert!(load(&t.data()).skills.contains_key("spec"));
    bytes.push(b' ');
    std::fs::write(&record, &bytes).unwrap();
    assert_eq!(load(&t.data()), Record::default());

    std::fs::remove_file(&record).unwrap();
    let path = std::ffi::CString::new(record.as_os_str().as_bytes()).unwrap();
    // SAFETY: path is NUL-terminated and points inside the test's temporary directory.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    assert_eq!(load(&t.data()), Record::default());
}

#[test]
fn add_back_refuses_an_unreadable_journal_without_saving_a_choice() {
    use std::os::unix::ffi::OsStrExt;
    use super::super::place::JOURNAL;

    let t = Tmp::new("read-journal");
    t.record();
    let journal = t.data().join(JOURNAL);
    let elsewhere = t.0.join("elsewhere");
    std::fs::write(&elsewhere, br#"{"phase":"committed","previous":null,"staged":["elsewhere",0,0]}"#).unwrap();
    std::os::unix::fs::symlink(elsewhere, &journal).unwrap();
    let original = load(&t.data());
    assert!(decide(&t.data(), Which::Skill, "spec", false).is_err());
    assert_eq!(load(&t.data()), original);

    std::fs::remove_file(&journal).unwrap();
    let path = std::ffi::CString::new(journal.as_os_str().as_bytes()).unwrap();
    // SAFETY: path is NUL-terminated and points inside the test's temporary directory.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    assert!(decide(&t.data(), Which::Agent, "arjuna.md", false).is_err());
    assert_eq!(load(&t.data()), original);
}

#[test]
fn add_back_uses_the_replacement_journal_after_its_open_descriptor_is_unlinked() {
    use super::super::place::JOURNAL;

    let t = Tmp::new("replaced-journal");
    t.record();
    let path = t.data().join(JOURNAL);
    let journal = br#"{"phase":"swapped","previous":null,"staged":["staging-same-install",0,0]}"#;
    std::fs::write(&path, journal).unwrap();
    std::fs::write(path.with_extension("replacement"), journal).unwrap();
    fsat::OPEN_REGULAR_PROBE.with(|hook| hook.set(Some(|opened, verified| {
        if !verified && opened.file_name() == Some(JOURNAL.as_ref()) {
            fsat::OPEN_REGULAR_PROBE.with(|hook| hook.set(None));
            std::fs::rename(opened.with_extension("replacement"), opened).unwrap();
        }
    })));

    assert!(decide(&t.data(), Which::Skill, "spec", false).unwrap());
    let record = load(&t.data());
    assert!(record.add_back_during(Which::Skill, "spec", "staging-same-install"));
    assert!(!record.skills.contains_key("spec"));
    let mut replay = Record::default();
    replay.skills.insert("spec".into(), Entry { kept: true, ..Entry::default() });
    note_placed(&t.data(), "staging-same-install", replay).unwrap();
    assert_eq!(load(&t.data()), record);
}

#[test]
fn a_hand_edited_name_that_is_not_one_plain_entry_is_never_looked_up() {
    let t = Tmp::new("names");
    let e = Entry { sha256: Some("0".repeat(64)), ..Entry::default() };
    update(&t.data(), |r| {
        for n in ["../outside", ".hidden", "a/b", ""] {
            r.agents.insert(n.into(), e.clone());
            r.skills.insert(n.into(), e.clone());
        }
        Ok(())
    })
    .unwrap();
    assert!(states(&t).is_empty());
}
