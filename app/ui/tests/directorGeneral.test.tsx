// FG-02 (ADR-15 §2): the project's Director-General conversation. You ask; it answers on its stream; it proposes runs
// and only a human starts them (D4). Start and Dismiss show what happened: pending, done, refused with the reason, or
// "check before retrying" when the answer was lost (§3.2). Never "done" before the core says so.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import type { InboxItem } from "../src/ipc";
import { PaletteHost } from "../src/palette";
import { CurrentProject } from "../src/projects/current";
import type { Current } from "../src/projects/current";
import { DirectorGeneral, RELAY_POLL_MS } from "../src/screens/orch/DirectorGeneral";
import { turns } from "../src/screens/orch/transcript";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

const STREAM = "orchestrator-p_X-g3";
const status = (o: Record<string, unknown> = {}) => ({ available: true, busy: false, name: "Director-General", state: "idle", reason: "waiting for a question", project_id: "p_X", generation: 3, stream: STREAM, ...o });
const win = (texts: string[]) => ({ lines: texts.map((text, i) => ({ seq: i + 1, text })), head_seq: texts.length, first_seq: 1, at_start: true, at_end: true, gap: false });
const proposal = (o: Partial<InboxItem> = {}): InboxItem => ({
  id: "proposal:a1", kind: "run_proposal", origin: "app", created: "", age_s: 5, title: "Start a run?", body: "Add rate limits", actions: ["start", "dismiss"],
  ask: "Add per-key rate limits to the public API", base: "main", rounds: 2, project_id: "p_X", project: "/src/api", generation: 3, proposal_sha256: "ab".repeat(32), ...o,
});
const project = { schema: "vajra.project/1", id: "p_1", name: "api", root: "/src/api", created: null, archived: null, rev: 0 };
const cur = (o: Partial<Current> = {}): Current => ({ project, campaigns: [], focus: "c1", runId: null, dgRun: "20261106-2140", proposals: [], ...o });

function mount(replies: Record<string, unknown>, c: Current = cur()) {
  const f = fakeIpc({ lead_status: status(), stream_window: win(["you\tWhat is left?", "lead\tTwo tasks: the limiter and the docs.", "tool\tRead src/limits.ts"]), ...replies });
  setTransport(f.transport);
  const r = render(<CurrentProject.Provider value={c}><DirectorGeneral /></CurrentProject.Provider>);
  return { ...r, f };
}
const composer = () => screen.getByRole("textbox", { name: S.dg.ask });

beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function () { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function () { this.removeAttribute("open"); };
});
afterEach(cleanup);

describe("transcript lines", () => {
  it("groups tagged stream lines into turns, joining a turn's lines", () => {
    expect(turns(["you\tHi", "lead\tHello", "lead\tsecond line", "tool\tRead a.ts", "tool\tGrep x", "error\tboom", "untagged"])).toEqual([
      { role: "you", text: "Hi" },
      { role: "dg", text: "Hello\nsecond line" },
      { role: "tool", text: "Read a.ts\nGrep x" },
      { role: "error", text: "boom" },
      { role: "dg", text: "untagged" },
    ]);
  });
});

/** The transcript follows its end by writing `scrollTop` once in the next animation frame. This holds the frames until
 *  `flush()` and counts the writes, so a test can see how many scrolls a burst of growth really caused. */
function frameRig() {
  const queue: FrameRequestCallback[] = [];
  let scrolls = 0;
  let top = 0;
  const raf = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => { queue.push(cb); return queue.length; });
  const caf = vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});
  return {
    get scrolls() { return scrolls; },
    get queued() { return queue.length; },
    flush() { queue.splice(0).forEach((cb) => cb(0)); },
    watch(pane: HTMLElement) { Object.defineProperty(pane, "scrollTop", { get: () => top, set: () => { scrolls++; }, configurable: true }); },
    /** Put the pane at `t` of a `height` tall column and let the view hear the scroll. */
    at(pane: HTMLElement, t: number, height = 1000) {
      top = t;
      Object.defineProperty(pane, "scrollHeight", { value: height, configurable: true });
      Object.defineProperty(pane, "clientHeight", { value: 400, configurable: true });
      fireEvent.scroll(pane);
    },
    restore() { raf.mockRestore(); caf.mockRestore(); },
  };
}

