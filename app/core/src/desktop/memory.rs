//! J7 Project memory, the Memory inbox (US-7.1, ADR-12). A view on the ledger and Atman, never a second store: the
//! inbox reads `vajra_kb.py pending --all --json` and `atman.sh review` through the script bridge, as every other engine
//! call does, and writes nothing.
//!
//! - AC-7.1.1: one list, newest 200 first, with the total; each item has its type, title, body, requested scope and
//!   applies, and its trigger (run, session, and for a fix-round lesson the criterion and round, AC-7.4.1).
//! - AC-7.1.2: text is passed through as data. The UI shows it as plain text with controls made visible; the body is
//!   capped here at the ledger's 2,000 characters so nothing longer ever reaches the screen.
//! - AC-7.1.3: an `always` request, a global store or a `**` path is flagged as "requested by the agent".
//! - AC-7.1.7: every action is answered with the exact engine command the owner runs in their own terminal, where the
//!   engine's own human gate asks them; the app writes no approval (see `command_for`).
//! - The app never calls `gc` or any other command that changes the ledger.

use serde_json::{json, Value};

use super::{fail, repo_dir, runindex, App, Res};
use crate::vajra::bridge::Request;

/// AC-7.1.1: the inbox lists at most this many per view (this project with global, other projects), newest first,
/// and says how many there are.
pub const INBOX_MAX: usize = 200;
/// The ledger's body cap (`MAX_BODY` in `vajra_kb.py`).
pub const MAX_BODY: usize = 2000;
const MAX_TITLE: usize = 120;
const MAX_PATHS: usize = 32;
const MAX_PATH: usize = 300;

const KB_TYPES: [&str; 5] = ["decision", "fact", "lesson", "delivery", "pitfall"];

