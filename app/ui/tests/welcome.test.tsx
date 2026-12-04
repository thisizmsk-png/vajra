// Setup: one guided, resumable flow of five steps (project folder, Claude Code, engine, safety, agents). One test per
// state, the "leave and come back" tests that pin the owner's "it asks me to start again", the wording rules, the
// reusable row and the keyboard path.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setTransport } from "../src/ipc";
import { forgetRead } from "../src/reads";
import { toHash } from "../src/router";
import { parseSetupList } from "../src/setupContract";
import type { EngineRow } from "../src/setupContract";
import { Shell } from "../src/Shell";
import { CheckList, CheckRow } from "../src/welcome/CheckRow";
import { derive } from "../src/welcome/model";
import { noteSandboxApply, refreshFacts } from "../src/welcome/facts";
import type { AgentInfo, Inputs } from "../src/welcome/model";
import { toolsOf } from "../src/welcome/setup";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

const W = S.welcome;
const P = "p_01JC5X8Z3A9K2M4N6P7Q8R9S0T";
const project = { schema: "vajra.project/1", id: P, name: "vajra-site", root: "/Users/me/code/vajra-site", created: null, archived: null, rev: 1 };
const REPOS = [
  { root: "/Users/me/code/vajra-site", name: "vajra-site", worktrees: 0 },
  { root: "/Users/me/code/billing-api", name: "billing-api", worktrees: 2 },
  { root: "/Users/me/dotfiles", name: "dotfiles", worktrees: 0 },
  { root: "/Users/me/Developer/notes-app", name: "notes-app", worktrees: 1 },
];
const HOOKS_OK = { name: "hooks registered", ok: true, detail: "yes (4 events)", fix: "" };
const HOOKS_OFF = { name: "hooks registered", ok: false, detail: "The Vajra safety hooks are not registered with Claude Code.", fix: "bash ~/.claude/skills/vajra/scripts/install.sh" };
const GIT_OK = [{ name: "git", ok: true, detail: "/usr/bin/git", fix: "" }, { name: "python3", ok: true, detail: "/usr/bin/python3", fix: "" }, HOOKS_OK];
const GIT_MISSING = [{ name: "git", ok: false, detail: "not found", fix: "", action: "install_dev_tools" as const, action_label: "Install", action_note: "" }, { name: "python3", ok: false, detail: "not found", fix: "" }];

const providers = (state: "signed_in" | "signed_out" | "not_installed") => {
  const base = JSON.parse(readFileSync(resolve(__dirname, "../../core/tests/contract/providers.v1.json"), "utf8"));
  base.providers = base.providers.filter((p: { id: string }) => p.id === "claude").map((p: { login: object; installed: boolean }) => ({ ...p, installed: state !== "not_installed", login: { ...p.login, state } }));
  return base;
};
const setupRow = (id: string, name: string, state: string, version: string | null, extra: object = {}) =>
  ({ id, name, state, version, path: state === "installed" ? `/usr/local/bin/${id}` : null, reason_code: state === "installed" ? null : "not_installed", commands: [], docs_url: "https://example.com/docs", can_sign_in: id === "claude" && state === "installed", one_click: false, ...extra });
const TGZ = "/Applications/Vajra Desktop.app/Contents/Resources/engine/engine.tgz";
const BUNDLED = `echo '${"a".repeat(64)}  ${TGZ}' | /usr/bin/shasum -a 256 -c && /bin/mkdir -p ~/.claude/skills && /bin/mkdir ~/.claude/skills/vajra && /usr/bin/tar -xzf '${TGZ}' -C ~/.claude/skills/vajra && /bin/bash ~/.claude/skills/vajra/scripts/install.sh`;
const engineRow = (installed: boolean, over: object = {}) => ({ installed, command: BUNDLED, state: installed ? "installed" : "missing", one_click: true, reason: null, line: "bundled", agents_missing: installed ? 0 : null, ...over });
const SBX_OFF = { schema: "vajra.sandbox_plan/1", busy: false, plan: { settings: "/Users/me/.claude/settings.json", policy: "/Users/me/.claude/skills/vajra/config/sandbox.json", exists: false, changes: [{ path: "sandbox", op: "add", after: { enabled: true, filesystem: { denyWrite: ["~/Library/Application Support/VajraDesktop"] } } }], hash: "ef".repeat(32) } };
const SBX_ON = { ...SBX_OFF, plan: { ...SBX_OFF.plan, exists: true, changes: [] } };
const SBX_NO_ENGINE = { schema: "vajra.sandbox_plan/1", manual: "engine_missing" };
const ENGINE_PLAN = { schema: "vajra.setup_plan/1", id: "engine", plan: { id: "engine", method: "engine_bundle", command: ["/bin/bash", "/Users/me/.claude/skills/vajra/scripts/install.sh", "--no-hooks"], tools: [], deps: [],
  pin: { kind: "engine", tgz_sha256: "ab".repeat(32), build: "release", case: "fresh", old_version: null, old_root: null, workflows: ["vajra-deliver.js"], home: "/Users/me", differs: null, agents: ["arjuna.md", "bhima.md"], skills: ["spec"] },
  source: "Bundled with Vajra Desktop", version: "0.6.2", target: "/Users/me/.claude/skills/vajra", needs_admin: null, notes: ["no_hooks", "copies_workflows", "adds_agents_skills"], hash: "cd".repeat(32) } };

interface World { discover: unknown; pre: unknown; claude: "installed" | "manual"; login: "signed_in" | "signed_out" | "not_installed"; engine: object; sandbox: unknown; listed?: boolean; extra?: Record<string, unknown> }
let f: ReturnType<typeof fakeIpc>;
let world: World;
/** A Mac at one point in setup. `world` stays live: a test changes it, then a recheck (window focus) reads the new state. */
function boot(w: Partial<World> = {}, hash = "") {
  world = { discover: { found: REPOS, truncated: false }, pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", engine: engineRow(false), sandbox: SBX_NO_ENGINE, ...w };
  let added = world.listed ?? false;
  window.location.hash = hash;
  forgetRead(); // a second launch in one test must not be answered from the first one's project list
  f = fakeIpc({
    project_list: () => ({ projects: added ? [project] : [], skipped: 0, truncated: false }),
    project_discover: () => world.discover,
    project_add: () => { added = true; return { outcome: "created", project }; },
    preflight: () => world.pre, provider_list: () => providers(world.login), sandbox_plan: () => world.sandbox,
    setup_list: () => ({ schema: "vajra.harness_setup/1", engine: world.engine,
      rows: [setupRow("claude", "Claude Code", world.claude, world.claude === "installed" ? "2.1.323" : null), setupRow("codex", "Codex CLI", "manual", null), setupRow("gemini", "Gemini CLI", "manual", null)] }),
    setup_plan: ENGINE_PLAN,
    list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] },
    lead_status: { available: true, busy: false, name: "Director-General", state: "idle", reason: "waiting for a question", project_id: P, generation: 1, stream: "orchestrator-p-g1" },
    stream_window: { lines: [], head_seq: 0, first_seq: 0, at_start: true, at_end: true, gap: false }, ask_lead: { ask_id: "k1" }, kb_search: { hits: [], code: 0 },
    ...world.extra,
  });
  setTransport(f.transport);
  return render(<Shell />);
}
const ALL_READY: Partial<World> = { engine: engineRow(true), sandbox: SBX_ON };
const rowHead = (name: string) => screen.getByRole("button", { name: new RegExp(`^\\d?\\s*${name}`) });
const isOpen = (name: string) => rowHead(name).getAttribute("aria-expanded") === "true";
const focusWindow = () => act(() => { window.dispatchEvent(new Event("focus")); });
const goto = (hash: string) => act(() => { window.location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")); });
const pickFirstRepo = async () => { fireEvent.click((await screen.findAllByRole("radio"))[0]); await screen.findByRole("link", { name: new RegExp(project.name) }); };
const count = (cmd: string) => f.calls.filter((c) => c.cmd === cmd).length;
/** Open Safety when it is not already the current step. */
const openSafety = async () => {
  await waitFor(() => expect(within(rowHead(W.safety.title)).queryByText(W.word.todo)).toBeNull());
  if (!isOpen(W.safety.title)) fireEvent.click(rowHead(W.safety.title));
  await waitFor(() => expect(isOpen(W.safety.title)).toBe(true));
};

/** An in-memory Storage, fresh per test: a project remembered by one test must not reach the next (the first launch has none). */
function memoryStorage(): Storage {
  const m = new Map<string, string>();
  return {
    get length() { return m.size; }, clear: () => m.clear(), getItem: (k) => m.get(k) ?? null, key: (i) => [...m.keys()][i] ?? null,
    removeItem: (k) => { m.delete(k); }, setItem: (k, v) => { m.set(k, String(v)); },
  };
}
beforeEach(() => {
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) { this.removeAttribute("open"); };
  Object.defineProperty(window, "localStorage", { configurable: true, value: memoryStorage() });
  Object.defineProperty(window, "innerWidth", { configurable: true, value: 1440 });
  forgetRead();
});
afterEach(() => { cleanup(); setTransport(); window.location.hash = ""; });

describe("setup: five steps, the one that needs you is open", () => {
  it("keeps Safety On and identifies the retained hook when nothing needs applying", async () => {
    const command = "bash my-wrapper.sh && bash pre-tool-use.sh";
    const sandbox = { ...SBX_ON, plan: { ...SBX_ON.plan, warnings: [{ path: "hooks.PreToolUse", code: "hook_runs_vajra", value: command }] } };
    boot({ ...ALL_READY, sandbox });
    await pickFirstRepo();
    await openSafety();
    expect(within(rowHead(W.safety.title)).getByText(W.safety.onSummary)).toBeTruthy();
    expect(await screen.findByText(command)).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.sandbox.apply })).toBeNull();
  });

  it("requires a planned hook repair even when the doctor sees registered hooks", async () => {
    const sandbox = { ...SBX_ON, plan: { ...SBX_ON.plan, changes: [{ block: "hooks", path: "hooks.PreToolUse", op: "set", after: [] }] } };
    boot({ ...ALL_READY, sandbox });
    await pickFirstRepo();
    expect(await within(rowHead(W.safety.title)).findByText(W.word.warn)).toBeTruthy();
    expect(await screen.findByText(S.sandbox.guardTitle)).toBeTruthy();
    expect(f.calls.some((call) => call.cmd === "sandbox_plan" && call.args?.guardOnly === true)).toBe(true);
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
  });

  it.each([
    "FAIL: signing key is missing",
    "FAIL: hook registered: PreToolUse points at missing file: hooks/retired.sh",
  ])("keeps Setup blocked with a configured sandbox and a failed doctor: %s", async (detail) => {
    boot({ ...ALL_READY, pre: { start_enabled: false, rows: [...GIT_OK, { name: "vajra doctor", ok: false, detail, fix: "" }] } });
    await pickFirstRepo();
    expect(await screen.findByText(detail)).toBeTruthy();
    expect(within(rowHead(W.safety.title)).getByText(W.safety.onSummary)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(screen.getByRole("button", { name: W.retry })).toBeTruthy();
  });

  it("first launch: five steps in order, the folder step open with the repositories found, nothing written", async () => {
    boot();
    await screen.findByRole("heading", { name: W.title });
    const heads = Array.from(document.querySelectorAll(".v-chk__head")).map((b) => b.textContent ?? "");
    expect(heads).toHaveLength(5);
    expect(heads.map((t) => [W.folder.title, W.claude.title, W.engine.title, W.safety.title, W.agents.title].find((n) => t.includes(n)))).toEqual([W.folder.title, W.claude.title, W.engine.title, W.safety.title, W.agents.title]);
    expect(await screen.findByRole("radiogroup", { name: W.folder.repos })).toBeTruthy();
    expect(screen.getAllByRole("radio")).toHaveLength(4);
    expect(isOpen(W.folder.title)).toBe(true);
    for (const t of [W.claude.title, W.engine.title, W.safety.title, W.agents.title]) expect(isOpen(t)).toBe(false);
    await waitFor(() => expect(document.activeElement).toBe(screen.getAllByRole("radio")[0]));
    expect(f.calls.some((c) => c.cmd === "project_add")).toBe(false);
    await waitFor(() => expect(screen.getByText(W.progress(1))).toBeTruthy()); // Claude Code is already signed in
    expect(screen.getByText(S.welcome.windowTitle)).toBeTruthy();
    // The steps that come with the engine wait for it; they are not blockers of their own.
    expect(within(rowHead(W.safety.title)).getByText(W.afterEngine)).toBeTruthy();
    expect(within(rowHead(W.agents.title)).getByText(W.afterEngine)).toBeTruthy();
  });

  it("no repositories found: the folder picker is the action, and a pasted path (under Details) works too", async () => {
    boot({ discover: { found: [], truncated: false }, extra: { folder_is_git: { git: true } } });
    const choose = await screen.findByRole("button", { name: W.folder.choose });
    await waitFor(() => expect(document.activeElement).toBe(choose));
    expect(screen.getByText(W.folder.why)).toBeTruthy();
    fireEvent.change(screen.getByLabelText(W.folder.pathLabel), { target: { value: "/Users/me/new-app" } });
    fireEvent.click(screen.getByRole("button", { name: W.folder.usePath }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "project_add")?.args).toMatchObject({ path: "/Users/me/new-app" }));
  });

  it("a folder that is not a git repository is refused: Needs you with what to do, and nothing is added", async () => {
    boot({ discover: { found: [], truncated: false }, extra: { folder_is_git: { git: false } } });
    await screen.findByRole("button", { name: W.folder.choose });
    fireEvent.change(screen.getByLabelText(W.folder.pathLabel), { target: { value: "/Users/me/empty" } });
    fireEvent.click(screen.getByRole("button", { name: W.folder.usePath }));
    const row = rowHead(W.folder.title);
    expect(await within(row).findByText(W.folder.notGitSummary)).toBeTruthy();
    expect(within(row).getByText(W.word.warn)).toBeTruthy();
    expect((await screen.findAllByRole("alert")).some((a) => a.textContent === S.folder.notGit)).toBe(true);
    expect(f.calls.find((c) => c.cmd === "folder_is_git")?.args).toEqual({ path: "/Users/me/empty" });
    expect(f.calls.some((c) => c.cmd === "project_add")).toBe(false);
  });

  it("a core without the git check never blocks the folder", async () => {
    boot({ discover: { found: [], truncated: false } });
    await screen.findByRole("button", { name: W.folder.choose });
    fireEvent.change(screen.getByLabelText(W.folder.pathLabel), { target: { value: "/Users/me/new-app" } });
    fireEvent.click(screen.getByRole("button", { name: W.folder.usePath }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "project_add")).toBe(true));
  });

  it("the repository search failing says so in words, and the folder picker still works", async () => {
    boot({ extra: { project_discover: () => { throw { error: "io_error", detail: "the folder list could not be read" }; } } });
    expect(await screen.findByText(W.folder.failedTitle)).toBeTruthy();
    expect(screen.getByText(/the folder list could not be read/)).toBeTruthy();
    expect(document.body.textContent).not.toContain("io_error"); // the core's words, never its code
    expect(screen.getByRole("button", { name: W.folder.choose })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: W.folder.again }));
    await waitFor(() => expect(count("project_discover")).toBe(2));
  });

  it("a folder that cannot be added says so and leaves the step open", async () => {
    boot({ extra: { project_add: () => { throw { error: "refused_folder", detail: "that folder is not allowed" }; } } });
    fireEvent.click((await screen.findAllByRole("radio"))[1]);
    expect((await screen.findByText(new RegExp(W.fail.add))).textContent).toContain(W.fail.add);
    expect(isOpen(W.folder.title)).toBe(true);
  });

  it("picking a repository adds only that one, and moves to the next step that needs you", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    expect(count("project_add")).toBe(1);
    expect(f.calls.find((c) => c.cmd === "project_add")?.args).toMatchObject({ path: REPOS[0].root });
    await waitFor(() => expect(isOpen(W.claude.title)).toBe(true));
    expect(within(rowHead(W.folder.title)).getByText(W.word.pass)).toBeTruthy();
    expect(within(rowHead(W.folder.title)).getByText(project.name)).toBeTruthy();
  });
});

