import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import type { ImportScan } from "../src/ipc";
import { CONFIRM_BATCH, ImportWorktrees } from "../src/shell/ImportWorktrees";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

// jsdom has no modal dialog: model showModal/close the way browsers do.
beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) { this.removeAttribute("open"); };
});
afterEach(() => {
  cleanup();
  setTransport();
});

const T = S.frame.importer;
const S1 = "0f8fad5b-d9cb-469f-a165-70867728950e";
const S2 = "1a8fad5b-d9cb-469f-a165-70867728950f";
const now = Math.floor(Date.now() / 1000);

const SCAN: ImportScan = {
  layout: { git: "recognised", transcripts: "recognised" },
  truncated: false,
  repos: [{
    root: "/Users/me/Development/alpha", name: "alpha", project: false, layout: "recognised", last_activity: now - 60,
    worktrees: [
      { path: "/Users/me/Development/alpha", branch: "main", detached: false, main: true, last_activity: now - 3600, sessions: [
        { session_id: S2, cwd: "/Users/me/Development/alpha", started: "2026-11-20T09:00:00Z", last_activity: now - 7200, known: true },
      ] },
      { path: "/Users/me/Development/alpha-feat", branch: "feat", detached: false, main: false, last_activity: now - 60, sessions: [
        { session_id: S1, cwd: "/Users/me/Development/alpha-feat", started: "2026-11-20T09:00:00Z", last_activity: now - 120, known: false },
      ] },
    ],
  }],
};

function boot(scan: unknown = SCAN, confirm: (a?: Record<string, unknown>) => unknown = (a) => ({ results: (a!.items as unknown[]).map(() => ({ outcome: "created" })) })) {
  const f = fakeIpc({ import_scan: scan, import_confirm: confirm });
  setTransport(f.transport);
  const props = { onClose: vi.fn(), onImported: vi.fn(), onAddByPath: vi.fn() };
  render(<ImportWorktrees open {...props} />);
  return { f, props };
}

const confirms = (f: ReturnType<typeof fakeIpc>) => f.calls.filter((c) => c.cmd === "import_confirm");

