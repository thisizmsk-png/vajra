//! The one gate every Codex start passes (bhishma #174 L2). `spawnlock::spawn` and `spawnlock::spawn_pty`, which clippy
//! makes the only way the app starts a process (app/core/clippy.toml), call `check` on the argv before anything runs.
//!
//! A Codex agent session starts only in the shape the profile builders make (`profiles::codex_run_lead_argv`,
//! `codex_lead_launch`, `codex_worker_argv`, `codex_login_worker_argv`): a fresh `vajra-<16 hex>` permission profile
//! selected once, whose file-system table sets the Vajra state folder and the app data folder to `none` and opens
//! neither them nor a folder that holds them (`require_denied`, set by `App::open`; unset, every agent start is
//! refused), and no flag or config key that would replace or widen it.
//! Anything else that would start Codex is refused before the spawn. Three non-agent forms pass: `codex --version` and
//! `codex login status` (the provider probe) and `codex login` (the sign-in terminal).
//!
//! It sees only starts made by the app: a Codex the user, a session's own tools or another program start never passes
//! here. What this gate proves is only the argv's shape. Which folders the session really could not read is what each launch's
//! read-back checks in the session's own `turn_context`, and a session whose deny is missing is ended there.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::profiles;

/// Why a spawn was refused. The text starts with the stable code `codex_not_confined`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{CODE}: {}", self.0)
    }
}

pub const CODE: &str = "codex_not_confined";

/// The non-agent Codex runs that need no profile: the version probe, the login probe and the sign-in.
const PLAIN: [&[&str]; 3] = [&["--version"], &["login", "status"], &["login"]];

/// Other programs that start the program named in a later word. The app starts none of these; under one, a Codex word
/// in any later position is taken as a Codex start (fail closed), since their option grammars aren't modelled here.
/// `sandbox-exec`, `env` and the shells are parsed exactly (`check_words`), so a Codex word that is only an argument
/// (an evidence slug, a folder name) is not a start. This list is best effort: a launcher missing from it can still
/// hide a Codex start from the gate, and the per-launch read-back stays the proof of what a session could read.
/// `open` is left out on purpose: the file-link opener passes it a path, and a folder named codex is not a start.
const WRAPPERS: [&str; 20] = [
    "nohup", "nice", "time", "caffeinate", "arch", "xcrun", "timeout", "exec", "script", "stdbuf", "xargs", "npx",
    "bunx", "pnpx", "sudo", "doas", "setsid", "unbuffer", "flock", "taskpolicy",
];
const SHELLS: [&str; 7] = ["sh", "bash", "zsh", "dash", "ksh", "csh", "tcsh"];
/// `sandbox-exec`'s options that take a value.
const SANDBOX_EXEC_VALUED: [&str; 4] = ["-f", "-n", "-p", "-D"];
/// `env`'s options that take a value; `-S` is a string `env` splits and runs.
const ENV_VALUED: [&str; 4] = ["-u", "-P", "-C", "-S"];

/// The options a profiled Codex argv may carry before its `--`: flags, and the options that take one value.
const FLAGS: [&str; 4] = ["--json", "--skip-git-repo-check", "--ignore-rules", "--ignore-user-config"];
const VALUED: [&str; 6] = ["-c", "--config", "-m", "--model", "-C", "--cd"];

fn name(w: &str) -> &str {
    Path::new(w).file_name().and_then(OsStr::to_str).unwrap_or(w)
}

fn is_codex(w: &str) -> bool {
    name(w) == "codex"
}

/// Refuse `argv` if it would start Codex outside a Vajra permission profile.
pub fn check<S: AsRef<OsStr>>(argv: &[S]) -> Result<(), Refused> {
    let words: Vec<String> = argv.iter().map(|w| w.as_ref().to_string_lossy().into_owned()).collect();
    check_words(&words)
}

