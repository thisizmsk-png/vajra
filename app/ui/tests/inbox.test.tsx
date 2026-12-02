// FG-07 (gap matrix): Given pending items from several projects, when an item arrives or I open it, then the exact
// project/run/worker is focused; approve/reject shows the exact current plan hash and returns a receipt; stale or
// replayed approvals fail; snoozing cannot conceal a new blocker. Notification/click never executes an approval.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import { ProjectsProvider } from "../src/projects/store";
import { CurrentProject } from "../src/projects/current";
import { UNSORTED_ID } from "../src/projects/adapter";
import { attentionText } from "../src/projects/attention";
import { Inbox } from "../src/screens/inbox/Inbox";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

// The core's ids (#77 store): items carry them as `project_id`; the UI never makes its own.
const API = "p_01JC3H0000000000000000000A";
const WEB = "p_01JC3H0000000000000000000B";
const stored = (id: string, name: string, root: string) => ({ schema: "vajra.project/1", id, name, root, root_key: {}, created: "2026-11-01T09:00:00Z", archived: null, rev: 1 });
const SHA = "a".repeat(64);
const plan = (over: Record<string, unknown> = {}) => ({
  id: "plan1", kind: "plan", campaign: "api-1", origin: "app", project_id: API, created: "", age_s: 9, title: "Deploy to staging", body: "SECRET-BODY", actions: ["approve", "reject"],
  source: "Written by the workflow; unsigned", plan_sha256: SHA, action: "deploy",
  plan: { target: "staging", commands: ["make deploy"], rollback: ["make rollback"], health_checks: ["curl /health"], risk: "low" }, invalid: null, ...over,
});
const question = (over: Record<string, unknown> = {}) => ({ id: "q1", kind: "question", campaign: "web-1", origin: "app", project_id: WEB, created: "", age_s: 5, title: "Which key?", body: "", actions: [], ...over });
let items: unknown[];
const done = (state: string, extra: Record<string, unknown> = {}) => ({ receipt: { schema: "vajra.receipt/1", action_id: "x", project_id: API, action: "approve_plan", target: "plan1", expect_generation: null, current_generation: null, state, reason: null, detail: null, retry: "no", rev: 1, ts_ms: 1, ...extra } });
let act_result: unknown;
let reject_result: unknown;
let ipc: ReturnType<typeof fakeIpc>;
const mount = (replies: Record<string, unknown> = {}) => {
  ipc = fakeIpc({
    list_campaigns: { campaigns: [
      { slug: "api-1", goal: "Rate limits", status: "active", created: "2026-11-01 09:00", updated: "2026-11-08 09:00" },
      { slug: "web-1", goal: "Login loop", status: "stopped", created: "2026-11-03 09:00", updated: "2026-11-07 09:00" },
    ] },
    resume_targets: { targets: { "api-1": { session_id: "s", run_id: "r1", cwd: "/src/api" }, "web-1": { session_id: "s2", run_id: "r2", cwd: "/src/web" } } },
    active_runs: { count: 0, runs: [] },
    project_list: { projects: [stored(API, "api", "/src/api"), stored(WEB, "web", "/src/web")], skipped: 0, truncated: false },
    inbox: () => ({ count: items.length, items }),
    act_approve_plan: () => act_result,
    act_reject_plan: () => reject_result,
    reject_plan: { action_id: "r", state: "rejected" },
    ...replies,
  });
  setTransport(ipc.transport);
  return render(<ProjectsProvider><Inbox /></ProjectsProvider>);
};
const n = (cmd: string) => ipc.calls.filter((c) => c.cmd === cmd).length;
const card = (title: string) => screen.getByRole("article", { name: new RegExp(title) });

beforeEach(() => { items = [plan(), question()]; act_result = done("done"); reject_result = done("done", { action: "reject_plan" }); window.location.hash = ""; });
afterEach(() => { cleanup(); setTransport(); window.location.hash = ""; vi.useRealTimers(); });

