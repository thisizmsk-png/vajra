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
//! What this gate proves is only the argv's shape. Which folders the session really could not read is what each launch's
//! read-back checks in the session's own `turn_context`, and a session whose deny is missing is ended there.

use std::ffi::OsStr;
use std::path::Path;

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
        // `$0` is the word after the script; `"$@"` starts at the one after that.
        if script_runs_args(script) {
            return w.get(c + 3..).map_or(Ok(()), check_words);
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

/// The command word of each simple command in a shell script, without quotes or `$`, past assignments and the words
/// that run the next one.
fn command_words(s: &str) -> impl Iterator<Item = &str> {
    let sep = |c: char| matches!(c, ';' | '&' | '|' | '(' | ')' | '`' | '\n' | '{' | '}');
    s.split(sep).filter_map(|seg| {
        let mut toks = seg.split_whitespace().map(|t| t.trim_matches(|c| c == '"' || c == '\'' || c == '$'));
        toks.find(|t| !t.contains('=') && !matches!(*t, "exec" | "command" | "env" | "nohup" | "time" | "builtin" | "!"))
    })
}

/// Whether a shell script has `codex` (or a path ending in it) as a word in command position.
fn script_runs_codex(s: &str) -> bool {
    command_words(s).any(is_codex)
}

/// Whether a shell script runs its own arguments as a command (`exec "$@"`, `"$@"`, `$*`).
fn script_runs_args(s: &str) -> bool {
    command_words(s).any(|c| c == "@" || c == "*")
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
    if keys.iter().any(|(k, _)| k == "profile" || k.starts_with("profiles.") || k == "profiles") {
        return no("a config key that selects a user profile");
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

/// The folders every Codex profile must deny: `profiles::vajra_deny_dirs` for the app's home and data folder, as written
/// and as real paths (bhishma #303 M1). Set by `App::open`. A release build keeps the first set: one app, one list. A
/// test build keeps one per test app, and a table passes when it protects any one of them.
static REQUIRED: std::sync::Mutex<Vec<Vec<std::path::PathBuf>>> = std::sync::Mutex::new(Vec::new());

/// Set the folders every Codex profile must deny. Until this runs, every Codex agent start is refused (fail closed).
pub fn require_denied(dirs: Vec<std::path::PathBuf>) {
    let mut r = REQUIRED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if dirs.is_empty() || r.contains(&dirs) || (!cfg!(test) && !r.is_empty()) {
        return;
    }
    r.push(dirs);
}

fn required() -> Vec<Vec<std::path::PathBuf>> {
    REQUIRED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// bhishma #303 M1: the file-system table, parsed as TOML, must set each required folder to `none`, and grant `read` or
/// `write` on none of them nor on any folder that holds one (a write there could move a denied folder aside). The one
/// exception is the whole-disk `read` the builders start with. A folder inside a denied one may be read or written: the
/// more specific entry wins in Codex (S11), and the run Lead reads its own folder inside the data folder that way.
fn table_protects(v: &str) -> Result<(), Refused> {
    table_protects_in(v, &required())
}

fn table_protects_in(v: &str, sets: &[Vec<std::path::PathBuf>]) -> Result<(), Refused> {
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
    let sets: Vec<&Vec<std::path::PathBuf>> = sets.iter().filter(|set| set.iter().all(|d| none(d))).collect();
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
            if sets.iter().flat_map(|s| s.iter()).any(|d| d.starts_with(&f)) {
                return no("the profile grants read or write on a Vajra folder or a folder that holds one");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "codex_gate_tests.rs"]
mod tests;