describe("Director-General conversation", () => {
  it("shows saved history with Send disabled while readiness is pending", async () => {
    let release: ((value: unknown) => void) | undefined;
    mount({ lead_status: (args?: Record<string, unknown>) => args?.metadataOnly
      ? { stream: STREAM, generation: 3 }
      : new Promise((resolve) => { release = resolve; }) });
    expect(await screen.findByText("Two tasks: the limiter and the docs.")).toBeTruthy();
    expect(screen.getByRole("button", { name: S.dg.send }).getAttribute("aria-disabled")).toBe("true");
    expect(release).toBeTypeOf("function");
    await act(async () => release?.(status()));
    await screen.findByText(/waiting for a question/i);
  });

  it("offers New conversation in the palette only after the initial readiness check", async () => {
    let release: ((value: unknown) => void) | undefined;
    const f = fakeIpc({
      lead_status: (args?: Record<string, unknown>) => args?.metadataOnly
        ? { stream: STREAM, generation: 3 }
        : new Promise((resolve) => { release = resolve; }),
      stream_window: win([]),
      new_conversation: { project_id: "p_X", generation: 4, stream: "orchestrator-p_X-g4" },
    });
    setTransport(f.transport);
    render(<PaletteHost commands={[]}><CurrentProject.Provider value={cur()}><DirectorGeneral /></CurrentProject.Provider></PaletteHost>);
    await waitFor(() => expect(release).toBeTypeOf("function"));
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    expect(screen.getByRole("option", { name: S.dg.ask, hidden: true })).toBeTruthy();
    expect(screen.queryByRole("option", { name: S.dg.newConversation, hidden: true })).toBeNull();
    expect(f.calls.some(({ cmd }) => cmd === "new_conversation")).toBe(false);

    await act(async () => release?.(status()));
    expect(await screen.findByText(/waiting for a question/i)).toBeTruthy();
    fireEvent.click(await screen.findByRole("option", { name: S.dg.newConversation, hidden: true }));
    expect(await screen.findByText(S.dg.generation(4))).toBeTruthy();
    expect(f.calls.filter(({ cmd }) => cmd === "new_conversation")).toHaveLength(1);
  });

  it("Given a conversation, When the view opens, Then it shows your turns, its answers, the generation and its state in words", async () => {
    const { f } = mount({});
    const log = await screen.findByRole("log", { name: S.dg.transcript });
    expect(await within(log).findByText("What is left?")).toBeTruthy();
    expect(within(log).getByText("Two tasks: the limiter and the docs.")).toBeTruthy();
    expect(within(log).getAllByText(S.views.orch).length).toBeGreaterThan(0);
    expect(screen.getByText(S.dg.generation(3))).toBeTruthy();
    expect(screen.getByText(/waiting for a question/i)).toBeTruthy();
    expect(f.calls.find((c) => c.cmd === "lead_status" && !c.args?.metadataOnly)?.args).toEqual({ runId: "20261106-2140" });
    expect(f.calls.find((c) => c.cmd === "stream_window")?.args).toMatchObject({ stream: STREAM, from: null });
  });

  it("When I ask, Then ask_lead gets the run and my exact text, my question shows at once, and Cancel stops the turn", async () => {
    const { f } = mount({ ask_lead: { ask_id: "k1", state: "running", stream: STREAM, lead_session_id: "s", project_id: "p_X", generation: 3, name: "Director-General" }, cancel_ask: {} });
    await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.change(composer(), { target: { value: "  Is the limiter done?  " } });
    fireEvent.click(screen.getByRole("button", { name: S.dg.send }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "ask_lead")).toBe(true));
    expect(f.calls.find((c) => c.cmd === "ask_lead")?.args).toEqual({ runId: "20261106-2140", text: "Is the limiter done?" });
    expect(screen.getByText("Is the limiter done?")).toBeTruthy();
    fireEvent.click(await screen.findByRole("button", { name: S.dg.cancel }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "cancel_ask")?.args).toEqual({ askId: "k1" }));
  });

  it("Cmd+Enter sends from the composer; an empty question is not sent", async () => {
    const { f } = mount({ ask_lead: { ask_id: "k1", state: "running", stream: STREAM, lead_session_id: "s", project_id: "p_X", generation: 3, name: "Director-General" } });
    await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.keyDown(composer(), { key: "Enter", metaKey: true });
    expect(f.calls.some((c) => c.cmd === "ask_lead")).toBe(false);
    fireEvent.change(composer(), { target: { value: "Status?" } });
    fireEvent.keyDown(composer(), { key: "Enter", metaKey: true });
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "ask_lead")).toBe(true));
  });

  it("Given it is busy, When I ask, Then the refusal is shown in words and my text stays in the box", async () => {
    mount({ ask_lead: () => { throw { error: "lead_busy" }; } });
    await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.change(composer(), { target: { value: "Again?" } });
    fireEvent.click(screen.getByRole("button", { name: S.dg.send }));
    expect(await screen.findByText(S.dg.busy)).toBeTruthy();
    expect((composer() as HTMLTextAreaElement).value).toBe("Again?");
  });

  it("Given an ask would be refused, Then before I type the header says why, the fix is shown with Continue setup, and Send is off", async () => {
    const why = "Vajra's setup isn't finished, so the Director-General can't answer yet.";
    const { f } = mount({ lead_status: status({ available: false, read_only_reason: why, fix: "Finish the steps in Setup, then come back here.", action: "open_setup" }) });
    expect(await screen.findByText(why)).toBeTruthy();
    expect(await screen.findByText("Two tasks: the limiter and the docs.")).toBeTruthy();
    expect(screen.getByText("Finish the steps in Setup, then come back here.")).toBeTruthy();
    expect(screen.getAllByRole("link", { name: S.dg.setup.open }).length).toBeGreaterThan(0);
    fireEvent.change(composer(), { target: { value: "Hi" } });
    const send = screen.getByRole("button", { name: S.dg.send });
    expect(send.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(send);
    expect(f.calls.some((c) => c.cmd === "ask_lead")).toBe(false);
  });

  it("Given another guard refusal, Then no sandbox action is offered", async () => {
    mount({ ask_lead: () => { throw { error: "lead_guard_missing", detail: "pre-tool-use.sh is missing" }; } });
    await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.change(composer(), { target: { value: "Hi" } });
    fireEvent.click(screen.getByRole("button", { name: S.dg.send }));
    expect(await screen.findByText(/pre-tool-use.sh is missing/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.sandbox.turnOn })).toBeNull();
  });

  it("rechecks availability without losing an existing draft or transcript", async () => {
    let ready = false;
    mount({ lead_status: () => ready ? status() : status({ available: false, read_only_reason: "Engine self-check failed", fix: "Repair the engine self-check.", action: "open_setup" }) });
    expect(await screen.findByText("Two tasks: the limiter and the docs.")).toBeTruthy();
    fireEvent.change(composer(), { target: { value: "Is it ready?" } });
    ready = true;
    fireEvent.click(screen.getByRole("button", { name: S.home.preflightRetry }));
    await waitFor(() => expect(screen.getByRole("button", { name: S.dg.send }).getAttribute("aria-disabled")).not.toBe("true"));
    expect((composer() as HTMLTextAreaElement).value).toBe("Is it ready?");
    expect(screen.getByText("Two tasks: the limiter and the docs.")).toBeTruthy();
  });

  it("refreshes availability after an ask is refused by the guard", async () => {
    let broken = false;
    mount({
      lead_status: () => broken ? status({ available: false, read_only_reason: "Safety hook is missing", fix: "Repair the guard.", action: "open_setup" }) : status(),
      ask_lead: () => { broken = true; throw { error: "lead_guard_missing", detail: "Safety hook is missing" }; },
    });
    await screen.findByText("Two tasks: the limiter and the docs.");
    fireEvent.change(composer(), { target: { value: "Keep this draft" } });
    const send = screen.getByRole("button", { name: S.dg.send });
    fireEvent.click(send);
    expect(await screen.findByText("Repair the guard.")).toBeTruthy();
    expect(send.getAttribute("aria-disabled")).toBe("true");
    expect((composer() as HTMLTextAreaElement).value).toBe("Keep this draft");
  });

  it("New conversation starts the next generation on an empty transcript, and is off while it is thinking", async () => {
    const { f } = mount({ new_conversation: { project_id: "p_X", generation: 4, stream: "orchestrator-p_X-g4" } });
    await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.click(screen.getByRole("button", { name: S.dg.newConversation }));
    expect(await screen.findByText(S.dg.generation(4))).toBeTruthy();
    expect(f.calls.find((c) => c.cmd === "new_conversation")?.args).toEqual({ runId: "20261106-2140" });
    cleanup();
    mount({ lead_status: status({ busy: true, state: "thinking", reason: "answering a question", ask_id: "k9" }) });
    await screen.findByText(/answering a question/i);
    expect(screen.getByRole("button", { name: S.dg.newConversation }).getAttribute("aria-disabled")).toBe("true");
  });

  it("a read of the old conversation that lands after New conversation never refills the new one", async () => {
    let oldRead!: (v: unknown) => void;
    const { f } = mount({
      new_conversation: { project_id: "p_X", generation: 4, stream: "orchestrator-p_X-g4" },
      stream_window: (a: { stream: string }) => a.stream === STREAM
        ? new Promise((r) => { oldRead = r; })
        : win(["you\tA fresh start?"]),
    });
    await waitFor(() => expect(oldRead).toBeTruthy());
    await screen.findByText(S.dg.generation(3));
    fireEvent.click(screen.getByRole("button", { name: S.dg.newConversation }));
    expect(await screen.findByText("A fresh start?")).toBeTruthy();
    await act(async () => oldRead(win(["you\tWhat is left?", "lead\tTwo tasks: the limiter and the docs."])));
    expect(screen.queryByText(/Two tasks/)).toBeNull();
    expect(screen.getByText("A fresh start?")).toBeTruthy();
    expect(f.calls.filter((c) => c.cmd === "stream_window").map((c) => (c.args as { stream: string }).stream)).toEqual([STREAM, "orchestrator-p_X-g4"]);
  });

  it("overlapping reads of its stream apply in the order they were asked, so an older answer never replaces a newer one", async () => {
    const pending: ((v: unknown) => void)[] = [];
    const { f } = mount({ stream_window: () => new Promise((r) => { pending.push(r); }) });
    await waitFor(() => expect(pending).toHaveLength(1));
    act(() => { f.emit("changed", { streams: [STREAM] }); });
    await waitFor(() => expect(pending).toHaveLength(2));
    await act(async () => pending[1](win(["you\tWhat is left?", "lead\tNewer answer."])));
    expect(await screen.findByText("Newer answer.")).toBeTruthy();
    await act(async () => pending[0](win(["you\tWhat is left?", "lead\tOlder answer."])));
    expect(screen.queryByText("Older answer.")).toBeNull();
    expect(screen.getByText("Newer answer.")).toBeTruthy();
  });

  it("switching project loads the new project's conversation and follows its stream", async () => {
    const B = "orchestrator-p_Y-g1";
    const f = fakeIpc({
      lead_status: (a: { runId: string }) => a.runId === "run-b" ? status({ project_id: "p_Y", generation: 1, stream: B }) : status(),
      stream_window: (a: { stream: string }) => win(a.stream === B ? ["you\tProject B question?"] : ["you\tProject A question?"]),
    });
    setTransport(f.transport);
    const r = render(<CurrentProject.Provider value={cur()}><DirectorGeneral /></CurrentProject.Provider>);
    expect(await screen.findByText("Project A question?")).toBeTruthy();
    r.rerender(<CurrentProject.Provider value={cur({ dgRun: "run-b" })}><DirectorGeneral /></CurrentProject.Provider>);
    expect(await screen.findByText("Project B question?")).toBeTruthy();
    expect(screen.queryByText("Project A question?")).toBeNull();
  });

  it("a status read of the previous project that lands after the switch never takes the view back", async () => {
    const B = "orchestrator-p_Y-g1";
    let oldStatus!: (v: unknown) => void;
    const f = fakeIpc({
      lead_status: (a: { runId: string }) => a.runId === "run-b"
        ? status({ project_id: "p_Y", generation: 1, stream: B })
        : new Promise((res) => { oldStatus = res; }),
      stream_window: (a: { stream: string }) => win(a.stream === B ? ["you\tProject B question?"] : ["you\tProject A question?"]),
    });
    setTransport(f.transport);
    const r = render(<CurrentProject.Provider value={cur()}><DirectorGeneral /></CurrentProject.Provider>);
    await waitFor(() => expect(oldStatus).toBeTruthy());
    r.rerender(<CurrentProject.Provider value={cur({ dgRun: "run-b" })}><DirectorGeneral /></CurrentProject.Provider>);
    expect(await screen.findByText("Project B question?")).toBeTruthy();
    await act(async () => oldStatus(status()));
    expect(screen.queryByText("Project A question?")).toBeNull();
    expect(screen.getByText("Project B question?")).toBeTruthy();
    expect(screen.getByText(S.dg.generation(1))).toBeTruthy();
  });

  // Every way the view's conversation can change under a request still in flight: none may bring the old one back.
  const B = "orchestrator-p_Y-g1";
  const statusB = () => status({ project_id: "p_Y", generation: 1, stream: B });
  const onB = (c: Current = cur()) => <CurrentProject.Provider value={{ ...c, dgRun: "run-b" }}><DirectorGeneral /></CurrentProject.Provider>;
  const onA = () => <CurrentProject.Provider value={cur()}><DirectorGeneral /></CurrentProject.Provider>;
  const windows = (f: ReturnType<typeof fakeIpc>) => f.calls.filter((c) => c.cmd === "stream_window").map((c) => (c.args as { stream: string }).stream);

  it("switching project mid-read: the old project's window, landing late, never renders", async () => {
    let oldRead!: (v: unknown) => void;
    const f = fakeIpc({
      lead_status: (a: { runId: string }) => (a.runId === "run-b" ? statusB() : status()),
      stream_window: (a: { stream: string }) => a.stream === B ? win(["you\tProject B question?"]) : new Promise((r) => { oldRead = r; }),
    });
    setTransport(f.transport);
    const r = render(onA());
    await waitFor(() => expect(oldRead).toBeTruthy());
    r.rerender(onB());
    expect(await screen.findByText("Project B question?")).toBeTruthy();
    await act(async () => oldRead(win(["you\tProject A question?"])));
    expect(screen.queryByText("Project A question?")).toBeNull();
  });

  it("an ask still in flight when the project switches never moves the new project's view", async () => {
    let askAnswer!: (v: unknown) => void;
    const f = fakeIpc({
      lead_status: (a: { runId: string }) => (a.runId === "run-b" ? statusB() : status()),
      stream_window: (a: { stream: string }) => win([a.stream === B ? "you\tProject B question?" : "you\tProject A question?"]),
      ask_lead: () => new Promise((r) => { askAnswer = r; }),
    });
    setTransport(f.transport);
    const r = render(onA());
    await screen.findByText("Project A question?");
    fireEvent.change(composer(), { target: { value: "Anything left?" } });
    fireEvent.click(screen.getByRole("button", { name: S.dg.send }));
    await waitFor(() => expect(askAnswer).toBeTruthy());
    r.rerender(onB());
    expect(await screen.findByText("Project B question?")).toBeTruthy();
    await act(async () => askAnswer({ ask_id: "k1", state: "running", stream: "orchestrator-p_X-g9", lead_session_id: "s", project_id: "p_X", generation: 9, name: "Director-General" }));
    expect(windows(f)).not.toContain("orchestrator-p_X-g9");
    expect(screen.getByText(S.dg.generation(1))).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.dg.cancel })).toBeNull();
    expect(within(screen.getByRole("log", { name: S.dg.transcript })).queryByText("Anything left?")).toBeNull();
  });

  it("New conversation still in flight when the project switches never moves the new project's view", async () => {
    let freshAnswer!: (v: unknown) => void;
    const f = fakeIpc({
      lead_status: (a: { runId: string }) => (a.runId === "run-b" ? statusB() : status()),
      stream_window: (a: { stream: string }) => win([a.stream === B ? "you\tProject B question?" : "you\tProject A question?"]),
      new_conversation: () => new Promise((r) => { freshAnswer = r; }),
    });
    setTransport(f.transport);
    const r = render(onA());
    await screen.findByText("Project A question?");
    fireEvent.click(screen.getByRole("button", { name: S.dg.newConversation }));
    await waitFor(() => expect(freshAnswer).toBeTruthy());
    r.rerender(onB());
    expect(await screen.findByText("Project B question?")).toBeTruthy();
    await act(async () => freshAnswer({ project_id: "p_X", generation: 4, stream: "orchestrator-p_X-g4" }));
    expect(windows(f)).not.toContain("orchestrator-p_X-g4");
    expect(screen.getByText(S.dg.generation(1))).toBeTruthy();
    expect(screen.getByText("Project B question?")).toBeTruthy();
  });

  it("a status read asked before New conversation, landing after it, never brings back the old generation or a finished turn", async () => {
    const later: ((v: unknown) => void)[] = [];
    let first = true;
    const f = fakeIpc({
      lead_status: (args?: Record<string, unknown>) => {
        if (args?.metadataOnly) return { stream: STREAM, generation: 3 };
        if (first) { first = false; return status({ busy: true, state: "thinking", reason: "answering a question", ask_id: "k9" }); }
        return new Promise((r) => { later.push(r); });
      },
      cancel_ask: {},
      new_conversation: { project_id: "p_X", generation: 4, stream: "orchestrator-p_X-g4" },
    });
    setTransport(f.transport);
    render(onA());
    const cancelBtn = await screen.findByRole("button", { name: S.dg.cancel });
    fireEvent.click(cancelBtn);
    await waitFor(() => expect(later).toHaveLength(1));
    fireEvent.click(screen.getByRole("button", { name: S.dg.cancel }));
    await waitFor(() => expect(later).toHaveLength(2));
    // The newer read says the turn ended; then New conversation; then the older read lands, still saying "thinking".
    await act(async () => later[1](status()));
    await waitFor(() => expect(screen.getByRole("button", { name: S.dg.newConversation }).getAttribute("aria-disabled")).not.toBe("true"));
    fireEvent.click(screen.getByRole("button", { name: S.dg.newConversation }));
    expect(await screen.findByText(S.dg.generation(4))).toBeTruthy();
    await act(async () => later[0](status({ busy: true, state: "thinking", reason: "answering a question", ask_id: "k9" })));
    expect(screen.getByText(S.dg.generation(4))).toBeTruthy();
    expect(screen.queryByText(S.dg.generation(3))).toBeNull();
    expect(screen.queryByRole("button", { name: S.dg.cancel })).toBeNull();
    expect(f.calls.filter((c) => c.cmd === "new_conversation")).toHaveLength(1);
  });

  it("closing the view mid-read and opening it again shows the conversation, and the late answer changes nothing", async () => {
    let oldRead!: (v: unknown) => void;
    let n = 0;
    const f = fakeIpc({ lead_status: status(), stream_window: () => (++n === 1 ? new Promise((r) => { oldRead = r; }) : win(["you\tWhat is left?", "lead\tStill two tasks."])) });
    setTransport(f.transport);
    const first = render(onA());
    await waitFor(() => expect(oldRead).toBeTruthy());
    first.unmount();
    render(onA());
    expect(await screen.findByText("Still two tasks.")).toBeTruthy();
    await act(async () => oldRead(win(["you\tWhat is left?", "lead\tAn old answer."])));
    expect(screen.queryByText("An old answer.")).toBeNull();
  });

  it("Given the reader is at the end, When the conversation grows, Then the newest turn stays in view; after they scroll up, nothing moves them", async () => {
    const g = globalThis as { ResizeObserver?: unknown };
    const was = g.ResizeObserver;
    const rig = frameRig();
    let grew: () => void = () => {};
    g.ResizeObserver = class { constructor(cb: () => void) { grew = cb; } observe() {} disconnect() {} };
    try {
      const { container } = mount({});
      await screen.findByText("What is left?");
      const pane = container.querySelector(".v-dgv__scroll") as HTMLElement;
      rig.watch(pane);
      rig.flush();

      rig.at(pane, 600);
      let before = rig.scrolls;
      grew();
      rig.flush();
      expect(rig.scrolls).toBe(before + 1);

      // A burst of growth before the next frame is one scroll, not one each.
      before = rig.scrolls;
      grew(); grew(); grew();
      expect(rig.queued).toBe(1);
      rig.flush();
      expect(rig.scrolls).toBe(before + 1);

      // Our own scroll's event lands after more content arrived: far from the end, but not a scroll up. Still pinned.
      rig.at(pane, 600, 1500);
      before = rig.scrolls;
      grew();
      rig.flush();
      expect(rig.scrolls).toBe(before + 1);

      rig.at(pane, 200, 1500);
      before = rig.scrolls;
      grew();
      rig.flush();
      expect(rig.scrolls).toBe(before);

      rig.at(pane, 1090, 1500);
      grew();
      rig.flush();
      expect(rig.scrolls).toBe(before + 1);
    } finally {
      rig.restore();
      g.ResizeObserver = was;
    }
  });

  it("Given the reader scrolled up, When a new line arrives, Then nothing moves them; their own question, or scrolling back to the end, follows again", async () => {
    const rig = frameRig();
    try {
      let texts = ["you\tWhat is left?", "lead\tTwo tasks: the limiter and the docs."];
      const { container, f } = mount({
        stream_window: () => win(texts),
        ask_lead: { ask_id: "k1", state: "running", stream: STREAM, lead_session_id: "s", project_id: "p_X", generation: 3, name: "Director-General" },
      });
      await screen.findByText("What is left?");
      const pane = container.querySelector(".v-dgv__scroll") as HTMLElement;
      rig.watch(pane);
      // Opening the conversation shows its end.
      rig.flush();
      expect(rig.scrolls).toBeGreaterThan(0);
      const at = (top: number, height = 1000) => rig.at(pane, top, height);
      const arrives = async (line: string, shown: string) => {
        texts = [...texts, line];
        act(() => { f.emit("changed", { streams: [STREAM] }); });
        // A turn's lines are joined, so the new line is part of a longer text.
        await screen.findByText((text) => text.includes(shown));
        rig.flush();
      };

      // At the end: a new line is followed.
      at(600);
      let before = rig.scrolls;
      await arrives("lead\tThe limiter is merged.", "The limiter is merged.");
      expect(rig.scrolls).toBe(before + 1);

      // Scrolled up to read: a new line arrives and the view stays put.
      at(200);
      before = rig.scrolls;
      await arrives("lead\tThe docs are next.", "The docs are next.");
      expect(rig.scrolls).toBe(before);

      // Their own question pins them to the end again, still scrolled up.
      fireEvent.change(composer(), { target: { value: "And the tests?" } });
      fireEvent.click(screen.getByRole("button", { name: S.dg.send }));
      await screen.findByText("And the tests?");
      rig.flush();
      expect(rig.scrolls).toBeGreaterThan(before);

      // Scrolled up once more, then back down to the end: the next line is followed.
      at(100);
      before = rig.scrolls;
      await arrives("lead\tOne is failing.", "One is failing.");
      expect(rig.scrolls).toBe(before);
      at(600);
      await arrives("lead\tIt is fixed.", "It is fixed.");
      expect(rig.scrolls).toBe(before + 1);
    } finally {
      rig.restore();
    }
  });

  it("Given the view opened before the project had a run, When a run starts and its conversation grows, Then the newest turn is brought into view", async () => {
    const g = globalThis as { ResizeObserver?: unknown };
    const was = g.ResizeObserver;
    const rig = frameRig();
    const made: { grew: () => void; on: Element[]; off: boolean }[] = [];
    g.ResizeObserver = class {
      me: (typeof made)[number];
      constructor(cb: () => void) { this.me = { grew: cb, on: [], off: false }; made.push(this.me); }
      observe(el: Element) { this.me.on.push(el); }
      disconnect() { this.me.off = true; }
    };
    try {
      const r = mount({}, cur({ dgRun: null }));
      expect(screen.getByText(S.dg.noProject)).toBeTruthy();
      expect(made).toEqual([]);

      r.rerender(<CurrentProject.Provider value={cur()}><DirectorGeneral /></CurrentProject.Provider>);
      await screen.findByText("What is left?");
      expect(made.length).toBe(1);
      expect(made[0].on).toEqual([r.container.querySelector(".v-dgv__col")]);
      rig.watch(r.container.querySelector(".v-dgv__scroll") as HTMLElement);
      rig.flush();
      const before = rig.scrolls;
      made[0].grew();
      rig.flush();
      expect(rig.scrolls).toBe(before + 1);

      // The run goes away: the column is gone, and so is its observer.
      r.rerender(<CurrentProject.Provider value={cur({ dgRun: null })}><DirectorGeneral /></CurrentProject.Provider>);
      expect(made[0].off).toBe(true);
      expect(made.length).toBe(1);
    } finally {
      rig.restore();
      g.ResizeObserver = was;
    }
  });

  it("Given it cannot be asked, Then the reason shows and the composer is off", async () => {
    mount({ lead_status: { available: false, busy: false, name: "Director-General", read_only_reason: "Asking the Director-General needs the Claude Code sandbox." } });
    expect(await screen.findByText(/needs the Claude Code sandbox/)).toBeTruthy();
    expect(composer().getAttribute("aria-disabled")).toBe("true");
  });

  it("Given a folder that is not a project yet and has no run, Then it says so plainly and links to the launcher", async () => {
    const f = fakeIpc({});
    setTransport(f.transport);
    render(<CurrentProject.Provider value={cur({ dgRun: null })}><DirectorGeneral /></CurrentProject.Provider>);
    expect(screen.getByText(S.dg.noProject)).toBeTruthy();
    expect(screen.getByRole("link", { name: S.dg.startYourself }).getAttribute("href")).toBe("#/p/p_1/launch");
    expect(f.calls).toEqual([]);
  });
});

