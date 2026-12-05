import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { setTransport } from "../src/ipc";
import { Home } from "../src/screens/home/Home";
import { CurrentProject } from "../src/projects/current";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { isShortAsk, MIN_ASK, validate } from "../src/screens/home/validate";
import { ProjectsProvider } from "../src/projects/store";
import { PreferencesProvider } from "../src/preferences";
import { UNSORTED_ID } from "../src/projects/adapter";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

const rows = (ok: boolean) => ({
  rows: [
    { name: "claude", ok: true, detail: "2.1.0", fix: "" },
    { name: "hooks", ok, detail: ok ? "registered" : "not registered", fix: ok ? "" : "bash install.sh" },
  ],
  start_enabled: ok,
});
const handle = { stream: "s1", session_id: "u", run_id: "20261106-1500", campaign: "deliver-20261106-1500" };
/** What `act_start_run` answers: a receipt, with the run handle when it started. */
const receipt = (state: string, o: Record<string, unknown> = {}) => ({ schema: "vajra.receipt/1", action_id: "act-x", project_id: "p_x", action: "start_run", target: "p_x", expect_generation: null, current_generation: null, state, reason: null, detail: null, retry: "no", rev: 1, ts_ms: 1, ...o });
const started = { receipt: receipt("done"), result: handle };
const camp = (o = {}) => ({ slug: "c1", goal: "ship it", status: "active", passing: 2, total: 5, ...o });

afterEach(() => {
  cleanup();
  setTransport();
  window.location.hash = "";
});

async function open(replies: Record<string, unknown>) {
  const f = fakeIpc({ resume_targets: { targets: {} }, ...replies });
  setTransport(f.transport);
  render(<Home />);
  await waitFor(() => expect(f.calls.map((c) => c.cmd)).toContain("list_campaigns"));
  return f;
}
const fill = (label: string, v: string) => fireEvent.change(screen.getByLabelText(label), { target: { value: v } });

describe("validate", () => {
  const ok = { repo: "/r", ask: "do the thing now", base: "main", rounds: "2", maxInFlight: "4" };
  // The person is never told to type more. An ask under the engine's minimum is not an error: it is marked short, and
  // the Start screen hands it to the Director-General instead of the engine (the tests below pin that it never starts).
  it("marks an ask under the workflow's minimum as short, never as an error, and takes exactly the minimum as a run", () => {
    for (const short of ["Yes", "do it", "  fix a bug  ", "123456789"]) {
      expect(isShortAsk(short)).toBe(true);
      expect(validate({ ...ok, ask: short }).ask).toBeUndefined();
    }
    expect(isShortAsk("1234567890")).toBe(false);
    expect(isShortAsk("   ")).toBe(false);
    expect(validate({ ...ok, ask: "   " }).ask).toBe(S.home.errAsk);
    expect(JSON.stringify(S.home)).not.toMatch(/at least \d+ characters|say a little more/i);
  });
  it("the minimum is the number the deliver workflow enforces", () => {
    const js = readFileSync(resolve(__dirname, "../../../workflows/vajra-deliver.js"), "utf8");
    expect(js).toContain(`ASK.length < ${MIN_ASK} && !RESUME`);
  });
  it("accepts a good draft and names each bad field", () => {
    expect(validate(ok)).toEqual({});
    expect(Object.keys(validate({ repo: " ", ask: "", base: "", rounds: "4", maxInFlight: "17" })).sort()).toEqual(["ask", "base", "maxInFlight", "repo", "rounds"]);
    expect(validate({ ...ok, maxInFlight: "1.5" }).maxInFlight).toBeTruthy();
    expect(validate({ ...ok, rounds: "0" }).rounds).toBeTruthy();
  });
});

describe("Home launcher: a folder that is not a git repository", () => {
  const go = (replies: Record<string, unknown>) => open({ preflight: rows(true), list_campaigns: { campaigns: [] }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] }, act_start_run: started, ...replies });
  it("names what to do under the folder field and keeps Start off", async () => {
    const f = await go({ folder_is_git: { git: false } });
    await screen.findByText("registered");
    fill(S.home.repo, "/Users/me/empty");
    fill(S.home.ask, "ship it today");
    expect(await screen.findByText(S.folder.notGit, { selector: "p, span, div" }, { timeout: 2000 })).toBeTruthy();
    expect(f.calls.find((c) => c.cmd === "folder_is_git")?.args).toEqual({ path: "/Users/me/empty" });
    const start = screen.getByRole("button", { name: S.home.startButton });
    expect(start.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(start);
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false);
  });
  it("Start pressed before the field's check has answered still refuses a non-repository and starts nothing", async () => {
    const f = await go({ folder_is_git: { git: false } });
    await screen.findByText("registered");
    fill(S.home.repo, "/Users/me/empty");
    fill(S.home.ask, "ship it today");
    // No wait: the 300 ms debounce has not fired, so the field has not said anything yet.
    expect(screen.queryByText(S.folder.notGit)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "folder_is_git")).toBe(true));
    expect((await screen.findAllByRole("alert")).some((a) => a.textContent === S.folder.notGit)).toBe(true);
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false);
  });
  it("a git repository and a core without the check both leave Start on", async () => {
    await go({ folder_is_git: { git: true } });
    await screen.findByText("registered");
    fill(S.home.repo, "/Users/me/app");
    await new Promise((r) => setTimeout(r, 450));
    expect(screen.queryByText(S.folder.notGit)).toBeNull();
    expect(screen.getByRole("button", { name: S.home.startButton }).getAttribute("aria-disabled")).not.toBe("true");
    cleanup();
    await go({});
    await screen.findByText("registered");
    fill(S.home.repo, "/Users/me/app");
    await new Promise((r) => setTimeout(r, 450));
    expect(screen.queryByText(S.folder.notGit)).toBeNull();
    expect(screen.getByRole("button", { name: S.home.startButton }).getAttribute("aria-disabled")).not.toBe("true");
  });
});

