// AC-3.4.10: turn on Claude Code's OS sandbox with the engine's own policy. The sheet shows the exact change (the
// core's list of changes, as diff lines), and Apply asks the core for a single-use consent token on that plan's hash
// and applies with it. The token lives only in the click's local. The core backs up, writes, runs vajra-doctor and
// rolls back if the check fails; the sheet shows what the doctor said. Used by Welcome, Settings and the
// Director-General.
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Button, Text } from "../../../components/ui/base";
import { S } from "../../../strings";
import { api, isIpcError } from "../../ipc";
import { diffLines, isHookNote, parseSandboxPlan, parseSandboxResult, sandboxRecovery, sandboxRecoveryNeedsRetry, sandboxRecoveryPending } from "../../sandboxContract";
import type { SandboxAnswer, SandboxPlan, SandboxResult, SandboxWarning } from "../../sandboxContract";
import { noteSandboxApply, noteExternalSandboxRecovery, useFacts } from "../../welcome/facts";
import { LoadingRows, Problem, problemDetail } from "../states";
import "./sandbox.css";

const C = S.sandbox;

type Sheet =
  | { at: "idle" }
  | { at: "planning" }
  | { at: "error"; detail: string }
  | { at: "recovery"; recovered: SandboxResult | null; checking?: boolean; detail?: string }
  | { at: "manual"; code: string; recovered?: SandboxResult }
  | { at: "plan"; plan: SandboxPlan; busy: boolean; recovered?: SandboxResult }
  | { at: "applying"; plan: SandboxPlan }
  | { at: "done"; plan: SandboxPlan; result: SandboxResult };

/** Read the plan once: Welcome's row and Settings' state chip say On, Off or Needs the engine from it. `recovered` is
 *  how an interrupted change was finished: the core reports it on one plan only (usually this hook's first), so it is
 *  kept here for the screen to show, through later reloads. */
export function useSandboxPlan(on = true) {
  const [s, setS] = useState<{ answer: SandboxAnswer | null; error: string; recovered: SandboxResult | null; pending: boolean }>({ answer: null, error: "", recovered: null, pending: false });
  const reload = useCallback((): Promise<void> => api.sandboxPlan().then((v) => {
    const r = parseSandboxPlan(v);
    if (r.ok) noteExternalSandboxRecovery(r.value);
    setS((prev) => r.ok
      ? { answer: r.value, error: "", recovered: sandboxRecovery(prev.recovered, r.value), pending: sandboxRecoveryPending(prev.pending, r.value) }
      : { ...prev, answer: null, error: r.reason === "unsupported_version" ? S.setup.updateNeeded : S.setup.unreadable });
  }, (e) => setS((prev) => ({ ...prev, answer: null, error: problemDetail(e) }))), []);
  useEffect(() => { if (on) void reload(); }, [on, reload]);
  /** After an apply from this screen: a successful one supersedes a retained recovery failure (codex-327); any other
   *  keeps it. Then the plan is read again. */
  const afterApply = useCallback((r: SandboxResult): Promise<void> => {
    if (r.outcome === "applied") setS((prev) => ({ ...prev, answer: prev.answer ? { ...prev.answer, lastApply: undefined } : null, recovered: null, pending: false }));
    return reload();
  }, [reload]);
  return { ...s, reload, afterApply };
}

/** On when the policy is already merged (no changes left); a manual answer for a missing engine is its own state.
 * `last` is this session's last apply that did not end applied: the setup Safety step's rule (bhishma-335 N5), so a
 * broken apply whose rules are still in the file never reads On here while setup says it failed. */
export function sandboxState(a: SandboxAnswer | null, last?: SandboxResult["outcome"] | null): "on" | "off" | "unknown" | "needsEngine" | "weakened" | "failed" {
  if (last === "broken") return "failed";
  if (last && last !== "applied") return "off";
  if (!a) return "unknown";
  if (a.kind === "manual") return a.code === "engine_missing" ? "needsEngine" : "off";
  if (a.plan.changes.length > 0) return "off";
  // bhishma-327 L4: Vajra's rules are all in, but the owner's own settings weaken them: never plainly On.
  return a.plan.warnings.some((w) => !isHookNote(w)) ? "weakened" : "on";
}

