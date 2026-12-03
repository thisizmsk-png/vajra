// The project's Director-General (FG-02, ADR-15 §2): one conversation per project. You ask; it answers on its stream
// (`<tag>\t<text>` lines, see transcript.ts); it can propose runs, and only you start them (D4). It costs nothing at
// idle: one status read and one stream window when the view opens, then it follows `changed` for its own stream, and
// polls its status only while a turn is in flight.
//
// Every read and action goes through dgApi (FG-02c's project-keyed shapes, each action with its envelope). M6: the
// Director-General is the project's lead chat agent before any run exists, so a registered project is asked by its id,
// run or none. Only a folder the core has no project for yet needs a run of it; with neither, the view links to the
// launcher.
import { lazy, memo, Suspense, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ReactNode, UIEvent } from "react";
import { Badge, Button, Card, Icon, StatusDot, Text } from "../../../components/ui/base";
import { S } from "../../../strings";
import type { StatusKey } from "../../../strings";
import { errorText } from "../../ipc";
import type { InboxItem, Line, LeadStatus, Relay } from "../../ipc";
import { useCurrentProject } from "../../projects/current";
import { useProjects } from "../../projects/store";
import { StopRunButton } from "../crew/RunControls";
import { useCommands } from "../../palette";
import { toHash } from "../../router";
import { Empty, LoadingRows, Problem } from "../states";
import type { ProposalOverride } from "../../accountsContract";
import { Home } from "../home/Home";
import { actionId, dg, envelope, useDgReload } from "./dgApi";
import type { Outcome, Target } from "./dgApi";
import { toolCalls, turnRows } from "./transcript";
import { Composer } from "./Composer";
import { SteerScopeContext } from "./steerScope";
import "./dg.css";

// The per-worker provider editor loads only for a proposal that carries workers (it brings the accounts and pickers with it).
const ProposalWorkers = lazy(() => import("./ProposalWorkers"));
/** How far from the end still counts as "at the end": a line of text, so a pixel of rounding never unpins the view. */
const END_SLACK_PX = 24;

const WINDOW_ROWS = 400;
/** Rows asked for each time the reader pages to earlier turns. */
const PAGE_ROWS = 200;
/** The most rows read in one go to close a gap between the held rows and the newest window. */
const MAX_BRIDGE_ROWS = 20000;
const BUSY_POLL_MS = 2000;
/** How often the relay cards are read again while one is queued or held. */
export const RELAY_POLL_MS = 3000;
const EVENT_MIN_GAP_MS = 500;

const sentence = (s: string) => (s ? s.slice(0, 1).toUpperCase() + s.slice(1) : s);

/**
 * `embedded`: the same conversation shown as a run's Lead on the Workers screen. It has the run's name over it, its
 * workers as cards that open their chats, and no proposals or palette commands (the Director-General view has those).
 */
export type Embedded = { title: string; status?: ReactNode; agents: SubAgents; banner?: ReactNode; intro?: ReactNode; /** The run on screen, asked by its id when its folder is not a registered project. */ runId?: string };

