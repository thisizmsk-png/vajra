import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import type { ReactElement } from "react";
import { Crew } from "../src/screens/crew/Crew";
import { CurrentProject } from "../src/projects/current";
import { projectId } from "../src/projects/adapter";
import { ProjectsProvider } from "../src/projects/store";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";
import { Live, liveRun } from "./liveRun";

afterEach(() => {
  cleanup();
  setTransport();
  window.location.hash = "";
  vi.useRealTimers();
});

const node = (id: string, kind: string, title: string, status: string, children: unknown[] = [], extra: object = {}) =>
  ({ id, kind, title, engine_id: null, status, overlays: [], children, ...extra });

const tree = (backend = "in_progress") =>
  node("lead", "lead", "Lead", "in_progress", [
    node("run", "run", "Run 20261106-1000", "in_progress", [
      node("t1", "task", "Backend", backend, [], { engine_id: "bhima" }),
      node("t2", "task", "Frontend", "pending"),
      node("t3", "worker", "Verifier", "unknown"),
    ]),
  ]);

const open = (replies: Record<string, unknown>) => {
  const f = fakeIpc({ active_runs: { count: 0, runs: [] }, ...replies });
  setTransport(f.transport);
  return f;
};

describe("Crew tree (S2a, US-2.1)", () => {
  it("shows role names with a status dot AND a text status for each node", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    open({ crew: tree() });
    render(<Crew />);
    const t = await screen.findByRole("tree", { name: S.crew.treeLabel });
    const rows = within(t).getAllByRole("treeitem");
    expect(rows.map((r) => r.textContent)).toEqual(
      expect.arrayContaining([expect.stringContaining("Backend"), expect.stringContaining("Frontend")]),
    );
    expect(within(t).getAllByText(S.status.pending).length).toBeGreaterThan(0);
  });

  it("reads a worker with no signal as 'Unknown (no signal)', never idle or done (AC-2.1.5)", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    open({ crew: tree() });
    render(<Crew />);
    const row = (await screen.findByText("Verifier")).closest("[role=treeitem]") as HTMLElement;
    expect(row.textContent).toContain(S.crew.unknownSignal);
    expect(row.textContent).not.toMatch(/idle|done/i);
  });

  it("asks for the run named in the route", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    const f = open({ crew: tree() });
    render(<Crew />);
    await screen.findByRole("tree");
    expect(f.calls.find((c) => c.cmd === "crew")?.args).toEqual({ slug: "camp", runId: "r1" });
  });

  it("without a route run, shows the first active run", async () => {
    const f = open({
      active_runs: { count: 1, runs: [{ stream: "run-s", session_id: "s", run_id: "r9", campaign: "other" }] },
      crew: tree(),
    });
    render(<Crew />);
    await screen.findByRole("tree");
    expect(f.calls.find((c) => c.cmd === "crew")?.args).toEqual({ slug: "other", runId: "r9" });
  });

  // V08: the fallback never reaches into another project, asks when this project has several, and names what it steers.
  const here = { project: { schema: "vajra.project/1", id: "p_here", name: "Harbor", root: "/src/h", created: null, archived: null, rev: 0 }, campaigns: [], focus: null, runId: null };
  const inHere = (ui: ReactElement) => render(<ProjectsProvider><CurrentProject.Provider value={here}>{ui}</CurrentProject.Provider></ProjectsProvider>);
  const run = (id: string, campaign: string, project: string | null) => ({ stream: `s-${id}`, session_id: "s", run_id: id, campaign, project });

  it("without a route run, picks only from this project, never another project's first run", async () => {
    const f = open({ active_runs: { count: 2, runs: [run("r-other", "elsewhere", "p_other"), run("r-mine", "mine", "p_here")] }, crew: tree() });
    inHere(<Crew />);
    await screen.findByRole("tree");
    expect(f.calls.find((c) => c.cmd === "crew")?.args).toEqual({ slug: "mine", runId: "r-mine" });
  });

  // Review of 318: the core's pin on a run is a store id or a stand-in; the UI's id for an unregistered folder is neither.
  // The UI's own campaign-to-project mapping decides, so a live run in this very project still opens.
  it("opens this project's run in an unregistered folder, whatever pin the core put on it", async () => {
    const mine = { ...here.project, id: projectId("/src/h") };
    const f = open({
      list_campaigns: { campaigns: [{ slug: "mine", goal: "g", status: "active" }] },
      resume_targets: { targets: { mine: { session_id: "s", run_id: "r-mine", cwd: "/src/h" } } },
      active_runs: { count: 1, runs: [run("r-mine", "mine", "k_standin")] }, crew: tree(),
    });
    render(<ProjectsProvider><CurrentProject.Provider value={{ ...here, project: mine }}><Crew /></CurrentProject.Provider></ProjectsProvider>);
    await screen.findByRole("tree");
    expect(f.calls.find((c) => c.cmd === "crew")?.args).toEqual({ slug: "mine", runId: "r-mine" });
  });

  it("with runs only in other projects, says no run is active and asks for no crew", async () => {
    const f = open({ active_runs: { count: 1, runs: [run("r-other", "elsewhere", "p_other")] } });
    inHere(<Crew />);
    expect(await screen.findByText(S.crew.noRun)).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "crew")).toBe(false);
  });

  it("with several runs in this project, asks which, and opens the one chosen", async () => {
    const f = open({ active_runs: { count: 2, runs: [run("r1", "first", "p_here"), run("r2", "second", "p_here")] }, crew: tree() });
    inHere(<Crew />);
    const list = await screen.findByRole("list", { name: S.crew.chooseRun });
    expect(f.calls.some((c) => c.cmd === "crew")).toBe(false);
    fireEvent.click(within(list).getByRole("button", { name: /second/ }));
    await waitFor(() => expect(window.location.hash).toContain("id=r2"));
  });

  it("names the project and the run beside the message box", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    open({ crew: tree() });
    inHere(<Crew />);
    await screen.findByRole("tree");
    fireEvent.click(screen.getByRole("treeitem", { name: new RegExp(S.views.orch) }));
    const scope = await screen.findByText(S.dg.steering("Harbor", "Run 20261106-1000"));
    const box = document.getElementById("lead-ask")!;
    expect(box.getAttribute("aria-describedby")).toContain(scope.id);
  });

  it("with no run at all, says so and does not ask for a crew", async () => {
    const f = open({});
    render(<Crew />);
    expect(await screen.findByText(S.crew.noRun)).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "crew")).toBe(false);
  });

  it("shows an alert when the crew cannot be read", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    open({ crew: new Error("boom") });
    render(<Crew />);
    expect((await screen.findByRole("alert")).textContent).toContain(S.crew.failed);
  });

  it("updates a node's status when a changed event arrives", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    let status = "in_progress";
    const f = open({ crew: () => tree(status) });
    render(<Crew />);
    const row = async () => ((await screen.findByText("Backend")).closest("[role=treeitem]") as HTMLElement).textContent;
    expect(await row()).toContain(S.status.in_progress);
    status = "done";
    act(() => f.emit("changed", {}));
    await waitFor(async () => expect(await row()).toContain(S.status.done));
  });

  it("re-reads on its own every 2 s, because a tasks.json edit raises no event (AC-2.1.2)", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    window.location.hash = "#/crew?slug=camp&id=r1";
    let status = "in_progress";
    // Only a live run is re-read on a timer.
    open({ ...liveRun(), crew: () => tree(status) });
    render(<Live><Crew /></Live>);
    await screen.findByText("Backend");
    status = "blocked";
    await act(async () => { await vi.advanceTimersByTimeAsync(2100); });
    const row = (await screen.findByText("Backend")).closest("[role=treeitem]") as HTMLElement;
    expect(row.textContent).toContain(S.status.blocked);
  });

  it("keeps the tree open and the selection when it refreshes", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    const f = open({ crew: tree() });
    render(<Crew />);
    const t = await screen.findByRole("tree");
    const backend = within(t).getByText("Backend").closest("[role=treeitem]") as HTMLElement;
    fireEvent.click(backend);
    act(() => f.emit("changed", {}));
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "crew").length).toBeGreaterThan(1));
    const again = within(await screen.findByRole("tree")).getByText("Backend").closest("[role=treeitem]") as HTMLElement;
    expect(again.getAttribute("aria-selected")).toBe("true");
  });

  it("shows no engine id for a task, a run or a check: only a worker's own pane has that field (AC-2.1.3)", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    open({ crew: tree() });
    render(<Crew />);
    const backend = (await screen.findByText("Backend")).closest("[role=treeitem]") as HTMLElement;
    fireEvent.click(backend);
    const pane = await screen.findByRole("region", { name: "Backend" });
    expect(within(pane).queryByText(S.crew.engineId)).toBeNull();
    expect(screen.queryByText("bhima")).toBeNull();
  });

  it("never shows a bare Status and Kind box: a task with no worker says it is waiting, in words", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    open({ crew: tree() });
    render(<Crew />);
    fireEvent.click(within(await screen.findByRole("tree")).getByText("Frontend").closest("[role=treeitem]") as HTMLElement);
    const pane = await screen.findByRole("region", { name: "Frontend" });
    expect(pane.textContent).toContain(S.crew.waiting);
    expect(screen.queryByText(S.crew.kind)).toBeNull();
    expect(screen.queryByRole("region", { name: S.crew.details })).toBeNull();
  });

  it("names an overlay on the node, such as a stop or a pending message", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    const t = tree();
    (t.children[0] as { children: { overlays: string[] }[] }).children[0].overlays = ["stopped by the human"];
    open({ crew: t });
    render(<Crew />);
    const row = (await screen.findByText("Backend")).closest("[role=treeitem]") as HTMLElement;
    expect(row.textContent).toContain(S.crew.overlay["stopped by the human"]);
  });

  it("shows both overlays the core emits for a stopped worker with a queued message, in the core's own strings", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    const t = tree();
    // The exact strings crew/tree.rs puts in `overlays` (see the core test the_crew_tree_shows_message_pending_...).
    (t.children[0] as { children: { overlays: string[] }[] }).children[0].overlays = ["stopped by the human", "message pending"];
    open({ crew: t });
    render(<Crew />);
    const row = (await screen.findByText("Backend")).closest("[role=treeitem]") as HTMLElement;
    expect(row.textContent).toContain(S.crew.overlay["stopped by the human"]);
    expect(row.textContent).toContain(S.crew.overlay["message pending"]);
  });

  it("follows the hash to another run without remounting, dropping the old run's tree and selection", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    const f = open({
      crew: (a?: Record<string, unknown>) =>
        a?.runId === "r1"
          ? node("lead", "lead", "Lead", "in_progress", [node("run", "run", "Run one", "in_progress", [node("t1", "task", "Backend", "in_progress")])])
          : node("lead2", "lead", "Lead", "in_progress", [node("run2", "run", "Run two", "in_progress", [node("u1", "task", "Reviewer", "pending")])]),
    });
    render(<Crew />);
    fireEvent.click((await screen.findByText("Backend")).closest("[role=treeitem]") as HTMLElement);
    expect(await screen.findByRole("region", { name: "Backend" })).toBeTruthy();
    // Same mounted component; only the hash moves.
    act(() => { window.location.hash = "#/crew?slug=camp2&id=r2"; });
    await screen.findByText("Reviewer");
    expect(screen.queryByText("Backend")).toBeNull();
    expect(f.calls.filter((c) => c.cmd === "crew").map((c) => c.args)).toEqual(
      expect.arrayContaining([{ slug: "camp", runId: "r1" }, { slug: "camp2", runId: "r2" }]),
    );
    // And back again.
    act(() => { window.location.hash = "#/crew?slug=camp&id=r1"; });
    await screen.findByText("Backend");
    expect(screen.queryByText("Reviewer")).toBeNull();
  });

  it("ignores a slow answer for the run the route has already left", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1";
    let release: (v: unknown) => void = () => {};
    const slow = new Promise((r) => { release = r; });
    open({
      crew: (a?: Record<string, unknown>) =>
        a?.runId === "r1" ? slow : node("lead2", "lead", "Lead", "in_progress", [node("u1", "task", "Reviewer", "pending")]),
    });
    render(<Crew />);
    act(() => { window.location.hash = "#/crew?slug=camp2&id=r2"; });
    await screen.findByText("Reviewer");
    await act(async () => { release(node("lead", "lead", "Lead", "in_progress", [node("t1", "task", "Backend", "in_progress")])); await Promise.resolve(); });
    expect(screen.queryByText("Backend")).toBeNull();
    expect(screen.getByText("Reviewer")).toBeTruthy();
  });
});

