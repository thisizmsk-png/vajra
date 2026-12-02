import { useCallback, useEffect, useRef, useState } from "react";
import { Button, StatusDot, Text } from "../../../components/ui/base";
import { ActionBar, CrewTree } from "../../../components/ui/desktop";
import type { CrewNode } from "../../../components/ui/desktop";
import { RunProvider } from "../ProviderControls";
import { iconOf } from "../ProviderLine";
import { parseWorkerProvider } from "../../workerProvider";
import { S } from "../../../strings";
import type { StatusKey } from "../../../strings";
import { api } from "../../ipc";
import { Empty, LoadingRows, Problem, problemDetail } from "../states";
import type { CrewNodeDto } from "../../ipc";
import { useCommands } from "../../palette";
import { useRoute } from "../../router";
import { onChangedPaced, usePoll } from "../../projects/poll";
import { useProjects } from "../../projects/store";
import { useCurrentProject } from "../../projects/current";
import { SteerScopeContext } from "../orch/steerScope";
import { WorkerPane } from "./WorkerPane";
import { CoreWorkerPane } from "./CoreWorkerPane";
import { RunFacts, RunSummary, StallNote } from "./RunSummary";
import type { Facts } from "./RunSummary";
import { LIVENESS_MS, headsGrew, initialPick, isWorkerId, isWorking, stalledSince, workersIn } from "./crewLive";
import { parseWhen } from "../when";
import { chatItems, lastLine } from "./chat";
import { LiveFeed } from "./LiveFeed";
import { RunLeadMessages } from "./RunLeadMessages";
import { RunTerminal, StopRunButton } from "./RunControls";
import { DirectorGeneral, SubAgentList } from "../orch/DirectorGeneral";
import type { SubAgent } from "../orch/DirectorGeneral";

/** Rows read from each working worker's stream for its newest line; a few kilobytes at most. */
const LAST_ROWS = 12;
const LAST_BYTES = 8 * 1024;

/** A status or event is re-read at least this often: a tasks.json edit raises no event (AC-2.1.2: within 2 s). */
const POLL_MS = 2000;
/** Changed events arrive in bursts; one re-read per window is enough. */
const EVENT_MIN_GAP_MS = 500;

type Target = { slug: string; runId: string };
const STATUSES = new Set<string>(["pending", "ready", "claimed", "in_progress", "done", "blocked", "question", "failed", "unknown"]);
const statusOf = (s: string): StatusKey => (STATUSES.has(s) ? (s as StatusKey) : "unknown");

/** Whether a node, or anything under it, still says it is working. */
const anyWorking = (n: CrewNodeDto): boolean => isWorking(n.status) || n.children.some(anyWorking);

/** How one node reads: the dot, the words next to it and, for a node that says nothing, why. */
type Shown = { shape: StatusKey; label: string; hint?: string };

/**
 * The text next to the dot: the status, plus any overlay. A node nothing reports on says "No live updates" (the hint says
 * why); a node that says it is working in a run that has stalled says "Stalled" instead of a blue In progress.
 */
function statusShown(n: CrewNodeDto, stalled: boolean): Shown {
  const key = statusOf(n.status);
  const extra = (n.overlays as unknown[]).filter((o): o is string => typeof o === "string").map((o) => S.crew.overlay[o] ?? o);
  const join = (base: string) => [base, ...extra].join(", ");
  if (stalled && anyWorking(n)) return { shape: "blocked", label: join(S.crew.stalled), hint: S.crew.stalledHint };
  if (key !== "unknown") return { shape: key, label: join(S.status[key]) };
  const hint = n.kind === "run" || n.kind === "lead" ? S.crew.noLiveWhy.run : isWorkerId(n.id) ? S.crew.noLiveWhy.worker : S.crew.noLiveWhy.group;
  return { shape: "unknown", label: join(S.crew.unknownSignal), hint };
}
/** The label alone, for the palette and the action bar outside a run's context. */
const statusLabel = (n: CrewNodeDto) => statusShown(n, false).label;

/** A node's name as shown: the run's lead is the "Run lead" under the Director-General (the core's id stays `lead`). */
const titleOf = (n: CrewNodeDto) => (n.kind === "lead" ? S.crew.runLead : n.title);
/** The Director-General's node, at the top of the tree: it oversees the run's lead. Not a node of the core's tree. */
export const DG_NODE = "director-general";

