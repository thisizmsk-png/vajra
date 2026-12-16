// What setup knows about this Mac, kept for the whole session and shared by every screen that asks.
//
// Root cause of "it asks me to start again": the setup screen held every answer in its own component state, and the
// shell decided "is this a first run" once per launch from whether the project list was empty. So each return from
// Board began from nothing ("Checking this Mac", the row you had open closed, what you typed gone), and after a restart
// the same unfinished setup was a different screen altogether. Here the answers live outside any screen: a screen that
// mounts shows the last answer at once and asks again quietly; nothing is ever reset to "checking" once it has answered.
import { useEffect, useSyncExternalStore } from "react";
import { api, onTransportReset } from "../ipc";
import type { Preflight } from "../ipc";
import { parseProviderList } from "../providerContract";
import type { ProviderInfo } from "../providerContract";
import { parseSandboxPlan, sandboxRecovery, sandboxRecoveryNeedsRetry, sandboxRecoveryPending } from "../sandboxContract";
import type { SandboxAnswer, SandboxResult } from "../sandboxContract";
import { parseSetupList } from "../setupContract";
import type { SetupList } from "../setupContract";
import { problemDetail } from "../screens/states";
import { S } from "../../strings";
import { reason } from "./model";
import type { Repos } from "./model";

export interface Facts {
  /** The git repositories found on this Mac, for the folder step. Scanned once; "Look again" scans again. */
  repos: Repos;
  /** The Start checks; null until they answer, and when they cannot be read. */
  pre: Preflight | null;
  preProjectId: string | null;
  preFailed: boolean;
  /** The agent CLIs and the engine row; null until it answers. `setupError` says why it could not be read. */
  setup: SetupList | null;
  setupError: string;
  /** The sign-in state of each agent the core can start. */
  provs: { list: ProviderInfo[] | null; failed: boolean };
  /** The safety sandbox's plan (on, off, or why it cannot be planned); null when it could not be read. */
  sandbox: SandboxAnswer | null;
  /** The full preview or its guard-only fallback still needs to be reconciled with the required check. */
  hookPreviewPending: boolean;
  /** A confirmed guard repair survives a failed preview refresh until a fresh plan or successful apply. */
  hookRepairPending: boolean;
  /** The last full preview found machine-wide sandbox edits. Unread previews do not clear it. */
  sandboxRepairPending: boolean;
  /** The last checked sandbox row reported Off. Unlike the other preflight rows, it applies to this Mac. */
  sandboxDoctorOff: boolean;
  /** An unfinished journal or a recovery status the core could not establish. */
  sandboxRecoveryPending: boolean;
  /** The first plan can finish a crashed apply; retain that outcome until a successful apply supersedes it. */
  sandboxRecovered: SandboxResult | null;
  /** The last apply from this app, kept while it was not applied (L9): a later plan alone can read On after it. */
  sandboxLastApply: { result: SandboxResult; guardOnly: boolean } | null;
  /** True once every read has answered (or failed) at least once. */
  settled: boolean;
}

const EMPTY: Facts = { repos: { at: "loading" }, pre: null, preProjectId: null, preFailed: false, setup: null, setupError: "", provs: { list: null, failed: false }, sandbox: null, hookPreviewPending: false, hookRepairPending: false, sandboxRepairPending: false, sandboxDoctorOff: false, sandboxRecoveryPending: false, sandboxRecovered: null, sandboxLastApply: null, settled: false };
let facts: Facts = EMPTY;
let asked = false;
let scanned = false;
let flight: Promise<void> | null = null;
let projectId: string | null = null;
let runningProject: string | null = null;
let refreshAfterFlight = false;
let recoveryRevision = 0;
/** Bumped on a reset, so an answer that was in flight for the old core is dropped. */
let epoch = 0;
const subs = new Set<() => void>();
const set = (patch: Partial<Facts>) => { facts = { ...facts, ...patch }; subs.forEach((fn) => fn()); };

onTransportReset(() => { epoch += 1; facts = EMPTY; asked = false; scanned = false; flight = null; projectId = null; refreshAfterFlight = false; subs.forEach((fn) => fn()); });

/** A project change invalidates only the checks that are reported for the selected project. */
export function selectSetupProject(id: string | null) {
  if (id === projectId) return;
  projectId = id;
  set({ pre: null, preProjectId: id, preFailed: false, settled: false });
  void refreshFacts();
}

