// ADR-17 step 1 in the UI: Settings > Providers > Set up. Each harness's state, the vendor's own steps for one that is
// missing or broken (never an Install button in this step), and the CLI's own sign-in in a terminal tab.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { setTransport } from "../src/ipc";
import { parseSetupList, parseSetupRun, SETUP_SCHEMA } from "../src/setupContract";
import { OneClick, SetupPanel, useSetup } from "../src/screens/settings/SetupPanel";

const SIGN_IN_EVENT = "vajra:setup-sign-in";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

const C = S.setup;

const cmds = (name: string) => [{ tool: "brew", command: `brew install --cask ${name}` }, { tool: "npm", command: `npm install -g @v/${name}` }];
const LIST = {
  schema: SETUP_SCHEMA,
  rows: [
    { id: "claude", name: "Claude Code", state: "installed", version: "2.1.322", path: "/opt/homebrew/bin/claude", reason_code: null, commands: [], docs_url: "https://code.claude.com/docs/en/setup", can_sign_in: true },
    { id: "codex", name: "Codex CLI", state: "broken", version: null, path: "/opt/homebrew/bin/codex", reason_code: "version_failed", commands: cmds("codex"), docs_url: "https://github.com/openai/codex", can_sign_in: false },
    { id: "gemini", name: "Gemini CLI", state: "unsupported", version: "0.68.0", path: "/opt/homebrew/bin/gemini", reason_code: null, commands: [], docs_url: "https://github.com/google-gemini/gemini-cli", can_sign_in: true },
    { id: "other", name: "Other CLI", state: "manual", version: null, path: null, reason_code: "source_not_verified", commands: cmds("other"), docs_url: "https://example.com/other", can_sign_in: false },
  ],
  engine: { installed: false, command: "bash ~/.claude/skills/vajra/scripts/install.sh", line: "skills_copy" },
};

afterEach(() => {
  cleanup();
  setTransport();
});

describe("parseSetupList", () => {
  it("reads a valid answer", () => {
    const r = parseSetupList(LIST);
    expect(r.ok && r.value.rows.map((x) => x.state)).toEqual(["installed", "broken", "unsupported", "manual"]);
  });
  it("reads another major as an update", () => {
    const r = parseSetupList({ ...LIST, schema: "vajra.harness_setup/2" });
    expect(!r.ok && r.reason).toBe("unsupported_version");
  });
  it("reads an unknown state as install it yourself, never as installed", () => {
    const r = parseSetupList({ ...LIST, rows: [{ ...LIST.rows[0], state: "magic" }] });
    expect(r.ok && r.value.rows[0].state).toBe("manual");
    expect(r.ok && r.value.rows[0].can_sign_in).toBe(false);
  });
  it("refuses a docs link that is not https and a row without an id", () => {
    expect(parseSetupList({ ...LIST, rows: [{ ...LIST.rows[3], docs_url: "javascript:alert(1)" }] }).ok).toBe(false);
    expect(parseSetupList({ ...LIST, rows: [{ ...LIST.rows[3], id: "" }] }).ok).toBe(false);
  });
  it("keeps only the named fields", () => {
    const r = parseSetupList({ ...LIST, rows: [{ ...LIST.rows[0], token: "secret" }] });
    expect(JSON.stringify(r)).not.toContain("secret");
  });
});

function panel(list: unknown = LIST) {
  const ipc = fakeIpc({ setup_list: list });
  setTransport(ipc.transport);
  render(<SetupPanel />);
  return ipc;
}

const rowOf = async (name: string) => within(await screen.findByRole("region", { name }));

describe("SetupPanel", () => {
  it("shows an installed harness with its version and a Sign in button", async () => {
    panel();
    const r = await rowOf("Claude Code");
    expect(r.getByText("2.1.322")).toBeTruthy();
    expect(r.getByText(C.state.installed)).toBeTruthy();
    expect(r.getByRole("button", { name: C.signIn("Claude Code") })).toBeTruthy();
  });

  it("says a set-up harness without an adapter can't run as an agent yet", async () => {
    panel();
    const r = await rowOf("Gemini CLI");
    expect(r.getByText(C.state.unsupported)).toBeTruthy();
    expect(r.getByRole("button", { name: C.signIn("Gemini CLI") })).toBeTruthy();
  });

  it("shows a broken harness with the vendor's own repair steps and no Sign in", async () => {
    panel();
    const r = await rowOf("Codex CLI");
    expect(r.getByText(C.state.broken)).toBeTruthy();
    expect(r.getByText(C.reason.version_failed)).toBeTruthy();
    expect(r.getByText("brew install --cask codex")).toBeTruthy();
    expect(r.getByLabelText(C.vendorSteps("Codex CLI")).textContent).toBe("https://github.com/openai/codex");
    expect(r.queryByRole("button", { name: C.signIn("Codex CLI") })).toBeNull();
  });

  it("offers a missing harness as install it yourself, with no Install button", async () => {
    panel();
    const r = await rowOf("Other CLI");
    expect(r.getByText(C.state.manual)).toBeTruthy();
    expect(r.getByText("npm install -g @v/other")).toBeTruthy();
    expect(r.getByLabelText(C.vendorSteps("Other CLI")).textContent).toBe("https://example.com/other");
    expect(screen.queryAllByRole("link")).toEqual([]);
    expect(screen.queryByRole("button", { name: /install/i })).toBeNull();
  });

  it("shows the engine scripts row as detection only", async () => {
    panel();
    const r = await rowOf(C.engine);
    expect(r.getByText(C.engineState.missing)).toBeTruthy();
    expect(r.getByText("bash ~/.claude/skills/vajra/scripts/install.sh")).toBeTruthy();
  });

  it("asks the terminal dock for a sign-in tab by harness id only", async () => {
    panel();
    const r = await rowOf("Claude Code");
    const seen: unknown[] = [];
    const on = (e: Event) => seen.push((e as CustomEvent).detail);
    window.addEventListener(SIGN_IN_EVENT, on);
    fireEvent.click(r.getByRole("button", { name: C.signIn("Claude Code") }));
    window.removeEventListener(SIGN_IN_EVENT, on);
    expect(seen).toEqual([{ id: "claude", label: C.signInTab("Claude Code") }]);
  });

  it("says when the core answers something it cannot read", async () => {
    panel({ schema: "vajra.harness_setup/9", rows: [] });
    await waitFor(() => expect(screen.getByText(C.updateNeeded)).toBeTruthy());
  });
});

