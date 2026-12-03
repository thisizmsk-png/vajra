#!/usr/bin/env bash
# install.sh + vajra-doctor.sh in a throwaway HOME:
#   - real 256-bit HMAC key, mode 600
#   - hooks merged into settings.json, user's own hooks and keys kept, backup made
#   - idempotent (second run adds nothing)
#   - --dry-run changes nothing, --no-hooks skips settings, --unregister-hooks removes only Vajra
#   - manifest verified then signed locally; tampering is refused at sign time
#   - workflows copied; doctor passes on a good install and fails on a broken one
#
# Run: bash tests/hooks/run-install.sh

set -uo pipefail
# The installer (like the hooks) uses only the root-owned system dirs, so that is where the tools must be.
for t in jq openssl git; do PATH="/usr/bin:/bin:/usr/sbin:/sbin" command -v "$t" >/dev/null || { echo "SKIP: $t required in the system dirs"; exit 0; }; done

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TEST_HOME="$(mktemp -d "${TMPDIR:-/tmp}/vajra-install-XXXXXX")"
trap 'chmod -R u+w "$TEST_HOME" 2>/dev/null; rm -rf "$TEST_HOME"' EXIT
export HOME="$TEST_HOME"
SKILL="$HOME/.claude/skills/vajra"
VS="$HOME/.claude/vajra"
SETTINGS="$HOME/.claude/settings.json"

PASS=0; FAIL=0
check() { if [ "$2" -eq 0 ]; then PASS=$((PASS + 1)); else FAIL=$((FAIL + 1)); echo "FAIL :: $1"; fi; }

# A minimal copy of the skill (code-bearing dirs only), with a fresh manifest.
mkdir -p "$SKILL"
for d in hooks scripts config workflows atman bundled-agents; do [ -d "$REPO/$d" ] && cp -R "$REPO/$d" "$SKILL/"; done
cp "$REPO/SKILL.md" "$SKILL/"
find "$SKILL" -name '__pycache__' -type d -prune -exec rm -r {} + 2>/dev/null
VAJRA_OPERATOR_SIGN=1 bash "$SKILL/scripts/generate-manifest.sh" >/dev/null 2>&1
[ -f "$SKILL/manifest.json" ]; check "generate-manifest writes manifest.json" $?
[ ! -f "$SKILL/manifest.json.sig" ]; check "generate-manifest ships no manifest.json.sig" $?

# Pre-existing user settings with their own hook and an unrelated key.
mkdir -p "$HOME/.claude"
cat > "$SETTINGS" <<'JSON'
{
  "model": "opus",
  "hooks": {
    "PreToolUse": [ { "matcher": "Bash", "hooks": [ { "type": "command", "command": "/usr/local/bin/my-guard.sh" } ] } ],
    "Stop": [ { "hooks": [ { "type": "command", "command": "say done" } ] } ]
  }
}
JSON
ORIG="$(cat "$SETTINGS")"

# --- dry run changes nothing ---
out="$(bash "$SKILL/scripts/install.sh" --dry-run 2>&1)"; rc=$?
[ "$rc" -eq 0 ]; check "dry-run exits 0" $?
[ "$(cat "$SETTINGS")" = "$ORIG" ]; check "dry-run leaves settings.json untouched" $?
[ ! -e "$VS/.hmac-key" ]; check "dry-run creates no key" $?
printf '%s' "$out" | grep -q "would"; check "dry-run says what it would do" $?

# Desktop Repair keeps intentional removals and warns about other missing agents without offering a bulk restore.
out="$(VAJRA_DESKTOP_OMITTED_AGENTS=arjuna.md bash "$SKILL/scripts/install.sh" --dry-run --no-hooks 2>&1)"; rc=$?
[ "$rc" -eq 0 ]; check "desktop dry-run exits 0" $?
missing="$(printf '%s\n' "$out" | grep 'WARNING: the workflows need agents')"
[[ " $missing " == *" vidura "* && " $missing " != *" arjuna "* ]]; check "desktop guidance skips intentional omissions but names other missing agents" $?
[[ "$out" != *install-skills.sh* && "$out" == *"Install the listed agents individually"* ]]; check "desktop guidance offers individual installs rather than a bulk restore" $?

