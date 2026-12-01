// P-01, P-03, P-04 (whole-app review): the human's own controls over a run. Take over is the only way keys reach a
// run's terminal and needs the human's click first; Stop run and Stop worker ask in a dialog that names what stops; a
// question on the Board takes a reply. Every action is a click in the main window; nothing here runs on its own.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { setTransport } from "../src/ipc";
import { Crew } from "../src/screens/crew/Crew";
import { Board } from "../src/screens/board/Board";
import { keyBytes } from "../src/screens/crew/runKeys";
import { roundOfTitle } from "../src/screens/crew/WorkerPane";
import { CurrentProject } from "../src/projects/current";
import type { Current } from "../src/projects/current";
import { ProjectsProvider } from "../src/projects/store";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";
import { Live, liveRun } from "./liveRun";

beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) { this.removeAttribute("open"); };
});
afterEach(() => { cleanup(); setTransport(); window.location.hash = ""; });

const node = (id: string, kind: string, title: string, status: string, children: unknown[] = [], extra: object = {}) =>
  ({ id, kind, title, engine_id: "bhima", role: "Backend", status, overlays: [], children, ...extra });
const tree = (overlays: string[] = []) => node("lead", "lead", "Lead", "in_progress", [
  node("run:r1", "run", "Run r1", "in_progress", [
    node("task:t2", "task", "Backend · t2", "in_progress", [node("agent:a1", "round", "round 2", "in_progress", [], { overlays })]),
  ]),
]);
const PROMPT = [" Do you want to proceed?", " ❯ 1. Yes", "   2. No"];
const win = (texts: string[]) => ({ lines: texts.map((text, i) => ({ seq: i + 1, text })), head_seq: texts.length, first_seq: 1, at_start: true, at_end: true, gap: false });
const waiting = { id: "prompt:r1", kind: "prompt", campaign: "camp", origin: "app", project_id: "p_unsorted", created: "", age_s: 1, title: "A run is waiting on a permission prompt", body: "", run_id: "r1", stream: "run-r1", prompt: "permission", actions: ["take_over"] };

function open(hash: string, replies: Record<string, unknown> = {}) {
  window.location.hash = hash;
  const f = fakeIpc({
    ...liveRun(),
    crew: tree(),
    stream_window: win(PROMPT),
    lead_status: { available: false, busy: false, name: "Lead" },
    tail: { lines: [], gap: false, head_seq: 0, spill_start: null, spill_end: null },
    worktree_info: { worker: "a1", worktree: null, branch: null, base: null },
    task: { task: { id: "r1.t2", title: "Add the limiter", owner_agent: "backend", deps: [], files: [], acceptance: [], attempts: 1, report: null }, stale: false, evidence: null },
    ...replies,
  });
  setTransport(f.transport);
  render(<Live><Crew /></Live>);
  return f;
}
const n = (f: ReturnType<typeof fakeIpc>, cmd: string) => f.calls.filter((c) => c.cmd === cmd).length;

describe("P-01: a Take over still on its way when the pane closes is handed back", () => {
  it("the hand-back follows the late Take over, and a pane reopened on the same stream takes over after it", async () => {
    const held: (() => void)[] = [];
    const order: boolean[] = [];
    const reply = (a?: Record<string, unknown>) => new Promise((res) => {
      const done = () => { order.push(a?.on as boolean); res({ take_over: a?.on }); };
      if (a?.on && held.length === 0 && order.length === 0) held.push(done); else done();
    });
    open("#/crew?slug=camp&id=r1&focus=run%3Ar1", { take_over: reply });
    fireEvent.click(await screen.findByRole("button", { name: S.control.takeOver }));
    await waitFor(() => expect(held).toHaveLength(1));
    cleanup(); // the human leaves the pane before the core answers
    const f2 = open("#/crew?slug=camp&id=r1&focus=run%3Ar1", { take_over: reply });
    fireEvent.click(await screen.findByRole("button", { name: S.control.takeOver }));
    await act(async () => { held[0](); });
    await waitFor(() => expect(order).toEqual([true, false, true]));
    expect(await screen.findByRole("log", { name: S.control.termTaken })).toBeTruthy();
    // The reopened pane's Take over went out only after the closed pane's hand-back.
    expect(f2.calls.filter((c) => c.cmd === "take_over").map((c) => c.args?.on)).toEqual([false, true]);
  });

  it("closing the pane while the Take over is out sends one hand-back once it lands", async () => {
    let land = () => {};
    const f = open("#/crew?slug=camp&id=r1&focus=run%3Ar1", { take_over: (a?: Record<string, unknown>) => (a?.on ? new Promise((res) => { land = () => res({ take_over: true }); }) : { take_over: false }) });
    fireEvent.click(await screen.findByRole("button", { name: S.control.takeOver }));
    await waitFor(() => expect(n(f, "take_over")).toBe(1));
    cleanup();
    expect(n(f, "take_over")).toBe(1);
    await act(async () => { land(); });
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "take_over").map((c) => c.args)).toEqual([{ stream: "run-r1", on: true }, { stream: "run-r1", on: false }]));
  });
});

