// The project's folder tree: an ARIA tree (roving tabindex; Up/Down, Home/End, Right opens or enters a folder, Left
// closes it or goes to its parent, Enter opens a file). Folders load when first opened. The filter narrows what is
// loaded (a match keeps its folders); ignored entries come only when "Show ignored files" is on.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { Icon } from "../../components/ui/base";
import { S } from "../../strings";
import { filesApi } from "./api";
import type { Change, Entry } from "./api";

type Folder = { state: "loading" | "ok" | "error"; entries: Entry[]; truncated: boolean };
type Row = { e: Entry; level: number; parent: string | null } | { note: string; level: number; key: string };

const STATUS_MARK: Record<string, string> = { M: "M", A: "A", D: "D", R: "R" };

// Folders first, then by name in code-unit order, as the core lists them, so merging in deleted entries keeps its order.
const sortEntries = (list: Entry[]) =>
  list.sort((a, b) => ((a.kind === "dir") === (b.kind === "dir") ? (a.name < b.name ? -1 : a.name > b.name ? 1 : 0) : a.kind === "dir" ? -1 : 1));

/** Deleted files from the changed list as tree entries under their folders, with every folder on their way. */
export function deletedEntries(changes: ReadonlyMap<string, Change>): { children: Map<string, Entry[]>; dirs: Set<string> } {
  const children = new Map<string, Entry[]>();
  const dirs = new Set<string>();
  const add = (parent: string, e: Entry) => {
    const list = children.get(parent) ?? [];
    if (!list.some((x) => x.name === e.name)) list.push(e);
    children.set(parent, list);
  };
  for (const c of changes.values()) {
    if (c.status !== "D") continue;
    const parts = c.path.split("/").filter(Boolean);
    if (!parts.length) continue;
    for (let i = 0; i < parts.length; i++) {
      const path = parts.slice(0, i + 1).join("/");
      const parent = parts.slice(0, i).join("/");
      const last = i === parts.length - 1;
      if (!last) dirs.add(path);
      add(parent, { name: parts[i], path, kind: last ? "file" : "dir", link: false, size: null, ignored: false });
    }
  }
  return { children, dirs };
}

/** Whether a refusal says the path is not there (the core's `not_found`). */
const gone = (e: unknown) => !!e && typeof e === "object" && (e as { error?: unknown }).error === "not_found";

