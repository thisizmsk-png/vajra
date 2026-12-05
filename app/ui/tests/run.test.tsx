import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import { ProjectsProvider } from "../src/projects/store";
import { CurrentProject } from "../src/projects/current";
import { Run } from "../src/screens/run/Run";
import { rememberCodexLaunch } from "../src/screens/home/codexLaunch";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";
import { liveRun } from "./liveRun";

afterEach(() => {
  cleanup();
  setTransport();
  window.location.hash = "";
});

const row = (task: string, criterion: string, status: string, extra: object = {}) =>
  ({ task, title: `Task ${task}`, owner: "bhima", criterion, status, head: null, path: null, commands: null, report: null, ...extra });
const list = (rows: unknown[]) => ({ slug: "camp", stale: false, rows });
const open = async (rows: unknown[], extra: Record<string, unknown> = {}) => {
  window.location.hash = "#/run?slug=camp";
  const f = fakeIpc({ evidence_list: list(rows), ...extra });
  setTransport(f.transport);
  render(<Run />);
  await waitFor(() => expect(f.calls.some((c) => c.cmd === "evidence_list")).toBe(true));
  if (rows.length) await screen.findAllByRole("listitem");
  else await screen.findByText(S.run.none);
  return f;
};
const order = () => screen.getAllByRole("listitem").map((e) => e.textContent ?? "");

