// "Open file..." (⌘P): fuzzy find by path over the folder the Files tree shows. The same combobox and listbox as the
// command palette; Enter opens the file in the Files panel. Its own chunk, loaded the first time it is opened.
import { useEffect, useId, useMemo, useState } from "react";
import { Icon, Sheet } from "../../components/ui/base";
import { NO_MATCH, score } from "../../components/ui/desktop";
import { S } from "../../strings";
import { filesApi } from "./api";
import { openFileAt, setQuickOpen, useFiles } from "./open";
import "./files.css";

/** At most this many matches are listed; the count says how many there were. */
export const MAX_SHOWN = 50;

/** Matches for `q`, best first: a match in the file name beats one that needs the folders, then the shorter name and
 * the shorter path win (so `rateLimit.ts` comes before `rateLimit.test.ts`). */
export function rank(paths: readonly string[], q: string): string[] {
  const query = q.trim().replace(/\s+/g, "");
  if (!query) return paths.slice(0, MAX_SHOWN * 4);
  const out: Array<{ p: string; s: number }> = [];
  for (const p of paths) {
    const whole = score(query, p);
    if (whole === NO_MATCH) continue;
    const base = p.slice(p.lastIndexOf("/") + 1);
    const name = score(query, base);
    out.push({ p, s: (name === NO_MATCH ? whole : 1000 + name) - base.length / 10 - p.length / 1000 });
  }
  return out.sort((a, b) => b.s - a.s).map((x) => x.p);
}

/** `onOpened`: called after a file is opened, where the side panel cannot show it (the shell goes to the Files view). */
export function QuickOpen({ projectId, onOpened }: { projectId: string; onOpened?: () => void }) {
  const f = useFiles();
  const [paths, setPaths] = useState<string[] | null>(null);
  const [cut, setCut] = useState(false);
  const [failed, setFailed] = useState(false);
  const [q, setQ] = useState("");
  const [active, setActive] = useState(0);
  const base = useId();
  const worktree = f.worktree;
  useEffect(() => {
    if (!f.quickOpen) return;
    let live = true;
    setQ("");
    setActive(0);
    setFailed(false);
    // Files deleted since the base are not on disk, so the index lacks them; they come from the changed files, so a
    // deletion can be found and opened to its Changes view. A failed changed-files read only leaves them out.
    const deleted = filesApi.changed(projectId, worktree).then((c) => c.files.filter((f) => f.status === "D").map((f) => f.path), () => [] as string[]);
    Promise.all([filesApi.index(projectId, worktree), deleted]).then(
      ([r, gone]) => {
        if (!live) return;
        const all = new Set(r.paths);
        for (const p of gone) all.add(p);
        setPaths([...all].sort());
        setCut(r.truncated);
      },
      () => live && setFailed(true),
    );
    return () => { live = false; };
  }, [f.quickOpen, projectId, worktree]);
  const matches = useMemo(() => rank(paths ?? [], q), [paths, q]);
  const shown = matches.slice(0, MAX_SHOWN);
  useEffect(() => setActive(0), [q]);
  useEffect(() => { document.getElementById(`${base}-${active}`)?.scrollIntoView?.({ block: "nearest" }); }, [active, base]);
  const close = () => setQuickOpen(false);
  const pick = (p: string | undefined) => {
    if (!p) return;
    close();
    openFileAt(p, undefined, { worktree });
    onOpened?.();
  };
  const status = failed ? S.files.loadFailed : !paths ? S.files.loading : shown.length === 0 && q ? S.files.openFileNone(q) : S.files.openFileCount(shown.length, q ? matches.length : paths.length);
  return (
    <Sheet open={f.quickOpen} onClose={close} title={S.files.openFileTitle} className="v-palette v-quickopen">
      <div className="v-palette__field">
        <Icon name="search" />
        <input
          autoFocus
          role="combobox"
          aria-expanded="true"
          aria-autocomplete="list"
          aria-controls={`${base}-list`}
          aria-activedescendant={shown[active] !== undefined ? `${base}-${active}` : undefined}
          aria-label={S.files.openFileSearch}
          placeholder={S.files.openFileSearch}
          className="v-input"
          value={q}
          onChange={(e) => setQ(e.target.value)}
          onKeyDown={(e) => {
            // Never below 0: an arrow pressed before any results must not leave nothing highlighted once they arrive.
            if (e.key === "ArrowDown") { e.preventDefault(); setActive((a) => Math.max(0, Math.min(a + 1, shown.length - 1))); }
            else if (e.key === "ArrowUp") { e.preventDefault(); setActive((a) => Math.max(a - 1, 0)); }
            else if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); pick(shown[active]); }
          }}
        />
      </div>
      <div role="listbox" id={`${base}-list`} aria-label={S.files.openFileList}>
        {shown.map((p, i) => {
          const at = p.lastIndexOf("/");
          return (
            <div key={p} role="option" id={`${base}-${i}`} aria-selected={i === active} className="v-row" onMouseMove={() => setActive(i)} onClick={() => pick(p)}>
              <Icon name="file" size={12} />
              <span className="v-quickopen__name">{p.slice(at + 1)}</span>
              {at > 0 && <span className="v-row__meta">{p.slice(0, at)}</span>}
            </div>
          );
        })}
      </div>
      <p role="status" className="v-text v-text--body-sm">{status}{cut ? ` ${S.files.openFileCut}` : ""}</p>
    </Sheet>
  );
}