function toNode(n: CrewNodeDto, stalled: boolean): CrewNode {
  const p = parseWorkerProvider(n.provider);
  const s = statusShown(n, stalled);
  return { id: n.id, label: titleOf(n), status: s.shape, statusLabel: s.label, statusHint: s.hint, icon: p ? iconOf(p) : undefined, children: n.children.map((c) => toNode(c, stalled)) };
}

const find = (n: CrewNodeDto, id: string): CrewNodeDto | null => {
  if (n.id === id) return n;
  for (const c of n.children) {
    const f = find(c, id);
    if (f) return f;
  }
  return null;
};
/** The nearest ancestor of `id` that is a task group (`task:<tid>`), whose run-local id the worker's task is. */
const taskGroupOf = (n: CrewNodeDto, id: string, task: string | null = null): string | null | undefined => {
  if (n.id === id) return task;
  for (const c of n.children) {
    const f = taskGroupOf(c, id, n.id.startsWith("task:") ? n.id.slice("task:".length) : task);
    if (f !== undefined) return f;
  }
  return undefined;
};
/** A worker the core runs itself (ADR-16 16.7): its id is the full `core:<ticket>` reference its controls act on. */
const isCore = (id: string) => id.startsWith("core:");
/** Every worker in the tree (a run's subagents and the core's own), in tree order. */
const agents = (n: CrewNodeDto) => workersIn(n);
/** Re-render this often so "5 minutes ago" and the silent-run check stay current. */
const CLOCK_MS = 30_000;
/** Ids from the root down to `id`, or null. */
const pathTo = (n: CrewNodeDto, id: string): string[] | null => {
  if (n.id === id) return [n.id];
  for (const c of n.children) {
    const p = pathTo(c, id);
    if (p) return [n.id, ...p];
  }
  return null;
};
const withChildren = (n: CrewNodeDto, out: string[] = []): string[] => {
  if (n.children.length) out.push(n.id);
  n.children.forEach((c) => withChildren(c, out));
  return out;
};

