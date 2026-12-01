// J7 Rules (US-7.2): the approved, active records runs use, read through the core (`memory_rules`, the engine's
// read-only `export` for this project and for the global store).
//
// - AC-7.2.1: grouped by scope, this project then global, and within each by path set; each row shows type, tier (you,
//   verified, approved proposal), applies and who approved it when. "Last applied" is post-MVP (E10).
// - AC-7.2.2: Retire and Supersede take the owner's click, then show the exact engine command for their own terminal,
//   where the engine's gate asks them (the same path as the inbox, AC-7.1.7). Supersede's newer record is picked from
//   the same ledger's active rules. Nothing is deleted; the app runs nothing.
// - AC-7.2.3: a rule whose paths match nothing is marked stale, from the read-only `show --json` flag. Flags are read
//   only for the visible rows of this project's own ledger (`show` judges paths against this repository), at most 50 at
//   a time, and kept until the next refresh. The app never calls `gc`.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Badge, Button, Sheet, Text } from "../../../components/ui/base";
import { S } from "../../../strings";
import { api, errorText } from "../../ipc";
import type { MemoryRule, MemoryRules } from "../../ipc";
import { Empty, LoadingRows, Problem } from "../states";
import { ago } from "../when";
import { CommandBox, plain, useOnReturn } from "./Memory";

const M = S.memory;
const R = S.memory.rules;
/** Rows shown before "Show more"; also the most stale flags asked for at once. */
export const PAGE = 50;

type Load = { state: "busy" } | { state: "ok"; data: MemoryRules } | { state: "error"; text: string };
type Act = { rule: MemoryRule; action: "retire" | "supersede" };
type Flag = boolean | "unknown";

/** Groups by scope (AC-7.2.1): this project's ledger first, then global; within each, rules sharing the same paths. */
export function groupRules(rules: MemoryRule[], here: string | null) {
  const scopes = [
    { key: "here", label: R.group.here, rules: rules.filter((r) => r.store !== "global" && r.store === here) },
    { key: "global", label: R.group.global, rules: rules.filter((r) => r.store === "global") },
  ];
  return scopes
    .filter((s) => s.rules.length > 0)
    .map((s) => {
      const byPath = new Map<string, MemoryRule[]>();
      for (const r of s.rules) {
        const k = r.paths.join(", ");
        byPath.set(k, [...(byPath.get(k) ?? []), r]);
      }
      return { ...s, paths: [...byPath.entries()].map(([paths, rs]) => ({ paths, rules: rs })) };
    });
}

export function Rules({ root }: { root: string }) {
  const [load, setLoad] = useState<Load>({ state: "busy" });
  const [shown, setShown] = useState(PAGE);
  const [act, setAct] = useState<Act | null>(null);
  // Stale flags, kept until the next refresh (AC-7.2.3). "unknown" is a check that could not run (bhishma L3 on PR 322):
  // never shown as fresh.
  const [stale, setStale] = useState<Record<string, Flag>>({});
  const asked = useRef(new Set<string>());
  // Which load an answer belongs to. An answer is kept while its load is current, so Show more (a new effect run) never
  // drops one still in flight (PR 322 review); a refresh starts a new load and drops the old answers.
  const gen = useRef(0);

  const apply = useCallback((data: MemoryRules) => {
    gen.current += 1;
    asked.current = new Set();
    setStale({});
    setLoad({ state: "ok", data });
  }, []);
  const reload = useCallback(() => {
    setLoad({ state: "busy" });
    setShown(PAGE);
    api.memoryRules(root).then(apply, (e) => setLoad({ state: "error", text: errorText(e) }));
  }, [root, apply]);
  useEffect(reload, [reload]);
  useOnReturn(useCallback(() => { api.memoryRules(root).then(apply, () => undefined); }, [root, apply]));

  const data = load.state === "ok" ? load.data : null;
  const visible = useMemo(() => (data ? data.rules.slice(0, shown) : []), [data, shown]);

  // Only rows the engine can mark (`is_stale`): a path-scoped rule (a ledger fact) in this project's own ledger, since
  // `show` judges paths against this repository and never marks a global record.
  useEffect(() => {
    if (!data?.store) return;
    const ids = visible.filter((r) => r.store === data.store && r.type === "rule" && r.paths.length > 0 && !asked.current.has(r.id)).map((r) => r.id).slice(0, PAGE);
    if (ids.length === 0) return;
    for (const id of ids) asked.current.add(id);
    const mine = gen.current;
    // The core leaves out an id whose `show` failed; a failed call fails them all. Either way: "unknown".
    const answer = (got: Record<string, boolean>) => {
      if (gen.current !== mine) return;
      setStale((s) => ({ ...s, ...Object.fromEntries(ids.map((id) => [id, id in got ? got[id] : "unknown"])) }));
    };
    api.memoryRulesStale(root, ids).then((r) => answer(r.stale), () => answer({}));
    // `stale` is a dependency so each answer runs this again: a refresh on return keeps every shown row, which can be
    // more than one batch, and the rest are then asked in batches of at most 50, one call at a time (PR 322 review).
  }, [visible, data, root, stale]);

  const groups = useMemo(() => groupRules(visible, data?.store ?? null), [visible, data]);

  return (
    <div className="v-memory__panel">
      <div className="v-memory__top">
        <Text variant="body-sm" muted className="v-memory__intro">{R.intro}</Text>
        <Button size="sm" variant="ghost" onClick={reload}>{M.refresh}</Button>
      </div>
      {load.state === "busy" && <LoadingRows rows={4} label={S.states.loading} />}
      {load.state === "error" && <div className="v-board__state"><Problem title={R.failed} detail={load.text} retry={reload} /></div>}
      {data && data.problems.map((p) => <p key={p} role="note" className="v-memory__warn">{R.partial[p]}</p>)}
      {data && data.rules.length === 0 && data.problems.length === 0 && <div className="v-board__state"><Empty at="pane" title={R.empty}>{R.emptyHint}</Empty></div>}
      {data && data.rules.length > 0 && (
        <div className="v-memory__rules">
          <p className="v-memory__meta">{R.count(Math.min(shown, data.rules.length), data.total)}</p>
          {groups.map((g) => (
            <section key={g.key} aria-labelledby={`v-rules-${g.key}`} className="v-panel">
              <div className="v-panel__bar"><h2 id={`v-rules-${g.key}`} className="v-panel__title">{g.label}</h2><span className="v-panel__meta">{g.rules.length}</span></div>
              {g.paths.map((p) => (
                <div key={p.paths} className="v-memory__pgroup">
                  <h3 className="v-memory__h">{p.paths ? R.byPath(plain(p.paths)) : R.anyPath}</h3>
                  <ul className="v-memory__rlist">
                    {p.rules.map((r) => <RuleRow key={`${r.store}:${r.id}`} rule={r} stale={stale[r.id]} onAct={(action) => setAct({ rule: r, action })} />)}
                  </ul>
                </div>
              ))}
            </section>
          ))}
          {data.rules.length > shown && <Button size="sm" variant="ghost" onClick={() => setShown((n) => n + PAGE)}>{R.more(Math.min(PAGE, data.rules.length - shown))}</Button>}
        </div>
      )}
      {act && data && <RuleSheet act={act} rules={data.rules} onClose={() => setAct(null)} onDone={() => { setAct(null); reload(); }} />}
    </div>
  );
}