// ADR-17 17b: one click, only for a verified source. The sheet shows the exact command and everything it binds; Install
// asks for a consent token for that plan's hash and runs with it; the token never reaches the page.
const HASH = "c".repeat(64);
const PLAN = {
  schema: "vajra.setup_plan/1",
  id: "other",
  plan: {
    id: "other",
    method: "npm",
    command: ["/opt/homebrew/bin/node", "/opt/homebrew/lib/node_modules/npm/bin/npm-cli.js", "install", "-g", "--ignore-scripts", "--registry=https://registry.npmjs.org/", "<verified tarball>"],
    tools: [
      { role: "node", path: "/opt/homebrew/bin/node", label: null, owned_by_you: true },
      { role: "npm", path: "/opt/homebrew/lib/node_modules/npm/bin/npm-cli.js", label: null, owned_by_you: true },
    ],
    source: "registry.npmjs.org",
    version: "1.2.3",
    target: "/opt/homebrew",
    pin: { kind: "npm", tgz_sha512: "sha512-x" },
    needs_admin: null,
    notes: ["npmrc_applies", "owned_by_you"],
    scope_registry: "https://mirror.example/",
    deps: [],
    hash: HASH,
  },
};
const TOKEN = "f".repeat(32);
const oneClick = { ...LIST, rows: [{ ...LIST.rows[3], one_click: true, reason_code: "not_installed" }, { ...LIST.rows[1], one_click: true }] };

function sheet(plan: unknown = PLAN, run: unknown = { stream: "setup-other", report: { outcome: "installed", reason: null, exit: 0, version: "1.2.3" } }) {
  const ipc = fakeIpc({
    setup_list: oneClick,
    setup_plan: plan,
    setup_consent: { token: TOKEN },
    setup_run: run,
    tail: { lines: [{ seq: 1, text: "added 1 package" }], gap: false, head_seq: 1, spill_start: null, spill_end: null },
  });
  setTransport(ipc.transport);
  render(<SetupPanel />);
  return ipc;
}

describe("one-click install", () => {
  it("is not offered for an unverified source", async () => {
    panel();
    await rowOf("Other CLI");
    expect(screen.queryByRole("button", { name: C.planOneClick("Other CLI") })).toBeNull();
  });

  it("shows the exact command and what it binds before anything installs", async () => {
    const ipc = sheet();
    const r = await rowOf("Other CLI");
    fireEvent.click(r.getByRole("button", { name: C.planOneClick("Other CLI") }));
    const s = within(await screen.findByRole("region", { name: C.sheetTitle("Other CLI") }));
    expect(s.getByText(PLAN.plan.command.join(" "))).toBeTruthy();
    expect(s.getByText("registry.npmjs.org")).toBeTruthy();
    expect(s.getByText("1.2.3")).toBeTruthy();
    expect(s.getByText("/opt/homebrew")).toBeTruthy();
    expect(s.getAllByText(C.ownedByYou).length).toBe(2);
    expect(s.getByText("https://mirror.example/")).toBeTruthy();
    expect(s.getByText(C.note.npmrc_applies)).toBeTruthy();
    expect(ipc.calls.filter((c) => c.cmd === "setup_plan")).toEqual([{ cmd: "setup_plan", args: { id: "other" } }]);
    expect(ipc.calls.some((c) => c.cmd === "setup_consent" || c.cmd === "setup_run")).toBe(false);
  });

  it("asks for consent on the plan's hash, runs with the token, shows the live output and the result", async () => {
    const ipc = sheet();
    fireEvent.click((await rowOf("Other CLI")).getByRole("button", { name: C.planOneClick("Other CLI") }));
    const s = within(await screen.findByRole("region", { name: C.sheetTitle("Other CLI") }));
    fireEvent.click(s.getByRole("button", { name: C.install("Other CLI") }));
    await waitFor(() => expect(s.getByText(C.outcome.installed)).toBeTruthy());
    const cmds = ipc.calls.map((c) => c.cmd).filter((c) => c.startsWith("setup_") && c !== "setup_list");
    expect(cmds).toEqual(["setup_plan", "setup_consent", "setup_run"]);
    expect(ipc.calls.find((c) => c.cmd === "setup_consent")!.args).toEqual({ id: "other", hash: HASH });
    expect(ipc.calls.find((c) => c.cmd === "setup_run")!.args).toEqual({ id: "other", token: TOKEN });
    expect(document.body.innerHTML).not.toContain(TOKEN);
    expect(ipc.calls.filter((c) => c.cmd === "setup_list").length).toBeGreaterThan(1);
  });

  it("keeps the report and output once detection shows the row installed and no longer one-click", async () => {
    let ran = false;
    const after = { ...oneClick, rows: [{ ...oneClick.rows[0], state: "installed", version: "1.2.3", path: "/opt/homebrew/bin/other", reason_code: null, one_click: false, can_sign_in: true }, oneClick.rows[1]] };
    const ipc = fakeIpc({
      setup_list: () => (ran ? after : oneClick),
      setup_plan: PLAN,
      setup_consent: { token: TOKEN },
      setup_run: () => { ran = true; return { stream: "setup-other", report: { outcome: "installed", reason: null, exit: 0, version: "1.2.3" } }; },
      tail: { lines: [{ seq: 1, text: "added 1 package" }], gap: false, head_seq: 1, spill_start: null, spill_end: null },
    });
    setTransport(ipc.transport);
    render(<SetupPanel />);
    fireEvent.click((await rowOf("Other CLI")).getByRole("button", { name: C.planOneClick("Other CLI") }));
    const s = within(await screen.findByRole("region", { name: C.sheetTitle("Other CLI") }));
    fireEvent.click(s.getByRole("button", { name: C.install("Other CLI") }));
    const r = await rowOf("Other CLI");
    // The reloaded row: Installed, with its path, and not offered one-click any more.
    await waitFor(() => expect(r.getByText("/opt/homebrew/bin/other")).toBeTruthy());
    expect(ipc.calls.filter((c) => c.cmd === "setup_list").length).toBeGreaterThan(1);
    const done = within(screen.getByRole("region", { name: C.sheetTitle("Other CLI") }));
    expect(done.getByText(C.outcome.installed)).toBeTruthy();
    expect(done.getByLabelText(C.output("Other CLI")).textContent).toContain("added 1 package");
    expect(r.getByRole("button", { name: C.signIn("Other CLI") })).toBeTruthy();
  });

  // S17 (AC-2.1.3): the plain sheet says the result in the app's words, and the installer's own text stays behind a
  // closed disclosure, as on the guided sheet.
  it.each([
    [{ outcome: "installed", reason: null, exit: 0, version: "1.2.3" }, C.doneVersion("Other CLI", "1.2.3")],
    [{ outcome: "failed", reason: "install_failed", exit: 3, version: null }, C.runReason.install_failed],
    [{ outcome: "failed", reason: "something_new", exit: 7, version: null }, C.exitCode(7)],
  ])("keeps the installer output behind a closed Details and shows the app's summary (%o)", async (report, line) => {
    sheet(PLAN, { stream: "setup-other", report });
    fireEvent.click((await rowOf("Other CLI")).getByRole("button", { name: C.planOneClick("Other CLI") }));
    const s = within(await screen.findByRole("region", { name: C.sheetTitle("Other CLI") }));
    fireEvent.click(s.getByRole("button", { name: C.install("Other CLI") }));
    expect(await within(s.getByRole("status")).findByText(line)).toBeTruthy();
    const out = await s.findByLabelText(C.output("Other CLI"));
    const details = out.closest("details")!;
    expect(details).toBeTruthy();
    expect(details.open).toBe(false);
    expect(within(details).getByText(C.outputDetails).tagName).toBe("SUMMARY");
    // Nothing of the raw text sits outside the disclosure.
    for (const p of document.querySelectorAll("pre")) expect(p.closest("details")).not.toBeNull();
  });

  it("names a folder that needs admin and offers no Install", async () => {
    sheet({ ...PLAN, plan: { ...PLAN.plan, needs_admin: { path: "/usr/local/lib/node_modules", reason: "root_owned" } } });
    fireEvent.click((await rowOf("Other CLI")).getByRole("button", { name: C.planOneClick("Other CLI") }));
    const s = within(await screen.findByRole("region", { name: C.sheetTitle("Other CLI") }));
    expect(s.getByText(C.admin.root_owned)).toBeTruthy();
    expect(s.getByText("/usr/local/lib/node_modules")).toBeTruthy();
    expect(s.queryByRole("button", { name: C.install("Other CLI") })).toBeNull();
  });

  it("says why when the core answers install it yourself", async () => {
    sheet({ schema: "vajra.setup_plan/1", id: "other", manual: "unpinned_dependency" });
    fireEvent.click((await rowOf("Other CLI")).getByRole("button", { name: C.planOneClick("Other CLI") }));
    await waitFor(() => expect(screen.getByText(C.manual.unpinned_dependency)).toBeTruthy());
    expect(screen.queryByRole("button", { name: C.install("Other CLI") })).toBeNull();
  });

  it("offers Repair for a broken harness and shows a rollback plainly", async () => {
    sheet({ ...PLAN, id: "codex", plan: { ...PLAN.plan, id: "codex" } }, { stream: "setup-codex", report: { outcome: "rolled_back", reason: "closure_mismatch", exit: 0, version: null } });
    fireEvent.click((await rowOf("Codex CLI")).getByRole("button", { name: C.planOneClick("Codex CLI") }));
    const s = within(await screen.findByRole("region", { name: C.sheetTitle("Codex CLI") }));
    fireEvent.click(s.getByRole("button", { name: C.repair("Codex CLI") }));
    await waitFor(() => expect(s.getByText(C.outcome.rolled_back)).toBeTruthy());
  });
});

