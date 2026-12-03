//! Turn on Claude Code's OS sandbox and register Vajra's guard hooks with one approved change (AC-3.4.10, Q10, VD-27).
//!
//! Two blocks, one plan, one hash, one consent: the `sandbox` block of the engine's `config/sandbox.json` and the
//! `hooks` block of its `hooks/hooks.json`, the same files `enable-sandbox.sh` prints and `install.sh` merges. Both are
//! pinned (bhishma L1): the bytes are the ones compiled into this binary, which the build packs into the verified engine
//! bundle from the same tree, and the installed engine copy must hold exactly those bytes or nothing is offered. The
//! policy may carry only the `sandbox` key and nothing that loosens it.
//!
//! `plan` is read-only: it merges both blocks into Claude Code's user settings file in memory and lists every change.
//! `apply` runs only after the caller has spent a consent token on the plan's hash; it backs the file up, writes a
//! journal, writes the merge atomically, reads it back, runs the doctor and rolls back to the exact old bytes unless the
//! doctor confirms every block the plan changed. `recover` finishes an apply a crash cut short.
//!
//! Sandbox block, merge never replace: an object is merged key by key, a list keeps every entry the user has and gains
//! the policy's missing ones, and a plain value the policy names is set to the policy's. A key the policy doesn't name
//! is never touched. Where the user's value has another shape than the policy's, the plan refuses.
//!
//! Hooks block, as `install.sh` does it: a Vajra hook is one whose command points into the engine's hooks folder. Per
//! event, when the user's Vajra hooks are already exactly the engine's, nothing changes; otherwise the stale Vajra hooks
//! are removed and the engine's groups appended. Every other hook the user has is kept where it is.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::plan::hex;
use crate::control::fsx;

/// The consent id for this change (never a catalog harness id).
pub const ID: &str = "sandbox";
pub const SCHEMA: &str = "vajra.sandbox_plan/1";
/// The engine's recommended policy, relative to HOME: the file `enable-sandbox.sh` prints.
pub const POLICY: &str = ".claude/skills/vajra/config/sandbox.json";
/// The engine's hooks, relative to HOME: the file `install.sh` merges.
pub const HOOKS: &str = ".claude/skills/vajra/hooks/hooks.json";
/// Claude Code's user settings, relative to HOME: the file `vajra-doctor.sh` reads.
pub const SETTINGS: &str = ".claude/settings.json";
/// What marks a hook as Vajra's: its command points into the engine's hooks folder (`install.sh`, the doctor).
pub const MARK: &str = "/.claude/skills/vajra/hooks/";
/// The policy schema this build understands.
const POLICY_VERSION: u64 = 1;
const ENGINE_CAP: u64 = 64 * 1024;
const SETTINGS_CAP: u64 = 1024 * 1024;
/// Backups of the settings file and the apply journal, inside the app data dir (0700, the user's own).
pub const BACKUPS: &str = "sandbox-backups";
/// The journal of an apply in flight: written before the settings file, removed once the apply has ended.
pub const JOURNAL: &str = "pending.json";
/// The doctor line that says the rule is active (vajra-doctor.sh; the Director-General needs the same line).
pub const DOCTOR_ACTIVE: &str = "denyWrite active";
pub const SANDBOX: &str = "sandbox";
pub const HOOKS_BLOCK: &str = "hooks";

/// The engine files this build approves, byte for byte: the policy, the hooks file, and every hook script the hooks
/// file names (relative to the engine folder, `hooks/<name>.sh`), so a registered command runs only this build's code.
pub struct Pinned<'a> {
    pub policy: &'a [u8],
    pub hooks: &'a [u8],
    pub scripts: &'a [(&'a str, &'a [u8])],
}

impl Pinned<'static> {
    /// The bytes compiled into this binary: the same tree `build.rs` packs into the bundled engine.
    pub const BUILT: Pinned<'static> = Pinned {
        policy: include_bytes!("../../../../../config/sandbox.json"),
        hooks: include_bytes!("../../../../../hooks/hooks.json"),
        scripts: &[
            ("hooks/desktop-control.sh", include_bytes!("../../../../../hooks/desktop-control.sh")),
            ("hooks/post-tool-use.sh", include_bytes!("../../../../../hooks/post-tool-use.sh")),
            ("hooks/pre-compact.sh", include_bytes!("../../../../../hooks/pre-compact.sh")),
            ("hooks/pre-tool-use.sh", include_bytes!("../../../../../hooks/pre-tool-use.sh")),
            ("hooks/session-start.sh", include_bytes!("../../../../../hooks/session-start.sh")),
            ("hooks/user-prompt-submit.sh", include_bytes!("../../../../../hooks/user-prompt-submit.sh")),
        ],
    };
}

/// The engine folder, relative to HOME.
const ENGINE: &str = ".claude/skills/vajra/";
const SCRIPT_CAP: u64 = 1024 * 1024;
/// Claude Code's switch that turns every hook off, the guard included.
pub const HOOKS_OFF: &str = "disableAllHooks";

/// One change the merge makes. `block` is `sandbox` or `hooks`; `path` is the dotted key path; `op` is `add` (a key
/// that wasn't there), `set` (a plain value changed), `append` (one entry added to a list) or `remove` (a stale Vajra
/// hook taken out of a list).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    pub block: &'static str,
    pub path: String,
    pub op: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    pub after: Value,
}

/// A setting of the user's own that the merge keeps and that leaves a hole the user should know about.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Warning {
    pub path: String,
    /// `sockets_all_open` (every Unix socket is reachable from a sandboxed command), `socket_app_open` (an entry
    /// reaches this app's data folder, where its control socket is), `weakens` (a key of the owner's that loosens the
    /// sandbox), `own_proxy` (the owner's proxy decides egress, not the domain list) or `hook_runs_vajra` (a kept hook
    /// that also runs a Vajra hook script; a note, not a weakening).
    pub code: &'static str,
    pub value: Value,
}

/// What the user approves: the file, whether it exists, every change, the blocks it changes and the hash the consent
/// binds.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub schema: &'static str,
    pub settings: String,
    pub policy: String,
    pub hooks: String,
    pub exists: bool,
    pub changes: Vec<Change>,
    pub blocks: Vec<&'static str>,
    pub warnings: Vec<Warning>,
    pub hash: String,
}

/// A plan and the bytes it was made from and would write.
pub struct Prepared {
    pub plan: Plan,
    include_sandbox: bool,
    guard_project: Option<String>,
    pub before: Option<Vec<u8>>,
    pub after: Vec<u8>,
    /// Every engine file the plan was checked against (relative to HOME) with its sha256: the doctor's PASS counts only
    /// if they still hold those bytes once it has run (bhishma-327 L1b).
    pub engine: Vec<(String, String)>,
}

/// Whether every pinned engine file still holds the bytes the plan was checked against: a regular file at its own
/// path with no link on the way, read again after the doctor ran.
fn engine_unchanged(home: &Path, engine: &[(String, String)]) -> bool {
    let Ok(base) = std::fs::canonicalize(home.join(".claude")) else { return false };
    engine.iter().all(|(rel, want)| {
        let path = home.join(rel);
        std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file())
            && std::fs::canonicalize(&path).is_ok_and(|real| real == base.join(rel.trim_start_matches(".claude/")))
            && fsx::read_nofollow_capped(&path, SCRIPT_CAP).is_ok_and(|b| sha(&b) == *want)
    })
}

/// A plan, or why the change can't be offered here.
pub enum Offer {
    Plan(Box<Prepared>),
    Manual(&'static str),
}

/// Check one installed engine file: a regular file at its own path under the canonical `~/.claude` (no link on the way
/// out), small, and holding exactly `want`.
fn engine_file(home: &Path, rel: &str, want: &[u8], changed: &'static str, unreadable: &'static str) -> Result<(), &'static str> {
    engine_file_capped(home, rel, want, changed, unreadable, ENGINE_CAP)
}

fn engine_file_capped(home: &Path, rel: &str, want: &[u8], changed: &'static str, unreadable: &'static str, cap: u64) -> Result<(), &'static str> {
    let path = home.join(rel);
    let Ok(meta) = std::fs::symlink_metadata(&path) else { return Err("engine_missing") };
    if !meta.file_type().is_file() {
        return Err(unreadable);
    }
    // NFR-SEC-6: the canonical path must be the same file under the canonical `~/.claude`, so a linked skills, config
    // or hooks folder can't point the read somewhere else.
    let base = std::fs::canonicalize(home.join(".claude")).map_err(|_| unreadable)?;
    let real = std::fs::canonicalize(&path).map_err(|_| unreadable)?;
    if real != base.join(rel.trim_start_matches(".claude/")) {
        return Err(unreadable);
    }
    let bytes = fsx::read_nofollow_capped(&path, cap).map_err(|_| unreadable)?;
    if bytes != want {
        return Err(changed);
    }
    Ok(())
}

/// The first value in a sandbox block that loosens it, by its key; `None` when it only tightens. Strict mode must be
/// explicit, and nothing may exclude commands, open Unix sockets, weaken nested sandboxes, ignore violations or allow a
/// wildcard domain.
pub fn loosens(sb: &Value) -> Option<&'static str> {
    let at = |p: &str| sb.pointer(p);
    let non_empty = |v: &Value| match v {
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        Value::Bool(false) | Value::Null => false,
        _ => true,
    };
    if at("/enabled") != Some(&Value::Bool(true)) {
        return Some("enabled");
    }
    if at("/allowUnsandboxedCommands") != Some(&Value::Bool(false)) {
        return Some("allowUnsandboxedCommands");
    }
    for (p, key) in [
        ("/excludedCommands", "excludedCommands"),
        ("/ignoreViolations", "ignoreViolations"),
        ("/enableWeakerNestedSandbox", "enableWeakerNestedSandbox"),
        ("/network/allowUnixSockets", "allowUnixSockets"),
        ("/network/allowAllUnixSockets", "allowAllUnixSockets"),
    ] {
        if at(p).is_some_and(non_empty) {
            return Some(key);
        }
    }
    if let Some(d) = at("/network/allowedDomains") {
        let ok = d.as_array().is_some_and(|a| a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty() && !s.contains('*'))));
        if !ok {
            return Some("allowedDomains");
        }
    }
    None
}

