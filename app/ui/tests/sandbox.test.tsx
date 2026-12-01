// AC-3.4.10 in the UI: the exact sandbox change is shown as a diff and applied only after the user's click, with a
// consent token minted for that plan's hash; the doctor's verdict and any rollback are shown.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { setTransport } from "../src/ipc";
import { diffLines, parseSandboxPlan, parseSandboxResult } from "../src/sandboxContract";
import { SandboxPanel, SandboxSheet, sandboxState } from "../src/screens/settings/SandboxSheet";
import { failure } from "../src/screens/orch/dgApi";
import { derive } from "../src/welcome/model";
import { S } from "../strings";
import { fakeIpc } from "./fakeIpc";

const C = S.sandbox;
const HASH = "ab".repeat(32);
/** The engine's shipped policy, read from the repository so the fixture is the real block. */
const POLICY = JSON.parse(readFileSync(resolve(__dirname, "../../../config/sandbox.json"), "utf8"));
const PLAN = {
  schema: "vajra.sandbox_plan/1",
  busy: false,
  plan: {
    schema: "vajra.sandbox_plan/1",
    settings: "/Users/me/.claude/settings.json",
    policy: "/Users/me/.claude/skills/vajra/config/sandbox.json",
    exists: true,
    changes: [
      { path: "sandbox.enabled", op: "set", before: false, after: true },
      { path: "sandbox.filesystem.denyWrite", op: "append", after: "~/Library/Application Support/VajraDesktop" },
      { path: "sandbox.network", op: "add", after: POLICY.settings.sandbox.network },
    ],
    hash: HASH,
  },
};

afterEach(() => {
  cleanup();
  setTransport();
});

describe("parseSandboxPlan", () => {
  it("reads a plan, a manual answer and another major as an update", () => {
    const r = parseSandboxPlan(PLAN);
    expect(r.ok && r.value.kind === "plan" && r.value.plan.changes.map((c) => c.op)).toEqual(["set", "append", "add"]);
    const m = parseSandboxPlan({ schema: "vajra.sandbox_plan/1", manual: "engine_missing" });
    expect(m.ok && m.value).toEqual({ kind: "manual", code: "engine_missing" });
    const u = parseSandboxPlan({ ...PLAN, schema: "vajra.sandbox_plan/2" });
    expect(!u.ok && u.reason).toBe("unsupported_version");
  });
  it("refuses a bad hash, an unknown op or a path with control characters", () => {
    expect(parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, hash: "x" } }).ok).toBe(false);
    expect(parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, changes: [{ path: "a", op: "delete", after: 1 }] } }).ok).toBe(false);
    expect(parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, changes: [{ path: "a\u001b[2J", op: "add", after: 1 }] } }).ok).toBe(false);
  });
  it("reads an unknown outcome as broken, never applied", () => {
    expect(parseSandboxResult({ outcome: "magic" })?.outcome).toBe("broken");
    expect(parseSandboxResult({ outcome: "applied", doctor: { active: true, lines: ["PASS x", 3] } })?.doctor).toEqual({ active: true, lines: ["PASS x"] });
  });
});

describe("diffLines", () => {
  it("shows the old value as removed, an appended entry and an added block line by line", () => {
    const r = parseSandboxPlan(PLAN);
    if (!r.ok || r.value.kind !== "plan") throw new Error("plan");
    const lines = diffLines(r.value.plan.changes);
    expect(lines[0]).toEqual({ sign: "-", text: "sandbox.enabled: false" });
    expect(lines[1]).toEqual({ sign: "+", text: "sandbox.enabled: true" });
    expect(lines[2]).toEqual({ sign: "+", text: "sandbox.filesystem.denyWrite[]: \"~/Library/Application Support/VajraDesktop\"" });
    expect(lines[3]).toEqual({ sign: "+", text: "sandbox.network: {" });
    // Every line of the added block is in the diff, so nothing is written that isn't shown.
    const shown = lines.slice(3).map((l) => l.text).join("\n").replace("sandbox.network: ", "");
    expect(JSON.parse(shown)).toEqual(POLICY.settings.sandbox.network);
  });
});