describe("setup: Claude Code, an obvious Sign in that turns Ready by itself", () => {
  it("signed out: one primary Sign in button that opens the login in a tab, and one sentence on why", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.claude.title)).toBe(true));
    const region = screen.getByRole("region", { name: new RegExp(W.claude.title) });
    const signIn = within(region).getByRole("button", { name: W.claude.signIn });
    expect(signIn.className).toContain("v-button--primary");
    await waitFor(() => expect(document.activeElement).toBe(signIn));
    expect(within(region).getByText(W.claude.signInWhy)).toBeTruthy();
    // The version and location are there for whoever wants them, behind Details.
    expect(within(region).getByText("2.1.323").closest("details")).not.toBeNull();
    let asked: unknown = null;
    window.addEventListener("vajra:setup-sign-in", (e) => { asked = (e as CustomEvent).detail; }, { once: true });
    fireEvent.click(signIn);
    expect(asked).toMatchObject({ id: "claude" });
  });

  it("turns Ready by itself when the sign-in tab closes: no button to press, and the step never drops back to Checking", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    await waitFor(() => expect(within(rowHead(W.claude.title)).getByText(W.claude.signedOutSummary)).toBeTruthy());
    world.login = "signed_in";
    // What the terminal dock publishes when the login CLI exits.
    act(() => { window.dispatchEvent(new CustomEvent("vajra:setup-sign-in-ended", { detail: "claude" })); });
    // While the new answer is read, the last one stays on screen.
    expect(within(rowHead(W.claude.title)).queryByText(W.checking)).toBeNull();
    await waitFor(() => expect(within(rowHead(W.claude.title)).getByText(W.claude.readySummary)).toBeTruthy());
    expect(within(rowHead(W.claude.title)).getByText(W.word.pass)).toBeTruthy();
    await waitFor(() => expect(isOpen(W.engine.title)).toBe(true));
  });

  it("not installed: says so, with its maker's steps behind Details and no command in the main path", async () => {
    boot({ claude: "manual", login: "not_installed" });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.claude.title)).toBe(true));
    expect(within(rowHead(W.claude.title)).getByText(W.claude.missingSummary)).toBeTruthy();
    expect(screen.getByText(W.claude.yourselfWhy)).toBeTruthy();
    expect(screen.getByText("https://example.com/docs").closest("details")).not.toBeNull();
  });

  it("Apple's developer tools missing: the step offers Apple's installer, one click", async () => {
    boot({ pre: { rows: GIT_MISSING, start_enabled: false }, extra: { install_dev_tools: {} } });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.claude.title)).toBe(true));
    expect(within(rowHead(W.claude.title)).getByText(W.claude.toolsSummary)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: W.claude.toolsInstall }));
    await waitFor(() => expect(count("install_dev_tools")).toBe(1));
    expect(await screen.findByText(W.claude.toolsStarted)).toBeTruthy();
  });

  it("a sign-in that could not be checked does not hold setup up, and is not shown as a pass", async () => {
    boot({ ...ALL_READY, extra: { provider_list: () => { throw { error: "io_error", detail: "no answer" }; } } });
    await pickFirstRepo();
    await screen.findByText(W.readyLine);
    const head = rowHead(W.claude.title);
    expect(within(head).getByText(W.claude.unsureWord)).toBeTruthy();
    expect(within(head).queryByText(W.word.pass)).toBeNull();
  });

  it("only another agent installed is not Claude Code: the step still needs you", async () => {
    const rows = [setupRow("claude", "Claude Code", "manual", null), setupRow("gemini", "Gemini CLI", "installed", "0.67.0")];
    boot({ ...ALL_READY, extra: { setup_list: () => ({ schema: "vajra.harness_setup/1", engine: engineRow(true), rows }) } });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.claude.title)).toBe(true));
    expect(within(rowHead(W.claude.title)).getByText(W.word.warn)).toBeTruthy();
    expect(screen.queryByText(W.readyLine)).toBeNull();
  });
});

