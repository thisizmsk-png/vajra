import { useEffect, useRef, useState } from "react";
import { Button, Icon, Sheet, Text } from "../../components/ui/base";
import { api } from "../ipc";
import type { ImportItem, ImportResult, ImportScan } from "../ipc";
import { ago } from "../screens/when";
import { S } from "../../strings";
import "./importWorktrees.css";

const T = S.frame.importer;
/** Items per `import_confirm` call: the core's own limit (`MAX_CONFIRM` in the desktop import commands). */
export const CONFIRM_BATCH = 200;

/** One thing the person can import: a repository's main folder, a linked worktree, or a Claude Code session. */
type Row = { key: string; item: ImportItem; title: string; detail: string; meta: string[]; already: string | null; depth: 0 | 1 };

const when = (secs: number | null) => (secs ? ago(new Date(secs * 1000).toISOString()) : "");

/** Flatten a scan into rows, repository by repository: each worktree, then its sessions under it. */
export function rowsOf(scan: ImportScan): { repo: ImportScan["repos"][number]; rows: Row[] }[] {
  return scan.repos.map((repo) => ({
    repo,
    rows: repo.worktrees.flatMap((w): Row[] => {
      const branch = w.detached ? T.detached : w.branch ?? T.noBranch;
      const wt: Row = {
        key: `${w.main ? "repo" : "wt"}:${w.path}`,
        item: w.main ? { kind: "repo", path: w.path } : { kind: "worktree", path: w.path },
        title: w.main ? T.main : w.path.split("/").filter(Boolean).pop() ?? w.path,
        detail: w.path,
        meta: [branch, w.last_activity ? T.active(when(w.last_activity)) : ""].filter(Boolean),
        already: repo.project ? T.repoProject : null,
        depth: 0,
      };
      const sessions = w.sessions.map((s): Row => ({
        key: `s:${s.session_id}`,
        item: { kind: "session", session_id: s.session_id, cwd: s.cwd },
        title: T.session(s.session_id),
        detail: s.cwd,
        meta: [s.started ? T.started(ago(s.started)) : "", s.last_activity ? T.active(when(s.last_activity)) : ""].filter(Boolean),
        already: s.known ? T.known : null,
        depth: 1,
      }));
      return [wt, ...sessions];
    }),
  }));
}

const outcomeText = (r: ImportResult) => (r.outcome === "refused" ? T.refused(r.detail ?? "") : r.outcome === "existing" ? T.existing : T.done);

/**
 * Import existing worktrees (US-1.4). The core looks, read only; nothing is selected. The person imports one row with
 * its own button, or selects several and confirms them once on a review step that lists them. Only those reach the
 * core's `import_confirm`, which checks each again and writes only to the app's own data.
 */
