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
import { noteSandboxApply } from "../src/welcome/facts";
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
  it("keeps a kept apply that did not land and drops one that says applied (bhishma-335 N5)", () => {
    const broken = parseSandboxPlan({ ...PLAN, last_apply: { outcome: "rolled_back", reason: "doctor_failed", backup: null, doctor: null } });
    expect(broken.ok && broken.value.lastApply?.outcome).toBe("rolled_back");
    const applied = parseSandboxPlan({ ...PLAN, last_apply: { outcome: "applied", backup: null, doctor: null } });
    expect(applied.ok && applied.value.lastApply).toBeUndefined();
    const junk = parseSandboxPlan({ ...PLAN, last_apply: "broken" });
    expect(junk.ok && junk.value.lastApply).toBeUndefined();
  });

  it("refuses a bad hash, an unknown op or a path with control characters", () => {
    expect(parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, hash: "x" } }).ok).toBe(false);
    expect(parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, changes: [{ path: "a", op: "delete", after: 1 }] } }).ok).toBe(false);
    expect(parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, changes: [{ path: "a\u001b[2J", op: "add", after: 1 }] } }).ok).toBe(false);
  });
  it("reads an unknown outcome as broken, never applied", () => {
    expect(parseSandboxResult({ outcome: "magic" })?.outcome).toBe("broken");
    expect(parseSandboxResult({ outcome: "applied", doctor: { active: true, lines: ["PASS x", 3] } })?.doctor).toEqual({ active: true, hooks: false, lines: ["PASS x"] });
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
  it("identifies the retained hook in Settings with the sandbox On", async () => {
    const command = "echo 'checking pre-tool-use.sh'";
    const f = fakeIpc({ sandbox_plan: { ...PLAN, plan: { ...PLAN.plan, changes: [], warnings: [{ path: "hooks.PreToolUse", code: "hook_runs_vajra", value: command }] } } });
    setTransport(f.transport);
    render(<SandboxPanel />);
    expect(await screen.findByText(command)).toBeTruthy();
    expect(screen.getByText("This retained command mentions a Vajra hook script.")).toBeTruthy();
    expect(screen.getByText(C.state.on)).toBeTruthy();
    expect(screen.queryByRole("button", { name: C.apply })).toBeNull();
  });

  it("is on only when nothing is left to change, and a missing engine is its own state", () => {
    const r = parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, changes: [] } });
    expect(sandboxState(r.ok ? r.value : null)).toBe("on");
    const off = parseSandboxPlan(PLAN);
    expect(sandboxState(off.ok ? off.value : null)).toBe("off");
    expect(sandboxState({ kind: "manual", code: "engine_missing" })).toBe("needsEngine");
    expect(sandboxState(null)).toBe("unknown");
    // Setup needs the sandbox configuration and waits for the engine that supplies it.
    const engine = { installed: true, command: "", state: "installed" as const, one_click: true, reason: null, line: null, agents_missing: 0 };
    const claude = { row: { id: "claude", name: "Claude Code", state: "installed" as const, version: "2.1", path: null, reason_code: null, commands: [], docs_url: "https://x.y", can_sign_in: true, one_click: false }, login: "signed_in" as const, startable: true };
    const at = (sandbox: "on" | "off" | "needsEngine", recovered?: "broken" | "rolled_back" | "applied") => derive({ picked: { id: "p", name: "n", root: "/r" }, tools: "ok", agents: [claude], engine, sandbox, recovered }).steps.safety;
    expect([at("off").kind, at("off").ready, at("off").word, at("off").summary]).toEqual(["warn", false, S.welcome.word.warn, S.welcome.safety.offSummary]);
    expect([at("on").kind, at("on").ready]).toEqual(["pass", true]);
    expect([at("needsEngine").kind, at("needsEngine").ready]).toEqual(["todo", false]);
    // An interrupted change the core could not keep never reads as ready.
    expect(at("on", "broken")).toMatchObject({ kind: "fail", ready: false });
    expect(at("on", "rolled_back")).toMatchObject({ kind: "warn", ready: false });
    expect(at("on", "applied")).toMatchObject({ kind: "pass", ready: true });
  });

  it("reads the owner's weakening settings as 'your settings weaken this', never On (L4)", () => {
    const weak = parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, changes: [], warnings: [{ path: "sandbox.excludedCommands", code: "weakens", value: ["docker"] }] } });
    expect(sandboxState(weak.ok ? weak.value : null)).toBe("weakened");
    // bhishma-335 N3: a kept hook that also runs a Vajra hook is a note on the plan, not a hole: still On.
    const note = parseSandboxPlan({ ...PLAN, plan: { ...PLAN.plan, changes: [], warnings: [{ path: "hooks.PreToolUse", code: "hook_runs_vajra", value: "my-timer bash x" }] } });
    expect(sandboxState(note.ok ? note.value : null)).toBe("on");
    expect(S.sandbox.warning.hook_runs_vajra).toBeTruthy();
    expect(S.sandbox.warning.own_proxy).toBeTruthy();
    const engine = { installed: true, command: "", state: "installed" as const, one_click: true, reason: null, line: null, agents_missing: 0 };
    const claude = { row: { id: "claude", name: "Claude Code", state: "installed" as const, version: "2.1", path: null, reason_code: null, commands: [], docs_url: "https://x.y", can_sign_in: true, one_click: false }, login: "signed_in" as const, startable: true };
    const s = derive({ picked: { id: "p", name: "n", root: "/r" }, tools: "ok", agents: [claude], engine, sandbox: "weakened" }).steps.safety;
    expect(s).toMatchObject({ kind: "warn", word: S.welcome.safety.weakenedWord, summary: S.welcome.safety.weakenedSummary });
    expect(s.summary).not.toBe(S.welcome.safety.onSummary);
    expect(C.state.weakened).toBe("Your settings weaken this");
    expect(C.warning.weakens).toBeTruthy();
  });

  it("keeps a direct apply's non-applied result over a plan that reads On (L9)", () => {
    const engine = { installed: true, command: "", state: "installed" as const, one_click: true, reason: null, line: null, agents_missing: 0 };
    const claude = { row: { id: "claude", name: "Claude Code", state: "installed" as const, version: "2.1", path: null, reason_code: null, commands: [], docs_url: "https://x.y", can_sign_in: true, one_click: false }, login: "signed_in" as const, startable: true };
    const at = (lastApply: "broken" | "rolled_back" | "not_active" | null) => derive({ picked: { id: "p", name: "n", root: "/r" }, tools: "ok", agents: [claude], engine, sandbox: "on", lastApply }).steps.safety;
    expect(at("broken")).toMatchObject({ kind: "fail", ready: false, summary: S.welcome.safety.applyBroken });
    expect(at("rolled_back")).toMatchObject({ kind: "warn", ready: false, summary: S.welcome.safety.applyUndone });
    expect(at("not_active")).toMatchObject({ kind: "warn", ready: false });
    expect(at(null)).toMatchObject({ kind: "pass", ready: true });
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
    const retained = "sandbox.filesystem.allowWrite";
    const ipc = sheet({
      sandbox_plan: { ...PLAN, plan: { ...PLAN.plan, warnings: [{ path: retained, code: "weakens", value: ["/tmp/work"] }] } },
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
    const changes = screen.getByText(S.welcome.safety.appliedDetails).closest("details")!;
    expect(changes.open).toBe(false);
    expect(within(changes).getByText(retained)).toBeTruthy();
    expect(within(changes).getByText("/tmp/work")).toBeTruthy();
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

  it("offers a fresh guard-only review after an interrupted Apply rolls back", async () => {
    const nextHash = "cd".repeat(32);
    let requests = 0;
    const ipc = fakeIpc({
      sandbox_plan: () => ({ ...PLAN, plan: { ...PLAN.plan, hash: requests++ === 0 ? HASH : nextHash,
        changes: [{ block: "hooks", path: "hooks.PostToolUse", op: "set", after: [] }] } }),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: { outcome: "rolled_back", reason: "doctor_failed", guard_only: true, doctor: { active: false, hooks: false, exit: null, lines: [] } },
    });
    setTransport(ipc.transport);
    render(<SandboxSheet start guardOnly guardProjectId="project-a" />);
    fireEvent.click(await screen.findByRole("button", { name: C.apply }));
    expect(await screen.findByText(C.outcome.rolled_back)).toBeTruthy();
    expect(requests).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    const apply = await screen.findByRole("button", { name: C.apply });
    expect(screen.queryByText(C.outcome.rolled_back)).toBeNull();
    fireEvent.click(apply);
    await screen.findByText(C.outcome.rolled_back);
    expect(ipc.calls.filter((c) => c.cmd === "sandbox_plan").map((c) => c.args?.projectId)).toEqual(["project-a", "project-a"]);
    expect(ipc.calls.filter((c) => c.cmd === "sandbox_consent").map((c) => c.args?.hash)).toEqual([HASH, nextHash]);
  });

  it("keeps a directly opened full sheet read-only until pending journal recovery clears", async () => {
    let phase: "unreadable" | "busy" | "done" = "unreadable";
    const ipc = fakeIpc({ sandbox_plan: () => ({
      ...PLAN, recovery_pending: phase !== "done",
      ...(phase === "unreadable" ? { recovered: { outcome: "broken", reason: "journal_unreadable" } } : {}),
    }) });
    setTransport(ipc.transport);
    render(<SandboxSheet start />);
    expect(await screen.findByText(C.moveUnreadableJournal)).toBeTruthy();
    expect(screen.queryByRole("button", { name: C.apply })).toBeNull();

    phase = "busy";
    fireEvent.click(screen.getByRole("button", { name: C.checkAgain }));
    expect(await screen.findByText(C.moveUnreadableJournal)).toBeTruthy();
    expect(screen.queryByRole("button", { name: C.apply })).toBeNull();
    expect(ipc.calls.map(({ cmd }) => cmd)).toEqual(["sandbox_plan", "sandbox_plan"]);
    await waitFor(() => expect(screen.getByRole("button", { name: C.checkAgain }).getAttribute("aria-disabled")).not.toBe("true"));

    phase = "done";
    fireEvent.click(screen.getByRole("button", { name: C.checkAgain }));
    expect(await screen.findByRole("button", { name: C.apply })).toBeTruthy();
    expect(screen.queryByText(C.moveUnreadableJournal)).toBeNull();
    expect(ipc.calls.map(({ cmd }) => cmd)).toEqual(["sandbox_plan", "sandbox_plan", "sandbox_plan"]);
  });

  it("reviews an empty guard-only plan again after an interrupted Verify", async () => {
    let attempts = 0;
    const ipc = fakeIpc({
      sandbox_plan: { ...PLAN, plan: { ...PLAN.plan, changes: [] } },
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => ++attempts === 1
        ? { outcome: "not_active", reason: "nothing_to_change", guard_only: true, doctor: { active: false, hooks: false, exit: null, lines: [] } }
        : { outcome: "applied", reason: "nothing_to_change", guard_only: true },
    });
    setTransport(ipc.transport);
    render(<SandboxSheet start verify guardOnly guardProjectId="project-a" />);
    fireEvent.click(await screen.findByRole("button", { name: C.verify }));
    expect(await screen.findByText(C.outcome.not_active)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    fireEvent.click(await screen.findByRole("button", { name: C.verify }));
    expect(await screen.findByText(C.guardApplied)).toBeTruthy();
    expect(ipc.calls.filter((c) => c.cmd === "sandbox_plan").map((c) => c.args?.projectId)).toEqual(["project-a", "project-a"]);
  });

  it("reviews a fresh guard-only plan in place when empty Verify detects a newer save", async () => {
    const nextHash = "cd".repeat(32);
    let changed = false;
    const ipc = fakeIpc({
      sandbox_plan: () => ({ ...PLAN, plan: { ...PLAN.plan, hash: changed ? nextHash : HASH,
        changes: changed ? [{ block: "hooks", path: "hooks.PostToolUse", op: "set", after: [] }] : [] } }),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => {
        changed = true;
        return { outcome: "broken", reason: "settings_changed", guard_only: true };
      },
    });
    setTransport(ipc.transport);
    render(<SandboxSheet start verify guardOnly />);
    fireEvent.click(await screen.findByRole("button", { name: C.verify }));
    expect(await screen.findByText(C.settingsChanged)).toBeTruthy();
    expect(screen.queryByText(C.guardAlready)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    expect((await screen.findByLabelText(C.diffLabel)).textContent).toContain("hooks.PostToolUse");
    expect(screen.getByRole("button", { name: C.apply })).toBeTruthy();
    expect(ipc.calls.filter((c) => c.cmd === "sandbox_plan").map((c) => c.args?.guardOnly)).toEqual([true, true]);
    expect(ipc.calls.filter((c) => c.cmd === "sandbox_consent").map((c) => c.args?.hash)).toEqual([HASH]);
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

  it("refreshes a busy empty guard Verify without reopening the sheet", async () => {
    let live = true;
    const ipc = fakeIpc({
      sandbox_plan: () => ({ ...PLAN, busy: live, plan: { ...PLAN.plan, changes: [], blocks: [] } }),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: { outcome: "applied", reason: "nothing_to_change", guard_only: true },
    });
    setTransport(ipc.transport);
    render(<SandboxSheet start guardOnly verify guardProjectId="project-a" />);
    expect((await screen.findByRole("button", { name: C.verify })).getAttribute("aria-disabled")).toBe("true");
    live = false;
    fireEvent.click(screen.getByRole("button", { name: C.checkAgain }));
    const verify = await screen.findByRole("button", { name: C.verify });
    expect(verify.getAttribute("aria-disabled")).not.toBe("true");
    fireEvent.click(verify);
    await waitFor(() => expect(ipc.calls.map(({ cmd }) => cmd)).toEqual(["sandbox_plan", "sandbox_plan", "sandbox_consent", "sandbox_apply"]));
  });

  it("reviews a fresh guard plan after linked settings are replaced", async () => {
    let linked = true;
    const guardPlan = { ...PLAN, plan: { ...PLAN.plan,
      changes: [{ block: "hooks", path: "hooks.PostToolUse", op: "set", after: [] }] } };
    const ipc = fakeIpc({ sandbox_plan: () => linked ? { schema: "vajra.sandbox_plan/1", manual: "settings_link" } : guardPlan });
    setTransport(ipc.transport);
    render(<SandboxSheet start guardOnly guardProjectId="project-a" />);
    expect(await screen.findByText(C.manual.settings_link)).toBeTruthy();
    linked = false;
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    expect(await screen.findByRole("button", { name: C.apply })).toBeTruthy();
    expect(ipc.calls.map(({ args }) => args?.projectId)).toEqual(["project-a", "project-a"]);
  });

  it("explains a manual answer in words", async () => {
    sheet({ sandbox_plan: { schema: "vajra.sandbox_plan/1", manual: "settings_link" } });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    expect(await screen.findByText(C.manual.settings_link)).toBeTruthy();
  });
});

/** The engine's shipped hooks, read from the repository. */
const HOOKS = JSON.parse(readFileSync(resolve(__dirname, "../../../hooks/hooks.json"), "utf8"));
const STALE = { type: "command", command: "bash \"$HOME/.claude/skills/vajra/hooks/old.sh\"" };
const BOTH = {
  ...PLAN,
  plan: {
    ...PLAN.plan,
    hooks: "/Users/me/.claude/skills/vajra/hooks/hooks.json",
    blocks: ["sandbox", "hooks"],
    changes: [
      { block: "sandbox", path: "sandbox.enabled", op: "set", before: false, after: true },
      { block: "hooks", path: "hooks.PreToolUse", op: "remove", before: STALE, after: null },
      { block: "hooks", path: "hooks.PreToolUse", op: "append", after: HOOKS.hooks.PreToolUse[0] },
    ],
    warnings: [{ path: "sandbox.network.allowAllUnixSockets", code: "sockets_all_open", value: true }],
  },
};

describe("one approval for the sandbox and the guard hooks", () => {
  it("reads both blocks, a removed stale hook and the owner's socket warning", () => {
    const r = parseSandboxPlan(BOTH);
    if (!r.ok || r.value.kind !== "plan") throw new Error("plan");
    expect(r.value.plan.blocks).toEqual(["sandbox", "hooks"]);
    expect(r.value.plan.changes.map((c) => [c.block, c.op])).toEqual([["sandbox", "set"], ["hooks", "remove"], ["hooks", "append"]]);
    expect(r.value.plan.warnings).toEqual([{ path: "sandbox.network.allowAllUnixSockets", code: "sockets_all_open", value: true }]);
    // An unknown block is refused, not shown as something else.
    expect(parseSandboxPlan({ ...BOTH, plan: { ...BOTH.plan, changes: [{ block: "permissions", path: "a", op: "add", after: 1 }] } }).ok).toBe(false);
  });

  it("shows a removed hook in full as − lines and the engine's hook in full as + lines", () => {
    const r = parseSandboxPlan(BOTH);
    if (!r.ok || r.value.kind !== "plan") throw new Error("plan");
    const lines = diffLines(r.value.plan.changes);
    const removed = lines.filter((l) => l.sign === "-").slice(1);
    expect(removed[0].text).toBe("hooks.PreToolUse[]: {");
    expect(JSON.parse(removed.map((l) => l.text).join("\n").replace("hooks.PreToolUse[]: ", ""))).toEqual(STALE);
    const added = lines.slice(lines.findIndex((l) => l.text.startsWith("hooks.PreToolUse[]") && l.sign === "+"));
    expect(JSON.parse(added.map((l) => l.text).join("\n").replace("hooks.PreToolUse[]: ", ""))).toEqual(HOOKS.hooks.PreToolUse[0]);
  });

  it("names the guard's file, says one approval covers both, and shows the socket warning", async () => {
    sheet({ sandbox_plan: BOTH });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    expect(await screen.findByText(C.blocks)).toBeTruthy();
    expect(screen.getByText(BOTH.plan.hooks)).toBeTruthy();
    expect(screen.getByText(C.warning.sockets_all_open)).toBeTruthy();
    expect(screen.getByLabelText(C.diffLabel).textContent).toContain("old.sh");
  });

  it("says how an interrupted change was finished before the plan was read", async () => {
    sheet({ sandbox_plan: { ...BOTH, plan: { ...BOTH.plan, changes: [], blocks: [], warnings: [] }, recovered: { outcome: "rolled_back", reason: "recovered", backup: "/b.json", doctor: { active: false, hooks: false, lines: [] } } } });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    expect(await screen.findByText(C.recovered)).toBeTruthy();
    expect(screen.getByText(C.outcome.rolled_back)).toBeTruthy();
    expect(screen.getByText(C.already)).toBeTruthy();
  });

  it.each([true, undefined])("uses recorded guard scope %s for a recovered apply with both doctor flags set", async (guardOnly) => {
    sheet({ sandbox_plan: {
      ...BOTH,
      plan: { ...BOTH.plan, changes: [], blocks: [], warnings: [] },
      recovered: { outcome: "applied", reason: "recovered", guard_only: guardOnly, doctor: { active: true, hooks: true, lines: [] } },
    } });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    expect(await screen.findByText(guardOnly ? C.guardApplied : C.outcome.applied)).toBeTruthy();
    if (guardOnly) expect(screen.getByText(/settings acceptance is unverified/i)).toBeTruthy();
    expect(screen.queryByText(guardOnly ? C.outcome.applied : C.guardApplied)).toBeNull();
  });

  it("reads the hooks verdict, and a plan with no block names reads as the sandbox's", () => {
    expect(parseSandboxResult({ outcome: "applied", doctor: { active: true, hooks: true, lines: [] } })?.doctor?.hooks).toBe(true);
    expect(parseSandboxResult({ outcome: "applied", doctor: { active: true, lines: [] } })?.doctor?.hooks).toBe(false);
    const r = parseSandboxPlan(PLAN);
    expect(r.ok && r.value.kind === "plan" && r.value.plan.blocks).toEqual(["sandbox"]);
  });

  it("explains a tampered or other-version engine in words", () => {
    for (const code of ["policy_changed", "hooks_changed", "hook_script_changed", "hooks_unreadable", "policy_refused"]) expect(C.manual[code]).toBeTruthy();
  });
});

describe("Settings > Providers > OS sandbox", () => {
  it("restores review controls after a newer save supersedes an interrupted recovery", async () => {
    let superseded = false;
    setTransport(fakeIpc({ sandbox_plan: () => ({
      ...PLAN,
      recovered: superseded ? { outcome: "rolled_back", reason: "settings_changed" }
        : { outcome: "broken", reason: "doctor_interrupted" },
    }) }).transport);
    render(<SandboxPanel />);
    const panel = within(screen.getByRole("region", { name: C.title }));
    expect(await panel.findByText(C.doctorInterrupted)).toBeTruthy();
    superseded = true;
    fireEvent.click(panel.getByRole("button", { name: C.checkAgain }));
    expect(await panel.findByText(C.settingsChanged)).toBeTruthy();
    expect(panel.getByRole("button", { name: C.review })).toBeTruthy();
    expect(panel.queryByText(C.doctorInterrupted)).toBeNull();
  });

  it.each([true, undefined])("only gives move-aside guidance when the journal confirms a first settings write (%s)", async (createdSettings) => {
    let interrupted = true;
    const ipc = fakeIpc({ sandbox_plan: () => ({
      ...PLAN, recovery_pending: interrupted,
      ...(interrupted ? { recovered: { outcome: "broken", reason: "doctor_interrupted", backup: null, created_settings: createdSettings } } : {}),
    }) });
    setTransport(ipc.transport);
    render(<SandboxPanel />);
    expect(await screen.findByText(C.doctorInterrupted)).toBeTruthy();
    expect(!!screen.queryByText(C.moveCreatedSettings)).toBe(createdSettings === true);
    interrupted = false;
    fireEvent.click(screen.getByRole("button", { name: C.checkAgain }));
    expect(await screen.findByRole("button", { name: C.review })).toBeTruthy();
    expect(screen.queryByText(C.moveCreatedSettings)).toBeNull();
    expect(ipc.calls.map(({ cmd }) => cmd)).toEqual(["sandbox_plan", "sandbox_plan"]);
  });

  it("shows how to preserve an unreadable journal and retries after it is moved", async () => {
    let unreadable = true;
    setTransport(fakeIpc({ sandbox_plan: () => ({
      ...PLAN, plan: { ...PLAN.plan, changes: [] }, recovery_pending: unreadable,
      ...(unreadable ? { recovered: { outcome: "broken", reason: "journal_unreadable" } } : {}),
    }) }).transport);
    render(<SandboxPanel />);
    expect(await screen.findByText(C.journalUnreadable)).toBeTruthy();
    expect(screen.getByText(C.moveUnreadableJournal)).toBeTruthy();
    expect(screen.queryByText(C.state.on)).toBeNull();
    unreadable = false;
    fireEvent.click(screen.getByRole("button", { name: C.checkAgain }));
    expect(await screen.findByText(C.state.on)).toBeTruthy();
    expect(screen.queryByText(C.journalUnreadable)).toBeNull();
  });

  it("shows pending recovery after Settings remounts while recovery is busy", async () => {
    let phase: "interrupted" | "busy" | "unresolved" | "done" = "interrupted";
    const ipc = fakeIpc({ sandbox_plan: () => ({
      ...PLAN, busy: phase === "busy", plan: { ...PLAN.plan, changes: [] },
      recovery_pending: phase === "unresolved" ? null : phase !== "done",
      ...(phase === "interrupted" ? { recovered: { outcome: "broken", reason: "doctor_interrupted", guard_only: true } }
        : phase === "done" ? { recovered: { outcome: "applied", reason: "recovered", guard_only: true } } : {}),
    }) });
    setTransport(ipc.transport);
    const first = render(<SandboxPanel />);
    expect(await screen.findByText(C.doctorInterrupted)).toBeTruthy();
    first.unmount();

    phase = "busy";
    render(<SandboxPanel />);
    const panel = within(screen.getByRole("region", { name: C.title }));
    expect(await panel.findByText(S.welcome.safety.recoveryPendingWhy)).toBeTruthy();
    expect(panel.queryByText(C.state.on)).toBeNull();
    expect(panel.queryByRole("button", { name: C.review })).toBeNull();
    phase = "unresolved";
    fireEvent.click(panel.getByRole("button", { name: C.checkAgain }));
    await waitFor(() => expect(ipc.calls.filter(({ cmd }) => cmd === "sandbox_plan")).toHaveLength(3));
    expect(panel.queryByText(C.state.on)).toBeNull();

    phase = "done";
    fireEvent.click(panel.getByRole("button", { name: C.checkAgain }));
    expect(await panel.findByText(C.state.on)).toBeTruthy();
    expect(panel.getByText(C.guardApplied)).toBeTruthy();
    expect(panel.queryByRole("button", { name: C.checkAgain })).toBeNull();
  });

  it("offers a read-only retry when crash recovery is waiting for a complete doctor result", async () => {
    let complete = false;
    const backup = "/data/sandbox-backups/settings-7.json";
    const f = fakeIpc({ sandbox_plan: () => ({
      ...BOTH,
      plan: { ...BOTH.plan, changes: [], blocks: [], warnings: [] },
      recovered: complete ? { outcome: "applied", reason: "recovered" }
        : { outcome: "broken", reason: "doctor_interrupted", backup },
    }) });
    setTransport(f.transport);
    render(<SandboxPanel />);
    const panel = within(screen.getByRole("region", { name: C.title }));
    expect(await panel.findByText(C.doctorInterrupted)).toBeTruthy();
    expect(panel.getByText(C.backup(backup))).toBeTruthy();
    expect(panel.getByText(C.restoreInterrupted)).toBeTruthy();
    expect(panel.queryByText(C.state.on)).toBeNull();
    fireEvent.click(panel.getByRole("button", { name: C.checkAgain }));
    await waitFor(() => expect(f.calls.filter((c) => c.cmd === "sandbox_plan")).toHaveLength(2));
    expect(panel.getByText(C.backup(backup))).toBeTruthy();
    complete = true;
    fireEvent.click(panel.getByRole("button", { name: C.checkAgain }));
    expect(await panel.findByText(C.state.on)).toBeTruthy();
    expect(f.calls.some((call) => call.cmd === "sandbox_apply")).toBe(false);
  });

  it.each([true, false])("uses a retained Verify failure for the sandbox panel only if its scope is full (guardOnly=%s)", async (guardOnly) => {
    setTransport(fakeIpc({ sandbox_plan: { ...PLAN, plan: { ...PLAN.plan, changes: [] } } }).transport);
    noteSandboxApply({ outcome: "not_active", reason: "nothing_to_change", backup: null, doctor: null }, guardOnly);
    render(<SandboxPanel />);
    const panel = within(screen.getByRole("region", { name: C.title }));
    expect(await panel.findByText(guardOnly ? C.state.on : C.state.off)).toBeTruthy();
    if (guardOnly) {
      expect(panel.queryByRole("button", { name: C.review })).toBeNull();
      expect(panel.queryByRole("button", { name: C.verify })).toBeNull();
    } else {
      fireEvent.click(panel.getByRole("button", { name: C.review }));
      expect(await panel.findByRole("button", { name: C.verify })).toBeTruthy();
    }
  });

  it("shows the state, and no sheet once the policy is in", async () => {
    setTransport(fakeIpc({ sandbox_plan: { ...PLAN, plan: { ...PLAN.plan, changes: [] } } }).transport);
    render(<SandboxPanel />);
    const panel = screen.getByRole("region", { name: C.title });
    await waitFor(() => expect(within(panel).getByText(C.state.on)).toBeTruthy());
    expect(within(panel).queryByRole("button", { name: C.review })).toBeNull();
  });

  it("after a relaunch, a broken apply the core kept never reads On (bhishma-335 N5)", async () => {
    const kept = { outcome: "broken", reason: "rollback_failed", backup: "/data/sandbox-backups/settings-9.json", doctor: null };
    setTransport(fakeIpc({ sandbox_plan: { ...PLAN, plan: { ...PLAN.plan, changes: [] }, last_apply: kept } }).transport);
    render(<SandboxPanel />);
    const panel = screen.getByRole("region", { name: C.title });
    await waitFor(() => expect(within(panel).getByText(C.state.failed)).toBeTruthy());
    expect(within(panel).queryByText(C.state.on)).toBeNull();
  });

  it("shows how an interrupted change ended when only the panel's first plan reports it", async () => {
    let first = true;
    setTransport(fakeIpc({
      sandbox_plan: () => {
        const was = first;
        first = false;
        return was ? { ...PLAN, recovered: { outcome: "broken", reason: "recovered", backup: "/data/sandbox-backups/settings-7.json", doctor: { active: false, hooks: false, lines: [] } } } : PLAN;
      },
    }).transport);
    render(<SandboxPanel />);
    const panel = screen.getByRole("region", { name: C.title });
    expect(await within(panel).findByText(C.recovered)).toBeTruthy();
    expect(within(panel).getByText(C.outcome.broken)).toBeTruthy();
    expect(within(panel).getByText(C.backup("/data/sandbox-backups/settings-7.json"))).toBeTruthy();
    // Opening the sheet reads the plan again, which no longer carries it: the note stays.
    fireEvent.click(within(panel).getByRole("button", { name: C.review }));
    await within(panel).findByRole("button", { name: C.apply });
    expect(within(panel).getByText(C.outcome.broken)).toBeTruthy();
  });

  it("says the owner's edit was kept when the settings file changed during the check", async () => {
    sheet({ sandbox_plan: PLAN, sandbox_consent: { token: "t".repeat(32) }, sandbox_apply: { outcome: "broken", reason: "settings_changed", backup: "/b.json", doctor: { active: false, hooks: false, lines: [] } } });
    fireEvent.click(screen.getByRole("button", { name: C.review }));
    fireEvent.click(await screen.findByRole("button", { name: C.apply }));
    expect(await screen.findByText(C.settingsChanged)).toBeTruthy();
    expect(screen.queryByText(C.outcome.broken)).toBeNull();
  });

  it("keeps the applied report during an unresolved refresh and after recovery clears", async () => {
    let applied = false;
    let settlePreview: ((result: unknown) => void) | undefined;
    const matching = { ...PLAN, plan: { ...PLAN.plan, changes: [] } };
    setTransport(fakeIpc({
      sandbox_plan: () => {
        if (!applied) return PLAN;
        if (settlePreview) return { ...matching, recovery_pending: false };
        return new Promise((resolve) => { settlePreview = resolve; });
      },
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => { applied = true; return { outcome: "applied", reason: null, backup: "/data/sandbox-backups/settings-1.json", doctor: { active: true, lines: ["PASS  x (denyWrite active)"] } }; },
    }).transport);
    render(<SandboxPanel />);
    const panel = screen.getByRole("region", { name: C.title });
    fireEvent.click(await within(panel).findByRole("button", { name: C.review }));
    fireEvent.click(await within(panel).findByRole("button", { name: C.apply }));
    await waitFor(() => expect(settlePreview).toBeTypeOf("function"));
    const report = within(panel);
    const expectAppliedDetails = () => {
      expect(report.getByText(C.outcome.applied)).toBeTruthy();
      expect(report.getByLabelText(C.diffLabel)).toBeTruthy();
      expect(report.getByLabelText(C.doctorLines).textContent).toContain("denyWrite active");
      expect(report.getByText(C.backup("/data/sandbox-backups/settings-1.json"))).toBeTruthy();
      expect(report.getByText(C.restart)).toBeTruthy();
    };
    expectAppliedDetails();
    settlePreview?.({ ...matching, busy: true, recovery_pending: null });
    const retry = await report.findByRole("button", { name: C.checkAgain });
    expectAppliedDetails();
    expect(report.queryByRole("button", { name: C.review })).toBeNull();
    expect(report.queryByRole("button", { name: C.apply })).toBeNull();
    expect(report.queryByRole("button", { name: C.verify })).toBeNull();
    fireEvent.click(retry);
    expect(await report.findByText(C.state.on)).toBeTruthy();
    expect(report.queryByRole("button", { name: C.checkAgain })).toBeNull();
    expectAppliedDetails();
  });

  // bhishma-335 N5: a broken apply can leave every rule in the file (the doctor didn't confirm, the rollback couldn't
  // land). Setup's Safety step then fails; the Settings chip must not read On off the plan alone.
  it("never reads On after a broken apply, even when the plan has no changes left", async () => {
    let applied = false;
    setTransport(fakeIpc({
      sandbox_plan: () => (applied ? { ...PLAN, plan: { ...PLAN.plan, changes: [] } } : PLAN),
      sandbox_consent: { token: "t".repeat(32) },
      sandbox_apply: () => { applied = true; return { outcome: "broken", reason: "restore_failed", backup: "/b.json", doctor: { active: false, hooks: false, lines: [] } }; },
    }).transport);
    try {
      render(<SandboxPanel />);
      const panel = screen.getByRole("region", { name: C.title });
      fireEvent.click(await within(panel).findByRole("button", { name: C.review }));
      fireEvent.click(await within(panel).findByRole("button", { name: C.apply }));
      await waitFor(() => expect(within(panel).getByText(C.state.failed)).toBeTruthy());
      expect(within(panel).queryByText(C.state.on)).toBeNull();
      expect(within(panel).getByText(C.state.failed).getAttribute("data-state")).toBe("broken");
      // The same rule as setup's Safety step: broken fails, an undone apply is Off, an applied one clears it.
      expect(sandboxState({ kind: "plan", plan: { ...PLAN.plan, changes: [], warnings: [] } } as never, "broken")).toBe("failed");
      expect(sandboxState({ kind: "plan", plan: { ...PLAN.plan, changes: [], warnings: [] } } as never, "rolled_back")).toBe("off");
      expect(sandboxState({ kind: "plan", plan: { ...PLAN.plan, changes: [], warnings: [] } } as never, "applied")).toBe("on");
    } finally {
      noteSandboxApply({ outcome: "applied", reason: null, backup: null, doctor: null }, false);
    }
  });
});

describe("the Director-General's sandbox refusal", () => {
  it("carries the action that opens the reviewed change", () => {
    const f = failure({ error: "lead_guard_missing", detail: "needs the sandbox", action: "enable_sandbox" });
    expect(f.action).toBe("enable_sandbox");
    expect(failure({ error: "lead_guard_missing", detail: "pre-tool-use.sh is missing" }).action).toBeUndefined();
  });
});