// D7: the engine row. Off until the security review turns the catalog gate on; then the same sheet, with its own facts.
const ENGINE_HASH = "d".repeat(64);
const TGZ = "e".repeat(64);
const ENGINE_PLAN = {
  schema: "vajra.setup_plan/1",
  id: "engine",
  plan: {
    id: "engine",
    method: "engine_bundle",
    command: ["/bin/bash", "/Users/me/.claude/skills/vajra/scripts/install.sh", "--no-hooks"],
    tools: [],
    source: "Bundled with Vajra Desktop",
    version: "0.6.3",
    target: "/Users/me/.claude/skills/vajra",
    pin: { kind: "engine", tgz_sha256: TGZ, build: "release", case: "update", old_version: "0.6.2", old_root: [1, 2], workflows: ["vajra-deliver.js"], home: "/Users/me", differs: 3 },
    needs_admin: null,
    notes: ["no_hooks", "copies_workflows", "creates_key"],
    scope_registry: null,
    deps: [],
    hash: ENGINE_HASH,
  },
};
const engineOn = { ...LIST, engine: { installed: true, command: LIST.engine.command, state: "installed", one_click: true } };

describe("engine install failures before launch", () => {
  it.each([false, true])("asks for fresh consent and retries with the current plan (guided: %s)", async (guided) => {
    const refreshedHash = "b".repeat(64);
    let changed = false;
    const ipc = fakeIpc({
      setup_plan: () => changed ? { ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, hash: refreshedHash } } : ENGINE_PLAN,
      setup_consent: { token: TOKEN },
      setup_run: () => {
        if (changed) return { report: { outcome: "installed", reason: null, exit: 0, version: "0.6.3" } };
        changed = true;
        throw { error: "consent_required", detail: "setup refused" };
      },
      tail: { lines: [] },
    });
    setTransport(ipc.transport);
    const view = render(<OneClick row={{ id: "engine", name: C.engine, state: "broken", engine: true }} reload={async () => {}} opened={() => {}} guided={guided} />);
    if (!guided) fireEvent.click(await view.findByRole("button", { name: C.enginePlan }));
    fireEvent.click(await view.findByRole("button", { name: C.engineVerb.update }));
    expect(await view.findByText(/review the current plan, then approve it again/)).toBeTruthy();
    expect(view.queryByLabelText(C.output(C.engine))).toBeNull();
    fireEvent.click(view.getByRole("button", { name: S.states.retry }));
    fireEvent.click(await view.findByRole("button", { name: C.engineVerb.update }));
    expect(await view.findByText(C.outcome.installed)).toBeTruthy();
    expect(ipc.calls.filter((call) => call.cmd === "setup_consent").map((call) => call.args?.hash)).toEqual([ENGINE_HASH, refreshedHash]);
  });

  it.each([false, true])("explains install IPC refusals after showing the plan (guided: %s)", async (guided) => {
    for (const [code, message, detail = "setup refused"] of [
      ["no_space", C.engineManual.no_space],
      ["setup_running", C.engineManual.setup_running],
      ["engine_staging_not_writable", C.engineManual.engine_staging_not_writable],
      ["engine_in_use", /terminal may be opening or a run may be starting.*close the terminal or finish the run before trying again/, "a terminal is opening"],
      ["engine_in_use", /finish or close any open campaign/],
      ["future_code", "future_code: setup refused"],
    ]) {
      const ipc = fakeIpc({
        setup_plan: ENGINE_PLAN,
        setup_consent: { token: TOKEN },
        setup_run: () => { throw { error: code, detail }; },
        tail: { lines: [] },
      });
      setTransport(ipc.transport);
      const view = render(<OneClick row={{ id: "engine", name: C.engine, state: "broken", engine: true }} reload={async () => {}} opened={() => {}} guided={guided} />);
      if (!guided) fireEvent.click(await view.findByRole("button", { name: C.enginePlan }));
      fireEvent.click(await view.findByRole("button", { name: C.engineVerb.update }));
      expect(await view.findByText(message)).toBeTruthy();
      expect(view.queryByLabelText(C.output(C.engine))).toBeNull();
      view.unmount();
    }
  });

  it.each([
    ["no_space", C.engineManual.no_space],
    ["setup_running", C.engineManual.setup_running],
    ["engine_in_use", "Finish any open run, finish or close any open campaign, and close any open session or terminal before trying the engine install again."],
    ["engine_state_unsafe", C.engineManual.engine_state_unsafe],
    ["workflows_link", C.engineManual.workflows_link],
    ["spawn_failed", "The shell could not start."],
  ])("explains %s without an exit code or installer output", async (reason, message) => {
    for (const guided of [false, true]) {
      const ipc = fakeIpc({ setup_plan: ENGINE_PLAN, setup_consent: { token: TOKEN },
        setup_run: { report: { outcome: "failed", reason, exit: null, version: null } }, tail: { lines: [] } });
      setTransport(ipc.transport);
      const view = render(<OneClick row={{ id: "engine", name: C.engine, state: "broken", engine: true }} reload={async () => {}} opened={() => {}} guided={guided} />);
      if (!guided) fireEvent.click(await view.findByRole("button", { name: C.enginePlan }));
      fireEvent.click(await view.findByRole("button", { name: C.engineVerb.update }));
      expect(await view.findByText(message)).toBeTruthy();
      expect(view.queryByLabelText(C.output(C.engine))).toBeNull();
      view.unmount();
    }
  });
});