fn check_words(w: &[String]) -> Result<(), Refused> {
    let Some(first) = w.first() else { return Ok(()) };
    if is_codex(first) {
        return codex_rest(&w[1..]);
    }
    let prog = name(first);
    if prog == "sandbox-exec" {
        // `sandbox-exec [-f file | -n name | -p profile] [-D k=v ...] [--] program ...`: the program is the first word
        // after the options. The evidence runner's `... -- /bin/bash -c <script> <name> --run-only <slug> <cmds>`
        // reaches the shell rule below, where the slug and check commands are arguments, not programs.
        let mut i = 1;
        while let Some(x) = w.get(i) {
            match x.as_str() {
                "--" => {
                    i += 1;
                    break;
                }
                o if SANDBOX_EXEC_VALUED.contains(&o) => i += 2,
                o if o.starts_with('-') && o.len() > 1 => i += 1,
                _ => break,
            }
        }
        return w.get(i..).map_or(Ok(()), check_words);
    }
    if prog == "env" {
        // `env [-i] [-u name] [-S string] [NAME=value ...] [--] program ...`.
        let mut i = 1;
        while let Some(x) = w.get(i) {
            match x.as_str() {
                "--" => {
                    i += 1;
                    break;
                }
                "-S" if w.get(i + 1).is_some_and(|s| script_runs_codex(s)) => return Err(Refused("an env -S string that starts Codex".into())),
                o if ENV_VALUED.contains(&o) => i += 2,
                o if o.starts_with('-') && o.len() > 1 => i += 1,
                o if o.contains('=') => i += 1,
                _ => break,
            }
        }
        return w.get(i..).map_or(Ok(()), check_words);
    }
    if SHELLS.contains(&prog) {
        // Only a `-c` script runs anything here (a script file is a script, not a program). Its text is checked; its
        // name and arguments are a program only when the script runs its arguments (`exec "$@"`, NULL_STDIN).
        let Some(c) = w.iter().skip(1).position(|x| x.starts_with('-') && !x.starts_with("--") && x.contains('c')).map(|p| p + 1) else { return Ok(()) };
        let Some(script) = w.get(c + 1) else { return Ok(()) };
        if script_runs_codex(script) {
            return Err(Refused("a shell script that starts Codex".into()));
        }
        // bhishma #303 R1: every positional parameter in command position is a program: `$0` is the word after the
        // script, `$N` the Nth after it, and `"$@"` or `$*` start at `$1`.
        for n in script_positional_commands(script) {
            if let Some(rest) = w.get(c + 2 + n..).filter(|r| !r.is_empty()) {
                check_words(rest)?;
            }
        }
        return Ok(());
    }
    if WRAPPERS.contains(&prog) {
        if let Some(i) = w.iter().skip(1).position(|x| is_codex(x)) {
            return codex_rest(&w[i + 2..]);
        }
    }
    Ok(())
}

/// Words that run the word after them (with their own options and values) or only group or steer commands. A shell is
/// one too (`bash "$@"` runs its first argument as a script), which is fail closed.
const RUNNERS: [&str; 18] = [
    "exec", "command", "builtin", "eval", "env", "!", "{", "}", "if", "then", "else", "elif", "while", "until", "do",
    "time", "nohup", "sudo",
];

fn is_runner(t: &str) -> bool {
    let n = name(t);
    RUNNERS.contains(&t) || WRAPPERS.contains(&n) || SHELLS.contains(&n) || n == "env" || n == "sandbox-exec"
}