export function FileTree({ projectId, worktree, showIgnored, filter, changes, selected, onOpen, refresh = 0 }: {
  projectId: string;
  worktree: string | null;
  showIgnored: boolean;
  filter: string;
  /** Bumped to list every shown folder again (the panel's refresh). */
  refresh?: number;
  /** Changed files by path, to mark them (and their folders). */
  changes: ReadonlyMap<string, Change>;
  selected: string | null;
  onOpen: (path: string) => void;
}) {
  const [folders, setFolders] = useState<ReadonlyMap<string, Folder>>(new Map());
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const [focus, setFocus] = useState<string | null>(null);
  const refs = useRef(new Map<string, HTMLLIElement>());
  const gen = useRef(0);

  // Files deleted since the base are not on disk, so no listing has them: they (and any folder that now exists only
  // because of them) are merged in from the changed files, so a deletion can be opened to its Changes view.
  const ghosts = useMemo(() => deletedEntries(changes), [changes]);
  const ghostRef = useRef(ghosts);
  ghostRef.current = ghosts;

  const load = useCallback((path: string) => {
    const g = gen.current;
    setFolders((m) => new Map(m).set(path, { state: "loading", entries: m.get(path)?.entries ?? [], truncated: false }));
    filesApi.list(projectId, worktree, path, showIgnored).then(
      (l) => g === gen.current && setFolders((m) => new Map(m).set(path, { state: "ok", entries: l.entries, truncated: l.truncated })),
      // A folder that is gone from disk (not found) but holds deleted files is shown with those files alone. Any other
      // failure (outside the root, no permission) stays a failure, so the real error is not hidden.
      (e) => g === gen.current && setFolders((m) => new Map(m).set(path, { state: gone(e) && ghostRef.current.dirs.has(path) ? "ok" : "error", entries: [], truncated: false })),
    );
  }, [projectId, worktree, showIgnored]);

  // Another folder, the ignored toggle or a refresh: start again from the root, keeping open folders open. A refresh
  // keeps what is shown until the new listings arrive, so the tree does not flash.
  const shownFor = useRef<unknown>(null);
  useEffect(() => {
    gen.current++;
    if (shownFor.current !== load) setFolders(new Map());
    shownFor.current = load;
    load("");
    open.forEach((p) => load(p));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load, refresh]);

  const toggle = (path: string, to: boolean) => {
    setOpen((s) => {
      const n = new Set(s);
      if (to) n.add(path);
      else n.delete(path);
      return n;
    });
    // A folder that never loaded, or whose listing failed, is (re)listed when opened.
    if (to && (!folders.has(path) || folders.get(path)?.state === "error")) load(path);
  };

  const changedDirs = useMemo(() => {
    const dirs = new Set<string>();
    for (const p of changes.keys()) {
      const parts = p.split("/");
      for (let i = 1; i < parts.length; i++) dirs.add(parts.slice(0, i).join("/"));
    }
    return dirs;
  }, [changes]);

  const q = filter.trim().toLowerCase();
  const rows = useMemo(() => {
    const out: Row[] = [];
    // A folder's entries: what the core listed, plus deleted files and gone folders it does not list.
    const entriesOf = (path: string): Entry[] => {
      const listed = folders.get(path)?.entries ?? [];
      const extra = (ghosts.children.get(path) ?? []).filter((g) => !listed.some((e) => e.name === g.name));
      return extra.length ? sortEntries([...listed, ...extra]) : listed;
    };
    // Whether a loaded entry, or something loaded under it, matches the filter.
    const matches = (e: Entry): boolean => {
      if (!q || e.path.toLowerCase().includes(q)) return true;
      return e.kind === "dir" && (folders.has(e.path) || ghosts.dirs.has(e.path)) && entriesOf(e.path).some(matches);
    };
    const walk = (path: string, level: number, parent: string | null) => {
      const f = folders.get(path);
      if (!f) return;
      const entries = entriesOf(path);
      if (f.state === "loading" && !entries.length) return void out.push({ note: S.files.loading, level, key: `${path}#loading` });
      if (f.state === "error") return void out.push({ note: S.files.loadFailed, level, key: `${path}#error` });
      if (!entries.length && path === "") return void out.push({ note: S.files.empty, level, key: "#empty" });
      for (const e of entries) {
        if (!matches(e)) continue;
        out.push({ e, level, parent });
        // With a filter, folders holding a match are shown open.
        if (e.kind === "dir" && (open.has(e.path) || (q && folders.has(e.path)))) walk(e.path, level + 1, e.path);
      }
      if (f.truncated) out.push({ note: S.files.truncated, level, key: `${path}#cut` });
    };
    walk("", 1, null);
    return out;
  }, [folders, open, q, ghosts]);

  const items = rows.filter((r): r is Extract<Row, { e: Entry }> => "e" in r);
  const focusPath = focus && items.some((r) => r.e.path === focus) ? focus : (items[0]?.e.path ?? null);

  const go = (ev: KeyboardEvent, i: number) => {
    ev.preventDefault();
    const t = items[Math.min(items.length - 1, Math.max(0, i))];
    if (!t) return;
    setFocus(t.e.path);
    refs.current.get(t.e.path)?.focus();
  };
  const key = (ev: KeyboardEvent, r: Extract<Row, { e: Entry }>) => {
    const i = items.indexOf(r);
    const dir = r.e.kind === "dir";
    if (ev.key === "ArrowDown") go(ev, i + 1);
    else if (ev.key === "ArrowUp") go(ev, i - 1);
    else if (ev.key === "Home") go(ev, 0);
    else if (ev.key === "End") go(ev, items.length - 1);
    else if (ev.key === "ArrowRight" && dir) {
      ev.preventDefault();
      if (!open.has(r.e.path)) toggle(r.e.path, true);
      else go(ev, i + 1);
    } else if (ev.key === "ArrowLeft") {
      ev.preventDefault();
      if (dir && open.has(r.e.path)) toggle(r.e.path, false);
      else if (r.parent) go(ev, items.findIndex((x) => x.e.path === r.parent));
    } else if (ev.key === "Enter" || ev.key === " ") {
      ev.preventDefault();
      if (dir) toggle(r.e.path, !open.has(r.e.path));
      else if (r.e.kind === "file") onOpen(r.e.path);
    }
  };

  if (q && !items.length && folders.get("")?.state === "ok") return <p className="v-files__note">{S.files.noMatch}</p>;

  return (
    <ul role="tree" aria-label={S.files.tree} className="v-tree v-files__tree">
      {rows.map((r) => {
        if (!("e" in r)) return <li key={r.key} role="none" className="v-files__note" style={{ paddingLeft: 4 + (r.level - 1) * 16 + 24 }}>{r.note}</li>;
        const { e } = r;
        const dir = e.kind === "dir";
        const isOpen = dir && (open.has(e.path) || (!!q && folders.has(e.path)));
        const ch = changes.get(e.path);
        const mark = ch ? STATUS_MARK[ch.status] : dir && changedDirs.has(e.path) ? "•" : "";
        const markLabel = ch ? S.files.status[ch.status] : mark ? S.files.changedInside : "";
        const unopenable = e.kind === "link" || e.kind === "other";
        return (
          <li
            key={e.path}
            ref={(el) => { if (el) refs.current.set(e.path, el); else refs.current.delete(e.path); }}
            role="treeitem"
            aria-level={r.level}
            aria-selected={e.path === selected}
            aria-expanded={dir ? isOpen : undefined}
            aria-disabled={unopenable || undefined}
            aria-description={[markLabel, e.ignored ? S.files.ignored : "", e.kind === "link" ? S.files.link : e.kind === "other" ? S.files.other : ""].filter(Boolean).join(", ") || undefined}
            tabIndex={e.path === focusPath ? 0 : -1}
            className={["v-row", e.ignored && "v-files__ign", ch && `v-files__ch--${ch.status}`].filter(Boolean).join(" ")}
            style={{ paddingLeft: 4 + (r.level - 1) * 16 }}
            title={e.kind === "link" ? S.files.link : e.path}
            onClick={() => {
              setFocus(e.path);
              if (dir) toggle(e.path, !open.has(e.path));
              else if (e.kind === "file") onOpen(e.path);
            }}
            onKeyDown={(ev) => key(ev, r)}
          >
            <span aria-hidden="true" className="v-tree__twisty">
              {dir ? <Icon name="chevron" size={12} className={isOpen ? "v-tree__chev v-tree__chev--open" : "v-tree__chev"} /> : null}
            </span>
            <Icon name={dir ? "folder" : "file"} size={12} className="v-files__icon" />
            <span className="v-tree__label">{e.name}</span>
            {unopenable && <span aria-hidden="true" className="v-files__why">{e.kind === "link" ? S.files.linkShort : S.files.otherShort}</span>}
            {mark && <span aria-hidden="true" className={`v-files__mark v-files__mark--${ch?.status ?? "dir"}`}>{mark}</span>}
          </li>
        );
      })}
    </ul>
  );
}