it.each([false, true])("announces the outcome and reason in the existing status region (guided: %s)", async (guided) => {
  const result = { report: { outcome: "rolled_back", reason: "not_signed", exit: null, version: null } };
  let finish!: (value: typeof result) => void;
  const run = new Promise<typeof result>((resolve) => { finish = resolve; });
  const ipc = fakeIpc({ setup_plan: ENGINE_PLAN, setup_consent: { token: TOKEN }, setup_run: () => run, tail: { lines: [] } });
  setTransport(ipc.transport);
  const view = render(<OneClick row={{ id: "engine", name: C.engine, state: "broken", engine: true }} reload={async () => {}} opened={() => {}} guided={guided} />);
  if (!guided) fireEvent.click(await view.findByRole("button", { name: C.enginePlan }));
  const update = await view.findByRole("button", { name: C.engineVerb.update });
  const status = view.getByRole("status");
  fireEvent.click(update);
  expect(within(status).getByText(C.running)).toBeTruthy();
  finish(result);
  expect(await within(status).findByText(C.outcome.rolled_back)).toBeTruthy();
  expect(within(status).getByText(C.runReason.not_signed)).toBeTruthy();
  expect(view.getByRole("status")).toBe(status);
});

describe("preserved skills after engine recovery", () => {
  const report = { outcome: "installed", reason: null, exit: 0, version: "0.6.3" };
  it("reads kept skill names, defaults an older core to none, and refuses malformed names", () => {
    expect(parseSetupRun({ report, kept_skills: ["spec"] })).toMatchObject({ kept_skills: ["spec"] });
    expect(parseSetupRun({ report })).toMatchObject({ kept_skills: [] });
    expect(parseSetupRun({ report, kept_skills: ["API spec"] })).toMatchObject({ kept_skills: ["API spec"] });
    for (const names of [["spec/nested"], ["spec\\nested"], [".hidden"], ["bad\nname"], ["spec\n"], ["spéc"], "spec", Array(257).fill("spec")]) {
      expect(parseSetupRun({ report, kept_skills: names })).toBeNull();
    }
  });
  it.each([
    [true, "installed"], [false, "installed"], [true, "rolled_back"], [false, "rolled_back"],
  ] as const)("names the kept folder (guided: %s, outcome: %s)", async (guided, outcome) => {
    const ipc = fakeIpc({ setup_plan: ENGINE_PLAN, setup_consent: { token: TOKEN },
      setup_run: { report: { ...report, outcome }, kept_skills: ["spec"] }, tail: { lines: [] } });
    setTransport(ipc.transport);
    render(<OneClick row={{ id: "engine", name: C.engine, state: "broken", engine: true }} reload={async () => {}} opened={() => {}} guided={guided} />);
    if (!guided) fireEvent.click(await screen.findByRole("button", { name: C.enginePlan }));
    fireEvent.click(await screen.findByRole("button", { name: C.engineVerb.update }));
    expect((await screen.findByText(/Kept your changed skill folder as yours/)).textContent).toContain("~/.claude/skills/spec");
    expect(screen.getByText(C.outcome[outcome])).toBeTruthy();
  });
  it("names a kept agent too (bhishma L8)", async () => {
    expect(parseSetupRun({ report, kept_agents: ["review agent.md"] })).toMatchObject({ kept_agents: ["review agent.md"], kept_skills: [] });
    expect(parseSetupRun({ report })).toMatchObject({ kept_agents: [] });
    expect(parseSetupRun({ report, kept_agents: ["../arjuna.md"] })).toBeNull();
    const ipc = fakeIpc({ setup_plan: ENGINE_PLAN, setup_consent: { token: TOKEN },
      setup_run: { report, kept_agents: ["review agent.md"] }, tail: { lines: [] } });
    setTransport(ipc.transport);
    render(<OneClick row={{ id: "engine", name: C.engine, state: "broken", engine: true }} reload={async () => {}} opened={() => {}} />);
    fireEvent.click(await screen.findByRole("button", { name: C.enginePlan }));
    fireEvent.click(await screen.findByRole("button", { name: C.engineVerb.update }));
    expect((await screen.findByText(/Kept your changed agent as yours/)).textContent).toContain("~/.claude/agents/review agent.md");
  });
});