/// An option or an option's value for a runner: `-n`, `--foo`, a count or a duration (`5`, `2.5s`, `10m`).
fn is_runner_arg(t: &str) -> bool {
    let num = t.trim_end_matches(['s', 'm', 'h', 'd']);
    t.starts_with('-') || (!num.is_empty() && num.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// The command word of each simple command in a shell script, without quotes, past assignments, runners and their
/// options and values.
fn command_words(s: &str) -> Vec<String> {
    let sep = |c: char| matches!(c, ';' | '&' | '|' | '(' | ')' | '`' | '\n');
    s.split(sep)
        .filter_map(|seg| {
            let mut toks = seg.split_whitespace().map(|t| t.trim_matches(|c| c == '"' || c == '\''));
            toks.find(|t| !t.is_empty() && !(t.contains('=') && !t.starts_with('$')) && !is_runner(t) && !is_runner_arg(t)).map(str::to_string)
        })
        .collect()
}

/// Whether a shell script has `codex` (or a path ending in it) as a word in command position.
fn script_runs_codex(s: &str) -> bool {
    command_words(s).iter().any(|w| is_codex(w.trim_start_matches('$')))
}

/// The positional parameters a shell script runs as a command: `$0`..`$9` and `${N}` as N, `$@` and `$*` as 1.
fn script_positional_commands(s: &str) -> Vec<usize> {
    command_words(s)
        .iter()
        .filter_map(|w| {
            let p = w.strip_prefix('$')?.trim_matches(|c| c == '{' || c == '}');
            match p {
                "@" | "*" => Some(1),
                d if !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()) => d.parse().ok(),
                _ => None,
            }
        })
        .collect()
}

/// Everything after the Codex word.
fn codex_rest(rest: &[String]) -> Result<(), Refused> {
    if PLAIN.iter().any(|p| rest.len() == p.len() && rest.iter().zip(p.iter()).all(|(a, b)| a == b)) {
        return Ok(());
    }
    let no = |m: &str| Err(Refused(m.into()));
    let Some(dd) = rest.iter().position(|x| x == "--") else { return no("a Codex start without its `--` prompt terminator") };
    if rest.len() != dd + 2 {
        return no("a Codex start must end with exactly one prompt after `--`");
    }
    let opts = &rest[..dd];
    // Nothing that would beat or replace the profile (S12, #241 L3): `drop_sandbox_flag` would leave the argv as it is.
    let mut probe = opts.to_vec();
    probe.push("--".into());
    profiles::drop_sandbox_flag(&mut probe);
    if probe.len() != opts.len() + 1 {
        return no("a flag or config key that would replace or widen the profile");
    }
    // The only subcommand is `exec`; every other word is a known option or a known option's value.
    let opts = match opts.first().map(String::as_str) {
        Some("exec") => &opts[1..],
        _ => opts,
    };
    let mut config: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < opts.len() {
        let o = opts[i].as_str();
        if FLAGS.contains(&o) {
            i += 1;
        } else if VALUED.contains(&o) {
            let Some(v) = opts.get(i + 1) else { return no("an option without its value") };
            if matches!(o, "-c" | "--config") {
                config.push(v);
            }
            i += 2;
        } else if let Some(v) = o.strip_prefix("--config=") {
            config.push(v);
            i += 1;
        } else if let Some(v) = o.strip_prefix("-c").filter(|v| !v.is_empty() && !o.starts_with("--")) {
            config.push(v);
            i += 1;
        } else {
            return no("an option or subcommand a Vajra Codex launch never uses");
        }
    }
    profile_selected(&config)
}

/// The key of a `K=V` config value, without spaces or quotes, so `permissions."x".filesystem` reads as its plain form.
fn key_of(kv: &str) -> (String, &str) {
    let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
    (k.chars().filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'').collect(), v.trim())
}

/// The profile names `profiles::codex_profile_name` made in this app's life.
static MINTED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Record a profile name this app made; the gate accepts only these.
pub(crate) fn note_minted(name: &str) {
    MINTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(name.to_string());
}

fn minted(name: &str) -> bool {
    MINTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|n| n == name)
}