describe("Home start envelope", () => {
  const T = "p_01JC3H0000000000000000000A";
  const stored = { schema: "vajra.project/1", id: T, name: "Harbor", root: "/src/api", root_key: {}, created: "2026-11-01T09:00:00Z", archived: null, rev: 1 };
  it("an older core without project_for_folder: falls back to the registered root, trailing slash and all", async () => {
    const f = fakeIpc({ preflight: rows(true), list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] }, project_list: { projects: [stored], skipped: 0, truncated: false }, act_start_run: started });
    setTransport(f.transport);
    render(<ProjectsProvider><Home /></ProjectsProvider>);
    await screen.findByText("registered");
    await waitFor(() => expect(f.calls.map((c) => c.cmd)).toContain("project_list"));
    await new Promise((r) => setTimeout(r, 20));
    fill(S.home.repo, "/src/api/");
    fill(S.home.ask, "fix the bug");
    fill(S.home.base, "main");
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(true));
    const env = (f.calls.find((c) => c.cmd === "act_start_run")!.args as { envelope: { project_id: string } }).envelope;
    expect(env.project_id).toBe(T);
  });
});

describe("Home start envelope: the core's identity", () => {
  const T = "p_01JC3H0000000000000000000A";
  const startFrom = async (folder: string, replies: Record<string, unknown>) => {
    const f = fakeIpc({ preflight: rows(true), list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] }, act_start_run: started, ...replies });
    setTransport(f.transport);
    render(<ProjectsProvider><Home /></ProjectsProvider>);
    await screen.findByText("registered");
    fill(S.home.repo, ` ${folder} `);
    fill(S.home.ask, "fix the bug");
    fill(S.home.base, "main");
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(true));
    return f;
  };
  const envelope = (f: Awaited<ReturnType<typeof startFrom>>) => (f.calls.find((c) => c.cmd === "act_start_run")!.args as { envelope: { project_id: string } }).envelope;

  it("names the project the core finds for a symlinked or linked-worktree folder, which no literal root match would", async () => {
    const f = await startFrom("/worktrees/api-fix", { project_for_folder: { project_id: T } });
    expect(f.calls.find((c) => c.cmd === "project_for_folder")?.args).toEqual({ path: "/worktrees/api-fix" });
    expect(envelope(f).project_id).toBe(T);
  });

  it("names p_unsorted when the core says no project owns the folder", async () => {
    const f = await startFrom("/elsewhere", { project_for_folder: { project_id: "p_unsorted" } });
    expect(envelope(f).project_id).toBe("p_unsorted");
  });

  it("never sends an id the core did not give: a malformed answer is Unsorted", async () => {
    const f = await startFrom("/elsewhere", { project_for_folder: { project_id: "p_" + "x".repeat(300) } });
    expect(envelope(f).project_id).toBe("p_unsorted");
  });
});