describe("state of the sandbox", () => {
  it("is on only when nothing is left to change, and a missing engine is its own state", () => {
    const r = parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, changes: [] } });
    expect(sandboxState(r.ok ? r.value : null)).toBe("on");
    const off = parseSandboxPlan(PLAN);
    expect(sandboxState(off.ok ? off.value : null)).toBe("off");
    expect(sandboxState({ kind: "manual", code: "engine_missing" })).toBe("needsEngine");
    expect(sandboxState(null)).toBe("unknown");
    // Setup's safety step: off needs you (the Director-General cannot be asked without it), on is ready, and before
    // the engine is in it waits for the engine rather than being a blocker of its own.
    const engine = { installed: true, command: "", state: "installed" as const, one_click: true, reason: null, line: null, agents_missing: 0 };
    const claude = { row: { id: "claude", name: "Claude Code", state: "installed" as const, version: "2.1", path: null, reason_code: null, commands: [], docs_url: "https://x.y", can_sign_in: true, one_click: false }, login: "signed_in" as const, startable: true };
    const at = (sandbox: "on" | "off" | "needsEngine") => derive({ picked: { id: "p", name: "n", root: "/r" }, tools: "ok", agents: [claude], engine, sandbox }).steps.safety;
    expect([at("off").kind, at("off").ready]).toEqual(["warn", false]);
    expect([at("on").kind, at("on").ready]).toEqual(["pass", true]);
    expect([at("needsEngine").kind, at("needsEngine").ready]).toEqual(["todo", false]);
  });
});

function sheet(replies: Record<string, unknown>, reload?: () => Promise<void>) {
  const ipc = fakeIpc(replies);
  setTransport(ipc.transport);
  render(<SandboxSheet reload={reload} />);
  return ipc;
}

