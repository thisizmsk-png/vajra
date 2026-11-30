//! The one gate every Codex start passes (bhishma #174 L2). `spawnlock::spawn` and `spawnlock::spawn_pty`, which clippy
//! makes the only way the app starts a process (app/core/clippy.toml), call `check` on the argv before anything runs.
//!
//! A Codex agent session starts only in the shape the profile builders make (`profiles::codex_run_lead_argv`,
//! `codex_lead_launch`, `codex_worker_argv`, `codex_login_worker_argv`): a fresh `vajra-<16 hex>` permission profile
//! selected once, with at least one folder set to `none`, and no flag or config key that would replace or widen it.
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

/// Programs that start the program named in a later word. A Codex word anywhere after one of these is a Codex start.
const WRAPPERS: [&str; 10] = ["env", "nohup", "nice", "time", "caffeinate", "arch", "sandbox-exec", "xcrun", "timeout", "exec"];
const SHELLS: [&str; 7] = ["sh", "bash", "zsh", "dash", "ksh", "csh", "tcsh"];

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
    if SHELLS.contains(&prog) {
        // A script given with `-c` (or a cluster such as `-lc`) that runs Codex can't be shown confined: refused.
        for (i, x) in w.iter().enumerate().skip(1) {
            let c_flag = x.starts_with('-') && !x.starts_with("--") && x.contains('c');
            if c_flag && w.get(i + 1).is_some_and(|s| script_runs_codex(s)) {
                return Err(Refused("a shell script that starts Codex".into()));
            }
        }
    }
    if SHELLS.contains(&prog) || WRAPPERS.contains(&prog) {
        // `sh -c 'exec "$@"' sh codex ...`, `env X=1 codex ...`: the first Codex word is the program.
        if let Some(i) = w.iter().skip(1).position(|x| is_codex(x)) {
            return codex_rest(&w[i + 2..]);
        }
    }
    Ok(())
}

/// Whether a shell script has `codex` (or a path ending in it) as a word in command position.
fn script_runs_codex(s: &str) -> bool {
    let sep = |c: char| matches!(c, ';' | '&' | '|' | '(' | ')' | '`' | '\n' | '{' | '}');
    s.split(sep).any(|seg| {
        let mut toks = seg.split_whitespace().map(|t| t.trim_matches(|c| c == '"' || c == '\'' || c == '$'));
        // Skip `VAR=x` assignments and the words that run the next one.
        let cmd = toks.find(|t| !t.contains('=') && !matches!(*t, "exec" | "command" | "env" | "nohup" | "time" | "builtin" | "!"));
        cmd.is_some_and(is_codex)
    })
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
        [v] if nets <= 1 && v.contains("=\"none\"") => Ok(()),
        [_] if nets <= 1 => no("the profile denies no folder"),
        _ => no("the profile's file-system table must be given exactly once"),
    }
}

#[cfg(test)]
#[path = "codex_gate_tests.rs"]
mod tests;
