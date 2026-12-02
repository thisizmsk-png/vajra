// The Files panel's state, outside React so any screen can open a file without importing the panel (which is its own
// chunk, loaded only when shown). Small on purpose: the shell imports this eagerly.
import { useSyncExternalStore } from "react";

/** One open file: a path in the project folder, or in one of its worker copies (`worktree`). */
export type FileTab = { key: string; path: string; worktree: string | null };

export type FilesState = {
  /** The side panel, next to whatever view is shown. The full view is a route (`files`), not this flag. */
  panel: boolean;
  /** The folder the tree shows: the project's own (`null`) or a worker copy's folder name. */
  worktree: string | null;
  tabs: FileTab[];
  active: string | null;
  /** A line to scroll to and mark in the active file, set by `openFileAt`; `seq` changes on every request. */
  reveal: { key: string; line: number; seq: number } | null;
  /** Open the quick "Open file..." dialog. */
  quickOpen: boolean;
};

const MAX_TABS = 12;

let state: FilesState = { panel: false, worktree: null, tabs: [], active: null, reveal: null, quickOpen: false };
const listeners = new Set<() => void>();
let seq = 0;

function set(next: Partial<FilesState>) {
  state = { ...state, ...next };
  for (const l of listeners) l();
}

export const tabKey = (path: string, worktree: string | null) => `${worktree ?? ""}\u0000${path}`;

export function filesState(): FilesState {
  return state;
}

export function useFiles(): FilesState {
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    () => state,
  );
}

/**
 * Open `path` (relative to the project folder, forward slashes) in the Files panel, and show the panel unless the full
 * Files view is the one shown. With `line` (1-based) the viewer scrolls to that line and marks it. `worktree` names a
 * worker copy's folder; leave it out to use the folder the tree shows now. Other screens (agent chats, Review) call
 * this; the path is checked by the core like any other, so a bad one shows the core's refusal, never another file.
 */
export function openFileAt(path: string, line?: number, opts: { worktree?: string | null; panel?: boolean } = {}) {
  const clean = path.replace(/^\.\//, "");
  if (!clean || clean.startsWith("/")) return;
  const worktree = opts.worktree === undefined ? state.worktree : opts.worktree;
  const key = tabKey(clean, worktree);
  const has = state.tabs.some((t) => t.key === key);
  let tabs = has ? state.tabs : [...state.tabs, { key, path: clean, worktree }];
  // Past the limit the oldest other tab closes.
  if (tabs.length > MAX_TABS) {
    const drop = tabs.find((t) => t.key !== key)!.key;
    tabs = tabs.filter((t) => t.key !== drop);
  }
  set({
    tabs,
    active: key,
    worktree,
    // While the full Files view is shown it shows the file, so the side panel is left as it was.
    panel: opts.panel ?? (fullViews > 0 ? state.panel : true),
    reveal: line && line > 0 ? { key, line: Math.floor(line), seq: ++seq } : null,
  });
}

/** How many full Files views are mounted (the Files view registers itself); not state, so nothing re-renders on it. */
let fullViews = 0;
/** Called by the full Files view while it is shown; returns the call that unregisters it. */
export function registerFullView(): () => void {
  fullViews++;
  let done = false;
  return () => { if (!done) { done = true; fullViews--; } };
}

export function closeTab(key: string) {
  const i = state.tabs.findIndex((t) => t.key === key);
  if (i < 0) return;
  const tabs = state.tabs.filter((t) => t.key !== key);
  const active = state.active === key ? (tabs[Math.min(i, tabs.length - 1)]?.key ?? null) : state.active;
  set({ tabs, active, reveal: state.reveal?.key === key ? null : state.reveal });
}

export const setActiveTab = (key: string) => set({ active: key });
export const setFilesPanel = (panel: boolean) => set({ panel });
export const toggleFilesPanel = () => set({ panel: !state.panel });
export const setFilesRoot = (worktree: string | null) => set({ worktree });
export const setQuickOpen = (quickOpen: boolean) => set({ quickOpen });

/** Forget open files and the chosen folder (another project was picked). The panel stays as it was. */
export function resetFiles() {
  set({ worktree: null, tabs: [], active: null, reveal: null, quickOpen: false });
}