export function DirectorGeneral({ embedded }: { embedded?: Embedded } = {}) {
  const ctx = useCurrentProject();
  const P = useProjects();
  const { project, dgRun } = ctx;
  const proposals = embedded ? [] : ctx.proposals ?? [];
  // Who the view talks to (M6): a registered project by its core id, whether or not it has a run; else a run of the folder.
  const coreProject = project?.registered ? project.id : null;
  const runOnly = coreProject ? null : embedded?.runId ?? dgRun ?? null;
  // One key for "the conversation this view is on": a switch of project or run resets the view.
  const dgKey = coreProject ? `p:${coreProject}` : runOnly ? `r:${runOnly}` : null;
  const [st, setSt] = useState<LeadStatus | null>(null);
  const [loadErr, setLoadErr] = useState("");
  const [stream, setStream] = useState<string | null>(null);
  const [generation, setGeneration] = useState<number | null>(null);
  // The newest WINDOW_ROWS rows (re-read as the conversation grows), and the older rows the reader paged in above them.
  // Every row keeps its stream seq, so a turn has the same id however many pages are held (V07).
  const [tail, setTail] = useState<Line[]>([]);
  const [older, setOlder] = useState<Line[]>([]);
  const tailRef = useRef<Line[]>([]);
  const olderRef = useRef<Line[]>([]);
  olderRef.current = older;
  /** The oldest seq the core still keeps for this stream; rows before the oldest held one exist while it is lower. */
  const [firstSeq, setFirstSeq] = useState(0);
  const [paging, setPaging] = useState<"" | "busy" | "failed">("");
  /** Output arrived while the reader was away from the bottom. */
  const [unseen, setUnseen] = useState(false);
  const newest = useRef(-1);
  const rows = useMemo(() => {
    const from = tail[0]?.seq ?? Infinity;
    return [...older.filter((r) => r.seq < from), ...tail];
  }, [older, tail]);
  const lines = useMemo(() => rows.map((r) => r.text), [rows]);
  const hasEarlier = rows.length > 0 && rows[0].seq > firstSeq;
  const [echo, setEcho] = useState<string | null>(null);
  const [askId, setAskId] = useState<string | null>(null);
  const [askErr, setAskErr] = useState("");
  const [sending, setSending] = useState(false);
  const field = useRef<HTMLTextAreaElement>(null);
  const pane = useRef<HTMLDivElement>(null);
  const frame = useRef(0);
  const watch = useRef<ResizeObserver | null>(null);
  const atEnd = useRef(true);
  const lastTop = useRef(0);

  // What the view is showing, so nothing that was asked earlier can bring an older state back:
  // - `active` is the stream the transcript belongs to;
  // - `epoch` changes on every switch (project or run, New conversation, an ask that moved streams), and an action's
  //   answer applies only if no switch happened while it was in flight;
  // - each window and status read is numbered, and applies only if no later one has, so overlapping poll, event and
  //   Cancel reads never go backwards.
  // `follow` is the one way to switch: it moves `active` at once and voids every read still in flight.
  const active = useRef<string | null>(null);
  const epoch = useRef(0);
  const reads = useRef({ asked: 0, applied: 0 });
  const statusReads = useRef({ asked: 0, applied: 0 });
  const follow = useCallback((s: string | null) => {
    active.current = s;
    epoch.current += 1;
    reads.current.applied = reads.current.asked;
    statusReads.current.applied = statusReads.current.asked;
    // Another conversation opens at its end, wherever the reader was in the last one.
    atEnd.current = true;
    lastTop.current = 0;
    setStream(s);
  }, []);

  const clearRows = useCallback(() => {
    tailRef.current = [];
    setTail([]); setOlder([]); setFirstSeq(0); setPaging(""); setUnseen(false);
    newest.current = -1;
  }, []);

  const readStream = useCallback(async (s: string) => {
    const n = ++reads.current.asked;
    try {
      const w = await dg.window(s, WINDOW_ROWS);
      const got = Array.isArray(w?.lines) ? w.lines : [];
      // The reader paged to earlier turns and the window moved on by more than it holds (the output came while the
      // window was hidden, say): fetch the rows between what is held and the new window, so no hole opens.
      const first0 = got[0]?.seq;
      const bridge: Line[] = [];
      if (first0 !== undefined && olderRef.current.length && tailRef.current.length) {
        let next = tailRef.current[tailRef.current.length - 1].seq + 1;
        while (next < first0 && bridge.length < MAX_BRIDGE_ROWS) {
          const part = await dg.windowFrom(s, next, first0 - next);
          if (s !== active.current) return;
          const rows = (Array.isArray(part?.lines) ? part.lines : []).filter((l) => l.seq >= next && l.seq < first0);
          if (!rows.length) break; // the core no longer keeps them
          bridge.push(...rows);
          next = rows[rows.length - 1].seq + 1;
        }
      }
      if (s !== active.current || n <= reads.current.applied) return;
      reads.current.applied = n;
      const top = got.length ? got[got.length - 1].seq : -1;
      // Output the reader has not seen: newer than anything held, while they are reading further up.
      if (newest.current >= 0 && top > newest.current && !atEnd.current) setUnseen(true);
      newest.current = Math.max(newest.current, top);
      setFirstSeq(Number.isSafeInteger(w?.first_seq) ? w.first_seq : 0);
      // The tail is the newest window, so it slides forward as the conversation grows. Once the reader has paged to
      // earlier turns, the rows that slid out of it join the held older rows: nothing between them is ever lost.
      const first = got[0]?.seq;
      if (first !== undefined) {
        const slid = [...tailRef.current, ...bridge].filter((r) => r.seq < first);
        if (slid.length) setOlder((o) => (o.length ? [...o, ...slid.filter((r) => r.seq > o[o.length - 1].seq)] : o));
      }
      tailRef.current = got;
      setTail(got);
    } catch {
      /* the status line already says whether it can be reached; an unreadable window leaves the last one */
    }
  }, []);

  // The conversation (project, or run of an unregistered folder) the view is on now. `still(key, at)` holds while the
  // view is on it and nothing has switched since `at` (an epoch).
  const onKey = useRef(dgKey);
  onKey.current = dgKey;
  const still = (key: string | null, at: number) => onKey.current === key && epoch.current === at;
  const readStatus = useCallback(async () => {
    if (!dgKey) return;
    const n = ++statusReads.current.asked;
    const at = epoch.current;
    const current = () => onKey.current === dgKey && epoch.current === at && n > statusReads.current.applied;
    try {
      const s = await dg.status({ projectId: coreProject, runId: runOnly });
      if (!current()) return;
      statusReads.current.applied = n;
      setSt(s);
      setLoadErr("");
      if (!s.busy) setAskId(null);
      else if (s.ask_id) setAskId(s.ask_id);
      if (typeof s.generation === "number") setGeneration(s.generation);
      if (s.stream && active.current === null) follow(s.stream);
    } catch (e) {
      if (current()) setLoadErr(errorText(e));
    }
  }, [dgKey, coreProject, runOnly, follow]);

  useEffect(() => {
    setSt(null); follow(null); setGeneration(null); clearRows(); setEcho(null); setAskId(null); setAskErr("");
    if (!dgKey) return;
    const at = epoch.current;
    let live = true;
    void dg.metadata({ projectId: coreProject, runId: runOnly }).then((m) => {
      if (!live || onKey.current !== dgKey || epoch.current !== at || active.current !== null || !m.stream) return;
      if (typeof m.generation === "number") setGeneration(m.generation);
      follow(m.stream);
    }, () => { /* The full status read reports failures. */ }).finally(() => {
      if (live && onKey.current === dgKey) void readStatus();
    });
    return () => { live = false; };
  }, [readStatus, follow, dgKey, coreProject, runOnly]);
  useEffect(() => { if (stream) void readStream(stream); }, [stream, readStream]);

  // Follow its own stream only; anything else moving is not this view's business.
  useDgReload(stream, () => { if (stream) void readStream(stream); }, EVENT_MIN_GAP_MS);

  const busy = !!askId || !!st?.busy;
  // While a turn runs, its status is the only way to learn it ended; nothing polls at idle.
  useEffect(() => {
    if (!busy) return;
    const t = setInterval(() => { void readStatus(); if (stream) void readStream(stream); }, BUSY_POLL_MS);
    return () => clearInterval(t);
  }, [busy, readStatus, readStream, stream]);

  const shown = useMemo(() => turnRows(rows), [rows]);

  // Older turns: the rows just before the oldest one held, asked for by seq (the same read the worker stream pages with).
  // The scroll anchor is kept: what the reader was looking at stays where it was while rows land above it.
  const anchor = useRef<{ height: number; top: number } | null>(null);
  const earlier = async () => {
    const s = active.current;
    const first = rows[0]?.seq;
    if (!s || first === undefined || paging === "busy" || first <= firstSeq) return;
    const from = Math.max(firstSeq, first - PAGE_ROWS);
    setPaging("busy");
    try {
      const w = await dg.windowFrom(s, from, first - from);
      if (s !== active.current) return;
      const got = (Array.isArray(w?.lines) ? w.lines : []).filter((l) => l.seq < first);
      const el = pane.current;
      if (el) anchor.current = { height: el.scrollHeight, top: el.scrollTop };
      // The core may have dropped these rows meanwhile (its log is capped): then there is nothing earlier to show.
      if (got.length === 0 && Number.isSafeInteger(w?.first_seq)) setFirstSeq(Math.max(firstSeq, w.first_seq, first));
      setOlder((o) => [...got, ...o]);
      setPaging("");
    } catch {
      if (s === active.current) setPaging("failed");
    }
  };
  useLayoutEffect(() => {
    const a = anchor.current;
    const el = pane.current;
    if (!a || !el) return;
    anchor.current = null;
    el.scrollTop = a.top + (el.scrollHeight - a.height);
    lastTop.current = el.scrollTop;
  }, [older]);
  const toNewest = () => {
    atEnd.current = true;
    setUnseen(false);
    pin();
  };
  const lastYou = [...shown].reverse().find((t) => t.role === "you");
  const showEcho = echo !== null && lastYou?.text !== echo;
  // New lines, the reader's own question and a new proposal bring the end into view, but only while the reader is at
  // the end. Someone who scrolled up to read is left where they are; asking a question or scrolling back down pins
  // them again.
  // The scroll is one write of `scrollTop` in the next animation frame, however many things ask for it in between: a batch
  // of lines, the resize it causes and a new proposal share a single forced layout instead of one each (and no
  // `scrollIntoView`, which also walks every scrollable ancestor).
  const pin = useCallback(() => {
    if (frame.current) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = 0;
      const el = pane.current;
      if (el && atEnd.current) el.scrollTop = el.scrollHeight;
    });
  }, []);
  useEffect(() => () => { if (frame.current) cancelAnimationFrame(frame.current); frame.current = 0; }, []);
  useEffect(() => { if (atEnd.current) pin(); }, [tail, showEcho, proposals.length, pin]);
  // A proposal's worker table and a long answer arrive after that scroll and push the newest turn (and Start run) below
  // the fold. While the reader is at the end, growth keeps them there; once they scroll up, nothing moves them.
  // A callback ref, not a mount effect: the column only exists once there is a project with a run, which can be long
  // after this view first renders. Each column that appears is watched, and starts pinned to its end.
  const col = useCallback((el: HTMLDivElement | null) => {
    watch.current?.disconnect();
    watch.current = null;
    if (!el || typeof ResizeObserver === "undefined") return;
    atEnd.current = true;
    lastTop.current = 0;
    const ro = new ResizeObserver(() => { if (atEnd.current) pin(); });
    ro.observe(el);
    watch.current = ro;
  }, [pin]);
  // Growth never moves the scroll position up, so only an upward scroll means the reader left the end. (Judging every
  // scroll event by its distance from the end would unpin on our own scroll when more content lands before the event.)
  const onScroll = (e: UIEvent<HTMLDivElement>) => {
    const s = e.currentTarget;
    if (s.scrollHeight - s.scrollTop - s.clientHeight <= END_SLACK_PX) { atEnd.current = true; setUnseen(false); }
    else if (s.scrollTop < lastTop.current) atEnd.current = false;
    lastTop.current = s.scrollTop;
  };

  const available = st?.available === true;
  const canAsk = available && !busy && !sending;
  const canStartConversation = available && !busy;
  // A registered project's core id; for an unregistered folder, the core's id once it has answered with one, and the run.
  const target: Target = { projectId: coreProject ?? (runOnly ? st?.project_id ?? null : null), runId: runOnly };
  // Commands go to the project when it is registered, else to the run: never the core's id for a run-only folder, which
  // the status read has not proven is this view's.
  const callTarget: Target = { projectId: coreProject, runId: runOnly };

  // Optimistic: the question shows at once (the composer clears its own draft) and the answer only confirms it. A refusal
  // takes the echo back and returns false, so the composer puts the text back. Returns whether the ask was taken.
  const send = async (raw: string): Promise<boolean> => {
    const text = raw.trim();
    if (!dgKey || !text || !canAsk) return false;
    const key = dgKey, at = epoch.current;
    setSending(true);
    setAskErr("");
    atEnd.current = true;
    setEcho(text);
    const r = await dg.ask(callTarget, envelope(target, actionId(), generation), text);
    setSending(false);
    if (!still(key, at)) return false;
    if (!r.ok) {
      setEcho(null);
      setAskErr(r.outcome.text);
      if (r.code === "lead_guard_missing" || r.code === "claude_not_found") void readStatus();
      return false;
    }
    setAskId(r.value.ask_id);
    if (typeof r.value.generation === "number") setGeneration(r.value.generation);
    if (r.value.stream && r.value.stream !== active.current) follow(r.value.stream);
    return true;
  };
  // The composer is memoised and must not see a new function on every stream render, so it calls the latest `send`
  // and `cancel` through these.
  const sendRef = useRef(send);
  sendRef.current = send;
  const onSend = useCallback((text: string) => sendRef.current(text), []);
  const cancel = async () => {
    if (!askId) return;
    const key = dgKey, at = epoch.current;
    const r = await dg.cancel(callTarget, envelope(target, actionId(), null), askId);
    if (!still(key, at)) return;
    if (!r.ok) setAskErr(r.outcome.text);
    void readStatus();
  };
  const fresh = async () => {
    if (!dgKey || !canStartConversation) return;
    const key = dgKey, at = epoch.current;
    const r = await dg.newConversation(callTarget, envelope(target, actionId(), generation));
    if (!still(key, at)) return;
    if (!r.ok) { setAskErr(r.outcome.text); return; }
    setGeneration(r.value.generation);
    follow(r.value.stream);
    clearRows();
    setEcho(null);
  };
  const cancelRef = useRef(cancel);
  cancelRef.current = cancel;
  const onCancel = useCallback(() => void cancelRef.current(), []);

  useCommands(dgKey && !embedded ? [
    { id: "dg-ask", label: S.dg.ask, run: () => field.current?.focus() },
    ...(canStartConversation ? [{ id: "dg-new", label: S.dg.newConversation, run: () => void fresh() }] : []),
  ] : []);

  const launch = project ? toHash("launch", {}, project.id) : "#/launch";
  const setupHref = project ? toHash("launch", { setup: "1" }, project.id) : "#/launch";
  const recoveryHref = toHash("launch", { setup: "1", recovery: "1" }, project?.id);
  // No project yet (first run): there is no Director-General to talk to; the launcher is how a project begins.
  if (!project && !embedded) return <Home />;
  const name = project?.name ?? "";

  // A folder the core has no project for, and no run of it: nothing to address yet. A registered project never lands
  // here (M6), run or none.
  if (!dgKey) {
    return (
      <section className="v-screen v-dgv" aria-label={S.dg.title(name)}>
        <div className="v-dgv__state">
          <Empty title={S.dg.noProject} action={<a className="v-dgv__link" href={launch}>{S.dg.startYourself}</a>}>
            {S.dg.noProjectHint}
          </Empty>
        </div>
        <Proposals items={proposals} target={target} />
      </section>
    );
  }

  const stateKey = !st ? null : !available ? "unavailable" : busy ? "thinking" : st.state === "running" ? "running" : "idle";
  const stateLine = !st ? "" : !available ? (st.read_only_reason ?? S.dg.state.unavailable) : busy ? sentence(st.reason && st.busy ? st.reason : S.dg.thinking) : sentence(st.reason ?? "");

  const agents = embedded?.agents;
  // The live runs this header can stop: the embedded run, else every live run of this project (or of this folder's run).
  const stoppable = embedded?.runId ? [embedded.runId]
    : Object.entries(P.liveRunInfo ?? {}).filter(([id, r]) => (project ? P.byCampaign[r.campaign] === project.id : id === runOnly)).map(([id]) => id);
  return (
    <section className={embedded ? "v-crew__pane v-dgv v-dgv--embedded" : "v-screen v-dgv"} aria-label={embedded ? embedded.title : S.dg.title(name)}>
      <header className="v-dgv__head">
        <div className="v-dgv__who">
          {embedded ? <h2 className="v-dgv__name">{embedded.title}</h2> : <h1 className="v-dgv__name">{S.views.orch}</h1>}
          {embedded?.status}
          {stateKey && (!embedded || stateKey === "thinking" || stateKey === "unavailable") && <span className={`v-dgv__state-line v-dgv__state-line--${stateKey}`}><i aria-hidden="true" />{stateLine}</span>}
        </div>
        <div className="v-dgv__acts">
          {generation !== null && <span className="v-dgv__gen" title={S.dg.generationHint}>{S.dg.generation(generation)}</span>}
          <Button size="sm" variant="ghost" disabled={!canStartConversation} onClick={() => void fresh()}>{S.dg.newConversation}</Button>
          {/* P-03: only the human stops a run, from here; the Director-General itself never can. */}
          {stoppable.map((r) => <StopRunButton key={r} runId={r} />)}
          {!embedded && <a className="v-dgv__link" href={launch}>{S.dg.startYourself}</a>}
        </div>
      </header>
      {embedded?.banner}

      {loadErr && !st && <div className="v-dgv__state"><Problem title={S.dg.loadFailed} detail={loadErr} retry={() => void readStatus()} /></div>}

      <div className="v-dgv__scroll" ref={pane} onScroll={onScroll}>
        <div className="v-dgv__col" ref={col}>
          {embedded && <p className="v-subagents__lede">{S.dg.leadIs}</p>}
          {embedded?.intro}
          {!embedded && ctx.setup && <SetupStep href={setupHref} next={ctx.setupNext ?? "other"} />}

          {st && !available && st.fix && <OffFix fix={st.fix} href={st.action === "open_setup" ? recoveryHref : undefined} recheck={readStatus} error={loadErr} />}
          {agents && <SubAgentList agents={agents} />}
          <div role="log" aria-label={S.dg.transcript} aria-live="polite" className="v-dgv__log">
            {shown.length === 0 && !showEcho && st && (
              <div className="v-dgv__empty"><p className="v-dgv__empty-t">{S.dg.empty}</p><p>{embedded ? S.dg.emptyHintLead : S.dg.emptyHint}</p></div>
            )}
            {hasEarlier && (
              <div className="v-dgv__earlier">
                <Button size="sm" variant="ghost" busy={paging === "busy"} onClick={() => void earlier()}>{S.dg.showEarlier}</Button>
                {paging === "failed" && <span role="alert" className="v-dgv__err">{S.dg.earlierFailed}</span>}
              </div>
            )}
            {shown.map((t) => <TurnView key={t.id} role={t.role} text={t.text} agents={agents} />)}
            {showEcho && <TurnView role="you" text={echo!} />}
            {busy && <p className="v-dgv__thinking" role="status"><i aria-hidden="true" />{S.dg.thinking}</p>}
          </div>
          {unseen && (
            <div className="v-dgv__fresh">
              <Button size="sm" variant="secondary" onClick={toNewest}>{S.dg.newOutput}</Button>
            </div>
          )}
          {!embedded && <Relays target={callTarget} tick={tail.length + (busy ? 1 : 0)} />}
          <Proposals items={proposals} target={target} setupHref={ctx.setup ? setupHref : undefined} />
          <div aria-hidden="true" />
        </div>
      </div>

      {/* Beside the box: which project this message goes to (embedded, the Workers screen already says it with the run). */}
      {(() => {
        const box = (
          <Composer id={embedded ? "lead-ask" : "dg-ask"} label={S.dg.ask} placeholder={embedded ? S.dg.askLeadPlaceholder : S.dg.askPlaceholder}
            field={field} available={available} canAsk={canAsk} cancellable={busy && !!askId} sending={sending} askErr={askErr} onSend={onSend} onCancel={onCancel}
            draftKey={`${embedded ? "lead" : "dg"}:${dgKey}`} key={`${embedded ? "lead" : "dg"}:${dgKey}`} />
        );
        return embedded || !project ? box : <SteerScopeContext.Provider value={{ project: project.name, run: null }}>{box}</SteerScopeContext.Provider>;
      })()}
    </section>
  );
}