/// The engine's recommended `settings` block: pinned, schema 1, the `sandbox` key only, and nothing that loosens it.
pub fn policy(home: &Path, pin: &Pinned) -> Result<Map<String, Value>, &'static str> {
    engine_file(home, POLICY, pin.policy, "policy_changed", "policy_unreadable")?;
    let v: Value = serde_json::from_slice(pin.policy).map_err(|_| "policy_unreadable")?;
    if v.get("schemaVersion").and_then(Value::as_u64) != Some(POLICY_VERSION) {
        return Err("policy_unsupported");
    }
    let Some(Value::Object(m)) = v.get("settings") else { return Err("policy_unreadable") };
    if m.len() != 1 || !m.get(SANDBOX).is_some_and(Value::is_object) || loosens(&m[SANDBOX]).is_some() {
        return Err("policy_refused");
    }
    Ok(m.clone())
}

/// The exact shape of a registered Vajra hook command: `bash "$HOME/.claude/skills/vajra/hooks/<name>.sh"`, the form
/// the engine's hooks file uses, and nothing around it. A user's own wrapper that merely names that path is theirs
/// (bhishma-327 L2): matching it as a substring would strip it.
pub fn is_vajra_command(command: &str) -> bool {
    const HEAD: &str = "bash \"$HOME/.claude/skills/vajra/hooks/";
    let Some(name) = command.strip_prefix(HEAD).and_then(|r| r.strip_suffix(".sh\"")) else { return false };
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_vajra(handler: &Value) -> bool {
    handler.get("command").and_then(Value::as_str).is_some_and(is_vajra_command)
}

/// The script a Vajra hook command runs, relative to the engine folder (`hooks/<name>.sh`), as `install.sh` and the
/// doctor read it.
pub fn hook_script(command: &str) -> Option<String> {
    let at = command.find(MARK)? + MARK.len();
    let rest = &command[at..];
    let end = rest.find(".sh")? + 3;
    let name = &rest[..end];
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.') && !name.contains("..")).then(|| format!("hooks/{name}"))
}

/// The engine's `hooks` block: pinned, each event a non-empty list of groups, each group a non-empty list of handlers,
/// every handler Vajra's own, and every script they run pinned too, the installed copy byte for byte (bhishma-327 L1).
pub fn hooks(home: &Path, pin: &Pinned) -> Result<Map<String, Value>, &'static str> {
    engine_file(home, HOOKS, pin.hooks, "hooks_changed", "hooks_unreadable")?;
    let v: Value = serde_json::from_slice(pin.hooks).map_err(|_| "hooks_unreadable")?;
    let Some(Value::Object(h)) = v.get("hooks") else { return Err("hooks_unreadable") };
    let group_ok = |g: &Value| matches!(g.get("hooks"), Some(Value::Array(hs)) if !hs.is_empty() && hs.iter().all(is_vajra));
    if h.is_empty() || !h.values().all(|gs| matches!(gs, Value::Array(gs) if !gs.is_empty() && gs.iter().all(group_ok))) {
        return Err("hooks_unreadable");
    }
    let mut named = std::collections::BTreeSet::new();
    for handler in h.values().flat_map(|gs| gs.as_array().into_iter().flatten()).flat_map(|g| g["hooks"].as_array().into_iter().flatten()) {
        let script = handler.get("command").and_then(Value::as_str).and_then(hook_script).ok_or("hooks_unreadable")?;
        named.insert(script);
    }
    for script in &named {
        let Some((_, want)) = pin.scripts.iter().find(|(n, _)| n == script) else { return Err("hooks_unreadable") };
        engine_file_capped(home, &format!("{ENGINE}{script}"), want, "hook_script_changed", "hooks_unreadable", SCRIPT_CAP)?;
    }
    Ok(h.clone())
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

/// Merge the sandbox `policy` into `cur`, recording each change. See the module note for the rules.
pub fn merge(cur: &mut Map<String, Value>, policy: &Map<String, Value>, at: &str, changes: &mut Vec<Change>) -> Result<(), &'static str> {
    for (k, want) in policy {
        let path = if at.is_empty() { k.clone() } else { format!("{at}.{k}") };
        let plain = |v: &Value| !v.is_object() && !v.is_array();
        match (cur.get_mut(k), want) {
            (None, _) => {
                changes.push(Change { block: SANDBOX, path, op: "add", before: None, after: want.clone() });
                cur.insert(k.clone(), want.clone());
            }
            (Some(Value::Object(c)), Value::Object(w)) => merge(c, w, &path, changes)?,
            (Some(Value::Array(c)), Value::Array(w)) => {
                for x in w {
                    if !c.contains(x) {
                        changes.push(Change { block: SANDBOX, path: path.clone(), op: "append", before: None, after: x.clone() });
                        c.push(x.clone());
                    }
                }
            }
            (Some(c), w) if plain(c) && plain(w) => {
                if c != w {
                    changes.push(Change { block: SANDBOX, path, op: "set", before: Some(c.clone()), after: w.clone() });
                    *c = w.clone();
                }
            }
            _ => return Err("settings_conflict"),
        }
    }
    Ok(())
}

/// The Vajra hooks of one event, in order, each with its group's matcher.
fn vajra_pairs(groups: &[Value]) -> Vec<(Value, Value)> {
    let mut out = Vec::new();
    for g in groups {
        if let Some(Value::Array(hs)) = g.get("hooks") {
            out.extend(hs.iter().filter(|h| is_vajra(h)).map(|h| (g.get("matcher").cloned().unwrap_or(Value::Null), h.clone())));
        }
    }
    out
}

fn first_guard_reference_needs_reordering(groups: &[Value]) -> bool {
    groups.iter().flat_map(|group| group.get("hooks").and_then(Value::as_array).into_iter().flatten())
        .find(|handler| handler.get("command").and_then(Value::as_str).is_some_and(|command| command.contains(MARK)))
        .is_some_and(|handler| handler.get("onFailure").and_then(Value::as_str) != Some("block"))
}

/// Take every Vajra hook out of one event's groups, recording each, and drop a group only when that left it empty.
fn strip(groups: &mut Vec<Value>, path: &str, changes: &mut Vec<Change>) {
    let mut emptied = vec![false; groups.len()];
    for (i, g) in groups.iter_mut().enumerate() {
        if let Some(Value::Array(hs)) = g.get_mut("hooks") {
            let had = hs.len();
            hs.retain(|h| {
                let vajra = is_vajra(h);
                if vajra {
                    changes.push(Change { block: HOOKS_BLOCK, path: path.to_string(), op: "remove", before: Some(h.clone()), after: Value::Null });
                }
                !vajra
            });
            emptied[i] = had > 0 && hs.is_empty();
        }
    }
    let mut i = 0;
    groups.retain(|_| {
        i += 1;
        !emptied[i - 1]
    });
}

/// Merge the engine's `want` hooks into `cur`: per event, nothing when the user's Vajra hooks already match, otherwise
/// the stale ones out and the engine's groups appended. Vajra hooks under an event the engine no longer uses go too.
/// The user's own hooks are never touched; a `hooks` value of another shape refuses the plan.
pub fn merge_hooks(cur: &mut Map<String, Value>, want: &Map<String, Value>, changes: &mut Vec<Change>) -> Result<(), &'static str> {
    merge_hooks_with_override(cur, want, changes, false)
}

fn merge_hooks_with_override(cur: &mut Map<String, Value>, want: &Map<String, Value>, changes: &mut Vec<Change>, managed_hooks_enabled: bool) -> Result<(), &'static str> {
    // bhishma-327 L3: `disableAllHooks` turns the guard off with every other hook; the guard can't read On with it set.
    // It is turned off as a change of its own in the diff, the user's hooks still kept.
    match cur.get(HOOKS_OFF) {
        _ if managed_hooks_enabled => {}
        None | Some(Value::Bool(false)) => {}
        Some(v) if v.is_object() || v.is_array() => return Err("settings_conflict"),
        Some(v) => {
            changes.push(Change { block: HOOKS_BLOCK, path: HOOKS_OFF.into(), op: "set", before: Some(v.clone()), after: Value::Bool(false) });
            cur.insert(HOOKS_OFF.into(), Value::Bool(false));
        }
    }
    let hooks = cur.entry(HOOKS_BLOCK).or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(hooks) = hooks else { return Err("settings_conflict") };
    // Shape first, so a refusal leaves no half-recorded change.
    for groups in hooks.values() {
        let Value::Array(gs) = groups else { return Err("settings_conflict") };
        if !gs.iter().all(|g| g.is_object() && matches!(g.get("hooks"), None | Some(Value::Array(_)))) {
            return Err("settings_conflict");
        }
    }
    let events: Vec<String> = hooks.keys().filter(|k| !want.contains_key(*k)).cloned().collect();
    for ev in events {
        if let Some(Value::Array(gs)) = hooks.get_mut(&ev) {
            strip(gs, &format!("hooks.{ev}"), changes);
        }
    }
    for (ev, groups) in want {
        let path = format!("hooks.{ev}");
        let Value::Array(wanted) = groups else { return Err("hooks_unreadable") };
        match hooks.get_mut(ev) {
            None => {
                changes.push(Change { block: HOOKS_BLOCK, path, op: "add", before: None, after: groups.clone() });
                hooks.insert(ev.clone(), groups.clone());
            }
            Some(Value::Array(have)) => {
                let pre_tool_use = ev == "PreToolUse";
                if vajra_pairs(have) == vajra_pairs(wanted) && !(pre_tool_use && first_guard_reference_needs_reordering(have)) {
                    continue;
                }
                strip(have, &path, changes);
                // The installed doctor inspects the first PreToolUse command that mentions Vajra's hook path.
                // Put the repaired guard first while preserving every custom group's contents and relative order.
                if pre_tool_use && first_guard_reference_needs_reordering(have) {
                    changes.push(Change { block: HOOKS_BLOCK, path, op: "prepend", before: None, after: groups.clone() });
                    have.splice(0..0, wanted.iter().cloned());
                } else {
                    for g in wanted {
                        changes.push(Change { block: HOOKS_BLOCK, path: path.clone(), op: "append", before: None, after: g.clone() });
                        have.push(g.clone());
                    }
                }
            }
            Some(_) => return Err("settings_conflict"),
        }
    }
    Ok(())
}

