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
const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "dash", "ksh", "csh", "tcsh", "fish"];
/// Interpreters that run code given inline or a script (bhishma #303 R2). The app starts none of them, so a word that
/// mentions codex anywhere after one, in any case, is taken as a Codex start (fail closed). `python3.12` and the like
/// match by their `python` prefix. node is parsed apart (`check_node`): the one-click install runs npm through it.
const INTERPRETERS: [&str; 6] = ["bun", "deno", "osascript", "perl", "ruby", "python"];
/// npm and its kin, which start a package's program under these subcommands.
const NPMS: [&str; 6] = ["npm", "npm-cli.js", "pnpm", "pnpm.cjs", "yarn", "yarn.js"];
const NPM_RUNS: [&str; 10] = ["exec", "x", "dlx", "run", "run-script", "start", "test", "t", "restart", "explore"];
/// node's options that take the next word as their value; `-e`, `-p` and their long forms take inline code.
const NODE_VALUED: [&str; 8] = ["-r", "--require", "--import", "--loader", "--experimental-loader", "-C", "--conditions", "--input-type"];
const NODE_CODE: [&str; 4] = ["-e", "--eval", "-p", "--print"];
/// `sandbox-exec`'s options that take a value.
const SANDBOX_EXEC_VALUED: [&str; 4] = ["-f", "-n", "-p", "-D"];
/// `env`'s short options that take a value (in the word or the next one); `S` is a string `env` splits and runs.
const ENV_VALUED: [char; 4] = ['u', 'P', 'C', 'S'];
const ENV_LONG_VALUED: [&str; 4] = ["unset", "chdir", "argv0", "split-string"];

/// The options a profiled Codex argv may carry before its `--`: flags, and the options that take one value.
const FLAGS: [&str; 4] = ["--json", "--skip-git-repo-check", "--ignore-rules", "--ignore-user-config"];
const VALUED: [&str; 6] = ["-c", "--config", "-m", "--model", "-C", "--cd"];

fn name(w: &str) -> &str {
    Path::new(w).file_name().and_then(OsStr::to_str).unwrap_or(w)
}

/// The program's file name in lower case: macOS names are case-insensitive, so `Codex` runs the same file.
fn lname(w: &str) -> String {
    name(w).to_ascii_lowercase()
}

/// A Codex file name: `codex` in any case, the npm shim's `codex.js`, or a release binary (`codex-aarch64-apple-darwin`).
fn codex_name(n: &str) -> bool {
    let n = n.to_ascii_lowercase();
    matches!(n.as_str(), "codex" | "codex.js" | "codex.mjs" | "codex.cjs")
        || (n.starts_with("codex-") && ["-apple-darwin", "-linux-", "-windows"].iter().any(|t| n.contains(t)))
}

/// bhishma #303 L1: a word naming Codex by its name in any case, by its npm package, or by a link under another name
/// whose real file is Codex.
fn is_codex(w: &str) -> bool {
    let p = Path::new(w);
    codex_name(name(w))
        || w.to_ascii_lowercase().contains("@openai/codex")
        || (p.is_absolute() && p.canonicalize().ok().is_some_and(|r| r.file_name().and_then(OsStr::to_str).is_some_and(codex_name)))
}

fn mentions_codex(w: &str) -> bool {
    w.to_ascii_lowercase().contains("codex")
}

fn is_interpreter(n: &str) -> bool {
    INTERPRETERS.iter().any(|i| n == *i || (*i == "python" && n.starts_with(i)))
}

/// Any program that starts another one: a wrapper, a shell, an interpreter, node, npm, env or sandbox-exec.
fn is_launcher(n: &str) -> bool {
    WRAPPERS.contains(&n) || SHELLS.contains(&n) || is_interpreter(n) || NPMS.contains(&n) || matches!(n, "node" | "env" | "sandbox-exec")
}