function observeSupersededPreview(at: number, answer: SandboxAnswer) {
  if (at !== epoch) return;
  if (answer.recovered) set({ sandboxRecovered: answer.recovered });
  if (answer.recoveryPending !== false) return;
  // The older read released the slot. Only a new preview for the selected project can clear its hold.
  if (flight) refreshAfterFlight = true;
  else if (answer.recovered || facts.sandboxRecoveryPending) void refreshFacts();
}

/** Other views can finish the same machine-wide recovery while Welcome is out of view. */
export function noteExternalSandboxRecovery(answer: SandboxAnswer) {
  if (!asked || answer.recoveryPending !== false ||
      (!answer.recovered && !facts.sandboxRecoveryPending && !sandboxRecoveryNeedsRetry(facts.sandboxRecovered))) return;
  recoveryRevision += 1;
  set({ sandboxRecovered: sandboxRecovery(facts.sandboxRecovered, answer), sandboxRecoveryPending: true });
  if (flight) refreshAfterFlight = true;
  else void refreshFacts();
}

/** Read everything again (not the repository scan). One read at a time: callers during a read share it. Never rejects. */
export function refreshFacts(): Promise<void> {
  if (flight && runningProject === projectId) return flight;
  const selected = projectId;
  asked = true;
  if (facts.preFailed) set({ preFailed: false });
  const at = epoch;
  const recoveryAt = recoveryRevision;
  const recoveryPatch = (answer: SandboxAnswer): Partial<Facts> => recoveryAt !== recoveryRevision ? {} : {
    sandboxRecoveryPending: sandboxRecoveryPending(facts.sandboxRecoveryPending, answer),
    sandboxRecovered: sandboxRecovery(facts.sandboxRecovered, answer),
    ...(answer.lastApply && !facts.sandboxLastApply
      ? { sandboxLastApply: { result: answer.lastApply, guardOnly: answer.lastApply.guardOnly === true } }
      : {}),
  };
  const live = (): boolean => at === epoch && flight === run;
  // The setup list goes first: asking for it makes the core resolve the user's PATH again, which the checks then read.
  const run: Promise<void> = api.setupList().then((v) => {
    if (!live()) return;
    const r = parseSetupList(v);
    set(r.ok ? { setup: r.value, setupError: "" } : { setup: null, setupError: r.reason === "unsupported_version" ? S.setup.updateNeeded : S.setup.unreadable });
  }, (e) => { if (live()) set({ setup: null, setupError: problemDetail(e) }); })
    .then(() => live() ? Promise.all([
      api.preflight("setup", selected).then((p) => {
        if (live()) {
          const sandbox = p.rows.find((row) => row.name === "sandbox" && row.checked !== false);
          set({ pre: p, preProjectId: selected, preFailed: false, sandboxDoctorOff: sandbox ? !sandbox.ok : facts.sandboxDoctorOff });
        }
        return p;
      }, () => { if (live()) set({ pre: null, preProjectId: selected, preFailed: true }); }),
      api.providerList().then((v) => {
        if (!live()) return;
        const r = parseProviderList(JSON.stringify(v ?? null));
        set({ provs: r.ok ? { list: r.value.providers, failed: false } : { list: null, failed: true } });
      }, () => { if (live()) set({ provs: { list: null, failed: true } }); }),
      api.sandboxPlan().then((v) => {
        const r = parseSandboxPlan(v);
        if (!live()) {
          if (r.ok && recoveryAt === recoveryRevision) observeSupersededPreview(at, r.value);
          return;
        }
        set({
          sandbox: r.ok ? r.value : null,
          hookRepairPending: r.ok && r.value.kind === "plan" ? r.value.plan.blocks.includes("hooks") : facts.hookRepairPending,
          sandboxRepairPending: r.ok && r.value.kind === "plan" ? r.value.plan.blocks.includes("sandbox") : facts.sandboxRepairPending,
          ...(r.ok ? recoveryPatch(r.value) : {}),
        });
        return r.ok ? r.value : undefined;
      }, () => { if (live()) set({ sandbox: null }); }),
    ]) : undefined)
    .then(async (answers) => {
      if (!live() || !answers) return;
      const [pre, , sandbox] = answers;
      const hooks = pre?.rows.find((row) => row.name === "hooks registered");
      let guardPlan = sandbox;
      if (facts.setup?.engine.installed && sandbox?.kind !== "plan" && sandbox?.code !== "settings_link") {
        // The full plan can fail on its sandbox policy before inspecting the guard settings.
        const answer = await api.sandboxPlan(true, selected ?? undefined).then(parseSandboxPlan, () => undefined);
        if (!live()) {
          if (answer?.ok && recoveryAt === recoveryRevision) observeSupersededPreview(at, answer.value);
          return;
        }
        if (answer?.ok) {
          guardPlan = answer.value;
          set(recoveryPatch(answer.value));
        }
      }
      let hookRepairPending = facts.hookRepairPending;
      if (guardPlan?.kind === "plan") {
        hookRepairPending = guardPlan.plan.changes.some((change) => change.block === "hooks" &&
          !(change.path === "disableAllHooks" && hooks?.hooks_enabled_override === true));
      } else if (guardPlan?.kind === "manual" && guardPlan.code === "settings_link" && hooks?.ok && hooks.checked !== false) {
        hookRepairPending = false;
      }
      set({ settled: true, hookRepairPending, hookPreviewPending: refreshAfterFlight });
    })
    .finally(() => {
      if (flight !== run) return;
      flight = null;
      if (refreshAfterFlight) {
        refreshAfterFlight = false;
        void refreshFacts();
      }
    });
  flight = run;
  runningProject = selected;
  set({ hookPreviewPending: true });
  return run;
}

