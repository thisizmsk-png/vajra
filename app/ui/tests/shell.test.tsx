// Shell B (FG-03): project tabs in the title bar, the project column, view tabs, the inspector, the status bar.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { useSyncExternalStore } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import { fakeIpc } from "./fakeIpc";
import { Shell } from "../src/Shell";
import { useRoute } from "../src/router";
import { REGISTRY } from "../src/screens/registry";
import { projectId } from "../src/projects/adapter";
import { inboxBadge } from "../src/shell/ViewTabs";
import { S } from "../strings";
import { DEFAULT_PREFERENCES } from "../src/preferenceContract";

const node = (id: string, kind: string, title: string, status: string, children: unknown[] = [], role: string | null = null) =>
  ({ id, kind, title, engine_id: null, role, status, overlays: [], children });
const crew = node("lead", "lead", "Lead", "in_progress", [
  node("run:r1", "run", "Add rate limits", "in_progress", [
    node("task:t2", "task", "t2 Token bucket", "in_progress", [node("agent:backend", "worker", "Backend", "in_progress", [], "Backend")]),
    node("task:t4", "task", "t4 Retry-After", "question", [node("agent:sepoy-1", "worker", "Backend worker 1", "question", [], "Backend worker 1")]),
  ]),
]);
const API = projectId("/src/api");
const WEB = projectId("/src/web");
const replies = (over: Record<string, unknown> = {}) => ({
  preflight: { rows: [], start_enabled: false },
  list_campaigns: { campaigns: [
    { slug: "api-1", goal: "Add rate limits", status: "active", passing: 1, total: 5, created: "2026-11-01 09:00", updated: "2026-11-08 09:00" },
    { slug: "web-1", goal: "Fix the login loop", status: "stopped", passing: 2, total: 4, created: "2026-11-03 09:00", updated: "2026-11-07 09:00" },
    { slug: "loose", goal: "Started in a terminal", status: "done", updated: "2026-11-02 09:00" },
  ] },
  resume_targets: { targets: { "api-1": { session_id: "s", run_id: "r1", cwd: "/src/api" }, "web-1": { session_id: "s2", run_id: "r2", cwd: "/src/web" } } },
  active_runs: { count: 1, runs: [{ run_id: "r1", campaign: "api-1", stream: "s", session_id: "s" }] },
  inbox: { count: 2, items: [
    { id: "i1", kind: "question", campaign: "api-1", origin: "app", created: "", age_s: 5, title: "Which key?", body: "", actions: [] },
    { id: "i2", kind: "plan", campaign: "api-1", origin: "app", created: "", age_s: 9, title: "Deploy", body: "", actions: [] },
  ] },
  crew,
  ...over,
});

let ipc: ReturnType<typeof fakeIpc>;
const boot = (hash = "", over: Record<string, unknown> = {}) => {
  window.location.hash = hash;
  ipc = fakeIpc(replies(over));
  setTransport(ipc.transport);
  return render(<Shell />);
};
const tabs = () => within(screen.getByRole("navigation", { name: S.frame.projects }));
const key = (k: string, mods: Partial<KeyboardEventInit> = { metaKey: true }) => act(() => { fireEvent.keyDown(window, { key: k, ...mods }); });

/** An in-memory Storage: the test runtime's own localStorage is not a usable one. */
function memoryStorage(): Storage {
  const m = new Map<string, string>();
  return {
    get length() { return m.size; }, clear: () => m.clear(), getItem: (k) => m.get(k) ?? null, key: (i) => [...m.keys()][i] ?? null,
    removeItem: (k) => { m.delete(k); }, setItem: (k, v) => { m.set(k, String(v)); },
  };
}
beforeEach(() => {
  // jsdom has no modal dialog: model showModal/close the way browsers do.
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) { this.removeAttribute("open"); };
  Object.defineProperty(window, "localStorage", { configurable: true, value: memoryStorage() });
  Object.defineProperty(window, "innerWidth", { configurable: true, value: 1440 });
});
afterEach(() => { cleanup(); setTransport(); window.location.hash = ""; });