// ADR-15 D5a (owner, 1 Dec 2026): a project runs many runs at once; Workers says which run it shows and moves between them.
describe("Crew with several live runs in one project", () => {
  const cur = { project: { schema: "vajra.project/1", id: "p_1", name: "api", root: "/src/api", created: null, archived: null, rev: 0 }, campaigns: [{ slug: "c1" }, { slug: "c2" }, { slug: "c3" }], focus: "c1", runId: "20261201-0900" };
  const replies = {
    crew: tree(),
    list_campaigns: { campaigns: [] },
    resume_targets: { targets: {
      c1: { session_id: "s1", cwd: "/src/api", run_id: "20261201-0900" },
      c2: { session_id: "s2", cwd: "/src/api", run_id: "20261201-0901" },
      c3: { session_id: "s3", cwd: "/src/api", run_id: "20261201-0902" },
    } },
    // c3 has finished: only the live runs are offered.
    active_runs: { count: 2, runs: [{ run_id: "20261201-0900", campaign: "c1" }, { run_id: "20261201-0901", campaign: "c2" }] },
  };
  it("names the live runs in a picker and opens the one chosen", async () => {
    window.location.hash = "#/crew?slug=c1&id=20261201-0900";
    const f = open(replies);
    render(<ProjectsProvider><CurrentProject.Provider value={cur}><Crew /></CurrentProject.Provider></ProjectsProvider>);
    const pick = (await screen.findByRole("combobox", { name: S.crew.runPick })) as HTMLSelectElement;
    expect(within(pick).getAllByRole("option").map((o) => o.textContent)).toEqual([S.crew.runOption("20261201-0900"), S.crew.runOption("20261201-0901")]);
    expect(pick.value).toBe("c1");
    fireEvent.change(pick, { target: { value: "c2" } });
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "crew" && c.args?.slug === "c2" && c.args?.runId === "20261201-0901")).toBe(true));
  });
  it("with one live run shows its id, no picker", async () => {
    window.location.hash = "#/crew?slug=c1&id=20261201-0900";
    open({ ...replies, active_runs: { count: 1, runs: [{ run_id: "20261201-0900", campaign: "c1" }] } });
    render(<ProjectsProvider><CurrentProject.Provider value={cur}><Crew /></CurrentProject.Provider></ProjectsProvider>);
    await screen.findByRole("tree");
    expect(screen.getByText("20261201-0900")).toBeTruthy();
    expect(screen.queryByRole("combobox", { name: S.crew.runPick })).toBeNull();
  });
});