describe("the sandbox sheet", () => {
  it("shows the exact change and writes nothing until Apply is clicked", async () => {
    const ipc = sheet({ sandbox_plan: PLAN });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    const diff = await screen.findByLabelText(C.diffLabel);
    expect(diff.textContent).toContain("~/Library/Application Support/VajraDesktop");
    expect(diff.textContent).toContain("− sandbox.enabled: false");
    expect(screen.getByText(PLAN.plan.settings)).toBeTruthy();
    expect(ipc.calls.map((c) => c.cmd)).toEqual(["sandbox_plan"]);
  });

  it("mints a token for the shown plan's hash on Apply and applies with that token only", async () => {
    let reloaded = 0;
    const ipc = sheet({
      sandbox_plan: PLAN,
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: { outcome: "applied", reason: null, backup: "/data/sandbox-backups/settings-1.json", doctor: { active: true, exit: 0, lines: ["PASS  Vajra Desktop app dir write-protected by the OS sandbox (denyWrite active)"] } },
    }, async () => { reloaded++; });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    fireEvent.click(await screen.findByRole("button", { name: C.apply }));
    expect(await screen.findByText(C.outcome.applied)).toBeTruthy();
    expect(ipc.calls.map((c) => c.cmd)).toEqual(["sandbox_plan", "sandbox_consent", "sandbox_apply"]);
    expect(ipc.calls[1].args).toEqual({ hash: HASH });
    expect(ipc.calls[2].args).toEqual({ token: "t".repeat(32) });
    expect(screen.getByLabelText(C.doctorLines).textContent).toContain("denyWrite active");
    expect(screen.getByText(C.backup("/data/sandbox-backups/settings-1.json"))).toBeTruthy();
    await waitFor(() => expect(reloaded).toBe(1));
  });

  it("never sends the user to another app or says cloud", () => {
    const all = JSON.stringify(S.sandbox) + JSON.stringify({ ...S.welcome.safety, guardDetails: "" });
    // The owner's "what is a cloud sandbox": the word does not appear at all, not even to deny it.
    expect(all).not.toMatch(/\/sandbox|cloud|Claude Code|enable-sandbox/i);
  });

  it("says the old file was put back when the doctor check fails", async () => {
    sheet({
      sandbox_plan: PLAN,
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: { outcome: "rolled_back", reason: "doctor_failed", backup: "/b.json", doctor: { active: false, lines: ["WARN  Vajra Desktop denyWrite not active"] } },
    });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    fireEvent.click(await screen.findByRole("button", { name: C.apply }));
    expect(await screen.findByText(C.outcome.rolled_back)).toBeTruthy();
    expect(screen.queryByText(C.restart)).toBeNull();
  });

  it.each([null, "/backup.json"])("reports a newer settings save without asking to overwrite it (backup: %s)", async (backup) => {
    const ipc = sheet({ sandbox_plan: PLAN, sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: { outcome: "broken", reason: "settings_changed", backup, doctor: { active: false, lines: ["WARN sandbox inactive"] } } });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    fireEvent.click(await screen.findByRole("button", { name: C.apply }));
    expect(await screen.findByText(/Your newer changes were left alone/)).toBeTruthy();
    expect(screen.queryByText(C.outcome.broken)).toBeNull();
    if (backup) expect(screen.getByText(C.backup(backup))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    await screen.findByRole("button", { name: C.apply });
    expect(ipc.calls.filter((c) => c.cmd === "sandbox_plan").length).toBe(2);
  });

  it("asks again when the consent is refused, and offers no Apply while something is live", async () => {
    sheet({ sandbox_plan: PLAN, sandbox_consent: { token: "t".repeat(32) }, sandbox_apply: () => { throw { error: "consent_required", detail: "x" }; } });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    fireEvent.click(await screen.findByRole("button", { name: C.apply }));
    expect(await screen.findByText(C.refused.consent_required)).toBeTruthy();
    cleanup();
    const ipc = sheet({ sandbox_plan: { ...PLAN, busy: true } });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    expect(await screen.findByText(C.busy)).toBeTruthy();
    const apply = screen.getByRole("button", { name: C.apply });
    expect(apply.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(apply);
    expect(ipc.calls.map((c) => c.cmd)).toEqual(["sandbox_plan"]);
  });

  it("reads busy again with Check again, so Apply comes back once the run or terminal has closed", async () => {
    let live = true;
    const ipc = sheet({ sandbox_plan: () => ({ ...PLAN, busy: live }) });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    expect(await screen.findByText(C.busy)).toBeTruthy();
    expect(screen.getByRole("button", { name: C.apply }).getAttribute("aria-disabled")).toBe("true");
    live = false;
    fireEvent.click(screen.getByRole("button", { name: C.checkAgain }));
    await waitFor(() => expect(screen.queryByText(C.busy)).toBeNull());
    expect(screen.getByRole("button", { name: C.apply }).getAttribute("aria-disabled")).not.toBe("true");
    expect(screen.queryByRole("button", { name: C.checkAgain })).toBeNull();
    expect(ipc.calls.map((c) => c.cmd)).toEqual(["sandbox_plan", "sandbox_plan"]);
  });

  it("explains a manual answer in words", async () => {
    sheet({ sandbox_plan: { schema: "vajra.sandbox_plan/1", manual: "settings_link" } });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    expect(await screen.findByText(C.manual.settings_link)).toBeTruthy();
  });
});

describe("Settings > Providers > OS sandbox", () => {
  it("shows the state, and no sheet once the policy is in", async () => {
    setTransport(fakeIpc({ sandbox_plan: { ...PLAN, plan: { ...PLAN.plan, changes: [] } } }).transport);
    render(<SandboxPanel />);
    const panel = screen.getByRole("region", { name: C.title });
    await waitFor(() => expect(within(panel).getByText(C.state.on)).toBeTruthy());
    expect(within(panel).queryByRole("button", { name: C.review })).toBeNull();
  });

  it("keeps the apply's result readable after the refreshed state reads On", async () => {
    let applied = false;
    setTransport(fakeIpc({
      sandbox_plan: () => (applied ? { ...PLAN, plan: { ...PLAN.plan, changes: [] } } : PLAN),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => { applied = true; return { outcome: "applied", reason: null, backup: "/data/sandbox-backups/settings-1.json", doctor: { active: true, lines: ["PASS  x (denyWrite active)"] } }; },
    }).transport);
    render(<SandboxPanel />);
    const panel = screen.getByRole("region", { name: C.title });
    fireEvent.click(await within(panel).findByRole("button", { name: C.review }));
    fireEvent.click(await within(panel).findByRole("button", { name: C.apply }));
    await waitFor(() => expect(within(panel).getByText(C.state.on)).toBeTruthy());
    expect(within(panel).getByText(C.outcome.applied)).toBeTruthy();
    expect(within(panel).getByLabelText(C.doctorLines).textContent).toContain("denyWrite active");
    expect(within(panel).getByText(C.backup("/data/sandbox-backups/settings-1.json"))).toBeTruthy();
    expect(within(panel).getByText(C.restart)).toBeTruthy();
  });
});

describe("the Director-General's sandbox refusal", () => {
  it("carries the action that opens the reviewed change", () => {
    const f = failure({ error: "lead_guard_missing", detail: "needs the sandbox", action: "enable_sandbox" });
    expect(f.action).toBe("enable_sandbox");
    expect(failure({ error: "lead_guard_missing", detail: "pre-tool-use.sh is missing" }).action).toBeUndefined();
  });
});