describe("setup: the engine, safety and agents steps", () => {
  it("engine: ONE click installs. The plan is read for you, the button is primary, and the command and hash are behind Details", async () => {
    boot({ extra: { setup_consent: { schema: "vajra.setup_consent/1", token: "t".repeat(32) }, setup_run: { schema: "vajra.setup_run/1", report: { outcome: "installed", reason: null, exit: 0, backup: null, version: "0.6.2" } } } });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.engine.title)).toBe(true));
    const region = screen.getByRole("region", { name: new RegExp(W.engine.title) });
    // No "Plan the engine install" step in the way: the plan is already read.
    const install = await within(region).findByRole("button", { name: S.setup.engineVerb.fresh });
    expect(install.className).toContain("v-button--primary");
    expect(screen.queryByRole("button", { name: S.setup.enginePlan })).toBeNull();
    expect(within(region).getByText(W.engine.why)).toBeTruthy();
    // What it adds, in one sentence; everything exact is one disclosure away, there before the click.
    expect(within(region).getByText(S.setup.guidedAdds(2, 1))).toBeTruthy();
    for (const exact of ["ab".repeat(32), "/bin/bash /Users/me/.claude/skills/vajra/scripts/install.sh --no-hooks", "arjuna.md, bhima.md", "spec"]) {
      expect(within(region).getByText(exact).closest("details")).not.toBeNull();
    }
    expect(f.calls.some((c) => c.cmd === "setup_consent" || c.cmd === "setup_run")).toBe(false);
    world.engine = engineRow(true, { one_click: false });
    world.sandbox = SBX_OFF;
    fireEvent.click(install);
    await waitFor(() => expect(count("setup_run")).toBe(1));
    // The consent is for exactly the plan that was shown.
    expect(f.calls.find((c) => c.cmd === "setup_consent")?.args).toEqual({ id: "engine", hash: "cd".repeat(32) });
    // The step turns Ready by itself and retains the report until the user moves.
    await waitFor(() => expect(within(rowHead(W.engine.title)).getByText(W.word.pass)).toBeTruthy());
    expect(isOpen(W.engine.title)).toBe(true);
    expect(isOpen(W.safety.title)).toBe(false);
    await waitFor(() => expect(within(rowHead(W.safety.title)).getByText(W.safety.offSummary)).toBeTruthy());
    expect(screen.queryByText(W.readyLine)).toBeNull();
    const version = S.setup.doneVersion(W.engine.title, "0.6.2");
    expect(await within(region).findByText(version)).toBeTruthy();
    fireEvent.click(rowHead(W.safety.title));
    await waitFor(() => expect(isOpen(W.safety.title)).toBe(true));
    expect(screen.queryByText(version)).toBeNull();
  });

  it("does not reopen the Engine sheet when an install finishes after the user opens Safety", async () => {
    const result = { report: { outcome: "installed", reason: null, exit: 0, version: "0.6.2" } };
    let finish!: (value: typeof result) => void;
    const run = new Promise<typeof result>((resolve) => { finish = resolve; });
    boot({ extra: { setup_consent: { token: "t".repeat(32) }, setup_run: () => run } });
    await pickFirstRepo();
    fireEvent.click(await screen.findByRole("button", { name: S.setup.engineVerb.fresh }));
    await waitFor(() => expect(count("setup_run")).toBe(1));
    fireEvent.click(rowHead(W.safety.title));
    expect(isOpen(W.safety.title)).toBe(true);
    expect(isOpen(W.engine.title)).toBe(false);
    world.engine = engineRow(true, { one_click: false });
    world.sandbox = SBX_OFF;
    finish(result);
    await waitFor(() => expect(within(rowHead(W.engine.title)).getByText(W.word.pass)).toBeTruthy());
    expect(isOpen(W.engine.title)).toBe(false);
    expect(isOpen(W.safety.title)).toBe(true);
  });

  it("engine, a build that cannot install it: says so, and the Terminal way is behind Details, never a step to follow", async () => {
    boot({ engine: engineRow(false, { one_click: false }) });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.engine.title)).toBe(true));
    expect(screen.getByText(W.engine.cannotInstall)).toBeTruthy();
    const line = screen.getByLabelText(W.engine.lines);
    expect(line.textContent).toBe(BUNDLED);
    expect(line.closest("details")).not.toBeNull();
    expect(line.closest("details")!.open).toBe(false);
    expect(screen.getByText(W.engine.changes.bundled)).toBeTruthy();
  });

  it("engine with a leftover folder: a plain message and no line that could only fail", async () => {
    boot({ engine: engineRow(false, { one_click: false, command: "", reason: "leftover_folder", line: null }) });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.engine.title)).toBe(true));
    expect(screen.getByText(W.engine.leftover)).toBeTruthy();
    expect(screen.queryByLabelText(W.engine.lines)).toBeNull();
  });

  it("engine with no checked copy in the app: a plain message and no line that could only fail", async () => {
    boot({ engine: engineRow(false, { one_click: false, command: "", reason: "no_bundled_engine", line: null }) });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.engine.title)).toBe(true));
    expect(screen.getByText(W.engine.noBundle)).toBeTruthy();
    expect(screen.queryByLabelText(W.engine.lines)).toBeNull();
  });

  it("a line of unknown kind is never shown: its small print could not say what it does", () => {
    const r = parseSetupList({ schema: "vajra.harness_setup/1", rows: [], engine: { installed: false, command: "bash ~/.claude/skills/vajra/scripts/install.sh", state: "missing", one_click: false, reason: null, line: "magic" } });
    expect(r.ok && r.value.engine).toMatchObject({ command: "", line: null });
  });

  it("requires the sandbox for Setup even when the guard passes", async () => {
    boot({ engine: engineRow(true), sandbox: SBX_OFF });
    await pickFirstRepo();
    const head = rowHead(W.safety.title);
    await waitFor(() => expect(within(head).getByText(W.safety.offSummary)).toBeTruthy());
    expect(within(head).getByText(W.word.warn)).toBeTruthy();
    expect(screen.getByText(W.progress(4))).toBeTruthy();
    expect(screen.queryByText(W.readyLine)).toBeNull();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    // Open, it says what it adds and the honest proof wording until it is on.
    await openSafety();
    expect(screen.getByText(W.safety.offWhy)).toBeTruthy();
    expect(W.safety.offWhy).toContain("guarded, not yet sandboxed");
  });

  it("safety: the exact change is shown at once with its Apply button, and nothing is written before the click", async () => {
    boot({ engine: engineRow(true), sandbox: SBX_OFF });
    await pickFirstRepo();
    await openSafety();
    expect(within(rowHead(W.safety.title)).getByText(W.safety.offSummary)).toBeTruthy();
    expect(screen.getByText(W.safety.offWhy)).toBeTruthy();
    expect((await screen.findByLabelText(S.sandbox.diffLabel)).textContent).toContain("VajraDesktop");
    expect(screen.getByRole("button", { name: S.sandbox.apply })).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "sandbox_consent" || c.cmd === "sandbox_apply")).toBe(false);
  });

  it("sandbox: the row shows how an interrupted change ended, from the first plan only", async () => {
    let first = true;
    const plan = { schema: "vajra.sandbox_plan/1", busy: false, plan: { settings: "/Users/me/.claude/settings.json", policy: "/Users/me/.claude/skills/vajra/config/sandbox.json", exists: true, changes: [], hash: "ef".repeat(32) } };
    boot({ engine: engineRow(true), extra: {
      sandbox_plan: () => {
        const was = first;
        first = false;
        return was ? { ...plan, recovered: { outcome: "rolled_back", reason: "recovered", backup: null, doctor: { active: false, hooks: false, lines: [] } } } : plan;
      },
    } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await waitFor(() => expect(within(rowHead(W.safety.title)).getByText(W.safety.recoveredUndone)).toBeTruthy());
    await openSafety();
    expect(await screen.findByText(S.sandbox.recovered)).toBeTruthy();
    expect(screen.getByText(S.sandbox.outcome.rolled_back)).toBeTruthy();
  });

  it("sandbox: a broken recovery reads on the closed row, never On, though nothing is left to change", async () => {
    let first = true;
    const plan = { schema: "vajra.sandbox_plan/1", busy: false, plan: { settings: "/Users/me/.claude/settings.json", policy: "/Users/me/.claude/skills/vajra/config/sandbox.json", exists: true, changes: [], hash: "ef".repeat(32) } };
    boot({ engine: engineRow(true), extra: {
      sandbox_plan: () => {
        const was = first;
        first = false;
        return was ? { ...plan, recovered: { outcome: "broken", reason: "recovered", backup: "/b.json", doctor: { active: false, hooks: false, lines: [] } } } : plan;
      },
    } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    const head = rowHead(W.safety.title);
    await waitFor(() => expect(within(head).getByText(W.word.fail)).toBeTruthy());
    expect(within(head).getByText(W.safety.recoveredBroken)).toBeTruthy();
    expect(within(head).queryByText(W.safety.onSummary)).toBeNull();
    fireEvent.click(head);
    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(within(head).getByText(W.safety.recoveredBroken)).toBeTruthy();
  });

  it("sandbox: a later successful apply supersedes a retained recovery failure", async () => {
    let calls = 0;
    let applied = false;
    const plan = { schema: "vajra.sandbox_plan/1", busy: false, plan: { settings: "/Users/me/.claude/settings.json", policy: "/Users/me/.claude/skills/vajra/config/sandbox.json", exists: true, changes: [{ path: "sandbox.enabled", op: "set", before: false, after: true }], hash: "ef".repeat(32) } };
    boot({ engine: engineRow(true), extra: {
      sandbox_plan: () => {
        calls += 1;
        if (applied) return { ...plan, plan: { ...plan.plan, changes: [] } };
        return calls === 1 ? { ...plan, recovered: { outcome: "rolled_back", reason: "recovered", backup: null, doctor: { active: false, hooks: false, lines: [] } } } : plan;
      },
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => { applied = true; return { outcome: "applied", reason: null, backup: null, doctor: { active: true, hooks: true, lines: [] } }; },
    } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    const head = rowHead(W.safety.title);
    await waitFor(() => expect(within(head).getByText(W.safety.recoveredUndone)).toBeTruthy());
    await openSafety();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    await waitFor(() => expect(within(head).getByText(W.safety.onSummary)).toBeTruthy());
    expect(within(head).queryByText(W.safety.recoveredUndone)).toBeNull();
    expect(screen.queryByText(S.sandbox.recovered)).toBeNull();
    expect(screen.getByText(S.sandbox.outcome.applied)).toBeTruthy();
  });

  // Both flows require the apply's result to stay visible once safety becomes Ready.
  it("safety: after Apply the step reads On, stays open, and the apply's result stays readable", async () => {
    let applied = false;
    boot({ engine: engineRow(true), extra: {
      sandbox_plan: () => (applied ? SBX_ON : SBX_OFF),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => { applied = true; return { outcome: "applied", reason: null, backup: null, doctor: { active: true, lines: ["PASS  x (denyWrite active)"] } }; },
    } });
    await pickFirstRepo();
    await openSafety();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    await waitFor(() => expect(within(rowHead(W.safety.title)).getByText(W.safety.onSummary)).toBeTruthy());
    expect(isOpen(W.safety.title)).toBe(true);
    expect(screen.getByText(S.sandbox.outcome.applied)).toBeTruthy();
    expect(screen.getByText(S.sandbox.restart)).toBeTruthy();
    // G1 (vajra-87): applied, it no longer reads like a change to approve. No Apply button and no sheet title; the change
    // and the check's lines are under a closed "What changed".
    expect(screen.queryByRole("button", { name: S.sandbox.apply })).toBeNull();
    expect(screen.queryByText(S.sandbox.sheetTitle)).toBeNull();
    const what = screen.getByText(W.safety.appliedDetails).closest("details")!;
    expect(what.open).toBe(false);
    expect(within(what).getByLabelText(S.sandbox.doctorLines).textContent).toContain("denyWrite active");
    expect(within(what).getByLabelText(S.sandbox.diffLabel).textContent).toContain("VajraDesktop");
    expect(await screen.findByText(W.readyLine)).toBeTruthy();
  });

  it("safety (L9): a kept external save makes the plan read On, but the broken apply keeps the step from Ready", async () => {
    let applied = false;
    boot({ engine: engineRow(true), extra: {
      // The owner's own save already holds Vajra's rules: the next plan has nothing left to change.
      sandbox_plan: () => (applied ? SBX_ON : SBX_OFF),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => { applied = true; return { outcome: "broken", reason: "settings_changed", backup: "/b.json", doctor: null }; },
    } });
    await pickFirstRepo();
    await openSafety();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    await waitFor(() => expect(within(rowHead(W.safety.title)).getByText(W.safety.applyBroken)).toBeTruthy());
    expect(within(rowHead(W.safety.title)).queryByText(W.safety.onSummary)).toBeNull();
    // A change that could be neither confirmed nor undone leaves the settings file unknown: that one still needs you.
    expect(screen.queryByText(W.readyLine)).toBeNull();
  });

  it("safety (codex-335): after a retained broken apply the empty plan offers the check again, and a pass clears it", async () => {
    let applied = 0;
    boot({ engine: engineRow(true), extra: {
      sandbox_plan: () => (applied > 0 ? SBX_ON : SBX_OFF),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => {
        applied += 1;
        return applied === 1
          ? { outcome: "broken", reason: "settings_changed", backup: "/b.json", doctor: null }
          : { outcome: "applied", reason: "nothing_to_change", backup: null, doctor: { active: true, hooks: true, lines: ["PASS  x (denyWrite active)"] } };
      },
    } });
    await pickFirstRepo();
    await openSafety();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    await waitFor(() => expect(within(rowHead(W.safety.title)).getByText(W.safety.applyBroken)).toBeTruthy());
    // Read the plan again: nothing left to write, so the only way forward is to run the check again.
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.review }));
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.verify }));
    await waitFor(() => expect(within(rowHead(W.safety.title)).getByText(W.safety.onSummary)).toBeTruthy());
    expect(applied).toBe(2);
    expect(await screen.findByText(W.readyLine)).toBeTruthy();
  });

  it.each(["disabled", "unread"] as const)("waits for the required hooks row when linked settings are %s", async (outcome) => {
    let reply!: (value: unknown) => void;
    let fail!: (error: Error) => void;
    boot({ engine: engineRow(true), sandbox: { schema: "vajra.sandbox_plan/1", manual: "settings_link" }, extra: {
      preflight: () => new Promise((resolve, reject) => { reply = resolve; fail = reject; }),
    } });
    await pickFirstRepo();
    await waitFor(() => expect(reply).toBeTypeOf("function"));
    const safety = () => within(rowHead(W.safety.title));
    expect(safety().getByText(W.checking)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    await act(async () => {
      if (outcome === "disabled") reply({ rows: [...GIT_OK.slice(0, 2), HOOKS_OFF], start_enabled: false });
      else fail(new Error("preflight unavailable"));
    });
    expect(await safety().findByText(outcome === "disabled" ? W.safety.guardOffSummary : W.unread)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
  });

  it.each([true, false])("blocks Setup on an unread sandbox preview with guard readiness %s", async (guardReady) => {
    boot({ ...ALL_READY, pre: { rows: guardReady ? GIT_OK : [...GIT_OK.slice(0, 2), { ...HOOKS_OFF, checked: false }], start_enabled: guardReady },
      extra: { sandbox_plan: () => Promise.reject(new Error("preview unavailable")) } });
    await pickFirstRepo();
    if (guardReady) {
      expect(await within(rowHead(W.safety.title)).findByText(W.safety.previewUnread)).toBeTruthy();
      expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
      expect(screen.getByRole("button", { name: W.retry })).toBeTruthy();
    } else {
      expect(await screen.findByText(W.safety.guardUnread)).toBeTruthy();
      expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    }
  });

  it.each([
    { guardReady: true, unread: false, missingHooks: false },
    { guardReady: true, unread: false, missingHooks: true },
    { guardReady: false, unread: false, missingHooks: false },
    { guardReady: false, unread: true, missingHooks: false },
  ])("handles missing engine assets with guard readiness $guardReady, unread hooks $unread, and missing hook files $missingHooks", async ({ guardReady, unread, missingHooks }) => {
    const repair = { ...SBX_OFF, plan: { ...SBX_OFF.plan, changes: [
      { block: "hooks", path: "hooks.PreToolUse", op: "set", after: [] },
    ] } };
    let repaired = guardReady;
    boot({ ...ALL_READY, extra: {
      preflight: () => ({ rows: repaired ? GIT_OK : [...GIT_OK.slice(0, 2), { ...HOOKS_OFF, checked: !unread }], start_enabled: repaired }),
      sandbox_plan: (args?: Record<string, unknown>) => args?.guardOnly && !missingHooks ? (repaired ? SBX_ON : repair) : SBX_NO_ENGINE,
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => {
        repaired = true;
        return { outcome: "applied", doctor: { active: false, hooks: true } };
      },
    } });
    await pickFirstRepo();
    if (!guardReady) {
      expect(await within(rowHead(W.safety.title)).findByText(W.safety.guardOffSummary)).toBeTruthy();
      expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
      fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
      expect(f.calls.some((call) => call.cmd === "sandbox_plan" && call.args?.guardOnly && call.args?.projectId === P)).toBe(true);
    }
    expect(await within(rowHead(W.safety.title)).findByText(W.safety.previewUnread)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    if (!guardReady) {
      expect(f.calls.find((call) => call.cmd === "sandbox_apply")?.args?.projectId).toBe(P);
      fireEvent.click(await screen.findByRole("button", { name: W.safety.reviewSandbox }));
    }
    expect(await screen.findByText(W.safety.missingAssets)).toBeTruthy();
    expect(screen.getByRole("button", { name: W.retry })).toBeTruthy();
  });

  it("waits for the selected project's guard-only preview before marking Setup complete", async () => {
    let reply!: (answer: unknown) => void;
    const guardPreview = new Promise((resolve) => { reply = resolve; });
    boot({ ...ALL_READY, extra: {
      sandbox_plan: (args?: Record<string, unknown>) => args?.guardOnly
        ? (args.projectId === P ? guardPreview : SBX_ON)
        : SBX_NO_ENGINE,
    } });
    await pickFirstRepo();
    await waitFor(() => expect(f.calls.some((call) => call.cmd === "sandbox_plan" && call.args?.guardOnly && call.args?.projectId === P)).toBe(true));
    expect(within(rowHead(W.safety.title)).getByText(W.checking)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();
    await act(async () => reply({ ...SBX_ON, plan: { ...SBX_ON.plan, changes: [
      { block: "hooks", path: "hooks.PostToolUse", op: "set", after: [] },
    ] } }));
    expect(await within(rowHead(W.safety.title)).findByText(W.safety.guardOffSummary)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();
  });

  it.each(["Settings", "Director-General"] as const)("clears Setup's stale interruption after %s finishes recovery", async (view) => {
    const preview = view === "Settings" ? SBX_ON : SBX_OFF;
    let recovery: "interrupted" | "finish" | "done" = "interrupted";
    let interruptedReported = false;
    let finishSetupPreview: (() => void) | undefined;
    const backup = "/data/sandbox-backups/settings-7.json";
    boot({ ...ALL_READY, extra: {
      ask_lead: () => { throw { error: "lead_guard_missing", detail: "The sandbox is off.", action: "enable_sandbox" }; },
      sandbox_plan: () => {
        if (recovery === "finish") {
          recovery = "done";
          return { ...preview, recovery_pending: false, recovered: { outcome: "applied", reason: "recovered" } };
        }
        if (recovery === "done" && !finishSetupPreview) {
          return new Promise((resolve) => { finishSetupPreview = () => resolve({ ...preview, recovery_pending: false }); });
        }
        if (recovery === "done") return { ...preview, recovery_pending: false };
        const recovered = interruptedReported ? undefined : { outcome: "broken", reason: "doctor_interrupted", backup };
        interruptedReported = true;
        return { ...preview, recovery_pending: true, recovered };
      },
    } });
    await pickFirstRepo();
    expect(await screen.findByText(S.sandbox.doctorInterrupted)).toBeTruthy();
    expect(screen.getByText(S.sandbox.backup(backup))).toBeTruthy();
    expect(screen.getByText(S.sandbox.restoreInterrupted)).toBeTruthy();
    await focusWindow();
    expect(screen.getByText(S.sandbox.backup(backup))).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    recovery = "finish";
    if (view === "Settings") {
      goto(`#/p/${P}/settings`);
      const panel = await screen.findByRole("region", { name: S.sandbox.title });
      expect(await within(panel).findByText(S.sandbox.outcome.applied)).toBeTruthy();
    } else {
      goto(`#/p/${P}/orch`);
      fireEvent.change(await screen.findByRole("textbox", { name: S.dg.ask }), { target: { value: "Plan the next run" } });
      fireEvent.click(screen.getByRole("button", { name: S.dg.send }));
      fireEvent.click(await screen.findByRole("button", { name: S.sandbox.turnOn }));
      expect(await screen.findByRole("button", { name: S.sandbox.apply })).toBeTruthy();
    }
    goto(`#/p/${P}/launch?setup=1`);
    expect(await screen.findByText(W.safety.recoveryPendingWhy)).toBeTruthy();
    expect(screen.queryByText(S.sandbox.restoreInterrupted)).toBeNull();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    await waitFor(() => expect(finishSetupPreview).toBeTypeOf("function"));
    await act(async () => finishSetupPreview?.());
    expect(await screen.findByRole("button", { name: view === "Settings" ? W.goChat : S.sandbox.apply })).toBeTruthy();
    expect(screen.queryByText(S.sandbox.doctorInterrupted)).toBeNull();
    expect(screen.queryByText(S.sandbox.restoreInterrupted)).toBeNull();
  });

  it("clears an interrupted recovery blocker after a newer settings save", async () => {
    let superseded = false;
    boot({ ...ALL_READY, extra: {
      sandbox_plan: () => ({
        ...SBX_ON,
        recovered: superseded ? { outcome: "rolled_back", reason: "settings_changed" }
          : { outcome: "broken", reason: "doctor_interrupted" },
      }),
    } });
    await pickFirstRepo();
    expect(await screen.findByText(S.sandbox.doctorInterrupted)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    superseded = true;
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(screen.queryByText(S.sandbox.doctorInterrupted)).toBeNull();
  });

  it("clears a pending repair when fresh guard checks verify linked settings", async () => {
    let linked = false;
    const repair = { ...SBX_OFF, plan: { ...SBX_OFF.plan, changes: [
      { block: "hooks", path: "hooks.PreToolUse", op: "set", after: [] },
    ] } };
    boot({ ...ALL_READY, extra: { sandbox_plan: () => linked ? { schema: "vajra.sandbox_plan/1", manual: "settings_link" } : repair } });
    await pickFirstRepo();
    expect(await within(rowHead(W.safety.title)).findByText(W.safety.guardOffSummary)).toBeTruthy();
    linked = true;
    await focusWindow();
    expect(await screen.findByText(S.sandbox.manual.settings_link)).toBeTruthy();
    expect(within(rowHead(W.safety.title)).queryByText(W.safety.guardOffSummary)).toBeNull();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(count("sandbox_apply")).toBe(0);
  });

  it.each([true, false])("ignores the overridden user hook toggle while preserving matcher repair %s", async (matcherRepair) => {
    const changes = [{ block: "hooks", path: "disableAllHooks", op: "set", before: true, after: false }];
    if (matcherRepair) changes.push({ block: "hooks", path: "hooks.PreToolUse", op: "set", before: true, after: false });
    boot({ ...ALL_READY, pre: { rows: [...GIT_OK.slice(0, 2), { ...HOOKS_OK, hooks_enabled_override: true }], start_enabled: true },
      sandbox: { ...SBX_ON, plan: { ...SBX_ON.plan, changes } } });
    await pickFirstRepo();
    if (matcherRepair) {
      expect(await within(rowHead(W.safety.title)).findByText(W.safety.guardOffSummary)).toBeTruthy();
      await waitFor(() => expect(f.calls.some((call) => call.cmd === "sandbox_plan" && call.args?.guardOnly === true && call.args?.projectId === P)).toBe(true));
      expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    } else {
      expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    }
  });

  it("keeps a confirmed guard repair required when a preview refresh fails", async () => {
    const repair = { ...SBX_OFF, plan: { ...SBX_OFF.plan, changes: [
      { block: "hooks", path: "hooks.PreToolUse", op: "set", after: [] },
    ] } };
    let failPreview = false;
    boot({ ...ALL_READY, extra: { sandbox_plan: () => failPreview
      ? Promise.reject(new Error("preview unavailable"))
      : repair } });
    await pickFirstRepo();
    const safety = () => within(rowHead(W.safety.title));
    expect(await safety().findByText(W.safety.guardOffSummary)).toBeTruthy();
    const previews = count("sandbox_plan");
    failPreview = true;
    await focusWindow();
    await waitFor(() => expect(count("sandbox_plan")).toBeGreaterThan(previews));
    expect(safety().getByText(W.safety.guardOffSummary)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
  });

  it("checks the selected project's hook override and refreshes Safety after a manual fix", async () => {
    let repaired = false;
    const detail = "The project's settings.local.json sets disableAllHooks to true.";
    boot({ ...ALL_READY, extra: {
      preflight: (args?: Record<string, unknown>) => {
        const blocked = args?.projectId === P && !repaired;
        return { rows: blocked ? [...GIT_OK.slice(0, 2), { ...HOOKS_OFF, detail, fix_reason: "project_hook_settings" }] : GIT_OK, start_enabled: !blocked };
      },
    } });
    await pickFirstRepo();
    expect(await screen.findByText(detail)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(screen.queryByRole("button", { name: S.sandbox.apply })).toBeNull();
    repaired = true;
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
  });

  it("rechecks failed hooks when a concurrent repair leaves the guard-only preview empty", async () => {
    let repaired = false;
    boot({ ...ALL_READY, extra: {
      preflight: () => ({ rows: repaired ? GIT_OK : [...GIT_OK.slice(0, 2), HOOKS_OFF], start_enabled: repaired }),
      sandbox_plan: () => SBX_ON,
    } });
    await pickFirstRepo();
    expect(await screen.findByText(S.sandbox.guardAlready)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(screen.queryByRole("button", { name: S.sandbox.verify })).toBeNull();
    repaired = true;
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(count("sandbox_apply")).toBe(0);
  });

  it.each(["completed recovery", "no journal"] as const)("refreshes the current project when a superseded preview settles with %s", async (scenario) => {
    const other = { ...project, id: "p_01JC5X8Z3A9K2M4N6P7Q8R9S1T", name: "billing-api", root: REPOS[1].root };
    let checking: unknown;
    let finish!: (value: unknown) => void;
    let olderFinished = false;
    let finishCurrent!: (value: unknown) => void;
    boot({ ...ALL_READY, listed: true, extra: {
      project_list: { projects: [project, other], skipped: 0, truncated: false },
      preflight: (args?: Record<string, unknown>) => {
        checking = args?.projectId;
        return { rows: GIT_OK, start_enabled: true };
      },
      sandbox_plan: () => checking === P
        ? new Promise((resolve) => { finish = resolve; })
        : olderFinished ? new Promise((resolve) => { finishCurrent = resolve; })
        : { ...SBX_ON, recovery_pending: scenario === "no journal" ? null : true },
    } }, `#/p/${P}/launch?setup=1`);
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    goto(`#/p/${other.id}/launch?setup=1`);
    expect(await screen.findByText(W.safety.recoveryPendingWhy)).toBeTruthy();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();
    const previews = count("sandbox_plan");
    olderFinished = true;
    await act(async () => {
      finish({ ...SBX_OFF, recovery_pending: false,
        ...(scenario === "completed recovery" ? { recovered: { outcome: "applied", reason: "recovered", guard_only: true } } : {}),
      });
    });
    await waitFor(() => expect(finishCurrent).toBeTypeOf("function"));
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();
    await act(async () => { finishCurrent({ ...SBX_ON, recovery_pending: false }); });
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(count("sandbox_plan")).toBe(previews + 1);
    expect(f.calls.filter(({ cmd }) => cmd === "preflight").at(-1)?.args?.projectId).toBe(other.id);
  });

  it("offers guard-only Verify after manually fixing hooks following a recovery rollback", async () => {
    let verified = false;
    boot({ ...ALL_READY, extra: {
      sandbox_plan: () => verified ? SBX_ON : {
        ...SBX_ON, recovery_pending: false, recovered: { outcome: "rolled_back", reason: "recovered", guard_only: true },
      },
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => {
        verified = true;
        return { outcome: "applied", reason: "nothing_to_change", guard_only: true };
      },
    } });
    await pickFirstRepo();
    await openSafety();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.verify }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(f.calls.find(({ cmd }) => cmd === "sandbox_apply")?.args).toMatchObject({ guardOnly: true, projectId: P });
  });

  it("keeps Setup incomplete when a project switches during guard Apply and the write rolls back", async () => {
    const other = { ...project, id: "p_01JC5X8Z3A9K2M4N6P7Q8R9S1T", name: "billing-api", root: REPOS[1].root };
    const repair = { ...SBX_ON, plan: { ...SBX_ON.plan, changes: [
      { block: "hooks", path: "hooks.PreToolUse", op: "set", after: [] },
    ] } };
    let written = false;
    let pending: boolean | null = false;
    let releasePreflight: (() => void) | undefined;
    let delayPreflight = false;
    let finish!: (result: unknown) => void;
    boot({ ...ALL_READY, listed: true, extra: {
      project_list: { projects: [project, other], skipped: 0, truncated: false },
      preflight: () => {
        const answer = { rows: written ? GIT_OK : [...GIT_OK.slice(0, 2), HOOKS_OFF], start_enabled: written };
        if (!delayPreflight) return answer;
        delayPreflight = false;
        return new Promise((resolve) => { releasePreflight = () => resolve(answer); });
      },
      sandbox_plan: () => ({ ...(written ? SBX_ON : repair), recovery_pending: pending }),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => {
        written = true;
        pending = true;
        return new Promise((resolve) => { finish = resolve; });
      },
    } }, `#/p/${P}/launch?setup=1`);
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    pending = null;
    goto(`#/p/${other.id}/launch?setup=1`);
    expect(await screen.findByText(W.safety.recoveryPendingWhy)).toBeTruthy();
    expect(f.calls.some((call) => call.cmd === "preflight" && call.args?.projectId === other.id)).toBe(true);
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();

    pending = true;
    delayPreflight = true;
    const previews = count("sandbox_plan");
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    await waitFor(() => expect(count("sandbox_plan")).toBeGreaterThan(previews));
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();

    await waitFor(() => expect(releasePreflight).toBeTypeOf("function"));
    const pendingPreviews = count("sandbox_plan");
    written = false;
    pending = false;
    await act(async () => { finish({ outcome: "rolled_back", reason: "doctor_failed", guard_only: true }); });
    expect(count("sandbox_plan")).toBe(pendingPreviews);
    await act(async () => { releasePreflight?.(); });
    expect(await screen.findByRole("button", { name: S.sandbox.apply })).toBeTruthy();
    expect(f.calls.filter((call) => call.cmd === "preflight").at(-1)?.args?.projectId).toBe(other.id);
    expect(screen.queryByText(W.safety.recoveryPendingWhy)).toBeNull();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();
  });

  it("shows how to recover an interrupted first settings write in Setup", async () => {
    let movedAside = false;
    boot({ ...ALL_READY, extra: {
      sandbox_plan: () => movedAside ? { ...SBX_OFF, recovery_pending: false, recovered: { outcome: "rolled_back", reason: "settings_changed" } }
        : { ...SBX_ON, recovery_pending: true, recovered: { outcome: "broken", reason: "doctor_interrupted", created_settings: true } },
    } });
    await pickFirstRepo();
    expect(await screen.findByText(S.sandbox.moveCreatedSettings)).toBeTruthy();
    expect(screen.queryByText(S.sandbox.restoreInterrupted)).toBeNull();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    movedAside = true;
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: S.sandbox.apply })).toBeTruthy();
    expect(screen.queryByText(S.sandbox.moveCreatedSettings)).toBeNull();
    expect(count("sandbox_apply")).toBe(0);
  });

  it("keeps the normal Launch route in Setup after recovery is interrupted on restart", async () => {
    let interrupted = true;
    const backup = "/data/sandbox-backups/settings-7.json";
    boot({ ...ALL_READY, listed: true, extra: {
      sandbox_plan: () => ({ ...SBX_ON, recovery_pending: interrupted, recovered: interrupted
        ? { outcome: "broken", reason: "doctor_interrupted", backup, guard_only: true }
        : { outcome: "applied", reason: "recovered", guard_only: true } }),
    } }, `#/p/${P}/launch`);
    expect(await screen.findByText(S.sandbox.doctorInterrupted)).toBeTruthy();
    await act(() => refreshFacts());
    expect(screen.getByRole("heading", { name: W.title })).toBeTruthy();
    expect(screen.getByText(S.sandbox.backup(backup))).toBeTruthy();
    expect(screen.getByText(S.sandbox.restoreInterrupted)).toBeTruthy();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();

    interrupted = false;
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(screen.queryByText(S.sandbox.doctorInterrupted)).toBeNull();
  });

  it("keeps cold-start Setup pending until a busy guard recovery finishes", async () => {
    let pending: boolean | undefined = true;
    boot({ ...ALL_READY, extra: {
      sandbox_plan: () => ({ ...SBX_ON, busy: pending === true, recovery_pending: pending,
        ...(pending === false ? { recovered: { outcome: "applied", reason: "recovered", guard_only: true } } : {}) }),
    } });
    await pickFirstRepo();
    expect(await screen.findByText(W.safety.recoveryPendingWhy)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();

    pending = undefined;
    await act(() => refreshFacts());
    expect(screen.getByText(W.safety.recoveryPendingWhy)).toBeTruthy();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();

    pending = false;
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(screen.queryByText(W.safety.recoveryPendingWhy)).toBeNull();
    expect(window.localStorage.getItem("vajra.setup.done")).toBe("1");
  });

  it("verifies an empty guard-only plan after broken crash recovery with the sandbox off", async () => {
    let recovered = false;
    boot({ ...ALL_READY, extra: {
      preflight: { rows: [...GIT_OK, { name: "sandbox", ok: false, checked: true, advisory: true, detail: "Off.", fix: "" }], start_enabled: true },
      sandbox_plan: (args?: Record<string, unknown>) => {
        if (args?.guardOnly) return SBX_ON;
        if (recovered) return SBX_OFF;
        recovered = true;
        return { ...SBX_OFF, recovered: { outcome: "broken", reason: "not_ours", guard_only: true } };
      },
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: { outcome: "applied", reason: "nothing_to_change", doctor: { active: false, hooks: true } },
    } });
    await pickFirstRepo();
    await openSafety();
    const verify = await screen.findByRole("button", { name: S.sandbox.verify });
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(screen.queryByRole("button", { name: S.sandbox.apply })).toBeNull();
    fireEvent.click(verify);
    expect(await screen.findByRole("button", { name: W.safety.reviewSandbox })).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(f.calls.find((call) => call.cmd === "sandbox_apply")?.args?.guardOnly).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: W.safety.reviewSandbox }));
    expect(await screen.findByRole("button", { name: S.sandbox.apply })).toBeTruthy();
  });

  it.each([true, false])("shows a repair detail for unread hooks with a manual plan %s", async (manual) => {
    const detail = "FAIL: Claude Code settings contain invalid JSON";
    let repaired = false;
    boot({ ...ALL_READY, extra: {
      preflight: () => repaired ? { rows: GIT_OK, start_enabled: true } : {
        rows: [...GIT_OK.slice(0, 2), { ...HOOKS_OFF, checked: false }, { name: "vajra doctor", ok: false, detail, fix: "" }],
        start_enabled: false,
      },
      sandbox_plan: () => manual && !repaired ? { schema: "vajra.sandbox_plan/1", manual: "settings_unreadable" } : SBX_ON,
    } });
    await pickFirstRepo();
    expect(await screen.findByText(manual ? S.sandbox.manual.settings_unreadable : detail)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    repaired = true;
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
  });

  it.each(["IPC failure", "doctor timeout", "oversized project settings", "oversized user settings"])("retries an unread guard check from Safety after %s with the sandbox on", async (failure) => {
    let recovered = false;
    const detail = "Could not read the settings. The file is larger than 1 MiB.";
    const oversized = failure.startsWith("oversized");
    const hooks = oversized
      ? { ...HOOKS_OFF, checked: false, fix_reason: failure.includes("project") ? "project_hook_settings_unread" : "user_hook_settings_unread", detail }
      : { ...HOOKS_OFF, checked: false };
    boot({ ...ALL_READY, extra: { preflight: () => recovered
      ? { rows: GIT_OK, start_enabled: true }
      : failure === "IPC failure"
        ? Promise.reject(new Error("preflight unavailable"))
        : { rows: [...GIT_OK.slice(0, 2), hooks, {
          name: "vajra doctor", ok: false, checked: true, detail: "timed out", fix: "/vajra doctor",
        }], start_enabled: false } } });
    await pickFirstRepo();
    expect(await screen.findByText(W.safety.guardUnread)).toBeTruthy();
    if (oversized) expect(screen.getByText(detail)).toBeTruthy();
    expect(screen.queryByText(W.safety.onWhy)).toBeNull();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    recovered = true;
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
  });

  it("offers the current guard-only repair after an older full sandbox rollback", async () => {
    const hooks = { block: "hooks", path: "hooks.PreToolUse", op: "set", after: [] };
    const guard = { ...SBX_OFF, plan: { ...SBX_OFF.plan, changes: [hooks] } };
    let rolledBack = false;
    boot({ engine: engineRow(true), extra: {
      preflight: () => ({ rows: rolledBack ? [...GIT_OK.slice(0, 2), HOOKS_OFF] : GIT_OK, start_enabled: !rolledBack }),
      sandbox_plan: (args?: Record<string, unknown>) => args?.guardOnly ? guard : SBX_OFF,
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => {
        rolledBack = true;
        return { outcome: "rolled_back", reason: "not_active", backup: "/b.json", doctor: null };
      },
    } });
    await pickFirstRepo();
    await openSafety();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    expect(await screen.findByText(S.sandbox.guardTitle)).toBeTruthy();
    expect(await screen.findByText(W.safety.guardOffWhy)).toBeTruthy();
    expect(f.calls.filter(({ cmd }) => cmd === "sandbox_apply").map(({ args }) => args?.guardOnly)).toEqual([undefined]);
    expect(f.calls.filter(({ cmd }) => cmd === "sandbox_plan").at(-1)?.args?.guardOnly).toBe(true);
  });

  it.each([
    ["guard", "preflight"],
    ["full", "preflight"],
    ["full", "preview"],
  ] as const)("keeps the %s Apply report through pending recovery and an unread %s", async (scope, unread) => {
    const guard = scope === "guard";
    const backup = "/data/sandbox-backups/guard.json";
    const doctorLine = "PASS worker guard smoke test";
    const repair = guard ? { ...SBX_ON, plan: { ...SBX_ON.plan, changes: [
      { block: "hooks", path: "hooks.PreToolUse", op: "set", after: [] },
    ] } } : SBX_OFF;
    let phase: "needs-hooks" | "unread" | "ready" = "needs-hooks";
    let journalPending = false;
    let finishApply: (() => void) | undefined;
    boot({ ...ALL_READY, extra: {
      preflight: () => phase === "unread" && unread === "preflight" ? Promise.reject(new Error("preflight unavailable"))
        : { rows: phase === "ready" || !guard ? GIT_OK : [...GIT_OK.slice(0, 2), HOOKS_OFF], start_enabled: phase === "ready" },
      sandbox_plan: () => phase === "unread" && unread === "preview" ? Promise.reject(new Error("preview unavailable"))
        : { ...(phase === "needs-hooks" ? repair : SBX_ON), recovery_pending: journalPending },
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => new Promise((resolve) => {
        finishApply = () => resolve({ outcome: "applied", guard_only: guard, backup, doctor: { hooks: true, lines: [doctorLine] } });
      }),
    } });
    await pickFirstRepo();
    await openSafety();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    await waitFor(() => expect(finishApply).toBeTypeOf("function"));
    journalPending = true;
    fireEvent(window, new Event("focus"));
    expect(await screen.findByText(W.safety.recoveryPendingWhy)).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.sandbox.apply })).toBeNull();
    journalPending = false;
    phase = "unread";
    await act(async () => finishApply?.());
    const unreadMessage = unread === "preflight" ? W.safety.guardUnread : W.safety.previewUnread;
    await screen.findAllByText(unreadMessage);
    const expectReport = () => {
      expect(screen.getByText(guard ? S.sandbox.guardApplied : S.sandbox.outcome.applied)).toBeTruthy();
      expect(screen.getByLabelText(S.sandbox.diffLabel).textContent).toContain(guard ? "hooks.PreToolUse" : repair.plan.changes[0].path);
      expect(screen.getByLabelText(S.sandbox.doctorLines).textContent).toContain(doctorLine);
      expect(screen.getByText(S.sandbox.backup(backup))).toBeTruthy();
      expect(screen.getByText(guard ? S.sandbox.guardRestart : S.sandbox.restart)).toBeTruthy();
    };
    expectReport();
    expect(screen.queryByRole("button", { name: S.sandbox.apply })).toBeNull();
    expect(screen.queryByRole("button", { name: S.sandbox.verify })).toBeNull();
    phase = "ready";
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    await waitFor(() => expect(screen.queryAllByText(unreadMessage)).toHaveLength(0));
    expectReport();
    expect(count("sandbox_consent")).toBe(1);
  });

  it("reopens Safety with guard-only Verify after a concurrent repair", async () => {
    const hooks = { block: "hooks", path: "hooks.PreToolUse", op: "set", after: [] };
    const initial = { ...SBX_OFF, plan: { ...SBX_OFF.plan, changes: [...SBX_OFF.plan.changes, hooks] } };
    const guard = { ...SBX_OFF, plan: { ...SBX_OFF.plan, changes: [hooks] } };
    let attempts = 0;
    boot({ engine: engineRow(true), extra: {
      sandbox_plan: (args?: Record<string, unknown>) => args?.guardOnly
        ? (attempts ? SBX_ON : guard)
        : (attempts ? SBX_OFF : initial),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => ++attempts === 1
        ? { outcome: "broken", reason: "settings_changed", backup: "/b.json", doctor: null }
        : { outcome: "applied", reason: "nothing_to_change", backup: null, doctor: { active: false, hooks: true, lines: [] } },
    } });
    await pickFirstRepo();
    await openSafety();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    expect(await within(rowHead(W.safety.title)).findByText(W.safety.applyBroken)).toBeTruthy();
    fireEvent.click(rowHead(W.safety.title));
    expect(isOpen(W.safety.title)).toBe(false);
    await openSafety();
    const verify = await screen.findByRole("button", { name: S.sandbox.verify });
    expect(screen.queryByRole("button", { name: S.sandbox.apply })).toBeNull();
    fireEvent.click(verify);
    expect(await screen.findByRole("button", { name: W.safety.reviewSandbox })).toBeTruthy();
    expect(screen.queryByText(W.readyLine)).toBeNull();
    const applies = f.calls.filter(({ cmd }) => cmd === "sandbox_apply");
    expect(applies.map(({ args }) => args?.guardOnly)).toEqual([true, true]);
    expect(within(rowHead(W.safety.title)).queryByText(W.safety.onSummary)).toBeNull();
  });

  it("keeps guard consent bound to the current project when an older preview finishes last", async () => {
    const { SafetyBody } = await import("../src/welcome/Bodies");
    let oldReply!: (answer: unknown) => void;
    const old = new Promise((resolve) => { oldReply = resolve; });
    const plan = (hash: string, matcher: string) => ({ ...SBX_ON, plan: { ...SBX_ON.plan, hash, changes: [
      { block: "hooks", path: "hooks.PostToolUse", op: "set", after: matcher },
    ] } });
    const hash = "ab".repeat(32);
    const ipc = fakeIpc({
      sandbox_plan: (args?: Record<string, unknown>) => args?.projectId === "old" ? old : plan(hash, "CurrentMatcher"),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: { outcome: "applied" },
    });
    setTransport(ipc.transport);
    const safety = (projectId: string) => <SafetyBody sandbox="on" guardOff recovered={null} projectId={projectId} reload={async () => undefined} />;
    const view = render(safety("old"));
    await waitFor(() => expect(ipc.calls.some((c) => c.args?.projectId === "old")).toBe(true));
    view.rerender(safety("current"));
    await screen.findByRole("button", { name: S.sandbox.apply });
    await act(async () => oldReply(plan("cd".repeat(32), "OldMatcher")));
    const diff = screen.getByLabelText(S.sandbox.diffLabel);
    expect(diff.textContent).toContain("CurrentMatcher");
    expect(diff.textContent).not.toContain("OldMatcher");
    fireEvent.click(screen.getByRole("button", { name: S.sandbox.apply }));
    await screen.findByText(S.sandbox.guardApplied);
    expect(ipc.calls.find((c) => c.cmd === "sandbox_consent")?.args).toEqual({ hash });
    expect(ipc.calls.find((c) => c.cmd === "sandbox_apply")?.args?.projectId).toBe("current");
  });

  it("safety (codex-335): a remounted step with a retained failure keeps the sheet and its check, though the plan reads On", async () => {
    const { SafetyBody } = await import("../src/welcome/Bodies");
    setTransport(fakeIpc({ sandbox_plan: SBX_ON }).transport);
    render(<SafetyBody sandbox="on" guardOff={false} recovered={null} last={{ guardOnly: false }} reload={async () => undefined} />);
    expect(await screen.findByRole("button", { name: S.sandbox.verify })).toBeTruthy();
    cleanup();
    // With nothing retained, an On plan shows no sheet and so no check.
    setTransport(fakeIpc({ sandbox_plan: SBX_ON }).transport);
    render(<SafetyBody sandbox="on" guardOff={false} recovered={null} last={null} reload={async () => undefined} />);
    expect(screen.queryByRole("button", { name: S.sandbox.verify })).toBeNull();
    expect(screen.queryByRole("button", { name: S.sandbox.review })).toBeNull();
  });

  it("explains how to repair linked settings when the doctor confirms sandbox Off", async () => {
    let linked = true;
    boot({ ...ALL_READY, extra: {
      preflight: { rows: [...GIT_OK, { name: "sandbox", ok: false, checked: true, advisory: true, detail: "Off", fix: "" }], start_enabled: true },
      sandbox_plan: () => linked ? { schema: "vajra.sandbox_plan/1", manual: "settings_link" } : SBX_OFF,
    } });
    await pickFirstRepo();
    expect(await screen.findByText(S.sandbox.manual.settings_link)).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.sandbox.apply })).toBeNull();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    linked = false;
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: S.sandbox.apply })).toBeTruthy();
  });

  it("offers Apply for sandbox edits even when the doctor confirms Off", async () => {
    let applied = false;
    const sandboxRow = { name: "sandbox", checked: true, advisory: true, detail: "", fix: "" };
    boot({ ...ALL_READY, extra: {
      preflight: () => ({ rows: [...GIT_OK, { ...sandboxRow, ok: applied }], start_enabled: true }),
      sandbox_plan: () => applied ? SBX_ON : SBX_OFF,
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => {
        applied = true;
        return { outcome: "applied", doctor: { active: true, hooks: true } };
      },
    } });
    await pickFirstRepo();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(f.calls.find(({ cmd }) => cmd === "sandbox_apply")?.args?.guardOnly).toBeUndefined();
  });

  it("blocks when the doctor says off despite a matching sandbox plan", async () => {
    const SBX_ROW_OFF = { name: "sandbox", ok: false, checked: true, advisory: true, detail: "Off.", fix: "/sandbox" };
    boot({ engine: engineRow(true), sandbox: SBX_ON, pre: { rows: [...GIT_OK, SBX_ROW_OFF], start_enabled: true } });
    await pickFirstRepo();
    await waitFor(() => expect(within(rowHead(W.safety.title)).getByText(W.safety.doctorOff)).toBeTruthy());
    expect(within(rowHead(W.safety.title)).queryByText(W.safety.onSummary)).toBeNull();
    expect(screen.queryByText(W.readyLine)).toBeNull();
  });

  it("safety (M1): with the sandbox off, a guard that isn't registered is still the one blocker", async () => {
    boot({ engine: engineRow(true), sandbox: SBX_OFF, pre: { rows: [...GIT_OK.slice(0, 2), HOOKS_OFF], start_enabled: false } });
    await pickFirstRepo();
    await waitFor(() => expect(within(rowHead(W.safety.title)).getByText(W.safety.guardOffSummary)).toBeTruthy());
    expect(isOpen(W.safety.title)).toBe(true);
    expect(screen.getByText(W.safety.guardOffWhy)).toBeTruthy();
    expect(screen.queryByText(W.readyLine)).toBeNull();
  });

  it("waits for a readable sandbox check before finishing Setup", async () => {
    const unread = { name: "sandbox", ok: false, checked: false, advisory: true, detail: "Not checked", fix: "/sandbox" };
    boot({ engine: engineRow(true), sandbox: SBX_ON, pre: { rows: [...GIT_OK, unread], start_enabled: true } });
    await pickFirstRepo();
    expect(await within(rowHead(W.safety.title)).findByText(W.safety.previewUnread)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    world.pre = { rows: [...GIT_OK, { ...unread, checked: true, ok: true }], start_enabled: true };
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
  });

  it("safety (L4): the owner's own weakening settings read Weakened, never On", async () => {
    boot({ engine: engineRow(true), sandbox: { ...SBX_ON, plan: { ...SBX_ON.plan, warnings: [{ path: "sandbox.excludedCommands", code: "weakens", value: ["docker"] }] } } });
    await pickFirstRepo();
    await waitFor(() => expect(within(rowHead(W.safety.title)).getByText(W.safety.weakenedSummary)).toBeTruthy());
    expect(within(rowHead(W.safety.title)).queryByText(W.safety.onSummary)).toBeNull();
  });

  it("safety, sandbox on but Vajra's guard not registered: stays the one blocker and says so plainly, with the Terminal way under Details", async () => {
    boot({ engine: engineRow(true), sandbox: SBX_ON, pre: { rows: [...GIT_OK.slice(0, 2), HOOKS_OFF], start_enabled: false } });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.safety.title)).toBe(true));
    expect(within(rowHead(W.safety.title)).getByText(W.safety.guardSummary)).toBeTruthy();
    expect(screen.getByText(W.safety.guardWhy)).toBeTruthy();
    expect(await screen.findByText(S.sandbox.guardAlready)).toBeTruthy();
    expect(f.calls.some((call) => call.cmd === "sandbox_plan" && call.args?.guardOnly === true)).toBe(true);
    expect(screen.queryByText(W.readyLine)).toBeNull();
  });

  it("shows administrator recovery when managed policy blocks an otherwise matching guard", async () => {
    const detail = "Managed Claude Code policy may suppress Vajra's worker guard. Ask your administrator to allow Vajra's hooks.";
    boot({ ...ALL_READY, pre: { rows: [...GIT_OK.slice(0, 2), { ...HOOKS_OFF, detail, fix: "", fix_reason: "managed_hook_policy" }], start_enabled: false } });
    await pickFirstRepo();
    expect(await screen.findByText(detail)).toBeTruthy();
    expect(screen.queryByText(S.sandbox.guardAlready)).toBeNull();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(f.calls.some((call) => call.cmd === "sandbox_plan" && call.args?.guardOnly === true)).toBe(false);
    world.pre = { rows: GIT_OK, start_enabled: true };
    fireEvent.click(screen.getByRole("button", { name: W.retry }));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
  });

  it("agents: the engine install brings them; any still missing are added by the same one-click install, replacing none", async () => {
    boot({ engine: engineRow(true, { agents_missing: 3 }), sandbox: SBX_ON });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.agents.title)).toBe(true));
    expect(within(rowHead(W.agents.title)).getByText(W.agents.missingSummary(3))).toBeTruthy();
    expect(screen.getByText(W.agents.missingWhy)).toBeTruthy();
    const region = screen.getByRole("region", { name: new RegExp(W.agents.title) });
    expect(await within(region).findByRole("button", { name: W.agents.add })).toBeTruthy();
    expect(f.calls.find((c) => c.cmd === "setup_plan")?.args).toMatchObject({ id: "engine" });
  });

  it("schedules an acknowledged required agent without restoring optional agents before Repair", async () => {
    let scheduled = false;
    const restoreHash = "cd".repeat(32);
    boot({
      engine: engineRow(true, {
        agents_missing: 1, agents_to_restore: ["arjuna.md", "bhima.md"], required_agents_to_restore: ["arjuna.md"], placed: [],
      }), sandbox: SBX_ON,
      extra: {
        setup_plan: () => ({ ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, hash: scheduled ? restoreHash : ENGINE_PLAN.plan.hash, pin: { ...ENGINE_PLAN.plan.pin, case: "repair", agents: scheduled ? ["arjuna.md"] : [], skills: [] } } }),
        setup_placed: () => {
          scheduled = true;
          world.engine = engineRow(true, { agents_missing: 1, agents_to_restore: ["bhima.md"], required_agents_to_restore: [] });
          return { ok: true };
        },
        setup_consent: { token: "token" },
        setup_run: { report: { outcome: "installed", exit: 0 } },
      },
    });
    await pickFirstRepo();
    const restore = await screen.findByRole("button", { name: S.setup.placedOfferLabel("arjuna.md") });
    expect(within(rowHead(W.agents.title)).getByText(W.agents.missingSummary(1))).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.setup.placedOfferLabel("bhima.md") })).toBeNull();
    expect(screen.queryByRole("button", { name: W.agents.add })).toBeNull();
    expect(count("setup_consent")).toBe(0);
    fireEvent.click(restore);
    fireEvent.click(await screen.findByRole("button", { name: W.agents.add }));
    expect(f.calls.find((call) => call.cmd === "setup_placed")?.args).toEqual({ kind: "agent", name: "arjuna.md", action: "offer" });
    await waitFor(() => expect(f.calls.find((call) => call.cmd === "setup_consent")?.args).toEqual({ id: "engine", hash: restoreHash }));
  });

  it("lets Welcome continue when an acknowledged optional agent is absent", async () => {
    boot({ ...ALL_READY, engine: engineRow(true, {
      agents_missing: 0, agents_to_restore: ["krishna.md"], required_agents_to_restore: [], placed: [],
    }) });
    await pickFirstRepo();
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(isOpen(W.agents.title)).toBe(false);
  });

  it.each([false, true])("refreshes consent after an occupied agent destination is cleared (partial repair: %s)", async (partialRepair) => {
    const refreshHash = "ab".repeat(32);
    const repairPlan = (hash: string, agents: string[]) => ({
      ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, hash, pin: { ...ENGINE_PLAN.plan.pin, case: "repair", agents, skills: [] } },
    });
    let cleared = false;
    let finishPlan!: () => void;
    const refreshed = new Promise<void>((resolve) => { finishPlan = resolve; });
    boot({
      engine: engineRow(true, { agents_missing: partialRepair ? 2 : 1, agents_occupied: ["arjuna.md"] }), sandbox: SBX_ON,
      extra: {
        setup_plan: () => cleared ? refreshed.then(() => repairPlan(refreshHash, ["arjuna.md"])) : repairPlan(ENGINE_PLAN.plan.hash, partialRepair ? ["bhima.md"] : []),
        setup_consent: { token: "token" },
        setup_run: () => {
          world.engine = engineRow(true, { agents_missing: cleared ? 0 : 1, agents_occupied: cleared ? [] : ["arjuna.md"] });
          return { report: { outcome: "installed", exit: 0 } };
        },
        tail: { lines: [{ seq: 1, text: "Installer added an agent" }] },
      },
    });
    await pickFirstRepo();
    expect(await screen.findByText(S.setup.agentDestinationOccupied("~/.claude/agents/arjuna.md"))).toBeTruthy();
    if (partialRepair) {
      fireEvent.click(await screen.findByRole("button", { name: W.agents.add }));
      const output = await screen.findByLabelText(S.setup.output(W.engine.title));
      expect(output.closest("details")?.open).toBe(false);
    } else {
      expect(screen.queryByRole("button", { name: W.agents.add })).toBeNull();
    }
    await waitFor(() => expect(within(rowHead(W.agents.title)).getByText(W.agents.missingSummary(1))).toBeTruthy());
    expect(screen.queryByRole("button", { name: S.setup.placedOfferLabel("arjuna.md") })).toBeNull();
    await waitFor(() => expect(count("setup_plan")).toBe(1));
    cleared = true;
    world.engine = engineRow(true, { agents_missing: 1, agents_occupied: [] });
    await focusWindow();
    await waitFor(() => expect(count("setup_plan")).toBe(2));
    expect(screen.queryByRole("button", { name: W.agents.add })).toBeNull();
    expect(count("setup_consent")).toBe(partialRepair ? 1 : 0);
    finishPlan();
    fireEvent.click(await screen.findByRole("button", { name: W.agents.add }));
    await waitFor(() => expect(f.calls.filter((call) => call.cmd === "setup_consent").at(-1)?.args).toEqual({ id: "engine", hash: refreshHash }));
  });

  it.each([["broken", "rollback_failed"], ["failed", "io"]])(
    "keeps the %s agent install result visible beside Engine recovery",
    async (outcome, reason) => {
      boot({
        engine: engineRow(true, { agents_missing: 1 }),
        sandbox: SBX_ON,
        extra: {
          setup_plan: () => ({ ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, pin: { ...ENGINE_PLAN.plan.pin, case: "repair" } } }),
          tail: { lines: [{ seq: 1, text: "Could not save the placement snapshot" }] },
          setup_consent: { token: "token" },
          setup_run: () => {
            world.engine = engineRow(false, { state: "broken", reason });
            return { report: { outcome, reason, exit: null } };
          },
        },
      });

      await pickFirstRepo();
      fireEvent.click(await screen.findByRole("button", { name: W.agents.add }));
      await waitFor(() => expect(isOpen(W.engine.title)).toBe(true));
      expect(isOpen(W.agents.title)).toBe(false);
      expect(count("setup_run")).toBe(1);
      const recovery = within(screen.getByRole("region", { name: new RegExp(W.engine.title) }));
      const status = recovery.getAllByRole("status").find((node) => node.textContent?.includes(S.setup.outcome.broken));
      expect(status?.textContent).toContain(S.setup.runReason[reason]);
      const output = recovery.getByLabelText(S.setup.output(W.engine.title));
      expect(output.textContent).toContain("Could not save the placement snapshot");
      expect(output.closest("details")?.open).toBe(false);
      expect(await recovery.findByRole("button", { name: S.setup.engineVerb.repair })).toBeTruthy();
    },
  );

  it("does not attach an earlier Agents report to a later unrelated Engine recovery", async () => {
    boot({
      engine: engineRow(true, { agents_missing: 1 }),
      sandbox: SBX_ON,
      extra: {
        setup_consent: { token: "token" },
        setup_run: { report: { outcome: "failed", reason: "io", exit: null } },
        tail: { lines: [{ seq: 1, text: "Output from the earlier install" }] },
      },
    });

    await pickFirstRepo();
    const add = await screen.findByRole("button", { name: W.agents.add });
    await act(async () => { fireEvent.click(add); });
    expect(screen.getByText(S.setup.runReason.io)).toBeTruthy();

    world.engine = engineRow(false, { state: "broken" });
    await focusWindow();
    await waitFor(() => expect(isOpen(W.engine.title)).toBe(true));
    expect(screen.queryByText(S.setup.runReason.io)).toBeNull();
    expect(screen.queryByText("Output from the earlier install")).toBeNull();
  });

  it("refreshes a refused plan when signing state is fixed after scheduling a required agent", async () => {
    const refreshHash = "ef".repeat(32);
    let blocked = true;
    let finishPlan!: () => void;
    const ready = new Promise<void>((resolve) => { finishPlan = resolve; });
    boot({
      engine: engineRow(true, { agents_missing: 1, agents_occupied: [], placement_repair_block: "engine_state_unsafe" }),
      sandbox: SBX_ON,
      extra: {
        setup_plan: () => blocked
          ? { schema: ENGINE_PLAN.schema, id: "engine", manual: "engine_state_unsafe" }
          : ready.then(() => ({ ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, hash: refreshHash, pin: { ...ENGINE_PLAN.plan.pin, case: "repair", agents: ["arjuna.md"] } } })),
        setup_consent: { token: "token" },
        setup_run: { report: { outcome: "installed", exit: 0 } },
      },
    });
    await pickFirstRepo();
    expect(await screen.findByText(S.setup.engineManual.engine_state_unsafe)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.agents.add })).toBeNull();

    blocked = false;
    world.engine = engineRow(true, { agents_missing: 1, agents_occupied: [] });
    await focusWindow();
    await waitFor(() => expect(count("setup_plan")).toBe(2));
    expect(isOpen(W.agents.title)).toBe(true);
    expect(screen.queryByRole("button", { name: W.agents.add })).toBeNull();
    expect(count("setup_consent")).toBe(0);
    finishPlan();
    fireEvent.click(await screen.findByRole("button", { name: W.agents.add }));
    await waitFor(() => expect(f.calls.find((call) => call.cmd === "setup_consent")?.args).toEqual({ id: "engine", hash: refreshHash }));
  });

  it("keeps Agents blocked and names the manual doctor route when workflows cannot be scanned", async () => {
    boot({
      engine: engineRow(true, { one_click: false, agents_missing: 1, agents_manual_restore: ["arjuna.md"] }),
      sandbox: SBX_ON,
    });
    await pickFirstRepo();
    expect(await screen.findByText(/arjuna\.md.*signed manifest\.json.*only if its source is a regular file listed there and its SHA-256 matches the listed digest/i)).toBeTruthy();
    expect(screen.getByText(S.setup.agentDoctorCommand)).toBeTruthy();
    expect(within(rowHead(W.agents.title)).getByText(W.agents.missingSummary(1))).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(screen.queryByRole("button", { name: W.agents.add })).toBeNull();
  });

  it("keeps the Add missing agents result open after refresh until the user closes the step", async () => {
    const result = { report: { outcome: "installed", reason: null, exit: 0, version: "0.6.2" } };
    let finish!: (value: typeof result) => void;
    const run = new Promise<typeof result>((resolve) => { finish = resolve; });
    boot({
      engine: engineRow(true, { agents_missing: 1 }), sandbox: SBX_ON,
      extra: {
        setup_consent: { token: "t".repeat(32) },
        setup_run: () => run,
        tail: { lines: [{ seq: 1, text: "Added the missing agent" }] },
      },
    });
    await pickFirstRepo();
    fireEvent.click(await screen.findByRole("button", { name: W.agents.add }));
    await waitFor(() => expect(count("setup_run")).toBe(1));
    world.engine = engineRow(false, { state: "installing", one_click: false });
    await focusWindow();
    expect(await within(rowHead(W.engine.title)).findByText(W.engine.installingSummary)).toBeTruthy();
    expect(isOpen(W.agents.title)).toBe(true);
    expect(isOpen(W.engine.title)).toBe(false);
    world.engine = engineRow(true, { agents_missing: 0, one_click: false });
    finish(result);
    await waitFor(() => expect(within(rowHead(W.agents.title)).getByText(W.word.pass)).toBeTruthy());
    expect(isOpen(W.agents.title)).toBe(true);
    const region = within(screen.getByRole("region", { name: new RegExp(W.agents.title) }));
    const version = S.setup.doneVersion(W.engine.title, "0.6.2");
    expect(within(region.getByRole("status")).getByText(version)).toBeTruthy();
    const output = region.getByLabelText(S.setup.output(W.engine.title));
    expect(output.textContent).toContain("Added the missing agent");
    expect(output.closest("details")?.open).toBe(false);
    fireEvent.click(rowHead(W.agents.title));
    expect(isOpen(W.agents.title)).toBe(false);
    expect(screen.queryByText(version)).toBeNull();
  });

  it("all five ready: every step is closed, one line says so, and the way on is the Director-General", async () => {
    boot({ ...ALL_READY, engine: engineRow(true, { one_click: false, agents_manual_restore: ["krishna.md"], required_agents_manual_restore: [] }) });
    await pickFirstRepo();
    expect(await screen.findByText(W.readyLine)).toBeTruthy();
    expect(screen.getByText(W.progress(5))).toBeTruthy();
    for (const t of [W.folder.title, W.claude.title, W.engine.title, W.safety.title, W.agents.title]) expect(isOpen(t)).toBe(false);
    const go = screen.getByRole("button", { name: W.goChat });
    await waitFor(() => expect(document.activeElement).toBe(go));
    fireEvent.click(go);
    await screen.findByRole("heading", { level: 1, name: S.views.orch });
    // Setup never asks what to build, and never starts a run.
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false);
  });

  it("a failing check that is no step's business is named once, with its detail behind Details", async () => {
    const odd = { name: "projects folder", ok: false, detail: "the projects folder is not private", fix: "" };
    boot({ ...ALL_READY, pre: { rows: [...GIT_OK, odd], start_enabled: false } });
    await pickFirstRepo();
    expect(await screen.findByText(W.blocked("projects folder"))).toBeTruthy();
    expect(screen.getByText(odd.detail).closest("details")).not.toBeNull();
    expect(screen.queryByText(W.readyLine)).toBeNull();
  });
});

