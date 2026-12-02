// Dev only (loaded through devFixture.ts behind `?fixture=welcome-<state>`): a Mac with no projects, for screenshots of the
// setup flow. States: clean, none, failed, signedout, engine, nobundle (no checked engine copy in the app), safety, agents, ready.
// Nothing here reaches a real engine.
const TGZ = "/Applications/Vajra Desktop.app/Contents/Resources/engine/engine.tgz";
const BUNDLED_LINE = `echo '${"9c".repeat(32)}  ${TGZ}' | /usr/bin/shasum -a 256 -c && /bin/mkdir -p ~/.claude/skills && /bin/mkdir ~/.claude/skills/vajra && /usr/bin/tar -xzf '${TGZ}' -C ~/.claude/skills/vajra && /bin/bash ~/.claude/skills/vajra/scripts/install.sh`;
const P = "p_01JC5X8Z3A9K2M4N6P7Q8R9S0T";
const SITE = { schema: "vajra.project/1", id: P, name: "vajra-site", root: "/Users/you/code/vajra-site", created: null, archived: null, rev: 1 };
const REPOS = [
  { root: "/Users/you/code/vajra-site", name: "vajra-site", worktrees: 0 },
  { root: "/Users/you/code/billing-api", name: "billing-api", worktrees: 2 },
  { root: "/Users/you/dotfiles", name: "dotfiles", worktrees: 0 },
  { root: "/Users/you/Developer/notes-app", name: "notes-app", worktrees: 1 },
];
const row = (id: string, name: string, state: string, version: string | null, extra: object = {}) =>
  ({ id, name, state, version, path: state === "installed" ? `/usr/local/bin/${id}` : null, reason_code: state === "installed" ? null : "not_installed", commands: [], docs_url: "https://example.com/docs", can_sign_in: false, one_click: false, ...extra });

const SANDBOX = "vajra.sandbox_plan/1";
/** The fresh engine install's plan, with the agents and skills it adds. */
const ENGINE_PLAN = {
  schema: "vajra.setup_plan/1", id: "engine",
  plan: {
    id: "engine", method: "engine_bundle", command: ["/bin/bash", "/Users/you/.claude/skills/vajra/scripts/install.sh", "--no-hooks"],
    tools: [], source: "Bundled with Vajra Desktop", version: "0.6.3", target: "/Users/you/.claude/skills/vajra",
    pin: { kind: "engine", tgz_sha256: "9c".repeat(32), build: "release", case: "fresh", old_version: null, old_root: null, home: "/Users/you", differs: null,
      workflows: ["vajra-deliver.js", "vajra-feature-build.js", "vajra-sabha.js"],
      agents: ["abhimanyu.md", "arjuna.md", "ashwatthama.md", "bhima.md", "bhishma.md", "dhrishtadyumna.md", "draupadi.md", "drona.md", "duryodhana.md", "hanuman.md", "karna.md", "krishna.md", "nakula.md", "sahadeva.md", "sepoy-backend-1.md", "sepoy-frontend-1.md", "sepoy-test-1.md", "shakuni.md", "vidura.md", "yudhishthira.md"],
      skills: ["research", "spec", "testing", "threat-modeling", "zero-bias"] },
    needs_admin: null, notes: ["no_hooks", "copies_workflows", "adds_agents_skills", "creates_key"], scope_registry: null, deps: [], hash: "4e".repeat(32),
  },
};

