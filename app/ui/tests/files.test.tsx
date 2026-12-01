import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import { FileTree, deletedEntries } from "../src/files/FileTree";
import { FileViewer, modesFor, noticeText } from "../src/files/FileViewer";
import { Markdown, classifyLink, decodeEntities, resolveRelative } from "../src/files/Markdown";
import { HIGHLIGHT_MAX, hastToLines, highlight, languageFor, plainLines } from "../src/files/code";
import { formatSize, prettyJson, summarize } from "../src/files/manifest";
import { closeTab, filesState, openFileAt, resetFiles, setFilesPanel, tabKey } from "../src/files/open";
import { MAX_SHOWN, rank } from "../src/files/QuickOpen";
import { FilesFor } from "../src/files/host";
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
    expect(screen.getAllByRole("treeitem").map((i) => i.getAttribute("aria-label") ?? i.textContent).filter((t) => t?.startsWith("main"))).toHaveLength(1);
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
    expect(c.onWebLink).toHaveBeenCalledWith("https://example.com/a?b=1");
    fireEvent.click(screen.getByRole("button", { name: "setup" }));
    expect(c.onOpenFile).toHaveBeenCalledWith("README.md");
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
