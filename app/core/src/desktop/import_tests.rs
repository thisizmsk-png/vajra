use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::vajra::bridge::{Bridge, Request};

const S1: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
const S2: &str = "1a8fad5b-d9cb-469f-a165-70867728950f";
const S3: &str = "2b8fad5b-d9cb-469f-a165-708677289510";

struct Fx {
    root: PathBuf,
    home: PathBuf,
    repo: PathBuf,
    wt: PathBuf,
    app: App,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(home: &Path, dir: &Path, args: &[&str]) {
    let o = std::process::Command::new("/usr/bin/git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn transcript(home: &Path, cwd: &Path, sid: &str) {
    let d = home.join(".claude/projects").join(crate::import::slug(cwd));
    fs::create_dir_all(&d).unwrap();
    let body = format!(
        "{{\"type\":\"user\",\"cwd\":\"{}\",\"sessionId\":\"{sid}\",\"timestamp\":\"2026-11-20T09:00:00Z\",\"message\":{{\"content\":\"hello\"}}}}\n",
        cwd.display()
    );
    fs::write(d.join(format!("{sid}.jsonl")), body).unwrap();
}

/// A home with one repository (`Development/alpha`, branch main), a linked worktree beside it (`alpha-feat`, branch
/// feat) and Claude Code transcripts: one in the worktree, one in the main folder, one in a folder that is no worktree.
fn fixture(name: &str) -> Fx {
    let root = fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("vajra-import-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let home = root.join("home");
    let dev = home.join("Development");
    let repo = dev.join("alpha");
    fs::create_dir_all(&repo).unwrap();
    git(&home, &repo, &["init", "-q"]);
    git(&home, &repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let wt = dev.join("alpha-feat");
    git(&home, &repo, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    transcript(&home, &wt, S1);
    transcript(&home, &repo, S2);
    let stray = home.join("elsewhere");
    fs::create_dir_all(&stray).unwrap();
    transcript(&home, &stray, S3);
    let app = App::open(&root.join("data"), &home).unwrap();
    Fx { root, home, repo, wt, app }
}

fn worktrees(scan: &Value) -> Vec<Value> {
    scan["repos"].as_array().unwrap().iter().flat_map(|r| r["worktrees"].as_array().unwrap().clone()).collect()
}

/// Every entry under `dir` but `skip`: kind, size, mode, modification time and link target. Nothing is followed.
fn snapshot(dir: &Path, skip: &Path, out: &mut BTreeMap<PathBuf, String>) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p == skip {
            continue;
        }
        let m = fs::symlink_metadata(&p).unwrap();
        let link = if m.file_type().is_symlink() { fs::read_link(&p).ok() } else { None };
        out.insert(p.clone(), format!("{:?} {} {:o} {} {} {:?}", m.file_type(), m.len(), m.mode(), m.mtime(), m.mtime_nsec(), link));
        if m.is_dir() {
            snapshot(&p, skip, out);
        }
    }
}

/// AC-1.4.1: repositories, worktrees (from `git worktree list`) and sessions (by transcript `cwd`), each with its
/// path, branch and last activity; nothing selected (the answer has no selection at all).
#[test]
fn the_scan_lists_repos_worktrees_and_sessions_with_branch_and_activity() {
    let f = fixture("scan");
    let v = f.app.import_scan(&[]).unwrap();
    assert_eq!(v["layout"], json!({"git": "recognised", "transcripts": "recognised"}), "{v}");
    let repos = v["repos"].as_array().unwrap();
    assert_eq!(repos.len(), 1, "a worktree folds into its repository: {v}");
    assert_eq!(repos[0]["root"], f.repo.to_string_lossy().as_ref());
    assert_eq!(repos[0]["project"], false);
    assert!(repos[0]["last_activity"].is_u64());
    let wts = worktrees(&v);
    assert_eq!(wts.len(), 2, "{v}");
    let main = wts.iter().find(|w| w["main"] == true).unwrap();
    let feat = wts.iter().find(|w| w["main"] == false).unwrap();
    assert_eq!((main["path"].as_str().unwrap(), main["branch"].as_str()), (f.repo.to_str().unwrap(), Some("main")));
    assert_eq!((feat["path"].as_str().unwrap(), feat["branch"].as_str()), (f.wt.to_str().unwrap(), Some("feat")));
    for w in &wts {
        assert!(w["last_activity"].is_u64(), "{w}");
    }
    let ids = |w: &Value| w["sessions"].as_array().unwrap().iter().map(|s| s["session_id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(ids(feat), [S1]);
    assert_eq!(ids(main), [S2]);
    assert!(!v.to_string().contains(S3), "a session outside every worktree is not listed");
    let s = &feat["sessions"][0];
    assert!(s["last_activity"].is_u64() && s["started"] == "2026-11-20T09:00:00Z" && s["known"] == false);
    assert!(!v.to_string().contains("selected"), "nothing is preselected");
    assert!(!v.to_string().contains("hello"), "transcript text is never read out");
}

/// AC-1.4.2: one item at a time, or several at once; only confirmed items are recorded, in the app's own files.
#[test]
fn only_confirmed_items_are_recorded() {
    let f = fixture("confirm");
    let index = f.root.join("data/runs.jsonl");
    // One session alone: one index line, no project.
    let r = f.app.import_confirm(&[json!({"kind": "session", "session_id": S1, "cwd": f.wt})]).unwrap();
    assert_eq!(r["results"][0]["outcome"], "created", "{r}");
    let lines = fs::read_to_string(&index).unwrap();
    assert_eq!(lines.lines().count(), 1);
    let l: Value = serde_json::from_str(lines.lines().next().unwrap()).unwrap();
    assert_eq!(l["session_id"], S1);
    assert_eq!(l["cwd"], f.wt.to_string_lossy().as_ref());
    assert!(!crate::ids::valid_run_id(l["run_id"].as_str().unwrap()), "an imported line never names a guarded run");
    assert!(f.app.project_list(false).unwrap()["projects"].as_array().unwrap().is_empty(), "the repository was not confirmed");
    // The scan now says the session is known; a second confirm records nothing new.
    let v = f.app.import_scan(&[]).unwrap();
    assert!(worktrees(&v).iter().flat_map(|w| w["sessions"].as_array().unwrap().clone()).any(|s| s["session_id"] == S1 && s["known"] == true));
    assert_eq!(f.app.import_confirm(&[json!({"kind": "session", "session_id": S1, "cwd": f.wt})]).unwrap()["results"][0]["outcome"], "existing");
    // Several at once: the worktree (filed under its repository) and the other session.
    let r = f.app.import_confirm(&[json!({"kind": "worktree", "path": f.wt}), json!({"kind": "session", "session_id": S2, "cwd": f.repo})]).unwrap();
    assert_eq!(r["results"][0]["outcome"], "created", "{r}");
    assert_eq!(r["results"][1]["outcome"], "created", "{r}");
    let projects = f.app.project_list(false).unwrap();
    assert_eq!(projects["projects"].as_array().unwrap().len(), 1);
    assert_eq!(projects["projects"][0]["root"], f.repo.to_string_lossy().as_ref());
    assert_eq!(fs::read_to_string(&index).unwrap().lines().count(), 2);
    assert_eq!(f.app.import_confirm(&[json!({"kind": "repo", "path": f.repo})]).unwrap()["results"][0]["outcome"], "existing");
    assert_eq!(f.app.import_scan(&[]).unwrap()["repos"][0]["project"], true);
}

/// The window's word is not trusted: a confirm is checked again from disk.
#[test]
fn a_confirm_the_disk_does_not_back_is_refused() {
    let f = fixture("refuse");
    let stray = f.home.join("elsewhere");
    let refused = |item: Value| {
        let r = f.app.import_confirm(std::slice::from_ref(&item)).unwrap();
        assert_eq!(r["results"][0]["outcome"], "refused", "{item}: {r}");
    };
    refused(json!({"kind": "session", "session_id": S3, "cwd": stray}));
    refused(json!({"kind": "session", "session_id": S1, "cwd": f.repo}));
    refused(json!({"kind": "session", "session_id": "../../x", "cwd": f.wt}));
    refused(json!({"kind": "session", "session_id": S1, "cwd": "relative"}));
    refused(json!({"kind": "repo", "path": stray}));
    refused(json!({"kind": "repo", "path": f.home}));
    refused(json!({"kind": "delete", "path": f.repo}));
    assert!(!f.root.join("data/runs.jsonl").exists());
    assert!(f.app.project_list(false).unwrap()["projects"].as_array().unwrap().is_empty());
    assert!(f.app.import_confirm(&[]).is_err());
}

/// AC-1.4.3: a scan and every kind of confirm write nothing outside the app's data folder: every entry under the
/// home (repositories, worktrees, their git dirs, transcripts) keeps its kind, size, mode and modification time, and
/// no entry is added or removed.
#[test]
fn nothing_outside_the_data_folder_is_written() {
    let f = fixture("nowrite");
    let data = f.root.join("data");
    let mut before = BTreeMap::new();
    snapshot(&f.root, &data, &mut before);
    f.app.import_scan(&[]).unwrap();
    f.app.import_scan(&[f.home.join("elsewhere").to_string_lossy().into_owned()]).unwrap();
    let r = f.app.import_confirm(&[
        json!({"kind": "repo", "path": f.repo}),
        json!({"kind": "worktree", "path": f.wt}),
        json!({"kind": "session", "session_id": S1, "cwd": f.wt}),
        json!({"kind": "session", "session_id": S3, "cwd": f.home.join("elsewhere")}),
    ]).unwrap();
    assert_eq!(r["results"][0]["outcome"], "created", "{r}");
    let mut after = BTreeMap::new();
    snapshot(&f.root, &data, &mut after);
    assert_eq!(before, after, "something outside the data folder changed");
    assert!(data.join("runs.jsonl").is_file());
    // The private git dirs made under the data folder are all gone.
    assert_eq!(fs::read_dir(data.join("git-scratch")).map(|d| d.count()).unwrap_or(0), 0);
}

/// Only read-only git runs, through the hardened bridge: a program the repository's config names never runs.
#[test]
fn a_program_the_repo_config_names_never_runs() {
    let f = fixture("planted");
    let mark = f.root.join("ran");
    let script = f.root.join("p.sh");
    fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", mark.display())).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    for (k, v) in [("core.fsmonitor", script.to_str().unwrap()), ("core.pager", script.to_str().unwrap()), ("alias.worktree", "!sh p.sh")] {
        git(&f.home, &f.repo, &["config", k, v]);
    }
    fs::write(f.repo.join(".git/hooks/post-checkout"), "#!/bin/sh\ntouch ran-hook\n").unwrap();
    let v = f.app.import_scan(&[]).unwrap();
    assert_eq!(worktrees(&v).len(), 2, "{v}");
    assert!(!mark.exists(), "a repo-named program ran");
    assert!(!f.repo.join("ran-hook").exists());
}

/// The bridge takes `worktree` only as `list --porcelain -z`.
#[test]
fn the_bridge_allows_only_the_read_only_worktree_list() {
    let b = Bridge::new(PathBuf::from("/nowhere"));
    let plan = |args: &[&str]| b.plan(&Request::Git { cwd: PathBuf::from("/r"), args: args.iter().map(|a| a.to_string()).collect() });
    let (_, argv, _) = plan(&["worktree", "list", "--porcelain", "-z"]).unwrap();
    assert!(argv.ends_with(&["worktree".into(), "list".into(), "--porcelain".into(), "-z".into()]));
    assert!(argv.contains(&"core.hooksPath=/dev/null".to_string()), "the hardening prefix is on");
    for bad in [
        &["worktree", "add", "/x"][..],
        &["worktree", "remove", "/r"],
        &["worktree", "prune"],
        &["worktree", "move", "/a", "/b"],
        &["worktree", "repair"],
        &["worktree", "lock", "/r"],
        &["worktree", "list"],
        &["worktree", "list", "--porcelain", "-z", "--expire=now"],
        &["worktree", "list", "--porcelain", "--verbose"],
    ] {
        assert!(plan(bad).is_err(), "{bad:?}");
    }
}

/// AC-1.4.4: a layout this code does not know is reported, and nothing from it is listed.
#[test]
fn an_unknown_layout_is_reported_not_guessed() {
    let f = fixture("layout");
    // Transcripts of another shape: the layout is unrecognised and no session is listed.
    for (cwd, sid) in [(&f.wt, S1), (&f.repo, S2)] {
        let d = f.home.join(".claude/projects").join(crate::import::slug(cwd));
        fs::write(d.join(format!("{sid}.jsonl")), "{\"working_directory\":\"/x\",\"ts\":1}\n").unwrap();
    }
    let v = f.app.import_scan(&[]).unwrap();
    assert_eq!(v["layout"]["transcripts"], "unrecognised", "{v}");
    assert!(worktrees(&v).iter().all(|w| w["sessions"].as_array().unwrap().is_empty()));
    // A transcripts folder that is a link: refused, unrecognised.
    let projects = f.home.join(".claude/projects");
    fs::rename(&projects, f.home.join("moved")).unwrap();
    std::os::unix::fs::symlink(f.home.join("moved"), &projects).unwrap();
    assert_eq!(f.app.import_scan(&[]).unwrap()["layout"]["transcripts"], "unrecognised");
    // No transcripts at all: absent, which is not an error.
    fs::remove_file(&projects).unwrap();
    assert_eq!(f.app.import_scan(&[]).unwrap()["layout"]["transcripts"], "absent");

    // A git whose worktree list is not the known shape: the repository shows its own folder only, and git is unrecognised.
    let store = &f.app.projects;
    let odd = |_: &Path, args: &[&str]| -> Option<Vec<u8>> {
        if args.first() == Some(&"worktree") { Some(b"worktree list v9: alpha [main]\n".to_vec()) } else { Some(b"main\n".to_vec()) }
    };
    let s = crate::import::scan(&crate::import::Inputs { guard: store.guard(), claude: &f.home.join(".claude"), extra: &[], is_project: &|_| false, known_session: &|_| false, git: &odd });
    assert_eq!(s.layout.git, crate::import::Layout::Unrecognised);
    assert_eq!(s.repos[0].layout, crate::import::Layout::Unrecognised);
    assert_eq!(s.repos[0].worktrees.len(), 1);
}

/// A worktree entry that git lists but whose back-link names another repository (a forged `worktrees` entry) is
/// dropped: the list never points at a folder that is not this repository's.
#[test]
fn a_listed_folder_that_is_not_this_repos_worktree_is_dropped() {
    let f = fixture("forged");
    let other = f.home.join("other");
    fs::create_dir_all(&other).unwrap();
    git(&f.home, &other, &["init", "-q"]);
    let store = &f.app.projects;
    let forged = |_: &Path, args: &[&str]| -> Option<Vec<u8>> {
        if args.first() == Some(&"worktree") {
            Some(format!("worktree {}\0HEAD 1\0branch refs/heads/main\0\0worktree {}\0HEAD 2\0branch refs/heads/x\0\0worktree /etc\0HEAD 3\0detached\0\0", f.repo.display(), other.display()).into_bytes())
        } else {
            Some(b"main\n".to_vec())
        }
    };
    let s = crate::import::scan(&crate::import::Inputs { guard: store.guard(), claude: &f.home.join(".claude"), extra: &[], is_project: &|_| false, known_session: &|_| false, git: &forged });
    let alpha = s.repos.iter().find(|r| Path::new(&r.root) == f.repo).unwrap();
    assert_eq!(alpha.worktrees.len(), 1, "{:?}", alpha.worktrees);
}
