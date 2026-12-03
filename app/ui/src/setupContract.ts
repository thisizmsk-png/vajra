// The UI's reading of `setup_list` (`vajra.harness_setup/1`, app/core/src/providers/setup.rs): Settings > Providers >
// Set up. Another major reads as "update needed". An unknown state reads as "manual" (install it yourself), never as
// installed. Only the fields named here are kept, and a docs link must be https, so nothing else reaches a component.
import { CONTROL, INVISIBLE, schemaMajor } from "./projectContract";
import type { ParseResult } from "./projectContract";

export const SETUP_SCHEMA = "vajra.harness_setup/1";
const SETUP_MAJOR = 1;

export type SetupState = "installed" | "unsupported" | "broken" | "manual";
const STATES: readonly SetupState[] = ["installed", "unsupported", "broken", "manual"];

export interface SetupCommand { tool: string; command: string }

export interface SetupRow {
  id: string;
  name: string;
  state: SetupState;
  version: string | null;
  path: string | null;
  reason_code: string | null;
  /** The vendor's own commands, for the user to run themselves. */
  commands: SetupCommand[];
  docs_url: string;
  can_sign_in: boolean;
  /** A verified catalog source this Mac may install or repair in one click (`setup_plan`). */
  one_click: boolean;
}

/** The engine-scripts row (D7). An unknown state reads as missing; `one_click` holds only for a known state. */
export type EngineState = "installed" | "missing" | "broken" | "installing";
const ENGINE_STATES: readonly EngineState[] = ["installed", "missing", "broken", "installing"];
/** Why there is no Terminal line: a folder with no install script is already where the engine would go, or this build
 *  carries no checked engine copy and nothing is in the skills folder (factory walkthrough F2). */
export type EngineReason = "leftover_folder" | "no_bundled_engine";
const ENGINE_REASONS: readonly EngineReason[] = ["leftover_folder", "no_bundled_engine"];
/** What the shown line runs, so the small print says exactly that: the app's own checked copy, or the copy already in
 *  the skills folder. */
export type EngineLine = "bundled" | "skills_copy";
const ENGINE_LINES: readonly EngineLine[] = ["bundled", "skills_copy"];
/** `command` is empty, and `line` null, when there is no line to paste. A command is kept only with a known `line`. */
/** `agents_missing`: missing bundled agents Repair can add, plus deliberately removed agents required by a workflow.
 *  Null when the core did not say (no engine installed, or an older core). */
/** An agent or skill an engine install placed that has changed or gone since (bhishma L4, L8). */
export interface PlacedItem { kind: "agent" | "skill"; name: string; state: "changed" | "removed" }
/** `placed`: those entries, until the owner keeps each as theirs. Empty from an older core. */
export interface EngineRow { installed: boolean; command: string; state: EngineState; one_click: boolean; reason: EngineReason | null; line: EngineLine | null; agents_missing: number | null; agents_to_restore?: string[]; required_agents_to_restore?: string[]; agents_occupied?: string[]; agents_manual_restore?: string[]; required_agents_manual_restore?: string[]; placement_repair_allowed?: boolean; placement_repair_block?: string; skills_to_restore?: string[]; skills_occupied?: string[]; skills_manual_restore?: string[]; placed?: PlacedItem[] }
export interface SetupList { rows: SetupRow[]; engine: EngineRow }

type O = Record<string, unknown>;
/** Match the engine pack and extras rules for a printable ASCII file or folder name. */
const entryName = (v: unknown): v is string => typeof v === "string" && v.length > 0 && v.length <= 255
  && !v.startsWith(".") && !v.includes("/") && !v.includes("\\") && !/[^\x20-\x7e]/.test(v);
const entryNames = (v: unknown): string[] | null =>
  v === undefined ? [] : Array.isArray(v) && v.length <= 256 && v.every(entryName) ? v : null;
