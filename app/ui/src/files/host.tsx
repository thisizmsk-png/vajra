// What the shell mounts for files: the side panel and "Open file...", each loaded only when first shown. Small and
// eager on purpose; the panel, the viewer, the highlighter and the Markdown renderer are all chunks behind it.
import { lazy, Suspense } from "react";
import { S } from "../../strings";
import { ErrorBoundary } from "../ErrorBoundary";
import { Empty, LoadingRows } from "../screens/states";
import type { Project } from "../projects/contract";
import { useFiles } from "./open";

const Panel = lazy(() => import("./FilesPanel").then((m) => ({ default: m.FilesPanel })));
const Quick = lazy(() => import("./QuickOpen").then((m) => ({ default: m.QuickOpen })));

/** Only a project the core has registered has a folder the file commands accept. */
export function FilesFor({ project, layout }: { project: Pick<Project, "id" | "registered"> | null; layout: "side" | "full" }) {
  if (!project) return <Empty title={S.files.panel} at={layout === "full" ? "pane" : "panel"}>{S.files.noProject}</Empty>;
  if (!project.registered) return <Empty title={S.files.panel} at={layout === "full" ? "pane" : "panel"}>{S.files.notRegistered}</Empty>;
  return (
    <Suspense fallback={<LoadingRows rows={6} label={S.files.loading} />}>
      <Panel key={project.id} projectId={project.id} layout={layout} />
    </Suspense>
  );
}

/** The side panel next to the view, when it is open. */
export function FilesSide({ project }: { project: Pick<Project, "id" | "registered"> | null }) {
  const f = useFiles();
  if (!f.panel) return null;
  // Its own boundary: the side panel sits outside the main screen's, so a throw in it must not take the window down.
  return (
    <aside className="v-files-side" aria-label={S.files.panel}>
      <ErrorBoundary resetKey={project?.id}><FilesFor project={project} layout="side" /></ErrorBoundary>
    </aside>
  );
}

/** "Open file..." for a registered project; mounted once it has been asked for, so its chunk loads on first use. */
export function QuickOpenHost({ project, onOpened }: { project: Pick<Project, "id" | "registered"> | null; onOpened?: () => void }) {
  const f = useFiles();
  if (!project?.registered || !f.quickOpen) return null;
  return <Suspense fallback={null}><Quick projectId={project.id} onOpened={onOpened} /></Suspense>;
}
