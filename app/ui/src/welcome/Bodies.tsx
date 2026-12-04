// The open bodies of the five setup steps. Each is one sentence on what the step is and why, with its action first;
// versions, locations and the Terminal way are under Details. None of them keeps what it was told: every fact comes in
// as a prop, so opening a step again shows it as it is now.
import { useRef, useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { Button, Input, Text } from "../../components/ui/base";
import { S } from "../../strings";
import { api } from "../ipc";
import type { PreflightRow } from "../ipc";
import { ManualRestore, OccupiedAgents, OneClick, Steps } from "../screens/settings/SetupPanel";
import type { InstallResult } from "../screens/settings/SetupPanel";
import { Recovered, SandboxSheet, SandboxWarnings } from "../screens/settings/SandboxSheet";
import type { SandboxResult, SandboxWarning } from "../sandboxContract";
import { Problem } from "../screens/states";
import { openSignIn } from "../terminal/TerminalDock";
import type { EngineRow } from "../setupContract";
import type { AgentInfo, Picked, Read, Repo, Repos, Sandbox, Tools } from "./model";
import { agentSignedIn, agentSignedOut, agentUnsure, CLAUDE, reason } from "./model";

const C = S.welcome;

/** The small disclosure every step uses for what an engineer may want to see and nobody has to read. */
export function Details({ children, label = C.details }: { children: ReactNode; label?: string }) {
  return (
    <details className="v-wel__details">
      <summary>{label}</summary>
      <div className="v-wel__detailsbody">{children}</div>
    </details>
  );
}

const Fact = ({ name, value }: { name: string; value: string }) => (
  <><dt>{name}</dt><dd><code className="v-prov__path">{value}</code></dd></>
);

/* ---- 1. Project folder --------------------------------------------------------------------------------------------- */

export interface FolderProps {
  repos: Repos;
  picked: Picked;
  /** Adding a project is a write: it waits for the person's pick. */
  onUse: (root: string) => void;
  busy: boolean;
  error: string;
  onLookAgain: () => void;
}

export function FolderBody({ repos, picked, onUse, busy, error, onLookAgain }: FolderProps) {
  const [path, setPath] = useState("");
  const [pickFail, setPickFail] = useState(false);
  const choose = async () => {
    setPickFail(false);
    try {
      const p = await api.chooseFolder(C.folder.chooseTitle, picked?.root);
      if (p) onUse(p);
    } catch {
      setPickFail(true);
    }
  };
  const radios = useRef<HTMLDivElement>(null);
  const move = (e: KeyboardEvent<HTMLDivElement>) => {
    const dir = e.key === "ArrowDown" || e.key === "ArrowRight" ? 1 : e.key === "ArrowUp" || e.key === "ArrowLeft" ? -1 : 0;
    if (!dir) return;
    const all = Array.from(radios.current?.querySelectorAll<HTMLElement>('[role="radio"]') ?? []);
    const at = all.indexOf(e.target as HTMLElement);
    if (at < 0) return;
    e.preventDefault();
    all[(at + dir + all.length) % all.length]?.focus();
  };
  const found = repos.at === "found" ? repos : null;
  const paste = (
    <form className="v-wel__paste" onSubmit={(e) => { e.preventDefault(); if (path.trim()) onUse(path.trim()); }}>
      <div className="v-wel__path"><Input label={C.folder.pathLabel} hint={C.folder.pathExample} value={path} onChange={setPath} /></div>
      <Button size="sm" type="submit" disabled={busy || !path.trim()}>{C.folder.usePath}</Button>
    </form>
  );
  return (
    <>
      {found && (
        <div className="v-wel__repos" role="radiogroup" aria-label={C.folder.repos} ref={radios} onKeyDown={move}>
          {found.list.map((r: Repo, i) => {
            const on = picked?.root === r.root;
            const tab = on || (!picked && i === 0);
            return (
              <button key={r.root} type="button" role="radio" aria-checked={on} tabIndex={tab ? 0 : -1} className="v-wel__repo" disabled={busy}
                data-autofocus={tab || undefined} onClick={() => onUse(r.root)}>
                <span className="v-wel__radio" aria-hidden="true" />
                <span className="v-wel__name">{r.name}</span>
                <span className="v-wel__rpath">{r.root}</span>
                {r.worktrees > 0 && <span className="v-wel__wt">{C.folder.worktrees(r.worktrees)}</span>}
              </button>
            );
          })}
        </div>
      )}
      {repos.at === "failed" && (
        <div className="v-wel__notice" role="alert">
          <Text variant="label">{C.folder.failedTitle}</Text>
          <Text variant="body-sm">{C.folder.failedBody(repos.detail)}</Text>
        </div>
      )}
      <div className="v-wel__row">
        <Button size="sm" variant={found || picked ? "secondary" : "primary"} onClick={() => void choose()} disabled={busy} data-autofocus={(!found && repos.at !== "loading") || undefined}>
          {found || picked ? C.folder.chooseAnother : C.folder.choose}
        </Button>
        {repos.at === "failed" && <Button size="sm" variant="ghost" onClick={onLookAgain}>{C.folder.again}</Button>}
        {repos.at === "loading" && <span role="status" className="v-text v-text--body-sm v-text--muted">{C.folder.looking}</span>}
      </div>
      <Text variant="body-sm" muted>{C.folder.why}</Text>
      {found?.truncated && <Text variant="body-sm" muted>{C.folder.truncated}</Text>}
      {pickFail && <div role="alert"><Text variant="body-sm">{C.folder.pickFailed}</Text></div>}
      {error && <div role="alert"><Text variant="body-sm">{error}</Text></div>}
      <Details label={picked ? C.details : C.folder.pastePath}>
        {picked && <dl className="v-prov__facts"><Fact name={C.folder.location} value={picked.root} /></dl>}
        {paste}
      </Details>
    </>
  );
}

/* ---- 2. Claude Code ------------------------------------------------------------------------------------------------- */

export interface ClaudeProps {
  agents: Read<AgentInfo[]>;
  tools: Tools;
  onInstallTools: () => Promise<string>;
  reload: () => Promise<void>;
  error: string;
}

export function ClaudeBody({ agents, tools, onInstallTools, reload, error }: ClaudeProps) {
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const installTools = () => {
    setBusy(true);
    onInstallTools().then(setNote, (e) => setNote(reason(e) || C.claude.toolsFailed)).finally(() => setBusy(false));
  };
  if (tools === "missing") {
    return (
      <>
        <div className="v-wel__row"><Button size="sm" variant="primary" onClick={installTools} busy={busy} data-autofocus>{C.claude.toolsInstall}</Button></div>
        <Text variant="body-sm" muted>{C.claude.toolsWhy}</Text>
        <div role="status" className="v-wel__live">{note && <Text variant="body-sm">{note}</Text>}</div>
      </>
    );
  }
  if (agents === "loading") return <Text variant="body-sm" muted>{C.checking}</Text>;
  if (agents === "failed") return <Problem title={C.claude.failed} detail={error} retry={() => void reload()} />;
  const me = agents.find((a) => a.row.id === CLAUDE);
  const row = me?.row;
  const facts = row && (row.version || row.path) ? (
    <Details>
      <dl className="v-prov__facts">
        {row.version && <Fact name={C.claude.version} value={row.version} />}
        {row.path && <Fact name={C.claude.location} value={row.path} />}
      </dl>
    </Details>
  ) : null;
  const signIn = (primary: boolean) => row && row.can_sign_in && (
    <div className="v-wel__row">
      <Button size="sm" variant={primary ? "primary" : "secondary"} data-autofocus={primary || undefined}
        onClick={() => openSignIn({ id: row.id, label: C.claude.signInTab(row.name) })}>{C.claude.signIn}</Button>
    </div>
  );
  if (!me || !row || row.state !== "installed") {
    // One click where its source passed the security review; otherwise its maker's own steps, which are under Details.
    if (row?.one_click) {
      return (
        <>
          <OneClick row={row} reload={reload} opened={() => undefined} guided label={C.claude.install} why={C.claude.installWhy} />
        </>
      );
    }
    return (
      <>
        <Text variant="body-sm">{C.claude.yourselfWhy}</Text>
        {row && <Details label={S.setup.vendorSteps(row.name)}><Steps row={row} /></Details>}
      </>
    );
  }
  if (agentSignedIn(me)) return <><Text variant="body-sm" muted>{C.claude.readyWhy}</Text>{facts}</>;
  if (agentUnsure(me)) return <>{signIn(false)}<Text variant="body-sm" muted>{C.claude.unsureWhy}</Text>{facts}</>;
  return <>{signIn(agentSignedOut(me))}<Text variant="body-sm" muted>{C.claude.signInWhy}</Text>{facts}</>;
}

/* ---- 3. Engine ------------------------------------------------------------------------------------------------------ */

/** The Terminal way, for a build that cannot install the engine itself. Under Details: nobody is asked to type it. */
function TerminalLine({ engine }: { engine: EngineRow }) {
  const [copy, setCopy] = useState("");
  if (!engine.line) return null;
  const doCopy = () => {
    const w = navigator.clipboard?.writeText(engine.command);
    if (!w) return setCopy(C.engine.copyFailed);
    w.then(() => setCopy(C.engine.copied), () => setCopy(C.engine.copyFailed));
  };
  return (
    <Details label={C.engine.yourself}>
      <ol className="v-wel__steps">{C.engine.steps.map((s) => <li key={s}>{s}</li>)}</ol>
      <div className="v-wel__codewrap">
        <pre className="v-wel__code" tabIndex={0} aria-label={C.engine.lines}>{engine.command}</pre>
        <Button size="sm" onClick={doCopy}>{C.engine.copy}</Button>
      </div>
      <div role="status" className="v-wel__live">{copy && <Text variant="body-sm">{copy}</Text>}</div>
      <Text variant="body-sm" muted>{C.engine.changes[engine.line]}</Text>
    </Details>
  );
}

/** `label`: the install button's words (the agents step reuses this body to add what is missing). */
export function EngineBody({ engine, reload, why = C.engine.why, label, agentsStep = false, onInstallRunning, captureResult }: { engine: EngineRow | null; reload: () => Promise<void>; why?: string; label?: string; agentsStep?: boolean; onInstallRunning?: (running: boolean) => void; captureResult?: () => (result: InstallResult) => void }) {
  // Once the sheet has shown it stays, whatever a refresh reports, so its outcome is still there after the install.
  const [opened, setOpened] = useState(false);
  if (!engine) return <Text variant="body-sm" muted>{C.checking}</Text>;
  const offer = engine.one_click || opened;
  const agentsToRestore = agentsStep ? (engine.required_agents_to_restore ?? engine.agents_to_restore) : undefined;
  const occupied = agentsStep ? engine.agents_occupied ?? [] : [];
  const needsRestore = agentsStep && (agentsToRestore?.length ?? 0) >= (engine.agents_missing ?? 1);
  const chooseAgentFirst = needsRestore || occupied.length > 0;
  return (
    <>
      <OccupiedAgents names={occupied} repairBlock={engine.placement_repair_block} />
      {offer && <OneClick row={{ id: "engine", name: C.engine.title, state: engine.state, engine: true }} reload={reload} opened={() => setOpened(true)} guided label={label} why={needsRestore ? C.agents.restoreWhy : why} agentsToRestore={agentsToRestore} chooseAgentFirst={chooseAgentFirst} onInstallRunning={onInstallRunning} captureResult={captureResult} planRevision={JSON.stringify([occupied, engine.placement_repair_block])} />}
      {!offer && !engine.installed && !engine.line && <Text variant="body-sm">{engine.reason === "leftover_folder" ? C.engine.leftover : C.engine.noBundle}</Text>}
      {!offer && !engine.installed && engine.line && <Text variant="body-sm">{C.engine.cannotInstall}</Text>}
      {!offer && <Text variant="body-sm" muted>{why}</Text>}
      {!engine.installed && !offer && <TerminalLine engine={engine} />}
    </>
  );
}

/* ---- 4. Safety ------------------------------------------------------------------------------------------------------ */

export function SafetyBody({ sandbox, hasSandboxChanges, missingSafetyAssets, warnings = [], guardOff, guardCheck, sandboxCheck, manualRepair, guardCheckDetail, failedHooks, projectId, recovered, recoveryPending, last = null, reload, onApplied }: { sandbox: Read<Sandbox>; hasSandboxChanges?: boolean; missingSafetyAssets?: boolean; warnings?: SandboxWarning[]; guardOff: boolean; guardCheck?: "pending" | "unread"; sandboxCheck?: "off" | "unread"; manualRepair?: string; guardCheckDetail?: string; failedHooks?: PreflightRow; projectId?: string; recovered: SandboxResult | null; recoveryPending?: boolean; last?: { guardOnly: boolean } | null; reload: () => Promise<void>; onApplied?: (r: SandboxResult, guardOnly: boolean) => void }) {
  // After an apply the sheet stays, so what the check said (and the restart note) is still readable once the step reads
  // On. An applied change folds itself under "What changed" (G1, vajra-87), so it no longer reads like one to approve.
  const [applied, setApplied] = useState(false);
  const [applying, setApplying] = useState<{ guardOnly: boolean; projectId?: string } | null>(null);
  const [appliedProjectId, setAppliedProjectId] = useState<string | undefined>();
  const [appliedGuardOnly, setAppliedGuardOnly] = useState(false);
  const recoveryNeedsVerify = recovered?.outcome === "broken" ||
    (recovered?.outcome === "rolled_back" && recovered.reason === "recovered" && recovered.guardOnly === true);
  const recoveryStatus = recovered?.reason === "doctor_interrupted" || recovered?.reason === "journal_unreadable"
    ? <Recovered r={recovered} />
    : recoveryPending ? <Text variant="body-sm">{C.safety.recoveryPendingWhy}</Text> : null;
  const policyStatus = failedHooks?.fix_reason === "managed_hook_policy" || failedHooks?.fix_reason === "project_hook_settings"
    ? <Text variant="body-sm">{failedHooks.detail}</Text> : null;
  const guardStatus = guardCheck === "unread" ? (
    <>
      <Text variant="body-sm">{C.safety.guardUnread}</Text>
      {guardCheckDetail && <Text variant="body-sm">{guardCheckDetail}</Text>}
      <Button size="sm" onClick={() => void reload()}>{C.retry}</Button>
    </>
  ) : guardCheck === "pending" ? <Text variant="body-sm" muted>{C.checking}</Text> : null;
  const activeScope = applying?.projectId === projectId ? applying?.guardOnly : undefined;
  const hasCurrentReport = applied && appliedProjectId === projectId;
  const keepSheet = hasCurrentReport || activeScope !== undefined;
  const nextGuardOnly = guardOff || (last?.guardOnly ?? (recoveryNeedsVerify ? recovered.guardOnly === true : appliedGuardOnly));
  const previewStatus = missingSafetyAssets && !nextGuardOnly ? C.safety.missingAssets
    : sandboxCheck && !hasSandboxChanges && !guardOff && !last && !recoveryNeedsVerify && !appliedGuardOnly
      ? manualRepair ?? (sandboxCheck === "off" ? C.safety.offWhy : C.safety.previewUnread) : null;
  const retryStatus = recoveryStatus ?? policyStatus ?? (!guardStatus && previewStatus ? <Text variant="body-sm">{previewStatus}</Text> : null);
  const blockedStatus = retryStatus
    ? <>{retryStatus}<Button size="sm" onClick={() => void reload()}>{C.retry}</Button></>
    : guardStatus ?? (sandbox === "loading" ? <Text variant="body-sm" muted>{C.checking}</Text> : null);
  const guardOnly = activeScope ?? (blockedStatus && hasCurrentReport ? appliedGuardOnly : nextGuardOnly);
  if (blockedStatus && !keepSheet) return blockedStatus;
  const on = sandbox === "on" && !guardOff;
  // A retained apply that did not land keeps the sheet, even after a remount, so its check can be run again (codex-335).
  if (on && !keepSheet && !last && (!recovered || recovered.outcome === "applied")) {
    return (
      <>
        <Text variant="body-sm" muted>{C.safety.onWhy}</Text>
        <SandboxWarnings warnings={warnings} />
        {recovered && <Recovered r={recovered} />}
      </>
    );
  }
  const why = guardOff ? (sandbox === "on" ? C.safety.guardWhy : C.safety.guardOffWhy)
    : sandbox === "on" ? C.safety.onWhy : sandbox === "weakened" ? C.safety.weakenedWhy
    : sandbox === "off" ? C.safety.offWhy : C.safety.why;
  // The sheet reads the exact change at once (reading changes nothing) and shows it with its Apply button.
  return (
    <>
      {/* The sentence first here: the change under it is long, and its Apply button sits at its end. */}
      {blockedStatus ?? <Text variant="body-sm">{why}</Text>}
      {!policyStatus && guardOff && failedHooks?.detail && <Text variant="body-sm">{failedHooks.detail}</Text>}
      {!recoveryStatus && recovered && <Recovered r={recovered} />}
      {(keepSheet || sandbox !== "needsEngine" || guardOnly) && <SandboxSheet key={guardOnly ? `guard:${projectId ?? ""}` : "sandbox"} start reload={reload} autoFocus readOnly={!!blockedStatus} onApplying={(active) => setApplying(active ? { guardOnly, projectId } : null)} guardOnly={guardOnly} guardProjectId={guardOnly ? projectId : undefined} recheckGuard={guardOff ? reload : undefined} verify={!guardOff && (last !== null || recoveryNeedsVerify)} done={(r) => { setApplied(true); setAppliedProjectId(projectId); setAppliedGuardOnly(guardOnly); onApplied?.(r, guardOnly); }} />}
      {!blockedStatus && !last && appliedGuardOnly && !guardOff && sandbox !== "on" && (
        <Button size="sm" onClick={() => setAppliedGuardOnly(false)}>{C.safety.reviewSandbox}</Button>
      )}
    </>
  );
}

/* ---- 5. Agents ------------------------------------------------------------------------------------------------------ */

export function AgentsBody({ engine, reload, onInstallRunning, captureResult }: { engine: EngineRow | null; reload: () => Promise<void>; onInstallRunning: (running: boolean) => void; captureResult: () => (result: InstallResult) => void }) {
  const [started, setStarted] = useState(false);
  if (!engine) return <Text variant="body-sm" muted>{C.checking}</Text>;
  const manualRestore = engine.required_agents_manual_restore ?? engine.agents_manual_restore;
  if (manualRestore?.length) return <ManualRestore names={manualRestore} />;
  const missing = engine.installed && (engine.agents_missing ?? 0) > 0;
  if (!missing && !started) return <Text variant="body-sm" muted>{C.agents.why}</Text>;
  // The same consented install as the engine step: it adds what is absent and replaces nothing.
  return <EngineBody engine={engine} reload={reload} why={missing ? C.agents.missingWhy : C.agents.why} label={C.agents.add} agentsStep captureResult={captureResult} onInstallRunning={(running) => { if (running) setStarted(true); onInstallRunning(running); }} />;
}
