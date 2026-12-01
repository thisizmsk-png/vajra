//! Turn on Claude Code's OS sandbox with Vajra's recommended policy (AC-3.4.10, Q10, VD-27).
//!
//! The policy is the engine's own: the `settings` block of `config/sandbox.json` in the installed engine copy, the same
//! file `scripts/enable-sandbox.sh` prints. Nothing here carries a policy of its own. `plan` is read-only: it merges that
//! block into Claude Code's user settings file in memory and lists every change. `apply` runs only after the caller has
//! spent a consent token on the plan's hash; it backs the file up, writes the merge atomically, reads it back, runs the
//! doctor and rolls back to the exact old bytes on failure only while the target is still the file this apply wrote.
//! A newer external save stays in place, with a conflict reported and the original backup retained.
//!
//! Merge, never replace: an object is merged key by key, a list keeps every entry the user has and gains the policy's
//! missing ones, and a plain value the policy names is set to the policy's. A key the policy doesn't name is never
//! touched. Where the user's value has another shape than the policy's (a list where the policy has an object), the
//! plan refuses rather than overwrite it.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::plan::hex;
use crate::control::fsx;

/// The consent id for this change (never a catalog harness id).
pub const ID: &str = "sandbox";
pub const SCHEMA: &str = "vajra.sandbox_plan/1";
/// The engine's recommended policy, relative to HOME: the file `enable-sandbox.sh` prints.
pub const POLICY: &str = ".claude/skills/vajra/config/sandbox.json";
/// Claude Code's user settings, relative to HOME: the file `vajra-doctor.sh` reads.
pub const SETTINGS: &str = ".claude/settings.json";
/// The policy schema this build understands.
const POLICY_VERSION: u64 = 1;
const POLICY_CAP: u64 = 64 * 1024;
const SETTINGS_CAP: u64 = 1024 * 1024;
/// Backups of the settings file, inside the app data dir (0700, the user's own).
pub const BACKUPS: &str = "sandbox-backups";
/// The doctor line that says the rule is active (vajra-doctor.sh; the Director-General needs the same line).
pub const DOCTOR_ACTIVE: &str = "denyWrite active";

/// One change the merge makes. `path` is the dotted key path; `op` is `add` (a key that wasn't there), `set` (a plain
/// value changed) or `append` (one entry added to a list).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    pub path: String,
    pub op: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    pub after: Value,
}

/// What the user approves: the file, whether it exists, every change and the hash the consent binds.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub schema: &'static str,
    pub settings: String,
    pub policy: String,
    pub exists: bool,
    pub changes: Vec<Change>,
    pub hash: String,
}

/// A plan and the bytes it was made from and would write.
pub struct Prepared {
    pub plan: Plan,
    pub before: Option<Vec<u8>>,
    pub after: Vec<u8>,
}

/// A plan, or why the change can't be offered here.
pub enum Offer {
    Plan(Box<Prepared>),
    Manual(&'static str),
}

/// The engine's recommended `settings` block. The file must be a regular file at its own path inside the installed
/// engine copy (no link anywhere on the way out of `~/.claude`), small, and of the schema this build knows.
pub fn policy(home: &Path) -> Result<Map<String, Value>, &'static str> {
    let path = home.join(POLICY);
    let Ok(meta) = std::fs::symlink_metadata(&path) else { return Err("engine_missing") };
    if !meta.file_type().is_file() {
        return Err("policy_unreadable");
    }
    // NFR-SEC-6: the canonical path must be the same file under the canonical `~/.claude`, so a linked skills or
    // config folder can't point the read somewhere else.
    let base = std::fs::canonicalize(home.join(".claude")).map_err(|_| "policy_unreadable")?;
    let real = std::fs::canonicalize(&path).map_err(|_| "policy_unreadable")?;
    if real != base.join(POLICY.trim_start_matches(".claude/")) {
        return Err("policy_unreadable");
    }
    let bytes = fsx::read_nofollow_capped(&path, POLICY_CAP).map_err(|_| "policy_unreadable")?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| "policy_unreadable")?;
    if v.get("schemaVersion").and_then(Value::as_u64) != Some(POLICY_VERSION) {
        return Err("policy_unsupported");
    }
    match v.get("settings") {
        Some(Value::Object(m)) if m.get("sandbox").is_some_and(Value::is_object) => Ok(m.clone()),
        _ => Err("policy_unreadable"),
    }
}

/// The settings file's bytes and its parsed object.
pub type Current = (Vec<u8>, Map<String, Value>);