function RuleRow({ rule, stale, onAct }: { rule: MemoryRule; stale: Flag | undefined; onAct: (a: "retire" | "supersede") => void }) {
  return (
    <li className="v-memory__rule">
      <div className="v-memory__rhead">
        <Badge>{M.types[rule.type]}</Badge>
        <span className="v-memory__rtitle">{plain(rule.title)}</span>
        {stale === true && <Badge status="warning"><span title={R.staleWhy}>{R.stale}</span></Badge>}
        {stale === "unknown" && <Badge><span title={R.uncheckedWhy}>{R.unchecked}</span></Badge>}
      </div>
      {rule.body && <p className="v-memory__text v-memory__rbody">{plain(rule.body)}</p>}
      <p className="v-memory__meta">
        <span aria-label={R.tierLabel}>{R.tier[rule.tier]}</span>
        {" · "}{M.applies[rule.applies]}
        {rule.approved_at && <>{" · "}<span title={rule.approved_at}>{R.approved(ago(rule.approved_at))}</span></>}
        {rule.edited_by_you && <>{" · "}{R.edited}</>}
        {" · "}{rule.id}
      </p>
      {stale === true && <p className="v-memory__meta">{R.staleWhy}</p>}
      {stale === "unknown" && <p className="v-memory__meta">{R.uncheckedWhy}</p>}
      <div className="v-memory__racts">
        <Button size="sm" variant="ghost" onClick={() => onAct("retire")} aria-label={`${R.retire} ${rule.id}`}>{R.retire}</Button>
        <Button size="sm" variant="ghost" onClick={() => onAct("supersede")} aria-label={`${R.supersede} ${rule.id}`}>{R.supersede}</Button>
      </div>
    </li>
  );
}

/** The newer records a rule may be superseded by: active, in the same ledger (the engine checks the same store). */
export function successors(rule: MemoryRule, rules: MemoryRule[]) {
  return rules.filter((r) => r.store === rule.store && r.id !== rule.id);
}

function RuleSheet({ act, rules, onClose, onDone }: { act: Act; rules: MemoryRule[]; onClose: () => void; onDone: () => void }) {
  const { rule, action } = act;
  const [newer, setNewer] = useState("");
  const options = successors(rule, rules);
  const cmd = action === "retire" ? rule.commands.retire : newer ? `${rule.commands.supersede} ${newer}` : null;
  return (
    <Sheet open onClose={onClose} title={action === "retire" ? R.retireTitle : R.supersedeTitle}>
      <div className="v-memory__sheet">
        <p className="v-memory__text"><Badge>{M.types[rule.type]}</Badge> {plain(rule.title)} <span className="v-memory__meta">{rule.id}</span></p>
        {action === "supersede" && (options.length === 0 ? <p className="v-memory__meta">{R.noNewer}</p> : (
          <label className="v-memory__field">
            <span>{R.newer}</span>
            <select className="v-input" value={newer} onChange={(e) => setNewer(e.target.value)}>
              <option value="">{R.pickNewer}</option>
              {options.map((o) => <option key={o.id} value={o.id}>{`${o.id} ${plain(o.title)}`}</option>)}
            </select>
          </label>
        ))}
        <p className="v-memory__meta">{R.keeps}</p>
        <p>{M.how}</p>
        {cmd ? <CommandBox key={cmd} cmd={cmd} /> : options.length > 0 && <p className="v-memory__meta">{R.pickNewer}</p>}
        <div className="v-memory__acts">
          <Button size="sm" variant="ghost" onClick={onDone}>{M.done}</Button>
          <Button size="sm" variant="ghost" onClick={onClose} data-autofocus>{M.close}</Button>
        </div>
      </div>
    </Sheet>
  );
}
