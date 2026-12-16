// Whether Start is open for the agent this start runs on, and the one check in its way. Pure, so each case is one test.
//
// The core answers per agent (`start_for`, P3): a start on Codex is checked by Codex's own rows, never the classic
// engine's (owner decision D2), so a Mac with only Codex can start. A core without `start_for` (older build) is read
// as before: the classic `start_enabled` for every agent.
import type { Preflight, PreflightRow } from "../../ipc";

/** The rows a start on an agent other than Claude Code is checked by (the core's seated rows), first in line as its blocker. */
const OWN_ROWS: readonly string[] = ["Projects folder", "Git settings for agents", "git"];

export function startOpen(pre: Preflight, agent: string | undefined): boolean {
  const id = agent || "claude";
  const v = pre.start_for?.[id];
  return typeof v === "boolean" ? v : pre.start_enabled;
}

/** The check that holds this start, or null when nothing does. For a non-Claude agent, one of its own rows is named first. */
export function startBlocker(pre: Preflight, agent: string | undefined): PreflightRow | null {
  if (startOpen(pre, agent)) return null;
  const failing = pre.rows.filter((r) => !r.ok && !r.advisory);
  const own = agent && agent !== "claude" ? failing.find((r) => OWN_ROWS.includes(r.name)) : undefined;
  return own ?? failing[0] ?? null;
}
