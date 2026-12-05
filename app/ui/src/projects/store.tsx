// The shell's one copy of the project view. It reads today's commands through the adapter; when the core serves
// `project_state` (ADR-15 §3.3), `load` calls that instead and the components keep reading `useProjects()`.
// Idle cost: one read at start and one per `changed` burst. It polls only while a run is live and the window is visible
// (the crew and the inbox change without events), the same 2 s the Crew screen already uses.
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import { S } from "../../strings";
import type { StatusKey } from "../../strings";
import { api, isIpcError } from "../ipc";
import { forgetRead, ownedRead } from "../reads";
import type { Campaign, CrewNodeDto, InboxItem } from "../ipc";
import { problemDetail } from "../screens/states";
import { parseWorkerProvider } from "../workerProvider";
import { groupProjects, normRoot, summarize } from "./adapter";
import { onChangedPaced, usePoll } from "./poll";
import type { ProjectIndex } from "./adapter";
import type { ActiveCrew, Project, ProjectId, ProjectSummary, WorkerRow } from "./contract";

const POLL_MS = 2000;
const EVENT_MIN_GAP_MS = 500;

export type ProjectsView = {
  state: "loading" | "ok" | "error";
  error: string;
  /** The error was a core that never answered, not an error the core returned (the same test Home uses). */
  down: boolean;
  projects: Project[];
  byCampaign: Record<string, ProjectId>;
  /** The run id of each campaign this app started (`resume_targets`), for the Director-General's commands. */
  runIds: Record<string, string>;
  campaigns: Campaign[];
  inbox: InboxItem[];
  /** The inbox read failed this time: `inbox` is empty because it is unknown, not because nothing waits. */
  inboxFailed: boolean;
  /** The core's full pending total; `inbox` is cut at 200, so the badge uses this. */
  inboxCount: number;
  /** The core's total without `run_proposal` items: what the Inbox badge counts. `inboxCount` stays the "needs you" total.
   * null when the core did not send a usable one (an older core): the badge then counts the list it has. */
  inboxCampaignCount: number | null;
  /** One crew per live run, keyed by project and run id, ordered by run id (ADR-15 D5a: a project runs many at once). */
  crews: ActiveCrew[];
  /** How many runs the core says are live, across every project. */
  runs: number;
  /** The run ids the core says are live: a screen polls its run only while it is one of these. */
  liveRuns: string[];
  /** Each live run's own terminal stream (`run-<session>`, where Take over acts, P-01) and campaign, by run id. */
  liveRunInfo?: Record<string, { stream: string; campaign: string; provider?: "codex" }>;
  /** The campaigns a process of this app runs now; null or absent when that could not be read. */
  liveCampaigns?: string[] | null;
  /** The project ids the core pinned on the live runs (`active_runs[].project`): a run with no resume target (Codex) is
   * still known by its project. A removal checks these before the campaign mapping. */
  liveProjects?: string[];
  /** A folder placeholder's registered owner, when the core says its folder belongs to one (a linked worktree). */
  canonical?: Record<ProjectId, ProjectId>;
  summaries: Map<ProjectId, ProjectSummary>;
  reload: () => void;
};

const STATUSES = new Set<string>(["pending", "ready", "claimed", "in_progress", "done", "blocked", "question", "failed"]);
const statusOf = (s: string): StatusKey => (STATUSES.has(s) ? (s as StatusKey) : "unknown");

/** The workers of a crew tree, each with the title of the task it is under. */
export function workersOf(root: CrewNodeDto): WorkerRow[] {
  const out: WorkerRow[] = [];
  const walk = (n: CrewNodeDto, task: string) => {
    if (n.id.startsWith("agent:")) {
      const status = statusOf(n.status);
      out.push({ id: n.id.slice("agent:".length), name: n.role ?? n.title, status, statusLabel: S.status[status], task, provider: parseWorkerProvider(n.provider) });
    }
    for (const c of n.children) walk(c, n.kind === "task" ? n.title : task);
  };
  walk(root, "");
  return out;
}

/** The live crews of one project, newest run first (run ids are `YYYYMMDD-HHMM`, so they sort by time). */
export function crewsOf(crews: ActiveCrew[], project: ProjectId | null | undefined): ActiveCrew[] {
  return project ? crews.filter((c) => c.project === project).sort((a, b) => (a.runId < b.runId ? 1 : a.runId > b.runId ? -1 : 0)) : [];
}

const MAX_OWNER_READS = 24;
/** The store project that owns each recorded folder that is not exactly a registered project's folder. `ownerCache`
 * keeps answers for as long as the project list (ids and removed flags) is the same, so a poll asks nothing again. */