/** The sheet. `start` opens it on its plan at once (the Director-General's action); `done` fires after an apply with
 *  its result; `reload` (the setup step's refresh, same shape as the engine's one-click sheet) runs after any apply. */
export function SandboxSheet({ start = false, done, reload, autoFocus = false, verify = false, guardOnly = false, guardProjectId, recheckGuard, onApplying, onPreview, readOnly = false }: { start?: boolean; done?: (r: SandboxResult) => void; reload?: () => Promise<void>; autoFocus?: boolean; verify?: boolean; guardOnly?: boolean; guardProjectId?: string; recheckGuard?: () => Promise<void>; readOnly?: boolean; onApplying?: (active: boolean) => void; onPreview?: (answer: SandboxAnswer) => void }) {
  const [s, setS] = useState<Sheet>({ at: "idle" });
  const titleId = useId();
  const recovery = useRef<{ pending: boolean; recovered: SandboxResult | null }>({ pending: false, recovered: null });
  const request = useRef(0);
  const plan = useCallback(() => {
    const id = ++request.current;
    const failed = (detail: string) => {
      if (request.current !== id) return;
      const { pending, recovered } = recovery.current;
      setS(pending || sandboxRecoveryNeedsRetry(recovered) ? { at: "recovery", recovered, detail } : { at: "error", detail });
    };
    const previous = recovery.current;
    setS(previous.pending || sandboxRecoveryNeedsRetry(previous.recovered)
      ? { at: "recovery", recovered: previous.recovered, checking: true } : { at: "planning" });
    api.sandboxPlan(guardOnly, guardProjectId).then((v) => {
      if (request.current !== id) return;
      const r = parseSandboxPlan(v);
      if (!r.ok) {
        failed(r.reason === "unsupported_version" ? S.setup.updateNeeded : S.setup.unreadable);
        return;
      }
      const answer = r.value;
      onPreview?.(answer);
      const pending = sandboxRecoveryPending(recovery.current.pending, answer);
      const recovered = sandboxRecovery(recovery.current.recovered, answer);
      recovery.current = { pending, recovered: sandboxRecoveryNeedsRetry(recovered) ? recovered : null };
      if (pending || sandboxRecoveryNeedsRetry(recovered)) {
        setS({ at: "recovery", recovered });
      } else if (guardOnly && answer.kind === "plan" && answer.plan.blocks.includes("sandbox")) {
        failed(S.setup.updateNeeded);
      } else {
        setS(answer.kind === "plan" ? { at: "plan", plan: answer.plan, busy: answer.busy, recovered: recovered ?? undefined }
          : { at: "manual", code: answer.code, recovered: recovered ?? undefined });
      }
    }, (e) => failed(problemDetail(e)));
  }, [guardOnly, guardProjectId, onPreview]);
  useEffect(() => { if (start) plan(); }, [start, plan]);
  const apply = async (p: SandboxPlan) => {
    setS({ at: "applying", plan: p });
    onApplying?.(true);
    try {
      const { token } = await api.sandboxConsent(p.hash);
      const result = parseSandboxResult(await api.sandboxApply(token, guardOnly, guardProjectId));
      if (!result) return setS({ at: "error", detail: S.setup.unreadable });
      setS({ at: "done", plan: p, result });
      done?.(result);
      await reload?.();
    } catch (e) {
      const words = isIpcError(e) ? C.refused[e.error] : undefined;
      setS({ at: "error", detail: words ?? problemDetail(e) });
    } finally {
      onApplying?.(false);
    }
  };
  if (readOnly && s.at !== "done") return null;
  if (s.at === "idle") {
    return <div className="v-setup__actions"><Button size="sm" onClick={plan} data-autofocus={autoFocus || undefined}>{C.review}</Button></div>;
  }
  if (s.at === "planning") return <LoadingRows rows={2} label={C.reviewing} />;
  if (s.at === "error") return <Problem title={C.failed} detail={s.detail} retry={plan} />;
  if (s.at === "recovery") {
    return <>
      {s.recovered && sandboxRecoveryNeedsRetry(s.recovered) ? <Recovered r={s.recovered} />
        : <Text variant="body-sm">{S.welcome.safety.recoveryPendingWhy}</Text>}
      {s.detail && <Text variant="body-sm" muted>{s.detail}</Text>}
      <Button size="sm" disabled={s.checking} onClick={plan}>{C.checkAgain}</Button>
    </>;
  }
  const recovered = (s.at === "manual" || s.at === "plan") && s.recovered ? <Recovered r={s.recovered} /> : null;
  if (s.at === "manual") return <>{recovered}<Text variant="body-sm" muted>{C.manual[s.code] ?? C.manualOther}</Text>{guardOnly && <Button size="sm" onClick={plan}>{C.review}</Button>}</>;
  const p = s.plan;
  const settingsChanged = s.at === "done" && s.result.reason === "settings_changed";
  const canReviewAgain = settingsChanged || (guardOnly && s.at === "done" && (s.result.outcome === "rolled_back" || s.result.outcome === "not_active"));
  const reviewAgain = !readOnly && canReviewAgain && <Button size="sm" onClick={plan}>{C.review}</Button>;
  if (p.changes.length === 0) {
    // Nothing left to write. After an apply that did not land (`verify`), the rules can be in the file while this
    // session still holds that failure: the same consented apply on the empty plan only re-runs the check, and an
    // `applied` answer clears the failure (codex-335).
    return (
      <>
        {recovered}
        {!settingsChanged && <>
          <Text variant="body-sm" muted>{guardOnly ? C.guardAlready : C.already}</Text>
          <SandboxWarnings warnings={p.warnings} />
        </>}
        {s.at === "plan" && recheckGuard && (
          <Button size="sm" onClick={() => void recheckGuard()}>{S.welcome.retry}</Button>
        )}
        {s.at === "plan" && verify && (
          <div className="v-setup__actions">
            <Button size="sm" onClick={() => void apply(p)} disabled={s.busy}>{C.verify}</Button>
            <Text as="span" variant="body-sm" muted>{s.busy ? C.busy : C.verifyHint}</Text>
            {guardOnly && s.busy && <Button size="sm" variant="ghost" onClick={plan}>{C.checkAgain}</Button>}
          </div>
        )}
        {s.at === "applying" && <p className="v-setup__status" aria-live="polite"><Text as="span" variant="body-sm" muted>{C.applying}</Text></p>}
        {s.at === "done" && <Result r={s.result} guardOnly={guardOnly} />}
        {reviewAgain}
      </>
    );
  }
  const lines = diffLines(p.changes);
  // G1 (vajra-87): once the change is applied it is no longer something to approve. The outcome and the restart note
  // stay; the change itself and the check's lines fold under "What changed".
  if (s.at === "done" && s.result.outcome === "applied" && s.result.reason !== "settings_changed") {
    return (
      <div className="v-sbx">
        <p className="v-setup__status" role="status"><Text as="span" variant="body-sm">{guardOnly ? C.guardApplied : C.outcome.applied}</Text></p>
        <Text variant="body-sm" muted>{guardOnly ? C.guardRestart : C.restart}</Text>
        <details className="v-wel__details">
          <summary>{S.welcome.safety.appliedDetails}</summary>
          <div className="v-wel__detailsbody">
            <dl className="v-prov__facts">
              <dt>{C.field.file}</dt><dd><code className="v-prov__path">{p.settings}</code></dd>
              <dt>{C.field.change}</dt><dd>{C.changes(p.changes.length)}</dd>
            </dl>
            <pre className="v-sbx__diff" tabIndex={0} aria-label={C.diffLabel}>
              {lines.map((l, i) => <span key={i} className={l.sign === "+" ? "v-sbx__add" : "v-sbx__del"}><span aria-hidden="true">{l.sign === "+" ? "+ " : "− "}</span>{l.text}{"\n"}</span>)}
            </pre>
            <SandboxWarnings warnings={p.warnings} />
            {s.result.doctor && s.result.doctor.lines.length > 0 && <pre className="v-setup__output" aria-label={C.doctorLines}>{s.result.doctor.lines.join("\n")}</pre>}
            {s.result.backup && <Text variant="body-sm" muted>{C.backup(s.result.backup)}</Text>}
          </div>
        </details>
      </div>
    );
  }
  return (
    <section className="v-setup__sheet v-sbx" aria-labelledby={titleId}>
      <h4 id={titleId} className="v-prov__title">{guardOnly ? C.guardTitle : C.sheetTitle}</h4>
      {recovered}
      {p.blocks.length > 1 && <Text variant="body-sm" muted>{C.blocks}</Text>}
      <dl className="v-prov__facts">
        <dt>{C.field.file}</dt><dd><code className="v-prov__path">{p.settings}</code>{!p.exists && <Text as="span" variant="body-sm" muted> {C.newFile}</Text>}</dd>
        {!guardOnly && <><dt>{C.field.policy}</dt><dd><code className="v-prov__path">{p.policy}</code></dd></>}
        {p.hooks && <><dt>{C.field.hooks}</dt><dd><code className="v-prov__path">{p.hooks}</code></dd></>}
        <dt>{C.field.change}</dt><dd>{C.changes(p.changes.length)}</dd>
      </dl>
      <pre className="v-sbx__diff" tabIndex={0} aria-label={C.diffLabel}>
        {lines.map((l, i) => (
          <span key={i} className={l.sign === "+" ? "v-sbx__add" : "v-sbx__del"}><span aria-hidden="true">{l.sign === "+" ? "+ " : "− "}</span>{l.text}{"\n"}</span>
        ))}
      </pre>
      <Text variant="body-sm" muted>{C.merge}</Text>
      <SandboxWarnings warnings={p.warnings} />
      {s.at === "plan" && s.busy && <Text variant="body-sm">{C.busy}</Text>}
      {s.at === "plan" && (
        <div className="v-setup__actions">
          <Button size="sm" onClick={() => void apply(p)} disabled={s.busy} data-autofocus>{C.apply}</Button>
          {/* Busy is read once with the plan: once the run or terminal has closed, read it again here. */}
          {s.busy && <Button size="sm" variant="ghost" onClick={plan}>{C.checkAgain}</Button>}
          <Text as="span" variant="body-sm" muted>{C.consentHint}</Text>
        </div>
      )}
      {s.at === "applying" && <p className="v-setup__status" aria-live="polite"><Text as="span" variant="body-sm" muted>{C.applying}</Text></p>}
      {s.at === "done" && <Result r={s.result} guardOnly={guardOnly} />}
      {reviewAgain}
    </section>
  );
}