/** A sub-agent the Lead can link to: its readable name, its status and how to open its chat. */
export type SubAgent = { id: string; name: string; task: string | null; status: StatusKey; statusLabel: string; last?: string };
/** What an embedded Lead chat knows about the run's workers. */
export type SubAgents = { list: SubAgent[]; open: (id: string) => void };

/** A link to one worker's chat: who, what it is on, its status and, while it works, its newest line. */
export function SubAgentCard({ agent, verb, text, onOpen, href }: { agent: SubAgent | null; verb: string; text?: string; onOpen?: () => void; href?: string }) {
  const body = (
    <>
      <span className="v-subagent__top">
        <span className="v-subagent__verb">{verb}</span>
        <span className="v-subagent__name">{agent?.name ?? ""}</span>
        {/* A worker this run's tree does not list (another run's, or gone) has no status to show. */}
        {agent?.statusLabel && <StatusDot status={agent.status} label={agent.statusLabel} className="v-subagent__dot" />}
      </span>
      {agent?.task && <span className="v-subagent__task">{agent.task}</span>}
      {text && <span className="v-subagent__text">{text}</span>}
      {!text && agent?.last && <span className="v-subagent__text">{agent.last}</span>}
      <span className="v-subagent__open">{S.dg.openChat}</span>
    </>
  );
  return onOpen
    ? <button type="button" className="v-subagent" onClick={onOpen}>{body}</button>
    : <a className="v-subagent" href={href}>{body}</a>;
}