describe("Home short asks follow the selected folder", () => {
  const A = "p_01JC3H0000000000000000000A";
  const B = "p_01JC3H0000000000000000000B";
  const stored = { schema: "vajra.project/1" as const, id: A, name: "A", root: "/src/a", created: null, archived: null, rev: 1, registered: true as const };

  it.each([
    ["typed", true], ["typed", false], ["picked", true], ["picked", false],
  ] as const)("routes a %s folder to its own project (registered: %s)", async (source, registered) => {
    const f = fakeIpc({ preflight: rows(true), list_campaigns: { campaigns: [] }, resume_targets: { targets: {} },
      active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] },
      project_list: { projects: [stored], skipped: 0, truncated: false }, folder_is_git: { git: true },
      project_for_folder: { project_id: registered ? B : UNSORTED_ID },
      project_add: { outcome: "created", project: { ...stored, id: B, root: "/src/b" } },
      ask_lead: { ask_id: "ask-b", stream: "lead-b", generation: 1 } });
    setTransport(f.transport);
    render(<ProjectsProvider><CurrentProject.Provider value={{ project: stored, campaigns: [], focus: null, runId: null }}><Home /></CurrentProject.Provider></ProjectsProvider>);
    await screen.findByText(S.home.ready);
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "project_list")).toBe(true));
    const readsBefore = f.calls.filter((c) => c.cmd === "project_list").length;
    if (source === "typed") fill(S.home.repo, "/src/b");
    else {
      await act(async () => {
        window.location.hash = `#/p/${A}/launch?repo=%2Fsrc%2Fb&pick=1`;
        window.dispatchEvent(new HashChangeEvent("hashchange"));
      });
      await waitFor(() => expect((screen.getByLabelText(S.home.repo) as HTMLInputElement).value).toBe("/src/b"));
    }
    fill(S.home.ask, "fix login");
    fireEvent.click(screen.getByRole("button", { name: S.home.askDirector }));
    await waitFor(() => expect(window.location.hash).toBe(`#/p/${B}/orch`));
    expect(f.calls.find((c) => c.cmd === "project_for_folder")?.args).toEqual({ path: "/src/b" });
    expect(f.calls.find((c) => c.cmd === "ask_lead")?.args).toEqual({ projectId: B, text: "fix login" });
    expect(f.calls.filter((c) => c.cmd === "project_add").map((c) => c.args)).toEqual(registered ? [] : [{ path: "/src/b", confirmNested: false }]);
    expect(f.calls.filter((c) => c.cmd === "project_list").length).toBe(readsBefore + (registered ? 0 : 1));
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false);
  });

  it("reuses the current registered root with whitespace and a trailing slash", async () => {
    const f = fakeIpc({ preflight: rows(true), list_campaigns: { campaigns: [] }, resume_targets: { targets: {} },
      folder_is_git: { git: true }, ask_lead: { ask_id: "ask-a", stream: "lead-a", generation: 1 } });
    setTransport(f.transport);
    render(<CurrentProject.Provider value={{ project: stored, campaigns: [], focus: null, runId: null }}><Home /></CurrentProject.Provider>);
    await screen.findByText(S.home.ready);
    fill(S.home.repo, " /src/a/ ");
    fill(S.home.ask, "fix login");
    fireEvent.click(screen.getByRole("button", { name: S.home.askDirector }));
    await waitFor(() => expect(window.location.hash).toBe(`#/p/${A}/orch`));
    expect(f.calls.find((c) => c.cmd === "ask_lead")?.args).toEqual({ projectId: A, text: "fix login" });
    expect(f.calls.some((c) => c.cmd === "project_add" || c.cmd === "project_for_folder")).toBe(false);
  });
});