async function ownersOf(ownerCache: Map<string, string | null>, campaigns: Campaign[], targets: Record<string, { cwd?: unknown }>, store: { id: string; root: string; archived?: unknown }[]): Promise<Record<string, string>> {
  const own = new Set((store ?? []).map((p) => normRoot(p.root)));
  const sig = (store ?? []).map((p) => `${p.id}:${p.archived ? 1 : 0}`).join(",");
  const roots = new Set<string>();
  for (const c of campaigns) {
    const cwd = targets?.[c.slug]?.cwd;
    if (typeof cwd === "string" && cwd.trim() && !own.has(normRoot(cwd))) roots.add(normRoot(cwd));
  }
  const out: Record<string, string> = {};
  await Promise.all([...roots].slice(0, MAX_OWNER_READS).map(async (root) => {
    const key = `${sig}|${root}`;
    let id = ownerCache.get(key);
    if (id === undefined) {
      try { const r = await api.projectForFolder(root); id = typeof r?.project_id === "string" ? r.project_id : null; } catch { return; }
      ownerCache.set(key, id);
    }
    if (id && id !== "p_unsorted") out[root] = id;
  }));
  return out;
}

const EMPTY: ProjectIndex = { projects: [], byCampaign: {} };
const Ctx = createContext<ProjectsView>({
  state: "loading", error: "", down: false, ...EMPTY, runIds: {}, campaigns: [], inbox: [], inboxCount: 0, inboxCampaignCount: null, inboxFailed: false, crews: [], runs: 0, liveRuns: [], summaries: new Map(), reload: () => {},
});

