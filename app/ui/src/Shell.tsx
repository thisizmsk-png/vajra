import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import { Icon, Kbd, ariaShortcut } from "../components/ui/base";
import { ErrorBoundary } from "./ErrorBoundary";
import { PaletteHost, usePaletteOpener } from "./palette";
import { api } from "./ipc";
import { problemDetail } from "./screens/states";
import { rememberRefusal } from "./screens/home/refusal";
import { toHash, useRoute } from "./router";
import type { Screen } from "./router";
import { REGISTRY } from "./screens/registry";
import { ProjectsProvider, crewsOf, useProjects } from "./projects/store";
import { useProjectState } from "./projects/state";
import { proposalsFor } from "./screens/orch/dgApi";
import { CurrentProject } from "./projects/current";
import { PingHost } from "./projects/PingHost";
import type { Current } from "./projects/current";
import { ProjectTabs, stateText } from "./shell/ProjectTabs";
import { ProjectColumn } from "./shell/ProjectColumn";
import { FindRepos } from "./shell/FindRepos";
// Mounted only while open, so its code loads on the first open, not at startup (the idle memory gate).
const ImportWorktrees = lazy(() => import("./shell/ImportWorktrees").then((m) => ({ default: m.ImportWorktrees })));

// Only unfinished setup needs the setup view, so it is its own chunk: the idle shell never loads it.
const Welcome = lazy(() => import("./welcome/Welcome").then((m) => ({ default: m.Welcome })));
import { rememberSetupDone, selectSetupProject, setupWasDone, useFacts, useRefreshOnReturn } from "./welcome/facts";
import { setupDone, setupModel, setupNeedsYou } from "./welcome/setup";
import { savedFolder } from "./projects/current";
import { ViewTabs, inboxBadge } from "./shell/ViewTabs";
import type { WorkerTab } from "./shell/ViewTabs";
import { Inspector } from "./shell/Inspector";
import { StatusBar } from "./shell/StatusBar";
import { TerminalDock } from "./terminal/TerminalDock";
import { lastProject, rememberProject, useCompact, useInspector } from "./shell/layout";
import { FilesSide, QuickOpenHost } from "./files/host";
import { resetFiles, setFilesPanel, setQuickOpen, toggleFilesPanel, useFiles } from "./files/open";
import { S } from "../strings";
import { PreferencesProvider, preferenceScope, usePreferences } from "./preferences";
import { DEFAULT_PREFERENCES, matchesShortcut, shortcutKeys } from "./preferenceContract";
import "./shell.css";
import "./shell/frame.css";

/** In the macOS app the title bar is an overlay (tauri.conf.json): the traffic lights sit at the left of the title row. */
const OVERLAY = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window && /Mac/.test(navigator.userAgent);
/** Views that have something to say in the inspector. Review has its own panes; Settings and the legacy views have none. */
const INSPECTED: ReadonlySet<Screen> = new Set(["orch", "launch", "board", "worker"]);
/** Views that make sense in another project; anything tied to one campaign or worker becomes the Director-General. */
const PORTABLE: ReadonlySet<Screen> = new Set(["orch", "launch", "board", "history", "files", "settings"]);
const MAX_WORKER_TABS = 4;

/** Shell B: project tabs in the title bar, the project column, the main area with its view tabs, the inspector, the status bar. */
export function Shell() {
  return (
    <ProjectsProvider>
      <Frame />
    </ProjectsProvider>
  );
}