describe("Run view, Evidence (S4a, POS-1.1, US-4.3)", () => {
  it("shows a live Codex startup prompt in Review and waits for human Take over before sending keys", async () => {
    window.location.hash = "#/review?slug=camp";
    const active = liveRun();
    const message = "Codex asks: Trust this folder? To answer, choose Take over.";
    const f = fakeIpc({
      ...active,
      active_runs: { count: 1, runs: [{ ...active.active_runs.runs[0], provider: "codex" }] },
      evidence_list: list([]),
      stream_window: { lines: [{ seq: 1, text: message }], head_seq: 1, first_seq: 1, at_start: true, at_end: true, gap: false },
      take_over: { take_over: true },
      run_input: { bytes: 1 },
    });
    setTransport(f.transport);
    render(<ProjectsProvider><Run /></ProjectsProvider>);
    expect(await screen.findByText(message)).toBeTruthy();
    const take = await screen.findByRole("button", { name: S.control.takeOver });
    fireEvent.keyDown(screen.getByRole("log", { name: /read only/ }), { key: "Enter" });
    expect(f.calls.some((c) => c.cmd === "take_over" || c.cmd === "run_input")).toBe(false);
    fireEvent.click(take);
    await screen.findByRole("button", { name: S.control.handBack });
    const terminal = screen.getByRole("log");
    fireEvent.keyDown(terminal, { key: "ArrowDown" });
    fireEvent.keyDown(terminal, { key: "Enter" });
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "run_input").map((c) => c.args)).toEqual([
      { stream: "run-r1", data: "\x1b[B", paste: false },
      { stream: "run-r1", data: "\r", paste: false },
    ]));
  });

  it("retires the first-check countdown for a Codex run that stays live after the deadline", async () => {
    window.location.hash = "#/review?slug=camp&id=r1";
    const f = fakeIpc({ ...liveRun(), evidence_list: list([]), run_failures: { runs: [] } });
    setTransport(f.transport);
    const now = Date.now();
    const clock = vi.spyOn(Date, "now").mockReturnValue(now);
    rememberCodexLaunch("r1", { campaign: "camp", stream: "run-r1", cwd: "/sample", deadline: now + 60_000,
      project: null, newProject: false, draft: { repo: "/sample", ask: "update status", base: "HEAD", rounds: "2", maxInFlight: "4" } });
    try {
      render(<Run />);
      expect(screen.getByText(S.run.codexDeadline(60))).toBeTruthy();
      clock.mockReturnValue(now + 61_000);
      await waitFor(() => expect(screen.queryByText(/First session check in/)).toBeNull(), { timeout: 3000 });
      expect(screen.getByRole("button", { name: S.control.takeOver }).getAttribute("aria-disabled")).not.toBe("true");
      expect(screen.queryByText(S.run.codexEnded)).toBeNull();
    } finally {
      clock.mockRestore();
    }
  });

  it("says the project list could not be read, not to choose one in History, and retries the list", async () => {
    const ipc = fakeIpc({});
    setTransport(ipc.transport);
    render(<ProjectsProvider><Run /></ProjectsProvider>);
    expect(await screen.findByText(S.frame.loadFailed)).toBeTruthy();
    expect(screen.queryByText(S.run.pick)).toBeNull();
    const before = ipc.calls.filter((c) => c.cmd === "list_campaigns").length;
    fireEvent.click(within(screen.getByRole("alert")).getByRole("button", { name: S.states.retry }));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "list_campaigns").length).toBeGreaterThan(before));
  });

  it("titles an open run with its goal and keeps the slug on the meta line", async () => {
    window.location.hash = "#/run?slug=camp";
    setTransport(fakeIpc({ list_campaigns: { campaigns: [{ slug: "camp", goal: "Add per-key rate limiting" }] }, resume_targets: { targets: {} }, evidence_list: { rows: [] } }).transport);
    render(<ProjectsProvider><Run /></ProjectsProvider>);
    expect(await screen.findByRole("heading", { level: 1, name: "Add per-key rate limiting" })).toBeTruthy();
    expect(screen.getByText("camp").tagName).toBe("CODE");
  });

  it("clamps a long, unbroken goal to two lines and keeps all of it in the tooltip", async () => {
    const goal = `Fix ${"https://example.com/".repeat(40)}\nand then the second line`;
    window.location.hash = "#/run?slug=camp";
    setTransport(fakeIpc({ list_campaigns: { campaigns: [{ slug: "camp", goal }] }, resume_targets: { targets: {} }, evidence_list: { rows: [] } }).transport);
    render(<ProjectsProvider><Run /></ProjectsProvider>);
    const h1 = await screen.findByRole("heading", { level: 1 });
    expect(h1.getAttribute("title")).toBe(goal.trim());
    expect(h1.className).toContain("v-run__name");
    expect(h1.closest(".v-run__head")).toBeTruthy();
    const css = readFileSync(resolve(__dirname, "../src/shell.css"), "utf8");
    const rule = css.split("\n").find((l) => l.includes(".v-run__head h1.v-run__name {")) ?? "";
    for (const d of ["-webkit-line-clamp: 2", "overflow: hidden", "overflow-wrap: anywhere"]) expect(rule).toContain(d);
  });

  it("says why a run stopped when its workflow ended in error, in the run view", async () => {
    const msg = "an ask of 10+ characters is required, e.g. /vajra add a --json flag to the export command";
    // No resume target for it (a Codex run, or a folder that is gone): the failure still shows, matched on the campaign.
    await open([], { active_runs: { count: 0, runs: [] }, resume_targets: { targets: {} }, run_failures: { runs: [
      { run_id: "20261116-1840", campaign: "camp", message: msg, project: null },
      { run_id: "20261116-1700", campaign: "other", message: "not this run", project: null },
    ] } });
    await waitFor(() => expect(screen.getAllByRole("alert").map((a) => a.textContent ?? "").some((t) => t.includes(S.home.failedRun("20261116-1840")) && t.includes(msg))).toBe(true));
    expect(screen.queryByText(/not this run/)).toBeNull();
  });

  it("shows the failure the core lists for the campaign, and follows it when the list changes after a resume fails", async () => {
    const alerts = () => screen.queryAllByRole("alert").map((a) => a.textContent ?? "").join(" | ");
    let failures: { run_id: string; campaign: string; message: string; project: null }[] = []; // the core lists none: the resumed attempt succeeded or is running
    const f = await open([], { active_runs: { count: 0, runs: [] }, run_failures: () => ({ runs: failures }) });
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "run_failures")).toBe(true));
    await new Promise((r) => setTimeout(r, 50));
    expect(alerts()).not.toContain("reason");
    // The resumed attempt fails with a different message: the core now lists that attempt's failure, and it is shown.
    failures = [{ run_id: "20261116-1900", campaign: "camp", message: "second reason", project: null }];
    await act(async () => { f.emit?.("changed", null); });
    await waitFor(() => expect(alerts()).toContain("second reason"));
  });

  it("offers a button to History next to the ask to choose a run, since History has no tab", async () => {
    setTransport(fakeIpc({ list_campaigns: { campaigns: [] }, resume_targets: { targets: {} } }).transport);
    render(<ProjectsProvider><Run /></ProjectsProvider>);
    await screen.findByText(S.run.pick);
    fireEvent.click(screen.getByRole("button", { name: S.states.openHistory }));
    await waitFor(() => expect(window.location.hash).toContain("history"));
  });

  it("still asks for a choice in History when the project list was read", async () => {
    const ipc = fakeIpc({ list_campaigns: { campaigns: [] }, resume_targets: { targets: {} } });
    setTransport(ipc.transport);
    render(<ProjectsProvider><Run /></ProjectsProvider>);
    expect(await screen.findByText(S.run.pick)).toBeTruthy();
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "resume_targets")).toBe(true));
    await act(async () => { await new Promise((r) => setTimeout(r, 20)); });
    expect(screen.getByText(S.run.pick)).toBeTruthy();
    expect(screen.queryByText(S.frame.loadFailed)).toBeNull();
  });

  it("drops a response for the previous campaign that resolves after the route changed", async () => {
    let release: (v: unknown) => void = () => {};
    const slowA = new Promise((r) => { release = r; });
    window.location.hash = "#/run?slug=camp-a";
    const f = fakeIpc({
      evidence_list: (a?: Record<string, unknown>) => (a?.slug === "camp-a" ? slowA : list([row("tb", "from-B", "pass")])),
    });
    setTransport(f.transport);
    render(<Run />);
    await waitFor(() => expect(f.calls.some((c) => c.args?.slug === "camp-a")).toBe(true));
    act(() => { window.location.hash = "#/run?slug=camp-b"; });
    await screen.findByText("from-B");
    await act(async () => { release({ slug: "camp-a", stale: false, rows: [row("ta", "from-A", "fail")] }); await Promise.resolve(); });
    expect(screen.queryByText("from-A")).toBeNull();
    expect(screen.getByText("from-B")).toBeTruthy();
  });

  it("shows unchecked criteria as Checking and asks again until the core has checked them all", async () => {
    let n = 0;
    window.location.hash = "#/run?slug=camp";
    const f = fakeIpc({
      evidence_list: () => (n++ === 0
        ? { slug: "camp", stale: false, pending: 1, rows: [row("t1", "ac-1", "checking")] }
        : { slug: "camp", stale: false, pending: 0, rows: [row("t1", "ac-1", "pass")] }),
    });
    setTransport(f.transport);
    render(<Run />);
    await screen.findByText(S.run.status.checking);
    await waitFor(() => expect(screen.getAllByRole("listitem")[0].textContent).toContain(S.run.status.pass), { timeout: 4000 });
    expect(f.calls.filter((c) => c.cmd === "evidence_list")).toHaveLength(2);
  });

  it("is the run's default view and asks the core for the campaign's criteria", async () => {
    const f = await open([row("t1", "ac-1", "pass")]);
    expect(f.calls.find((c) => c.cmd === "evidence_list")?.args).toEqual({ slug: "camp" });
    expect(screen.getByRole("heading", { name: S.run.evidence })).toBeTruthy();
  });

  it("lists failing criteria first, then unverified, not run, and passing last", async () => {
    await open([row("t1", "ac-pass", "pass"), row("t2", "ac-nr", "not_run"), row("t3", "ac-un", "unverified"), row("t4", "ac-fail", "fail")]);
    const o = order();
    expect(o[0]).toContain("ac-fail");
    expect(o[1]).toContain("ac-un");
    expect(o[2]).toContain("ac-nr");
    expect(o[3]).toContain("ac-pass");
  });

  it("states every status as text", async () => {
    await open([row("t1", "a", "pass"), row("t2", "b", "fail"), row("t3", "c", "not_run"), row("t4", "d", "unverified")]);
    const text = order().join(" ");
    for (const s of [S.run.status.pass, S.run.status.fail, S.run.status.not_run, S.run.status.unverified]) expect(text).toContain(s);
  });

  it("never shows a green summary while any criterion is not a pass", async () => {
    await open([row("t1", "a", "pass"), row("t2", "b", "unverified")]);
    expect(screen.queryByText(S.run.allPass)).toBeNull();
    expect(screen.getByText(S.run.countSentence(1, 2, 0, 0)).closest(".v-badge--success")).toBeNull();
  });

  // P-08 / V-08: the evidence is the page.
  it("puts the evidence directly under the title, before the proof, the tasks and the record", async () => {
    await open([row("t1", "a", "pass")], {});
    const evidence = screen.getByRole("list", { name: S.run.criteria });
    const title = screen.getByRole("heading", { level: 1 });
    const proof = screen.getByRole("heading", { name: S.run.proof.title });
    expect(title.compareDocumentPosition(evidence) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(evidence.compareDocumentPosition(proof) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("says in one sentence how many pass, fail, are stale and are not yet proven", () => {
    expect(S.run.countSentence(2, 5, 1, 1)).toBe("2 of 5 criteria pass, 1 failing, 1 stale, 1 not yet proven");
    expect(S.run.countSentence(2, 5, 0, 0)).toBe("2 of 5 criteria pass, 3 not yet proven");
  });

  it("lists failing rows first, then stale ones, and the passes last", async () => {
    await open([row("t1", "a-pass", "pass"), row("t2", "b-nr", "not_run"), row("t3", "c-stale", "stale"), row("t4", "d-fail", "fail")]);
    expect(order().map((t) => ["d-fail", "c-stale", "b-nr", "a-pass"].find((c) => t.startsWith(c)))).toEqual(["d-fail", "c-stale", "b-nr", "a-pass"]);
  });

  it("a failing row shows the command that failed, not the passing one recorded before it", async () => {
    await open(
      [row("t2", "ac-2", "fail", { head: "a".repeat(40), path: "/e.json", commands: 2 })],
      detail([{ cmd: "npm run build", exit_code: 0, passed: true, output_tail: null }, { cmd: "npm test", exit_code: 1, passed: false, output_tail: "FAIL" }]),
    );
    const li = screen.getByRole("listitem");
    await waitFor(() => expect(li.textContent).toContain("npm test"));
    expect(li.textContent).toContain(S.run.exit(1));
    expect(li.textContent).not.toContain("npm run build");
    expect(li.textContent).toContain(S.run.moreCommands(1));
  });

  it("a passing row still shows its first command", async () => {
    await open(
      [row("t2", "ac-2", "pass", { head: "a".repeat(40), path: "/e.json", commands: 2 })],
      detail([{ cmd: "npm run build", exit_code: 0, passed: true, output_tail: null }, { cmd: "npm test", exit_code: 0, passed: true, output_tail: null }]),
    );
    const li = screen.getByRole("listitem");
    await waitFor(() => expect(li.textContent).toContain("npm run build"));
  });

  it("opens a row's detail inside that row, not under the list", async () => {
    await open([row("t1", "ac-1", "pass", { head: "a".repeat(40), path: "/e.json", commands: 1 }), row("t2", "ac-2", "fail")], detail([{ cmd: "npm test", exit_code: 0, passed: true, output_tail: null }]));
    const first = screen.getAllByRole("listitem").find((e) => e.textContent?.includes("ac-2"))!;
    fireEvent.click(within(first).getAllByRole("button")[0]);
    expect(within(first).getByRole("group", { name: S.run.detail })).toBeTruthy();
    expect(first.getAttribute("class")).toContain("v-run__row");
  });

  // V-07: Review is not empty while the project has a run.
  it("opens on the project's current run when the link names none", async () => {
    window.location.hash = "#/run";
    const f = fakeIpc({ evidence_list: list([row("t1", "ac-1", "fail")]) });
    setTransport(f.transport);
    render(<CurrentProject.Provider value={{ project: null, campaigns: [], focus: "camp", runId: null }}><Run /></CurrentProject.Provider>);
    expect(await screen.findByRole("list", { name: S.run.criteria })).toBeTruthy();
    expect(screen.queryByText(S.run.emptyTitle)).toBeNull();
    expect(f.calls.some((c) => c.cmd === "evidence_list" && (c.args as { slug?: string } | undefined)?.slug === "camp")).toBe(true);
  });

  it("keeps Tokens and the run log below the evidence, closed, and mounts the log only when opened", async () => {
    window.location.hash = "#/run?slug=camp";
    setTransport(fakeIpc({
      run_overview: overview({ run_id: "20261116-0900" }), evidence_list: list([row("t1", "a", "pass")]),
      evidence_approval: { state: "none" }, run_proof: new Error("x"), run_log_since: { entries: [], head_seq: 0 }, active_runs: { count: 0, runs: [] },
    }).transport);
    render(<Run />);
    const summary = await screen.findByText(S.run.recordSummary);
    const rec = summary.closest("details")!;
    expect(rec.hasAttribute("open")).toBe(false);
    // Closed: no log (a virtual list mounted in a hidden box cannot scroll, and would stay blank when opened).
    expect(screen.queryByText(S.run.log.title)).toBeNull();
    fireEvent.click(summary);
    rec.dispatchEvent(new Event("toggle")); // jsdom does not fire toggle on its own
    expect(await screen.findByText(S.run.log.title)).toBeTruthy();
  });

  it("shows the all-pass summary only when every criterion passes", async () => {
    await open([row("t1", "a", "pass"), row("t2", "b", "pass")]);
    expect(screen.getByText(S.run.allPass).closest(".v-badge--success")).toBeTruthy();
  });

  it("a campaign with no tasks has nothing to pass and no green badge", async () => {
    await open([]);
    expect(screen.queryByText(S.run.allPass)).toBeNull();
    expect(screen.getByText(S.run.none)).toBeTruthy();
  });

  const detail = (commands: unknown[], notes: string | null = null, truncated = false) => ({ evidence_detail: { task: "t2", commands, notes, truncated } });

  it("selecting a row shows its proof: commit, evidence file, each recorded command with its exit code, report", async () => {
    const f = await open(
      [row("t2", "ac-2", "unverified", { head: "a".repeat(40), path: "/camp/evidence/e.json", commands: 2, report: "tests red" })],
      detail([
        { cmd: "npm test", exit_code: 1, passed: false, output_tail: "FAIL src/a.test.ts" },
        { cmd: "tsc --noEmit", exit_code: 0, passed: true, output_tail: null },
      ], "verifier: two tests red"),
    );
    fireEvent.click(within(screen.getByRole("listitem")).getAllByRole("button")[0]);
    const d = await screen.findByRole("group", { name: S.run.detail });
    await waitFor(() => expect(d.textContent).toContain("npm test"));
    for (const t of ["aaaaaaa", "/camp/evidence/e.json", "tests red", "t2", S.run.exit(1), S.run.exit(0), "tsc --noEmit", "FAIL src/a.test.ts", "verifier: two tests red"]) expect(d.textContent).toContain(t);
    expect(f.calls.find((c) => c.cmd === "evidence_detail")?.args).toEqual({ slug: "camp", taskId: "t2" });
  });

  // AC-4.3.1: a pass lists its command, exit 0, evidence path and commit in the row itself, with no click.
  it("a passing row shows command, exit 0, evidence file and commit without opening it, and copies the full commit", async () => {
    const writeText = vi.fn();
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const head = "0123456789abcdef0123456789abcdef01234567";
    await open(
      [row("t2", "ac-2", "pass", { head, path: "/camp/evidence/e.json", commands: 2 })],
      detail([{ cmd: "npm test", exit_code: 0, passed: true, output_tail: "long output" }, { cmd: "tsc", exit_code: 0, passed: true, output_tail: null }]),
    );
    const li = screen.getByRole("listitem");
    await waitFor(() => expect(li.textContent).toContain("npm test"));
    for (const t of [S.run.exit(0), "/camp/evidence/e.json", head.slice(0, 7), S.run.moreCommands(1)]) expect(li.textContent).toContain(t);
    expect(li.textContent).not.toContain("long output"); // long output stays in the details
    fireEvent.click(within(li).getByRole("button", { name: S.run.copyCommitOf("ac-2") }));
    expect(writeText).toHaveBeenCalledWith(head);
    expect(screen.queryByRole("group", { name: S.run.detail })).toBeNull();
  });

  it("pins an evidence row to the list's width, so its proof line cannot push the Pass badge out of view", () => {
    // The virtual list sizes a row to its content (max-content); jsdom cannot measure it, so the rule is held at its source.
    const css = readFileSync(resolve(__dirname, "../src/shell.css"), "utf8");
    expect(css).toContain(".v-vrow:has(> :is(.v-run__task, .v-run__row)) { width: 100%; }");
    expect(css).toMatch(/\.v-run__proof \{[^}]*overflow: hidden/);
  });

  it("shows who wrote the criterion's task and copies the literal command", async () => {
    const writeText = vi.fn();
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await open(
      [row("t2", "ac-2", "fail", { head: "a".repeat(40), path: "/camp/evidence/e.json", owner: "bhima" })],
      detail([{ cmd: "pytest -k large", exit_code: 1, passed: false, output_tail: null }]),
    );
    fireEvent.click(within(screen.getByRole("listitem")).getAllByRole("button")[0]);
    const d = await screen.findByRole("group", { name: S.run.detail });
    expect(d.textContent).toContain("bhima");
    fireEvent.click(await within(d).findByRole("button", { name: S.crew.copy(S.run.copyWhat) }));
    expect(writeText).toHaveBeenCalledWith("pytest -k large");
  });

  it("keeps the detail on the criterion the user chose when a status change reorders the list", async () => {
    let n = 0;
    window.location.hash = "#/run?slug=camp";
    const first = [row("t1", "ac-a", "checking"), row("t2", "ac-b", "checking")];
    const second = [row("t1", "ac-a", "pass"), row("t2", "ac-b", "fail")]; // ac-b now sorts above ac-a
    const f = fakeIpc({
      evidence_list: () => ({ slug: "camp", stale: false, pending: n++ === 0 ? 2 : 0, rows: n === 1 ? first : second }),
      evidence_detail: { task: "t1", commands: [], notes: null, truncated: false },
    });
    setTransport(f.transport);
    render(<Run />);
    await screen.findAllByRole("listitem");
    fireEvent.click(within(screen.getAllByRole("listitem").find((e) => e.textContent?.includes("ac-a"))!).getAllByRole("button")[0]);
    await waitFor(() => expect(screen.getByRole("group", { name: S.run.detail }).textContent).toContain("ac-a"));
    await waitFor(() => expect(screen.getAllByRole("listitem")[0].textContent).toContain("ac-b"), { timeout: 4000 });
    expect(screen.getByRole("group", { name: S.run.detail }).textContent).toContain("ac-a");
    expect(screen.getByRole("group", { name: S.run.detail }).textContent).not.toContain("ac-b");
  });

  it("shows command output as inert text, never as markup", async () => {
    await open(
      [row("t2", "ac-2", "fail", { head: "a".repeat(40), path: "/camp/evidence/e.json", commands: 1 })],
      detail([{ cmd: "<img src=x onerror=alert(1)>", exit_code: 2, passed: false, output_tail: "<script>window.__pwned=1</script>" }]),
    );
    fireEvent.click(within(screen.getByRole("listitem")).getAllByRole("button")[0]);
    const d = await screen.findByRole("group", { name: S.run.detail });
    await waitFor(() => expect(d.textContent).toContain("<script>window.__pwned=1</script>"));
    expect(d.querySelector("script, img")).toBeNull();
    expect((window as unknown as { __pwned?: number }).__pwned).toBeUndefined();
  });

  it("says so when the commands cannot be read or the evidence file is too large", async () => {
    await open([row("t2", "ac-2", "fail", { head: "a".repeat(40), path: "/camp/evidence/e.json" })], { evidence_detail: new Error("boom") });
    fireEvent.click(within(screen.getByRole("listitem")).getAllByRole("button")[0]);
    expect((await screen.findByRole("group", { name: S.run.detail })).textContent).toContain("");
    await waitFor(() => expect(screen.getByRole("group", { name: S.run.detail }).textContent).toContain(S.run.detailFailed));
    cleanup();
    await open([row("t2", "ac-2", "fail", { head: "a".repeat(40), path: "/camp/evidence/e.json" })], detail([], null, true));
    fireEvent.click(within(screen.getByRole("listitem")).getAllByRole("button")[0]);
    await waitFor(() => expect(screen.getByRole("group", { name: S.run.detail }).textContent).toContain(S.run.detailTruncated));
  });

  it("a criterion without evidence says no evidence, never pass", async () => {
    await open([row("t1", "ac-1", "not_run")]);
    fireEvent.click(within(screen.getByRole("listitem")).getAllByRole("button")[0]);
    expect((await screen.findByRole("group", { name: S.run.detail })).textContent).toContain(S.run.noEvidence);
  });

  it("renders only the rows in view for 2,000 criteria", async () => {
    await open(Array.from({ length: 2000 }, (_, i) => row(`t${i}`, `ac-${i}`, i === 0 ? "fail" : "pass")));
    expect(screen.getAllByRole("listitem").length).toBeLessThan(60);
    expect(screen.getByText(S.run.countSentence(1999, 2000, 1, 0))).toBeTruthy();
  });

  it("shows a read error as an alert and keeps the page", async () => {
    window.location.hash = "#/run?slug=camp";
    setTransport(fakeIpc({ evidence_list: new Error("x"), run_overview: overview() }).transport);
    render(<Run />);
    // The proof (no `run_proof` in this fake) is its own alert; the evidence error is this one.
    expect(await screen.findByText(new RegExp(S.run.failed))).toBeTruthy();
    expect(screen.getAllByRole("alert").length).toBeGreaterThan(0);
  });

  it("asks for a campaign when none is chosen", async () => {
    window.location.hash = "#/run";
    const f = fakeIpc({});
    setTransport(f.transport);
    render(<Run />);
    expect(await screen.findByText(S.run.pick)).toBeTruthy();
    await waitFor(() => expect(f.calls).toHaveLength(0));
  });
});

const phases = (current: string, extra: Record<string, unknown> = {}) =>
  ["Understand", "Plan", "Execute", "Verify", "Fix", "Deliver"].map((name, i, all) => {
    const at = all.indexOf(current);
    return { name, state: i < at ? "done" : i === at ? "current" : "pending", ...(name === "Fix" ? extra : {}) };
  });
const gtask = (local: string, wave: number, status = "pending", deps: string[] = []) =>
  ({ id: `r1.${local}`, local, title: `Title ${local}`, owner: "Backend", status, deps, wave });
const overview = (over: Record<string, unknown> = {}) => ({
  slug: "camp", run_id: "r1", stale: false,
  timeline: { phases: phases("Execute"), current: "Execute", status: "active" },
  graph: { tasks: [gtask("t1", 0, "closed"), gtask("t2", 1, "in_progress", ["r1.t1"])], waves: 2 },
  ...over,
});

describe("Run view, timeline and task graph (S4c, US-4.1, US-4.2)", () => {
  const openOverview = async (o: unknown) => {
    window.location.hash = "#/run?slug=camp";
    const f = fakeIpc({ evidence_list: list([]), run_overview: o });
    setTransport(f.transport);
    render(<Run />);
    await screen.findByRole("list", { name: S.run.graph });
    return f;
  };

  it("marks exactly one phase current and states every phase as text (AC-4.1.1)", async () => {
    await openOverview(overview());
    const items = within(screen.getByRole("list", { name: S.run.timeline })).getAllByRole("listitem");
    expect(items).toHaveLength(6);
    expect(items.filter((i) => i.getAttribute("aria-current") === "step")).toHaveLength(1);
    expect(items[2].textContent).toContain(S.run.phaseState.current);
    expect(items[0].textContent).toContain(S.run.phaseState.done);
    expect(items[5].textContent).toContain(S.run.phaseState.pending);
  });

  // F-G2-4 / F-G2-5: the first seconds of a run, before it has a run id, tasks or a campaign record.
  it("early in a run (no run id yet): no approval card, no log, no read errors, and Evidence and Proof say not ready", async () => {
    window.location.hash = "#/run?slug=camp";
    const notFound = (detail: string) => () => { throw { error: "not_found", detail }; };
    const f = fakeIpc({
      run_overview: overview({ run_id: "", graph: { tasks: [], waves: 0 } }),
      // The app started this run and it is still active: that is what makes not_found mean "not yet".
      active_runs: { count: 1, runs: [{ run_id: "20261116-0900", campaign: "camp", stream: "s", session_id: "u" }] },
      evidence_list: notFound("no tasks for this campaign"),
      run_proof: notFound("campaign.json unreadable"),
      // What the real core answers to an empty id; none of these may be asked.
      evidence_approval: () => { throw { error: "invalid_args", detail: "run_id: not a run id" }; },
      run_log_since: () => { throw { error: "invalid_args", detail: "not a run id" }; },
    });
    setTransport(f.transport);
    render(<Run />);
    await screen.findByText(S.run.notReady);
    await screen.findByText(S.run.proof.notReady);
    expect(f.calls.some((c) => c.cmd === "evidence_approval")).toBe(false);
    expect(f.calls.some((c) => c.cmd === "run_log_since")).toBe(false);
    expect(screen.queryByText(S.run.approval.title)).toBeNull();
    expect(screen.queryByText(S.run.failed, { exact: false })).toBeNull();
    expect(screen.queryByText(S.run.proof.failed, { exact: false })).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  // Review of #281: not_found also means "unknown campaign". Only a run the app is still starting reads as not ready.
  it("an unknown or stale campaign keeps its read errors: not_found is not 'not ready' unless the run is still starting", async () => {
    window.location.hash = "#/run?slug=gone";
    const notFound = (detail: string) => () => { throw { error: "not_found", detail }; };
    const f = fakeIpc({
      run_overview: overview({ run_id: "", graph: { tasks: [], waves: 0 } }),
      active_runs: { count: 0, runs: [] },
      evidence_list: notFound("no tasks for this campaign"),
      run_proof: notFound("campaign.json unreadable"),
    });
    setTransport(f.transport);
    render(<Run />);
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "active_runs")).toBe(true));
    expect(await screen.findByText(/Could not read the evidence/)).toBeTruthy();
    expect(await screen.findByText(/Could not read the run's proof/)).toBeTruthy();
    expect(screen.queryByText(S.run.notReady)).toBeNull();
    expect(screen.queryByText(S.run.proof.notReady)).toBeNull();
  });

  // Review of #281 (MUST): active_runs answers AFTER the evidence and proof calls; no alert may ever appear for a run that is starting.
  it("a starting run never flashes the read-error alert, even when active_runs answers after the evidence call", async () => {
    window.location.hash = "#/run?slug=camp";
    const notFound = (detail: string) => () => { throw { error: "not_found", detail }; };
    let release: (v: unknown) => void = () => undefined;
    const active = new Promise((r) => { release = r; });
    const f = fakeIpc({
      run_overview: overview({ run_id: "", graph: { tasks: [], waves: 0 } }),
      active_runs: () => active,
      evidence_list: notFound("no tasks for this campaign"),
      run_proof: notFound("campaign.json unreadable"),
    });
    setTransport(f.transport);
    const seen: number[] = [];
    const obs = new MutationObserver(() => seen.push(screen.queryAllByRole("alert").length));
    obs.observe(document.body, { childList: true, subtree: true });
    render(<Run />);
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "evidence_list")).toBe(true));
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "run_proof")).toBe(true));
    await screen.findByText(S.run.notReady);
    expect(screen.queryAllByRole("alert")).toHaveLength(0);
    await act(async () => { release({ count: 1, runs: [{ run_id: "20261116-0900", campaign: "camp", stream: "s", session_id: "u" }] }); await new Promise((r) => setTimeout(r, 30)); });
    obs.disconnect();
    expect(screen.queryAllByRole("alert")).toHaveLength(0);
    expect(screen.getByText(S.run.notReady)).toBeTruthy();
    expect(Math.max(0, ...seen)).toBe(0);
  });

  // Review of #281: a failed active-runs lookup is not proof the campaign is not starting.
  it("a failed active-runs lookup leaves a not-found read as not ready, never as an alert", async () => {
    window.location.hash = "#/run?slug=camp";
    const notFound = (detail: string) => () => { throw { error: "not_found", detail }; };
    const f = fakeIpc({
      run_overview: overview({ run_id: "", graph: { tasks: [], waves: 0 } }),
      active_runs: () => { throw new Error("no core"); },
      evidence_list: notFound("no tasks for this campaign"),
      run_proof: notFound("campaign.json unreadable"),
    });
    setTransport(f.transport);
    render(<Run />);
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "active_runs")).toBe(true));
    await screen.findByText(S.run.notReady);
    await act(async () => { await new Promise((r) => setTimeout(r, 30)); });
    expect(screen.queryAllByRole("alert")).toHaveLength(0);
    expect(screen.getByText(S.run.proof.notReady)).toBeTruthy();
  });

  // Red team M2: the approval card and the log must not share a key.
  it("the approval card and the run log are not rendered twice, and React sees no duplicate key", async () => {
    window.location.hash = "#/run?slug=camp";
    const warn = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const f = fakeIpc({
      run_overview: overview({ run_id: "20261116-0900" }),
      evidence_list: list([]),
      evidence_approval: { state: "none" },
      run_proof: new Error("x"),
      run_log_since: { entries: [], head_seq: 0 },
      active_runs: { count: 0, runs: [] },
    });
    setTransport(f.transport);
    const { rerender } = render(<Run />);
    const summary = await screen.findByText(S.run.recordSummary);
    fireEvent.click(summary);
    summary.closest("details")!.dispatchEvent(new Event("toggle")); // jsdom does not fire toggle on its own
    await screen.findByText(S.run.log.title);
    rerender(<Run />);
    expect(screen.getAllByText(S.run.log.title)).toHaveLength(1);
    expect(warn.mock.calls.some((c) => String(c[0]).includes("same key"))).toBe(false);
    warn.mockRestore();
  });

  // Red team M3: with the core down, a worded error and a way to retry, not "unexpected error".
  it("with the core down, Evidence and Proof say the core did not answer and offer Try again", async () => {
    window.location.hash = "#/run?slug=camp";
    const down = () => { throw new Error("no core"); };
    const f = fakeIpc({ run_overview: overview({ run_id: "" }), evidence_list: down, run_proof: down, active_runs: { count: 0, runs: [] } });
    setTransport(f.transport);
    render(<Run />);
    const retries = await screen.findAllByRole("button", { name: S.states.retry });
    expect(retries.length).toBeGreaterThanOrEqual(2);
    expect((await screen.findAllByText(S.states.noAnswer, { exact: false })).length).toBeGreaterThanOrEqual(2);
    expect(screen.queryByText(/unexpected error/i)).toBeNull();
    const count = (cmd: string) => f.calls.filter((c) => c.cmd === cmd).length;
    const [ev, pr] = [count("evidence_list"), count("run_proof")];
    for (const b of retries) fireEvent.click(b);
    await waitFor(() => { expect(count("evidence_list")).toBeGreaterThan(ev); expect(count("run_proof")).toBeGreaterThan(pr); });
  });

  it("with a run id it asks for the approval and the log, once each", async () => {
    window.location.hash = "#/run?slug=camp";
    const f = fakeIpc({
      run_overview: overview({ run_id: "20261116-0900" }),
      evidence_list: list([]),
      evidence_approval: { state: "none" },
      run_proof: new Error("x"),
      run_log_since: { entries: [], head_seq: 0 },
    });
    setTransport(f.transport);
    render(<Run />);
    await waitFor(() => expect(f.calls.some((c) => c.cmd === "evidence_approval")).toBe(true));
    expect(f.calls.filter((c) => c.cmd === "evidence_approval").every((c) => c.args?.runId === "20261116-0900")).toBe(true);
  });

  it("shows the Fix round, with the limit only when it is known (AC-4.1.2)", async () => {
    await openOverview(overview({ timeline: { phases: phases("Fix", { round: 2, max_rounds: null }), current: "Fix", status: "active" } }));
    expect(screen.getByText(/round 2$/)).toBeTruthy();
    expect(screen.queryByText(/round 2 of/)).toBeNull();
    cleanup();
    await openOverview(overview({ timeline: { phases: phases("Fix", { round: 3, max_rounds: 3 }), current: "Fix", status: "need_input" } }));
    expect(screen.getByText(/round 3 of 3/)).toBeTruthy();
    expect(screen.getAllByText(S.run.runStatus.need_input)[0]).toBeTruthy();
  });

  it("shows each way a run ends as text", async () => {
    for (const status of ["done", "need_input", "rejected"] as const) {
      await openOverview(overview({ timeline: { phases: phases("Verify"), current: "Verify", status } }));
      expect(screen.getAllByText(S.run.runStatus[status])[0]).toBeTruthy();
      cleanup();
    }
  });

  it("lists tasks with wave, owner role, status text and what each waits for (AC-4.2.1)", async () => {
    await openOverview(overview());
    const rows = within(screen.getByRole("list", { name: S.run.graph })).getAllByRole("listitem");
    expect(rows[1].textContent).toContain(S.run.wave(1));
    expect(rows[1].textContent).toContain("Backend");
    expect(rows[1].textContent).toContain(S.status.in_progress);
    expect(rows[1].textContent).toContain(`${S.run.waitsFor} t1`);
  });

  it("words every task status in one casing, and keeps a cell for 'waits for' on every row so columns line up", async () => {
    await openOverview(overview({ graph: { tasks: [gtask("t1", 0, "ready"), gtask("t2", 1, "question", ["r1.t1"]), gtask("t3", 1, "pending"), gtask("t4", 1, "odd_new_state")], waves: 2 } }));
    const rows = within(screen.getByRole("list", { name: S.run.graph })).getAllByRole("listitem");
    // The same shape and word as the project column and History: StatusDot, never a pill.
    expect(rows.map((r) => r.querySelector(".v-status-dot")?.textContent)).toEqual([S.status.ready, S.status.question, S.status.pending, "odd_new_state"]);
    expect(rows.map((r) => r.querySelector(".v-status-dot")?.className.match(/v-status--\w+/)?.[0])).toEqual(["v-status--ready", "v-status--question", "v-status--pending", "v-status--unknown"]);
    expect(rows.some((r) => r.querySelector(".v-badge"))).toBe(false);
    // Wave, task, who, status, waits for, Open: the same six cells whether or not the task waits for anything.
    expect(rows.map((r) => r.children.length)).toEqual([6, 6, 6, 6]);
    expect(rows[0].children[4].textContent).toBe("");
    expect(rows[1].children[4].textContent).toBe(`${S.run.waitsFor} t1`);
  });

  it("cuts a long 'waits for' list inside its own cell and keeps the whole list in the tooltip", async () => {
    const deps = ["r1.t1", "r1.t2", "r1.t3", "r1.t4", "r1.t5", "r1.t6", "r1.t7"];
    await openOverview(overview({ graph: { tasks: [gtask("t1", 0, "ready"), gtask("t8", 1, "pending", deps)], waves: 2 } }));
    const rows = within(screen.getByRole("list", { name: S.run.graph })).getAllByRole("listitem");
    const cell = rows[1].children[4];
    // The class carries the ellipsis rule (see the stylesheet check below); without it the text paints over the Open button.
    expect(cell.className).toBe("v-run__deps");
    expect(cell.getAttribute("title")).toBe(`${S.run.waitsFor} t1, t2, t3, t4, t5, t6, t7`);
    expect(rows[0].children[4].className).toBe("v-run__deps");
    expect(rows[0].children[4].hasAttribute("title")).toBe(false);
    const css = readFileSync(resolve(__dirname, "../src/shell.css"), "utf8");
    const rule = css.split("\n").find((l) => l.includes(".v-run__deps")) ?? "";
    expect(rule).toContain("overflow: hidden");
    expect(rule).toContain("text-overflow: ellipsis");
    expect(rule).toContain("white-space: nowrap");
  });

  it("sets the page title clear of the Progress heading, so the two do not read as one title", async () => {
    await openOverview(overview());
    const title = screen.getByRole("heading", { level: 1, name: S.run.title });
    expect(title.className).toContain("v-run__name");
    // The gap comes from the header that holds the title and its meta line, not from the title itself.
    expect(title.parentElement?.className).toBe("v-run__head");
    expect(screen.getByRole("heading", { level: 2, name: S.run.timeline })).toBeTruthy();
    const css = readFileSync(resolve(__dirname, "../src/shell.css"), "utf8");
    expect(css).not.toMatch(/^h1\.v-run__name\s*\{/m);
    const rule = css.split("\n").find((l) => l.startsWith(".v-run__head {")) ?? "";
    expect(rule).toContain("margin-bottom: var(--space-xl)");
  });

  it("renders only the rows in view for 200 tasks (AC-4.2.2)", async () => {
    const tasks = Array.from({ length: 200 }, (_, i) => gtask(`t${i}`, i, "pending", i ? [`r1.t${i - 1}`] : []));
    await openOverview(overview({ graph: { tasks, waves: 200 } }));
    expect(screen.getAllByRole("listitem").length).toBeLessThan(60);
  });

  it("Enter on a task opens that worker in the Crew view (AC-4.2.3)", async () => {
    await openOverview(overview());
    const row = within(screen.getByRole("list", { name: S.run.graph })).getAllByRole("listitem")[1];
    fireEvent.keyDown(row, { key: "Enter" });
    expect(window.location.hash).toContain("#/crew");
    const q = new URLSearchParams(window.location.hash.split("?")[1]);
    expect(Object.fromEntries(q)).toEqual({ slug: "camp", id: "r1", focus: "task:t2" });
  });

  it("says so when no tasks are planned, and shows an error when the overview cannot be read", async () => {
    window.location.hash = "#/run?slug=camp";
    setTransport(fakeIpc({ evidence_list: list([]), run_overview: overview({ graph: { tasks: [], waves: 0 } }) }).transport);
    render(<Run />);
    expect(await screen.findByText(S.run.graphEmpty)).toBeTruthy();
    cleanup();
    setTransport(fakeIpc({ evidence_list: list([]), run_overview: new Error("x") }).transport);
    render(<Run />);
    expect(await screen.findByText(S.run.overviewFailed)).toBeTruthy();
  });
});