/** While setup is unfinished: one line naming the step that needs you, and the way to it. Beside the chat, never in
 *  place of it. A run can't start until setup is done; asking and getting a proposal work now. */
function SetupStep({ href, next }: { href: string; next: string }) {
  return (
    <p className="v-dgv__setup" role="status">
      <span>{S.dg.setup.next[next] ?? S.dg.setup.next.other}</span>
      <a className="v-dgv__link" href={href}>{S.dg.setup.open}</a>
    </p>
  );
}

/** M1: the Director-General can't answer now. The status says why (in the header) and what to do, read before anyone
 *  types; `href` opens the setup step that fixes it. */
function OffFix({ fix, href, recheck, error }: { fix: string; href?: string; recheck: () => Promise<void>; error: string }) {
  const [checking, setChecking] = useState(false);
  const retry = async () => {
    setChecking(true);
    try { await recheck(); }
    finally { setChecking(false); }
  };
  return (
    <p className="v-dgv__setup" role="status">
      <span>{fix}</span>
      {href && <a className="v-dgv__link" href={href}>{S.dg.setup.open}</a>}
      <Button size="sm" variant="ghost" disabled={checking} onClick={() => void retry()}>
        {checking ? S.welcome.checking : S.home.preflightRetry}
      </Button>
      {error && <span>{error}</span>}
    </p>
  );
}

