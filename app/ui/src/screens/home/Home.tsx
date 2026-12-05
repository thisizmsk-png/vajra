import { useCallback, useEffect, useRef, useState } from "react";
import { Badge, Button, Input, Kbd, SegmentedControl, StatusDot, Text, ariaShortcut } from "../../../components/ui/base";
import { ActionBar } from "../../../components/ui/desktop";
import type { StatusKey } from "../../../strings";
import { S } from "../../../strings";
import { api, isIpcError, newActionId, onChanged } from "../../ipc";
import { UNSORTED_ID, normRoot } from "../../projects/adapter";
import { useProjects } from "../../projects/store";
import { validId } from "../../projectContract";
import { LoadingRows, Problem, problemDetail, CheckedAt } from "../states";
import type { Campaign, Preflight, ResumeTarget } from "../../ipc";
import { preferenceScope, usePreferences } from "../../preferences";
import { useCommands } from "../../palette";
import { useRoute } from "../../router";
import { useCurrentProject } from "../../projects/current";
import { FolderField } from "../FolderField";
import { refusalFor } from "./refusal";
import { useNotGit } from "../useNotGit";
import { PreflightList } from "../PreflightList";
import { ProviderControls, limitText, useProviders } from "../ProviderControls";
import { isShortAsk, toInput, validate } from "./validate";
import { readDraft, writeDraft } from "../../drafts";
import type { Draft } from "./validate";
import type { RunHandle } from "../../ipc";
import { codexLaunch, rememberCodexLaunch } from "./codexLaunch";

/** `down` is a call the core never answered, as opposed to one it answered with an error. */
type Load<T> = { state: "loading" } | { state: "ok"; data: T } | { state: "error"; text: string; down: boolean };

function useLoad<T>(fetch: () => Promise<T>, refreshOnChange = false): [Load<T>, () => void, Date | null] {
  const [v, setV] = useState<Load<T>>({ state: "loading" });
  const [at, setAt] = useState<Date | null>(null);
  const run = useCallback(() => {
    setAt(null);
    fetch().then((data) => setV({ state: "ok", data }), (e) => setV({ state: "error", text: problemDetail(e), down: !isIpcError(e) }))
      .finally(() => setAt(new Date()));
  }, [fetch]);
  useEffect(run, [run]);
  useEffect(() => (refreshOnChange ? onChanged(run) : undefined), [refreshOnChange, run]);
  return [v, run, at];
}

const fetchPreflight = () => api.preflight();
const START_KEYS = ["⌘", "↵"];

/** A campaign's status as a status shape; anything unrecognised is shown as unknown, never as done. */
const CAMPAIGN_STATUS: Record<string, StatusKey> = { active: "in_progress", running: "in_progress", done: "done", delivered: "done", stopped: "blocked", failed: "failed" };
const campaignStatus = (c: Campaign): StatusKey => CAMPAIGN_STATUS[c.status ?? ""] ?? "unknown";
const basename = (p: string) => p.trim().replace(/\/+$/, "").split("/").pop() ?? "";
const fetchCampaigns = () => api.listCampaigns().then((r) => r.campaigns);
/** The live-runs read goes first: it is what makes the core notice a workflow that ended in error. A failed read shows nothing. */
const fetchFailedRuns = () => api.activeRuns().catch(() => null).then(() => api.runFailures()).then((r) => r.runs);
const fetchTargets = () => api.resumeTargets().then((r) => r.targets);
type LiveRun = { run_id: string; campaign: string; project: string | null };
const fetchLive = (): Promise<LiveRun[]> => api.activeRuns().then((a) =>
  (a.runs as { run_id?: unknown; campaign?: unknown; project?: unknown }[]).filter((r) => typeof r.run_id === "string" && r.run_id)
    .map((r) => ({ run_id: String(r.run_id), campaign: String(r.campaign ?? ""), project: typeof r.project === "string" ? r.project : null })));