export function Crew() {
  const [route, go] = useRoute();
  const { liveRuns, campaigns, projects, byCampaign, state: storeState, liveCampaigns, runIds } = useProjects();
  const { project: here, campaigns: hereCampaigns } = useCurrentProject();
  const liveCampaignSet = new Set(liveCampaigns ?? []);
  const ownProject = here?.id ?? null;
  const byCampaignRef = useRef(byCampaign);
  byCampaignRef.current = byCampaign;
  const hereName = here?.name ?? null;
  const projectOf = (slug: string) => projects.find((p) => p.id === byCampaign[slug])?.name ?? null;
  const routed = route.params.slug && route.params.id ? { slug: route.params.slug, runId: route.params.id } : undefined;
  const [target, setTarget] = useState<Target | null | undefined>(routed);
  const [root, setRoot] = useState<CrewNodeDto | null>(null);
  const [openIds, setOpenIds] = useState<string[] | null>(null);
  // `worker` in the route opens on that worker (a deep link, for example from an action card).
  const [selected, setSelected] = useState(route.params.worker ? `agent:${route.params.worker}` : "");
  const [err, setErr] = useState("");
  const current = useRef<Target | null | undefined>(target);
  current.current = target;

  // The screen stays mounted while the hash changes: follow the route's run, and drop what belonged to the old one.
  const routeKey = routed ? `${routed.slug}\n${routed.runId}` : "";
  const seen = useRef(routeKey);
  useEffect(() => {
    if (seen.current === routeKey) return;
    seen.current = routeKey;
    setTarget(routed);
    setRoot(null);
    setOpenIds(null);
    setSelected("");
    setErr("");
    setGrewAt(null);
    setLasts(new Map());
    heads.current = new Map();
    openedAt.current = Date.now();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [routeKey]);

  // When anything last happened: the campaign's own last write, or a worker's stream growing while this view watched.
  // Streams grow from the workers' transcripts on every crew read, so their heads say a worker is writing whatever pane
  // is open; `heads` holds the last head seen per stream.
  const [grewAt, setGrewAt] = useState<number | null>(null);
  const heads = useRef(new Map<string, number>());
  const openedAt = useRef(Date.now());
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), CLOCK_MS);
    return () => clearInterval(t);
  }, []);
  const onActivity = useCallback((at: number) => { setGrewAt(at); setNow(at); }, []);

  // `focus=<node id>` (from the Run view's task graph) selects that node (a task's latest worker), and opens its ancestors, once the tree has loaded.
  const focus = route.params.focus ?? "";
  const focused = useRef("");
  useEffect(() => {
    if (!root || !focus || focused.current === `${routeKey}\n${focus}`) return;
    // A task group (`task:<tid>`) has no stream or controls: open its latest round's worker (children are in round order).
    const node = find(root, focus);
    const target = node && focus.startsWith("task:") && node.children.length ? node.children[node.children.length - 1].id : focus;
    const path = pathTo(root, target);
    if (!path) return;
    focused.current = `${routeKey}\n${focus}`;
    setOpenIds((o) => Array.from(new Set([...(o ?? []), ...path.slice(0, -1)])));
    setSelected(target);
  }, [root, focus, routeKey]);

  // Which run: the route's, else this project's active one. Never another project's: two runs here ask which (V08).
  const [choices, setChoices] = useState<Target[]>([]);
  useEffect(() => {
    // Until the project list has answered, the campaign-to-project mapping is empty and would drop this project's run.
    if (target !== undefined || (ownProject && storeState === "loading")) return;
    let live = true;
    api.activeRuns().then(
      (a) => {
        if (!live) return;
        setErr("");
        const mine = (a.runs as { run_id?: string; campaign?: string; project?: string | null }[])
          .filter((r): r is { run_id: string; campaign: string; project?: string | null } => !!r.run_id && !!r.campaign
            // The UI's own campaign-to-project mapping decides (it knows folders registered after the run began); the
            // core's pin on the run is the answer only for a campaign the mapping does not know.
            && (!ownProject || (byCampaignRef.current[r.campaign] ?? r.project) === ownProject));
        const all = mine.map((r) => ({ slug: r.campaign, runId: r.run_id }));
        setChoices(all.length > 1 ? all : []);
        setTarget(all.length === 1 ? all[0] : null);
      },
      (e) => live && (setErr(problemDetail(e)), setTarget(null)),
    );
    return () => { live = false; };
  }, [target, ownProject, storeState]);

  const load = useCallback(() => {
    if (!target) return;
    const asked = target;
    api.crew(target.slug, target.runId).then(
      (n) => { if (current.current !== asked) return; setRoot(n); setErr(""); setOpenIds((o) => o ?? withChildren(n)); setSelected((s) => s || initialPick(n)); },
      (e) => { if (current.current === asked) setErr(problemDetail(e)); },
    );
  }, [target]);

  useEffect(load, [load]);
  // Polled only while this run is live and the window shows; a finished run changes only with an event.
  usePoll(load, POLL_MS, !!target && liveRuns.includes(target.runId));
  // Leading and trailing: an event inside the gap is not lost, it is read when the gap ends. Hidden: one read on showing.
  useEffect(() => (target ? onChangedPaced(EVENT_MIN_GAP_MS, load) : undefined), [target, load]);

  // Liveness, whatever pane is open: the head of each working worker's stream, read with a one-byte tail. Any head that
  // grew is activity. Only while the run is live and the window shows (usePoll), so a finished run costs nothing.
  const streamsKey = root ? workersIn(root).filter((w) => isWorking(w.status) && w.id.startsWith("agent:")).map((w) => `w-${w.id.slice("agent:".length)}`).join("\n") : "";
  const readHeads = useCallback(() => {
    const ids = streamsKey ? streamsKey.split("\n") : [];
    if (!ids.length) return;
    const asked = heads.current;
    void Promise.all(ids.map((id) => api.tail(id, Number.MAX_SAFE_INTEGER, 1).then((t) => [id, t.head_seq] as [string, number], () => null))).then((got) => {
      if (asked !== heads.current) return; // the route moved on
      if (headsGrew(asked, got.filter((g): g is [string, number] => g !== null))) onActivity(Date.now());
    });
  }, [streamsKey, onActivity]);
  useEffect(readHeads, [readHeads]);
  const runLive = !!root && root.children.some((c) => c.kind === "run" && c.status !== "unknown");
  usePoll(readHeads, LIVENESS_MS, !!streamsKey && runLive);

  // While the Lead's chat is open, each working worker's newest rows (a few kilobytes), so its card says what it is
  // doing now. Nothing is read for this anywhere else.
  const [lasts, setLasts] = useState<ReadonlyMap<string, string>>(new Map());
  const leadOpen = selected === DG_NODE || selected === "lead" || selected.startsWith("run:");
  const readLasts = useCallback(() => {
    const ids = streamsKey ? streamsKey.split("\n") : [];
    if (!ids.length || !leadOpen) return;
    const asked = heads.current;
    void Promise.all(ids.map((id) => api.streamWindow(id, null, LAST_ROWS, LAST_BYTES).then((w) => [`agent:${id.slice("w-".length)}`, lastLine(chatItems(w.lines))] as [string, string], () => null))).then((got) => {
      if (asked === heads.current) setLasts(new Map(got.filter((g): g is [string, string] => g !== null)));
    });
  }, [streamsKey, leadOpen]);
  useEffect(readLasts, [readLasts]);
  usePoll(readLasts, LIVENESS_MS, leadOpen && !!streamsKey && runLive);

  // ⌘K: go to any worker of this run by name.
  useCommands(root ? agents(root).map((n) => ({ id: n.id, label: S.palette.goWorker(n.title), hint: statusLabel(n), run: () => setSelected(n.id) })) : []);

  // ADR-15 D5a: a project runs many runs at once. With more than one live run here, the header's run id becomes a
  // picker of them; choosing one opens that run's crew (the route is the one source of the run shown).
  const siblings = hereCampaigns.filter((c) => liveCampaignSet.has(c.slug) && runIds[c.slug]);
  const runPicker = target && siblings.length > 1 && siblings.some((c) => c.slug === target.slug) ? (
    <select className="v-input v-crew__pick" aria-label={S.crew.runPick} value={target.slug}
      onChange={(e) => { const id = runIds[e.target.value]; if (id) go("crew", { slug: e.target.value, id }); }}>
      {siblings.map((c) => <option key={c.slug} value={c.slug}>{S.crew.runOption(runIds[c.slug])}</option>)}
    </select>
  ) : null;
  const head = (title?: string) => (
    <header className="v-crew__head" data-tauri-drag-region>
      <Text as="h1" variant="label" className={title ? "v-crew__title" : undefined}>{S.crew.title}</Text>
      {title && <span className="v-crew__run">{title}</span>}
      {runPicker ?? (target && <span className="v-crew__id">{target.runId}</span>)}
    </header>
  );
  // A run on another provider names it, and what it cannot do there (FG-09 G6); keyed so a new run never shows the old one's.
  const provider = target ? <RunProvider key={target.slug} slug={target.slug} /> : null;
  // Nothing to show yet: no run, a crew that could not be read, or one on its way. Each says so in words.
  if (!root) {
    // The problem stays up while it asks again; an answer clears it, so a retry that fails the same way still shows.
    const retry = () => { if (target) load(); else setTarget(undefined); };
    return (
      <div className="v-screen v-crew">
        {head()}
        {provider}
        <div className="v-screen__body v-crew__state">
          {err ? <Problem title={S.crew.failed} detail={err} retry={retry} />
            : target === null && choices.length > 1 ? (
              <Empty title={S.crew.chooseRun} action={
                <ul className="v-crew__choices" aria-label={S.crew.chooseRun}>
                  {choices.map((c) => (
                    <li key={c.runId}>
                      <Button variant="secondary" onClick={() => go("crew", { slug: c.slug, id: c.runId })}>
                        {S.crew.chooseRunItem(projectOf(c.slug), c.slug)}
                      </Button>
                    </li>
                  ))}
                </ul>}>{S.crew.chooseRunHint}</Empty>
            )
            : target === null ? (
              <Empty title={S.crew.noRun} action={<>
                <Button variant="primary" onClick={() => go("home")}>{S.states.goHome}</Button>
                <Button variant="ghost" onClick={() => go("history")}>{S.states.openHistory}</Button>
              </>}>{S.crew.noRunHint}</Empty>
            ) : <div className="v-crew__tree v-crew__tree--loading"><LoadingRows rows={5} label={S.states.loading} /></div>}
        </div>
      </div>
    );
  }
  const picked = root && selected ? find(root, selected) : null;
  const run = root?.children.find((c) => c.kind === "run");

  // Has the run stalled? Something says it is working, but no process runs it, or it has been silent too long.
  // The core marks the run node in progress only while a process runs it, and "unknown" otherwise (crew in the desktop
  // core). That answer comes with this very tree, so it never races the projects store's own read of the live runs.
  const live = run ? run.status !== "unknown" : !!target && liveRuns.includes(target.runId);
  const updated = parseWhen(campaigns.find((c) => c.slug === target?.slug)?.updated ?? "");
  const lastMs = [Number.isFinite(updated) ? updated : null, grewAt].reduce<number | null>((a, b) => (b === null ? a : a === null ? b : Math.max(a, b)), null);
  const activeNow = agents(root).some((w) => (w.overlays as unknown[]).includes("activity"));
  const stall = stalledSince({ working: anyWorking(root), live, canTell: !!streamsKey, lastMs, watchedMs: now - openedAt.current, activeNow, now });
  const stalled = stall !== undefined;
  const banner = (n: CrewNodeDto) => stalled && anyWorking(n) && target ? <StallNote since={stall ?? null} live={live} slug={target.slug} /> : undefined;

  /** A worker's name as a person reads it: its role, else its task and round ("Backend · t2, round 1"). */
  const nameOf = (w: CrewNodeDto) => {
    if (w.role) return w.role;
    const tid = taskGroupOf(root, w.id);
    const task = tid ? find(root, `task:${tid}`) : null;
    return task ? `${task.title}, ${w.title}` : w.title;
  };
  const facts = (n: CrewNodeDto): Facts => ({
    ...statusShown(n, stalled), stalled: stalled && anyWorking(n) ? stall ?? null : undefined, live,
    slug: target?.slug ?? "", runId: target?.runId ?? "", lastMs, activeNow, nameOf, onActivity,
    taskOf: (w) => {
      const tid = taskGroupOf(root, w.id);
      return tid ? find(root, `task:${tid}`)?.title ?? tid : null;
    },
  });

  /** A worker's own pane: its live activity first. */
  const workerPane = (w: CrewNodeDto) => {
    const s = statusShown(w, stalled);
    if (isCore(w.id)) return <CoreWorkerPane key={w.id} node={w} status={s.label} shape={s.shape} banner={banner(w)} />;
    if (!target) return null;
    return <WorkerPane key={w.id} node={w} slug={target.slug} runId={target.runId} taskLocalId={taskGroupOf(root, w.id) ?? null} status={s.label} shape={s.shape} banner={banner(w)} onActivity={onActivity} />;
  };
  /** A task shows its latest round's worker; a task nothing has picked up says so in words. */
  const taskPane = (t: CrewNodeDto) => {
    const latest = t.children.filter((c) => isWorkerId(c.id)).pop();
    if (latest) return workerPane(latest);
    const s = statusShown(t, stalled);
    return (
      <section className="v-crew__pane v-crew__summary" aria-label={t.title}>
        <div className="v-crew__panehead">
          <Text as="h2" variant="headline-md">{t.title}</Text>
          <StatusDot status={s.shape} label={s.label} />
        </div>
        {banner(t)}
        <p className="v-crew__now">{stalled && anyWorking(t) ? S.crew.neverStarted : S.crew.waiting}</p>
      </section>
    );
  };
  /** Open a worker's chat from a card: its ancestors open in the tree, and it is selected. */
  const openAgent = (id: string) => {
    const path = pathTo(root, id);
    if (path) setOpenIds((o) => Array.from(new Set([...(o ?? []), ...path.slice(0, -1)])));
    setSelected(id);
  };
  const subAgents: SubAgent[] = agents(root).map((w) => {
    const s = statusShown(w, stalled);
    return { id: w.id, name: nameOf(w), task: facts(w).taskOf(w), status: s.shape, statusLabel: s.label, last: isWorking(w.status) && !stalled ? lasts.get(w.id) : undefined };
  });
  /** The Director-General, over the Run lead: its conversation about this run, with the run's workers as cards. */
  const dgPane = () => {
    const f = facts(root);
    return (
      <DirectorGeneral key={DG_NODE} embedded={{
        title: S.views.orch,
        agents: { list: subAgents, open: openAgent },
        banner: f.stalled !== undefined && target ? <StallNote since={f.stalled} live={f.live} slug={target.slug} /> : undefined,
        intro: <RunFacts scope={root} f={f} />,
        runId: target?.runId,
      }} />
    );
  };
  /** The Run lead (and the run it leads): what is happening, its workers as cards, and the way to tell it something,
   *  which is through the Director-General that oversees it. */
  const runLeadPane = (n: CrewNodeDto) => {
    const s = statusShown(n, stalled);
    const f = facts(n);
    return (
      <section key={n.id} className="v-crew__pane v-crew__summary" aria-label={titleOf(n)}>
        <div className="v-crew__panehead">
          <Text as="h2" variant="headline-md">{titleOf(n)}</Text>
          <StatusDot status={s.shape} label={s.label} />
          {target && <StopRunButton runId={target.runId} />}
        </div>
        {f.stalled !== undefined && target && <StallNote since={f.stalled} live={f.live} slug={target.slug} />}
        <RunTerminal runId={target?.runId} focusIt={!!target && focus === `run:${target.runId}`} />
        <div className="v-crew__lead-note">
          <Text variant="body-sm" muted>{S.crew.runLeadIs}</Text>
          <Button size="sm" onClick={() => setSelected(DG_NODE)}>{S.crew.askDg}</Button>
        </div>
        <RunFacts scope={n} f={f} />
        <SubAgentList agents={{ list: subAgents, open: openAgent }} />
        <section className="v-crew__lead-thread" aria-label={S.crew.leadThread}>
          <Text as="h3" variant="label">{S.crew.leadThread}</Text>
          {root?.lead_stream
            ? <LiveFeed stream={root.lead_stream} live={f.live} finished={!f.live} taskFrom={S.crew.runAsk} />
            : <Text variant="body-sm" muted>{S.crew.noLeadThread}</Text>}
        </section>
        {target && <RunLeadMessages runId={target.runId} tick={root} />}
      </section>
    );
  };
  const pane = selected === DG_NODE ? dgPane()
    : !root || !picked ? null
    : isWorkerId(picked.id) ? workerPane(picked)
    : picked.kind === "task" || picked.id.startsWith("task:") ? taskPane(picked)
    : picked.kind === "lead" || picked.kind === "run" ? runLeadPane(picked)
    : <RunSummary key={picked.id} scope={picked} f={facts(picked)} />;
  const pickedShown = picked ? statusShown(picked, stalled) : null;
  const tree: CrewNode = { id: DG_NODE, label: S.views.orch, status: "ready", statusLabel: S.crew.dgOversees, children: [toNode(root, stalled)] };

  const steerProject = (target ? projectOf(target.slug) : null) ?? hereName;
  const steer = steerProject && target ? { project: steerProject, run: run?.title ?? target.slug } : null;
  return (
    <SteerScopeContext.Provider value={steer}>
    <div className="v-screen v-crew">
      {head(run?.title)}
      {provider}
      {err && <div role="alert" className="v-crew__err"><Text variant="body-sm">{S.crew.failed} {err}</Text></div>}
      <div className="v-crew__body">
        <div className="v-crew__tree">
          {root && openIds && (
            <CrewTree label={S.crew.treeLabel} nodes={[tree]} selected={selected} onSelect={setSelected} defaultOpen={[DG_NODE, ...openIds]} />
          )}
        </div>
        {pane}
      </div>
      <ActionBar label={S.crew.barLabel}
        context={selected === DG_NODE ? <span>{S.views.orch}</span> : picked && pickedShown ? <span>{`${picked.role ?? titleOf(picked)}, ${pickedShown.label}`}</span> : undefined} />
    </div>
    </SteerScopeContext.Provider>
  );
}
