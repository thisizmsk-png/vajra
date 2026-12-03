//! bhishma L1 (17 Nov): the read-only git bridge never runs a program the repository names. Each test builds a repo
//! whose config and attributes define a clean and process filter, a textconv, an external diff, an fsmonitor hook and
//! repo hooks that each write a marker, runs every git call the core makes through the bridge, and checks that no
//! marker exists and the answers are still right.
#![allow(clippy::disallowed_methods)] // test code: the app's own spawns go through the spawn lock

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use vajra_desktop::providers::effective::diff_from_git;
use vajra_desktop::vajra::bridge::{Bridge, Output, Request};

static N: AtomicUsize = AtomicUsize::new(0);

struct T {
    root: PathBuf,
}

impl T {
    fn new() -> T {
        let root = std::env::temp_dir().join(format!("vajra-gitsafe-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("home")).unwrap();
        fs::create_dir_all(root.join("marks")).unwrap();
        fs::create_dir_all(root.join("data")).unwrap();
        fs::set_permissions(root.join("data"), fs::Permissions::from_mode(0o700)).unwrap();
        T { root: root.canonicalize().unwrap() }
    }
    fn home(&self) -> PathBuf {
        self.root.join("home")
    }
    fn marks(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.root.join("marks")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }
    /// Plain git as a test fixture tool (never through the bridge), with this test's HOME and no system config.
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let o = self.git_raw(dir, args);
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    }
    fn git_raw(&self, dir: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(dir)
            .env("HOME", self.home())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .output()
            .unwrap()
    }
    /// A marker-writing program; `extra` runs after it (a filter must still pass its input through).
    fn hook(&self, name: &str, extra: &str) -> PathBuf {
        let p = self.root.join(format!("bin-{name}"));
        fs::write(&p, format!("#!/bin/sh\ntouch '{}/{name}'\n{extra}\n", self.root.join("marks").display())).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
    fn bridge(&self) -> Bridge {
        Bridge::new(self.root.join("scripts")).with_home(self.home()).with_git_scratch(self.scratch())
    }
    /// Stands in for the folder under the app's data dir.
    fn scratch(&self) -> PathBuf {
        self.root.join("data/git-scratch")
    }
    /// Every hostile key on `dir`'s repo config (`file`: the config file to write, `--local` by default).
    fn poison(&self, dir: &Path, file: Option<&Path>) {
        let set = |k: &str, v: &str| {
            let mut a = vec!["config"];
            let f;
            if let Some(p) = file {
                f = p.to_string_lossy().into_owned();
                a.extend(["--file", &f]);
            }
            a.extend([k, v]);
            self.git(dir, &a);
        };
        let p = |n: &str, extra: &str| self.hook(n, extra).to_string_lossy().into_owned();
        set("filter.x.clean", &p("clean", "cat"));
        set("filter.x.smudge", &p("smudge", "cat"));
        set("filter.x.process", &p("process", ""));
        set("filter.x.required", "true");
        set("diff.y.textconv", &p("textconv", "cat \"$1\""));
        set("diff.y.command", &p("extdiff", ""));
        set("diff.external", &p("external", ""));
        set("core.fsmonitor", &p("fsmonitor", ""));
        set("core.pager", &p("pager", "cat"));
        set("gpg.program", &p("gpg", ""));
        set("log.showSignature", "true");
        set("core.sshCommand", &p("ssh", ""));
        let hooks = self.root.join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        for h in ["post-index-change", "reference-transaction", "post-checkout", "pre-commit"] {
            fs::copy(self.hook(h, ""), hooks.join(h)).unwrap();
            fs::set_permissions(hooks.join(h), fs::Permissions::from_mode(0o755)).unwrap();
        }
        set("core.hooksPath", &hooks.to_string_lossy());
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn run(b: &Bridge, cwd: &Path, args: &[&str]) -> Output {
    b.run(&Request::Git { cwd: cwd.to_path_buf(), args: args.iter().map(|a| a.to_string()).collect() }).unwrap()
}

fn ok(b: &Bridge, cwd: &Path, args: &[&str]) -> String {
    let o = run(b, cwd, args);
    assert_eq!(o.exit(), Some(0), "git {args:?}: {}", o.stderr);
    o.stdout
}

/// A committed repo whose attributes route every file through filter `x` and diff driver `y`, with a modified
/// tracked file and an untracked one, and an index older than the files (so status must re-read them).
fn hostile_repo(t: &T) -> (PathBuf, String) {
    let repo = t.root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    t.git(&repo, &["init", "-q"]);
    fs::write(repo.join(".gitattributes"), "* filter=x diff=y\n").unwrap();
    fs::write(repo.join("f.txt"), "one\ntwo\n").unwrap();
    t.git(&repo, &["add", "."]);
    t.git(&repo, &["commit", "-qm", "base"]);
    let base = t.git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    // A staged new file, so `diff --cached` has something to show from the index.
    fs::write(repo.join("staged.txt"), "fresh\n").unwrap();
    t.git(&repo, &["add", "staged.txt"]);
    t.poison(&repo, None);
    // `info/attributes` too: it outranks `.gitattributes`.
    fs::write(repo.join(".git/info/attributes"), "* filter=x diff=y\n").unwrap();
    fs::write(repo.join("f.txt"), "one\nTWO\nthree\n").unwrap();
    fs::write(repo.join("new.txt"), "fresh\n").unwrap();
    // Make the index stat info stale so git must read the working file to decide if it changed.
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    fs::File::options().write(true).open(repo.join(".git/index")).unwrap().set_modified(old).unwrap();
    assert!(t.marks().is_empty(), "setup itself ran a hook: {:?}", t.marks());
    (repo, base)
}

#[test]
fn control_plain_git_runs_the_planted_programs() {
    // The fixture really is hostile: git without the bridge runs them.
    let t = T::new();
    let (repo, base) = hostile_repo(&t);
    // (The fake `process` filter does not speak git's protocol, so these may fail; what they ran is the point.)
    t.git_raw(&repo, &["status", "--porcelain"]);
    // Without the process filter git falls back to `clean`, and gets as far as the diff drivers.
    t.git(&repo, &["config", "--unset", "filter.x.process"]);
    t.git_raw(&repo, &["diff", &base, "--"]);
    t.git_raw(&repo, &["diff", "--no-ext-diff", &base, "--"]);
    let m = t.marks();
    let has = |n: &str| m.iter().any(|x| x == n);
    assert!(has("fsmonitor"), "{m:?}");
    assert!(has("process") && has("clean"), "{m:?}");
    assert!(has("textconv"), "{m:?}");
    assert!(has("external") || has("extdiff"), "{m:?}");
}

#[test]
fn every_bridge_call_on_a_hostile_repo_runs_nothing_and_answers_right() {
    let t = T::new();
    let (repo, base) = hostile_repo(&t);
    let b = t.bridge();

    // `files_changed` and the status read before closing a worker.
    let st = ok(&b, &repo, &["status", "--porcelain", "-uall"]);
    assert_eq!(st, " M f.txt\nA  staged.txt\n?? new.txt\n");
    // The Diff tab: a full patch against the base.
    let d = ok(&b, &repo, &["diff", &base, "--"]);
    assert!(d.contains("-two\n+TWO\n+three\n"), "{d}");
    assert!(!d.contains("Binary"), "{d}");
    // The receipt's line counts.
    assert_eq!(ok(&b, &repo, &["diff", "--numstat", "-z", "--ignore-submodules=all", &base, "--"]), "2\t1\tf.txt\x001\t0\tstaged.txt\0");
    assert_eq!(ok(&b, &repo, &["diff", "--stat", "HEAD", "--"]).lines().count(), 3);
    assert_eq!(ok(&b, &repo, &["ls-files", "--others", "--exclude-standard", "-z"]), "new.txt\0");
    assert_eq!(ok(&b, &repo, &["rev-parse", "HEAD"]).trim(), base);
    assert_eq!(ok(&b, &repo, &["rev-parse", "--verify", "--quiet", "main^{commit}"]).trim(), base);
    assert_eq!(ok(&b, &repo, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(), "main");
    assert_eq!(ok(&b, &repo, &["merge-base", "HEAD", &base]).trim(), base);
    assert_eq!(ok(&b, &repo, &["log", "--format=%H", "HEAD", "--not", "--remotes"]).trim(), base);
    assert!(ok(&b, &repo, &["log", "-p", "-1"]).contains("+two"));
    // No upstream: a failure, as before.
    assert_ne!(run(&b, &repo, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).exit(), Some(0));
    // Staged content is diffed from the index's blobs.
    assert!(ok(&b, &repo, &["diff", "--cached", "HEAD", "--"]).contains("+fresh"));

    // The receipt's whole diff reader.
    let diff = diff_from_git(&b, &repo, &base).unwrap();
    assert_eq!((diff.files_total, diff.added, diff.removed), (3, 4, 1), "{diff:?}");

    assert!(t.marks().is_empty(), "a repo-named program ran: {:?}", t.marks());
    // The bridge leaves no private git dir behind, and makes none in the temp folder.
    assert_eq!(fs::read_dir(t.scratch()).unwrap().count(), 0);
    let in_tmp: Vec<_> = fs::read_dir(std::env::temp_dir()).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with(&format!("vajra-git-{}-", std::process::id()))).collect();
    assert!(in_tmp.is_empty(), "{in_tmp:?}");
}

#[test]
fn a_filter_in_an_included_file_or_a_worktree_config_runs_nothing() {
    // A linked worktree (as a crew worker's), its config split between the common config, an included file and
    // `config.worktree`, and an upstream so `@{u}` still resolves.
    let t = T::new();
    let origin = t.root.join("origin");
    fs::create_dir_all(&origin).unwrap();
    t.git(&origin, &["init", "-q"]);
    fs::write(origin.join(".gitattributes"), "*.txt filter=x diff=y\n").unwrap();
    fs::write(origin.join("a.txt"), "a\n").unwrap();
    t.git(&origin, &["add", "."]);
    t.git(&origin, &["commit", "-qm", "base"]);
    let clone = t.root.join("clone");
    t.git(&t.root, &["clone", "-q", &origin.to_string_lossy(), &clone.to_string_lossy()]);
    let wt = t.root.join("wt");
    t.git(&clone, &["worktree", "add", "-q", "-b", "topic", &wt.to_string_lossy()]);
    t.git(&wt, &["branch", "-q", "--set-upstream-to=origin/main"]);
    t.git(&wt, &["config", "extensions.worktreeConfig", "true"]);
    let inc = t.root.join("included.cfg");
    t.poison(&wt, Some(&inc));
    t.git(&wt, &["config", "include.path", &inc.to_string_lossy()]);
    let wtcfg = t.root.join("clone/.git/worktrees/wt/config.worktree");
    t.poison(&wt, Some(&wtcfg));
    fs::write(wt.join("a.txt"), "a\nb\n").unwrap();
    fs::write(wt.join("n.txt"), "n\n").unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    fs::File::options().write(true).open(t.root.join("clone/.git/worktrees/wt/index")).unwrap().set_modified(old).unwrap();
    assert!(t.marks().is_empty(), "{:?}", t.marks());

    let b = t.bridge();
    let sub = wt.join("deeper");
    fs::create_dir_all(&sub).unwrap();
    for dir in [&wt, &sub] {
        assert_eq!(ok(&b, dir, &["status", "--porcelain", "-uall"]), " M a.txt\n?? n.txt\n");
        assert!(ok(&b, dir, &["diff", "HEAD", "--"]).contains("+b\n"));
    }
    assert_eq!(ok(&b, &wt, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).trim(), "origin/main");
    assert_eq!(ok(&b, &wt, &["log", "--format=%H", "@{u}..HEAD"]), "");
    assert_eq!(ok(&b, &wt, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(), "topic");
    let head = ok(&b, &clone, &["rev-parse", "HEAD"]);
    assert_eq!(ok(&b, &wt, &["merge-base", "HEAD", head.trim()]), head);
    assert!(t.marks().is_empty(), "a repo-named program ran: {:?}", t.marks());
    // The worktree's own index is not rewritten by a status read (no optional lock taken).
    let idx = fs::metadata(t.root.join("clone/.git/worktrees/wt/index")).unwrap().modified().unwrap();
    assert_eq!(idx, old);
}

#[test]
fn a_partial_clone_with_a_planted_upload_pack_never_fetches_through_any_call() {
    // bhishma and Claude on #299: a promisor remote whose upload-pack writes a marker, the file protocol opened by its
    // own allow key, and refs to a missing commit. (Git before 2.44 ignores the no-lazy-fetch variable; the unit test
    // in the gitsafe module runs this without it.)
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    let remote = t.root.join("remote");
    fs::create_dir_all(&remote).unwrap();
    t.git(&remote, &["init", "-q"]);
    let up = t.hook("uploadpack", "exit 1");
    for (k, v) in [
        ("core.repositoryformatversion", "1"),
        ("extensions.partialclone", "origin"),
        ("remote.origin.url", remote.to_str().unwrap()),
        ("remote.origin.promisor", "true"),
        ("remote.origin.uploadpack", up.to_str().unwrap()),
        ("protocol.file.allow", "always"),
        ("protocol.allow", "always"),
    ] {
        t.git(&repo, &["-c", "core.hooksPath=/dev/null", "config", k, v]);
    }
    let ghost = "1234567890123456789012345678901234567890";
    fs::write(repo.join(".git/refs/heads/ghost"), format!("{ghost}\n")).unwrap();
    let b = t.bridge();
    for args in [
        &["rev-parse", "--verify", "--quiet", "ghost^{commit}"][..],
        &["rev-parse", "--verify", "--quiet", &format!("{ghost}^{{commit}}")],
        &["merge-base", "HEAD", "ghost"],
        &["log", "-1", "ghost"],
        &["diff", "ghost", "--"],
    ] {
        assert_ne!(run(&b, &repo, args).exit(), Some(0), "{args:?}");
    }
    // The HEAD read still works on the same repo.
    assert_eq!(ok(&b, &repo, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(), "main");
    // HEAD itself at the missing commit (Claude on #299): the app's HEAD and base reads.
    fs::write(repo.join(".git/HEAD"), format!("{ghost}\n")).unwrap();
    // Plain `rev-parse HEAD` prints the ref's id without loading the object, so it may succeed; only the marker counts.
    run(&b, &repo, &["rev-parse", "HEAD"]);
    for args in [&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"][..], &["merge-base", "HEAD", "ghost"], &["status", "--porcelain"]] {
        assert_ne!(run(&b, &repo, args).exit(), Some(0), "{args:?}");
    }
    assert!(t.marks().is_empty(), "a repo-named program ran: {:?}", t.marks());
}

#[test]
fn a_work_tree_moved_elsewhere_is_refused() {
    // `core.worktree` pointing outside the folder asked about (bhishma LATER 1 on #299): the call is refused.
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    let elsewhere = t.root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("secret"), "key\n").unwrap();
    t.git(&repo, &["-c", "core.hooksPath=/dev/null", "config", "core.worktree", elsewhere.to_str().unwrap()]);
    let b = t.bridge();
    for args in [&["status", "--porcelain"][..], &["diff", "HEAD", "--"], &["ls-files", "--others", "-z"], &["rev-parse", "HEAD"]] {
        let o = run(&b, &repo, args);
        assert_eq!(o.exit(), Some(128), "{args:?}: {o:?}");
        assert!(!o.stdout.contains("secret"), "{args:?}");
    }
    assert!(t.marks().is_empty(), "{:?}", t.marks());
}

#[test]
fn a_work_tree_moved_to_an_ancestor_is_refused_but_a_subfolder_call_still_runs() {
    // #299: `core.worktree` naming a folder that CONTAINS the one asked about (the home folder, say) passed the old
    // "asked folder is inside the top level" check, and status then listed the whole ancestor.
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    fs::create_dir_all(repo.join("sub")).unwrap();
    let b = t.bridge();
    assert_eq!(run(&b, &repo.join("sub"), &["rev-parse", "HEAD"]).exit(), Some(0), "a call from a subfolder of the work tree runs");
    fs::write(t.root.join("secret"), "key\n").unwrap();
    t.git(&repo, &["-c", "core.hooksPath=/dev/null", "config", "core.worktree", t.root.to_str().unwrap()]);
    for cwd in [repo.clone(), repo.join("sub")] {
        for args in [&["status", "--porcelain", "-uall"][..], &["ls-files", "--others", "-z"], &["rev-parse", "HEAD"]] {
            let o = run(&b, &cwd, args);
            assert_eq!(o.exit(), Some(128), "{cwd:?} {args:?}: {o:?}");
            assert!(!o.stdout.contains("secret"), "{args:?}");
        }
    }
    assert!(t.marks().is_empty(), "{:?}", t.marks());
}

/// A FIFO with no writer at `path`.
fn fifo(path: &Path) {
    let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

#[test]
fn an_include_or_excludes_file_naming_a_fifo_never_stalls_the_call() {
    // #299: git opened the file a repo's `include.path` or `core.excludesFile` names, so a FIFO there held every
    // bridged call until the deadline. The include is never followed now, and the excludes file is read without waiting.
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    fifo(&t.root.join("inc-fifo"));
    fifo(&t.root.join("ex-fifo"));
    // Appended as text: any plain git run after this would itself wait on the FIFO, with no deadline.
    let mut cfg = fs::read_to_string(repo.join(".git/config")).unwrap();
    cfg.push_str(&format!("[include]\n\tpath = {}\n[core]\n\texcludesFile = {}\n", t.root.join("inc-fifo").display(), t.root.join("ex-fifo").display()));
    fs::write(repo.join(".git/config"), cfg).unwrap();
    let mut b = t.bridge();
    b.timeout = std::time::Duration::from_secs(20);
    for args in [&["status", "--porcelain"][..], &["rev-parse", "HEAD"], &["ls-files", "--others", "-z"]] {
        let start = std::time::Instant::now();
        let o = run(&b, &repo, args);
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "{args:?} waited on a FIFO: {o:?}");
        assert_eq!(o.exit(), Some(0), "{args:?}: {o:?}");
    }
    assert!(t.marks().is_empty(), "{:?}", t.marks());
}

#[test]
fn a_global_excludes_file_is_honoured_through_a_private_copy() {
    // #299: `core.excludesFile` stays (the user's ignores still apply) but git reads a copy in the private dir, never
    // the path itself. A non-regular file named there is dropped, not waited on.
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    fs::write(t.home().join("ignores"), "new.txt\n").unwrap();
    fs::write(t.home().join(".gitconfig"), "[core]\n\texcludesFile = ~/ignores\n").unwrap();
    let b = t.bridge();
    let listed = ok(&b, &repo, &["ls-files", "--others", "--exclude-standard"]);
    assert!(!listed.contains("new.txt"), "the global excludes file was not applied: {listed}");
    // A directory in its place: the key is dropped and the file shows as untracked again.
    fs::remove_file(t.home().join("ignores")).unwrap();
    fs::create_dir(t.home().join("ignores")).unwrap();
    let listed = ok(&b, &repo, &["ls-files", "--others", "--exclude-standard"]);
    assert!(listed.contains("new.txt"), "{listed}");
    assert!(t.marks().is_empty(), "{:?}", t.marks());
}

#[test]
fn a_global_conditional_include_is_judged_against_the_repository() {
    // Codex P2 on #347: the global config was read outside every repository, so an `includeIf "gitdir:..."` never
    // matched and the settings it supplies (here the excludes file) were lost.
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    fs::write(t.home().join("ignores"), "new.txt\n").unwrap();
    fs::write(t.home().join("work.inc"), "[core]\n\texcludesFile = ~/ignores\n").unwrap();
    fs::write(t.home().join(".gitconfig"), format!("[includeIf \"gitdir:{}/\"]\n\tpath = ~/work.inc\n", repo.display())).unwrap();
    let listed = ok(&t.bridge(), &repo, &["ls-files", "--others", "--exclude-standard"]);
    assert!(!listed.contains("new.txt"), "the conditional include did not apply: {listed}");
    assert!(t.marks().is_empty(), "{:?}", t.marks());
}

#[test]
fn a_global_conditional_include_matches_a_local_remote_url() {
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    t.git(&repo, &["config", "--add", "remote.team.origin.url", "https://example.invalid/other"]);
    t.git(&repo, &["config", "--add", "remote.team.origin.url", "https://example.invalid/team/project"]);
    fs::write(t.home().join("ignores"), "new.txt\n").unwrap();
    fs::write(t.home().join("work.inc"), "[core]\n\texcludesFile = ~/ignores\n").unwrap();
    fs::write(
        t.home().join(".gitconfig"),
        "[includeIf \"hasconfig:remote.*.url:https://example.invalid/team/**\"]\n\tpath = ~/work.inc\n",
    ).unwrap();
    let listed = ok(&t.bridge(), &repo, &["ls-files", "--others", "--exclude-standard"]);
    assert!(!listed.contains("new.txt"), "the remote URL conditional include did not apply: {listed}");
    assert!(t.marks().is_empty(), "{:?}", t.marks());
}

#[test]
fn a_linked_checkout_is_not_held_to_the_main_checkouts_worktree_setting() {
    // Codex P2 on #347: git applies the common config's `core.worktree` to the main checkout only, so a repo that sets
    // it to the main checkout still has working linked checkouts.
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    let wt = t.root.join("linked");
    t.git(&repo, &["-c", "core.hooksPath=/dev/null", "worktree", "add", "-q", "--no-checkout", "--detach", wt.to_str().unwrap()]);
    t.git(&repo, &["-c", "core.hooksPath=/dev/null", "config", "core.worktree", repo.to_str().unwrap()]);
    let b = t.bridge();
    assert_eq!(run(&b, &wt, &["rev-parse", "HEAD"]).exit(), Some(0), "the linked checkout");
    assert_eq!(run(&b, &repo, &["rev-parse", "HEAD"]).exit(), Some(0), "the main checkout it names");
    assert!(t.marks().is_empty(), "{:?}", t.marks());
}

#[test]
fn an_active_worktree_root_overrides_the_common_root_for_validation() {
    let t = T::new();
    let repo = t.root.join("repo");
    let wt = t.root.join("linked");
    fs::create_dir(&repo).unwrap();
    t.git(&repo, &["init", "-q"]);
    t.git(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
    t.git(&repo, &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()]);
    t.git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    let common = repo.join(".git/config");
    let active = repo.join(".git/worktrees/linked/config.worktree");
    let set_root = |config: &Path, root: &Path| {
        t.git(&repo, &["config", "--file", config.to_str().unwrap(), "core.worktree", root.to_str().unwrap()]);
    };
    let b = t.bridge();
    let head = || run(&b, &wt, &["rev-parse", "HEAD"]);
    set_root(&common, &wt);
    set_root(&active, &repo);
    let refused = head();
    assert_eq!(refused.exit(), Some(128), "{refused:?}");
    assert!(refused.stderr.contains("the repository's work tree is not the folder asked about"), "{refused:?}");

    set_root(&common, &repo);
    set_root(&active, &wt);
    assert_eq!(head().exit(), Some(0));
    fs::remove_file(active).unwrap();
    assert_eq!(head().exit(), Some(128));
}

#[test]
fn active_worktree_config_overrides_common_settings_without_following_includes() {
    let t = T::new();
    let repo = t.root.join("repo");
    let wt = t.root.join("linked");
    fs::create_dir(&repo).unwrap();
    t.git(&repo, &["init", "-q"]);
    fs::write(repo.join("f.txt"), "one\ntwo\n").unwrap();
    t.git(&repo, &["add", "f.txt"]);
    t.git(&repo, &["commit", "-qm", "base"]);
    t.git(&repo, &["-c", "core.autocrlf=true", "worktree", "add", "-q", "--detach", wt.to_str().unwrap()]);
    t.git(&repo, &["config", "core.autocrlf", "false"]);
    t.git(&repo, &["config", "extensions.worktreeConfig", "yes"]);
    let config = repo.join(".git/worktrees/linked/config.worktree");
    fs::write(config.with_file_name("ignored.inc"), "[core]\n\tautocrlf = false\n").unwrap();
    fs::write(&config, "[core]\n\tautocrlf = true\n[include]\n\tpath = ignored.inc\n").unwrap();
    fs::write(repo.join("f.txt"), "one\r\ntwo\r\n").unwrap();
    let tracked = wt.join("f.txt");
    assert_eq!(fs::read(&tracked).unwrap(), b"one\r\ntwo\r\n");
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    fs::File::options().write(true).open(tracked).unwrap().set_modified(old).unwrap();
    let b = t.bridge();
    assert_eq!(ok(&b, &wt, &["status", "--porcelain"]), "");
    assert!(ok(&b, &repo, &["status", "--porcelain"]).contains("f.txt"));
    t.git(&repo, &["config", "extensions.worktreeConfig", "off"]);
    assert!(ok(&b, &wt, &["status", "--porcelain"]).contains("f.txt"));
}

#[test]
fn a_repo_local_excludes_file_is_not_read() {
    // bhishma L2 on #347: a cloned repo's own config could name any readable file as its excludes file (a file-name
    // oracle). Only the user's global config may name it.
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    fs::write(t.root.join("ignores"), "new.txt\n").unwrap();
    t.git(&repo, &["-c", "core.hooksPath=/dev/null", "config", "core.excludesFile", t.root.join("ignores").to_str().unwrap()]);
    let listed = ok(&t.bridge(), &repo, &["ls-files", "--others", "--exclude-standard"]);
    assert!(listed.contains("new.txt"), "the repo-local excludes file was read: {listed}");
    assert!(t.marks().is_empty(), "{:?}", t.marks());
}

#[test]
fn a_bridge_with_no_scratch_folder_runs_no_repo_call() {
    let t = T::new();
    let (repo, _) = hostile_repo(&t);
    let b = Bridge::new(t.root.join("scripts")).with_home(t.home());
    assert_eq!(run(&b, &repo, &["status", "--porcelain"]).exit(), Some(128));
    assert_eq!(run(&b, &repo, &["rev-parse", "HEAD"]).exit(), Some(128));
    assert_eq!(run(&b, &repo, &["--version"]).exit(), Some(0));
    assert!(t.marks().is_empty(), "{:?}", t.marks());
}

#[test]
fn outside_a_repo_the_call_fails_and_runs_nothing() {
    let t = T::new();
    let plain = t.root.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let o = run(&t.bridge(), &plain, &["status", "--porcelain"]);
    assert_eq!(o.exit(), Some(128), "{o:?}");
    assert!(o.stdout.is_empty());
}

#[test]
fn a_separate_git_directory_can_end_in_a_space() {
    let t = T::new();
    let repo = t.root.join("repo");
    let gitdir = t.root.join("metadata ");
    fs::create_dir(&repo).unwrap();
    t.git(&repo, &["init", "-q", "--separate-git-dir", gitdir.to_str().unwrap()]);
    t.git(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let expected = t.git(&repo, &["rev-parse", "HEAD"]);
    let actual = ok(&t.bridge(), &repo, &["rev-parse", "HEAD"]);
    assert_eq!(actual, expected);
}