// The owner: "if I go to the Board and come back it asks me to start again". Root cause: every setup fact lived in the
// setup screen's own state, so each return began from "Checking this Mac" with the open step closed; and "is this a
// first run" was decided once per launch from an empty project list, so after a restart the same unfinished setup was a
// different screen. These fail on the old code.
describe("setup: leaving and coming back never starts again", () => {
  const board = () => goto(`#/p/${P}/board`);
  const back = async () => { goto(`#/p/${P}/launch`); await screen.findByRole("heading", { name: W.title }); };

  it("checks the new project when Welcome stays open after Setup was completed previously", async () => {
    window.localStorage.setItem("vajra.setup.done", "1");
    boot(ALL_READY, "#/launch");
    await pickFirstRepo();
    expect(window.location.hash).toBe(`#/p/${P}/launch`);
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(f.calls.some((call) => call.cmd === "preflight" && call.args?.mode === "setup" && call.args?.projectId === P)).toBe(true);
  });

  it("checks the selected tab after the project list confirms a Welcome addition", async () => {
    const other = { ...project, id: "p_01JC5X8Z3A9K2M4N6P7Q8R9S1T", name: "billing-api", root: REPOS[1].root };
    let added = false;
    boot({ ...ALL_READY, extra: {
      project_add: () => { added = true; return { outcome: "created", project }; },
      project_list: () => ({ projects: added ? [project, other] : [], skipped: 0, truncated: false }),
      preflight: (args?: Record<string, unknown>) => args?.projectId === P
        ? { rows: [...GIT_OK.slice(0, 2), HOOKS_OFF], start_enabled: false }
        : { rows: GIT_OK, start_enabled: true },
    } }, "#/launch");
    await pickFirstRepo();
    expect(await within(rowHead(W.safety.title)).findByText(W.safety.guardSummary)).toBeTruthy();
    const tab = await screen.findByRole("link", { name: /billing-api/ });
    goto(tab.getAttribute("href")!);
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "preflight" && c.args?.projectId === other.id)).toBe(true));
    expect(await screen.findByRole("button", { name: W.goChat })).toBeTruthy();
    expect(within(rowHead(W.folder.title)).getByText(other.name)).toBeTruthy();
  });

  it("Board and back: the same steps are shown at once, nothing drops to Checking, and the step you had open is still open", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    await waitFor(() => expect(within(rowHead(W.claude.title)).getByText(W.claude.signedOutSummary)).toBeTruthy());
    expect(isOpen(W.claude.title)).toBe(true);
    board();
    await screen.findByText(S.board.noCampaign);
    await back();
    // Synchronously on return, before any read answers: the real state, not a spinner.
    expect(within(rowHead(W.claude.title)).getByText(W.claude.signedOutSummary)).toBeTruthy();
    expect(within(rowHead(W.folder.title)).getByText(project.name)).toBeTruthy();
    expect(screen.queryByText(W.checking)).toBeNull();
    expect(isOpen(W.claude.title)).toBe(true);
    expect(screen.getByText(W.progress(1))).toBeTruthy();
    // And it did not ask this Mac for its repositories a second time.
    expect(count("project_discover")).toBe(1);
  });

  it("Board and back mid-setup resumes at the step that is next, from real state", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.claude.title)).toBe(true));
    board();
    await screen.findByText(S.board.noCampaign);
    // Signed in while away (in the terminal tab): coming back shows the engine step, not step one.
    world.login = "signed_in";
    await focusWindow();
    await back();
    await waitFor(() => expect(isOpen(W.engine.title)).toBe(true));
    expect(within(rowHead(W.folder.title)).getByText(W.word.pass)).toBeTruthy();
    expect(isOpen(W.folder.title)).toBe(false);
    expect(f.calls.filter((c) => c.cmd === "project_add")).toHaveLength(1);
  });

  it("Settings and back, and the project tab: the folder is still set", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    fireEvent.click(screen.getByRole("button", { name: new RegExp(S.views.settings) }));
    await waitFor(() => expect(document.title).toContain(S.views.settings));
    fireEvent.click(await screen.findByRole("link", { name: S.settings.backTo(project.name) }));
    await waitFor(() => expect(window.location.hash).toBe(`#/p/${P}/orch`));
    await screen.findByRole("heading", { level: 1, name: S.views.orch });
    fireEvent.click(await screen.findByRole("link", { name: S.dg.setup.open }));
    await screen.findByRole("heading", { name: W.title });
    expect(within(rowHead(W.folder.title)).getByText(project.name)).toBeTruthy();
    expect(within(rowHead(W.folder.title)).getByText(W.word.pass)).toBeTruthy();
  });

  it("after a restart with setup unfinished, the same setup opens at the same step: not a different form, not step one", async () => {
    // A relaunch: the project is already saved, so the list is not empty when the app opens.
    boot({ listed: true, login: "signed_out" }, `#/p/${P}/launch`);
    await screen.findByRole("heading", { name: W.title });
    await waitFor(() => expect(isOpen(W.claude.title)).toBe(true));
    expect(within(rowHead(W.folder.title)).getByText(project.name)).toBeTruthy();
    // The old Start form (ask box, base branch, fix rounds) is not what an unfinished setup shows.
    expect(screen.queryByLabelText(S.home.base)).toBeNull();
    expect(screen.queryByRole("button", { name: new RegExp(`^${S.home.startButton}`) })).toBeNull();
  });

  it("once setup is finished the launch view is the Start screen, and a later launch does not run the setup checks again", async () => {
    boot({ ...ALL_READY, listed: true }, `#/p/${P}/launch`);
    // Setup is done, so this is the Start screen.
    expect(await screen.findByLabelText(S.home.base)).toBeTruthy();
    expect(screen.queryByRole("heading", { name: W.title })).toBeNull();
    await waitFor(() => expect(window.localStorage.getItem("vajra.setup.done")).toBe("1"));
    cleanup();
    boot({ ...ALL_READY, listed: true }, `#/p/${P}/board`);
    await screen.findByText(S.board.noCampaign);
    await act(async () => { await new Promise((r) => setTimeout(r, 50)); });
    expect(count("setup_list") + count("sandbox_plan") + count("provider_list")).toBe(0);
  });

  it("what you typed to the Director-General is still there after Board and back", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    fireEvent.click(screen.getByRole("link", { name: S.views.orch }));
    const box = await screen.findByRole("textbox", { name: S.dg.ask });
    fireEvent.change(box, { target: { value: "add a dark mode" } });
    board();
    await screen.findByText(S.board.noCampaign);
    goto(`#/p/${P}/orch`);
    expect((await screen.findByRole("textbox", { name: S.dg.ask }) as HTMLTextAreaElement).value).toBe("add a dark mode");
  });

  it("never polls: at rest it makes no call, and it checks again when you come back to the window", async () => {
    boot({ login: "signed_out" });
    await screen.findAllByRole("radio");
    await act(async () => { await new Promise((r) => setTimeout(r, 60)); });
    const n = f.calls.length;
    await act(async () => { await new Promise((r) => setTimeout(r, 300)); });
    expect(f.calls.length).toBe(n);
    const before = count("setup_list");
    await focusWindow();
    await waitFor(() => expect(count("setup_list")).toBe(before + 1));
  });
});