# --- real install ---
out="$(bash "$SKILL/scripts/install.sh" 2>&1)"; rc=$?
[ "$rc" -eq 0 ]; check "install exits 0" $? || printf '%s\n' "$out"
printf '%s' "$out" | grep -q "WARNING: the workflows need agents that are not in ~/.claude/agents: .*vidura"; check "install warns about missing mahabharat agents" $?
printf '%s' "$out" | grep -q "install-skills.sh"; check "install warning gives the fix (install-skills.sh)" $?
tr -d '[:space:]' < "$VS/.hmac-key" | grep -Eq '^[0-9a-f]{64}$'; check "HMAC key is 64 hex chars" $?
mode="$(stat -c %a "$VS/.hmac-key" 2>/dev/null || stat -f %Lp "$VS/.hmac-key" 2>/dev/null)"
[ "$mode" = 600 ]; check "HMAC key mode 600" $?
ls "$HOME/.claude/"settings.json.vajra-backup-* >/dev/null 2>&1; check "settings.json backed up" $?
[ "$(jq -r .model "$SETTINGS")" = opus ]; check "unrelated settings kept" $?
jq -e '.hooks.PreToolUse[] | .hooks[] | select(.command == "/usr/local/bin/my-guard.sh")' "$SETTINGS" >/dev/null; check "user's own PreToolUse hook kept" $?
jq -e '.hooks.Stop[0].hooks[0].command == "say done"' "$SETTINGS" >/dev/null; check "user's Stop hook kept" $?
for ev in PreToolUse PostToolUse PostToolUseFailure SessionStart PreCompact UserPromptSubmit; do
  n="$(jq --arg ev "$ev" '[.hooks[$ev][]?.hooks[]? | select(.command | contains("/.claude/skills/vajra/hooks/"))] | length' "$SETTINGS")"
  want=1; case "$ev" in PreToolUse|PostToolUse|PostToolUseFailure) want=2 ;; esac  # + desktop-control.sh
  [ "$n" = "$want" ]; check "registered once: $ev" $?
done
for ev in PreToolUse PostToolUse PostToolUseFailure; do
  n="$(jq --arg ev "$ev" '[.hooks[$ev][]?.hooks[]? | select(.command | contains("desktop-control.sh"))] | length' "$SETTINGS")"
  [ "$n" = 1 ]; check "desktop-control.sh registered once: $ev" $?
done
[ -x "$SKILL/hooks/desktop-control.sh" ]; check "desktop-control.sh installed and executable" $?
jq -e '[.hooks.PreToolUse[].hooks[] | select(.command | contains("pre-tool-use.sh"))][0].onFailure == "block"' "$SETTINGS" >/dev/null; check "guard registered with onFailure: block" $?
jq -e '[.hooks.PostToolUse[].hooks[]][0].async == true' "$SETTINGS" >/dev/null; check "PostToolUse registered async" $?
[ -s "$VS/manifest.sig" ]; check "manifest signed locally" $?
for wf in "$SKILL"/workflows/vajra-*.js; do
  [ -f "$wf" ] || continue
  cmp -s "$wf" "$HOME/.claude/workflows/$(basename "$wf")"; check "workflow copied: $(basename "$wf")" $?
done
printf '%s' "$out" | grep -q "RESTART CLAUDE CODE"; check "install tells the user to restart Claude Code" $?
printf '%s' "$out" | grep -q "hooks and saved workflows only at session start"; check "restart message names hooks AND workflows" $?
printf '%s' "$out" | grep -q "Workflows changed in this install:"; check "install lists changed workflows" $?
printf '%s' "$out" | grep -q "^    vajra-deliver.js (new)$"; check "first install lists vajra-deliver.js as new" $?

# The registered guard command really runs and blocks (shell form, $HOME expanded).
GUARD_CMD="$(jq -r '[.hooks.PreToolUse[].hooks[] | select(.command | contains("pre-tool-use.sh"))][0].command' "$SETTINGS")"
printf '%s' '{"tool_name":"Bash","tool_input":{"command":"rm -rf /"},"cwd":"/tmp"}' | bash -c "$GUARD_CMD" >/dev/null 2>&1; rc=$?
[ "$rc" -eq 2 ]; check "registered guard command exits 2 on rm -rf /" $?

