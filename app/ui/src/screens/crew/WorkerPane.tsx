import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import { LiveFeed } from "./LiveFeed";
import { Composer } from "../orch/Composer";
import { stepFile } from "./chat";
import type { StepFile, WorktreeDiff } from "./chat";
import { sentStore, useSent } from "./sentStore";
import { AlertDialog, Button, Section, StatusDot, Text } from "../../../components/ui/base";
import type { StatusKey } from "../../../strings";
import { DiffView, Tabs } from "../../../components/ui/desktop";
import { S } from "../../../strings";
import { api, errorText, newActionId } from "../../ipc";
import { unsavedText, useCloseout } from "../../projects/closeout";
import { useCurrentProject } from "../../projects/current";
import { onChangedPaced, usePoll } from "../../projects/poll";
import { useProjects } from "../../projects/store";
import type { CrewNodeDto, Json, WorktreeInfo } from "../../ipc";
import { StreamTab } from "./StreamTab";
import { WorkerStopControls } from "./RunControls";

/** A classic worker's round from its crew title ("round 2"): the generation a Stop must still find. Null when unknown. */
export const roundOfTitle = (title: string): number | null => {
  const m = /^round (\d+)$/.exec(title);
  return m ? Number(m[1]) : null;
};
import { DiffCount, ProviderLine } from "../ProviderLine";
import { parseWorkerDiff, parseWorkerProvider } from "../../workerProvider";

type TabId = "live" | "stream" | "diff" | "task" | "worktree";

/** The task graph id (`<run>.<tid>`) of a worker whose crew-tree parent is the task group `task:<tid>`; null for any other worker. */
export function taskGraphId(runId: string, taskLocalId: string | null): string | null {
  return taskLocalId ? `${runId}.${taskLocalId}` : null;
}

const asList = (v: unknown): string[] => (Array.isArray(v) ? v.map((x) => (typeof x === "string" ? x : JSON.stringify(x))) : []);

function Copy({ what, text }: { what: string; text: string }) {
  // The clipboard only: nothing here opens, runs or reveals the path.
  return <Button size="sm" variant="ghost" onClick={() => void navigator.clipboard?.writeText(text)}>{S.crew.copy(what)}</Button>;
}

function DiffTab({ info }: { info: WorktreeInfo }) {
  const [r, setR] = useState<{ diff: string; code: number | null; truncated: boolean; timed_out: boolean; untracked?: string[]; untracked_truncated?: boolean } | { err: string } | null>(null);
  useEffect(() => {
    let live = true;
    if (!info.base) { setR({ err: S.crew.noBase }); return; }
    api.diff(info.worktree, info.base).then((d) => live && setR(d), (e) => live && setR({ err: errorText(e) }));
    return () => { live = false; };
  }, [info]);
  if (!r) return <Text variant="body-sm" muted>{S.crew.loading}</Text>;
  if ("err" in r) return <div role="alert"><Text variant="body-sm">{r.err}</Text></div>;
  if (r.timed_out) return <div role="alert"><Text variant="body-sm">{S.crew.diffTimedOut}</Text></div>;
  if (r.code !== 0) return <div role="alert"><Text variant="body-sm">{S.crew.diffFailed(r.code)}</Text></div>;
  return (
    <>
      {r.truncated && <Text variant="body-sm">{S.crew.diffTruncated}</Text>}
      {r.diff.trim() === "" && !r.untracked?.length ? <Text variant="body-sm" muted>{S.crew.noChanges}</Text> : r.diff.trim() !== "" && <DiffView diff={r.diff} />}
      {!!r.untracked?.length && (
        <div role="group" aria-label={S.crew.untracked}>
          <Text variant="body-sm">{S.crew.untracked}</Text>
          <ul>{r.untracked.map((f) => (<li key={f}><code>{f}</code></li>))}</ul>
          {r.untracked_truncated && <Text variant="body-sm" muted>{S.crew.untrackedMore}</Text>}
        </div>
      )}
    </>
  );
}

type TaskState = Json | "none" | { err: string } | null;

function TaskTab({ t }: { t: TaskState }) {
  if (!t) return <Text variant="body-sm" muted>{S.crew.loading}</Text>;
  if (t === "none") return <Text variant="body-sm" muted>{S.crew.noTask}</Text>;
  if ("err" in t) return <div role="alert"><Text variant="body-sm">{String(t.err)}</Text></div>;
  const report = t.report as { status?: string; summary?: string } | undefined;
  const rows: [string, string][] = [
    [S.crew.owner, String(t.owner_agent ?? "")],
    [S.crew.deps, asList(t.deps).join(", ")],
    [S.crew.files, asList(t.files).join(", ")],
    [S.crew.acceptance, asList(t.acceptance).join("; ")],
    [S.crew.attempts, String(t.attempts ?? "")],
    [S.crew.lastReport, report ? [report.status, report.summary].filter(Boolean).join(": ") : ""],
  ];
  return (
    <dl className="v-crew__facts" role="group" aria-label={S.crew.taskFacts}>
      <dt>{S.crew.taskTitle}</dt><dd>{String(t.title ?? "")}</dd>
      {rows.map(([k, v]) => (<><dt key={`k${k}`}>{k}</dt><dd key={`v${k}`}>{v}</dd></>))}
    </dl>
  );
}