describe("setup: beside the Director-General's chat, never in place of it", () => {
  it.each(["configured", "off", "unread", "needs changes", "off with interrupted doctor", "off with linked settings and unread project hooks", "configured after guard recovery rollback"] as const)("applies the seated Setup hold with guard failure and sandbox %s", async (sandbox) => {
    const proposal = { id: "proposal:seated", kind: "run_proposal", project_id: P, title: "A seated run", body: "Implement the plan", actions: ["start", "dismiss"],
      seats_card: { max_in_flight: 1, seats: [{ seat: "w1", harness: "codex" }], evidence: { seat: null, trust: "guarded" } } };
    const recoveryRollback = sandbox === "configured after guard recovery rollback";
    const configured = sandbox === "configured" || recoveryRollback;
    const linked = sandbox === "off with linked settings and unread project hooks";
    const guardUnread = linked || sandbox === "off with interrupted doctor";
    const preview = linked ? { schema: "vajra.sandbox_plan/1", manual: "settings_link" }
      : recoveryRollback ? { ...SBX_ON, recovered: { outcome: "rolled_back", reason: "recovered", guard_only: true },
        plan: { ...SBX_ON.plan, changes: [{ block: "hooks", path: "hooks.PreToolUse", op: "set", after: [] }] } }
      : sandbox === "off" || sandbox === "needs changes" || guardUnread ? SBX_OFF : SBX_ON;
    const hooks = { ...HOOKS_OFF, checked: !guardUnread,
      fix_reason: linked ? "project_hook_settings_unread" : guardUnread ? undefined : "managed_hook_policy" };
    boot({ ...ALL_READY, sandbox: preview, listed: true, pre: { start_enabled: false, rows: [...GIT_OK.slice(0, 2), hooks, { name: "sandbox", ok: configured || sandbox === "needs changes", checked: sandbox !== "unread", advisory: true, detail: "", fix: "" }] },
    extra: { inbox: { count: 1, items: [proposal] } } }, `#/p/${P}/orch`);
    expect(await screen.findByText(S.dg.setup.next.safety)).toBeTruthy();
    const card = await screen.findByRole("article", { name: S.dg.proposal });
    expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled") === "true").toBe(!configured);
    if (sandbox === "configured") {
      act(() => noteSandboxApply({ outcome: "rolled_back", reason: "doctor_failed", backup: null, doctor: null }, true));
      expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).not.toBe("true");
      world.pre = { start_enabled: true, rows: [...GIT_OK, { name: "sandbox", ok: true, checked: true, advisory: true, detail: "", fix: "" }] };
      await act(() => refreshFacts());
      expect(await screen.findByText(S.dg.setup.next.safety)).toBeTruthy();
      expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).not.toBe("true");
      act(() => noteSandboxApply({ outcome: "rolled_back", reason: "doctor_failed", backup: null, doctor: null }, false));
      expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).toBe("true");
    }
    if (guardUnread) {
      goto(`#/p/${P}/launch?setup=1`);
      await openSafety();
      expect(await screen.findByText(W.safety.guardUnread)).toBeTruthy();
      expect(screen.getByRole("button", { name: W.retry })).toBeTruthy();
    }
  });

  it.each(["guard only", "full sandbox", "unknown", "sandbox off", "sandbox edits"] as const)(
    "holds seated Start during interrupted recovery only when required by scope and sandbox checks (%s)",
    async (scope) => {
      const proposal = { id: "proposal:seated", kind: "run_proposal", project_id: P, title: "A seated run", body: "Implement the plan", actions: ["start", "dismiss"],
        seats_card: { max_in_flight: 1, seats: [{ seat: "w1", harness: "codex" }], evidence: { seat: null, trust: "guarded" } } };
      let liveTerminal = false;
      let readableScope = true;
      const recovered = scope === "unknown" ? undefined : { outcome: "broken", reason: "doctor_interrupted", guard_only: scope !== "full sandbox" };
      boot({ ...ALL_READY, listed: true, extra: {
        preflight: { start_enabled: true, rows: [...GIT_OK, { name: "sandbox", ok: scope !== "sandbox off", checked: true, advisory: true, detail: "", fix: "" }] },
        sandbox_plan: () => ({
          ...(scope === "sandbox edits" ? SBX_OFF : SBX_ON), recovery_pending: true,
          ...(liveTerminal
            ? { busy: true, ...(readableScope ? { recovery_guard_only: true } : {}) }
            : { recovered }),
        }),
        inbox: { count: 1, items: [proposal] },
      } }, `#/p/${P}/orch`);
      await screen.findByText(S.dg.setup.next.safety);
      const card = await screen.findByRole("article", { name: S.dg.proposal });
      expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled") === "true").toBe(scope !== "guard only");
      if (scope === "guard only") {
        liveTerminal = true;
        await focusWindow();
        await act(() => refreshFacts());
        expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).not.toBe("true");

        readableScope = false;
        await focusWindow();
        await act(() => refreshFacts());
        expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).toBe("true");
        goto(`#/p/${P}/launch?setup=1`);
        expect(await screen.findByText(S.sandbox.doctorInterrupted)).toBeTruthy();
        expect(screen.getByRole("button", { name: W.retry })).toBeTruthy();
        expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
      }
    },
  );

  it("keeps seated Start available after a guard-only no-write Verify fails", async () => {
    const proposal = { id: "proposal:seated", kind: "run_proposal", project_id: P, title: "A seated run", body: "Implement the plan", actions: ["start", "dismiss"],
      seats_card: { max_in_flight: 1, seats: [{ seat: "w1", harness: "codex" }], evidence: { seat: null, trust: "guarded" } } };
    const recovered = { outcome: "rolled_back", reason: "recovered", guard_only: true };
    boot({ ...ALL_READY, listed: true, extra: {
      preflight: { start_enabled: true, rows: [...GIT_OK, { name: "sandbox", ok: true, checked: true, advisory: true, detail: "", fix: "" }] },
      sandbox_plan: { ...SBX_ON, recovery_pending: false, recovered },
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: { outcome: "not_active", reason: "nothing_to_change", guard_only: true },
      inbox: { count: 1, items: [proposal] },
    } }, `#/p/${P}/launch?setup=1`);
    await openSafety();
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.verify }));
    expect(await screen.findByText(S.sandbox.outcome.not_active)).toBeTruthy();
    expect(screen.queryByRole("button", { name: W.goChat })).toBeNull();
    expect(f.calls.find(({ cmd }) => cmd === "sandbox_apply")?.args).toMatchObject({ guardOnly: true, projectId: P });

    goto(`#/p/${P}/orch`);
    await screen.findByText(S.dg.setup.next.safety);
    const card = await screen.findByRole("article", { name: S.dg.proposal });
    expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).not.toBe("true");
    act(() => noteSandboxApply({ outcome: "not_active", reason: "nothing_to_change", backup: null, doctor: null }, false));
    expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).toBe("true");
  });

  it.each(["preview", "doctor"] as const)("holds seated Start across projects when the sandbox blocker came from %s", async (source) => {
    const other = { ...project, id: "p_01JC5X8Z3A9K2M4N6P7Q8R9S1T", name: "billing-api", root: REPOS[1].root };
    const proposal = { id: "proposal:seated", kind: "run_proposal", project_id: other.id, title: "A seated run", body: "Implement the plan", actions: ["start", "dismiss"],
      seats_card: { max_in_flight: 1, seats: [{ seat: "w1", harness: "codex" }], evidence: { seat: null, trust: "guarded" } } };
    let previewUnread = false;
    let repaired = false;
    let verified = false;
    const sandboxRepair = { ...SBX_ON, plan: { ...SBX_ON.plan, changes: [
      { block: "sandbox", path: "sandbox.filesystem.denyWrite", op: "append", after: "/data" },
    ] } };
    const linked = { schema: "vajra.sandbox_plan/1", manual: "settings_link" };
    let reply!: (value: unknown) => void;
    const nextPreflight = new Promise((resolve) => { reply = resolve; });
    const sandboxRow = { name: "sandbox", ok: true, checked: true, advisory: true, detail: "", fix: "" };
    const passing = { rows: [...GIT_OK, sandboxRow], start_enabled: true };
    const initial = source === "preview" ? passing
      : { rows: [...GIT_OK, { ...sandboxRow, ok: false }], start_enabled: true };
    boot({ ...ALL_READY, listed: true, extra: {
      project_list: { projects: [project, other], skipped: 0, truncated: false },
      preflight: (args?: Record<string, unknown>) => args?.projectId === other.id ? (verified ? passing : nextPreflight) : initial,
      inbox: { count: 1, items: [proposal] },
      sandbox_plan: () => {
        if (repaired) return SBX_ON;
        if (source === "doctor") return linked;
        return previewUnread ? Promise.reject(new Error("preview unavailable")) : sandboxRepair;
      },
    } }, `#/p/${P}/orch`);
    await screen.findByText(S.dg.setup.next.safety);
    previewUnread = true;
    goto(`#/p/${other.id}/orch`);
    await waitFor(() => expect(f.calls.some((call) => call.cmd === "preflight" && call.args?.projectId === other.id)).toBe(true));
    const card = await screen.findByRole("article", { name: S.dg.proposal });
    expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByText(S.dg.setup.next.safety)).toBeTruthy();
    const unread = { rows: [...GIT_OK, { ...sandboxRow, ok: false, checked: false }], start_enabled: true };
    await act(async () => { reply(source === "doctor" ? unread : passing); });
    await act(() => refreshFacts());
    expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByText(S.dg.setup.next.safety)).toBeTruthy();
    expect(window.localStorage.getItem("vajra.setup.done")).toBeNull();
    repaired = true;
    verified = true;
    await act(() => refreshFacts());
    await waitFor(() => expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).not.toBe("true"));
  });

  it("the Director-General tab is a working chat before setup is finished, with one line naming the step that needs you", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    fireEvent.click(screen.getByRole("link", { name: S.views.orch }));
    expect(await screen.findByRole("heading", { level: 1, name: S.views.orch })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: W.title })).toBeNull();
    expect(await screen.findByText(S.dg.setup.next.claude)).toBeTruthy();
    const box = await screen.findByRole("textbox", { name: S.dg.ask });
    await waitFor(() => expect(box.hasAttribute("disabled")).toBe(false));
    // Three letters is enough: no minimum on what you type.
    fireEvent.change(box, { target: { value: "fix" } });
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "ask_lead")?.args).toEqual({ projectId: P, text: "fix" }));
    // The Director-General never starts a run itself.
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false);
  });

  it("the setup line goes away by itself when the last step is done", async () => {
    boot({ login: "signed_out", engine: engineRow(true), sandbox: SBX_ON });
    await pickFirstRepo();
    fireEvent.click(screen.getByRole("link", { name: S.views.orch }));
    await screen.findByText(S.dg.setup.next.claude);
    world.login = "signed_in";
    await focusWindow();
    await waitFor(() => expect(screen.queryByText(S.dg.setup.next.claude)).toBeNull());
    expect(screen.queryByRole("link", { name: S.dg.setup.open })).toBeNull();
  });

  it("the Director-General card in the column opens the same chat", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    goto(`#/p/${P}/board`);
    fireEvent.click(await screen.findByRole("button", { name: new RegExp(S.column.waiting) }));
    expect(await screen.findByRole("heading", { level: 1, name: S.views.orch })).toBeTruthy();
    expect(await screen.findByRole("textbox", { name: S.dg.ask })).toBeTruthy();
  });

  it("with no project yet, setup is the screen", async () => {
    boot();
    expect(await screen.findByRole("heading", { name: W.title })).toBeTruthy();
    expect(screen.queryByRole("textbox", { name: S.dg.ask })).toBeNull();
  });

  it("Settings still opens over setup, and History's folder field shows the saved folder", async () => {
    boot({}, "#/settings");
    await waitFor(() => expect(document.title).toContain(S.views.settings));
    expect(screen.queryByRole("heading", { name: W.title })).toBeNull();
    cleanup();
    boot({ listed: true }, `#/p/${P}/history`);
    expect((await screen.findByLabelText(S.history.repo) as HTMLInputElement).value).toBe(project.root);
  });

  it("the first run's Review view carries a one-time line about what the rows mean", async () => {
    boot({ listed: true }, `#/p/${P}/review?slug=fix-date&first=1`);
    expect(await screen.findByText(W.done.note)).toBeTruthy();
    cleanup();
    boot({ listed: true }, `#/p/${P}/review?slug=fix-date`);
    await screen.findByRole("heading", { name: S.run.title });
    expect(screen.queryByText(W.done.note)).toBeNull();
  });
});