describe("Shell B frame (FG-03)", () => {
  it("says a down core once, on Home, not again in the title bar; another screen keeps the title bar's line", async () => {
    const down = () => new Error("no answer");
    const over = { preflight: down, list_campaigns: down, resume_targets: down, active_runs: down, inbox: down, preferences_read: down };
    boot("", over);
    expect(await screen.findByText(S.home.coreDown)).toBeTruthy();
    await act(async () => { await new Promise((r) => setTimeout(r, 20)); });
    expect(screen.queryByText(S.frame.loadFailed)).toBeNull();
    expect(screen.getAllByRole("button", { name: S.states.retry })).toHaveLength(1);
    cleanup();
    boot("#/settings", over);
    expect(await screen.findByText(S.frame.loadFailed)).toBeTruthy();
  });

  it("keeps the title bar's line and retry on Home when the core answers the project list with an error and the checks pass", async () => {
    const fail = () => { throw { error: "io_error", detail: "the project index is unreadable" }; };
    boot("", { list_campaigns: fail });
    expect(await screen.findByText(S.frame.loadFailed)).toBeTruthy();
    expect(screen.queryByText(S.home.coreDown)).toBeNull();
    const retry = screen.getAllByRole("button", { name: S.states.retry }).find((b) => b.classList.contains("v-sb-btn"));
    expect(retry).toBeTruthy();
    const before = ipc.calls.filter((c) => c.cmd === "list_campaigns").length;
    fireEvent.click(retry!);
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "list_campaigns").length).toBeGreaterThan(before));
  });

  it("when only the project list gets no answer, Home still says the core is down, so the quiet title bar never hides it", async () => {
    boot("", { list_campaigns: () => new Error("no answer") });
    expect(await screen.findByText(S.home.coreDown)).toBeTruthy();
    expect(screen.queryByText(S.frame.loadFailed)).toBeNull();
  });

  it("has no static list of screens: the title bar lists projects, Unsorted last", async () => {
    boot();
    await waitFor(() => expect(tabs().getAllByRole("link")).toHaveLength(3));
    expect(tabs().getAllByRole("link").map((l) => l.textContent)).toEqual([
      expect.stringContaining("api"), expect.stringContaining("web"), expect.stringContaining(S.projects.unsorted),
    ]);
    for (const old of [S.nav.home, S.nav.run, S.nav.crew, S.nav.chat]) {
      expect(screen.queryByRole("link", { name: old })).toBeNull();
    }
    // History is a project view tab beside Inbox (walkthrough F7), never a global screen in the title bar.
    expect(tabs().queryByRole("link", { name: S.nav.history })).toBeNull();
  });

  it("keeps urgent states visible on the tabs: needs-you count, stopped", async () => {
    boot();
    const api = await waitFor(() => tabs().getByRole("link", { name: S.frame.tabName("api", S.frame.needsYou(2)) }));
    expect(api.textContent).toContain(S.frame.needsYou(2));
    expect(tabs().getByRole("link", { name: S.frame.tabName("web", S.frame.stopped) })).toBeTruthy();
  });

  it("opens the project that owns the live run, with its Director-General leading that run and its workers", async () => {
    boot();
    const col = await screen.findByRole("complementary", { name: S.column.label("api") });
    expect(tabs().getByRole("link", { name: /^api/ }).getAttribute("aria-current")).toBe("page");
    await waitFor(() => expect(within(col).getByText(S.column.leading("r1"))).toBeTruthy());
    expect(within(col).getByText(S.views.orch)).toBeTruthy();
    expect(within(col).getByText("Backend")).toBeTruthy();
    expect(within(col).getByText("t4 Retry-After")).toBeTruthy();
  });

  it("switching project shows only that project's sessions", async () => {
    boot();
    const col = await screen.findByRole("complementary", { name: S.column.label("api") });
    await waitFor(() => expect(within(col).getAllByText("Add rate limits").length).toBeGreaterThan(0));
    expect(within(col).queryAllByText("Fix the login loop")).toHaveLength(0);
    fireEvent.click(tabs().getByRole("link", { name: /^web/ }));
    const web = await screen.findByRole("complementary", { name: S.column.label("web") });
    expect(within(web).getAllByText("Fix the login loop").length).toBeGreaterThan(0);
    expect(within(web).queryAllByText("Add rate limits")).toHaveLength(0);
    expect(within(web).getByText(S.column.noRun)).toBeTruthy();
  });

  it("shows a folder path on one line with a tooltip, and the Unsorted sentence as a paragraph that wraps", async () => {
    boot();
    const col = await screen.findByRole("complementary", { name: S.column.label("api") });
    const path = within(col).getByText("/src/api");
    expect(path.className).toBe("v-pcol__path");
    expect(path.parentElement?.getAttribute("title")).toBe("/src/api");
    fireEvent.click(tabs().getByRole("link", { name: new RegExp(`^${S.projects.unsorted}`) }));
    const loose = await screen.findByRole("complementary", { name: S.column.label(S.projects.unsorted) });
    const hint = within(loose).getByText(S.projects.unsortedHint);
    expect(hint.tagName).toBe("P");
    expect(hint.className).toContain("v-pcol__meta--hint");
    expect(loose.querySelector(".v-pcol__path")).toBeNull();
  });

  it("lets the Unsorted sentence wrap: its rule undoes the one-line row and never cuts the text", () => {
    const css = readFileSync(resolve(__dirname, "../src/shell/frame.css"), "utf8");
    const rule = /\.v-pcol__meta--hint\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(rule).toMatch(/height:\s*auto/);
    expect(rule).toMatch(/display:\s*block/);
    expect(rule).not.toMatch(/nowrap|ellipsis|overflow:\s*hidden/);
  });

  it("Cmd+1..n switch projects in tab order", async () => {
    boot();
    await waitFor(() => expect(tabs().getAllByRole("link")).toHaveLength(3));
    key("2");
    expect(window.location.hash.startsWith(`#/p/${WEB}/`)).toBe(true);
    key("1");
    expect(window.location.hash.startsWith(`#/p/${API}/`)).toBe(true);
  });

  it("from the Files view, the project tabs keep the Files view", async () => {
    boot(`#/p/${API}/files`);
    await waitFor(() => expect(tabs().getAllByRole("link")).toHaveLength(3));
    for (const a of tabs().getAllByRole("link")) expect(a.getAttribute("href")).toMatch(/\/files$/);
  });

  it("Cmd+B folds the project column away and back, and remembers it", async () => {
    const view = boot();
    await screen.findByRole("complementary", { name: S.column.label("api") });
    key("b");
    expect(screen.queryByRole("complementary", { name: S.column.label("api") })).toBeNull();
    view.unmount();
    boot();
    await waitFor(() => expect(tabs().getAllByRole("link")).toHaveLength(3));
    expect(screen.queryByRole("complementary", { name: S.column.label("api") })).toBeNull();
    key("b");
    expect(await screen.findByRole("complementary", { name: S.column.label("api") })).toBeTruthy();
  });

  it("starts with the inspector closed below 1440 px wide, and Cmd+I opens it", async () => {
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 1280 });
    boot();
    await screen.findByRole("complementary", { name: S.column.label("api") });
    expect(screen.queryByRole("complementary", { name: S.frame.inspector })).toBeNull();
    key("i");
    expect(screen.getByRole("complementary", { name: S.frame.inspector })).toBeTruthy();
  });

  it("the column and inspector toggles keep one name; aria-pressed carries the state (WCAG 4.1.2)", async () => {
    boot();
    await screen.findByRole("complementary", { name: S.column.label("api") });
    const column = screen.getByRole("button", { name: S.frame.column });
    const inspector = screen.getByRole("button", { name: S.frame.inspector });
    expect(column.getAttribute("aria-pressed")).toBe("true");
    expect(inspector.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(column);
    fireEvent.click(inspector);
    expect(screen.getByRole("button", { name: S.frame.column }).getAttribute("aria-pressed")).toBe("false");
    expect(screen.getByRole("button", { name: S.frame.inspector }).getAttribute("aria-pressed")).toBe("false");
  });

  it("opens the inspector by default from 1440 px", async () => {
    boot();
    expect(await screen.findByRole("complementary", { name: S.frame.inspector })).toBeTruthy();
  });

  it("switches views with the header tabs, and a worker opens as its own tab", async () => {
    boot();
    const views = within(await screen.findByRole("navigation", { name: S.frame.views }));
    expect(views.getByRole("link", { name: S.views.orch }).getAttribute("aria-current")).toBe("page");
    const col = await screen.findByRole("complementary", { name: S.column.label("api") });
    fireEvent.click(await within(col).findByRole("button", { name: /Backend worker 1/ }));
    await waitFor(() => expect(window.location.hash).toBe(`#/p/${API}/worker?slug=api-1&id=r1&worker=sepoy-1`));
    expect((await views.findByRole("link", { name: "Backend worker 1" })).getAttribute("aria-current")).toBe("page");
    fireEvent.click(views.getByRole("button", { name: S.frame.closeTab("Backend worker 1") }));
    expect(views.queryByRole("link", { name: "Backend worker 1" })).toBeNull();
    expect(window.location.hash).toBe(`#/p/${API}/orch`);
  });

  it("Open on an inbox item goes to the project the core filed it under, even when its campaign's folder says another", async () => {
    const A = "p_01JC3H0000000000000000000A";
    const W = "p_01JC3H0000000000000000000B";
    const stored = (id: string, root: string) => ({ schema: "vajra.project/1", id, name: root.split("/").pop(), root, root_key: {}, created: "2026-11-01T09:00:00Z", archived: null, rev: 1 });
    boot("#/inbox", {
      project_list: { projects: [stored(A, "/src/api"), stored(W, "/src/web")], skipped: 0, truncated: false },
      inbox: { count: 1, items: [{ id: "i9", kind: "question", campaign: "api-1", project_id: W, origin: "app", created: "", age_s: 5, title: "Which key?", body: "", actions: [] }] },
    });
    const open = await screen.findByRole("button", { name: S.inbox.open });
    fireEvent.click(open);
    await waitFor(() => expect(window.location.hash).toContain(`#/p/${W}/`));
    await waitFor(() => expect(tabs().getByRole("link", { name: /^web/ }).getAttribute("aria-current")).toBe("page"));
    expect(tabs().getByRole("link", { name: /^api/ }).getAttribute("aria-current")).not.toBe("page");
  });

  it("History opens a campaign of another project in that project's frame", async () => {
    boot(`#/p/${API}/history`);
    fireEvent.click(await screen.findByRole("button", { name: "web-1" }));
    await waitFor(() => expect(tabs().getByRole("link", { name: /^web/ }).getAttribute("aria-current")).toBe("page"));
    expect(tabs().getByRole("link", { name: /^api/ }).getAttribute("aria-current")).not.toBe("page");
  });

  it("places an old campaign link in its project: #/run?slug=web-1 is web's Review", async () => {
    boot("#/run?slug=web-1");
    await waitFor(() => expect(tabs().getByRole("link", { name: /^web/ }).getAttribute("aria-current")).toBe("page"));
    expect(within(screen.getByRole("navigation", { name: S.frame.views })).getByRole("link", { name: S.views.review }).getAttribute("aria-current")).toBe("page");
  });

  it("has a status bar with the live runs and Settings, and no phone button while pairing is not built", async () => {
    boot();
    const bar = screen.getByRole("contentinfo", { name: S.frame.status });
    await waitFor(() => expect(within(bar).getByText(S.frame.runs(1))).toBeTruthy());
    expect(within(bar).queryByRole("button", { name: /phone/i })).toBeNull();
    fireEvent.click(within(bar).getByRole("button", { name: S.views.settings }));
    expect(window.location.hash).toMatch(/\/settings$/);
  });

  it("Settings hides the project column, keeps the way back, and the column returns on leaving", async () => {
    boot();
    const col = { name: S.column.label("api") };
    await screen.findByRole("complementary", col);
    fireEvent.click(within(screen.getByRole("contentinfo", { name: S.frame.status })).getByRole("button", { name: S.views.settings }));
    const title = await screen.findByRole("heading", { level: 1, name: S.settings.sections.providers.title });
    expect(title.closest(".v-pagehead")).toBeTruthy();
    expect(screen.queryByRole("complementary", col)).toBeNull();
    // Nothing can flip the stored fold choice from here: no status bar button, and ⌘B does nothing.
    expect(within(screen.getByRole("contentinfo", { name: S.frame.status })).queryByRole("button", { name: S.frame.column })).toBeNull();
    key("b");
    const back = screen.getByRole("link", { name: S.settings.backTo("api") });
    fireEvent.click(back);
    expect(await screen.findByRole("complementary", col)).toBeTruthy();
  });

  it("with no projects yet: no column, the welcome checklist, and Add project", async () => {
    boot("", { list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] } });
    expect(await screen.findByRole("heading", { name: S.welcome.title })).toBeTruthy();
    expect(screen.getByRole("button", { name: S.frame.addProject })).toBeTruthy();
    expect(screen.queryByRole("complementary", { name: /project$/ })).toBeNull();
  });

  it("offers to add repositories found on this Mac, and adds only the ones picked", async () => {
    const found = [{ root: "/src/alpha", name: "alpha", worktrees: 2 }, { root: "/src/beta", name: "beta", worktrees: 0 }];
    // The header offer shows where the welcome does not: on the launcher that Add project opens.
    boot("#/orch?new=1", {
      list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] },
      project_discover: { found, truncated: false },
      project_add: { outcome: "created", project: {} },
    });
    fireEvent.click(await screen.findByRole("button", { name: S.frame.welcome.offerShort(2) }));
    expect(await screen.findByText(S.frame.welcome.offer(2))).toBeTruthy();
    expect(screen.getByText(S.frame.welcome.worktrees(2))).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox", { name: /beta/ })); // untick beta
    fireEvent.click(screen.getByRole("button", { name: S.frame.welcome.add(1) }));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "project_add")).toHaveLength(1));
    expect(ipc.calls.find((c) => c.cmd === "project_add")?.args).toMatchObject({ path: "/src/alpha" });
  });

  it("keeps the sheet and the failure notice when the reload fills the project list after a mixed batch", async () => {
    const found = [{ root: "/src/alpha", name: "alpha", worktrees: 0 }, { root: "/src/beta", name: "beta", worktrees: 0 }];
    let listed = false;
    boot("#/orch?new=1", {
      list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] },
      project_discover: { found, truncated: false },
      project_list: () => ({ projects: listed ? [{ id: "p_alpha", name: "alpha", root: "/src/alpha", rev: 1 }] : [], skipped: 0, truncated: false }),
      project_add: (a: { path: string }) => { if (a.path === "/src/beta") throw { error: "not_a_project" }; listed = true; return { outcome: "created", project: {} }; },
    });
    fireEvent.click(await screen.findByRole("button", { name: S.frame.welcome.offerShort(2) }));
    fireEvent.click(await screen.findByRole("button", { name: S.frame.welcome.add(2) }));
    expect(await screen.findByText(S.frame.welcome.partial(1, 1))).toBeTruthy();
    expect(screen.getByRole("button", { name: S.frame.welcome.add(1) })).toBeTruthy(); // retry stays available
    expect(ipc.calls.filter((c) => c.cmd === "project_list")).toHaveLength(1); // no reload until dismissed
    fireEvent.click(screen.getByRole("button", { name: S.frame.welcome.cancel }));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "project_list").length).toBeGreaterThan(1));
  });

  it("offers Import existing worktrees beside Add project and in the palette, and scans only when chosen (US-1.4)", async () => {
    const scan = { repos: [], layout: { git: "recognised", transcripts: "recognised" }, truncated: false };
    boot("#/orch?new=1", { list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] }, project_discover: { found: [], truncated: false }, import_scan: scan });
    const btn = await screen.findByRole("button", { name: S.frame.importer.open });
    expect(btn.previousElementSibling?.textContent).toBe(S.frame.addProject);
    expect(ipc.calls.some((c) => c.cmd === "import_scan")).toBe(false);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: S.palette.title });
    fireEvent.click(within(dialog).getByRole("option", { name: new RegExp(S.frame.importer.open) }));
    expect(await screen.findByRole("dialog", { name: S.frame.importer.title })).toBeTruthy();
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "import_scan")).toHaveLength(1));
  });

  it("shows no offer when nothing is found", async () => {
    boot("#/orch?new=1", { list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] }, project_discover: { found: [], truncated: false } });
    await screen.findByRole("heading", { name: S.home.start });
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "project_discover")).toBe(true));
    expect(screen.queryByRole("button", { name: /found here/ })).toBeNull();
  });

  const EMPTY = { list_campaigns: { campaigns: [] }, resume_targets: { targets: {} }, active_runs: { count: 0, runs: [] }, inbox: { count: 0, items: [] } };

  // With no projects the welcome checklist is the first screen; Add project leaves it for the launcher.
  it("on the welcome, Add project opens the folder picker and leaves the welcome for the launcher", async () => {
    boot("", { ...EMPTY, "plugin:dialog|open": "/Users/me/code/app" });
    await screen.findByRole("heading", { name: S.welcome.title });
    expect(screen.queryByLabelText(S.home.repo)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect((screen.getByLabelText(S.home.repo) as HTMLInputElement).value).toBe("/Users/me/code/app"));
    expect(screen.queryByRole("heading", { name: S.welcome.title })).toBeNull();
  });

  it("on the launcher with no projects, Add project opens the folder picker; a pick fills the Repository folder field and focuses it", async () => {
    boot("#/orch?new=1", { ...EMPTY, "plugin:dialog|open": "/Users/me/code/app" });
    await screen.findByRole("heading", { name: S.home.start });
    expect(document.activeElement).not.toBe(screen.getByLabelText(S.home.repo));
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect((screen.getByLabelText(S.home.repo) as HTMLInputElement).value).toBe("/Users/me/code/app"));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText(S.home.repo)));
    expect(ipc.calls.some((c) => c.cmd === "plugin:dialog|open")).toBe(true);
  });

  // F-G2-1: the picked folder was only typed into the field, so the core refused the run: "This folder is not a project".
  it("Add project registers the picked folder as a project, and a run then starts in it", async () => {
    const ID = "p_01JC3H0000000000000000000B";
    const root = "/Users/me/code/app";
    const added: { id: string; root: string }[] = [];
    const project = () => ({ schema: "vajra.project/1", id: ID, name: "app", root, root_key: {}, created: "2026-11-01T09:00:00Z", archived: null, rev: 1 });
    const prefs = { schema: "vajra.preferences/1", rev: 0, project_id: null, caps: { active_runs: 1, workers_per_run: 16, editable: false }, global: { ...DEFAULT_PREFERENCES }, overrides: {}, effective: { ...DEFAULT_PREFERENCES }, sources: Object.fromEntries(Object.keys(DEFAULT_PREFERENCES).map((k) => [k, "global"])) };
    boot("#/orch?new=1", {
      ...EMPTY,
      preferences_read: (a?: Record<string, unknown>) => (a?.projectId ? Promise.reject(new Error("invalid_project")) : prefs),
      preflight: { rows: [], start_enabled: true },
      "plugin:dialog|open": root,
      project_list: () => ({ projects: added.map(project), skipped: 0, truncated: false }),
      project_add: (a?: Record<string, unknown>) => { added.push({ id: ID, root: String(a?.path) }); return { outcome: "created", project: project() }; },
      project_for_folder: (a?: Record<string, unknown>) => ({ project_id: added.some((p) => p.root === a?.path) ? ID : "p_unsorted" }),
      // The core's own rule: a run in a folder that is not a project is refused.
      act_start_run: (a?: Record<string, unknown>) => {
        if (!added.some((p) => p.root === a?.cwd)) throw { error: "not_a_project", detail: "This folder is not a project. Add it as a project first.", action: "add_project", path: a?.cwd };
        return { receipt: { state: "done" }, result: { campaign: "deliver-1", run_id: "r1", stream: "s1" } };
      },
    });
    await screen.findByRole("heading", { name: S.home.start });
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "project_add" && c.args?.path === root)).toBe(true));
    await waitFor(() => expect((screen.getByLabelText(S.home.repo) as HTMLInputElement).value).toBe(root));
    fireEvent.change(screen.getByLabelText(S.home.ask), { target: { value: "fix the bug" } });
    await waitFor(() => expect((screen.getByRole("button", { name: S.home.startButton }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: S.home.startButton }));
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "act_start_run")).toBe(true));
    const start = ipc.calls.find((c) => c.cmd === "act_start_run")!.args as { envelope: { project_id: string }; cwd: string };
    expect(start.envelope.project_id).toBe(ID);
    expect(start.cwd).toBe(root);
    await waitFor(() => expect(window.location.hash).toContain("slug=deliver-1"));
    expect(screen.queryByText("This folder is not a project. Add it as a project first.")).toBeNull();
  });

  it("a folder the core refuses still fills the field, and Add project does not break", async () => {
    boot("#/orch?new=1", { ...EMPTY, "plugin:dialog|open": "/Users/me", project_add: () => { throw { error: "refused_folder", detail: "that folder cannot be a project" }; } });
    await screen.findByRole("heading", { name: S.home.start });
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect((screen.getByLabelText(S.home.repo) as HTMLInputElement).value).toBe("/Users/me"));
    // V09: the core's refusal is said beside the path at once, not held back until Start.
    const field = screen.getByLabelText(S.home.repo) as HTMLInputElement;
    await waitFor(() => expect(field.getAttribute("aria-invalid")).toBe("true"));
    expect(document.getElementById(field.getAttribute("aria-describedby")!.split(" ").pop()!)?.textContent).toContain("that folder cannot be a project");
    // A different path is a new question: the old refusal goes.
    fireEvent.change(field, { target: { value: "/Users/me/other" } });
    expect(field.getAttribute("aria-invalid")).not.toBe("true");
  });

  it("the folder picker beside the path returns focus to the path", async () => {
    boot("#/orch?new=1", { ...EMPTY, "plugin:dialog|open": "/Users/me/again" });
    await screen.findByRole("heading", { name: S.home.start });
    fireEvent.click(screen.getByRole("button", { name: S.folder.chooseLabel }));
    await waitFor(() => expect((screen.getByLabelText(S.home.repo) as HTMLInputElement).value).toBe("/Users/me/again"));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText(S.home.repo)));
  });

  it("cancelling the picker leaves everything as it was", async () => {
    boot("#/orch?new=1", { ...EMPTY, "plugin:dialog|open": null });
    await screen.findByRole("heading", { name: S.home.start });
    fireEvent.change(screen.getByLabelText(S.home.repo), { target: { value: "/typed/path" } });
    const hash = window.location.hash;
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "plugin:dialog|open")).toBe(true));
    await new Promise((r) => setTimeout(r, 20));
    expect((screen.getByLabelText(S.home.repo) as HTMLInputElement).value).toBe("/typed/path");
    expect(window.location.hash).toBe(hash);
  });

  it("when the picker cannot open, Add project still puts the cursor in the Repository folder field", async () => {
    boot("#/orch?new=1", { ...EMPTY, "plugin:dialog|open": () => { throw { error: "unavailable" }; } });
    await screen.findByRole("heading", { name: S.home.start });
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText(S.home.repo)));
  });

  // The launcher is a lazy chunk: from setup, Add project mounts it after the shell's focus request. The request waits
  // for the field to mount instead of giving up on the first look.
  it("from setup, Add project still focuses the Repository folder field once the launcher has loaded", async () => {
    boot("", { ...EMPTY, project_discover: { found: [], truncated: false }, "plugin:dialog|open": () => { throw { error: "unavailable" }; } });
    await screen.findByRole("heading", { name: S.welcome.title });
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText(S.home.repo)));
  });

  // A focus request that hasn't landed is dropped when you leave the launcher: coming back later must not take focus.
  it("leaving the launcher before its field appears drops the Add project focus request", async () => {
    let open = false;
    const listeners = new Set<() => void>();
    const setOpen = (v: boolean) => { open = v; listeners.forEach((l) => l()); };
    const orig = REGISTRY.orch;
    // A launcher whose Repository folder field mounts only when the test says, like a lazy chunk still loading.
    REGISTRY.orch = function SlowLauncher() {
      const shown = useSyncExternalStore((l) => { listeners.add(l); return () => listeners.delete(l); }, () => open);
      return shown ? <div className="v-launch__repo"><input aria-label="slow repo" /></div> : null;
    };
    try {
      boot("", { ...EMPTY, project_discover: { found: [], truncated: false }, "plugin:dialog|open": () => { throw { error: "unavailable" }; } });
      await screen.findByRole("heading", { name: S.welcome.title });
      fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
      await waitFor(() => expect(window.location.hash).toContain("new=1"));
      act(() => { window.location.hash = "#/history"; window.dispatchEvent(new HashChangeEvent("hashchange")); });
      act(() => { window.location.hash = "#/orch?new=1"; window.dispatchEvent(new HashChangeEvent("hashchange")); });
      act(() => setOpen(true));
      const field = await screen.findByLabelText("slow repo");
      await new Promise((r) => setTimeout(r, 50));
      expect(document.activeElement).not.toBe(field);
    } finally {
      REGISTRY.orch = orig;
    }
  });

  it("picking the same folder again after the field was edited applies it again, and keeps the other fields", async () => {
    boot("#/orch?new=1", { ...EMPTY, "plugin:dialog|open": "/Users/me/code/a" });
    await screen.findByRole("heading", { name: S.home.start });
    const field = () => screen.getByLabelText(S.home.repo) as HTMLInputElement;
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect(field().value).toBe("/Users/me/code/a"));
    fireEvent.change(field(), { target: { value: "/Users/me/code/b" } });
    fireEvent.change(screen.getByLabelText(S.home.ask), { target: { value: "keep this ask" } });
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect(field().value).toBe("/Users/me/code/a"));
    expect((screen.getByLabelText(S.home.ask) as HTMLTextAreaElement).value).toBe("keep this ask");
  });

  it("from inside a project, a picked folder opens the launcher with it in the Repository folder field", async () => {
    boot("", { "plugin:dialog|open": "/Users/me/code/other" });
    await screen.findByRole("navigation", { name: S.frame.projects });
    fireEvent.click(screen.getByRole("button", { name: S.frame.addProject }));
    await waitFor(() => expect(window.location.hash).toContain("new=1"));
    await waitFor(() => expect((screen.getByLabelText(S.home.repo) as HTMLInputElement).value).toBe("/Users/me/code/other"));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText(S.home.repo)));
  });

  it("does not poll while nothing runs (idle cost)", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      boot("", { active_runs: { count: 0, runs: [] } });
      await waitFor(() => expect(tabs().getAllByRole("link")).toHaveLength(3));
      const before = ipc.calls.filter((c) => c.cmd === "list_campaigns").length;
      await act(async () => { vi.advanceTimersByTime(10_000); });
      expect(ipc.calls.filter((c) => c.cmd === "list_campaigns").length).toBe(before);
    } finally { vi.useRealTimers(); }
  });

  it("contains a throwing view and recovers when you leave it", async () => {
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const orig = REGISTRY.crew;
    REGISTRY.crew = () => { throw new Error("boom"); };
    boot("#/crew");
    expect(screen.getByRole("alert").textContent).toContain(S.shell.errorTitle);
    act(() => {
      window.location.hash = "#/history";
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    await waitFor(() => expect(screen.queryByText(S.shell.errorTitle)).toBeNull());
    REGISTRY.crew = orig;
    err.mockRestore();
  });

  it("resets a failed view when only the params change", () => {
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const orig = REGISTRY.review;
    REGISTRY.review = function Review() {
      const [r] = useRoute();
      if (r.params.slug === "a") throw new Error("boom");
      return <p>review {r.params.slug}</p>;
    };
    boot("#/review?slug=a");
    expect(screen.getByRole("alert")).toBeTruthy();
    act(() => {
      window.location.hash = "#/review?slug=b";
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText("review b")).toBeTruthy();
    REGISTRY.review = orig;
    err.mockRestore();
  });
});

describe("History has a visible way in (walkthrough F7)", () => {
  it("shows a History tab beside Inbox that opens the project's History, not only the palette", async () => {
    boot(`#/p/${API}/orch`);
    const tab = await screen.findByRole("link", { name: S.views.history });
    expect(tab.getAttribute("href")).toBe(`#/p/${API}/history`);
    fireEvent.click(tab);
    await waitFor(() => expect(location.hash).toBe(`#/p/${API}/history`));
  });
});

describe("The Inbox tab counts campaign items only: run proposals live on the Director-General surface", () => {
  const item = (id: string, kind: string) => ({ id, kind, campaign: kind === "run_proposal" ? undefined : "api-1", origin: "app", created: "", age_s: 1, title: id, body: "", actions: [] }) as never;
  const proposal = { id: "proposal:1", kind: "run_proposal", origin: "app", source: "from the Director-General", created: "", age_s: 1, title: "Start a run?", body: "", ask: "do it", base: "main", rounds: 2, project: "/src/api", generation: 1, proposal_sha256: "ab".repeat(32), actions: ["start", "dismiss"] };
  const inboxTab = () => screen.getByRole("link", { name: new RegExp(`^${S.views.inbox}`) });

  it("counts a full list exactly, leaving proposals out; a cut list always says '+'; a full list with nothing to count shows nothing", () => {
    expect(inboxBadge([item("p", "plan"), item("q", "question"), item("r", "run_proposal")], 3)).toBe("2");
    expect(inboxBadge([item("p", "plan"), item("r", "run_proposal")], 40)).toBe("1+");
    expect(inboxBadge([item("r", "run_proposal")], 1)).toBe("");
    // A cut list whose sent items are all proposals may still hide campaign items: it says so, never nothing.
    expect(inboxBadge([item("r", "run_proposal")], 9)).toBe("+");
    expect(inboxBadge([], 5)).toBe("+");
    expect(inboxBadge([], 0)).toBe("");
  });

  it("uses the core's campaign-only count exactly when it sends one, past the cut and with proposals left out", () => {
    expect(inboxBadge([item("p", "plan"), item("r", "run_proposal")], 120, 57)).toBe("57");
    expect(inboxBadge([item("r", "run_proposal")], 9, 0)).toBe("");
    expect(inboxBadge([item("p", "plan"), item("q", "question"), item("r", "run_proposal")], 3, 2)).toBe("2");
  });

  it("Given the core sends campaign_count with a cut list, Then the tab gives that exact number, not a '+'", async () => {
    boot(`#/p/${API}/orch`, { inbox: { count: 120, campaign_count: 57, items: [...(replies().inbox as { items: unknown[] }).items, proposal] } });
    await waitFor(() => expect(inboxTab().textContent).toBe(`${S.views.inbox} 57`));
  });

  it("Given the fixture's plan, question and proposal, Then the tab reads Inbox 2, while the project still counts all three as needing you", async () => {
    boot(`#/p/${API}/orch`, { inbox: { count: 3, items: [...(replies().inbox as { items: unknown[] }).items, proposal] } });
    await waitFor(() => expect(inboxTab().textContent).toBe(`${S.views.inbox} 2`));
    expect(tabs().getByText(S.frame.needsYou(3))).toBeTruthy();
  });

  it("Given only a run proposal waiting, Then the Inbox tab shows no count", async () => {
    boot(`#/p/${API}/orch`, { inbox: { count: 1, items: [proposal] } });
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "inbox")).toBe(true));
    await waitFor(() => expect(inboxTab().textContent).toBe(S.views.inbox));
  });

  it("Given more waiting than the core sends, Then the tab gives the campaign count it has with a '+', not a wrong exact number", async () => {
    boot(`#/p/${API}/orch`, { inbox: { count: 120, items: [...(replies().inbox as { items: unknown[] }).items, proposal] } });
    await waitFor(() => expect(inboxTab().textContent).toBe(`${S.views.inbox} 2+`));
  });
});

