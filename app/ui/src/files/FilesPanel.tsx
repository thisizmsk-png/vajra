// The Files panel: the folder shown (the project's own or a worker copy), the tree, the open files and the viewer.
// `side` sits next to any view (⌘E); `full` is the Files view. Its own chunk: an idle shell never loads it.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent, RefObject } from "react";
import { onChangedPaced } from "../projects/poll";
import { Button, Icon, Switch, Text } from "../../components/ui/base";
import { S } from "../../strings";
import { ErrorBoundary } from "../ErrorBoundary";
import { Empty, Problem } from "../screens/states";
import { filesApi } from "./api";
import type { Change, Roots } from "./api";
import { FileTree } from "./FileTree";
import { FileViewer, readProblem } from "./FileViewer";
import { closeTab, openFileAt, registerFullView, setActiveTab, setFilesPanel, setFilesRoot, useFiles } from "./open";
import "./files.css";

const nameOf = (p: string) => p.slice(p.lastIndexOf("/") + 1);

/** The project's roots and worktrees, and the changed files of the folder shown. */
function useRoots(projectId: string) {
  const [roots, setRoots] = useState<Roots | null>(null);
  const [err, setErr] = useState<unknown>(null);
  const [n, setN] = useState(0);
  useEffect(() => {
    let live = true;
    setRoots(null);
    setErr(null);
    filesApi.roots(projectId).then((r) => live && setRoots(r), (e) => live && setErr(e));
    return () => { live = false; };
  }, [projectId, n]);
  return { roots, err, retry: () => setN((x) => x + 1) };
}

const CHANGE_MIN_GAP_MS = 2000;

/** Whether a `changed` payload may mean this project's files moved: it names the project, or names nothing (anything
 *  may have moved). A payload that only names streams, or only other projects, does not. */
export function repoMoved(payload: unknown, projectId: string): boolean {
  const p = (typeof payload === "object" && payload !== null ? payload : {}) as { streams?: unknown; projects?: unknown };
  if (Array.isArray(p.projects)) return (p.projects as { project_id?: unknown }[]).some((x) => x?.project_id === projectId);
  return !Array.isArray(p.streams);
}

/** The changed files of the folder shown. `refresh` re-reads them (the button, window focus); the repo's own change
 *  signal does too, paced. A failed read is `failed`, never an empty map: no mark must not read as "clean". */
function useChanges(projectId: string, worktree: string | null, refresh: number) {
  const [changes, setChanges] = useState<ReadonlyMap<string, Change>>(new Map());
  // The repo's own signal has its own counter: it re-reads only these marks, never the tree or the open file.
  const [signalled, setSignalled] = useState(0);
  const [failed, setFailed] = useState(false);
  const shownFor = useRef("");
  const seq = useRef(0);
  useEffect(() => {
    const mine = ++seq.current;
    // Another folder starts empty; a refresh of the same folder keeps its marks until the new ones arrive.
    const at = `${projectId}\u0000${worktree ?? ""}`;
    if (shownFor.current !== at) { setChanges(new Map()); setFailed(false); }
    shownFor.current = at;
    // Only the newest read may set state: an older answer arriving late must not undo a newer one.
    filesApi.changed(projectId, worktree).then(
      (c) => { if (mine === seq.current) { setChanges(new Map(c.files.map((f) => [f.path, f]))); setFailed(false); } },
      () => { if (mine === seq.current) { setChanges(new Map()); setFailed(true); } },
    );
    return () => { seq.current++; };
  }, [projectId, worktree, refresh, signalled]);
  // The repo moved: read again, at most once per gap, and not at all while the window is hidden. Output of a stream
  // alone, and another project's revision, say nothing about this folder.
  useEffect(() => onChangedPaced(CHANGE_MIN_GAP_MS, () => setSignalled((x) => x + 1), (p) => repoMoved(p, projectId)), [projectId]);
  return { changes, failed };
}

/** A counter bumped by the refresh button and whenever the window comes back into focus: agents change files all the
 * time, so marks and listings are fetched again then. */
function useRefresh(): [number, () => void] {
  const [n, setN] = useState(0);
  const bump = useCallback(() => setN((x) => x + 1), []);
  const last = useRef(0);
  useEffect(() => {
    // At most one refetch per FOCUS_REFRESH_MS on focus: switching windows back and forth must not hammer the core.
    // A focus inside the gap is not dropped: one refetch trails at the end of the gap, so a change made just before
    // the window came back is still read.
    let trailing: ReturnType<typeof setTimeout> | undefined;
    const fire = () => {
      if (trailing !== undefined) { clearTimeout(trailing); trailing = undefined; }
      last.current = Date.now();
      bump();
    };
    const onFocus = () => {
      const wait = FOCUS_REFRESH_MS - (Date.now() - last.current);
      if (wait <= 0) { fire(); return; }
      if (trailing === undefined) trailing = setTimeout(fire, wait);
    };
    window.addEventListener("focus", onFocus);
    return () => { window.removeEventListener("focus", onFocus); if (trailing !== undefined) clearTimeout(trailing); };
  }, [bump]);
  return [n, bump];
}

