// One open file, read-only. Code gets line numbers and (lazily) highlighting; Markdown is rendered (or its source);
// JSON is pretty-printed; package.json and Cargo.toml get a summary; images are painted on a canvas from their bytes
// (the window's content policy allows no data: or blob: images); SVG is shown as its source; binary and large files
// get a note. A changed file can show its changes: line marks always, and what it held at the base only once the
// engine has checked that content for the signing key (otherwise a notice says why it is hidden).
import { lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { AlertDialog, SegmentedControl } from "../../components/ui/base";
import { VirtualList } from "../../components/ui/desktop";
import { S } from "../../strings";
import { ErrorBoundary } from "../ErrorBoundary";
import { isIpcError } from "../ipc";
import { LoadingRows, Problem, problemDetail } from "../screens/states";
import { filesApi } from "./api";
import type { Change, FileDiff, FileRead } from "./api";
import type { Line } from "./code";
import { Bitmap } from "./Bitmap";
import { isLocalAddress, textMismatch } from "./links";
import { formatSize, fromBase64, hasSummary, prettyJson, summarize } from "./manifest";
import { tooNested } from "./nesting";

const Markdown = lazy(() => import("./Markdown").then((m) => ({ default: m.Markdown })));

export const ROW_H = 18;
type Mode = "rendered" | "source" | "formatted" | "summary" | "changes";

const ext = (p: string) => p.slice(p.lastIndexOf(".") + 1).toLowerCase();
const isMd = (p: string) => ["md", "markdown", "mdx"].includes(ext(p));
const isJson = (p: string) => ["json", "jsonc"].includes(ext(p)) && !/package\.json$/i.test(p);

/** The modes a text file offers, first is the default. */
export function modesFor(path: string, changed: boolean): Mode[] {
  const first: Mode[] = isMd(path) ? ["rendered"] : hasSummary(path) ? ["summary"] : isJson(path) ? ["formatted"] : [];
  return [...first, "source", ...(changed ? (["changes"] as const) : [])];
}

/** A refusal from the core in words; anything else in the core's own words. */
export function readProblem(e: unknown): string {
  if (isIpcError(e) && S.files.refused[e.error]) return S.files.refused[e.error];
  return problemDetail(e);
}

/** The height of an element, kept current. */
function useHeight<T extends HTMLElement>(): [React.RefObject<T>, number] {
  const ref = useRef<T>(null) as React.RefObject<T>;
  const [h, setH] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    setH(el.clientHeight);
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => setH(el.clientHeight));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, h];
}

/** Plain lines first, then highlighted ones once the highlighter (its own chunk) has them. */
function useLines(text: string, path: string): { lines: Line[]; plain: boolean } {
  const [state, setState] = useState<{ key: string; lines: Line[] } | null>(null);
  const key = `${path}\u0000${text.length}\u0000${text.slice(0, 64)}`;
  useEffect(() => {
    let live = true;
    import("./code").then(async (c) => {
      const lines = await c.highlight(text, c.languageFor(path));
      if (live) setState({ key, lines });
    });
    return () => { live = false; };
  }, [text, path, key]);
  const plain = useMemo(() => {
    const parts = text.split("\n");
    if (parts.length > 1 && parts[parts.length - 1] === "") parts.pop();
    return parts.map((t) => [{ text: t, kinds: [] as string[] }]);
  }, [text]);
  return state && state.key === key ? { lines: state.lines, plain: false } : { lines: plain, plain: true };
}

type Marks = { added: ReadonlySet<number>; removed: ReadonlyMap<number, number> };