describe("Preferences inside a project the core has not registered (PR 100 review)", () => {
  const view = { schema: "vajra.preferences/1", rev: 0, project_id: null, caps: { active_runs: 1, workers_per_run: 16, editable: false }, global: { ...DEFAULT_PREFERENCES }, overrides: {}, effective: { ...DEFAULT_PREFERENCES }, sources: Object.fromEntries(Object.keys(DEFAULT_PREFERENCES).map((k) => [k, "global"])) };
  it("Given a folder-derived project id, Then preferences are read as global defaults and Start is not blocked", async () => {
    // The core refuses any project scope that is not a T1 id, as the real store does.
    boot(`#/p/${API}/launch`, { preflight: { rows: [], start_enabled: true }, preferences_read: (a?: Record<string, unknown>) => a?.projectId ? Promise.reject(new Error("invalid_project")) : view });
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "preferences_read")).toBe(true));
    expect(ipc.calls.filter((c) => c.cmd === "preferences_read").map((c) => c.args?.projectId ?? null)).toEqual(expect.arrayContaining([null]));
    expect(ipc.calls.some((c) => c.cmd === "preferences_read" && c.args?.projectId)).toBe(false);
    await waitFor(() => expect(screen.getByRole("button", { name: S.home.startButton }).getAttribute("aria-disabled")).not.toBe("true"));
  });
});

