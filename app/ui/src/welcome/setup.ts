// Setup as the facts say it is, for the project you are in. One function, used by the setup view, the shell, the
// chat's setup line and the Start screen, so they can never disagree about what is left. Pure and small: the shell
// imports it without loading the setup view.
import type { Preflight } from "../ipc";
import { isHookNote } from "../sandboxContract";
import type { EngineRow } from "../setupContract";
import { S } from "../../strings";
import type { Facts } from "./facts";
import { derive, STARTABLE, STEPS } from "./model";
import type { AgentInfo, Model, Picked, Read, Sandbox, Tools } from "./model";

/** git and Python 3 are what Apple's developer tools bring. */
export function toolsOf(pre: Preflight | null): Tools {
  if (!pre) return "unknown";
  const rows = pre.rows.filter((r) => r.name === "git" || r.name === "python3");
  return rows.length > 0 && rows.some((r) => !r.ok) ? "missing" : "ok";
}

/** Each agent CLI with its sign-in. The provider list answered: an agent with no entry in it is one the core cannot
 *  start. It failed: trust only the fixed ids. */
export function agentsOf(f: Facts): Read<AgentInfo[]> {
  if (f.setupError) return "failed";
  if (!f.setup) return "loading";
  return f.setup.rows.map((row) => {
    const entry = f.provs.list?.find((p) => p.id === row.id);
    return { row, login: entry?.login.state ?? "cannot_tell", startable: f.provs.list ? !!entry : STARTABLE.includes(row.id) };
  });
}

export const engineOf = (f: Facts): Read<EngineRow> => (f.setupError ? "failed" : f.setup ? f.setup.engine : "loading");

/** On when the sandbox's plan has nothing left to change; a plan that cannot be made for want of the engine waits for it. */
export function sandboxOf(f: Facts): Read<Sandbox> {
  const a = f.sandbox;
  if (!a) return f.settled ? "unknown" : "loading";
  if (a.kind === "manual") return a.code === "engine_missing" ? "needsEngine" : "off";
  const hooksEnabledOverride = f.pre?.rows.some((row) => row.name === "hooks registered" && row.hooks_enabled_override === true);
  if (a.plan.changes.some((change) => change.path !== "disableAllHooks" || !hooksEnabledOverride)) return "off";
  return a.plan.warnings.some((w) => !isHookNote(w)) ? "weakened" : "on";
}

/** The Start checks the five steps already cover: each of these is some step's business, never a second message. */
const COVERED = new Set(["claude", "vajra doctor", "hooks registered", "sandbox", "git", "python3", "workflow"]);

export type Setup = Model & {
  /** Setup requires Vajra's guard even when the sandbox is off. */
  guardOff: boolean;
  guardCheck?: "pending" | "unread";
  /** Failing Start checks that are no step's business (a refused projects folder, a missing tool). */
  other: Preflight["rows"];
};

export function setupModel(f: Facts, picked: Picked, notGit = false): Setup {
  if (f.preProjectId !== (picked?.id ?? null)) f = { ...f, pre: null, preFailed: false };
  const last = f.sandboxLastApply?.result.outcome;
  const sandbox = sandboxOf(f);
  const model = derive({ picked, notGit, tools: toolsOf(f.pre), agents: agentsOf(f), engine: engineOf(f), sandbox, recovered: f.sandboxRecovered?.outcome, lastApply: last && last !== "applied" ? last : null });
  const C = S.welcome;
  const safety = model.steps.safety;
  // Only the sandbox preview is advisory. A retained failed change and the guard verdict still determine readiness.
  const previewUnavailable = sandbox === "unknown" || sandbox === "needsEngine";
  const m0 = previewUnavailable && model.steps.engine.ready && safety.kind === "todo"
    ? reStep(model, { ...safety, kind: "warn", word: C.word.warn, summary: C.safety.previewUnread, ready: true })
    : model;
  // L9: the safety step reads On from the plan, so a clear "off" from the doctor's sandbox row (checked, not just
  // unread) overrides it. M1 (owner, 2 Dec): the sandbox is advisory, so that is a warning that never holds setup back.
  // That row is the safety step's business, never a second message.
  const sbxRow = f.pre?.rows.find((r) => r.name === "sandbox");
  const m = m0.steps.safety.kind === "pass" && sbxRow && !sbxRow.ok && sbxRow.checked !== false ? reStep(m0, { ...m0.steps.safety, kind: "warn", word: C.safety.offWord, summary: C.safety.doctorOff, ready: true }) : m0;
  // The guard is required. The plan can detect a hook repair even when the doctor sees registered commands.
  const hooks = f.pre?.rows.find((r) => r.name === "hooks registered");
  const guardOff = m.steps.engine.ready && (f.hookRepairPending || (!!hooks && !hooks.ok && hooks.checked !== false));
  const other = (f.pre?.rows ?? []).filter((r) => !r.ok && !r.advisory &&
    (!COVERED.has(r.name) || (r.name === "vajra doctor" && m.steps.engine.ready && r.checked !== false)));
  if (m.steps.engine.ready && m.steps.safety.ready && (!hooks || hooks.checked === false) && !guardOff) {
    const guardCheck = f.pre || f.preFailed ? "unread" : "pending";
    const summary = guardCheck === "unread" ? C.unread : C.checking;
    return { ...reStep(m, { ...m.steps.safety, kind: "todo", word: C.word.todo, summary, ready: false }), guardOff, guardCheck, other };
  }
  if (m.steps.safety.ready && !guardOff && f.hookPreviewPending) {
    return {
      ...reStep(m, { ...m.steps.safety, kind: "todo", word: C.word.todo, summary: C.checking, ready: false }),
      guardOff, other,
    };
  }
  if (!guardOff || !m.steps.safety.ready) return { ...m, guardOff, other };
  const summary = m.steps.safety.kind === "pass" ? C.safety.guardSummary : C.safety.guardOffSummary;
  return { ...reStep(m, { ...m.steps.safety, kind: "warn", word: C.word.warn, summary, ready: false }), guardOff, other };
}

/** The model with its safety step replaced, its blocker and count worked out again. */
function reStep(m: Model, safety: Model["steps"]["safety"]): Model {
  const steps = { ...m.steps, safety };
  return { ...m, steps, first: STEPS.find((s) => !steps[s].ready) ?? null, ready: STEPS.filter((s) => steps[s].ready).length };
}

/** Setup is finished: all five steps, nothing else failing, nothing unread. */
export const setupDone = (m: Setup) => m.first === null && !m.loading && m.other.length === 0;

/** A step clearly needs you (or a check outside the five clearly fails). A check that could not be read is neither
 *  done nor this: it never sends anyone to setup, and never claims setup is unfinished. */
export const setupNeedsYou = (m: Setup) => (m.first !== null ? m.steps[m.first].kind === "warn" : m.other.length > 0);