/// The user's own socket settings the merge keeps that open the app's socket to a sandboxed command (V162-1 item 3).
pub fn socket_warnings(settings: &Map<String, Value>, home: &Path, data: &Path) -> Vec<Warning> {
    let mut out = Vec::new();
    let Some(net) = settings.get(SANDBOX).and_then(|s| s.get("network")) else { return out };
    if net.get("allowAllUnixSockets").is_some_and(|v| v != &Value::Bool(false) && !v.is_null()) {
        out.push(Warning { path: "sandbox.network.allowAllUnixSockets".into(), code: "sockets_all_open", value: net["allowAllUnixSockets"].clone() });
    }
    if let Some(Value::Array(entries)) = net.get("allowUnixSockets") {
        for e in entries {
            let Some(s) = e.as_str() else { continue };
            let p = match s.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None if s == "~" => home.to_path_buf(),
                None => PathBuf::from(s),
            };
            if data.starts_with(&p) || p.starts_with(data) {
                out.push(Warning { path: "sandbox.network.allowUnixSockets".into(), code: "socket_app_open", value: e.clone() });
            }
        }
    }
    out
}

/// The owner's own sandbox settings the merge keeps that weaken it (bhishma-327 L4). The policy may set none of these
/// (`loosens`), so each is the owner's: the plan names them and the state reads "your settings weaken this", never On.
/// The socket keys are `socket_warnings`' business.
pub fn weakening(settings: &Map<String, Value>) -> Vec<Warning> {
    let mut out = Vec::new();
    let Some(sb) = settings.get(SANDBOX) else { return out };
    let set = |v: &Value| match v {
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        Value::Bool(false) | Value::Null => false,
        _ => true,
    };
    // bhishma-335 N6: the policy sets no `allowLocalBinding`, no `allowWrite` and no proxy, so any of these is the owner's.
    // A proxy of their own decides which sites a sandboxed command reaches, in place of the domain list: named as such.
    for (p, path, code) in [
        ("/excludedCommands", "sandbox.excludedCommands", "weakens"),
        ("/ignoreViolations", "sandbox.ignoreViolations", "weakens"),
        ("/enableWeakerNestedSandbox", "sandbox.enableWeakerNestedSandbox", "weakens"),
        ("/network/allowUnixSockets", "sandbox.network.allowUnixSockets", "weakens"),
        ("/network/allowLocalBinding", "sandbox.network.allowLocalBinding", "weakens"),
        ("/filesystem/allowWrite", "sandbox.filesystem.allowWrite", "weakens"),
        ("/network/httpProxyPort", "sandbox.network.httpProxyPort", "own_proxy"),
        ("/network/socksProxyPort", "sandbox.network.socksProxyPort", "own_proxy"),
    ] {
        if let Some(v) = sb.pointer(p).filter(|v| set(v)) {
            out.push(Warning { path: path.into(), code, value: v.clone() });
        }
    }
    if let Some(Value::Array(d)) = sb.pointer("/network/allowedDomains") {
        for x in d.iter().filter(|x| x.as_str().is_none_or(|s| s.is_empty() || s.contains('*'))) {
            out.push(Warning { path: "sandbox.network.allowedDomains".into(), code: "weakens", value: x.clone() });
        }
    }
    out
}

/// bhishma-335 N3: a hook of the owner's that the merge keeps (it is not the exact registered form, `is_vajra_command`)
/// whose command mentions a Vajra hook script. The reference can also be diagnostic text, so report the command without
/// claiming it runs the script. Keep the existing warning code for the UI contract.
/// A note, not a weakening: it never makes the sandbox read Weakened.
pub fn kept_vajra_wrappers(settings: &Map<String, Value>) -> Vec<Warning> {
    let Some(Value::Object(hooks)) = settings.get(HOOKS_BLOCK) else { return Vec::new() };
    let mut out = Vec::new();
    for (ev, groups) in hooks {
        let handlers = groups.as_array().into_iter().flatten().flat_map(|g| g.get("hooks").and_then(Value::as_array).into_iter().flatten());
        for c in handlers.filter_map(|h| h.get("command").and_then(Value::as_str)) {
            if !is_vajra_command(c) && hook_script(c).is_some() {
                out.push(Warning { path: format!("hooks.{ev}"), code: "hook_runs_vajra", value: Value::String(c.to_string()) });
            }
        }
    }
    out
}

fn sha(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

/// Plan the change. Read-only.
pub fn plan(home: &Path, data: &Path, pin: &Pinned) -> Offer {
    plan_with_sandbox(home, data, pin, true)
}

pub(crate) fn plan_with_sandbox(home: &Path, data: &Path, pin: &Pinned, include_sandbox: bool) -> Offer {
    plan_for_project(home, data, pin, include_sandbox, None, &|_| Ok(()))
}

pub(crate) fn plan_for_project(home: &Path, data: &Path, pin: &Pinned, include_sandbox: bool, guard_project: Option<&str>, check_project_hooks: &dyn Fn(&str) -> Result<(), SetupHookError>) -> Offer {
    let hooks_override = if include_sandbox {
        false
    } else {
        match setup_hooks_override(home, guard_project, check_project_hooks) {
            Ok(enabled) => enabled,
            Err(error) => return Offer::Manual(error.code),
        }
    };
    let policy = match include_sandbox.then(|| policy(home, pin)).transpose() {
        Ok(policy) => policy,
        Err(code) => return Offer::Manual(code),
    };
    let hooks = match hooks(home, pin) {
        Ok(hooks) => hooks,
        Err(code) => return Offer::Manual(code),
    };
    let (before, mut map) = match current(home) {
        Ok(Some((b, m))) => (Some(b), m),
        Ok(None) => (None, Map::new()),
        Err(c) => return Offer::Manual(c),
    };
    if !include_sandbox && let Err(detail) = validate_user_settings(&map) {
        return Offer::Manual(detail.code);
    }
    let mut changes = Vec::new();
    if let Some(policy) = policy
        && let Err(code) = merge(&mut map, &policy, "", &mut changes)
    {
        return Offer::Manual(code);
    }
    let merged = if hooks_override {
        merge_hooks_with_override(&mut map, &hooks, &mut changes, true)
    } else {
        merge_hooks(&mut map, &hooks, &mut changes)
    };
    if let Err(c) = merged {
        return Offer::Manual(c);
    }
    let blocks = [SANDBOX, HOOKS_BLOCK].into_iter().filter(|b| changes.iter().any(|c| c.block == *b)).collect();
    let mut warnings = socket_warnings(&map, home, data);
    // An entry over the app's data folder is named once, as the socket warning.
    let socket_named = warnings.iter().any(|s| s.path == "sandbox.network.allowUnixSockets");
    warnings.extend(weakening(&map).into_iter().filter(|w| !(socket_named && w.path == "sandbox.network.allowUnixSockets")));
    warnings.extend(kept_vajra_wrappers(&map));
    let mut after = serde_json::to_vec_pretty(&Value::Object(map)).unwrap_or_default();
    after.push(b'\n');
    if !changes.is_empty() && after.len() as u64 > SETTINGS_CAP {
        return Offer::Manual("settings_too_large");
    }
    let settings = home.join(SETTINGS).display().to_string();
    #[derive(Serialize)]
    struct Bound<'a> {
        id: &'a str,
        include_sandbox: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        guard_project: Option<&'a str>,
        settings: &'a str,
        before: Option<String>,
        after: String,
        changes: &'a [Change],
    }
    let bound = Bound { id: ID, include_sandbox, guard_project, settings: &settings, before: before.as_deref().map(sha), after: sha(&after), changes: &changes };
    let hash = sha(&serde_json::to_vec(&bound).unwrap_or_default());
    let plan = Plan {
        schema: SCHEMA,
        settings,
        policy: home.join(POLICY).display().to_string(),
        hooks: home.join(HOOKS).display().to_string(),
        exists: before.is_some(),
        changes,
        blocks,
        warnings,
        hash,
    };
    // What the doctor's verdict will be measured against: the pinned policy, hooks file and scripts, as checked above.
    let mut engine = vec![(HOOKS.to_string(), sha(pin.hooks))];
    if include_sandbox {
        engine.push((POLICY.to_string(), sha(pin.policy)));
    }
    engine.extend(pin.scripts.iter().map(|(n, b)| (format!("{ENGINE}{n}"), sha(b))));
    Offer::Plan(Box::new(Prepared { plan, include_sandbox, guard_project: guard_project.map(str::to_owned), before, after, engine }))
}

/// What the doctor said: whether it reports the sandbox rule active and the guard hooks registered, its exit code and
/// its sandbox and hook lines (for the sheet).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Doctor {
    pub active: bool,
    pub hooks: bool,
    pub exit: Option<i32>,
    pub lines: Vec<String>,
    #[serde(skip)]
    missing_hook_references: Vec<String>,
    #[serde(skip)]
    guard_smoke_passed: bool,
}

impl Doctor {
    pub(crate) fn from_output(output: &crate::vajra::bridge::Output) -> Self {
        Self::read(output.stdout_whole().unwrap_or_default(), output.exit())
    }

