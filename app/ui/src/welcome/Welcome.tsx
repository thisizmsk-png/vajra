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
import { useRoute } from "../router";
import { AgentsBody, ClaudeBody, Details, EngineBody, FolderBody, SafetyBody } from "./Bodies";
import { CheckList, CheckRow } from "./CheckRow";
import { noteSandboxApply, refreshFacts, refreshRecoveryFacts, rememberSetupDone, scanRepos, useFacts, useRefreshOnReturn } from "./facts";
import { reason, STEPS } from "./model";
import type { Picked, StepId } from "./model";
import { agentsOf, sandboxOf, setupDone, setupModel, toolsOf } from "./setup";
import "./welcome.css";

const C = S.welcome;
const TITLE: Record<StepId, string> = { folder: C.folder.title, claude: C.claude.title, engine: C.engine.title, safety: C.safety.title, agents: C.agents.title };

export function Welcome({ onAdded }: { onAdded: () => void }) {
  const [route, go] = useRoute();
  const recovery = route.params.recovery === "1";
  const f = useFacts(!recovery);
  const [recoveryProject, setRecoveryProject] = useState<string | null>();
  useEffect(() => {
    if (!recovery) return;
    let live = true;
    void refreshRecoveryFacts().then(() => { if (live) setRecoveryProject(route.project); });
    return () => { live = false; };
  }, [recovery, route.project]);
  // The folder is the project you are in, as the core saved it (the same read every screen makes). `justAdded` only
  // bridges the moment between a pick and the project list answering with it; it is never the source after that.
  const saved = useSavedFolder();
  const [justAdded, setJustAdded] = useState<Picked>(null);
  const picked: Picked = justAdded && justAdded.id !== saved?.id ? justAdded : saved;
  const [addBusy, setAddBusy] = useState(false);
  const [addErr, setAddErr] = useState("");
  const [notGit, setNotGit] = useState(false);
  const [manual, setManual] = useState<{ at: StepId | null; id: StepId | null } | null>(null);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => { scanRepos(); }, []);
  const m = useMemo(() => setupModel(f, picked, notGit), [f, picked, notGit]);
  const checkingRecovery = recovery && recoveryProject !== route.project;
  const unreadRecovery = recovery && !checkingRecovery && !f.pre;
  const done = !checkingRecovery && !unreadRecovery && setupDone(m);
  useEffect(() => { if (done) rememberSetupDone(); }, [done]);

  // Coming back to the window, or a sign-in tab closing, is when a step can have changed: the step turns Ready by
  // itself, with the last answer left on screen while the new one is read.
  useRefreshOnReturn(!done);

  // The step that needs you is open. Opening or closing one by hand holds until the blocker moves on.
  // A step that has just shown a result (the safety change's check) stays open until you move, so the result is not
  // swept away by the next step opening.
  const [held, setHeld] = useState<StepId | null>(null);
  const open = held ?? (manual && manual.at === m.first ? manual.id : m.first);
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
  const hooks = f.pre?.rows.find((r) => r.name === "hooks registered");
  // The installed hook registration command also repairs matcher drift the doctor cannot see.
  const hooksFix = hooks?.ok ? "bash ~/.claude/skills/vajra/scripts/install.sh" : hooks?.fix ?? "";
  const body: Record<StepId, JSX.Element> = {
    folder: <FolderBody repos={f.repos} picked={picked} onUse={(p) => void use(p)} busy={addBusy} error={addErr} onLookAgain={() => scanRepos(true)} />,
    claude: <ClaudeBody agents={agents} tools={toolsOf(f.pre)} error={f.setupError} reload={refreshFacts} onInstallTools={() => api.installDevTools().then(() => C.claude.toolsStarted)} />,
    engine: <EngineBody engine={engine} reload={refreshFacts} />,
    safety: <SafetyBody sandbox={sandbox} warnings={f.sandbox?.kind === "plan" ? f.sandbox.plan.warnings : undefined} guardOff={m.guardOff} line={hooksFix} recovered={f.sandboxRecovered} last={f.sandboxLastApply} reload={refreshFacts} onApplied={(r) => { noteSandboxApply(r); setHeld("safety"); }} />,
    agents: <AgentsBody engine={engine} reload={refreshFacts} />,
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
          {checkingRecovery && <div role="status"><Text variant="body">{C.checking}</Text></div>}
          {unreadRecovery && (
            <div className="v-wel__done">
              <Text variant="body">{C.unread}</Text>
              <Button size="sm" onClick={() => void refreshFacts()}>{C.retry}</Button>
            </div>
          )}
          {!checkingRecovery && !unreadRecovery && m.first === null && !m.loading && (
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
