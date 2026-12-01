// The first-run welcome (option A): one test per state in the design, the reusable row, and the keyboard path.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setTransport } from "../src/ipc";
import { forgetRead } from "../src/reads";
import { parseSetupList } from "../src/setupContract";
import { Shell } from "../src/Shell";
import { CheckList, CheckRow } from "../src/welcome/CheckRow";
import { derive } from "../src/welcome/model";
import type { AgentInfo } from "../src/welcome/model";
import { toolsOf } from "../src/welcome/Welcome";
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
const GIT_OK = [{ name: "git", ok: true, detail: "2.43", fix: "" }, { name: "python3", ok: true, detail: "3.12", fix: "" }];
const GIT_MISSING = [{ name: "git", ok: false, detail: "not found", fix: "", action: "install_dev_tools" as const, action_label: "Install", action_note: "" }, { name: "python3", ok: false, detail: "not found", fix: "" }];

const providers = (state: "signed_in" | "signed_out" | "not_installed") => {
  const base = JSON.parse(readFileSync(resolve(__dirname, "../../core/tests/contract/providers.v1.json"), "utf8"));
  base.providers = base.providers.filter((p: { id: string }) => p.id === "claude").map((p: { login: object; installed: boolean }) => ({ ...p, installed: state !== "not_installed", login: { ...p.login, state } }));
  return base;
};
const setupRow = (id: string, name: string, state: string, version: string | null, extra: object = {}) =>
  ({ id, name, state, version, path: state === "installed" ? `/usr/local/bin/${id}` : null, reason_code: state === "installed" ? null : "not_installed", commands: [], docs_url: "https://example.com/docs", can_sign_in: id === "claude" && state === "installed", one_click: false, ...extra });
const setup = (claude: "installed" | "manual", engine: boolean) => ({
  schema: "vajra.harness_setup/1",
  rows: [setupRow("claude", "Claude Code", claude, claude === "installed" ? "2.1.323" : null), setupRow("codex", "Codex CLI", "manual", null), setupRow("gemini", "Gemini CLI", "manual", null)],
  engine: { installed: engine, command: BUNDLED, line: "bundled" },
});
const TGZ = "/Applications/Vajra Desktop.app/Contents/Resources/engine/engine.tgz";
const BUNDLED = `echo '${"a".repeat(64)}  ${TGZ}' | /usr/bin/shasum -a 256 -c && /bin/mkdir -p ~/.claude/skills && /bin/mkdir ~/.claude/skills/vajra && /usr/bin/tar -xzf '${TGZ}' -C ~/.claude/skills/vajra && /bin/bash ~/.claude/skills/vajra/scripts/install.sh`;

interface World { discover: unknown; pre: unknown; claude: "installed" | "manual"; login: "signed_in" | "signed_out" | "not_installed"; engine: boolean; listed?: boolean; extra?: Record<string, unknown> }
let f: ReturnType<typeof fakeIpc>;
function boot(w: Partial<World> = {}, hash = "") {
  const world: World = { discover: { found: REPOS, truncated: false }, pre: { rows: GIT_MISSING, start_enabled: false }, claude: "manual", login: "not_installed", engine: false, ...w };
  let added = world.listed ?? false;
  window.location.hash = hash;
  f = fakeIpc({
    project_list: () => ({ projects: added ? [project] : [], skipped: 0, truncated: false }),
    project_discover: () => { if (world.discover instanceof Error) throw world.discover; return world.discover; },
    project_add: () => { added = true; return { outcome: "created", project }; },
    preflight: world.pre, provider_list: () => providers(world.login), setup_list: () => setup(world.claude, world.engine),
    list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] },
    act_start_run: { receipt: { state: "done" }, result: { campaign: "fix-date", run_id: "r1", stream: "s1" } },
    ...world.extra,
  });
  setTransport(f.transport);
  return render(<Shell />);
}
const rowHead = (name: string) => screen.getByRole("button", { name: new RegExp(`^\\d?\\s*${name}`) });
const startButton = () => screen.getByRole("button", { name: new RegExp(`^${W.start}`) });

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