describe("Home", () => {
  it("names the checks in plain words, and shows a check it has no name for as the core sent it", async () => {
    const pre = { rows: [
      { name: "vajra doctor", ok: true, detail: "PASS", fix: "" },
      { name: "hooks registered", ok: true, detail: "yes (6 events)", fix: "" },
      { name: "workflow", ok: true, detail: "installed", fix: "" },
      { name: "jq", ok: true, detail: "/usr/bin/jq", fix: "" },
      { name: "constructor", ok: true, detail: "an odd id", fix: "" },
    ], start_enabled: true };
    const f = fakeIpc({ preflight: pre, list_campaigns: { campaigns: [] }, resume_targets: { targets: {} } });
    setTransport(f.transport);
    render(<Home />);
    expect(await screen.findByText("Engine self-check")).toBeTruthy();
    expect(screen.getByText("Safety hooks")).toBeTruthy();
    expect(screen.getByText("Run workflow")).toBeTruthy();
    expect(screen.getByText("jq")).toBeTruthy();
    expect(screen.getByText("constructor")).toBeTruthy();
    expect(screen.queryByText("vajra doctor")).toBeNull();
    expect(screen.queryByText("hooks registered")).toBeNull();
  });

  it("shows a check that could not be made as Not run, never as Pass, and it does not stop a start", async () => {
    const pre = { rows: [
      { name: "git", ok: true, detail: "/usr/bin/git", fix: "" },
      { name: "sandbox", ok: false, checked: false, advisory: true, detail: "Not checked: the engine self-check did not report on it.", fix: "/sandbox" },
    ], start_enabled: true };
    await open({ preflight: pre, list_campaigns: { campaigns: [] } });
    const row = (await screen.findByText("OS sandbox")).closest("li")!;
    expect(row.textContent).toContain(S.status.unknown);
    expect(row.textContent).not.toContain(S.status.pass);
    expect(row.textContent).toContain("Not checked");
    expect(screen.getByRole("button", { name: S.home.startButton }).getAttribute("aria-disabled")).not.toBe("true");
  });

  it("keeps every check, and a failing one with its fix command, behind Details; Start is disabled (AC-1.3.2)", async () => {
    await open({ preflight: rows(false), list_campaigns: { campaigns: [] } });
    const fix = await screen.findByText("bash install.sh");
    const details = fix.closest("details")!;
    expect(details.open).toBe(false);
    expect(within(details).getByText(S.home.details)).toBeTruthy();
    expect(screen.getByRole("button", { name: S.home.startButton }).getAttribute("aria-disabled")).toBe("true");
  });

  // The owner's "who wants all this text": the main path is one line. Ready, or the one thing in the way with the
  // button that fixes it; no count of checks, no list, no command.
  it("shows ONE blocker in words with the button that fixes it, outside Details, and no wall of checks", async () => {
    const wall = { rows: [
      { name: "claude", ok: true, detail: "2.1.296 (Claude Code)", fix: "" },
      { name: "vajra doctor", ok: false, detail: "FAIL: agents missing from ~/.claude/agents: abhimanyu arjuna", fix: "/vajra doctor" },
      { name: "hooks registered", ok: false, detail: "The Vajra safety hooks are not registered with Claude Code.", fix: "bash ~/.claude/skills/vajra/scripts/install.sh" },
      { name: "sandbox", ok: false, advisory: true, checked: false, detail: "Not checked", fix: "/sandbox" },
      { name: "git", ok: true, detail: "/usr/bin/git", fix: "" },
    ], start_enabled: false };
    await open({ preflight: wall, list_campaigns: { campaigns: [] } });
    const state = (await screen.findByText(S.home.blocker["vajra doctor"])).closest(".v-home__state") as HTMLElement;
    // One blocker: the first failing check, in plain words. The second failing check is not a second message.
    expect(screen.queryByText(S.home.blocker["hooks registered"])).toBeNull();
    expect(within(state).getByRole("button", { name: S.home.fixInSetup })).toBeTruthy();
    // Nothing a person would have to read or type sits outside Details.
    for (const raw of ["2.1.296 (Claude Code)", "/usr/bin/git", "bash ~/.claude/skills/vajra/scripts/install.sh", "/vajra doctor"]) {
      expect(screen.getByText(raw, { exact: false }).closest("details")).not.toBeNull();
    }
    expect(document.querySelector(".v-home__checks")!.textContent).not.toMatch(/\d+ of \d+ checks/);
    // The button opens setup, where that step's own button is.
    fireEvent.click(within(state).getByRole("button", { name: S.home.fixInSetup }));
    expect(window.location.hash).toContain("launch?setup=1");
  });

  it("says next to the disabled Start button that setup blocks it, and the button points at that reason", async () => {
    await open({ preflight: rows(false), list_campaigns: { campaigns: [] } });
    const why = await screen.findByText(S.home.startNeedsSetup);
    const start = screen.getByRole("button", { name: S.home.startButton });
    expect(start.getAttribute("aria-describedby")).toBe(why.id);
    expect(why.closest("form")).toBe(start.closest("form"));
  });

  it("says Ready and gives no such reason when the checks pass, or when a failing check does not block a start", async () => {
    await open({ preflight: rows(true), list_campaigns: { campaigns: [] } });
    await screen.findByText(S.home.ready);
    expect(screen.queryByRole("button", { name: S.home.fixInSetup })).toBeNull();
    expect(screen.queryByText(S.home.startNeedsSetup)).toBeNull();
    expect(screen.getByRole("button", { name: S.home.startButton }).getAttribute("aria-describedby")).toBeNull();
    cleanup();
    await open({ preflight: { ...rows(false), start_enabled: true }, list_campaigns: { campaigns: [] } });
    await screen.findByText(S.home.ready);
    expect(screen.queryByText(S.home.startNeedsSetup)).toBeNull();
  });

  it("a folder that is not a project: Start says so and one click adds it, then a start works", async () => {
    const added: string[] = [];
    const f = await open({
      preflight: rows(true), list_campaigns: { campaigns: [] },
      act_start_run: (a?: Record<string, unknown>) => {
        if (!added.includes(String(a?.cwd))) throw { error: "not_a_project", detail: "This folder is not a project. Add it as a project first.", action: "add_project", path: a?.cwd };
        return started;
      },
      project_add: (a?: Record<string, unknown>) => { added.push(String(a?.path)); return { outcome: "created", project: {} }; },
    });
    await screen.findByText("registered");
    fill(S.home.repo, "/r");
    fill(S.home.ask, "do it right away");
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    expect(await screen.findByText("This folder is not a project. Add it as a project first.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: S.home.addFolder }));
    expect(await screen.findByText(S.home.addedFolder)).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "project_add" && c.args?.path === "/r")).toBe(true);
    expect(screen.queryByRole("button", { name: S.home.addFolder })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "act_start_run").length).toBe(2));
  });

  it("the add-this-folder offer goes away when the folder field changes, so it never adds a folder that is no longer in the form", async () => {
    const f = await open({
      preflight: rows(true), list_campaigns: { campaigns: [] },
      act_start_run: (a?: Record<string, unknown>) => { throw { error: "not_a_project", detail: "This folder is not a project. Add it as a project first.", action: "add_project", path: a?.cwd }; },
      project_add: () => ({ outcome: "created", project: {} }),
    });
    await screen.findByText("registered");
    fill(S.home.repo, "/old");
    fill(S.home.ask, "do it right away");
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    await screen.findByRole("button", { name: S.home.addFolder });
    fill(S.home.repo, "/new");
    expect(screen.queryByRole("button", { name: S.home.addFolder })).toBeNull();
    expect(f.calls.some((c) => c.cmd === "project_add")).toBe(false);
  });

  it("an app-wide hold offers no Stop, even with a live run from another project: it shows the core's own words", async () => {
    const other = [{ stream: "run-s", session_id: "s", run_id: "20261116-1700", campaign: "deliver-20261116-1700", project: "p_other" }];
    const full = { error: "run_held", reason: "app_runs_full", detail: "2 runs are going, the most the app runs at once (2). It can start when one finishes." };
    const f = await open({
      preflight: rows(true), list_campaigns: { campaigns: [] },
      active_runs: () => ({ count: 1, runs: other }),
      act_start_run: () => { throw full; },
    });
    await screen.findByText("registered");
    fill(S.home.repo, "/r");
    fill(S.home.ask, "do it right away");
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(full.detail);
    expect(alert.textContent).not.toContain("20261116-1700");
    expect(within(alert).queryByRole("button", { name: /^Stop run/ })).toBeNull();
    expect(f.calls.some((c) => c.cmd === "stop_run")).toBe(false);
  });

  // ADR-15 D5a (owner, 1 Dec 2026): a project runs many runs at once. The owner's G2 block was a live run holding the
  // project; now every live run is listed with its own Stop, and Start is never blocked by them.
  it("lists every live run of the project with its own Stop, starts another beside them, and stopping one keeps the rest", async () => {
    const ids = ["20261201-0900", "20261201-0901", "20261201-0902"];
    let live = ids.map((id) => ({ stream: `run-${id}`, session_id: id, run_id: id, campaign: `deliver-${id}` }));
    const f = await open({
      preflight: rows(true), list_campaigns: { campaigns: [] },
      active_runs: () => ({ count: live.length, runs: live }),
      act_start_run: started,
      stop_run: (a?: Record<string, unknown>) => { live = live.filter((r) => r.run_id !== a?.runId); return { run_id: a?.runId, stopped: 1 }; },
    });
    await screen.findByText("registered");
    const list = await screen.findByRole("list", { name: S.home.liveRuns });
    for (const id of ids) {
      expect(within(list).getByText(S.home.liveRun(id))).toBeTruthy();
      expect(within(list).getByText(`deliver-${id}`)).toBeTruthy();
      // Each Stop's name starts with the visible word and names its run, so three Stops are told apart (WCAG 2.5.3).
      expect(within(list).getByRole("button", { name: S.home.stopNamed(id) }).textContent).toBe(S.home.stop);
    }
    // The removed one-at-a-time note is gone.
    expect(list.textContent).not.toMatch(/one at a time/);
    expect(screen.queryByText(S.home.campaignsEmpty)).toBeNull();
    // Start is not blocked by the live runs.
    fill(S.home.repo, "/r");
    fill(S.home.ask, "do it right away");
    const start = screen.getByRole("button", { name: S.home.startButton });
    expect((start as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(start);
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(true));
    expect(screen.queryByRole("alert")).toBeNull();
  });
  it("stopping one live run of the project stops exactly that run and keeps the others listed", async () => {
    const ids = ["20261201-0900", "20261201-0901", "20261201-0902"];
    let live = ids.map((id) => ({ stream: `run-${id}`, session_id: id, run_id: id, campaign: `deliver-${id}` }));
    const f = await open({
      preflight: rows(true), list_campaigns: { campaigns: [] },
      active_runs: () => ({ count: live.length, runs: live }),
      stop_run: (a?: Record<string, unknown>) => { live = live.filter((r) => r.run_id !== a?.runId); return { run_id: a?.runId, stopped: 1 }; },
    });
    await screen.findByText("registered");
    fireEvent.click(await screen.findByRole("button", { name: S.home.stopNamed(ids[1]) }));
    await waitFor(() => expect(screen.queryByText(S.home.liveRun(ids[1]))).toBeNull());
    expect(f.calls.filter((c) => c.cmd === "stop_run").map((c) => c.args?.runId)).toEqual([ids[1]]);
    expect(screen.getByText(S.home.liveRun(ids[0]))).toBeTruthy();
    expect(screen.getByText(S.home.liveRun(ids[2]))).toBeTruthy();
  });

  it("a live run with an empty run id is not offered a Stop that could not name it", async () => {
    await open({
      preflight: rows(true), list_campaigns: { campaigns: [] },
      active_runs: { count: 1, runs: [{ stream: "run-s", session_id: "s", run_id: "", campaign: "c" }] },
    });
    await screen.findByText("registered");
    expect(screen.queryByRole("button", { name: /^Stop run/ })).toBeNull();
  });

  it("a failed Stop says so and keeps the run listed", async () => {
    await open({
      preflight: rows(true), list_campaigns: { campaigns: [] },
      active_runs: { count: 1, runs: [{ stream: "run-s", session_id: "s", run_id: "20261116-1840", campaign: "c" }] },
      stop_run: () => { throw { error: "not_found", detail: "that run is not running in this app" }; },
    });
    await screen.findByText("registered");
    fireEvent.click(await screen.findByRole("button", { name: S.home.stopNamed("20261116-1840") }));
    expect(await screen.findByText(new RegExp(S.home.stopFailed))).toBeTruthy();
    expect(screen.getByText(S.home.liveRun("20261116-1840"))).toBeTruthy();
  });

  it("does not start with an empty ask: names the field, calls nothing (AC-1.1.2)", async () => {
    const f = await open({ preflight: rows(true), list_campaigns: { campaigns: [] } });
    await screen.findByText("registered");
    fill(S.home.repo, "/r");
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    // Said on the ask box and again beside Start (F-G2-3), where the person's eyes are.
    expect((await screen.findAllByText(S.home.errAsk)).length).toBe(2);
    expect(screen.getByRole("button", { name: S.home.startButton }).getAttribute("aria-describedby")).toBe("v-launch-why");
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false);
  });

  // PR 286 ("Yes" started a run that failed at once) stays true, without asking for more words: a 3-character ask
  // never reaches the engine. It goes to the Director-General, who drafts the run for the person to start.
  it("a 3-character ask is never started as a run: it goes to the Director-General, with no minimum shown", async () => {
    const f = await open({ preflight: rows(true), list_campaigns: { campaigns: [] }, folder_is_git: { git: true },
      project_add: { outcome: "created", project: { schema: "vajra.project/1", id: "p_01JC5X8Z3A9K2M4N6P7Q8R9S0T", name: "r", root: "/r", created: null, archived: null, rev: 1 } },
      ask_lead: { ask_id: "ask-1", stream: "orchestrator-p-g1", generation: 1 } });
    await screen.findByText(S.home.ready);
    fill(S.home.repo, "/r");
    fill(S.home.ask, "Yes");
    expect(screen.getByText(S.home.shortAskHint)).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.home.startButton })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: S.home.askDirector }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "ask_lead")).toBe(true));
    expect(f.calls.find((c) => c.cmd === "ask_lead")?.args).toEqual({ projectId: "p_01JC5X8Z3A9K2M4N6P7Q8R9S0T", text: "Yes" });
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false);
    await waitFor(() => expect(window.location.hash).toContain("/orch"));
    expect(document.body.textContent).not.toMatch(/at least 10|characters/);
  });

  it("a short ask works while a Start check fails, and is refused for a folder that is not a git repository", async () => {
    const f = await open({ preflight: rows(false), list_campaigns: { campaigns: [] }, folder_is_git: { git: false } });
    await screen.findByText(S.home.startNeedsSetup);
    fill(S.home.repo, "/Users/me/empty");
    fill(S.home.ask, "fix it");
    // Asking needs no Start check: the button is on even though a run could not start.
    const ask = screen.getByRole("button", { name: S.home.askDirector });
    expect(ask.getAttribute("aria-disabled")).not.toBe("true");
    fireEvent.click(ask);
    expect((await screen.findAllByRole("alert")).some((a) => a.textContent === S.folder.notGit)).toBe(true);
    expect(f.calls.some((c) => c.cmd === "project_add" || c.cmd === "ask_lead" || c.cmd === "act_start_run")).toBe(false);
  });

  it("a run whose workflow ended in error is listed in Runs with the workflow's message", async () => {
    const msg = "an ask of 10+ characters is required, e.g. /vajra add a --json flag to the export command";
    await open({ preflight: rows(true), list_campaigns: { campaigns: [] },
      active_runs: { count: 0, runs: [] },
      run_failures: { runs: [{ run_id: "20261116-1840", campaign: "deliver-20261116-1840", message: msg, project: null }] } });
    expect(await screen.findByText(S.home.failedRun("20261116-1840"))).toBeTruthy();
    expect(screen.getByText(msg)).toBeTruthy();
  });

  it("shows a Codex profile verification failure after the run leaves the live list", async () => {
    const message = "Vajra ended this Codex Lead (profile_not_applied): no sessions folder in the Codex home";
    await open({ preflight: rows(true), list_campaigns: { campaigns: [] }, active_runs: { count: 0, runs: [] },
      run_failures: { runs: [{ run_id: "20261205-1842", campaign: "deliver-20261205-1842", message, project: null }] } });
    expect(await screen.findByText(message)).toBeTruthy();
    expect(screen.queryByText(S.home.campaignsEmpty)).toBeNull();
  });

  it("starts a run with the entered values and opens the Run view", async () => {
    const f = await open({ preflight: rows(true), list_campaigns: { campaigns: [] }, act_start_run: started });
    await screen.findByText("registered");
    fill(S.home.repo, " /r ");
    fill(S.home.ask, "fix the bug");
    fill(S.home.base, "main");
    fireEvent.click(screen.getByLabelText("2"));
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    await waitFor(() => expect(window.location.hash).toContain("#/review?"));
    const call = f.calls.find((c) => c.cmd === "act_start_run")!;
    expect(call.args).toMatchObject({ ask: "fix the bug", maxRounds: 2, base: "main", maxInFlight: 4, campaign: null, cwd: "/r" });
    const env = (call.args as { envelope: { action_id: string; project_id: string; expect_generation: number | null } }).envelope;
    expect(env.action_id).toMatch(/^act-[0-9a-f-]{36}$/);
    expect(env).toMatchObject({ project_id: UNSORTED_ID, expect_generation: null }); // /r is no registered project: the core's bucket, never a made-up id
    expect(window.location.hash).toContain("slug=deliver-20261106-1500");
    expect(window.location.hash).toContain("id=20261106-1500");
  });

  it("starts once from Cmd+Return, however often it is pressed while the start is in flight", async () => {
    const f = await open({ preflight: rows(true), list_campaigns: { campaigns: [] }, act_start_run: () => new Promise(() => {}) });
    await screen.findByText("registered");
    fill(S.home.repo, "/r"); fill(S.home.ask, "a long enough ask");
    const ask = screen.getByLabelText(S.home.ask);
    fireEvent.keyDown(ask, { key: "Enter", metaKey: true });
    fireEvent.keyDown(ask, { key: "Enter", metaKey: true });
    fireEvent.keyDown(ask, { key: "Enter", metaKey: true, repeat: true });
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(true));
    expect(f.calls.filter((c) => c.cmd === "act_start_run")).toHaveLength(1);
  });

  it("shows the core's refusal and stays on Home", async () => {
    await open({ preflight: rows(true), list_campaigns: { campaigns: [] }, act_start_run: { receipt: receipt("rejected", { reason: "invalid_args", detail: "base: is not a branch or commit in this repository" }), error: { error: "invalid_args", detail: "base: is not a branch or commit in this repository" } } });
    await screen.findByText("registered");
    fill(S.home.repo, "/r"); fill(S.home.ask, "a long enough ask");
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    expect((await screen.findByRole("alert")).textContent).toContain("is not a branch or commit");
    expect(window.location.hash).toBe("");
  });

  it("shows a receipt's own refusal when the core sent no error, and a new click gets a new action id", async () => {
    const f = await open({ preflight: rows(true), list_campaigns: { campaigns: [] }, act_start_run: { receipt: receipt("rejected", { reason: "too_many_actions", detail: "too many recent actions; try again later" }) } });
    await screen.findByText("registered");
    fill(S.home.repo, "/r"); fill(S.home.ask, "a long enough ask");
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    expect((await screen.findByRole("alert")).textContent).toContain("too many recent actions");
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "act_start_run")).toHaveLength(2));
    const ids = f.calls.filter((c) => c.cmd === "act_start_run").map((c) => (c.args as { envelope: { action_id: string } }).envelope.action_id);
    expect(ids[0]).not.toBe(ids[1]);
    expect(window.location.hash).toBe("");
  });

  const SID = "0f8fad5b-d9cb-469f-a165-70867728950e";
  const target = { session_id: SID, run_id: "20261106-1000", cwd: "/work/repo" };

  it("resumes the recorded session in its directory, with no repo field needed (claude --resume)", async () => {
    const f = await open({
      preflight: rows(true),
      list_campaigns: { campaigns: [camp(), { slug: "bad", error: "unreadable" }] },
      resume_targets: { targets: { c1: target } },
      resume_run: handle,
    });
    expect(await screen.findByText("2 of 5 passing")).toBeTruthy();
    expect(screen.getByText("unreadable")).toBeTruthy();
    fireEvent.click(await screen.findByRole("button", { name: S.home.resume }));
    await waitFor(() => expect(window.location.hash).toContain("#/review?"));
    expect(f.calls.find((c) => c.cmd === "resume_run")!.args).toEqual({ sessionId: SID, campaign: "c1", cwd: "/work/repo" });
    expect(f.calls.some((c) => c.cmd === "act_start_run")).toBe(false); // never a fresh session
  });

  it("resumes on the provider that ran the campaign, never silently on another", async () => {
    const f = await open({
      preflight: rows(true),
      list_campaigns: { campaigns: [camp()] },
      resume_targets: { targets: { c1: { ...target, provider: "codex" } } },
      resume_run: handle,
    });
    fireEvent.click(await screen.findByRole("button", { name: S.home.resume }));
    await waitFor(() => expect(window.location.hash).toContain("#/review?"));
    expect(f.calls.find((c) => c.cmd === "resume_run")!.args).toEqual({ sessionId: SID, campaign: "c1", cwd: "/work/repo", provider: "codex" });
  });

  it("offers no Resume for a campaign this app did not start, and says why", async () => {
    await open({ preflight: rows(true), list_campaigns: { campaigns: [camp()] }, resume_targets: { targets: {} } });
    expect(await screen.findByText(S.home.resumeElsewhere)).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.home.resume })).toBeNull();
  });

  it("offers no Resume when the targets cannot be read", async () => {
    await open({ preflight: rows(true), list_campaigns: { campaigns: [camp()] }, resume_targets: () => { throw { error: "unknown_command" }; } });
    expect(await screen.findByText(S.home.resumeElsewhere)).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.home.resume })).toBeNull();
  });

  it("shows the core's refusal when resume fails and stays on Home", async () => {
    await open({
      preflight: rows(true), list_campaigns: { campaigns: [camp()] }, resume_targets: { targets: { c1: target } },
      resume_run: () => { throw { error: "run_active", detail: "finish or stop the active run first" }; },
    });
    fireEvent.click(await screen.findByRole("button", { name: S.home.resume }));
    expect((await screen.findByRole("alert")).textContent).toContain("finish or stop the active run");
    expect(window.location.hash).toBe("");
  });

  it("refreshes the campaign list when the core says something changed", async () => {
    let list = [camp()];
    const f = await open({ preflight: rows(true), list_campaigns: () => ({ campaigns: list }) });
    await screen.findByText(/c1/);
    list = [camp(), camp({ slug: "c2", goal: "other" })];
    act(() => f.emit("changed", ["c2"]));
    expect(await screen.findByText(/c2/)).toBeTruthy();
  });

  it("says once that the core did not answer, and why Start is off, instead of one message per failed read", async () => {
    const down = () => new Error("no answer");
    const f = fakeIpc({ preflight: down, preferences_read: down, list_campaigns: { campaigns: [] }, resume_targets: { targets: {} } });
    setTransport(f.transport);
    render(<PreferencesProvider projectId={null}><Home /></PreferencesProvider>);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(S.home.coreDown);
    expect(alert.textContent).toContain(S.states.noAnswer);
    await waitFor(() => expect(f.calls.map((c) => c.cmd)).toContain("preferences_read"));
    await act(async () => { await new Promise((r) => setTimeout(r, 20)); });
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(screen.queryByText(S.preferences.readFailed)).toBeNull();
    const why = screen.getByText(S.home.startNeedsAnswer);
    expect(screen.getByRole("button", { name: S.home.startButton }).getAttribute("aria-describedby")).toBe(why.id);
  });

  it("says a down core once when the runs fail too, and its one retry rereads the checks and the runs", async () => {
    const down = () => new Error("no answer");
    const f = fakeIpc({ preflight: down, preferences_read: down, list_campaigns: down, resume_targets: down });
    setTransport(f.transport);
    render(<PreferencesProvider projectId={null}><Home /></PreferencesProvider>);
    expect(await screen.findByText(S.home.campaignsWait)).toBeTruthy();
    await act(async () => { await new Promise((r) => setTimeout(r, 20)); });
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(screen.queryByText(S.home.campaignsFailed)).toBeNull();
    const count = (cmd: string) => f.calls.filter((c) => c.cmd === cmd).length;
    const before = { pre: count("preflight"), camps: count("list_campaigns") };
    expect(screen.getAllByRole("button", { name: S.states.retry })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: S.states.retry }));
    await waitFor(() => expect(count("preflight")).toBeGreaterThan(before.pre));
    await waitFor(() => expect(count("list_campaigns")).toBeGreaterThan(before.camps));
  });

  it("still says the preferences could not be read when the core does answer", async () => {
    const f = fakeIpc({ preflight: rows(true), preferences_read: () => { throw { error: "io_error", detail: "no" }; }, list_campaigns: { campaigns: [] }, resume_targets: { targets: {} } });
    setTransport(f.transport);
    render(<PreferencesProvider projectId={null}><Home /></PreferencesProvider>);
    expect(await screen.findByText(S.preferences.readFailed)).toBeTruthy();
    cleanup();
    // The checks failed with the core's own answer: that is a second, different problem, so both are said.
    const g = fakeIpc({ preflight: () => { throw { error: "io_error", detail: "no" }; }, preferences_read: () => { throw { error: "io_error", detail: "no" }; }, list_campaigns: { campaigns: [] }, resume_targets: { targets: {} } });
    setTransport(g.transport);
    render(<PreferencesProvider projectId={null}><Home /></PreferencesProvider>);
    expect(await screen.findByText(S.preferences.readFailed)).toBeTruthy();
    expect(await screen.findByText(S.home.preflightFailed)).toBeTruthy();
  });

  it("shows a message, not a blank, when the checks cannot run", async () => {
    await open({ preflight: () => { throw { error: "io_error", detail: "no" }; }, list_campaigns: { campaigns: [] } });
    expect((await screen.findByRole("alert")).textContent).toContain(S.home.preflightFailed);
  });
});