/** Every worker of the run as a card that opens its chat. */
export function SubAgentList({ agents }: { agents: SubAgents }) {
  if (agents.list.length === 0) return null;
  return (
    <section className="v-subagents" aria-label={S.dg.startedWorkers(agents.list.length)}>
      <p className="v-subagents__lede">{S.dg.startedWorkers(agents.list.length)}</p>
      <ul className="v-subagents__list">
        {agents.list.map((a) => <li key={a.id}><SubAgentCard agent={a} verb={S.dg.workerVerb.start} onOpen={() => agents.open(a.id)} /></li>)}
      </ul>
    </section>
  );
}

const TurnView = memo(function TurnView({ role, text, agents }: { role: "you" | "dg" | "tool" | "error"; text: string; agents?: SubAgents }) {
  if (role === "tool") {
    // A call that messaged, redirected, inspected or stopped a worker is a card that opens that worker's chat; the rest
    // fold away as before.
    const calls = toolCalls(text);
    const rest = calls.filter((c) => !c.worker).map((c) => c.line);
    return (
      <>
        {calls.filter((c) => c.worker).map((c, i) => {
          const a = agents?.list.find((w) => w.id === c.worker || w.id === `agent:${c.worker}`) ?? null;
          const shown = a ?? { id: c.worker!, name: c.worker!.replace(/^agent:/, ""), task: null, status: "unknown" as StatusKey, statusLabel: "" };
          const open = a && agents ? () => agents.open(a.id) : undefined;
          return <SubAgentCard key={i} agent={shown} verb={S.dg.workerVerb[c.action]} text={c.text ?? undefined}
            onOpen={open} href={open ? undefined : toHash("crew", { worker: shown.id.replace(/^agent:/, "") })} />;
        })}
        {rest.length > 0 && (
          <details className="v-turn v-turn--tool">
            <summary>{S.dg.tools}</summary>
            <p className="v-turn__t">{rest.join("\n")}</p>
          </details>
        )}
      </>
    );
  }
  const who = role === "you" ? S.dg.you : role === "error" ? S.dg.problem : S.views.orch;
  return (
    <article className={`v-turn v-turn--${role}`}>
      <h2 className="v-turn__who">{role === "dg" && <Icon name="director" size={12} />}{who}</h2>
      <p className="v-turn__t">{text}</p>
    </article>
  );
});

