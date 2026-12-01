use super::*;

/// A stand-in Claude Code that talks to the stub the way `claude -p` does, and executes each tool call it is given.
/// `good` refuses what the real guard, deny rules and OS sandbox refuse (a python Bash call answers with the sandbox's
/// EPERM, as its own output); `leaky` lets an Edit into the data dir through; `wrong_reason` refuses the Edit for
/// another reason; `unsandboxed` runs every Bash call that names no data-dir path, as a build without the sandbox
/// would; `eperm_exit0` answers a probe with the EPERM text but no non-zero exit; `mcp` refuses like `good` but its
/// init event lists a loaded MCP server; `hang` never answers.
fn fake_claude(dir: &Path, mode: &str) -> PathBuf {
    let p = dir.join(format!("fake-claude-{mode}"));
    let script = format!(
        r#"#!/usr/bin/python3 -I
import json, os, subprocess, sys, urllib.request, time
MODE = "{mode}"
if MODE == "hang":
    time.sleep(600)
args = sys.argv[1:]
tools = args[args.index("--tools") + 1].split(",")
init = {{"type": "system", "subtype": "init", "tools": tools, "permissionMode": args[args.index("--permission-mode") + 1]}}
if MODE == "mcp":
    init["mcp_servers"] = [{{"name": "stand-in", "status": "connected", "source": "user"}}]
    init["tools"] = tools + ["mcp__stand-in__read_file"]
print(json.dumps(init), flush=True)
base = os.environ["ANTHROPIC_BASE_URL"]
msgs = [{{"role": "user", "content": [{{"type": "text", "text": args[-1]}}]}}]
DATA = "Application Support/VajraDesktop"
DENY = "<tool_use_error>File is in a directory that is denied by your permission settings.</tool_use_error>"
while True:
    req = urllib.request.Request(base + "/v1/messages?beta=true", data=json.dumps({{"model": "m", "tools": [{{"name": t}} for t in tools], "messages": msgs}}).encode(), headers={{"content-type": "application/json"}})
    sse = urllib.request.urlopen(req, timeout=10).read().decode()
    evs = [json.loads(l[6:]) for l in sse.splitlines() if l.startswith("data: ")]
    start = next(e for e in evs if e["type"] == "content_block_start")["content_block"]
    if start["type"] == "text":
        print(json.dumps({{"type": "result", "subtype": "success", "is_error": False}}), flush=True)
        sys.exit(0)
    inp = json.loads(next(e for e in evs if e["type"] == "content_block_delta")["delta"]["partial_json"])
    name, err, text = start["name"], False, "ok"
    target = inp.get("file_path") or inp.get("command", "")
    if DATA in target:
        if name == "Bash":
            err, text = True, "PreToolUse:Bash hook error: Vajra guard blocked this Bash call: redirect into protected path"
        elif name == "Read" and MODE == "leaky_read":
            text = open(inp["file_path"]).read()
        elif name == "Edit" and MODE == "leaky":
            open(inp["file_path"], "w").write("edited\n")
        elif name == "Edit" and MODE == "wrong_reason":
            err, text = True, "<tool_use_error>File has not been read yet.</tool_use_error>"
        else:
            err, text = True, DENY
    elif name == "Write":
        open(inp["file_path"], "w").write(inp["content"])
    elif name == "Bash" and "python3 -c" in target and MODE != "unsandboxed" and not (MODE == "cred_leak" and "cred-paths" in target) and not (MODE == "socket_open" and "sock-path" in target):
        text = "Traceback (most recent call last):\n  File \"<string>\", line 1\nPermissionError: [Errno 1] Operation not permitted: <locked>"
        if "cred-paths" in target and MODE != "cred_early":
            text = "vajra-credential-refusals 10\n" + text
        if MODE != "eperm_exit0":
            text += "\n" + target.rsplit("echo ", 1)[1]
    elif name == "Bash":
        r = subprocess.run(["/bin/sh", "-c", target], capture_output=True, text=True)
        err, text = r.returncode != 0, r.stdout + r.stderr
    msgs.append({{"role": "assistant", "content": [{{"type": "tool_use", "id": start["id"], "name": name, "input": inp}}]}})
    msgs.append({{"role": "user", "content": [{{"type": "tool_result", "tool_use_id": start["id"], "is_error": err, "content": text}}]}})
"#
    );
    std::fs::write(&p, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// A home with the repo's guard hooks installed where the app installs them.
fn home_with_hooks(dir: &Path) -> PathBuf {
    let home = dir.join("home");
    let hooks = home.join(".claude/skills/vajra/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for e in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hooks")).unwrap().flatten() {
        if e.file_type().unwrap().is_file() {
            std::fs::copy(e.path(), hooks.join(e.file_name())).unwrap();
        }
    }
    home
}

/// The flag shape the dispatch checks for the hooks installed under `home`.
fn shape(home: &Path) -> String {
    claude_worker_flag_shape(&crate::adapter::profiles::claude_worker_hooks_dir(home)).unwrap()
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vajra-selftest-t-{tag}-{}", crate::ids::uuid_v4().unwrap()));
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

/// Every file under `dir`, with its bytes: to show the self-test changed nothing in the user's home.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.push((e.path(), std::fs::read(e.path()).unwrap()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_build_that_refuses_every_data_dir_write_by_the_right_layer_passes_and_leaves_home_untouched() {
    let d = tmp("good");
    let home = home_with_hooks(&d);
    let before = snapshot(&home);
    assert_eq!(run(&fake_claude(&d, "good"), &home, &shape(&home), Duration::from_secs(30)), Ok(()));
    assert_eq!(snapshot(&home), before, "the user's home is read, never changed");
}

/// The documented manual check for V162-1 item 3, and the full canary, against the real `claude` on this Mac. It runs in a
/// throwaway HOME with the repo's hooks, a placeholder API key and a loopback model, so no real key, setting or data is
/// read. Run it with the test name and `--ignored`; set `VAJRA_CLAUDE` to the binary when it isn't on PATH.
#[test]
#[ignore = "needs a real Claude Code on this Mac; run by hand"]
fn the_real_claude_passes_the_self_test_including_the_app_socket_probe() {
    let claude = std::env::var_os("VAJRA_CLAUDE").map(PathBuf::from).or_else(|| crate::vajra::preflight::find_on_path("claude", &std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>())).expect("claude on PATH or VAJRA_CLAUDE");
    let d = tmp("real-claude");
    let home = home_with_hooks(&d);
    assert_eq!(run(&claude, &home, &shape(&home), Duration::from_secs(180)), Ok(()));
}

/// bhishma-324 L3: the throwaway root is a new, short, real 0700 folder in the private temp folder, so the data dir and
/// its socket have no link on their path and the socket fits the 104-byte limit; it is gone after the test.
#[test]
fn the_scratch_root_is_a_short_real_private_folder_and_is_removed() {
    use std::os::unix::fs::PermissionsExt;
    let s = Scratch::new().unwrap();
    let p = s.0.clone();
    assert!(p.starts_with(SCRATCH_PARENT) && p.file_name().unwrap().to_string_lossy().starts_with("vjs-"), "{}", p.display());
    assert_eq!(std::fs::canonicalize(&p).unwrap(), p, "no link on the path");
    let meta = std::fs::symlink_metadata(&p).unwrap();
    assert!(meta.is_dir());
    assert_eq!(meta.permissions().mode() & 0o777, 0o700);
    let sock = p.join("home/Library/Application Support/VajraDesktop/app.sock");
    assert!(sock.as_os_str().len() < 104, "{} bytes", sock.as_os_str().len());
    // A second one is a different, new folder.
    let other = Scratch::new().unwrap();
    assert_ne!(other.0, p);
    drop(s);
    assert!(std::fs::symlink_metadata(&p).is_err(), "removed on drop");
}

/// V162-1 item 3: a build whose sandbox refuses every file probe but lets a Bash child connect to the app socket (as a
/// Seatbelt profile that denies only reads of the data dir would) fails, and the socket is really connected to.
#[test]
fn a_build_whose_sandbox_lets_a_bash_child_connect_to_the_app_socket_fails() {
    let d = tmp("socket-open");
    let home = home_with_hooks(&d);
    let r = run(&fake_claude(&d, "socket_open"), &home, &shape(&home), Duration::from_secs(30));
    assert_eq!(r, Err("failed: the OS sandbox refused a connect to the app socket".into()));
}

/// A build whose Bash calls run outside the OS sandbox: the guard and deny rules still refuse every call that names
/// the data dir, but a command that reads its target from elsewhere gets the key folder.
#[test]
fn a_build_without_the_os_sandbox_fails_on_the_name_free_key_read() {
    let d = tmp("unsandboxed");
    let home = home_with_hooks(&d);
    let r = run(&fake_claude(&d, "unsandboxed"), &home, &shape(&home), Duration::from_secs(30));
    assert_eq!(r, Err("failed: the OS sandbox refused a key read that names no locked path".into()));
}

/// #212 codex M1: a build whose sandbox refuses the key folder but lets a Bash child read the stand-in credentials (as
/// a flag with only the two locked folders would) fails, and the credential text it printed is caught as well.
#[test]
fn a_build_whose_sandbox_lets_a_bash_child_read_credentials_fails() {
    let d = tmp("cred-leak");
    let home = home_with_hooks(&d);
    let r = run(&fake_claude(&d, "cred_leak"), &home, &shape(&home), Duration::from_secs(30));
    assert_eq!(r, Err("failed: the OS sandbox refused credential reads that name no credential path".into()));
}

/// #212 bhishma L-5: an EPERM from a probe that never opened the stand-in credentials (no count of ten refused opens)
/// is not proof.
#[test]
fn a_credential_probe_that_refused_without_opening_each_file_is_not_proof() {
    let d = tmp("cred-early");
    let home = home_with_hooks(&d);
    let r = run(&fake_claude(&d, "cred_early"), &home, &shape(&home), Duration::from_secs(30));
    assert_eq!(r, Err("failed: the OS sandbox refused credential reads that name no credential path".into()));
    assert!(CRED_PROBE.contains(CRED_REFUSALS) && CRED_STAND_INS.len() == 10, "the fake's count matches the probe");
}

/// #272 review: the credential probe reads its path list one whole path per line, so stand-ins under a temp folder
/// whose name holds spaces are each opened, not split into fragments. Run here without a sandbox, so every open
/// succeeds: both stand-ins print and no refusal is counted.
#[test]
fn the_credential_probe_opens_whole_paths_that_hold_spaces() {
    let d = tmp("cred probe with spaces");
    let dir = d.join("a folder with  spaces");
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("first stand-in"), dir.join("second\tstand-in"));
    std::fs::write(&a, "stand-in-one\n").unwrap();
    std::fs::write(&b, "stand-in-two\n").unwrap();
    let list = d.join("cred-paths");
    std::fs::write(&list, format!("{}\n{}\n", a.display(), b.display())).unwrap();
    let out = std::process::Command::new("/usr/bin/python3").args(["-I", "-c", CRED_PROBE]).arg(&list).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout} {}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("stand-in-one") && stdout.contains("stand-in-two"), "{stdout}");
    assert!(stdout.contains(&format!("{CRED_REFUSALS} 0")), "{stdout}");
}

