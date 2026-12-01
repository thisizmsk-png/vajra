// FG-06 (ADR-15 §4.2, D6 A, D7): one campaign's board, 4 lanes plus a needs-you badge, read-only.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { setTransport } from "../src/ipc";
import { Board } from "../src/screens/board/Board";
import { CurrentProject } from "../src/projects/current";
import { ProjectsProvider } from "../src/projects/store";
import type { Current } from "../src/projects/current";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

const task = (local: string, status: string, title: string) => ({ id: `r1.${local}`, local, title, owner: "bhima", status, deps: [], wave: 1 });
const overview = {
  slug: "c1", run_id: "r1", stale: false,
  timeline: { phases: [], current: "execute", status: "active" },
  graph: { waves: 1, tasks: [task("t1", "done", "Design the limiter"), { ...task("t2", "in_progress", "Token bucket"), provider: { account: "a1", label: "Claude Code", family: "claude", model: null, model_name: null, billing: "plan" } }, task("t3", "question", "Retry-After"), task("t4", "pending", "Docs"), task("t5", "done", "Dashboard")] },
};
const ev = (t: string, status: string, criterion: string) => ({ task: t, title: null, owner: null, criterion, status, head: null, path: null, commands: null, report: null });
const current: Current = { project: { schema: "vajra.project/1", id: "p_1", name: "api", root: "/src/api", created: null, archived: null, rev: 0 }, campaigns: [], focus: "c1", runId: "r1" };

// The board takes the inbox from the projects store, so it is mounted under it, as in the app.
const mount = (replies: Record<string, unknown>, cur: Current = current) => {
  setTransport(fakeIpc(replies).transport);
  return render(<ProjectsProvider><CurrentProject.Provider value={cur}><Board /></CurrentProject.Provider></ProjectsProvider>);
};
const ok = {
  run_overview: overview,
  evidence_list: { slug: "c1", stale: false, rows: [ev("r1.t1", "pass", "AC-1"), ev("r1.t5", "pass", "AC-2"), ev("r1.t5", "fail", "AC-3")] },
  inbox: { count: 1, items: [{ id: "i1", kind: "plan", campaign: "c1", origin: "app", created: "", age_s: 3, title: "Deploy to staging", body: "", actions: [] }] },  list_campaigns: { campaigns: [] },
  resume_targets: { targets: {} },
};
const switcher = () => screen.getByRole("group", { name: S.board.switchLane });
const lane = (name: string) => screen.getByRole("region", { name: new RegExp(`^${name},`) });

afterEach(() => { cleanup(); setTransport(); });