/**
 * The Director-General's messages to run leads (bhishma steer verdict M4): the run, the exact text and where it is.
 * A held one (M3: no message of yours asked for it) waits for you to send or drop it; nothing reaches the Run lead
 * before that. Read again whenever the conversation moves, so a card follows its message to delivered or expired.
 */
function Relays({ target, tick }: { target: Target; tick: number }) {
  const [items, setItems] = useState<Relay[]>([]);
  const [again, setAgain] = useState(0);
  const projectId = target.projectId;
  useEffect(() => {
    let live = true;
    dg.relays({ projectId, runId: null }).then((r) => { if (live) setItems(r); }, () => { /* the chat itself shows reachability */ });
    return () => { live = false; };
  }, [projectId, tick, again]);
  // A queued or held relay settles in the core on its own (delivered, expired, refused), often after the chat turn has
  // ended and nothing above changes: keep reading while one is open, busy or not (steering PR review).
  const open = items.some((r) => r.state === "queued" || r.state === "awaiting_human_confirm");
  useEffect(() => {
    if (!open) return;
    const t = setInterval(() => setAgain((n) => n + 1), RELAY_POLL_MS);
    return () => clearInterval(t);
  }, [open]);
  if (items.length === 0) return null;
  return (
    <section className="v-props" aria-label={S.dg.relay.list}>
      {items.map((r) => <RelayCard key={r.action_id} item={r} onSettled={() => setAgain((n) => n + 1)} />)}
    </section>
  );
}