# --- idempotent ---
before="$(jq -S . "$SETTINGS")"
out="$(bash "$SKILL/scripts/install.sh" 2>&1)"; rc=$?
[ "$rc" -eq 0 ]; check "second install exits 0" $?
[ "$(jq -S . "$SETTINGS")" = "$before" ]; check "second install changes nothing" $?
printf '%s' "$out" | grep -q "Workflows: none changed in this install"; check "second install reports no workflow changes" $?
printf '%s' "$out" | grep -q "RESTART CLAUDE CODE"; check "second install still prints the restart message" $?
KEY1="$(cat "$VS/.hmac-key")"

# --- stale workflow: doctor warns, reinstall lists it as updated ---
echo "// old copy" >> "$HOME/.claude/workflows/vajra-deliver.js"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
printf '%s' "$out" | grep -q "^WARN  stale install: workflow vajra-deliver.js .*restart Claude Code"; check "doctor warns about a stale installed workflow" $?
echo "// gone" > "$HOME/.claude/workflows/vajra-retired.js"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
printf '%s' "$out" | grep -q "^WARN  stale install: ~/.claude/workflows/vajra-retired.js is not shipped"; check "doctor warns about an installed workflow the skill no longer ships" $?
rm -f "$HOME/.claude/workflows/vajra-retired.js"
out="$(bash "$SKILL/scripts/install.sh" --dry-run 2>&1)"
printf '%s' "$out" | grep -q "would copy vajra-deliver.js .*(updated)"; check "dry-run names the workflow it would update" $?
out="$(bash "$SKILL/scripts/install.sh" 2>&1)"
printf '%s' "$out" | grep -q "^    vajra-deliver.js (updated)$"; check "reinstall lists vajra-deliver.js as updated" $?
n="$(printf '%s' "$out" | grep -c '^    vajra-.*\.js (')"
[ "$n" = 1 ]; check "reinstall lists only the workflow that changed" $?
cmp -s "$SKILL/workflows/vajra-deliver.js" "$HOME/.claude/workflows/vajra-deliver.js"; check "reinstall restores the stale workflow" $?

# --- doctor requires the agents the workflows use ---
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"; rc=$?
[ "$rc" -ne 0 ]; check "doctor fails when the mahabharat agents are missing" $?
printf '%s' "$out" | grep -q "^FAIL  agents missing from ~/.claude/agents.*arjuna.*Add back on next install"; check "doctor names the missing agents and the targeted fix" $?
[[ "$out" != *install-skills.sh* ]]; check "doctor does not suggest restoring every bundled entry" $?
restore="$(printf '%s\n' "$out" | sed -n 's/^      Restore arjuna in Terminal: //p')"

# Simulate an unavailable system Python only in a freshly signed fixture.
cp "$SKILL/manifest.json" "$TEST_HOME/with-python-manifest.json"
cp "$VS/manifest.sig" "$TEST_HOME/with-python.sig"
cp "$SKILL/scripts/vajra-doctor.sh" "$TEST_HOME/with-python-doctor.sh"
cat > "$TEST_HOME/python-launcher" <<'SH'
#!/bin/sh
touch "$HOME/doctor-python-launched"
exit 1
SH
printf '#!/bin/sh\nexit 1\n' > "$TEST_HOME/no-developer-tools"
chmod +x "$TEST_HOME/python-launcher" "$TEST_HOME/no-developer-tools"
for platform in Darwin Linux; do
  case "$platform" in
    Darwin) hint="xcode-select --install"; wrong_hint="distribution package" ;;
    Linux) hint="distribution package that provides /usr/bin/python3"; wrong_hint="xcode-select --install" ;;
  esac
  awk -v os="$platform" '
    /^PYTHON3=/ {
      print "PYTHON3=\"$HOME/" (os == "Darwin" ? "python-launcher" : "unavailable-python3") "\""
      next
    }
    /^PLATFORM=/ { print "PLATFORM=" os; next }
    /^XCODE_SELECT=/ { print "XCODE_SELECT=\"$HOME/no-developer-tools\""; next }
    { print }
  ' "$TEST_HOME/with-python-doctor.sh" > "$SKILL/scripts/vajra-doctor.sh"
  VAJRA_OPERATOR_SIGN=1 bash "$SKILL/scripts/generate-manifest.sh" >/dev/null 2>&1
  out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
  [[ "$out" == *"PASS  integrity:"* && "$out" == *"arjuna"* &&
    "$out" == *"verified restores for the named agents"*"$hint"*"rerun this doctor"* &&
    "$out" != *"$wrong_hint"* && "$out" != *"Restore arjuna in Terminal:"* && "$out" != *"Restore arjuna manually"* ]];
  check "doctor explains verified targeted restores without system Python on $platform" $?