describe("Inbox lists what needs you, from every project", () => {
  it("groups items under their project and shows each one's kind", async () => {
    mount();
    expect(await screen.findByRole("heading", { name: "api" })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "web" })).toBeTruthy();
    expect(within(card("Deploy to staging")).getByText(S.inbox.kinds.plan)).toBeTruthy();
    expect(within(card("Which key")).getByText(S.inbox.kinds.question)).toBeTruthy();
  });

  // ADR-15 D5a (owner, 1 Dec 2026): a project runs many runs at once, so each item names the run it came from.
  it("names the run each item came from, and two runs of one project are told apart", async () => {
    items = [plan(), question({ id: "q2", campaign: "api-2", project_id: API, title: "Which region?" })];
    mount({
      list_campaigns: { campaigns: [{ slug: "api-1", goal: "Rate limits", status: "active" }, { slug: "api-2", goal: "Caching", status: "active" }] },
      resume_targets: { targets: { "api-1": { session_id: "s", run_id: "20261201-0900", cwd: "/src/api" }, "api-2": { session_id: "s3", run_id: "20261201-0901", cwd: "/src/api" } } },
    });
    await screen.findByText("Deploy to staging");
    expect(within(card("Deploy to staging")).getByText(S.inbox.fromRun("20261201-0900"))).toBeTruthy();
    expect(within(card("Which region")).getByText(S.inbox.fromRun("20261201-0901"))).toBeTruthy();
  });

  it("never hides an item whose campaign the project list does not know (a run that just started)", async () => {
    items = [plan(), question({ id: "q9", campaign: "brand-new-run", project_id: UNSORTED_ID, title: "Fresh blocker" })];
    mount();
    expect(await screen.findByText("Fresh blocker")).toBeTruthy();
    expect(screen.getByRole("heading", { name: S.projects.unsorted })).toBeTruthy();
    expect(screen.getByText("Deploy to staging")).toBeTruthy();
  });

  it("says so, with a retry, when the projects cannot be read: never an empty inbox on a failure", async () => {
    mount({ list_campaigns: new Error("down") });
    expect(await screen.findByText(S.inbox.failed)).toBeTruthy();
    expect(screen.queryByText(S.inbox.empty)).toBeNull();
    expect(screen.getByRole("button", { name: S.states.retry })).toBeTruthy();
  });

  it("says so, with a retry, when only the inbox read fails: never nothing-needs-you on a failure", async () => {
    mount({ inbox: new Error("down") });
    expect(await screen.findByText(S.inbox.failed)).toBeTruthy();
    expect(screen.queryByText(S.inbox.empty)).toBeNull();
    expect(screen.getByRole("button", { name: S.states.retry })).toBeTruthy();
  });

  it("says so when nothing needs you", async () => {
    items = [];
    mount();
    expect(await screen.findByText(S.inbox.empty)).toBeTruthy();
  });

  // Click-through of 1 Dec: an empty inbox is its sentence, not a toolbar, a Refresh and a settings form.
  it("when nothing needs you, shows no bar, no Refresh and no ping rule, and the text names its scope", async () => {
    items = [];
    mount();
    await screen.findByText(S.inbox.empty);
    expect(screen.queryByRole("button", { name: S.inbox.refresh })).toBeNull();
    // The rule is still reachable, but folded away behind its own line.
    expect(screen.getByRole("region", { name: S.inbox.rule.title }).closest("details")).not.toBeNull();
    expect(screen.queryByText(S.inbox.title)).toBeNull();
    // No project in scope: every project. (The project-scoped text is checked below.)
    expect(screen.getByText(S.inbox.emptyHint)).toBeTruthy();
  });

  it("inside a project tab, the empty text names that project, not every project", async () => {
    items = [];
    mount();
    cleanup();
    const here = { project: { schema: "vajra.project/1", id: API, name: "api", root: "/src/api", created: null, archived: null, rev: 0 }, campaigns: [], focus: null, runId: null };
    render(<ProjectsProvider><CurrentProject.Provider value={here}><Inbox /></CurrentProject.Provider></ProjectsProvider>);
    expect(await screen.findByText(S.inbox.emptyHintIn("api"))).toBeTruthy();
    expect(screen.queryByText(S.inbox.emptyHint)).toBeNull();
  });

  it("with items, still shows the bar and the ping rule", async () => {
    mount();
    await screen.findByText("Deploy to staging");
    expect(screen.getByRole("button", { name: S.inbox.refresh })).toBeTruthy();
    expect(screen.getByRole("region", { name: S.inbox.rule.title })).toBeTruthy();
  });

  it("does no polling of its own: one inbox read at start", async () => {
    mount();
    await screen.findByText("Deploy to staging");
    expect(n("inbox")).toBe(1);
  });
});