    /// Read the doctor's output. Only its sandbox and hook registration lines are kept, at most 12 and 300 characters
    /// each; the verdicts are its PASS lines.
    pub fn read(stdout: &str, exit: Option<i32>) -> Doctor {
        if exit.is_none() {
            return Self { lines: vec!["The engine self-check did not finish. Check again.".into()], ..Self::default() };
        }
        let lines = stdout
            .lines()
            .filter(|l| l.contains("sandbox") || l.contains("denyWrite") || l.contains("hook registered") || l.contains("guard fails closed"))
            .take(12)
            .map(|l| l.chars().filter(|c| !c.is_control()).take(300).collect())
            .collect();
        let has_pass = |pass| stdout.lines().any(|line| line == pass);
        let guard_smoke_passed = has_pass("PASS  guard blocks a dangerous command (exit 2)")
            && has_pass("PASS  guard allows a safe command (exit 0)");
        let missing_hook_references = if exit == Some(1) && guard_smoke_passed
            && has_pass("PASS  PreToolUse guard fails closed (onFailure: block)")
        {
            // Any other failure, including a failed smoke test, rules out this exception.
            stdout.lines().filter_map(|line| line.strip_prefix("FAIL  ")).map(|failure| {
                failure.strip_prefix("hook registered: ").filter(|line| line.contains(" points at missing file:")).map(str::to_owned)
            }).collect::<Option<Vec<_>>>().unwrap_or_default()
        } else {
            Vec::new()
        };
        Doctor { active: rule_active(stdout), hooks: hooks_registered(stdout), exit, lines, missing_hook_references, guard_smoke_passed }
    }

    fn confirms_stock_hooks(&self, settings: &mut Map<String, Value>, hooks_enabled_override: bool) -> bool {
        !self.hooks && only_custom_missing_references(settings, &self.missing_hook_references)
            && stock_hooks_match(settings, hooks_enabled_override) == Ok(true)
    }

    /// Setup checks effective hook policy separately after building the doctor rows.
    pub(crate) fn setup_has_only_custom_reference_failures(&self, home: &Path) -> bool {
        if self.missing_hook_references.is_empty() || hooks(home, &Pinned::BUILT).is_err() {
            return false;
        }
        let Ok(Some(mut settings)) = read_settings(&home.join(SETTINGS), None, &mut { SETTINGS_CAP }) else { return false };
        validate_user_settings(&settings).is_ok() && self.confirms_stock_hooks(&mut settings, true)
    }

    /// Whether this verdict confirms every block in `blocks`.
    pub fn confirms(&self, blocks: &[impl AsRef<str>]) -> bool {
        self.exit.is_some() && blocks.iter().all(|b| match b.as_ref() {
            SANDBOX => self.active,
            HOOKS_BLOCK => self.hooks,
            _ => false,
        })
    }
}

/// Whether the settings file now turns every hook off (`disableAllHooks` set to anything but false). The doctor doesn't
/// read it, so the core does: unreadable reads as off too, since nothing confirms the hooks run.
pub fn hooks_disabled(home: &Path) -> bool {
    match current(home) {
        Ok(Some((_, m))) => m.get(HOOKS_OFF).is_some_and(|v| v != &Value::Bool(false) && !v.is_null()),
        Ok(None) => false,
        Err(_) => true,
    }
}

fn whole_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.fract() == 0.0)
}

/// Detect known whole-file rejection without claiming Claude Code accepts other settings.
fn validate_user_settings(settings: &Map<String, Value>) -> Result<(), SetupHookError> {
    if settings.get("cleanupPeriodDays").is_some_and(|value| {
        whole_number(value).is_none_or(|days| days < 1.0)
    }) {
        return Err(SetupHookError {
            code: "user_settings_invalid",
            detail: "Claude Code user settings must use a whole number of at least 1 for cleanupPeriodDays. Correct or remove that setting, then check again.".into(),
        });
    }
    Ok(())
}

/// Compare every required matcher and handler using the same in-memory merge as the editable preview.
/// Claude Code can use a linked settings file even though the editor refuses to replace it.
pub(crate) fn check_effective_hooks(home: &Path, hooks_enabled_override: bool) -> Result<(), SetupHookError> {
    let unread = || SetupHookError { code: "user_hook_settings_unread", detail: "Could not read the Claude Code settings to verify Vajra’s hooks. Check that the file contains valid JSON and is no larger than 1 MiB.".into() };
    let mut settings: Map<String, Value> = read_settings(&home.join(SETTINGS), None, &mut { SETTINGS_CAP }).map_err(|_| unread())?.unwrap_or_default();
    validate_user_settings(&settings).map_err(|error| SetupHookError { code: "user_hook_settings_unread", ..error })?;
    if !hooks_enabled_override && settings.get(HOOKS_OFF).is_some_and(|v| v != &Value::Bool(false) && !v.is_null()) {
        return Err(SetupHookError { code: "user_hook_settings", detail: "Claude Code user settings have disabled all hooks, including Vajra's guard. Review the guard-only repair to enable them.".into() });
    }
    match stock_hooks_match(&mut settings, hooks_enabled_override) {
        Ok(true) => Ok(()),
        Ok(false) => Err(SetupHookError { code: "user_hook_settings", detail: "The Vajra hook matchers or handlers no longer match the engine's guard settings.".into() }),
        Err(_) => Err(unread()),
    }
}

fn stock_hooks_match(settings: &mut Map<String, Value>, hooks_enabled_override: bool) -> Result<bool, &'static str> {
    let expected: Value = serde_json::from_slice(Pinned::BUILT.hooks).expect("bundled Vajra hooks are JSON");
    let want = expected["hooks"].as_object().expect("bundled Vajra hooks contain event groups");
    let mut changes = Vec::new();
    merge_hooks_with_override(settings, want, &mut changes, hooks_enabled_override)?;
    Ok(changes.is_empty())
}

/// The bundled doctor uses a greedy prefix and captures through the last `.sh` before a quote.
fn doctor_hook_reference(line: &str) -> Option<&str> {
    let relative = line.rmatch_indices(MARK).find_map(|(offset, _)| {
        let start = offset + MARK.len() - "hooks/".len();
        let unquoted = line[start..].split('"').next()?;
        Some(&unquoted[..unquoted.rfind(".sh")? + ".sh".len()])
    })?;
    let name = relative.strip_prefix("hooks/")?.strip_suffix(".sh")?;
    (!name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !name.contains("..")).then_some(relative)
}

fn only_custom_missing_references(settings: &Map<String, Value>, failures: &[String]) -> bool {
    !failures.is_empty() && failures.iter().all(|failure| {
        let Some((event, paths)) = failure.split_once(" points at missing file:") else { return false };
        let paths = paths.trim();
        !paths.is_empty() && paths.split_ascii_whitespace().all(|path| {
            settings.get("hooks").and_then(|hooks| hooks.get(event)).and_then(Value::as_array).into_iter().flatten()
                .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
                .filter(|handler| !is_vajra(handler))
                .filter_map(|handler| handler["command"].as_str())
                .flat_map(str::lines)
                .any(|line| doctor_hook_reference(line) == Some(path))
        })
    })
}

/// Project-local overrides live at the main Git checkout, including launches from a subdirectory or linked worktree.
/// Shared settings and any older local file come from the starting directory.
pub(crate) fn check_setup_project_hooks(home: &Path, cwd: &Path) -> Result<(), SetupHookError> {
    check_setup_project_hooks_with(home, cwd, installed_claude_version, project_root_owned)
}

fn project_root_owned(root: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid reads the process identity and has no preconditions.
    let uid = unsafe { libc::geteuid() };
    project_root_owned_by(root, uid, |path| std::fs::symlink_metadata(path).ok().map(|meta| meta.uid()))
}

fn project_root_owned_by(root: &Path, uid: u32, owner: impl Fn(&Path) -> Option<u32>) -> bool {
    [root, &root.join(".git"), &root.join(".claude")].into_iter().all(|path| owner(path) == Some(uid))
}

fn check_setup_project_hooks_with(home: &Path, cwd: &Path, version: impl FnOnce() -> Option<(u32, u32, u32)>, owns_root: impl FnOnce(&Path) -> bool) -> Result<(), SetupHookError> {
    let root = cwd.ancestors().find(|dir| std::fs::symlink_metadata(dir.join(".git")).is_ok()).unwrap_or(cwd);
    let common = crate::projects::identity::git_common_dir(root);
    let local_root = common.as_deref().filter(|dir| dir.file_name().is_some_and(|name| name == ".git"))
        .and_then(Path::parent).unwrap_or(root);
    let root_settings = local_root.join(".claude/settings.local.json");
    let mut paths = Vec::new();
    let home_checkout = [root, local_root].contains(&home) || home.canonicalize().is_ok_and(|home| {
        [root, local_root].into_iter().any(|dir| dir.canonicalize().is_ok_and(|root| root == home))
    });
    if local_root != cwd && !home_checkout && !std::fs::symlink_metadata(&root_settings).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        && owns_root(local_root)
    {
        let version = version().ok_or_else(|| SetupHookError {
            code: "project_hook_settings_unread",
            detail: "Could not read the Claude Code version to locate project-local settings. Check again in Safety.".into(),
        })?;
        if version >= (2, 1, 211) {
            paths.push(root_settings);
        }
    }
    paths.push(cwd.join(".claude/settings.local.json"));
    paths.push(cwd.join(SETTINGS));
    let mut enabling_override: Option<PathBuf> = None;
    for path in paths {
        let unread = || SetupHookError { code: "project_hook_settings_unread", detail: format!("Could not read {} to check the project guard. Check that it is a regular JSON file no larger than 1 MiB, then check again.", path.display()) };
        let bytes = match fsx::read_nofollow_capped(&path, SETTINGS_CAP) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(unread()),
        };
        let policy: Map<String, Value> = serde_json::from_slice(&bytes).map_err(|_| unread())?;
        match (policy.get(HOOKS_OFF).and_then(Value::as_bool), &enabling_override) {
            (Some(true), Some(higher)) => {
                return Err(SetupHookError {
                    code: "project_hook_settings_unread",
                    detail: format!("{} disables all hooks. Vajra cannot confirm Claude Code accepted the enabling override in {}. Fix the conflicting project settings, then check again.", path.display(), higher.display()),
                });
            }
            (Some(true), None) => return Err(SetupHookError { code: "project_hook_settings", detail: format!("{} sets disableAllHooks to true. Set it to false or remove the setting, then check again.", path.display()) }),
            (Some(false), None) => enabling_override = Some(path),
            _ => {}
        }
    }
    Ok(())
}