// M6 (red team G2, F-G2-6): the Director-General is the project's lead chat agent before any run exists. A registered
// project is addressed by its core id, run or none; it proposes runs, and only a human click starts one.
describe("a project with no run (M6)", () => {
  const registered = { ...project, id: "p_01JC3H0000000000000000000A", registered: true as const };
  const noRun = (o: Partial<Current> = {}) => cur({ project: registered, dgRun: null, ...o });
  const pStatus = (o: Record<string, unknown> = {}) => status({ project_id: registered.id, stream: `orchestrator-${registered.id}-g1`, generation: 1, ...o });

  it("Given a registered project with no run, When the view opens, Then it reads the project's Director-General and the composer is on", async () => {
    const { f } = mount({ lead_status: pStatus(), stream_window: win([]) }, noRun());
    expect(await screen.findByText(S.dg.empty)).toBeTruthy();
    expect(screen.queryByText(S.dg.noProject)).toBeNull();
    expect(f.calls.find((c) => c.cmd === "lead_status" && !c.args?.metadataOnly)?.args).toEqual({ projectId: registered.id });
    expect(composer().getAttribute("aria-disabled")).not.toBe("true");
  });

  it("Given a registered project with no run, When you ask, Then the ask goes to the project and its answer shows", async () => {
    let asked = false;
    const answered = win(["you\tWhat should we build first?", "lead\tA health check. I proposed a run for it."]);
    const { f } = mount({
      lead_status: pStatus(),
      stream_window: () => (asked ? answered : win([])),
      ask_lead: () => { asked = true; return { ask_id: "01JC3H0000000000000000ASK1", state: "queued", stream: `orchestrator-${registered.id}-g1`, lead_session_id: "s", project_id: registered.id, generation: 1, name: "Director-General" }; },
    }, noRun());
    await screen.findByText(S.dg.empty);
    fireEvent.change(composer(), { target: { value: "What should we build first?" } });
    fireEvent.click(screen.getByRole("button", { name: S.dg.send }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "ask_lead")?.args).toEqual({ projectId: registered.id, text: "What should we build first?" }));
    // The answer lands on the project's stream, which the view follows.
    act(() => { f.emit("changed", { streams: [`orchestrator-${registered.id}-g1`] }); });
    expect(await screen.findByText("A health check. I proposed a run for it.")).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "ask_lead" && "runId" in (c.args as object))).toBe(false);
  });

  it("Given its proposal, Then nothing starts until a human clicks Start, and Start sends the shown hash", async () => {
    const item = proposal({ project_id: registered.id, generation: 1 });
    const { f } = mount({ lead_status: pStatus(), stream_window: win([]), start_proposal: { action_id: "x", state: "delivered", run: {} } }, noRun({ proposals: [item] }));
    const card = await screen.findByRole("article", { name: S.dg.proposal });
    expect(within(card).getByText(item.ask!)).toBeTruthy();
    // Opening, reading and showing the proposal start nothing.
    expect(f.calls.some((c) => c.cmd === "start_proposal" || c.cmd === "act_start_proposal" || c.cmd === "start_run")).toBe(false);
    fireEvent.click(within(card).getByRole("button", { name: S.dg.start }));
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "start_proposal").length).toBe(1));
    expect(f.calls.find((c) => c.cmd === "start_proposal")?.args).toMatchObject({ id: item.id, proposalSha256: item.proposal_sha256 });
    expect(f.calls.some((c) => c.cmd === "start_run")).toBe(false);
  });

  it("Given a registered project with no run, When you start a new conversation, Then it goes to the project", async () => {
    const { f } = mount({ lead_status: pStatus(), stream_window: win([]), new_conversation: { project_id: registered.id, generation: 2, stream: `orchestrator-${registered.id}-g2` } }, noRun());
    await screen.findByText(S.dg.empty);
    fireEvent.click(screen.getByRole("button", { name: S.dg.newConversation }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "new_conversation")?.args).toEqual({ projectId: registered.id }));
    expect(await screen.findByText(S.dg.generation(2))).toBeTruthy();
  });

  it("Given a registered project that also has a run, Then the view still talks to the project, not the run", async () => {
    const { f } = mount({ lead_status: pStatus() }, noRun({ dgRun: "20261106-2140" }));
    await screen.findByText("What is left?");
    expect(f.calls.find((c) => c.cmd === "lead_status" && !c.args?.metadataOnly)?.args).toEqual({ projectId: registered.id });
  });
});