export function ProjectsProvider({ children }: { children: ReactNode }) {
  const [data, setData] = useState<Omit<ProjectsView, "reload">>({ state: "loading", error: "", down: false, ...EMPTY, runIds: {}, campaigns: [], inbox: [], inboxCount: 0, inboxCampaignCount: null, inboxFailed: false, crews: [], runs: 0, liveRuns: [], summaries: new Map() });
  const seq = useRef(0);
  const ownerCache = useRef(new Map<string, string | null>());

  const load = useCallback(() => {
    const mine = ++seq.current;
    void (async () => {
      // Campaigns and their folders decide the projects; without either, saying "no projects" would be wrong.
      const [camps, targets, active, inbox, store] = await Promise.allSettled([
        ownedRead("list_campaigns", () => api.listCampaigns()), ownedRead("resume_targets", () => api.resumeTargets()),
        ownedRead("active_runs", () => api.activeRuns()), ownedRead("inbox", () => api.inbox()), ownedRead("project_list", () => api.projectList(true)),
      ]);
      if (mine !== seq.current) return;
      if (camps.status === "rejected" || targets.status === "rejected") {
        const e = camps.status === "rejected" ? camps.reason : (targets as PromiseRejectedResult).reason;
        // A successful inbox read is still the newest answer: the Board shares it, so it must not keep an older one.
        const fresh = inbox.status === "fulfilled" && Array.isArray(inbox.value?.items)
          ? { inbox: inbox.value.items, inboxFailed: false, inboxCount: Number.isSafeInteger(inbox.value.count) && inbox.value.count >= inbox.value.items.length ? inbox.value.count : inbox.value.items.length }
          : {};
        setData((d) => ({ ...d, ...fresh, state: "error", error: problemDetail(e), down: !isIpcError(e) }));
        return;
      }
      const campaigns = Array.isArray(camps.value?.campaigns) ? camps.value.campaigns : [];
      const tmap = targets.value?.targets ?? {};
      // The core's project store (#77) gives registered projects their T1 ids; an older core, or a failed read, leaves
      // every project as a folder placeholder, exactly as before.
      const registered = store.status === "fulfilled" && Array.isArray(store.value?.projects) ? store.value.projects : [];
      // `project_list(true)` also returns the projects the person removed (archived): they are never shown again, and
      // neither are the runs recorded in their folders (a removed project must not return as a folder placeholder).
      // Who owns each recorded folder that is no project's own folder: a linked worktree of a registered (or removed)
      // repository belongs to it. Read only; a folder the core cannot answer for stays a placeholder.
      const owners = await ownersOf(ownerCache.current, campaigns, tmap, registered);
      if (mine !== seq.current) return;
      const index = groupProjects(campaigns, tmap, registered, owners);
      const liveProjects = active.status === "fulfilled" && Array.isArray(active.value?.runs)
        ? (active.value.runs as { project?: unknown }[]).map((r) => r.project).filter((p): p is string => typeof p === "string")
        : [];
      const shown = campaigns.filter((c) => c.slug in index.byCampaign);
      const runIds: Record<string, string> = {};
      for (const [slug, t] of Object.entries(tmap)) if (t && typeof t.run_id === "string") runIds[slug] = t.run_id;
      // The inbox and the live run add urgency; if they fail the projects still show, without those marks.
      const items = inbox.status === "fulfilled" && Array.isArray(inbox.value?.items) ? inbox.value.items : [];
      // Every live run gets its own crew (ADR-15 D5a): a project may run several, so none is dropped for another.
      // Each is keyed by its project and run id; a run listed twice is read once.
      const seen = new Set<string>();
      const live = (active.status === "fulfilled" && Array.isArray(active.value?.runs) ? active.value.runs as { run_id?: unknown; campaign?: unknown }[] : [])
        .filter((r): r is { run_id: string; campaign: string; project?: unknown } => typeof r.run_id === "string" && typeof r.campaign === "string")
        .filter((r) => !seen.has(r.run_id) && !!seen.add(r.run_id));
      const crews: ActiveCrew[] = await Promise.all(live.map(async (r): Promise<ActiveCrew> => {
        // The campaign's project as the index places it; else the project the core pinned the run to at launch.
        const pinned = typeof r.project === "string" && index.projects.some((p) => p.id === r.project) ? r.project as ProjectId : undefined;
        const key = { project: index.byCampaign[r.campaign] ?? pinned, campaign: r.campaign, runId: r.run_id };
        try {
          const root = await api.crew(r.campaign, r.run_id);
          return { ...key, workers: root && Array.isArray(root.children) ? workersOf(root) : [] };
        } catch {
          return { ...key, workers: [] };
        }
      }));
      crews.sort((a, b) => (a.runId < b.runId ? -1 : a.runId > b.runId ? 1 : 0));
      // A newer load started while the crews were asked for: whatever this one learned (answer or failure) is stale.
      if (mine !== seq.current) return;
      const runs = active.status === "fulfilled" && Array.isArray(active.value?.runs) ? active.value.runs.length : 0;
      const liveRuns = active.status === "fulfilled" && Array.isArray(active.value?.runs)
        ? (active.value.runs as { run_id?: unknown }[]).map((r) => r.run_id).filter((r): r is string => typeof r === "string")
        : [];
      const liveRunInfo: NonNullable<ProjectsView["liveRunInfo"]> = {};
      if (active.status === "fulfilled" && Array.isArray(active.value?.runs)) {
        for (const r of active.value.runs as { run_id?: unknown; stream?: unknown; campaign?: unknown; provider?: unknown }[]) {
          if (typeof r.run_id === "string" && typeof r.stream === "string" && r.stream.startsWith("run-")) {
            liveRunInfo[r.run_id] = { stream: r.stream, campaign: typeof r.campaign === "string" ? r.campaign : "", provider: r.provider === "codex" ? "codex" : undefined };
          }
        }
      }
      // The campaigns a process of this app runs now; null when that could not be read (then nothing reads Stalled).
      const liveCampaigns = active.status === "fulfilled" && Array.isArray(active.value?.runs)
        ? (active.value.runs as { campaign?: unknown }[]).map((r) => r.campaign).filter((c): c is string => typeof c === "string")
        : null;
      // The core's campaign-only total when it is sane (a whole number, at least what the list shows, at most the total);
      // else null: an older core sent none, and the badge must not mistake the cut list for the total.
      const listed = items.filter((i) => i.kind !== "run_proposal").length;
      const cc = inbox.status === "fulfilled" ? inbox.value?.campaign_count : undefined;
      const campaignCount = typeof cc === "number" && Number.isSafeInteger(cc) && cc >= listed && cc <= (inbox.status === "fulfilled" ? inbox.value.count : listed) ? cc : null;
      setData({ state: "ok", error: "", down: false, ...index, runIds, campaigns: shown, inbox: items, inboxCount: inbox.status === "fulfilled" && Number.isSafeInteger(inbox.value?.count) && inbox.value.count >= items.length ? inbox.value.count : items.length, inboxCampaignCount: campaignCount, inboxFailed: inbox.status === "rejected", crews, runs, liveRuns, liveRunInfo, liveCampaigns, liveProjects, summaries: summarize(index, shown, items, crews) });
    })();
  }, []);

  useEffect(load, [load]);
  const live = data.crews.length > 0;
  // Paced, and held back while the window is hidden (one read on showing).
  useEffect(() => onChangedPaced(EVENT_MIN_GAP_MS, load, () => {
    // The core says something moved: a read already in flight started before that and must not be joined.
    forgetRead();
    return true;
  }), [load]);
  usePoll(load, POLL_MS, live);

  const view = useMemo(() => ({ ...data, reload: load }), [data, load]);
  return <Ctx.Provider value={view}>{children}</Ctx.Provider>;
}

export const useProjects = () => useContext(Ctx);