describe("Home inside a project (FG-03)", () => {
  const project = { schema: "vajra.project/1", id: "p_1", name: "api", root: "/src/api", created: null, archived: null, rev: 0 };
  const inProject = (replies: Record<string, unknown>) => {
    const f = fakeIpc({ preflight: rows(true), list_campaigns: { campaigns: [camp({ slug: "a1", goal: "api work" }), camp({ slug: "w1", goal: "web work" })] }, ...replies });
    setTransport(f.transport);
    render(<CurrentProject.Provider value={{ project, campaigns: [], focus: null, runId: null }}><Home /></CurrentProject.Provider>);
    return f;
  };
  const list = () => screen.getByRole("region", { name: S.home.campaigns });

  it("lists only this project's live runs, never another project's", async () => {
    inProject({ active_runs: () => ({ count: 3, runs: [
      { stream: "a", session_id: "s1", run_id: "20261116-1000", campaign: "", project: "p_1" },
      { stream: "b", session_id: "s2", run_id: "20261116-1100", campaign: "", project: "p_other" },
      { stream: "c", session_id: "s3", run_id: "20261116-1200", campaign: "", project: null },
    ] }) });
    expect(await screen.findByText(S.home.liveRun("20261116-1000"))).toBeTruthy();
    expect(screen.queryByText(S.home.liveRun("20261116-1100"))).toBeNull();
    expect(screen.queryByText(S.home.liveRun("20261116-1200"))).toBeNull();
  });

  it("Given the folders are still loading, Then the project's list shows loading, not 'no campaigns'", async () => {
    inProject({ resume_targets: () => new Promise(() => {}) });
    await waitFor(() => expect(list().querySelector("[aria-busy=true], [role=status]")).toBeTruthy());
    expect(screen.queryByText(S.home.campaignsEmpty)).toBeNull();
  });

  it("Given the folders cannot be read, Then it says so next to the list and can try again, instead of an empty project", async () => {
    let n = 0;
    const f = inProject({ resume_targets: () => (++n === 1 ? Promise.reject({ error: "io", detail: "runs.jsonl unreadable" }) : { targets: { a1: { session_id: "s", run_id: "r", cwd: "/src/api/" } } }) });
    expect(await screen.findByText(S.home.targetsFailed)).toBeTruthy();
    expect(screen.queryByText(S.home.campaignsEmpty)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: S.states.retry }));
    expect(await screen.findByText("api work")).toBeTruthy();
    expect(screen.queryByText("web work")).toBeNull();
    expect(f.calls.filter((c) => c.cmd === "resume_targets").length).toBe(2);
  });
});