export function Home() {
  const [route, go] = useRoute();
  const prefs = usePreferences();
  // Inside a project the folder is the project's, and the list is the project's own campaigns (FG-03).
  const { project } = useCurrentProject();
  const { projects, reload: reloadProjects, state: projectsState, down: projectsDown, error: projectsError } = useProjects();
  // The core decides which project owns a folder (a symlink or a linked worktree is its project too); a core that
  // cannot answer falls back to a literal match on a registered root, else the Unsorted bucket.
  const storeProject = async (cwd: string): Promise<string> => {
    try {
      const r = await api.projectForFolder(cwd);
      if (r && (r.project_id === UNSORTED_ID || validId("p", r.project_id))) return r.project_id;
    } catch { /* an older core, or a folder it refuses: use what the list knows */ }
    return projects.find((p) => p.registered && p.root !== null && normRoot(p.root) === normRoot(cwd))?.id ?? UNSORTED_ID;
  };
  const [pre, recheck, checkedAt] = useLoad<Preflight>(fetchPreflight);
  const [allCamps, reloadCamps] = useLoad<Campaign[]>(fetchCampaigns, true);
  const [targets, reloadTargets] = useLoad<Record<string, ResumeTarget>>(fetchTargets, true);
  // A run whose workflow ended in error has no campaign record; the core ended its session and kept the reason. The
  // live-runs read goes first, because that is what makes the core look for the error. A failed read shows nothing.
  const [failedRuns] = useLoad(fetchFailedRuns, true);
  // Runs that are live in this app, from the app's own session table: a run in its first phase has no campaign record
  // yet, so the Runs list below can be empty while one holds the project. Each can be stopped from here.
  const [live, reloadLive] = useLoad<LiveRun[]>(fetchLive, true);
  const [stopping, setStopping] = useState<string | null>(null);
  const [stopErr, setStopErr] = useState("");
  const stopRun = async (id: string) => {
    setStopping(id); setStopErr("");
    try { await api.stopRun(id); reloadLive(); reloadCamps(); recheck(); setFail(""); setAddPath(""); }
    catch (e) { setStopErr(`${S.home.stopFailed} ${problemDetail(e)}`.trim()); }
    finally { setStopping(null); }
  };
  // Inside a project the folders decide which campaigns are its own. Until they are read the list is loading, and if
  // they cannot be read it says so: filtering without them would empty every project and put everything in Unsorted.
  const inProject = (t: Record<string, ResumeTarget>) => (c: Campaign) => {
    const root = t[c.slug]?.cwd?.trim().replace(/\/+$/, "");
    return project?.bucket ? !root : root === project?.root;
  };
  const camps: Load<Campaign[]> = allCamps.state !== "ok" ? allCamps
    : !project ? allCamps
    : targets.state === "ok" ? { state: "ok", data: allCamps.data.filter(inProject(targets.data)) }
    : targets;
  const retryCamps = allCamps.state === "error" ? reloadCamps : reloadTargets;
  const campsFailed = allCamps.state === "error" ? S.home.campaignsFailed : S.home.targetsFailed;
  // The ask is kept while you look at another screen (by project): Board and back does not empty it.
  const askKey = `start:${project?.id ?? ""}`;
  const retry = codexLaunch(route.params.retry);
  const [d, setD] = useState<Draft>(() => retry?.draft ?? ({ repo: route.params.repo || project?.root || "", ask: readDraft(askKey), base: "HEAD", rounds: "3", maxInFlight: "4" }));
  // A folder picked by the title bar's Add project arrives as a route param, also when this screen is already open.
  const pickedRepo = route.params.repo;
  // `pick` is a fresh value for every pick, so choosing the same folder again, after the field was edited, still applies.
  const pickId = route.params.pick;
  // What the core said about the picked folder at Add project, shown beside the path until the path changes (V09).
  const [refusal, setRefusal] = useState(() => refusalFor(pickId));
  useEffect(() => { if (pickedRepo) { setAddPath(""); setRefusal(refusalFor(pickId)); setD((x) => (x.repo === pickedRepo ? x : { ...x, repo: pickedRepo })); } }, [pickedRepo, pickId]);
  // The preference scope whose defaults the form holds, or which the user has edited (PR 100 review): switching projects
  // applies the next project's defaults once its own view arrives, and an edit keeps them only within its scope.
  const scope = preferenceScope(project);
  const defaultsFor = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    const view = prefs.view;
    if (!view || view.project_id !== scope || defaultsFor.current === scope) return;
    defaultsFor.current = scope;
    if (retry) return;
    setD(x => ({ ...x, rounds: String(view.effective.rounds), maxInFlight: String(view.effective.workers) }));
  }, [prefs.view, scope, retry]);
  const [shown, setShown] = useState(false); // show field errors only after the first try
  const [busy, setBusy] = useState<string | null>(null);
  const [fail, setFail] = useState("");
  const [addPath, setAddPath] = useState(""); // set when Start was refused because the folder is not a project yet
  const set = (k: keyof Draft) => (v: string) => {
    if (k === "rounds" || k === "maxInFlight") defaultsFor.current = scope;
    // The "Add this folder" offer names the folder Start refused: a different folder in the field is a new question.
    if (k === "repo" && v.trim() !== addPath) setAddPath("");
    if (k === "ask") writeDraft(askKey, v);
    if (k === "repo" && v !== pickedRepo) setRefusal("");
    setD((x) => ({ ...x, [k]: v }));
  };
  const errs = validate(d);
  const unsupported = !!prefs.view && prefs.view.effective.model !== "";
  // FG-09: the effective `agent` is the provider Start asks for. The provider check runs each CLI's status command, so it is
  // read only when a provider other than Claude is in play (the chosen one, or one that ran a listed campaign).
  const agent = prefs.view?.effective.agent;
  const otherTarget = targets.state === "ok" && Object.values(targets.data).some((t) => (t.provider ?? "claude") !== "claude");
  const providers = useProviders((!!agent && agent !== "claude") || otherTarget);
  const providerOf = (id: string) => providers.list?.find((p) => p.id === id);
  const chosen = agent && agent !== "claude" ? providerOf(agent) : undefined;
  // Only "not installed" (or an id this build cannot run) blocks a start; "cannot tell" never does. A check that has not
  // answered blocks nothing either: the core refuses a provider it cannot start, and never swaps it for another.
  const blocked = !agent || agent === "claude" || !providers.list ? ""
    : !chosen ? S.providers.startUnknown(agent)
    : !chosen.installed ? S.providers.startBlocked(chosen.name) : "";
  // A folder that is not a git repository has no HEAD to run from: it is named under the field and Start stays off.
  const notGit = useNotGit(d.repo);
  // Inside a project, only that project's live runs are listed; a run with no recorded project is not shown there.
  const shownLive = live.state === "ok" ? live.data.filter((r) => !project || r.project === project.id) : [];
  const ready = pre.state === "ok" && pre.data.start_enabled && (!prefs.connected || !!prefs.view) && !unsupported && !blocked && !notGit;

  // A ref, not the busy state: a second Cmd+Return in the same tick still sees busy as null.
  const inFlight = useRef(false);
  const launch = async (key: string, begin: () => Promise<RunHandle>) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(key);
    setFail("");
    try {
      const r = await begin();
      if (key === "start" && agent === "codex" && r.cwd) {
        rememberCodexLaunch(r.run_id, { campaign: r.campaign, stream: r.stream, cwd: r.cwd, deadline: r.no_sessions_deadline_ms ?? null, draft: d,
          project: project?.id ?? route.project, newProject: route.params.new === "1" });
      }
      writeDraft(askKey, "");
      go("run", { slug: r.campaign, id: r.run_id, stream: r.stream });
    } catch (e) {
      // A start held by an app-wide cap (ADR-15 D5a: never by another run in this project) shows the core's own words;
      // the live runs are read again so the list beside it is current.
      setFail(problemDetail(e));
      if (isIpcError(e) && e.error === "run_held") reloadLive();
      // The core's own answer for a folder that is not a project: one click adds it, instead of a dead end.
      setAddPath(isIpcError(e) && e.error === "not_a_project" ? (typeof e.path === "string" && e.path ? e.path : d.repo.trim()) : "");
      setBusy(null);
      inFlight.current = false;
    }
  };
  const addFolder = async () => {
    const path = addPath;
    setBusy("add");
    try {
      await api.projectAdd(path);
      reloadProjects();
      setAddPath("");
      setFail(S.home.addedFolder);
    } catch (e) {
      setFail(problemDetail(e));
    } finally {
      setBusy(null);
    }
  };

  // Start goes through an action receipt (FG-11): one fresh action id per click, so a retried call never starts twice.
  // The envelope names the store's project for the folder the run starts in (a registered project's root), else the
  // core's Unsorted bucket: the core keys receipts and generations by it, so it is never an id the UI made up. It asks
  // for no generation check, so what the person sees is unchanged: the run opens, or the refusal shows.
  const startViaReceipt = async () => {
    const cwd = d.repo.trim();
    // The field's own check may still be pending (a quick paste then Cmd+Return), so ask again before anything starts.
    // A check that fails does not block; the core still refuses what it cannot start.
    const g = await api.folderIsGit(cwd).then((v) => v?.git, () => undefined);
    if (g === false) throw { error: "not_a_git_repo", detail: S.folder.notGit };
    // The effective agent preference goes with it, as a direct start sends it: a provider that cannot start is refused, never swapped.
    const r = await api.actStartRun({ action_id: newActionId(), project_id: await storeProject(cwd), expect_generation: null }, { ...toInput(d), ...(agent ? { provider: agent } : {}) }, cwd);
    if (r.receipt?.state === "done" && r.result) return r.result;
    throw r.error ?? { error: r.receipt?.reason ?? "failed", detail: r.receipt?.detail ?? undefined };
  };
  // No minimum on what you type. An ask too short for the engine to act on ("fix login") is never sent to it: it goes
  // to the Director-General, who drafts the run (title, plan, acceptance criteria) for you to start. A folder that is
  // not a project yet becomes one first, as starting a run in it would make it.
  const short = isShortAsk(d.ask);
  const askDirector = async () => {
    if (inFlight.current) return;
    const cwd = d.repo.trim();
    if (!cwd) { setShown(true); return; }
    inFlight.current = true;
    setBusy("start");
    setFail("");
    try {
      // The same refusal Start makes: a folder that is not a git repository never becomes a project from here.
      const g = await api.folderIsGit(cwd).then((v) => v?.git, () => undefined);
      if (g === false) throw { error: "not_a_git_repo", detail: S.folder.notGit };
      const sameRoot = project?.registered && project.root !== null && normRoot(project.root) === normRoot(cwd);
      let id = sameRoot ? project.id : await storeProject(cwd);
      if (id === UNSORTED_ID) {
        id = (await api.projectAdd(cwd)).project.id;
        reloadProjects();
      }
      await api.askLeadForProject(id, d.ask.trim());
      writeDraft(askKey, "");
      go("orch", {}, id);
    } catch (e) {
      setFail(problemDetail(e));
    } finally {
      setBusy(null);
      inFlight.current = false;
    }
  };
  const start = () => {
    if (short) return void askDirector();
    setShown(true);
    if (Object.keys(errs).length === 0 && ready) void launch("start", startViaReceipt);
  };
  // Resume continues the session that ran the campaign (claude --resume), in the directory it ran in. Only a campaign
  // this app started has a recorded session; any other cannot be resumed from here.
  const targetOf = (c: Campaign) => (targets.state === "ok" ? targets.data[c.slug] : undefined);
  /** Why Resume is off for this campaign: its provider is known not to be installed here, or cannot resume. */
  const resumeOff = (t: ResumeTarget) => {
    const p = t.provider && t.provider !== "claude" ? providerOf(t.provider) : undefined;
    if (!p) return "";
    if (!p.installed) return S.providers.resumeOff(p.name);
    if (p.capabilities.resume) return "";
    const l = p.limits.find((x) => x.control === "resume");
    return l ? limitText(p, l) : S.providers.offFallback(p.name);
  };
  const resume = (c: Campaign) => {
    const t = targetOf(c);
    if (t && !resumeOff(t)) void launch(c.slug, () => api.resumeRun(t.session_id, c.slug, t.cwd, t.provider));
  };
  const err = (k: keyof Draft) => (shown ? errs[k] : undefined);

  useCommands([{ id: "recheck", label: S.home.preflightRetry, run: recheck }]);

  const checksBlock = pre.state === "ok" && !pre.data.start_enabled;
  // A core that does not answer fails every read on this screen for one reason. The checks panel says it once, with
  // the retry; the preferences line would say it again in other words.
  // The project list getting no answer counts too: the shell then leaves the title bar quiet and relies on this note.
  const coreDown = (pre.state === "error" && pre.down) || (projectsState === "error" && projectsDown);
  // The runs list failing for that same reason is not a second problem: its panel stays quiet, and the one retry
  // rereads everything the outage failed (the checks, the runs, their folders and the project list).
  const campsDown = coreDown && camps.state === "error" && camps.down;
  const retryAll = () => { recheck(); reloadCamps(); reloadTargets(); reloadProjects(); };
  // An empty ask is also said beside Start (the ask box can be scrolled out of sight), not only on the box.
  // The one thing in the way, in words, with the button that fixes it. Every check, pass or fail, with its version and
  // location, is behind Details: nobody has to read nine rows to learn that one of them needs a click.
  const blocker = pre.state === "ok" && !pre.data.start_enabled ? pre.data.rows.find((r) => !r.ok && !r.advisory) ?? null : null;
  const blockerText = blocker ? S.home.blocker[blocker.name] ?? S.home.blockerOther(S.home.checkNames[blocker.name] ?? blocker.name) : "";
  const why = notGit ? S.folder.startNeedsRepo : short ? "" : checksBlock ? S.home.startNeedsSetup : pre.state === "error" ? S.home.startNeedsAnswer : shown && errs.ask ? errs.ask : "";
  const repoName = basename(d.repo);

  return (
    <div className="v-screen v-home">
      <div className="v-screen__body">
        <div className="v-home__col">
          <Text as="h1" variant="headline-lg">{S.home.start}</Text>
          <Text variant="body" muted className="v-home__lede">{S.home.lede}</Text>

          {prefs.error && !coreDown && <p role="alert">{prefs.error}</p>}
          {unsupported && <p role="alert">{S.preferences.unsupportedLaunch}</p>}
          {blocked && <p role="alert">{blocked}</p>}
          {chosen && !blocked && (
            <section className="v-prov__run" aria-label={S.providers.runsOn(chosen.name)}>
              <Text variant="label">{S.providers.runsOn(chosen.name)}</Text>
              <ProviderControls provider={chosen} only="off" />
            </section>
          )}
          <form className="v-launch" aria-label={S.home.start} noValidate
            onSubmit={(e) => { e.preventDefault(); start(); }}
            onKeyDown={(e) => { if (e.metaKey && !e.shiftKey && !e.altKey && !e.ctrlKey && e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); if (!e.repeat) start(); } }}>
            <div className="v-launch__ask">
              <Input type="textarea" rows={3} label={S.home.ask} placeholder={S.home.ask} value={d.ask} onChange={set("ask")} error={err("ask")}
                hint={short ? S.home.shortAskHint : undefined} />
            </div>
            <div className="v-launch__row">
              <div className="v-launch__repo"><FolderField label={S.home.repo} hint={S.home.repoHint} value={d.repo} onChange={set("repo")} error={err("repo") ?? (refusal || undefined) ?? (notGit ? S.folder.notGit : undefined)} /></div>
              <div className="v-launch__base"><Input label={S.home.base} hint={S.home.baseHint} value={d.base} onChange={set("base")} error={err("base")} /></div>
              <div className="v-launch__rounds">
                {/* The fieldset's legend names the group for screen readers; this is the same word for the eye. */}
                <span className="v-launch__cap" aria-hidden="true">{S.home.rounds}</span>
                <SegmentedControl label={S.home.rounds} value={d.rounds} onChange={set("rounds")}
                  options={[{ value: "1", label: "1" }, { value: "2", label: "2" }, { value: "3", label: "3" }]} />
              </div>
            </div>
            <div className="v-launch__foot">
              <details className="v-launch__adv">
                <summary>{S.home.advanced}</summary>
                <Input type="number" label={S.home.maxInFlight} value={d.maxInFlight} onChange={set("maxInFlight")} error={err("maxInFlight")} />
              </details>
              {/* A disabled button with no reason is a dead end: the checks that block it are further down the page. */}
              {why && <p id="v-launch-why" className="v-launch__why">{why}</p>}
              {/* A short ask is the Director-General's to draft, which needs none of the Start checks to pass. */}
              <Button variant="primary" onClick={start} disabled={short ? notGit : !ready} busy={busy === "start"} aria-keyshortcuts={ariaShortcut(START_KEYS)}
                aria-describedby={why ? "v-launch-why" : undefined}>
                {short ? S.home.askDirector : busy === "start" ? S.home.starting : S.home.startButton}
                <Kbd keys={START_KEYS} decorative />
              </Button>
            </div>
            {fail && (
              <div role="alert" className="v-launch__fail">
                <Text variant="body-sm">{fail}</Text>
                {addPath && <Button size="sm" onClick={() => void addFolder()} busy={busy === "add"}>{S.home.addFolder}</Button>}
              </div>
            )}
          </form>

          <section className="v-home__checks" aria-label={S.home.preflight}>
            {pre.state === "loading" && <LoadingRows rows={1} label={S.states.loading} />}
            {coreDown
              ? <Problem title={S.home.coreDown} detail={pre.state === "error" ? pre.text : projectsError} retry={retryAll} />
              : pre.state === "error" && <Problem title={S.home.preflightFailed} detail={pre.text} retry={recheck} />}
            {pre.state === "ok" && (
              <>
                <div className="v-home__state">
                  {blocker
                    ? <StatusDot status="blocked" label={blockerText} />
                    : <StatusDot status="pass" label={S.home.ready} />}
                  {/* Setup has the fix for every one of these as a button (sign in, install, turn on). */}
                  {blocker && <Button size="sm" variant="primary" onClick={() => go("launch", { setup: "1" })}>{S.home.fixInSetup}</Button>}
                </div>
                <details className="v-home__details">
                  <summary className="v-home__checksum"><span className="v-home__checksall">{S.home.details}</span></summary>
                  <PreflightList rows={pre.data.rows} />
                  <CheckedAt at={checkedAt} />
                </details>
              </>
            )}
          </section>

          <section className="v-panel v-home__runs" aria-labelledby="v-home-camps">
            <div className="v-panel__bar"><h2 id="v-home-camps" className="v-panel__title">{S.home.campaigns}</h2></div>
            {shownLive.length > 0 && (
              <ul className="v-home__campaigns" aria-label={S.home.liveRuns}>
                {shownLive.map((r) => (
                  <li key={r.run_id}>
                    <StatusDot status="in_progress" className="v-home__dot" />
                    <span className="v-home__goal">{S.home.liveRun(r.run_id)}</span>
                    {/* ADR-15 D5a: a project runs many at once, so each live run names its own campaign, not a hold. */}
                    <span className="v-home__slug">{r.campaign}</span>
                    <span className="v-home__side">
                      {/* Several Stops in one list: each name starts with the visible word and adds its run (WCAG 2.5.3). */}
                      <Button size="sm" onClick={() => void stopRun(r.run_id)} busy={stopping === r.run_id} aria-label={S.home.stopNamed(r.run_id)}>{stopping === r.run_id ? S.home.stopping : S.home.stop}</Button>
                    </span>
                  </li>
                ))}
              </ul>
            )}
            {stopErr && <div role="alert" className="v-panel__body"><Text variant="body-sm">{stopErr}</Text></div>}
            {failedRuns.state === "ok" && failedRuns.data.filter((r) => !project || r.project === project.id).length > 0 && (
              <ul className="v-home__campaigns" aria-label={S.home.failedRuns}>
                {failedRuns.data.filter((r) => !project || r.project === project.id).map((r) => (
                  <li key={r.run_id}>
                    <StatusDot status="failed" className="v-home__dot" />
                    <span className="v-home__goal">{S.home.failedRun(r.run_id)}</span>
                    <span className="v-home__slug">{r.message}</span>
                  </li>
                ))}
              </ul>
            )}
            {camps.state !== "ok" || camps.data.length === 0 ? (
              <div className="v-panel__body">
                {camps.state === "loading" && <LoadingRows label={S.states.loading} />}
                {camps.state === "error" && !campsDown && <Problem title={campsFailed} detail={camps.text} retry={retryCamps} />}
                {campsDown && <Text variant="body-sm" muted>{S.home.campaignsWait}</Text>}
                {/* Not while a live run is listed above: that run is a run, it just has no campaign record yet. */}
                {camps.state === "ok" && live.state !== "loading" && shownLive.length === 0 && !(failedRuns.state === "ok" && failedRuns.data.some((r) => !project || r.project === project.id)) && <Text variant="body-sm" muted>{S.home.campaignsEmpty}</Text>}
              </div>
            ) : null}
            {camps.state === "ok" && camps.data.length > 0 && (
              <ul className="v-home__campaigns" aria-label={S.home.campaigns}>
                {camps.data.map((c) => (
                  <li key={c.slug}>
                    <StatusDot status={c.error ? "failed" : campaignStatus(c)} className="v-home__dot" />
                    <span className="v-home__goal">{c.goal || c.slug}</span>
                    <span className="v-home__slug">{c.slug}</span>
                    <span className="v-home__side">
                      {c.error ? <Badge status="danger">{c.error}</Badge> : (
                        <>
                          {c.total != null && <Text variant="body-sm" numeric>{S.home.passing(c.passing ?? 0, c.total)}</Text>}
                          {targetOf(c) ? (() => {
                            const off = resumeOff(targetOf(c)!);
                            const rid = `v-home-resume-${c.slug}`;
                            return <>
                              <Button size="sm" onClick={() => resume(c)} busy={busy === c.slug} disabled={!!off} aria-describedby={off ? rid : undefined}>
                                {busy === c.slug ? S.home.resuming : S.home.resume}
                              </Button>
                              {off && <span id={rid} className="v-text v-text--body-sm v-text--muted v-home__off">{off}</span>}
                            </>;
                          })() : (
                            // A quiet tag on the row; the sentence says what it means to a screen reader and on hover.
                            <span className="v-home__elsewhere" title={S.home.resumeElsewhere}><span aria-hidden="true">{S.home.resumeElsewhereShort}</span><span className="v-sr">{S.home.resumeElsewhere}</span></span>
                          )}
                        </>
                      )}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </div>
      </div>
      <ActionBar label={S.home.barLabel}
        context={repoName ? <><b>{repoName}</b><span>{d.repo.trim()}</span></> : <span>{S.home.barNoRepo}</span>}
        actions={[{ id: "recheck", label: S.home.preflightRetry, run: coreDown ? retryAll : recheck }]} />
    </div>
  );
}
