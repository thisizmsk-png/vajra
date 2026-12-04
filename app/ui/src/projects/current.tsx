// The project the shell has placed you in, for the views inside it (Home's launcher, the board, the inspector), and
// its saved folder, which every screen reads from here.
import { createContext, useContext } from "react";
import type { Campaign, InboxItem } from "../ipc";
import type { Project } from "./contract";

export type Current = {
  project: Project | null;
  /** This project's campaigns, newest first. */
  campaigns: Campaign[];
  /** The campaign the board and Review show: the live run's if it is this project's, else the newest. */
  focus: string | null;
  /** The live run, when it belongs to this project. */
  runId: string | null;
  /** The run the Director-General's commands are addressed by (FG-02 keys them by a run of the project): the live run,
   *  else the newest one this app started here. Null when the project has none yet. */
  dgRun?: string | null;
  /** Run proposals for this project (inbox `run_proposal` items whose folder is this project's). */
  proposals?: InboxItem[];
  /** Setup is not finished: the Director-General shows one line naming the step that needs you, beside its chat and
   *  never in place of it. */
  setup?: boolean;
  /** That step (`folder`, `claude`, `engine`, `safety`, `agents`), or `other` for a failing check outside the five. */
  setupNext?: string | null;
  /** Only classic doctor or guard checks block Setup. Seated launches use their own checks. */
  setupClassicOnly?: boolean;
};

export const CurrentProject = createContext<Current>({ project: null, campaigns: [], focus: null, runId: null });
export const useCurrentProject = () => useContext(CurrentProject);

/** A project the core has saved, with its folder: what a run, the launcher and a search are pointed at. */
export type SavedFolder = { id: string; name: string; root: string };

/**
 * The saved folder of the project you are in, or null. Every screen reads the folder from here, so it is the core's
 * project store (through the shell's current project), never a copy held by one screen: leaving a screen and coming
 * back cannot lose it. A placeholder project (a run's folder the core has not registered) and the Unsorted bucket have
 * no saved folder.
 */
export function savedFolder(project: Project | null): SavedFolder | null {
  if (!project?.registered || project.bucket || !project.root) return null;
  return { id: project.id, name: project.name, root: project.root };
}
export const useSavedFolder = () => savedFolder(useCurrentProject().project);