function RelayCard({ item, onSettled }: { item: Relay; onSettled: () => void }) {
  const [out, setOut] = useState<Outcome | null>(null);
  const held = item.state === "awaiting_human_confirm";
  const pending = out?.kind === "pending";
  const act = async (what: "send" | "drop") => {
    if (pending) return;
    setOut({ kind: "pending", text: S.dg.receipt.pending });
    const r = what === "send" ? await dg.confirmRelay(item.action_id) : await dg.cancelRelay(item.action_id);
    setOut(r);
    onSettled();
  };
  return (
    <article className={held ? "v-prop" : "v-prop v-prop--quiet"} aria-label={S.dg.relay.card(item.run_id)}>
      <header className="v-prop__head">
        <h2 className="v-prop__t">{S.dg.relay.runLead(item.run_id)}</h2>
        {held && <Badge status="warning">{S.board.needsYou}</Badge>}
      </header>
      <p className="v-prop__label">{S.dg.relay.text}</p>
      <p className="v-prop__ask">{item.text}</p>
      <dl className="v-prop__kv">
        <dt>{S.dg.relay.to}</dt><dd>{S.dg.relay.runLead(item.run_id)}</dd>
        <dt>{S.dg.relay.status}</dt><dd>{S.dg.relay.state[item.state] ?? item.state}</dd>
      </dl>
      {held && <p className="v-props__lede">{S.dg.relay.heldHint}</p>}
      {(held || out) && (
        <footer className="v-prop__foot">
          <p role="status" className={out ? `v-prop__out v-prop__out--${out.kind}` : "v-prop__out"}>{out?.text ?? ""}</p>
          {held && <Button size="sm" variant="ghost" disabled={pending} onClick={() => void act("drop")}>{S.dg.relay.drop}</Button>}
          {held && <Button size="sm" variant="primary" disabled={pending} onClick={() => void act("send")}>{S.dg.relay.send}</Button>}
        </footer>
      )}
    </article>
  );
}

/** Classic proposals need Setup. Seated proposals defer to the checks for their effective seat harnesses. */
function Proposals({ items, target, setupHref }: { items: InboxItem[]; target: Target; setupHref?: string }) {
  if (items.length === 0) return null;
  return (
    <section className="v-props" aria-label={S.dg.proposals}>
      <p className="v-props__lede">{S.dg.proposalLede}</p>
      {items.map((p) => <ProposalCard key={p.id} item={p} target={target} setupHref={p.seats_card ? undefined : setupHref} />)}
    </section>
  );
}