describe("Import existing worktrees", () => {
  it("lists repos, worktrees and sessions with path, branch and last activity, and selects none (AC-1.4.1)", async () => {
    const { f } = boot();
    await screen.findByRole("region", { name: "alpha" });
    expect(screen.getAllByText("/Users/me/Development/alpha-feat").length).toBeGreaterThan(0);
    expect(screen.getByText(/feat · Active/)).toBeTruthy();
    expect(screen.getByText(/main · Active/)).toBeTruthy();
    expect(screen.getByText(T.session(S1))).toBeTruthy();
    const boxes = screen.getAllByRole("checkbox") as HTMLInputElement[];
    expect(boxes.length).toBe(4);
    expect(boxes.every((b) => !b.checked)).toBe(true);
    // A session already in the app's index cannot be picked again.
    expect((screen.getByRole("checkbox", { name: T.selectLabel(`${T.session(S2)}, /Users/me/Development/alpha`) }) as HTMLInputElement).disabled).toBe(true);
    expect(screen.getByText(T.known)).toBeTruthy();
    const review = screen.getByRole("button", { name: T.review(0) });
    expect(review.getAttribute("aria-disabled")).toBe("true");
    expect(confirms(f)).toHaveLength(0);
  });

  it("imports one row on its own button, and only that row (AC-1.4.2)", async () => {
    const { f, props } = boot();
    await screen.findByRole("region", { name: "alpha" });
    fireEvent.click(screen.getByRole("button", { name: T.importOneLabel(`${T.session(S1)}, /Users/me/Development/alpha-feat`) }));
    await waitFor(() => expect(confirms(f)).toHaveLength(1));
    expect(confirms(f)[0].args).toEqual({ items: [{ kind: "session", session_id: S1, cwd: "/Users/me/Development/alpha-feat" }] });
    await screen.findByText(T.done);
    expect(screen.getByText(T.result(1, 0))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: T.close }));
    expect(props.onClose).toHaveBeenCalled();
    expect(props.onImported).toHaveBeenCalledTimes(1);
  });

  it("confirms several once, on a review step that lists them, and sends only those (AC-1.4.2)", async () => {
    const { f } = boot();
    await screen.findByRole("region", { name: "alpha" });
    fireEvent.click(screen.getByRole("checkbox", { name: T.selectLabel(`alpha-feat, /Users/me/Development/alpha-feat`) }));
    fireEvent.click(screen.getByRole("checkbox", { name: T.selectLabel(`${T.session(S1)}, /Users/me/Development/alpha-feat`) }));
    expect(screen.getByText(T.selected(2))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: T.review(2) }));
    const list = screen.getByRole("list", { name: T.reviewTitle(2) });
    expect(within(list).getAllByRole("listitem")).toHaveLength(2);
    expect(confirms(f)).toHaveLength(0);
    // Back leaves without importing.
    fireEvent.click(screen.getByRole("button", { name: T.back }));
    expect(confirms(f)).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: T.review(2) }));
    fireEvent.click(screen.getByRole("button", { name: T.confirm(2) }));
    await waitFor(() => expect(confirms(f)).toHaveLength(1));
    expect(confirms(f)[0].args).toEqual({ items: [
      { kind: "worktree", path: "/Users/me/Development/alpha-feat" },
      { kind: "session", session_id: S1, cwd: "/Users/me/Development/alpha-feat" },
    ] });
    await screen.findByText(T.result(2, 0));
  });

  it("sends a selection larger than the core's limit in parts and merges every row's answer", async () => {
    // One more than a call may carry: the fewest rows that need two calls (each click re-renders every row).
    const N = CONFIRM_BATCH + 1;
    const sid = (i: number) => `${String(i).padStart(8, "0")}-d9cb-469f-a165-70867728950e`;
    const many: ImportScan = { ...SCAN, repos: [{ ...SCAN.repos[0], project: true, worktrees: [{ ...SCAN.repos[0].worktrees[1],
      sessions: Array.from({ length: N }, (_, i) =>({ session_id: sid(i), cwd: "/Users/me/Development/alpha-feat", started: null, last_activity: now, known: false })) }] }] };
    // Like the core: more than 200 items is refused whole.
    const { f } = boot(many, (a) => {
      const items = a!.items as unknown[];
      if (items.length > CONFIRM_BATCH) throw { error: "invalid_args", detail: "items: confirm between 1 and 200 items" };
      return { results: items.map(() => ({ outcome: "created" })) };
    });
    await screen.findByRole("region", { name: "alpha" });
    for (const b of screen.getAllByRole("checkbox") as HTMLInputElement[]) if (!b.disabled) fireEvent.click(b);
    fireEvent.click(screen.getByRole("button", { name: T.review(N) }));
    fireEvent.click(screen.getByRole("button", { name: T.confirm(N) }));
    await screen.findByText(T.result(N, 0), {}, { timeout: 10_000 });
    expect(confirms(f).map((c) => (c.args!.items as unknown[]).length)).toEqual([CONFIRM_BATCH, 1]);
    expect(screen.getAllByText(T.done)).toHaveLength(N);
  }, 60_000);

  it("shows a refusal on its row and keeps it selectable", async () => {
    boot(SCAN, () => ({ results: [{ outcome: "refused", detail: "the folder is gone" }] }));
    await screen.findByRole("region", { name: "alpha" });
    fireEvent.click(screen.getByRole("button", { name: T.importOneLabel(`${T.main}, /Users/me/Development/alpha`) }));
    await screen.findByText(T.refused("the folder is gone"));
    expect((screen.getByRole("checkbox", { name: T.selectLabel(`${T.main}, /Users/me/Development/alpha`) }) as HTMLInputElement).disabled).toBe(false);
  });

  it("cancelling imports nothing (AC-1.4.3)", async () => {
    const { f, props } = boot();
    await screen.findByRole("region", { name: "alpha" });
    fireEvent.click(screen.getAllByRole("checkbox")[0]);
    fireEvent.click(screen.getByRole("button", { name: T.cancel }));
    expect(props.onClose).toHaveBeenCalled();
    expect(props.onImported).not.toHaveBeenCalled();
    expect(confirms(f)).toHaveLength(0);
  });

  it("says Layout not recognised and offers to add a repo by path instead of guessing (AC-1.4.4)", async () => {
    const { props } = boot({ ...SCAN, repos: [], layout: { git: "recognised", transcripts: "unrecognised" } });
    expect(await screen.findByText(T.layoutTitle)).toBeTruthy();
    expect(screen.getByText(T.layoutTranscripts)).toBeTruthy();
    expect(screen.queryAllByRole("checkbox")).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: T.addByPath }));
    expect(props.onAddByPath).toHaveBeenCalled();
    expect(props.onClose).toHaveBeenCalled();
  });

  it("says when the look fails, and looks again", async () => {
    let n = 0;
    setTransport(fakeIpc({ import_scan: () => { if (n++ === 0) throw { error: "io", detail: "x" }; return SCAN; } }).transport);
    render(<ImportWorktrees open onClose={() => {}} onImported={() => {}} onAddByPath={() => {}} />);
    expect((await screen.findByRole("alert")).textContent).toContain(T.failed);
    fireEvent.click(screen.getByRole("button", { name: T.again }));
    await screen.findByRole("region", { name: "alpha" });
  });
});
