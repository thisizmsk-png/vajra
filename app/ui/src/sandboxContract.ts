// The UI's reading of `sandbox_plan` (`vajra.sandbox_plan/1`) and `sandbox_apply` (app/core/src/providers/install/
// sandbox.rs, AC-3.4.10): the exact change that turns on the OS sandbox with the engine's own policy and registers its
// guard hooks, one approval for both, and how applying it ended. Another major reads as "update needed". An unknown
// outcome reads as broken, never as applied.
import { CONTROL, INVISIBLE, schemaMajor } from "./projectContract";
import type { ParseResult } from "./projectContract";

export type ChangeOp = "add" | "set" | "append" | "prepend" | "remove";
const OPS: readonly ChangeOp[] = ["add", "set", "append", "prepend", "remove"];
export type Block = "sandbox" | "hooks";
const BLOCKS: readonly Block[] = ["sandbox", "hooks"];
/** One change: a dotted key path in the settings file, what it was (for `set` and `remove`) and what it becomes. */
export interface SandboxChange { block: Block; path: string; op: ChangeOp; before: unknown; after: unknown }
/** A retained setting that weakens the sandbox or duplicates a Vajra hook. */
export interface SandboxWarning { path: string; code: string; value: unknown }
export const isHookNote = (warning: SandboxWarning): boolean => warning.code === "hook_runs_vajra";
export interface SandboxPlan { settings: string; policy: string; hooks: string | null; exists: boolean; changes: SandboxChange[]; blocks: Block[]; warnings: SandboxWarning[]; hash: string }
/** `lastApply`: the last apply or recovery that did not end applied, kept by the core across a relaunch (bhishma-335 N5). */
export type SandboxAnswer = ({ kind: "plan"; plan: SandboxPlan; busy: boolean } | { kind: "manual"; code: string }) & { recovered?: SandboxResult; recoveryPending?: boolean | null; recoveryGuardOnly?: boolean; lastApply?: SandboxResult };

export type SandboxOutcome = "applied" | "not_active" | "rolled_back" | "broken";
const OUTCOMES: readonly SandboxOutcome[] = ["applied", "not_active", "rolled_back", "broken"];
export interface SandboxResult { outcome: SandboxOutcome; reason: string | null; backup: string | null; createdSettings?: boolean; guardOnly?: boolean; doctor: { active: boolean; hooks: boolean; lines: string[] } | null }

type O = Record<string, unknown>;
const obj = (v: unknown): v is O => typeof v === "object" && v !== null && !Array.isArray(v);
const text = (v: unknown, max = 300): v is string => typeof v === "string" && v.length > 0 && v.length <= max && !CONTROL.test(v) && !INVISIBLE.test(v);
const MAX_CHANGES = 200;
const MAX_WARNINGS = 20;

