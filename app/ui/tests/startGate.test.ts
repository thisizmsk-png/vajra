// P3: Start follows the core's answer for the agent it runs on (owner decision D2: a Codex start is checked by its own rows).
import { describe, expect, it } from "vitest";
import { startBlocker, startOpen } from "../src/screens/home/startGate";

const row = (name: string, ok: boolean, advisory = false) => ({ name, ok, detail: ok ? "ok" : "broken", fix: "", advisory });

describe("startOpen and startBlocker", () => {
  const codexOnly = { rows: [row("claude", false), row("hooks registered", false), row("git", true)], start_enabled: false, start_for: { claude: false, codex: true } };

  it("opens a Codex start the core allows while the classic engine's checks fail", () => {
    expect(startOpen(codexOnly, "codex")).toBe(true);
    expect(startBlocker(codexOnly, "codex")).toBeNull();
  });

  it("holds a Claude Code start (and an unset agent) on the classic answer", () => {
    expect(startOpen(codexOnly, "claude")).toBe(false);
    expect(startOpen(codexOnly, undefined)).toBe(false);
    expect(startBlocker(codexOnly, undefined)?.name).toBe("claude");
  });

  it("names a Codex start's own failing row first, never a classic engine row ahead of it", () => {
    const both = { rows: [row("claude", false), row("git", false)], start_enabled: false, start_for: { claude: false, codex: false } };
    expect(startBlocker(both, "codex")?.name).toBe("git");
    expect(startBlocker(both, "claude")?.name).toBe("claude");
  });

  it("reads an older core without start_for as the classic answer for every agent", () => {
    const old = { rows: [row("claude", false)], start_enabled: false };
    expect(startOpen(old, "codex")).toBe(false);
    expect(startOpen({ ...old, start_enabled: true }, "codex")).toBe(true);
  });

  it("never names an advisory row as the blocker", () => {
    const pre = { rows: [row("sandbox", false, true), row("git", false)], start_enabled: false, start_for: { codex: false } };
    expect(startBlocker(pre, "codex")?.name).toBe("git");
  });
});
