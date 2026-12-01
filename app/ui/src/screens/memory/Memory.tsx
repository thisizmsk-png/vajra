// J7 Project memory, the Memory inbox (US-7.1, ADR-12). What runs propose to learn, from the knowledge ledger and Atman,
// read through the core (`memory_inbox`), which only runs the engine's read commands.
//
// - AC-7.1.1: one list, newest 200 first with the total, scoped to the open project: this project with global by
//   default, other projects' proposals in their own view and labelled by project (PR 320 review); the detail shows type, title, body, scope, applies and where it
//   came from (the run and session, and for a fix-round lesson the criterion and round, AC-7.4.1), with a link to that
//   run's evidence.
// - AC-7.1.2: every agent-written field is a React text node (no markdown, link, HTML or ANSI is ever interpreted) with
//   control, bidi and zero-width characters shown as visible escapes (`escapeControls`). The core caps the body at 2,000.
// - AC-7.1.3: always, global and broad paths are labelled "requested by the agent"; the narrowest choice is selected,
//   and a wider one needs the owner's explicit choice before its command appears.
// - AC-7.1.7: Approve, Reject and Forget open a sheet with the exact engine command to run in the owner's own terminal,
//   where the engine's human gate asks them. Only the owner's click here shows it; the app writes no approval and runs
//   nothing. No agent, MCP tool or message can reach this: the core has no approval command at all.
import { useCallback, useEffect, useMemo, useState } from "react";
import { Badge, Button, ListBox, ListRow, SegmentedControl, Sheet, Text } from "../../../components/ui/base";
import { Tabs } from "../../../components/ui/desktop";
import { S } from "../../../strings";
import { api, errorText } from "../../ipc";
import type { MemoryInbox, MemoryItem } from "../../ipc";
import { useSavedFolder } from "../../projects/current";
import { useRoute } from "../../router";
import { escapeControls } from "../history/History";
import { Empty, LoadingRows, Problem } from "../states";
import { ago } from "../when";
import { Rules } from "./Rules";
import "./memory.css";

const M = S.memory;
type Action = "approve" | "reject" | "forget";
type Load = { state: "busy" } | { state: "ok"; data: MemoryInbox } | { state: "error"; text: string };

/** Agent text as one plain string with every invisible character made visible. */
export const plain = (t: string) => escapeControls(t);

export function Memory() {
  const folder = useSavedFolder();
  const [tab, setTab] = useState<"inbox" | "rules">("inbox");
  if (!folder) {
    return <section className="v-screen v-memory" aria-label={M.title}><div className="v-board__state"><Empty at="pane" title={M.noFolder}>{M.noFolderHint}</Empty></div></section>;
  }
  return (
    <section className="v-screen v-memory" aria-label={M.title}>
      <Tabs label={M.sections} value={tab} onChange={setTab}
        tabs={[{ id: "inbox", label: M.inboxTab, panel: <InboxPanel root={folder.root} /> }, { id: "rules", label: M.rulesTab, panel: <Rules root={folder.root} /> }]} />
    </section>
  );
}

/** Read again when the owner comes back to the window (from running a command in their terminal). */
export function useOnReturn(again: () => void) {
  useEffect(() => {
    const back = () => {
      if (document.visibilityState !== "hidden") again();
    };
    window.addEventListener("focus", back);
    return () => window.removeEventListener("focus", back);
  }, [again]);
}

/** A command for the owner's terminal with a Copy button and a status line (AC-7.1.7, POS-3.1). */
export function CommandBox({ cmd }: { cmd: string }) {
  const [copy, setCopy] = useState("");
  const doCopy = () => {
    const w = navigator.clipboard?.writeText(cmd);
    if (!w) return setCopy(M.copyFailed);
    w.then(() => setCopy(M.copied), () => setCopy(M.copyFailed));
  };
  return (
    <>
      <div className="v-memory__codewrap">
        <pre className="v-memory__code" tabIndex={0} aria-label={M.command}>{plain(cmd)}</pre>
        <Button size="sm" onClick={doCopy}>{M.copy}</Button>
      </div>
      <div role="status" className="v-memory__live">{copy}</div>
    </>
  );
}