done
[ ! -e "$TEST_HOME/doctor-python-launched" ]; check "doctor leaves the macOS Python launcher alone without active developer tools" $?
mv "$TEST_HOME/with-python-doctor.sh" "$SKILL/scripts/vajra-doctor.sh"
mv "$TEST_HOME/with-python-manifest.json" "$SKILL/manifest.json"
mv "$TEST_HOME/with-python.sig" "$VS/manifest.sig"

mv "$VS/manifest.sig" "$TEST_HOME/saved.sig"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" == *"FAIL  integrity:"* && "$out" != *"Restore arjuna in Terminal:"* ]]; check "doctor suppresses terminal repair when integrity verification fails" $?
mv "$TEST_HOME/saved.sig" "$VS/manifest.sig"

chmod 644 "$VS/.hmac-key"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" == *"FAIL  HMAC key: mode 644"* && "$out" == *"PASS  integrity:"* &&
  "$out" != *"Restore arjuna in Terminal:"* && "$out" != *"Restore arjuna manually"* &&
  "$out" != *"To enable verified restores"* ]]
check "doctor withholds verified restore guidance when the signing key is readable by others" $?
chmod 600 "$VS/.hmac-key"

# Sign a tree without Arjuna, then put the unlisted source back.
cp "$SKILL/manifest.json" "$TEST_HOME/listed-agent-manifest.json"
cp "$VS/manifest.sig" "$TEST_HOME/listed-agent.sig"
mv "$SKILL/bundled-agents/arjuna.md" "$TEST_HOME/unlisted-arjuna.md"
VAJRA_OPERATOR_SIGN=1 bash "$SKILL/scripts/generate-manifest.sh" >/dev/null 2>&1
mv "$TEST_HOME/unlisted-arjuna.md" "$SKILL/bundled-agents/arjuna.md"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" == *"PASS  integrity:"* && "$out" == *"FAIL  agents missing"*arjuna* &&
  "$out" != *"Restore arjuna in Terminal:"* && "$out" != *"Restore arjuna manually"* ]]
check "doctor withholds restore for a bundled agent absent from the signed manifest" $?
mv "$TEST_HOME/listed-agent-manifest.json" "$SKILL/manifest.json"
mv "$TEST_HOME/listed-agent.sig" "$VS/manifest.sig"

# In this isolated fixture, replace the manifest at the instant the full
# integrity check succeeds. The doctor must still use the authenticated digest.
cp "$SKILL/manifest.json" "$TEST_HOME/original-manifest.json"
cp "$VS/manifest.sig" "$TEST_HOME/original.sig"
cp "$SKILL/hooks/session-start.sh" "$TEST_HOME/original-session-start.sh"
awk '
  index($0, "[ -z \"$PROBLEMS\" ] && exit 0") {
    print "  if [ -z \"$PROBLEMS\" ]; then mv \"$HOME/swapped-manifest.json\" \"$MANIFEST\" || exit 1; exit 0; fi"
    next
  }
  { print }
' "$TEST_HOME/original-session-start.sh" > "$SKILL/hooks/session-start.sh"
VAJRA_OPERATOR_SIGN=1 bash "$SKILL/scripts/generate-manifest.sh" >/dev/null 2>&1
jq '.files["bundled-agents/arjuna.md"] = ("0" * 64)' "$SKILL/manifest.json" > "$TEST_HOME/swapped-manifest.json"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[ ! -e "$TEST_HOME/swapped-manifest.json" ] &&
  [[ "$out" == *"PASS  integrity:"* && "$out" == *"Restore arjuna in Terminal:"* ]]; check "doctor uses authenticated agent digest after the manifest is replaced" $?
mv "$TEST_HOME/original-session-start.sh" "$SKILL/hooks/session-start.sh"
mv "$TEST_HOME/original-manifest.json" "$SKILL/manifest.json"
mv "$TEST_HOME/original.sig" "$VS/manifest.sig"

mv "$SKILL/bundled-agents/arjuna.md" "$TEST_HOME/arjuna.md"
ln -s "$TEST_HOME/arjuna.md" "$SKILL/bundled-agents/arjuna.md"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" != *"Restore arjuna in Terminal:"* ]]; check "doctor refuses a linked bundled agent with matching bytes" $?
rm "$SKILL/bundled-agents/arjuna.md"
mv "$TEST_HOME/arjuna.md" "$SKILL/bundled-agents/arjuna.md"