/** States: clean, none, failed (no project yet); signedout, engine, nobundle, safety, agents, ready (one step each). */
export function welcomeFixture(state: string) {
  let added = false;
  const early = state === "clean" || state === "none" || state === "failed";
  const claudeIn = !early;
  const login = state === "signedout" ? "signed_out" : claudeIn ? "signed_in" : "not_installed";
  // Setup in order: each state has every earlier step done.
  const engineIn = state === "safety" || state === "agents" || state === "ready";
  const sandboxOn = state === "agents" || state === "ready";
  return (cmd: string, args?: Record<string, unknown>): unknown | undefined => {
    switch (cmd) {
      case "setup_plan": return args?.id === "engine" ? ENGINE_PLAN : undefined;
      case "sandbox_plan":
        if (!engineIn) return { schema: SANDBOX, manual: "engine_missing" };
        return { schema: SANDBOX, busy: false, plan: { schema: SANDBOX, settings: "/Users/you/.claude/settings.json", policy: "/Users/you/.claude/skills/vajra/config/sandbox.json", exists: true, hash: "7a".repeat(32),
          changes: sandboxOn ? [] : [
            { path: "sandbox.enabled", op: "set", before: false, after: true },
            { path: "sandbox.allowUnsandboxedCommands", op: "add", after: false },
            { path: "sandbox.filesystem.denyRead", op: "add", after: ["~/.aws", "~/.ssh", "~/.gnupg", "~/.claude/vajra/.hmac-key"] },
            { path: "sandbox.filesystem.denyWrite", op: "append", after: "~/Library/Application Support/VajraDesktop" },
          ] } };
      case "project_list": return { projects: added ? [SITE] : [], skipped: 0, truncated: false };
      case "project_discover":
        if (state === "failed") throw { error: "core_unavailable", detail: "The app's core didn't answer in time." };
        return { found: state === "none" ? [] : REPOS, truncated: false };
      case "project_add": added = true; return { outcome: "created", project: { ...SITE, root: String(args?.path ?? SITE.root) } };
      case "preflight":
        return { rows: [{ name: "git", ok: !early, detail: early ? "not found" : "2.46.0", fix: "", ...(early ? { action: "install_dev_tools", action_label: "Install developer tools", action_note: "" } : {}) }, { name: "python3", ok: !early, detail: early ? "not found" : "3.12.4", fix: "" },
          ...(engineIn ? [{ name: "hooks registered", ok: true, detail: "yes (4 events)", fix: "" }] : [])], start_enabled: state === "ready" };
      case "setup_list":
        return {
          schema: "vajra.harness_setup/1",
          rows: [row("claude", "Claude Code", claudeIn ? "installed" : "manual", claudeIn ? "2.1.323" : null, { can_sign_in: claudeIn }), row("codex", "Codex CLI", "manual", null), row("gemini", "Gemini CLI", "manual", null)],
          engine: state === "nobundle"
            ? { installed: false, command: "", state: "missing", one_click: false, reason: "no_bundled_engine", line: null, agents_missing: null }
            : { installed: engineIn, command: BUNDLED_LINE, state: engineIn ? "installed" : "missing", one_click: true, reason: null, line: "bundled", agents_missing: engineIn ? (state === "agents" ? 3 : 0) : null },
        };
      case "provider_list":
        return { schema: "vajra.providers/1", providers: [{ id: "claude", name: "Claude Code", installed: claudeIn, path: claudeIn ? "/usr/local/bin/claude" : null, version: claudeIn ? "2.1.323" : null, tested: "tested", tested_range: "2.x",
          capabilities: { pty_attach: true, transcript: true, inspect: true, message: true, redirect: true, stop: "hook_block", resume: true, vajra_workflow: true }, limits: [],
          login: { route: "Uses your Claude Code login", state: login, checked_by: "cli_status", detail: null }, billing: { source: "login", key_in_app_env: null } }] };
      // The project just added has a Director-General and no conversation yet (no run has started).
      case "lead_status": return { available: true, busy: false, name: "Director-General", state: "idle", reason: "Waiting for a question", project_id: P, generation: 1, stream: `orchestrator-${P}-g1` };
      case "stream_window": return { lines: [], head_seq: 0, first_seq: 0, at_start: true, at_end: true, gap: false };
      case "act_start_run": return { receipt: { action_id: "a_fixture", state: "done" }, result: { campaign: "fix-date-header", run_id: "20261114-0900", stream: "s1" } };
      case "plugin:dialog|open": return null;
      default: return undefined;
    }
  };
}
