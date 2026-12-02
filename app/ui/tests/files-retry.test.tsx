// An open file whose view throws must not loop: its way out shows the source once, then only closing it (V162-2).
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setTransport } from "../src/ipc";
import { FilesPanel } from "../src/files/FilesPanel";
import { filesState, openFileAt, resetFiles, setFilesPanel } from "../src/files/open";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

// A viewer that throws in its default view, and in Source view too when `sourceThrows` is set.
const crash = vi.hoisted(() => ({ sourceThrows: false, renders: [] as string[] }));
vi.mock("../src/files/FileViewer", async (actual) => {
  const real = await actual<typeof import("../src/files/FileViewer")>();
  return {
    ...real,
    FileViewer: ({ path, source }: { path: string; source?: boolean }) => {
      crash.renders.push(`${path}:${source ? "source" : "default"}`);
      if (!source || crash.sourceThrows) throw new RangeError("Maximum call stack size exceeded");
      return <p>source of {path}</p>;
    },
  };
});

describe("an open file whose view throws", () => {
  let error: ReturnType<typeof vi.spyOn>;
  beforeEach(() => {
    resetFiles();
    setFilesPanel(false);
    crash.sourceThrows = false;
    crash.renders = [];
    error = vi.spyOn(console, "error").mockImplementation(() => {});
    setTransport(fakeIpc({
      files_roots: { project_id: "p1", name: "api", root: "/src/api", worktrees: [] },
      files_changed: { base: "abc", files: [], truncated: false },
      files_list: { path: "", entries: [{ name: "deep.md", path: "deep.md", kind: "file", link: false, size: 10, ignored: false }], truncated: false, skipped: 0 },
    }).transport);
  });
  afterEach(() => { cleanup(); error.mockRestore(); });

  it("offers its source instead of the same view again, and the source shows", async () => {
    render(<FilesPanel projectId="p1" layout="full" />);
    act(() => { openFileAt("deep.md"); });
    expect(await screen.findByText(S.files.viewFailed)).toBeTruthy();
    // No "Try again" that would render the crashing view again; the panel and the tree stay up.
    expect(screen.queryByRole("button", { name: S.shell.retry })).toBeNull();
    expect(screen.queryByText(S.shell.errorTitle)).toBeNull();
    expect(await screen.findByRole("treeitem", { name: "deep.md" })).toBeTruthy();
    const before = crash.renders.length;
    fireEvent.click(screen.getByRole("button", { name: S.files.showSource }));
    expect(await screen.findByText("source of deep.md")).toBeTruthy();
    // After the switch the default view is never rendered again.
    expect(crash.renders.slice(before).every((r) => r === "deep.md:source")).toBe(true);
  });

  it("when the source view throws too, only closing is offered, and closing removes the tab", async () => {
    crash.sourceThrows = true;
    render(<FilesPanel projectId="p1" layout="full" />);
    act(() => { openFileAt("deep.md"); });
    fireEvent.click(await screen.findByRole("button", { name: S.files.showSource }));
    await waitFor(() => expect(screen.queryByRole("button", { name: S.files.showSource })).toBeNull());
    expect(screen.getByText(S.files.viewFailed)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: S.files.closeFile }));
    await waitFor(() => expect(filesState().tabs).toHaveLength(0));
    expect(screen.queryByText(S.files.viewFailed)).toBeNull();
    expect(screen.getByText(S.files.noFile)).toBeTruthy();
  });

  it("after Show source focus stays inside the panel, and the tree and tabs keep working", async () => {
    render(<FilesPanel projectId="p1" layout="full" />);
    act(() => { openFileAt("deep.md"); });
    fireEvent.click(await screen.findByRole("button", { name: S.files.showSource }));
    expect(await screen.findByText("source of deep.md")).toBeTruthy();
    expect(document.activeElement).not.toBe(document.body);
    expect(screen.getByRole("region", { name: S.files.panel }).contains(document.activeElement)).toBe(true);
    expect(screen.getByRole("treeitem", { name: "deep.md" })).toBeTruthy();
    expect(screen.getByRole("button", { name: S.files.closeTab("deep.md") })).toBeTruthy();
  });

  it("a window focus leaves the failure card (and its focused button) alone; the Refresh button asks the view again", async () => {
    render(<FilesPanel projectId="p1" layout="full" />);
    act(() => { openFileAt("deep.md"); });
    const show = await screen.findByRole("button", { name: S.files.showSource });
    show.focus();
    const before = crash.renders.length;
    act(() => { window.dispatchEvent(new Event("focus")); });
    await act(async () => {});
    expect(crash.renders.length).toBe(before);
    expect(screen.getByRole("button", { name: S.files.showSource })).toBe(show);
    expect(document.activeElement).toBe(show);
    fireEvent.click(screen.getByRole("button", { name: S.files.refresh }));
    await waitFor(() => expect(crash.renders.length).toBeGreaterThan(before));
  });

  it("closing a tab and reopening the file starts from the default view, not the source", async () => {
    render(<FilesPanel projectId="p1" layout="full" />);
    act(() => { openFileAt("deep.md"); });
    fireEvent.click(await screen.findByRole("button", { name: S.files.showSource }));
    expect(await screen.findByText("source of deep.md")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: S.files.closeTab("deep.md") }));
    await waitFor(() => expect(filesState().tabs).toHaveLength(0));
    act(() => { openFileAt("deep.md"); });
    expect(await screen.findByText(S.files.viewFailed)).toBeTruthy();
  });

  it("closing a failed file with no tree row to land on keeps focus off the page body", async () => {
    crash.sourceThrows = true;
    render(<FilesPanel projectId="p1" layout="full" />);
    act(() => { openFileAt("deep.md"); });
    fireEvent.click(await screen.findByRole("button", { name: S.files.showSource }));
    fireEvent.click(await screen.findByRole("button", { name: S.files.closeFile }));
    await waitFor(() => expect(filesState().tabs).toHaveLength(0));
    expect(document.activeElement).not.toBe(document.body);
  });

  it("another file opened next gets its own default view, not the source mode of the last one", async () => {
    render(<FilesPanel projectId="p1" layout="full" />);
    act(() => { openFileAt("deep.md"); });
    expect(await screen.findByText(S.files.viewFailed)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: S.files.showSource }));
    expect(await screen.findByText("source of deep.md")).toBeTruthy();
    act(() => { openFileAt("other.md"); });
    // A fresh file gets its default view (which this stand-in throws in), not the source mode of the last one.
    expect(await screen.findByText(S.files.viewFailed)).toBeTruthy();
    expect(screen.getByRole("button", { name: S.files.showSource })).toBeTruthy();
  });
});