/** Look for git repositories. The first call scans; later ones only when `again` (the person asked). */
export function scanRepos(again = false) {
  if (scanned && !again) return;
  scanned = true;
  const at = epoch;
  if (again) set({ repos: { at: "loading" } });
  api.projectDiscover().then(
    (r) => { if (at === epoch) set({ repos: Array.isArray(r?.found) && r.found.length > 0 ? { at: "found", list: r.found, truncated: r.truncated === true } : { at: "none" } }); },
    (e) => { if (at === epoch) set({ repos: { at: "failed", detail: reason(e) } }); },
  );
}

export function noteSandboxApply(result: SandboxResult, guardOnly: boolean) {
  recoveryRevision += 1;
  // The active preview may already have sampled the journal from before Apply settled.
  if (flight) refreshAfterFlight = true;
  if (result.outcome === "applied") set({ sandboxRecovered: null, sandboxRecoveryPending: false, sandboxLastApply: null, hookRepairPending: false });
  else set({ sandboxLastApply: { result, guardOnly } });
}

const subscribe = (fn: () => void) => { subs.add(fn); return () => void subs.delete(fn); };
const snapshot = () => facts;

export const currentEngineState = () => facts.setup?.engine.state;

/** A focus refresh already in flight may have sampled the engine before the install finished. */
export async function refreshAfterAgentInstall(): Promise<void> {
  if (flight) await flight;
  await refreshFacts();
}

/** The facts, read once per session when first asked for with `on`. `on` false subscribes without asking. */
export function useFacts(on = true): Facts {
  const f = useSyncExternalStore(subscribe, snapshot, snapshot);
  useEffect(() => { if (on && !asked) void refreshFacts(); }, [on, f]);
  return f;
}

/** While `on`: read the facts again when you come back to the window, or a sign-in tab closes. Those are the moments a
 *  step can have changed. Events, not a timer; the last answer stays on screen while the new one is read. */
export function useRefreshOnReturn(on: boolean) {
  useEffect(() => {
    if (!on) return;
    const again = () => void refreshFacts();
    window.addEventListener("focus", again);
    window.addEventListener(SIGN_IN_ENDED, again);
    return () => { window.removeEventListener("focus", again); window.removeEventListener(SIGN_IN_ENDED, again); };
  }, [on]);
}
/** The terminal dock's event for a sign-in tab whose CLI exited (see TerminalDock's `signInEnded`). Named here so the
 *  shell can listen without loading the dock. */
const SIGN_IN_ENDED = "vajra:setup-sign-in-ended";

// Setup finished once on this Mac: remembered, so a later launch does not run the checks just to hide a card. The
// Start screen still names anything that breaks afterwards.
const DONE = "vajra.setup.done";
export const setupWasDone = (): boolean => { try { return window.localStorage.getItem(DONE) === "1"; } catch { return false; } };
export const rememberSetupDone = () => { try { window.localStorage.setItem(DONE, "1"); } catch { /* private mode: asked again next launch */ } };