const obj = (v: unknown): v is O => typeof v === "object" && v !== null && !Array.isArray(v);
const text = (v: unknown, max = 300): v is string => typeof v === "string" && v.length > 0 && v.length <= max && !CONTROL.test(v) && !INVISIBLE.test(v);
const optText = (v: unknown, max = 300): string | null | undefined => (v === null || v === undefined ? null : text(v, max) ? v : undefined);
const https = (v: unknown): v is string => text(v, 2048) && /^https:\/\/[^/\s]/.test(v);

function row(v: unknown): SetupRow | null {
  if (!obj(v) || !text(v.id, 64) || !text(v.name, 120) || !https(v.docs_url) || !Array.isArray(v.commands)) return null;
  const version = optText(v.version, 64);
  const path = optText(v.path, 4096);
  const reason = optText(v.reason_code, 64);
  if (version === undefined || path === undefined || reason === undefined) return null;
  const commands: SetupCommand[] = [];
  for (const c of v.commands.slice(0, 8)) {
    if (!obj(c) || !text(c.tool, 16) || !text(c.command)) return null;
    commands.push({ tool: c.tool, command: c.command });
  }
  const known = STATES.includes(v.state as SetupState);
  const state = known ? (v.state as SetupState) : "manual";
  return { id: v.id, name: v.name, state, version, path, reason_code: reason, commands, docs_url: v.docs_url, can_sign_in: known && v.can_sign_in === true, one_click: known && v.one_click === true };
}

export function parseSetupList(v: unknown): ParseResult<SetupList> {
  if (!obj(v) || typeof v.schema !== "string") return { ok: false, reason: "malformed", detail: "not a setup list" };
  if (schemaMajor(v.schema, "harness_setup") !== SETUP_MAJOR) return { ok: false, reason: "unsupported_version", detail: v.schema };
  // The engine's Terminal line names the app's own engine copy twice (its hash check and its unpack), so it gets more
  // room than other text. An empty command means there is no line.
  if (!Array.isArray(v.rows) || !obj(v.engine) || typeof v.engine.installed !== "boolean" || (v.engine.command !== "" && !text(v.engine.command, 1024))) return { ok: false, reason: "invalid", detail: "rows or engine" };
  const rows: SetupRow[] = [];
  for (const r of v.rows.slice(0, 32)) {
    const p = row(r);
    if (!p) return { ok: false, reason: "invalid", detail: "row" };
    rows.push(p);
  }
  const known = ENGINE_STATES.includes(v.engine.state as EngineState);
  // An older core sends no state: read it from `installed`. An unknown one reads as missing, never as installed.
  const state: EngineState = v.engine.state === undefined ? (v.engine.installed ? "installed" : "missing") : known ? (v.engine.state as EngineState) : "missing";
  // A line whose kind isn't known is never shown: the small print under it could not say what it does.
  const line = v.engine.command !== "" && ENGINE_LINES.includes(v.engine.line as EngineLine) ? (v.engine.line as EngineLine) : null;
  const reason = ENGINE_REASONS.includes(v.engine.reason as EngineReason) && state !== "installed" ? (v.engine.reason as EngineReason) : null;
  const engine: EngineRow = { installed: v.engine.installed && state === "installed", command: line ? v.engine.command : "", state, one_click: (known || v.engine.state === undefined) && state !== "installing" && v.engine.one_click === true, reason, line,
    agents_missing: Number.isInteger(v.engine.agents_missing) && (v.engine.agents_missing as number) >= 0 ? (v.engine.agents_missing as number) : null,
    agents_to_restore: [...new Set(entryNames(v.engine.agents_to_restore) ?? [])],
    required_agents_to_restore: [...new Set(entryNames(v.engine.required_agents_to_restore ?? v.engine.agents_to_restore) ?? [])],
    agents_occupied: [...new Set(entryNames(v.engine.agents_occupied) ?? [])],
    agents_manual_restore: [...new Set(entryNames(v.engine.agents_manual_restore) ?? [])],
    required_agents_manual_restore: [...new Set(entryNames(v.engine.required_agents_manual_restore ?? v.engine.agents_manual_restore) ?? [])],
    placement_repair_allowed: v.engine.placement_repair_allowed !== false,
    ...(typeof v.engine.placement_repair_block === "string" && ["engine_state_unsafe", "engine_staging_not_writable", "workflows_link", "workflows_not_writable", "not_writable", "io"].includes(v.engine.placement_repair_block)
      ? { placement_repair_block: v.engine.placement_repair_block } : {}),
    skills_to_restore: [...new Set(entryNames(v.engine.skills_to_restore) ?? [])],
    skills_occupied: [...new Set(entryNames(v.engine.skills_occupied) ?? [])],
    skills_manual_restore: [...new Set(entryNames(v.engine.skills_manual_restore) ?? [])],
    placed: placedItems(v.engine.placed) };
  return { ok: true, value: { rows, engine } };
}