/// `node [options] script args`, `node -e code`: inline code that mentions codex is refused, npm's own script is held
/// to the npm rule (so the one-click install passes), and otherwise any later Codex word is a start (an unknown
/// valued option can't hide one).
fn check_node(w: &[String]) -> Result<(), Refused> {
    let mut i = 1;
    while let Some(x) = w.get(i).map(String::as_str) {
        let code = NODE_CODE.iter().any(|c| x == *c || x.strip_prefix(c).is_some_and(|r| r.starts_with('='))) || (x.starts_with("-") && !x.starts_with("--") && (x.contains('e') || x.contains('p')));
        if code {
            return match w[i..].iter().any(|a| mentions_codex(a)) {
                true => Err(Refused("inline code that starts Codex".into())),
                false => Ok(()),
            };
        }
        match x {
            "--" => {
                i += 1;
                break;
            }
            o if NODE_VALUED.contains(&o) => i += 2,
            o if o.starts_with('-') => i += 1,
            _ => break,
        }
    }
    let Some(script) = w.get(i) else { return Ok(()) };
    if NPMS.contains(&lname(script).as_str()) {
        return check_words(&w[i..]);
    }
    match w[i..].iter().position(|a| is_codex(a)) {
        Some(j) => codex_rest(&w[i + j + 1..]),
        None => Ok(()),
    }
}

/// `npm [options] <subcommand> ...`: a running subcommand anywhere after the program, with codex mentioned, is a start.
/// npm, pnpm and yarn take valued options before the subcommand (`--prefix <folder>`, `-C <folder>`, `--cwd <folder>`),
/// whose grammar isn't modelled, so any word is taken as the subcommand (fail closed).
fn check_npm(w: &[String]) -> Result<(), Refused> {
    let runs = w[1..].iter().any(|x| NPM_RUNS.contains(&x.to_ascii_lowercase().as_str()));
    if runs && w[1..].iter().any(|a| mentions_codex(a)) {
        return Err(Refused("an npm run of Codex".into()));
    }
    Ok(())
}

/// Split `env -S`'s string as env does: on white space, with single and double quotes grouping and a backslash
/// taking the next character as it is.
fn env_split(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote, mut word) = (Vec::new(), String::new(), None, false);
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, c) if c.is_whitespace() => {
                if word {
                    out.push(std::mem::take(&mut cur));
                    word = false;
                }
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                word = true;
            }
            (Some(q), c) if c == q => quote = None,
            (q, '\\') if q != Some('\'') => {
                cur.extend(chars.next());
                word = true;
            }
            (_, c) => {
                cur.push(c);
                word = true;
            }
        }
    }
    if word {
        out.push(cur);
    }
    out
}