describe("Run proposals of a registered project come from its own projection (#90 review)", () => {
  const T = "p_01JC3H0000000000000000000A";
  const registered = { project_list: { projects: [{ schema: "vajra.project/1", id: T, name: "Harbor API", root: "/src/api", root_key: {}, created: "2026-11-01T09:00:00Z", archived: null, rev: 2 }], skipped: 0, truncated: false } };
  const proposal = { id: "proposal:new", kind: "run_proposal", origin: "app", source: "from the Director-General", created: "", age_s: 1, title: "Start a run?", body: "Ship the new limits", ask: "Ship the new limits", base: "main", rounds: 1, project_id: T, project: "/src/api", generation: 1, proposal_sha256: "ab".repeat(32), actions: ["start", "dismiss"] };
  // The global read is full of older items and its cut left the new proposal out.
  const full = { count: 251, campaign_count: 250, items: Array.from({ length: 200 }, (_, i) => ({ id: `task:fill-${i}.t1`, kind: "task", campaign: "api-1", project_id: T, origin: "app", created: "", age_s: 900, title: `filler ${i}`, body: "", actions: ["open"] })) };
  const state = (proposals: unknown) => ({ schema: "vajra.project_state/1", project_id: T, rev: 7, unchanged: false, active_runs: 0, generations: { project: 1 }, workers: [], receipts: [], inbox: { ok: true, count: 251, items: [] }, proposals });

  it("Given the inbox cut left a new proposal out, Then the Director-General still shows it", async () => {
    boot(`#/p/${T}/orch`, { ...registered, inbox: full, project_state: state({ ok: true, count: 1, more: 0, items: [proposal] }) });
    const region = await screen.findByRole("region", { name: S.dg.proposals });
    expect(within(region).getByText("Ship the new limits")).toBeTruthy();
    expect(ipc.calls.some((c) => c.cmd === "project_state" && c.args?.projectId === T)).toBe(true);
  });

  it("Given the projection's proposals could not be read, Then the inbox is the fallback, never an empty list", async () => {
    boot(`#/p/${T}/orch`, { ...registered, inbox: { count: 1, items: [proposal] }, project_state: state({ ok: false, error: "io_error" }) });
    const region = await screen.findByRole("region", { name: S.dg.proposals });
    expect(within(region).getByText("Ship the new limits")).toBeTruthy();
  });
});