function WorktreeTab({ info }: { info: WorktreeInfo | null | undefined }) {
  if (info === undefined) return <Text variant="body-sm" muted>{S.crew.loading}</Text>;
  if (info === null) return <Text variant="body-sm" muted>{S.crew.noWorktree}</Text>;
  return (
    <dl className="v-crew__facts" role="group" aria-label={S.crew.worktreeFacts}>
      <dt>{S.crew.worktreePath}</dt><dd>{info.worktree} <Copy what={S.crew.worktreePath} text={info.worktree} /></dd>
      <dt>{S.crew.branch}</dt><dd>{info.branch ?? ""} {info.branch && <Copy what={S.crew.branch} text={info.branch} />}</dd>
      <dt>{S.crew.baseCommit}</dt><dd>{info.base ?? ""} {info.base && <Copy what={S.crew.baseCommit} text={info.base} />}</dd>
    </dl>
  );
}

const STATUS_KEYS = ["pending", "ready", "claimed", "in_progress", "done", "blocked", "question", "failed", "unknown"] as const;
const WORKTREE_RETRY_MS = 3000;
/** Steps opened within this long of each other share one diff read of the worktree. */
const DIFF_CACHE_MS = 5000;
const L = S.crew.live;

/**
 * The message box under a worker's chat. A message goes through the core's steering path (the control service queues
 * it; the worker's control hook hands it over on its next tool call, wrapped with the session's steering nonce), the
 * same path the Lead's message tool uses: there is no second channel. The thread shows where each one is.
 */
export function WorkerComposer({ worker, name, off }: { worker: string; name: string; off: string }) {
  const [sending, setSending] = useState(false);
  const [err, setErr] = useState("");
  const [said, setSaid] = useState("");
  const send = useCallback(async (raw: string, redirect: boolean): Promise<boolean> => {
    const text = raw.trim();
    if (!text) return false;
    const key = newActionId();
    sentStore.add(worker, { key, id: "", text, redirect, state: "sending" });
    setSending(true);
    setErr("");
    try {
      const r = await (redirect ? api.controlRedirect : api.controlMessage)(worker, text);
      const id = typeof r.action_id === "string" ? r.action_id : "";
      sentStore.update(worker, key, r.state === "refused" ? { id, state: "failed" } : { id, state: "sent" });
      setSaid(L.announceSent);
      return true;
    } catch (e) {
      const why = errorText(e);
      sentStore.update(worker, key, { state: "failed", error: why });
      setErr(why);
      return true; // the text stays in the thread, with why it was not sent
    } finally {
      setSending(false);
    }
  }, [worker]);
  const onSend = useCallback((t: string) => send(t, false), [send]);
  const alt = useMemo(() => ({ label: L.redirect, onSend: (t: string) => send(t, true) }), [send]);
  return (
    <>
      <Composer id={`ask-${worker.replace(/[^A-Za-z0-9_-]/g, "-")}`} label={L.ask(name)} placeholder={L.askPlaceholder}
        available={!off} canAsk={!off && !sending} sending={sending} askErr={err} offReason={off} onSend={onSend} alt={alt} />
      <p className="v-sr" role="status" aria-live="polite">{said}</p>
    </>
  );
}
/** Same cadence as the Crew screen's own refresh. */
const TASK_POLL_MS = 2000;
/** Changed events arrive in bursts; one task read per gap is enough. */
const TASK_EVENT_GAP_MS = 500;

/**
 * One worker: header (task, worktree, branch) and the Live / Raw output / Diff / Task / Worktree tabs. Live, the agent's
 * messages and steps as they arrive, is open first. `shape` overrides the dot (a stalled worker), `banner` sits under the
 * header (the stall notice), and `onActivity` hears when the worker's stream grows.
 */