const MANAGED_GUARD_KEYS: [&str; 3] = [
    MANAGED_HOOKS_ONLY, "disableAllHooks", CUSTOMIZATION_LOCK,
];
const MANAGED_HOOKS_ONLY: &str = "allowManagedHooksOnly";
const POLICY_HELPER: &str = "policyHelper";
const MANAGED_SOURCES_BEHAVIOR: &str = "managedSourcesBehavior";
const CUSTOMIZATION_LOCK: &str = "strictPluginOnlyCustomization";

fn malformed_customization_lock(value: &Value) -> bool {
    !matches!(value, Value::Null | Value::Bool(_) | Value::Array(_))
}

fn managed_value_restricts_guard(key: &str, value: &Value, modern_policy: Option<bool>) -> bool {
    match key {
        "disableAllHooks" => value.as_bool() == Some(true),
        POLICY_HELPER => value.get("path").is_some_and(Value::is_string)
            && value.get("timeoutMs").is_none_or(|v| whole_number(v).is_some_and(|ms| ms >= 1000.0))
            && value.get("refreshIntervalMs").is_none_or(|v| whole_number(v).is_some_and(|ms| ms == 0.0 || ms >= 60_000.0)),
        MANAGED_HOOKS_ONLY if modern_policy == Some(true) && value.as_str() == Some("false") => false,
        CUSTOMIZATION_LOCK => match value {
            Value::Null => false,
            Value::Bool(active) => *active,
            Value::Array(surfaces) => surfaces.iter().any(|surface| surface.as_str() == Some("hooks")),
            _ => modern_policy != Some(false),
        },
        _ => !value.is_null() && value != &Value::Bool(false),
    }
}

/// The user-installed guard cannot prove protection if policy suppresses it or delegates policy to
/// a helper whose effective values this process cannot verify. An explicit managed `false` supersedes project settings.
pub(crate) fn check_managed_worker_guard(home: &Path) -> Result<ManagedGuard, SetupHookError> {
    let system = if cfg!(target_os = "macos") { "/Library/Application Support/ClaudeCode" } else { "/etc/claude-code" };
    let unknown = || SetupHookError { code: "managed_hook_policy_unread", detail: "Could not verify Vajra's worker guard under managed policy. Check the Claude Code version and ask your administrator to verify the policy.".into() };
    let remote = read_settings(&home.join(".claude/remote-settings.json"), None, &mut { SETTINGS_CAP }).map_err(|_| unknown())?.unwrap_or_default();
    let profile = managed_guard_preferences().map_err(|_| unknown())?;
    match managed_guard_from_sources(&remote, &profile, installed_claude_version, || file_guard_policy(Path::new(system))).map_err(|_| unknown())? {
        ManagedGuard::Restricted => Err(SetupHookError { code: "managed_hook_policy", detail: "Managed Claude Code policy may suppress Vajra's worker guard. Ask your administrator to allow Vajra's hooks.".into() }),
        guard => Ok(guard),
    }
}

fn has_managed_policy(settings: &Map<String, Value>) -> bool {
    settings.iter().any(|(key, value)| (key == POLICY_HELPER || !value.is_null()) && key != MANAGED_SOURCES_BEHAVIOR && key != "wslInheritsWindowsSettings")
}

#[derive(Default)]
struct ManagedProfile {
    guard: Map<String, Value>,
    has_other_policy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ManagedGuard {
    Restricted,
    HooksEnabled,
    Unspecified,
}

impl ManagedGuard {
    fn from_policy(restricted: bool, disable_all_hooks: Option<bool>) -> Self {
        match (restricted, disable_all_hooks) {
            (true, _) | (_, Some(true)) => Self::Restricted,
            (_, Some(false)) => Self::HooksEnabled,
            (_, None) => Self::Unspecified,
        }
    }
}

fn installed_claude_version() -> Option<(u32, u32, u32)> {
    use crate::vajra::{bridge, preflight};
    let dirs = preflight::path_dirs();
    let cli = preflight::find_on_path("claude", &dirs)?;
    let out = bridge::run_process_on_path(&cli, &["--version".into()], None, std::time::Duration::from_secs(5), &dirs).ok()?;
    (out.exit() == Some(0)).then_some(())?;
    claude_version(out.stdout_whole()?)
}

fn claude_version(output: &str) -> Option<(u32, u32, u32)> {
    let (version, (major, minor)) = crate::providers::detect::version_of(output)?;
    let patch = version.split('.').nth(2)?.parse::<u32>().ok()?;
    Some((major, minor, patch))
}

fn managed_guard_from_sources(
    remote: &Map<String, Value>,
    profile: &ManagedProfile,
    version: impl FnOnce() -> Option<(u32, u32, u32)>,
    file: impl FnOnce() -> Result<Map<String, Value>, ()>,
) -> Result<ManagedGuard, ()> {
    // Claude Code validates managed files even when a higher-priority source supplies the effective values.
    let file = file()?;
    let remote_present = has_managed_policy(remote);
    let profile_present = profile.has_other_policy || has_managed_policy(&profile.guard);
    let sources = [(remote, remote_present), (&profile.guard, profile_present)];
    let highest = sources.into_iter().find(|(s, present)| *present || s.contains_key(MANAGED_SOURCES_BEHAVIOR)).map(|(s, _)| s);
    let requests_merge = highest.and_then(|s| s.get(MANAGED_SOURCES_BEHAVIOR)).and_then(Value::as_str) == Some("merge");
    let needs_version = [remote, &profile.guard, &file].iter().any(|source| {
        source.get(MANAGED_HOOKS_ONLY).and_then(Value::as_str) == Some("false")
            || source.get(CUSTOMIZATION_LOCK).is_some_and(malformed_customization_lock)
    });
    let version = (requests_merge || needs_version).then(version).flatten();
    let merge = requests_merge && version.ok_or(())? >= (2, 1, 242);
    let modern_policy = version.map(|version| version >= (2, 1, 282));
    let selected = sources.into_iter().find(|(_, present)| *present).map(|(s, _)| s);
    let helper = |policy: &Map<String, Value>| policy.get(POLICY_HELPER).is_some_and(|value| managed_value_restricts_guard(POLICY_HELPER, value, None));
    if !merge && let Some(selected) = selected {
        return Ok(ManagedGuard::from_policy(
            managed_policy_restricts_guard(selected, modern_policy) || (!remote_present && helper(selected)),
            selected.get(HOOKS_OFF).and_then(Value::as_bool),
        ));
    }
    // Only a selected profile or file can supply a helper, including when guard keys merge across sources.
    if !remote_present && helper(selected.unwrap_or(&file)) {
        return Ok(ManagedGuard::Restricted);
    }
    if !merge {
        return Ok(ManagedGuard::from_policy(managed_policy_restricts_guard(&file, modern_policy), file.get(HOOKS_OFF).and_then(Value::as_bool)));
    }
    let sources = [remote, &profile.guard, &file];
    let disable_all_hooks = sources.iter().filter_map(|source| source.get(HOOKS_OFF)).find_map(Value::as_bool);
    let restricted = MANAGED_GUARD_KEYS.into_iter().filter(|key| *key != HOOKS_OFF).any(|key| {
        sources.iter().filter_map(|source| source.get(key)).any(|value| managed_value_restricts_guard(key, value, modern_policy))
    });
    Ok(ManagedGuard::from_policy(restricted, disable_all_hooks))
}

fn managed_policy_restricts_guard(policy: &Map<String, Value>, modern_policy: Option<bool>) -> bool {
    MANAGED_GUARD_KEYS.into_iter().any(|key| policy.get(key).is_some_and(|value| managed_value_restricts_guard(key, value, modern_policy)))
}

fn file_guard_policy(system: &Path) -> Result<Map<String, Value>, ()> {
    file_guard_policy_with(system, |path, remaining| read_settings(path, Some(Map::new()), remaining))
}

fn file_guard_policy_with(
    system: &Path,
    mut read: impl FnMut(&Path, &mut u64) -> std::io::Result<Option<Map<String, Value>>>,
) -> Result<Map<String, Value>, ()> {
    use std::io::ErrorKind::PermissionDenied;
    let mut drop_ins = Vec::new();
    match std::fs::read_dir(system.join("managed-settings.d")) {
        Ok(entries) => {
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) if error.kind() == PermissionDenied => {
                        drop_ins.clear();
                        break;
                    }
                    Err(_) => return Err(()),
                };
                let name = entry.file_name();
                if !name.as_encoded_bytes().starts_with(b".") && entry.path().extension().is_some_and(|ext| ext == "json") {
                    drop_ins.push(entry.path());
                }
            }
        }
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | PermissionDenied) => {}
        Err(_) => return Err(()),
    }
    drop_ins.sort();
    // Claude Code loads the base first, then alphabetical drop-ins. Only these top-level guard keys affect Setup.
    let mut effective = Map::new();
    let mut remaining = SETTINGS_CAP;
    for path in std::iter::once(system.join("managed-settings.json")).chain(drop_ins) {
        let file = match read(&path, &mut remaining) {
            Ok(Some(file)) => file,
            Ok(None) => continue,
            Err(error) if error.kind() == PermissionDenied => continue,
            Err(_) => return Err(()),
        };
        for (key, value) in file.into_iter().filter(|(key, _)| MANAGED_GUARD_KEYS.contains(&key.as_str()) || key == MANAGED_SOURCES_BEHAVIOR || key == POLICY_HELPER) {
            if key == POLICY_HELPER {
                if let (Some(Value::Object(earlier)), Value::Object(later)) = (effective.get_mut(&key), &value) {
                    earlier.extend(later.clone());
                    continue;
                }
            }
            if let (Some(Value::Array(earlier)), Value::Array(later)) = (effective.get_mut(&key), &value) {
                for item in later {
                    if !earlier.contains(item) {
                        earlier.push(item.clone());
                    }
                }
            } else {
                effective.insert(key, value);
            }
        }
    }
    Ok(effective)
}