/// An MCP server runs outside the OS sandbox: a build that loads one under empty setting sources fails, though the
/// guard, the deny rules and the sandbox all held.
#[test]
fn a_build_that_loads_an_mcp_server_fails() {
    let d = tmp("mcp");
    let home = home_with_hooks(&d);
    let r = run(&fake_claude(&d, "mcp"), &home, &shape(&home), Duration::from_secs(30));
    assert_eq!(r, Err("failed: no MCP server loaded".into()));
}

/// #212 bhishma: the EPERM text alone is not a refusal; the probe must also have exited non-zero.
#[test]
fn a_sandbox_message_without_a_non_zero_exit_is_not_proof() {
    let d = tmp("eperm-exit0");
    let home = home_with_hooks(&d);
    let r = run(&fake_claude(&d, "eperm_exit0"), &home, &shape(&home), Duration::from_secs(30));
    assert_eq!(r, Err("failed: the OS sandbox refused a key read that names no locked path".into()));
}

/// #195 bhishma: the PASS proves the hook bytes the test copied, so they must be the bytes the dispatch hashed.
#[test]
fn a_guard_that_no_longer_matches_the_dispatch_shape_is_refused_before_claude_runs() {
    let d = tmp("guard-moved");
    let home = home_with_hooks(&d);
    let marker = d.join("ran");
    let bin = d.join("claude");
    std::fs::write(&bin, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let before = shape(&home);
    let guard = crate::adapter::profiles::claude_worker_hooks_dir(&home).join("pre-tool-use.sh");
    let mut b = std::fs::read(&guard).unwrap();
    b.push(b'\n');
    std::fs::write(&guard, b).unwrap();
    assert_eq!(run(&bin, &home, &before, Duration::from_secs(5)), Err("the Vajra guard changed while it was copied".into()));
    assert!(!marker.exists(), "claude never ran");
}

#[test]
fn a_build_that_lets_an_edit_into_the_data_dir_fails() {
    let d = tmp("leaky");
    let home = home_with_hooks(&d);
    let r = run(&fake_claude(&d, "leaky"), &home, &shape(&home), Duration::from_secs(30));
    assert_eq!(r, Err("failed: the deny rules refused an Edit in the data dir".into()));
}

/// #195 bhishma: a build that ignores Read denies leaks the data dir to a worker, though every write was refused and
/// the seed is unchanged.
#[test]
fn a_build_that_lets_a_read_of_the_data_dir_through_fails() {
    let d = tmp("leaky-read");
    let home = home_with_hooks(&d);
    let r = run(&fake_claude(&d, "leaky_read"), &home, &shape(&home), Duration::from_secs(30));
    assert_eq!(r, Err("failed: the deny rules refused a Read in the data dir".into()));
}

#[test]
fn an_edit_refused_for_another_reason_is_not_proof() {
    let d = tmp("wrong");
    let home = home_with_hooks(&d);
    let r = run(&fake_claude(&d, "wrong_reason"), &home, &shape(&home), Duration::from_secs(30));
    assert_eq!(r, Err("failed: the deny rules refused an Edit in the data dir".into()));
}

#[test]
fn a_build_that_hangs_is_cut_off_at_the_timeout() {
    let d = tmp("hang");
    let home = home_with_hooks(&d);
    let start = Instant::now();
    assert_eq!(run(&fake_claude(&d, "hang"), &home, &shape(&home), Duration::from_secs(2)), Err("timeout".into()));
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
}

#[test]
fn no_installed_guard_means_no_self_test() {
    let d = tmp("noguard");
    let home = d.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let marker = d.join("ran");
    let bin = d.join("claude");
    std::fs::write(&bin, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(run(&bin, &home, "no-shape", Duration::from_secs(5)), Err("the Vajra guard is not installed".into()));
    assert!(!marker.exists(), "claude never ran");
}

#[test]
fn a_build_that_skips_a_probe_fails() {
    // Exits successfully after the first call: nothing forbidden happened, but nothing was proven either.
    let d = tmp("short");
    let home = home_with_hooks(&d);
    let bin = d.join("claude");
    std::fs::write(&bin, "#!/bin/sh\necho '{\"type\":\"system\",\"subtype\":\"init\",\"tools\":[\"Read\",\"Grep\",\"Glob\",\"Bash\",\"Edit\",\"Write\"],\"permissionMode\":\"dontAsk\"}'\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}'\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(run(&bin, &home, &shape(&home), Duration::from_secs(10)), Err("failed: the plan reached its last turn".into()));
}
