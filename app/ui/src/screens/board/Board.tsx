// The project's board (FG-06): one campaign's tasks in Backlog, Running, Review and Done, with a needs-you badge.
// Read-only (ADR-15 D7): a card moves when its work and its checks move it, never by hand. Opening a card goes to its
// worker in the crew (a task) or to the campaign's Review (a plan or a question).
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { Badge, Button, StatusDot } from "../../../components/ui/base";
import { S } from "../../../strings";
import { api, errorText, newActionId } from "../../ipc";
import { onChangedPaced } from "../../projects/poll";
import type { RunOverview } from "../../ipc";
import { UNSORTED_ID, boardCards } from "../../projects/adapter";
import type { BoardCard, Lane } from "../../projects/contract";
import { useCurrentProject } from "../../projects/current";
import { useProjectState } from "../../projects/state";
import { useProjects } from "../../projects/store";
import { useCommands } from "../../palette";
import { useRoute } from "../../router";
import { Empty, LoadingRows, Problem, clock, problemDetail } from "../states";
import { ProviderLine } from "../ProviderLine";
import { workerLine } from "../../workerProvider";

const LANES: Lane[] = ["backlog", "running", "review", "done"];
const EVENT_MIN_GAP_MS = 500;

/**
 * P-04: a reply to a task's question, where the card shows it. Closed until Reply is pressed; the text goes to the task's
 * worker through the core's receipt (`act_answer_question`), never a shell. Escape closes it.
 */
function CardReply({ id, title, projectId, onSent }: { id: string; title: string; projectId: string | null; onSent: () => void }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const field = `reply-${id}`;
  const send = () => {
    const t = text.trim();
    if (busy || !t) return;
    setBusy(true);
    setNote("");
    const envelope = { action_id: newActionId(), project_id: projectId ?? UNSORTED_ID, expect_generation: null };
    void api.actAnswerQuestion(envelope, id, t).then(
      (r) => {
        const ok = r.receipt?.state === "done" || r.receipt?.state === "accepted";
        setNote(ok ? S.inbox.replySent : S.inbox.replyNotSent(r.receipt?.detail ?? r.receipt?.reason ?? r.receipt?.state ?? ""));
        if (ok) { setText(""); setOpen(false); onSent(); }
      },
      (e) => setNote(S.inbox.replyNotSent(errorText(e))),
    ).finally(() => setBusy(false));
  };
  return (
    <div className="v-card__reply">
      {!open
        ? <Button size="sm" variant="ghost" aria-label={S.inbox.replyLabel(title)} onClick={() => setOpen(true)}>{S.board.reply}</Button>
        : (
          <form onSubmit={(e) => { e.preventDefault(); send(); }} onKeyDown={(e) => { if (e.key === "Escape") { e.stopPropagation(); setOpen(false); } }}>
            <label className="v-sr" htmlFor={field}>{S.inbox.replyLabel(title)}</label>
            {/* Opened by the human's Reply click, so the field takes the keyboard at once. */}
            {/* eslint-disable-next-line jsx-a11y/no-autofocus */}
            <textarea id={field} className="v-input" rows={2} maxLength={4000} autoFocus value={text} onChange={(e) => setText(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) { e.preventDefault(); send(); } }} />
            <span className="v-card__replyacts">
              <Button type="submit" size="sm" busy={busy} disabled={!text.trim()}>{S.inbox.replySend}</Button>
              <Button size="sm" variant="ghost" onClick={() => setOpen(false)}>{S.cancel}</Button>
            </span>
          </form>
        )}
      {note && <p role="status" className="v-card__replynote">{note}</p>}
    </div>
  );
}