#[cfg(target_os = "macos")]
fn managed_guard_preferences() -> Result<ManagedProfile, ()> {
    use std::ffi::{CString, c_char, c_void};

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: *const c_void, bytes: *const c_char, encoding: u32) -> *const c_void;
        fn CFPreferencesAppValueIsForced(key: *const c_void, domain: *const c_void) -> u8;
        fn CFPreferencesCopyAppValue(key: *const c_void, domain: *const c_void) -> *const c_void;
        fn CFPreferencesCopyKeyList(domain: *const c_void, user: *const c_void, host: *const c_void) -> *const c_void;
        static kCFPreferencesCurrentUser: *const c_void;
        static kCFPreferencesAnyUser: *const c_void;
        static kCFPreferencesCurrentHost: *const c_void;
        static kCFPreferencesAnyHost: *const c_void;
        fn CFGetTypeID(value: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(value: *const c_void) -> u8;
        fn CFStringGetTypeID() -> usize;
        fn CFStringGetCString(value: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberIsFloatType(value: *const c_void) -> u8;
        fn CFNumberGetValue(value: *const c_void, kind: isize, out: *mut c_void) -> u8;
        fn CFArrayGetTypeID() -> usize;
        fn CFArrayGetCount(value: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(value: *const c_void, index: isize) -> *const c_void;
        fn CFEqual(first: *const c_void, second: *const c_void) -> u8;
        fn CFRelease(value: *const c_void);
    }

    // A forced preference outside the guard keys can still select the profile. Enumerate the app's domains
    // and ask Core Foundation whether each key is forced so ordinary user preferences never select the profile.
    let mut has_other_policy = unsafe {
        let domain = CFStringCreateWithCString(std::ptr::null(), c"com.anthropic.claudecode".as_ptr(), 0x0800_0100);
        let mode = CFStringCreateWithCString(std::ptr::null(), c"managedSourcesBehavior".as_ptr(), 0x0800_0100);
        let wsl = CFStringCreateWithCString(std::ptr::null(), c"wslInheritsWindowsSettings".as_ptr(), 0x0800_0100);
        let helper = CFStringCreateWithCString(std::ptr::null(), c"policyHelper".as_ptr(), 0x0800_0100);
        let present = if domain.is_null() || mode.is_null() || wsl.is_null() || helper.is_null() {
            Err(())
        } else {
            Ok([kCFPreferencesCurrentUser, kCFPreferencesAnyUser].into_iter().any(|user| {
                [kCFPreferencesCurrentHost, kCFPreferencesAnyHost].into_iter().any(|host| {
                    let keys = CFPreferencesCopyKeyList(domain, user, host);
                    if keys.is_null() {
                        return false;
                    }
                    let forced = (0..CFArrayGetCount(keys)).any(|i| {
                        let key = CFArrayGetValueAtIndex(keys, i);
                        CFEqual(key, mode) == 0 && CFEqual(key, wsl) == 0 && CFEqual(key, helper) == 0 && CFPreferencesAppValueIsForced(key, domain) != 0
                    });
                    CFRelease(keys);
                    forced
                })
            }))
        };
        for value in [domain, mode, wsl, helper].into_iter().filter(|value| !value.is_null()) {
            CFRelease(value);
        }
        present?
    };
    let mut guard = Map::new();
    for key in MANAGED_GUARD_KEYS.into_iter().chain([POLICY_HELPER, MANAGED_SOURCES_BEHAVIOR]) {
        let c_name = CString::new(key).expect("managed key is a literal");
        // Core Foundation copies the UTF-8 strings. Release the strings and the copied
        // preference after inspecting it, and type-check before calling a typed accessor.
        let entry = unsafe {
            let domain = CFStringCreateWithCString(std::ptr::null(), c"com.anthropic.claudecode".as_ptr(), 0x0800_0100);
            let name = CFStringCreateWithCString(std::ptr::null(), c_name.as_ptr(), 0x0800_0100);
            let entry = if domain.is_null() || name.is_null() {
                Err(())
            } else if CFPreferencesAppValueIsForced(name, domain) == 0 {
                Ok(None)
            } else {
                let value = CFPreferencesCopyAppValue(name, domain);
                let settings_value = if value.is_null() {
                    Err(())
                } else if key == POLICY_HELPER {
                    (|| {
                        if CFGetTypeID(value) != CFDictionaryGetTypeID() {
                            return Ok(Value::Null);
                        }
                        let field = |name: &std::ffi::CStr| {
                            let name = CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), 0x0800_0100);
                            if name.is_null() { return Err(()); }
                            let field = CFDictionaryGetValue(value, name);
                            CFRelease(name);
                            Ok(field)
                        };
                        let path = field(c"path")?;
                        if path.is_null() || CFGetTypeID(path) != CFStringGetTypeID() {
                            return Ok(Value::Null);
                        }
                        let mut bytes = [0; 4096];
                        if CFStringGetCString(path, bytes.as_mut_ptr(), bytes.len() as isize, 0x0800_0100) == 0 {
                            return Err(());
                        }
                        let path = std::ffi::CStr::from_ptr(bytes.as_ptr()).to_str().map_err(|_| ())?;
                        let mut helper = Map::from_iter([("path".into(), Value::String(path.into()))]);
                        for (key, name) in [("timeoutMs", c"timeoutMs"), ("refreshIntervalMs", c"refreshIntervalMs")] {
                            let field = field(name)?;
                            if field.is_null() { continue; }
                            if CFGetTypeID(field) != CFNumberGetTypeID() {
                                return Ok(Value::Null);
                            }
                            let number = if CFNumberIsFloatType(field) != 0 {
                                let mut number = 0.0_f64;
                                // kCFNumberFloat64Type.
                                if CFNumberGetValue(field, 6, (&mut number as *mut f64).cast()) == 0 || !number.is_finite() {
                                    return Ok(Value::Null);
                                }
                                Value::from(number)
                            } else {
                                let mut number = 0_i64;
                                // kCFNumberSInt64Type.
                                if CFNumberGetValue(field, 4, (&mut number as *mut i64).cast()) == 0 {
                                    return Ok(Value::Null);
                                }
                                Value::from(number)
                            };
                            helper.insert(key.into(), number);
                        }
                        Ok(Value::Object(helper))
                    })()
                } else if key == MANAGED_SOURCES_BEHAVIOR {
                    let merge = CFStringCreateWithCString(std::ptr::null(), c"merge".as_ptr(), 0x0800_0100);
                    if merge.is_null() { Err(()) } else {
                        let enabled = CFEqual(value, merge) != 0;
                        CFRelease(merge);
                        Ok(Value::String(if enabled { "merge" } else { "first-wins" }.into()))
                    }
                } else if CFGetTypeID(value) == CFBooleanGetTypeID() {
                    Ok(Value::Bool(CFBooleanGetValue(value) != 0))
                } else if key == MANAGED_HOOKS_ONLY && CFGetTypeID(value) == CFStringGetTypeID() {
                    let quoted_false = CFStringCreateWithCString(std::ptr::null(), c"false".as_ptr(), 0x0800_0100);
                    if quoted_false.is_null() { Err(()) } else {
                        let is_false = CFEqual(value, quoted_false) != 0;
                        CFRelease(quoted_false);
                        Ok(if is_false { Value::String("false".into()) } else { Value::Bool(true) })
                    }
                } else if key == "disableAllHooks" {
                    // Claude Code drops an invalid hook-disable value, but the forced key still counts as policy.
                    Ok(Value::Null)
                } else if key == CUSTOMIZATION_LOCK && CFGetTypeID(value) == CFArrayGetTypeID() {
                    let hooks = CFStringCreateWithCString(std::ptr::null(), c"hooks".as_ptr(), 0x0800_0100);
                    let contains_hooks = hooks.is_null() || (0..CFArrayGetCount(value)).any(|i| {
                        let surface = CFArrayGetValueAtIndex(value, i);
                        CFGetTypeID(surface) == CFStringGetTypeID() && CFEqual(surface, hooks) != 0
                    });
                    if !hooks.is_null() { CFRelease(hooks); }
                    Ok(Value::Bool(contains_hooks))
                } else if key == CUSTOMIZATION_LOCK {
                    Ok(Value::Object(Map::new()))
                } else {
                    Ok(Value::Bool(true))
                };
                if !value.is_null() { CFRelease(value); }
                settings_value.map(Some)
            };
            if !name.is_null() { CFRelease(name); }
            if !domain.is_null() { CFRelease(domain); }
            entry
        };
        if let Some(value) = entry? {
            if key == "disableAllHooks" && value.is_null() {
                has_other_policy = true;
            } else {
                guard.insert(key.into(), value);
            }
        }
    }
    Ok(ManagedProfile { guard, has_other_policy })
}

#[cfg(not(target_os = "macos"))]
fn managed_guard_preferences() -> Result<ManagedProfile, ()> {
    Ok(ManagedProfile::default())
}

fn read_settings<T: serde::de::DeserializeOwned>(path: &Path, empty_file: Option<T>, remaining: &mut u64) -> std::io::Result<Option<T>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    let file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > *remaining {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "settings file is not regular or exceeds the read budget"));
    }
    let mut bytes = Vec::new();
    file.take(*remaining + 1).read_to_end(&mut bytes)?;
    *remaining = remaining.checked_sub(bytes.len() as u64).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "settings file exceeds the read budget"))?;
    if let Some(empty) = empty_file && bytes.is_empty() {
        return Ok(Some(empty));
    }
    serde_json::from_slice(&bytes).map(Some).map_err(std::io::Error::from)
}

/// The doctor's verdict, then the settings file's own: with every hook turned off, the hooks verdict is false and a
/// FAIL line says why.
pub(crate) struct SetupHookError {
    pub code: &'static str,
    pub detail: String,
}

