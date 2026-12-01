// Project tabs with many or long projects, and rename, close and remove (QA M5, M6, whole-app review E-08).
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import { forgetRead } from "../src/reads";
import { groupProjects } from "../src/projects/adapter";
import { Shell } from "../src/Shell";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

const id = (n: number) => `p_01JC3H000000000000000000${String(n).padStart(2, "0")}`;
type Stored = { schema: string; id: string; name: string; root: string; root_key: object; created: string; archived: string | null; rev: number };
const stored = (n: number, name = `app${n}`, root = `/src/${name}`): Stored =>
  ({ schema: "vajra.project/1", id: id(n), name, root, root_key: {}, created: "2026-11-01T09:00:00Z", archived: null, rev: 1 });

let all: Stored[] = [];
/** A linked worktree's folder -> the root of the repository's project, as the core's identity rules would say. */
let worktreeOf: Record<string, string> = {};
let ipc: ReturnType<typeof fakeIpc>;
const boot = (projects: Stored[], over: Record<string, unknown> = {}, hash = `#/p/${projects[0]?.id}/orch`) => {
  all = projects;
  window.location.hash = hash;
  ipc = fakeIpc({
    preflight: { rows: [], start_enabled: false },
    list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] },
    project_list: (a?: Record<string, unknown>) => ({ projects: a?.includeArchived ? all : all.filter((p) => !p.archived), skipped: 0, truncated: false }),
    // The store's own answer for a folder: the project whose root it is, or one it is a linked worktree of (removed ones too).
    project_for_folder: (a?: Record<string, unknown>) => {
      const path = String(a?.path);
      const hit = all.find((p) => p.root === path) ?? all.find((p) => worktreeOf[path] === p.root);
      return { project_id: hit?.id ?? "p_unsorted" };
    },
    project_rename: (a?: Record<string, unknown>) => {
      const p = all.find((x) => x.id === a?.id)!;
      p.name = String(a?.name); p.rev += 1;
      return { project: p };
    },
    project_archive: (a?: Record<string, unknown>) => {
      const p = all.find((x) => x.id === a?.id)!;
      p.archived = "2026-12-01T10:00:00Z"; p.rev += 1;
      return { project: p };
    },
    ...over,
  });
  setTransport(ipc.transport);
  return render(<Shell />);
};
const tabsNav = () => screen.findByRole("navigation", { name: S.frame.projects });
const callsOf = (cmd: string) => ipc.calls.filter((c) => c.cmd === cmd);

beforeEach(() => {
  forgetRead();
  worktreeOf = {};
  Object.defineProperty(window, "innerWidth", { configurable: true, value: 1440 });
  // jsdom has no modal dialog: model showModal/close the way browsers do.
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) { this.removeAttribute("open"); };
});
afterEach(() => { cleanup(); setTransport(); vi.restoreAllMocks(); window.location.hash = ""; });

