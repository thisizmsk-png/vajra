import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import { FileTree, deletedEntries } from "../src/files/FileTree";
import { FileViewer, modesFor, noticeText } from "../src/files/FileViewer";
import { MAX_DEPTH, Markdown, classifyLink, decodeEntities, resolveRelative } from "../src/files/Markdown";
import { claimedHost, isLocalAddress, textMismatch } from "../src/files/links";
import { MAX_NESTING, nestingDepth, tooNested } from "../src/files/nesting";
import { FOCUS_REFRESH_MS } from "../src/files/FilesPanel";
import { FilesSide } from "../src/files/host";
import { ErrorBoundary } from "../src/ErrorBoundary";
import { HIGHLIGHT_MAX, hastToLines, highlight, languageFor, plainLines } from "../src/files/code";
import { formatSize, prettyJson, summarize } from "../src/files/manifest";
import { closeTab, filesState, openFileAt, resetFiles, setFilesPanel, setQuickOpen, tabKey } from "../src/files/open";
import { MAX_SHOWN, QuickOpen, rank } from "../src/files/QuickOpen";
import { FilesFor } from "../src/files/host";
import { FilesPanel } from "../src/files/FilesPanel";
import type { Change, Entry } from "../src/files/api";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) { this.removeAttribute("open"); };
});
beforeEach(() => { resetFiles(); setFilesPanel(false); });
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const e = (path: string, kind: Entry["kind"] = "file", ignored = false): Entry => ({ name: path.slice(path.lastIndexOf("/") + 1), path, kind, link: kind === "link", size: kind === "file" ? 10 : null, ignored });
const LIST: Record<string, Entry[]> = {
  "": [e("src", "dir"), e("README.md"), e("package.json")],
  src: [e("src/lib", "dir"), e("src/main.ts")],
  "src/lib": [e("src/lib/util.ts")],
};

