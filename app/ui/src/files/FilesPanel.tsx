// The Files panel: the folder shown (the project's own or a worker copy), the tree, the open files and the viewer.
// `side` sits next to any view (⌘E); `full` is the Files view. Its own chunk: an idle shell never loads it.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { onChangedPaced } from "../projects/poll";
import type { KeyboardEvent } from "react";
import { Icon, Switch } from "../../components/ui/base";
import { S } from "../../strings";
import { Empty, Problem } from "../screens/states";
import { filesApi } from "./api";
import type { Change, Roots } from "./api";
import { FileTree } from "./FileTree";
import { FileViewer, readProblem } from "./FileViewer";
import { closeTab, openFileAt, setActiveTab, setFilesPanel, setFilesRoot, useFiles } from "./open";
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

/** The changed files of the folder shown. They are read again when the repo says it moved (paced) or on request, and a
 *  failed read is `failed`, never an empty map: no mark must not read as "clean". */
function useChanges(projectId: string, worktree: string | null) {
  const [changes, setChanges] = useState<ReadonlyMap<string, Change>>(new Map());
  const [failed, setFailed] = useState(false);
  const seq = useRef(0);
  const read = useCallback(() => {
    // Only the newest read may set state: an older answer arriving late must not undo a newer one.
    const mine = ++seq.current;
    filesApi.changed(projectId, worktree).then(
      (c) => { if (mine === seq.current) { setChanges(new Map(c.files.map((f) => [f.path, f]))); setFailed(false); } },
      () => { if (mine === seq.current) { setChanges(new Map()); setFailed(true); } },
    );
  }, [projectId, worktree]);
  useEffect(() => {
    setChanges(new Map());
    setFailed(false);
    read();
    const off = onChangedPaced(CHANGE_MIN_GAP_MS, read);
    return () => { seq.current++; off(); };
  }, [read]);
  return { changes, failed, refresh: read };
}

/** The open files as a row of buttons (each with its close button); Left/Right move between them. */
function OpenTabs() {
  const f = useFiles();
  if (!f.tabs.length) return null;
  const move = (e: KeyboardEvent, i: number) => {
    const to = e.key === "ArrowRight" ? i + 1 : e.key === "ArrowLeft" ? i - 1 : -1;
    if (to < 0 || to >= f.tabs.length) return;
    e.preventDefault();
    setActiveTab(f.tabs[to].key);
    (e.currentTarget.parentElement?.parentElement?.children[to]?.querySelector("button") as HTMLElement | null)?.focus();
  };
  return (
    <ul className="v-files__tabs" aria-label={S.files.tabs}>
      {f.tabs.map((t, i) => {
        const on = t.key === f.active;
        return (
          <li key={t.key} className="v-files__tab" data-current={on || undefined}>
            <button type="button" aria-current={on || undefined} title={t.worktree ? `${t.path} · ${t.worktree}` : t.path}
              onClick={() => setActiveTab(t.key)} onKeyDown={(e) => move(e, i)}>
              {nameOf(t.path)}
            </button>
            <button type="button" className="v-vtab__x" aria-label={S.files.closeTab(nameOf(t.path))} onClick={() => closeTab(t.key)}>
              <Icon name="close" size={12} />
            </button>
          </li>
        );
      })}
    </ul>
  );
}

export function FilesPanel({ projectId, layout }: { projectId: string; layout: "side" | "full" }) {
  const f = useFiles();
  const { roots, err, retry } = useRoots(projectId);
  // A worker copy that is gone (its run was cleaned up) falls back to the project folder.
  const worktree = f.worktree && roots && !roots.worktrees.some((w) => w.name === f.worktree) ? null : f.worktree;
  const { changes, failed: changesFailed, refresh } = useChanges(projectId, worktree);
  const [showIgnored, setShowIgnored] = useState(false);
  const [filter, setFilter] = useState("");
  const active = f.tabs.find((t) => t.key === f.active) ?? null;
  const reveal = f.reveal && active && f.reveal.key === active.key ? f.reveal : null;
  const options = useMemo(
    () => [{ value: "", label: S.files.projectRoot }, ...(roots?.worktrees ?? []).map((w) => ({ value: w.name, label: S.files.worktree(w.name, w.branch) }))],
    [roots],
  );
  const open = (path: string) => openFileAt(path, undefined, { worktree, panel: layout === "side" ? true : f.panel });

  return (
    <section className={`v-files v-files--${layout}`} aria-label={S.files.panel}>
      <div className="v-files__head">
        {layout === "side" && <h2 className="v-files__title">{S.files.panel}</h2>}
        {options.length > 1 && (
          <select className="v-input v-files__root" aria-label={S.files.root} value={worktree ?? ""} onChange={(e) => setFilesRoot(e.target.value || null)}>
            {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
          </select>
        )}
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
                <button type="button" className="v-files__refresh" aria-label={S.files.changesRefresh} onClick={refresh}>{S.files.changesRefreshShort}</button>
              </p>
            )}
            <div className="v-files__treebox">
              <FileTree projectId={projectId} worktree={worktree} showIgnored={showIgnored} filter={filter} changes={changes} selected={active?.worktree === worktree ? active.path : null} onOpen={open} />
            </div>
          </div>
          <div className="v-files__main">
            <OpenTabs />
            {active ? (
              <FileViewer key={active.key} projectId={projectId} worktree={active.worktree} path={active.path}
                change={active.worktree === worktree ? changes.get(active.path) : undefined}
                line={reveal?.line} seq={reveal?.seq}
                onOpenFile={(p) => openFileAt(p, undefined, { worktree: active.worktree, panel: layout === "side" ? true : f.panel })} />
            ) : (
              <Empty title={S.files.noFileTitle} at="panel">{S.files.noFile}</Empty>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