describe("run proposals (D4: only a human starts a run)", () => {
  const card = () => screen.getByRole("article", { name: S.dg.proposal });

  it("shows the exact ask it proposed, with base and rounds, and Start sends the hash of what was shown", async () => {
    const { f } = mount({ start_proposal: { action_id: "a9", state: "started", run: {} } }, cur({ proposals: [proposal()] }));
    await screen.findByRole("log", { name: S.dg.transcript });
    expect(within(card()).getByText("Add per-key rate limits to the public API")).toBeTruthy();
    // bhishma-332 L2: the title is named as the Director-General's own wording, in the heading's name too.
    expect(within(card()).getByRole("heading", { name: `${S.dg.draftTitle}Start a run?` })).toBeTruthy();
    expect(within(card()).getByText("main")).toBeTruthy();
    expect(within(card()).getByText("2")).toBeTruthy();
    fireEvent.click(within(card()).getByRole("button", { name: S.dg.start }));
    expect(within(card()).getByRole("status").textContent).toBe(S.dg.receipt.pending);
    await waitFor(() => expect(within(card()).getByRole("status").textContent).toBe(S.dg.receipt.started));
    expect(f.calls.find((c) => c.cmd === "start_proposal")?.args).toEqual({ id: "proposal:a1", proposalSha256: "ab".repeat(32) });
  });

  it("a proposal that changed after it was shown is refused with the reason, and nothing retries by itself", async () => {
    const { f } = mount({ start_proposal: () => { throw { error: "proposal_changed" }; } }, cur({ proposals: [proposal()] }));
    await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.click(within(card()).getByRole("button", { name: S.dg.start }));
    await waitFor(() => expect(within(card()).getByRole("status").textContent).toBe(S.dg.receipt.changed));
    expect(f.calls.filter((c) => c.cmd === "start_proposal")).toHaveLength(1);
  });

  it("a lost answer reads as unknown: check before retrying", async () => {
    mount({ start_proposal: () => new Error("socket closed") }, cur({ proposals: [proposal()] }));
    await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.click(within(card()).getByRole("button", { name: S.dg.start }));
    await waitFor(() => expect(within(card()).getByRole("status").textContent).toBe(S.dg.receipt.unknown));
  });

  it("Dismiss sends dismiss_proposal; Start and Dismiss are off while one is in flight", async () => {
    let release: (v: unknown) => void = () => {};
    const { f } = mount({ dismiss_proposal: () => new Promise((r) => { release = r; }) }, cur({ proposals: [proposal()] }));
    await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.click(within(card()).getByRole("button", { name: S.dg.dismiss }));
    expect(within(card()).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).toBe("true");
    await act(async () => { release({ action_id: "a2", state: "dismissed" }); });
    expect(within(card()).getByRole("status").textContent).toBe(S.dg.receipt.dismissed);
    expect(f.calls.find((c) => c.cmd === "dismiss_proposal")?.args).toEqual({ id: "proposal:a1" });
  });

  // The plan card: the goal, then its threads by owner, before anything starts. Nothing is sent until Start.
  it("Given a plan with threads, Then it shows the goal and the threads by owner, and nothing starts until Start", async () => {
    const workers = [
      { slot: "w1", role: "backend", task: "Token bucket", account: "claude", model: null, effort: "high", source: "role_default", why: "auth" },
      { slot: "w2", role: "backend", task: "429 body", account: "claude", model: null, effort: "high", source: "role_default", why: "same path" },
      { slot: "w3", role: "docs", task: "Document it", account: "claude", model: null, effort: null, source: "dg", why: "plain writing" },
    ];
    const { f } = mount({ provider_accounts: { schema: "vajra.provider_accounts/1", accounts: [] }, provider_usage: { usage: [] }, provider_agents: {} },
      cur({ proposals: [proposal({ workers } as Partial<InboxItem>)] }));
    await screen.findByRole("log", { name: S.dg.transcript });
    expect(within(card()).getByText(S.dg.exactAsk)).toBeTruthy();
    expect(within(card()).getByText(S.dg.threadCount(3, "2 Backend, 1 Docs"))).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "start_proposal")).toBe(false);
  });

  it("Given a plan with no threads listed, Then no thread line is invented", async () => {
    mount({}, cur({ proposals: [proposal()] }));
    await screen.findByRole("log", { name: S.dg.transcript });
    expect(within(card()).queryByText(S.dg.threads)).toBeNull();
  });
});