describe("the file tree", () => {
  const tree = (over: Record<string, unknown> = {}, props: Partial<Parameters<typeof FileTree>[0]> = {}) => {
    const ipc = fakeIpc({ files_list: (a?: Record<string, unknown>) => ({ path: a?.path, entries: LIST[String(a?.path)] ?? [], truncated: false, skipped: 0 }), ...over });
    setTransport(ipc.transport);
    const onOpen = vi.fn();
    render(<FileTree projectId="p1" worktree={null} showIgnored={false} filter="" changes={new Map()} selected={null} onOpen={onOpen} {...props} />);
    return { ipc, onOpen };
  };

  it("is a tree of treeitems with levels and one tab stop; folders say whether they are open", async () => {
    tree();
    const t = await screen.findByRole("tree", { name: S.files.tree });
    const items = await within(t).findAllByRole("treeitem");
    expect(items.map((i) => i.textContent)).toEqual(["src", "README.md", "package.json"]);
    expect(items.map((i) => i.getAttribute("aria-level"))).toEqual(["1", "1", "1"]);
    expect(items[0].getAttribute("aria-expanded")).toBe("false");
    expect(items[1].hasAttribute("aria-expanded")).toBe(false);
    expect(items.map((i) => i.tabIndex)).toEqual([0, -1, -1]);
  });

  it("loads a folder only when opened; arrows move, Right opens, Left closes and goes to the parent, Enter opens a file", async () => {
    const { ipc, onOpen } = tree();
    const src = await screen.findByRole("treeitem", { name: "src" });
    expect(ipc.calls.filter((c) => c.cmd === "files_list").map((c) => c.args?.path)).toEqual([""]);
    src.focus();
    fireEvent.keyDown(src, { key: "ArrowRight" });
    await screen.findByRole("treeitem", { name: "main.ts" });
    expect(ipc.calls.filter((c) => c.cmd === "files_list").map((c) => c.args?.path)).toEqual(["", "src"]);
    expect(screen.getByRole("treeitem", { name: "src" }).getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("treeitem", { name: "main.ts" }).getAttribute("aria-level")).toBe("2");
    fireEvent.keyDown(screen.getByRole("treeitem", { name: "src" }), { key: "ArrowDown" });
    expect(document.activeElement?.textContent).toBe("lib");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement?.textContent).toBe("main.ts");
    fireEvent.keyDown(document.activeElement!, { key: "Enter" });
    expect(onOpen).toHaveBeenCalledWith("src/main.ts");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(document.activeElement?.textContent).toBe("src");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(screen.queryByRole("treeitem", { name: "main.ts" })).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "End" });
    expect(document.activeElement?.textContent).toBe("package.json");
    fireEvent.keyDown(document.activeElement!, { key: "Home" });
    expect(document.activeElement?.textContent).toBe("src");
  });

  it("asks for ignored files only when shown, and marks changed files and the folders above them", async () => {
    const changes = new Map<string, Change>([["src/main.ts", { path: "src/main.ts", status: "M", from: null }]]);
    const { ipc } = tree({}, { showIgnored: true, changes });
    const src = await screen.findByRole("treeitem", { name: "src" });
    expect(ipc.calls[0].args).toMatchObject({ projectId: "p1", path: "", showIgnored: true });
    expect(ipc.calls[0].args).not.toHaveProperty("worktree");
    expect(src.getAttribute("aria-description")).toBe(S.files.changedInside);
    fireEvent.click(src);
    const main = await screen.findByRole("treeitem", { name: "main.ts" });
    expect(main.getAttribute("aria-description")).toBe(S.files.status.M);
  });

  it("filters what is loaded, keeping the folders of a match", async () => {
    const ipc = fakeIpc({ files_list: (a?: Record<string, unknown>) => ({ path: a?.path, entries: LIST[String(a?.path)] ?? [], truncated: false, skipped: 0 }) });
    setTransport(ipc.transport);
    const { rerender } = render(<FileTree projectId="p1" worktree={null} showIgnored={false} filter="" changes={new Map()} selected={null} onOpen={() => {}} />);
    fireEvent.click(await screen.findByRole("treeitem", { name: "src" }));
    await screen.findByRole("treeitem", { name: "main.ts" });
    rerender(<FileTree projectId="p1" worktree={null} showIgnored={false} filter="main" changes={new Map()} selected={null} onOpen={() => {}} />);
    expect(screen.getAllByRole("treeitem").map((i) => i.textContent)).toEqual(["src", "main.ts"]);
    rerender(<FileTree projectId="p1" worktree={null} showIgnored={false} filter="zzz" changes={new Map()} selected={null} onOpen={() => {}} />);
    expect(screen.getByText(S.files.noMatch)).toBeTruthy();
  });

  it("shows files deleted since the base, and a folder whose last file was deleted, and opens them", async () => {
    const changes = new Map<string, Change>([
      ["src/old.ts", { path: "src/old.ts", status: "D", from: null }],
      ["gone/deep/last.ts", { path: "gone/deep/last.ts", status: "D", from: null }],
    ]);
    // The core lists only what is on disk: the gone folder is not found.
    const { onOpen } = tree({
      files_list: (a?: Record<string, unknown>) => {
        const p = String(a?.path);
        if (p.startsWith("gone")) throw { error: "not_found", detail: "no such file or folder" };
        return { path: p, entries: LIST[p] ?? [], truncated: false, skipped: 0 };
      },
    }, { changes });
    const gone = await screen.findByRole("treeitem", { name: "gone" });
    expect(screen.getAllByRole("treeitem").map((i) => i.textContent?.replace(/[•MADR]$/, ""))).toEqual(["gone", "src", "README.md", "package.json"]);
    expect(gone.getAttribute("aria-description")).toBe(S.files.changedInside);
    fireEvent.click(gone);
    fireEvent.click(await screen.findByRole("treeitem", { name: "deep" }));
    const last = await screen.findByRole("treeitem", { name: "last.ts" });
    expect(last.getAttribute("aria-description")).toBe(S.files.status.D);
    expect(screen.queryByText(S.files.loadFailed)).toBeNull();
    fireEvent.click(last);
    expect(onOpen).toHaveBeenCalledWith("gone/deep/last.ts");
    fireEvent.click(screen.getByRole("treeitem", { name: "src" }));
    fireEvent.click(await screen.findByRole("treeitem", { name: "old.ts" }));
    expect(onOpen).toHaveBeenCalledWith("src/old.ts");
    // Merged into a folder that still has files on disk: listed ones stay, in order, with the deleted one among them.
    const inSrc = screen.getAllByRole("treeitem").filter((i) => i.getAttribute("title")?.startsWith("src/")).map((i) => i.textContent?.replace(/[•MADR]$/, ""));
    expect(inSrc).toEqual(["lib", "main.ts", "old.ts"]);
  });

  it("marks a renamed file at its new path and does not list its old path as a file", async () => {
    const changes = new Map<string, Change>([["src/main.ts", { path: "src/main.ts", status: "R", from: "src/start.ts" }]]);
    tree({}, { changes });
    fireEvent.click(await screen.findByRole("treeitem", { name: "src" }));
    const main = await screen.findByRole("treeitem", { name: "main.ts" });
    expect(main.getAttribute("aria-description")).toBe(S.files.status.R);
    expect(screen.queryByRole("treeitem", { name: "start.ts" })).toBeNull();
  });

  it("builds deleted entries with every folder on their way, once", () => {
    const d = deletedEntries(new Map<string, Change>([
      ["a/b/c.ts", { path: "a/b/c.ts", status: "D", from: null }],
      ["a/b/d.ts", { path: "a/b/d.ts", status: "D", from: null }],
      ["a/e.ts", { path: "a/e.ts", status: "M", from: null }],
    ]));
    expect([...d.dirs].sort()).toEqual(["a", "a/b"]);
    expect(d.children.get("")?.map((e) => e.path)).toEqual(["a"]);
    expect(d.children.get("a/b")?.map((e) => [e.path, e.kind])).toEqual([["a/b/c.ts", "file"], ["a/b/d.ts", "file"]]);
  });

  it("says when a folder cannot be listed", async () => {
    tree({ files_list: () => { throw { error: "outside_root", detail: "x" }; } });
    expect(await screen.findByText(S.files.loadFailed)).toBeTruthy();
  });

  it("lists a subfolder again when it is reopened after its listing failed", async () => {
    let fail = true;
    const { ipc } = tree({
      files_list: (a?: Record<string, unknown>) => {
        const p = String(a?.path);
        if (p === "src" && fail) throw { error: "io", detail: "busy" };
        return { path: p, entries: LIST[p] ?? [], truncated: false, skipped: 0 };
      },
    });
    const src = await screen.findByRole("treeitem", { name: "src" });
    fireEvent.click(src);
    expect(await screen.findByText(S.files.loadFailed)).toBeTruthy();
    fail = false;
    fireEvent.click(src);
    fireEvent.click(src);
    expect(await screen.findByRole("treeitem", { name: "main.ts" })).toBeTruthy();
    expect(ipc.calls.filter((c) => c.cmd === "files_list" && c.args?.path === "src")).toHaveLength(2);
  });

  it("a folder of deleted files whose listing fails for another reason than not found shows the failure", async () => {
    const changes = new Map<string, Change>([["gone/x.ts", { path: "gone/x.ts", status: "D", from: null }]]);
    tree({
      files_list: (a?: Record<string, unknown>) => {
        const p = String(a?.path);
        if (p === "gone") throw { error: "outside_root", detail: "a link leads out" };
        return { path: p, entries: LIST[p] ?? [], truncated: false, skipped: 0 };
      },
    }, { changes });
    fireEvent.click(await screen.findByRole("treeitem", { name: "gone" }));
    expect(await screen.findByText(S.files.loadFailed)).toBeTruthy();
  });

  it("a refresh lists every shown folder again and keeps the rows on screen meanwhile", async () => {
    const ipc = fakeIpc({ files_list: (a?: Record<string, unknown>) => ({ path: a?.path, entries: LIST[String(a?.path)] ?? [], truncated: false, skipped: 0 }) });
    setTransport(ipc.transport);
    const props = { projectId: "p1", worktree: null, showIgnored: false, filter: "", changes: new Map(), selected: null, onOpen: vi.fn() };
    const { rerender } = render(<FileTree {...props} refresh={0} />);
    fireEvent.click(await screen.findByRole("treeitem", { name: "src" }));
    await screen.findByRole("treeitem", { name: "main.ts" });
    rerender(<FileTree {...props} refresh={1} />);
    // Still shown while the new listings load.
    expect(screen.getByRole("treeitem", { name: "main.ts" })).toBeTruthy();
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "files_list").map((c) => c.args?.path)).toEqual(["", "src", "", "src"]));
  });
});

