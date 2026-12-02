// J7 Rules: one test per criterion this view covers (AC-7.2.1, 7.2.2, 7.2.3), plus its bounds.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { setTransport } from "../src/ipc";
import type { MemoryRule, MemoryRules } from "../src/ipc";
import { CurrentProject } from "../src/projects/current";
import type { Project } from "../src/projects/contract";
import { Memory } from "../src/screens/memory/Memory";
import { PAGE, groupRules, successors } from "../src/screens/memory/Rules";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

const M = S.memory;
const R = S.memory.rules;
const KB = "python3 ~/.claude/skills/vajra/scripts/vajra_kb.py";
const ROOT = "/Users/dev/proj";
const HERE = "7983064f57bae28f";

beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) { this.removeAttribute("open"); };
});
afterEach(() => { cleanup(); setTransport(); });

const project = { schema: "vajra.project/1", id: "p_1", name: "proj", rev: 1, root: ROOT, created: null, archived: null, registered: true } as unknown as Project;

function rule(id: string, over: Partial<MemoryRule> = {}): MemoryRule {
  const store = over.store ?? HERE;
  const dir = store === "global" ? "'/'" : `'${ROOT}'`;
  return {
    id, store, type: "rule", title: `rule ${id}`, body: "body", paths: ["src/a.rs"], applies: "on_topic", tier: "verified",
    edited_by_you: false, approved_at: "2026-11-20T00:00:00Z",
    commands: { retire: `cd ${dir} && ${KB} retire ${id}`, supersede: `cd ${dir} && ${KB} supersede ${id}` },
    ...over,
  };
}

const list = (rules: MemoryRule[], over: Partial<MemoryRules> = {}): MemoryRules => ({ rules, total: rules.length, store: HERE, problems: [], ...over });

type StaleReply = Record<string, boolean> | Promise<Record<string, boolean>> | Error;
async function open(data: MemoryRules, stale: (ids: string[]) => StaleReply = () => ({})) {
  const ipc = fakeIpc({
    memory_inbox: { items: [], total: 0, counts: { ours: 0, others: 0 }, problems: [] },
    memory_rules: data,
    memory_rules_stale: (a?: Record<string, unknown>) => {
      const r = stale(a!.ids as string[]);
      return r instanceof Error ? r : Promise.resolve(r).then((s) => ({ stale: s }));
    },
  });
  setTransport(ipc.transport);
  render(<CurrentProject.Provider value={{ project, campaigns: [], focus: null, runId: null }}><Memory /></CurrentProject.Provider>);
  fireEvent.click(await screen.findByRole("tab", { name: M.rulesTab }));
  return ipc;
}

