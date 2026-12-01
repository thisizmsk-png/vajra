// The UI's reading of `sandbox_plan` (`vajra.sandbox_plan/1`) and `sandbox_apply` (app/core/src/providers/install/
// sandbox.rs, AC-3.4.10): the exact change that turns on Claude Code's OS sandbox with the engine's own policy, and how
// applying it ended. Another major reads as "update needed". An unknown outcome reads as broken, never as applied.
import { CONTROL, INVISIBLE, schemaMajor } from "./projectContract";
import type { ParseResult } from "./projectContract";

export type ChangeOp = "add" | "set" | "append";
const OPS: readonly ChangeOp[] = ["add", "set", "append"];
/** One change: a dotted key path in the settings file, what it was (for `set`) and what it becomes. */
export interface SandboxChange { path: string; op: ChangeOp; before: unknown; after: unknown }
export interface SandboxPlan { settings: string; policy: string; exists: boolean; changes: SandboxChange[]; hash: string }
export type SandboxAnswer = { kind: "plan"; plan: SandboxPlan; busy: boolean } | { kind: "manual"; code: string };

export type SandboxOutcome = "applied" | "not_active" | "rolled_back" | "broken";
const OUTCOMES: readonly SandboxOutcome[] = ["applied", "not_active", "rolled_back", "broken"];
export interface SandboxResult { outcome: SandboxOutcome; reason: string | null; backup: string | null; doctor: { active: boolean; lines: string[] } | null }

type O = Record<string, unknown>;
const obj = (v: unknown): v is O => typeof v === "object" && v !== null && !Array.isArray(v);
const text = (v: unknown, max = 300): v is string => typeof v === "string" && v.length > 0 && v.length <= max && !CONTROL.test(v) && !INVISIBLE.test(v);
const MAX_CHANGES = 200;

export function parseSandboxPlan(v: unknown): ParseResult<SandboxAnswer> {
  if (!obj(v) || typeof v.schema !== "string") return { ok: false, reason: "malformed", detail: "not a sandbox plan" };
  if (schemaMajor(v.schema, "sandbox_plan") !== 1) return { ok: false, reason: "unsupported_version", detail: v.schema };
  if (text(v.manual, 64)) return { ok: true, value: { kind: "manual", code: v.manual } };
  const p = v.plan;
  if (!obj(p) || !text(p.settings, 4096) || !text(p.policy, 4096) || typeof p.exists !== "boolean" || !Array.isArray(p.changes)) return { ok: false, reason: "invalid", detail: "plan" };
  if (typeof p.hash !== "string" || !/^[0-9a-f]{64}$/.test(p.hash) || p.changes.length > MAX_CHANGES) return { ok: false, reason: "invalid", detail: "plan" };
  const changes: SandboxChange[] = [];
  for (const c of p.changes) {
    if (!obj(c) || !text(c.path, 300) || !OPS.includes(c.op as ChangeOp) || !("after" in c)) return { ok: false, reason: "invalid", detail: "change" };
    changes.push({ path: c.path, op: c.op as ChangeOp, before: c.before, after: c.after });
  }
  return { ok: true, value: { kind: "plan", plan: { settings: p.settings, policy: p.policy, exists: p.exists, changes, hash: p.hash }, busy: v.busy === true } };
}

export function parseSandboxResult(v: unknown): SandboxResult | null {
  if (!obj(v)) return null;
  const outcome = OUTCOMES.includes(v.outcome as SandboxOutcome) ? (v.outcome as SandboxOutcome) : "broken";
  const reason = text(v.reason, 64) ? v.reason : null;
  const backup = text(v.backup, 4096) ? v.backup : null;
  const d = v.doctor;
  const doctor = obj(d) ? { active: d.active === true, lines: Array.isArray(d.lines) ? d.lines.filter((l): l is string => text(l, 300)).slice(0, 8) : [] } : null;
  return { outcome, reason, backup, doctor };
}

/** One line of the diff: `+` added, `-` removed (the old value of a changed key). */
export interface DiffLine { sign: "+" | "-"; text: string }

/** The changes as diff lines, key path first. An added object is shown in full, one line per line of its JSON. */
export function diffLines(changes: SandboxChange[]): DiffLine[] {
  const out: DiffLine[] = [];
  const json = (v: unknown) => JSON.stringify(v, null, 2) ?? "null";
  for (const c of changes) {
    if (c.op === "set") out.push({ sign: "-", text: `${c.path}: ${json(c.before)}` });
    if (c.op === "append") {
      out.push({ sign: "+", text: `${c.path}[]: ${json(c.after)}` });
      continue;
    }
    const [first, ...rest] = json(c.after).split("\n");
    out.push({ sign: "+", text: `${c.path}: ${first}` });
    for (const l of rest) out.push({ sign: "+", text: l });
  }
  return out;
}
