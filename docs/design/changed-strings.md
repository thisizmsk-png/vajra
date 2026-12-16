# Changed strings (owner approval)

M3 kit (K2). Every visible string the kit owns lives in `app/ui/strings.ts`.

| String | Where | Note |
|---|---|---|
| Dismiss | Toast button | plain verb |
| Cancel | AlertDialog default cancel label | plain verb |
| Pending, Ready, Claimed, In progress, Done, Blocked, Question, Failed, Pass, Fail, Not run, Needs approval | StatusDot labels | from DESIGN.md "Status vocabulary" |

Screens add their own strings in M4.

M4.0 shell.

| String | Where | Note |
|---|---|---|
| Home, Run, Crew, Chat, Inbox, History, Settings | sidebar | one word per screen |
| Main | nav landmark label | screen readers only |
| This screen is not built yet. | placeholder screens | removed as each screen lands |
| This screen hit a problem / The rest of the app is fine. You can try again or go to another screen. / Try again | error boundary | no stack, no error text |

S1 Home.

| String | Where | Note |
|---|---|---|
| Checks / Check again | preflight section | |
| Start a run, Repository folder, What should the crew do?, Base branch or commit, Fix rounds, Workers at once (1 to 16), Advanced, Start run / Starting | start form | plain labels; hints say what the value is |
| Campaigns, Resume / Resuming, "N of M passing", No campaigns yet. Start a run and it appears here. | campaign list | |
| Started outside this app. Continue it from your terminal. | campaign row without a recorded session | no Resume button for it |
| Enter the repository folder., Describe what the crew should do., Enter a branch or commit., Fix rounds must be 1, 2 or 3., Use a number from 1 to 16. | inline field errors | each names the field |
| Could not run the checks. / Could not read the campaigns. | load failures | followed by the core's error text |

S6 History and Settings.

| String | Where | Note |
|---|---|---|
| History, Past campaigns, Campaign / Goal / Status / Passing / Updated, No campaigns yet., Unreadable | campaign table | |
| Search what the crew learned, Search, Searches the knowledge ledger of the repository below., Repository folder, Searching, No results. | knowledge search | |
| Knowledge search is unavailable (exit code N). | search failure | names the exit code |
| Enter something to search for. / Enter the repository folder. | inline errors | |
| Settings, Checks, Check again, Could not run the checks. | settings | the app has no preferences yet |

S2a Crew tree.

| String | Where | Note |
|---|---|---|
| Crew, Details, Status, Kind, Engine id | Crew screen | engine id appears only in the details of a selected node |
| No run is active. / Start a run from Home, or open a past run from History. | empty state | |
| Could not read the crew. | load failure | followed by the core's error text |
| Unknown (no signal) | node status | shown for a node nothing reports on, never Idle or Done (AC-2.1.5) |
| Stopped by you / Message pending / Active now | node overlays | appended to the status after " · " |

S2b Stream (worker output).