mv "$SKILL/bundled-agents" "$TEST_HOME/bundled-agents"
ln -s "$TEST_HOME/bundled-agents" "$SKILL/bundled-agents"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" != *"Restore arjuna in Terminal:"* ]]; check "doctor refuses a linked bundled agents directory" $?
rm "$SKILL/bundled-agents"
mv "$TEST_HOME/bundled-agents" "$SKILL/bundled-agents"

mkdir "$TEST_HOME/redirected-agents"
ln -s "$TEST_HOME/redirected-agents" "$HOME/.claude/agents"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" != *"Restore arjuna in Terminal:"* ]]; check "doctor refuses a linked destination directory" $?
[[ "$out" == *"PASS  integrity:"* && "$out" == *"Restore arjuna manually from the verified source."*"agents link still points to the real folder"* &&
  "$out" == *"bundled-agents/arjuna.md"*"redirected-agents/arjuna.md"* && ! -e "$TEST_HOME/redirected-agents/arjuna.md" ]];
check "doctor names the verified source and real linked destination for manual restore" $?
ln -s "$TEST_HOME/nonexistent-agent" "$TEST_HOME/redirected-agents/arjuna.md"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" != *"Restore arjuna in Terminal:"* && "$out" != *"Restore arjuna manually"* ]];
check "doctor refuses an occupied name inside a linked destination directory" $?
rm "$TEST_HOME/redirected-agents/arjuna.md"
rm "$HOME/.claude/agents"
mkdir "$HOME/.claude/agents"
ln -s "$TEST_HOME/redirected-agents/arjuna.md" "$HOME/.claude/agents/arjuna.md"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" != *"Restore arjuna in Terminal:"* ]]; check "doctor refuses a dangling destination link" $?
rm "$HOME/.claude/agents/arjuna.md"

mv "$SKILL" "$TEST_HOME/linked-checkout"
ln -s "$TEST_HOME/linked-checkout" "$SKILL"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" == *"PASS  integrity:"* && "$out" == *"Restore arjuna manually from the verified checkout."* &&
  "$out" == *"linked-checkout/bundled-agents/arjuna.md"* && "$out" != *"Restore arjuna in Terminal:"* ]];
check "doctor gives a named manual restore from a verified linked checkout without a copy command" $?
rm "$SKILL"
mv "$TEST_HOME/linked-checkout" "$SKILL"

skills_dir="${SKILL%/*}"
mv "$skills_dir" "$TEST_HOME/linked-skills"
ln -s "$TEST_HOME/linked-skills" "$skills_dir"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" == *"PASS  integrity:"* && "$out" == *"Restore arjuna manually from the verified checkout."* &&
  "$out" == *"linked-skills/vajra/bundled-agents/arjuna.md"* && "$out" != *"Restore arjuna in Terminal:"* ]]
check "doctor names the physical verified source when the skills folder is linked" $?
rm "$skills_dir"
mv "$TEST_HOME/linked-skills" "$skills_dir"

mv "$HOME/.claude" "$TEST_HOME/linked-config"
ln -s "$TEST_HOME/linked-config" "$HOME/.claude"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" == *"PASS  integrity:"* && "$out" == *"Restore arjuna manually from the verified checkout."* &&
  "$out" == *"linked-config/skills/vajra/bundled-agents/arjuna.md"*"/linked-config/agents/arjuna.md"* &&
  "$out" != *"Restore arjuna in Terminal:"* ]]
check "doctor names the verified physical paths when the Claude configuration is linked" $?
mv "$SKILL/bundled-agents/arjuna.md" "$TEST_HOME/linked-config-arjuna.md"
ln -s "$TEST_HOME/linked-config-arjuna.md" "$SKILL/bundled-agents/arjuna.md"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" != *"Restore arjuna manually"* && "$out" != *"Restore arjuna in Terminal:"* ]]
check "doctor refuses a linked bundled source inside a linked configuration" $?
rm "$SKILL/bundled-agents/arjuna.md"
mv "$TEST_HOME/linked-config-arjuna.md" "$SKILL/bundled-agents/arjuna.md"
rm "$HOME/.claude"
mv "$TEST_HOME/linked-config" "$HOME/.claude"

