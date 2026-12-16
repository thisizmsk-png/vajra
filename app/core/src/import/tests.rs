use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

const S1: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
const S2: &str = "1a8fad5b-d9cb-469f-a165-70867728950f";

fn tmp(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!("vajra-import-unit-{name}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

type Hook = Box<dyn Fn(&Path)>;

thread_local! {
    static AFTER_SLUG_OPEN: std::cell::RefCell<Option<Hook>> = const { std::cell::RefCell::new(None) };
}

/// Seam: runs right after a slug folder is opened and before it is read.
pub(super) fn after_slug_open(p: &Path) {
    AFTER_SLUG_OPEN.with(|h| {
        if let Some(f) = h.borrow_mut().take() {
            f(p);
        }
    });
}

/// bhishma-319 L3: the slug folder is swapped for a link to another folder between its open and its read. The scan
/// and the confirm both still read the folder they opened (now renamed away), never the link's target.
#[test]
fn a_slug_folder_swapped_for_a_link_after_its_open_redirects_nothing() {
    let d = tmp("slugrace");
    let wt = d.join("wt");
    fs::create_dir_all(wt.join(".git/objects")).unwrap();
    fs::write(wt.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let projects = d.join("projects");
    let s = projects.join(slug(&wt));
    fs::create_dir_all(&s).unwrap();
    fs::write(s.join(format!("{S1}.jsonl")), line(&wt, S1, "t1")).unwrap();
    // Another folder whose transcript also names `wt`: the link would point the read here.
    let elsewhere = d.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join(format!("{S2}.jsonl")), line(&wt, S2, "t2")).unwrap();
    let swap = {
        let (elsewhere, moved) = (elsewhere.clone(), d.join("moved"));
        move || {
            let (elsewhere, moved) = (elsewhere.clone(), moved.clone());
            AFTER_SLUG_OPEN.with(|h| {
                *h.borrow_mut() = Some(Box::new(move |p: &Path| {
                    fs::rename(p, &moved).unwrap();
                    std::os::unix::fs::symlink(&elsewhere, p).unwrap();
                }))
            });
        }
    };
    swap();
    let mut t = Transcripts::open(&projects);
    let mut trunc = false;
    let got: Vec<String> = t.sessions_in(&wt, &|_| false, &mut trunc).into_iter().map(|x| x.session_id).collect();
    assert_eq!(got, vec![S1.to_string()], "the opened folder is read, not the link's target");
    // Put the real folder back, then race the confirm the same way.
    fs::remove_file(&s).unwrap();
    fs::rename(d.join("moved"), &s).unwrap();
    let guard = Guard { home: tmp("slugrace-home"), data: tmp("slugrace-data") };
    assert_eq!(verify_session(&d, &guard, S1, &wt).unwrap(), wt, "the real transcript verifies");
    swap();
    assert!(verify_session(&d, &guard, S2, &wt).is_err(), "S2 lives only behind the link");
}

fn line(cwd: &Path, sid: &str, ts: &str) -> String {
    format!("{{\"type\":\"user\",\"cwd\":\"{}\",\"sessionId\":\"{sid}\",\"timestamp\":\"{ts}\",\"message\":{{\"content\":\"secret words\"}}}}\n", cwd.display())
}

#[test]
fn porcelain_records_parse_with_branch_and_detached() {
    let out = b"worktree /r\0HEAD 1111111111111111111111111111111111111111\0branch refs/heads/main\0\0worktree /w1\0HEAD 22\0branch refs/heads/feat/x\0\0worktree /w2\0HEAD 33\0detached\0locked\0\0";
    let r = parse_porcelain(out).unwrap();
    assert_eq!(r.len(), 3);
    assert_eq!(r[1], Record { path: "/w1".into(), branch: Some("feat/x".into()), detached: false });
    assert_eq!(r[2], Record { path: "/w2".into(), branch: None, detached: true });
}

#[test]
fn an_unknown_porcelain_shape_is_not_guessed_at() {
    assert!(parse_porcelain(b"/r 1111 [main]\n").is_none(), "the human format");
    assert!(parse_porcelain(b"worktree /r\0HEAD 1\0").is_none(), "no record end");
    assert!(parse_porcelain(b"tree /r\0\0").is_none(), "unknown first field");
    assert!(parse_porcelain(b"worktree relative\0\0").is_none(), "a relative path");
}

#[test]
fn the_head_reader_keeps_only_cwd_and_the_first_timestamp() {
    let d = tmp("head");
    let wt = d.join("wt");
    fs::create_dir_all(&wt).unwrap();
    let f = d.join(format!("{S1}.jsonl"));
    fs::write(&f, format!("{{\"type\":\"summary\",\"timestamp\":\"2026-11-01T10:00:00Z\"}}\n{}", line(&wt, S1, "2026-11-01T10:00:05Z"))).unwrap();
    let h = read_head(&f, S1).unwrap();
    assert_eq!(h.cwd, wt);
    assert_eq!(h.started.as_deref(), Some("2026-11-01T10:00:00Z"));
    assert!(h.last_activity.is_some());
    assert!(!format!("{h:?}").contains("secret"), "message text is never kept");
    // Another session's id in the file: not this layout.
    assert!(read_head(&f, S2).is_none());
}

#[test]
fn the_head_reader_is_bounded_and_refuses_links_and_odd_files() {
    let d = tmp("bounds");
    let wt = d.join("wt");
    fs::create_dir_all(&wt).unwrap();
    // The cwd line sits past HEAD_BYTES: not read.
    let far = d.join("far.jsonl");
    fs::write(&far, format!("{}\n{}", "x".repeat(HEAD_BYTES), line(&wt, S1, "t"))).unwrap();
    assert!(read_head(&far, S1).is_none());
    // Past HEAD_LINES lines: not read.
    let deep = d.join("deep.jsonl");
    fs::write(&deep, format!("{}{}", "{}\n".repeat(HEAD_LINES), line(&wt, S1, "t"))).unwrap();
    assert!(read_head(&deep, S1).is_none());
    // A symlink to a good transcript is not followed.
    let good = d.join("good.jsonl");
    fs::write(&good, line(&wt, S1, "t")).unwrap();
    assert!(read_head(&good, S1).is_some());
    std::os::unix::fs::symlink(&good, d.join("link.jsonl")).unwrap();
    assert!(read_head(&d.join("link.jsonl"), S1).is_none());
    // A relative cwd is not a recorded folder.
    let rel = d.join("rel.jsonl");
    fs::write(&rel, "{\"cwd\":\"wt\"}\n").unwrap();
    assert!(read_head(&rel, S1).is_none());
    assert!(read_head(&d, S1).is_none(), "a folder");
}

#[test]
fn slugs_match_the_transcript_folder_names() {
    assert_eq!(slug(Path::new("/Users/me/Dev/my_app.v2")), "-Users-me-Dev-my-app-v2");
}

#[test]
fn a_linked_transcripts_folder_is_refused_and_unrecognised() {
    let d = tmp("linkdir");
    fs::create_dir_all(d.join("real")).unwrap();
    std::os::unix::fs::symlink(d.join("real"), d.join("projects")).unwrap();
    let t = Transcripts::open(&d.join("projects"));
    assert_eq!(t.layout(), Layout::Unrecognised);
    assert_eq!(Transcripts::open(&d.join("missing")).layout(), Layout::Absent);
    assert_eq!(Transcripts::open(&d.join("real")).layout(), Layout::Recognised);
}

#[test]
fn sessions_are_matched_on_the_recorded_cwd_and_files_of_another_shape_mark_the_layout() {
    let d = tmp("sessions");
    let (wt, other) = (d.join("my.wt"), d.join("my-wt"));
    fs::create_dir_all(&wt).unwrap();
    fs::create_dir_all(&other).unwrap();
    let projects = d.join("projects");
    // Both folders share one slug: only the transcript whose cwd is `wt` counts.
    let s = projects.join(slug(&wt));
    fs::create_dir_all(&s).unwrap();
    fs::write(s.join(format!("{S1}.jsonl")), line(&wt, S1, "t1")).unwrap();
    fs::write(s.join(format!("{S2}.jsonl")), line(&other, S2, "t2")).unwrap();
    fs::write(s.join("notes.txt"), "x").unwrap();
    fs::write(s.join("not-a-uuid.jsonl"), line(&wt, S1, "t")).unwrap();
    let mut t = Transcripts::open(&projects);
    let mut trunc = false;
    let got = t.sessions_in(&wt, &|id| id == S1, &mut trunc);
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].session_id.as_str(), got[0].known), (S1, true));
    assert_eq!(t.layout(), Layout::Recognised);
    assert!(!trunc);

    // A folder whose transcripts are all of an unknown shape: unrecognised, nothing listed.
    let d2 = tmp("changed");
    let wt2 = d2.join("wt");
    fs::create_dir_all(&wt2).unwrap();
    let s2 = d2.join("projects").join(slug(&wt2));
    fs::create_dir_all(&s2).unwrap();
    fs::write(s2.join(format!("{S1}.jsonl")), "{\"working_dir\":\"/x\"}\n").unwrap();
    let mut t2 = Transcripts::open(&d2.join("projects"));
    assert!(t2.sessions_in(&wt2, &|_| false, &mut trunc).is_empty());
    assert_eq!(t2.layout(), Layout::Unrecognised);
}