export function ImportWorktrees({ open, onClose, onImported, onAddByPath }: {
  open: boolean; onClose: () => void; onImported: () => void; onAddByPath: () => void;
}) {
  const [scan, setScan] = useState<ImportScan | null>(null);
  const [failed, setFailed] = useState(false);
  const [looking, setLooking] = useState(false);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [reviewing, setReviewing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [results, setResults] = useState<Record<string, ImportResult>>({});
  const [note, setNote] = useState("");
  const [round, setRound] = useState(0);
  const imported = useRef(0);

  useEffect(() => {
    if (!open) return;
    let live = true;
    setLooking(true);
    setFailed(false);
    setPicked(new Set());
    setReviewing(false);
    setResults({});
    setNote("");
    api.importScan().then(
      (r) => {
        if (!live) return;
        setLooking(false);
        if (r && Array.isArray(r.repos)) setScan(r);
        else setFailed(true);
      },
      () => { if (live) { setLooking(false); setFailed(true); } },
    );
    return () => { live = false; };
  }, [open, round]);

  const groups = scan ? rowsOf(scan) : [];
  const all = groups.flatMap((g) => g.rows);
  const chosen = all.filter((r) => picked.has(r.key));
  const settled = (r: Row) => !!r.already || (results[r.key] && results[r.key].outcome !== "refused");

  const close = () => {
    if (busy) return;
    onClose();
    if (imported.current > 0) { imported.current = 0; onImported(); }
  };
  const toggle = (k: string) => setPicked((p) => { const n = new Set(p); if (n.has(k)) n.delete(k); else n.add(k); return n; });

  const run = async (rows: Row[]) => {
    setBusy(true);
    const got: Record<string, ImportResult> = {};
    // The core takes at most CONFIRM_BATCH items per call and refuses a larger one whole, so a reviewed selection is
    // sent in parts and their per-row answers are merged. A part that fails marks its own rows (and any not yet sent)
    // not imported; the rows earlier parts recorded keep their answers.
    for (let i = 0; i < rows.length; i += CONFIRM_BATCH) {
      const part = rows.slice(i, i + CONFIRM_BATCH);
      try {
        const r = await api.importConfirm(part.map((x) => x.item));
        part.forEach((x, j) => { got[x.key] = r?.results?.[j] ?? { outcome: "refused" }; });
      } catch {
        rows.slice(i).forEach((x) => { got[x.key] = { outcome: "refused" }; });
        break;
      }
    }
    setResults((old) => ({ ...old, ...got }));
    const ok = Object.values(got).filter((x) => x.outcome !== "refused").length;
    imported.current += ok;
    setNote(T.result(ok, rows.length - ok));
    setPicked((p) => new Set([...p].filter((k) => !got[k] || got[k].outcome === "refused")));
    setBusy(false);
    setReviewing(false);
  };

  const unknown = scan && (scan.layout.git === "unrecognised" || scan.layout.transcripts === "unrecognised");
  const addByPath = () => { close(); onAddByPath(); };

  return (
    <Sheet open={open} onClose={close} title={reviewing ? T.reviewTitle(chosen.length) : T.title} className="v-import">
      {reviewing ? (
        <>
          <Text variant="body-sm" muted>{T.reviewBody}</Text>
          <ul className="v-import__review" aria-label={T.reviewTitle(chosen.length)}>
            {chosen.map((r) => (
              <li key={r.key}><span className="v-import__title">{r.title}</span> <span className="v-import__path">{r.detail}</span></li>
            ))}
          </ul>
          <div className="v-dialog__actions">
            <Button variant="ghost" onClick={() => setReviewing(false)} disabled={busy} data-autofocus>{T.back}</Button>
            <Button variant="primary" onClick={() => void run(chosen)} busy={busy}>{T.confirm(chosen.length)}</Button>
          </div>
        </>
      ) : (
        <>
          <Text variant="body-sm" muted>{T.intro}</Text>
          {looking && <p role="status" className="v-import__state">{T.looking}</p>}
          {!looking && failed && (
            <div role="alert" className="v-import__state">
              <span>{T.failed}</span>
              <Button variant="ghost" size="sm" onClick={() => setRound((n) => n + 1)}>{T.again}</Button>
            </div>
          )}
          {!looking && unknown && (
            <div role="status" className="v-import__layout">
              <Icon name="alert" />
              <div>
                <strong>{T.layoutTitle}</strong>
                {scan!.layout.git === "unrecognised" && <p>{T.layoutGit}</p>}
                {scan!.layout.transcripts === "unrecognised" && <p>{T.layoutTranscripts}</p>}
              </div>
              <Button variant="secondary" size="sm" onClick={addByPath}>{T.addByPath}</Button>
            </div>
          )}
          {!looking && scan && groups.length === 0 && (
            <div className="v-import__state">
              <span>{T.none}</span>
              {!unknown && <Button variant="secondary" size="sm" onClick={addByPath}>{T.addByPath}</Button>}
            </div>
          )}
          {!looking && groups.length > 0 && (
            <div className="v-import__list">
              {groups.map(({ repo, rows }) => (
                <section key={repo.root} aria-label={repo.name} className="v-import__repo">
                  <h3 className="v-import__repo-name">
                    {repo.name}
                    <span className="v-import__path">{repo.root}</span>
                    {repo.project && <span className="v-import__tag">{T.repoProject}</span>}
                  </h3>
                  <ul>
                    {rows.map((r) => {
                      const res = results[r.key];
                      const done = settled(r);
                      const label = `${r.title}, ${r.detail}`;
                      return (
                        <li key={r.key} className={r.depth ? "v-import__row v-import__row--sub" : "v-import__row"}>
                          <input type="checkbox" aria-label={T.selectLabel(label)} checked={picked.has(r.key)} disabled={done || busy} onChange={() => toggle(r.key)} />
                          <span className="v-import__what">
                            <span className="v-import__title">{r.depth === 0 && <Icon name={r.item.kind === "repo" ? "folder" : "branch"} size={12} />}{r.title}</span>
                            <span className="v-import__path" title={r.detail}>{r.detail}</span>
                            <span className="v-import__meta">{r.meta.join(" · ")}</span>
                          </span>
                          <span className="v-import__end">
                            {res ? (
                              <span className={res.outcome === "refused" ? "v-import__bad" : "v-import__ok"}>
                                <Icon name={res.outcome === "refused" ? "alert" : "check"} size={12} />{outcomeText(res)}
                              </span>
                            ) : r.already ? <span className="v-import__tag"><Icon name="check" size={12} />{r.already}</span> : null}
                            {!done && (
                              <Button size="sm" variant="ghost" aria-label={T.importOneLabel(label)} busy={busy} onClick={() => void run([r])}>{T.importOne}</Button>
                            )}
                          </span>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              ))}
            </div>
          )}
          {scan?.truncated && <Text variant="body-sm" muted>{T.truncated}</Text>}
          <p role="status" className="v-import__note">{note}</p>
          <div className="v-dialog__actions">
            {chosen.length > 0 && <span className="v-import__count">{T.selected(chosen.length)}</span>}
            <Button variant="ghost" onClick={close} disabled={busy}>{Object.keys(results).length ? T.close : T.cancel}</Button>
            <Button variant="primary" onClick={() => setReviewing(true)} disabled={busy || chosen.length === 0}>{T.review(chosen.length)}</Button>
          </div>
        </>
      )}
    </Sheet>
  );
}
