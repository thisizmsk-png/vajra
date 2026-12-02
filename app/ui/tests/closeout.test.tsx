// Closing finished workers (owner request 2026-11-09): the sidebar shows closed and unsaved workers, "Close finished"
// closes what is safe and lists what it kept, and "Close anyway" names exactly what would be lost before it asks the core.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { setTransport } from "../src/ipc";
import type { CrewNodeDto } from "../src/ipc";
import { ProjectColumn } from "../src/shell/ProjectColumn";
import { WorkerPane } from "../src/screens/crew/WorkerPane";
import { CurrentProject } from "../src/projects/current";
import type { Project } from "../src/projects/contract";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

// jsdom has no modal dialog: model showModal/close the way browsers do.
beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) { this.removeAttribute("open"); };
});
afterEach(() => { cleanup(); setTransport(); });

const project = { schema: "vajra.project/1", id: "p_1", name: "api", root: "/src/api", created: null, archived: null, rev: 1, registered: true } as unknown as Project;
const crew = { campaign: "c1", runId: "r1", workers: [
  { id: "w-open", name: "Backend", status: "done", statusLabel: "Done", task: "t1" },
  { id: "w-closed", name: "Reviewer", status: "done", statusLabel: "Done", task: "t2" },
  { id: "w-unsaved", name: "Frontend", status: "done", statusLabel: "Done", task: "t3" },
] } as never;
const rows = { workers: [
  { worker: "w-open", state: "closable" },
  { worker: "w-closed", state: "closed" },
  { worker: "w-unsaved", state: "unsaved_work", changed_files: 3, unpushed_commits: 2, no_upstream: false },
] };
const column = () => render(<ProjectColumn project={project} campaigns={[]} crews={[crew]} route={{ screen: "orch", params: {}, project: "p_1" }} onOrch={() => {}} onWorker={() => {}} onSession={() => {}} />);