function InboxPanel({ root }: { root: string }) {
  const [load, setLoad] = useState<Load>({ state: "busy" });
  const [picked, setPicked] = useState<string | null>(null);
  const [sheet, setSheet] = useState<{ item: MemoryItem; action: Action } | null>(null);

  const reload = useCallback(() => {
    setLoad({ state: "busy" });
    api.memoryInbox(root).then((data) => setLoad({ state: "ok", data }), (e) => setLoad({ state: "error", text: errorText(e) }));
  }, [root]);
  useEffect(reload, [reload]);
  // The owner runs the command in their terminal, then comes back: reading again on return shows the result. A quiet
  // reload (no skeleton) so the list doesn't flash; an open sheet stays as it is.
  useOnReturn(useCallback(() => { api.memoryInbox(root).then((data) => setLoad({ state: "ok", data }), () => undefined); }, [root]));

  // Scoped to the open project: this project with global by default; other projects' proposals are their own view.
  const [view, setView] = useState<"ours" | "others">("ours");
  const all = load.state === "ok" ? load.data.items : [];
  const others = load.state === "ok" ? load.data.counts.others : 0;
  const shown = others === 0 ? "ours" : view;
  const items = useMemo(() => all.filter((i) => (i.scope === "other") === (shown === "others")), [all, shown]);
  const total = load.state === "ok" ? load.data.counts[shown] : 0;
  // kb ids are unique only within a store (PR 320 review), so the store is part of the key.
  const keyOf = (i: MemoryItem) => `${i.source}:${i.store}:${i.id}`;
  const current = useMemo(() => items.find((i) => keyOf(i) === picked) ?? items[0] ?? null, [items, picked]);

  return (
    <div className="v-memory__panel">
      <div className="v-memory__top">
        <Text variant="body-sm" muted className="v-memory__intro">{M.intro}</Text>
        <Button size="sm" variant="ghost" onClick={reload}>{M.refresh}</Button>
      </div>
      {load.state === "busy" && <LoadingRows rows={4} label={S.states.loading} />}
      {load.state === "error" && <div className="v-board__state"><Problem title={M.failed} detail={load.text} retry={reload} /></div>}
      {load.state === "ok" && load.data.problems.map((p) => <p key={p} role="note" className="v-memory__warn">{M.partial[p]}</p>)}
      {load.state === "ok" && others > 0 && (
        <div className="v-memory__view">
          <SegmentedControl label={M.view} value={shown} onChange={setView}
            options={[{ value: "ours", label: M.viewOurs }, { value: "others", label: M.viewOthers(others) }]} />
        </div>
      )}
      {load.state === "ok" && all.length === 0 && load.data.problems.length === 0 && (
        <div className="v-board__state"><Empty at="pane" title={M.empty}>{M.emptyHint}</Empty></div>
      )}
      {load.state === "ok" && all.length > 0 && items.length === 0 && (
        <div className="v-board__state"><Empty at="pane" title={M.emptyOurs}>{M.emptyOursHint}</Empty></div>
      )}
      {load.state === "ok" && items.length > 0 && (
        <div className="v-memory__split">
          <section aria-labelledby="v-memory-list" className="v-panel v-memory__list">
            <div className="v-panel__bar">
              <h2 id="v-memory-list" className="v-panel__title">{shown === "ours" ? M.viewOurs : M.viewOthers(others)}</h2>
              <span className="v-panel__meta">{M.count(items.length, total)}</span>
            </div>
            <ListBox label={M.list}>
              {items.map((i) => (
                <ListRow key={keyOf(i)} selected={current !== null && keyOf(i) === keyOf(current)} onSelect={() => setPicked(keyOf(i))}
                  meta={i.since ? <span title={i.since}>{ago(i.since)}</span> : null}>
                  <span className="v-memory__row">
                    <Badge>{M.types[i.type]}</Badge>
                    <span className="v-memory__rowt">{plain(i.title)}</span>
                    {i.scope === "other" && <span className="v-memory__meta">{plain(M.store("other", i.store_name))}</span>}
                  </span>
                </ListRow>
              ))}
            </ListBox>
          </section>
          {current ? <Detail item={current} onAct={(action) => setSheet({ item: current, action })} /> : <Text variant="body-sm" muted>{M.pick}</Text>}
        </div>
      )}
      {sheet && <ActSheet item={sheet.item} action={sheet.action} onClose={() => setSheet(null)} onDone={() => { setSheet(null); reload(); }} />}
    </div>
  );
}