// bhishma steer verdict M3 and M4: every Director-General message to a Run lead is a card the owner sees, with the run,
// the exact text and where it is. One no owner message asked for waits for the owner; nothing reaches the Run lead first.
describe("messages to Run leads (the Director-General passes on what you asked)", () => {
  const registered = { ...project, id: "p_01JC3H0000000000000000000A", registered: true as const };
  const pStatus = status({ project_id: registered.id, stream: `orchestrator-${registered.id}-g1`, generation: 1 });
  const relay = (o: Record<string, unknown> = {}) => ({
    action_id: "a_r1", run_id: "20261106-2140", session_id: "s1", text: "Do the docs task before the limiter.", owner_turn: "01JD0", state: "queued", reason: null, created: "", ...o,
  });
  const at = (c: Partial<Current> = {}) => cur({ project: registered, dgRun: null, ...c });

  it("Given a message it passed on, Then the card shows the run, the exact text and its state, and asks nothing of you", async () => {
    const { f } = mount({ lead_status: pStatus, relays: { relays: [relay({ state: "delivered" })] } }, at());
    const card = await screen.findByRole("article", { name: S.dg.relay.card("20261106-2140") });
    expect(within(card).getByText("Do the docs task before the limiter.")).toBeTruthy();
    expect(within(card).getByText(S.dg.relay.state.delivered)).toBeTruthy();
    expect(within(card).queryByRole("button")).toBeNull();
    expect(f.calls.find((c) => c.cmd === "relays")?.args).toEqual({ projectId: registered.id, runId: null });
  });

  // #308 review: a relay settles in the core after the chat turn ended, when nothing in the chat changes. The cards keep
  // reading while one is queued or held, and stop once none is.
  it("Given a queued one after the turn ended, When the Run lead takes it, Then the card says delivered without a new chat line", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      let state = "queued";
      const { f } = mount({ lead_status: pStatus, relays: () => ({ relays: [relay({ state })] }) }, at());
      const card = await screen.findByRole("article", { name: S.dg.relay.card("20261106-2140") });
      expect(within(card).getByText(S.dg.relay.state.queued)).toBeTruthy();
      state = "delivered";
      await act(async () => { await vi.advanceTimersByTimeAsync(RELAY_POLL_MS + 100); });
      await waitFor(() => expect(within(card).getByText(S.dg.relay.state.delivered)).toBeTruthy());
      const reads = f.calls.filter((c) => c.cmd === "relays").length;
      await act(async () => { await vi.advanceTimersByTimeAsync(RELAY_POLL_MS * 3); });
      expect(f.calls.filter((c) => c.cmd === "relays").length).toBe(reads);
    } finally {
      vi.useRealTimers();
    }
  });

  it("Given a held one after the turn ended, When its time runs out, Then Send it goes and the card says not sent", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      let held = true;
      mount({ lead_status: pStatus, relays: () => ({ relays: [relay(held ? { state: "awaiting_human_confirm", owner_turn: null } : { state: "refused", owner_turn: null, reason: "expired" })] }) }, at());
      const card = await screen.findByRole("article", { name: S.dg.relay.card("20261106-2140") });
      expect(within(card).getByRole("button", { name: S.dg.relay.send })).toBeTruthy();
      held = false;
      await act(async () => { await vi.advanceTimersByTimeAsync(RELAY_POLL_MS + 100); });
      await waitFor(() => expect(within(card).getByText(S.dg.relay.state.refused)).toBeTruthy());
      expect(within(card).queryByRole("button", { name: S.dg.relay.send })).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("Given one it expired, Then it says not delivered, never sent", async () => {
    mount({ lead_status: pStatus, relays: { relays: [relay({ state: "not_delivered", reason: "expired" })] } }, at());
    const card = await screen.findByRole("article", { name: S.dg.relay.card("20261106-2140") });
    expect(within(card).getByText(S.dg.relay.state.not_delivered)).toBeTruthy();
    expect(within(card).queryByText(S.dg.relay.state.delivered)).toBeNull();
  });

  it("Given one no message of yours asked for, Then nothing is sent until you click Send it, and Drop it sends nothing", async () => {
    const held = relay({ state: "awaiting_human_confirm", owner_turn: null });
    const { f } = mount({ lead_status: pStatus, relays: { relays: [held] }, confirm_relay: { action_id: "a_r1", state: "queued" }, cancel_relay: { action_id: "a_r1", state: "refused" } }, at());
    const card = await screen.findByRole("article", { name: S.dg.relay.card("20261106-2140") });
    expect(within(card).getByText(S.board.needsYou)).toBeTruthy();
    expect(within(card).getByText(S.dg.relay.heldHint)).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "confirm_relay" || c.cmd === "cancel_relay")).toBe(false);
    fireEvent.click(within(card).getByRole("button", { name: S.dg.relay.send }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "confirm_relay")?.args).toEqual({ actionId: "a_r1" }));
    expect(await within(card).findByText(S.dg.relay.sent)).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "cancel_relay")).toBe(false);
  });

  it("Given a held one, When you drop it, Then cancel_relay is sent and it says it reaches no one", async () => {
    const { f } = mount({ lead_status: pStatus, relays: { relays: [relay({ state: "awaiting_human_confirm", owner_turn: null })] }, cancel_relay: { action_id: "a_r1", state: "refused" } }, at());
    const card = await screen.findByRole("article", { name: S.dg.relay.card("20261106-2140") });
    fireEvent.click(within(card).getByRole("button", { name: S.dg.relay.drop }));
    await waitFor(() => expect(f.calls.find((c) => c.cmd === "cancel_relay")?.args).toEqual({ actionId: "a_r1" }));
    expect(await within(card).findByText(S.dg.relay.dropped)).toBeTruthy();
    expect(f.calls.some((c) => c.cmd === "confirm_relay")).toBe(false);
  });

  it("Given a held one the run can no longer take, Then Send it shows the core's reason and nothing is sent", async () => {
    const why = "the run has no live task worker yet; a message can go once its Run lead has started its workers";
    mount({ lead_status: pStatus, relays: { relays: [relay({ state: "awaiting_human_confirm", owner_turn: null })] }, confirm_relay: () => { throw { error: "relay_refused", detail: why }; } }, at());
    const card = await screen.findByRole("article", { name: S.dg.relay.card("20261106-2140") });
    fireEvent.click(within(card).getByRole("button", { name: S.dg.relay.send }));
    expect(await within(card).findByText(S.dg.receipt.refused(why))).toBeTruthy();
  });

  it("Given a folder that is not a project, Then no relay list is read", async () => {
    const { f } = mount({ relays: { relays: [relay()] } });
    await screen.findByRole("log", { name: S.dg.transcript });
    expect(f.calls.some((c) => c.cmd === "relays")).toBe(false);
    expect(screen.queryByRole("article", { name: S.dg.relay.card("20261106-2140") })).toBeNull();
  });
});