describe("The usage chip comes from the project state (#120 review)", () => {
  const T = "p_01JC3H0000000000000000000A";
  const registered = { project_list: { projects: [{ schema: "vajra.project/1", id: T, name: "Harbor API", root: "/src/api", root_key: {}, created: "2026-11-01T09:00:00Z", archived: null, rev: 2 }], skipped: 0, truncated: false } };
  const state = (usage: unknown) => ({ schema: "vajra.project_state/1", project_id: T, rev: 7, unchanged: false, active_runs: 0, generations: { project: 1 }, workers: [], receipts: [], inbox: { ok: true, count: 0, items: [] }, proposals: { ok: true, count: 0, more: 0, items: [] }, usage });
  const usage = { schema: "vajra.provider_usage/1", usage: [{ account: "claude", read_at: "2026-11-09T12:00:00Z", source: "cli", windows: [{ kind: "weekly", used_pct: 84, resets_at: null, warn: true }], amounts: null }] };

  it("Given the project state reports a warned window, Then the status bar shows the chip", async () => {
    boot(`#/p/${T}/orch`, { ...registered, project_state: state(usage) });
    const bar = await screen.findByLabelText(S.frame.status);
    await waitFor(() => expect(within(bar).getByRole("status").textContent).toBe("Claude Code 84% used this week."));
  });

  it("Given the usage changes later, Then the chip follows when the core announces a newer revision", async () => {
    const at = (pct: number) => ({ ...usage, usage: [{ ...usage.usage[0], windows: [{ kind: "weekly", used_pct: pct, resets_at: null, warn: true }] }] });
    let answer: unknown = state(at(84));
    boot(`#/p/${T}/orch`, { ...registered, project_state: () => answer });
    const bar = await screen.findByLabelText(S.frame.status);
    await waitFor(() => expect(within(bar).getByRole("status").textContent).toBe("Claude Code 84% used this week."));
    answer = { ...state(at(91)), rev: 8 };
    act(() => ipc.emit("changed", { streams: [], snapshot_needed: false, projects: [{ project_id: T, rev: 8 }] }));
    await waitFor(() => expect(within(bar).getByRole("status").textContent).toBe("Claude Code 91% used this week."), { timeout: 3000 });
  });

  it("Given nothing is near its limit, Then there is no chip", async () => {
    boot(`#/p/${T}/orch`, { ...registered, project_state: state({ ...usage, usage: [{ ...usage.usage[0], windows: [{ kind: "weekly", used_pct: 10, resets_at: null, warn: false }] }] }) });
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "project_state")).toBe(true));
    expect(within(screen.getByLabelText(S.frame.status)).queryByRole("status")).toBeNull();
  });
});