fn cap(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn is_kb_id(s: &str) -> bool {
    s.len() == 9 && s.starts_with("kb-") && s[3..].bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn is_atman_id(s: &str) -> bool {
    let Some((kind, hex)) = s.split_once('-') else { return false };
    matches!(kind, "route" | "skill" | "agent") && hex.len() == 12 && hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn is_store(s: &str) -> bool {
    s == "global" || (s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
}

/// AC-7.4.1: the trigger of a fix-round lesson, from the title and body the workflow writes (`vajra-deliver.js`,
/// "Fix round N: <criterion> failed, then passed" and "<id> \"<criterion>\" failed in round A ... passed in round N").
/// `None` for anything else.
pub fn fix_round(kind: &str, title: &str, body: &str) -> Option<Value> {
    if kind != "lesson" {
        return None;
    }
    let rest = title.strip_prefix("Fix round ")?;
    let (n, tail) = rest.split_once(": ")?;
    let round: u32 = n.parse().ok()?;
    let tail = tail.strip_suffix(" failed, then passed")?;
    let criterion = tail.strip_suffix(" and more").unwrap_or(tail);
    // The body names the criterion id first (`AC-1 "text" failed in round 1 ...`); the suite case has no id.
    let id = body
        .split_once(" \"")
        .map(|(id, _)| id)
        .filter(|id| !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.'));
    Some(json!({"kind": "fix_round", "round": round, "criterion": cap(criterion, MAX_TITLE), "criterion_id": id}))
}

/// One pending kb record from `pending --all --json` as an inbox item, or `None` when it is malformed (it is then not
/// offered: what the owner sees is exactly what the engine would approve).
fn kb_item(r: &Value) -> Option<Value> {
    let id = str_of(r, "id");
    let store = str_of(r, "project");
    let kind = str_of(r, "type");
    let title = str_of(r, "title");
    if !is_kb_id(id) || !is_store(store) || !KB_TYPES.contains(&kind) || title.is_empty() {
        return None;
    }
    let body = str_of(r, "body");
    let scope = r.get("scope").filter(|v| v.is_object());
    let paths: Vec<String> = scope
        .and_then(|s| s.get("paths"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).take(MAX_PATHS).map(|p| cap(p, MAX_PATH)).collect())
        .unwrap_or_default();
    let source = r.get("source").filter(|v| v.is_object());
    let session = source.and_then(|s| s.get("session")).and_then(Value::as_str).filter(|s| crate::ids::valid_session_id(s));
    let requested_applies = if str_of(r, "requested_applies") == "always" { "always" } else { "on_topic" };
    let sha = str_of(r, "sha256");
    let sha = (sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then_some(sha);
    let wide: Vec<&str> = [
        (requested_applies == "always").then_some("always"),
        (store == "global").then_some("global"),
        paths.iter().any(|p| p.contains("**")).then_some("broad_paths"),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some(json!({
        "source": "kb",
        "id": id,
        "store": store,
        "type": if kind == "fact" { "rule" } else { kind },
        "title": cap(title, MAX_TITLE),
        "body": cap(body, MAX_BODY),
        "paths": paths,
        "requested_applies": requested_applies,
        "requested_wide": wide,
        "since": cap(str_of(r, "pending_since"), 40),
        "sha256": sha,
        "trigger": {
            "session": session,
            "fix_round": fix_round(kind, title, body),
        },
    }))
}

/// `vajra_kb.py pending --all --json`: the pending kb records, malformed ones left out.
pub fn parse_kb_pending(stdout: &str) -> Option<Vec<Value>> {
    let v: Value = serde_json::from_str(stdout.trim()).ok()?;
    Some(v.get("pending")?.as_array()?.iter().filter_map(kb_item).collect())
}

/// `atman.sh review`: Atman's own pending proposals (routes, and skill or agent bullets). Its kb section repeats the kb
/// pending list (already read as JSON), so it is skipped. The text is Atman's (`describe`, `_clean_bullet`): one line
/// `<id>  <description>`, then indented `bullet:`, `evidence:` and `WARNING:` lines.
/// When Atman created proposal `id`: the `created` field of its own proposal file (`<id>.json`, as Atman's
/// `load_proposals` reads it). Only a regular file, at most 256 KiB, whose `id` is this id, and only a time in Atman's
/// one format (`YYYY-MM-DDTHH:MM:SSZ`), so it sorts with the ledger's times. Anything else is `None`. Only a sort key.
pub fn atman_created(dir: &std::path::Path, id: &str) -> Option<String> {
    if !is_atman_id(id) {
        return None;
    }
    let p = dir.join(format!("{id}.json"));
    let meta = std::fs::symlink_metadata(&p).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    let v: Value = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
    if str_of(&v, "id") != id {
        return None;
    }
    let t = str_of(&v, "created");
    let shape = t.len() == 20
        && t.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            19 => b == b'Z',
            _ => b.is_ascii_digit(),
        });
    shape.then(|| t.to_string())
}

pub fn parse_atman_review(stdout: &str) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for line in stdout.lines() {
        if line.starts_with("Knowledge records proposed for the kb") {
            break;
        }
        if let Some(rest) = line.strip_prefix("    ") {
            let Some(cur) = out.last_mut() else { continue };
            if let Some(b) = rest.strip_prefix("bullet: ") {
                cur["body"] = json!(cap(b, MAX_BODY));
            } else if let Some(e) = rest.strip_prefix("evidence: ") {
                cur["evidence"] = json!(cap(e, MAX_BODY));
            } else if rest.starts_with("WARNING: ") {
                cur["warning"] = json!(cap(rest, 300));
            }
            continue;
        }
        let Some((id, desc)) = line.split_once("  ") else { continue };
        if !is_atman_id(id) {
            continue;
        }
        let kind = id.split('-').next().unwrap_or("route");
        out.push(json!({
            "source": "atman",
            "id": id,
            "store": "global",
            "type": if kind == "route" { "route" } else { kind },
            "title": cap(desc.trim(), MAX_TITLE * 2),
            "body": "",
            "paths": [],
            // Routes are global: approving one always needs the owner's explicit global confirmation (AC-7.1.3).
            "requested_applies": "on_topic",
            "requested_wide": if kind == "route" { json!(["global"]) } else { json!([]) },
            "since": "",
            "sha256": null,
            "trigger": {"session": null, "fix_round": null},
        }));
    }
    out
}

/// One shell word: the text in single quotes, each `'` written as `'\''`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The exact command the owner runs in their own terminal for `action` on an item (AC-7.1.7, POS-3.1). The engine's
/// human gate asks them there; the app never runs it. `None` for an action this item can't take. `here`: the project
/// folder, when the item is in that folder's own store. `forget` acts only on the store of the folder it runs in, so it
/// is offered only then, starting with a `cd` there; `approve` and `reject` find the record in any store, current folder
/// first, so `memory_inbox` binds them to the record's store when its id is pending in more than one store.
pub fn command_for(action: &str, source: &str, id: &str, always: bool, here: Option<&str>) -> Option<String> {
    let kb = "python3 ~/.claude/skills/vajra/scripts/vajra_kb.py";
    let atman = "bash ~/.claude/skills/vajra/scripts/atman.sh";
    match (source, action) {
        ("kb", "approve") if is_kb_id(id) => Some(format!("{kb} approve {id}{}", if always { " --always" } else { "" })),
        ("kb", "reject") if is_kb_id(id) => Some(format!("{kb} reject {id}")),
        // A folder name with a control character would show as an escape but copy as the real byte (bhishma L2 on
        // #320): Forget is then not offered.
        ("kb", "forget") if is_kb_id(id) => here.filter(|d| !d.chars().any(char::is_control)).map(|dir| format!("cd {} && {kb} forget {id}", sh_quote(dir))),
        ("atman", "approve") if is_atman_id(id) => Some(format!("{atman} approve {id}")),
        ("atman", "reject") if is_atman_id(id) => Some(format!("{atman} reject {id}")),
        _ => None,
    }
}

impl App {
    /// The Memory inbox (AC-7.1.1): pending kb records from every store and Atman's proposals, newest first, at most
    /// `INBOX_MAX`, with the total. `repo` is the project folder the kb commands run in. A source that fails or whose
    /// output was cut is reported, never half-parsed.
    pub fn memory_inbox(&self, repo: &str) -> Res {
        let repo = repo_dir(repo)?;
        let pending = |all: bool| -> Result<Option<Vec<Value>>, Value> {
            let o = self.bridge.run(&Request::KbPending { repo: repo.clone(), all }).map_err(|e| fail("kb_failed", e))?;
            // A cut buffer or a failed run is never half-parsed: partial JSON could name the wrong records.
            Ok(o.stdout_whole().filter(|_| o.exit() == Some(0)).and_then(parse_kb_pending))
        };
        let mut problems: Vec<&str> = Vec::new();
        let mut items = match pending(true)? {
            Some(v) => v,
            None => {
                problems.push("kb");
                Vec::new()
            }
        };
        // This folder's own records (`pending` without `--all` lists only this folder's store): the ones this view may
        // call "this project", and the ones `forget` acts on when run here. Matched by store and id, so a record in
        // another project's store is never labelled as this one's (PR 320 review). Unknown means none are.
        let own: std::collections::HashSet<(String, String)> = pending(false)?
            .unwrap_or_default()
            .iter()
            .map(|r| (str_of(r, "store").to_string(), str_of(r, "id").to_string()))
            .collect();
        // Atman is optional on older engines: a missing script is "not installed", not a failure of the inbox.
        if self.bridge.scripts_dir.join("atman.sh").is_file() {
            match self.bridge.run(&Request::AtmanReview) {
                Ok(o) if o.exit() == Some(0) && o.whole() => {
                    // `review` prints no times, oldest first (PR 320 review). The time comes from the proposal file
                    // that names each listed id; the review stays the source of what is pending. Undated ones keep
                    // Atman's order reversed, newest first.
                    let mut got = parse_atman_review(&o.stdout);
                    let dir = self.home.join(".claude").join("vajra").join("proposals");
                    for it in &mut got {
                        if let Some(t) = atman_created(&dir, str_of(it, "id")) {
                            it["since"] = json!(t);
                        }
                    }
                    got.reverse();
                    items.extend(got);
                }
                _ => problems.push("atman"),
            }
        }
        let runs = runindex::entries(&self.data.join("runs.jsonl"));
        for it in &mut items {
            link_run(it, &runs);
        }
        // Newest first across both sources, before the cap; an item with no time goes after the dated ones.
        items.sort_by(|a, b| str_of(b, "since").cmp(str_of(a, "since")));
        // Scope (PR 320 review): "here" only for a record this folder's own pending list names; "global" for the global
        // store and Atman (its proposals are global); "other" for any other project's store, named when a registered
        // project's git common dir hashes to it (the engine's store id), else unnamed. A name never makes it "here".
        let names = self.store_names();
        let dir = repo.to_string_lossy().into_owned();
        // kb ids are unique only within a store (PR 320 review). The engine's approve and reject look first in the store
        // of the folder they run in, then in every other store in sorted order, so an id pending in two stores could
        // act on the wrong one. Counted over every pending record, before the cap.
        let mut uses: std::collections::HashMap<String, usize> = Default::default();
        for it in items.iter().filter(|i| str_of(i, "source") == "kb") {
            *uses.entry(str_of(it, "id").to_string()).or_default() += 1;
        }
        for it in &mut items {
            let (src, id, store) = (str_of(it, "source").to_string(), str_of(it, "id").to_string(), str_of(it, "store").to_string());
            let mine = src == "kb" && own.contains(&(store.clone(), id.clone()));
            let scope = if mine { "here" } else if store == "global" { "global" } else { "other" };
            it["own_store"] = json!(mine);
            it["scope"] = json!(scope);
            it["store_name"] = if scope == "other" { json!(names.get(&store)) } else { Value::Null };
            // A unique id can only reach this record (or stop at an active record with the same id: the engine then
            // refuses). A shared one is bound to its store by running where that store comes first: this folder for its
            // own store, the root folder (outside git) for global. Another project's store has no folder the app can
            // vouch for, so it gets no approve or reject here.
            let shared = src == "kb" && uses.get(&id).copied().unwrap_or(0) > 1;
            let bind_to = match scope {
                "here" if !dir.chars().any(char::is_control) => Some(dir.as_str()),
                "global" => Some("/"),
                _ => None,
            };
            let at = |c: Option<String>| -> Option<String> {
                if !shared {
                    return c;
                }
                bind_to.and_then(|d| c.map(|c| format!("cd {} && {c}", sh_quote(d))))
            };
            it["same_id_elsewhere"] = json!(shared);
            it["commands"] = json!({
                "approve": at(command_for("approve", &src, &id, false, None)),
                "approve_always": at(command_for("approve", &src, &id, true, None).filter(|_| src == "kb")),
                "reject": at(command_for("reject", &src, &id, false, None)),
                "forget": command_for("forget", &src, &id, false, mine.then_some(dir.as_str())),
            });
        }
        // AC-7.1.1's newest 200 is per view: this project with global, and other projects, each capped with its own
        // total, so other projects' records can never push this project's out of the list.
        let (mut ours, mut others): (Vec<Value>, Vec<Value>) = items.into_iter().partition(|i| i["scope"] != "other");
        let counts = json!({"ours": ours.len(), "others": others.len()});
        let total = ours.len() + others.len();
        ours.truncate(INBOX_MAX);
        others.truncate(INBOX_MAX);
        ours.extend(others);
        Ok(json!({"items": ours, "total": total, "counts": counts, "problems": problems}))
    }

    /// kb store id to project name, for the registered projects whose git common dir is known: the engine's store id
    /// is the first 16 hex of the sha256 of that dir. Only a label; a miss (a dir git prints differently) is unnamed.
    fn store_names(&self) -> std::collections::HashMap<String, String> {
        let Ok(l) = self.projects.list(false) else { return Default::default() };
        l.projects
            .iter()
            .filter_map(|p| p.root_key.git_common_dir.as_deref().map(|d| (crate::control::sha256::hex_digest(d.as_bytes())[..16].to_string(), cap(&p.name, 80))))
            .collect()
    }
}

/// The run a proposal came from, by its session id (the app's run index), so the inbox can link that run's evidence.
fn link_run(it: &mut Value, runs: &[runindex::Entry]) {
    let Some(sid) = it["trigger"]["session"].as_str().map(str::to_string) else { return };
    if let Some(e) = runs.iter().rev().find(|e| e.session_id == sid) {
        it["trigger"]["campaign"] = json!(e.campaign);
        it["trigger"]["run_id"] = json!(e.run_id);
    }
}

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;