describe("welcome: the seven states in the design", () => {
  it("1 clean Mac, repos found: the folder row opens by itself and focus lands on the first repository", async () => {
    boot();
    await screen.findByRole("heading", { name: W.title });
    expect(await screen.findByRole("radiogroup", { name: W.folder.repos })).toBeTruthy();
    expect(screen.getAllByRole("radio")).toHaveLength(4);
    expect(rowHead(W.folder.title).getAttribute("aria-expanded")).toBe("true");
    expect(rowHead(W.agent.title).getAttribute("aria-expanded")).toBe("false");
    expect(within(rowHead(W.folder.title)).getByText(W.folder.found(4))).toBeTruthy();
    await waitFor(() => expect(document.activeElement).toBe(screen.getAllByRole("radio")[0]));
    // Nothing is written until a click, and Start says why it is off.
    expect(f.calls.some((c) => c.cmd === "project_add")).toBe(false);
    expect(startButton().getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByText(W.finish(3))).toBeTruthy();
    expect(screen.getByText(W.progress(0))).toBeTruthy();
    expect(screen.getByText(S.welcome.windowTitle)).toBeTruthy();
  });

  it("2 no repos found: says where it looked and offers the system folder picker; a pasted path works too", async () => {
    boot({ discover: { found: [], truncated: false } });
    expect(await screen.findByText(W.folder.noneBody)).toBeTruthy();
    expect(within(rowHead(W.folder.title)).getByText(W.folder.none)).toBeTruthy();
    expect(screen.getByRole("button", { name: W.folder.choose })).toBeTruthy();
    fireEvent.change(screen.getByLabelText(W.folder.pathLabel), { target: { value: "/Users/me/new-app" } });
    fireEvent.click(screen.getByRole("button", { name: W.folder.usePath }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "project_add")?.args).toMatchObject({ path: "/Users/me/new-app" }));
  });

  it("2b a pasted folder that is not a git repository is refused: Needs you with what to do, and nothing is added", async () => {
    boot({ discover: { found: [], truncated: false }, extra: { folder_is_git: { git: false } } });
    await screen.findByText(W.folder.noneBody);
    fireEvent.change(screen.getByLabelText(W.folder.pathLabel), { target: { value: "/Users/me/empty" } });
    fireEvent.click(screen.getByRole("button", { name: W.folder.usePath }));
    const row = rowHead(W.folder.title);
    expect(await within(row).findByText(S.folder.notGit)).toBeTruthy();
    expect(within(row).getByText(W.word.warn)).toBeTruthy();
    expect(within(row).queryByText(W.word.pass)).toBeNull();
    expect((await screen.findAllByRole("alert")).some((a) => a.textContent === S.folder.notGit)).toBe(true);
    expect(f.calls.find((c) => c.cmd === "folder_is_git")?.args).toEqual({ path: "/Users/me/empty" });
    expect(f.calls.some((c) => c.cmd === "project_add")).toBe(false);
    expect(screen.getByText(W.finish(3))).toBeTruthy();
    expect(startButton().getAttribute("aria-disabled")).toBe("true");
  });

  it("2c a git repository still passes, and a check that cannot be made never blocks", async () => {
    boot({ discover: { found: [], truncated: false }, extra: { folder_is_git: { git: true } } });
    await screen.findByText(W.folder.noneBody);
    fireEvent.change(screen.getByLabelText(W.folder.pathLabel), { target: { value: "/Users/me/new-app" } });
    fireEvent.click(screen.getByRole("button", { name: W.folder.usePath }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "project_add")).toBe(true));
    cleanup();
    // An older core has no folder_is_git: the fake answers unknown_command, and the folder is added as before.
    boot({ discover: { found: [], truncated: false } });
    await screen.findByText(W.folder.noneBody);
    fireEvent.change(screen.getByLabelText(W.folder.pathLabel), { target: { value: "/Users/me/new-app" } });
    fireEvent.click(screen.getByRole("button", { name: W.folder.usePath }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "project_add")).toBe(true));
  });

  it("3 scan failed: says what failed in words, and the folder picker still works", async () => {
    boot({ extra: { project_discover: () => { throw { error: "io_error", detail: "the folder list could not be read" }; } } });
    expect(await screen.findByText(W.folder.failedTitle)).toBeTruthy();
    expect(screen.getByText(/the folder list could not be read/)).toBeTruthy();
    expect(document.body.textContent).not.toContain("io_error"); // the core's words, never its code
    expect(within(rowHead(W.folder.title)).getByText(W.folder.failed)).toBeTruthy();
    expect(screen.getByRole("button", { name: W.folder.choose })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: W.folder.again }));
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "project_discover")).toHaveLength(2));
  });

  it("4 agent signed out: folder and tools show Ready, the agent row opens on its own, Sign in opens the CLI's own login tab", async () => {
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_out" });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await waitFor(() => expect(rowHead(W.agent.title).getAttribute("aria-expanded")).toBe("true"));
    expect(f.calls.find((c) => c.cmd === "project_add")?.args).toMatchObject({ path: REPOS[0].root });
    expect(within(rowHead(W.folder.title)).getByText(W.word.pass)).toBeTruthy();
    expect(within(rowHead(W.agent.title)).getByText(W.agent.signedOutSummary("Claude Code"))).toBeTruthy();
    let asked: unknown = null;
    window.addEventListener("vajra:setup-sign-in", (e) => { asked = (e as CustomEvent).detail; }, { once: true });
    fireEvent.click(await screen.findByRole("button", { name: W.agent.signIn("Claude Code") }));
    expect(asked).toMatchObject({ id: "claude" });
    expect(screen.getByText(W.finish(2))).toBeTruthy();
  });

  it("5 engine missing: the one Terminal step in plain words, the lines to paste and a Copy button", async () => {
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in" });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await waitFor(() => expect(rowHead(W.engine.title).getAttribute("aria-expanded")).toBe("true"));
    expect(screen.getByText(W.engine.intro)).toBeTruthy();
    expect(screen.getByLabelText(W.engine.lines).textContent).toBe(BUNDLED);
    expect(screen.getByRole("button", { name: W.engine.copy })).toBeTruthy();
    // The small print is the one for the line shown: it stages the app's own copy, then runs it (walkthrough F2).
    expect(screen.getByText(W.engine.changes.bundled)).toBeTruthy();
    expect(screen.queryByText(W.engine.changes.skills_copy)).toBeNull();
    expect(within(rowHead(W.engine.title)).getByText(W.engine.missingSummary)).toBeTruthy();
    expect(within(rowHead(W.agent.title)).getByText(W.agent.readySummary("Claude Code", "2.1.323"))).toBeTruthy();
    expect(screen.getByText(W.finish(1))).toBeTruthy();
    expect(startButton().getAttribute("aria-disabled")).toBe("true");
    expect(screen.queryByText(W.engine.leftover)).toBeNull();
  });

  it("5 engine missing, copy already in the skills folder: the line runs it, and the small print says so", async () => {
    const copy = { ...setup("installed", false), engine: { installed: false, command: "bash ~/.claude/skills/vajra/scripts/install.sh", state: "missing", one_click: false, reason: null, line: "skills_copy" } };
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", extra: { setup_list: () => copy } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await waitFor(() => expect(rowHead(W.engine.title).getAttribute("aria-expanded")).toBe("true"));
    expect(screen.getByLabelText(W.engine.lines).textContent).toBe("bash ~/.claude/skills/vajra/scripts/install.sh");
    expect(screen.getByText(W.engine.changes.skills_copy)).toBeTruthy();
    expect(screen.queryByText(W.engine.changes.bundled)).toBeNull();
  });

  it("5 engine verified (one_click): the step offers the install button and the Terminal line as the other way, never 'not ready yet'", async () => {
    const on = { ...setup("installed", false), engine: { installed: false, command: BUNDLED, state: "missing", one_click: true, reason: null, line: "bundled" } };
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", extra: { setup_list: () => on } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await waitFor(() => expect(rowHead(W.engine.title).getAttribute("aria-expanded")).toBe("true"));
    expect(await screen.findByRole("button", { name: "Plan the engine install" })).toBeTruthy();
    expect(screen.getByText(W.engine.introOrTerminal)).toBeTruthy();
    expect(screen.queryByText(W.engine.intro)).toBeNull();
    expect(screen.getByLabelText(W.engine.lines).textContent).toBe(BUNDLED);
  });

  it("5 engine missing with a leftover folder: says to move it to the Trash, and shows no line that could only fail", async () => {
    const leftover = { ...setup("installed", false), engine: { installed: false, command: "", state: "missing", one_click: false, reason: "leftover_folder", line: null } };
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", extra: { setup_list: () => leftover } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await waitFor(() => expect(rowHead(W.engine.title).getAttribute("aria-expanded")).toBe("true"));
    expect(screen.getByText(W.engine.leftover)).toBeTruthy();
    expect(screen.queryByLabelText(W.engine.lines)).toBeNull();
    expect(screen.queryByRole("button", { name: W.engine.copy })).toBeNull();
  });

  it("5 engine missing, no checked engine copy in the app (walkthrough F2): a plain message, no Terminal line", async () => {
    const none = { ...setup("installed", false), engine: { installed: false, command: "", state: "missing", one_click: false, reason: "no_bundled_engine", line: null } };
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", extra: { setup_list: () => none } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await waitFor(() => expect(rowHead(W.engine.title).getAttribute("aria-expanded")).toBe("true"));
    expect(screen.getByText(W.engine.noBundle)).toBeTruthy();
    expect(within(rowHead(W.engine.title)).getByText(W.engine.noLineSummary)).toBeTruthy();
    expect(screen.queryByLabelText(W.engine.lines)).toBeNull();
    expect(screen.queryByText(W.engine.intro)).toBeNull();
    expect(screen.queryByText(/~\/\.claude\/skills\/vajra\/scripts/)).toBeNull();
  });

  it("a line of unknown kind is never shown: its small print could not say what it does", () => {
    const r = parseSetupList({ ...setup("installed", false), engine: { installed: false, command: "bash ~/.claude/skills/vajra/scripts/install.sh", state: "missing", one_click: false, reason: null, line: "magic" } });
    expect(r.ok && r.value.engine).toMatchObject({ command: "", line: null });
  });

  it("6 ready: the three rows collapse, the ask gets focus, Start run sends the same call Start a run sends", async () => {
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", engine: true });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    const ask = await screen.findByLabelText(W.ask.label);
    await waitFor(() => expect(document.activeElement).toBe(ask));
    expect(screen.getByText(W.ready)).toBeTruthy();
    for (const t of [W.folder.title, W.agent.title, W.engine.title]) expect(rowHead(t).getAttribute("aria-expanded")).toBe("false");
    expect(startButton().getAttribute("aria-disabled")).toBeNull();
    // An empty ask is refused with a reason, not sent.
    fireEvent.click(startButton());
    expect(await screen.findByText(W.ask.empty)).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false);
    fireEvent.change(ask, { target: { value: "Fix the date header on the home page" } });
    fireEvent.keyDown(ask, { key: "Enter", metaKey: true });
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "act_start_run")).toHaveLength(1));
    const call = f.calls.find((c) => c.cmd === "act_start_run")!.args as { envelope: { project_id: string }; base: string; ask: string; maxRounds: number; cwd: string };
    expect([call.envelope.project_id, call.base, call.ask, call.maxRounds, call.cwd]).toEqual([P, "HEAD", "Fix the date header on the home page", 3, project.root]);
    await waitFor(() => expect(window.location.hash).toContain("/review?"));
    expect(window.location.hash).toContain("first=1");
  });

  it("sandbox (AC-3.4.10): off is Recommended, never blocks Start, and its row shows the change before anything is written", async () => {
    const plan = { schema: "vajra.sandbox_plan/1", busy: false, plan: { settings: "/Users/me/.claude/settings.json", policy: "/Users/me/.claude/skills/vajra/config/sandbox.json", exists: false, changes: [{ path: "sandbox", op: "add", after: { enabled: true, filesystem: { denyWrite: ["~/Library/Application Support/VajraDesktop"] } } }], hash: "ef".repeat(32) } };
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", engine: true, extra: { sandbox_plan: plan } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await screen.findByText(W.ready);
    const head = rowHead(W.sandbox.title);
    await waitFor(() => expect(within(head).getByText(W.sandbox.word)).toBeTruthy());
    // It never opens by itself, and Start run stays on.
    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(startButton().getAttribute("aria-disabled")).toBeNull();
    fireEvent.click(head);
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.review }));
    expect((await screen.findByLabelText(S.sandbox.diffLabel)).textContent).toContain("VajraDesktop");
    expect(f.calls.some((c) => c.cmd === "sandbox_consent" || c.cmd === "sandbox_apply")).toBe(false);
  });

  it("sandbox: the row shows how an interrupted change ended, from the first plan only", async () => {
    let first = true;
    const plan = { schema: "vajra.sandbox_plan/1", busy: false, plan: { settings: "/Users/me/.claude/settings.json", policy: "/Users/me/.claude/skills/vajra/config/sandbox.json", exists: true, changes: [], hash: "ef".repeat(32) } };
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", engine: true, extra: {
      sandbox_plan: () => {
        const was = first;
        first = false;
        return was ? { ...plan, recovered: { outcome: "rolled_back", reason: "recovered", backup: null, doctor: { active: false, hooks: false, lines: [] } } } : plan;
      },
    } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await screen.findByText(W.ready);
    fireEvent.click(rowHead(W.sandbox.title));
    expect(await screen.findByText(S.sandbox.recovered)).toBeTruthy();
    expect(screen.getByText(S.sandbox.outcome.rolled_back)).toBeTruthy();
  });

  it("sandbox: a broken recovery reads on the closed row, never On, though nothing is left to change", async () => {
    let first = true;
    const plan = { schema: "vajra.sandbox_plan/1", busy: false, plan: { settings: "/Users/me/.claude/settings.json", policy: "/Users/me/.claude/skills/vajra/config/sandbox.json", exists: true, changes: [], hash: "ef".repeat(32) } };
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", engine: true, extra: {
      sandbox_plan: () => {
        const was = first;
        first = false;
        return was ? { ...plan, recovered: { outcome: "broken", reason: "recovered", backup: "/b.json", doctor: { active: false, hooks: false, lines: [] } } } : plan;
      },
    } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await screen.findByText(W.ready);
    const head = rowHead(W.sandbox.title);
    await waitFor(() => expect(within(head).getByText(W.word.fail)).toBeTruthy());
    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(within(head).getByText(W.sandbox.recoveredBroken)).toBeTruthy();
    expect(within(head).queryByText(W.sandbox.onSummary)).toBeNull();
  });

  it("sandbox: a later successful apply supersedes a retained recovery failure", async () => {
    let calls = 0;
    let applied = false;
    const plan = { schema: "vajra.sandbox_plan/1", busy: false, plan: { settings: "/Users/me/.claude/settings.json", policy: "/Users/me/.claude/skills/vajra/config/sandbox.json", exists: true, changes: [{ path: "sandbox.enabled", op: "set", before: false, after: true }], hash: "ef".repeat(32) } };
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", engine: true, extra: {
      sandbox_plan: () => {
        calls += 1;
        if (applied) return { ...plan, plan: { ...plan.plan, changes: [] } };
        return calls === 1 ? { ...plan, recovered: { outcome: "rolled_back", reason: "recovered", backup: null, doctor: { active: false, hooks: false, lines: [] } } } : plan;
      },
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => { applied = true; return { outcome: "applied", reason: null, backup: null, doctor: { active: true, hooks: true, lines: [] } }; },
    } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await screen.findByText(W.ready);
    const head = rowHead(W.sandbox.title);
    await waitFor(() => expect(within(head).getByText(W.sandbox.recoveredUndone)).toBeTruthy());
    fireEvent.click(head);
    // An ordinary reload (opening the sheet reads the plan) keeps the failure.
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.review }));
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    await waitFor(() => expect(within(head).getByText(W.sandbox.onSummary)).toBeTruthy());
    expect(within(head).queryByText(W.sandbox.recoveredUndone)).toBeNull();
    expect(screen.queryByText(S.sandbox.recovered)).toBeNull();
    expect(screen.getByText(S.sandbox.outcome.applied)).toBeTruthy();
  });

  it("sandbox: after Apply the row reads On and the apply's result stays readable", async () => {
    let applied = false;
    const plan = { schema: "vajra.sandbox_plan/1", busy: false, plan: { settings: "/Users/me/.claude/settings.json", policy: "/Users/me/.claude/skills/vajra/config/sandbox.json", exists: false, changes: [{ path: "sandbox", op: "add", after: { enabled: true } }], hash: "ef".repeat(32) } };
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", login: "signed_in", engine: true, extra: {
      sandbox_plan: () => (applied ? { ...plan, plan: { ...plan.plan, changes: [] } } : plan),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => { applied = true; return { outcome: "applied", reason: null, backup: null, doctor: { active: true, lines: ["PASS  x (denyWrite active)"] } }; },
    } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await screen.findByText(W.ready);
    const head = rowHead(W.sandbox.title);
    fireEvent.click(head);
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.review }));
    fireEvent.click(await screen.findByRole("button", { name: S.sandbox.apply }));
    await waitFor(() => expect(screen.getByText(W.sandbox.onBody)).toBeTruthy());
    expect(screen.getByText(S.sandbox.outcome.applied)).toBeTruthy();
    expect(screen.getByLabelText(S.sandbox.doctorLines).textContent).toContain("denyWrite active");
    expect(screen.getByText(S.sandbox.restart)).toBeTruthy();
  });

  it("when the provider list fails, an installed agent with unknown sign-in does not block Start", async () => {
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "installed", engine: true, extra: { provider_list: () => { throw { error: "io_error", detail: "no answer" }; } } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    const ask = await screen.findByLabelText(W.ask.label);
    await waitFor(() => expect(startButton().getAttribute("aria-disabled")).toBeNull());
    expect(within(rowHead(W.agent.title)).getByText(W.agent.state.cannot_tell)).toBeTruthy();
    expect(screen.getByText(W.ready)).toBeTruthy();
    fireEvent.change(ask, { target: { value: "Fix the date header" } });
    fireEvent.click(startButton());
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "act_start_run")).toHaveLength(1));
  });

  it("a Mac where only Gemini is installed does not show the agent check as ready", async () => {
    const rows = [setupRow("claude", "Claude Code", "manual", null), setupRow("gemini", "Gemini CLI", "installed", "0.67.0")];
    boot({ pre: { rows: GIT_OK, start_enabled: true }, engine: true, extra: { setup_list: () => ({ ...setup("manual", true), rows }) } });
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    await waitFor(() => expect(rowHead(W.agent.title).getAttribute("aria-expanded")).toBe("true"));
    expect(startButton().getAttribute("aria-disabled")).toBe("true");
    expect(within(rowHead(W.agent.title)).queryByText(W.agent.state.cannot_tell)).toBeNull();
  });

  it("7 first run done: the Review view carries a one-time line about what the rows mean", async () => {
    boot({ listed: true }, `#/p/${P}/review?slug=fix-date&first=1`);
    expect(await screen.findByText(W.done.note)).toBeTruthy();
    expect(screen.getByRole("button", { name: W.done.another })).toBeTruthy();
    cleanup();
    boot({ listed: true }, `#/p/${P}/review?slug=fix-date`);
    await screen.findByRole("heading", { name: S.run.title });
    expect(screen.queryByText(W.done.note)).toBeNull();
  });
});

