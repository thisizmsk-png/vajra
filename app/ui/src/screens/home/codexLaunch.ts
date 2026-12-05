import { onTransportReset } from "../../ipc";
import type { Draft } from "./validate";

type CodexLaunch = {
  campaign: string;
  stream: string;
  cwd: string;
  deadline: number | null;
  draft: Draft;
  project: string | null;
  newProject: boolean;
};

// The receipt starts a terminal before the store's next refresh. The draft never goes in the URL or on disk.
const launches = new Map<string, CodexLaunch & { id: string }>();
onTransportReset(() => launches.clear());

export function rememberCodexLaunch(id: string, launch: CodexLaunch) {
  if (launches.size >= 20) {
    const oldest = launches.keys().next();
    if (!oldest.done) launches.delete(oldest.value);
  }
  launches.set(id, { ...launch, id });
}

export const codexLaunch = (id: string | undefined) => id ? launches.get(id) : undefined;

export function codexLaunchFor(campaign: string, id: string | undefined) {
  if (id) {
    const launch = codexLaunch(id);
    return launch?.campaign === campaign ? launch : undefined;
  }
  return Array.from(launches.values()).reverse().find((launch) => launch.campaign === campaign);
}