describe("P-01: the run's terminal is read only until the human takes it over", () => {
  it("the inbox's prompt item lands on the run's terminal with the keyboard on Take over, and no keys are sent", async () => {
    const f = open("#/crew?slug=camp&id=r1&focus=run%3Ar1", { inbox: { count: 1, items: [waiting] } });
    const take = await screen.findByRole("button", { name: S.control.takeOver });
    await waitFor(() => expect(document.activeElement).toBe(take));
    expect(screen.getByText(S.control.promptWaiting)).toBeTruthy();
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "stream_window" && c.args?.stream === "run-r1")).toBe(true));
    const term = await screen.findByRole("log", { name: /read only/ });
    fireEvent.keyDown(term, { key: "1" });
    expect(n(f, "run_input")).toBe(0);
    expect(n(f, "take_over")).toBe(0);
  });

  it("after Take over, keys go to the run's stream in order, Escape leaves the terminal, and Hand back turns it off", async () => {
    const f = open("#/crew?slug=camp&id=r1&focus=run%3Ar1", { take_over: { take_over: true }, run_input: { bytes: 1 } });
    fireEvent.click(await screen.findByRole("button", { name: S.control.takeOver }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "take_over")?.args).toEqual({ stream: "run-r1", on: true }));
    const term = await screen.findByRole("log", { name: S.control.termTaken });
    expect(screen.getByText(S.control.takenOver)).toBeTruthy();
    fireEvent.keyDown(term, { key: "1" });
    fireEvent.keyDown(term, { key: "Enter" });
    // Cmd chords stay the app's: never sent to the run.
    fireEvent.keyDown(term, { key: "k", metaKey: true });
    await waitFor(() => expect(n(f, "run_input")).toBe(2));
    expect(f.calls.filter((c) => c.cmd === "run_input").map((c) => c.args)).toEqual([{ stream: "run-r1", data: "1", paste: false }, { stream: "run-r1", data: "\r", paste: false }]);
    // A paste goes as one paste, flagged so the core wraps it and drops its control bytes (bhishma-331 L1).
    fireEvent.paste(term, { clipboardData: { getData: () => "use the staging seat" } });
    await waitFor(() => expect(n(f, "run_input")).toBe(3));
    expect(f.calls.filter((c) => c.cmd === "run_input")[2].args).toEqual({ stream: "run-r1", data: "use the staging seat", paste: true });
    fireEvent.keyDown(term, { key: "Escape" });
    const back = screen.getByRole("button", { name: S.control.handBack });
    expect(document.activeElement).toBe(back);
    expect(n(f, "run_input")).toBe(3);
    fireEvent.click(back);
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "take_over").map((c) => c.args?.on)).toEqual([true, false]));
    await screen.findByRole("button", { name: S.control.takeOver });
  });

  it("leaving the run's view hands the terminal back", async () => {
    const f = open("#/crew?slug=camp&id=r1&focus=run%3Ar1", { take_over: { take_over: true } });
    fireEvent.click(await screen.findByRole("button", { name: S.control.takeOver }));
    await screen.findByRole("button", { name: S.control.handBack });
    cleanup();
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "take_over").map((c) => c.args?.on)).toEqual([true, false]));
  });

  it("a refused Take over says why and the terminal stays read only", async () => {
    const f = open("#/crew?slug=camp&id=r1&focus=run%3Ar1", { take_over: () => { throw { error: "session_error", detail: "not found" }; } });
    fireEvent.click(await screen.findByRole("button", { name: S.control.takeOver }));
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.control.handBack })).toBeNull();
    fireEvent.keyDown(screen.getByRole("log", { name: /read only/ }), { key: "1" });
    expect(n(f, "run_input")).toBe(0);
  });

  it("maps only the keys a prompt needs; chords and named keys stay with the app", () => {
    expect(keyBytes({ key: "y" })).toBe("y");
    expect(keyBytes({ key: "Enter" })).toBe("\r");
    expect(keyBytes({ key: "ArrowDown" })).toBe("\x1b[B");
    expect(keyBytes({ key: "Backspace" })).toBe("\x7f");
    expect(keyBytes({ key: "c", ctrlKey: true })).toBeNull();
    expect(keyBytes({ key: "v", metaKey: true })).toBeNull();
    expect(keyBytes({ key: "Escape" })).toBeNull();
    expect(keyBytes({ key: "Shift" })).toBeNull();
    expect(keyBytes({ key: "F5" })).toBeNull();
  });
});