describe("welcome: behaviour that has no drawing", () => {
  it("never starts a poll: at rest it makes no call after the first reads settle", async () => {
    boot();
    await screen.findAllByRole("radio");
    await act(async () => { await new Promise((r) => setTimeout(r, 50)); });
    const n = f.calls.length;
    await act(async () => { await new Promise((r) => setTimeout(r, 300)); });
    expect(f.calls.length).toBe(n);
  });

  it("checks again when you come back to the window, not on a timer", async () => {
    boot({ pre: { rows: GIT_OK, start_enabled: true }, claude: "manual" });
    await screen.findAllByRole("radio");
    await act(async () => { await new Promise((r) => setTimeout(r, 50)); });
    const before = f.calls.filter((c) => c.cmd === "setup_list").length;
    act(() => { window.dispatchEvent(new Event("focus")); });
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "setup_list").length).toBe(before + 1));
  });

  it("a folder that cannot be added says so and leaves the row open", async () => {
    boot({ extra: { project_add: () => { throw { error: "refused_folder", detail: "that folder is not allowed" }; } } });
    fireEvent.click((await screen.findAllByRole("radio"))[1]);
    expect((await screen.findByText(new RegExp(W.fail.add))).textContent).toContain(W.fail.add);
    expect(rowHead(W.folder.title).getAttribute("aria-expanded")).toBe("true");
  });

  it("Settings still opens over the welcome", async () => {
    boot({}, "#/settings");
    await waitFor(() => expect(document.title).toContain(S.views.settings));
    expect(screen.queryByRole("heading", { name: W.title })).toBeNull();
  });

  it("'also add the others' starts unticked and adds only the pick", async () => {
    boot();
    expect((await screen.findByRole("checkbox") as HTMLInputElement).checked).toBe(false);
    fireEvent.click(screen.getAllByRole("radio")[0]);
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "project_add")).toHaveLength(1));
    expect(f.calls.find((c) => c.cmd === "project_add")?.args).toMatchObject({ path: REPOS[0].root });
  });

  it("ticking 'also add the others' adds them too", async () => {
    boot();
    fireEvent.click(await screen.findByRole("checkbox"));
    fireEvent.click(screen.getAllByRole("radio")[0]);
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "project_add")).toHaveLength(4));
  });
});