/// The user's settings now: `None` when there is no file. A link, a non-file, an oversized file or anything but a JSON
/// object is refused, since the write would replace it.
pub fn current(home: &Path) -> Result<Option<Current>, &'static str> {
    let path = home.join(SETTINGS);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("settings_unreadable"),
        Ok(m) if m.file_type().is_symlink() => return Err("settings_link"),
        Ok(m) if !m.file_type().is_file() => return Err("settings_unreadable"),
        Ok(_) => {}
    }
    let bytes = fsx::read_nofollow_capped(&path, SETTINGS_CAP).map_err(|_| "settings_unreadable")?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Ok(Some((bytes, m))),
        _ => Err("settings_unreadable"),
    }
}

/// Merge `policy` into `cur`, recording each change. See the module note for the rules.
pub fn merge(cur: &mut Map<String, Value>, policy: &Map<String, Value>, at: &str, changes: &mut Vec<Change>) -> Result<(), &'static str> {
    for (k, want) in policy {
        let path = if at.is_empty() { k.clone() } else { format!("{at}.{k}") };
        let plain = |v: &Value| !v.is_object() && !v.is_array();
        match (cur.get_mut(k), want) {
            (None, _) => {
                changes.push(Change { path, op: "add", before: None, after: want.clone() });
                cur.insert(k.clone(), want.clone());
            }
            (Some(Value::Object(c)), Value::Object(w)) => merge(c, w, &path, changes)?,
            (Some(Value::Array(c)), Value::Array(w)) => {
                for x in w {
                    if !c.contains(x) {
                        changes.push(Change { path: path.clone(), op: "append", before: None, after: x.clone() });
                        c.push(x.clone());
                    }
                }
            }
            (Some(c), w) if plain(c) && plain(w) => {
                if c != w {
                    changes.push(Change { path, op: "set", before: Some(c.clone()), after: w.clone() });
                    *c = w.clone();
                }
            }
            _ => return Err("settings_conflict"),
        }
    }
    Ok(())
}

fn sha(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

/// Plan the change. Read-only.
pub fn plan(home: &Path) -> Offer {
    let policy = match policy(home) {
        Ok(p) => p,
        Err(c) => return Offer::Manual(c),
    };
    let (before, mut map) = match current(home) {
        Ok(Some((b, m))) => (Some(b), m),
        Ok(None) => (None, Map::new()),
        Err(c) => return Offer::Manual(c),
    };
    let mut changes = Vec::new();
    if let Err(c) = merge(&mut map, &policy, "", &mut changes) {
        return Offer::Manual(c);
    }
    let mut after = serde_json::to_vec_pretty(&Value::Object(map)).unwrap_or_default();
    after.push(b'\n');
    let settings = home.join(SETTINGS).display().to_string();
    #[derive(Serialize)]
    struct Bound<'a> {
        id: &'a str,
        settings: &'a str,
        before: Option<String>,
        after: String,
        changes: &'a [Change],
    }
    let bound = Bound { id: ID, settings: &settings, before: before.as_deref().map(sha), after: sha(&after), changes: &changes };
    let hash = sha(&serde_json::to_vec(&bound).unwrap_or_default());
    let plan = Plan { schema: SCHEMA, settings, policy: home.join(POLICY).display().to_string(), exists: before.is_some(), changes, hash };
    Offer::Plan(Box::new(Prepared { plan, before, after }))
}

/// What the doctor said: whether it reports the rule as active, its exit code and its sandbox lines (for the sheet).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Doctor {
    pub active: bool,
    pub exit: Option<i32>,
    pub lines: Vec<String>,
}

impl Doctor {
    /// Read the doctor's output. Only its sandbox lines are kept, at most 8 and 300 characters each; the verdict is the
    /// PASS line naming the rule as active.
    pub fn read(stdout: &str, exit: Option<i32>) -> Doctor {
        let active = rule_active(stdout);
        let lines = stdout
            .lines()
            .filter(|l| l.contains("sandbox") || l.contains("denyWrite"))
            .take(8)
            .map(|l| l.chars().filter(|c| !c.is_control()).take(300).collect())
            .collect();
        Doctor { active, exit, lines }
    }
}

/// Whether the doctor's output has the PASS line that says the denyWrite on the app dir is active.
pub fn rule_active(stdout: &str) -> bool {
    stdout.lines().any(|l| l.starts_with("PASS") && l.contains(DOCTOR_ACTIVE))
}

/// How an apply ended.
#[derive(Debug, Clone, Serialize)]
pub struct Applied {
    /// `applied`, `rolled_back` (the old file is back, byte for byte), `broken` (it could not be confirmed back) or
    /// `not_active` (nothing to change, yet the doctor doesn't report the rule active).
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    /// The backup of the old file, when there was one.
    pub backup: Option<String>,
    pub doctor: Option<Doctor>,
}

/// The single backup of `bytes` in `<data>/sandbox-backups`, 0600 in a 0700 folder.
fn backup(data: &Path, bytes: &[u8], now_ms: u64) -> std::io::Result<PathBuf> {
    let dir = data.join(BACKUPS);
    fsx::private_dir(&dir)?;
    fsx::write_atomic(&dir, &format!("settings-{now_ms}.json"), bytes)
}