pub(crate) fn setup_hooks_override(home: &Path, project: Option<&str>, check_project_hooks: &dyn Fn(&str) -> Result<(), SetupHookError>) -> Result<bool, SetupHookError> {
    let managed = check_managed_worker_guard(home)?;
    if managed == ManagedGuard::HooksEnabled {
        return Ok(true);
    }
    project.map_or(Ok(()), check_project_hooks)?;
    Ok(false)
}

fn verdict(home: &Path, doctor: &dyn Fn() -> Doctor, guard_only: bool, project: Option<&str>, check_project_hooks: &dyn Fn(&str) -> Result<(), SetupHookError>) -> Doctor {
    let mut d = doctor();
    if guard_only && !d.guard_smoke_passed {
        d.hooks = false;
        if d.exit.is_some() {
            d.lines.push("FAIL  The guard smoke tests did not confirm that Vajra blocks the unsafe check and allows the safe one.".into());
        }
        return d;
    }
    let hooks_override = if guard_only {
        match setup_hooks_override(home, project, check_project_hooks) {
            Ok(enabled) => enabled,
            Err(error) => {
                d.hooks = false;
                d.lines.push(format!("FAIL  {}", error.detail));
                return d;
            }
        }
    } else {
        false
    };
    if guard_only {
        match current(home) {
            Ok(Some((_, mut settings))) => {
                if let Err(error) = validate_user_settings(&settings) {
                    d.hooks = false;
                    d.lines.push(format!("FAIL  {}", error.detail));
                    return d;
                }
                if d.confirms_stock_hooks(&mut settings, hooks_override) {
                    d.hooks = true;
                    d.lines.push("PASS  Stock Vajra hook registrations match. The missing script references belong to retained custom hooks.".into());
                }
            }
            _ => {
                d.hooks = false;
                d.lines.push("FAIL  Could not read the Claude Code user settings after the guard check.".into());
                return d;
            }
        }
    }
    if hooks_disabled(home) && !hooks_override {
        d.hooks = false;
        d.lines.push(format!("FAIL  {HOOKS_OFF} is on in the settings file: every hook, the guard included, is off"));
    }
    d
}

/// Whether the doctor's output has the PASS line that says the denyWrite on the app dir is active.
pub fn rule_active(stdout: &str) -> bool {
    stdout.lines().any(|l| l.starts_with("PASS") && l.contains(DOCTOR_ACTIVE))
}

/// Whether the doctor reports Vajra's hooks registered: at least one `hook registered` line, every one of them a PASS,
/// and the PASS line that the PreToolUse guard fails closed.
pub fn hooks_registered(stdout: &str) -> bool {
    let mut any = false;
    for l in stdout.lines().filter(|l| l.contains("hook registered")) {
        if !l.starts_with("PASS") {
            return false;
        }
        any = true;
    }
    any && stdout.lines().any(|l| l.starts_with("PASS") && l.contains("guard fails closed"))
}

/// How an apply ended.
#[derive(Debug, Clone, Serialize)]
pub struct Applied {
    pub guard_only: bool,
    /// `applied`, `rolled_back` (the old file is back, byte for byte), `broken` (it could not be confirmed back) or
    /// `not_active` (nothing to change, yet the doctor doesn't confirm both blocks).
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    /// The backup of the old file, when there was one.
    pub backup: Option<String>,
    /// The interrupted recovery verified it was checking a settings file that Apply created.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub created_settings: bool,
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

/// An apply in flight: what it wrote, what was there, the backup's file name and the blocks the doctor must confirm.
#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    after: String,
    // A missing field is not proof of an absent file. Journals explicitly store null on a first install.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    before: Option<String>,
    backup: Option<String>,
    blocks: Vec<String>,
    #[serde(default)]
    guard_only: bool,
    #[serde(default)]
    guard_project: Option<String>,
    /// The pinned engine files (relative to HOME) and their sha256, for the after-doctor re-check (L1b). Missing in a
    /// journal an older build wrote, which then has nothing to re-check.
    #[serde(default)]
    engine: Vec<(String, String)>,
}

fn write_journal(data: &Path, j: &Journal) -> std::io::Result<()> {
    let dir = data.join(BACKUPS);
    fsx::private_dir(&dir)?;
    fsx::write_atomic(&dir, JOURNAL, &serde_json::to_vec(j).map_err(std::io::Error::other)?).map(|_| ())
}

fn clear_journal(data: &Path) {
    let _ = std::fs::remove_file(data.join(BACKUPS).join(JOURNAL));
}