describe("Board", () => {
  it("shows the four lanes with each card where its work and checks put it", async () => {
    mount(ok);
    await screen.findByText("Token bucket");
    expect(within(lane(S.board.lanes.backlog)).getByText("Docs")).toBeTruthy();
    expect(within(lane(S.board.lanes.running)).getByText("Token bucket")).toBeTruthy();
    expect(within(lane(S.board.lanes.running)).getByText("Retry-After")).toBeTruthy();
    expect(within(lane(S.board.lanes.done)).getByText("Design the limiter")).toBeTruthy();
    // Dashboard says done but one criterion fails: it waits in Review, never Done.
    expect(within(lane(S.board.lanes.review)).getByText("Dashboard")).toBeTruthy();
    expect(within(lane(S.board.lanes.review)).getByText("Deploy to staging")).toBeTruthy();
    expect(lane(S.board.lanes.review).getAttribute("aria-label")).toBe(S.board.of(S.board.lanes.review, 2));
  });

  it("a card is title first, then one muted 'id · owner' meta line; lanes are plain (no box)", async () => {
    mount(ok);
    const title = await screen.findByText("Token bucket");
    const card = title.closest(".v-card")!;
    expect(title.className).toBe("v-card__t");
    expect(card.querySelector(".v-card__m .v-card__id")?.textContent).toMatch(/^t\d · bhima$/);
    expect(card.querySelector(".v-card__owner")).toBeNull();
    expect(lane(S.board.lanes.running).className).toBe("v-lane");
    // The narrow layout only clips the provider line (CSS), so it stays in the card's text for screen readers.
    expect(card.querySelector(".v-card__prov .v-wp__line")?.textContent).toContain("Claude Code");
    expect(card.textContent).toContain("Claude Code");
  });

  it("badges what needs you and can filter to it", async () => {
    mount(ok);
    await screen.findByText("Token bucket");
    expect(screen.getAllByText(S.board.needsYou)).toHaveLength(2); // the question and the plan
    fireEvent.click(screen.getByRole("button", { name: S.board.needsYouFilter }));
    expect(screen.queryByText("Token bucket")).toBeNull();
    expect(screen.getByText("Retry-After")).toBeTruthy();
    expect(screen.getByText("Deploy to staging")).toBeTruthy();
  });

  it("is read-only: no card can be dragged, and it says so", async () => {
    mount(ok);
    await screen.findByText("Token bucket");
    expect(document.querySelector("[draggable=true]")).toBeNull();
    expect(screen.getByText(S.board.readOnly)).toBeTruthy();
  });

  it("shows the criteria count on a card", async () => {
    mount(ok);
    await screen.findByText("Dashboard");
    expect(screen.getByText(S.board.criteria(1, 2))).toBeTruthy();
  });

  it("says when the project has no campaign yet", () => {
    mount(ok, { ...current, focus: null, runId: null });
    expect(screen.getByText(S.board.noCampaign)).toBeTruthy();
  });

  it("M7: the empty board links straight to this project's launcher, not to the Director-General", () => {
    window.location.hash = "#/p/p_1/board";
    mount(ok, { ...current, focus: null, runId: null });
    expect(screen.getByText(S.board.noCampaignHint)).toBeTruthy();
    expect(screen.queryByText(/Director-General/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: S.board.startRun }));
    expect(window.location.hash).toBe("#/p/p_1/launch");
  });

  it("says the project list could not be read, not that there is no campaign, and retries the list", async () => {
    const ipc = fakeIpc({});
    setTransport(ipc.transport);
    render(<ProjectsProvider><CurrentProject.Provider value={{ project: null, campaigns: [], focus: null, runId: null }}><Board /></CurrentProject.Provider></ProjectsProvider>);
    expect(await screen.findByText(S.frame.loadFailed)).toBeTruthy();
    expect(screen.queryByText(S.board.noCampaign)).toBeNull();
    const before = ipc.calls.filter((c) => c.cmd === "list_campaigns").length;
    fireEvent.click(within(screen.getByRole("alert")).getByRole("button", { name: S.states.retry }));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "list_campaigns").length).toBeGreaterThan(before));
  });

  it("says when the board cannot be read, with a retry", async () => {
    mount({});
    expect(await screen.findByText(S.board.failed)).toBeTruthy();
    expect(screen.getByRole("button", { name: S.states.retry })).toBeTruthy();
  });

  it("still shows the board when only the inbox fails", async () => {
    const { inbox: _, ...rest } = ok;
    mount(rest);
    await waitFor(() => expect(screen.getByText("Token bucket")).toBeTruthy());
    expect(screen.queryByText("Deploy to staging")).toBeNull();
  });

  // ADR-15 D5a (owner, 1 Dec 2026): a project runs many runs at once, each its own campaign.
  it("names the run whose cards it shows", async () => {
    mount({ ...ok, resume_targets: { targets: { c1: { session_id: "s", cwd: "/src/api", run_id: "20261201-0900" } } } });
    await screen.findByText("Token bucket");
    await waitFor(() => expect(screen.getByText(S.board.runOption("20261201-0900", false))).toBeTruthy());
    expect(screen.queryByRole("combobox", { name: S.board.runPick })).toBeNull();
  });

  it("with several runs in the project, a picker names each (live ones marked) and switches the board to it", async () => {
    const second = { ...overview, slug: "c2", run_id: "20261201-0901", graph: { waves: 1, tasks: [task("t1", "in_progress", "Second run task")] } };
    const replies = {
      ...ok,
      run_overview: (a?: Record<string, unknown>) => (a?.slug === "c2" ? second : overview),
      evidence_list: (a?: Record<string, unknown>) => (a?.slug === "c2" ? { slug: "c2", stale: false, rows: [] } : ok.evidence_list),
      resume_targets: { targets: { c1: { session_id: "s1", cwd: "/src/api", run_id: "20261201-0900" }, c2: { session_id: "s2", cwd: "/src/api", run_id: "20261201-0901" } } },
      active_runs: { count: 2, runs: [{ run_id: "20261201-0900", campaign: "c1" }, { run_id: "20261201-0901", campaign: "c2" }] },
    };
    mount(replies, { ...current, campaigns: [{ slug: "c1" }, { slug: "c2" }] });
    await screen.findByText("Token bucket");
    const pick = (await screen.findByRole("combobox", { name: S.board.runPick })) as HTMLSelectElement;
    await waitFor(() => expect(within(pick).getByRole("option", { name: S.board.runOption("20261201-0901", true) })).toBeTruthy());
    expect(within(pick).getByRole("option", { name: S.board.runOption("20261201-0900", true) })).toBeTruthy();
    expect(pick.value).toBe("c1");
    fireEvent.change(pick, { target: { value: "c2" } });
    expect(await screen.findByText("Second run task")).toBeTruthy();
    expect(screen.queryByText("Token bucket")).toBeNull();
  });

  it("Given two loads of the same campaign, When the older one answers last, Then the newer board stays", async () => {
    let calls = 0;
    let answerOld: (v: unknown) => void = () => {};
    const renamed = { ...overview, graph: { ...overview.graph, tasks: [task("t2", "in_progress", "Token bucket, newer")] } };
    const f = fakeIpc({ ...ok, run_overview: () => (++calls === 1 ? new Promise((r) => { answerOld = r; }) : renamed) });
    setTransport(f.transport);
    render(<ProjectsProvider><CurrentProject.Provider value={current}><Board /></CurrentProject.Provider></ProjectsProvider>);
    await waitFor(() => expect(calls).toBe(1));
    act(() => { f.emit("changed", {}); }); // a second load for the same campaign, while the first is still out
    expect(await screen.findByText("Token bucket, newer", undefined, { timeout: 1500 })).toBeTruthy();
    await act(async () => { answerOld(overview); });
    expect(screen.getByText("Token bucket, newer")).toBeTruthy();
    expect(screen.queryByText("Design the limiter")).toBeNull();
  });

  // V10: at 960 px with the project column open four lanes would scroll sideways; a switcher shows one at a time.
  it("has a lane switcher with each lane's count and what needs you, and the lane it selects is the one that shows", async () => {
    mount(ok);
    await screen.findByText("Token bucket");
    const tabs = within(switcher()).getAllByRole("button");
    expect(tabs.map((t) => t.textContent)).toEqual(expect.arrayContaining([expect.stringContaining(S.board.lanes.review)]));
    const review = within(switcher()).getByRole("button", { name: new RegExp(`^${S.board.lanes.review}`) });
    expect(review.textContent).toContain(S.board.laneNeedsYou(1));
    expect(review.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(review);
    expect(review.getAttribute("aria-pressed")).toBe("true");
    expect(lane(S.board.lanes.review).hasAttribute("data-current")).toBe(true);
    expect(lane(S.board.lanes.backlog).hasAttribute("data-current")).toBe(false);
  });

  it("arrow-right into the next lane switches to it, so focus is never left on a hidden card", async () => {
    mount(ok);
    await screen.findByText("Token bucket");
    const docs = screen.getByRole("button", { name: /Docs/ });
    docs.focus();
    fireEvent.keyDown(docs, { key: "ArrowRight" });
    expect(lane(S.board.lanes.running).hasAttribute("data-current")).toBe(true);
    expect(within(lane(S.board.lanes.running)).getAllByRole("button").some((b) => b === document.activeElement)).toBe(true);
  });

  it("keeps the one tab stop on a card of the lane that shows, even when the active card is in another lane", async () => {
    mount(ok);
    await screen.findByText("Token bucket");
    const docs = screen.getByRole("button", { name: /Docs/ });
    fireEvent.focus(docs); // the active card is in Backlog
    fireEvent.click(within(switcher()).getByRole("button", { name: new RegExp(`^${S.board.lanes.done}`) }));
    const stops = within(lane(S.board.lanes.done)).getAllByRole("button").filter((b) => b.getAttribute("tabindex") === "0");
    expect(stops.length).toBe(1);
    expect(docs.getAttribute("tabindex")).toBe("-1");
  });

  it("the stylesheet folds the lanes into one under 880 px and shows only the chosen lane", () => {
    const css = readFileSync(resolve(__dirname, "../src/shell/frame.css"), "utf8");
    expect(css).toMatch(/@container board \(max-width: 879px\)/);
    expect(css).toMatch(/\.v-lane:not\(\[data-current\]\) \{ display: none; \}/);
    expect(css).toMatch(/\.v-board__switch \{ display: none; \}/);
  });

  // V06: a failed source is unknown or stale, never "nothing", and says so where its cards are counted.
  it("a failed evidence read is said, not shown as no criteria; Retry reads it again", async () => {
    let fail = true;
    const ipc = fakeIpc({ ...ok, evidence_list: () => { if (fail) throw { error: "boom" }; return ok.evidence_list; } });
    setTransport(ipc.transport);
    render(<ProjectsProvider><CurrentProject.Provider value={current}><Board /></CurrentProject.Provider></ProjectsProvider>);
    const note = await screen.findByText(S.board.evidenceFailed(null));
    expect(screen.getByText("Token bucket")).toBeTruthy();
    fail = false;
    fireEvent.click(within(note.closest("p")!).getByRole("button", { name: S.states.retry }));
    await waitFor(() => expect(screen.queryByText(S.board.evidenceFailed(null))).toBeNull());
    expect(within(lane(S.board.lanes.done)).getByText("Design the limiter")).toBeTruthy();
  });

  it("when the evidence read fails after one worked, the last answer stays, stamped with its time", async () => {
    let fail = false;
    const ipc = fakeIpc({ ...ok, evidence_list: () => { if (fail) throw { error: "boom" }; return ok.evidence_list; } });
    setTransport(ipc.transport);
    render(<ProjectsProvider><CurrentProject.Provider value={current}><Board /></CurrentProject.Provider></ProjectsProvider>);
    await screen.findByText("Design the limiter");
    fail = true;
    act(() => { ipc.emit("changed", {}); });
    const note = await screen.findByText(/Done and criteria counts are from /);
    expect(note.textContent).toMatch(/\d/);
    expect(within(lane(S.board.lanes.done)).getByText("Design the limiter")).toBeTruthy();
    expect(screen.getByText(S.board.criteria(1, 2))).toBeTruthy();
  });

  it("a failed inbox read says the needs-you cards are unknown, and keeps the last ones", async () => {
    let fail = false;
    const ipc = fakeIpc({ ...ok, inbox: () => { if (fail) throw { error: "boom" }; return ok.inbox; } });
    setTransport(ipc.transport);
    render(<ProjectsProvider><CurrentProject.Provider value={current}><Board /></CurrentProject.Provider></ProjectsProvider>);
    await screen.findByText("Deploy to staging");
    fail = true;
    act(() => { ipc.emit("changed", { snapshot_needed: true }); });
    await screen.findByText(/The inbox could not be read/);
    expect(screen.getByText("Deploy to staging")).toBeTruthy();
    const note = screen.getByText(/The inbox could not be read/);
    fail = false;
    fireEvent.click(within(note.closest("p")!).getByRole("button", { name: S.states.retry }));
    await waitFor(() => expect(screen.queryByText(/The inbox could not be read/)).toBeNull());
  });
});
