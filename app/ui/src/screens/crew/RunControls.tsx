// The human's run-level controls (P-01, P-03): Stop run, and the run's own terminal with Take over. Each is a click in
// the main window; the core commands behind them are granted to the main window only, and nothing an agent or the
// Director-General sends can press them.
import { useEffect, useRef, useState } from "react";
import { AlertDialog, Button } from "../../../components/ui/base";
import { S } from "../../../strings";
import { api, errorText, newActionId } from "../../ipc";
import { useProjects } from "../../projects/store";
import { StreamTab } from "./StreamTab";

/** A run's terminal stream and whether it waits on a Claude Code prompt, from the store's live runs and inbox. */
export function useRunTerminal(runId: string | undefined): { stream: string; live: boolean; waiting: boolean } | null {
  const P = useProjects();
  if (!runId) return null;
  const live = P.liveRunInfo?.[runId]?.stream;
  const prompt = P.inbox.find((i) => i.kind === "prompt" && i.run_id === runId);
  const stream = live ?? prompt?.stream;
  return stream ? { stream, live: !!live, waiting: !!prompt } : null;
}

/** Stop run, behind a dialog that names the run and says what stopping leaves behind. */
export function StopRunButton({ runId, onStopped }: { runId: string; onStopped?: () => void }) {
  const C = S.control;
  const P = useProjects();
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  if (!P.liveRuns.includes(runId)) return null;
  const stop = () => {
    setAsking(false);
    setBusy(true);
    setNote("");
    void api.stopRun(runId).then(
      () => { setNote(C.stopRunDone); P.reload(); onStopped?.(); },
      (e) => setNote(C.stopRunFailed(errorText(e))),
    ).finally(() => setBusy(false));
  };
  return (
    <span className="v-runstop">
      <Button size="sm" variant="danger" busy={busy} onClick={() => setAsking(true)}>{busy ? C.stopping : C.stopRun}</Button>
      {note && <span role="status" className="v-runstop__note">{note}</span>}
      <AlertDialog open={asking} title={C.stopRunTitle} confirmLabel={C.stopRun} destructive onConfirm={stop} onCancel={() => setAsking(false)}>
        <p>{C.stopRunBody(runId)}</p>
      </AlertDialog>
    </span>
  );
}

/**
 * Stop worker and Resume worker for a classic worker (P-03). Stop is a guarded receipt (`act_stop_worker`) behind a dialog
 * that names the worker and its task, with the round the human saw as the generation, so a worker replaced since is not
 * stopped by mistake. Resume lifts the human's own stop. `stopped` comes from the crew tree's overlay.
 */
export function WorkerStopControls({ worker, name, task, round, stopped, live, projectId }: {
  worker: string; name: string; task: string; round: number | null; stopped: boolean; live: boolean; projectId: string | null;
}) {
  const C = S.control;
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  // What the human did here, until the next crew read shows it (the overlay lags a step).
  const [mine, setMine] = useState<"stopped" | "resumed" | null>(null);
  const isStopped = mine === "stopped" || (stopped && mine !== "resumed");
  if (!live) return null;
  const stop = () => {
    setAsking(false);
    setBusy(true);
    setNote("");
    const env = { action_id: newActionId(), project_id: projectId ?? "global", expect_generation: round };
    void api.actStopWorker(env, worker).then(
      (r) => {
        const ok = !r.error && (r.receipt?.state === "done" || r.receipt?.state === "accepted");
        if (ok) setMine("stopped");
        setNote(ok ? C.stopWorkerDone : C.stopWorkerFailed(r.error ? errorText(r.error) : r.receipt?.detail ?? r.receipt?.reason ?? r.receipt?.state ?? ""));
      },
      (e) => setNote(C.stopWorkerFailed(errorText(e))),
    ).finally(() => setBusy(false));
  };
  const resume = () => {
    setBusy(true);
    setNote("");
    void api.resumeWorker(worker).then(
      () => { setMine("resumed"); setNote(C.resumed); },
      (e) => setNote(C.resumeFailed(errorText(e))),
    ).finally(() => setBusy(false));
  };
  return (
    <span className="v-runstop">
      {isStopped
        ? <Button size="sm" variant="secondary" busy={busy} onClick={resume}>{C.resumeWorker}</Button>
        : <Button size="sm" variant="danger" busy={busy} onClick={() => setAsking(true)}>{C.stopWorker}</Button>}
      {note && <span role="status" className="v-runstop__note">{note}</span>}
      <AlertDialog open={asking} title={C.stopWorkerTitle} confirmLabel={C.stopWorker} destructive onConfirm={stop} onCancel={() => setAsking(false)}>
        <p>{task ? C.stopWorkerBody(name, task) : C.stopWorkerNoTask(name)}</p>
      </AlertDialog>
    </span>
  );
}

/**
 * The run's own terminal (the Claude Code session that leads it), with Take over. `focusIt` (the inbox's "waiting on a
 * prompt" item opened it) scrolls it into view and puts the keyboard on Take over, never on the terminal itself: keys
 * reach the run only after that click.
 */
export function RunTerminal({ runId, focusIt = false }: { runId: string | undefined; focusIt?: boolean }) {
  const t = useRunTerminal(runId);
  const box = useRef<HTMLDivElement>(null);
  const done = useRef("");
  const ready = !!t;
  useEffect(() => {
    if (!focusIt || !ready || done.current === runId) return;
    done.current = runId ?? "";
    box.current?.scrollIntoView?.({ block: "nearest" });
    box.current?.querySelector<HTMLElement>(".v-takeover button")?.focus();
  }, [focusIt, ready, runId]);
  if (!t) return null;
  return (
    <div ref={box} className="v-runterm">
      <StreamTab key={t.stream} stream={t.stream} live={t.live} takeOver={{ waiting: t.waiting }} />
    </div>
  );
}