describe("Markdown is rendered safely", () => {
  const ctx = (over = {}) => ({ projectId: "p1", worktree: null, path: "docs/guide.md", onOpenFile: vi.fn(), onWebLink: vi.fn(), ...over });

  it("shows raw HTML as text: no element, no handler, no script", () => {
    const ipc = fakeIpc({});
    setTransport(ipc.transport);
    const { container } = render(<Markdown text={'Hi <b onclick="alert(1)">bold</b>\n\n<script>alert(2)</script>\n\n<img src=x onerror=alert(3)>'} ctx={ctx()} />);
    expect(container.querySelector("b, script, img, iframe")).toBeNull();
    expect(container.querySelector("[onclick], [onerror]")).toBeNull();
    expect(container.textContent).toContain('<b onclick="alert(1)">');
    expect(container.textContent).toContain("<script>alert(2)</script>");
  });

  it("leaves javascript:, data: and file: links inert, and fetches no remote image", () => {
    const ipc = fakeIpc({});
    setTransport(ipc.transport);
    const c = ctx();
    const { container } = render(<Markdown text={"[a](javascript:alert(1)) [b](data:text/html,x) [c](file:///etc/passwd) [d](//evil.example)\n\n![pic](https://evil.example/p.png)"} ctx={c} />);
    expect(container.querySelector("a, button, img, canvas")).toBeNull();
    expect(container.textContent).toContain(S.files.md.remoteImage("pic"));
    expect(ipc.calls).toEqual([]);
  });

  it("sends a web link to the confirm step and a relative link to the panel", () => {
    setTransport(fakeIpc({}).transport);
    const c = ctx();
    render(<Markdown text={"[site](https://example.com/a?b=1) and [setup](../README.md#start)"} ctx={c} />);
    fireEvent.click(screen.getByRole("button", { name: "site" }));
    expect(c.onWebLink).toHaveBeenCalledWith("https://example.com/a?b=1", "site");
    fireEvent.click(screen.getByRole("button", { name: "setup" }));
    expect(c.onOpenFile).toHaveBeenCalledWith("README.md");
  });

  it("cuts nesting past the depth cap with a note, and still renders a document within it", () => {
    setTransport(fakeIpc({}).transport);
    const { container } = render(<Markdown text={`${">".repeat(400)} deep`} ctx={ctx()} />);
    expect(container.querySelectorAll("blockquote").length).toBeLessThanOrEqual(MAX_DEPTH);
    expect(screen.getByText(S.files.md.depthCut)).toBeTruthy();
    cleanup();
    render(<Markdown text={"> a\n>> b\n>>> **c *d***"} ctx={ctx()} />);
    expect(screen.queryByText(S.files.md.depthCut)).toBeNull();
    expect(screen.getByText("d").tagName).toBe("EM");
  });

  it("flags link text naming another site, and addresses on this computer or network", () => {
    expect(textMismatch("paypal.com", "https://evil.example/")).toBe(true);
    expect(textMismatch("https://www.example.com/docs", "https://example.com/x")).toBe(false);
    expect(textMismatch("the docs", "https://evil.example/")).toBe(false);
    for (const u of ["http://localhost:8080/", "http://127.0.0.1/", "http://10.1.2.3/", "http://192.168.0.1/", "http://172.20.0.1/", "http://169.254.169.254/", "http://[::1]/", "http://printer.local/", "http://0.0.0.0/"])
      expect(isLocalAddress(u), u).toBe(true);
    for (const u of ["https://example.com/", "http://172.32.0.1/", "http://8.8.8.8/"]) expect(isLocalAddress(u), u).toBe(false);
  });

  it("does not take a repo file name in link text for a site, and compares names in other scripts", () => {
    for (const t of ["README.md", "main.rs", "src/app.tsx", "package.json", "Cargo.toml"]) {
      expect(claimedHost(t), t).toBeNull();
      expect(textMismatch(t, "https://github.com/x/y/blob/main/README.md"), t).toBe(false);
    }
    // With a scheme or www. in front, an ending like .md is still an address.
    expect(textMismatch("https://notes.md", "https://evil.example/")).toBe(true);
    // A name in another script is compared in the form the browser sends (xn--).
    expect(textMismatch("пример.рф", "https://evil.example/")).toBe(true);
    expect(textMismatch("пример.рф", "https://xn--e1afmkfd.xn--p1ai/")).toBe(false);
  });

  it("flags an IPv4 address written as IPv6, and the shared 100.64/10 range", () => {
    for (const u of ["http://[::ffff:127.0.0.1]/", "http://[::ffff:7f00:1]/", "http://[::ffff:192.168.1.1]/", "http://100.64.0.1/", "http://100.127.255.255/"])
      expect(isLocalAddress(u), u).toBe(true);
    for (const u of ["http://[::ffff:8.8.8.8]/", "http://100.128.0.1/", "http://100.63.255.255/"]) expect(isLocalAddress(u), u).toBe(false);
  });

  it("the confirm step warns on a mismatched link text and a local address", async () => {
    setTransport(fakeIpc({ files_read: { path: "docs/guide.md", size: 40, kind: "text", text: "[paypal.com](http://127.0.0.1:9000/)" } }).transport);
    render(<FileViewer projectId="p1" worktree={null} path="docs/guide.md" onOpenFile={vi.fn()} />);
    fireEvent.click(await screen.findByRole("button", { name: "paypal.com" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(S.files.md.linkMismatch("paypal.com"))).toBeTruthy();
    expect(within(dialog).getByText(S.files.md.linkLocal)).toBeTruthy();
  });

  it("renders headings, lists, tables, code and quotes as elements", () => {
    setTransport(fakeIpc({}).transport);
    const { container } = render(<Markdown text={"# T\n\n- [x] done\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```\ncode\n```\n\n> q"} ctx={ctx()} />);
    expect(container.querySelector("h1")?.textContent).toBe("T");
    expect(container.querySelector("input[type=checkbox]")?.hasAttribute("disabled")).toBe(true);
    expect(container.querySelectorAll("td")).toHaveLength(2);
    expect(container.querySelector("pre")?.textContent).toBe("code");
    expect(container.querySelector("blockquote")).toBeTruthy();
  });

  it("classifies links and resolves paths inside the project only", () => {
    expect(classifyLink("a/b.md", "https://x.test/p")).toEqual({ kind: "web", url: "https://x.test/p" });
    expect(classifyLink("a/b.md", "https://user:pw@x.test/")).toEqual({ kind: "none" });
    expect(classifyLink("a/b.md", "JavaScript:alert(1)")).toEqual({ kind: "none" });
    expect(classifyLink("a/b.md", "vscode://x")).toEqual({ kind: "none" });
    expect(classifyLink("a/b.md", "#top")).toEqual({ kind: "anchor" });
    expect(classifyLink("a/b.md", "c.md")).toEqual({ kind: "file", path: "a/c.md" });
    expect(resolveRelative("a/b.md", "../../x")).toBeNull();
    expect(resolveRelative("a/b.md", "/etc/passwd")).toBeNull();
    expect(resolveRelative("a/b/c.md", "../d%20e.png?x#y")).toBe("a/d e.png");
    expect(decodeEntities("&lt;b&gt; &#65; &#x1F600; &bogus;")).toBe("<b> A 😀 &bogus;");
  });
});

describe("highlighting output is data, never markup", () => {
  it("flattens the highlighter's tree into lines of runs, carrying kinds over line breaks", () => {
    const tree = { type: "root", children: [
      { type: "element", properties: { className: ["hljs-keyword"] }, children: [{ type: "text", value: "const" }] },
      { type: "text", value: " a = " },
      { type: "element", properties: { className: ["hljs-string"] }, children: [{ type: "text", value: '"x\ny"' }] },
      { type: "text", value: "\n" },
    ] };
    expect(hastToLines(tree)).toEqual([
      [{ text: "const", kinds: ["keyword"] }, { text: " a = ", kinds: [] }, { text: '"x', kinds: ["string"] }],
      [{ text: 'y"', kinds: ["string"] }],
    ]);
    expect(plainLines("a\nb\n")).toEqual([[{ text: "a", kinds: [] }], [{ text: "b", kinds: [] }]]);
    expect(languageFor("src/a.tsx")).toBe("typescript");
    expect(languageFor("Dockerfile")).toBe("dockerfile");
    expect(languageFor("LICENSE")).toBeNull();
  });

  it("highlights with the grammar for the file, loaded on demand, and falls back to plain lines", async () => {
    const lines = await highlight('const a = "x";\n', "typescript");
    expect(lines).toHaveLength(1);
    expect(lines[0].find((r) => r.text === "const")?.kinds).toEqual(["keyword"]);
    expect(lines[0].find((r) => r.text === '"x"')?.kinds).toEqual(["string"]);
    expect(await highlight("plain", null)).toEqual([[{ text: "plain", kinds: [] }]]);
    expect(await highlight("x".repeat(HIGHLIGHT_MAX + 1), "typescript")).toHaveLength(1);
  });
});

describe("the Files panel", () => {
  const ROOTS = { project_id: "p1", name: "api", root: "/src/api", worktrees: [{ name: "t1-r1", branch: "ao/t1" }] };
  const replies = (over: Record<string, unknown> = {}) => ({
    files_roots: ROOTS,
    files_changed: { base: "abc", files: [], truncated: false },
    files_list: (a?: Record<string, unknown>) => ({ path: a?.path, entries: LIST[String(a?.path)] ?? [], truncated: false, skipped: 0 }),
    files_read: (a?: Record<string, unknown>) => ({ path: a?.path, size: 2, kind: "text", text: "x\n" }),
    ...over,
  });
  const panel = async (over: Record<string, unknown> = {}, layout: "side" | "full" = "side") => {
    const ipc = fakeIpc(replies(over));
    setTransport(ipc.transport);
    render(<FilesPanel projectId="p1" layout={layout} />);
    return ipc;
  };

  it("closing a tab moves focus to the tab now in its place, and to the tree when none is left", async () => {
    await panel();
    act(() => { openFileAt("README.md"); openFileAt("package.json"); });
    await screen.findByRole("treeitem", { name: "src" });
    fireEvent.click(screen.getByRole("button", { name: S.files.closeTab("README.md") }));
    await waitFor(() => expect(document.activeElement?.textContent).toBe("package.json"));
    fireEvent.click(screen.getByRole("button", { name: S.files.closeTab("package.json") }));
    await waitFor(() => expect(document.activeElement?.getAttribute("role")).toBe("treeitem"));
  });

  it("forgets a worker copy that is gone, so Open file uses the project folder too", async () => {
    act(() => { openFileAt("README.md", undefined, { worktree: "t9-gone" }); });
    await panel();
    await waitFor(() => expect(filesState().worktree).toBeNull());
  });

  it("in the full view, opening a file from the tree leaves the side panel off", async () => {
    act(() => setFilesPanel(false));
    await panel({}, "full");
    fireEvent.click(await screen.findByRole("treeitem", { name: "README.md" }));
    expect(filesState().panel).toBe(false);
    // Another screen opening a file while the full view is shown leaves it off too.
    act(() => { openFileAt("package.json"); });
    expect(filesState().panel).toBe(false);
    cleanup();
    act(() => { openFileAt("package.json"); });
    expect(filesState().panel).toBe(true);
  });

  it("fetches changed files and listings again on refresh and when the window regains focus", async () => {
    const ipc = await panel();
    await screen.findByRole("treeitem", { name: "src" });
    const count = () => ipc.calls.filter((c) => c.cmd === "files_changed").length;
    await waitFor(() => expect(count()).toBe(1));
    fireEvent.click(screen.getByRole("button", { name: S.files.refresh }));
    await waitFor(() => expect(count()).toBe(2));
    act(() => { window.dispatchEvent(new Event("focus")); });
    await waitFor(() => expect(count()).toBe(3));
    expect(ipc.calls.filter((c) => c.cmd === "files_list" && c.args?.path === "").length).toBe(3);
  });

  it("a refresh also reads the open file and its changes again, keeping them on screen meanwhile", async () => {
    const changed = { base: "abc", files: [{ path: "README.md", status: "M", from: null }], truncated: false };
    const ipc = await panel({
      files_changed: changed,
      files_diff: { path: "README.md", kind: "text", base: "abc", text: "x\n", added: [1], removed: [], untracked: false, base_hidden: false, base_text: "old\n", notice: null },
    });
    act(() => { openFileAt("README.md"); });
    await screen.findByText("x");
    const reads = () => ipc.calls.filter((c) => c.cmd === "files_read").length;
    expect(reads()).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: S.files.refresh }));
    expect(screen.getByText("x")).toBeTruthy();
    await waitFor(() => expect(reads()).toBe(2));
    fireEvent.click(await screen.findByRole("radio", { name: S.files.modes.changes }));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "files_diff")).toHaveLength(1));
    fireEvent.click(screen.getByRole("button", { name: S.files.refresh }));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "files_diff")).toHaveLength(2));
  });

  it("refetches on window focus at most once per interval", async () => {
    const now = vi.spyOn(Date, "now");
    let t = 1_000_000;
    now.mockImplementation(() => t);
    try {
      const ipc = await panel();
      await screen.findByRole("treeitem", { name: "src" });
      const count = () => ipc.calls.filter((c) => c.cmd === "files_changed").length;
      await waitFor(() => expect(count()).toBe(1));
      act(() => { window.dispatchEvent(new Event("focus")); });
      await waitFor(() => expect(count()).toBe(2));
      t += FOCUS_REFRESH_MS - 1;
      act(() => { window.dispatchEvent(new Event("focus")); });
      await act(async () => {});
      expect(count()).toBe(2);
      t += 2;
      act(() => { window.dispatchEvent(new Event("focus")); });
      await waitFor(() => expect(count()).toBe(3));
    } finally {
      now.mockRestore();
    }
  });

  it("a focus inside the gap is not dropped: one refetch trails at its end", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      const ipc = await panel();
      const count = () => ipc.calls.filter((c) => c.cmd === "files_changed").length;
      await vi.waitFor(() => expect(count()).toBe(1));
      act(() => { window.dispatchEvent(new Event("focus")); });
      await vi.waitFor(() => expect(count()).toBe(2));
      act(() => { vi.advanceTimersByTime(1000); window.dispatchEvent(new Event("focus")); window.dispatchEvent(new Event("focus")); });
      expect(count()).toBe(2);
      await act(async () => { vi.advanceTimersByTime(FOCUS_REFRESH_MS); });
      await vi.waitFor(() => expect(count()).toBe(3));
    } finally {
      vi.useRealTimers();
    }
  });

  it("a failed roots load says so and Retry asks again", async () => {
    let fail = true;
    const ipc = await panel({ files_roots: () => { if (fail) throw { error: "io", detail: "busy" }; return ROOTS; } });
    const retry = await screen.findByRole("button", { name: S.states.retry });
    fail = false;
    fireEvent.click(retry);
    expect(await screen.findByRole("treeitem", { name: "src" })).toBeTruthy();
    expect(ipc.calls.filter((c) => c.cmd === "files_roots")).toHaveLength(2);
  });
});