describe("P-03: Stop run and Stop worker ask first, and name what stops", () => {
  it("the Run lead header has Stop run; it asks, names the run, and Cancel sends nothing", async () => {
    const f = open("#/crew?slug=camp&id=r1&focus=run%3Ar1", { stop_run: { run_id: "r1", stopped: true } });
    const stop = await screen.findByRole("button", { name: S.control.stopRun });
    fireEvent.click(stop);
    const d = screen.getByRole("alertdialog");
    expect(within(d).getByText(S.control.stopRunBody("r1"))).toBeTruthy();
    fireEvent.click(within(d).getByRole("button", { name: S.cancel }));
    expect(n(f, "stop_run")).toBe(0);
    fireEvent.click(stop);
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: S.control.stopRun }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "stop_run")?.args).toEqual({ runId: "r1" }));
  });

  it("a classic worker's header has Stop worker; the dialog names the worker and its task, and the stop is a guarded receipt", async () => {
    const receipt = { receipt: { schema: "vajra.receipt/1", action_id: "x", project_id: "global", action: "stop_worker", target: "a1", expect_generation: 2, current_generation: 2, state: "done", reason: null, detail: null, retry: "no", rev: 1, ts_ms: 1 } };
    const f = open("#/crew?slug=camp&id=r1", { act_stop_worker: receipt });
    fireEvent.click((await screen.findByText("round 2")).closest("[role=treeitem]") as HTMLElement);
    fireEvent.click(await screen.findByRole("button", { name: S.control.stopWorker }));
    const d = screen.getByRole("alertdialog");
    await waitFor(() => expect(within(d).getByText(S.control.stopWorkerBody("Backend", "t2 Add the limiter"))).toBeTruthy());
    expect(n(f, "act_stop_worker")).toBe(0);
    fireEvent.click(within(d).getByRole("button", { name: S.control.stopWorker }));
    await waitFor(() => expect(n(f, "act_stop_worker")).toBe(1));
    const call = f.calls.find((c) => c.cmd === "act_stop_worker")!;
    expect(call.args?.worker).toBe("a1");
    // The round the human saw is the generation: a worker replaced since is not stopped by mistake.
    expect(call.args?.envelope).toMatchObject({ expect_generation: 2 });
    expect(await screen.findByText(S.control.stopWorkerDone)).toBeTruthy();
    // Now stopped, the same place offers Resume worker.
    fireEvent.click(screen.getByRole("button", { name: S.control.resumeWorker }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "resume_worker")?.args).toEqual({ worker: "a1" }));
  });

  it("a worker the human stopped earlier shows Resume worker, not Stop", async () => {
    const f = open("#/crew?slug=camp&id=r1", { crew: tree(["stopped by the human"]), resume_worker: { action_id: "r", state: "done" } });
    fireEvent.click((await screen.findByText("round 2")).closest("[role=treeitem]") as HTMLElement);
    fireEvent.click(await screen.findByRole("button", { name: S.control.resumeWorker }));
    await waitFor(() => expect(n(f, "resume_worker")).toBe(1));
    expect(screen.queryByRole("button", { name: S.control.stopWorker })).not.toBeNull();
    expect(n(f, "act_stop_worker")).toBe(0);
  });

  it("reads a worker's round from its crew title", () => {
    expect(roundOfTitle("round 3")).toBe(3);
    expect(roundOfTitle("Backend")).toBeNull();
  });
});