/** Code with line numbers: only the lines in view are in the page. `line` (1-based) is scrolled to and marked. */
export function CodeView({ text, path, line, seq, marks, label }: { text: string; path: string; line?: number; seq?: number; marks?: Marks; label: string }) {
  const { lines } = useLines(text, path);
  const [ref, measured] = useHeight<HTMLDivElement>();
  // Before the first layout (or with no layout at all, as in a test) a screenful is assumed.
  const height = measured || 480;
  const big = text.length > 300_000;
  useEffect(() => {
    const el = ref.current?.querySelector<HTMLElement>(".v-code__scroll");
    if (!el || !line || !height) return;
    el.scrollTop = Math.max(0, (line - 1) * ROW_H - Math.floor(height / 3));
  }, [line, seq, height, ref]);
  const gutter = `${String(lines.length).length + 1}ch`;
  return (
    <div ref={ref} className="v-code" style={{ ["--v-gutter" as string]: gutter }}>
      {big && <p className="v-files__note">{S.files.plainOnly}</p>}
      {(
        <VirtualList
          className="v-code__scroll"
          role="region"
          aria-label={label}
          tabIndex={0}
          count={lines.length}
          rowHeight={ROW_H}
          height={height - (big ? ROW_H + 8 : 0)}
          renderRow={(i) => {
            const n = i + 1;
            // Lines removed after line n are a rule under it; lines removed before line 1, a rule over it.
            const below = marks?.removed.get(n);
            const above = n === 1 ? marks?.removed.get(0) : undefined;
            const removed = (below ?? 0) + (above ?? 0);
            const cls = ["v-code__line", n === line && "v-code__line--here", marks?.added.has(n) && "v-code__line--add", below && "v-code__line--cut-below", above && "v-code__line--cut-above"].filter(Boolean).join(" ");
            return (
              <div className={cls} title={removed ? S.files.changes.removed(removed) : marks?.added.has(n) ? S.files.changes.added : undefined}>
                <span className="v-code__no" aria-hidden="true">{n}</span>
                {marks && <span className="v-code__mark" aria-hidden="true">{marks.added.has(n) ? "+" : removed ? "−" : ""}</span>}
                {marks?.added.has(n) && <span className="v-sr">{S.files.changes.added}: </span>}
                {removed > 0 && <span className="v-sr">{S.files.changes.removed(removed)}: </span>}
                <span className="v-code__text">
                  {lines[i].map((r, j) => (r.kinds.length ? <span key={j} className={r.kinds.map((k) => `v-tok-${k.split(/[ .]/)[0]}`).join(" ")}>{r.text}</span> : r.text))}
                </span>
              </div>
            );
          }}
        />
      )}
    </div>
  );
}

function Note({ children }: { children: React.ReactNode }) {
  return <div className="v-files__empty"><p>{children}</p></div>;
}

function ImageView({ mime, base64, path }: { mime: string; base64: string; path: string }) {
  const [failed, setFailed] = useState(false);
  if (failed) return <Note>{S.files.imageFailed}</Note>;
  return <div className="v-files__image"><Bitmap base64={base64} mime={mime} alt={path.slice(path.lastIndexOf("/") + 1)} onFail={() => setFailed(true)} /></div>;
}

function SummaryView({ path, text }: { path: string; text: string }) {
  const s = summarize(path, text);
  if (!s) return <><p className="v-files__note">{S.files.manifest.unreadable}</p><CodeView text={text} path={path} label={path} /></>;
  return (
    <div className="v-files__summary">
      <dl className="v-files__fields">
        {s.fields.map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}
      </dl>
      {s.groups.map((g) => (
        <section key={g.title} aria-label={g.title}>
          <h3 className="v-files__h">{g.title} <span className="v-files__count">{g.items.length}</span></h3>
          {g.items.length ? (
            <dl className="v-files__deps">{g.items.map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}</dl>
          ) : <p className="v-files__note">{S.files.manifest.none}</p>}
        </section>
      ))}
    </div>
  );
}

/** Why the earlier content is hidden, in words; nothing when it is not hidden. An unknown code still says it is hidden. */
export function noticeText(notice: string | null): string {
  if (!notice) return "";
  // Own keys only: a code such as "constructor" must not reach the prototype.
  return Object.prototype.hasOwnProperty.call(S.files.changes.notice, notice) ? S.files.changes.notice[notice] : S.files.changes.noticeOther;
}