describe("M5: many and long project tabs", () => {
  it("scrolls the active tab into view, including after the active project changes", async () => {
    const seen: string[] = [];
    Element.prototype.scrollIntoView = function (this: Element) { seen.push((this as HTMLElement).dataset.pid ?? ""); };
    const nine = Array.from({ length: 9 }, (_, i) => stored(i + 1));
    boot(nine, {}, `#/p/${id(9)}/orch`);
    await tabsNav();
    await waitFor(() => expect(seen).toContain(id(9)));
    seen.length = 0;
    act(() => { window.location.hash = `#/p/${id(4)}/orch`; });
    await waitFor(() => expect(seen).toContain(id(4)));
  });

  it("keeps the full name of a long project as the tab's tooltip, and the name is still its accessible name", async () => {
    const long = "a-very-long-project-folder-name-".repeat(3);
    boot([stored(1), stored(2, long, `/src/${long}`)]);
    const nav = within(await tabsNav());
    const tab = nav.getByRole("link", { name: long });
    expect(tab.getAttribute("title")).toBe(S.frame.tabTitle(long, `/src/${long}`, S.projects.unsortedHint));
    expect(tab.getAttribute("title")).toContain(long);
  });

  it("All projects lists every project from the keyboard: open, arrow to one, Enter goes there, Esc closes", async () => {
    const nine = Array.from({ length: 9 }, (_, i) => stored(i + 1));
    boot(nine);
    await tabsNav();
    const btn = screen.getByRole("button", { name: S.projects.all });
    expect(btn.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(btn);
    const list = screen.getByRole("list", { name: S.projects.all });
    const links = within(list).getAllByRole("link");
    expect(links).toHaveLength(9);
    expect(document.activeElement).toBe(links[0]);
    fireEvent.keyDown(links[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(links[1]);
    fireEvent.keyDown(links[1], { key: "ArrowUp" });
    fireEvent.keyDown(links[0], { key: "ArrowUp" });
    expect(document.activeElement).toBe(links[8]);
    expect(links[8].getAttribute("href")).toContain(id(9));
    fireEvent.keyDown(links[8], { key: "Escape" });
    expect(screen.queryByRole("list", { name: S.projects.all })).toBeNull();
    expect(document.activeElement).toBe(btn);
  });

  it("Close tab hides a tab but All projects still lists it, and choosing it opens it again; the only open tab cannot close", async () => {
    boot([stored(1), stored(2)]);
    const nav = within(await tabsNav());
    fireEvent.contextMenu(nav.getByRole("link", { name: "app2" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.closeTab }));
    expect(nav.queryByRole("link", { name: "app2" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: S.projects.all }));
    const row = within(screen.getByRole("list", { name: S.projects.all })).getByRole("link", { name: /app2/ });
    expect(row.textContent).toContain(S.projects.closedMark);
    fireEvent.click(row);
    await waitFor(() => expect(window.location.hash).toContain(id(2)));
    await waitFor(() => expect(nav.getByRole("link", { name: "app2" })).toBeTruthy());
    // Close the one that is open and active: the other opens; closing the last open tab is refused.
    fireEvent.contextMenu(nav.getByRole("link", { name: "app2" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.closeTab }));
    await waitFor(() => expect(window.location.hash).toContain(id(1)));
    fireEvent.contextMenu(nav.getByRole("link", { name: "app1" }));
    expect((screen.getByRole("menuitem", { name: S.projects.closeTab }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("M6 / E-08: rename and remove", () => {
  it("the tab's menu opens from the menu key, moves with the arrows and closes on Esc", async () => {
    boot([stored(1), stored(2)]);
    const tab = within(await tabsNav()).getByRole("link", { name: "app1" });
    tab.focus();
    fireEvent.keyDown(tab, { key: "ContextMenu" });
    const items = screen.getAllByRole("menuitem");
    expect(items.map((i) => i.textContent)).toEqual([S.projects.rename, S.projects.closeTab, S.projects.remove]);
    expect(document.activeElement).toBe(items[0]);
    fireEvent.keyDown(items[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(items[1]);
    fireEvent.keyDown(items[1], { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(tab);
  });

  it("Rename sends the new name with the project's revision and the tab shows it after the reload", async () => {
    boot([stored(1), stored(2)]);
    const nav = within(await tabsNav());
    fireEvent.contextMenu(nav.getByRole("link", { name: "app2" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.rename }));
    const field = await screen.findByLabelText(S.projects.renameLabel);
    fireEvent.change(field, { target: { value: "  Billing  " } });
    fireEvent.click(screen.getByRole("button", { name: S.projects.renameConfirm }));
    await waitFor(() => expect(callsOf("project_rename")).toHaveLength(1));
    expect(callsOf("project_rename")[0].args).toEqual({ id: id(2), name: "Billing", expectRev: 1 });
    await waitFor(() => expect(nav.getByRole("link", { name: "Billing" })).toBeTruthy());
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("Remove asks first, names the folder and says nothing is deleted; Cancel changes nothing", async () => {
    boot([stored(1), stored(2)]);
    const nav = within(await tabsNav());
    fireEvent.contextMenu(nav.getByRole("link", { name: "app2" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.remove }));
    const dlg = await screen.findByRole("alertdialog");
    expect(dlg.textContent).toContain("/src/app2");
    expect(dlg.textContent).toContain("Nothing in the folder is deleted");
    fireEvent.click(within(dlg).getByRole("button", { name: S.cancel }));
    expect(callsOf("project_archive")).toHaveLength(0);
    expect(nav.getByRole("link", { name: "app2" })).toBeTruthy();
  });

  it("Remove archives the project in the store, the tab goes, and it does not come back as a folder after a reload or a relaunch", async () => {
    boot([stored(1), stored(2)], {
      list_campaigns: { campaigns: [{ slug: "two-1", goal: "g", status: "done", created: "2026-11-01 09:00", updated: "2026-11-02 09:00" }] },
      resume_targets: { targets: { "two-1": { session_id: "s", run_id: "r", cwd: "/src/app2" } } },
    });
    const nav = within(await tabsNav());
    fireEvent.contextMenu(nav.getByRole("link", { name: "app2" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.remove }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: S.projects.removeConfirm }));
    await waitFor(() => expect(callsOf("project_archive")).toHaveLength(1));
    expect(callsOf("project_archive")[0].args).toEqual({ id: id(2), expectRev: 1 });
    await waitFor(() => expect(nav.queryByRole("link", { name: "app2" })).toBeNull());
    // Nothing on disk is asked for: only the store's archive call, never a delete of any kind.
    expect(ipc.calls.map((c) => c.cmd).filter((c) => /(^|_)(delete|remove|rm|trash)(_|$)/i.test(c))).toEqual([]);
    cleanup(); forgetRead();
    // A relaunch: the store still holds it archived, and the run recorded in its folder is not offered as a project.
    boot(all, {
      list_campaigns: { campaigns: [{ slug: "two-1", goal: "g", status: "done", created: "2026-11-01 09:00", updated: "2026-11-02 09:00" }] },
      resume_targets: { targets: { "two-1": { session_id: "s", run_id: "r", cwd: "/src/app2" } } },
    }, `#/p/${id(1)}/orch`);
    const again = within(await tabsNav());
    await waitFor(() => expect(again.getByRole("link", { name: "app1" })).toBeTruthy());
    expect(again.queryByRole("link", { name: /app2/ })).toBeNull();
  });

  it("Remove is refused while the project has a live run, and says why", async () => {
    boot([stored(1), stored(2)], {
      list_campaigns: { campaigns: [{ slug: "two-1", goal: "g", status: "active", created: "2026-11-01 09:00", updated: "2026-11-02 09:00" }] },
      resume_targets: { targets: { "two-1": { session_id: "s", run_id: "r2", cwd: "/src/app2" } } },
      active_runs: { count: 1, runs: [{ run_id: "r2", campaign: "two-1", stream: "s", session_id: "s" }] },
      crew: { id: "lead", kind: "lead", title: "Lead", engine_id: null, role: null, status: "in_progress", overlays: [], children: [] },
    });
    const nav = within(await tabsNav());
    await waitFor(() => expect(nav.getByRole("link", { name: "app2" })).toBeTruthy());
    fireEvent.contextMenu(nav.getByRole("link", { name: "app2" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.remove }));
    const dlg = await screen.findByRole("alertdialog");
    expect(dlg.textContent).toContain(S.projects.liveBody("app2"));
    expect(within(dlg).queryByRole("button", { name: S.projects.removeConfirm })).toBeNull();
    fireEvent.click(within(dlg).getByRole("button", { name: S.projects.understood }));
    expect(callsOf("project_archive")).toHaveLength(0);
    expect(callsOf("project_add")).toHaveLength(0);
  });

  it("a folder the app knows only from a run is added to the store first, then archived", async () => {
    boot([stored(1)], {
      list_campaigns: { campaigns: [{ slug: "x-1", goal: "g", status: "done", created: "2026-11-01 09:00", updated: "2026-11-02 09:00" }] },
      resume_targets: { targets: { "x-1": { session_id: "s", run_id: "r", cwd: "/src/loose" } } },
      project_add: () => { const p = stored(7, "loose", "/src/loose"); all.push(p); return { outcome: "created", project: p }; },
    });
    const nav = within(await tabsNav());
    fireEvent.contextMenu(await nav.findByRole("link", { name: "loose" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.remove }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: S.projects.removeConfirm }));
    await waitFor(() => expect(callsOf("project_archive")).toHaveLength(1));
    expect(callsOf("project_add")[0].args).toEqual({ path: "/src/loose", confirmNested: false });
    expect(callsOf("project_archive")[0].args?.id).toBe(id(7));
    await waitFor(() => expect(nav.queryByRole("link", { name: "loose" })).toBeNull());
  });

  it("the Unsorted bucket can have its tab closed but not be renamed or removed", async () => {
    boot([stored(1)], { list_campaigns: { campaigns: [{ slug: "u-1", goal: "g", status: "done", created: "2026-11-01 09:00", updated: "2026-11-02 09:00" }] } });
    const nav = within(await tabsNav());
    fireEvent.contextMenu(await nav.findByRole("link", { name: S.projects.unsorted }));
    expect(screen.getAllByRole("menuitem").map((i) => i.textContent)).toEqual([S.projects.closeTab]);
  });

  it("Settings lists the projects with Rename and Remove, and Remove goes through the same confirmation", async () => {
    boot([stored(1), stored(2)], {}, "#/settings?section=projects");
    const row = (await screen.findByRole("button", { name: S.projects.settingsRemove("app2") })).closest("li")!;
    expect(row.textContent).toContain("/src/app2");
    fireEvent.click(within(row).getByRole("button", { name: S.projects.settingsRename("app2") }));
    fireEvent.change(await screen.findByLabelText(S.projects.renameLabel), { target: { value: "app-two" } });
    fireEvent.click(screen.getByRole("button", { name: S.projects.renameConfirm }));
    await waitFor(() => expect(callsOf("project_rename")[0]?.args).toEqual({ id: id(2), name: "app-two", expectRev: 1 }));
    const again = (await screen.findByRole("button", { name: S.projects.settingsRemove("app-two") }));
    fireEvent.click(again);
    const dlg = await screen.findByRole("alertdialog");
    expect(dlg.textContent).toContain("/src/app2");
    fireEvent.click(within(dlg).getByRole("button", { name: S.projects.removeConfirm }));
    await waitFor(() => expect(callsOf("project_archive")).toHaveLength(1));
  });
});

describe("a project the person removed stays out of the list", () => {
  const camp = [{ slug: "c", goal: "g", status: "done" }] as never;
  const target = { c: { session_id: "s", run_id: "r", cwd: "/src/gone/" } } as never;
  it("an archived store project hides the runs recorded in its folder, or under it", () => {
    const gone = { ...stored(3, "gone", "/src/gone"), archived: "2026-12-01T10:00:00Z" };
    expect(groupProjects(camp, target, [gone as never]).projects).toEqual([]);
    expect(groupProjects(camp, { c: { session_id: "s", run_id: "r", cwd: "/src/gone/sub" } } as never, [gone as never]).projects).toEqual([]);
  });
  it("a sibling that only shares the prefix, or an active project at the same folder, still shows", () => {
    const gone = { ...stored(3, "gone", "/src/gone"), archived: "2026-12-01T10:00:00Z" };
    expect(groupProjects(camp, { c: { session_id: "s", run_id: "r", cwd: "/src/gone-2" } } as never, [gone as never]).projects.map((p) => p.name)).toEqual(["gone-2"]);
    const back = stored(4, "gone-again", "/src/gone");
    expect(groupProjects(camp, target, [gone as never, back as never]).projects.map((p) => p.name)).toEqual(["gone-again"]);
  });
});

describe("S24: screen-reader labels", () => {
  it("the Director-General card's name has separators between its parts", async () => {
    boot([stored(1)]);
    const card = (await screen.findByRole("complementary", { name: S.column.label("app1") }));
    const dg = within(card).getByRole("button", { name: /Director/i });
    expect(dg.textContent).not.toContain(`${S.column.noRun}${S.column.waiting}`);
    expect(dg.textContent?.replace(/\s+/g, " ")).toContain(`${S.column.noRun}, ${S.column.waiting}`);
  });
  it("the welcome's key hint has a text alternative that names the keys, and the keycaps stay out of the name", async () => {
    boot([], {}, "#/launch");
    const hint = await waitFor(() => { const h = document.querySelector(".v-wel__hint"); expect(h).toBeTruthy(); return h as HTMLElement; });
    expect(within(hint).getByText(S.welcome.keysSpoken).className).toContain("v-sr");
    expect(hint.querySelector(".v-wel__hint-vis")?.getAttribute("aria-hidden")).toBe("true");
  });
  it("the folder path example is a hint, never a placeholder that a screen reader can read as the value", async () => {
    boot([], {}, "#/launch");
    const field = (await screen.findByLabelText(S.welcome.folder.pathLabel)) as HTMLInputElement;
    expect(field.getAttribute("placeholder")).toBeNull();
    expect(field.value).toBe("");
    expect(field.getAttribute("aria-describedby")).toBeTruthy();
    expect(document.getElementById(field.getAttribute("aria-describedby")!)?.textContent).toBe(S.welcome.folder.pathExample);
  });
});

describe("review: the project that is really acted on", () => {
  const camp = (slug: string, status = "done") => ({ slug, goal: "g", status, created: "2026-11-01 09:00", updated: "2026-11-02 09:00" });
  const run = (cwd: string, slug: string) => ({
    list_campaigns: { campaigns: [camp(slug, "active")] },
    resume_targets: { targets: {} as Record<string, unknown> }, // a Codex run cannot resume: no resume target
    active_runs: { count: 1, runs: [{ run_id: "r9", campaign: slug, stream: "s", session_id: "s", project: id(2) }] },
    crew: { id: "lead", kind: "lead", title: "Lead", engine_id: null, role: null, status: "in_progress", overlays: [], children: [] },
    _cwd: cwd,
  });

  it("refuses Remove for a project whose live run has no resume target (Codex): the run's pinned project decides", async () => {
    const { _cwd, ...over } = run("/src/app2", "codex-1");
    void _cwd;
    boot([stored(1), stored(2)], over);
    const nav = within(await tabsNav());
    await waitFor(() => expect(nav.getByRole("link", { name: /app2/ })).toBeTruthy());
    fireEvent.contextMenu(nav.getByRole("link", { name: /app2/ }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.remove }));
    const dlg = await screen.findByRole("alertdialog");
    expect(dlg.textContent).toContain(S.projects.liveBody("app2"));
    expect(within(dlg).queryByRole("button", { name: S.projects.removeConfirm })).toBeNull();
    expect(callsOf("project_archive")).toHaveLength(0);
  });

  const withWorktree = (over: Record<string, unknown> = {}) => {
    worktreeOf = { "/src/app2-wt": "/src/app2" };
    return {
      list_campaigns: { campaigns: [camp("wt-1")] },
      resume_targets: { targets: { "wt-1": { session_id: "s", run_id: "r", cwd: "/src/app2-wt" } } },
      ...over,
    };
  };

  it("a worktree placeholder acts on its registered project: the dialog names that project and its folder, and the call is its archive, with no add", async () => {
    boot([stored(1), stored(2)], withWorktree());
    const nav = within(await tabsNav());
    fireEvent.contextMenu(await nav.findByRole("link", { name: "app2-wt" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.remove }));
    const dlg = await screen.findByRole("alertdialog");
    expect(dlg.getAttribute("aria-labelledby") && document.getElementById(dlg.getAttribute("aria-labelledby")!)?.textContent).toBe(S.projects.removeTitle("app2"));
    expect(dlg.textContent).toContain("/src/app2");
    fireEvent.click(within(dlg).getByRole("button", { name: S.projects.removeConfirm }));
    await waitFor(() => expect(callsOf("project_archive")).toHaveLength(1));
    expect(callsOf("project_archive")[0].args).toEqual({ id: id(2), expectRev: 1 });
    expect(callsOf("project_add")).toHaveLength(0);
    // Both the main tab and its worktree placeholder are gone, and stay gone on a relaunch.
    await waitFor(() => expect(nav.queryByRole("link", { name: "app2" })).toBeNull());
    expect(nav.queryByRole("link", { name: "app2-wt" })).toBeNull();
    cleanup(); forgetRead();
    boot(all, withWorktree(), `#/p/${id(1)}/orch`);
    const again = within(await tabsNav());
    await waitFor(() => expect(again.getByRole("link", { name: "app1" })).toBeTruthy());
    expect(again.queryByRole("link", { name: /app2/ })).toBeNull();
  });

  it("Rename on a worktree placeholder renames its registered project, not a folder it never registered", async () => {
    boot([stored(1), stored(2)], withWorktree());
    const nav = within(await tabsNav());
    fireEvent.contextMenu(await nav.findByRole("link", { name: "app2-wt" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.rename }));
    expect(((await screen.findByLabelText(S.projects.renameLabel)) as HTMLInputElement).value).toBe("app2");
    fireEvent.change(screen.getByLabelText(S.projects.renameLabel), { target: { value: "Billing" } });
    fireEvent.click(screen.getByRole("button", { name: S.projects.renameConfirm }));
    await waitFor(() => expect(callsOf("project_rename")[0]?.args).toEqual({ id: id(2), name: "Billing", expectRev: 1 }));
    expect(callsOf("project_add")).toHaveLength(0);
  });

  it("a live run of the registered project blocks Remove from its worktree placeholder too", async () => {
    boot([stored(1), stored(2)], withWorktree({ active_runs: { count: 1, runs: [{ run_id: "r9", campaign: "x", stream: "s", session_id: "s", project: id(2) }] } }));
    const nav = within(await tabsNav());
    fireEvent.contextMenu(await nav.findByRole("link", { name: "app2-wt" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.remove }));
    expect((await screen.findByRole("alertdialog")).textContent).toContain(S.projects.liveBody("app2"));
  });

  it("when the core's owner answer only arrives at click time, nothing is added or archived and the person is told", async () => {
    worktreeOf = { "/src/app2-wt": "/src/app2" };
    let asked = 0;
    boot([stored(1), stored(2)], {
      list_campaigns: { campaigns: [camp("wt-1")] },
      resume_targets: { targets: { "wt-1": { session_id: "s", run_id: "r", cwd: "/src/app2-wt" } } },
      project_for_folder: (a?: Record<string, unknown>) => {
        if (++asked <= 1) throw { error: "projects_unavailable", detail: "busy" };
        return { project_id: all.find((p) => worktreeOf[String(a?.path)] === p.root)?.id ?? "p_unsorted" };
      },
    });
    const nav = within(await tabsNav());
    fireEvent.contextMenu(await nav.findByRole("link", { name: "app2-wt" }));
    fireEvent.click(screen.getByRole("menuitem", { name: S.projects.remove }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: S.projects.removeConfirm }));
    await waitFor(() => expect(screen.getByRole("alertdialog").textContent).toContain(S.projects.ownedElsewhere));
    expect(callsOf("project_add")).toHaveLength(0);
    expect(callsOf("project_archive")).toHaveLength(0);
  });
});
