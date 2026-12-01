// J7 Memory inbox: one test per criterion this view covers (AC-7.1.1, 7.1.2, 7.1.3, 7.1.7, 7.4.1).
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import type { MemoryInbox, MemoryItem } from "../src/ipc";
import { CurrentProject } from "../src/projects/current";
import type { Project } from "../src/projects/contract";
import { Memory, commandFor } from "../src/screens/memory/Memory";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

const M = S.memory;
const KB = "python3 ~/.claude/skills/vajra/scripts/vajra_kb.py";
const ROOT = "/Users/dev/proj";

// jsdom has no modal dialog: model showModal/close the way browsers do.
beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) { this.removeAttribute("open"); };
});
afterEach(() => {
  cleanup();
  setTransport();
  window.location.hash = "";
});

const project = { schema: "vajra.project/1", id: "p_1", name: "proj", rev: 1, root: ROOT, created: null, archived: null, registered: true } as unknown as Project;

function item(over: Partial<MemoryItem> = {}): MemoryItem {
  const id = over.id ?? "kb-000001";
  return {
    source: "kb", id, store: "7983064f57bae28f", own_store: true, scope: "here", store_name: null, type: "lesson", title: `title ${id}`, body: "body text", paths: ["src/a.rs"],
    requested_applies: "on_topic", requested_wide: [], since: "2026-12-01T09:00:00Z",
    trigger: { session: "11111111-2222-3333-4444-555555555555", fix_round: null },
    commands: { approve: `${KB} approve ${id}`, approve_always: null, reject: `${KB} reject ${id}`, forget: `cd '${ROOT}' && ${KB} forget ${id}` },
    ...over,
  };
}

function show(data: MemoryInbox | Error, folder: Project | null = project) {
  const ipc = fakeIpc({ memory_inbox: data });
  setTransport(ipc.transport);
  render(<CurrentProject.Provider value={{ project: folder, campaigns: [], focus: null, runId: null }}><Memory /></CurrentProject.Provider>);
  return ipc;
}

// The core's shape: this project with global, then other projects, each with its own count (`total` covers ours).
const inbox = (items: MemoryItem[], total = items.length, problems: MemoryInbox["problems"] = []): MemoryInbox => {
  const others = items.filter((i) => i.scope === "other").length;
  return { items, total, counts: { ours: total - others, others }, problems };
};

