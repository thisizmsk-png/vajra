//! bhishma #174 L2: every Codex start passes one gate. The profile builders' argv passes it; every unprofiled shape is
//! refused, at the check, at the spawn lock and at the session supervisor, before anything runs. A source test fails
//! if a new spawn site could go around the spawn lock that holds the gate.

use super::*;
use crate::adapter::profiles::{self, CodexRoute, LeadLaunch, RoleKind, RunServer, WorkerLaunch};
use std::path::{Path, PathBuf};

const DENY: [&str; 2] = ["/h/.claude/vajra", "/h/data"];
const PROFILE: &str = "vajra-0123456789abcdef";

fn deny() -> Vec<PathBuf> {
    DENY.iter().map(PathBuf::from).collect()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn worker(prompt: &'static str, deny: &'static [PathBuf], model: Option<&'static str>) -> WorkerLaunch<'static> {
    WorkerLaunch {
        kind: RoleKind::Worker, prompt, model, effort: Some("low"), network: false, ticket_tmp: Path::new("/w/tmp/t1-r1"),
        worktree: Path::new("/w/t1-r1"), deny, profile: PROFILE,
    }
}

/// Every argv the app builds for a Codex session today: the plain Lead, the run Lead on both routes, and a worker on
/// both routes.
fn builder_argvs() -> Vec<(&'static str, Vec<String>)> {
    // As `App::open` does: the folders every profile must deny (the test state folder and app data folder).
    require_denied(Path::new("/h"), Path::new("/h/data"));
    let deny: &'static [PathBuf] = Box::leak(deny().into_boxed_slice());
    let mut out = vec![
        ("plain lead", profiles::codex_run_lead_argv(Path::new("/opt/bin/codex"), "do the thing well", PROFILE, deny, Path::new("/p"), Path::new("/tmp")).unwrap()),
        ("login worker", profiles::codex_login_worker_argv(&worker("a brief", deny, Some("gpt-5"))).unwrap()),
        ("login worker, no model", profiles::codex_login_worker_argv(&worker("a brief", deny, None)).unwrap()),
        ("gateway worker", profiles::codex_worker_argv(&worker("a brief", deny, Some("vendor/model-a"))).unwrap()),
    ];
    let server = RunServer { exe: Path::new("/Applications/Vajra.app/vajra-desktop"), run: "20261130-1200", token_file: Path::new("/h/data/runs/r/token"), socket: Path::new("/h/data/s.sock") };
    let lead = LeadLaunch { prompt: "the charter", model: Some("gpt-5"), effort: None, lead_dir: Path::new("/h/data/runs/r/lead"), project: Path::new("/p"), server, deny, profile: PROFILE };
    out.push(("run lead, login", profiles::codex_lead_launch(&lead, CodexRoute::Login).unwrap().argv));
    let home = Path::new("/h/data/codex-home/openrouter");
    out.push(("run lead, gateway", profiles::codex_lead_launch(&lead, CodexRoute::Gateway { home }).unwrap().argv));
    out
}

#[test]
fn every_profile_builder_argv_passes_the_gate() {
    for (what, argv) in builder_argvs() {
        assert_eq!(check(&argv), Ok(()), "{what}: {argv:?}");
        // The same with the harness word made absolute, as each launch does before the spawn.
        let abs: Vec<String> = argv.iter().map(|w| if w == "codex" { "/opt/homebrew/bin/codex".into() } else { w.clone() }).collect();
        assert_eq!(check(&abs), Ok(()), "{what} (absolute): {abs:?}");
    }
}

/// The non-agent runs: the provider probe and the sign-in terminal.
#[test]
fn the_version_login_probe_and_sign_in_pass() {
    for argv in [s(&["/opt/bin/codex", "--version"]), s(&["codex", "login", "status"]), s(&["/opt/bin/codex", "login"])] {
        assert_eq!(check(&argv), Ok(()), "{argv:?}");
    }
}

/// Every unprofiled shape a caller could build: the stock adapter's old argv (#174 L2's "adapter run path"), the
/// unwired gateway argv (whose `--sandbox` beats any profile), a bare exec or interactive Codex, and through wrappers.
fn unprofiled() -> Vec<(&'static str, Vec<String>)> {
    let gateway = crate::sessions::argv::build_gateway_argv("a brief", "vendor/model-a", Some("low")).unwrap();
    vec![
        ("the old adapter run argv", s(&["codex", "--", "do it"])),
        ("the old adapter resume argv", s(&["codex", "resume", "1b4e28ba-2fa1-41d2-883f-0016d3cca427"])),
        ("the unwired gateway argv", gateway),
        ("interactive", s(&["/opt/bin/codex"])),
        ("bare exec", s(&["/opt/bin/codex", "exec", "--json", "--", "x"])),
        ("login logout", s(&["codex", "logout"])),
        ("an mcp server", s(&["codex", "mcp-server"])),
        ("through env", s(&["/usr/bin/env", "FOO=1", "codex", "--", "x"])),
        ("through sandbox-exec", s(&["/usr/bin/sandbox-exec", "-p", "(allow default)", "/opt/bin/codex", "exec", "--", "x"])),
        ("a shell script", s(&["/bin/sh", "-c", "cd /tmp && codex exec --json -- hi"])),
        ("a login shell script", s(&["/bin/zsh", "-lc", "FOO=1 exec /opt/bin/codex -- hi"])),
        ("exec \"$@\" with no profile", s(&["/bin/sh", "-c", r#"exec "$@" </dev/null"#, "sh", "codex", "exec", "--json", "--", "x"])),
    ]
}

#[test]
fn every_unprofiled_codex_start_is_refused() {
    for (what, argv) in unprofiled() {
        let e = check(&argv).expect_err(what);
        assert!(e.to_string().starts_with("codex_not_confined: "), "{what}: {e}");
    }
}

/// A builder argv changed in any way that drops, replaces or widens its profile is refused.
#[test]
fn a_profile_argv_widened_or_replaced_is_refused() {
    let (_, good) = builder_argvs().remove(1);
    let dd = good.iter().position(|w| w == "--").unwrap();
    let with = |extra: &[&str]| {
        let mut a = good.clone();
        a.splice(dd..dd, s(extra));
        a
    };
    let fs_key = format!("permissions.{PROFILE}.filesystem");
    let cases: Vec<(&str, Vec<String>)> = vec![
        ("--sandbox", with(&["--sandbox", "danger-full-access"])),
        ("-s", with(&["-s", "danger-full-access"])),
        ("--yolo", with(&["--yolo"])),
        ("--full-auto", with(&["--full-auto"])),
        ("bypass", with(&["--dangerously-bypass-approvals-and-sandbox"])),
        ("a user profile flag", with(&["-p", "mine"])),
        ("a user profile key", with(&["-c", "profile=\"mine\""])),
        ("sandbox_mode", with(&["-c", "sandbox_mode=\"danger-full-access\""])),
        ("a second default", with(&["-c", "default_permissions=\"vajra-ffffffffffffffff\""])),
        ("a default in --config= form", with(&["--config=default_permissions=\"vajra-ffffffffffffffff\""])),
        ("a write entry on the profile", with(&["-c", &format!("{fs_key}.\"/\"=\"write\"")])),
        ("a quoted write entry", with(&["-c", &format!("permissions.\"{PROFILE}\".filesystem.\"/h\"=\"write\"")])),
        ("a whole permissions table", with(&["-c", "permissions={}"])),
        ("a second file-system table", with(&["-c", &format!("{fs_key}={{\"/\"=\"write\"}}")])),
        ("an unknown option", with(&["--add-dir", "/"])),
        ("a stray word", with(&["mcp"])),
    ];
    for (what, argv) in cases {
        assert!(check(&argv).is_err(), "{what}: {argv:?}");
    }
    // A second prompt, or none.
    let mut two = good.clone();
    two.push("again".into());
    assert!(check(&two).is_err());
    assert!(check(&good[..good.len() - 1]).is_err());
    // The profile named is not a fresh Vajra one, or denies nothing.
    let renamed: Vec<String> = good.iter().map(|w| w.replace(PROFILE, "mine")).collect();
    assert!(check(&renamed).is_err(), "{renamed:?}");
    let open: Vec<String> = good.iter().map(|w| w.replace("=\"none\"", "=\"read\"")).collect();
    assert!(check(&open).is_err(), "{open:?}");
    assert_eq!(check(&with(&["-c", "model_reasoning_effort=\"high\""])), Ok(()), "a harmless key passes");
}

/// bhishma #303 M1: the file-system table must deny the Vajra state folder and the app data folder, and open neither
/// them nor a folder that holds them. A table that only has some `none` entry anywhere is not enough.
#[test]
fn a_table_that_leaves_the_vajra_folders_open_is_refused() {
    let (_, good) = builder_argvs().remove(1);
    let fs_key = format!("permissions.{PROFILE}.filesystem=");
    let fs_at = good.iter().position(|w| w.starts_with(&fs_key)).unwrap();
    let with_table = |t: &str| {
        let mut a = good.clone();
        a[fs_at] = format!("{fs_key}{t}");
        a
    };
    let (state, data) = (DENY[0], DENY[1]);
    let refused = [
        ("whole-disk write plus a throwaway deny", r#"{"/"="write","/tmp/throwaway"="none"}"#.to_string()),
        ("whole-disk write with both Vajra folders denied", format!(r#"{{"/"="write","{state}"="none","{data}"="none"}}"#)),
        ("an unrelated deny only", r#"{"/"="read","/tmp/throwaway"="none"}"#.to_string()),
        ("no state-folder deny", format!(r#"{{"/"="read","{data}"="none"}}"#)),
        ("no app-data deny", format!(r#"{{"/"="read","{state}"="none"}}"#)),
        ("the state folder read", format!(r#"{{"/"="read","{state}"="read","{data}"="none"}}"#)),
        ("write on the home that holds the state folder", format!(r#"{{"/"="read","{state}"="none","{data}"="none","/h"="write"}}"#)),
        ("read on a parent", format!(r#"{{"/"="read","{state}"="none","{data}"="none","/h/.claude"="read"}}"#)),
        ("a dot-dot path", format!(r#"{{"/"="read","{state}"="none","{data}"="none","/w/../h"="write"}}"#)),
        ("an unknown access", format!(r#"{{"/"="read","{state}"="none","{data}"="none","/w"="exec"}}"#)),
        ("not a table", "none".to_string()),
    ];
    for (what, t) in refused {
        assert!(check(&with_table(&t)).is_err(), "{what}: {t}");
    }
    // The real shape passes, and so does a folder inside a denied one (the run Lead reads its own folder that way).
    let ok = format!(r#"{{"/"="read","{state}"="none","{data}"="none","{data}/runs/r/lead"="read","/w/t1-r1"="write"}}"#);
    assert_eq!(check(&with_table(&ok)), Ok(()), "{ok}");
}

/// With no required folders set (an app that never opened), the real table is refused (fail closed); with them set, it
/// passes. The plain probes never reach the table.
#[test]
fn an_unset_deny_list_refuses_every_codex_agent_start() {
    let table = format!(r#"{{"/"="read","{}"="none","{}"="none"}}"#, DENY[0], DENY[1]);
    assert!(table_protects_in(&table, &[]).is_err_and(|e| e.0.contains("not set")));
    assert_eq!(table_protects_in(&table, &[Required::of(Path::new("/h"), Path::new("/h/data"))]), Ok(()));
    assert_eq!(check(&s(&["codex", "--version"])), Ok(()));
}

/// The gate's two folders are exactly the deny list every profile is built with.
#[test]
fn the_required_folders_are_the_profiles_deny_list() {
    let d = std::env::temp_dir().join(format!("vajra-gate-req-{}", std::process::id()));
    std::fs::create_dir_all(d.join("home/.claude/vajra")).unwrap();
    std::fs::create_dir_all(d.join("data")).unwrap();
    for (home, data) in [(d.join("home"), d.join("data")), (PathBuf::from("/h"), PathBuf::from("/h/data"))] {
        let r = Required::of(&home, &data);
        assert_eq!(r.all().cloned().collect::<Vec<_>>(), profiles::vajra_deny_dirs(&home, &data), "{home:?}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// bhishma #303 M1b: nothing inside the state folder may be opened, as written or through a link elsewhere whose real
/// path is inside it. A folder inside the app data folder still may (the run Lead's own folder).
#[test]
fn a_grant_inside_the_state_folder_is_refused() {
    let d = std::env::temp_dir().join(format!("vajra-gate-m1b-{}", std::process::id()));
    let (home, data) = (d.join("home"), d.join("data"));
    let state = home.join(".claude/vajra");
    std::fs::create_dir_all(state.join("campaigns")).unwrap();
    std::fs::create_dir_all(data.join("runs/r/lead")).unwrap();
    std::fs::create_dir_all(d.join("elsewhere")).unwrap();
    std::fs::write(state.join("hmac.key"), b"k").unwrap();
    let link = d.join("elsewhere/innocent");
    std::os::unix::fs::symlink(state.join("hmac.key"), &link).unwrap();
    let req = [Required::of(&home, &data)];
    let base: Vec<String> = req[0].all().map(|p| format!(r#""{}"="none""#, p.display())).collect();
    let table = |extra: &str| format!(r#"{{"/"="read",{},{extra}}}"#, base.join(","));
    for (what, extra) in [
        ("a read on the key file", format!(r#""{}"="read""#, state.join("hmac.key").display())),
        ("a write on the campaigns folder", format!(r#""{}"="write""#, state.join("campaigns").display())),
        ("a read on a link elsewhere into the key", format!(r#""{}"="read""#, link.display())),
    ] {
        let r = table_protects_in(&table(&extra), &req);
        assert!(r.is_err(), "{what}: {r:?}");
    }
    let lead = format!(r#""{}"="read""#, data.join("runs/r/lead").display());
    assert_eq!(table_protects_in(&table(&lead), &req), Ok(()), "a folder inside the app data folder");
    let _ = std::fs::remove_dir_all(&d);
}

/// bhishma #303 R1: a shell -c script that runs any positional parameter as a command makes that argument the program,
/// past wrappers, their options and values, and eval. Each form with codex there is refused; the same script with an
/// ordinary program there passes.
#[test]
fn a_shell_script_running_a_positional_parameter_is_checked() {
    let forms: [(&str, usize); 9] = [
        (r#"exec "$0""#, 0),
        (r#"exec "$1""#, 1),
        (r#"exec "${1}" "$2""#, 1),
        (r#"eval "$@""#, 1),
        (r#"nice -n 5 "$@""#, 1),
        (r#"timeout 30s "$@""#, 1),
        (r#"X=1 command nohup $*"#, 1),
        (r#"cd /tmp && exec "$2""#, 2),
        (r#"if true; then "$1"; fi"#, 1),
    ];
    for (script, n) in forms {
        let mut argv = s(&["/bin/sh", "-c", script, "name", "a1", "a2"]);
        argv[2 + n + 1] = "/opt/bin/codex".into();
        assert!(check(&argv).is_err(), "{script} with codex as ${n}: {argv:?}");
        let mut ok = argv.clone();
        ok[2 + n + 1] = "/bin/ls".into();
        assert_eq!(check(&ok), Ok(()), "{script} with ls as ${n}");
    }
    // Used only as an argument, codex is not a program.
    assert_eq!(check(&s(&["/bin/sh", "-c", r#"printf '%s\n' "$1"; git -C "$2" status"#, "sh", "codex", "/x/codex"])), Ok(()));
}

/// The gate never stands in front of a start that isn't Codex, even one that names a Codex folder or the word.
#[test]
fn other_programs_pass_untouched() {
    for argv in [
        s(&["git", "-C", "/Users/me/codex", "status"]),
        s(&["/bin/sh", "-c", r#"exec "$@" </dev/null"#, "sh", "/usr/local/bin/claude", "-p", "port the codex adapter"]),
        s(&["/bin/sh", "-c", "cargo test -p codex"]),
        s(&["/usr/bin/security", "find-generic-password", "-s", "codex"]),
        s(&["/bin/bash", "/h/engine/check.sh", "--check"]),
    ] {
        assert_eq!(check(&argv), Ok(()), "{argv:?}");
    }
    assert_eq!(check::<&str>(&[]), Ok(()));
}

/// The evidence runner's argv, as `evidence_runner::run` builds it: sandbox-exec, the profile, `--`, bash with the
/// script text, the script name, `--run-only`, the slug, then each check command as one word.
fn evidence_argv(slug: &str, commands: &[&str]) -> Vec<String> {
    let script = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/vajra-verify-work.sh")).unwrap();
    let mut a = s(&[crate::adapter::evidence_runner::SANDBOX_EXEC, "-p", "(version 1)(deny default)", "--", "/bin/bash", "-c"]);
    a.extend([script, "vajra-verify-work.sh".into(), "--run-only".into(), slug.into()]);
    a.extend(commands.iter().map(|c| c.to_string()));
    a
}

/// PR 303 review: under sandbox-exec, env or a shell, only the word in program position is the program. An evidence
/// run whose slug is `codex`, or whose check command is or ends in `codex`, is an argument and is accepted.
#[test]
fn an_evidence_run_naming_codex_as_an_argument_is_accepted() {
    for (slug, cmds) in [
        ("codex", vec!["cargo test"]),
        ("deliver-1", vec!["codex"]),
        ("deliver-1", vec!["ls /Users/me/src/codex"]),
        ("codex", vec!["codex", "/Users/me/codex"]),
    ] {
        let argv = evidence_argv(slug, &cmds);
        assert_eq!(check(&argv), Ok(()), "slug {slug}, commands {cmds:?}");
        // And at the spawn lock (a missing sandbox-exec: the gate passes, the spawn then fails on the file).
        let mut cmd = std::process::Command::new("/nonexistent-vajra-gate/sandbox-exec");
        cmd.args(&argv[1..]);
        assert_eq!(crate::spawnlock::spawn(&mut cmd).unwrap_err().kind(), std::io::ErrorKind::NotFound, "{slug}");
    }
}

/// Program position under each parsed wrapper: a Codex word there is a start; anywhere else it is an argument.
#[test]
fn only_the_word_in_program_position_is_the_program() {
    let accepted = [
        s(&["/usr/bin/sandbox-exec", "-p", "codex", "--", "/bin/ls", "codex"]),
        s(&["/usr/bin/sandbox-exec", "-D", "X=codex", "/bin/echo", "codex"]),
        s(&["/usr/bin/env", "-u", "codex", "A=codex", "/bin/ls", "/x/codex"]),
        s(&["/bin/sh", "-c", "ls \"$1\"", "sh", "/x/codex"]),
        s(&["/bin/sh", "-c", "echo hi", "codex", "codex"]),
        s(&["/bin/bash", "/x/script.sh", "codex"]),
        // The file-link opener: a path into a folder named codex is not a start.
        s(&["/usr/bin/open", "/Users/me/src/codex"]),
    ];
    for argv in accepted {
        assert_eq!(check(&argv), Ok(()), "{argv:?}");
    }
    let refused = [
        s(&["/usr/bin/sandbox-exec", "-p", "(allow default)", "--", "/opt/bin/codex", "--", "x"]),
        s(&["/usr/bin/sandbox-exec", "-f", "/p.sb", "-D", "A=b", "codex"]),
        s(&["/usr/bin/env", "-i", "-u", "X", "A=1", "--", "codex", "--", "x"]),
        s(&["/usr/bin/env", "-S", "codex exec -- hi"]),
        s(&["/usr/bin/sandbox-exec", "-p", "x", "--", "/usr/bin/env", "A=1", "/bin/sh", "-c", "exec \"$@\"", "sh", "codex", "--", "x"]),
        s(&["/bin/bash", "-lc", "printf x; exec \"$@\"", "bash", "/opt/bin/codex", "exec", "--", "x"]),
        s(&["/usr/bin/nohup", "/opt/bin/codex", "--", "x"]),
        // Opus review (optional): other launchers that start a later word.
        s(&["/usr/bin/script", "-q", "/dev/null", "codex", "--", "x"]),
        s(&["stdbuf", "-o0", "codex", "--", "x"]),
        s(&["/usr/bin/xargs", "codex", "exec"]),
        s(&["npx", "codex", "--", "x"]),
        s(&["/usr/bin/sudo", "-u", "me", "/opt/bin/codex"]),
    ];
    for argv in refused {
        assert!(check(&argv).is_err(), "{argv:?}");
    }
}

/// bhishma #303 L1, L2, N2, N3 and R2: the Codex name in any case or install form, the launchers that start it, env's
/// split string in every spelling, and the script steps a wrapper scan could be walked past. Each is refused; the
/// non-Codex twins pass, and so does the one-click install's npm run through node.
#[test]
fn every_codex_launcher_and_spelling_is_refused() {
    let refused = [
        // L1: the name in any case, the npm shim through node, the npm package, a release binary.
        s(&["/opt/bin/Codex", "--", "x"]),
        s(&["CODEX", "exec", "--", "x"]),
        s(&["/usr/local/bin/node", "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js", "--", "x"]),
        s(&["node", "--no-warnings", "/opt/homebrew/bin/codex", "--", "x"]),
        s(&["node", "-e", "require('child_process').spawnSync('codex')"]),
        s(&["/opt/bin/node", "/opt/node/npm-cli.js", "exec", "@openai/codex"]),
        s(&["npm", "exec", "--", "@openai/codex", "--", "x"]),
        // A valued option before the subcommand (review on #342).
        s(&["npm", "--prefix", "/w/p", "exec", "@openai/codex"]),
        s(&["npm", "-w", "ws", "exec", "@openai/codex"]),
        s(&["pnpm", "--dir", "/w/p", "dlx", "@openai/codex"]),
        s(&["pnpm", "-C", "/w/p", "dlx", "@openai/codex"]),
        s(&["yarn", "--cwd", "/w/p", "dlx", "@openai/codex"]),
        s(&["/opt/bin/node", "/opt/node/npm-cli.js", "--prefix", "/w/p", "exec", "@openai/codex"]),
        s(&["/x/codex-aarch64-apple-darwin", "--", "x"]),
        // R2: launchers missing before.
        s(&["bun", "x", "@openai/codex"]),
        s(&["deno", "run", "-A", "npm:@openai/codex"]),
        s(&["/usr/bin/osascript", "-e", "do shell script \"codex -- x\""]),
        s(&["/usr/bin/python3", "-c", "import os; os.execvp('Codex', ['codex'])"]),
        s(&["perl", "-e", "exec 'codex'"]),
        s(&["/opt/homebrew/bin/fish", "-c", "codex -- x"]),
        s(&["/opt/homebrew/bin/fish", "-c", "exec $argv", "codex", "--", "x"]),
        // L2: env's split string, attached or long, and options run together.
        s(&["/usr/bin/env", "-S", "nice codex -- x"]),
        s(&["/usr/bin/env", "-Scodex -- x"]),
        s(&["/usr/bin/env", "--split-string=A=1 codex -- x"]),
        s(&["/usr/bin/env", "-iu", "HOME", "codex", "--", "x"]),
        s(&["/usr/bin/env", "-S", "-u X  /bin/sh -c 'exec codex'"]),
        // A wrapper, then a shell whose script starts Codex.
        s(&["/usr/bin/nice", "/bin/bash", "-c", "exec codex -- x"]),
        // L2 and N2 inside a shell script: then, do, nice, timeout, valued options, redirection with no space.
        s(&["/bin/sh", "-c", "if true; then nice -n 5 codex -- x; fi"]),
        s(&["/bin/sh", "-c", "for i in 1; do timeout -s KILL 5 codex -- x; done"]),
        s(&["/bin/sh", "-c", "sudo -u me codex -- x"]),
        s(&["/bin/sh", "-c", ">/dev/null codex -- x"]),
        s(&["/bin/sh", "-c", "codex>/dev/null -- x"]),
        s(&["/bin/sh", "-c", "env -S 'codex -- x'"]),
        s(&["/bin/sh", "-c", "python3 -c \"import os;os.system('CODEX -- x')\""]),
        // N2 through a positional: the option value is not the program.
        s(&["/bin/sh", "-c", r#"timeout -s KILL 5 "$@""#, "sh", "codex", "--", "x"]),
        // N3: a positional joined to text can spell codex.
        s(&["/bin/sh", "-c", r#"exec "$1"x -- y"#, "sh", "code"]),
        s(&["/bin/sh", "-c", r#"exec co"${1}" -- y"#, "sh", "dex"]),
    ];
    for argv in refused {
        let e = check(&argv).expect_err(&format!("{argv:?}"));
        assert!(e.to_string().starts_with("codex_not_confined: "), "{argv:?}: {e}");
    }
    let accepted = [
        s(&["/usr/bin/env", "-S", "A=1 /bin/ls -l", "codex"]),
        s(&["/usr/bin/env", "-iu", "HOME", "/bin/ls", "codex"]),
        s(&["/bin/sh", "-c", "if true; then nice -n 5 ls; fi"]),
        s(&["/bin/sh", "-c", r#"timeout -s KILL 5 "$@""#, "sh", "/bin/ls", "codex"]),
        s(&["/usr/bin/python3", "-c", "print(1)"]),
        // The one-click install and removal (run.rs): node, npm's own script, install of a Codex tarball.
        s(&["/opt/bin/node", "/opt/node/npm-cli.js", "install", "-g", "--ignore-scripts", "--registry=x", "/t/openai-codex-0.167.1.tgz"]),
        s(&["/opt/bin/node", "/opt/node/npm-cli.js", "uninstall", "-g", "--ignore-scripts", "--registry=x", "@openai/codex"]),
    ];
    for argv in accepted {
        assert_eq!(check(&argv), Ok(()), "{argv:?}");
    }
}

/// L1: a link to Codex under another name is still Codex (its real file is checked).
#[test]
fn a_renamed_link_to_codex_is_codex() {
    let d = std::env::temp_dir().join(format!("vajra-gate-rename-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("codex"), b"#!/bin/sh\n").unwrap();
    let link = d.join("helper");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(d.join("codex"), &link).unwrap();
    let l = link.to_str().unwrap();
    assert!(check(&s(&[l, "--", "x"])).is_err(), "a link named helper to codex");
    assert!(check(&s(&["/usr/bin/nohup", l, "--", "x"])).is_err(), "and under a wrapper");
    let _ = std::fs::remove_dir_all(&d);
}

/// bhishma #303 N1: a grant through a link into the state folder whose leaf doesn't exist yet is refused (the longest
/// existing part is resolved). Re-check: inside the app data folder only a run's lead folder may be read; nothing else
/// there may be granted.
#[test]
fn a_grant_through_a_link_to_a_new_leaf_and_other_data_grants_are_refused() {
    let d = std::env::temp_dir().join(format!("vajra-gate-n1-{}", std::process::id()));
    let (home, data) = (d.join("home"), d.join("data"));
    std::fs::create_dir_all(home.join(".claude/vajra")).unwrap();
    std::fs::create_dir_all(data.join("runs/r/lead")).unwrap();
    std::fs::create_dir_all(d.join("elsewhere")).unwrap();
    let link = d.join("elsewhere/into-state");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(home.join(".claude/vajra"), &link).unwrap();
    let req = [Required::of(&home, &data)];
    let base: Vec<String> = req[0].all().map(|p| format!(r#""{}"="none""#, p.display())).collect();
    let table = |extra: &str| format!(r#"{{"/"="read",{},{extra}}}"#, base.join(","));
    for (what, extra) in [
        ("a write through a link to a new file in the state folder", format!(r#""{}"="write""#, link.join("new-dir/new-file").display())),
        ("a write on the run's lead folder", format!(r#""{}"="write""#, data.join("runs/r/lead").display())),
        ("a read on the runs folder", format!(r#""{}"="read""#, data.join("runs").display())),
        ("a read on another data folder", format!(r#""{}"="read""#, data.join("control").display())),
        ("a read inside the lead folder's run", format!(r#""{}"="read""#, data.join("runs/r/token").display())),
    ] {
        let r = table_protects_in(&table(&extra), &req);
        assert!(r.is_err(), "{what}: {r:?}");
    }
    let lead = format!(r#""{}"="read""#, data.join("runs/r/lead").display());
    assert_eq!(table_protects_in(&table(&lead), &req), Ok(()), "the run's lead folder, read");
    let _ = std::fs::remove_dir_all(&d);
}

/// Re-check: a project folder that holds or sits inside a Vajra folder is caught before a Codex Run lead starts.
#[test]
fn a_project_holding_a_vajra_folder_is_named() {
    let (home, data) = (Path::new("/h"), Path::new("/h/data"));
    for p in ["/h", "/", "/h/.claude", "/h/data", "/h/data/x", "/h/.claude/vajra/c"] {
        assert!(project_holds_vajra(Path::new(p), home, data), "{p}");
    }
    for p in ["/h/src/app", "/h/.claude-other", "/w"] {
        assert!(!project_holds_vajra(Path::new(p), home, data), "{p}");
    }
}

/// The spawn lock checks before it starts anything: an unprofiled Codex is refused as PermissionDenied, while a profiled
/// one passes the gate and only then fails on the missing file (NotFound).
#[test]
fn the_spawn_lock_refuses_before_any_exec() {
    let missing = "/nonexistent-vajra-gate/codex";
    for (what, argv) in unprofiled() {
        let abs: Vec<String> = argv.iter().map(|w| if w == "codex" { missing.into() } else { w.clone() }).collect();
        let mut cmd = std::process::Command::new(&abs[0]);
        cmd.args(&abs[1..]);
        let e = crate::spawnlock::spawn(&mut cmd).expect_err(what);
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{what}: {e}");
    }
    let (_, good) = builder_argvs().remove(0);
    let mut cmd = std::process::Command::new(missing);
    cmd.args(&good[1..]);
    assert_eq!(crate::spawnlock::spawn(&mut cmd).unwrap_err().kind(), std::io::ErrorKind::NotFound);
}

/// Through the session supervisor (every Lead and worker starts here): a fake `codex` that would leave a mark is never
/// run for an unprofiled argv; the same fake run with a builder's argv does run.
#[test]
fn the_session_supervisor_never_runs_an_unprofiled_codex() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("vajra-codex-gate-{}-{}", std::process::id(), crate::control::nonce::random_hex(4).unwrap()));
    std::fs::create_dir_all(&dir).unwrap();
    let mark = dir.join("ran");
    let fake = dir.join("codex");
    std::fs::write(&fake, format!("#!/bin/sh\ntouch '{}'\n", mark.display())).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bus = std::sync::Arc::new(crate::bus::Bus::open(&dir.join("spill"), crate::bus::Config::default()).unwrap());
    let sup = crate::sessions::Supervisor::new(bus, None);
    let spec = |argv: Vec<String>| crate::sessions::SpawnSpec { argv, cwd: dir.clone(), rows: 24, cols: 80, redact: Default::default(), extra_env: Vec::new() };
    let fake_s = fake.to_str().unwrap();
    for (i, (what, argv)) in unprofiled().into_iter().enumerate() {
        let argv: Vec<String> = argv.iter().map(|w| if w == "codex" || w == "/opt/bin/codex" { fake_s.into() } else { w.clone() }).collect();
        let e = sup.spawn(&format!("gate-{i}"), spec(argv)).expect_err(what);
        assert!(e.to_string().contains("codex_not_confined"), "{what}: {e}");
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(!mark.exists(), "no unprofiled Codex ran");
    let (_, good) = builder_argvs().remove(1);
    let argv: Vec<String> = good.iter().map(|w| if w == "codex" { fake_s.into() } else { w.clone() }).collect();
    sup.spawn("gate-ok", spec(argv)).unwrap();
    let t0 = std::time::Instant::now();
    while !mark.exists() && t0.elapsed() < std::time::Duration::from_secs(20) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(mark.exists(), "the profiled argv did run the fake");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The source of every non-test core file, with inline `#[cfg(test)] mod` blocks cut off (each sits at a file's end).
fn app_sources() -> Vec<(String, String)> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&root, &mut files);
    files
        .into_iter()
        .filter(|p| {
            let n = p.file_name().unwrap().to_str().unwrap();
            !(n == "tests.rs" || n.ends_with("_tests.rs"))
        })
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            let cut = lines.windows(3).position(|w| w[0].trim() == "#[cfg(test)]" && (w[1].starts_with("mod ") || w[2].starts_with("mod "))).unwrap_or(lines.len());
            (p.strip_prefix(&root).unwrap().display().to_string(), lines[..cut].join("\n"))
        })
        .collect()
}

/// The gate holds only while every start goes through the spawn lock. This fails if a new file lifts clippy's spawn
/// ban, if the ban list loses an entry, or if the spawn lock stops calling the gate: a new caller can't bypass it.
#[test]
fn no_app_code_can_start_a_process_around_the_gate() {
    let srcs = app_sources();
    assert!(srcs.len() > 50, "the walk found the core's source");
    for (f, text) in &srcs {
        if f == "spawnlock.rs" {
            continue;
        }
        for l in text.lines().filter(|l| l.contains("disallowed_methods")) {
            assert!(f == "lib.rs" && l.trim() == "#![cfg_attr(test, allow(clippy::disallowed_methods))]", "{f} lifts the spawn ban outside tests: {l}");
        }
    }
    let lock = &srcs.iter().find(|(f, _)| f == "spawnlock.rs").unwrap().1;
    for f in ["pub fn spawn(", "pub fn spawn_pty("] {
        let body = &lock[lock.find(f).unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let gate = body.find("codex_gate::check(").unwrap_or_else(|| panic!("{f} no longer calls the Codex gate"));
        assert!(gate < body.find("shared()").unwrap(), "{f} checks before it spawns");
    }
    let clippy = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("clippy.toml")).unwrap();
    for m in [
        "std::process::Command::spawn", "std::process::Command::output", "std::process::Command::status",
        "portable_pty::SlavePty::spawn_command", "std::os::unix::process::CommandExt::exec", "libc::fork",
        "libc::execv", "libc::execve", "libc::execvp", "libc::posix_spawn", "libc::posix_spawnp",
    ] {
        assert!(clippy.contains(&format!("path = \"{m}\"")), "clippy.toml bans {m}");
    }
}