describe("openFileAt, the hook other screens call", () => {
  it("opens a tab, shows the panel, asks for the line, and reuses a tab already open", () => {
    openFileAt("./src/a.ts", 42);
    let s = filesState();
    expect(s.panel).toBe(true);
    expect(s.tabs.map((t) => t.path)).toEqual(["src/a.ts"]);
    expect(s.reveal).toMatchObject({ key: tabKey("src/a.ts", null), line: 42 });
    const seq = s.reveal!.seq;
    openFileAt("src/a.ts", 42);
    s = filesState();
    expect(s.tabs).toHaveLength(1);
    expect(s.reveal!.seq).toBeGreaterThan(seq);
  });

  it("refuses an absolute or empty path and keeps at most 12 tabs, closing the oldest", () => {
    openFileAt("/etc/passwd");
    openFileAt("");
    expect(filesState().tabs).toEqual([]);
    for (let i = 0; i < 14; i++) openFileAt(`f${i}.ts`);
    const s = filesState();
    expect(s.tabs).toHaveLength(12);
    expect(s.tabs[0].path).toBe("f2.ts");
    expect(s.active).toBe(tabKey("f13.ts", null));
  });

  it("names a worker copy, and closing the active tab picks its neighbour", () => {
    openFileAt("a.ts", undefined, { worktree: "t2-r1" });
    openFileAt("b.ts");
    expect(filesState().tabs.map((t) => t.worktree)).toEqual(["t2-r1", "t2-r1"]);
    closeTab(filesState().active!);
    expect(filesState().active).toBe(tabKey("a.ts", "t2-r1"));
  });
});

