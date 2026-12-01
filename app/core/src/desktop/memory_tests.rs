//! J7 Memory inbox: one test per criterion it covers (AC-7.1.1, 7.1.2, 7.1.3, 7.1.7, 7.4.1). Engine scripts are fakes
//! in temp dirs; the owner's real data is never touched.

use super::*;
use std::fs;
use std::path::PathBuf;

const SID: &str = "11111111-2222-3333-4444-555555555555";
const STORE: &str = "7983064f57bae28f";

struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Self {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!("vajra-j7-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("home/.claude/skills/vajra/scripts")).unwrap();
        fs::create_dir_all(d.join("repo")).unwrap();
        Self(d)
    }
    fn app(&self) -> App {
        App::open(&self.0.join("data"), &self.0.join("home")).unwrap()
    }
    fn scripts(&self) -> PathBuf {
        self.0.join("home/.claude/skills/vajra/scripts")
    }
    fn repo(&self) -> String {
        self.0.join("repo").to_string_lossy().into_owned()
    }
    /// A fake `vajra_kb.py`: `pending --all --json` prints `all`, plain `pending --json` prints `here`. Every argv is
    /// appended to `argv.log`, so a test can prove which commands ran.
    fn kb(&self, all: &str, here: &str, code: i32) {
        // The answers are files, so any text (controls, bidi) reaches stdout byte for byte.
        fs::write(self.0.join("all.json"), all).unwrap();
        fs::write(self.0.join("here.json"), here).unwrap();
        let d = self.0.to_string_lossy();
        let body = format!(
            "import sys\nopen('{d}/argv.log', 'a').write(' '.join(sys.argv[1:]) + '\\n')\nsys.stdout.write(open('{d}/' + ('all.json' if '--all' in sys.argv else 'here.json'), encoding='utf-8').read())\nsys.exit({code})\n"
        );
        fs::write(self.scripts().join("vajra_kb.py"), body).unwrap();
    }
    fn atman(&self, out: &str, code: i32) {
        use std::os::unix::fs::PermissionsExt;
        let log = self.0.join("argv.log");
        let p = self.scripts().join("atman.sh");
        fs::write(&p, format!("#!/bin/sh\necho \"atman $*\" >> '{}'\ncat <<'EOF'\n{out}\nEOF\nexit {code}\n", log.to_string_lossy())).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn argv_log(&self) -> String {
        fs::read_to_string(self.0.join("argv.log")).unwrap_or_default()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rec(id: &str, store: &str, since: &str, extra: Value) -> Value {
    let mut r = json!({
        "id": id, "project": store, "type": "lesson", "title": format!("title {id}"), "body": "body",
        "scope": {"paths": ["src/a.rs"]}, "applies": "on_topic", "pending_since": since,
        "source": {"kind": "proposed", "session": SID}, "sha256": "a".repeat(64),
    });
    if let (Some(r), Some(e)) = (r.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            r.insert(k.clone(), v.clone());
        }
    }
    r
}

fn pending(recs: &[Value]) -> String {
    json!({"pending": recs}).to_string()
}

const ATMAN: &str = "route-0123456789ab  route 'deploy' -> vajra-deploy (precision 0.91, 10/11 prompts, router missed 3)\n    evidence: {\"followed_by_skill\":10}\nskill-abcdef012345  skill vajra: add bullet (4 failures, 3 sessions)\n    bullet: check its preconditions first\n    evidence: {\"failures\":4}\n\nKnowledge records proposed for the kb (approve with: atman.sh approve <kb-id>):\nkb-aaaaaa  kb lesson: dup (project x)";

// AC-7.1.1: one inbox of kb and Atman proposals, each with type, title, body, scope, applies and trigger.
#[test]
fn inbox_lists_kb_and_atman_proposals_with_their_fields() {
    let t = Tmp::new();
    let mine = rec("kb-000001", STORE, "2026-12-01T09:00:00Z", json!({}));
    t.kb(&pending(std::slice::from_ref(&mine)), &pending(&[mine]), 0);
    t.atman(ATMAN, 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    let items = r["items"].as_array().unwrap();
    assert_eq!(r["total"], 3, "{r}");
    let kb = &items[0];
    assert_eq!((kb["source"].as_str(), kb["id"].as_str(), kb["type"].as_str()), (Some("kb"), Some("kb-000001"), Some("lesson")));
    assert_eq!(kb["title"], "title kb-000001");
    assert_eq!(kb["body"], "body");
    assert_eq!(kb["paths"], json!(["src/a.rs"]));
    assert_eq!(kb["requested_applies"], "on_topic");
    assert_eq!(kb["store"], STORE);
    assert_eq!(kb["trigger"]["session"], SID);
    let ids: Vec<&str> = items.iter().filter_map(|i| i["id"].as_str()).collect();
    // Undated Atman proposals come after the dated, in Atman's order reversed (it prints oldest first).
    assert_eq!(ids, ["kb-000001", "skill-abcdef012345", "route-0123456789ab"], "Atman's kb section is not listed twice");
    assert_eq!(items[2]["type"], "route");
    assert_eq!(items[1]["body"], "check its preconditions first");
    assert_eq!(items[1]["evidence"], "{\"failures\":4}");
    assert_eq!(r["problems"], json!([]));
}

// AC-7.1.1: newest 200 first, with the total count.
#[test]
fn inbox_is_newest_first_capped_at_200_with_the_total() {
    let t = Tmp::new();
    let recs: Vec<Value> = (0..230).map(|i| rec(&format!("kb-{i:06x}"), STORE, &format!("2026-11-{:02}T{:02}:00:00Z", 1 + i / 24, i % 24), json!({}))).collect();
    t.kb(&pending(&recs), &pending(&[]), 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    let items = r["items"].as_array().unwrap();
    assert_eq!((items.len(), r["total"].as_u64()), (INBOX_MAX, Some(230)));
    assert_eq!(items[0]["id"], format!("kb-{:06x}", 229), "newest first");
    let since: Vec<&str> = items.iter().map(|i| i["since"].as_str().unwrap()).collect();
    assert!(since.windows(2).all(|w| w[0] >= w[1]), "sorted newest first");
}

// AC-7.1.1: the trigger links to the run that produced it, through the app's run index.
#[test]
fn trigger_links_the_run_by_session() {
    let t = Tmp::new();
    t.kb(&pending(&[rec("kb-000001", STORE, "2026-12-01T09:00:00Z", json!({}))]), &pending(&[]), 0);
    let app = t.app();
    let e = runindex::Entry { campaign: "deliver-x".into(), session_id: SID.into(), run_id: "run-1".into(), cwd: t.0.join("repo"), lead_session_id: None, provider: None };
    runindex::append(&t.0.join("data/runs.jsonl"), &e).unwrap();
    let r = app.memory_inbox(&t.repo()).unwrap();
    assert_eq!((r["items"][0]["trigger"]["campaign"].as_str(), r["items"][0]["trigger"]["run_id"].as_str()), (Some("deliver-x"), Some("run-1")));
}

// AC-7.4.1: a fix-round lesson written by the workflow shows its criterion and fix round as its trigger.
#[test]
fn fix_round_lesson_shows_criterion_and_round_as_trigger() {
    let t = Tmp::new();
    let lesson = rec(
        "kb-000002",
        STORE,
        "2026-12-01T09:00:00Z",
        json!({
            "title": "Fix round 2: login returns 200 failed, then passed",
            "body": "AC-1 \"login returns 200\" failed in round 1 (npm test exit 1: boom) and passed in round 2 with npm test.",
        }),
    );
    t.kb(&pending(&[lesson]), &pending(&[]), 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    let fr = &r["items"][0]["trigger"]["fix_round"];
    assert_eq!(fr["round"], 2);
    assert_eq!(fr["criterion"], "login returns 200");
    assert_eq!(fr["criterion_id"], "AC-1");
}

#[test]
fn fix_round_parses_only_the_workflow_shape() {
    assert_eq!(fix_round("lesson", "Fix round 3: the test suite failed, then passed", "The test suite failed in round 2 and passed in round 3.").unwrap()["criterion_id"], Value::Null);
    assert_eq!(fix_round("lesson", "Fix round 3: a and more failed, then passed", "AC-9 \"a\" failed")
        .unwrap()["criterion"], "a");
    assert!(fix_round("decision", "Fix round 2: x failed, then passed", "").is_none(), "only lessons");
    assert!(fix_round("lesson", "Fix round two: x failed, then passed", "").is_none());
    assert!(fix_round("lesson", "Some lesson", "").is_none());
    assert_eq!(fix_round("lesson", "Fix round 1: x failed, then passed", "$(rm -rf) \"x\"").unwrap()["criterion_id"], Value::Null, "an id is only letters, digits and - _ .");
}

// AC-7.1.2: text is passed as data, never trusted: the body is capped at the ledger's 2,000 characters.
#[test]
fn body_is_capped_and_text_is_passed_unchanged() {
    let t = Tmp::new();
    let long = "x".repeat(5000);
    let tricky = "a\u{202e}b\u{200b}c\u{1b}[31m<script>";
    t.kb(&pending(&[rec("kb-000003", STORE, "2026-12-01T09:00:00Z", json!({"body": long, "title": tricky}))]), &pending(&[]), 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    assert_eq!(r["items"][0]["body"].as_str().unwrap().chars().count(), MAX_BODY);
    assert_eq!(r["items"][0]["title"], tricky, "the UI makes controls visible; the core does not rewrite text");
}

// Malformed records are not offered: what is shown is exactly what the engine would act on.
#[test]
fn malformed_records_are_left_out() {
    let bad = [
        json!({"id": "kb-zzzzzz", "project": STORE, "type": "lesson", "title": "t"}),
        json!({"id": "kb-000001", "project": "../x", "type": "lesson", "title": "t"}),
        json!({"id": "kb-000001", "project": STORE, "type": "evil", "title": "t"}),
        json!({"id": "kb-000001", "project": STORE, "type": "lesson", "title": ""}),
        json!("kb-000001"),
    ];
    assert_eq!(parse_kb_pending(&pending(&bad)).unwrap().len(), 0);
    assert!(parse_kb_pending("{\"pending\": [").is_none());
    assert!(parse_kb_pending("not json").is_none());
}

// AC-7.1.3: always, global scope and a ** glob are each flagged as requested by the agent.
#[test]
fn wide_requests_are_flagged() {
    let recs = [
        rec("kb-000001", STORE, "1", json!({"requested_applies": "always"})),
        rec("kb-000002", "global", "2", json!({})),
        rec("kb-000003", STORE, "3", json!({"scope": {"paths": ["src/**"]}})),
        rec("kb-000004", STORE, "4", json!({})),
    ];
    let items = parse_kb_pending(&pending(&recs)).unwrap();
    let wide: Vec<Value> = items.iter().map(|i| i["requested_wide"].clone()).collect();
    assert_eq!(wide, [json!(["always"]), json!(["global"]), json!(["broad_paths"]), json!([])]);
    assert_eq!(items[0]["requested_applies"], "always");
    // Routes are global by nature: approving one needs the explicit global choice.
    assert_eq!(parse_atman_review(ATMAN)[0]["requested_wide"], json!(["global"]));
}

// AC-7.1.7: each action gives the exact command for the owner's own terminal; Forget only for this folder's store.
#[test]
fn actions_are_terminal_commands_and_forget_needs_this_store() {
    let t = Tmp::new();
    let here = rec("kb-000001", STORE, "2", json!({"requested_applies": "always"}));
    let other = rec("kb-000002", "global", "1", json!({}));
    t.kb(&pending(&[here.clone(), other]), &pending(&[here]), 0);
    t.atman(ATMAN, 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    let kb = "python3 ~/.claude/skills/vajra/scripts/vajra_kb.py";
    let c = &r["items"][0]["commands"];
    assert_eq!(c["approve"], format!("{kb} approve kb-000001"));
    assert_eq!(c["approve_always"], format!("{kb} approve kb-000001 --always"));
    assert_eq!(c["reject"], format!("{kb} reject kb-000001"));
    assert_eq!(c["forget"], format!("cd {} && {kb} forget kb-000001", sh_quote(&t.repo())));
    assert_eq!(r["items"][1]["commands"]["forget"], Value::Null, "the global store is not this folder's: forget there would miss it");
    let route = r["items"].as_array().unwrap().iter().find(|i| i["id"] == "route-0123456789ab").unwrap();
    assert_eq!(route["commands"]["approve"], "bash ~/.claude/skills/vajra/scripts/atman.sh approve route-0123456789ab");
    assert_eq!(route["commands"]["forget"], Value::Null);
    assert_eq!(route["commands"]["approve_always"], Value::Null);
}

// PR 320 review: a record in another project's store is never marked as this project's, and gets no Forget here.
#[test]
fn only_this_folders_records_are_marked_own_store() {
    let t = Tmp::new();
    let mine = rec("kb-000001", STORE, "3", json!({}));
    let other = rec("kb-000002", "aaaaaaaaaaaaaaaa", "2", json!({}));
    let global = rec("kb-000003", "global", "1", json!({}));
    t.kb(&pending(&[mine.clone(), other, global]), &pending(&[mine]), 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    let own: Vec<(&str, bool)> = r["items"].as_array().unwrap().iter().map(|i| (i["id"].as_str().unwrap(), i["own_store"].as_bool().unwrap())).collect();
    // Other projects' records come after this project's and global (PR 320 review).
    assert_eq!(own, [("kb-000001", true), ("kb-000003", false), ("kb-000002", false)]);
    assert_eq!(r["items"][2]["commands"]["forget"], Value::Null, "another project's record can't be forgotten from here");
    // This folder has no pending records of its own: nothing is this project's.
    let t2 = Tmp::new();
    t2.kb(&pending(&[rec("kb-000002", "aaaaaaaaaaaaaaaa", "2", json!({}))]), &pending(&[]), 0);
    assert_eq!(t2.app().memory_inbox(&t2.repo()).unwrap()["items"][0]["own_store"], false);
}

// PR 320 review: records from two project stores are labelled by scope. This folder's own is "here", the global store
// is "global", and the other project's is "other", named when it is a registered project (its git common dir hashes to
// the store id, as the engine computes it), else unnamed.
#[test]
fn each_store_is_labelled_here_global_or_another_project_by_name() {
    let t = Tmp::new();
    // A second project, registered in the app, with a git dir of its own.
    let proj = t.0.join("shop");
    fs::create_dir_all(proj.join(".git/objects")).unwrap();
    fs::write(proj.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    crate::desktop::test_project(&t.0.join("data"), &t.0.join("home"), &proj);
    let common = fs::canonicalize(proj.join(".git")).unwrap();
    let shop = crate::control::sha256::hex_digest(common.to_string_lossy().as_bytes())[..16].to_string();
    let mine = rec("kb-000001", STORE, "4", json!({}));
    let recs = [mine.clone(), rec("kb-000002", &shop, "3", json!({})), rec("kb-000003", "bbbbbbbbbbbbbbbb", "2", json!({})), rec("kb-000004", "global", "1", json!({}))];
    t.kb(&pending(&recs), &pending(&[mine]), 0);
    t.atman(ATMAN, 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    let got: Vec<(&str, &str, Value)> = r["items"].as_array().unwrap().iter().map(|i| (i["id"].as_str().unwrap(), i["scope"].as_str().unwrap(), i["store_name"].clone())).collect();
    assert_eq!(
        got,
        [
            ("kb-000001", "here", Value::Null),
            ("kb-000004", "global", Value::Null),
            ("skill-abcdef012345", "global", Value::Null),
            ("route-0123456789ab", "global", Value::Null),
            ("kb-000002", "other", json!("shop")),
            ("kb-000003", "other", Value::Null),
        ],
        "this project with global first, then other projects; only a registered project gets a name"
    );
    assert_eq!(r["counts"], json!({"ours": 4, "others": 2}));
    // A record in the registered project's store is still not this folder's.
    assert_eq!(r["items"][4]["own_store"], false);
    assert_eq!(r["items"][4]["commands"]["forget"], Value::Null);
}

// PR 320 review: kb ids are unique only within a store, and approve and reject look in the current folder's store
// first, then in the others in sorted order. An id pending in several stores is bound to the selected record's store
// (this folder, or the root folder for global), or not offered at all for another project; a unique id is unchanged.
#[test]
fn an_id_pending_in_two_stores_is_bound_to_its_store_or_not_offered() {
    let t = Tmp::new();
    let kb = "python3 ~/.claude/skills/vajra/scripts/vajra_kb.py";
    let mine = rec("kb-000001", STORE, "4", json!({"requested_applies": "always"}));
    let recs = [
        mine.clone(),
        rec("kb-000001", "global", "3", json!({})),
        rec("kb-000001", "aaaaaaaaaaaaaaaa", "2", json!({})),
        rec("kb-000002", "aaaaaaaaaaaaaaaa", "1", json!({})),
    ];
    t.kb(&pending(&recs), &pending(&[mine]), 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    let items = r["items"].as_array().unwrap();
    let find = |store: &str, id: &str| items.iter().find(|i| i["store"] == store && i["id"] == id).unwrap().clone();
    let here = find(STORE, "kb-000001");
    let cd = format!("cd {} && ", sh_quote(&t.repo()));
    assert_eq!(here["commands"]["approve"], format!("{cd}{kb} approve kb-000001"));
    assert_eq!(here["commands"]["approve_always"], format!("{cd}{kb} approve kb-000001 --always"));
    assert_eq!(here["commands"]["reject"], format!("{cd}{kb} reject kb-000001"));
    assert_eq!(here["same_id_elsewhere"], true);
    let global = find("global", "kb-000001");
    assert_eq!(global["commands"]["approve"], format!("cd '/' && {kb} approve kb-000001"));
    assert_eq!(global["commands"]["reject"], format!("cd '/' && {kb} reject kb-000001"));
    let other = find("aaaaaaaaaaaaaaaa", "kb-000001");
    assert_eq!(other["commands"], json!({"approve": null, "approve_always": null, "reject": null, "forget": null}), "no folder the app can vouch for");
    assert_eq!(other["same_id_elsewhere"], true);
    // A unique id in another project's store keeps its plain commands: nothing else can match it.
    let unique = find("aaaaaaaaaaaaaaaa", "kb-000002");
    assert_eq!(unique["commands"]["approve"], format!("{kb} approve kb-000002"));
    assert_eq!(unique["same_id_elsewhere"], false);
}

// PR 320 review: Atman's review prints no times and lists oldest first. Times come from each proposal's own file, so
// the newest 200 holds the newest of both sources; a file that is not that proposal's, or an odd time, is ignored.
#[test]
fn the_cap_keeps_the_newest_of_kb_and_atman_together() {
    let t = Tmp::new();
    let recs: Vec<Value> = (0..210).map(|i| rec(&format!("kb-{i:06x}"), "global", &format!("2026-11-{:02}T{:02}:00:00Z", 2 + i / 24, i % 24), json!({}))).collect();
    t.kb(&pending(&recs), &pending(&[]), 0);
    // Oldest first, as Atman prints them.
    let ids = ["route-000000000001", "route-000000000002", "route-000000000003", "route-000000000004", "route-000000000005"];
    let review: String = ids.iter().map(|i| format!("{i}  route 'x' -> vajra-x (precision 0.9)\n")).collect();
    t.atman(&review, 0);
    let dir = t.0.join("home/.claude/vajra/proposals");
    fs::create_dir_all(&dir).unwrap();
    let put = |id: &str, body: Value| fs::write(dir.join(format!("{id}.json")), body.to_string()).unwrap();
    put(ids[0], json!({"id": ids[0], "created": "2026-10-01T00:00:00Z"})); // older than every kb record: cut
    put(ids[1], json!({"id": ids[1], "created": "2026-12-01T10:00:00Z"})); // the newest of all
    put(ids[2], json!({"id": "route-00000000000f", "created": "2026-12-09T00:00:00Z"})); // another proposal's: ignored
    put(ids[3], json!({"id": ids[3], "created": "tomorrow"})); // not Atman's format: ignored
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    let items = r["items"].as_array().unwrap();
    assert_eq!((items.len(), r["total"].as_u64()), (INBOX_MAX, Some(215)));
    assert_eq!((items[0]["id"].as_str(), items[0]["since"].as_str()), (Some(ids[1]), Some("2026-12-01T10:00:00Z")), "a new Atman proposal leads");
    assert_eq!(items[1]["id"], format!("kb-{:06x}", 209));
    assert!(!items.iter().any(|i| i["id"] == ids[0]), "an old Atman proposal is cut like an old kb record");
    // Without kb records: dated first, then the undated in Atman's order reversed (newest first).
    let few = Tmp::new();
    few.kb(&pending(&[]), &pending(&[]), 0);
    few.atman(&review, 0);
    let fdir = few.0.join("home/.claude/vajra/proposals");
    fs::create_dir_all(&fdir).unwrap();
    fs::write(fdir.join(format!("{}.json", ids[1])), json!({"id": ids[1], "created": "2026-12-01T10:00:00Z"}).to_string()).unwrap();
    let r = few.app().memory_inbox(&few.repo()).unwrap();
    let order: Vec<&str> = r["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(order, [ids[1], ids[4], ids[3], ids[2], ids[0]], "dated first, then Atman's own order newest first");
}

// PR 320 review: the newest 200 is per view, so other projects' records can't push this project's out of the list.
#[test]
fn the_cap_is_per_view_with_a_count_for_each() {
    let t = Tmp::new();
    let others: Vec<Value> = (0..210).map(|i| rec(&format!("kb-{i:06x}"), "aaaaaaaaaaaaaaaa", &format!("2026-11-{:02}T{:02}:00:00Z", 2 + i / 24, i % 24), json!({}))).collect();
    let mut all = others.clone();
    let old = rec("kb-0fffff", STORE, "2026-10-01T00:00:00Z", json!({}));
    all.push(old.clone());
    t.kb(&pending(&all), &pending(&[old]), 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    let items = r["items"].as_array().unwrap();
    assert_eq!((r["total"].as_u64(), r["counts"].clone()), (Some(211), json!({"ours": 1, "others": 210})));
    assert_eq!(items.len(), 1 + INBOX_MAX);
    assert_eq!((items[0]["id"].as_str(), items[0]["scope"].as_str()), (Some("kb-0fffff"), Some("here")), "this project's oldest record is still listed");
    assert!(items[1..].iter().all(|i| i["scope"] == "other"));
}

// bhishma L2 on #320: a folder name with a control character shows as an escape but would copy as the real byte, so
// Forget is not offered for it.
#[test]
fn forget_is_not_offered_for_a_folder_with_a_control_character() {
    assert_eq!(command_for("forget", "kb", "kb-000001", false, Some("/a\nb")), None);
    assert_eq!(command_for("forget", "kb", "kb-000001", false, Some("/a\u{1b}[2Jb")), None);
    assert!(command_for("forget", "kb", "kb-000001", false, Some("/a b")).is_some());
}

#[test]
fn commands_refuse_ids_that_are_not_ids() {
    assert_eq!(command_for("approve", "kb", "kb-00000g", false, None), None);
    assert_eq!(command_for("approve", "kb", "kb-0001; rm -rf ~", false, None), None);
    assert_eq!(command_for("approve", "atman", "route-0123", false, None), None);
    assert_eq!(command_for("gc", "kb", "kb-000001", false, None), None, "the app never offers gc");
    assert_eq!(sh_quote("/a b/it's"), "'/a b/it'\\''s'");
}

// The app only reads: it runs `pending` and `review`, never approve, reject, forget or gc.
#[test]
fn reading_the_inbox_runs_only_read_commands() {
    let t = Tmp::new();
    t.kb(&pending(&[rec("kb-000001", STORE, "1", json!({}))]), &pending(&[]), 0);
    t.atman(ATMAN, 0);
    t.app().memory_inbox(&t.repo()).unwrap();
    let log = t.argv_log();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 3, "{log}");
    assert!(lines.iter().all(|l| l.ends_with("pending --all --json") || l.ends_with("pending --json") || l == &"atman review"), "{log}");
}

// A failed or cut engine run is reported as a problem, never half-parsed.
#[test]
fn a_failed_source_is_reported_not_guessed() {
    let t = Tmp::new();
    t.kb(&pending(&[rec("kb-000001", STORE, "1", json!({}))]), &pending(&[]), 2);
    t.atman("garbage", 1);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    assert_eq!(r["items"], json!([]));
    assert_eq!(r["problems"], json!(["kb", "atman"]));
}

#[test]
fn no_atman_script_is_not_a_problem() {
    let t = Tmp::new();
    t.kb(&pending(&[]), &pending(&[]), 0);
    let r = t.app().memory_inbox(&t.repo()).unwrap();
    assert_eq!((r["total"].as_u64(), r["problems"].clone()), (Some(0), json!([])));
}

// AC-7.1.7 and the "no entry point" part of AC-7.1.8: the app has no command that approves, rejects, forgets, retires
// or supersedes memory, and no engine call that does. The only memory command is the read.
#[test]
fn no_command_or_bridge_request_changes_memory() {
    let main = include_str!("../main.rs");
    let handlers = main.split("generate_handler![").nth(1).and_then(|s| s.split(']').next()).unwrap();
    let names: Vec<&str> = handlers.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    assert!(names.contains(&"memory_inbox"));
    for n in &names {
        let memoryish = n.contains("memory") || n.contains("kb_") || n.contains("atman");
        assert!(!memoryish || matches!(*n, "memory_inbox" | "kb_search"), "unexpected memory command {n}");
    }
    let bridge = include_str!("../vajra/bridge.rs");
    for word in ["\"approve\"", "\"reject\"", "\"forget\"", "\"retire\"", "\"supersede\"", "\"gc\"", "desktop-approval", "desktop-enroll"] {
        assert!(!bridge.contains(word), "the bridge must not run {word}");
    }
}

#[test]
fn repo_must_be_an_existing_absolute_folder() {
    let t = Tmp::new();
    assert!(t.app().memory_inbox("relative").is_err());
    assert!(t.app().memory_inbox("/no/such/folder/j7").is_err());
}
