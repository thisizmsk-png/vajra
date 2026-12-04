// Settings > Providers > Set up (ADR-17): each agent CLI the catalog knows, its state, the vendor's own steps for one
// that is missing or broken, and the CLI's own sign-in in a terminal tab. A source that passed its security review
// (`one_click`) also gets the one-click sheet; every other one stays "Install it yourself", with no Install button.
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Button, Text } from "../../../components/ui/base";
import { S } from "../../../strings";
import { api, isIpcError } from "../../ipc";
import { parseSetupList, parseSetupPlan, parseSetupRun } from "../../setupContract";
import type { PlacedItem, RunReport, SetupList, SetupPlan, SetupRow } from "../../setupContract";
import { LoadingRows, Problem, problemDetail } from "../states";
import { ProviderIcon } from "../ProviderIcon";
import { openSignIn } from "../../terminal/TerminalDock";

const C = S.setup;


/** The Set up list. Asking for it also re-resolves the user PATH in the core (ADR-17 rule 7), so a page recheck awaits
 * `reload` before the checks that read the PATH. The returned promise never rejects. `settled` turns true once the first
 * answer (or error) since `on` arrives, so the page can hold its PATH-dependent reads until then. */
export function useSetup(on = true) {
  const seq = useRef(0);
  const [s, setS] = useState<{ list: SetupList | null; error: string }>({ list: null, error: "" });
  const [settled, setSettled] = useState(false);
  const reload = useCallback((): Promise<void> => {
    const mine = ++seq.current;
    setS((x) => ({ ...x, error: "" }));
    return api.setupList().then((v) => {
      if (mine !== seq.current) return;
      const r = parseSetupList(v);
      setS(r.ok ? { list: r.value, error: "" } : { list: null, error: r.reason === "unsupported_version" ? C.updateNeeded : C.unreadable });
      setSettled(true);
    }, (e) => {
      if (mine !== seq.current) return;
      setS({ list: null, error: problemDetail(e) });
      setSettled(true);
    });
  }, []);
  useEffect(() => {
    if (on) reload();
    else setSettled(false);
    return () => { ++seq.current; };
  }, [on, reload]);
  return { ...s, settled, reload };
}

export function Steps({ row }: { row: SetupRow }) {
  return (
    <div className="v-setup__steps">
      {row.reason_code && C.reason[row.reason_code] && <Text variant="body-sm" muted>{C.reason[row.reason_code]}</Text>}
      <ul className="v-setup__cmds">
        {row.commands.map((c) => (
          <li key={c.command}>
            <span className="v-setup__tool">{C.tool[c.tool] ?? c.tool}</span>
            <code className="v-prov__path">{c.command}</code>
          </li>
        ))}
      </ul>
      <p className="v-setup__docs">
        <span className="v-setup__tool" aria-hidden="true">{C.docs}</span>
        <code className="v-prov__path" aria-label={C.vendorSteps(row.name)}>{row.docs_url}</code>
      </p>
    </div>
  );
}

type Sheet =
  | { at: "idle" }
  | { at: "planning" }
  | { at: "error"; detail: string }
  | { at: "manual"; code: string }
  | { at: "plan"; plan: SetupPlan }
  | { at: "running"; plan: SetupPlan }
  | { at: "done" };

const MAX_OUTPUT = 400;

/** The live install output: the `setup-<id>` stream, read while the run is in flight. */
function useOutput(stream: string, on: boolean) {
  const [lines, setLines] = useState<string[]>([]);
  const latest = useRef<string[]>([]);
  const after = useRef(0);
  const pull = useCallback(() => api.tail(stream, after.current).then((t) => {
    const unread = t?.lines?.filter((line) => line.seq > after.current);
    if (unread?.length) {
      after.current = unread[unread.length - 1].seq;
      latest.current = [...latest.current, ...unread.map((line) => line.text)].slice(-MAX_OUTPUT);
      setLines(latest.current);
    }
    return latest.current;
  }, () => latest.current), [stream]);
  useEffect(() => {
    if (!on) return;
    const t = setInterval(pull, 400);
    return () => clearInterval(t);
  }, [on, pull]);
  return { lines, pull, clear: () => {
    latest.current = [];
    setLines(latest.current);
  } };
}