describe("entries an engine install placed that changed since (bhishma L4, L7, L8)", () => {
  const placed = [
    { kind: "skill", name: "API spec", state: "removed" },
    { kind: "skill", name: "spec", state: "changed" },
    { kind: "skill", name: "../escape", state: "changed" },
    { kind: "skill", name: "nested\\escape", state: "changed" },
    { kind: "skill", name: "spec\n", state: "changed" },
    { kind: "tool", name: "x", state: "changed" },
    { kind: "skill", name: "y", state: "deleted" },
  ];
  it("keeps only well-formed entries and reads an older core as none", () => {
    const r = parseSetupList({ ...engineOn, engine: { ...engineOn.engine, placed } });
    expect(r.ok && r.value.engine.placed).toEqual([{ kind: "skill", name: "API spec", state: "removed" }, { kind: "skill", name: "spec", state: "changed" }]);
    const old = parseSetupList(engineOn);
    expect(old.ok && old.value.engine.placed).toEqual([]);
  });
  it("lists each with its path, keeps a changed one as the owner's, and adds a removed one back", async () => {
    let list: unknown = { ...engineOn, engine: { ...engineOn.engine, placed, skills_to_restore: ["API spec"] } };
    const ipc = fakeIpc({ setup_list: () => list, setup_placed: () => { list = engineOn; return { ok: true }; } });
    setTransport(ipc.transport);
    render(<SetupPanel />);
    const section = within(await screen.findByRole("region", { name: C.placedTitle }));
    expect(section.getByText("~/.claude/skills/API spec")).toBeTruthy();
    expect(section.getByText("~/.claude/skills/spec")).toBeTruthy();
    expect(section.queryByText(/escape/)).toBeNull();
    expect(section.queryByRole("button", { name: C.placedOfferLabel("spec") })).toBeNull();
    fireEvent.click(section.getByRole("button", { name: C.placedOfferLabel("API spec") }));
    await waitFor(() => expect(screen.queryByRole("region", { name: C.placedTitle })).toBeNull());
    expect(ipc.calls.find((c) => c.cmd === "setup_placed")?.args).toEqual({ kind: "skill", name: "API spec", action: "offer" });
  });
  it("says so when the choice can't be saved", async () => {
    const ipc = fakeIpc({ setup_list: { ...engineOn, engine: { ...engineOn.engine, placed } }, setup_placed: new Error("io") });
    setTransport(ipc.transport);
    render(<SetupPanel />);
    const section = within(await screen.findByRole("region", { name: C.placedTitle }));
    fireEvent.click(section.getByRole("button", { name: C.placedKeepLabel("spec") }));
    expect(await section.findByText(C.placedFailed)).toBeTruthy();
  });
  it("blocks Add back while Repair requests consent and runs", async () => {
    let finishConsent!: () => void;
    const consent = new Promise<void>((resolve) => { finishConsent = resolve; });
    let finishRun!: () => void;
    const run = new Promise<void>((resolve) => { finishRun = resolve; });
    const ipc = fakeIpc({
      setup_list: { ...engineOn, engine: { ...engineOn.engine, skills_to_restore: ["spec"], placed: [{ kind: "skill", name: "spec", state: "removed" }] } },
      setup_plan: { ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, pin: { ...ENGINE_PLAN.plan.pin, case: "repair" } } },
      setup_consent: async () => { await consent; return { token: "token" }; },
      setup_run: async () => { await run; return { report: { outcome: "installed", exit: 0 } }; },
      setup_placed: { ok: true },
    });
    setTransport(ipc.transport);
    render(<SetupPanel />);
    fireEvent.click(await screen.findByRole("button", { name: C.enginePlan }));
    fireEvent.click(await screen.findByRole("button", { name: C.engineVerb.repair }));
    const addBack = screen.getByRole("button", { name: C.placedOfferLabel("spec") });
    expect(addBack.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(addBack);
    expect(ipc.calls.some((call) => call.cmd === "setup_placed")).toBe(false);
    finishConsent();
    await waitFor(() => expect(ipc.calls.some((call) => call.cmd === "setup_run")).toBe(true));
    expect(addBack.getAttribute("aria-disabled")).toBe("true");
    finishRun();
    await waitFor(() => expect(addBack.hasAttribute("aria-disabled")).toBe(false));
  });

  it.each([["skill", true], ["skill", false], ["agent", false]] as const)("blocks Repair until Add back and replan finish for a %s (notice: %s)", async (kind, notice) => {
    let scheduled = false;
    const name = kind === "skill" ? "spec" : "arjuna.md";
    const refreshedHash = "b".repeat(64);
    let finishSave!: () => void;
    const save = new Promise<void>((resolve) => { finishSave = resolve; });
    let finishPlan!: () => void;
    const refreshedPlan = new Promise<void>((resolve) => { finishPlan = resolve; });
    const repairPlan = (hash: string, additions: boolean) => ({
      ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, hash, pin: {
        ...ENGINE_PLAN.plan.pin, case: "repair",
        agents: additions && kind === "agent" ? [name] : [],
        skills: additions && kind === "skill" ? [name] : [],
      } },
    });
    const ipc = fakeIpc({
      setup_list: () => ({ ...engineOn, engine: { ...engineOn.engine,
        agents_to_restore: !scheduled && kind === "agent" ? [name] : [],
        skills_to_restore: !scheduled && kind === "skill" ? [name] : [],
        placed: !scheduled && notice ? [{ kind, name, state: "removed" }] : [],
      } }),
      setup_plan: () => scheduled ? refreshedPlan.then(() => repairPlan(refreshedHash, true)) : repairPlan(ENGINE_PLAN.plan.hash, false),
      setup_placed: async () => { await save; scheduled = true; return { ok: true }; },
      setup_consent: { token: "token" },
    });
    setTransport(ipc.transport);
    render(<SetupPanel />);
    fireEvent.click(await screen.findByRole("button", { name: C.enginePlan }));
    const repair = await screen.findByRole("button", { name: C.engineVerb.repair });
    if (!notice) expect(screen.queryByRole("region", { name: C.placedTitle })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: C.placedOfferLabel(name) }));
    expect(repair.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(repair);
    expect(ipc.calls.some((call) => call.cmd === "setup_consent")).toBe(false);
    finishSave();
    await waitFor(() => expect(ipc.calls.filter((call) => call.cmd === "setup_plan")).toHaveLength(2));
    expect(screen.queryByRole("button", { name: C.engineVerb.repair })).toBeNull();
    finishPlan();
    expect(ipc.calls.find((call) => call.cmd === "setup_placed")?.args).toEqual({ kind, name, action: "offer" });
    expect(await screen.findByText(name)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: C.engineVerb.repair }));
    await waitFor(() => expect(ipc.calls.find((call) => call.cmd === "setup_consent")?.args).toMatchObject({ hash: refreshedHash }));
  });
});

