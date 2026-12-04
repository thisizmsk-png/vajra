// Setup: one guided flow of five steps (project folder, Claude Code, engine, safety, agents). It shows what is true now,
// opens the one step that needs you, and ends at the Director-General, where you say what to build. It holds no facts
// of its own: they live in `facts.ts` for the whole session and the folder is the core's saved project, so leaving for
// Board, Settings or anywhere else and coming back shows the same thing, at once, and never starts over.
// Nothing polls and nothing is written until you click.
import { useEffect, useMemo, useRef, useState } from "react";
import { Button, Kbd, Text } from "../../components/ui/base";
import { S } from "../../strings";
import { api } from "../ipc";
import { useSavedFolder } from "../projects/current";
import { useProjects } from "../projects/store";
import { useRoute } from "../router";
import { InstallRecoveryResult } from "../screens/settings/SetupPanel";
import type { InstallResult } from "../screens/settings/SetupPanel";
import { AgentsBody, ClaudeBody, Details, EngineBody, FolderBody, SafetyBody } from "./Bodies";
import { CheckList, CheckRow } from "./CheckRow";
import { currentEngineState, noteSandboxApply, refreshAfterAgentInstall, refreshFacts, rememberSetupDone, scanRepos, useFacts, useRefreshOnReturn } from "./facts";
import { reason, STEPS } from "./model";
import type { Picked, StepId } from "./model";
import { agentsOf, sandboxOf, setupDone, setupModel, toolsOf } from "./setup";
import "./welcome.css";

const C = S.welcome;
const TITLE: Record<StepId, string> = { folder: C.folder.title, claude: C.claude.title, engine: C.engine.title, safety: C.safety.title, agents: C.agents.title };