/// `env [-0iv] [-u name] [-P path] [-C dir] [-S string] [--long[=v]] [NAME=value ...] [--] program ...`. Short
/// options may run together and take their value in the same word (`-iu HOME`, `-uHOME`); `-S`'s string is split
/// into words and parsed in its place, so whatever it holds is read as env reads it (bhishma #303 L2, R2).
fn check_env(w: &[String]) -> Result<(), Refused> {
    let mut w = w.to_vec();
    let mut i = 1;
    while let Some(x) = w.get(i).cloned() {
        if x == "--" {
            i += 1;
            break;
        }
        if let Some(long) = x.strip_prefix("--") {
            let (k, v) = long.split_once('=').map_or((long, None), |(k, v)| (k, Some(v.to_string())));
            let used = if ENV_LONG_VALUED.contains(&k) && v.is_none() { 2 } else { 1 };
            if k == "split-string" {
                let Some(s) = v.or_else(|| w.get(i + 1).cloned()) else { return Ok(()) };
                w.splice(i..(i + used).min(w.len()), env_split(&s));
            } else {
                i += used;
            }
            continue;
        }
        if x.starts_with('-') && x.len() > 1 {
            let cs: Vec<char> = x.chars().skip(1).collect();
            match cs.iter().position(|c| ENV_VALUED.contains(c)) {
                None => i += 1,
                Some(k) => {
                    let attached: String = cs[k + 1..].iter().collect();
                    let (v, used) = if attached.is_empty() { (w.get(i + 1).cloned(), 2) } else { (Some(attached), 1) };
                    if cs[k] != 'S' {
                        i += used;
                        continue;
                    }
                    let Some(s) = v else { return Ok(()) };
                    w.splice(i..(i + used).min(w.len()), env_split(&s));
                }
            }
            continue;
        }
        if x.contains('=') {
            i += 1;
            continue;
        }
        break;
    }
    w.get(i..).map_or(Ok(()), check_words)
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
    let lower = lname(first);
    let prog = lower.as_str();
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
        return check_env(w);
    }
    if prog == "node" {
        return check_node(w);
    }
    if NPMS.contains(&prog) {
        return check_npm(w);
    }
    if is_interpreter(prog) {
        return match w[1..].iter().any(|a| mentions_codex(a)) {
            true => Err(Refused("an interpreter run that names Codex".into())),
            false => Ok(()),
        };
    }
    if SHELLS.contains(&prog) {
        // Only a `-c` script runs anything here (a script file is a script, not a program). Its text is checked; its
        // name and arguments are a program only when the script runs its arguments (`exec "$@"`, NULL_STDIN).
        let Some(c) = w.iter().skip(1).position(|x| x.starts_with('-') && !x.starts_with("--") && x.contains('c')).map(|p| p + 1) else { return Ok(()) };
        let Some(script) = w.get(c + 1) else { return Ok(()) };
        if script_runs_codex(script) {
            return Err(Refused("a shell script that starts Codex".into()));
        }
        // bhishma #303 N3: a positional joined to other text (`"$1"x`, `co"${1}"`) can spell any program.
        if command_words(script).iter().any(|(w, _)| joins_positional(w)) {
            return Err(Refused("a shell script that builds a program name from an argument".into()));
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
        // Any later Codex word is a start; a later launcher (`nice bash -c ...`) is checked as its own command too.
        for (j, x) in w.iter().enumerate().skip(1) {
            if is_codex(x) {
                return codex_rest(&w[j + 1..]);
            }
            if is_launcher(&lname(x)) {
                check_words(&w[j..])?;
            }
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

/// The runners that only group or steer commands; every other runner starts a program named later.
const KEYWORDS: [&str; 10] = ["!", "{", "}", "if", "then", "else", "elif", "while", "until", "do"];

fn is_runner(t: &str) -> bool {
    RUNNERS.contains(&t) || is_launcher(&lname(t))
}

/// An option or an option's value for a runner: `-n`, `--foo`, a count or a duration (`5`, `2.5s`, `10m`).
fn is_runner_arg(t: &str) -> bool {
    let num = t.trim_end_matches(['s', 'm', 'h', 'd']);
    t.starts_with('-') || (!num.is_empty() && num.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// The words of each simple command in a shell script that could be its program, without quotes or a redirection run
/// into them (`>/dev/null`, `codex>x`), past assignments, runners and their options and values. Past a runner that
/// starts a program, the grammar of its options isn't modelled (`sudo -u me`, `timeout -s KILL 5`, bhishma #303 N2), so
/// every later word is a candidate (fail closed). The flag is set when an interpreter runs in the command.
fn command_words(s: &str) -> Vec<(String, bool)> {
    let sep = |c: char| matches!(c, ';' | '&' | '|' | '(' | ')' | '`' | '\n');
    let clean = |t: &str| -> String {
        let t: String = t.chars().filter(|c| *c != '"' && *c != '\'').collect();
        t.split(['<', '>']).next().unwrap_or("").to_string()
    };
    let mut out = Vec::new();
    for seg in s.split(sep) {
        let toks: Vec<String> = seg.split_whitespace().map(clean).filter(|t| !t.is_empty()).collect();
        let Some(k) = toks.iter().position(|t| !(t.contains('=') && !t.starts_with('$')) && !is_runner(t) && !is_runner_arg(t)) else { continue };
        let before = &toks[..k];
        let interp = toks.iter().any(|t| is_interpreter(&lname(t)) || lname(t) == "node");
        if before.iter().any(|t| is_runner(t) && !KEYWORDS.contains(&t.as_str())) {
            out.extend(toks[k..].iter().map(|t| (t.clone(), interp)));
        } else {
            out.push((toks[k].clone(), interp));
        }
    }
    out
}

/// Whether a shell script has Codex as a word in command position, or names it in a command an interpreter runs.
fn script_runs_codex(s: &str) -> bool {
    command_words(s).iter().any(|(w, interp)| is_codex(w.trim_start_matches('$')) || (*interp && mentions_codex(w)))
}

/// A whole positional parameter: `$N`, `${N}`, `$@`, `$*`, or fish's `$argv` and `$argv[N]` (as `usize::MAX`).
fn positional(w: &str) -> Option<usize> {
    let p = w.strip_prefix('$')?;
    if p == "argv" || p.strip_prefix("argv[").is_some_and(|r| r.strip_suffix(']').is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))) {
        return Some(usize::MAX);
    }
    match p.strip_prefix('{').and_then(|r| r.strip_suffix('}')).unwrap_or(p) {
        "@" | "*" => Some(1),
        d if p.len() == 1 && d.chars().all(|c| c.is_ascii_digit()) => d.parse().ok(),
        d if p.starts_with('{') && !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()) => d.parse().ok(),
        _ => None,
    }
}

/// bhishma #303 N3: a word that holds a positional parameter but is not one (`$1x`, `co${1}`, `$10`).
fn joins_positional(w: &str) -> bool {
    if positional(w).is_some() {
        return false;
    }
    let b = w.as_bytes();
    let pos = |c: Option<&u8>| c.is_some_and(|n| n.is_ascii_digit() || matches!(n, b'@' | b'*'));
    b.iter().enumerate().any(|(i, c)| *c == b'$' && (pos(b.get(i + 1)) || (b.get(i + 1) == Some(&b'{') && pos(b.get(i + 2))))) || w.contains("$argv")
}

/// The positional parameters a shell script runs as a command: `$0`..`$9` and `${N}` as N, `$@` and `$*` as 1. fish's
/// `$argv` may start at any word after the script, so each one is checked.
fn script_positional_commands(s: &str) -> Vec<usize> {
    command_words(s)
        .iter()
        .filter_map(|(w, _)| positional(w))
        .flat_map(|n| if n == usize::MAX { (0..10).collect() } else { vec![n] })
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
            let real = real_form(&d);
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

/// The real path of `p`, whose last parts need not exist yet: the longest existing part resolved, the rest joined on
/// (bhishma #303 N1: a link elsewhere into the state folder, then a leaf to be made there).
fn real_form(p: &Path) -> Option<PathBuf> {
    let mut base = p.to_path_buf();
    let mut rest = Vec::new();
    loop {
        if let Ok(mut r) = base.canonicalize() {
            r.extend(rest.iter().rev());
            return Some(r);
        }
        rest.push(base.file_name()?.to_owned());
        base.pop();
    }
}

/// Re-check on #303: a project folder that is, holds or sits inside a Vajra folder. A Codex Run lead gets write on its
/// project, which the gate refuses there, so `start_run` says so plainly before the launch.
pub fn project_holds_vajra(project: &Path, home: &Path, data: &Path) -> bool {
    let req = Required::of(home, data);
    std::iter::once(project.to_path_buf()).chain(real_form(project)).any(|f| req.all().any(|d| d.starts_with(&f) || f.starts_with(d)))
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
/// The exceptions: the whole-disk `read` the builders start with, and a `read` of a run's lead folder inside the app
/// data folder (the more specific entry wins in Codex, S11; the run Lead reads its own folder there).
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
        let forms = std::iter::once(p.to_path_buf()).chain(real_form(p));
        for f in forms {
            if sets.iter().flat_map(|s| s.all()).any(|d| d.starts_with(&f)) {
                return no("the profile grants read or write on a Vajra folder or a folder that holds one");
            }
            if sets.iter().flat_map(|s| s.state.iter()).any(|d| f.starts_with(d)) {
                return no("the profile grants read or write inside the Vajra state folder");
            }
            // Re-check on #303: inside the app data folder only a run's own lead folder, read only.
            let lead = |d: &PathBuf| f.strip_prefix(d).is_ok_and(|r| matches!(r.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().as_slice(), [a, _, b] if a == "runs" && b == "lead"));
            if sets.iter().flat_map(|s| s.data.iter()).any(|d| f.starts_with(d) && !(*acc == "read" && lead(d))) {
                return no("the profile grants read or write inside the app data folder, other than a run's lead folder");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "codex_gate_tests.rs"]
mod tests;