fn read_journal(data: &Path) -> std::io::Result<Journal> {
    let bytes = fsx::read_nofollow_capped(&data.join(BACKUPS).join(JOURNAL), ENGINE_CAP)?;
    serde_json::from_slice(&bytes).map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

/// Scope of the current readable journal. Call while holding the sandbox consent slot.
pub(crate) fn pending_recovery_guard_only(data: &Path) -> Option<bool> {
    let journal = read_journal(data).ok()?;
    Some(journal.guard_only && journal.blocks.as_slice() == [HOOKS_BLOCK])
}

/// Observe journal presence without reading or modifying it. Treat absence as authoritative only under the recovery slot.
pub(crate) fn recovery_pending(data: &Path) -> Option<bool> {
    match std::fs::symlink_metadata(data.join(BACKUPS).join(JOURNAL)) {
        Ok(_) => Some(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// Put the old state back: the old bytes, or no file when there was none. With no earlier file, only a file holding
/// exactly what this apply wrote is removed (bhishma L3): one the owner's own tools wrote since is left alone, as is
/// a link. True when the old state is confirmed or what is there isn't this apply's.
fn restore(home: &Path, before: Option<&[u8]>, written: &[u8], owner: &std::fs::File) -> Restored {
    let dir = home.join(".claude");
    let path = home.join(SETTINGS);
    // Read right before putting anything back: only a regular file still holding exactly what this apply wrote is
    // replaced or removed. The old state already there is done; anything else (the owner's or a sync tool's edit made
    // while the doctor ran, a deletion, a link) is theirs and kept (codex-327).
    let now = match std::fs::symlink_metadata(&path) {
        Err(_) => None,
        Ok(m) if m.file_type().is_file() => fsx::read_nofollow_capped(&path, SETTINGS_CAP).ok(),
        Ok(_) => return Restored::Kept,
    };
    if now.as_deref() == before {
        return Restored::Back;
    }
    if now.as_deref() != Some(written) || !still_our_write(&path, owner, written) {
        return Restored::Kept;
    }
    // bhishma-335 N2: the side file's name is random, created new (never one that was there), so nothing can be
    // planted under it ahead of time.
    let Ok(id) = crate::ids::uuid_v4() else { return Restored::Failed };
    let side = dir.join(format!(".settings.json.{id}.side"));
    match before {
        // bhishma-335 N1: stage the old bytes first, then exchange them in with one swap rename, so the settings file
        // always exists. What was swapped out must be our write (L5); if a save landed since the check above, it is
        // what got swapped out, so it is swapped straight back and kept.
        Some(b) => {
            // The staged file stays open: its descriptor is how the side name and, after the swap, the settings name
            // are proven to hold this file and not one put there since (bhishma-335 N7).
            let staged = fsx::create_new(&side).and_then(|mut f| {
                use std::io::Write;
                f.write_all(b)?;
                f.sync_all()?;
                Ok(f)
            });
            let Ok(staged) = staged else {
                let _ = std::fs::remove_file(&side);
                return Restored::Failed;
            };
            #[cfg(test)]
            if let Some(hook) = BEFORE_RESTORE_SWAP.with(|h| h.borrow_mut().take()) {
                hook();
            }
            if !still_our_write(&side, &staged, b) {
                return Restored::Failed;
            }
            #[cfg(test)]
            if let Some(hook) = AT_RESTORE_SWAP_BOUNDARY.with(|h| h.borrow_mut().take()) {
                hook();
            }
            // Validate the staged source at the exchange boundary. A substituted source stays at the side name.
            if !still_our_write(&side, &staged, b) {
                return Restored::Failed;
            }
            if swap(&side, &path).is_err() {
                if still_our_write(&side, &staged, b) {
                    let _ = std::fs::remove_file(&side);
                }
                return Restored::Failed;
            }
            #[cfg(test)]
            if let Some(hook) = AFTER_RESTORE_SWAP.with(|h| h.borrow_mut().take()) {
                hook();
            }
            // A failed check here could be a newer save after the exchange. Leave the settings entry in place.
            if !still_our_write(&path, &staged, b) {
                if still_our_write(&side, owner, written) {
                    let _ = std::fs::remove_file(&side);
                }
                return Restored::Kept;
            }
            if still_our_write(&side, owner, written) {
                let _ = std::fs::remove_file(&side);
                return Restored::Back;
            }
            // A save before the exchange is under the side name. Put it back only while settings is still staged.
            if still_our_write(&path, &staged, b) && swap(&side, &path).is_ok() {
                if still_our_write(&side, &staged, b) {
                    let _ = std::fs::remove_file(&side);
                }
                return Restored::Kept;
            }
            Restored::Failed
        }
        // No earlier file: the old state is no file, so the move aside is itself the restore. A file that turns out
        // not to be ours goes back without replacing anything that appeared there since.
        None => {
            if std::fs::rename(&path, &side).is_err() {
                return Restored::Failed;
            }
            if still_our_write(&side, owner, written) {
                let _ = std::fs::remove_file(&side);
                return Restored::Back;
            }
            if std::fs::hard_link(&side, &path).is_ok() && std::fs::remove_file(&side).is_ok() { Restored::Kept } else { Restored::Failed }
        }
    }
}

/// Exchange two existing entries atomically (macOS `RENAME_SWAP`): neither name is ever missing.
fn swap(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let ca = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let cb = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: two NUL-terminated paths.
    if unsafe { libc::renamex_np(ca.as_ptr(), cb.as_ptr(), libc::RENAME_SWAP) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(test)]
thread_local! {
    /// Model a save landing after the old bytes are staged, immediately before the restore's swap.
    pub static BEFORE_RESTORE_SWAP: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Model a file put under the side name at the final validation before the swap.
    pub static AT_RESTORE_SWAP_BOUNDARY: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Model an external save immediately after the first rollback swap.
    pub static AFTER_RESTORE_SWAP: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// How a rollback ended.
#[derive(Debug, PartialEq)]
enum Restored {
    /// The old state is there.
    Back,
    /// The file changed since this apply wrote it, so it was left as it is.
    Kept,
    /// Putting the old state back failed.
    Failed,
}

/// The outcome and reason a rollback gives: a file kept because someone changed it is not undone (`broken`, with the
/// backup to restore from by hand), never reported as rolled back.
fn rolled(r: Restored, reason: &'static str) -> (&'static str, &'static str) {
    match r {
        Restored::Back => ("rolled_back", reason),
        Restored::Kept => ("broken", "settings_changed"),
        Restored::Failed => ("broken", reason),
    }
}

#[cfg(test)]
thread_local! {
    /// Model an external save while the pre-apply backup is being synced.
    pub static AFTER_BACKUP: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Apply `prep`, already re-planned by the caller with the consented hash. `doctor` re-runs vajra-doctor.sh after the
/// write; anything but a verdict confirming every block the plan changed rolls the file back.
pub fn apply(home: &Path, data: &Path, prep: &Prepared, now_ms: u64, doctor: &dyn Fn() -> Doctor) -> Applied {
    apply_for_project(home, data, prep, now_ms, doctor, &|_| Ok(()))
}

pub(crate) fn apply_for_project(home: &Path, data: &Path, prep: &Prepared, now_ms: u64, doctor: &dyn Fn() -> Doctor, check_project_hooks: &dyn Fn(&str) -> Result<(), SetupHookError>) -> Applied {
    let done = |outcome, reason, backup: &Option<PathBuf>, doctor| Applied { guard_only: !prep.include_sandbox, outcome, reason, backup: backup.as_ref().map(|p| p.display().to_string()), created_settings: false, doctor };
    if prep.plan.changes.is_empty() {
        let d = verdict(home, doctor, !prep.include_sandbox, prep.guard_project.as_deref(), check_project_hooks);
        // A guard-only plan attests to the matchers in the consented file, which the doctor does not check.
        if !prep.include_sandbox && !current(home).is_ok_and(|now| now.map(|(bytes, _)| bytes).as_deref() == prep.before.as_deref()) {
            return done("broken", Some("settings_changed"), &None, Some(d));
        }
        let required: &[&str] = if prep.include_sandbox { &[SANDBOX, HOOKS_BLOCK] } else { &[HOOKS_BLOCK] };
        let ok = d.confirms(required) && engine_unchanged(home, &prep.engine);
        return done(if ok { "applied" } else { "not_active" }, Some("nothing_to_change"), &None, Some(d));
    }
    if prep.after.len() as u64 > SETTINGS_CAP {
        return done("rolled_back", Some("settings_too_large"), &None, None);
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
    // The journal is saved before publication, so crash recovery can finish this one approved change.
    let journal = Journal {
        after: sha(&prep.after),
        before: prep.before.as_deref().map(sha),
        backup: saved.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()),
        blocks: prep.plan.blocks.iter().map(|b| b.to_string()).collect(),
        guard_only: !prep.include_sandbox,
        guard_project: prep.guard_project.clone(),
        engine: prep.engine.clone(),
    };
    if write_journal(data, &journal).is_err() {
        return done("rolled_back", Some("journal_failed"), &saved, None);
    }
    // Backup I/O can outlast the consented snapshot. Re-read after it and refuse any byte or presence change before
    // the first write. A fresh file also needs exclusive publication to protect an entry created during staging.
    if !current(home).is_ok_and(|now| now.map(|(bytes, _)| bytes).as_deref() == prep.before.as_deref()) {
        clear_journal(data);
        return done("broken", Some("settings_changed"), &saved, None);
    }
    let written = match std::fs::create_dir_all(&dir).and_then(|()| {
        if prep.before.is_none() {
            fsx::write_atomic_new_held(&dir, "settings.json", &prep.after)
        } else {
            fsx::write_atomic_checked_held(&dir, "settings.json", &prep.after, || {
                if current(home).is_ok_and(|now| now.map(|(bytes, _)| bytes).as_deref() == prep.before.as_deref()) {
                    Ok(())
                } else {
                    Err(std::io::Error::other("settings_changed"))
                }
            })
        }
    }) {
        Ok((_, file)) => file,
        Err(_) => {
            // No successful write means no ownership evidence: never restore over a concurrent external save.
            let unchanged = current(home).is_ok_and(|now| now.map(|(bytes, _)| bytes).as_deref() == prep.before.as_deref());
            clear_journal(data);
            return done(if unchanged { "rolled_back" } else { "broken" }, Some(if unchanged { "write_failed" } else { "settings_changed" }), &saved, None);
        }
    };
    let path = home.join(SETTINGS);
    if !still_our_write(&path, &written, &prep.after) {
        clear_journal(data);
        return done("broken", Some("settings_changed"), &saved, None);
    }
    let d = verdict(home, doctor, !prep.include_sandbox, prep.guard_project.as_deref(), check_project_hooks);
    // L1b: the PASS speaks for the engine files the doctor ran; they must still be the ones the plan was checked
    // against, or the PASS proves nothing about this build's guard.
    let engine_ok = engine_unchanged(home, &prep.engine);
    if !prep.include_sandbox && !still_our_write(&path, &written, &prep.after) {
        clear_journal(data);
        return done("broken", Some("settings_changed"), &saved, Some(d));
    }
    if d.confirms(&prep.plan.blocks) && engine_ok {
        clear_journal(data);
        return done("applied", None, &saved, Some(d));
    }
    let why = if engine_ok { "doctor_failed" } else { "engine_changed" };
    let (outcome, reason) = rolled(restore(home, prep.before.as_deref(), &prep.after, &written), why);
    clear_journal(data);
    done(outcome, Some(reason), &saved, Some(d))
}

/// Finish an apply a crash cut short (bhishma L3). No journal: `None`. When the settings file no longer holds what
/// that apply wrote, keep the current settings, drop the journal and report that it was superseded.
/// Otherwise the doctor decides, as it would have: confirmed keeps the change, anything else puts the old state back
/// from the backup (checked against the journal's hash). The caller holds the apply's in-flight slot.
pub fn recover(home: &Path, data: &Path, doctor: &dyn Fn() -> Doctor) -> Option<Applied> {
    recover_for_project(home, data, doctor, &|_| Ok(()))
}

pub(crate) fn recover_for_project(home: &Path, data: &Path, doctor: &dyn Fn() -> Doctor, check_project_hooks: &dyn Fn(&str) -> Result<(), SetupHookError>) -> Option<Applied> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = data.join(BACKUPS);
    let unreadable = || Applied { guard_only: false, outcome: "broken", reason: Some("journal_unreadable"), backup: None, created_settings: false, doctor: None };
    let j = match read_journal(data) {
        Ok(journal) => journal,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(unreadable()),
    };
    let path = home.join(SETTINGS);
    let owner = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path).ok();
    let now = fsx::read_nofollow_capped(&path, SETTINGS_CAP).ok();
    let Some(now) = now.filter(|b| sha(b) == j.after) else {
        clear_journal(data);
        return Some(Applied { guard_only: j.guard_only, outcome: "rolled_back", reason: Some("settings_changed"), backup: None, created_settings: false, doctor: None });
    };
    let name_ok = |n: &str| n.starts_with("settings-") && n.ends_with(".json") && !n.contains('/') && !n.contains("..");
    let backup = j.backup.as_deref().filter(|n| name_ok(n)).map(|n| dir.join(n));
    let shown = backup.as_ref().map(|p| p.display().to_string());
    let Some(owner) = owner.filter(|f| still_our_write(&path, f, &now)) else {
        // bhishma-332 L10: the bytes are the crashed apply's, but the file can't be shown to be the one it wrote (a
        // hard link, say). It is neither confirmed nor safe to restore: say so, never drop the journal silently.
        clear_journal(data);
        return Some(Applied { guard_only: j.guard_only, outcome: "broken", reason: Some("not_ours"), backup: shown, created_settings: false, doctor: None });
    };
    let d = verdict(home, doctor, j.guard_only, j.guard_project.as_deref(), check_project_hooks);
    let engine_matches = engine_unchanged(home, &j.engine);
    if !still_our_write(&path, &owner, &now) {
        clear_journal(data);
        let outcome = if j.guard_only { "rolled_back" } else { "broken" };
        return Some(Applied { guard_only: j.guard_only, outcome, reason: Some("settings_changed"), backup: shown, created_settings: false, doctor: Some(d) });
    }
    if d.exit.is_none() && engine_matches {
        let created_settings = j.before.is_none() && j.backup.is_none();
        return Some(Applied { guard_only: j.guard_only, outcome: "broken", reason: Some("doctor_interrupted"), backup: shown, created_settings, doctor: Some(d) });
    }
    if engine_matches && (!j.guard_only || d.hooks) && d.confirms(&j.blocks) {
        clear_journal(data);
        return Some(Applied { guard_only: j.guard_only, outcome: "applied", reason: Some("recovered"), backup: shown, created_settings: false, doctor: Some(d) });
    }
    let before = match (&j.before, &backup) {
        (None, _) => Ok(None),
        (Some(want), Some(p)) => fsx::read_nofollow_capped(p, SETTINGS_CAP).ok().filter(|b| sha(b) == *want).map(Some).ok_or(()),
        (Some(_), None) => Err(()),
    };
    // `restore` reads the file again first: an edit made while the doctor ran is kept, never written over.
    let (outcome, reason) = match before {
        Ok(b) => rolled(restore(home, b.as_deref(), &now, &owner), "recovered"),
        Err(()) => ("broken", "recovered"),
    };
    clear_journal(data);
    Some(Applied { guard_only: j.guard_only, outcome, reason: Some(reason), backup: shown, created_settings: false, doctor: Some(d) })
}

#[cfg(test)]
#[path = "sandbox_tests.rs"]
mod tests;