describe("engine row", () => {
  it.each([
    ["workflows_link", "linked or non-regular Vajra workflow"],
    ["workflows_not_writable", "Make sure ~/.claude/workflows or its existing parent is writable"],
    ["engine_state_unsafe", "Check that ~/.claude/vajra is a private directory with safe signing files"],
    ["engine_staging_not_writable", "Make sure ~/.claude/.vajra-install or its existing parent is writable"],
  ])("names a blocked skill and explains %s before Add back", async (reason, guidance) => {
    panel({ ...engineOn, engine: { ...engineOn.engine, placement_repair_allowed: true, placement_repair_block: reason, skills_occupied: ["spec"], placed: [] } });
    expect(await screen.findByText((text) => text.includes("can't restore ~/.claude/skills/spec") && text.includes(guidance))).toBeTruthy();
    expect(screen.queryByRole("button", { name: C.placedOfferLabel("spec") })).toBeNull();
  });

  it("offers Add back only for removed agents the core lists as eligible", async () => {
    panel({ ...engineOn, engine: {
      ...engineOn.engine, placement_repair_allowed: true, agents_to_restore: ["arjuna.md"],
      agents_occupied: [], agents_manual_restore: [],
      placed: [{ kind: "agent", name: "arjuna.md", state: "removed" }, { kind: "agent", name: "legacy.md", state: "removed" }],
    } });
    const notice = within(await screen.findByRole("region", { name: C.placedTitle }));
    expect(notice.getByRole("button", { name: C.placedOfferLabel("arjuna.md") })).toBeTruthy();
    expect(notice.queryByRole("button", { name: C.placedOfferLabel("legacy.md") })).toBeNull();
    expect(notice.getByRole("button", { name: C.placedKeepLabel("legacy.md") })).toBeTruthy();
  });

  it("lets the owner schedule an acknowledged agent before planning a fresh engine install", async () => {
    const ipc = fakeIpc({
      setup_list: { ...engineOn, engine: { ...engineOn.engine, state: "missing", installed: false, agents_to_restore: ["arjuna.md"], placed: [] } },
      setup_placed: { ok: true },
    });
    setTransport(ipc.transport);
    render(<SetupPanel />);
    fireEvent.click(await screen.findByRole("button", { name: C.placedOfferLabel("arjuna.md") }));
    await waitFor(() => expect(ipc.calls.find((call) => call.cmd === "setup_placed")?.args).toEqual({ kind: "agent", name: "arjuna.md", action: "offer" }));
    expect(ipc.calls.some((call) => call.cmd === "setup_plan")).toBe(false);
  });

  it.each([true, false])("explains a blocked skill destination until it is writable (placement notice %s)", async (notice) => {
    let writable = false;
    const ipc = fakeIpc({ setup_list: () => ({ ...engineOn, engine: { ...engineOn.engine, skills_to_restore: writable ? ["spec"] : [], skills_occupied: writable ? [] : ["spec"], placed: notice ? [{ kind: "skill", name: "spec", state: "removed" }] : [] } }) });
    setTransport(ipc.transport);
    function Recheck() {
      const setup = useSetup();
      return <><button onClick={() => void setup.reload()}>Check again</button><SetupPanel setup={setup} /></>;
    }
    render(<Recheck />);
    const guidance = C.skillDestinationOccupied("~/.claude/skills/spec");
    expect(await screen.findByText(guidance)).toBeTruthy();
    expect(screen.queryByRole("button", { name: C.placedOfferLabel("spec") })).toBeNull();
    writable = true;
    fireEvent.click(screen.getByRole("button", { name: "Check again" }));
    expect(await screen.findByRole("button", { name: C.placedOfferLabel("spec") })).toBeTruthy();
    expect(screen.queryByText(guidance)).toBeNull();
  });

  it("hides Add back for a manually restorable skill even if the bundle can repair other entries", async () => {
    panel({ ...engineOn, engine: { ...engineOn.engine, placement_repair_allowed: true, skills_to_restore: ["testing"], skills_manual_restore: ["spec"], placed: [{ kind: "skill", name: "spec", state: "removed" }, { kind: "skill", name: "testing", state: "removed" }] } });
    expect(await screen.findByText(C.skillsManualRestore("spec"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: C.placedOfferLabel("spec") })).toBeNull();
    expect(screen.getByRole("button", { name: C.placedOfferLabel("testing") })).toBeTruthy();
  });

  it("names a manual restore for a removed skill on a user-owned engine", async () => {
    panel({ ...engineOn, engine: { ...engineOn.engine, placement_repair_allowed: false, skills_manual_restore: ["spec"], placed: [{ kind: "skill", name: "spec", state: "removed" }] } });
    expect(await screen.findByText(/if both the signing key and integrity checks pass.*manifest\.json.*listed files under bundled-skills for spec.*copy only those regular files one at a time.*skip unlisted files and symlinks/i)).toBeTruthy();
    expect(screen.getByText(C.agentDoctorCommand)).toBeTruthy();
    expect(screen.queryByRole("button", { name: C.placedOfferLabel("spec") })).toBeNull();
    expect(screen.getByRole("button", { name: C.placedKeepLabel("spec") })).toBeTruthy();
  });

  it("names optional agent restores for a user-owned engine even when no placement notice remains", async () => {
    panel({ ...engineOn, engine: { ...engineOn.engine, one_click: false, agents_missing: 0, agents_manual_restore: ["krishna.md"], required_agents_manual_restore: [], placed: [] } });
    expect(await screen.findByText(/if both the signing key and integrity checks pass.*krishna\.md.*signed manifest\.json.*only if its source is a regular file listed there and its SHA-256 matches the listed digest.*skip unlisted files and symlinks/i)).toBeTruthy();
    expect(screen.getByText(C.agentDoctorCommand)).toBeTruthy();
    expect(screen.queryByRole("button", { name: C.placedOfferLabel("krishna.md") })).toBeNull();
  });

  it("keeps the rollback report and output while the completion reload fetches a new Repair plan", async () => {
    let cleared = false;
    let finishRun!: () => void;
    let finishRetry!: () => void;
    let finishPlan!: () => void;
    const run = new Promise<void>((resolve) => { finishRun = resolve; });
    const retry = new Promise<void>((resolve) => { finishRetry = resolve; });
    const refreshed = new Promise<void>((resolve) => { finishPlan = resolve; });
    const hash = "b".repeat(64);
    const backup = "backup-20261112T201500Z";
    let runs = 0;
    const repairPlan = (planHash: string) => ({
      ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, hash: planHash, pin: { ...ENGINE_PLAN.plan.pin, case: "repair" } },
    });
    const ipc = fakeIpc({
      setup_list: () => ({ ...engineOn, engine: { ...engineOn.engine, agents_occupied: cleared ? [] : ["arjuna.md"] } }),
      setup_plan: () => cleared ? refreshed.then(() => repairPlan(hash)) : repairPlan(ENGINE_HASH),
      setup_consent: { token: "token" },
      setup_run: async () => {
        if (++runs === 2) {
          await retry;
          return { report: { outcome: "failed", reason: "no_space", exit: null } };
        }
        await run;
        return { report: { outcome: "rolled_back", exit: 1 }, backup, kept_skills: ["spec"] };
      },
      tail: (args?: Record<string, unknown>) => ({ lines: args?.afterSeq === 0 ? [{ seq: 1, text: "Installer rolled back" }] : [] }),
    });
    setTransport(ipc.transport);
    render(<SetupPanel />);
    fireEvent.click(await screen.findByRole("button", { name: C.enginePlan }));
    fireEvent.click(await screen.findByRole("button", { name: C.engineVerb.repair }));
    await waitFor(() => expect(ipc.calls.some((call) => call.cmd === "setup_run")).toBe(true));
    cleared = true;
    finishRun();
    await waitFor(() => expect(ipc.calls.filter((call) => call.cmd === "setup_plan")).toHaveLength(2));
    expect(screen.queryByRole("button", { name: C.engineVerb.repair })).toBeNull();
    const result = screen.getByText(C.outcome.rolled_back);
    expect(screen.getByText(C.engineBackup(backup))).toBeTruthy();
    expect(screen.getByText(C.engineKeptSkill("spec"))).toBeTruthy();
    expect(screen.getByLabelText(C.output(C.engine)).textContent).toContain("Installer rolled back");
    finishPlan();
    const repair = await screen.findByRole("button", { name: C.engineVerb.repair });
    expect(screen.getByText(C.outcome.rolled_back)).toBe(result);
    fireEvent.click(repair);
    expect(screen.queryByLabelText(C.output(C.engine))).toBeNull();
    await waitFor(() => expect(ipc.calls.filter((call) => call.cmd === "setup_consent").at(-1)?.args).toEqual({ id: "engine", hash }));
    finishRetry();
    expect(await screen.findByText(C.outcome.failed)).toBeTruthy();
    expect(screen.queryByLabelText(C.output(C.engine))).toBeNull();
    expect(ipc.calls.filter((call) => call.cmd === "tail").at(-1)?.args?.afterSeq).toBe(1);
  });

  it("refreshes an open Repair plan when Check again finds a cleared agent destination", async () => {
    let cleared = false;
    let finishPlan!: () => void;
    const pendingPlan = new Promise<void>((resolve) => { finishPlan = resolve; });
    const hash = "b".repeat(64);
    const repairPlan = (planHash: string, agents: string[]) => ({
      ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, hash: planHash, pin: { ...ENGINE_PLAN.plan.pin, case: "repair", agents, skills: [] } },
    });
    const ipc = fakeIpc({
      setup_list: () => ({ ...engineOn, engine: { ...engineOn.engine, agents_occupied: cleared ? [] : ["arjuna.md"] } }),
      setup_plan: () => cleared ? pendingPlan.then(() => repairPlan(hash, ["arjuna.md"])) : repairPlan(ENGINE_HASH, []),
      setup_consent: { token: "token" },
      setup_run: { report: { outcome: "installed", exit: 0 } },
    });
    function Recheck() {
      const setup = useSetup();
      return <><button onClick={() => void setup.reload()}>Check again</button><SetupPanel setup={setup} /></>;
    }
    setTransport(ipc.transport);
    render(<Recheck />);
    fireEvent.click(await screen.findByRole("button", { name: C.enginePlan }));
    expect(await screen.findByRole("button", { name: C.engineVerb.repair })).toBeTruthy();
    cleared = true;
    fireEvent.click(screen.getByRole("button", { name: "Check again" }));
    await waitFor(() => expect(ipc.calls.filter((call) => call.cmd === "setup_plan")).toHaveLength(2));
    expect(screen.queryByRole("button", { name: C.engineVerb.repair })).toBeNull();
    expect(ipc.calls.some((call) => call.cmd === "setup_consent")).toBe(false);
    finishPlan();
    fireEvent.click(await screen.findByRole("button", { name: C.engineVerb.repair }));
    await waitFor(() => expect(ipc.calls.find((call) => call.cmd === "setup_consent")?.args).toEqual({ id: "engine", hash }));
  });

  it("shows a Broken engine plainly, with the terminal command, and reads an unknown state as missing", async () => {
    panel({ ...LIST, engine: { ...LIST.engine, state: "broken", one_click: false } });
    const r = await rowOf(C.engine);
    expect(r.getByText(C.engineState.broken)).toBeTruthy();
    expect(r.getByText(C.engineBroken)).toBeTruthy();
    expect(r.getByText(LIST.engine.command)).toBeTruthy();
    const odd = parseSetupList({ ...LIST, engine: { installed: true, command: "x", state: "magic", one_click: true, line: "skills_copy" } });
    expect(odd.ok && odd.value.engine).toEqual({ installed: false, command: "x", state: "missing", one_click: false, reason: null, line: "skills_copy", agents_missing: null, agents_to_restore: [], required_agents_to_restore: [], agents_occupied: [], agents_manual_restore: [], required_agents_manual_restore: [], placement_repair_allowed: true, skills_to_restore: [], skills_occupied: [], skills_manual_restore: [], placed: [] });
  });

  it("says to remove a leftover folder with no line, keeps only the known reason, and fits the bundled line", async () => {
    panel({ ...LIST, engine: { installed: false, command: "", state: "missing", one_click: false, reason: "leftover_folder", line: null } });
    const r = await rowOf(C.engine);
    expect(r.getByText(C.engineLeftover)).toBeTruthy();
    expect(r.queryByText(C.engineHint)).toBeNull();
    const read = (engine: object) => { const p = parseSetupList({ ...LIST, engine: { ...LIST.engine, ...engine } }); return p.ok ? p.value.engine : null; };
    expect(read({ reason: "something_else" })?.reason).toBeNull();
    expect(read({ reason: "leftover_folder", installed: true, state: "installed" })?.reason).toBeNull();
    expect(read({ command: "x".repeat(1025) })).toBeNull();
    expect(read({ line: undefined })).toMatchObject({ command: "", line: null });
  });

  it("with no checked engine copy in the app, says so plainly and shows no line (walkthrough F2)", async () => {
    panel({ ...LIST, engine: { installed: false, command: "", state: "missing", one_click: false, reason: "no_bundled_engine", line: null } });
    const r = await rowOf(C.engine);
    expect(r.getByText(C.engineNoBundle)).toBeTruthy();
    expect(r.queryByText(C.engineHint)).toBeNull();
    expect(r.queryByText(/scripts\/install\.sh/)).toBeNull();
  });

  it("reads the longest engine line the core can send (Codex P2 on #283)", () => {
    // The core's engine row for the deepest app path whose bundled line still fits; manual_tests.rs in the core
    // checks these bytes against the line it generates, so the two limits can't drift apart.
    const golden = JSON.parse(readFileSync(resolve(__dirname, "../../core/tests/fixtures/setup/engine-longest-line.json"), "utf8"));
    expect(golden.command.length).toBeGreaterThan(1000);
    const r = parseSetupList({ ...LIST, engine: golden });
    expect(r.ok).toBe(true);
    expect(r.ok && r.value.engine.command).toBe(golden.command);
  });

  it("offers no engine install while the gate is off or an install is running", async () => {
    panel({ ...LIST, engine: { ...LIST.engine, state: "installing", one_click: true } });
    const r = await rowOf(C.engine);
    expect(r.getByText(C.engineInstalling)).toBeTruthy();
    expect(r.queryByRole("button", { name: C.enginePlan })).toBeNull();
    cleanup();
    panel();
    await rowOf(C.engine);
    expect(screen.queryByRole("button", { name: C.enginePlan })).toBeNull();
  });

  it("shows what the engine install changes and consents on the plan's hash", async () => {
    const ipc = fakeIpc({
      setup_list: engineOn,
      setup_plan: ENGINE_PLAN,
      setup_consent: { token: TOKEN },
      setup_run: { stream: "setup-engine", report: { outcome: "installed", reason: null, exit: 0, version: "0.6.3" }, case: "update", backup: "backup-20261112T201500Z" },
      tail: { lines: [{ seq: 1, text: "installed" }], gap: false, head_seq: 1, spill_start: null, spill_end: null },
    });
    setTransport(ipc.transport);
    render(<SetupPanel />);
    fireEvent.click((await rowOf(C.engine)).getByRole("button", { name: C.enginePlan }));
    const s = within(await screen.findByRole("region", { name: C.engineSheetTitle }));
    expect(s.getByText(ENGINE_PLAN.plan.command.join(" "))).toBeTruthy();
    expect(s.getByText(C.engineCase.update)).toBeTruthy();
    expect(s.getByText("0.6.2")).toBeTruthy();
    expect(s.getByText(C.engineDiffers(3))).toBeTruthy();
    expect(s.getByText(TGZ)).toBeTruthy();
    expect(s.getByText("vajra-deliver.js")).toBeTruthy();
    expect(s.getByText(C.engineNote.no_hooks)).toBeTruthy();
    expect(s.getByText(C.engineNote.creates_key)).toBeTruthy();
    expect(s.getByText(C.engineRestart)).toBeTruthy();
    expect(s.queryByText(C.field.tools)).toBeNull();
    fireEvent.click(s.getByRole("button", { name: C.engineVerb.update }));
    await waitFor(() => expect(s.getByText(C.outcome.installed)).toBeTruthy());
    expect(s.getByText(C.engineBackup("backup-20261112T201500Z"))).toBeTruthy();
    expect(ipc.calls.find((c) => c.cmd === "setup_consent")!.args).toEqual({ id: "engine", hash: ENGINE_HASH });
    expect(ipc.calls.find((c) => c.cmd === "setup_run")!.args).toEqual({ id: "engine", token: TOKEN });
    expect(document.body.innerHTML).not.toContain(TOKEN);
  });

  it("says why the engine install is install it yourself, in the engine's own words", async () => {
    const ipc = fakeIpc({ setup_list: engineOn, setup_plan: { schema: "vajra.setup_plan/1", id: "engine", manual: "engine_in_use" } });
    setTransport(ipc.transport);
    render(<SetupPanel />);
    fireEvent.click((await rowOf(C.engine)).getByRole("button", { name: C.enginePlan }));
    await waitFor(() => expect(screen.getByText(C.engineManual.engine_in_use)).toBeTruthy());
  });

  it("refuses an engine plan whose pin is malformed, so the sheet never guesses", async () => {
    const { parseSetupPlan } = await import("../src/setupContract");
    expect(parseSetupPlan(ENGINE_PLAN).ok).toBe(true);
    for (const pin of [{ ...ENGINE_PLAN.plan.pin, case: "sideways" }, { ...ENGINE_PLAN.plan.pin, tgz_sha256: "x" }, { ...ENGINE_PLAN.plan.pin, differs: -1 }, null]) {
      expect(parseSetupPlan({ ...ENGINE_PLAN, plan: { ...ENGINE_PLAN.plan, pin } }).ok).toBe(false);
    }
  });
});

describe("parseSetupPlan", () => {
  it("refuses a plan without a 64-hex hash or with a non-text command", async () => {
    const { parseSetupPlan } = await import("../src/setupContract");
    expect(parseSetupPlan(PLAN).ok).toBe(true);
    expect(parseSetupPlan({ ...PLAN, plan: { ...PLAN.plan, hash: "x" } }).ok).toBe(false);
    expect(parseSetupPlan({ ...PLAN, plan: { ...PLAN.plan, command: [1] } }).ok).toBe(false);
    expect(parseSetupPlan({ ...PLAN, schema: "vajra.setup_plan/2" }).ok).toBe(false);
  });
});