export function parseSandboxPlan(v: unknown): ParseResult<SandboxAnswer> {
  if (!obj(v) || typeof v.schema !== "string") return { ok: false, reason: "malformed", detail: "not a sandbox plan" };
  if (schemaMajor(v.schema, "sandbox_plan") !== 1) return { ok: false, reason: "unsupported_version", detail: v.schema };
  const recovered = obj(v.recovered) ? parseSandboxResult(v.recovered) ?? undefined : undefined;
  // A kept result that says applied is not a failure to remember (the core clears it then); it is dropped.
  const last = obj(v.last_apply) ? parseSandboxResult(v.last_apply) : null;
  const extra = {
    ...(last && last.outcome !== "applied" ? { lastApply: last } : {}),
    ...(recovered ? { recovered } : {}),
    ...(typeof v.recovery_pending === "boolean" || v.recovery_pending === null ? { recoveryPending: v.recovery_pending } : {}),
    ...(typeof v.recovery_guard_only === "boolean" ? { recoveryGuardOnly: v.recovery_guard_only } : {}),
  };
  if (text(v.manual, 64)) return { ok: true, value: { kind: "manual", code: v.manual, ...extra } };
  const p = v.plan;
  if (!obj(p) || !text(p.settings, 4096) || !text(p.policy, 4096) || typeof p.exists !== "boolean" || !Array.isArray(p.changes)) return { ok: false, reason: "invalid", detail: "plan" };
  if (typeof p.hash !== "string" || !/^[0-9a-f]{64}$/.test(p.hash) || p.changes.length > MAX_CHANGES) return { ok: false, reason: "invalid", detail: "plan" };
  const changes: SandboxChange[] = [];
  for (const c of p.changes) {
    if (!obj(c) || !text(c.path, 300) || !OPS.includes(c.op as ChangeOp) || !("after" in c)) return { ok: false, reason: "invalid", detail: "change" };
    // A change without a block is the sandbox's (the first build of this plan named none).
    const block = c.block === undefined ? "sandbox" : c.block;
    if (!BLOCKS.includes(block as Block)) return { ok: false, reason: "invalid", detail: "change" };
    changes.push({ block: block as Block, path: c.path, op: c.op as ChangeOp, before: c.before, after: c.after });
  }
  const blocks = BLOCKS.filter((b) => changes.some((c) => c.block === b));
  const warnings: SandboxWarning[] = [];
  for (const w of Array.isArray(p.warnings) ? p.warnings.slice(0, MAX_WARNINGS) : []) {
    if (obj(w) && text(w.path, 300) && text(w.code, 64)) warnings.push({ path: w.path, code: w.code, value: w.value });
  }
  const hooks = text(p.hooks, 4096) ? p.hooks : null;
  return { ok: true, value: { kind: "plan", plan: { settings: p.settings, policy: p.policy, hooks, exists: p.exists, changes, blocks, warnings, hash: p.hash }, busy: v.busy === true, ...extra } };
}

/** A missing field carries no new evidence. An explicit null means the core could not check. */
export function sandboxRecoveryPending(previous: boolean, answer: SandboxAnswer): boolean {
  return answer.recoveryPending === undefined ? previous : answer.recoveryPending !== false;
}

export const sandboxRecoveryNeedsRetry = (result: SandboxResult | null): boolean =>
  result?.reason === "doctor_interrupted" || result?.reason === "journal_unreadable";

/** Keep the last outcome unless a new result arrives or the core confirms an interrupted recovery no longer exists. */
export function sandboxRecovery(previous: SandboxResult | null, answer: SandboxAnswer): SandboxResult | null {
  return answer.recovered ?? (answer.recoveryPending === false && sandboxRecoveryNeedsRetry(previous) ? null : previous);
}

export function parseSandboxResult(v: unknown): SandboxResult | null {
  if (!obj(v)) return null;
  const outcome = OUTCOMES.includes(v.outcome as SandboxOutcome) ? (v.outcome as SandboxOutcome) : "broken";
  const reason = text(v.reason, 64) ? v.reason : null;
  const backup = text(v.backup, 4096) ? v.backup : null;
  const d = v.doctor;
  const doctor = obj(d) ? { active: d.active === true, hooks: d.hooks === true, lines: Array.isArray(d.lines) ? d.lines.filter((l): l is string => text(l, 300)).slice(0, 12) : [] } : null;
  return { outcome, reason, backup, doctor,
    ...(v.guard_only === true ? { guardOnly: true } : {}),
    ...(v.created_settings === true ? { createdSettings: true } : {}),
  };
}

/** One line of the diff: `+` added, `-` removed (the old value of a changed key, or a stale entry taken out). */
export interface DiffLine { sign: "+" | "-"; text: string }

/** The changes as diff lines, key path first. An added object is shown in full, one line per line of its JSON. */
export function diffLines(changes: SandboxChange[]): DiffLine[] {
  const out: DiffLine[] = [];
  const json = (v: unknown) => JSON.stringify(v, null, 2) ?? "null";
  const block = (sign: "+" | "-", head: string, v: unknown) => {
    const [first, ...rest] = json(v).split("\n");
    out.push({ sign, text: `${head}${first}` });
    for (const l of rest) out.push({ sign, text: l });
  };
  for (const c of changes) {
    if (c.op === "set") out.push({ sign: "-", text: `${c.path}: ${json(c.before)}` });
    if (c.op === "remove") block("-", `${c.path}[]: `, c.before);
    else if (c.op === "append") block("+", `${c.path}[]: `, c.after);
    else if (c.op === "prepend") block("+", `${c.path}[0]: `, c.after);
    else block("+", `${c.path}: `, c.after);
  }
  return out;
}