function ChangesView({ projectId, worktree, path, change, refresh = 0 }: { projectId: string; worktree: string | null; path: string; change?: Change; refresh?: number }) {
  const [d, setD] = useState<FileDiff | null>(null);
  const [err, setErr] = useState<unknown>(null);
  const [n, setN] = useState(0);
  const [side, setSide] = useState<"now" | "base">("now");
  // Another file starts afresh; a refresh of the same one keeps what is shown (and the side) until the new diff lands.
  const shownFor = useRef("");
  useEffect(() => {
    let live = true;
    const at = `${projectId}\u0000${worktree ?? ""}\u0000${path}`;
    if (shownFor.current !== at) { setD(null); setSide("now"); }
    shownFor.current = at;
    setErr(null);
    filesApi.diff(projectId, worktree, path).then((x) => live && setD(x), (e) => live && setErr(e));
    return () => { live = false; };
  }, [projectId, worktree, path, n, refresh]);
  const marks = useMemo<Marks | undefined>(() => (d?.kind === "text" ? { added: new Set(d.added), removed: new Map(d.removed) } : undefined), [d]);
  if (err) return <Problem title={S.files.readFailed} detail={readProblem(err)} retry={() => setN((x) => x + 1)} />;
  if (!d) return <LoadingRows rows={4} label={S.files.loading} />;
  if (d.kind === "binary") return <Note>{S.files.changes.binary}</Note>;
  if (d.kind === "too_large") return <Note>{S.files.changes.tooLarge(formatSize(d.cap))}</Note>;
  const why = noticeText(d.notice);
  if (d.kind === "deleted") {
    if (d.base_text === null) return <>{why && <p className="v-files__notice" role="note">{why}</p>}<Note>{S.files.changes.deleted}</Note></>;
    return (
      <>
        <p className="v-files__notice" role="note">{S.files.changes.deleted} {S.files.changes.deletedWas}</p>
        <CodeView text={d.base_text} path={path} label={S.files.changes.baseLabel(path)} />
      </>
    );
  }
  const none = !d.added.length && !d.removed.length;
  const base = d.base_text;
  const showBase = side === "base" && base !== null;
  return (
    <>
      <div className="v-files__bar">
        <p className="v-files__notice" role="note">
          {d.untracked || change?.status === "A" ? S.files.changes.newFile : none ? S.files.changes.none : S.files.changes.summary(d.added.length, d.removed.reduce((s, [, c]) => s + c, 0))}
          {why && <>{" "}{why}</>}
        </p>
        {base !== null && (
          <SegmentedControl label={S.files.changes.side} value={side} options={(["now", "base"] as const).map((v) => ({ value: v, label: S.files.changes.sides[v] }))} onChange={setSide} />
        )}
      </div>
      {showBase ? (
        <CodeView key="base" text={base} path={path} label={S.files.changes.baseLabel(path)} />
      ) : (
        <CodeView key="now" text={d.text} path={path} marks={marks} label={path} />
      )}
    </>
  );
}

/** The confirm-before-browser dialog for a web link in Markdown (the core refuses any scheme but http(s) as well). */
function LinkConfirm({ link, onDone }: { link: { url: string; text: string } | null; onDone: () => void }) {
  const [failed, setFailed] = useState(false);
  const url = link?.url ?? null;
  useEffect(() => setFailed(false), [url]);
  // Before the browser: text that names another site than the address, and an address on this computer or network.
  const mismatch = !!link && textMismatch(link.text, link.url);
  const local = !!url && isLocalAddress(url);
  return (
    <AlertDialog
      open={!!url}
      title={S.files.md.linkTitle}
      confirmLabel={S.files.md.linkOpen}
      onCancel={onDone}
      onConfirm={() => {
        if (!url) return;
        filesApi.openLink(url).then(onDone, () => setFailed(true));
      }}
    >
      <p>{S.files.md.linkBody}</p>
      <p className="v-files__url">{url}</p>
      {mismatch && link && <p role="alert" className="v-files__error">{S.files.md.linkMismatch(link.text)}</p>}
      {local && <p role="alert" className="v-files__error">{S.files.md.linkLocal}</p>}
      {failed && <p role="alert" className="v-files__error">{S.files.md.linkFailed}</p>}
    </AlertDialog>
  );
}