/** Only well-formed entries with a plain folder or file name are kept; anything else is dropped, never shown. */
function placedItems(v: unknown): PlacedItem[] {
  if (!Array.isArray(v)) return [];
  const out: PlacedItem[] = [];
  for (const i of v.slice(0, 256)) {
    if (!obj(i) || (i.kind !== "agent" && i.kind !== "skill") || (i.state !== "changed" && i.state !== "removed")) continue;
    if (!entryName(i.name)) continue;
    out.push({ kind: i.kind, name: i.name, state: i.state });
  }
  return out;
}

// `setup_plan` (`vajra.setup_plan/1`): the one-click plan, or why it is install it yourself. Only these fields are kept.
export const SETUP_PLAN_SCHEMA = "vajra.setup_plan/1";

export interface SetupTool { role: string; path: string; label: string | null; owned_by_you: boolean }
export interface SetupPlan {
  id: string;
  method: string;
  command: string[];
  tools: SetupTool[];
  source: string;
  version: string;
  target: string;
  needs_admin: { path: string; reason: string } | null;
  notes: string[];
  scope_registry: string | null;
  deps: string[];
  hash: string;
  /** The engine install's pinned facts (method `engine_bundle`), shown on its sheet. Null for a harness plan. */
  engine: EnginePin | null;
}
/** `agents` and `skills`: the bundled agent files and skill folders this install adds (the ones with nothing of that
 *  name there now). Empty from a core that does not send them. */
export interface EnginePin { case: string; old_version: string | null; tgz_sha256: string; build: string; workflows: string[]; differs: number | null; agents: string[]; skills: string[] }
export type PlanAnswer = { kind: "plan"; plan: SetupPlan } | { kind: "manual"; code: string };

const texts = (v: unknown, n: number, max = 4096): string[] | null =>
  Array.isArray(v) && v.length <= n && v.every((x) => text(x, max)) ? (v as string[]) : null;

function plan(v: unknown): SetupPlan | null {
  if (!obj(v) || !text(v.id, 64) || !text(v.method, 32) || typeof v.hash !== "string" || !/^[0-9a-f]{64}$/.test(v.hash)) return null;
  const command = texts(v.command, 32);
  const notes = texts(v.notes, 16, 64);
  const deps = Array.isArray(v.deps) && v.deps.length === 0 ? [] : texts(v.deps, 64, 200);
  if (!command || command.length === 0 || !notes || !deps || !Array.isArray(v.tools) || v.tools.length > 8) return null;
  const source = optText(v.source, 300);
  const version = v.version === "" ? "" : optText(v.version, 64);
  const target = v.target === "" ? "" : optText(v.target, 4096);
  const scope = optText(v.scope_registry, 2048);
  if (source === undefined || version === undefined || target === undefined || scope === undefined) return null;
  const tools: SetupTool[] = [];
  for (const t of v.tools) {
    if (!obj(t) || !text(t.role, 16) || !text(t.path, 4096)) return null;
    const label = optText(t.label, 32);
    if (label === undefined) return null;
    tools.push({ role: t.role, path: t.path, label, owned_by_you: t.owned_by_you === true });
  }
  let admin: SetupPlan["needs_admin"] = null;
  if (v.needs_admin !== null && v.needs_admin !== undefined) {
    if (!obj(v.needs_admin) || !text(v.needs_admin.path, 4096) || !text(v.needs_admin.reason, 32)) return null;
    admin = { path: v.needs_admin.path, reason: v.needs_admin.reason };
  }
  let engine: EnginePin | null = null;
  if (v.method === "engine_bundle") {
    engine = enginePin(v.pin);
    if (!engine) return null;
  }
  return { id: v.id, method: v.method, command, tools, source: source ?? "", version: version ?? "", target: target ?? "", needs_admin: admin, notes, scope_registry: scope, deps, hash: v.hash, engine };
}