/** What a one-click sheet installs: a catalog harness row, or the engine scripts (id `engine`, D7). */
type Target = { id: string; name: string; state: string; engine?: boolean };

/** The engine's own facts on its sheet (D7 E7): what kind of change it is, what is there now, the bundle's hash, the
 * workflows it writes and, for a Repair, how many files differ. */
function EngineFacts({ p }: { p: SetupPlan }) {
  const e = p.engine;
  if (!e) return null;
  return (
    <>
      <dt>{C.engineField.change}</dt><dd>{C.engineCase[e.case] ?? e.case}</dd>
      {e.old_version && <><dt>{C.engineField.installedNow}</dt><dd><span className="v-num">{e.old_version}</span></dd></>}
      {e.differs !== null && <><dt>{C.engineField.differs}</dt><dd>{C.engineDiffers(e.differs)}</dd></>}
      <dt>{C.engineField.bundle}</dt><dd><code className="v-prov__path">{e.tgz_sha256}</code></dd>
      {e.workflows.length > 0 && <><dt>{C.engineField.workflows}</dt><dd><code className="v-prov__path">{e.workflows.join(", ")}</code></dd></>}
      {e.agents.length > 0 && <><dt>{C.engineField.agents}</dt><dd><code className="v-prov__path">{e.agents.join(", ")}</code></dd></>}
      {e.skills.length > 0 && <><dt>{C.engineField.skills}</dt><dd><code className="v-prov__path">{e.skills.join(", ")}</code></dd></>}
    </>
  );
}

/** ADR-17 17b: the one-click sheet. Shows the exact command and everything it binds; Install asks the core for a
 * consent token on that plan's hash and runs with it. The token lives only in this click's local. */
/** `guided` (the setup flow): the plan is read as soon as the sheet shows (reading it changes nothing), so installing is
 * one click; the sheet says in a sentence what will be added, and the exact command, hash and file lists are under
 * Details, there before the click. `label` names the button. Settings leaves both out and shows everything. */