export const FOCUS_REFRESH_MS = 5000;

/** The open files as a row of buttons (each with its close button); Left/Right move between them. Closing one moves
 * focus to the tab now in its place (or the one before), or to this panel's tree when none is left, never the page. */
function OpenTabs({ panel }: { panel: RefObject<HTMLElement | null> }) {
  const f = useFiles();
  const list = useRef<HTMLUListElement>(null);
  const refocus = useRef<number | null>(null);
  useLayoutEffect(() => {
    const i = refocus.current;
    if (i === null) return;
    refocus.current = null;
    const tabs = list.current?.querySelectorAll<HTMLButtonElement>(".v-files__tab > button:first-child");
    const to = tabs?.length ? tabs[Math.min(i, tabs.length - 1)] : panel.current?.querySelector<HTMLElement>('[role="treeitem"][tabindex="0"]');
    to?.focus();
  }, [f.tabs]);
  if (!f.tabs.length) return null;
  const move = (e: KeyboardEvent, i: number) => {
    const to = e.key === "ArrowRight" ? i + 1 : e.key === "ArrowLeft" ? i - 1 : -1;
    if (to < 0 || to >= f.tabs.length) return;
    e.preventDefault();
    setActiveTab(f.tabs[to].key);
    (e.currentTarget.parentElement?.parentElement?.children[to]?.querySelector("button") as HTMLElement | null)?.focus();
  };
  const close = (key: string, i: number) => {
    refocus.current = i;
    closeTab(key);
  };
  return (
    <ul ref={list} className="v-files__tabs" aria-label={S.files.tabs}>
      {f.tabs.map((t, i) => {
        const on = t.key === f.active;
        return (
          <li key={t.key} className="v-files__tab" data-current={on || undefined}>
            <button type="button" aria-current={on || undefined} title={t.worktree ? `${t.path} · ${t.worktree}` : t.path}
              onClick={() => setActiveTab(t.key)} onKeyDown={(e) => move(e, i)}>
              {nameOf(t.path)}
            </button>
            <button type="button" className="v-vtab__x" aria-label={S.files.closeTab(nameOf(t.path))} onClick={() => close(t.key, i)}>
              <Icon name="close" size={12} />
            </button>
          </li>
        );
      })}
    </ul>
  );
}

/** An open file whose view threw: show its source instead (once), or close it. Never "Try again" on the same view. */
function ViewFailed({ onSource, onClose }: { onSource?: () => void; onClose: () => void }) {
  return (
    <div className="v-files__view">
      <div role="alert" className="v-problem">
        <Text variant="label">{S.files.viewFailed}</Text>
        <div className="v-files__actions">
          {onSource && <Button size="sm" onClick={onSource}>{S.files.showSource}</Button>}
          <Button size="sm" variant={onSource ? "ghost" : undefined} onClick={onClose}>{S.files.closeFile}</Button>
        </div>
      </div>
    </div>
  );
}