describe("Memory inbox", () => {
  // AC-7.1.1
  it("lists proposals with type, title, body, scope, applies and trigger, and asks for this project's folder", async () => {
    const ipc = show(inbox([item(), item({ source: "atman", id: "route-0123456789ab", type: "route", store: "global", title: "route 'deploy' -> vajra-deploy", body: "", paths: [], since: "", requested_wide: ["global"], commands: { approve: "a", approve_always: null, reject: "r", forget: null } })]));
    const list = await screen.findByRole("listbox", { name: M.list });
    expect(within(list).getAllByRole("option")).toHaveLength(2);
    expect(within(list).getByText("Route")).toBeTruthy();
    expect(ipc.calls).toEqual([{ cmd: "memory_inbox", args: { repo: ROOT } }]);
    const detail = screen.getByRole("region", { name: "title kb-000001" });
    expect(within(detail).getByText("body text")).toBeTruthy();
    expect(within(detail).getByText("src/a.rs")).toBeTruthy();
    expect(within(detail).getByText(M.applies.on_topic)).toBeTruthy();
    expect(within(detail).getByText("This project")).toBeTruthy();
    expect(within(detail).queryByText(M.otherProject)).toBeNull();
    expect(within(detail).getByText(M.session("11111111-2222-3333-4444-555555555555"))).toBeTruthy();
  });

  // PR 320 review: the view is scoped to the open project; records from two other project stores are in their own view,
  // each labelled by project (by name when it is a registered project), never as this project.
  it("shows this project with global first and other projects apart, each labelled", async () => {
    const other = { own_store: false, scope: "other" as const, commands: { approve: "a", approve_always: null, reject: "r", forget: null } };
    show(inbox([
      item(),
      item({ id: "kb-000002", store: "global", own_store: false, scope: "global" }),
      item({ id: "kb-000003", store: "aaaaaaaaaaaaaaaa", store_name: "shop", ...other }),
      item({ id: "kb-000004", store: "bbbbbbbbbbbbbbbb", ...other }),
    ]));
    const list = await screen.findByRole("listbox", { name: M.list });
    expect(within(list).getAllByRole("option").map((o) => o.textContent)).toEqual([expect.stringContaining("title kb-000001"), expect.stringContaining("title kb-000002")]);
    expect(screen.getByText(M.count(2, 2))).toBeTruthy();
    fireEvent.click(screen.getByRole("radio", { name: M.viewOthers(2) }));
    const rows = within(screen.getByRole("listbox", { name: M.list })).getAllByRole("option");
    expect(rows).toHaveLength(2);
    expect(within(rows[0]).getByText("Another project: shop")).toBeTruthy();
    expect(within(rows[1]).getByText("Another project")).toBeTruthy();
    const detail = screen.getByRole("region", { name: "title kb-000003" });
    expect(within(detail).getByText("Another project: shop")).toBeTruthy();
    expect(within(detail).queryByText("This project")).toBeNull();
    expect(within(detail).getByText(M.otherProject)).toBeTruthy();
    expect(within(detail).queryByRole("button", { name: M.forget })).toBeNull();
  });

  // PR 320 review: kb ids are unique only within a store. Two stores' records with one id are two rows, and one whose
  // command the core could not bind to its store offers no Approve or Reject, with a note saying why.
  it("keeps same-id proposals from two stores apart and offers no unbound command", async () => {
    const none = { approve: null, approve_always: null, reject: null, forget: null };
    show(inbox([
      item({ store: "aaaaaaaaaaaaaaaa", own_store: false, scope: "other", store_name: "shop", same_id_elsewhere: true, commands: none }),
      item({ store: "bbbbbbbbbbbbbbbb", own_store: false, scope: "other", title: "second", same_id_elsewhere: true, commands: none }),
    ]));
    fireEvent.click(await screen.findByRole("radio", { name: M.viewOthers(2) }));
    const rows = within(screen.getByRole("listbox", { name: M.list })).getAllByRole("option");
    expect(rows).toHaveLength(2);
    fireEvent.click(rows[1]);
    const detail = screen.getByRole("region", { name: "second" });
    expect(within(detail).getByText(M.sameIdElsewhere)).toBeTruthy();
    expect(within(detail).queryByRole("button", { name: M.approve })).toBeNull();
    expect(within(detail).queryByRole("button", { name: M.reject })).toBeNull();
    expect(rows[1].getAttribute("aria-selected")).toBe("true");
    expect(rows[0].getAttribute("aria-selected")).toBe("false");
  });

  it("says when only other projects have proposals, and offers no switch when none do", async () => {
    show(inbox([item({ store: "aaaaaaaaaaaaaaaa", own_store: false, scope: "other" })]));
    expect(await screen.findByText(M.emptyOurs)).toBeTruthy();
    expect(screen.getByRole("radio", { name: M.viewOurs })).toHaveProperty("checked", true);
    cleanup();
    show(inbox([item()]));
    await screen.findByRole("listbox", { name: M.list });
    expect(screen.queryByRole("radio")).toBeNull();
  });

  it("says how many there are when more than 200 wait", async () => {
    show(inbox([item()], 230));
    expect(await screen.findByText(M.count(1, 230))).toBeTruthy();
  });

  it("links the run that produced a proposal to its evidence", async () => {
    show(inbox([item({ trigger: { session: "11111111-2222-3333-4444-555555555555", campaign: "deliver-x", run_id: "r1", fix_round: null } })]));
    fireEvent.click(await screen.findByRole("button", { name: M.openRun }));
    expect(window.location.hash).toContain("review");
    expect(window.location.hash).toContain("deliver-x");
  });

  // AC-7.4.1
  it("shows a fix-round lesson's criterion and round as its trigger", async () => {
    show(inbox([item({ title: "Fix round 2: login returns 200 failed, then passed", trigger: { session: null, fix_round: { round: 2, criterion: "login returns 200", criterion_id: "AC-1" } } })]));
    expect(await screen.findByText(M.fixRound(2, "login returns 200", "AC-1"))).toBeTruthy();
  });

  // AC-7.1.2
  it("shows agent text as plain text with controls, bidi and zero-width made visible", async () => {
    const evil = "<b>bold</b> [link](https://x.test) ‮gnp.exe​ \u001b[31mred";
    show(inbox([item({ title: evil, body: evil, paths: ["src/‮**"] })]));
    const detail = await screen.findByRole("region", { name: /bold/ });
    expect(detail.querySelector("b, a[href], script")).toBeNull();
    expect(detail.textContent).not.toMatch(/[‮​\u001b]/);
    expect(detail.textContent).toContain("<b>bold</b>");
    expect(detail.textContent).toContain("[link](https://x.test)");
    expect(detail.textContent).toContain("\\u202e");
  });

  // AC-7.1.3
  it("marks always, global and broad paths as requested by the agent", async () => {
    show(inbox([item({ requested_applies: "always", store: "global", paths: ["src/**"], requested_wide: ["always", "global", "broad_paths"] })]));
    const detail = await screen.findByRole("region", { name: "title kb-000001" });
    expect(within(detail).getAllByText(M.requested)).toHaveLength(3);
  });

  it("selects the narrowest scope and shows the always command only after you choose it", async () => {
    const always = `${KB} approve kb-000001 --always`;
    show(inbox([item({ requested_applies: "always", requested_wide: ["always"], commands: { approve: `${KB} approve kb-000001`, approve_always: always, reject: "r", forget: null } })]));
    fireEvent.click(await screen.findByRole("button", { name: M.approve }));
    const dialog = await screen.findByRole("dialog", { name: M.sheetTitle.approve });
    const narrow = within(dialog).getByRole("radio", { name: M.narrowest }) as HTMLInputElement;
    expect(narrow.checked).toBe(true);
    expect(within(dialog).getByLabelText(M.command).textContent).toBe(`${KB} approve kb-000001`);
    fireEvent.click(within(dialog).getByRole("radio", { name: new RegExp(`^${M.applies.always}`) }));
    expect(within(dialog).getByLabelText(M.command).textContent).toBe(always);
  });

  it("shows no command for a global or broad-path approval until you say yes to it", async () => {
    show(inbox([item({ store: "global", requested_wide: ["global"] })]));
    fireEvent.click(await screen.findByRole("button", { name: M.approve }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).queryByLabelText(M.command)).toBeNull();
    expect(within(dialog).getByText(M.widenFirst)).toBeTruthy();
    const box = within(dialog).getByRole("checkbox", { name: M.widenGlobal }) as HTMLInputElement;
    expect(box.checked).toBe(false);
    fireEvent.click(box);
    expect(within(dialog).getByLabelText(M.command).textContent).toBe(`${KB} approve kb-000001`);
  });

  // AC-7.1.7
  it("answers Approve, Reject and Forget with the exact terminal command, writing nothing", async () => {
    const ipc = show(inbox([item()]));
    for (const [label, action, cmd] of [[M.approve, "approve", `${KB} approve kb-000001`], [M.reject, "reject", `${KB} reject kb-000001`], [M.forget, "forget", `cd '${ROOT}' && ${KB} forget kb-000001`]] as const) {
      fireEvent.click(await screen.findByRole("button", { name: label }));
      const dialog = await screen.findByRole("dialog", { name: M.sheetTitle[action] });
      expect(within(dialog).getByLabelText(M.command).textContent).toBe(cmd);
      expect(within(dialog).getByText(M.how)).toBeTruthy();
      expect(within(dialog).getByText(M.checkFirst)).toBeTruthy();
      fireEvent.click(within(dialog).getByRole("button", { name: M.close }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    }
    expect(ipc.calls.map((c) => c.cmd)).toEqual(["memory_inbox"]);
  });

  it("copies the command and refreshes when you say you ran it", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.assign(navigator, { clipboard: { writeText } });
    const ipc = show(inbox([item()]));
    fireEvent.click(await screen.findByRole("button", { name: M.reject }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: M.copy }));
    expect(writeText).toHaveBeenCalledWith(`${KB} reject kb-000001`);
    expect(await within(dialog).findByText(M.copied)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: M.done }));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "memory_inbox")).toHaveLength(2));
  });

  it("reads again when you come back to the window, so a command you ran shows its result", async () => {
    let n = 0;
    const ipc = fakeIpc({ memory_inbox: () => (n++ === 0 ? inbox([item()]) : inbox([])) });
    setTransport(ipc.transport);
    render(<CurrentProject.Provider value={{ project, campaigns: [], focus: null, runId: null }}><Memory /></CurrentProject.Provider>);
    await screen.findByRole("listbox");
    act(() => { window.dispatchEvent(new Event("focus")); });
    expect(await screen.findByText(M.empty)).toBeTruthy();
    expect(ipc.calls.filter((c) => c.cmd === "memory_inbox")).toHaveLength(2);
  });

  it("offers no Forget where the core gives no command for it", async () => {
    show(inbox([item({ commands: { approve: "a", approve_always: null, reject: "r", forget: null } })]));
    await screen.findByRole("button", { name: M.approve });
    expect(screen.queryByRole("button", { name: M.forget })).toBeNull();
  });

  it("commandFor never invents a command", () => {
    const i = item({ commands: { approve: "a", approve_always: null, reject: null, forget: null } });
    expect(commandFor(i, "approve", true)).toBeNull();
    expect(commandFor(i, "reject", false)).toBeNull();
  });

  it("says when a source could not be read, and when there is no folder or nothing to show", async () => {
    show(inbox([], 0, ["atman"]));
    expect(await screen.findByText(M.partial.atman)).toBeTruthy();
    cleanup();
    show(inbox([]));
    expect(await screen.findByText(M.empty)).toBeTruthy();
    cleanup();
    const ipc = show(inbox([]), null);
    expect(screen.getByText(M.noFolder)).toBeTruthy();
    expect(ipc.calls).toEqual([]);
  });

  it("shows a failed read with a retry", async () => {
    show(new Error("boom"));
    expect(await screen.findByRole("alert")).toBeTruthy();
  });

  it("moves through the list with the keyboard", async () => {
    show(inbox([item(), item({ id: "kb-000002" })]));
    const list = await screen.findByRole("listbox");
    act(() => list.focus());
    fireEvent.keyDown(list, { key: "ArrowDown" });
    fireEvent.keyDown(list, { key: "Enter" });
    expect(await screen.findByRole("region", { name: "title kb-000002" })).toBeTruthy();
  });
});