export function SandboxWarnings({ warnings }: { warnings: SandboxWarning[] }) {
  if (warnings.length === 0) return null;
  return (
    <ul className="v-sbx__warnings" role="list">
      {warnings.map((w, i) => (
        <li key={i}>
          <Text as="span" variant="body-sm">{C.warning[w.code] ?? C.warningOther}</Text>{" "}
          <code className="v-prov__path">{w.path}</code>
          {isHookNote(w) && typeof w.value === "string" && <code className="v-prov__path v-sbx__command">{w.value}</code>}
          {w.path === "sandbox.filesystem.allowWrite" && Array.isArray(w.value) && (
            <code className="v-prov__path v-sbx__command">{w.value.filter((path): path is string => typeof path === "string").join("\n")}</code>
          )}
        </li>
      ))}
    </ul>
  );
}

/** How an apply a crash cut short was finished, before this plan was read. Welcome and Settings show it from
 *  `useSandboxPlan`'s `recovered`. */
export function Recovered({ r }: { r: SandboxResult }) {
  if (r.reason === "journal_unreadable") return (
    <div role="status">
      <Text variant="body-sm">{C.journalUnreadable}</Text>
      <Text variant="body-sm" muted>{C.moveUnreadableJournal}</Text>
    </div>
  );
  if (r.reason === "doctor_interrupted") return (
    <div role="status">
      <Text variant="body-sm">{C.doctorInterrupted}</Text>
      {r.backup && <>
        <Text variant="body-sm" muted>{C.backup(r.backup)}</Text>
        <Text variant="body-sm">{C.restoreInterrupted}</Text>
      </>}
      {!r.backup && r.createdSettings && <Text variant="body-sm" muted>{C.moveCreatedSettings}</Text>}
    </div>
  );
  return (
    <div role="status">
      <Text variant="body-sm" muted>{C.recovered}</Text>
      <Text variant="body-sm">{resultText(r, r.guardOnly === true)}</Text>
      {r.backup && r.outcome !== "applied" && <Text variant="body-sm" muted>{C.backup(r.backup)}</Text>}
    </div>
  );
}