describe("the viewer", () => {
  const view = (replies: Record<string, unknown>, path: string, change?: Change) => {
    const ipc = fakeIpc(replies);
    setTransport(ipc.transport);
    render(<FileViewer projectId="p1" worktree={null} path={path} change={change} onOpenFile={() => {}} />);
    return ipc;
  };

  it("a read that fails (not a refusal) offers Try again, which reads again", async () => {
    let fail = true;
    const ipc = view({ files_read: () => { if (fail) throw { error: "io", detail: "busy" }; return { path: "a.ts", size: 2, kind: "text", text: "ok\n" }; } }, "a.ts");
    const retry = await screen.findByRole("button", { name: S.states.retry });
    fail = false;
    fireEvent.click(retry);
    expect(await screen.findByText("ok")).toBeTruthy();
    expect(ipc.calls.filter((c) => c.cmd === "files_read")).toHaveLength(2);
  });

  it("the changed list arriving (unchanged to modified) does not read the file again", async () => {
    const ipc = fakeIpc({ files_read: { path: "a.ts", size: 2, kind: "text", text: "x\n" } });
    setTransport(ipc.transport);
    const { rerender } = render(<FileViewer projectId="p1" worktree={null} path="a.ts" onOpenFile={() => {}} />);
    await screen.findByText("x");
    rerender(<FileViewer projectId="p1" worktree={null} path="a.ts" change={{ path: "a.ts", status: "M", from: null }} onOpenFile={() => {}} />);
    expect(screen.queryByLabelText(S.files.loading)).toBeNull();
    await act(async () => {});
    expect(ipc.calls.filter((c) => c.cmd === "files_read")).toHaveLength(1);
  });

  it("a slow read that resolves after a switch to another file is dropped", async () => {
    let release: (v: unknown) => void = () => {};
    const slow = new Promise((r) => { release = r; });
    const ipc = fakeIpc({ files_read: (a?: Record<string, unknown>) => (a?.path === "old.ts" ? slow : { path: "new.ts", size: 4, kind: "text", text: "NEW\n" }) });
    setTransport(ipc.transport);
    const { rerender } = render(<FileViewer key="old" projectId="p1" worktree={null} path="old.ts" onOpenFile={() => {}} />);
    rerender(<FileViewer key="new" projectId="p1" worktree={null} path="new.ts" onOpenFile={() => {}} />);
    await screen.findByText("NEW");
    await act(async () => { release({ path: "old.ts", size: 4, kind: "text", text: "OLD\n" }); await slow; });
    expect(screen.queryByText("OLD")).toBeNull();
    expect(screen.getByText("NEW")).toBeTruthy();
  });

  it("says why the core refused a file, in words", async () => {
    view({ files_read: () => { throw { error: "protected", detail: "the app does not show this file" }; } }, ".env");
    expect(await screen.findByText(S.files.refused.protected)).toBeTruthy();
    expect(screen.queryByRole("button", { name: S.states.retry })).toBeNull();
  });

  it("refuses binary and large files with a note", async () => {
    view({ files_read: { path: "a.bin", size: 2048, kind: "binary" } }, "a.bin");
    expect(await screen.findByText(S.files.binary("2 KB"))).toBeTruthy();
    cleanup();
    view({ files_read: { path: "a.sql", size: 3_400_000, kind: "too_large", cap: 1_048_576 } }, "a.sql");
    expect(await screen.findByText(S.files.tooLarge("3.2 MB", "1 MB"))).toBeTruthy();
  });

  it("shows code with line numbers", async () => {
    view({ files_read: { path: "a.txt", size: 8, kind: "text", text: "one\ntwo\n" } }, "a.txt");
    const region = await screen.findByRole("region", { name: "a.txt" });
    await waitFor(() => expect(region.querySelectorAll(".v-code__line")).toHaveLength(2));
    expect([...region.querySelectorAll(".v-code__no")].map((n) => n.textContent)).toEqual(["1", "2"]);
  });

  it("renders Markdown first, with its source a click away", async () => {
    view({ files_read: { path: "R.md", size: 9, kind: "text", text: "# Title\n" } }, "R.md");
    expect(await screen.findByRole("heading", { name: "Title" })).toBeTruthy();
    fireEvent.click(screen.getByRole("radio", { name: S.files.modes.source }));
    await waitFor(() => expect(screen.getByRole("region", { name: "R.md" }).textContent).toContain("# Title"));
  });

  it("pretty-prints JSON and summarises package.json", async () => {
    view({ files_read: { path: "a.json", size: 9, kind: "text", text: '{"a":[1]}' } }, "a.json");
    await waitFor(() => expect(screen.getByRole("region", { name: "a.json" }).textContent).toContain('  "a": ['));
    cleanup();
    view({ files_read: { path: "package.json", size: 60, kind: "text", text: '{"name":"x","version":"1.0.0","dependencies":{"react":"^19"}}' } }, "package.json");
    expect(await screen.findByText("react")).toBeTruthy();
    expect(screen.getByText("^19")).toBeTruthy();
  });

  it("paints an image on a canvas from its bytes: no image URL is created or loaded", async () => {
    const url = vi.fn(() => "blob:x");
    Object.defineProperty(URL, "createObjectURL", { configurable: true, value: url });
    const draw = vi.fn();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage: draw } as unknown as CanvasRenderingContext2D);
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 4, height: 2, close: () => {} })));
    const { container } = render(<div />);
    view({ files_read: { path: "a.png", size: 70, kind: "image", mime: "image/png", base64: "iVBORw0KGgo=" } }, "a.png");
    const img = await screen.findByRole("img", { name: "a.png" });
    expect(img.tagName).toBe("CANVAS");
    await waitFor(() => expect(draw).toHaveBeenCalled());
    expect(url).not.toHaveBeenCalled();
    expect(document.querySelector("img")).toBeNull();
    expect(container).toBeTruthy();
    vi.unstubAllGlobals();
    delete (URL as { createObjectURL?: unknown }).createObjectURL;
  });

  it("shows SVG as its source text, never drawn", async () => {
    view({ files_read: { path: "i.svg", size: 30, kind: "image", mime: "image/svg+xml", base64: btoa("<svg><script/></svg>") } }, "i.svg");
    await waitFor(() => expect(screen.getByRole("region", { name: "i.svg" }).textContent).toContain("<svg><script/></svg>"));
    expect(document.querySelector("svg script, canvas")).toBeNull();
  });

  it("shows a changed file's marks and why its earlier content is hidden, with no way to show it", async () => {
    const ipc = view({
      files_read: { path: "a.ts", size: 6, kind: "text", text: "a\nb\nc\n" },
      files_diff: { path: "a.ts", kind: "text", base: "4e1c9a2", text: "a\nb\nc\n", added: [2], removed: [[3, 2]], untracked: false, base_hidden: true, base_text: null, notice: "holds_key" },
    }, "a.ts", { path: "a.ts", status: "M", from: null });
    fireEvent.click(await screen.findByRole("radio", { name: S.files.modes.changes }));
    expect(await screen.findByText(new RegExp(S.files.changes.notice.holds_key))).toBeTruthy();
    const region = screen.getByRole("region", { name: "a.ts" });
    await waitFor(() => expect(region.querySelectorAll(".v-code__line--add")).toHaveLength(1));
    expect(region.querySelector(".v-code__line--cut-below")?.querySelector(".v-code__no")?.textContent).toBe("3");
    expect(region.textContent).toContain(S.files.changes.removed(2));
    expect(screen.queryByRole("radio", { name: S.files.changes.sides.base })).toBeNull();
    expect(ipc.calls.find((c) => c.cmd === "files_diff")?.args).toEqual({ projectId: "p1", path: "a.ts" });
  });

  it("words every hidden reason from its code, and an unknown code still says it is hidden", () => {
    expect(noticeText("unchecked")).toBe(S.files.changes.notice.unchecked);
    expect(noticeText("too_large")).toBe(S.files.changes.notice.too_large);
    expect(noticeText("something_new")).toBe(S.files.changes.noticeOther);
    expect(noticeText("constructor")).toBe(S.files.changes.noticeOther);
    expect(noticeText("toString")).toBe(S.files.changes.noticeOther);
    expect(noticeText(null)).toBe("");
  });

  it("once the engine cleared it, shows what a changed file held at the base, as text", async () => {
    view({
      files_read: { path: "a.ts", size: 6, kind: "text", text: "a\nB\n" },
      files_diff: { path: "a.ts", kind: "text", base: "4e1c9a2", text: "a\nB\n", added: [2], removed: [], untracked: false, base_hidden: false, base_text: "a\n<b>old</b>\n", notice: null },
    }, "a.ts", { path: "a.ts", status: "M", from: null });
    fireEvent.click(await screen.findByRole("radio", { name: S.files.modes.changes }));
    const base = await screen.findByRole("radio", { name: S.files.changes.sides.base });
    expect(screen.queryByText(/Earlier content is hidden/)).toBeNull();
    fireEvent.click(base);
    const region = await screen.findByRole("region", { name: S.files.changes.baseLabel("a.ts") });
    await waitFor(() => expect(region.textContent).toContain("<b>old</b>"));
    expect(region.querySelector("b")).toBeNull();
    expect(region.querySelectorAll(".v-code__line--add")).toHaveLength(0);
    fireEvent.click(screen.getByRole("radio", { name: S.files.changes.sides.now }));
    expect(await screen.findByRole("region", { name: "a.ts" })).toBeTruthy();
  });

  it("shows a deleted file's earlier content once cleared, and only the reason when hidden", async () => {
    view({ files_diff: { path: "d.ts", kind: "deleted", base: "4e1c9a2", base_hidden: false, base_text: "gone\n", notice: null } }, "d.ts", { path: "d.ts", status: "D", from: null });
    const region = await screen.findByRole("region", { name: S.files.changes.baseLabel("d.ts") });
    await waitFor(() => expect(region.textContent).toContain("gone"));
    cleanup();
    view({ files_diff: { path: "d.ts", kind: "deleted", base: "4e1c9a2", base_hidden: true, base_text: null, notice: "unchecked" } }, "d.ts", { path: "d.ts", status: "D", from: null });
    expect(await screen.findByText(S.files.changes.notice.unchecked)).toBeTruthy();
    expect(screen.queryByRole("region", { name: S.files.changes.baseLabel("d.ts") })).toBeNull();
  });

  it("asks before a web link opens, and opens only the address it showed", async () => {
    const ipc = view({ files_read: { path: "R.md", size: 30, kind: "text", text: "[go](https://example.com/x)" }, files_open_link: { opened: true } }, "R.md");
    fireEvent.click(await screen.findByRole("button", { name: "go" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText("https://example.com/x")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: S.cancel }));
    expect(ipc.calls.some((c) => c.cmd === "files_open_link")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "go" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: S.files.md.linkOpen }));
    await waitFor(() => expect(ipc.calls.find((c) => c.cmd === "files_open_link")?.args).toEqual({ url: "https://example.com/x" }));
  });

  it("offers the modes that fit the file", () => {
    expect(modesFor("a.md", false)).toEqual(["rendered", "source"]);
    expect(modesFor("x/package.json", true)).toEqual(["summary", "source", "changes"]);
    expect(modesFor("a.json", false)).toEqual(["formatted", "source"]);
    expect(modesFor("a.ts", false)).toEqual(["source"]);
  });
});