/// A config key (as `key_of` gives it) and value a Vajra Codex launch sets: the approval and notify values fixed, the
/// only MCP server the run's own `vajra_run` with its one argument, and the gateway provider's retry counts.
fn config_allowed(k: &str, v: &str) -> bool {
    let id = crate::providers::codex_home::PROVIDER_ID;
    match k {
        "approval_policy" => v == "\"never\"",
        "notify" => v == "[]",
        "web_search" | "features.multi_agent" | "features.goals" | "model_reasoning_effort" | "default_permissions" => true,
        "mcp_servers" => run_server_only(v),
        _ => k == format!("model_providers.{id}.request_max_retries") || k == format!("model_providers.{id}.stream_max_retries"),
    }
}

/// `mcp_servers={vajra_run={command="<abs>",args=["--mcp-run"],...}}` and nothing else.
fn run_server_only(v: &str) -> bool {
    let Ok(doc) = format!("t={v}").parse::<toml::Table>() else { return false };
    let Some(toml::Value::Table(t)) = doc.get("t") else { return false };
    let Some(toml::Value::Table(s)) = t.get(crate::control::mcp::RUN_SERVER_NAME).filter(|_| t.len() == 1) else { return false };
    let args = s.get("args").and_then(toml::Value::as_array).map(|a| a.iter().map(toml::Value::as_str).collect::<Vec<_>>());
    s.get("command").and_then(toml::Value::as_str).is_some_and(|c| Path::new(c).is_absolute()) && args == Some(vec![Some("--mcp-run")])
}

/// Exactly one `default_permissions` naming a fresh Vajra profile, whose file-system table is given once and denies at
/// least one folder; no other key under `permissions`, and no user profile selected by config.
fn profile_selected(config: &[&str]) -> Result<(), Refused> {
    let no = |m: &str| Err(Refused(m.into()));
    let keys: Vec<(String, &str)> = config.iter().map(|kv| key_of(kv)).collect();
    let selected: Vec<&str> = keys.iter().filter(|(k, _)| k.starts_with("default_permissions")).map(|(k, v)| if k == "default_permissions" { *v } else { "" }).collect();
    let [sel] = selected.as_slice() else { return no("no single Vajra permission profile is selected") };
    let profile = sel.trim_matches('"');
    if !profiles::valid_profile_name(profile) {
        return no("the selected permission profile is not a fresh Vajra one");
    }
    // bhishma #303 L5: fresh means made by this app (`profiles::codex_profile_name`), not only shaped like one, so a
    // table someone wrote under that name in the user's Codex config can't merge into it.
    if !minted(profile) {
        return no("the selected permission profile was not made by this app");
    }
    if keys.iter().any(|(k, _)| k == "profile" || k.starts_with("profiles.") || k == "profiles") {
        return no("a config key that selects a user profile");
    }
    // bhishma #303 L4: only the keys a Vajra launch sets, in any spelling (`sandbox_mode = "x"` with spaces too).
    for (k, v) in &keys {
        if !k.starts_with("permissions") && !config_allowed(k, v) {
            return no("a config key a Vajra Codex launch never sets");
        }
    }
    let (fs_key, net_key) = (format!("permissions.{profile}.filesystem"), format!("permissions.{profile}.network"));
    let mut fs: Vec<&str> = Vec::new();
    let mut nets = 0;
    for (k, v) in keys.iter().filter(|(k, _)| k.starts_with("permissions")) {
        if *k == fs_key {
            fs.push(v);
        } else if *k == net_key {
            nets += 1;
        } else {
            return no("a permissions key outside the selected profile's own two");
        }
    }
    match fs.as_slice() {
        [v] if nets <= 1 => table_protects(v),
        _ => no("the profile's file-system table must be given exactly once"),
    }
}

/// The folders every Codex profile must deny, each as written and as its real path: the Vajra state folder (it holds the
/// signing key) and the app data folder. Together they are `profiles::vajra_deny_dirs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Required {
    pub state: Vec<PathBuf>,
    pub data: Vec<PathBuf>,
}