// F4 and F5 of the factory walkthrough: a fresh user adds a folder with "Use this path", then moves around the app.
describe("first run: the saved folder and the Director-General's chat", () => {
  const DG_STATUS = { available: true, busy: false, name: "Director-General", state: "idle", reason: "waiting for a question", project_id: P, generation: 1, stream: "orchestrator-p-g1" };
  const EMPTY_WINDOW = { lines: [], head_seq: 0, first_seq: 0, at_start: true, at_end: true, gap: false };
  const dgReplies = { lead_status: DG_STATUS, stream_window: EMPTY_WINDOW, ask_lead: { ask_id: "k1" }, kb_search: { hits: [], code: 0 } };
  const usePath = async () => {
    boot({ discover: { found: [], truncated: false }, extra: dgReplies });
    await screen.findByText(W.folder.noneBody);
    fireEvent.change(screen.getByLabelText(W.folder.pathLabel), { target: { value: project.root } });
    fireEvent.click(screen.getByRole("button", { name: W.folder.usePath }));
    // The row turns Ready and the project tab appears.
    await waitFor(() => expect(within(rowHead(W.folder.title)).getByText(W.folder.pickedSummary(project.name, project.root))).toBeTruthy());
    await screen.findByRole("link", { name: new RegExp(project.name) });
  };
  const backFromSettings = async () => {
    fireEvent.click(screen.getByRole("button", { name: new RegExp(S.views.settings) }));
    await waitFor(() => expect(document.title).toContain(S.views.settings));
    fireEvent.click(await screen.findByRole("link", { name: S.settings.backTo(project.name) }));
    // Back lands on the project's top view: the Director-General's chat.
    await waitFor(() => expect(window.location.hash).toBe(`#/p/${P}/orch`));
    await screen.findByRole("heading", { level: 1, name: S.views.orch });
  };
  const openSetup = async () => {
    fireEvent.click(await screen.findByRole("link", { name: S.dg.setup.open }));
    await screen.findByRole("heading", { name: W.title });
  };

  it("F4: add a project, go to Settings and back: the folder is still set and Start does not ask for it again", async () => {
    await usePath();
    await backFromSettings();
    await openSetup();
    const row = rowHead(W.folder.title);
    expect(within(row).getByText(W.folder.pickedSummary(project.name, project.root))).toBeTruthy();
    expect(within(row).queryByText(W.folder.none)).toBeNull();
    expect(screen.getByText(W.progress(1))).toBeTruthy();
  });

  it("F4: clicking the project tab keeps the folder too", async () => {
    await usePath();
    fireEvent.click(screen.getByRole("link", { name: new RegExp(project.name) }));
    await screen.findByRole("heading", { name: W.title });
    expect(within(rowHead(W.folder.title)).getByText(W.folder.pickedSummary(project.name, project.root))).toBeTruthy();
    expect(within(rowHead(W.folder.title)).queryByText(W.folder.none)).toBeNull();
  });

  it("F4: History's Repository folder field shows the saved folder", async () => {
    await usePath();
    await backFromSettings();
    act(() => { window.location.hash = `#/p/${P}/history`; window.dispatchEvent(new HashChangeEvent("hashchange")); });
    const field = await screen.findByLabelText(S.history.repo) as HTMLInputElement;
    expect(field.value).toBe(project.root);
  });

  it("F5: the Director-General tab opens its chat with a working message box, before any run", async () => {
    await usePath();
    fireEvent.click(screen.getByRole("link", { name: S.views.orch }));
    expect(await screen.findByRole("heading", { level: 1, name: S.views.orch })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: W.title })).toBeNull();
    // Setup is a step beside the chat, not a screen in its place.
    expect(screen.getByRole("region", { name: S.dg.setup.title })).toBeTruthy();
    const box = await screen.findByRole("textbox", { name: S.dg.ask });
    await waitFor(() => expect(box.hasAttribute("disabled")).toBe(false));
    fireEvent.change(box, { target: { value: "What is in this repository?" } });
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "ask_lead")?.args).toEqual({ projectId: P, text: "What is in this repository?" }));
    // The Director-General never starts a run itself.
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false);
  });

  it("F5: the Director-General card in the column opens the same chat", async () => {
    await usePath();
    await backFromSettings();
    fireEvent.click(await screen.findByRole("button", { name: new RegExp(S.column.waiting) }));
    expect(await screen.findByRole("heading", { level: 1, name: S.views.orch })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: W.title })).toBeNull();
    expect(await screen.findByRole("textbox", { name: S.dg.ask })).toBeTruthy();
  });

  it("F5: with no project yet, the first-run checklist is the screen (setup really is missing)", async () => {
    boot();
    expect(await screen.findByRole("heading", { name: W.title })).toBeTruthy();
    expect(screen.queryByRole("textbox", { name: S.dg.ask })).toBeNull();
  });
});