describe("Files: the side panel (⌘E), Open file (⌘P) and the Files view", () => {
  const T = "p_01JC3H0000000000000000000A";
  const registered = { project_list: { projects: [{ schema: "vajra.project/1", id: T, name: "Harbor API", root: "/src/api", root_key: {}, created: "2026-11-01T09:00:00Z", archived: null, rev: 2 }], skipped: 0, truncated: false } };
  const files = {
    ...registered,
    files_roots: { project_id: T, name: "Harbor API", root: "/src/api", worktrees: [] },
    files_list: { path: "", entries: [{ name: "README.md", path: "README.md", kind: "file", link: false, size: 9, ignored: false }], truncated: false, skipped: 0 },
    files_changed: { base: "abc", files: [], truncated: false },
    files_index: { paths: ["README.md", "src/main.ts"], truncated: false },
    files_read: (a?: Record<string, unknown>) => ({ path: a?.path, size: 9, kind: "text", text: "hello\n" }),
  };
  beforeEach(async () => { (await import("../src/files/open")).resetFiles(); (await import("../src/files/open")).setFilesPanel(false); });

  it("⌘E opens the side panel next to the view and closes it again; the palette offers it with its key", async () => {
    boot(`#/p/${T}/board`, files);
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "project_list")).toBe(true));
    await act(async () => {});
    expect(screen.queryByRole("tree", { name: S.files.tree })).toBeNull();
    key("e");
    const tree = await screen.findByRole("tree", { name: S.files.tree });
    expect(tree.closest("aside")?.getAttribute("aria-label")).toBe(S.files.panel);
    key("e");
    await waitFor(() => expect(screen.queryByRole("tree", { name: S.files.tree })).toBeNull());
    key("k");
    const dialog = await screen.findByRole("dialog", { name: S.palette.title });
    const option = within(dialog).getByRole("option", { name: new RegExp(S.frame.showFiles) });
    expect(option.getAttribute("aria-keyshortcuts")).toBe("Meta+E");
  });

  it("the side panel takes the inspector's place while open; ⌘I swaps them back", async () => {
    boot(`#/p/${T}/board`, files);
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "project_list")).toBe(true));
    await act(async () => {});
    const insp = () => screen.queryByRole("button", { name: S.frame.inspector });
    expect(insp()?.getAttribute("aria-pressed")).toBe("true");
    key("e");
    await screen.findByRole("tree", { name: S.files.tree });
    expect(insp()?.getAttribute("aria-pressed")).toBe("false");
    key("i");
    await waitFor(() => expect(screen.queryByRole("tree", { name: S.files.tree })).toBeNull());
    expect(insp()?.getAttribute("aria-pressed")).toBe("true");
  });

  it("⌘P opens Open file; Enter opens the match in the panel", async () => {
    boot(`#/p/${T}/orch`, files);
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "project_list")).toBe(true));
    await act(async () => {});
    key("p");
    const search = await screen.findByRole("combobox", { name: S.files.openFileSearch });
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "files_index" && c.args?.projectId === T)).toBe(true));
    fireEvent.change(search, { target: { value: "main" } });
    await screen.findByRole("option", { name: /main\.ts/ });
    fireEvent.keyDown(search, { key: "Enter" });
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "files_read" && c.args?.path === "src/main.ts")).toBe(true));
    expect(await screen.findByRole("button", { name: "main.ts", current: true })).toBeTruthy();
  });

  it("⌘P from Settings, where the side panel cannot show, goes to the Files view with the file open", async () => {
    boot(`#/p/${T}/settings`, files);
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "project_list")).toBe(true));
    await act(async () => {});
    key("p");
    const search = await screen.findByRole("combobox", { name: S.files.openFileSearch });
    fireEvent.change(search, { target: { value: "main" } });
    await screen.findByRole("option", { name: /main\.ts/ });
    fireEvent.keyDown(search, { key: "Enter" });
    await waitFor(() => expect(window.location.hash).toBe(`#/p/${T}/files`));
    expect(await screen.findByRole("tree", { name: S.files.tree })).toBeTruthy();
    expect(await screen.findByRole("button", { name: "main.ts", current: true })).toBeTruthy();
  });

  it("Open file lists files deleted since the base and opens one to its changes", async () => {
    boot(`#/p/${T}/orch`, {
      ...files,
      files_changed: { base: "abc", files: [{ path: "src/gone.ts", status: "D", from: null }], truncated: false },
      files_diff: { path: "src/gone.ts", kind: "deleted", base: "abc", base_hidden: true, base_text: null, notice: "unchecked" },
    });
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "project_list")).toBe(true));
    await act(async () => {});
    key("p");
    const search = await screen.findByRole("combobox", { name: S.files.openFileSearch });
    fireEvent.change(search, { target: { value: "gone" } });
    await screen.findByRole("option", { name: /gone\.ts/ });
    fireEvent.keyDown(search, { key: "Enter" });
    await waitFor(() => expect(ipc.calls.some((c) => c.cmd === "files_diff" && c.args?.path === "src/gone.ts")).toBe(true));
  });

  it("the Files view tab shows the full panel; a project the core has not registered gets no ⌘P and an explanation", async () => {
    boot(`#/p/${T}/files`, files);
    expect(await screen.findByRole("link", { name: S.views.files, current: "page" })).toBeTruthy();
    expect(await screen.findByRole("tree", { name: S.files.tree })).toBeTruthy();
    cleanup();
    boot(`#/p/${API}/files`, {});
    expect(await screen.findByText(S.files.notRegistered)).toBeTruthy();
    key("p");
    expect(screen.queryByRole("combobox", { name: S.files.openFileSearch })).toBeNull();
    expect(ipc.calls.some((c) => c.cmd.startsWith("files_"))).toBe(false);
  });
});

