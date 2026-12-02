// What the welcome shows, worked out from what the app knows. Pure: no calls, so each state in the design is one test.
import type { CheckKind } from "./CheckRow";
import type { LoginState } from "../providerContract";
import type { SetupRow } from "../setupContract";
import { S } from "../../strings";
import { isIpcError } from "../ipc";

const C = S.welcome;

export type Repo = { root: string; name: string; worktrees: number };
export type Repos =
  | { at: "loading" }
  | { at: "found"; list: Repo[]; truncated: boolean }
  | { at: "none" }
  | { at: "failed"; detail: string };
export type Picked = { id: string; name: string; root: string } | null;
/** git and Python 3, the two things Apple's developer tools bring. `unknown` when the checks did not answer: that never blocks. */
export type Tools = "ok" | "missing" | "unknown";
/** A read that has not answered yet, or failed, is its own state: it is never shown as "none installed". */
export type Read<T> = T | "loading" | "failed";

/** The agents the core can start a run with (its fixed adapter list). The provider list covers only these; the setup catalog has more. */
export const STARTABLE: readonly string[] = ["claude", "codex"];
/** `startable`: the core can start a run with this agent. Without it an unknown sign-in is not a green light. */
export interface AgentInfo { row: SetupRow; login: LoginState; startable: boolean }
export interface Check { kind: CheckKind; word: string; summary: string }
export interface Model {
  folder: Check;
  agent: Check;
  engine: Check;
  ready: number;
  /** The row that needs you first (1 folder, 2 agent, 3 engine); 4 when every check is ready and the ask is next. */
  first: 1 | 2 | 3 | 4;
  agentOk: boolean;
  toolsOk: boolean;
  engineOk: boolean;
}

/** The core's own words for what went wrong, never its error code (the design: no raw "claude_dir_missing"). Empty when it gave none. */
export const reason = (e: unknown): string => {
  // Not the core's error shape: the core never answered (the down test Home and the project store use).
  if (!isIpcError(e)) return S.states.noAnswer;
  const o = e as { error?: unknown; detail?: unknown };
  const d = typeof o.detail === "string" ? o.detail.trim() : "";
  // A detail that is one bare code ("project_discover") is not words: say what the code means, or say nothing.
  if (!CODE.test(d)) return d;
  return (typeof o.error === "string" && CODE_WORDS[o.error]) || "";
};
const CODE = /^[a-z][a-z0-9_]*$/;
const CODE_WORDS: Record<string, string> = {
  unknown_command: S.states.unknownCommand,
  not_in_fixture: S.states.unknownCommand,
  core_unavailable: S.states.noAnswer, // the welcome demo fixture's down core
};

/** An agent counts when it is installed and its own login check says signed in. "Cannot tell" never counts. */
export const agentSignedIn = (a: AgentInfo): boolean => a.row.state === "installed" && a.login === "signed_in";
/** Installed and the login check could not tell (no entry in the provider list, an old CLI, a timeout, a failed read). The
 *  core's contract says that never blocks a start, so it counts, shown with the warn shape. */
export const agentUnsure = (a: AgentInfo): boolean => a.row.state === "installed" && a.login === "cannot_tell" && a.startable;
/** An agent a run can start with: signed in, or installed with the sign-in unknown. Only an explicit "signed out" blocks. */
export const agentReady = (a: AgentInfo): boolean => agentSignedIn(a) || agentUnsure(a);
/** Installed but signed out is the one state a click fixes. */
export const agentSignedOut = (a: AgentInfo): boolean => a.row.state === "installed" && a.login === "signed_out";

/** The sandbox row (AC-3.4.10). Recommended, never counted toward "ready": a run starts without it. */
export function sandboxRow(state: "on" | "off" | "unknown" | "needsEngine", recovered?: string | null): Check & { on: boolean } {
  // An interrupted change the core couldn't keep: the collapsed row says so, never On (the file may still hold it).
  if (recovered === "broken") return { kind: "fail", word: C.word.fail, summary: C.sandbox.recoveredBroken, on: false };
  if (recovered && recovered !== "applied") return { kind: "warn", word: C.word.warn, summary: C.sandbox.recoveredUndone, on: false };
  if (state === "on") return { kind: "pass", word: C.word.pass, summary: C.sandbox.onSummary, on: true };
  if (state === "off") return { kind: "warn", word: C.sandbox.word, summary: C.sandbox.offSummary, on: false };
  if (state === "needsEngine") return { kind: "todo", word: C.word.todo, summary: C.sandbox.needsEngineSummary, on: false };
  return { kind: "todo", word: C.word.todo, summary: C.checking, on: false };
}

/** `notGit`: the folder just offered is not a git repository, so nothing was added and the row says what to do. */
export function derive(i: { repos: Repos; picked: Picked; tools: Tools; agents: Read<AgentInfo[]>; engine: Read<boolean>; engineLine?: boolean; notGit?: boolean }): Model {
  const list = Array.isArray(i.agents) ? i.agents : null;
  const toolsOk = i.tools !== "missing";
  const ready = list?.find(agentSignedIn) ?? list?.find(agentUnsure);
  const out = list?.find(agentSignedOut);
  const agentOk = !!ready;
  const engineOk = i.engine === true;
  const proj = !!i.picked;
  const first: Model["first"] = !proj ? 1 : !agentOk || !toolsOk ? 2 : !engineOk ? 3 : 4;
  const todo = (summary: string): Check => ({ kind: "todo", word: C.word.todo, summary });
  const need = (summary: string): Check => ({ kind: "warn", word: C.word.warn, summary });

  const folder: Check = proj
    ? { kind: "pass", word: C.word.pass, summary: C.folder.pickedSummary(i.picked!.name, i.picked!.root) }
    : i.notGit ? need(S.folder.notGit)
    : need(i.repos.at === "found" ? C.folder.found(i.repos.list.length) : i.repos.at === "none" ? C.folder.none : i.repos.at === "failed" ? C.folder.failed : C.folder.looking);

  const agent: Check = toolsOk && agentOk
    ? (agentSignedIn(ready!)
      ? { kind: "pass", word: C.word.pass, summary: C.agent.readySummary(ready!.row.name, ready!.row.version) }
      : { kind: "warn", word: C.agent.state.cannot_tell, summary: C.agent.unsureSummary(ready!.row.name, ready!.row.version) })
    : !toolsOk ? todo(C.agent.toolsSummary)
    : i.agents === "loading" ? todo(C.checking)
    : i.agents === "failed" ? todo(C.agent.failedSummary)
    : out ? need(C.agent.signedOutSummary(out.row.name))
    : todo(C.agent.noneSummary);

  const engine: Check = engineOk ? { kind: "pass", word: C.word.pass, summary: C.engine.readySummary }
    : i.engine === "loading" ? todo(C.checking)
    : i.engine === "failed" ? todo(C.agent.failedSummary)
    : (first === 3 ? need : todo)(i.engineLine === false ? C.engine.noLineSummary : C.engine.missingSummary);

  const count = [proj, toolsOk && agentOk, engineOk].filter(Boolean).length;
  return { folder, agent, engine, ready: count, first, agentOk, toolsOk, engineOk };
}