[ -n "$restore" ] && bash -c "$restore" && cmp -s "$SKILL/bundled-agents/arjuna.md" "$HOME/.claude/agents/arjuna.md" &&
  [ ! -e "$HOME/.claude/agents/bhishma.md" ]; check "doctor terminal repair restores only the named bundled agent" $?
mkdir -p "$HOME/.claude/agents"
cp "$REPO/bundled-agents/"*.md "$HOME/.claude/agents/"
mv "$HOME/.claude/agents/bhishma.md" "$TEST_HOME/bhishma.md"
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"; rc=$?
[ "$rc" -ne 0 ] && printf '%s' "$out" | grep -q "^FAIL  agents missing.*: bhishma;"; check "doctor fails when one workflow agent (bhishma) is missing" $?
mv "$TEST_HOME/bhishma.md" "$HOME/.claude/agents/bhishma.md"
out="$(bash "$SKILL/scripts/install.sh" 2>&1)"
printf '%s' "$out" | grep -q "need agents"; [ $? -ne 0 ]; check "install does not warn once the agents are installed" $?

# --- doctor on a good install ---
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"; rc=$?
[ "$rc" -eq 0 ]; check "doctor passes on a good install" $? || printf '%s\n' "$out" | grep -E '^FAIL'
printf '%s' "$out" | grep -q "PASS  hook registered: PreToolUse"; check "doctor reports PASS lines" $?
printf '%s' "$out" | grep -q "PASS  agents: all [0-9][0-9]* agents the workflows use"; check "doctor passes the agents check" $?
printf '%s' "$out" | grep -q "$KEY1"; [ $? -ne 0 ]; check "doctor never prints the key" $?

# A healthy agent install can still verify the catalog, but needs no restore probe.
cat > "$TEST_HOME/python-launcher" <<'SH'
#!/bin/sh
case "$2" in -|-c) touch "$HOME/doctor-restore-python-probed" ;; esac
exec /usr/bin/python3 "$@"
SH
cp "$SKILL/manifest.json" "$TEST_HOME/healthy-manifest.json"
cp "$VS/manifest.sig" "$TEST_HOME/healthy.sig"
cp "$SKILL/scripts/vajra-doctor.sh" "$TEST_HOME/healthy-doctor.sh"
awk '
  /^PYTHON3=/ { print "PYTHON3=\"$HOME/python-launcher\""; next }
  /^PLATFORM=/ { print "PLATFORM=Linux"; next }
  { print }
' "$TEST_HOME/healthy-doctor.sh" > "$SKILL/scripts/vajra-doctor.sh"
VAJRA_OPERATOR_SIGN=1 bash "$SKILL/scripts/generate-manifest.sh" >/dev/null 2>&1
out="$(bash "$SKILL/scripts/vajra-doctor.sh" 2>&1)"
[[ "$out" == *"PASS  integrity:"* && "$out" == *"PASS  agents: all"* && ! -e "$TEST_HOME/doctor-restore-python-probed" ]]
check "doctor skips targeted restore Python probes when all required agents are present" $?
mv "$TEST_HOME/healthy-doctor.sh" "$SKILL/scripts/vajra-doctor.sh"
mv "$TEST_HOME/healthy-manifest.json" "$SKILL/manifest.json"
mv "$TEST_HOME/healthy.sig" "$VS/manifest.sig"

# --- session-start on a clean signed install ---
out="$(printf '%s' '{"session_id":"s","source":"startup"}' | bash "$SKILL/hooks/session-start.sh")"; rc=$?
[ "$rc" -eq 0 ] && [ ! -f "$VS/.integrity-violation" ]; check "session-start clean after install" $?

# --- tamper: session-start flags it, doctor fails, install refuses to re-sign ---
echo "# tampered" >> "$SKILL/hooks/pre-tool-use.sh"
out="$(printf '%s' '{"session_id":"s","source":"startup"}' | bash "$SKILL/hooks/session-start.sh")"
[ -f "$VS/.integrity-violation" ]; check "tamper flag written" $?
printf '%s' "$out" | grep -q "INTEGRITY VIOLATION"; check "violation reported on stdout" $?
bash "$SKILL/scripts/vajra-doctor.sh" >/dev/null 2>&1; rc=$?
[ "$rc" -ne 0 ]; check "doctor fails on a tampered install" $?
out="$(bash "$SKILL/scripts/install.sh" 2>&1)"
printf '%s' "$out" | grep -q "NOT signed"; check "install refuses to sign a mismatching tree" $?
[ ! -s "$VS/manifest.sig" ]; check "no signature after refused sign" $?
[ "$(cat "$VS/.hmac-key")" = "$KEY1" ]; check "re-install keeps the existing key" $?
# Operator accepts the change: regenerate (signs) and the flag clears.
VAJRA_OPERATOR_SIGN=1 bash "$SKILL/scripts/generate-manifest.sh" >/dev/null 2>&1
bash "$SKILL/hooks/session-start.sh" --check >/dev/null 2>&1; check "regenerated manifest verifies" $?

