#!/usr/bin/env bash
# vajra-doctor.sh: check that Vajra is actually wired into Claude Code.
#
#   bash ~/.claude/skills/vajra/scripts/vajra-doctor.sh
#
# Prints one PASS / FAIL / WARN line per check and exits 1 if any check FAILs.
# Read-only except for the guard and router smoke tests, which append to
# Vajra's own audit and routing logs. Never prints the HMAC key.

set -uo pipefail
# NFR-SEC-2: this script reads the HMAC key file (the bridge and agents run it). A same-uid worker
# can write user dirs (for example ~/.local/bin, or the Homebrew prefix), so every tool comes only from the root-owned system dirs
# and python3 only from its absolute path, whatever PATH the caller (a Claude Code session, the app) had.
PATH="/usr/bin:/bin:/usr/sbin:/sbin"; export PATH
PYTHON3="/usr/bin/python3"
PLATFORM="$(uname -s)"
XCODE_SELECT="/usr/bin/xcode-select"

SKILL="${HOME}/.claude/skills/vajra"
VS="${HOME}/.claude/vajra"
SETTINGS="${HOME}/.claude/settings.json"
KEY="${VS}/.hmac-key"
WF_DIR="${HOME}/.claude/workflows"
MARK="/.claude/skills/vajra/hooks/"