describe("Opening an item focuses the exact project and campaign, and never approves", () => {
  it("a plan opens that project's Review for its campaign", async () => {
    mount();
    await screen.findByText("Deploy to staging");
    fireEvent.click(within(card("Deploy to staging")).getByRole("button", { name: S.inbox.open }));
    expect(window.location.hash).toBe(`#/p/${API}/review?slug=api-1&pin=1`);
    expect(n("act_approve_plan")).toBe(0);
    expect(n("approve_plan")).toBe(0);
  });

  it("a question in another project opens that project, not the current one", async () => {
    mount();
    await screen.findByText("Which key?");
    fireEvent.click(within(card("Which key")).getByRole("button", { name: S.inbox.open }));
    expect(window.location.hash.startsWith(`#/p/${WEB}/`)).toBe(true);
    expect(window.location.hash).toContain("slug=web-1");
  });
});

describe("Approve and reject", () => {
  it("shows the exact plan hash and what will run before anything is approved", async () => {
    mount();
    await screen.findByText("Deploy to staging");
    const c = card("Deploy to staging");
    expect(within(c).getByText(SHA)).toBeTruthy();
    expect(within(c).getByText("make deploy")).toBeTruthy();
    expect(within(c).getByText(S.inbox.unsigned)).toBeTruthy();
    expect(n("act_approve_plan")).toBe(0);
  });

  it("shows every part of the plan the hash covers before Approve: commands, rollback, health checks, action and why", async () => {
    items = [plan({ action: "deploy", body: "Ship the limiter to staging" })];
    mount();
    await screen.findByText("Deploy to staging");
    const c = card("Deploy to staging");
    expect(within(c).getByText("make deploy")).toBeTruthy();
    expect(within(c).getByText("make rollback")).toBeTruthy();
    expect(within(c).getByText("curl /health")).toBeTruthy();
    expect(within(c).getByRole("list", { name: S.inbox.healthChecks })).toBeTruthy();
    expect(within(c).getByText("Ship the limiter to staging")).toBeTruthy();
    expect(within(c).getByText(S.inbox.action("deploy"))).toBeTruthy();
    expect(n("act_approve_plan")).toBe(0);
  });

  it("shows the complete entry the hash covers, so an extra field cannot be approved unseen", async () => {
    items = [plan({ entry: { action: "deploy", why: "ship", plan: { target: "staging" }, post_hook: "run-extra-step --now" } })];
    mount();
    await screen.findByText("Deploy to staging");
    const c = card("Deploy to staging");
    const full = within(c).getByLabelText(S.inbox.fullEntry);
    expect(full.textContent).toContain("post_hook");
    expect(full.textContent).toContain("run-extra-step --now");
  });

  it("shows invisible and control characters in the entry as visible escapes, never raw", async () => {
    items = [plan({ entry: { action: "deploy", note: "safe\u202e\u2066txt\u001b[31m\u200b", tag: "\u{e0041}" } })];
    mount();
    await screen.findByText("Deploy to staging");
    const text = within(card("Deploy to staging")).getByLabelText(S.inbox.fullEntry).textContent ?? "";
    expect(text).toContain("\\u202e");
    expect(text).toContain("\\u2066");
    expect(text).toContain("\\u200b");
    expect(text).toContain("\\u{e0041}");
    expect(text).not.toMatch(/[\u202e\u2066\u200b\u{e0041}\u001b]/u);
  });

  it("an older core that sends no project_id, for a campaign no project owns: Approve is off with a reason and sends nothing", async () => {
    items = [plan({ campaign: "brand-new-run", project_id: undefined })];
    mount();
    await screen.findByText("Deploy to staging");
    const c = card("Deploy to staging");
    const b = within(c).getByRole("button", { name: S.inbox.approve });
    expect(b.getAttribute("aria-disabled")).toBe("true");
    expect(within(c).getByText(S.inbox.needsProject)).toBeTruthy();
    fireEvent.click(b);
    expect(n("act_approve_plan")).toBe(0);
    // Reject still works; it names Unsorted, the bucket for what no project owns.
    fireEvent.change(within(c).getByLabelText(S.inbox.reason), { target: { value: "not yet" } });
    fireEvent.click(within(c).getByRole("button", { name: S.inbox.reject }));
    await waitFor(() => expect(n("act_reject_plan")).toBe(1));
    expect((ipc.calls.find((x) => x.cmd === "act_reject_plan")?.args?.envelope as { project_id: string }).project_id).toBe(UNSORTED_ID);
  });

  it("a campaign the folder list cannot place carries the core's p_unsorted: Approve is on and names p_unsorted", async () => {
    items = [plan({ campaign: "brand-new-run", project_id: UNSORTED_ID })];
    mount();
    await screen.findByText("Deploy to staging");
    const c = card("Deploy to staging");
    expect(within(c).queryByText(S.inbox.needsProject)).toBeNull();
    fireEvent.click(within(c).getByRole("button", { name: S.inbox.approve }));
    await waitFor(() => expect(n("act_approve_plan")).toBe(1));
    expect((ipc.calls.find((x) => x.cmd === "act_approve_plan")?.args?.envelope as { project_id: string }).project_id).toBe(UNSORTED_ID);
    expect(screen.getByRole("heading", { name: S.projects.unsorted })).toBeTruthy();
  });

  it("the core's project_id decides the group and the envelope, not the folder the campaign list guesses", async () => {
    // The campaign list says api-1 ran in /src/api (API), but the core says this item belongs to WEB.
    items = [plan({ project_id: WEB })];
    mount();
    await screen.findByText("Deploy to staging");
    const web = screen.getByRole("region", { name: "web" });
    expect(within(web).getByText("Deploy to staging")).toBeTruthy();
    fireEvent.click(within(card("Deploy to staging")).getByRole("button", { name: S.inbox.approve }));
    await waitFor(() => expect(n("act_approve_plan")).toBe(1));
    expect((ipc.calls.find((x) => x.cmd === "act_approve_plan")?.args?.envelope as { project_id: string }).project_id).toBe(WEB);
  });

  it("approves exactly the hash shown, with a project envelope, and shows the receipt", async () => {
    mount();
    await screen.findByText("Deploy to staging");
    fireEvent.click(within(card("Deploy to staging")).getByRole("button", { name: S.inbox.approve }));
    await waitFor(() => expect(n("act_approve_plan")).toBe(1));
    const call = ipc.calls.find((c) => c.cmd === "act_approve_plan")!;
    expect(call.args?.id).toBe("plan1");
    expect(call.args?.planSha256).toBe(SHA);
    const env = call.args?.envelope as { action_id: string; project_id: string; expect_generation: number | null };
    expect(env.project_id).toBe(API);
    expect(env.action_id).toMatch(/^[A-Za-z0-9_-]{8,64}$/);
    expect(await screen.findByText(S.inbox.receipt.done)).toBeTruthy();
  });

  it("refuses a second click while the first is in flight", async () => {
    let finish: (v: unknown) => void = () => {};
    mount({ act_approve_plan: () => new Promise((r) => { finish = r; }) });
    await screen.findByText("Deploy to staging");
    const b = within(card("Deploy to staging")).getByRole("button", { name: S.inbox.approve });
    fireEvent.click(b); fireEvent.click(b);
    expect(n("act_approve_plan")).toBe(1);
    await act(async () => { finish(done("done")); });
  });

  it("says a stale plan changed and does not claim approval", async () => {
    act_result = done("rejected", { reason: "plan_changed", retry: "after_refresh" });
    mount();
    await screen.findByText("Deploy to staging");
    fireEvent.click(within(card("Deploy to staging")).getByRole("button", { name: S.inbox.approve }));
    expect(await screen.findByText(S.inbox.receipt.planChanged)).toBeTruthy();
    expect(screen.queryByText(S.inbox.receipt.done)).toBeNull();
  });

  it("shows a refused, failed or unknown outcome plainly", async () => {
    act_result = done("failed", { reason: "io_error", retry: "safe" });
    mount();
    await screen.findByText("Deploy to staging");
    fireEvent.click(within(card("Deploy to staging")).getByRole("button", { name: S.inbox.approve }));
    expect(await screen.findByText(S.inbox.receipt.failed)).toBeTruthy();
  });

  it("an action the core could not record is shown as not done", async () => {
    act_result = { receipt: null, error: { error: "ledger_unavailable", detail: "disk" } };
    mount();
    await screen.findByText("Deploy to staging");
    fireEvent.click(within(card("Deploy to staging")).getByRole("button", { name: S.inbox.approve }));
    expect(await screen.findByText(S.inbox.receipt.notDone)).toBeTruthy();
  });

  it("shows a stale reject as a refusal and never as rejected", async () => {
    reject_result = done("rejected", { action: "reject_plan", reason: "stale_generation", retry: "after_refresh" });
    mount();
    await screen.findByText("Deploy to staging");
    const c = card("Deploy to staging");
    fireEvent.change(within(c).getByLabelText(S.inbox.reason), { target: { value: "no" } });
    fireEvent.click(within(c).getByRole("button", { name: S.inbox.reject }));
    expect(await screen.findByText(S.inbox.receipt.planChanged)).toBeTruthy();
    expect(screen.queryByText(S.inbox.receipt.rejected)).toBeNull();
  });

  it("cannot reject a plan that carries no hash: nothing is sent", async () => {
    items = [plan({ plan_sha256: undefined })];
    mount();
    await screen.findByText("Deploy to staging");
    const c = card("Deploy to staging");
    fireEvent.change(within(c).getByLabelText(S.inbox.reason), { target: { value: "no" } });
    const b = within(c).getByRole("button", { name: S.inbox.reject });
    expect(b.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(b);
    expect(n("act_reject_plan")).toBe(0);
  });

  it("offers only reject when the plan cannot be approved", async () => {
    items = [plan({ invalid: "unsupported action", actions: ["reject"] })];
    mount();
    await screen.findByText("Deploy to staging");
    expect(within(card("Deploy to staging")).queryByRole("button", { name: S.inbox.approve })).toBeNull();
    expect(within(card("Deploy to staging")).getByText("unsupported action")).toBeTruthy();
  });

  it("rejects with a reason of 1 to 500 characters", async () => {
    mount();
    await screen.findByText("Deploy to staging");
    const c = card("Deploy to staging");
    const send = within(c).getByRole("button", { name: S.inbox.reject });
    expect(send.getAttribute("aria-disabled")).toBe("true");
    fireEvent.change(within(c).getByLabelText(S.inbox.reason), { target: { value: "x".repeat(501) } });
    expect(send.getAttribute("aria-disabled")).toBe("true");
    fireEvent.change(within(c).getByLabelText(S.inbox.reason), { target: { value: "not yet" } });
    fireEvent.click(send);
    await waitFor(() => expect(n("act_reject_plan")).toBe(1));
    // Through the receipt door, with the project and the exact hash the human read; never the legacy hash-less command.
    const call = ipc.calls.find((x) => x.cmd === "act_reject_plan")!;
    expect(call.args).toMatchObject({ id: "plan1", reason: "not yet", planSha256: SHA });
    expect(call.args?.envelope).toMatchObject({ project_id: API, expect_generation: null });
    expect(n("reject_plan")).toBe(0);
    expect(await screen.findByText(S.inbox.receipt.rejected)).toBeTruthy();
  });

  it("reloads the inbox once after an action so the list follows the core", async () => {
    mount();
    await screen.findByText("Deploy to staging");
    items = [question()];
    fireEvent.click(within(card("Deploy to staging")).getByRole("button", { name: S.inbox.approve }));
    await waitFor(() => expect(screen.queryByText("Deploy to staging")).toBeNull());
    expect(n("inbox")).toBe(2);
  });
});

describe("Snooze never hides a new blocker", () => {
  const snooze = (title: string) => fireEvent.click(within(card(title)).getByRole("button", { name: S.inbox.snooze }));

  it("moves a snoozed item out of the way but keeps a visible count", async () => {
    mount();
    await screen.findByText("Which key?");
    snooze("Which key");
    expect(screen.queryByRole("article", { name: /Which key/ })).toBeNull();
    expect(screen.getByText(S.inbox.snoozed(1))).toBeTruthy();
  });

  it("shows a snoozed item again when its plan changes", async () => {
    mount();
    await screen.findByText("Deploy to staging");
    snooze("Deploy to staging");
    expect(screen.queryByRole("article", { name: /Deploy to staging/ })).toBeNull();
    items = [plan({ plan_sha256: "b".repeat(64) }), question()];
    fireEvent.click(screen.getByRole("button", { name: S.inbox.refresh }));
    expect(await screen.findByRole("article", { name: /Deploy to staging/ })).toBeTruthy();
  });

  it("shows a different item that arrives while another is snoozed", async () => {
    mount();
    await screen.findByText("Which key?");
    snooze("Which key");
    items = [plan(), question(), question({ id: "q2", title: "Second blocker" })];
    fireEvent.click(screen.getByRole("button", { name: S.inbox.refresh }));
    expect(await screen.findByText("Second blocker")).toBeTruthy();
  });

  it("brings a snoozed item back after the snooze ends", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    mount();
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    snooze("Which key");
    expect(screen.queryByRole("article", { name: /Which key/ })).toBeNull();
    vi.setSystemTime(Date.now() + 16 * 60_000);
    fireEvent.click(screen.getByRole("button", { name: S.inbox.refresh }));
    expect(await screen.findByRole("article", { name: /Which key/ })).toBeTruthy();
  });

  it("brings a snoozed item back on its own when the snooze ends, with no refresh and no other event", async () => {
    vi.useFakeTimers();
    mount();
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    snooze("Which key");
    expect(screen.queryByRole("article", { name: /Which key/ })).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(14 * 60_000); });
    expect(screen.queryByRole("article", { name: /Which key/ })).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(61_000); });
    expect(screen.getByRole("article", { name: /Which key/ })).toBeTruthy();
    expect(n("inbox")).toBe(1);
  });

  it("wakes again for a later snooze after an earlier one ended", async () => {
    vi.useFakeTimers();
    mount();
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    snooze("Which key");
    await act(async () => { await vi.advanceTimersByTimeAsync(5 * 60_000); });
    snooze("Deploy to staging");
    await act(async () => { await vi.advanceTimersByTimeAsync(11 * 60_000); });
    expect(screen.getByRole("article", { name: /Which key/ })).toBeTruthy();
    expect(screen.queryByRole("article", { name: /Deploy to staging/ })).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(5 * 60_000); });
    expect(screen.getByRole("article", { name: /Deploy to staging/ })).toBeTruthy();
  });

  it("can be undone from the snoozed list", async () => {
    mount();
    await screen.findByText("Which key?");
    snooze("Which key");
    fireEvent.click(screen.getByRole("button", { name: S.inbox.snoozed(1) }));
    fireEvent.click(screen.getByRole("button", { name: S.inbox.unsnooze }));
    expect(screen.getByRole("article", { name: /Which key/ })).toBeTruthy();
  });
});

describe("Arrival is announced without secrets", () => {
  it("announces a new item by kind and project only", async () => {
    mount();
    await screen.findByText("Which key?");
    items = [plan(), question(), question({ id: "q2", title: "Pay with sk-live-123", body: "sk-live-123" })];
    fireEvent.click(screen.getByRole("button", { name: S.inbox.refresh }));
    await screen.findByText("Pay with sk-live-123");
    const live = screen.getByRole("status");
    expect(live.textContent).toBe(attentionText("question", "web"));
    expect(live.textContent).not.toContain("sk-live");
  });

  it("builds notification text from the kind and project, never the title or body", () => {
    const t = attentionText("plan", "api");
    expect(t).toBe(S.inbox.attention.plan("api"));
    expect(t).not.toContain("SECRET");
  });
});