# --- empty key is replaced ---
: > "$VS/.hmac-key"
bash "$SKILL/scripts/install.sh" >/dev/null 2>&1
tr -d '[:space:]' < "$VS/.hmac-key" | grep -Eq '^[0-9a-f]{64}$'; check "empty key replaced by a real one" $?

# --- unregister removes only Vajra ---
bash "$SKILL/scripts/install.sh" --unregister-hooks >/dev/null 2>&1; rc=$?
[ "$rc" -eq 0 ]; check "unregister exits 0" $?
n="$(jq '[.hooks // {} | .[][] | .hooks[] | select(.command | contains("/.claude/skills/vajra/hooks/"))] | length' "$SETTINGS")"
[ "$n" = 0 ]; check "unregister removes all Vajra hooks" $?
jq -e '.hooks.PreToolUse[0].hooks[0].command == "/usr/local/bin/my-guard.sh" and .hooks.Stop[0].hooks[0].command == "say done" and .model == "opus"' "$SETTINGS" >/dev/null; check "unregister keeps user hooks and settings" $?
jq -e '.hooks.PostToolUse == null' "$SETTINGS" >/dev/null; check "unregister drops emptied events" $?
bash "$SKILL/scripts/vajra-doctor.sh" >/dev/null 2>&1; rc=$?
[ "$rc" -ne 0 ]; check "doctor fails when hooks are not registered" $?

# --- --no-hooks leaves settings alone ---
before="$(jq -S . "$SETTINGS")"
bash "$SKILL/scripts/install.sh" --no-hooks >/dev/null 2>&1
[ "$(jq -S . "$SETTINGS")" = "$before" ]; check "--no-hooks leaves settings.json alone" $?

# --- fresh HOME with no settings.json ---
rm -f "$SETTINGS"
bash "$SKILL/scripts/install.sh" >/dev/null 2>&1; rc=$?
[ "$rc" -eq 0 ] && jq -e '.hooks.SessionStart | length == 1' "$SETTINGS" >/dev/null; check "install creates settings.json when absent" $?

# --- invalid settings.json is never clobbered ---
echo '{ not json' > "$SETTINGS"
bash "$SKILL/scripts/install.sh" >/dev/null 2>&1; rc=$?
[ "$rc" -ne 0 ] && [ "$(cat "$SETTINGS")" = '{ not json' ]; check "invalid settings.json: abort, untouched" $?

# --- #113 review: install looks for its tools where the hooks and scripts do, never on the caller's PATH ---
PLANT="$(mktemp -d "${TMPDIR:-/tmp}/vajra-install-plant-XXXXXX")"
for t in jq openssl; do
  printf '#!/bin/sh\ntouch "%s/%s-ran"\nexit 1\n' "$PLANT" "$t" > "$PLANT/$t"; chmod +x "$PLANT/$t"
done
echo '{}' > "$SETTINGS"
PATH="$PLANT:$PATH" bash "$SKILL/scripts/install.sh" >/dev/null 2>&1; rc=$?
[ "$rc" -eq 0 ] && [ ! -e "$PLANT/jq-ran" ] && [ ! -e "$PLANT/openssl-ran" ]; check "install never runs a jq or openssl planted ahead on PATH" $?
rm -rf "$PLANT"

# --- bash 3.2 (macOS system bash) ---
if [ -x /bin/bash ] && /bin/bash --version | head -1 | grep -q 'version 3\.'; then
  echo '{}' > "$SETTINGS"
  /bin/bash "$SKILL/scripts/install.sh" >/dev/null 2>&1; check "install runs under bash 3.2" $?
  /bin/bash "$SKILL/scripts/vajra-doctor.sh" >/dev/null 2>&1; check "doctor passes under bash 3.2" $?
fi

echo "----------------------------------------"
echo "install/doctor: ${PASS} passed, ${FAIL} failed"
[ "$FAIL" -eq 0 ]