describe("a Markdown file that nests too deeply or fails to render", () => {
  const view = (text: string) => {
    setTransport(fakeIpc({ files_read: { path: "deep.md", size: text.length, kind: "text", text } }).transport);
    render(<FileViewer projectId="p1" worktree={null} path="deep.md" onOpenFile={() => {}} />);
  };

  it("counts nesting before lexing: quotes, list indentation and inline marks", () => {
    expect(nestingDepth("# Title\n\n> a\n>> b\n- x\n  - y\n")).toBe(2);
    expect(nestingDepth(`${"> ".repeat(20)}x`)).toBe(20);
    expect(nestingDepth(`${" ".repeat(40)}- item`)).toBe(20);
    expect(nestingDepth("[".repeat(20))).toBe(20);
    // Past the cap it stops counting and reports just over it.
    expect(nestingDepth(`${"> ".repeat(30)}x`)).toBeGreaterThan(MAX_NESTING);
    expect(nestingDepth("[".repeat(40))).toBe(MAX_NESTING + 1);
    expect(tooNested("plain\n")).toBe(false);
    expect(tooNested(`${">".repeat(MAX_NESTING + 1)} x`)).toBe(true);
  });

  it("stays linear: a 1 MiB line of openers then closers, and of unclosed backtick runs, finish fast", () => {
    const half = 512 * 1024;
    const cases = [
      `${"[".repeat(half)}${"]".repeat(half)}`,
      `${"*a ".repeat(half / 3)}x${" b*".repeat(half / 3)}`,
      // Many unclosed runs of the same length, then of growing lengths: none may rescan the whole line each time.
      "` x ".repeat(256 * 1024),
      Array.from({ length: 1400 }, (_, i) => `${"`".repeat(i + 1)} `).join(""),
    ];
    for (const text of cases) {
      const t0 = performance.now();
      const d = nestingDepth(text);
      const ms = performance.now() - t0;
      expect(ms, `${text.slice(0, 12)}... took ${ms.toFixed(0)} ms`).toBeLessThan(200);
      if (!text.startsWith("`")) expect(d).toBeGreaterThan(MAX_NESTING);
    }
  });

  it("counts inline spans open at once, not how many there are; code, fences and dividers are text", () => {
    // Thirteen bold phrases side by side, and many links on one line: depth one.
    expect(nestingDepth(Array.from({ length: 13 }, (_, i) => `**bold ${i}**`).join(" and "))).toBe(2);
    expect(nestingDepth(Array.from({ length: 30 }, (_, i) => `[l${i}](u${i})`).join(" "))).toBe(1);
    // Dividers, a code span full of stars, a fenced block full of quotes, snake_case words.
    expect(nestingDepth(`${"*".repeat(50)}\n\n${"- ".repeat(20)}-\n\n${"_ ".repeat(30)}`)).toBe(0);
    expect(nestingDepth(`a \`${"*a ".repeat(40)}\` b`)).toBe(0);
    expect(nestingDepth(`\`\`\`\n${">".repeat(200)}\n${"[".repeat(200)}\n\`\`\`\nafter`)).toBe(0);
    expect(nestingDepth(Array.from({ length: 40 }, (_, i) => `snake_case_${i}`).join(" "))).toBe(0);
    // Real nesting still counts: emphasis inside emphasis, links inside links.
    expect(nestingDepth(`${"*a ".repeat(20)}x${" b*".repeat(20)}`)).toBe(20);
    expect(nestingDepth(`${"[".repeat(20)}x${"]".repeat(20)}`)).toBe(20);
    expect(nestingDepth(`${"*a ".repeat(30)}x${" b*".repeat(30)}`)).toBeGreaterThan(MAX_NESTING);
    // Strikethrough: many side by side is one level; nested ones count.
    expect(nestingDepth(Array.from({ length: 20 }, (_, i) => `~~gone ${i}~~`).join(" "))).toBe(1);
    expect(nestingDepth(`${"~~a ".repeat(20)}x${" b~~".repeat(20)}`)).toBe(20);
    // A blank line ends the paragraph: unclosed openers do not carry over.
    expect(nestingDepth(Array.from({ length: 40 }, () => "[x").join("\n\n"))).toBe(1);
  });

  it("thirteen bold phrases on one line render", async () => {
    view(`${Array.from({ length: 13 }, (_, i) => `**b${i}**`).join(" ")}\n`);
    expect(await screen.findByText("b12")).toBeTruthy();
    expect(screen.getByText("b12").tagName).toBe("STRONG");
    expect(screen.queryByText(S.files.md.tooNested)).toBeNull();
  });

  it("code full of asterisks renders, in a span and in a fenced block", async () => {
    view(`# Code\n\nuse \`${"*a ".repeat(40)}\` here\n\n\`\`\`\n${"*".repeat(200)}\n${">".repeat(200)}\n\`\`\`\n`);
    expect(await screen.findByRole("heading", { name: "Code" })).toBeTruthy();
    expect(screen.queryByText(S.files.md.tooNested)).toBeNull();
  });

  it("deep emphasis nesting on one line still falls back to source", async () => {
    view(`${"*a ".repeat(40)}x${" b*".repeat(40)}\n`);
    expect(await screen.findByText(S.files.md.tooNested)).toBeTruthy();
  });

  it("an ordinary document of many bold phrases and dividers still renders", async () => {
    view(`# Notes\n\n${Array.from({ length: 20 }, (_, i) => `**item ${i}**`).join(" · ")}\n\n${"*".repeat(50)}\n\n[docs](https://example.com)\n`);
    expect(await screen.findByRole("heading", { name: "Notes" })).toBeTruthy();
    expect(screen.queryByText(S.files.md.tooNested)).toBeNull();
  });

  it("a file of a few hundred thousand > shows its source, never crashing the window", async () => {
    view(`${">".repeat(300_000)} deep\n`);
    expect(await screen.findByText(S.files.md.tooNested)).toBeTruthy();
    expect(screen.getByRole("region", { name: "deep.md" })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("a part that throws shows its fallback (the viewer's: the source view), not the window's error", () => {
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    const Boom = () => { throw new RangeError("Maximum call stack size exceeded"); };
    try {
      render(<ErrorBoundary fallback={<p>source view</p>}><Boom /></ErrorBoundary>);
      expect(screen.getByText("source view")).toBeTruthy();
      expect(screen.queryByText(S.shell.errorTitle)).toBeNull();
    } finally {
      spy.mockRestore();
    }
  });

  it("the side panel has its own boundary: a throw inside it leaves the rest of the window", async () => {
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    setTransport(fakeIpc({ files_roots: () => { throw new TypeError("boom"); } }).transport);
    const roots = vi.spyOn(await import("../src/files/api"), "filesApi", "get");
    roots.mockReturnValue({ roots: () => { throw new TypeError("boom"); } } as never);
    try {
      act(() => setFilesPanel(true));
      render(<div><p>rest of the window</p><FilesSide project={{ id: "p1", registered: true }} /></div>);
      expect(await screen.findByRole("alert")).toBeTruthy();
      expect(screen.getByText("rest of the window")).toBeTruthy();
    } finally {
      roots.mockRestore();
      spy.mockRestore();
    }
  });
});

describe("helpers", () => {
  it("summarises Cargo.toml and formats sizes", () => {
    const s = summarize("Cargo.toml", '[package]\nname = "x"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nserde = { version = "1", features = ["derive"] }\nlocal = { path = "../l" }\n');
    expect(s?.fields).toEqual([["Name", "x"], ["Version", "0.1.0"], ["Edition", "2021"]]);
    expect(s?.groups[0].items).toEqual([["serde", "1"], ["local", "../l"]]);
    expect(summarize("package.json", "{bad")).toBeNull();
    expect(prettyJson("{bad")).toBeNull();
    expect([formatSize(12), formatSize(1536), formatSize(10_240), formatSize(3_400_000)]).toEqual(["12 B", "1.5 KB", "10 KB", "3.2 MB"]);
  });

  it("ranks a file-name hit above a folder-only hit, and caps what is listed", () => {
    expect(rank(["lib/main/other.ts", "src/main.ts", "x.ts"], "main")[0]).toBe("src/main.ts");
    expect(rank(["test/rateLimit.test.ts", "test/rateLimit.redis.test.ts", "src/middleware/rateLimit.ts"], "rate")).toEqual(["src/middleware/rateLimit.ts", "test/rateLimit.test.ts", "test/rateLimit.redis.test.ts"]);
    expect(rank(["a.ts"], "zz")).toEqual([]);
    const many = Array.from({ length: 500 }, (_, i) => `f${i}.ts`);
    expect(rank(many, "f").length).toBe(500);
    expect(MAX_SHOWN).toBe(50);
  });
});

describe("Open file", () => {
  const open = (replies: Record<string, unknown>) => {
    const ipc = fakeIpc({ files_changed: { base: "abc", files: [], truncated: false }, ...replies });
    setTransport(ipc.transport);
    act(() => setQuickOpen(true));
    render(<QuickOpen projectId="p1" />);
    return ipc;
  };

  it("says when the index cannot load", async () => {
    open({ files_index: () => { throw { error: "io", detail: "busy" }; } });
    expect(await screen.findByText(S.files.loadFailed)).toBeTruthy();
  });

  it("an arrow pressed before results arrive still leaves the first result highlighted, and Enter opens it", async () => {
    let release: (v: unknown) => void = () => {};
    const slow = new Promise((r) => { release = r; });
    open({ files_index: () => slow, files_read: { path: "a.ts", size: 1, kind: "text", text: "a" } });
    const box = await screen.findByRole("combobox", { name: S.files.openFileSearch });
    fireEvent.keyDown(box, { key: "ArrowDown" });
    await act(async () => { release({ paths: ["a.ts", "b.ts"], truncated: false }); await slow; });
    const first = await screen.findByRole("option", { name: /a\.ts/ });
    expect(first.getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(box, { key: "Enter" });
    expect(filesState().tabs.map((t) => t.path)).toEqual(["a.ts"]);
  });
});

describe("only registered projects can browse", () => {
  it("explains instead of calling the core", () => {
    const ipc = fakeIpc({});
    setTransport(ipc.transport);
    render(<FilesFor project={{ id: "p_x" }} layout="full" />);
    expect(screen.getByText(S.files.notRegistered)).toBeTruthy();
    render(<FilesFor project={null} layout="side" />);
    expect(screen.getByText(S.files.noProject)).toBeTruthy();
    expect(ipc.calls).toEqual([]);
  });
});

describe("code colours reach 4.5:1 in both themes", () => {
  const css = readFileSync(join(process.cwd(), "theme/tokens.css"), "utf8");
  const vars = (start: string) => {
    const i = css.indexOf(start);
    const body = css.slice(css.indexOf("{", i) + 1, css.indexOf("}", i));
    return Object.fromEntries([...body.matchAll(/--([a-z-]+):\s*(#[0-9a-fA-F]{6})\s*;/g)].map((m) => [m[1], m[2]]));
  };
  const lum = (hex: string) => {
    const c = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
  };
  const ratio = (a: string, b: string) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
  // Every token files.css colours code or marks with, on the code background and the tree's surface.
  const used = readFileSync(join(process.cwd(), "src/files/files.css"), "utf8").match(/var\(--ansi-[a-z-]+\)/g)!.map((v) => v.slice(6, -1));
  it.each([["dark", ":root,"], ["light", '[data-theme="light"] {']])("%s", (_, start) => {
    const t = vars(start);
    expect(used.length).toBeGreaterThan(5);
    for (const k of new Set(used)) for (const bg of ["c-background", "c-surface"]) expect(ratio(t[k], t[bg]), `${k} on ${bg}`).toBeGreaterThanOrEqual(4.5);
  });
});

describe("the content policy stays strict", () => {
  it("allows no image source beyond the app itself: no data:, no blob:", () => {
    const csp: string = JSON.parse(readFileSync(join(process.cwd(), "../core/tauri.conf.json"), "utf8")).app.security.csp;
    expect(csp).not.toMatch(/img-src|data:|blob:/);
  });
});

void act;

describe("the change marks follow the repo and never read failure as clean (V12)", () => {
  const roots = { project_id: "p1", name: "app", root: "/src/app", worktrees: [] };
  const list = { path: "", entries: [e("a.ts")], truncated: false, skipped: 0 };
  const panel = (changed: unknown) => {
    const ipc = fakeIpc({ files_roots: roots, files_list: list, files_changed: changed });
    setTransport(ipc.transport);
    render(<FilesPanel projectId="p1" layout="full" />);
    return ipc;
  };
  const marked = () => screen.queryAllByText(S.files.changedInside).length + document.querySelectorAll("[aria-description]").length;

  it("rereads the marks when the repo signals a change, paced", async () => {
    let n = 0;
    const ipc = panel(() => ({ base: "abc", files: n++ ? [{ path: "a.ts", status: "M", from: null }] : [], truncated: false }));
    await screen.findByRole("tree", { name: S.files.tree });
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "files_changed")).toHaveLength(1));
    expect(marked()).toBe(0);
    act(() => ipc.emit("changed", {}));
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "files_changed")).toHaveLength(2));
    await waitFor(() => expect(marked()).toBeGreaterThan(0));
    // A burst inside the gap is one read, not one per event.
    act(() => { ipc.emit("changed", {}); ipc.emit("changed", {}); ipc.emit("changed", {}); });
    expect(ipc.calls.filter((c) => c.cmd === "files_changed").length).toBeLessThanOrEqual(3);
  });

  // Review of 318: the repo signal re-reads the marks only, and only for events that can mean this project's files moved.
  it("a repo signal re-reads only the change marks; stream-only and other-project events read nothing", async () => {
    const ipc = panel({ base: "abc", files: [], truncated: false });
    await screen.findByRole("tree", { name: S.files.tree });
    await waitFor(() => expect(ipc.calls.filter((c) => c.cmd === "files_changed")).toHaveLength(1));
    const count = (cmd: string) => ipc.calls.filter((c) => c.cmd === cmd).length;
    const lists = count("files_list");
    act(() => ipc.emit("changed", { streams: ["w-1"] }));
    act(() => ipc.emit("changed", { projects: [{ project_id: "p_other", rev: 3 }] }));
    await act(async () => { await new Promise((r) => setTimeout(r, 50)); });
    expect(count("files_changed")).toBe(1);
    act(() => ipc.emit("changed", { projects: [{ project_id: "p1", rev: 4 }] }));
    await waitFor(() => expect(count("files_changed")).toBe(2));
    // The tree was not listed again for it.
    expect(count("files_list")).toBe(lists);
  });

  it("says the marks are unknown when git status fails, and a refresh recovers", async () => {
    let fail = true;
    const ipc = panel(() => { if (fail) throw { error: "git_failed", detail: "boom" }; return { base: "abc", files: [{ path: "a.ts", status: "M", from: null }], truncated: false }; });
    expect(await screen.findByText(S.files.changesUnknown)).toBeTruthy();
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: S.files.changesRefresh }));
    await waitFor(() => expect(screen.queryByText(S.files.changesUnknown)).toBeNull());
    await waitFor(() => expect(marked()).toBeGreaterThan(0));
    expect(ipc.calls.filter((c) => c.cmd === "files_changed")).toHaveLength(2);
  });
});