describe("welcome: the row is reusable and keyboard-first", () => {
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

describe("welcome: what each check means (pure)", () => {
  const agent = (state: string, login: "signed_in" | "signed_out" | "cannot_tell" | "not_installed", id = "claude", startable = true): AgentInfo =>
    ({ row: { id, name: id, state: state as "installed", version: "2.1", path: null, reason_code: null, commands: [], docs_url: "https://x.y", can_sign_in: true, one_click: false }, login, startable });
  const base = { repos: { at: "found" as const, list: REPOS, truncated: false }, picked: null, tools: "ok" as const, agents: [agent("installed", "signed_in")], engine: true };
  it("counts a check ready only on a clear yes; 'cannot tell' and a failed read never count", () => {
    expect(derive({ ...base, picked: { id: P, name: "vajra-site", root: "/r" } }).ready).toBe(3);
    expect(derive({ ...base, picked: { id: P, name: "vajra-site", root: "/r" }, agents: [agent("installed", "cannot_tell")] }).ready).toBe(3);
    // An installed agent whose sign-in could not be checked counts (the core's contract: never blocks), shown with the warn shape.
    const unsure = derive({ ...base, picked: { id: P, name: "vajra-site", root: "/r" }, agents: [agent("installed", "cannot_tell")] }).agent;
    expect([unsure.kind, unsure.word]).toEqual(["warn", W.agent.state.cannot_tell]);
    // A signed-in agent is preferred over an unsure one; a signed-out one still blocks.
    expect(derive({ ...base, agents: [agent("installed", "cannot_tell"), agent("installed", "signed_in")] }).agent.kind).toBe("pass");
    expect(derive({ ...base, picked: { id: P, name: "vajra-site", root: "/r" }, agents: [agent("installed", "signed_out")] }).ready).toBe(2);
    expect(derive({ ...base, picked: { id: P, name: "vajra-site", root: "/r" }, agents: [agent("manual", "cannot_tell")] }).ready).toBe(2);
    // An installed agent the core cannot start (gemini has no provider entry) never makes the agent check ready.
    const gemini = derive({ ...base, picked: { id: P, name: "vajra-site", root: "/r" }, agents: [agent("installed", "cannot_tell", "gemini", false)] });
    expect([gemini.ready, gemini.agent.kind]).toEqual([2, "todo"]);
    expect(derive({ ...base, agents: "failed" }).agent.summary).toBe(W.agent.failedSummary);
    expect(derive({ ...base, engine: "failed" }).engine.kind).toBe("todo");
  });
  it("the first row that needs you opens: folder, then agent, then engine, then the ask", () => {
    const pk = { id: P, name: "n", root: "/r" };
    expect(derive(base).first).toBe(1);
    expect(derive({ ...base, picked: pk, agents: [agent("installed", "signed_out")] }).first).toBe(2);
    expect(derive({ ...base, picked: pk, tools: "missing" }).first).toBe(2);
    expect(derive({ ...base, picked: pk, engine: false }).first).toBe(3);
    expect(derive({ ...base, picked: pk }).first).toBe(4);
  });
  it("developer tools are missing only when git or Python 3 is reported failing", () => {
    expect(toolsOf(null)).toBe("unknown");
    expect(toolsOf({ rows: [], start_enabled: true })).toBe("ok");
    expect(toolsOf({ rows: GIT_OK, start_enabled: true })).toBe("ok");
    expect(toolsOf({ rows: GIT_MISSING, start_enabled: false })).toBe("missing");
  });
});

describe("welcome: the engine sheet survives a refresh", () => {
  afterEach(cleanup);
  const eng = (over: Record<string, unknown>) => ({ installed: false, command: "bash install.sh", state: "missing", one_click: true, reason: null, line: "bundled", ...over });
  const noop = async () => undefined;

  it("an opened sheet stays mounted when the refreshed row reports installing, no one click, or installed", async () => {
    const { EngineBody } = await import("../src/welcome/Bodies");
    const ui = (e: ReturnType<typeof eng>) => <EngineBody engine={e as never} reload={noop} />;
    const { rerender } = render(ui(eng({})));
    fireEvent.click(screen.getByRole("button", { name: "Plan the engine install" }));
    const kept = () => screen.queryByText("Could not plan the install.") !== null;
    await waitFor(() => expect(kept()).toBe(true));
    rerender(ui(eng({ state: "installing", one_click: false })));
    expect(kept()).toBe(true);
    rerender(ui(eng({ installed: true, state: "installed", one_click: false })));
    expect(kept()).toBe(true);
  });
});