// The owner types a few words; the Director-General drafts the run; the owner clicks Start. The Director-General
// never starts one itself, and what was typed is never what the engine is asked.
describe("a run drafted by the Director-General", () => {
  const drafted = "Add a dark mode\n\nPlan:\n1. Add a theme token set\n2. Wire the toggle in Settings\n\nAcceptance criteria:\n- The toggle switches every screen\n- Contrast stays at 4.5:1";

  it("shows the drafted title, plan and acceptance criteria as one proposal, and only Start run starts it", async () => {
    const item = proposal({ title: "Add a dark mode", ask: drafted, body: drafted });
    const { f } = mount({ stream_window: win(["you\tdark mode", "lead\tI drafted a run for it."]), start_proposal: { action_id: "x", state: "started", run: {} } }, cur({ proposals: [item] }));
    const card = await screen.findByRole("article", { name: S.dg.proposal });
    // The three-word ask the person typed is in the transcript; the card carries the drafted run.
    expect(await screen.findByText("dark mode")).toBeTruthy();
    expect(within(card).getByRole("heading", { name: `${S.dg.draftTitle}Add a dark mode` })).toBeTruthy();
    const ask = card.querySelector(".v-prop__ask")!;
    expect(ask.textContent).toBe(drafted);
    expect(ask.textContent).toMatch(/Plan:[\s\S]*Acceptance criteria:/);
    expect(screen.getByText(S.dg.proposalLede)).toBeTruthy();
    // Reading it starts nothing.
    expect(f.calls.some((c) => /start/.test(c.cmd))).toBe(false);
    fireEvent.click(within(card).getByRole("button", { name: S.dg.start }));
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "start_proposal")).toHaveLength(1));
    expect(f.calls.find((c) => c.cmd === "start_proposal")?.args).toMatchObject({ id: item.id, proposalSha256: item.proposal_sha256 });
  });

  it("takes an ask of any length: three letters are sent as typed, with no minimum shown", async () => {
    const { f } = mount({ ask_lead: { ask_id: "k1", stream: STREAM, generation: 3 } });
    const box = composer();
    await waitFor(() => expect(box.hasAttribute("readonly")).toBe(false));
    fireEvent.change(box, { target: { value: "fix" } });
    fireEvent.click(screen.getByRole("button", { name: S.dg.send }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "ask_lead")).toBe(true));
    expect((f.calls.find((c) => c.cmd === "ask_lead")?.args as { text: string }).text).toBe("fix");
    expect(document.body.textContent).not.toMatch(/at least|characters|say a little more/i);
    expect(box.getAttribute("placeholder")).toBe(S.dg.askPlaceholder);
  });

  it("while setup is unfinished, Start run is held with the reason and the way to setup beside it; Dismiss still works", async () => {
    const item = proposal({ title: "Add a dark mode", ask: drafted });
    const { f } = mount({ dismiss_proposal: { action_id: "x", state: "done" } }, cur({ proposals: [item], setup: true, setupNext: "engine" }));
    const card = await screen.findByRole("article", { name: S.dg.proposal });
    const start = within(card).getByRole("button", { name: S.dg.start });
    expect(start.getAttribute("aria-disabled")).toBe("true");
    const why = within(card).getByText(S.dg.startNeedsSetup, { exact: false });
    expect(start.getAttribute("aria-describedby")).toBe(why.id);
    expect(within(card).getByRole("link", { name: S.dg.setup.open }).getAttribute("href")).toBe("#/p/p_1/launch?setup=1");
    fireEvent.click(start);
    expect(f.calls.some((c) => c.cmd === "start_proposal")).toBe(false);
    // The one line above the chat names the step.
    expect(screen.getByText(S.dg.setup.next.engine)).toBeTruthy();
    fireEvent.click(within(card).getByRole("button", { name: S.dg.dismiss }));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "dismiss_proposal")).toBe(true));
  });

  it("with setup done, there is no setup line and Start run is on", async () => {
    mount({}, cur({ proposals: [proposal()] }));
    const card = await screen.findByRole("article", { name: S.dg.proposal });
    expect(within(card).getByRole("button", { name: S.dg.start }).getAttribute("aria-disabled")).not.toBe("true");
    expect(screen.queryByRole("link", { name: S.dg.setup.open })).toBeNull();
  });

  it("lets a seated proposal reach its launch gate while Setup reports a classic check", async () => {
    const item = proposal({ seats_card: { max_in_flight: 1, seats: [], evidence: { seat: null, trust: "guarded" } } });
    const { f } = mount({ start_proposal: { action_id: "x", state: "done" } }, cur({ proposals: [item], setup: true, setupNext: "other" }));
    const card = await screen.findByRole("article", { name: S.dg.proposal });
    expect(screen.getByText(S.dg.setup.next.other)).toBeTruthy();
    fireEvent.click(within(card).getByRole("button", { name: S.dg.start }));
    await waitFor(() => expect(f.calls.some((call) => call.cmd === "start_proposal")).toBe(true));
  });
});