export function Welcome({ onAdded }: { onAdded: () => void }) {
  const [, go] = useRoute();
  const f = useFacts();
  // The folder is the project you are in, as the core saved it (the same read every screen makes). `justAdded` only
  // bridges the moment between a pick and the project list answering with it; it is never the source after that.
  const saved = useSavedFolder();
  const { projects } = useProjects();
  const [justAdded, setJustAdded] = useState<Picked>(null);
  const confirmedAddition = justAdded !== null && projects.some((p) => p.registered && p.id === justAdded.id);
  useEffect(() => { if (confirmedAddition) setJustAdded(null); }, [confirmedAddition]);
  const picked: Picked = (confirmedAddition ? null : justAdded) ?? saved;
  const [addBusy, setAddBusy] = useState(false);
  const [addErr, setAddErr] = useState("");
  const [notGit, setNotGit] = useState(false);
  const [manual, setManual] = useState<{ at: StepId | null; id: StepId | null } | null>(null);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => { scanRepos(); }, []);
  const m = useMemo(() => setupModel(f, picked, notGit), [f, picked, notGit]);
  const done = setupDone(m);
  useEffect(() => { if (done) rememberSetupDone(); }, [done]);

  // Coming back to the window, or a sign-in tab closing, is when a step can have changed: the step turns Ready by
  // itself, with the last answer left on screen while the new one is read.
  useRefreshOnReturn(!done);

  // The step that needs you is open. Opening or closing one by hand holds until the blocker moves on.
  // Keep the active install and its result open until the user moves to another step.
  const [held, setHeld] = useState<StepId | null>(null);
  const [agentsResult, setAgentsResult] = useState<{ projectId: string | undefined; result: InstallResult } | null>(null);
  const installAttempt = useRef(0);
  const projectId = picked?.id;
  useEffect(() => {
    installAttempt.current++;
    setAgentsResult(null);
  }, [projectId]);
  const releaseAgents = f.setup?.engine.state === "broken";
  useEffect(() => {
    if (f.setup?.engine.installed) setAgentsResult(null);
  }, [f.setup?.engine.installed]);
  const heldStep = held === "agents" && releaseAgents ? null : held;
  const open = heldStep ?? (manual && manual.at === m.first ? manual.id : m.first);
  useEffect(() => {
    if (held === "agents" && releaseAgents) setHeld(null);
  }, [held, releaseAgents]);
  const toggle = (id: StepId) => { setHeld(null); setManual({ at: m.first, id: open === id ? null : id }); };

  // Focus follows the work, and never takes it from a control the person is using.
  const focusKey = `${m.first}:${f.repos.at}:${f.setup ? 1 : 0}`;
  useEffect(() => {
    const el = root.current;
    if (!el) return;
    const a = document.activeElement;
    if (a && a !== document.body && el.contains(a) && !a.classList.contains("v-chk__head")) return;
    if (a && a !== document.body && !el.contains(a) && a.isConnected) return;
    (el.querySelector<HTMLElement>(".v-chk[data-open] [data-autofocus]") ?? (m.first === null ? el.querySelector<HTMLElement>(".v-wel__go") : null))?.focus();
  }, [focusKey, m.first]);

  const use = async (path: string) => {
    setAddBusy(true);
    setAddErr("");
    try {
      // A run needs a git repository. Say so before anything is added: a plain folder would otherwise pass this step
      // and become a project with nothing to build on. A check that cannot be made does not block.
      const g = await api.folderIsGit(path).then((v) => v?.git, () => undefined);
      if (g === false) {
        setNotGit(true);
        setAddErr(S.folder.notGit);
        return;
      }
      setNotGit(false);
      const r = await api.projectAdd(path);
      setJustAdded({ id: r.project.id, name: r.project.name, root: r.project.root ?? path });
      onAdded();
      // Stay on setup, now inside the project just added: the shell holds it (tab, column, Director-General).
      go("launch", {}, r.project.id);
    } catch (e) {
      setAddErr(`${C.fail.add} ${reason(e)}`.trim());
    } finally {
      setAddBusy(false);
    }
  };

  const engine = f.setup?.engine ?? null;
  const agents = agentsOf(f);
  const sandbox = sandboxOf(f);
  const rows = f.preProjectId === (picked?.id ?? null) ? f.pre?.rows : undefined;
  const failedHooks = rows?.find((r) => r.name === "hooks registered" && !r.ok && r.checked !== false);
  const doctorError = rows?.find((r) => r.name === "vajra doctor" && !r.ok && r.checked !== false)?.detail;
  const unreadSettings = rows?.find((r) => r.name === "hooks registered" && r.checked === false && r.fix_reason)?.detail;
  const manualRepair = f.sandbox?.kind === "manual" ? S.sandbox.manual[f.sandbox.code] : undefined;
  const body: Record<StepId, JSX.Element> = {
    folder: <FolderBody repos={f.repos} picked={picked} onUse={(p) => void use(p)} busy={addBusy} error={addErr} onLookAgain={() => scanRepos(true)} />,
    claude: <ClaudeBody agents={agents} tools={toolsOf(f.pre)} error={f.setupError} reload={refreshFacts} onInstallTools={() => api.installDevTools().then(() => C.claude.toolsStarted)} />,
    engine: <>
      {releaseAgents && agentsResult && agentsResult.projectId === projectId && <InstallRecoveryResult name={C.engine.title} result={agentsResult.result} />}
      <EngineBody engine={engine} reload={refreshFacts} onInstallRunning={(running) => {
        if (running) { installAttempt.current++; setAgentsResult(null); setHeld("engine"); }
      }} />
    </>,
    safety: <SafetyBody sandbox={sandbox} hasSandboxChanges={f.sandbox?.kind === "plan" && f.sandbox.plan.blocks.includes("sandbox")} missingSafetyAssets={engine?.installed === true && f.sandbox?.kind === "manual" && f.sandbox.code === "engine_missing"} warnings={f.sandbox?.kind === "plan" ? f.sandbox.plan.warnings : undefined} guardOff={m.guardOff} guardCheck={m.guardCheck} sandboxCheck={m.sandboxCheck} manualRepair={manualRepair} guardCheckDetail={unreadSettings || manualRepair || doctorError} failedHooks={failedHooks} projectId={picked?.id} recovered={f.sandboxRecovered} recoveryPending={f.sandboxRecoveryPending} last={f.sandboxLastApply} reload={refreshFacts} onApplied={(r, guardOnly) => { noteSandboxApply(r, guardOnly); setHeld("safety"); }} />,
    agents: <AgentsBody engine={engine} reload={refreshAfterAgentInstall} captureResult={() => {
      const attempt = ++installAttempt.current;
      return (result) => {
        if (installAttempt.current === attempt && currentEngineState() === "broken") {
          setAgentsResult({ projectId, result });
        }
      };
    }} onInstallRunning={(running) => {
      if (running) { setAgentsResult(null); setHeld("agents"); }
    }} />,
  };
  return (
    <div className="v-screen v-wel" ref={root}>
      <div className="v-screen__body">
        <div className="v-wel__col">
          <div className="v-wel__top">
            <Text as="h1" variant="headline-lg">{C.title}</Text>
            <span className="v-wel__count" role="status">{C.progress(m.ready)}</span>
          </div>
          <div className="v-wel__list">
            <CheckList label={C.listLabel}>
              {STEPS.map((id, i) => {
                const s = m.steps[id];
                return (
                  <CheckRow key={id} n={i + 1} title={TITLE[id]} kind={s.kind} word={s.word} summary={s.summary} open={open === id} onToggle={() => toggle(id)}>
                    {body[id]}
                  </CheckRow>
                );
              })}
            </CheckList>
            <span className="v-wel__hint">
              <span className="v-wel__hint-vis" aria-hidden="true"><Kbd keys={["↑"]} decorative /><Kbd keys={["↓"]} decorative /> · <Kbd keys={["↵"]} decorative /></span>
              <span className="v-sr">{C.keysSpoken}</span>
            </span>
          </div>
          {m.first === null && !m.loading && (
            <div className="v-wel__done">
              {m.other.length === 0
                ? <Text variant="body">{C.readyLine}</Text>
                : (
                  <div>
                    <Text variant="body">{C.blocked(S.home.checkNames[m.other[0].name] ?? m.other[0].name)}</Text>
                    <Details><Text variant="body-sm" muted>{m.other[0].detail}</Text></Details>
                  </div>
                )}
              {m.other.length === 0
                ? <Button size="sm" variant="primary" className="v-wel__go" onClick={() => picked && go("orch", {}, picked.id)}>{C.goChat}</Button>
                : <Button size="sm" onClick={() => void refreshFacts()}>{C.retry}</Button>}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
