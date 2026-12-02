// Token use as the core records it: per agent session ("worker") and per run. A category the provider's CLI did not
// report is null, never 0, and is drawn as "Not reported". Nothing here is estimated: the run's figures are the sum of
// the workers' (the core signs that sum in the run log; this only adds it up the same way to show it).
import { S } from "../strings";

export type Tokens = { fresh: number | null; cache_write: number | null; cache_read: number | null; output: number | null };

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const count = (v: unknown): number | null => (typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : null);

/** Absent or malformed reads as "no figures"; a missing or bad category reads as not reported. */
export function parseTokens(v: unknown): Tokens | null {
  if (!isObj(v)) return null;
  return { fresh: count(v.fresh), cache_write: count(v.cache_write), cache_read: count(v.cache_read), output: count(v.output) };
}

/** The sum of the categories that were reported; null when none was. */
export function totalOf(t: Tokens): number | null {
  const parts = [t.fresh, t.cache_write, t.cache_read, t.output].filter((x): x is number => x !== null);
  return parts.length ? parts.reduce((a, b) => a + b, 0) : null;
}

/** Field-by-field sum; a category no one reported stays not reported. */
export function addTokens(list: readonly Tokens[]): Tokens {
  const add = (pick: (t: Tokens) => number | null) => {
    const xs = list.map(pick).filter((x): x is number => x !== null);
    return xs.length ? xs.reduce((a, b) => a + b, 0) : null;
  };
  return { fresh: add((t) => t.fresh), cache_write: add((t) => t.cache_write), cache_read: add((t) => t.cache_read), output: add((t) => t.output) };
}

/** "842", "12.4k", "1.3M": a count the way a person reads it. */
export function short(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${Math.round(n / 100) / 10}k`.replace(/^(\d+)\.0k$/, "$1k");
  return `${Math.round(n / 100_000) / 10}M`.replace(/^(\d+)\.0M$/, "$1M");
}

/** "12.4k tokens", or "Not reported". */
export const tokensText = (n: number | null): string => (n === null ? S.tokens.notReported : S.tokens.count(short(n), n));

/** A table cell: "12.4k", or "Not reported"; the column's caption already says tokens. */
export const figure = (n: number | null): string => (n === null ? S.tokens.notReported : short(n));

/** One worker row from a run log entry's body (`worker_receipt`). */
export type WorkerUse = { task: string; ticket: string; tokens: Tokens };

export function workerUses(entries: readonly { kind: string; body?: unknown }[]): WorkerUse[] {
  const out: WorkerUse[] = [];
  for (const e of entries) {
    if (e.kind !== "worker_receipt" || !isObj(e.body)) continue;
    const tokens = parseTokens(e.body.tokens);
    if (tokens) out.push({ task: typeof e.body.task === "string" ? e.body.task : "", ticket: typeof e.body.ticket === "string" ? e.body.ticket : "", tokens });
  }
  return out;
}

/** The run's total as the core logged it, or null when none is logged yet. A resumed run appends to the same log, and each
 *  app life logs its own `run_receipt` for its own workers, so the total is the sum of every one. */
export function runTotal(entries: readonly { kind: string; body?: unknown }[]): Tokens | null {
  const each: Tokens[] = [];
  for (const e of entries) {
    if (e.kind !== "run_receipt" || !isObj(e.body)) continue;
    const t = parseTokens(e.body.tokens);
    if (t) each.push(t);
  }
  return each.length ? addTokens(each) : null;
}