export function WorkerPane({ node, slug, runId, taskLocalId, status, shape: shapeOverride, banner, onActivity }: { node: CrewNodeDto; slug: string; runId: string; taskLocalId: string | null; status: string; shape?: StatusKey; banner?: ReactNode; onActivity?: (at: number) => void }) {
  const agent = node.id.slice("agent:".length);
  const sent = useSent(node.id);
  const onSeen = useCallback((ids: string[]) => sentStore.markSeen(node.id, ids), [node.id]);
  const wp = parseWorkerProvider(node.provider);
  const wd = parseWorkerDiff(node.diff);
  const [tab, setTab] = useState<TabId>("live");
  const [info, setInfo] = useState<WorktreeInfo | null | undefined>(undefined);
  const [task, setTask] = useState<TaskState>(null);
  const taskId = taskGraphId(runId, taskLocalId);
  const taskRead = useRef<() => void>(() => {});

  // A worker can exist before its transcript names a cwd, so the first answer may be "no crew worktree". Keep asking
  // while its run is live and the window shows; otherwise it is asked once more per status change.
  const finished = status === "done" || status === "failed";
  const runLive = useProjects().liveRuns.includes(runId);
  const askInfo = useRef<() => void>(() => {});
  useEffect(() => {
    let live = true;
    const ask = () => api.worktreeInfo(agent).then((i) => live && setInfo(i), () => live && setInfo(null));
    void ask();
    askInfo.current = () => void ask();
    return () => { live = false; askInfo.current = () => {}; };
  }, [agent, finished]);
  usePoll(() => askInfo.current(), WORKTREE_RETRY_MS, runLive && !finished && info === null);
  // One task read shared by the header and the Task tab, repeated on the crew's own cadence so attempts and the last
  // report follow tasks.json while this worker stays selected.
  useEffect(() => {
    let live = true;
    if (!taskId) { setTask("none"); return; }
    const read = () => api.task(slug, taskId).then(
      (r) => live && setTask((r.task as Json) ?? "none"),
      (e) => live && setTask(typeof e === "object" && e && (e as { error?: string }).error === "task_not_found" ? "none" : { err: errorText(e) }),
    );
    void read();
    taskRead.current = () => void read();
    return () => { live = false; taskRead.current = () => {}; };
  }, [slug, taskId]);
  // Re-read on the crew's cadence only while this run is live and the window shows (nothing runs at rest).
  usePoll(() => taskRead.current(), TASK_POLL_MS, runLive && !!taskId);
  // The poll stops when the run does, so a report written after its last tick would never be read: read once more when
  // the run ends, and whenever the worker's status moves (the crew re-reads the tree on every event and on its poll).
  const seenTask = useRef({ runLive, status });
  useEffect(() => {
    const was = seenTask.current;
    seenTask.current = { runLive, status };
    if ((was.runLive && !runLive) || was.status !== status) taskRead.current();
  }, [runLive, status]);
  // A `changed` event at rest can carry the task's last write: read it, at most once per gap, trailing included.
  // Hidden: held back, one read on showing.
  useEffect(() => (taskId ? onChangedPaced(TASK_EVENT_GAP_MS, () => taskRead.current()) : undefined), [taskId]);
  // A finished worker with work that exists only in its worktree: shown with the exact counts, and the one way to close it.
  const closeout = useCloseout(slug, runId);
  const { project } = useCurrentProject();
  const co = closeout.rows.get(agent);
  const [confirming, setConfirming] = useState(false);
  const [closeMsg, setCloseMsg] = useState("");
  const closeAnyway = () => {
    setConfirming(false);
    if (!co || !project) return;
    const confirmed = { changedFiles: co.changed_files ?? 0, unpushedCommits: co.unpushed_commits ?? 0, busyTerminals: co.busy_terminals ?? 0, noUpstream: co.no_upstream ?? false };
    void api.actCloseWorker({ action_id: newActionId(), project_id: project.id, expect_generation: null }, agent, confirmed).then(
      (r) => {
        const e = r.error as { error?: string; changed_files?: number; unpushed_commits?: number; no_upstream?: boolean; busy_terminals?: number } | undefined;
        setCloseMsg(r.receipt?.state === "done" && !e ? "" : e?.error === "unsaved_work_changed" ? S.closeout.changed(unsavedText(e)) : S.closeout.notDone);
      },
      () => setCloseMsg(S.closeout.notDone),
    ).finally(closeout.reload);
  };
  const taskObj = task && task !== "none" && !("err" in task) ? task : null;

  const shape = shapeOverride ?? ((STATUS_KEYS as readonly string[]).includes(node.status) ? (node.status as StatusKey) : "unknown");

  // The chat's file changes: one diff read of the worktree per opened step (a short cache serves several opened at once).
  const diffCache = useRef<{ at: number; p: Promise<WorktreeDiff> } | null>(null);
  useEffect(() => { diffCache.current = null; }, [info]);
  const diffOf = useCallback((path: string): Promise<StepFile> => {
    if (!info?.base) return Promise.resolve({ kind: "none" });
    const now = Date.now();
    if (!diffCache.current || now - diffCache.current.at > DIFF_CACHE_MS) {
      // A failed or timed-out read is an error, never "no change".
      const p = api.diff(info.worktree, info.base).then((d) => {
        if (d.code !== 0 || d.timed_out) throw { error: "diff_failed", detail: S.crew.live.diffFailed };
        return d;
      });
      diffCache.current = { at: now, p };
    }
    return diffCache.current.p.then((d) => stepFile(d, path, info.worktree));
  }, [info]);
  const nodeFinished = node.status === "done" || node.status === "failed";
  const chat = (
    <div className="v-chat">
      <LiveFeed stream={`w-${agent}`} live={runLive} onActivity={onActivity} sent={sent} onSeen={onSeen} finished={nodeFinished || !runLive} diffOf={info?.base ? diffOf : undefined} />
      <WorkerComposer worker={node.id} name={node.role ?? node.title} off={!runLive ? L.offRunEnded : nodeFinished ? L.offFinished : !taskId ? L.offNoTask : ""} />
    </div>
  );

  return (
    <>
      <section className="v-crew__pane" aria-label={S.crew.header}>
        <div className="v-crew__panehead">
          <Text as="h2" variant="headline-md">{node.role ?? node.title}</Text>
          <StatusDot status={shape} label={status} />
          {wp && <ProviderLine p={wp} live />}
          {wd && <DiffCount d={wd} />}
          <span className="v-crew__task">{taskId ? `${taskId}${taskObj?.title ? ` ${String(taskObj.title)}` : ""}` : S.crew.noTask}</span>
          <WorkerStopControls worker={agent} name={node.role ?? node.title} task={taskObj?.title ? `${taskLocalId ?? ""} ${String(taskObj.title)}`.trim() : taskLocalId ?? ""}
            round={roundOfTitle(node.title)} stopped={Array.isArray(node.overlays) && node.overlays.includes("stopped by the human")} live={runLive && !nodeFinished} projectId={project?.id ?? null} />
        </div>
        {banner}
        {co?.state === "closed" && <p className="v-closeout" role="status">{S.closeout.closedHint}</p>}
        {(co?.state === "unsaved_work" || co?.state === "terminal_busy") && (
          <div className="v-closeout v-closeout--warn" role="group" aria-label={S.closeout.unsaved}>
            <p>{S.closeout.hasUnsaved(unsavedText(co))}</p>
            <Button size="sm" variant="danger" onClick={() => setConfirming(true)}>{S.closeout.closeAnyway}</Button>
          </div>
        )}
        {closeMsg && <p className="v-closeout" role="alert">{closeMsg}</p>}
        <AlertDialog open={confirming} title={S.closeout.confirmTitle} confirmLabel={S.closeout.confirm} destructive onConfirm={closeAnyway} onCancel={() => setConfirming(false)}>
          <p>{co ? S.closeout.confirmBody(unsavedText(co)) : ""}</p>
        </AlertDialog>
        <Tabs
          label={S.crew.tabsLabel}
          value={tab}
          onChange={setTab}
          tabs={[
            { id: "live", label: S.crew.tabs.live, panel: chat },
            { id: "stream", label: S.crew.tabs.stream, panel: <StreamTab stream={`w-${agent}`} live={runLive} /> },
            { id: "diff", label: S.crew.tabs.diff, panel: info ? <DiffTab info={info} /> : <Text variant="body-sm" muted>{info === null ? S.crew.noWorktree : S.crew.loading}</Text> },
            { id: "task", label: S.crew.tabs.task, panel: <TaskTab t={task} /> },
            { id: "worktree", label: S.crew.tabs.worktree, panel: <WorktreeTab info={info} /> },
          ]}
        />
      </section>
      <aside className="v-crew__aside" aria-label={S.crew.details}>
        <Section title={S.crew.details}>
          <dl className="v-crew__facts" role="group" aria-label={S.crew.header}>
            <dt>{S.crew.role}</dt><dd>{node.role ?? node.title}</dd>
            {node.engine_id && (<><dt>{S.crew.engineId}</dt><dd>{node.engine_id}</dd></>)}
            <dt>{S.crew.task}</dt><dd>{taskId ? `${taskId}${taskObj?.title ? ` ${String(taskObj.title)}` : ""}` : S.crew.noTask}</dd>
            {info && (<>
              <dt>{S.crew.worktreePath}</dt><dd>{info.worktree} <Copy what={S.crew.worktreePath} text={info.worktree} /></dd>
              <dt>{S.crew.branch}</dt><dd>{info.branch ?? ""} {info.branch && <Copy what={S.crew.branch} text={info.branch} />}</dd>
            </>)}
          </dl>
        </Section>
      </aside>
    </>
  );
}
