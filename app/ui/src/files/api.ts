// The Files panel's core commands (app/core desktop files). Read-only: a project's folder or one of its run worktrees,
// named by project id and worktree folder name; the core picks the root and checks every path. Paths are relative,
// with forward slashes, "" for the root.
import { callCore as call } from "../ipc";

export type EntryKind = "dir" | "file" | "link" | "other";
/** `link` is a link that leads outside the project (or nowhere): listed, never opened. A link inside is its target's kind with `link: true`. */
export type Entry = { name: string; path: string; kind: EntryKind; link: boolean; size: number | null; ignored: boolean };
export type Listing = { path: string; entries: Entry[]; truncated: boolean; skipped: number };
export type Worktree = { name: string; branch: string | null };
export type Roots = { project_id: string; name: string; root: string; worktrees: Worktree[] };
export type FileRead =
  | { path: string; size: number; kind: "text"; text: string }
  | { path: string; size: number; kind: "image"; mime: string; base64: string }
  | { path: string; size: number; kind: "binary" }
  | { path: string; size: number; kind: "too_large"; cap: number };
export type ChangeStatus = "M" | "A" | "D" | "R";
export type Change = { path: string; status: ChangeStatus; from: string | null };
export type Changed = { base: string | null; files: Change[]; truncated: boolean };
/**
 * A file's changes since the tree's base, as line marks only: the core never sends what the file held at the base
 * (until the engine-side key check ships), so `text` is the current file. `added` are current line numbers (1-based);
 * `removed` are `[after, count]`: `count` base lines were removed just after current line `after` (0 = before line 1).
 */
/** The base side of a diff. `base_text` is sent only when the engine has checked it holds no signing key; otherwise it
 * is hidden and `notice` says why, as a code (`holds_key`, `unchecked`, `too_large`). A file new since the base has no
 * base side: not hidden, no text, no notice. */
export type BaseSide =
  | { base_hidden: false; base_text: string | null; notice: null }
  | { base_hidden: true; base_text: null; notice: string };

export type FileDiff =
  | ({ path: string; kind: "text"; base: string; text: string; added: number[]; removed: [number, number][]; untracked: boolean } & BaseSide)
  | ({ path: string; kind: "deleted"; base: string } & BaseSide)
  | { path: string; kind: "binary" }
  | { path: string; kind: "too_large"; cap: number };

const wt = (worktree: string | null) => (worktree ? { worktree } : {});

export const filesApi = {
  roots: (projectId: string) => call<Roots>("files_roots", { projectId }),
  list: (projectId: string, worktree: string | null, path: string, showIgnored: boolean) =>
    call<Listing>("files_list", { projectId, ...wt(worktree), path, showIgnored }),
  index: (projectId: string, worktree: string | null) => call<{ paths: string[]; truncated: boolean }>("files_index", { projectId, ...wt(worktree) }),
  read: (projectId: string, worktree: string | null, path: string) => call<FileRead>("files_read", { projectId, ...wt(worktree), path }),
  changed: (projectId: string, worktree: string | null) => call<Changed>("files_changed", { projectId, ...wt(worktree) }),
  diff: (projectId: string, worktree: string | null, path: string) => call<FileDiff>("files_diff", { projectId, ...wt(worktree), path }),
  /** Only after the person confirmed the whole address; the core refuses anything but http(s). */
  openLink: (url: string) => call<{ opened: boolean }>("files_open_link", { url }),
};