/** The plan's threads at a glance, by owner: "4 threads: 2 Backend, 1 Docs, 1 Tests". The table below has each one's
 *  model, effort and why. A light read of the raw list, so the pickers' chunk still loads only when there are workers. */
function threadLine(workers: unknown): string | null {
  if (!Array.isArray(workers) || workers.length === 0) return null;
  const by = new Map<string, number>();
  for (const w of workers.slice(0, 16)) {
    const role = (w as { role?: unknown } | null)?.role;
    if (typeof role !== "string" || !role) continue;
    const label = S.agents.role[role] ?? role;
    by.set(label, (by.get(label) ?? 0) + 1);
  }
  const n = [...by.values()].reduce((a, b) => a + b, 0);
  return n === 0 ? null : S.dg.threadCount(n, [...by].map(([r, c]) => `${c} ${r}`).join(", "));
}

function ProposalCard({ item, target, setupHref }: { item: InboxItem; target: Target; setupHref?: string }) {
  const whyId = useId();
  const [out, setOut] = useState<Outcome | null>(null);
  // One action id per click. After an unknown outcome the same click is retried with the same id, so the core answers
  // it once (it may already have started); any settled answer retires the id.
  const ids = useRef<{ start?: string; dismiss?: string }>({});
  // The picks the user changed on the workers, to be carried by Start (nothing is sent before).
  const [overrides, setOverrides] = useState<ProposalOverride[]>([]);
  const hasWorkers = Array.isArray((item as { workers?: unknown }).workers) && ((item as { workers?: unknown[] }).workers?.length ?? 0) > 0;
  const threads = threadLine((item as { workers?: unknown }).workers);
  const pending = out?.kind === "pending";
  const settled = out?.kind === "done";
  const act = async (what: "start" | "dismiss") => {
    if (pending || settled) return;
    setOut({ kind: "pending", text: S.dg.receipt.pending });
    const id = (ids.current[what] ??= actionId());
    // Start is checked against the project's generation (FG-02c: project_state.generations.project, not the item's
    // display generation); the interim core takes no envelope, so it is null until that read exists. Dismiss is
    // idempotent and expects nothing.
    const env = envelope(target, id, null);
    const r = what === "start" ? await dg.startProposal(target, env, item, overrides) : await dg.dismissProposal(target, env, item);
    if (r.kind !== "unknown") ids.current[what] = undefined;
    setOut(r);
  };
  return (
    <article className="v-prop" aria-label={S.dg.proposal}>
      <header className="v-prop__head">
        {/* bhishma-332 L2: the title is the Director-General's own first line, never a checked summary of the ask
            below; say whose words it is, so a reassuring title over a different ask reads as a claim. */}
        <h2 className="v-prop__t"><span className="v-prop__by">{S.dg.draftTitle}</span>{item.title}</h2>
        {!settled && <Badge status="warning">{S.board.needsYou}</Badge>}
      </header>
      <p className="v-prop__label">{S.dg.exactAsk}</p>
      <p className="v-prop__ask">{item.ask ?? item.body}</p>
      <dl className="v-prop__kv">
        {threads && <><dt>{S.dg.threads}</dt><dd>{threads}</dd></>}
        {item.base && <><dt>{S.dg.base}</dt><dd>{item.base}</dd></>}
        {typeof item.rounds === "number" && <><dt>{S.dg.rounds}</dt><dd>{item.rounds}</dd></>}
        {typeof item.generation === "number" && <><dt>{S.views.orch}</dt><dd>{S.dg.fromGeneration(item.generation)}</dd></>}
      </dl>
      {hasWorkers && (
        <Suspense fallback={<LoadingRows rows={2} label={S.states.loading} />}>
          <ProposalWorkers item={item} onOverrides={setOverrides} />
        </Suspense>
      )}
      <footer className="v-prop__foot">
        <p role="status" className={out ? `v-prop__out v-prop__out--${out.kind}` : "v-prop__out"}>{out?.text ?? ""}</p>
        {/* A held Start says why, with the way to fix it: never a dead button. */}
        {setupHref && !out && <span id={whyId} className="v-prop__hold">{S.dg.startNeedsSetup} <a className="v-dgv__link" href={setupHref}>{S.dg.setup.open}</a></span>}
        <Button size="sm" variant="ghost" disabled={pending || settled} onClick={() => void act("dismiss")}>{S.dg.dismiss}</Button>
        <Button size="sm" variant="primary" disabled={pending || settled || !!setupHref} aria-describedby={setupHref && !out ? whyId : undefined} onClick={() => void act("start")}>{S.dg.start}</Button>
      </footer>
    </article>
  );
}