impl Required {
    /// The same forms `profiles::vajra_deny_dirs` gives, kept apart by folder.
    pub fn of(home: &Path, data: &Path) -> Self {
        let forms = |d: PathBuf| {
            let real = d.canonicalize().ok().or_else(|| Some(d.parent()?.canonicalize().ok()?.join(d.file_name()?)));
            let mut v = vec![d.clone()];
            v.extend(real.filter(|r| *r != d));
            v
        };
        Required { state: forms(home.join(".claude").join("vajra")), data: forms(data.to_path_buf()) }
    }
    fn all(&self) -> impl Iterator<Item = &PathBuf> {
        self.state.iter().chain(self.data.iter())
    }
}

/// Set by `App::open` (bhishma #303 M1). A release build keeps the first set: one app, one list. A test build keeps one
/// per test app, and a table passes when it protects any one of them.
static REQUIRED: std::sync::Mutex<Vec<Required>> = std::sync::Mutex::new(Vec::new());

/// Set the folders every Codex profile must deny. Until this runs, every Codex agent start is refused (fail closed).
pub fn require_denied(home: &Path, data: &Path) {
    let req = Required::of(home, data);
    let mut r = REQUIRED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if r.contains(&req) || (!cfg!(test) && !r.is_empty()) {
        return;
    }
    r.push(req);
}

fn required() -> Vec<Required> {
    REQUIRED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// bhishma #303 M1 and M1b: the file-system table, parsed as TOML, must set each required folder to `none`. No `read` or
/// `write` entry may name one, a folder that holds one (a write there could move a denied folder aside), or anything
/// inside the state folder (the key, the campaigns), whether as written or as its real path (a link elsewhere into it).
/// The exceptions: the whole-disk `read` the builders start with, and a folder inside the app data folder (the more
/// specific entry wins in Codex, S11; the run Lead reads its own folder there).
fn table_protects(v: &str) -> Result<(), Refused> {
    table_protects_in(v, &required())
}

fn table_protects_in(v: &str, sets: &[Required]) -> Result<(), Refused> {
    let no = |m: &str| Err(Refused(m.into()));
    let Ok(doc) = format!("t={v}").parse::<toml::Table>() else { return no("the profile's file-system table is not a TOML table") };
    let Some(toml::Value::Table(t)) = doc.get("t") else { return no("the profile's file-system table is not a TOML table") };
    let mut entries: Vec<(&Path, &str)> = Vec::new();
    for (k, a) in t {
        let p = Path::new(k);
        let plain = p.is_absolute() && !p.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir));
        match a.as_str() {
            Some(acc @ ("read" | "write" | "none")) if plain => entries.push((p, acc)),
            _ => return no("a file-system entry that is not a plain absolute path set to read, write or none"),
        }
    }
    if sets.is_empty() {
        return no("the Vajra folders every Codex profile must deny are not set");
    }
    let none = |d: &Path| entries.iter().any(|(p, a)| *p == d && *a == "none");
    // The set this table protects (a release build has exactly one; a test build one per test app).
    let sets: Vec<&Required> = sets.iter().filter(|set| set.all().all(|d| none(d))).collect();
    if sets.is_empty() {
        return no("the profile does not deny the Vajra state folder and the app data folder");
    }
    for (p, acc) in entries.iter().filter(|(_, a)| *a != "none") {
        if *p == Path::new("/") && *acc == "read" {
            continue;
        }
        let real = p.canonicalize().ok();
        let forms = std::iter::once(p.to_path_buf()).chain(real);
        for f in forms {
            if sets.iter().flat_map(|s| s.all()).any(|d| d.starts_with(&f)) {
                return no("the profile grants read or write on a Vajra folder or a folder that holds one");
            }
            if sets.iter().flat_map(|s| s.state.iter()).any(|d| f.starts_with(d)) {
                return no("the profile grants read or write inside the Vajra state folder");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "codex_gate_tests.rs"]
mod tests;