// "Who wants all this text? No jargon, never cloud, never a command for the user to type."
describe("setup: every string earns its place", () => {
  const flat = (o: unknown): string[] => typeof o === "string" ? [o] : typeof o === "function" ? [String((o as (...a: unknown[]) => unknown)(2, 2))] : o && typeof o === "object" ? Object.values(o).flatMap(flat) : [];

  it("never says cloud, and the words between launch and the first run name no shell command", () => {
    const all = [...flat(S.welcome), ...flat(S.dg.setup), S.dg.empty, S.dg.emptyHint, S.dg.askPlaceholder, S.dg.proposalLede, S.dg.startNeedsSetup, ...flat(S.home.blocker), S.home.ready, S.home.shortAskHint, S.sandbox.lede];
    for (const s of all) expect(s).not.toMatch(/cloud/i);
    // The only strings that describe a command are the Terminal way's own, which sits behind Details.
    const terminal = new Set([...flat(S.welcome.engine.steps), ...flat(S.welcome.engine.changes), S.welcome.engine.lines, S.welcome.engine.yourself, S.welcome.engine.copyFailed, S.welcome.engine.leftover, S.welcome.engine.noBundle]);
    for (const s of all.filter((x) => !terminal.has(x))) expect(s).not.toMatch(/\binstall\.sh\b|\bbash\b|~\/\.claude|\/sandbox\b|run .* in (a |your )?terminal/i);
  });

  it("each step's reason is one sentence, and no step asks for a minimum length", () => {
    const one = [W.folder.why, W.claude.readyWhy, W.claude.installWhy, W.engine.why, W.safety.why, W.safety.onWhy, W.agents.why];
    for (const s of one) expect(s.split(/(?<=[.!?])\s+/).filter(Boolean)).toHaveLength(1);
    for (const s of [W.claude.signInWhy, W.agents.missingWhy, W.claude.toolsWhy]) expect(s.split(/(?<=[.!?])\s+/).filter(Boolean).length).toBeLessThanOrEqual(2);
    expect(JSON.stringify([S.welcome, S.home, S.dg])).not.toMatch(/at least \d+ characters|say a little more/i);
  });

  it("the setup screen shows no version, location or command outside Details", async () => {
    boot({ login: "signed_out" });
    await pickFirstRepo();
    await waitFor(() => expect(isOpen(W.claude.title)).toBe(true));
    const visible = Array.from(document.querySelectorAll(".v-wel *")).filter((el) => !el.closest("details") && el.children.length === 0).map((el) => el.textContent ?? "").join(" | ");
    expect(visible).not.toMatch(/2\.1\.323|\/usr\/local\/bin|\/Users\/me|install\.sh|bash /);
  });
});