function Frame() {
  const P = useProjects();
  const [route, go] = useRoute();
  const [compact, setCompact] = useCompact();
  const [inspector, setInspector] = useInspector();
  const main = useRef<HTMLElement>(null);

  // Which project you are in: the one the link pins (`pin=1`: an inbox item is opened in the project the core filed it
  // under), else the one that owns the campaign in the link, the one in the hash, the last one you used, the one with
  // the live run, else the first. A link that only carries the current project (History's rows) follows its campaign. `new` is the launcher for a folder that is not a project yet.
  const known = (id: string | null | undefined): id is string => !!id && P.projects.some((p) => p.id === id);
  const slug = route.params.slug;
  const live = P.crews[0]?.project;
  const remembered = lastProject();
  const pid: string | null = route.params.new ? null
    : route.params.pin === "1" && known(route.project) ? route.project
    : known(slug ? P.byCampaign[slug] : undefined) ? P.byCampaign[slug!]
    : known(route.project) ? route.project
    : known(remembered) ? remembered
    : known(live) ? live
    : P.projects[0]?.id ?? null;
  const project = P.projects.find((p) => p.id === pid) ?? null;
  useEffect(() => { if (pid) rememberProject(pid); }, [pid]);
  // A closed tab only hides the project's tab for this session; All projects still lists it, and going there reopens it.
  const [closedTabs, setClosedTabs] = useState<ReadonlySet<string>>(new Set());
  useEffect(() => { if (pid) setClosedTabs((c) => (c.has(pid) ? new Set([...c].filter((x) => x !== pid)) : c)); }, [pid]);
  const closeProjectTab = (id: string) => {
    const open = P.projects.filter((p) => !closedTabs.has(p.id) && p.id !== id);
    if (open.length === 0) return;
    setClosedTabs((c) => new Set(c).add(id));
    if (id === pid) go(PORTABLE.has(route.screen) ? route.screen : "orch", route.screen === "settings" ? route.params : {}, open[0].id);
  };
  // Open files belong to one project's folder: another project starts with none.
  const filesPid = useRef(pid);
  useEffect(() => { if (filesPid.current !== pid) { filesPid.current = pid; resetFiles(); } }, [pid]);
  const files = useFiles();
  const projectState = useProjectState(project?.registered ? project.id : null);
  const projected = projectState.proposals;

  // Every live run of the open project, newest first, each with its own crew (ADR-15 D5a, P-06).
  const crews = useMemo(() => crewsOf(P.crews, project?.id), [P.crews, project?.id]);
  const current: Current = useMemo(() => {
    const campaigns = project ? P.campaigns.filter((c) => P.byCampaign[c.slug] === project.id)
      .sort((a, b) => ((b.updated ?? b.created ?? "") > (a.updated ?? a.created ?? "") ? 1 : -1)) : [];
    const mine = crews[0] ?? null;
    const dgRun = mine?.runId ?? campaigns.map((c) => P.runIds[c.slug]).find(Boolean) ?? null;
    // A registered project's come from its own projection, picked before any inbox cut (#90 review). Otherwise, or until
    // that answers: by the T1 id for a project the core has registered (#77), and by its full root for any project.
    const proposals = !project ? [] : project.registered && projected ? projected
      : proposalsFor(P.inbox, project.registered ? project.id : null, project.root);
    return { project, campaigns, focus: mine?.campaign ?? campaigns[0]?.slug ?? null, runId: mine?.runId ?? null, dgRun, proposals };
  }, [project, P.campaigns, P.byCampaign, crews, P.runIds, P.inbox, projected]);
  // The crew of a worker link: the run in the link, else the open project's newest live run.
  const crewOfRun = (runId: string) => crews.find((c) => c.runId === runId) ?? P.crews.find((c) => c.runId === runId) ?? null;
  const focusCampaign = current.campaigns.find((c) => c.slug === current.focus) ?? null;

  // Worker tabs: one per worker you opened in this project, newest last, at most four.
  const [workerTabs, setWorkerTabs] = useState<WorkerTab[]>([]);
  useEffect(() => { setWorkerTabs([]); }, [pid]);
  const { worker: wParam = "", id: wRun = "", slug: wSlug = "" } = route.params;
  useEffect(() => {
    if (route.screen !== "worker" || !wParam || !wRun) return;
    const name = P.crews.find((c) => c.runId === wRun)?.workers.find((w) => w.id === wParam)?.name ?? wParam;
    setWorkerTabs((ts) => (ts.some((t) => t.worker === wParam && t.id === wRun) ? ts
      : [...ts, { slug: wSlug, id: wRun, worker: wParam, name }].slice(-MAX_WORKER_TABS)));
  }, [route.screen, wParam, wRun, wSlug, P.crews]);
  const closeTab = (t: WorkerTab) => {
    setWorkerTabs((ts) => ts.filter((x) => x !== t));
    if (route.screen === "worker" && route.params.worker === t.worker && route.params.id === t.id) go("orch", {}, pid);
  };

  // The window title names the view (WCAG 2.4.2).
  useEffect(() => {
    const view = route.screen === "worker" ? workerTabs.find((t) => t.worker === wParam)?.name ?? S.views.worker : S.views[route.screen];
    document.title = S.shell.title(project ? `${view}, ${project.name}` : view);
  }, [route.screen, project, workerTabs, wParam]);

  // Add project opens the launcher for a new folder and puts the cursor in its Repository folder field. On a first run
  // the launcher is already on screen, so without the focus the button did nothing you could see.
  const [adding, setAdding] = useState(false);
  // It opens the system folder picker first. A pick fills the Repository folder field; cancelling leaves everything as it
  // was; a picker that cannot open falls back to the launcher with the cursor in the field.
  const pickCount = useRef(0);
  const addProject = () => {
    api.chooseFolder(S.folder.title).then(
      async (picked) => {
        if (typeof picked !== "string" || !picked) return;
        // Add project must add the project: a folder that only fills the launcher's field is "not a project" when Start
        // asks the core to run in it. A folder the core refuses (nested, home, ...) still fills the field, and Start says why.
        // The path stays in the field either way; a refusal is said beside it at once, not held back until Start (V09).
        const pick = `${Date.now()}-${++pickCount.current}`;
        try { await api.projectAdd(picked); P.reload(); } catch (e) { rememberRefusal(pick, problemDetail(e)); }
        go("orch", { new: "1", repo: picked, pick }, null);
        setAdding(true);
      },
      () => { go("orch", { new: "1" }, null); setAdding(true); },
    );
  };
  // Import existing worktrees (US-1.4): beside Add project in the title bar and in the palette.
  const [importing, setImporting] = useState(false);
  const onLauncher = route.screen === "orch" && !!route.params.new;
  // Leaving the launcher drops a focus request that hasn't landed: coming back later must not take focus then.
  useEffect(() => { if (!onLauncher) setAdding(false); }, [onLauncher]);
  useEffect(() => {
    if (!adding || !onLauncher) return;
    const root = main.current;
    if (!root) return;
    const take = () => {
      const field = root.querySelector<HTMLElement>(".v-launch__repo input");
      if (!field) return false;
      field.focus();
      setAdding(false);
      return true;
    };
    if (take()) return;
    // The launcher is a lazy chunk: on a first open its field mounts after this effect. The request waits for it.
    const watch = new MutationObserver(() => { if (take()) watch.disconnect(); });
    watch.observe(root, { childList: true, subtree: true });
    return () => watch.disconnect();
  }, [adding, onLauncher]);

  const goProject = (id: string) => go(PORTABLE.has(route.screen) ? route.screen : "orch", route.screen === "settings" ? route.params : {}, id);
  const openSettings = (params: Record<string, string> = {}) => go("settings", params, pid);
  // Whether setup is unfinished is read from what is true now (the saved project, and the setup facts kept for the
  // session), never decided once per launch from "the project list was empty". That one-time guess is why the same
  // unfinished setup was the setup screen on first launch and a different form after a restart, and why coming back
  // from another tab began again. Settings and the launcher for a new folder ("Add project") still open on top.
  const noProjects = P.state === "ok" && P.projects.length === 0;
  // Once setup has finished on this Mac it is not read again at launch; the Start screen names anything that breaks.
  const everDone = useMemo(() => setupWasDone(), []);
  const facts = useFacts(P.state === "ok" && (noProjects || !everDone));
  const setupProjectId = savedFolder(project)?.id ?? null;
  const setup = useMemo(() => setupModel(facts, savedFolder(project)), [facts, project]);
  // Only a checked pass or a readable full preview can clear its corresponding Mac-wide blocker.
  const sandboxHold = facts.sandboxDoctorOff || facts.sandboxRepairPending;
  const setupNeedsAction = facts.settled && setupNeedsYou(setup);
  const needsYou = !!project?.registered && !everDone && (sandboxHold || setupNeedsAction);
  // The setup view: the whole screen while there is no project, the launch view while a step needs you, and whenever
  // it is asked for by name (`setup=1`: the Start screen's and the chat's "Continue setup"). Once it is showing it
  // stays until you leave it, so finishing the last step shows "Ready" there instead of swapping the screen under you.
  const inSetup = useRef(false);
  const onLaunch = route.screen === "launch" && !route.params.new;
  const asked = !route.params.new && ((route.screen === "orch" && !project && noProjects) || (onLaunch && (noProjects || route.params.setup === "1" || needsYou)));
  // Idempotent, so safe in render: it only follows what this render already decided.
  if (asked) inSetup.current = true;
  else if (!onLaunch) inSetup.current = false;
  // While the facts are first read for a project whose setup has never finished, the launch view is setup with its
  // steps "Checking", not an empty screen. It does not hold the view: a settled answer decides.
  const reading = onLaunch && !!project?.registered && !everDone && !facts.settled;
  const welcoming = asked || (onLaunch && inSetup.current) || reading;
  useEffect(() => {
    if (!everDone || welcoming) selectSetupProject(setupProjectId);
  }, [everDone, welcoming, setupProjectId]);
  // Finished here once: remembered, so the next launch does not read the setup checks to learn the same thing.
  const doneNow = !!project?.registered && facts.settled && setupDone(setup);
  useEffect(() => { if (doneNow) rememberSetupDone(); }, [doneNow]);
  // In a project, the Director-General's chat stays the top view; while a step needs you it carries one line naming it.
  const setupNext = needsYou ? (setupNeedsAction ? setup.first ?? "other" : "safety") : null;
  const setupClassicOnly = !sandboxHold && setup.other.every((row) => row.name === "vajra doctor") &&
    (setupNext === "other" || (setupNext === "safety" && setup.guardOnlyBlocker && setup.ready === 4));
  const view = useMemo(() => ({ ...current, setup: setupNext !== null, setupNext, setupClassicOnly }), [current, setupNext, setupClassicOnly]);
  // The steps change while you are elsewhere (a sign-in finishing in its tab): keep reading on the same events.
  useRefreshOnReturn(needsYou && !welcoming);
  // A first launch has no remembered project: until the list answers, show neither screen rather than flash the launcher.
  const deciding = P.state === "loading" && !remembered && (route.screen === "orch" || route.screen === "launch") && !route.params.new;
  // Settings has its own section list, so the project column steps aside there; the stored fold choice is untouched.
  // The fold button, ⌘B and the palette entry all need the column to be a choice here, so they share this one condition:
  // on Settings none of them is offered, and none can flip the stored choice behind the screen.
  const columnToggle = !!project && route.screen !== "settings";
  const showColumn = columnToggle && !compact;
  // Home says "the core isn't answering" once, with a retry that rereads the project list too, only when its reads got
  // no answer. A project list the core answered with an error is another failure: Home says nothing about it, so the
  // title bar keeps its line and retry.
  const homeShown = !project && (route.screen === "orch" || route.screen === "launch") && P.state === "error" && P.down;
  const inspectable = !!project && INSPECTED.has(route.screen) && !welcoming;
  // The Files side panel goes next to any project view but Files itself and Settings. While it is open it takes the
  // inspector's place, so the view stays the largest region; ⌘I swaps them back. The stored inspector choice is kept.
  const filesSidable = !!project && route.screen !== "files" && route.screen !== "settings" && !welcoming;
  const filesSide = filesSidable && files.panel;
  const canOpenFile = !!project?.registered && !welcoming;
  const inspectorOn = inspector && !filesSide;
  const showInspector = inspectable && inspectorOn;
  const toggleInspector = () => {
    if (filesSide && !inspectorOn) { setFilesPanel(false); setInspector(true); }
    else setInspector((x) => !x);
  };
  const reviewParams: Record<string, string> = current.focus ? { slug: current.focus } : {};

  // The window shortcuts read this render's projects and state through a ref, and the listener is attached once on
  // mount. Re-attaching it in an effect on every render left a gap after each render where a key (⌘1..9, ⌘B) was
  // handled with the previous render's state, or not at all (the flaky CI run on #86).
  const onKeyRef = useRef<(e: KeyboardEvent) => void>(() => {});
  onKeyRef.current = (e: KeyboardEvent) => {
    if (!e.metaKey || e.altKey || e.ctrlKey || e.defaultPrevented || e.isComposing) return;
    const k = e.key.toLowerCase();
    const n = Number(e.key);
    if (!e.shiftKey && Number.isInteger(n) && n >= 1 && n <= 9) {
      const p = P.projects[n - 1];
      if (p) { e.preventDefault(); goProject(p.id); }
    } else if (!e.shiftKey && k === "b" && columnToggle) { e.preventDefault(); setCompact((c) => !c); }
    else if (!e.shiftKey && k === "i" && inspectable) { e.preventDefault(); toggleInspector(); }
    else if (!e.shiftKey && k === "e" && filesSidable) { e.preventDefault(); toggleFilesPanel(); }
    else if (!e.shiftKey && k === "p" && canOpenFile) { e.preventDefault(); setQuickOpen(true); }
  };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => onKeyRef.current(e);
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // ⌘K: every project with its key, the views, the panels, Settings. The place you are on is not a place to go to.
  const commands = [
    ...P.projects.flatMap((p, i) => (p.id === pid ? [] : [{ id: `p-${p.id}`, label: S.frame.goProject(p.name), hint: stateText(P.summaries.get(p.id)) || undefined, keys: i < 9 ? ["⌘", String(i + 1)] : undefined, group: "go" as const, run: () => goProject(p.id) }])),
    ...(project ? (["orch", "board", "inbox", "history"] as const).filter((v) => v !== route.screen).map((v) => ({ id: `v-${v}`, label: S.frame.show(S.views[v]), group: "go" as const, run: () => go(v, {}, pid) })) : []),
    ...(project && current.focus && route.screen !== "review" ? [{ id: "v-review", label: S.frame.show(S.views.review), group: "go" as const, run: () => go("review", reviewParams, pid) }] : []),
    ...(columnToggle ? [{ id: "column", label: compact ? S.frame.showColumn : S.frame.hideColumn, keys: ["⌘", "B"], run: () => setCompact((c) => !c) }] : []),
    ...(inspectable ? [{ id: "inspector", label: inspectorOn ? S.frame.hideInspector : S.frame.showInspector, keys: ["⌘", "I"], run: toggleInspector }] : []),
    ...(canOpenFile ? [{ id: "open-file", label: S.files.openFile, keys: ["⌘", "P"], run: () => setQuickOpen(true) }] : []),
    ...(filesSidable ? [{ id: "files", label: files.panel ? S.frame.hideFiles : S.frame.showFiles, keys: ["⌘", "E"], run: toggleFilesPanel }] : []),
    ...(project && route.screen !== "files" ? [{ id: "v-files", label: S.frame.show(S.views.files), group: "go" as const, run: () => go("files", {}, pid) }] : []),
    ...(route.screen === "settings" ? [] : [{ id: "settings", label: S.frame.openSettings, keys: ["⌘", ","], run: () => openSettings() }]),
    { id: "add", label: S.frame.addProject, run: addProject },
    { id: "import", label: S.frame.importer.open, run: () => setImporting(true) },
  ];

  const skip = () => {
    const m = main.current;
    if (!m) return;
    const first = m.querySelector<HTMLElement>('input, textarea, select, button, a[href], [tabindex="0"]');
    (first ?? m).focus();
  };
  const Screen = REGISTRY[route.screen];
  // The worker's own run decides its row: two live runs may each have a worker with the same id.
  const workerCrew = route.screen === "worker" ? crewOfRun(wRun) ?? crews[0] ?? null : null;
  const workerRow = workerCrew?.workers.find((w) => w.id === wParam) ?? null;
  const inspectorCrew = workerCrew ?? crews[0] ?? null;

  return (
    <PreferencesProvider projectId={preferenceScope(project)}>
      <PreferenceKeys openSettings={openSettings} />
    <PingHost>
    <PaletteHost commands={commands}>
      <CurrentProject.Provider value={view}>
        <div className={["v-app", OVERLAY && "v-app--overlay", showColumn ? "" : "v-app--nocol"].filter(Boolean).join(" ")}>
          <a className="v-skip" href="#v-main" onClick={(e) => { e.preventDefault(); skip(); }}>{S.shell.skip}</a>
          <header className="v-tb" data-tauri-drag-region>
            {P.projects.length > 0 ? (
              <>
                <ProjectTabs projects={P.projects} summaries={P.summaries} current={pid} view={route.screen} onAdd={addProject} closed={closedTabs} onCloseTab={closeProjectTab} />
                <button type="button" className="v-icon-btn" aria-label={S.frame.importer.open} title={S.frame.importer.open} onClick={() => setImporting(true)}>
                  <Icon name="branch" />
                </button>
              </>
            ) : (
              <>
                {/* With no project, orch and launch both show Home, which says the core is down once, with one retry for
                    every read (projects included). The title bar repeating it made three copies of one failure. */}
                <span className="v-tb__empty">{P.state === "error" ? (homeShown ? "" : S.frame.loadFailed) : P.state === "ok" ? (welcoming ? S.welcome.windowTitle : S.frame.noProjects) : ""}</span>
                {P.state === "error" && !homeShown && <button type="button" className="v-sb-btn" onClick={P.reload}>{S.states.retry}</button>}
                {P.state === "ok" && !welcoming && <FindRepos onAdded={P.reload} />}
                <button type="button" className="v-tb__add" onClick={addProject}><Icon name="plus" size={12} />{S.frame.addProject}</button>
                {P.state === "ok" && <button type="button" className="v-tb__add" onClick={() => setImporting(true)}><Icon name="branch" size={12} />{S.frame.importer.open}</button>}
              </>
            )}
            <Search />
            {/* Mounted only while open: nothing of it lives in the idle window. */}
            {importing && <Suspense fallback={null}><ImportWorktrees open={true} onClose={() => setImporting(false)} onImported={P.reload} onAddByPath={addProject} /></Suspense>}
          </header>
          {showColumn && project && (
            <ProjectColumn project={project} campaigns={current.campaigns} crews={crews} route={route} liveCampaigns={P.liveCampaigns ?? null}
              onOrch={() => go("orch", {}, pid)}
              onWorker={(w, c) => go("worker", { slug: c.campaign, id: c.runId, worker: w.id }, pid)}
              onRunLead={(c) => go("crew", { slug: c.campaign, id: c.runId }, pid)}
              onSession={(s) => go("review", { slug: s }, pid)} />
          )}
          <div className="v-center">
            {project && route.screen !== "settings" && (
              <ViewTabs route={route} project={pid} review={reviewParams} workers={workerTabs} waiting={inboxBadge(P.inbox, P.inboxCount, P.inboxCampaignCount)} onClose={closeTab}
                inspector={inspectable ? inspectorOn : null} onInspector={toggleInspector} />
            )}
            <div className="v-work">
              <main className="v-shell__main" id="v-main" tabIndex={-1} ref={main}>
                <ErrorBoundary resetKey={`${pid}|${toHash(route.screen, route.params)}`}>
                  {deciding ? null : welcoming
                    ? <Suspense fallback={null}><Welcome onAdded={P.reload} /></Suspense>
                    : <Screen key={route.screen === "orch" ? pid ?? "new" : undefined} />}
                </ErrorBoundary>
              </main>
              {filesSide && <FilesSide project={project} />}
              {showInspector && project && <Inspector project={project} focus={focusCampaign} crew={inspectorCrew} worker={workerRow} />}
            </div>
            {/* Where the side panel cannot show (Settings), a picked file is shown in the Files view instead. */}
            <QuickOpenHost project={canOpenFile ? project : null}
              onOpened={!filesSidable && route.screen !== "files" ? () => go("files", {}, pid) : undefined} />
            {/* The terminal dock (FG-05/FG-16/FG-24). It shows nothing until a terminal is opened (⌃`, or "open here"); the
                Unsorted bucket has no folder, so no default place. */}
            <div className="v-dock" data-slot="terminal">
              <TerminalDock defaultPlace={project?.root ? { cwd: project.root, label: project.name } : undefined} />
            </div>
          </div>
          <StatusBar runs={P.runs} usage={projectState.usage} compact={columnToggle ? compact : null} onColumn={() => setCompact((c) => !c)}
            onSettings={() => openSettings()} />
        </div>
      </CurrentProject.Provider>
    </PaletteHost>
    </PingHost>
    </PreferencesProvider>
  );
}

/** The palette for the mouse, in the title bar. */
function Search() {
  const open = usePaletteOpener();
  const prefs = usePreferences();
  const keys = shortcutKeys(prefs.view?.effective.shortcuts.palette ?? DEFAULT_PREFERENCES.shortcuts.palette);
  return (
    <button type="button" className="v-tb__search" onClick={open} aria-keyshortcuts={ariaShortcut(keys)}>
      <Icon name="search" size={12} />
      <span>{S.frame.search}</span>
      <Kbd keys={keys} decorative />
    </button>
  );
}

function PreferenceKeys({ openSettings }: { openSettings: () => void }) {
  const prefs = usePreferences();
  const binding = prefs.view?.effective.shortcuts.settings ?? DEFAULT_PREFERENCES.shortcuts.settings;
  const latest = useRef(openSettings); latest.current = openSettings;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => { if (!e.repeat && matchesShortcut(e, binding)) { e.preventDefault(); latest.current(); } };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [binding]);
  return null;
}