| String | Where | Note |
|---|---|---|
| Stream, Worker output, read only | Crew details | the log region label |
| ~~Load earlier output / Loading~~ | button, removed (#45 UI half) | scrolling near the window edge now fetches the rows around the view, so there is no button |
| Jump to latest | button | drops the paged history and re-reads the newest lines |
| Showing earlier output. Jump to latest to follow new lines. | notice | reworded in #45 UI half (was "Showing older output. Newer lines are held back until you jump to latest."); shown while the view is not following the newest lines |
| Some output in this range is no longer available. | notice, new in #45 UI half | shown when the core reports a hole in the window (output that fell off the buffer) |
| No output yet. / Could not read the output. | empty / failure | failure is followed by the core's error text |
| 1 line was skipped / N lines were skipped | marker row | shown where output fell off the core's buffer |

Graphite shell, Home and Crew (PR #39).

| String | Where | Note |
|---|---|---|
| Vajra | sidebar top | the app name |
| ⌘1 to ⌘7 | sidebar links | each link shows its key on hover and on focus; screen readers get `aria-keyshortcuts` |
| Start a run | Home heading | was "Home"; the sidebar still says Home |
| The crew builds in its own worktrees and reports back. This app never pushes. | Home, under the heading | new |
| N of M checks pass / All checks | Home checks line | new; replaces the "Checks" heading, opens when a check fails |
| Check again | Home action bar | moved from the checks section |
| ⌘↵ | Start run button | the key shown beside the label; not part of the button's name |
| No repository chosen | Home action bar | shown until a folder is entered; then the folder's name |
| Actions on Home / Actions for the selection | action bar names | screen readers only |
| Stopped by you / Message pending / Active now | node overlays | the separator changes from " · " to ", " (no middle dots) |

Command palette (PR #39).

| String | Where | Note |
|---|---|---|
| Search or run | sidebar button, with ⌘K | opens the palette; a search icon before it |
| Search commands | palette field | placeholder and the field's name |
| Go to Home … Go to Settings | palette rows | every screen but the current one, with its ⌘ key |
| Go to worker NAME | palette rows on Crew | the worker's status beside it |
| Check again | palette row on Home | the same action as the action bar |
| N commands / 1 command / No command matches "Q". | palette foot | "1 command" was "1 commands" |

History, Settings and the report on Graphite (PR #39).

| String | Where | Note |
|---|---|---|
| N campaigns / 1 campaign | History head | new, beside the title |
| Report / Verify | History row buttons | the visible word; the button's name still reads "Report SLUG" and "Verify SLUG" |
| Report, Close the report | History report pane | new; the pane opens beside the table instead of under it |
| Signature verified. | report pane | now a success badge, same words |
| Actions on History / Actions on Settings | action bar names | screen readers only |
| The app has no preferences yet. These checks decide whether a run can start. | Settings, under the heading | new |
| Check again | Settings action bar and palette | moved from the Checks section head |

Empty, loading and error states (PR #39).

| String | Where | Note |
|---|---|---|
| The app's core did not answer. It may still be starting; try again in a moment, and if it keeps happening, quit and reopen Vajra. | under any "Could not ..." title | new; shown when the core gives no answer at all (before, "unexpected error"). A core error still shows its own code and detail |
| Try again | every load failure | new; reloads that part only |
| Loading | loading rows | screen readers only |
| Go to Home / Open History | Crew with no run | new buttons under "No run is active." |
| Every run you start, here or from the terminal, is listed here with its report. | History with no campaigns | new, under "No campaigns yet.", with Go to Home |
| Open the crew for this run | Run view right after a start | new; the Run view is not built, so it points at the crew |
| The run is under way. Its timeline is not built yet; the crew shows each worker as it goes. | same | new |

Accessibility pass (PR #39).

| String | Where | Note |
|---|---|---|
| Skip to the screen | first Tab stop | new; out of sight until it has focus |
| SCREEN - Vajra | window title | was "Vajra Desktop" on every screen |

Click crawl fixes (PR #39).

| String | Where | Note |
|---|---|---|
| Checked at TIME | under the checks on Home and Settings | new; a re-check that finds nothing new used to look like a dead click |
| Tried again at TIME | in every "could not load" box, after Try again | new; a retry that fails the same way used to look like a dead click |

Polish pass (stacked on PR #39).

| String | Where | Note |
|---|---|---|
| Active / Done / Stopped / Failed / Abandoned | History status badges | were the raw lower-case states |
| N/M (with "N of M" for screen readers) | History, Passing | beside a small progress bar |
| 2 days ago (relative time) | History, Updated | was the stored timestamp; the exact time is the tooltip |
| Terminal | Home campaign rows | short tag; replaces the visible "Started outside this app. Continue it from your terminal.", which stays as the tooltip and for screen readers |
| Workers; N of M done | Crew details for the Lead, a run or a task | new; per-status counts of the workers under the selection |
| (Goal column removed) | History | the goal now leads the Campaign cell, with the slug under it |

Shell B frame (T4, wave 1).

| String | Where | Note |
|---|---|---|
| Director-General | view tab, project column card, palette | new; the UI name for the project's orchestrator (owner, 2026-11-08). Code ids stay `orchestrator`/`orch` |
| Leading run ID / No run active | Director-General card | new; honest until the core's orchestrator contract (C3) lands |
| N of M | Director-General card meter | criteria passing; "N of M criteria passing" for screen readers |
| 1 needs you / N need you | project tab pill | new |
| Stopped / Failed | project tab | the newest campaign's state |
| Unsorted | project tab, last | new; tooltip "Runs started outside the app, or before it recorded their folder. Nothing is moved until you sort them." |
| Add project | title bar + button | tooltip "Start a run in another folder; the folder becomes a project" |
| Search or jump | title bar ⌘K field | was "Search or run" in the sidebar |
| Board / Review | view tabs | Review is the old Run screen; `#/run` still opens it |
| Workers; N of M active | project column | new |
| Workers appear once a run starts | project column, no run | new |
| Sessions; Search NAME sessions | project column | new; the search shows past four sessions |
| Today / Yesterday / Fri 6 Nov / Earlier; "1 done", "1 stopped" | session day groups | new |
| Backlog / Running / Review / Done; Needs you; Only what needs you | Board | new |
| Read-only: cards move when the work and its checks do | Board | new |
| Plan to approve / Question; N of M criteria | Board cards | new |
| No campaign in this project yet; Start a run from the Director-General view; its tasks appear here. | Board, empty | new |
| Campaign, Criteria, Workers, Folder, Worktree, Branch; N more in Review | Inspector | new |
| No runs active / 1 run active / N runs active | status bar | new |
| Phone not connected | status bar | new; opens Settings > Mobile |
| Providers / Models and capacity / Mobile / Notifications / Appearance / Keyboard / Diagnostics, each with a one-line lede | Settings sections | new; only Providers (the real checks) and Keyboard are built, the rest say "Not built yet" |
| Show or hide the project column / inspector; Go to project 1 to 9 | Settings > Keyboard, palette | new |
| VIEW, PROJECT - Vajra | window title | was "SCREEN - Vajra" |
| Project column / Inspector | status-bar and view-tab toggles (accessible name) | one constant name; aria-pressed carries the state. "Show/Hide …" stays in the tooltip and the palette commands (#86 review) |
| (removed) "This screen is not built yet.", "Main" nav label, "Vajra" brand | old sidebar | the static nav sidebar is gone |
| Could not read which folder each run used, so this project's runs cannot be listed. | Home inside a project, campaign list | new; shown with Try again when resume targets fail, instead of an empty project (#86 review) |

"Lead" stays for now (orchestrator, 2026-11-08): the run-scoped "Lead" in the Crew tree, Review and the palette keeps
its name until FG-02 replaces the run Lead with the per-project orchestrator. Those surfaces then become
"Director-General" too, so nothing is renamed twice. Every user-facing label of the per-project orchestrator says
"Director-General"; code and the contract keep `orchestrator`.

Director-General conversation (FG-02, wave 2).

| String | Where | Note |
|---|---|---|
| Director-General; Conversation N; New conversation | conversation header | new; the generation number answers "what does it remember" (ADR-15 §2.5) |
| Waiting for a question / Answering a question / A run of this project is going | header state | the core's reason, sentence case |
| You / Director-General / Tools used / Problem | transcript turn labels | new; tool use folds into "Tools used" |
| Ask the Director-General; Ask about this project, or what to build next; Send; Stop answering | composer | new; ⌘↵ sends |
| No questions yet; Ask what is happening in this project, or what should be built next. It can propose a run; only you can start it. | empty conversation | new |
| The Director-General can talk once this project has a run started from this app. Start a run yourself; then you can ask it about the work. | project with no run | new; honest until the commands are keyed by project |
| The Director-General is still answering. Ask again when it finishes, or stop it. | `lead_busy` | new |
| Start a run?; Needs you; What the crew will be asked; Base; Fix rounds; From conversation N; Start run; Dismiss | run proposal card | new; the ask is shown in full, exactly as it will run |
| The Director-General proposes; nothing runs until you start it. | above proposals | new (ADR-15 D4) |
| Sent. Waiting for Vajra to confirm. / Run started. It shows on the board. / Dismissed. Nothing ran. / This proposal changed after you saw it. Nothing started; read it again. / No answer came back. Check the board before you try again. / Not done: REASON | proposal outcome | new; never says done before the core does (ADR-15 §3.2) |
| Start a run yourself | header link; the launcher's own view (`#/p/<id>/launch`) | the Director-General view was the launcher in T4 |

FG-08 settings (owner review).

All new settings copy lives in `S.preferences` in `app/ui/strings.ts`; section titles and ledes live in
`S.settings.sections`. Provider labels name integration targets only. The unavailable adapter label uses
parentheses, not an em dash. Notification delivery retains its existing true preference default; item text
starts off and OS permission remains separate.

| String | Where | Note |
|---|---|---|
| General / Default editor and shell for supported new opens. Active sessions keep their settings. | Settings section | new section |
| Choose global defaults or override them for this project. | Settings lede | saved preferences replace placeholder copy |
| Graphite, in dark or light. Follow the system or choose an appearance. | Appearance lede | system or explicit choice |
| Default agent and task capacity. Project overrides apply to new work; native capabilities and system limits still apply. | Models and capacity lede | new-launch scope |
| Preference scope / Global defaults / Saved preferences / Overrides for NAME. Changes apply only after Save. | scope and landmark | project name is dynamic |
| Global default / Project override / Unsaved change / Use global FIELD | fields | shows value source and inherit action |
| Save or discard changes before switching scope. | scope | scope selector disabled while dirty |
| Reading preferences… / Reload preferences / Save preferences / Discard changes / Reset this scope / Saved. | lifecycle/actions | reset touches selected scope only |
| Theme / Follow system / Dark / Light | Appearance | saved choices |
| Default editor / System default / Editor CLI / Terminal shell / Login shell / /bin/sh / /bin/bash / /bin/zsh | General | bounded choices; adapter consumption follows |
| Launch preferences are saved for supported new opens. Running sessions keep their launch settings. | General hint | no action on save |
| Default agent / Claude Code / Codex CLI (availability check required) | provisional provider selector | integration targets; replaced by provider track |
| Model: MODEL. Additional agent and model selection requires a supported adapter. / Native CLI default | Models | honest unavailable controls |
| Concurrent workers / Fix rounds / Read-only guard caps: N runs at once across the app by default (one project can use all of them), M workers per run. Preferences cannot raise these limits. | Models and capacity | counts from read-only caps; was "N active run" (ADR-15 D5a) |
| Defaults apply to new tasks. System limits and native permissions still apply. | capacity hint | active runs retain settings |
| OS notifications / Include item text | Notifications | independent delivery/text preferences |
| Item text is off by default. Delivery also requires OS permission. Without text opt-in, notifications contain only project name and item kind. Native permission and redaction still apply. | Notifications hint | no implied OS grant |
| Search shortcut / Settings shortcut | Keyboard | bounded remapping; remaining shortcuts unchanged |
| Action STATE · ID · REASON / Retry same action | receipts | reason suffix only when present; retry retains ID |
| The core returned unsupported preferences. Update the desktop and reload. / Preferences could not be read. The saved file was preserved. | read errors | no automatic destructive reset |
| The action outcome is not confirmed. Retry the same action or reload to review. / Save outcome is unconfirmed. Retry the same action or reload to review. | uncertain action | no fresh action ID |
| Preferences changed in another window. Reload and review before saving again. | conflict | no silent retry |
| Action STATE. Reload and review the saved values before another action. / Unsupported preferences response. Reload before another action. | receipt/recovery errors | no new write before review |
| The saved agent or model needs a supported adapter. Choose the native CLI default in Settings before starting. | launcher | prevents unsupported adapter fallback |

Terminal dock (standalone component, `app/ui/src/terminal/`).

| String | Where | Note |
|---|---|---|
| Terminal, Terminals, New terminal, Hide terminal, Terminal here | dock bar and the "Terminal here" action | new |
| The shell ended. / The shell ended with code N. / The shell was stopped. | banner over an ended terminal | new |
| Start a new shell | button on an ended terminal | new |
| No terminals are open. A terminal runs your own shell in this project folder, as you. It is not sandboxed and agents cannot see it. | empty state | new; states plainly that it is outside the guard |
| This folder is not a project or one of its worktrees, so a terminal cannot start there. (and the other open errors) | error state | new; one line per core error code |
| The shell is not reading input right now. What you typed was dropped. | transient note | new |

FG-09 providers in the UI (Settings > Providers, Start, Resume, Run, Crew).

| String | Where | Note |
|---|---|---|
| Default agent / Claude Code / Codex CLI (availability check required) | Models and capacity | removed; the one provider choice is now "Agent for new runs" under Providers |
| Agent for new runs | Settings > Providers | new; replaces "Default agent", scoped global or per project |
| New runs in this scope use this agent. A run keeps the agent it started on, and Resume continues on it. | under the choice | new |
| NAME (not installed) / NAME (not tested with this version) | agent choices | new; not installed cannot be chosen, untested stays selectable |
| Agents on this Mac / Checking the agent CLIs / Could not check the agent CLIs. | provider panel | new |
| This build cannot read the agent check from the core. Update the desktop app. / The agent check answered something this build cannot read. | provider panel errors | new (another schema major, or a malformed answer) |
| Version, Path, Login, Not read, Not on your PATH, Tested, Not tested with this version, Version not compared, Tested with RANGE | provider facts | new |
| Signed in / Signed out / Could not tell / Not installed | login state | new; the CLI's own check |
| Sign in with NAME itself. Vajra never handles the login. | signed out | new |
| KEY is set where Vajra was opened. Vajra does not pass it to NAME; runs use your NAME login. | billing note | new; a variable name only, never a value |
| Available: LIST. / Stop waits for the next tool call. / Stop ends the process. | what a provider can do | new |
| Attach terminal, Transcript, Inspect, Message, Redirect, Stop, Resume, Vajra workflow, Start | disabled controls, with the provider's own reason beside each | new |
| NAME does not support this. | an off control with no reason from the core | new |
| Runs on NAME | Start, Run, Crew | new; shown only for a provider other than Claude |
| NAME is not installed, so this run cannot start. Install it, or choose another agent in Settings, Providers. | Start | new; Start is off, nothing else is tried |
| The saved agent "ID" is not one this build can run. Choose another in Settings, Providers. | Start | new |
| NAME is not installed, so this run cannot be resumed here. | Resume, beside the disabled button | new |
| Model: MODEL. Choosing a model needs a supported adapter. The agent is chosen under Providers. | Models and capacity | changed from "Additional agent and model selection requires a supported adapter." |
| The saved model needs a supported adapter. Choose the native CLI default in Settings before starting. | launcher | changed: an agent other than Claude no longer blocks Start |
| NAME cannot take a message while it runs. / NAME cannot be redirected while it runs. / NAME has no inspect step Vajra can read. / NAME does not write a transcript Vajra can read. / NAME does not run the Vajra workflow, so there is no crew to show. / Stop ends the NAME process. There is no hand-off at the next tool call. / NAME is not installed. / This build cannot run NAME. | limit codes (providers.md stable codes) | new; the core's own sentence shows only for a code not in this list |
| Uses your Claude Code login / Uses your Codex login | login route codes | new |
| The login check did not finish in time, so Vajra cannot tell. / The login check answered something Vajra could not read, so it cannot tell. | login detail codes | new |

Settings keyboard (PR 100 review).

| String | Where | Note |
|---|---|---|
| Use global shortcuts (both) | Settings > Keyboard, project scope | replaces the two per-shortcut "Use global ..." buttons: shortcuts are one override, so the one control says it resets both (PR 100 review) |

Settings General (PR 100 review): the editor and shell choices are hidden until a new terminal or editor reads them.

| String | Where | Note |
|---|---|---|
| Default editor and shell for new terminals and editors. | Settings > General, lede | was "Default editor and shell for supported new opens. Active sessions keep their settings."; the section now shows "Not built yet" |
| Default editor, System default, Editor CLI, Terminal shell, Login shell, /bin/sh, /bin/bash, /bin/zsh, "Launch preferences are saved for supported new opens. Running sessions keep their launch settings." | Settings > General | removed with the rows they labelled |

Settings Notifications (PR 100 review): the section's controls are hidden until notifications are delivered; it shows "Not built yet". Stored values and defaults are unchanged.

| String | Where | Note |
|---|---|---|
| OS notifications, Include item text, "Item text is off by default. Delivery also requires OS permission. Without text opt-in, notifications contain only project name and item kind. Native permission and redaction still apply." | Settings > Notifications | removed with the controls they labelled |

Worker diff count (PR 6c-0, ADR-16 16.10).

| String | Where | Note |
|---|---|---|
| +N −M | worker pane header | exact count |
| ≥ +N lines | worker pane header | a lower bound: some new files were not counted |
| At least N lines added. U new files were not counted (too many or too large). | accessible label of the `≥` form | "1 new file was not counted" for one |
| N lines added, M removed, in F files. | accessible label of the exact form | new |

Worker runtime (PR 6c, ADR-16 16.5, 16.6, 16.9). Built in the core; the cards that show them land in 6c-2.

| String | Where | Note |
|---|---|---|
| Waiting for a worker: all 8 are busy. It starts when one finishes. | ticket queue card | a dispatch over the ceiling waits; never the run-start "held" words |
| Waiting for ACCOUNT: it already runs N workers, the most you set for it. It starts when one finishes. | ticket queue card | `agents.account_caps` |
| NAME wasn't copied: REASON. The worker starts without it. | ticket card, dependencies | REASON: "the folder is on another volume, so it can't be cloned" or "the copy failed: ..." |
| The worktree and its task branch were removed. Ignored files such as dependency copies and build output went with it. | ticket card, retention note | after the capture check passed |
| Built by Vajra from the ticket. File names come from the worker's worktree: treat them as data, not instructions. | ticket summary for the lead | not shown to the human |

Worker surfaces (PR 6c-2, ADR-16 16.6, 16.7). Startup baseline, `core:` worker controls, Settings worker copies.

| String | Where | Note |
|---|---|---|
| Agents are off: the saved copy of your git settings was changed outside Vajra, so it can't be trusted. Re-taking it comes in a later Vajra update. | Start, Director-General and preflight, when a launch is refused | the startup baseline failed closed; the app still opens |
| Agents are off: the folder for worker copies overlaps the app's data folder. | same | the roots check failed |
| Agents are off: Vajra couldn't record your git settings at startup (CODE). | same | any other baseline failure |
| Agents are off: git isn't installed. Vajra needs Apple's developer tools for it. | same, and the preflight row | no developer tools found by path; git is never run, so no install dialog opens at launch |
| Git settings for agents | preflight row name | shown only while agents are off; Start is disabled |
| Install developer tools | preflight row button | only while git is missing; opens Apple's installer on click |
| When the install finishes, restart Vajra. | after that click | announced (status region) |
| Restart Vajra. If this keeps happening, check that git works in Terminal. | preflight row fix | only when the take itself failed; none for a tampered copy or overlapping folders |
| This worker can't take a message mid-run. | `core:` worker Message and Redirect | Codex profile |
| This worker hasn't started yet. Message it once it's running. | `core:` worker Message and Redirect | Claude profile, while the ticket is queued (it has no session yet); once running, Message and Redirect are on through the control hook (#148/#150) |
| This worker checks the work on its own, so it can't take a message. | `core:` worker Message and Redirect | a running Claude check ticket (verify, review, security review, evidence): a check is never steered |
| Vajra couldn't open this worker's message channel. Stop it and run it again to message it. | `core:` worker Message and Redirect | a running Claude task whose control dir couldn't be opened before it started |
| Stop ends this worker at once; its uncommitted work stays in its worktree. | `core:` worker Stop note | both profiles (group kill); hidden once Stop is off |
| This worker has finished. | `core:` worker Message, Redirect and Stop | any profile, once the ticket ended (done, failed or stopped): all three are off |
| Changes / No changes yet. / and N more file(s) | Crew, `core:` worker pane | its changed files from the core's diff count; at most 200 listed |
| Controls / Message for this worker / Message / Redirect / Stop | Crew, `core:` worker pane | Message and Redirect are off with the core's reason (above) when its harness can't take one |
| Sent. It reaches the worker at its next step. / Not sent: WHY | after Message or Redirect | announced (status region) |
| Stop this worker? | Stop confirm dialog title | the body is the Stop note |
| Stopped. / Not stopped: WHY | after Stop | announced (status region) |
| This worker's controls aren't available. | Crew, `core:` worker pane | the node's controls were missing or malformed: nothing is offered |
| Worker copies | Settings > General panel title | new |
| Each worker edits its own copy of your repo. A copy stays until its work is merged, or until you discard it. | panel lede | |
| N copies, up to SIZE on disk. | panel size line | "1 copy" for one; allocated space |
| N copies, at least SIZE on disk. Too many files to count them all. | panel size line | the walk stopped at its entry cap (1,000,000), so SIZE is a lower bound |
| Copies share unchanged files with your repo where the disk allows, so the real space used is often less. | under the size line | copy-on-write clones count in full |
| No worker copies on disk. | panel, empty | Clean up is off |
| Clean up | panel button | |
| Removes only copies whose work is merged and that hold nothing else. Copies with unmerged work stay. | beside the button | |
| Removed N copies. / Nothing removed: no copy is proven merged with nothing else in it. | after Clean up | announced (status region) |
| Could not measure the copies. / Could not clean up. | panel errors | |

Settings > Providers > Set up (ADR-17 step 1). Nothing installs in this step: a missing or broken CLI shows the vendor's own commands and docs address as text.

| String | Where | Note |
|---|---|---|
| Set up | panel title | |
| Agent CLIs Vajra knows how to find. Install a missing one with its vendor's own steps, then sign in with the CLI itself. Vajra never handles the login. | panel lede | |
| Looking for agent CLIs / Could not look for the agent CLIs. | loading and error | |
| This build cannot read the setup check from the core. Update the desktop app. / The setup check answered something this build cannot read. | contract errors | |
| Installed / Installed. Vajra can't run it as an agent yet. / Broken / Install it yourself | row state | the second is ADR-16 N5 |
| It is on your PATH but did not report a version. Reinstall it with the vendor's steps. | broken row | Repair in step 1 is the vendor's steps |
| Run one of these in a terminal. One-click install comes after a security review of each source. | install-it-yourself row | |
| Homebrew / npm / Vendor script | command labels | |
| Docs / "NAME install steps" | visible and accessible label of the vendor docs address | shown as text, not a link |
| "Sign in to NAME" / Opens the CLI's own sign-in in a terminal tab. | sign-in button and hint | |
| "Sign in: NAME" | terminal tab label | never saved in the tab layout |
| Vajra engine scripts / Installed / Not installed / Run this in a terminal to install them. | engine-scripts row | detection only (ADR-16 N13) |
| Phone not connected / Not built yet (removed) | status bar; Settings > Mobile, Notifications, Diagnostics | the button and the three empty sections are hidden until they work; the section titles and ledes stay in strings.ts for their return |
| "run" for "campaign", "workers" for "crew" (Start a run / What should the workers do? / Runs / Past runs / Workers) | every screen | wording only; code ids, routes and file names keep the old words |
| Claude Code / Engine self-check / Safety hooks / OS sandbox / Git / Python 3 / OpenSSL / Run workflow | check names in the pre-flight list | a check with no plain name shows as the core sent it |
| Ready / Question (were ready / question) | Review, task list status | task statuses the list had no wording for now use the shared status words, so every status has one casing |
| A run cannot start until the failing check below passes. / ...the failing checks below pass. | beside the disabled Start run button | shown only when the checks are what blocks a start; the button points to it for screen readers |
| Engine id (row removed) | Crew, details of a run, task or check | Only a worker's own pane shows the engine id now, as DESIGN.md says. No wording changed. |
| A run cannot start until the checks below finish. | beside the disabled Start run button | shown when the checks could not run at all; the button points to it for screen readers |
| Checked at 2:03:34 AM (was 02:03:34 AM) | "Checked at" and "Tried again at" lines | the hour is no longer padded; seconds stay so two checks in one minute read differently |
| "MODEL via PROVIDER" (was the two joined by a middle dot), for example "Default model via Claude Code", "DeepSeek V3.2 via OpenRouter" | every place a model is named with its provider: project column, Board, Review, Crew, worker header, proposal, the model pickers, Settings > Providers | DESIGN.md bans meta strings joined with middle dots; one helper writes the pair |
| "BILLING, KEY NAME ..." (was joined by a middle dot), for example "Billing: can't tell, OPENAI_API_KEY set in the CLI config" | billing line under a proposed worker | same rule |
| Back to NAME / Back | top of the Settings section list | the visible way out of Settings, which shows no view tabs; opens the project's Director-General view |
| Goal, as the workers will be asked (was What the workers will be asked) / Threads / "N threads: 2 Backend, 1 Docs" | Director-General plan card | the threads line counts the proposal's workers by owner; the table below keeps model, effort and why |
| Ping rule / "At most N pings an hour. Arrivals within M min are one ping. On for ..." / Change / Save rule / Most pings in an hour / Group arrivals within / Don't group / "M min" / Ping me for / Decisions / Questions / Blocked tasks (with one-line hints) / The rule only decides when you are pinged... / Saved. New arrivals follow this rule. / The ping rule could not be read... | top of the Inbox | the rule is global; it cannot start or approve anything |
| Recent pings / No pings since Vajra opened. / Pinged / Not pinged | Inbox, under the rule | session only |
| "A decision needs you in P" / "A worker has a question in P" / "A task is blocked in P" / "N things need you: ..." | ping toast and the recent-pings list | counts and project names only, never an item's text |
| "Pinged because your rule is on for ..." / "Grouped: they arrived within M min of the first." / "Held until now: you allow N pings an hour." / "Not pinged: notifications are off." / "Not pinged: your rule is off for ..." | under every ping and every quiet arrival | why it pinged, or why not |
| Run to start / Review in Director-General | Inbox card for a run the Director-General proposes | it starts only from the Director-General view |

6d2d: why an ended core run can't be resumed (the `why` codes from `core_runs`). Not shown yet: the core run card
that shows them lands in its own PR, which runs the anti-slop gate. Proposed wording, for approval:

| String | Where | Note |
|---|---|---|
| The project folder is gone, so this run can't continue. | run card, `cwd_missing` | |
| The lead's agent CLI isn't installed any more. Install it, then try again. | run card, `provider_not_installed` | |
| This provider can't lead a run yet. | run card, `lead_unverified` | the harness A lead stays off until it is spiked |
| This run's seats can't be read, so it can't continue. | run card, `seats_unreadable` | |
| This run's plan can't be read, so it can't continue. | run card, `plan_unreadable` | |
| The app closed while this run was going. | run card, ended `lead_lost` with reason `app_restarted` | |
| This run's lead couldn't start. | run card, ended `lead_lost` with reason `start_failed` | the start was recorded, then the lead never launched |

One-click install (ADR-17 17b). Only a source that passed its security review gets the sheet; every other row keeps the step-1 wording and has no Install button.

| String | Where | Note |
|---|---|---|
| Not installed. Install it in one click, or run one of these in a terminal. | missing row, verified source | |
| The last install didn't match what was approved. / The last install couldn't be undone. / The last upgrade failed partway. / The last upgrade ran too long and was stopped. + "Repair it, or reinstall it with the vendor's steps." | broken row after a one-click install | the Broken mark's reason (bhishma condition 1) |
| "Plan a one-click install of NAME" / Checking the pinned package and your tools / Could not plan the install. | row button, loading, error | planning installs nothing |
| "One-click install: NAME" | sheet title | |
| Command / From / Version / Tools / Installs into / Registry for its scope / Also installs or upgrades / Needs admin | sheet fields | the exact argv; the tarball shows as "<verified tarball>" |
| owned by you | tool row | a tool in a Homebrew prefix the user owns (condition 4) |
| Your npm config (.npmrc) applies to this install. / The tool folder it uses belongs to you, not to the system. / Homebrew installs its current version, not a pinned one. / Your Homebrew settings (brew.env) apply to this install. | sheet notes | conditions 5 and 6 |
| This folder belongs to the system, so installing needs admin rights. / belongs to another user. / You can't write to this folder. / has too many files to check. + "Run the command yourself in a terminal." | needs-admin line | no Install button then (ADR-17 rule 5) |
| "Install NAME" / "Repair NAME" / Installs exactly this. If anything changes before it runs, you'll be asked again. | consent button and hint | Repair on a broken row |
| Installing / "NAME install output" | while running; accessible label of the live output | the `setup-<id>` stream |
| Installed / The install failed. Nothing changed. / The install didn't match what was approved, so it was removed again. / The install couldn't be confirmed or undone. It stays marked Broken until a clean install. | result | |
| Install-it-yourself reasons: not reviewed, unpinned packages, install scripts, package didn't match its pin, no npm, no Homebrew, no ready-built package, script doesn't check its download; otherwise "This one can't be installed in one click here." Each ends "Install it yourself with the steps above." | sheet, when the core answers manual | |

One-click engine install (D7, ADR-17 item 10 step 2). The engine row gets the same sheet as a harness once the security review turns the catalog gate on. Until then the row looks as it does today, plus Broken and Installing.

| String | Where | Note |
|---|---|---|
| Broken / Installing | engine-row state | Broken: a failed engine install's mark (bhishma C9). Installing: the install lock is held (C8) |
| The last engine install couldn't be confirmed or undone. Runs stay off until a clean install. Repair it here. | broken engine row | |
| The engine is being installed. Runs start again when it finishes. | engine row while installing | live region |
| Plan the engine install / Checking the bundled engine and your ~/.claude folder | row button, loading | planning writes nothing |
| Install the Vajra engine | sheet title | |
| Change / Current / Differs / SHA-256 / Workflows | sheet fields | beside Command, From, Version and Installs into; one word each so the label column never wraps. SHA-256 is the bundle's; Workflows are the ones it writes |
| A fresh install / An update to the bundled version / A repair: the same version, checked again file by file / The installed copy is newer than this app's. This puts the app's version back. | Change field | the plan's case |
| None. Every file matches the bundle. / 1 file / "N files" | Differs field | Repair and update only |
| Install the engine / Update the engine / Repair the engine / Install the bundled engine | consent button | by case; the last one is a downgrade |
| Vajra's guard is not active in Claude Code. Run install.sh in a terminal to turn it on. / Copies the Vajra workflows into ~/.claude/workflows. / Creates a signing key in ~/.claude/vajra. It stays on this Mac, and Vajra Desktop never reads it. / The engine's tamper lock is on. The verified files are signed again, which clears it. / An earlier engine install was interrupted. This finishes or undoes it first. / The Xcode command line tools aren't installed, so the knowledge ledger stays off until they are. / Leftover folders from an earlier install stay in ~/.claude/.vajra-install. Nothing removes them. | sheet notes | the no_hooks wording is the one bhishma asked for |
| Restart any Claude Code session running in a terminal so it picks up the new engine. | sheet, before and after a successful install | C8 |
| "Your edited copy was kept in ~/.claude/.vajra-install/NAME." | result, when the old copy had been changed | C5 |
| Install-it-yourself reasons: not reviewed yet, no engine bundled, engine not pinned, bundled engine missing / doesn't match / can't be read (reinstall Vajra Desktop), in use by a run or session, missing /bin/bash, /usr/bin/jq or /usr/bin/openssl, your own copy (for example a git checkout), ~/.claude/vajra not as the engine left it, a workflow that is a link, not enough disk space, ~/.claude not writable, another engine install running | sheet, when the core answers manual | each says what to do next |
| The Vajra engine scripts aren't installed. Set them up in Settings > Providers > Set up. / The installed Vajra engine is a version this app wasn't tested with. Update it in Settings > Providers > Set up. / The last engine install couldn't be undone cleanly. Repair it in Settings > Providers > Set up. / The engine is being installed. Start again when Set up finishes. | start-run card, when check 6 refuses | replaces the shell command (E8) |

Engine Terminal line (red team G2 M1). A downloaded app has no engine in the skills folder yet, so the old line failed on a clean Mac.

| String | Where | Note |
|---|---|---|
| The Terminal line itself | Welcome Engine step, Settings > Providers > Set up engine row, and the fix on the Engine self-check, Safety hooks and Run workflow checks | Built by the core. With a pinned bundle and nothing at the skills folder yet, it checks the bundled engine's sha256 against this build, makes the skills folder with a plain mkdir (so anything that appeared there since stops it), unpacks the engine there and runs its installer. Every tool is named by its system path. Otherwise it is the catalog's own command. |
| There is already a vajra folder in Claude Code's skills folder (~/.claude/skills/vajra), but it has no install script. It may be left from an earlier try. Move it to the Trash, and this step shows the line that installs the copy that came with this app. | Welcome Engine step, above the steps, when the core sends `leftover_folder` | bhishma on #283: the line never unpacks over a folder that is there |
| There is already a vajra folder in Claude Code's skills folder (~/.claude/skills/vajra), but it has no install script. Move it to the Trash, and this row shows the line that installs the copy that came with this app. | Settings > Providers > Set up engine row, same case | |
| (removed) "then /vajra doctor" | Run workflow check fix | That is a Claude Code command, not a shell line. The fix is now the install line only. |
| If you don't have the engine yet, the line first checks the copy that came with this app and puts it in Claude Code's skills folder. Then it runs the engine's install script, which makes a folder for Vajra's records, with a key file inside it, and adds Vajra's safety hooks to Claude Code's settings. It does not install any agent. | Welcome Engine step, under the line | the first sentence is new |

vajra-119 UI pass (PR B).

| String | Where | Note |
|---|---|---|
| No run open | Review, when no run is chosen | title of the centred empty state; the line under it is unchanged |
| (changed) the Run title | Review, an open run | shows the run's goal; "Run" stays as the meta label, and is the title while the goal is unknown |

vajra-119 UI pass (core down, one message).

| String | Where | Note |
|---|---|---|
| Vajra's core isn't answering. | Home, when the core does not answer | replaces "Could not run the checks." in that case only; the detail line is unchanged |
| Runs show here once the core answers. | Home, Runs panel, same case | replaces a second error box |
| (removed in that case) Could not read your projects. | title bar, only while Home is showing | Home already says it; other screens keep it |

vajra-119 UI pass (one status style).

| String | Where | Note |
|---|---|---|
| (changed) Working to In progress, Waiting to Pending | Run, task list status | the task list now uses the status vocabulary, as the project column does |

vajra-122 live worker view (owner, 17 Nov: "who will understand what's going on").

| String | Where | Note |
|---|---|---|
| (changed) No live updates | Workers tree, a node nothing reports on | was "Unknown (no signal)"; the status's tooltip says why (no process runs this run / this worker never reported / nothing under this has reported) |
| Stalled | Workers tree and pane header, anything still marked working in a stalled run | replaces a blue In progress; uses the Blocked dot |
| Stalled: no activity since {time} ({how long ago}) | stall notice above the pane | "Stalled: no activity, and no time is recorded for the last one" when no time is known |
| No process is running this run, so the tasks still marked in progress are not moving. / The run is still running, but nothing has been written for over 30 minutes. | stall notice, second line | which of the two depends on whether a process runs the run; the second only when no working worker's stream has grown for 30 minutes |
| Review run | stall notice action | opens the run's Review view; no stop is offered here (silence is a guess; Home keeps Stop run) |
| What is happening; Now; Worker; Latest worker; Last activity; Workers; Active now; None recorded | run and Lead summary | replaces the bare Status and Kind box |
| {worker} is working on {task}. / All {n} workers have finished. / No worker is working right now. / No worker has started yet. | run and Lead summary, first line | |
| {worker}, live | run and Lead summary, heading over the active worker's activity | |
| Waiting to start: no worker has picked this up yet. / No worker picked this up before the run stopped. | a task with no worker | the second when the run has stalled |
| Live; (changed) Raw output | worker tabs | Live is new and open first; Raw output was "Stream" (the same terminal view) |
| Worker activity, newest last | Live tab's log | screen readers only |
| Paused while you read. / {n} new lines below. / Follow live | Live tab, after scrolling up | |
| Nothing yet. Messages and steps appear here as the worker writes them. / Could not read the worker's activity. / Some earlier activity is no longer available. | Live tab states | |
| Task given / Message / {n} more lines in Raw output | Live tab entries | the prompt the worker got, a message to it, and a long tool result cut at 6 lines |
| New activity: {step or first line} | Live tab, polite status | screen readers only, at most once every 10 seconds |

vajra-119 UI pass (gap 10 polish).

| String | Where | Note |
|---|---|---|
| Go to | Command palette, section label | places: projects and views |
| Actions | Command palette, section label | everything else; a search shows one ranked list without labels |
| The search stopped before it finished. | Welcome, repository search failed, when the core answered with no words | replaces "The app's core didn't answer." only in that case; a core that never answered still gets the no-answer words |
| (no longer shown) a bare error code such as project_discover | Welcome, same box | a known code is said in words (core too old, or no answer); an unknown one shows the line above |

vajra-156 J7 Memory inbox (US-7.1).

| String | Where | Note |
|---|---|---|
| Memory | view tab, after History | new view |
| What runs propose to learn, in this project and others. Nothing here shapes a run until you approve it. | Memory, under the bar | the inbox lists every project's pending records (PR 320 review) |
| Another project / Another project: {name} / From another project. Approving it here still applies it to that project, not this one. | detail, Projects row and a note; list row in Other projects | a record in another project's store is never called "This project"; named only when it is a registered project (PR 320 review) |
| Show proposals for (hidden legend); This project and global; Other projects ({n}) | Memory, view switch under the intro, and the list panel title | only shown when another project has proposals; this project with global is the default (PR 320 review) |
| Nothing proposed for this project / Proposals from other projects are under Other projects. | Memory, empty for this project while others have proposals | |
| Newest {n} of {total} | list panel count | per view; the bare total when all are shown. "Proposals" as the panel title is gone, the view name replaces it |
| Before you answer y, check that the text the terminal prints is this proposal. | sheet, under the run-it line | bhishma L1 on #320 |
| Another proposal has the same id, so a command from here could reach the wrong one. Approve or reject it from that project's own Memory view. | detail note, another project's record whose id is also pending elsewhere | ids are unique only per store (PR 320 review); no Approve or Reject is offered then |
| Open a project to see its memory / Memory belongs to a project's folder. Pick a project in the sidebar. | Memory, no project | |
| Nothing proposed / Lessons from fix rounds, decisions and route suggestions appear here for you to approve. | Memory, empty | |
| Could not read the proposals. / The knowledge ledger could not be read, so its proposals are missing. / Atman's proposals could not be read, so routes are missing. | Memory, failures | |
| Rule, Lesson, Decision, Delivery, Pitfall, Route, Skill note, Agent note | type badge | a ledger "fact" is called a rule (ADR-12) |
| Knowledge ledger / Atman | detail bar, where the proposal is from | |
| Written by an agent. Shown as plain text; nothing in it runs. | detail, first line | |
| What it says; Paths; Every path in the project; Evidence; Scope; Projects; This project; Every project (global); When it applies; When relevant; Always | detail | |
| requested by the agent | badge beside always, global or a broad path | AC-7.1.3 |
| Where it came from; Fix round {n} fixed {id}, {criterion}; Session {id}; No run is recorded for it.; Open the run's evidence | detail, trigger | AC-7.4.1 |
| Approve; Reject; Forget | detail actions | Forget only for this folder's own store |
| Approve in your terminal / Reject in your terminal / Forget in your terminal | sheet title | AC-7.1.7 |
| Run this in your own terminal. Vajra asks you there to confirm; the app writes no approval and runs nothing. | sheet | |
| When relevant (narrowest); Always (requested by the agent) | sheet, applies choice | the narrowest is selected |
| Yes, apply it in every project / Yes, apply it to {paths} / The agent asked for every project. / The agent asked for a broad path. / Choose above to see the command. / To keep it narrower, reject it instead. | sheet, widening | no command until the box is ticked |
| Forget deletes the text and keeps a tombstone in the ledger. | sheet, Forget | |
| Command for your terminal; Copy command; Copied. Paste it in your terminal.; Could not copy. Select the command and copy it.; I ran it, refresh; Close | sheet | |

vajra-156 J7 Rules (US-7.2).

| String | Where | Note |
|---|---|---|
| Inbox; Rules | Memory view tabs | the inbox moves into the first tab |
| Approved records that runs use. Retire or supersede one to stop it applying; it stays in the ledger's history. | Rules, intro | |
| No rules yet / Records you approve in the inbox, and verified ones from deliveries, appear here. / Could not read the rules. | Rules states | |
| This project's ledger could not be read. / The global ledger could not be read. / This project's ledger is too large to list here. / The global ledger is too large to list here. | Rules problem lines | |
| Newest {n} of {total}; Show {n} more | Rules count and paging | 50 rows a page |
| This project; Global, every project; Paths {paths}; Any path | group headings | AC-7.2.1 |
| You; Verified; Approved proposal; Approved {when}; edited by you | rule row meta | tier and approval |
| Stale; Its paths match nothing in the repository. | rule row | AC-7.2.3 |
| Not checked; Could not check whether its paths still match. Refresh to try again. | rule row, when its stale check failed | bhishma L3 on #322: never shown as fresh |
| Retire; Supersede; Retire in your terminal; Supersede in your terminal | rule actions and sheet titles | AC-7.2.2 |
| Newer record that replaces it; Pick the newer record to see the command.; No other active record in the same ledger can replace it.; Nothing is deleted: the old record stays in the ledger's history. | Supersede and Retire sheet | |

Batch 6 R12 installer reports.

| String | Where | Note |
|---|---|---|
| Finish any open run, finish or close any open campaign, and close any open session or terminal before trying the engine install again. | Welcome and Settings engine install refusal | Names open campaigns as a separate blocker. |

vajra-175 run log end (bhishma R5 on #301).

| String | Where | Note |
|---|---|---|
| {task} was still running at the end; its tokens are not in the run's total | run log line, worker_unreported | a worker past the end wait stored no figures |
| Not counted: {tasks}, still running when the run ended. | Tokens used, under the run total | the total leaves those workers out |