describe("Rules", () => {
  // AC-7.2.1
  it("groups rules by scope, this project then global, and shows type, tier, applies and approval", async () => {
    await open(list([
      rule("kb-000001", { tier: "approved_proposal", edited_by_you: true, applies: "always", type: "decision" }),
      rule("kb-00000a", { store: "global", tier: "you", paths: [] }),
    ]));
    const here = await screen.findByRole("region", { name: R.group.here });
    const global = screen.getByRole("region", { name: R.group.global });
    expect(here.compareDocumentPosition(global) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(here).getByText("rule kb-000001")).toBeTruthy();
    expect(within(here).getByText("Decision")).toBeTruthy();
    expect(within(here).getByText(R.tier.approved_proposal)).toBeTruthy();
    expect(within(here).getByText(R.byPath("src/a.rs"))).toBeTruthy();
    expect(here.textContent).toContain(M.applies.always);
    expect(here.textContent).toContain(R.edited);
    expect(here.textContent).toMatch(/Approved /);
    expect(within(global).getByText(R.tier.you)).toBeTruthy();
    expect(within(global).getByText(R.anyPath)).toBeTruthy();
  });

  it("groups within a scope by path set", () => {
    const g = groupRules([rule("kb-000001"), rule("kb-000002", { paths: ["docs/**"] }), rule("kb-000003")], HERE);
    expect(g).toHaveLength(1);
    expect(g[0].paths.map((p) => [p.paths, p.rules.map((r) => r.id)])).toEqual([["src/a.rs", ["kb-000001", "kb-000003"]], ["docs/**", ["kb-000002"]]]);
  });

  it("shows the total, pages long lists, and reports a ledger it could not read", async () => {
    const many = Array.from({ length: PAGE + 5 }, (_, i) => rule(`kb-${i.toString(16).padStart(6, "0")}`));
    await open(list(many, { total: 600, problems: ["global_too_large"] }));
    expect(await screen.findByText(R.count(PAGE, 600))).toBeTruthy();
    expect(screen.getByText(R.partial.global_too_large)).toBeTruthy();
    expect(screen.getAllByRole("button", { name: new RegExp(`^${R.retire} `) })).toHaveLength(PAGE);
    fireEvent.click(screen.getByRole("button", { name: R.more(5) }));
    expect(screen.getAllByRole("button", { name: new RegExp(`^${R.retire} `) })).toHaveLength(PAGE + 5);
  });

  it("shows agent text as plain text", async () => {
    await open(list([rule("kb-000001", { title: "<img src=x onerror=alert(1)>‮abc" })]));
    const here = await screen.findByRole("region", { name: R.group.here });
    expect(here.querySelector("img")).toBeNull();
    expect(here.textContent).not.toContain("‮");
  });

  // AC-7.2.2
  it("Retire shows the exact command for your terminal in the record's folder, and says nothing is deleted", async () => {
    const ipc = await open(list([rule("kb-000001"), rule("kb-00000a", { store: "global" })]));
    fireEvent.click(await screen.findByRole("button", { name: `${R.retire} kb-00000a` }));
    const d = await screen.findByRole("dialog", { name: R.retireTitle });
    expect(within(d).getByLabelText(M.command).textContent).toBe(`cd '/' && ${KB} retire kb-00000a`);
    expect(within(d).getByText(R.keeps)).toBeTruthy();
    expect(within(d).getByText(M.how)).toBeTruthy();
    expect(ipc.calls.map((c) => c.cmd).filter((c) => c !== "memory_rules_stale")).toEqual(["memory_inbox", "memory_rules"]);
  });

  it("Supersede needs the newer record picked from the same ledger before its command shows", async () => {
    await open(list([rule("kb-000001"), rule("kb-000002"), rule("kb-00000a", { store: "global" })]));
    fireEvent.click(await screen.findByRole("button", { name: `${R.supersede} kb-000001` }));
    const d = await screen.findByRole("dialog", { name: R.supersedeTitle });
    expect(within(d).queryByLabelText(M.command)).toBeNull();
    const pick = within(d).getByRole("combobox", { name: R.newer }) as HTMLSelectElement;
    expect([...pick.options].map((o) => o.value)).toEqual(["", "kb-000002"]);
    fireEvent.change(pick, { target: { value: "kb-000002" } });
    expect(within(d).getByLabelText(M.command).textContent).toBe(`cd '${ROOT}' && ${KB} supersede kb-000001 kb-000002`);
  });

  it("says so when nothing can supersede a rule", async () => {
    await open(list([rule("kb-000001")]));
    fireEvent.click(await screen.findByRole("button", { name: `${R.supersede} kb-000001` }));
    expect(await screen.findByText(R.noNewer)).toBeTruthy();
    expect(successors(rule("kb-000001"), [rule("kb-000001"), rule("kb-00000a", { store: "global" })])).toEqual([]);
  });

  it("reads the rules again after you run the command", async () => {
    const ipc = await open(list([rule("kb-000001")]));
    fireEvent.click(await screen.findByRole("button", { name: `${R.retire} kb-000001` }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: M.done }));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "memory_rules")).toHaveLength(2));
    act(() => { window.dispatchEvent(new Event("focus")); });
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "memory_rules")).toHaveLength(3));
  });

  // AC-7.2.3
  it("marks stale rules from the read-only flag, asking only for this project's visible rules, once until refresh", async () => {
    const many = Array.from({ length: PAGE + 3 }, (_, i) => rule(`kb-${i.toString(16).padStart(6, "0")}`));
    const others = [rule("kb-00ffff", { store: "global" }), rule("kb-00fffe", { type: "decision" }), rule("kb-00fffd", { paths: [] })];
    const ipc = await open(list([...others, ...many]), (ids) => Object.fromEntries(ids.map((i) => [i, i === "kb-000002"])));
    await waitFor(() => expect(screen.getAllByText(R.stale)).toHaveLength(1));
    const asks = () => ipc.calls.filter((c) => c.cmd === "memory_rules_stale");
    expect(asks()).toHaveLength(1);
    const ids = asks()[0].args!.ids as string[];
    // The first page holds the three that can't be stale and 47 that can.
    expect(ids).toHaveLength(PAGE - 3);
    for (const no of ["kb-00ffff", "kb-00fffe", "kb-00fffd"]) expect(ids).not.toContain(no);
    expect(asks()[0].args!.repo).toBe(ROOT);
    // More rows ask only for the new ones; nothing already known is asked again.
    fireEvent.click(screen.getByRole("button", { name: R.more(6) }));
    await waitFor(() => expect(asks()).toHaveLength(2));
    expect(asks()[1].args!.ids).toEqual(["kb-00002f", "kb-000030", "kb-000031", "kb-000032", "kb-000033", "kb-000034"]);
    const row = screen.getByText("rule kb-000002").closest("li")!;
    expect(within(row).getByText(R.staleWhy)).toBeTruthy();
  });

  // PR 322 review: Show more while the first stale answer is still on its way must not drop that answer.
  it("keeps the first page's stale flags when Show more is clicked before they arrive", async () => {
    const many = Array.from({ length: PAGE + 3 }, (_, i) => rule(`kb-${i.toString(16).padStart(6, "0")}`));
    let release: () => void = () => undefined;
    const first = new Promise<void>((r) => { release = r; });
    let n = 0;
    const ipc = await open(list(many), (ids) => {
      const flags = Object.fromEntries(ids.map((i) => [i, i === "kb-000002"]));
      return n++ === 0 ? first.then(() => flags) : flags;
    });
    const asks = () => ipc.calls.filter((c) => c.cmd === "memory_rules_stale");
    await waitFor(() => expect(asks()).toHaveLength(1));
    fireEvent.click(screen.getByRole("button", { name: R.more(3) }));
    await waitFor(() => expect(asks()).toHaveLength(2));
    await act(async () => { release(); await first; });
    const row = screen.getByText("rule kb-000002").closest("li")!;
    await waitFor(() => expect(within(row).getByText(R.stale)).toBeTruthy());
    expect(asks()).toHaveLength(2);
  });

  // PR 322 review: a refresh on return keeps every shown row, so all of them are checked again, 50 at a time.
  it("checks every shown row again after returning to the window, in batches of 50", async () => {
    const many = Array.from({ length: PAGE * 2 }, (_, i) => rule(`kb-${i.toString(16).padStart(6, "0")}`));
    const ipc = await open(list(many), (ids) => Object.fromEntries(ids.map((i) => [i, true])));
    const asks = () => ipc.calls.filter((c) => c.cmd === "memory_rules_stale");
    await waitFor(() => expect(asks()).toHaveLength(1));
    fireEvent.click(screen.getByRole("button", { name: R.more(PAGE) }));
    await waitFor(() => expect(screen.getAllByText(R.stale)).toHaveLength(PAGE * 2));
    act(() => { window.dispatchEvent(new Event("focus")); });
    await waitFor(() => expect(asks()).toHaveLength(4));
    for (const a of asks()) expect((a.args!.ids as string[]).length).toBeLessThanOrEqual(PAGE);
    await waitFor(() => expect(screen.getAllByText(R.stale)).toHaveLength(PAGE * 2));
    expect(asks()).toHaveLength(4);
  });

  // bhishma L3 on #322: a stale check that could not run is shown as not checked, never as fresh.
  it("shows a rule whose stale check failed as not checked", async () => {
    await open(list([rule("kb-000001"), rule("kb-000002")]), () => ({ "kb-000001": false }));
    const missing = (await screen.findByText("rule kb-000002")).closest("li")!;
    await waitFor(() => expect(within(missing).getByText(R.unchecked)).toBeTruthy());
    expect(within(missing).getByText(R.uncheckedWhy)).toBeTruthy();
    expect(within(screen.getByText("rule kb-000001").closest("li")!).queryByText(R.unchecked)).toBeNull();
    cleanup();
    await open(list([rule("kb-000001")]), () => new Error("boom"));
    const row = (await screen.findByText("rule kb-000001")).closest("li")!;
    await waitFor(() => expect(within(row).getByText(R.unchecked)).toBeTruthy());
    expect(within(row).queryByText(R.stale)).toBeNull();
  });

  it("keyboard: the tabs move with arrow keys", async () => {
    await open(list([rule("kb-000001")]));
    const tab = screen.getByRole("tab", { name: M.rulesTab });
    expect(tab.getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(tab, { key: "ArrowLeft" });
    expect(screen.getByRole("tab", { name: M.inboxTab }).getAttribute("aria-selected")).toBe("true");
  });

  it("shows an empty state and a failed read", async () => {
    await open(list([]));
    expect(await screen.findByText(R.empty)).toBeTruthy();
    cleanup();
    const ipc = fakeIpc({ memory_inbox: { items: [], total: 0, counts: { ours: 0, others: 0 }, problems: [] }, memory_rules: new Error("boom") });
    setTransport(ipc.transport);
    render(<CurrentProject.Provider value={{ project, campaigns: [], focus: null, runId: null }}><Memory /></CurrentProject.Provider>);
    fireEvent.click(await screen.findByRole("tab", { name: M.rulesTab }));
    expect(await screen.findByText(R.failed)).toBeTruthy();
  });
});