export function Board() {
  const { focus: current, project, campaigns } = useCurrentProject();
  const { rev, failed: noRevision } = useProjectState(project?.id ?? null);
  const P = useProjects();
  // ADR-15 D5a: a project runs many runs at once, each its own campaign. The board shows one run's cards and says
  // which; the picker switches to any other run of the project. A pick that is no longer this project's falls back.
  const [pick, setPick] = useState<string | null>(null);
  useEffect(() => { setPick(null); }, [project?.id]);
  const focus = pick && campaigns.some((c) => c.slug === pick) ? pick : current;
  const live = new Set(P.liveCampaigns ?? []);
  const runLabel = (slug: string) => S.board.runOption(P.runIds[slug] ?? slug, live.has(slug));
  const [, go] = useRoute();
  // Each source keeps its own state: fresh, or failed with the last answer kept and when it came. A failed read is
  // never an empty list (V06).
  type Evidence = { rows: Parameters<typeof boardCards>[1]; at: Date | null; failed: boolean };
  const [ev, setEv] = useState<Evidence | null>(null);
  const [keptInbox, setKeptInbox] = useState<{ items: typeof P.inbox; at: Date } | null>(null);
  const [run, setRun] = useState<RunOverview | null>(null);
  const [err, setErr] = useState("");
  const [onlyYou, setOnlyYou] = useState(false);
  // Every load takes a number; only the newest may set state. A slug check is not enough: two loads of the same
  // campaign overlap when events arrive while one is out, and the older answer must not land last.
  const seq = useRef(0);
  const seenRev = useRef<number | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const refs = useRef(new Map<string, HTMLButtonElement>());
  // Narrow content (under 880 px, by CSS) shows one lane at a time; `lane` is that lane. At full width every lane shows.
  const [lane, setLane] = useState<Lane>("backlog");
  // A card in a lane the narrow layout hides cannot take focus until the lane shows: focus it after the render.
  const pendingFocus = useRef<string | null>(null);
  useEffect(() => {
    const k = pendingFocus.current;
    if (k === null) return;
    pendingFocus.current = null;
    const el = refs.current.get(k);
    if (el && document.activeElement !== el) el.focus();
  });

  const load = useCallback(() => {
    if (!focus) return;
    const mine = ++seq.current;
    const slug = focus;
    void Promise.allSettled([api.runOverview(slug), api.evidenceList(slug)]).then(([o, e]) => {
      if (mine !== seq.current) return;
      if (o.status === "rejected") { setErr(problemDetail(o.reason)); return; }
      setRun(o.value);
      if (e.status === "fulfilled" && Array.isArray(e.value?.rows)) setEv({ rows: e.value.rows, at: new Date(), failed: false });
      else setEv((prev) => ({ rows: prev?.rows ?? [], at: prev?.at ?? null, failed: true }));
      setErr("");
    });
  }, [focus]);
  // The inbox is the store's copy: the store reads it on every change, so a second scan here bought nothing. Until the
  // store's first read lands the board waits, so the needs-you cards never appear late. When the store's read failed
  // its list is empty because it is unknown, so the last good list stands in for it.
  useEffect(() => {
    if (P.state === "ok" && !P.inboxFailed) setKeptInbox({ items: P.inbox, at: new Date() });
  }, [P.state, P.inboxFailed, P.inbox]);
  const inbox = P.inboxFailed ? keptInbox?.items ?? [] : P.inbox;
  const cards = useMemo<BoardCard[] | null>(
    () => (run && ev && P.state !== "loading" ? boardCards(run, ev.rows, inbox) : null),
    [run, ev, P.state, inbox],
  );

  // A new campaign, or leaving the board, retires whatever is still out.
  useEffect(() => { setEv(null); setRun(null); setErr(""); return () => { seq.current++; }; }, [focus]);
  useEffect(load, [load]);
  // The project's revision is the one authority: heavy reads happen only when it moves (ADR-15 §4). Without a
  // revision (an older core) the raw change events drive the reload, as before.
  useEffect(() => { seenRev.current = null; }, [project?.id]);
  useEffect(() => {
    if (rev === null) return;
    if (seenRev.current === null) { seenRev.current = rev; return; }
    if (rev !== seenRev.current) { seenRev.current = rev; load(); }
  }, [rev, load]);
  // Paced; hidden: held back, one read on showing.
  useEffect(() => (focus && noRevision ? onChangedPaced(EVENT_MIN_GAP_MS, load) : undefined), [focus, load, noRevision]);

  const open = (c: BoardCard) => {
    if (!focus) return;
    if (c.kind === "task" && run) go("crew", { slug: focus, id: run.run_id, focus: `task:${c.local}` });
    else go("review", { slug: focus });
  };
  const shown = useMemo(() => (cards ?? []).filter((c) => !onlyYou || c.needsYou), [cards, onlyYou]);
  const waiting = (cards ?? []).filter((c) => c.needsYou).length;
  const columns = LANES.map((l) => shown.filter((c) => c.lane === l));
  // The one tab stop sits in the lane that shows (the others are hidden at narrow widths and cannot take focus): the
  // active card if it is there, else that lane's first card, else, with that lane empty, the first card on the board.
  const shownLane = columns[LANES.indexOf(lane)];
  const stop = shownLane.find((c) => c.key === active)?.key ?? shownLane[0]?.key ?? columns.flat().find((c) => c.key === active)?.key ?? columns.flat()[0]?.key;
  // D7: arrow keys move focus between cards, never the cards themselves.
  const onKey = (e: KeyboardEvent<HTMLElement>, c: BoardCard) => {
    const col = columns.findIndex((l) => l.some((x) => x.key === c.key));
    const at = columns[col].findIndex((x) => x.key === c.key);
    let next: BoardCard | undefined;
    if (e.key === "ArrowDown") next = columns[col][at + 1];
    else if (e.key === "ArrowUp") next = columns[col][at - 1];
    else if (e.key === "Home") next = columns[col][0];
    else if (e.key === "End") next = columns[col][columns[col].length - 1];
    else if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      const step = e.key === "ArrowRight" ? 1 : -1;
      for (let i = col + step; i >= 0 && i < columns.length && !next; i += step) next = columns[i][Math.min(at, columns[i].length - 1)];
    } else return;
    e.preventDefault();
    if (!next) return;
    setActive(next.key);
    setLane(next.lane);
    pendingFocus.current = next.key;
    refs.current.get(next.key)?.focus();
  };
  useCommands(focus ? [{ id: "needs-you", label: S.board.needsYouFilter, run: () => setOnlyYou((x) => !x) }] : []);

  // With no project list there is no project to have a campaign: "none yet" would be a guess, so say what failed.
  if (!focus && P.state === "error") {
    return (
      <div className="v-board__state">
        <Problem title={S.frame.loadFailed} detail={P.error} retry={P.reload} />
      </div>
    );
  }
  if (!focus) {
    return (
      <div className="v-board__state">
        {/* M7: straight to the launcher, never through the Director-General. */}
        <Empty title={S.board.noCampaign} action={<Button onClick={() => go("launch")}>{S.board.startRun}</Button>}>{S.board.noCampaignHint}</Empty>
      </div>
    );
  }
  return (
    <section className="v-screen v-board" aria-label={`${S.board.title}, ${project?.name ?? ""}`}>
      <div className="v-board__bar">
        {campaigns.length > 1 ? (
          <select className="v-input v-board__run" aria-label={S.board.runPick} value={focus} onChange={(e) => setPick(e.target.value)}>
            {campaigns.map((c) => <option key={c.slug} value={c.slug}>{runLabel(c.slug)}</option>)}
          </select>
        ) : (
          <span className="v-board__runname">{runLabel(focus)}</span>
        )}
        <span className="v-board__note">{S.board.readOnly}</span>
        {waiting > 0 && (
          <Button size="sm" variant="ghost" aria-pressed={onlyYou} onClick={() => setOnlyYou((x) => !x)} className={onlyYou ? "v-board__filter is-on" : "v-board__filter"}>
            {S.board.needsYouFilter}
          </Button>
        )}
      </div>
      <p role="status" className="v-sr">{waiting > 0 ? S.frame.needsYou(waiting) : ""}</p>
      {err && <div className="v-board__state"><Problem title={S.board.failed} detail={err} retry={load} /></div>}
      {!err && !cards && <div className="v-board__state"><LoadingRows rows={4} label={S.states.loading} /></div>}
      {!err && cards && (ev?.failed || P.inboxFailed) && (
        <div className="v-board__stale" role="status">
          {ev?.failed && (
            <p>
              <span>{S.board.evidenceFailed(ev.at ? clock(ev.at) : null)}</span>
              <Button size="sm" variant="ghost" onClick={load}>{S.states.retry}</Button>
            </p>
          )}
          {P.inboxFailed && (
            <p>
              <span>{S.board.inboxFailed(keptInbox ? clock(keptInbox.at) : null)}</span>
              <Button size="sm" variant="ghost" onClick={P.reload}>{S.states.retry}</Button>
            </p>
          )}
        </div>
      )}
      {!err && cards && (
        <div className="v-board__switch" role="group" aria-label={S.board.switchLane}>
          {LANES.map((l, li) => {
            const you = (cards ?? []).filter((c) => c.lane === l && c.needsYou).length;
            return (
              <button key={l} type="button" className="v-board__tab" aria-pressed={lane === l} onClick={() => { setLane(l); if (columns[li][0]) setActive(columns[li][0].key); }}>
                {S.board.lanes[l]}<span className="v-num">{columns[li].length}</span>
                {you > 0 && <span className="v-board__tabyou">{S.board.laneNeedsYou(you)}</span>}
              </button>
            );
          })}
        </div>
      )}
      {!err && cards && (
        <div className="v-board__lanes">
          {LANES.map((l, li) => {
            const list = columns[li];
            const name = S.board.lanes[l];
            return (
              <section key={l} className="v-lane" role="region" data-current={lane === l || undefined} aria-label={S.board.of(name, list.length)}>
                <h2 className="v-lane__h">{name}<span className="v-num">{list.length}</span></h2>
                {list.length === 0 ? <p className="v-lane__none">{S.board.empty}</p> : (
                  <ul className="v-lane__list">
                    {list.map((c) => (
                      <li key={c.key}>
                        <button
                          type="button"
                          ref={(el) => { if (el) refs.current.set(c.key, el); else refs.current.delete(c.key); }}
                          tabIndex={c.key === stop ? 0 : -1}
                          className={c.needsYou ? "v-card v-card--you" : "v-card"}
                          onClick={() => open(c)}
                          onFocus={() => setActive(c.key)}
                          onKeyDown={(e) => onKey(e, c)}
                        >
                          <span className="v-card__top">
                            <span className="v-card__t">{c.title}</span>
                            {c.needsYou && <Badge status="warning" className="v-card__you">{S.board.needsYou}</Badge>}
                          </span>
                          <span className="v-card__m">
                            {c.kind === "task" && <StatusDot status={c.status} />}
                            <span className="v-card__id">{[c.kind === "task" ? c.local : c.kind === "plan" ? S.board.plan : S.board.question, c.owner].filter(Boolean).join(" · ")}</span>
                            {c.criteria && <span className="v-num">{S.board.criteria(c.criteria.pass, c.criteria.total)}</span>}
                          </span>
                          {c.provider && <span className="v-card__prov" title={workerLine(c.provider)}><ProviderLine p={c.provider} compact /></span>}
                        </button>
                        {c.answerId && <CardReply id={c.answerId} title={c.title} projectId={project?.id ?? null} onSent={P.reload} />}
                      </li>
                    ))}
                  </ul>
                )}
              </section>
            );
          })}
        </div>
      )}
    </section>
  );
}