/// The target must still have the identity and bytes of our atomic write. Keeping the original descriptor prevents
/// inode reuse from making a replacement look like ours; the no-follow read refuses links and special files.
fn still_our_write(path: &Path, written: &std::fs::File, expected: &[u8]) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(ours) = written.metadata() else { return false };
    let same = |m: std::fs::Metadata| m.is_file() && m.nlink() == 1 && (m.dev(), m.ino()) == (ours.dev(), ours.ino());
    std::fs::symlink_metadata(path).is_ok_and(same)
        && fsx::read_nofollow_capped(path, expected.len() as u64).is_ok_and(|bytes| bytes == expected)
        && std::fs::symlink_metadata(path).is_ok_and(same)
}

/// Put the old state back: the old bytes, or no file when there was none. True when confirmed.
fn restore(home: &Path, before: Option<&[u8]>) -> bool {
    let dir = home.join(".claude");
    let path = home.join(SETTINGS);
    match before {
        Some(b) => fsx::write_atomic(&dir, "settings.json", b).is_ok() && std::fs::read(&path).is_ok_and(|now| now == b),
        None => {
            let _ = std::fs::remove_file(&path);
            std::fs::symlink_metadata(&path).is_err()
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Model an external save while the pre-apply backup is being synced.
    pub static AFTER_BACKUP: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Apply `prep`, already re-planned by the caller with the consented hash. `doctor` re-runs vajra-doctor.sh after the
/// write; an inactive rule rolls back only while no external save has changed the written file.
pub fn apply(home: &Path, data: &Path, prep: &Prepared, now_ms: u64, doctor: &dyn Fn() -> Doctor) -> Applied {
    let done = |outcome, reason, backup: &Option<PathBuf>, doctor| Applied { outcome, reason, backup: backup.as_ref().map(|p| p.display().to_string()), doctor };
    if prep.plan.changes.is_empty() {
        let d = doctor();
        return done(if d.active { "applied" } else { "not_active" }, Some("nothing_to_change"), &None, Some(d));
    }
    // A backup first; no write without one.
    let saved = match &prep.before {
        Some(b) => match backup(data, b, now_ms) {
            Ok(p) => Some(p),
            Err(_) => return done("rolled_back", Some("backup_failed"), &None, None),
        },
        None => None,
    };
    #[cfg(test)]
    if let Some(hook) = AFTER_BACKUP.with(|h| h.borrow_mut().take()) {
        hook();
    }
    let dir = home.join(".claude");
    // The plan refused a link; refuse one that appeared since, as the rename would replace it.
    if std::fs::symlink_metadata(home.join(SETTINGS)).is_ok_and(|m| !m.file_type().is_file()) {
        return done("rolled_back", Some("settings_link"), &saved, None);
    }
    // Backup I/O can outlast the consented snapshot. Re-read after it and refuse any byte or presence change before
    // the first write. A fresh file also needs exclusive publication to protect an entry created during staging.
    if !current(home).is_ok_and(|now| now.map(|(bytes, _)| bytes).as_deref() == prep.before.as_deref()) {
        return done("broken", Some("settings_changed"), &saved, None);
    }
    let written = match std::fs::create_dir_all(&dir).and_then(|()| {
        if prep.before.is_none() {
            fsx::write_atomic_new_held(&dir, "settings.json", &prep.after)
        } else {
            fsx::write_atomic_held(&dir, "settings.json", &prep.after)
        }
    }) {
        Ok((_, file)) => file,
        Err(_) => {
            // No successful write means no ownership evidence: never restore over a concurrent external save.
            let unchanged = current(home).is_ok_and(|now| now.map(|(bytes, _)| bytes).as_deref() == prep.before.as_deref());
            return done(if unchanged { "rolled_back" } else { "broken" }, Some(if unchanged { "write_failed" } else { "settings_changed" }), &saved, None);
        }
    };
    let path = home.join(SETTINGS);
    if !still_our_write(&path, &written, &prep.after) {
        return done("broken", Some("settings_changed"), &saved, None);
    }
    let d = doctor();
    if d.active {
        return done("applied", None, &saved, Some(d));
    }
    // The doctor can take long enough for an editor or an external agent session to save new settings. Their file
    // is theirs even if the bytes match our write, and an in-place edit is theirs even if the inode is unchanged.
    if !still_our_write(&path, &written, &prep.after) {
        return done("broken", Some("settings_changed"), &saved, Some(d));
    }
    let back = restore(home, prep.before.as_deref());
    done(if back { "rolled_back" } else { "broken" }, Some("doctor_failed"), &saved, Some(d))
}

#[cfg(test)]
#[path = "sandbox_tests.rs"]
mod tests;