describe("Crew focus from the Run view's task graph (AC-4.2.3)", () => {
  const withWorkers = () =>
    node("lead", "lead", "Lead", "in_progress", [
      node("run", "run", "Run r1", "in_progress", [
        node("task:t1", "task", "Backend · t1", "in_progress", [
          node("agent:a1", "round", "round 1", "done", [], { engine_id: "bhima" }),
          node("agent:a2", "round", "round 2", "in_progress", [], { engine_id: "bhima" }),
        ]),
        node("task:t2", "task", "Frontend · t2", "pending"),
      ]),
    ]);

  it("opens the task's latest worker, with its stream and controls, not the task group", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1&focus=task%3At1";
    open({ crew: withWorkers(), task: { task: {}, stale: false, evidence: null }, stream_window: { lines: [], head_seq: 0, first_seq: 1, at_start: true, at_end: true, gap: false } });
    render(<Crew />);
    const t = await screen.findByRole("tree");
    await waitFor(() => expect((within(t).getByText("round 2").closest("[role=treeitem]") as HTMLElement).getAttribute("aria-selected")).toBe("true"));
    expect(await screen.findByRole("tablist", { name: S.crew.tabsLabel })).toBeTruthy();
    expect((within(t).getByText("round 1").closest("[role=treeitem]") as HTMLElement).getAttribute("aria-selected")).not.toBe("true");
  });

  it("selects the task group itself when it has no worker yet", async () => {
    window.location.hash = "#/crew?slug=camp&id=r1&focus=task%3At2";
    open({ crew: withWorkers() });
    render(<Crew />);
    const row = (await screen.findByText("Frontend · t2")).closest("[role=treeitem]") as HTMLElement;
    await waitFor(() => expect(row.getAttribute("aria-selected")).toBe("true"));
    expect(screen.queryByRole("tablist", { name: S.crew.tabsLabel })).toBeNull();
  });
});