function resultText(r: SandboxResult, guardOnly: boolean): string {
  if (r.reason === "doctor_interrupted") return C.doctorInterrupted;
  if (r.reason === "settings_changed") return C.settingsChanged;
  if (r.reason === "settings_too_large") return C.manual.settings_too_large;
  if (guardOnly && r.outcome === "applied") return C.guardApplied;
  return C.outcome[r.outcome] ?? C.outcome.broken;
}

function Result({ r, guardOnly }: { r: SandboxResult; guardOnly: boolean }) {
  return (
    <>
      <p className="v-setup__status" role="status"><Text as="span" variant="body-sm">{resultText(r, guardOnly)}</Text></p>
      {r.doctor && r.doctor.lines.length > 0 && (
        <pre className="v-setup__output" aria-label={C.doctorLines}>{r.doctor.lines.join("\n")}</pre>
      )}
      {r.backup && <Text variant="body-sm" muted>{C.backup(r.backup)}</Text>}
      {r.outcome === "applied" && <Text variant="body-sm" muted>{guardOnly ? C.guardRestart : C.restart}</Text>}
    </>
  );
}

/** Settings > Providers: the sandbox's state and the sheet. */
export function SandboxPanel() {
  const sb = useSandboxPlan();
  // Only a full sandbox operation can leave its verification outstanding in this panel.
  const lastApply = useFacts(false).sandboxLastApply;
  const kept = sb.answer?.lastApply;
  const last = lastApply
    ? (lastApply.guardOnly ? null : lastApply.result.outcome)
    : (kept?.guardOnly ? null : kept?.outcome ?? null);
  const recoveryInterrupted = sandboxRecoveryNeedsRetry(sb.recovered);
  const recoveryPending = sb.pending || recoveryInterrupted;
  const state = recoveryInterrupted ? "failed" : recoveryPending ? "unknown" : sandboxState(sb.answer, last);
  // Once an apply ran, the sheet stays so its result (the check's lines, the backup, the restart note) is still there
  // after the refreshed state reads On.
  const [applied, setApplied] = useState(false);
  const chip = state === "on" ? "installed" : state === "off" || state === "weakened" || state === "failed" ? "broken" : "manual";
  return (
    <section aria-labelledby="v-settings-sandbox" className="v-panel v-settings__checks">
      <div className="v-panel__bar">
        <h2 id="v-settings-sandbox" className="v-panel__title">{C.title}</h2>
        <span className="v-panel__end"><span className="v-setup__state" data-state={chip}>{C.state[state]}</span></span>
      </div>
      <div className="v-panel__body v-prov__list">
        <Text variant="body-sm" muted>{C.lede}</Text>
        {/* No second retry box on the page: "Review the change" below reads the plan again. */}
        {sb.error && <Text variant="body-sm" muted>{`${C.failed} ${sb.error}`}</Text>}
        {sb.recovered && (!recoveryPending || recoveryInterrupted) && <Recovered r={sb.recovered} />}
        {recoveryPending && !recoveryInterrupted && <Text variant="body-sm">{S.welcome.safety.recoveryPendingWhy}</Text>}
        {state === "on" && !applied && sb.answer?.kind === "plan" && <SandboxWarnings warnings={sb.answer.plan.warnings} />}
        {recoveryPending && <Button size="sm" onClick={() => void sb.reload()}>{C.checkAgain}</Button>}
        {(applied || (!recoveryPending && state !== "on")) && <SandboxSheet readOnly={recoveryPending} verify={last !== null} done={(r) => { setApplied(true); noteSandboxApply(r, false); void sb.afterApply(r); }} />}
      </div>
    </section>
  );
}
