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
            r.agents.insert("arjuna.md".into(), Entry { sha256: Some(sha256_hex(b"# arjuna")), contents: None, mine: false });
            r.skills.insert("spec".into(), Entry { sha256: None, contents: Some(contents), mine: false });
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
fn a_hand_edited_name_that_is_not_one_plain_entry_is_never_looked_up() {
    let t = Tmp::new("names");
    let e = Entry { sha256: Some("0".repeat(64)), contents: None, mine: false };
    update(&t.data(), |r| {
        for n in ["../outside", ".hidden", "a/b", ""] {
            r.agents.insert(n.into(), e.clone());
            r.skills.insert(n.into(), e.clone());
        }
    })
    .unwrap();
    assert!(states(&t).is_empty());
}