export function FileViewer({ projectId, worktree, path, change, line, seq, onOpenFile, refresh = 0, source = false }: {
  projectId: string;
  worktree: string | null;
  path: string;
  /** Set when the file is in the tree's changed files: a Changes mode is offered. */
  change?: Change;
  line?: number;
  seq?: number;
  onOpenFile: (path: string) => void;
  /** Bumped by the panel's refresh: the file (and its changes) are read again, keeping what is shown meanwhile. */
  refresh?: number;
  /** Open in Source view: set after this file's view crashed, so showing it again cannot take the same path. */
  source?: boolean;
}) {
  const [file, setFile] = useState<FileRead | null>(null);
  const [err, setErr] = useState<unknown>(null);
  const [n, setN] = useState(0);
  const [mode, setMode] = useState<Mode | null>(source ? "source" : null);
  const [link, setLink] = useState<{ url: string; text: string } | null>(null);
  // A file deleted since the base cannot be read; its changes still can. Only "deleted or not" decides whether to read:
  // the changed list arriving (or a file turning from unchanged to modified) must not read it again and flash.
  const deleted = change?.status === "D";
  // A refresh keeps the file on screen until the new read lands (no flash); anything else starts afresh.
  const readFor = useRef("");
  useEffect(() => {
    let live = true;
    const at = `${projectId}\u0000${worktree ?? ""}\u0000${path}\u0000${deleted}`;
    if (readFor.current !== at) setFile(null);
    readFor.current = at;
    setErr(null);
    if (deleted) return;
    filesApi.read(projectId, worktree, path).then((f) => live && setFile(f), (e) => live && setErr(e));
    return () => { live = false; };
  }, [projectId, worktree, path, n, deleted, refresh]);
  // A request for a line shows the file itself, not its rendering.
  useEffect(() => { if (line) setMode("source"); }, [line, seq]);

  const label = path;
  if (change?.status === "D") return <div className="v-files__view"><ChangesView projectId={projectId} worktree={worktree} path={path} change={change} refresh={refresh} /></div>;
  // A refusal is the answer, not a failure: asking again would only be refused again.
  if (err && isIpcError(err) && S.files.refused[err.error]) return <div className="v-files__view"><Note>{S.files.refused[err.error]}</Note></div>;
  if (err) return <div className="v-files__view"><Problem title={S.files.readFailed} detail={readProblem(err)} retry={() => setN((x) => x + 1)} /></div>;
  if (!file) return <div className="v-files__view"><LoadingRows rows={6} label={S.files.loading} /></div>;
  if (file.kind === "binary") return <div className="v-files__view"><Note>{S.files.binary(formatSize(file.size))}</Note></div>;
  if (file.kind === "too_large") return <div className="v-files__view"><Note>{S.files.tooLarge(formatSize(file.size), formatSize(file.cap))}</Note></div>;
  if (file.kind === "image" && file.mime !== "image/svg+xml") return <div className="v-files__view"><ImageView mime={file.mime} base64={file.base64} path={path} /></div>;

  const svg = file.kind === "image";
  const text = file.kind === "text" ? file.text : new TextDecoder().decode(fromBase64(file.base64));
  const modes = svg ? (["source", ...(change ? ["changes" as const] : [])] as Mode[]) : modesFor(path, !!change);
  const m = mode && modes.includes(mode) ? mode : modes[0];
  const pretty = m === "formatted" ? prettyJson(text) : null;
  return (
    <div className="v-files__view">
      <div className="v-files__bar">
        <span className="v-files__meta">{S.files.lines(text.split("\n").length - (text.endsWith("\n") ? 1 : 0))} · {formatSize(file.size)}</span>
        {svg && <span className="v-files__meta">{S.files.svgAsText}</span>}
        {modes.length > 1 && <SegmentedControl label={S.files.view} value={m} options={modes.map((v) => ({ value: v, label: S.files.modes[v] }))} onChange={setMode} />}
      </div>
      {m === "rendered" && tooNested(text) ? (
        // Nested past the cap: never lexed (marked's lexer recurses per level), the source is shown instead.
        <>
          <p className="v-files__notice" role="note">{S.files.md.tooNested}</p>
          <CodeView text={text} path={path} label={label} />
        </>
      ) : m === "rendered" ? (
        <ErrorBoundary
          resetKey={path}
          fallback={<><p className="v-files__notice" role="note">{S.files.md.renderFailed}</p><CodeView text={text} path={path} label={label} /></>}
        >
          <div className="v-files__md" role="region" aria-label={label} tabIndex={0}>
            <Suspense fallback={<LoadingRows rows={6} label={S.files.loading} />}>
              <Markdown text={text} ctx={{ projectId, worktree, path, onOpenFile, onWebLink: (url, text) => setLink({ url, text }) }} />
            </Suspense>
          </div>
        </ErrorBoundary>
      ) : m === "summary" ? (
        <SummaryView path={path} text={text} />
      ) : m === "changes" ? (
        <ChangesView projectId={projectId} worktree={worktree} path={path} change={change} refresh={refresh} />
      ) : (
        <CodeView text={pretty ?? text} path={path} line={m === "source" ? line : undefined} seq={seq} label={label} />
      )}
      <LinkConfirm link={link} onDone={() => setLink(null)} />
    </div>
  );
}
