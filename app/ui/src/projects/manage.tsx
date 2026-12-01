// Rename and Remove for a project, from the tab's menu, the All projects list and Settings. Remove only forgets the
// project in the app's project store (the core archives it); it never touches the folder. A project with a live run is
// refused, and the reason is said. A folder the app only knows from a run (a placeholder) is registered first, so the
// store can hold the change and the project stays gone on the next launch.
import { useState } from "react";
import type { ReactNode } from "react";
import { AlertDialog, Button, Input, Sheet } from "../../components/ui/base";
import { S } from "../../strings";
import { api } from "../ipc";
import { problemDetail } from "../screens/states";
import type { Project } from "./contract";
import type { ProjectsView } from "./store";

export type ProjectAsk = { kind: "rename" | "remove"; project: Project };

/** Both of these kinds of project can be renamed or removed; the Unsorted bucket is not a folder and can only have its tab closed. */
export const manageable = (p: Project) => !p.bucket && !!p.root;

/** The project has a run in progress in this app: the id the core gave, or the folder the run was recorded in. */
export function hasLiveRun(P: Pick<ProjectsView, "summaries" | "liveCampaigns" | "byCampaign"> & Partial<Pick<ProjectsView, "liveProjects">>, id: string): boolean {
  // The project the core pinned on each live run comes first (a run with no resume target, such as a Codex run, has no
  // campaign mapping); the campaign mapping covers a run the core pinned no project on.
  return (P.liveProjects ?? []).includes(id) || !!P.summaries.get(id)?.live || (P.liveCampaigns ?? []).some((c) => P.byCampaign[c] === id);
}

/** The T1 id to send to the core: a registered project's own, else the folder is added first (it is the same folder).
 * A folder the core says belongs to a different project (a linked worktree) is never acted on here: the person confirmed
 * this project, not that one. */
async function registered(p: Project): Promise<{ id: string; rev: number }> {
  if (p.registered) return { id: p.id, rev: p.rev };
  const owner = (await api.projectForFolder(p.root as string)).project_id;
  if (owner && owner !== "p_unsorted") throw { error: "project_missing", detail: S.projects.ownedElsewhere };
  const r = await api.projectAdd(p.root as string);
  return { id: r.project.id, rev: r.project.rev };
}

export function useProjectActions(P: ProjectsView): { ask: (a: ProjectAsk) => void; dialogs: ReactNode } {
  const [req, setReq] = useState<ProjectAsk | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const close = () => { setReq(null); setErr(""); setBusy(false); };
  // A placeholder whose folder the core says belongs to a registered project (a linked worktree) is that project: the
  // dialog, the live-run check and the call all name the project that really changes.
  const ask = (a: ProjectAsk) => {
    const real = P.canonical?.[a.project.id];
    const project = (real && P.projects.find((p) => p.id === real)) || a.project;
    setName(project.name); setErr(""); setReq({ ...a, project });
  };

  const run = (job: (r: { id: string; rev: number }) => Promise<unknown>) => {
    if (!req || busy) return;
    setBusy(true);
    setErr("");
    registered(req.project).then(job).then(
      () => { P.reload(); close(); },
      (e) => { setErr(problemDetail(e) || S.projects.failed); setBusy(false); },
    );
  };

  const p = req?.project;
  const live = !!p && hasLiveRun(P, p.id);
  const trimmed = name.trim();
  return {
    ask,
    // Nothing of a dialog is in the page until one is asked for.
    dialogs: !req ? null : (
      <>
        <Sheet open={req?.kind === "rename"} onClose={close} title={S.projects.renameTitle(p?.name ?? "")}>
          <form onSubmit={(e) => { e.preventDefault(); if (trimmed && trimmed !== p?.name) run((r) => api.projectRename(r.id, trimmed, r.rev)); else if (trimmed) close(); }}>
            <Input label={S.projects.renameLabel} hint={S.projects.renameHint} value={name} onChange={setName} error={err || undefined} />
            <div className="v-dialog__actions">
              <Button variant="secondary" type="button" onClick={close}>{S.cancel}</Button>
              <Button variant="primary" type="submit" busy={busy} disabled={!trimmed}>{S.projects.renameConfirm}</Button>
            </div>
          </form>
        </Sheet>
        {/* A live run: nothing to confirm, only the reason. */}
        <Sheet open={req?.kind === "remove" && live} onClose={close} title={S.projects.liveTitle(p?.name ?? "")} role="alertdialog">
          <p>{S.projects.liveBody(p?.name ?? "")}</p>
          <div className="v-dialog__actions"><Button data-autofocus variant="primary" onClick={close}>{S.projects.understood}</Button></div>
        </Sheet>
        <AlertDialog open={req?.kind === "remove" && !live} title={S.projects.removeTitle(p?.name ?? "")} confirmLabel={S.projects.removeConfirm} destructive
          onCancel={close} onConfirm={() => run((r) => api.projectArchive(r.id, r.rev))}>
          <p>{S.projects.removeBody(p?.root ?? null)}</p>
          {err && <p className="v-field__error" role="alert">{err}</p>}
        </AlertDialog>
      </>
    ),
  };
}