export function FilesPanel({ projectId, layout }: { projectId: string; layout: "side" | "full" }) {
  const f = useFiles();
  const { roots, err, retry } = useRoots(projectId);
  // A worker copy that is gone (its run was cleaned up) falls back to the project folder.
  const vanished = !!f.worktree && !!roots && !roots.worktrees.some((w) => w.name === f.worktree);
  const worktree = vanished ? null : f.worktree;
  // Forget a worker copy that is gone, so Open file (which has no roots list) uses the project folder too.
  useEffect(() => { if (vanished) setFilesRoot(null); }, [vanished]);
  // The full view shows the file itself, so opening one there leaves the side panel as it was.
  useEffect(() => (layout === "full" ? registerFullView() : undefined), [layout]);
  const [refresh, bumpAny] = useRefresh();
  // Only a deliberate Refresh or Retry asks a failed view again; the window-focus refetch updates marks and listings
  // but must leave a failure card (and the button focused on it) alone.
  const [asked, setAsked] = useState(0);
  const bump = () => { setAsked((x) => x + 1); bumpAny(); };
  const { changes, failed: changesFailed } = useChanges(projectId, worktree, refresh);
  const section = useRef<HTMLElement>(null);
  const [showIgnored, setShowIgnored] = useState(false);
  const [filter, setFilter] = useState("");
  const active = f.tabs.find((t) => t.key === f.active) ?? null;
  const reveal = f.reveal && active && f.reveal.key === active.key ? f.reveal : null;
  const options = useMemo(
    () => [{ value: "", label: S.files.projectRoot }, ...(roots?.worktrees ?? []).map((w) => ({ value: w.name, label: S.files.worktree(w.name, w.branch) }))],
    [roots],
  );
  const open = (path: string) => openFileAt(path, undefined, { worktree, panel: layout === "side" ? true : f.panel });
  // The open file whose view threw and is now shown as its source (the Source view is the plain path). If that throws
  // too, only closing the tab is offered.
  const [plain, setPlain] = useState<string | null>(null);
  const closeFailed = (key: string) => {
    closeTab(key);
    // The tree if it has a row to land on, else the panel's refresh button: focus never drops to the page.
    (section.current?.querySelector<HTMLElement>('[role="treeitem"][tabindex="0"]') ?? section.current?.querySelector<HTMLElement>(".v-files__refresh"))?.focus();
  };
  // The source mode belongs to an open tab: once its tab is closed, reopening the file starts from the default view.
  useEffect(() => { if (plain !== null && !f.tabs.some((t) => t.key === plain)) setPlain(null); }, [plain, f.tabs]);
  // Show source replaces the failure card (and the button that was focused), so focus moves to the viewer, not the body.
  const main = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => { if (plain !== null) main.current?.focus(); }, [plain]);

  return (
    <section ref={section} className={`v-files v-files--${layout}`} aria-label={S.files.panel}>
      <div className="v-files__head">
        {layout === "side" && <h2 className="v-files__title">{S.files.panel}</h2>}
        {options.length > 1 && (
          <select className="v-input v-files__root" aria-label={S.files.root} value={worktree ?? ""} onChange={(e) => setFilesRoot(e.target.value || null)}>
            {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
          </select>
        )}
        <button type="button" className="v-icon-btn v-files__refresh" aria-label={S.files.refresh} title={S.files.refresh} onClick={bump}>
          <Icon name="refresh" size={12} />
        </button>
        {layout === "side" && (
          <button type="button" className="v-icon-btn v-files__close" aria-label={S.frame.hideFiles} title={`${S.frame.hideFiles} (⌘E)`} onClick={() => setFilesPanel(false)}>
            <Icon name="close" size={12} />
          </button>
        )}
      </div>
      {err ? (
        <Problem title={S.files.loadFailed} detail={readProblem(err)} retry={retry} />
      ) : (
        <div className="v-files__body">
          <div className="v-files__side">
            <div className="v-files__tools">
              <input className="v-input v-files__filter" type="search" aria-label={S.files.filter} placeholder={S.files.filter} value={filter} onChange={(e) => setFilter(e.target.value)} />
              <label className="v-files__toggle">
                <Switch label={S.files.showIgnored} checked={showIgnored} onChange={setShowIgnored} />
                <span aria-hidden="true">{S.files.showIgnoredShort}</span>
              </label>
            </div>
            {changesFailed && (
              <p role="status" className="v-files__unknown">
                <span>{S.files.changesUnknown}</span>
                <button type="button" className="v-files__retry" aria-label={S.files.changesRefresh} onClick={bump}>{S.files.changesRefreshShort}</button>
              </p>
            )}
            <div className="v-files__treebox">
              <FileTree projectId={projectId} worktree={worktree} showIgnored={showIgnored} filter={filter} changes={changes} selected={active?.worktree === worktree ? active.path : null} onOpen={open} refresh={refresh} />
            </div>
          </div>
          <div ref={main} tabIndex={-1} className="v-files__main">
            <OpenTabs panel={section} />
            {active ? (
              // Each open file has its own boundary, so a view that throws never reaches the panel's or the shell's,
              // whose "Try again" would show the same tab and throw again. Its way out never repeats the crash.
              // Refresh is a way out too: it asks the view again (the file may have changed), not only a tab switch.
              <ErrorBoundary resetKey={`${active.key}\u0000${plain === active.key}\u0000${asked}`} fallback={
                <ViewFailed onSource={plain === active.key ? undefined : () => setPlain(active.key)} onClose={() => closeFailed(active.key)} />
              }>
                <FileViewer key={active.key} projectId={projectId} worktree={active.worktree} path={active.path}
                  change={active.worktree === worktree ? changes.get(active.path) : undefined}
                  line={reveal?.line} seq={reveal?.seq} refresh={refresh} source={plain === active.key}
                  onOpenFile={(p) => openFileAt(p, undefined, { worktree: active.worktree, panel: layout === "side" ? true : f.panel })} />
              </ErrorBoundary>
            ) : (
              <Empty title={S.files.noFileTitle} at="panel">{S.files.noFile}</Empty>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
