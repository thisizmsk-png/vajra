// Token use per run and per worker: figures read the way a person reads them, "Not reported" never 0, and the run's
// total is the sum of its workers' rows.
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { RunLogEntry } from "../src/ipc";
import { RunTokens, what } from "../src/screens/run/RunLog";
import { addTokens, parseTokens, short, tokensText, totalOf, workerUses } from "../src/tokens";
import { S } from "../strings";

afterEach(cleanup);

const at = Date.UTC(2026, 10, 30, 12, 0, 0);
const entry = (seq: number, kind: string, body: unknown): RunLogEntry => ({ v: 1, seq, prev: `h${seq - 1}`, at_ms: at + seq, source: "core", kind, body, hash: `h${seq}` });
const claude = { fresh: 12, cache_write: 300, cache_read: 4000, output: 55 };
const codex = { fresh: 600, cache_write: null, cache_read: 600, output: 60 };
const log = [
  entry(1, "worker_receipt", { task: "t1", ticket: "r1.t1.r1", tokens: claude }),
  entry(2, "worker_receipt", { task: "t3", ticket: "r1.t3.r1", tokens: codex }),
  entry(3, "run_receipt", { workers: 2, tokens: { fresh: 612, cache_write: 300, cache_read: 4600, output: 115 } }),
];

describe("reading token counts", () => {
  it("says 842, 12.4k and 1.3M, and never a bare 0 for a category nobody reported", () => {
    expect([short(842), short(12_400), short(12_000), short(1_300_000)]).toEqual(["842", "12.4k", "12k", "1.3M"]);
    expect(tokensText(12_400)).toBe("12.4k tokens");
    expect(tokensText(1)).toBe("1 token");
    expect(tokensText(null)).toBe("Not reported");
  });

  it("keeps a missing or malformed category as not reported, and a total with nothing reported as null", () => {
    expect(parseTokens({ fresh: 5, output: -1, cache_read: "9" })).toEqual({ fresh: 5, cache_write: null, cache_read: null, output: null });
    expect(parseTokens(null)).toBeNull();
    expect(totalOf({ fresh: null, cache_write: null, cache_read: null, output: null })).toBeNull();
  });

  it("adds workers field by field and leaves a category none of them reported not reported", () => {
    const sum = addTokens([claude, { ...codex }]);
    expect(sum).toEqual({ fresh: 612, cache_write: 300, cache_read: 4600, output: 115 });
    expect(totalOf(sum)).toBe((totalOf(claude) ?? 0) + (totalOf(codex) ?? 0));
    expect(addTokens([codex, codex]).cache_write).toBeNull();
  });

  it("reads worker rows only from worker_receipt entries", () => {
    expect(workerUses(log).map((u) => u.task)).toEqual(["t1", "t3"]);
  });
});

describe("RunTokens", () => {
  it("shows the run total and one row per worker, with Not reported where a provider gave nothing", () => {
    render(<RunTokens entries={log} />);
    expect(screen.getByText("This run used 5.6k tokens across 2 workers.")).toBeTruthy();
    const t = screen.getByRole("table", { name: S.tokens.table });
    const rows = within(t).getAllByRole("row").slice(1).map((r) => within(r).getAllByRole("cell").map((c) => c.textContent));
    expect(rows).toEqual([
      ["t1", "12", "55", "4k", "300", "4.4k"],
      ["t3", "600", "60", "600", "Not reported", "1.3k"],
    ]);
  });

  it("shows the total the core logged, and says so when the rows don't add up to it", () => {
    const forged = [log[0], log[1], entry(3, "run_receipt", { workers: 2, tokens: { fresh: 1, cache_write: null, cache_read: null, output: 1 } })];
    render(<RunTokens entries={forged} />);
    expect(screen.getByText("This run used 2 tokens across 2 workers.")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toBe(S.tokens.mismatch);
  });

  it("a resumed run, two app lives each with their own worker receipts and run receipt, adds up with no warning", () => {
    const life2 = [
      entry(4, "worker_receipt", { task: "t4", ticket: "r1.t4.r1", tokens: { fresh: 100, cache_write: null, cache_read: 50, output: 10 } }),
      entry(5, "run_receipt", { workers: 1, tokens: { fresh: 100, cache_write: null, cache_read: 50, output: 10 } }),
    ];
    render(<RunTokens entries={[...log, ...life2]} />);
    expect(screen.getByText("This run used 5.8k tokens across 3 workers.")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows nothing before any worker has reported", () => {
    const { container } = render(<RunTokens entries={[entry(1, "run_started", { resumed_from: null })]} />);
    expect(container.textContent).toBe("");
  });
});

describe("the run log's own lines", () => {
  it("says what each worker and the run used", () => {
    expect(what(log[0])).toBe("t1 used 4.4k tokens");
    expect(what(log[2])).toBe("The run used 5.6k tokens across 2 workers");
  });

  it("names a worker still running at the end as not counted in the run's total (#301 R5)", () => {
    const gone = entry(9, "worker_unreported", { task: "t9", ticket: "r1.t9.r1", why: "still running at the run's end" });
    expect(what(gone)).toBe("t9 was still running at the end; its tokens are not in the run's total");
    render(<RunTokens entries={[...log, gone]} />);
    expect(screen.getByText(S.tokens.unreported("t9"))).toBeTruthy();
    cleanup();
    render(<RunTokens entries={log} />);
    expect(screen.queryByText(/Not counted/)).toBeNull();
  });
  it("names an unreported worker even when there are no receipts", () => {
    const gone = entry(1, "worker_unreported", { task: "t9" });
    render(<RunTokens entries={[gone]} />);
    expect(screen.getByText(S.tokens.unreported("t9"))).toBeTruthy();
  });
});