const CASES = ["fresh", "update", "repair", "downgrade"];

/** The engine pin: an unknown case or a malformed field refuses the whole plan, so the sheet never guesses. */
function enginePin(v: unknown): EnginePin | null {
  if (!obj(v) || v.kind !== "engine" || !CASES.includes(v.case as string) || typeof v.tgz_sha256 !== "string" || !/^[0-9a-f]{64}$/.test(v.tgz_sha256) || !text(v.build, 16)) return null;
  const old = optText(v.old_version, 64);
  const workflows = Array.isArray(v.workflows) && v.workflows.length === 0 ? [] : texts(v.workflows, 32, 128);
  const differs = v.differs === null || v.differs === undefined ? null : Number.isInteger(v.differs) && (v.differs as number) >= 0 ? (v.differs as number) : undefined;
  // A name list that is present but malformed refuses the plan: the sheet never shows less than what was consented.
  const agents = entryNames(v.agents);
  const skills = entryNames(v.skills);
  if (old === undefined || !workflows || differs === undefined || !agents || !skills) return null;
  return { case: v.case as string, old_version: old, tgz_sha256: v.tgz_sha256, build: v.build, workflows, differs, agents, skills };
}

export function parseSetupPlan(v: unknown): ParseResult<PlanAnswer> {
  if (!obj(v) || typeof v.schema !== "string") return { ok: false, reason: "malformed", detail: "not a setup plan" };
  if (schemaMajor(v.schema, "setup_plan") !== 1) return { ok: false, reason: "unsupported_version", detail: v.schema };
  if (text(v.manual, 64)) return { ok: true, value: { kind: "manual", code: v.manual } };
  const p = plan(v.plan);
  return p ? { ok: true, value: { kind: "plan", plan: p } } : { ok: false, reason: "invalid", detail: "plan" };
}

export type RunOutcome = "installed" | "failed" | "rolled_back" | "broken";
const OUTCOMES: readonly RunOutcome[] = ["installed", "failed", "rolled_back", "broken"];
export interface RunReport { outcome: RunOutcome; reason: string | null; exit: number | null; version: string | null; /** Engine only: the folder an edited copy was kept in. */ backup: string | null; /** Engine only: skill folders preserved as user-owned during recovery. */ kept_skills: string[]; /** Engine only: changed agents left as the user's. */ kept_agents: string[] }

/** `setup_run`: an unknown outcome reads as broken, never as installed. */
export function parseSetupRun(v: unknown): RunReport | null {
  if (!obj(v) || !obj(v.report)) return null;
  const r = v.report;
  const reason = optText(r.reason, 64);
  const version = optText(r.version, 64);
  if (reason === undefined || version === undefined) return null;
  const outcome = OUTCOMES.includes(r.outcome as RunOutcome) ? (r.outcome as RunOutcome) : "broken";
  // A backup is one plain folder name under the work area, nothing else.
  const backup = typeof v.backup === "string" && /^backup-[A-Za-z0-9._-]{1,80}$/.test(v.backup) ? v.backup : null;
  const kept = entryNames(v.kept_skills);
  const keptAgents = entryNames(v.kept_agents);
  if (!kept || !keptAgents) return null;
  return { outcome, reason, exit: typeof r.exit === "number" ? r.exit : null, version, backup, kept_skills: [...new Set(kept)], kept_agents: [...new Set(keptAgents)] };
}
