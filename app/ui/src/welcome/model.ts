// What setup shows, worked out from what the app knows. Pure: no calls, so each state is one test.
//
// Five steps in a fixed order: the project folder, Claude Code (installed and signed in), the engine, the safety
// sandbox, the agents. Exactly one of them is "the blocker" at a time: the first that is not ready. A read that has not
// answered is never a blocker and never a pass.
import type { CheckKind } from "./CheckRow";
import type { LoginState } from "../providerContract";
import type { EngineRow, SetupRow } from "../setupContract";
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
/** The safety sandbox as its plan says: on, off, waiting for the engine (its rules come with it), or not read. */
export type Sandbox = "on" | "off" | "needsEngine" | "unknown" | "weakened";

/** The agents the core can start a run with (its fixed adapter list). The provider list covers only these; the setup catalog has more. */
export const STARTABLE: readonly string[] = ["claude", "codex"];
/** The agent the engine's workflows run on. Setup asks for this one; the others are in Settings. */
export const CLAUDE = "claude";
/** `startable`: the core can start a run with this agent. Without it an unknown sign-in is not a green light. */
export interface AgentInfo { row: SetupRow; login: LoginState; startable: boolean }

export type StepId = "folder" | "claude" | "engine" | "safety" | "agents";
export const STEPS: readonly StepId[] = ["folder", "claude", "engine", "safety", "agents"];
export interface Step { id: StepId; kind: CheckKind; word: string; summary: string; ready: boolean }
export interface Model {
  steps: Record<StepId, Step>;
  /** The one step that needs you now: the first that is not ready. Null when all five are. */
  first: StepId | null;
  ready: number;
  /** Something has not answered yet, so `first` may still change. */
  loading: boolean;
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

export interface Inputs {
  picked: Picked;
  /** The folder just offered is not a git repository: nothing was added, and the step says what to do. */
  notGit?: boolean;
  tools: Tools;
  agents: Read<AgentInfo[]>;
  engine: Read<EngineRow>;
  sandbox: Read<Sandbox>;
  recovered?: "applied" | "rolled_back" | "broken" | "not_active" | null;
  /** How the last apply from this app ended, when it was not applied (bhishma-332 L9): the plan alone can't say. */
  lastApply?: "rolled_back" | "broken" | "not_active" | null;
}

export function derive(i: Inputs): Model {
  const step = (id: StepId, kind: CheckKind, word: string, summary: string, ready: boolean): Step => ({ id, kind, word, summary, ready });
  const pass = (id: StepId, summary: string) => step(id, "pass", C.word.pass, summary, true);
  const todo = (id: StepId, summary: string) => step(id, "todo", C.word.todo, summary, false);
  const need = (id: StepId, summary: string) => step(id, "warn", C.word.warn, summary, false);
  const wait = (id: StepId, r: "loading" | "failed") => todo(id, r === "loading" ? C.checking : C.unread);

  const folder = i.picked ? pass("folder", i.picked.name) : need("folder", i.notGit ? C.folder.notGitSummary : C.folder.needSummary);

  const me = Array.isArray(i.agents) ? i.agents.find((a) => a.row.id === CLAUDE) : undefined;
  const claude = i.tools === "missing" ? need("claude", C.claude.toolsSummary)
    : typeof i.agents === "string" ? wait("claude", i.agents)
    : !me || me.row.state !== "installed" ? need("claude", me?.row.state === "broken" ? C.claude.brokenSummary : C.claude.missingSummary)
    : agentSignedIn(me) ? pass("claude", C.claude.readySummary)
    // Installed, and its own login check could not tell: the core does not hold a start for that, so neither does setup.
    : agentUnsure(me) ? step("claude", "warn", C.claude.unsureWord, C.claude.unsureSummary, true)
    : need("claude", C.claude.signedOutSummary);

  const eng = typeof i.engine === "string" ? null : i.engine;
  const engine = !eng ? wait("engine", i.engine as "loading" | "failed")
    : eng.installed ? pass("engine", C.engine.readySummary)
    : eng.state === "installing" ? todo("engine", C.engine.installingSummary)
    : need("engine", eng.state === "broken" ? C.engine.brokenSummary : C.engine.missingSummary);

  // M1 (owner, 2 Dec): the sandbox is advisory. Off, or a change that didn't take, is a warning that counts as ready:
  // it never holds setup back, and it is never shown as On.
  const advise = (summary: string, word: string = C.word.warn) => step("safety", "warn", word, summary, true);
  // The sandbox's rules and the agents both come with the engine, so before it they wait for it; they are not blockers of their own.
  const safety = eng && !eng.installed ? todo("safety", C.afterEngine)
    // A kept external save can hold Vajra's rules, so the plan reads On though the apply never landed: its own
    // outcome comes first. A change that could be neither confirmed nor undone leaves the agent settings file in an
    // unknown state (its hooks too), so that one still needs you.
    : i.lastApply === "broken" ? step("safety", "fail", C.word.fail, C.safety.applyBroken, false)
    : i.lastApply ? advise(C.safety.applyUndone)
    : i.recovered === "broken" ? step("safety", "fail", C.word.fail, C.safety.recoveredBroken, false)
    : i.recovered && i.recovered !== "applied" ? advise(C.safety.recoveredUndone)
    : i.sandbox === "loading" || i.sandbox === "failed" ? wait("safety", i.sandbox)
    : i.sandbox === "on" ? pass("safety", C.safety.onSummary)
    // The owner's own choice: it doesn't hold setup back, but it is never shown as On (bhishma-327 L4).
    : i.sandbox === "weakened" ? advise(C.safety.weakenedSummary, C.safety.weakenedWord)
    : i.sandbox === "needsEngine" ? todo("safety", C.afterEngine)
    : i.sandbox === "unknown" ? todo("safety", C.unread)
    : advise(C.safety.offSummary, C.safety.offWord);

  const agents = !eng ? wait("agents", i.engine as "loading" | "failed")
    : !eng.installed ? todo("agents", C.afterEngine)
    : (eng.agents_missing ?? 0) > 0 ? need("agents", C.agents.missingSummary(eng.agents_missing!))
    : pass("agents", C.agents.readySummary);

  const all = { folder, claude, engine, safety, agents };
  const first = STEPS.find((s) => !all[s].ready) ?? null;
  // One blocker at a time: only the first step that needs you says so. A later one keeps its summary and reads "Not yet".
  const steps = Object.fromEntries(STEPS.map((s) => [s, s !== first && all[s].kind === "warn" && !all[s].ready ? { ...all[s], kind: "todo" as const, word: C.word.todo } : all[s]])) as Record<StepId, Step>;
  const loading = i.agents === "loading" || i.engine === "loading" || i.sandbox === "loading";
  return { steps, first, ready: STEPS.filter((s) => steps[s].ready).length, loading };
}