describe("setup: the row is reusable and keyboard-first", () => {
  const rows = (open = 0) => (
    <CheckList label="Checks">
      {["One", "Two", "Three"].map((t, i) => (
        <CheckRow key={t} n={i + 1} title={t} kind={i === 0 ? "fail" : "todo"} summary={`${t} summary`} open={open === i} onToggle={() => {}}>
          <button type="button">{t} action</button>
        </CheckRow>
      ))}
    </CheckList>
  );
  it("a failed check is the same row: shape and word, never colour alone", () => {
    render(rows());
    const head = screen.getAllByRole("button", { name: /^One/ })[0];
    expect(within(head).getByText(W.word.fail)).toBeTruthy();
    expect(head.querySelector("svg")).toBeTruthy();
    expect(head.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("region", { name: /^One/ })).toBeTruthy();
  });
  it("up and down move between row heads; Home and End jump; nothing else moves", () => {
    render(rows());
    const heads = screen.getAllByRole("button", { name: /summary/ });
    heads[0].focus();
    fireEvent.keyDown(heads[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(heads[1]);
    fireEvent.keyDown(heads[1], { key: "End" });
    expect(document.activeElement).toBe(heads[2]);
    fireEvent.keyDown(heads[2], { key: "ArrowUp" });
    expect(document.activeElement).toBe(heads[1]);
    fireEvent.keyDown(heads[1], { key: "Home" });
    expect(document.activeElement).toBe(heads[0]);
    fireEvent.keyDown(heads[0], { key: "ArrowUp" });
    expect(document.activeElement).toBe(heads[0]);
  });
});

describe("setup: what each step means (pure)", () => {
  const agent = (state: string, login: "signed_in" | "signed_out" | "cannot_tell" | "not_installed", id = "claude", startable = true): AgentInfo =>
    ({ row: { id, name: id, state: state as "installed", version: "2.1", path: null, reason_code: null, commands: [], docs_url: "https://x.y", can_sign_in: true, one_click: false }, login, startable });
  const eng = (over: Partial<EngineRow> = {}): EngineRow => ({ installed: true, command: "", state: "installed", one_click: true, reason: null, line: null, agents_missing: 0, ...over });
  const pk = { id: P, name: "vajra-site", root: "/r" };
  const done: Inputs = { picked: pk, tools: "ok", agents: [agent("installed", "signed_in")], engine: eng(), sandbox: "on" };

  it("a step is ready only on a clear yes; an unread check is never a pass and never the blocker's fault", () => {
    expect(derive(done)).toMatchObject({ ready: 5, first: null, loading: false });
    // Installed with the sign-in unknown counts (the core does not hold a start for it), shown with the warn shape.
    const unsure = derive({ ...done, agents: [agent("installed", "cannot_tell")] });
    expect([unsure.ready, unsure.steps.claude.kind, unsure.steps.claude.word]).toEqual([5, "warn", W.claude.unsureWord]);
    expect(derive({ ...done, agents: [agent("installed", "signed_out")] }).first).toBe("claude");
    expect(derive({ ...done, agents: [agent("manual", "cannot_tell")] }).first).toBe("claude");
    // Another agent installed is not Claude Code.
    expect(derive({ ...done, agents: [agent("installed", "signed_in", "gemini", false)] }).first).toBe("claude");
    const unread = derive({ ...done, agents: "failed", engine: "failed", sandbox: "failed" });
    for (const s of ["claude", "engine", "safety", "agents"] as const) expect([unread.steps[s].kind, unread.steps[s].summary]).toEqual(["todo", W.unread]);
    const loading = derive({ ...done, agents: "loading", engine: "loading", sandbox: "loading" });
    expect(loading.loading).toBe(true);
    for (const s of ["claude", "engine", "safety", "agents"] as const) expect(loading.steps[s].summary).toBe(W.checking);
  });

  it("the first step that needs you is the blocker, in order: folder, Claude Code, engine, safety, agents", () => {
    expect(derive({ ...done, picked: null }).first).toBe("folder");
    expect(derive({ ...done, picked: null, notGit: true }).steps.folder.summary).toBe(W.folder.notGitSummary);
    expect(derive({ ...done, tools: "missing" }).first).toBe("claude");
    expect(derive({ ...done, engine: eng({ installed: false, state: "missing" }) }).first).toBe("engine");
    expect(derive({ ...done, engine: eng({ installed: false, state: "broken" }) }).steps.engine.summary).toBe(W.engine.brokenSummary);
    expect(derive({ ...done, sandbox: "off" }).first).toBe("safety");
    expect(derive({ ...done, sandbox: "off" }).steps.safety.kind).toBe("warn");
    expect(derive({ ...done, sandbox: "on", lastApply: "broken" }).first).toBe("safety");
    expect(derive({ ...done, engine: eng({ agents_missing: 4 }) }).first).toBe("agents");
    expect(derive({ ...done, engine: eng({ agents_missing: 4 }) }).steps.agents.summary).toBe(W.agents.missingSummary(4));
  });

  // "Show ONE blocker": two steps can be unfinished, but only the first says it needs you.
  it("only one step says Needs you at a time: a later unfinished step reads Not yet and keeps its summary", () => {
    const m = derive({ ...done, agents: [agent("installed", "signed_out")], engine: eng({ installed: false, state: "missing" }), sandbox: "needsEngine" });
    expect(m.first).toBe("claude");
    expect(Object.values(m.steps).filter((s) => s.kind === "warn").map((s) => s.id)).toEqual(["claude"]);
    expect([m.steps.engine.kind, m.steps.engine.word, m.steps.engine.summary]).toEqual(["todo", W.word.todo, W.engine.missingSummary]);
    const none = derive({ ...done, picked: null, agents: [agent("installed", "signed_out")] });
    expect(Object.values(none.steps).filter((s) => s.kind === "warn").map((s) => s.id)).toEqual(["folder"]);
  });

  it("safety and agents wait for the engine instead of each being a blocker", () => {
    const m = derive({ ...done, engine: eng({ installed: false, state: "missing", agents_missing: null }), sandbox: "needsEngine" });
    expect(m.first).toBe("engine");
    expect([m.steps.safety.kind, m.steps.safety.summary]).toEqual(["todo", W.afterEngine]);
    expect([m.steps.agents.kind, m.steps.agents.summary]).toEqual(["todo", W.afterEngine]);
  });

  it("developer tools are missing only when git or Python 3 is reported failing", () => {
    expect(toolsOf(null)).toBe("unknown");
    expect(toolsOf({ rows: [], start_enabled: true })).toBe("ok");
    expect(toolsOf({ rows: GIT_OK, start_enabled: true })).toBe("ok");
    expect(toolsOf({ rows: GIT_MISSING, start_enabled: false })).toBe("missing");
  });
});

describe("setup: the engine sheet survives a refresh", () => {
  afterEach(cleanup);
  const eng = (over: Record<string, unknown>) => ({ installed: false, command: "bash install.sh", state: "missing", one_click: true, reason: null, line: "bundled", agents_missing: null, ...over });
  const noop = async () => undefined;

  it("a sheet that has shown stays mounted when the refreshed row reports installing, no one click, or installed", async () => {
    const { EngineBody } = await import("../src/welcome/Bodies");
    const ui = (e: ReturnType<typeof eng>) => <EngineBody engine={e as never} reload={noop} />;
    const { rerender } = render(ui(eng({})));
    const kept = () => screen.queryByText("Could not plan the install.") !== null;
    await waitFor(() => expect(kept()).toBe(true));
    rerender(ui(eng({ state: "installing", one_click: false })));
    expect(kept()).toBe(true);
    rerender(ui(eng({ installed: true, state: "installed", one_click: false })));
    expect(kept()).toBe(true);
  });
});