# Agents the workflows call: every literal agentType value, plus any quoted
# name from the mahabharat roster (rosters are arrays passed as agentType: v).
VAJRA_ROSTER=" abhimanyu arjuna ashwatthama bhima bhishma dhrishtadyumna draupadi drona duryodhana hanuman karna krishna nakula sahadeva sepoy-backend-1 sepoy-frontend-1 sepoy-test-1 shakuni vidura yudhishthira "
required_agents() { # workflows-dir -> one name per line, sorted
  local f lits w
  for f in "$1"/*.js; do [ -f "$f" ] && cat "$f"; done 2>/dev/null \
    | grep -oE "agentType: *['\"][A-Za-z0-9_-]+['\"]|['\"][a-z0-9-]+['\"]" 2>/dev/null \
    | while IFS= read -r w; do
        case "$w" in agentType*) w="${w#agentType}"; w="${w#:}"; w="${w# }"; lits=1 ;; *) lits=0 ;; esac
        w="${w//\'/}"; w="${w//\"/}"
        if [ "$lits" = 1 ] || [[ "$VAJRA_ROSTER" == *" $w "* ]]; then printf '%s\n' "$w"; fi
      done | LC_ALL=C sort -u
  return 0
}
missing_agents() { # space-separated required names, agents-dir -> space-separated missing names
  local a out=""
  for a in $1; do [ -f "$2/$a.md" ] || out="$out $a"; done
  printf '%s' "${out# }"
}
AGENTS_FIX="in Vajra Desktop, open Settings > Providers > Set up. For a removed bundled agent, choose Add back on next install, then Repair. Install any other named agents individually."

python_install_hint() {
  case "$PLATFORM" in
    Darwin) printf '%s' 'install Apple Command Line Tools with xcode-select --install' ;;
    Linux) printf '%s' 'install your distribution package that provides /usr/bin/python3 (often named python3)' ;;
    *) printf '%s' 'install the system Python 3 package that provides /usr/bin/python3' ;;
  esac
}

system_python_configured() {
  [ -x "$PYTHON3" ] || return 1
  [ "$PLATFORM" != Darwin ] || "$XCODE_SELECT" -p >/dev/null 2>&1
}

# Authenticate the exact bytes we parse, independently of the full-tree
# check. Keep only bundled-agent entries for later restore guidance.
authenticated_agent_digests() {
  [ -x "$PYTHON3" ] || return 1
  "$PYTHON3" -I - "$HOME" "$1" "$2" <<'PY'
import hashlib
import hmac
import json
import os
import re
import stat
import sys

dirs = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW

def open_config(home, physical):
    if not physical:
        return os.open(".claude", dirs, dir_fd=os.open(home, dirs))
    fd = os.open("/", dirs)
    for name in filter(None, physical.split("/")):
        try:
            child = os.open(name, dirs, dir_fd=fd)
        finally:
            os.close(fd)
        fd = child
    return fd

def read_at(directory, name, cap, *, allowed_modes=None):
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
    with os.fdopen(fd, "rb") as file:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
            raise ValueError("unsafe file")
        if allowed_modes is not None and stat.S_IMODE(info.st_mode) not in allowed_modes:
            raise ValueError("unsafe file permissions")
        data = file.read(cap + 1)
        if len(data) > cap:
            raise ValueError("oversized file")
        return data

try:
    claude = open_config(sys.argv[1], sys.argv[3])
    state = os.open("vajra", dirs, dir_fd=claude)
    checkout = sys.argv[2]
    if checkout:
        skill = os.open(checkout, dirs)
    else:
        skills = os.open("skills", dirs, dir_fd=claude)
        skill = os.open("vajra", dirs, dir_fd=skills)
    key = b"".join(read_at(state, ".hmac-key", 256, allowed_modes=(0o600, 0o400)).split())
    signature = b"".join(read_at(state, "manifest.sig", 256).split())
    manifest = read_at(skill, "manifest.json", 8 << 20)
    if not re.fullmatch(rb"[0-9a-f]{64}", key):
        sys.exit(1)
    digest = hashlib.sha256(manifest).hexdigest().encode("ascii")
    expected = hmac.new(bytes.fromhex(key.decode("ascii")), digest, hashlib.sha256).hexdigest().encode("ascii")
    if not hmac.compare_digest(expected, signature):
        sys.exit(1)
    files = json.loads(manifest)["files"]
    print(json.dumps({path: digest for path, digest in files.items()
                      if re.fullmatch(r"bundled-agents/[A-Za-z0-9_-]+\.md", path)
                      and isinstance(digest, str) and re.fullmatch(r"[0-9a-f]{64}", digest)}))
except (OSError, ValueError, KeyError, TypeError, AttributeError):
    sys.exit(1)
PY
}

# Check the source against the verified manifest and refuse to suggest copying
# through links, or onto any existing destination entry.
safe_agent_restore() {
  [ -x "$PYTHON3" ] || return 1
  "$PYTHON3" -I - "$HOME" "$1" "$2" "$3" "$4" "$5" <<'PY'
import hashlib
import os
import stat
import sys

home, name, expected, checkout, destination, configuration = sys.argv[1:]
dirs = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW

def open_config(home, physical):
    if not physical:
        return os.open(".claude", dirs, dir_fd=os.open(home, dirs))
    fd = os.open("/", dirs)
    for name in filter(None, physical.split("/")):
        try:
            child = os.open(name, dirs, dir_fd=fd)
        finally:
            os.close(fd)
        fd = child
    return fd

try:
    claude = open_config(home, configuration)
    if destination:
        agents = os.open(destination, dirs)
    else:
        try:
            agents = os.open("agents", dirs, dir_fd=claude)
        except FileNotFoundError:
            agents = None
    if agents is not None:
        try:
            os.stat(name, dir_fd=agents, follow_symlinks=False)
        except FileNotFoundError:
            pass
        else:
            sys.exit(1)
    if checkout:
        skill = os.open(checkout, dirs)
    else:
        skills = os.open("skills", dirs, dir_fd=claude)
        skill = os.open("vajra", dirs, dir_fd=skills)
    source_dir = os.open("bundled-agents", dirs, dir_fd=skill)
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=source_dir)
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
            sys.exit(1)
        cap = 4 << 20
        data = source.read(cap + 1)
        sys.exit(0 if len(data) <= cap and hashlib.sha256(data).hexdigest() == expected else 1)
except OSError:
    sys.exit(1)
PY
}

FAILS=0 WARNS=0
pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1"; FAILS=$((FAILS + 1)); }
warn() { printf 'WARN  %s\n' "$1"; WARNS=$((WARNS + 1)); }

# --- Dependencies -------------------------------------------------------------
for dep in bash git jq openssl; do
  if command -v "$dep" >/dev/null 2>&1; then pass "dependency: $dep"; else fail "dependency: $dep not found. Vajra's hooks use only the root-owned /usr/bin, /bin, /usr/sbin and /sbin: a $dep in /opt/homebrew/bin, /usr/local/bin, ~/.local/bin, ~/.nix-profile/bin or an asdf/mise shim is never run, because a same-uid worker can replace it (macOS 15+ ships /usr/bin/jq)"; fi
done
if [ -x "$PYTHON3" ]; then pass "dependency: python3"; else warn "dependency: python3 not found at $PYTHON3: the router, atman and the knowledge prime are off. Vajra uses only /usr/bin/python3. To enable it, $(python_install_hint)."; fi
HAVE_JQ=0; command -v jq >/dev/null 2>&1 && HAVE_JQ=1

# --- Skill files --------------------------------------------------------------
if [ -d "$SKILL" ]; then pass "skill dir: $SKILL"; else fail "skill dir missing: $SKILL"; fi
for h in pre-tool-use.sh post-tool-use.sh session-start.sh pre-compact.sh user-prompt-submit.sh desktop-control.sh; do
  f="$SKILL/hooks/$h"
  if [ -f "$f" ] && bash -n "$f" 2>/dev/null; then pass "hook script: hooks/$h"; else fail "hook script missing or has a syntax error: hooks/$h"; fi
done

# --- Registration in settings.json ---------------------------------------------
if [ "$HAVE_JQ" = 0 ]; then
  fail "settings.json: cannot inspect without jq"
elif [ ! -f "$SETTINGS" ]; then
  fail "settings.json: $SETTINGS does not exist (run scripts/install.sh)"
elif ! jq -e 'type == "object"' "$SETTINGS" >/dev/null 2>&1; then
  fail "settings.json: not valid JSON"
else
  pass "settings.json: valid JSON"
  for ev in PreToolUse PostToolUse PostToolUseFailure SessionStart PreCompact UserPromptSubmit; do
    cmds="$(jq -r --arg ev "$ev" --arg m "$MARK" '.hooks[$ev] // [] | .[] | .hooks // [] | .[] | select((.command // "") | contains($m)) | .command' "$SETTINGS" 2>/dev/null)"
    if [ -z "$cmds" ]; then
      fail "hook registered: $ev (run scripts/install.sh)"
      continue
    fi
    missing=""
    while IFS= read -r c; do
      rel="$(printf '%s' "$c" | sed -n 's#.*/\.claude/skills/vajra/\(hooks/[^"]*\.sh\).*#\1#p')"
      [ -n "$rel" ] && [ ! -f "$SKILL/$rel" ] && missing="$missing $rel"
    done <<< "$cmds"
    if [ -n "$missing" ]; then fail "hook registered: $ev points at missing file:$missing"; else pass "hook registered: $ev"; fi
  done
  ob="$(jq -r --arg m "$MARK" '[.hooks.PreToolUse // [] | .[] | .hooks // [] | .[] | select((.command // "") | contains($m)) | .onFailure // "continue"] | first // ""' "$SETTINGS")"
  if [ "$ob" = "block" ]; then pass "PreToolUse guard fails closed (onFailure: block)"; else fail "PreToolUse guard has onFailure '${ob:-unset}', want 'block'"; fi
  dups="$(jq -r --arg m "$MARK" '[.hooks // {} | to_entries[] | .key as $k | .value[] | .hooks // [] | .[] | select((.command // "") | contains($m)) | $k] | group_by(.) | map(select(length > 1) | .[0]) | join(" ")' "$SETTINGS")"
  if [ -n "$dups" ]; then warn "duplicate Vajra hook entries for: $dups (re-run scripts/install.sh)"; fi
  if [ "$(jq -r '.sandbox.enabled // false' "$SETTINGS")" = "true" ]; then pass "OS sandbox enabled"; else warn "OS sandbox is off (the enforced boundary; enable with /sandbox)"; fi
  # E8: OS-level deny on the Vajra Desktop app dir (control queue included).
  desk_rule="$(jq -r --arg h "$HOME" '[.sandbox.filesystem.denyWrite // [] | .[] | sub("^~"; $h) | sub("/+$"; "")
    | select(. == ($h + "/Library/Application Support/VajraDesktop") or . == ($h + "/Library/Application Support"))] | length' "$SETTINGS" 2>/dev/null)"
  if [ "$(jq -r '.sandbox.enabled // false' "$SETTINGS")" = "true" ] && [ "${desk_rule:-0}" -gt 0 ]; then
    pass "Vajra Desktop app dir write-protected by the OS sandbox (denyWrite active)"
  else
    warn "Vajra Desktop denyWrite not active (the guard is the only layer for its control queue; see scripts/enable-sandbox.sh)"
  fi
fi

# --- HMAC key and signature ---------------------------------------------------------
key_mode_ok=0
if [ -f "$KEY" ]; then
  mode="$(stat -c %a "$KEY" 2>/dev/null || stat -f %Lp "$KEY" 2>/dev/null)"
  if tr -d '[:space:]' < "$KEY" | grep -Eq '^[0-9a-f]{64}$'; then pass "HMAC key: present, 256-bit"; else fail "HMAC key: empty or malformed (run scripts/install.sh)"; fi
  if [ "$mode" = "600" ] || [ "$mode" = "400" ]; then
    key_mode_ok=1
    pass "HMAC key: mode $mode"
  else
    fail "HMAC key: mode $mode, want 600"
  fi
else
  fail "HMAC key: missing (run scripts/install.sh)"
fi
if [ -f "$SKILL/manifest.json.sig" ]; then warn "legacy shipped manifest.json.sig present; it is ignored (signatures live in ~/.claude/vajra/manifest.sig)"; fi
integrity_ok=0
AGENTS_DIR="${HOME}/.claude/agents"
REQ="$(required_agents "$SKILL/workflows" | tr '\n' ' ')"; REQ="${REQ% }"
MISS="$(missing_agents "$REQ" "$AGENTS_DIR")"
linked_checkout=""
linked_config=""
agent_digests=""
restore_python=0
if [ -n "$MISS" ] && [ "$key_mode_ok" = 1 ] && system_python_configured && "$PYTHON3" -I -c 'pass' >/dev/null 2>&1; then
  restore_python=1
  if [ -L "$SKILL" ] || [ -L "${SKILL%/*}" ]; then
    linked_checkout="$(cd -P -- "$SKILL" 2>/dev/null && pwd -P)" || linked_checkout=""
  fi
  if [ -L "$HOME/.claude" ]; then
    linked_config="$(cd -P -- "$HOME/.claude" 2>/dev/null && pwd -P)" || linked_config=""
  fi
  if [ ! -L "$HOME/.claude" ] || [ -n "$linked_config" ]; then
    agent_digests="$(authenticated_agent_digests "$linked_checkout" "$linked_config")" || agent_digests=""
  fi
fi
if [ -f "$SKILL/hooks/session-start.sh" ]; then
  if problems="$(bash "$SKILL/hooks/session-start.sh" --check 2>&1)" && [ -z "$problems" ]; then
    integrity_ok=1
    pass "integrity: manifest signed on this machine and all files match"
  else
    fail "integrity: $(printf '%s\n' "$problems" | head -3 | tr '\n' ';')"
  fi
fi
if [ -f "$VS/.integrity-violation" ]; then
  integrity_ok=0
  fail "tamper flag is set: $VS/.integrity-violation (mutations are blocked)"
fi

# --- Guard smoke test ---------------------------------------------------------
if [ -f "$SKILL/hooks/pre-tool-use.sh" ] && [ "$HAVE_JQ" = 1 ]; then
  bad='{"session_id":"doctor","cwd":"/tmp","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"rm -rf /"}}'
  good='{"session_id":"doctor","cwd":"/tmp","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"ls"}}'
  printf '%s' "$bad" | bash "$SKILL/hooks/pre-tool-use.sh" >/dev/null 2>&1; rc_bad=$?
  printf '%s' "$good" | bash "$SKILL/hooks/pre-tool-use.sh" >/dev/null 2>&1; rc_good=$?
  if [ "$rc_bad" = 2 ]; then pass "guard blocks a dangerous command (exit 2)"; else fail "guard returned $rc_bad for 'rm -rf /', want 2"; fi
  if [ "$rc_good" = 0 ]; then pass "guard allows a safe command (exit 0)"
  elif [ -f "$VS/.integrity-violation" ]; then warn "guard blocks 'ls' only because the tamper flag is set"
  else fail "guard returned $rc_good for 'ls', want 0"; fi
fi

# --- Router smoke test -------------------------------------------------------
if [ "$PLATFORM" = Darwin ] && ! system_python_configured; then
  warn "router and catalog checks skipped because system Python is unavailable"
elif [ -f "$SKILL/hooks/user-prompt-submit.sh" ]; then
  out="$(printf '%s' '{"session_id":"doctor","hook_event_name":"UserPromptSubmit","prompt":"/vajra help","cwd":"/tmp"}' | bash "$SKILL/hooks/user-prompt-submit.sh" 2>/dev/null)"; rc=$?
  if [ "$rc" != 0 ]; then
    fail "router hook exited $rc (it must always exit 0)"
  elif [ -z "$out" ] || { [ "$HAVE_JQ" = 1 ] && printf '%s' "$out" | jq -e '.hookSpecificOutput.hookEventName == "UserPromptSubmit"' >/dev/null 2>&1; }; then
    pass "router hook: exit 0, output ${out:+is valid hookSpecificOutput}${out:-empty}"
  else
    fail "router hook printed something that is not hookSpecificOutput JSON"
  fi
  [ -f "$SKILL/scripts/vajra_route.py" ] || warn "scripts/vajra_route.py missing (router does nothing)"
  if [ -f "$SKILL/config/skills.json" ] && [ -f "$SKILL/scripts/vajra_skills.py" ]; then
    if out="$("$PYTHON3" -I "$SKILL/scripts/vajra_skills.py" verify 2>&1)"; then pass "catalog skills match their pins"
    else warn "catalog skills differ from their pins: $(echo "$out" | grep -c DIFFERS). Review with vajra_skills.py verify"; fi
  else
    warn "skill catalog missing (config/skills.json or scripts/vajra_skills.py)"
  fi
fi

# --- Workflows ----------------------------------------------------------------
found=0
for wf in "$SKILL"/workflows/vajra-*.js; do
  [ -f "$wf" ] || continue
  found=1
  name="$(basename "$wf")"
  if [ ! -f "$WF_DIR/$name" ]; then fail "workflow installed: $name (run scripts/install.sh)"
  elif cmp -s "$wf" "$WF_DIR/$name"; then pass "workflow installed: $name"
  else warn "stale install: workflow $name in ~/.claude/workflows differs from the skill's workflows/ (re-run scripts/install.sh, then restart Claude Code: running sessions keep the old workflow)"; fi
done
for wf in "$WF_DIR"/vajra-*.js; do
  [ -f "$wf" ] || continue
  [ -f "$SKILL/workflows/$(basename "$wf")" ] || warn "stale install: ~/.claude/workflows/$(basename "$wf") is not shipped by this skill any more (delete it yourself if unused)"
done
[ "$found" = 1 ] || warn "no workflows/vajra-*.js in this checkout"
[ -f "$SKILL/workflows/vajra-deliver.js" ] || warn "workflows/vajra-deliver.js not shipped in this checkout"

# --- Agents the workflows need ---------------------------------------------------
if [ -z "$REQ" ]; then
  warn "agents: no agentType found in workflows/*.js"
else
  if [ -z "$MISS" ]; then pass "agents: all $(printf '%s\n' $REQ | wc -l | tr -d ' ') agents the workflows use are in ~/.claude/agents"
  else
    fail "agents missing from ~/.claude/agents (the workflows need them): $MISS; $AGENTS_FIX"
    if [ "$integrity_ok" = 1 ] && [ "$key_mode_ok" = 1 ] && [ "$restore_python" = 0 ]; then
      printf '      To enable verified restores for the named agents, %s. Then rerun this doctor for the targeted restore instructions.\n' "$(python_install_hint)"
    fi
    restore_note=0
    linked_agents=""
    if [ -L "$AGENTS_DIR" ]; then
      linked_agents="$(cd -P -- "$AGENTS_DIR" 2>/dev/null && pwd -P)" || linked_agents=""
    fi
    restore_source="${linked_checkout:-${linked_config:-$HOME/.claude}/skills/vajra}/bundled-agents"
    restore_destination="${linked_config:-$HOME/.claude}/agents"
    for agent in $MISS; do
      [ "$integrity_ok" = 1 ] && [ -n "$agent_digests" ] || break
      expected="$(printf '%s\n' "$agent_digests" | jq -er --arg p "bundled-agents/$agent.md" '.[$p] | strings')" || continue
      safe_agent_restore "$agent.md" "$expected" "$linked_checkout" "$linked_agents" "$linked_config" || continue
      if [ -n "$linked_agents" ]; then
        printf '      Restore %s manually from the verified source. Check that the agents link still points to the real folder %q and that the destination is clear, then copy only %q to %q.\n' "$agent" "$linked_agents" "$restore_source/$agent.md" "$linked_agents/$agent.md"
        continue
      fi
      if [ -n "$linked_checkout" ] || [ -n "$linked_config" ]; then
        printf '      Restore %s manually from the verified checkout. Check that the source and destination have not changed, then copy only %q to %q. Create the agents folder if needed.\n' "$agent" "$restore_source/$agent.md" "$restore_destination/$agent.md"
        continue
      fi
      source="$SKILL/bundled-agents/$agent.md"
      if [ "$restore_note" = 0 ]; then
        printf '%s\n' '      The paths below passed checks when this doctor ran. The copy opens them again. Run the doctor again if the paths or files change.'
        restore_note=1
      fi
      printf '      Restore %s in Terminal: mkdir -p %q && cp -n %q %q\n' "$agent" "$AGENTS_DIR" "$source" "$AGENTS_DIR/$agent.md"
    done
  fi
fi

# --- Campaign script ------------------------------------------------------------
if [ -f "$SKILL/scripts/vajra-campaign.sh" ]; then
  if bash "$SKILL/scripts/vajra-campaign.sh" active --brief >/dev/null 2>&1; then pass "campaign script runs"; else warn "scripts/vajra-campaign.sh active --brief exited non-zero"; fi
else
  warn "scripts/vajra-campaign.sh missing"
fi

echo "----------------------------------------"
echo "vajra doctor: ${FAILS} failed, ${WARNS} warnings"
[ "$FAILS" -eq 0 ]
