// The project column (shell B): the project's folder, its Director-General, its workers, and its own sessions by day.
// Only this project's work is listed here (FG-03): other projects are one tab away, never mixed in.
import { useMemo, useState } from "react";
import { Button, Icon, StatusDot } from "../../components/ui/base";
import { S } from "../../strings";
import { sessionsByDay } from "../projects/adapter";
import type { ActiveCrew, Project, WorkerRow } from "../projects/contract";
import { api, newActionId } from "../ipc";
import type { Campaign, CloseFinishedResult } from "../ipc";
import { unsavedText, useCloseouts } from "../projects/closeout";
import type { Route } from "../router";
import { ProviderMark } from "../screens/ProviderLine";

const isActive = (w: WorkerRow) => w.status === "in_progress" || w.status === "claimed" || w.status === "question";

export function ProjectColumn({ project, campaigns, crews, route, onOrch, onWorker, onRunLead, onSession, liveCampaigns = null }: {
  project: Project;
  campaigns: Campaign[];
  /** The campaigns a process of this app runs now (null: not known), so an old "running" run reads Stalled. */
  liveCampaigns?: string[] | null;
  /** Every live run of this project, newest first, each with its own workers (ADR-15 D5a). */
  crews: ActiveCrew[];
  route: Route;
  onOrch: () => void;
  onWorker: (w: WorkerRow, crew: ActiveCrew) => void;
  /** Opens a live run's tree (its Run lead and workers). */
  onRunLead?: (c: ActiveCrew) => void;
  onSession: (slug: string) => void;
}) {
  const [q, setQ] = useState("");
  const liveKey = liveCampaigns ? liveCampaigns.join("\n") : null;
  const days = useMemo(() => {
    const needle = q.trim().toLowerCase();
    const live = liveKey === null ? null : new Set(liveKey ? liveKey.split("\n") : []);
    return sessionsByDay(needle ? campaigns.filter((c) => `${c.goal ?? ""} ${c.slug}`.toLowerCase().includes(needle)) : campaigns, new Date(), live);
  }, [campaigns, q, liveKey]);
  // The newest live run leads the Director-General's card; the others are listed with their workers below.
  const crew = crews[0] ?? null;
  const focus = crew ? campaigns.find((c) => c.slug === crew.campaign) : campaigns[0];
  const all = crews.flatMap((c) => c.workers);
  const live = all.filter(isActive).length;
  const onOrchView = route.screen === "orch";
  const closeout = useCloseouts(crews);
  const [closing, setClosing] = useState(false);
  const [closed, setClosed] = useState<CloseFinishedResult | "failed" | null>(null);
  // Enabled while some finished worker is still open; the core decides what is safe, this only offers the click.
  const anyFinished = [...closeout.rows.values()].some((m) => [...m.values()].some((r) => r.state !== "closed" && r.state !== "working" && r.state !== "waiting_on_you"));
  const many = crews.length > 1;
  const closeFinished = () => {
    if (closing) return;
    setClosing(true);
    void api.actCloseFinished({ action_id: newActionId(), project_id: project.id, expect_generation: null }).then(
      (r) => setClosed(r.result ?? "failed"),
      () => setClosed("failed"),
    ).finally(() => { setClosing(false); closeout.reload(); });
  };
  const nameOf = (id: string, fallback: string) => all.find((w) => w.id === id)?.name ?? (fallback || id);
  const row = (c: ActiveCrew, w: WorkerRow) => {
    const active = route.screen === "worker" && route.params.worker === w.id && (!route.params.id || route.params.id === c.runId);
    const co = closeout.rows.get(c.runId)?.get(w.id);
    const isClosed = co?.state === "closed";
    return (
      <button key={`${c.runId}:${w.id}`} type="button" className={`${active ? "v-w2 is-active" : "v-w2"}${isClosed ? " is-closed" : ""}`} onClick={() => onWorker(w, c)} aria-current={active ? "page" : undefined}>
        <span className="v-w2__a"><span className="v-w2__name">{w.name}</span>
          {isClosed && <span className="v-w2__tag" title={S.closeout.closedHint}>{S.closeout.closed}</span>}
          {(co?.state === "unsaved_work" || co?.state === "terminal_busy") && <span className="v-w2__tag v-w2__tag--warn" title={unsavedText(co)}>{co.state === "unsaved_work" ? S.closeout.unsaved : S.closeout.busyTag}</span>}
          <StatusDot status={w.status} label={w.statusLabel} className="v-w2__s" /></span>
        {/* Two lines at most: the task, and the provider as an icon at the end; its words are in the worker's pane. */}
        <span className="v-w2__b"><span className="v-w2__t">{w.task}</span>{w.provider && <ProviderMark p={w.provider} />}</span>
      </button>
    );
  };

  return (
    <aside className="v-pcol" aria-label={S.column.label(project.name)}>
      {/* A folder path stays on one line, cut with its full text as the tooltip. A project with no folder shows a
          sentence there, and a sentence wraps. */}
      {project.root
        ? <div className="v-pcol__meta" title={project.root}><span className="v-pcol__path">{project.root}</span></div>
        : <p className="v-pcol__meta v-pcol__meta--hint">{S.projects.unsortedHint}</p>}
      {!project.bucket && (
        <button type="button" className={onOrchView ? "v-dg is-active" : "v-dg"} onClick={onOrch} aria-current={onOrchView ? "page" : undefined}>
          <span className="v-dg__t">
            <Icon name="director" />
            <span>{S.views.orch}</span>
            <span className="v-sr">, </span>
            <span className="v-dg__run">{many ? S.column.leadingMany(crews.length) : crew ? S.column.leading(crew.runId) : S.column.noRun}</span>
          </span>
          <span className="v-sr">, </span>
          <span className="v-dg__c">{focus?.goal ?? (crew ? crew.campaign : S.column.waiting)}</span>
          {focus && typeof focus.total === "number" && focus.total > 0 && (
            <span className="v-dg__m">
              <span className="v-meter" role="img" aria-label={S.column.progressLabel(focus.passing ?? 0, focus.total)}>
                <i style={{ width: `${Math.min(100, ((focus.passing ?? 0) / focus.total) * 100)}%` }} />
              </span>
              <span className="v-num">{S.column.progress(focus.passing ?? 0, focus.total)}</span>
            </span>
          )}
        </button>
      )}
      <div className="v-pcol__scroll">
        {!project.bucket && (
          <section aria-labelledby="v-pcol-workers">
            <h2 id="v-pcol-workers" className="v-pcol__h">{S.column.workers}
              {all.length > 0 && <span className="v-pcol__count">{S.column.workersActive(live, all.length)}</span>}
              {all.length > 0 && (
                <Button size="sm" variant="ghost" className="v-pcol__bulk" disabled={closing || !anyFinished} busy={closing} onClick={closeFinished} title={S.closeout.closeFinishedHint}>{S.closeout.closeFinished}</Button>
              )}
            </h2>
            <div role="status" aria-live="polite">
              {closed && (
                <div className="v-closeout">
                  {closed === "failed" ? <p>{S.closeout.notDone}</p> : <>
                    <p>{S.closeout.closedCount(closed.closed.length)}</p>
                    {closed.skipped.length > 0 && (<>
                      <p>{S.closeout.keptCount(closed.skipped.length)}</p>
                      <ul>{closed.skipped.map((k) => (
                        <li key={k.worker}>{S.closeout.kept(nameOf(k.worker, k.label), `${S.closeout.reason[k.reason] ?? k.reason}${k.reason === "unsaved_work" || k.reason === "terminal_busy" ? ` (${unsavedText(k)})` : ""}`)}</li>
                      ))}</ul>
                    </>)}
                  </>}
                  <Button size="sm" variant="ghost" onClick={() => setClosed(null)}>{S.closeout.dismiss}</Button>
                </div>
              )}
            </div>
            {/* One group per live run when there are several, so each worker shows which run it is in (ADR-15 D5a). */}
            {/* The chain of command, top down: the Director-General (above), each live run's Run lead, and that run's
                workers nested under it. */}
            {crews.length > 0 ? crews.map((c) => {
              const leadOn = route.screen === "crew" && (!route.params.id || route.params.id === c.runId);
              return (
                <div key={c.runId} role="group" aria-label={S.column.runGroup(c.runId)} className="v-pcol__run">
                  {many && <div className="v-day" aria-hidden="true"><span>{S.column.runGroup(c.runId)}</span><em>{S.column.workersActive(c.workers.filter(isActive).length, c.workers.length)}</em></div>}
                  {onRunLead && (
                    <button type="button" className={leadOn ? "v-w2 v-w2--lead is-active" : "v-w2 v-w2--lead"} onClick={() => onRunLead(c)} aria-current={leadOn ? "page" : undefined} aria-label={S.column.runLeadLabel(c.runId)}>
                      <span className="v-w2__a"><span className="v-w2__name">{S.column.runLeadRow}</span></span>
                      <span className="v-w2__b"><span className="v-w2__t">{S.column.runGroup(c.runId)}</span></span>
                    </button>
                  )}
                  <div className="v-pcol__nest">
                    {c.workers.length > 0 ? c.workers.map((w) => row(c, w)) : <p className="v-pcol__none">{S.column.noWorkers}</p>}
                  </div>
                </div>
              );
            }) : <p className="v-pcol__none">{S.column.workersHint}</p>}
          </section>
        )}
        <section aria-labelledby="v-pcol-sessions">
          <h2 id="v-pcol-sessions" className="v-pcol__h">{S.column.sessions}{campaigns.length > 0 && <span className="v-pcol__count">{campaigns.length}</span>}</h2>
          {campaigns.length > 4 && (
            <label className="v-pcol__q">
              <Icon name="search" size={12} />
              <input type="search" value={q} onChange={(e) => setQ(e.target.value)} placeholder={S.column.searchSessions(project.name)} aria-label={S.column.searchSessions(project.name)} />
            </label>
          )}
          {campaigns.length === 0 && <p className="v-pcol__none">{S.column.noSessions}</p>}
          {campaigns.length > 0 && days.length === 0 && <p className="v-pcol__none">{S.column.noMatch}</p>}
          {days.map((d) => (
            <div key={d.key} role="group" aria-label={`${d.label}, ${d.summary}`}>
              <div className="v-day" aria-hidden="true"><span>{d.label}</span><em>{d.summary}</em></div>
              {d.items.map((s) => {
                const active = route.screen === "review" && route.params.slug === s.slug;
                return (
                  <button key={s.slug} type="button" className={active ? "v-srow is-active" : "v-srow"} onClick={() => onSession(s.slug)} aria-current={active ? "page" : undefined}
                    title={s.stalled ? S.projects.stalledRow(s.title) : s.title} aria-label={s.stalled ? S.projects.stalledRow(s.title) : undefined}>
                    <StatusDot status={s.dot} className="v-dot-sr" />
                    <span className="v-srow__t">{s.title}</span>
                    <span className="v-srow__time">{s.time}</span>
                  </button>
                );
              })}
            </div>
          ))}
        </section>
      </div>
    </aside>
  );
}