describe("P-04: a question on the Board takes a reply", () => {
  const task = (local: string, status: string, title: string) => ({ id: `r1.${local}`, local, title, owner: "bhima", status, deps: [], wave: 1 });
  const overview = { slug: "c1", run_id: "r1", stale: false, timeline: { phases: [], current: "execute", status: "active" }, graph: { waves: 1, tasks: [task("t3", "question", "Retry-After"), task("t4", "pending", "Docs")] } };
  const current: Current = { project: { schema: "vajra.project/1", id: "p_1", name: "api", root: "/src/api", created: null, archived: null, rev: 0 }, campaigns: [], focus: "c1", runId: "r1" };
  // The core names the item after the graph's own task id (`r1.t3`), not the crew tree's `t3`.
  const q = { id: "task:c1.r1.t3", kind: "task", status: "question", campaign: "c1", origin: "app", project_id: "p_1", created: "", age_s: 3, title: "Retry-After", body: "seconds or a date?", actions: [] };
  const mount = (replies: Record<string, unknown>) => {
    const f = fakeIpc({ run_overview: overview, evidence_list: { slug: "c1", stale: false, rows: [] }, list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, project_list: { projects: [] }, ...replies });
    setTransport(f.transport);
    render(<ProjectsProvider><CurrentProject.Provider value={current}><Board /></CurrentProject.Provider></ProjectsProvider>);
    return f;
  };

  it("a question card has Reply; the box opens on click and sends the core's item id through the receipt", async () => {
    const done = { receipt: { schema: "vajra.receipt/1", action_id: "x", project_id: "p_1", action: "answer_question", target: "task:c1.r1.t3", expect_generation: null, current_generation: null, state: "done", reason: null, detail: null, retry: "no", rev: 1, ts_ms: 1 } };
    const f = mount({ inbox: { count: 1, items: [q] }, act_answer_question: done });
    const reply = await screen.findByRole("button", { name: S.inbox.replyLabel("Retry-After") });
    expect(screen.queryByRole("textbox")).toBeNull();
    fireEvent.click(reply);
    const box = screen.getByLabelText(S.inbox.replyLabel("Retry-After"), { selector: "textarea" });
    expect(document.activeElement).toBe(box);
    fireEvent.change(box, { target: { value: "seconds" } });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: S.inbox.replySend })); });
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "act_answer_question")?.args).toMatchObject({ id: "task:c1.r1.t3", text: "seconds", envelope: { project_id: "p_1" } }));
    expect(await screen.findByText(S.inbox.replySent)).toBeTruthy();
  });

  it("a graph without a run prefix still matches the core's bare task id", async () => {
    const bare = { ...overview, graph: { waves: 1, tasks: [{ ...task("t3", "question", "Retry-After"), id: "t3" }] } };
    mount({ run_overview: bare, inbox: { count: 1, items: [{ ...q, id: "task:c1.t3" }] } });
    expect(await screen.findByRole("button", { name: S.inbox.replyLabel("Retry-After") })).toBeTruthy();
  });

  it("no Reply when the core does not list the question (nothing to answer through)", async () => {
    mount({ inbox: { count: 0, items: [] } });
    await screen.findByText("Retry-After");
    expect(screen.queryByRole("button", { name: S.inbox.replyLabel("Retry-After") })).toBeNull();
  });
});