describe("Run view: an older answer for the same campaign never lands over a newer one", () => {
  it("Given two evidence loads of one campaign, When the older answers last, Then the newer rows stay", async () => {
    let n = 0;
    let answerOld: (v: unknown) => void = () => {};
    window.location.hash = "#/run?slug=camp";
    const f = fakeIpc({
      evidence_list: () => (++n === 1 ? new Promise((r) => { answerOld = r; }) : list([row("t1", "newer", "pass")])),
      run_overview: overview(),
    });
    setTransport(f.transport);
    render(<Run />);
    await waitFor(() => expect(n).toBe(1));
    act(() => { f.emit("changed", {}); });
    expect(await screen.findByText("newer")).toBeTruthy();
    await act(async () => { answerOld(list([row("t1", "older", "fail")])); });
    expect(screen.getByText("newer")).toBeTruthy();
    expect(screen.queryByText("older")).toBeNull();
  });

  it("Given two overview loads of one campaign, When the older one fails last, Then no failure replaces the newer overview", async () => {
    let n = 0;
    let failOld: (e: unknown) => void = () => {};
    window.location.hash = "#/run?slug=camp";
    const f = fakeIpc({
      evidence_list: list([]),
      run_overview: () => (++n === 1 ? new Promise((_, reject) => { failOld = reject; }) : overview()),
    });
    setTransport(f.transport);
    render(<Run />);
    await waitFor(() => expect(n).toBe(1));
    act(() => { f.emit("changed", {}); });
    await waitFor(() => expect(n).toBe(2));
    await act(async () => { await Promise.resolve(); });
    await act(async () => { failOld({ error: "io" }); });
    expect(screen.queryByText(S.run.overviewFailed)).toBeNull();
  });
});