describe("closing finished workers: sidebar", () => {
  it("marks closed workers and workers with unsaved work, with the exact counts", async () => {
    setTransport(fakeIpc({ closeout_status: rows }).transport);
    column();
    expect(await screen.findByText(S.closeout.closed)).toBeTruthy();
    const warn = screen.getByText(S.closeout.unsaved);
    expect(warn.getAttribute("title")).toBe("3 changed files, 2 unpushed commits");
  });

  // P-06 (ADR-15 D5a): with two live runs in the project, both runs' workers show, grouped under their run, each with
  // its own run's close-out state, and a click opens that worker in its own run.
  it("lists every live run's workers under its run, with each run's own close-out rows", async () => {
    const other = { campaign: "c2", runId: "r2", workers: [{ id: "w-open", name: "Second backend", status: "in_progress", statusLabel: "In progress", task: "t9" }] } as never;
    const picked: string[] = [];
    setTransport(fakeIpc({ closeout_status: (a?: Record<string, unknown>) => (a?.runId === "r1" ? rows : { workers: [{ worker: "w-open", state: "working" }] }) }).transport);
    render(<ProjectColumn project={project} campaigns={[]} crews={[other, crew]} route={{ screen: "orch", params: {}, project: "p_1" }} onOrch={() => {}}
      onWorker={(w, c) => picked.push(`${c.runId}:${w.id}`)} onSession={() => {}} />);
    const r1 = screen.getByRole("group", { name: S.column.runGroup("r1") });
    const r2 = screen.getByRole("group", { name: S.column.runGroup("r2") });
    expect(within(r1).getByText("Backend")).toBeTruthy();
    expect(within(r2).getByText("Second backend")).toBeTruthy();
    expect(screen.getByText(S.column.leadingMany(2))).toBeTruthy();
    expect(screen.getByText(S.column.workersActive(1, 4))).toBeTruthy();
    // r1's "closed" tag stays on r1's worker; r2's same-id worker is working and gets none.
    await within(r1).findByText(S.closeout.closed);
    expect(within(r2).queryByText(S.closeout.closed)).toBeNull();
    fireEvent.click(within(r2).getByText("Second backend"));
    fireEvent.click(within(r1).getByText("Backend"));
    expect(picked).toEqual(["r2:w-open", "r1:w-open"]);
  });

  // S1: the Director-General oversees, each live run has a Run lead row, and that run's workers sit under it.
  it("shows a Run lead row per live run, with its workers nested under it, and the row opens that run", () => {
    setTransport(fakeIpc({ closeout_status: rows }).transport);
    const opened: string[] = [];
    render(<ProjectColumn project={project} campaigns={[]} crews={[crew]} route={{ screen: "orch", params: {}, project: "p_1" }} onOrch={() => {}}
      onWorker={() => {}} onRunLead={(c) => opened.push(c.runId)} onSession={() => {}} />);
    const group = screen.getByRole("group", { name: S.column.runGroup("r1") });
    const lead = within(group).getByRole("button", { name: S.column.runLeadLabel("r1") });
    // The lead comes first, and the workers are inside the same group, after it.
    expect(lead.compareDocumentPosition(within(group).getByText("Backend")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByText(S.column.leading("r1"))).toBeTruthy();
    expect(screen.queryByText(/^Leading/)).toBeNull();
    fireEvent.click(lead);
    expect(opened).toEqual(["r1"]);
  });

  it("Close finished sends one guarded action and lists what it kept and why", async () => {
    const f = fakeIpc({
      closeout_status: rows,
      act_close_finished: { receipt: { state: "done" }, result: { closed: [{ worker: "w-open", label: "t1" }], skipped: [{ worker: "w-unsaved", label: "t3", reason: "unsaved_work", changed_files: 3, unpushed_commits: 2, no_upstream: true }] } },
    });
    setTransport(f.transport);
    column();
    await screen.findByText(S.closeout.closed);
    fireEvent.click(screen.getByRole("button", { name: S.closeout.closeFinished }));
    const status = await screen.findByText(S.closeout.closedCount(1));
    expect(status).toBeTruthy();
    expect(screen.getByText("Frontend: unsaved work (3 changed files, 2 unpushed commits, no upstream branch)")).toBeTruthy();
    const call = f.calls.find((c) => c.cmd === "act_close_finished");
    expect((call?.args?.envelope as { project_id: string }).project_id).toBe("p_1");
  });

  it("shows a worker kept only for a busy terminal, with the count and no zero git counts", async () => {
    const f = fakeIpc({
      closeout_status: { workers: [{ worker: "w-open", state: "terminal_busy", changed_files: 0, unpushed_commits: 0, no_upstream: false, busy_terminals: 2 }] },
      act_close_finished: { receipt: { state: "done" }, result: { closed: [], skipped: [{ worker: "w-open", label: "t1", reason: "terminal_busy", changed_files: 0, unpushed_commits: 0, no_upstream: false, busy_terminals: 2 }] } },
    });
    setTransport(f.transport);
    column();
    const tag = await screen.findByText(S.closeout.busyTag);
    expect(tag.getAttribute("title")).toBe("2 terminals still running something");
    fireEvent.click(screen.getByRole("button", { name: S.closeout.closeFinished }));
    expect(await screen.findByText("Backend: busy terminal (2 terminals still running something)")).toBeTruthy();
  });

  it("is disabled when no worker is finished and open", async () => {
    setTransport(fakeIpc({ closeout_status: { workers: [{ worker: "w-open", state: "working" }, { worker: "w-closed", state: "closed" }] } }).transport);
    column();
    await screen.findByText(S.closeout.closed);
    expect(screen.getByRole("button", { name: S.closeout.closeFinished }).getAttribute("aria-disabled")).toBe("true");
  });

  it("shows nothing invented when the core cannot answer", async () => {
    setTransport(fakeIpc({}).transport);
    column();
    await waitFor(() => expect(screen.getByText("Backend")).toBeTruthy());
    expect(screen.queryByText(S.closeout.closed)).toBeNull();
    expect(screen.queryByText(S.closeout.unsaved)).toBeNull();
  });
});

describe("closing finished workers: Close anyway", () => {
  const node = { id: "agent:w-unsaved", kind: "worker", title: "Frontend", role: "Frontend", status: "done", engine_id: null, overlays: [], children: [] } as unknown as CrewNodeDto;
  const pane = (f: ReturnType<typeof fakeIpc>) => {
    setTransport(f.transport);
    render(<CurrentProject.Provider value={{ project, campaigns: [], focus: "c1", runId: "r1" }}><WorkerPane node={node} slug="c1" runId="r1" taskLocalId={null} status="done" /></CurrentProject.Provider>);
  };

  it("says what is unsaved, asks for confirmation naming it, and sends the counts that were confirmed", async () => {
    const f = fakeIpc({ closeout_status: rows, act_close_worker: { receipt: { state: "done" }, result: { closed: true } } });
    pane(f);
    const group = await screen.findByRole("group", { name: S.closeout.unsaved });
    expect(within(group).getByText(S.closeout.hasUnsaved("3 changed files, 2 unpushed commits"))).toBeTruthy();
    fireEvent.click(within(group).getByRole("button", { name: S.closeout.closeAnyway }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(S.closeout.confirmBody("3 changed files, 2 unpushed commits"))).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "act_close_worker")).toBe(false);
    fireEvent.click(within(dialog).getByRole("button", { name: S.closeout.confirm }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "act_close_worker")).toBe(true));
    const args = f.calls.find((c) => c.cmd === "act_close_worker")?.args;
    expect([args?.worker, args?.changedFiles, args?.unpushedCommits, args?.busyTerminals, args?.noUpstream]).toEqual(["w-unsaved", 3, 2, 0, false]);
  });

  it("Close anyway on a busy-terminal worker lists the busy terminals and sends the confirmed count", async () => {
    const busyRows = { workers: [{ worker: "w-unsaved", state: "terminal_busy", changed_files: 0, unpushed_commits: 0, no_upstream: false, busy_terminals: 2 }] };
    const f = fakeIpc({ closeout_status: busyRows, act_close_worker: { receipt: { state: "done" }, result: { closed: true } } });
    pane(f);
    fireEvent.click(await screen.findByRole("button", { name: S.closeout.closeAnyway }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(S.closeout.confirmBody("2 terminals still running something"))).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: S.closeout.confirm }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "act_close_worker")).toBe(true));
    const args = f.calls.find((c) => c.cmd === "act_close_worker")?.args;
    expect([args?.changedFiles, args?.unpushedCommits, args?.busyTerminals, args?.noUpstream]).toEqual([0, 0, 2, false]);
  });

  it("cancelling sends nothing, and a stale count is shown fresh to confirm again", async () => {
    const f = fakeIpc({ closeout_status: rows, act_close_worker: { receipt: { state: "failed" }, error: { error: "unsaved_work_changed", changed_files: 5, unpushed_commits: 2, no_upstream: false } } });
    pane(f);
    fireEvent.click(await screen.findByRole("button", { name: S.closeout.closeAnyway }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: S.cancel }));
    expect(f.calls.some((c) => c.cmd === "act_close_worker")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: S.closeout.closeAnyway }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: S.closeout.confirm }));
    expect(await screen.findByText(S.closeout.changed("5 changed files, 2 unpushed commits"))).toBeTruthy();
  });
});