function Detail({ item, onAct }: { item: MemoryItem; onAct: (a: Action) => void }) {
  const [, go] = useRoute();
  const t = item.trigger;
  const wide = new Set(item.requested_wide);
  return (
    <section aria-labelledby="v-memory-detail" className="v-panel v-memory__detail">
      <div className="v-panel__bar">
        <Badge>{M.types[item.type]}</Badge>
        <h2 id="v-memory-detail" className="v-panel__title v-memory__title">{plain(item.title)}</h2>
        <span className="v-panel__end v-panel__meta">{M.from[item.source]} · {item.id}</span>
      </div>
      <div className="v-panel__body v-memory__body">
        <p className="v-memory__note">{M.untrusted}</p>
        {item.scope === "other" && <p role="note" className="v-memory__warn v-memory__other">{M.otherProject}</p>}
        {item.same_id_elsewhere && !item.commands.approve && <p role="note" className="v-memory__warn">{M.sameIdElsewhere}</p>}
        {item.body && (
          <div>
            <h3 className="v-memory__h">{M.body}</h3>
            <p className="v-memory__text">{plain(item.body)}</p>
          </div>
        )}
        <div>
          <h3 className="v-memory__h">{M.scope}</h3>
          <dl className="v-memory__dl">
            <dt>{M.where}</dt>
            <dd>{plain(M.store(item.scope, item.store_name))}{wide.has("global") && <> <Badge status="warning">{M.requested}</Badge></>}</dd>
            <dt>{M.paths}</dt>
            <dd>
              {item.paths.length === 0 ? M.noPaths : <ul className="v-memory__paths">{item.paths.map((p) => <li key={p}><code>{plain(p)}</code></li>)}</ul>}
              {wide.has("broad_paths") && <Badge status="warning">{M.requested}</Badge>}
            </dd>
            <dt>{M.chooseApplies}</dt>
            <dd>{M.applies[item.requested_applies]}{wide.has("always") && <> <Badge status="warning">{M.requested}</Badge></>}</dd>
          </dl>
        </div>
        <div>
          <h3 className="v-memory__h">{M.trigger}</h3>
          {t.fix_round && <p className="v-memory__text">{plain(M.fixRound(t.fix_round.round, t.fix_round.criterion, t.fix_round.criterion_id))}</p>}
          {t.session && <p className="v-memory__meta">{M.session(t.session)}</p>}
          {!t.session && !t.fix_round && <p className="v-memory__meta">{M.noTrigger}</p>}
          {t.campaign && <Button size="sm" variant="ghost" onClick={() => go("review", { slug: t.campaign! })}>{M.openRun}</Button>}
        </div>
        {item.evidence && (
          <div>
            <h3 className="v-memory__h">{M.evidence}</h3>
            <pre className="v-memory__code" tabIndex={0}>{plain(item.evidence)}</pre>
          </div>
        )}
        {item.warning && <p role="note" className="v-memory__warn">{plain(item.warning)}</p>}
      </div>
      <div className="v-memory__acts">
        {item.commands.approve && <Button size="sm" onClick={() => onAct("approve")}>{M.approve}</Button>}
        {item.commands.reject && <Button size="sm" variant="ghost" onClick={() => onAct("reject")}>{M.reject}</Button>}
        {item.commands.forget && <Button size="sm" variant="ghost" onClick={() => onAct("forget")}>{M.forget}</Button>}
      </div>
    </section>
  );
}

/** The command for the owner's terminal (AC-7.1.7), after the scope choice for an approval (AC-7.1.3). */
export function commandFor(item: MemoryItem, action: Action, always: boolean): string | null {
  if (action === "approve") return always ? item.commands.approve_always : item.commands.approve;
  return item.commands[action];
}

function ActSheet({ item, action, onClose, onDone }: { item: MemoryItem; action: Action; onClose: () => void; onDone: () => void }) {
  // AC-7.1.3: the narrowest is selected; widening is the owner's explicit choice, never preselected.
  const [applies, setApplies] = useState<"on_topic" | "always">("on_topic");
  const [accepted, setAccepted] = useState(false);
  const approving = action === "approve";
  // Global scope and broad paths can't be narrowed from the terminal: the owner must say yes to them, or reject.
  const widen = approving ? item.requested_wide.filter((w): w is "global" | "broad_paths" => w === "global" || w === "broad_paths") : [];
  const mayAlways = approving && item.commands.approve_always !== null && item.requested_wide.includes("always");
  const blocked = widen.length > 0 && !accepted;
  const cmd = blocked ? null : commandFor(item, action, applies === "always");
  const broad = item.paths.filter((p) => p.includes("**")).join(", ");
  return (
    <Sheet open onClose={onClose} title={M.sheetTitle[action]}>
      <div className="v-memory__sheet">
        <p className="v-memory__text"><Badge>{M.types[item.type]}</Badge> {plain(item.title)} <span className="v-memory__meta">{item.id}</span></p>
        {mayAlways && (
          <div>
            <SegmentedControl label={M.chooseApplies} value={applies} onChange={setApplies}
              options={[{ value: "on_topic", label: M.narrowest }, { value: "always", label: `${M.applies.always} (${M.requested})` }]} />
          </div>
        )}
        {widen.length > 0 && (
          <div className="v-memory__widen">
            {widen.map((w) => <p key={w} className="v-memory__meta">{M.widenWhy[w]} <Badge status="warning">{M.requested}</Badge></p>)}
            <label className="v-memory__check">
              <input type="checkbox" checked={accepted} onChange={(e) => setAccepted(e.target.checked)} />
              {widen.includes("global") ? M.widenGlobal : M.widenPaths(plain(broad))}
            </label>
            <p className="v-memory__meta">{M.cannotNarrow}</p>
          </div>
        )}
        {action === "forget" && <p className="v-memory__meta">{M.forgetNote}</p>}
        <p>{M.how}</p>
        <p className="v-memory__meta">{M.checkFirst}</p>
        {cmd ? <CommandBox key={cmd} cmd={cmd} /> : <p className="v-memory__meta">{M.widenFirst}</p>}
        <div className="v-memory__acts">
          <Button size="sm" variant="ghost" onClick={onDone}>{M.done}</Button>
          <Button size="sm" variant="ghost" onClick={onClose} data-autofocus>{M.close}</Button>
        </div>
      </div>
    </Sheet>
  );
}