// V07: a long conversation can be read from its first turn, a page at a time, without losing the reader's place.
describe("Director-General scrollback", () => {
  const row = (seq: number, text: string) => ({ seq, text });
  const win2 = (lines: { seq: number; text: string }[], first = 1) => ({ lines, head_seq: lines[lines.length - 1]?.seq ?? 0, first_seq: first, at_start: lines[0]?.seq === first, at_end: true, gap: false });
  const tailRows = [row(101, "you\tQ101"), row(102, "lead\tA102")];
  const olderRows = [row(98, "you\tQ98"), row(99, "lead\tA99"), row(100, "tool\tRead x")];
  const stream = (from: number | null, tail = tailRows) => (from === null ? win2(tail, 98) : win2(olderRows.filter((r) => r.seq >= from && r.seq < from + 50), 98));

  it("offers earlier messages, pages them in above by seq, and keeps the turns it already showed", async () => {
    const { f } = mount({ stream_window: (a: { from: number | null }) => stream(a.from) });
    const log = await screen.findByRole("log", { name: S.dg.transcript });
    const q101 = await within(log).findByText("Q101");
    fireEvent.click(await screen.findByRole("button", { name: S.dg.showEarlier }));
    await within(log).findByText("Q98");
    const asked = f.calls.filter((c) => c.cmd === "stream_window").map((c) => c.args as { from: number | null; maxLines: number });
    // The page ends right before the oldest row held, and never starts before the oldest the core keeps.
    expect(asked.some((a) => a.from === 98 && a.maxLines === 3)).toBe(true);
    expect(log.textContent!.indexOf("Q98")).toBeLessThan(log.textContent!.indexOf("A99"));
    expect(log.textContent!.indexOf("A99")).toBeLessThan(log.textContent!.indexOf("Q101"));
    // The turn that was on screen is the same element: a stable id, not an index that shifted.
    expect(within(log).getByText("Q101")).toBe(q101);
    // Nothing earlier is left, so the control goes.
    expect(screen.queryByRole("button", { name: S.dg.showEarlier })).toBeNull();
  });

  // Review of 318: the newest window slides as the conversation grows; rows that slide out must not vanish.
  it("after paging earlier, new output that slides the window forward leaves no hole", async () => {
    let tail = tailRows;
    const { f } = mount({ stream_window: (a: { from: number | null }) => stream(a.from, tail) });
    const log = await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.click(await screen.findByRole("button", { name: S.dg.showEarlier }));
    await within(log).findByText("Q98");
    // The window now starts after 102: 101 and 102 are in neither the new window nor the older page.
    tail = [row(103, "you\tQ103"), row(104, "lead\tA104")];
    act(() => f.emit("changed", { streams: [STREAM] }));
    await within(log).findByText("Q103");
    const text = log.textContent!;
    for (const t of ["Q98", "A99", "Q101", "A102", "Q103", "A104"]) expect(text).toContain(t);
    expect(text.indexOf("A102")).toBeLessThan(text.indexOf("Q103"));
    expect(text.indexOf("Q98")).toBeLessThan(text.indexOf("Q101"));
  });

  // Review of 318, second round: the window can jump past more rows than it holds; the rows between are fetched.
  it("after paging earlier, a window that jumps ahead has the rows between it and the held rows fetched", async () => {
    const mid = [row(103, "you\tQ103"), row(104, "lead\tA104"), row(105, "you\tQ105"), row(106, "lead\tA106")];
    let tail = tailRows;
    const all = [...olderRows, ...tailRows, ...mid];
    const read = (a: { from: number | null; maxLines: number }) => (a.from === null ? win2(tail, 98) : win2(all.filter((r) => r.seq >= a.from! && r.seq < a.from! + a.maxLines), 98));
    const { f } = mount({ stream_window: read });
    const log = await screen.findByRole("log", { name: S.dg.transcript });
    fireEvent.click(await screen.findByRole("button", { name: S.dg.showEarlier }));
    await within(log).findByText("Q98");
    tail = [row(107, "you\tQ107"), row(108, "lead\tA108")];
    act(() => f.emit("changed", { streams: [STREAM] }));
    await within(log).findByText("Q107");
    const text = log.textContent!;
    for (const t of ["Q98", "Q101", "A102", "Q103", "A104", "Q105", "A106", "Q107"]) expect(text).toContain(t);
    expect(text.indexOf("A106")).toBeLessThan(text.indexOf("Q107"));
    expect(text.indexOf("A102")).toBeLessThan(text.indexOf("Q103"));
  });

  it("says when earlier messages could not be loaded, and the button stays to try again", async () => {
    let fail = true;
    mount({ stream_window: (a: { from: number | null }) => { if (a.from !== null && fail) throw { error: "boom" }; return stream(a.from); } });
    fireEvent.click(await screen.findByRole("button", { name: S.dg.showEarlier }));
    expect(await screen.findByText(S.dg.earlierFailed)).toBeTruthy();
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: S.dg.showEarlier }));
    expect(await screen.findByText("Q98")).toBeTruthy();
  });

  it("keeps what the reader was looking at where it was when older rows land above it", async () => {
    const { container } = mount({ stream_window: (a: { from: number | null }) => stream(a.from) });
    await screen.findByText("Q101");
    const pane = container.querySelector(".v-dgv__scroll") as HTMLElement;
    let top = 40;
    Object.defineProperty(pane, "scrollTop", { get: () => top, set: (v: number) => { top = v; }, configurable: true });
    // The older turns add 600 px above the reader: the column is 1000 px before and 1600 px after.
    Object.defineProperty(pane, "scrollHeight", { get: () => (document.body.textContent?.includes("Q98") ? 1600 : 1000), configurable: true });
    Object.defineProperty(pane, "clientHeight", { value: 400, configurable: true });
    // The reader scrolled up from the end to read, so nothing pins them to the bottom.
    top = 600; fireEvent.scroll(pane);
    top = 40; fireEvent.scroll(pane);
    fireEvent.click(await screen.findByRole("button", { name: S.dg.showEarlier }));
    await screen.findByText("Q98");
    expect(top).toBe(640);
  });

  it("tells a reader who is away from the bottom that there is new output, and the button takes them back", async () => {
    let tail = tailRows;
    const { container, f } = mount({ stream_window: (a: { from: number | null }) => stream(a.from, tail) });
    await screen.findByText("Q101");
    const pane = container.querySelector(".v-dgv__scroll") as HTMLElement;
    let top = 0;
    Object.defineProperty(pane, "scrollTop", { get: () => top, set: (v: number) => { top = v; }, configurable: true });
    Object.defineProperty(pane, "scrollHeight", { value: 2000, configurable: true });
    Object.defineProperty(pane, "clientHeight", { value: 400, configurable: true });
    top = 900; fireEvent.scroll(pane);
    top = 300; fireEvent.scroll(pane); // upward: the reader left the end
    expect(screen.queryByRole("button", { name: S.dg.newOutput })).toBeNull();
    tail = [...tailRows, row(103, "lead\tA103 fresh")];
    act(() => f.emit("changed", { streams: [STREAM] }));
    const jump = await screen.findByRole("button", { name: S.dg.newOutput });
    fireEvent.click(jump);
    expect(screen.queryByRole("button", { name: S.dg.newOutput })).toBeNull();
  });

  it("does not announce new output to a reader who is at the bottom", async () => {
    let tail = tailRows;
    const { f } = mount({ stream_window: (a: { from: number | null }) => stream(a.from, tail) });
    await screen.findByText("Q101");
    tail = [...tailRows, row(103, "lead\tA103 fresh")];
    act(() => f.emit("changed", { streams: [STREAM] }));
    await screen.findByText(/A103 fresh/);
    expect(screen.queryByRole("button", { name: S.dg.newOutput })).toBeNull();
  });
});