export function OneClick({ row, reload, opened, guided = false, label, why, agentsToRestore = [], skillsToRestore = [], chooseAgentFirst = false, planRevision = 0, placementPending = false, onPlacementPending, onInstallRunning, captureResult }: { row: Target; reload: () => Promise<void>; opened: () => void; guided?: boolean; label?: string; /** The step's one sentence, shown between the action and Details. */ why?: string; agentsToRestore?: string[]; skillsToRestore?: string[]; chooseAgentFirst?: boolean; planRevision?: number | string; placementPending?: boolean; onPlacementPending?: (pending: boolean) => void; onInstallRunning?: (running: boolean) => void; captureResult?: () => (result: InstallResult) => void }) {
  const [s, setS] = useState<Sheet>({ at: "idle" });
  const [completed, setCompleted] = useState<{ plan: SetupPlan; report: RunReport } | null>(null);
  const [restoring, setRestoring] = useState(false);
  const [restoreError, setRestoreError] = useState("");
  const titleId = useId();
  const out = useOutput(`setup-${row.id}`, s.at === "running");
  const eng = row.engine === true;
  const auto = useRef(false);
  const seenRevision = useRef(planRevision);
  const planRequest = useRef(0);
  useEffect(() => {
    if (!guided || auto.current) return;
    auto.current = true;
    plan();
  // Once, when the guided sheet first shows.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [guided]);
  const plan = () => {
    const request = ++planRequest.current;
    opened();
    setS({ at: "planning" });
    api.setupPlan(row.id).then((v) => {
      if (request !== planRequest.current) return;
      const r = parseSetupPlan(v);
      if (!r.ok) setS({ at: "error", detail: r.reason === "unsupported_version" ? C.updateNeeded : C.unreadable });
      else setS(r.value.kind === "plan" ? { at: "plan", plan: r.value.plan } : { at: "manual", code: r.value.code });
    }, (e) => {
      if (request === planRequest.current) setS({ at: "error", detail: problemDetail(e) });
    });
  };
  useEffect(() => {
    if (seenRevision.current === planRevision || s.at === "running") return;
    seenRevision.current = planRevision;
    if (s.at !== "idle") plan();
    // Refresh when a saved choice or a changed destination invalidates the plan.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [planRevision, s.at]);
  const install = async (p: SetupPlan) => {
    onInstallRunning?.(true);
    const saveResult = captureResult?.();
    let result: InstallResult | undefined;
    setCompleted(null);
    out.clear();
    setS({ at: "running", plan: p });
    try {
      const { token } = await api.setupConsent(row.id, p.hash);
      const report = parseSetupRun(await api.setupRun(row.id, token));
      const lines = await out.pull();
      if (report) {
        result = { report, lines };
        setCompleted({ plan: p, report });
        setS({ at: "done" });
      } else {
        setS({ at: "error", detail: C.unreadable });
      }
    } catch (e) {
      const reason = isIpcError(e) ? runReason(e.error, e.detail) ?? (eng ? enginePlanReason(e.error) : null) : null;
      setS({ at: "error", detail: reason ?? problemDetail(e) });
    }
    await reload().finally(() => onInstallRunning?.(false));
    if (result) saveResult?.(result);
  };
  const offerPlacement = async (kind: PlacedItem["kind"], name: string) => {
    setRestoring(true);
    onPlacementPending?.(true);
    setRestoreError("");
    try {
      await api.setupPlaced(kind, name, "offer");
      if (s.at !== "idle") plan();
      await reload();
    } catch (e) {
      setRestoreError(problemDetail(e));
    } finally {
      setRestoring(false);
      onPlacementPending?.(false);
    }
  };
  const restoreChoices = (agentsToRestore.length > 0 || skillsToRestore.length > 0) && (
    <>
      {([
        ["agent", C.restoreAgents, agentsToRestore],
        ["skill", C.restoreSkills, skillsToRestore],
      ] as const).map(([kind, title, names]) => names.length > 0 && (
        <ul key={kind} className="v-setup__cmds v-setup__placed" aria-label={title}>
          {names.map((name) => (
            <li key={name}>
              <span className="v-setup__tool">{C.placedState.removed}</span>
              <code className="v-prov__path">{name}</code>
              <span className="v-setup__actions"><Button size="sm" variant="ghost" disabled={restoring || placementPending} aria-label={C.placedOfferLabel(name)} onClick={() => offerPlacement(kind, name)}>{C.placedOffer}</Button></span>
            </li>
          ))}
        </ul>
      ))}
      {restoreError && <Problem title={C.placedFailed} detail={restoreError} />}
    </>
  );
  if (s.at === "idle" && guided) return why ? <Text variant="body-sm" muted>{why}</Text> : null;
  if (s.at === "idle") {
    return <>{restoreChoices}<div className="v-setup__actions"><Button size="sm" disabled={restoring || placementPending} onClick={plan}>{eng ? C.enginePlan : C.planOneClick(row.name)}</Button></div></>;
  }
  // The step's sentence stays under whatever the sheet is showing, so the step never reads as a bare spinner or error.
  const whyLine = guided && why ? <Text variant="body-sm" muted>{why}</Text> : null;
  const planning = s.at === "planning" ? <LoadingRows rows={1} label={eng ? C.enginePlanning : C.planning} />
    : s.at === "error" ? <Problem title={C.planFailed} detail={s.detail} retry={plan} />
    : s.at === "manual" ? <Text variant="body-sm" muted>{(eng ? C.engineManual[s.code] : C.manual[s.code]) ?? C.manualOther}</Text>
    : null;
  const p = "plan" in s ? s.plan : completed?.plan;
  if (!p) return <>{s.at !== "planning" && restoreChoices}{planning}{whyLine}</>;
  const report = completed?.report;
  const verb = eng ? C.engineVerb[p.engine?.case ?? "fresh"] ?? C.engineVerb.fresh : row.state === "broken" ? C.repair(row.name) : C.install(row.name);
  const notes = eng ? C.engineNote : C.note;
  const facts = (
      <dl className="v-prov__facts">
        <dt>{C.field.command}</dt><dd><code className="v-prov__path">{p.command.join(" ")}</code></dd>
        <dt>{C.field.source}</dt><dd>{p.source}</dd>
        {p.version && <><dt>{C.field.version}</dt><dd><span className="v-num">{p.version}</span></dd></>}
        <EngineFacts p={p} />
        {p.tools.length > 0 && (
          <>
            <dt>{C.field.tools}</dt>
            <dd>
              <ul className="v-setup__cmds">
                {p.tools.map((t) => (
                  <li key={t.role}>
                    <span className="v-setup__tool">{t.role}</span>
                    <code className="v-prov__path">{t.path}</code>
                    {t.owned_by_you && <Text as="span" variant="body-sm" muted>{C.ownedByYou}</Text>}
                  </li>
                ))}
              </ul>
            </dd>
          </>
        )}
        {p.target && <><dt>{C.field.target}</dt><dd><code className="v-prov__path">{p.target}</code></dd></>}
        {p.scope_registry && <><dt>{C.field.scope}</dt><dd><code className="v-prov__path">{p.scope_registry}</code></dd></>}
        {p.deps.length > 0 && <><dt>{C.field.deps}</dt><dd>{p.deps.join(", ")}</dd></>}
        {p.needs_admin && <><dt>{C.field.admin}</dt><dd><code className="v-prov__path">{p.needs_admin.path}</code></dd></>}
      </dl>
  );
  const noteLines = p.notes.map((n) => notes[n] && <Text key={n} variant="body-sm" muted>{notes[n]}</Text>);
  const keptSkills = report && (
    <>
      {report.kept_agents.map((name) => <Text key={`a-${name}`} variant="body-sm">{C.engineKeptAgent(name)}</Text>)}
      {report.kept_skills.map((name) => <Text key={`s-${name}`} variant="body-sm">{C.engineKeptSkill(name)}</Text>)}
    </>
  );
  const status = <InstallStatus name={row.name} report={report} running={s.at === "running"} />;
  const output = (s.at === "running" || report) && out.lines.length > 0 && (
    <InstallerOutput name={row.name} lines={out.lines} />
  );
  const progress = (
    <>
      {status}
      {report?.backup && <Text variant="body-sm" muted>{C.engineBackup(report.backup)}</Text>}
      {keptSkills}
    </>
  );
  if (guided) {
    const e = p.engine;
    return (
      <div className="v-setup__guided">
        {s.at === "plan" && !p.needs_admin && (!chooseAgentFirst || (e?.agents.length ?? 0) > 0) && (
          <div className="v-setup__actions">
            <Button size="sm" variant="primary" disabled={restoring || seenRevision.current !== planRevision} onClick={() => install(p)} data-autofocus>{label ?? verb}</Button>
            {e && <Text as="span" variant="body-sm" muted>{C.guidedAdds(e.agents.length, e.skills.length)}</Text>}
          </div>
        )}
        {s.at !== "running" && restoreChoices}
        {p.needs_admin && <Text variant="body-sm">{C.admin[p.needs_admin.reason] ?? C.admin.not_writable}</Text>}
        {progress}
        {planning}
        {why && <Text variant="body-sm" muted>{why}</Text>}
        <details className="v-wel__details">
          <summary>{S.welcome.details}</summary>
          <div className="v-wel__detailsbody">
            {facts}
            {noteLines}
            {output}
          </div>
        </details>
      </div>
    );
  }
  return (
    <section className="v-setup__sheet" aria-labelledby={titleId}>
      <h4 id={titleId} className="v-prov__title">{eng ? C.engineSheetTitle : C.sheetTitle(row.name)}</h4>
      {facts}
      {noteLines}
      {eng && s.at === "plan" && <Text variant="body-sm" muted>{C.engineRestart}</Text>}
      {s.at !== "running" && restoreChoices}
      {p.needs_admin && <Text variant="body-sm">{C.admin[p.needs_admin.reason] ?? C.admin.not_writable}</Text>}
      {s.at === "plan" && !p.needs_admin && (
        <div className="v-setup__actions">
          <Button size="sm" disabled={restoring || placementPending || seenRevision.current !== planRevision} onClick={() => install(p)}>{verb}</Button>
          <Text as="span" variant="body-sm" muted>{C.consentHint}</Text>
        </div>
      )}
      {status}
      {eng && report?.outcome === "installed" && <Text variant="body-sm" muted>{C.engineRestart}</Text>}
      {report?.backup && <Text variant="body-sm" muted>{C.engineBackup(report.backup)}</Text>}
      {keptSkills}
      {output && (
        <details className="v-wel__details">
          <summary>{C.outputDetails}</summary>
          <div className="v-wel__detailsbody">{output}</div>
        </details>
      )}
      {planning}
    </section>
  );
}

export type InstallResult = { report: RunReport; lines: string[] };

function InstallStatus({ name, report, running = false, recovery = false }: { name: string; report: RunReport | undefined | null; running?: boolean; recovery?: boolean }) {
  const summary = report && runSummary(name, report);
  return (
    <p className="v-setup__status" role="status" aria-live="polite" aria-atomic="true">
      {running && <Text as="span" variant="body-sm" muted>{C.running}</Text>}
      {report && <Text as="span" variant="body-sm">{C.outcome[recovery ? "broken" : report.outcome] ?? C.outcome.broken}</Text>}
      {summary && <><br /><Text as="span" variant="body-sm" muted>{summary}</Text></>}
    </p>
  );
}

function InstallerOutput({ name, lines }: { name: string; lines: string[] }) {
  return <pre className="v-setup__output" aria-label={C.output(name)}>{lines.join("\n")}</pre>;
}

export function InstallRecoveryResult({ name, result }: { name: string; result: InstallResult }) {
  return (
    <>
      <InstallStatus name={name} report={result.report} recovery />
      {result.lines.length > 0 && (
        <details className="v-wel__details">
          <summary>{C.outputDetails}</summary>
          <div className="v-wel__detailsbody"><InstallerOutput name={name} lines={result.lines} /></div>
        </details>
      )}
    </>
  );
}

function enginePlanReason(code: string): string | null {
  const message = C.engineManual[code];
  return typeof message === "string" ? message : null;
}

function runReason(code: string | null, detail?: string): string | null {
  if (code === "engine_in_use" && detail === "a terminal is opening") return C.engineStarting;
  const message = code === null ? null : C.runReason[code];
  return typeof message === "string" ? message : null;
}

/** The app's one-line summary of a finished install: the version now in place, or why it stopped (by its reason code,
 * else its exit code). Null when there is nothing to add to the outcome line. */
function runSummary(name: string, r: RunReport): string | null {
  if (r.outcome === "installed") return r.version ? C.doneVersion(name, r.version) : null;
  return runReason(r.reason) ?? (r.exit !== null ? C.exitCode(r.exit) : null);
}

function Row({ row, reload }: { row: SetupRow; reload: () => Promise<void> }) {
  const id = useId();
  const installed = row.state === "installed" || row.state === "unsupported";
  // Once opened, the sheet stays: a successful install turns the row Installed, which is no longer offered one-click,
  // and the report and output must not vanish with it.
  const [opened, setOpened] = useState(false);
  const open = useCallback(() => setOpened(true), []);
  return (
    <section className="v-prov v-setup__row" aria-labelledby={id}>
      <h3 id={id} className="v-prov__title"><ProviderIcon family={row.id} />{row.name}</h3>
      <dl className="v-prov__facts">
        <dt>{S.providers.version}</dt>
        <dd>
          <span className="v-setup__state" data-state={row.state}>{C.state[row.state]}</span>
          {row.version && <span className="v-num">{row.version}</span>}
        </dd>
        {row.path && <><dt>{S.providers.path}</dt><dd><code className="v-prov__path">{row.path}</code></dd></>}
      </dl>
      {!installed && <Steps row={row} />}
      {(row.one_click || opened) && <OneClick row={row} reload={reload} opened={open} />}
      {row.can_sign_in && (
        <div className="v-setup__actions">
          <Button size="sm" variant="ghost" onClick={() => openSignIn({ id: row.id, label: C.signInTab(row.name) })}>{C.signIn(row.name)}</Button>
          <Text as="span" variant="body-sm" muted>{C.signInHint}</Text>
        </div>
      )}
    </section>
  );
}

/** The engine-scripts row. Its state chip reuses the harness states' colours: broken is broken, installing and missing
 * read as manual. Once the security review turns the gate on (`one_click`), the same one-click sheet as a harness. */
export function OccupiedAgents({ names, repairBlock }: { names: string[]; repairBlock?: string }) {
  return <>{names.map((name) => {
    const path = C.placedPath("agent", name);
    return <Text key={name} variant="body-sm">{repairBlock ? C.restoreRepairBlocked(path, repairBlock) : C.agentDestinationOccupied(path)}</Text>;
  })}</>;
}

export function ManualRestore({ names, kind = "agent" }: { names: string[]; kind?: "agent" | "skill" }) {
  if (names.length === 0) return null;
  const guidance = kind === "skill" ? C.skillsManualRestore : C.agentsManualRestore;
  return <><Text variant="body-sm">{guidance(names.join(", "))}</Text><code className="v-prov__path">{C.agentDoctorCommand}</code></>;
}

function Engine({ engine, reload }: { engine: SetupList["engine"]; reload: () => Promise<void> }) {
  const id = useId();
  const [opened, setOpened] = useState(false);
  const [placementRevision, setPlacementRevision] = useState(0);
  const [placementPending, setPlacementPending] = useState(false);
  const [installRunning, setInstallRunning] = useState(false);
  const open = useCallback(() => setOpened(true), []);
  const chip = engine.state === "installed" ? "installed" : engine.state === "broken" ? "broken" : "manual";
  const placed = engine.placed ?? [];
  const occupied = engine.agents_occupied ?? [];
  const occupiedSkills = engine.skills_occupied ?? [];
  const manualRestore = engine.agents_manual_restore ?? [];
  const repairAllowed = engine.placement_repair_allowed !== false;
  // Unacknowledged removals already have an Add back button in the placement list.
  const hasRemovalNotice = (kind: PlacedItem["kind"], name: string) => placed.some((item) => item.kind === kind && item.name === name && item.state === "removed");
  const eligibleAgents = repairAllowed ? engine.agents_to_restore ?? [] : [];
  const agentsToRestore = eligibleAgents.filter((name) => !hasRemovalNotice("agent", name));
  const eligibleSkills = repairAllowed ? engine.skills_to_restore ?? [] : [];
  const skillsToRestore = eligibleSkills.filter((name) => !hasRemovalNotice("skill", name));
  return (
    <section className="v-prov v-setup__row" aria-labelledby={id}>
      <h3 id={id} className="v-prov__title">{C.engine}</h3>
      <dl className="v-prov__facts">
        <dt>{S.providers.version}</dt>
        <dd><span className="v-setup__state" data-state={chip}>{C.engineState[engine.state] ?? C.engineState.missing}</span></dd>
      </dl>
      {engine.state === "broken" && <Text variant="body-sm">{C.engineBroken}</Text>}
      {engine.state === "installing" && <p className="v-setup__status" aria-live="polite"><Text as="span" variant="body-sm" muted>{C.engineInstalling}</Text></p>}
      {engine.state !== "installed" && engine.state !== "installing" && (
        <div className="v-setup__steps">
          {engine.line ? (
            <>
              <Text variant="body-sm" muted>{C.engineHint}</Text>
              <code className="v-prov__path">{engine.command}</code>
            </>
          ) : (
            <Text variant="body-sm">{engine.reason === "leftover_folder" ? C.engineLeftover : C.engineNoBundle}</Text>
          )}
        </div>
      )}
      <OccupiedAgents names={occupied} repairBlock={engine.placement_repair_block} />
      {occupiedSkills.map((name) => {
        const path = C.placedPath("skill", name);
        return <Text key={name} variant="body-sm">{engine.placement_repair_block ? C.restoreRepairBlocked(path, engine.placement_repair_block) : C.skillDestinationOccupied(path)}</Text>;
      })}
      <ManualRestore names={manualRestore} />
      <ManualRestore kind="skill" names={engine.skills_manual_restore ?? []} />
      {(engine.one_click || opened) && <OneClick row={{ id: "engine", name: C.engine, state: engine.state, engine: true }} reload={reload} opened={open} agentsToRestore={agentsToRestore} skillsToRestore={skillsToRestore} planRevision={JSON.stringify([placementRevision, occupied, occupiedSkills, engine.placement_repair_block])} placementPending={placementPending} onPlacementPending={setPlacementPending} onInstallRunning={setInstallRunning} />}
      {placed.length > 0 && <Placed items={placed} reload={reload} offered={() => setPlacementRevision((revision) => revision + 1)} pending={placementPending} onPending={setPlacementPending} eligibleAgents={eligibleAgents} eligibleSkills={eligibleSkills} installRunning={installRunning} />}
    </section>
  );
}

/** bhishma L4, L7, L8 on PR 332: what an engine install placed that changed or went since. A changed one can be kept as
 * the owner's (no longer listed); a removed one can be added back by the next engine install. Neither button touches
 * the folder or file itself. */
function Placed({ items, reload, offered, pending, onPending, eligibleAgents, eligibleSkills, installRunning }: { items: PlacedItem[]; reload: () => Promise<void>; offered: () => void; pending: boolean; onPending: (pending: boolean) => void; eligibleAgents: string[]; eligibleSkills: string[]; installRunning: boolean }) {
  const id = useId();
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const decide = (i: PlacedItem, action: "keep" | "offer") => {
    setBusy(`${i.kind}:${i.name}`);
    if (action === "offer") onPending(true);
    setError("");
    api.setupPlaced(i.kind, i.name, action).then(() => {
      if (action === "offer") offered();
      return reload();
    }, (e) => setError(problemDetail(e))).finally(() => {
      setBusy("");
      if (action === "offer") onPending(false);
    });
  };
  return (
    <section className="v-setup__steps" aria-labelledby={id}>
      <h4 id={id} className="v-prov__title">{C.placedTitle}</h4>
      <Text variant="body-sm" muted>{C.placedLede}</Text>
      <ul className="v-setup__cmds v-setup__placed">
        {items.map((i) => {
          const canOffer = i.state === "removed" && (i.kind === "skill" ? eligibleSkills : eligibleAgents).includes(i.name);
          return (
            <li key={`${i.kind}:${i.name}`}>
              <span className="v-setup__tool">{C.placedState[i.state]}</span>
              <code className="v-prov__path">{C.placedPath(i.kind, i.name)}</code>
              <span className="v-setup__actions">
                {canOffer && <Button size="sm" variant="ghost" disabled={installRunning || pending || busy !== ""} aria-label={C.placedOfferLabel(i.name)} onClick={() => decide(i, "offer")}>{C.placedOffer}</Button>}
                <Button size="sm" variant="ghost" disabled={pending || busy !== ""} aria-label={C.placedKeepLabel(i.name)} onClick={() => decide(i, "keep")}>{C.placedKeep}</Button>
              </span>
            </li>
          );
        })}
      </ul>
      {error && <Problem title={C.placedFailed} detail={error} />}
    </section>
  );
}

/** The Set up panel; Settings > Providers mounts it above the agents on this Mac and passes its own `useSetup`, so the
 * page's Check again re-reads it. Without one the panel loads by itself. */
export function SetupPanel({ setup }: { setup?: ReturnType<typeof useSetup> }) {
  const own = useSetup(!setup);
  const { list, error, reload } = setup ?? own;
  return (
    <section aria-labelledby="v-settings-setup" className="v-panel v-settings__checks">
      <div className="v-panel__bar">
        <h2 id="v-settings-setup" className="v-panel__title">{C.title}</h2>
      </div>
      <div className="v-panel__body v-prov__list">
        <Text variant="body-sm" muted>{C.lede}</Text>
        {error && <Problem title={C.failed} detail={error} retry={reload} />}
        {!list && !error && <LoadingRows rows={3} label={C.checking} />}
        {list?.rows.map((r) => <Row key={r.id} row={r} reload={reload} />)}
        {list && <Engine engine={list.engine} reload={reload} />}
      </div>
    </section>
  );
}
