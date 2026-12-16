import type { PreferencePatch, PreferenceView, PreferenceEnvelope, PreferenceActResult } from "./preferenceContract";
// The one place that names the core's IPC commands. Screens call `api.*`, never `invoke`, so a screen can be tested
// against `setTransport(fake)` and a command rename is a one-file change. Argument names are camelCase here; Tauri maps
// them to the snake_case parameters of the Rust commands.
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ProviderList, UsageList } from "./providerContract";
import type { ProposalOverride } from "./accountsContract";
import type { AppInfo, Project, Session } from "./projectContract";
import { S } from "../strings";

/** What a failed command rejects with: `{error: code, detail?}` from the core (a control error adds its own fields). */
export type IpcError = { error: string; detail?: string; [k: string]: unknown };
export const isIpcError = (e: unknown): e is IpcError => typeof e === "object" && e !== null && typeof (e as IpcError).error === "string";

const PLAIN = new Set(["not_a_git_repo", "agents_off", "lead_guard_missing", "turns_full", "not_a_project", "project_archived", "project_missing", "project_has_live_run", "run_held", "relay_refused", "run_lead_steered"]);

/** A short line safe to show: the code and detail from the core, or a plain fallback. Never a stack. */
export function errorText(e: unknown): string {
  // A refused projects folder (#77 follow-up): what is wrong, then what to do (the fix names the path).
  if (isIpcError(e) && e.error === "projects_unavailable" && e.detail) {
    const fix = (e as { fix?: unknown }).fix;
    return typeof fix === "string" && fix ? `${e.detail} ${fix}` : e.detail;
  }
  // The Director-General's guard preconditions, its turn cap and the project-store refusals (FG-02c) already carry a
  // one-line "why and what to do" (for example the sandbox one), so they are shown as they are, without the code.
  if (isIpcError(e) && PLAIN.has(e.error) && e.detail) return e.detail;
  // A start refused because of the engine (check 6): say so plainly and point to Set up, not a shell command (D7).
  if (isIpcError(e) && e.error === "worker_unavailable" && Array.isArray(e.refusals)) {
    const eng = (e.refusals as unknown[]).find((r): r is { seat: string; code: string } => typeof r === "object" && r !== null && (r as { seat?: unknown }).seat === "engine" && typeof (r as { code?: unknown }).code === "string");
    const words = eng && S.setup.engineStart[eng.code];
    if (words) return words;
  }
  if (isIpcError(e)) return e.detail ? `${e.error}: ${e.detail}` : e.error;
  return "unexpected error";
}

export interface Transport {
  call(cmd: string, args?: Record<string, unknown>): Promise<unknown>;
  /** Subscribe to a core event; returns the unsubscribe function. */
  on(event: string, cb: (payload: unknown) => void): () => void;
  /** Like `call`, for a command that streams to a Tauri `Channel`: `onMessage` gets each channel message (raw output
   *  bytes, or the JSON `{exit}`). A transport without it cannot open terminals. */
  channel?(cmd: string, args: Record<string, unknown>, onMessage: (m: unknown) => void): Promise<unknown>;
}

const tauri: Transport = {
  call: (cmd, args) => invoke(cmd, args),
  channel(cmd, args, onMessage) {
    const ch = new Channel<unknown>();
    ch.onmessage = onMessage;
    return invoke(cmd, { ...args, onEvent: ch });
  },
  on(event, cb) {
    let off: (() => void) | null = null;
    let dead = false;
    void listen(event, (e) => cb(e.payload)).then((u) => (dead ? u() : (off = u)));
    return () => {
      dead = true;
      off?.();
    };
  },
};

let transport: Transport = tauri;
/** Tests install a fake; pass nothing to restore the real transport. */
export const setTransport = (t?: Transport) => { transport = t ?? tauri; resets.forEach((fn) => fn()); };
/** State kept across screens that came from the core (the setup facts) is dropped when the core is swapped: another
 *  transport is another machine as far as a kept answer goes. */
const resets = new Set<() => void>();
export const onTransportReset = (fn: () => void) => void resets.add(fn);

const call = <T>(cmd: string, args?: Record<string, unknown>) => transport.call(cmd, args) as Promise<T>;
/** For a feature's own command module (files/api.ts): the same transport, so `setTransport(fake)` covers it. */
export const callCore = call;

function termStream(cmd: string, args: Record<string, unknown>, onMsg: (m: TermMsg) => void): Promise<TermInfo> {
  if (!transport.channel) return Promise.reject({ error: "no_terminal_transport", detail: "this backend cannot stream" });
  const bytes = (m: unknown): Uint8Array | null =>
    Object.prototype.toString.call(m) === "[object ArrayBuffer]" ? new Uint8Array(m as ArrayBuffer) : ArrayBuffer.isView(m) ? new Uint8Array(m.buffer, m.byteOffset, m.byteLength) : Array.isArray(m) ? Uint8Array.from(m as number[]) : null;
  return transport.channel(cmd, args, (m) => {
    const b = bytes(m);
    if (b) onMsg({ data: b });
    else if (typeof m === "object" && m !== null && "exit" in m) onMsg({ exit: (m as { exit: number | null }).exit });
    else if (typeof m === "object" && m !== null && "skipped" in m) {
      const r = m as { skipped: unknown; alt?: unknown };
      onMsg({ skipped: Number(r.skipped) || 0, alt: typeof r.alt === "boolean" ? r.alt : null });
    }
    else if (typeof m === "object" && m !== null && "activity" in m) onMsg({ activity: true });
  }) as Promise<TermInfo>;
}

// ---- response shapes (the JSON the core returns) --------------------------------------------------------------------
/** `action`: a one-click fix the core offers (today only `install_dev_tools`), with its label and what to do after. */
/** `checked: false` is a check that could not be made (shown as "Not run", never as a pass); `advisory` rows do not stop Start. */
/** `fix_reason`: why an engine row has no command to paste (walkthrough F2); the screen says what to do instead. */
export type PreflightRow = { name: string; ok: boolean; detail: string; fix: string; fix_reason?: string; advisory?: boolean; checked?: boolean; hooks_enabled_override?: boolean; action?: "install_dev_tools"; action_label?: string; action_note?: string };
/** `start_enabled` is the classic engine's answer; `start_for` (P3) is the core's answer for a start on each agent. */
export type Preflight = { rows: PreflightRow[]; start_enabled: boolean; start_for?: Record<string, boolean> };
export type Campaign = {
  slug: string; goal?: string; status?: string; created?: string; updated?: string; passing?: number; total?: number; error?: string;
  /** The signature check: ok, failed or unknown (could not run). */
  /** "checking": the list came back before this campaign's verify ran; ask `campaignIntegrity`. */
  integrity?: "ok" | "failed" | "unknown" | "checking";
};
export type ReportIntegrity = "ok" | "no_report" | "integrity_failed" | "not_text" | "unknown";
export type Report = { slug: string; integrity: ReportIntegrity; text?: string };
export type Verified = { slug: string; ok: boolean; restore?: string | null };
export type RunHandle = { stream: string; session_id: string; run_id: string; campaign: string };
export type CrewNodeDto = { id: string; kind: string; title: string; engine_id: string | null; role?: string | null; /** The provider this worker ran on (from the launch receipt's `effective`); parse with `parseWorkerProvider`. */ provider?: unknown; /** The worker's change set; parse with `parseWorkerDiff`. */ diff?: unknown; /** A `core:` worker's Message, Redirect and Stop as its harness allows them; parse with `parseCoreControls`. */ controls?: unknown; /** A core worker's token use as its CLI reported it; parse with `parseTokens`. */ tokens?: unknown; status: string; overlays: unknown[]; children: CrewNodeDto[]; /** On the root only: the stream the run's own Run lead transcript is tailed into, when the app knows its session. */ lead_stream?: string };
/** What `term_open`, `term_attach` and `term_list` say about a user terminal. `alive` is false once the shell has ended. */
export type TermInfo = { id: number; cwd: string; root: string; rows: number; cols: number; alive: boolean; /** Set only for a CLI's own sign-in (ADR-17). */ sign_in?: { id: string; name: string } };
/** `lifecycle`: what keeps running after the window closes, after a quit and after an archive (the core computes it). */
export type TermDiag = { id: number; pid: number; cwd: string; root: string; alive: boolean; in_worktree: boolean };
export type RunDiag = { stream: string; pid: number };
/** A shell an earlier session recorded, checked at launch by pid and start time. Only `owned` can be ended. */
/** `unproven`: the pid is still held but can't be checked yet; the core keeps the record and never signals on it. */
export type Found = { pid: number; stamp: number; cwd: string; verdict: "owned" | "gone" | "reused" | "unproven"; members?: number };
export type Lifecycle = { terminals: TermDiag[]; runs: RunDiag[]; found: Found[]; close_keeps: { terminals: number; runs: number }; quit_ends: { terminals: number; runs: number }; archive_leaves: number[] };
/** One message on a terminal's channel: output bytes, or the end of the shell (`code` null when a signal ended it). */
export type TermMsg =
  | { data: Uint8Array }
  | { exit: number | null }
  /** A hidden pane was shown: `skipped` bytes of its output are not coming; `alt` says it entered (true) or left (false) the alternate screen meanwhile. */
  | { skipped: number; alt: boolean | null }
  /** New output arrived in a pane that is hidden (the core sends it at most twice a second). */
  | { activity: true };
/** The largest `term_write` the core accepts is 256 KiB; the UI sends pieces far below it. */
export const TERM_WRITE_CHUNK = 32 * 1024;

export type Line = { seq: number; text: string };
export type Tail = { lines: Line[]; gap: boolean; head_seq: number; spill_start: number | null; spill_end: number | null };
/** `stream_window`: only the rows a view shows. `head_seq - first_seq + 1` is the row count the scrollbar stands for. */
export type StreamWindow = { lines: Line[]; head_seq: number; first_seq: number; at_start: boolean; at_end: boolean; gap: boolean };
export type ResumeTarget = { session_id: string; run_id: string; cwd: string; /** The adapter that ran it; absent reads as claude. */ provider?: string };
export type ActiveRuns = { count: number; runs: unknown[] };
/** `import_scan`: `recognised`, `absent` (no such source here) or `unrecognised` (there, but not a form the core reads). */
export type ImportLayout = "recognised" | "absent" | "unrecognised";
export type ImportSession = { session_id: string; cwd: string; started: string | null; last_activity: number | null; known: boolean };
export type ImportWorktree = { path: string; branch: string | null; detached: boolean; main: boolean; last_activity: number | null; sessions: ImportSession[] };
export type ImportRepo = { root: string; name: string; project: boolean; layout: ImportLayout; last_activity: number | null; worktrees: ImportWorktree[] };
export type ImportScan = { repos: ImportRepo[]; layout: { git: ImportLayout; transcripts: ImportLayout }; truncated: boolean };
export type ImportItem = { kind: "repo" | "worktree"; path: string } | { kind: "session"; session_id: string; cwd: string };
export type ImportResult = { kind?: string; path?: string; session_id?: string; outcome: "created" | "existing" | "restored" | "refused"; detail?: string };
export type Json = Record<string, unknown>;
export type EvidenceStatus = "pass" | "fail" | "not_run" | "unverified" | "checking" | "stale";
export type EvidenceRow = {
  task: string; title: string | null; owner: string | null; criterion: string; status: EvidenceStatus;
  head: string | null; path: string | null; commands: number | null; report: string | null;
};
/** One recorded verification command with its exit code; `output_tail` is the end of its output for a failed one. Plain text. */
export type ProofCommand = { cmd: string | null; exit_code: number | null; passed: boolean; output_tail: string | null };
export type TimelinePhase = { name: string; state: "done" | "current" | "pending"; round?: number | null; max_rounds?: number | null };
export type GraphTask = { id: string; local: string; title: string | null; owner: string | null; status: string; deps: string[]; wave: number; provider?: unknown };
export type RunOverview = {
  slug: string; run_id: string; stale: boolean;
  timeline: { phases: TimelinePhase[]; current: string; status: "active" | "done" | "need_input" | "rejected" };
  graph: { tasks: GraphTask[]; waves: number };
};
export type EvidenceDetail = { task: string; commands: ProofCommand[]; notes: string | null; truncated: boolean };
/** N20: what the person approves for a `guarded_by_approval` run, from the core's memory (never from the file). */
export type EvidenceAsk = { run_id: string; round: number; commit: string; seat: string; account: string; commands: string[]; network: boolean };
export type EvidenceApprovalState = "none" | "pending" | "approved" | "consumed" | "declined" | "expired" | "void";
/** `ask` and `sha256` are present only when the core holds the ask; the sha is what an answer must give back. */
export type EvidenceApproval = { run_id: string; state: EvidenceApprovalState; sha256?: string; ask?: EvidenceAsk; asked_at?: number; hold_max_s?: number };
export type WorktreeInfo = { worker: string; worktree: string; branch: string | null; base: string | null };
/** ADR-15 2: one Director-General per project; `generation` is its conversation number (1, then +1 per "New conversation"). */
export type AskStarted = { ask_id: string; state: string; stream: string; lead_session_id: string; project_id: string; project_name?: string | null; generation: number; name: string };
export type DirectorGeneralState = "idle" | "thinking" | "running";
/** One Director-General message to a run's Run lead, as the core recorded it. `owner_turn` is the owner message that
 *  covered it, `owner_confirmed` once the owner confirmed a held one, or null while it is held. */
/** One Memory inbox proposal (J7, `memory_inbox`). Every text field is the agent's: shown as plain text only. */
export type MemoryItem = {
  source: "kb" | "atman";
  id: string;
  /** `global` or a project's 16-hex kb store id. */
  store: string;
  /** True only for a record in this folder's own store; another project's record is never "this project". */
  own_store: boolean;
  /** "here" only for this folder's own record; "global" for the global store and Atman; "other" for another project. */
  scope: "here" | "global" | "other";
  /** For "other": the registered project whose store it is, when known; null when unknown. */
  store_name: string | null;
  /** True when this kb id is also pending in another store: its commands are then bound to this record's store, or
   *  withheld when the app can't bind them (another project's store). */
  same_id_elsewhere?: boolean;
  type: "rule" | "lesson" | "decision" | "delivery" | "pitfall" | "route" | "skill" | "agent";
  title: string;
  body: string;
  paths: string[];
  requested_applies: "always" | "on_topic";
  /** What the agent asked for beyond the narrowest default (AC-7.1.3). */
  requested_wide: ("always" | "global" | "broad_paths")[];
  since: string;
  evidence?: string;
  warning?: string;
  trigger: {
    session: string | null;
    campaign?: string;
    run_id?: string;
    fix_round: { round: number; criterion: string; criterion_id: string | null } | null;
  };
  /** The exact command for the owner's own terminal, per action; null when the action does not apply. */
  commands: { approve: string | null; approve_always: string | null; reject: string | null; forget: string | null };
};
/** Items hold this project with global first, then other projects, each capped at 200; `counts` are the totals of each. */
export type MemoryInbox = { items: MemoryItem[]; total: number; counts: { ours: number; others: number }; problems: ("kb" | "atman")[] };

/** One approved, active record (J7 Rules, `memory_rules`). Text fields are the ledger's: plain text only. */
export type MemoryRule = {
  id: string;
  store: string;
  type: "rule" | "lesson" | "decision" | "delivery" | "pitfall";
  title: string;
  body: string;
  paths: string[];
  applies: "always" | "on_topic";
  tier: "you" | "verified" | "approved_proposal";
  edited_by_you: boolean;
  approved_at: string;
  /** Run in the record's own store folder; the view appends the newer record's id to `supersede`. */
  commands: { retire: string; supersede: string };
};
export type MemoryRules = { rules: MemoryRule[]; total: number; store: string | null; problems: ("kb" | "global" | "too_large" | "global_too_large")[] };

export type Relay = {
  action_id: string;
  run_id: string;
  session_id: string;
  text: string;
  owner_turn: string | null;
  state: "queued" | "awaiting_human_confirm" | "delivered" | "not_delivered" | "delivery_unknown" | "refused";
  reason: string | null;
  created: string;
};
export type LeadStatus = {
  available: boolean; read_only_reason?: string; busy: boolean; ask_id?: string; name: string;
  state?: DirectorGeneralState; reason?: string; project_id?: string; generation?: number; stream?: string;
  /** The store project's name (FG-02c). */
  project_name?: string | null;
  /** When unavailable because of the project store: `not_a_project`, `project_archived` or `project_missing`. For
   *  `not_a_project`, `action: "add_project"` and the folder `path` let the window offer to add it (decision Q1). */
  error?: "not_a_project" | "project_archived" | "project_missing"; action?: "add_project"; path?: string;
};
export type NewConversation = { project_id: string; generation: number; stream: string };
/** ADR-14 (read-only, B1): a task waiting on the human. `body` and `context` are untrusted text, shown as plain text. */
export type InboxItem = {
  id: string; kind: "task" | "plan" | "question" | "run_proposal" | "prompt" | "stop_request"; campaign?: string;
  /** `prompt` (P-01): a run stopped at a Claude Code prompt. `stream` is its terminal; `prompt` says which kind. No terminal text. */
  run_id?: string; stream?: string; prompt?: "permission" | "folder_trust";
  /** `stop_request` (P-03): a Director-General stop that waits on you. `action_id` goes to `confirm_stop` or `cancel_stop`. */
  action_id?: string; worker?: string; worker_name?: string; task?: string;
  origin: "app" | "terminal"; status?: string; created: string; age_s: number;
  title: string; body: string; context?: string[]; actions: string[];
  /** B2: plan/question items come from the workflow's own result file, which is unsigned. Show this label with them. */
  source?: string;
  /** B2 plan items: what `approve_plan` must be given back, the hash of exactly what was shown. */
  plan_sha256?: string; action?: string;
  /** The deploy plan as the workflow wrote it (`S.DeployPlan`), unabridged; unsafe characters appear as visible `\u{..}` escapes. */
  plan?: { target: string; commands: string[]; rollback: string[]; health_checks: string[]; risk: "low" | "medium" | "high" } | null;
  /** The whole pending_approval entry, unabridged: what `plan_sha256` covers. */
  entry?: Record<string, unknown>;
  /** Set when the entry cannot be approved (only `reject` is offered). */
  invalid?: string | null;
  /** What `created` and `age_s` measure: when the app first saw the item waiting (tasks.json has no per-task time). */
  since?: string;
  /** ADR-15 2.4 `run_proposal` items: the exact run a Director-General proposed. `ask` is what starts, byte for byte. */
  ask?: string; base?: string; rounds?: number;
  /** The project this item belongs to (ADR-15 §2.6): the store's id of the project that owns the run's folder; `p_unsorted` for a run no project owns. */
  project_id?: string;
  /** `run_proposal` only: the Director-General's own id for the project (`k_` plus 32 hex). Never a project-store id. */
  orchestrator_id?: string;
  /** The project's full recorded root: what the UI matches projects on. `project_name` is only its label. */
  project?: string | null; project_name?: string | null; generation?: number;
  /** What `start_proposal` must be given back: the hash of exactly what was shown. */
  proposal_sha256?: string;
  /** `run_proposal` with worker picks (ADR-16 16.1): the seats, the security warning and the label the run will get. */
  seats_card?: SeatsCard;
};
export type SeatEntry = { seat: string; role: string; account: string; harness: "claude" | "codex" | null; network: boolean; protection: string;
  limits: { message?: boolean; redirect?: boolean; stop?: string; note?: string }; disclosures: string[];
  slot?: string; task?: string; model?: string | null; effort?: string | null; security?: boolean; why?: string; source?: string };
export type SeatsCard = { max_in_flight: number; seats: SeatEntry[]; security_warning?: string;
  evidence: { seat: string | null; trust: "guarded" | "outside_guard"; card?: string; label?: string; why?: string; approval_offer?: string } };
/** What a start with seats returns besides `run` (ADR-16 16.3): one entry per seat, and the run's evidence trust. */
export type StartReceiptSeat = { seat: string; role: string; source: string; protection: string;
  requested: { account: string; harness: string | null; model: string | null; effort: string | null; network: boolean } };
export type RunInput = { ask: string; maxRounds: number; base: string; maxInFlight: number; campaign: string | null;
  /** The effective `agent` preference (`claude` or `codex`) read when the form opened; omitted means claude. A provider that cannot start is refused, never swapped. */
  provider?: string | null;
};

/** `vajra.receipt/1` (ADR-15 section 3): the answer to every guarded action. `accepted` is never `done`. */
export type ReceiptState = "accepted" | "done" | "rejected" | "failed" | "unknown";
export type Receipt = {
  schema: "vajra.receipt/1";
  action_id: string;
  project_id: string;
  action: string;
  target: string;
  expect_generation: number | null;
  current_generation: number | null;
  state: ReceiptState;
  reason: string | null;
  detail: string | null;
  /** `safe`: retry with a NEW action_id; `after_refresh`: read project_state first; `no`: nothing to do. */
  retry: "no" | "safe" | "after_refresh";
  rev: number;
  ts_ms: number;
};
/** What a guarded action returns. `receipt` is null only when the core could not write it (nothing ran). */
export type ActResult<T = Json> = { receipt: Receipt | null; replayed?: boolean; result?: T; error?: IpcError };
/** Sent with every guarded action. `expect_generation` is the target's generation when the UI looked. */
export type CloseoutState = "closed" | "closable" | "working" | "waiting_on_you" | "unsaved_work" | "terminal_busy" | "no_worktree" | "git_unreadable";
export type CloseoutRow = { worker: string; state: CloseoutState; changed_files?: number; unpushed_commits?: number; no_upstream?: boolean; busy_terminals?: number };
export type CloseFinishedResult = { closed: { worker: string; label: string }[]; skipped: { worker: string; label: string; reason: string; changed_files?: number; unpushed_commits?: number; no_upstream?: boolean; busy_terminals?: number }[] };
/** Settings: the worker copies on disk (`worker_disk`). `bytes` is allocated space, so shared clones count in full. */
export type WorkerDisk = { copies: number; bytes: number; partial?: boolean };
export type CleanUpResult = { removed: string[]; disk: WorkerDisk };
export type Envelope = { action_id: string; project_id: string; expect_generation: number | null };
/** Every run label the core can answer. Views match on it exhaustively (`proofLabel` in strings.ts). */
export type ProofLabel = "verified" | "verified_approved" | "evidence_unguarded" | "not_verified" | "rejected" | "abandoned" | "in_progress";
export type RunProof = {
  slug: string;
  goal: string;
  label: ProofLabel;
  reason: string;
  /** Only for `evidence_unguarded`: the risk text, and how to get plain Verified. */
  why: string | null;
  hint: string | null;
  integrity: ReportIntegrity;
  record_sha256: string | null;
  record_note: string;
  /** What the evidence check needs from the Mac (macOS 15 or later, for the system jq). */
  requires: string;
  /** The one capability check for exporting (proof on screen is always shown). */
  export: boolean;
  /** The PR comment, exactly as it would be posted. */
  markdown: string;
  /** A row's check hasn't finished; ask again (a finished sweep sends no `changed` event). */
  pending?: boolean;
};
/** `vajra.project_state/1`: the one revisioned projection every surface reads. */
export type ProjectState =
  | { schema: "vajra.project_state/1"; project_id: string; rev: number; unchanged: true }
  | {
      schema: "vajra.project_state/1";
      project_id: string;
      rev: number;
      unchanged: false;
      active_runs: number;
      /** `orchestrator`: the project's Director-General conversation (FG-02c), null before its first use. */
      generations: { project: number; orchestrator?: number | null };
      workers: Json[];
      receipts: Receipt[];
      /** ADR-15 4.2 board cards, computed by the core from cached verdicts (null for a non-store id). */
      board: CoreBoard | null;
      /** This project's waiting items (at most 50; `count` is the true number). `ok: false` means the read failed: never show it as empty. */
      inbox: { ok: true; count: number; campaign_count?: number; items: InboxItem[] } | { ok: false; error?: string };
      /** This project's pending run proposals, newest first, picked before any inbox cut (at most 50; `more` were left out). */
      proposals?: { ok: true; count: number; more: number; items: InboxItem[] } | { ok: false; error?: string };
      /** The last usage answers (`vajra.provider_usage/1`), a cache read on the core side. Parse with `parseUsage`. */
      usage?: UsageList;
    };
/** One board card as the core serves it (contract (b) of the board PR). Lanes: (c); Done only when verified. */
export type CoreCard = {
  key: string; kind: "task" | "plan" | "question"; local: string; title: string; owner: string | null; status: string;
  lane: "backlog" | "running" | "review" | "done"; needs_you: boolean; criteria: { pass: number; total: number } | null;
  project_id: string; campaign: string; task_id: string | null; attempt: number | null;
};
/** The project's newest campaigns (at most 5) and their cards (at most 200 in all); `truncated` says a level was cut. */
export type CoreBoard = { campaigns: { campaign: string; run_id: string; cards: CoreCard[]; truncated: boolean }[]; truncated: boolean; error?: string };
/** The `changed` event payload: which streams moved, and the new revision of each known project. */
export type Changed = { streams: string[]; snapshot_needed: boolean; projects?: { project_id: string; rev: number }[] };

/** A fresh action id (8..=64 of A-Z a-z 0-9 - _). One per user intent; reuse it only to retry the SAME click. */
export function newActionId(): string {
  return `act-${globalThis.crypto.randomUUID()}`;
}

export const api = {
  preferencesRead: (projectId: string | null) => call<PreferenceView>("preferences_read", { projectId }),
  preferencesAct: (envelope: PreferenceEnvelope, patch: PreferencePatch, reset = false) => call<PreferenceActResult>("act_preferences_update", { envelope, patch, reset }),
  preflight: (mode?: "setup", projectId?: string | null) => call<Preflight>("preflight", mode ? { mode, projectId } : undefined),
  listCampaigns: (refresh = false) => call<{ campaigns: Campaign[] }>("list_campaigns", { refresh }),
  /** The signed delivery report, verified on the bytes the core read; `text` only when integrity is "ok". */
  readReport: (slug: string) => call<Report>("read_report", { slug }),
  /** Run the signature check now (not the cached badge). */
  verifyCampaign: (slug: string) => call<Verified>("verify_campaign", { slug }),
  /** The run's proof (6i): its label, computed by the core from the signed record and its own trust record. */
  runProof: (slug: string) => call<RunProof>("run_proof", { slug }),
  /** Write the self-contained proof page under the app data dir; answers its path. */
  exportProofPage: (slug: string) => call<{ slug: string; path: string; label: ProofLabel }>("export_proof_page", { slug }),
  /** Post the proof as a PR comment: a human click, confirmed per run. The core rebuilds the text it posts. */
  actPostProofComment: (envelope: Envelope, slug: string, prUrl: string) =>
    call<ActResult<{ repo: string; pr: number; url?: string }>>("act_post_proof_comment", { envelope, slug, prUrl }),
  /** One campaign's badge (#28): `ok`, `failed` or `unknown`. The core runs at most four verifies at once. */
  campaignIntegrity: (slug: string, refresh = false) => call<{ slug: string; integrity: "ok" | "failed" | "unknown" }>("campaign_integrity", { slug, refresh }),
  startRun: (i: RunInput, cwd: string) => call<RunHandle>("start_run", { ...i, cwd }),
  /** Guarded start run (FG-11): at most once per `action_id`. `envelope.expect_generation` = project run count seen. */
  actStartRun: (envelope: Envelope, i: RunInput, cwd: string) => call<ActResult<RunHandle>>("act_start_run", { envelope, ...i, cwd }),
  /** Per worker of a run: whether it is closed, could be closed now, or why it is kept (with the exact counts of unsaved work). */
  closeoutStatus: (slug: string, runId: string) => call<{ workers: CloseoutRow[] }>("closeout_status", { slug, runId }),
  /** Close one finished worker. Without `confirmed` only a worker that loses nothing closes; "Close anyway" sends the counts the human saw (files, commits, busy terminals, no upstream), and anything that changed refuses. */
  actCloseWorker: (envelope: Envelope, worker: string, confirmed?: { changedFiles: number; unpushedCommits: number; busyTerminals: number; noUpstream: boolean }) => call<ActResult>("act_close_worker", { envelope, worker, changedFiles: confirmed?.changedFiles ?? null, unpushedCommits: confirmed?.unpushedCommits ?? null, busyTerminals: confirmed?.busyTerminals ?? null, noUpstream: confirmed?.noUpstream ?? null }),
  /** Close every finished worker that loses nothing; the result lists what was kept and why. */
  actCloseFinished: (envelope: Envelope) => call<ActResult<CloseFinishedResult>>("act_close_finished", { envelope }),
  workerDisk: () => call<WorkerDisk>("worker_disk"),
  /** Opens Apple's developer tools installer; the core refuses it once git is installed. */
  installDevTools: () => call<{ started: boolean }>("install_dev_tools"),
  /** Labs (developer builds only): worker picking for one project before it ships. `available` is false in a release build. */
  /** Every ended core run, newest first, with why each can't be resumed (null when it can). */
  coreRuns: () =>
    call<{ runs: { run: string; project: string | null; status: string | null; reason: string | null; resumable: boolean; why: string | null }[] }>("core_runs"),
  labsGet: (project: string) => call<{ available: boolean; on: boolean }>("labs_get", { project }),
  labsSet: (project: string, on: boolean) => call<{ available: boolean; on: boolean }>("labs_set", { project, on }),
  actWorkerCleanUp: (envelope: Envelope) => call<ActResult<CleanUpResult>>("act_worker_clean_up", { envelope }),
  actStopWorker: (envelope: Envelope, worker: string, reason?: string) => call<ActResult>("act_stop_worker", { envelope, worker, reason: reason ?? null }),
  /** Reject plan `id` through a receipt. Pass the `plan_sha256` you read (REQUIRED: the core refuses a reject without it) as a STRING (never as `expect_generation`: a 64-bit hash prefix does not fit a JS number); a changed plan is refused as stale before anything runs. */
  actRejectPlan: (envelope: Envelope, id: string, reason: string, planSha256: string) => call<ActResult>("act_reject_plan", { envelope, id, reason, planSha256 }),
  /** Answer a waiting task: the text goes to its worker as a message (never a shell). Run-level questions are refused (`not_answerable`). */
  actAnswerQuestion: (envelope: Envelope, id: string, text: string) => call<ActResult>("act_answer_question", { envelope, id, text }),
  actApprovePlan: (envelope: Envelope, id: string, planSha256: string) => call<ActResult>("act_approve_plan", { envelope, id, planSha256 }),
  /** Pass the last `rev` as `sinceRev`; `unchanged` means nothing to redraw. */
  projectState: (projectId: string, sinceRev?: number) => call<ProjectState>("project_state", { projectId, sinceRev: sinceRev ?? null }),
  resumeRun: (sessionId: string, campaign: string, cwd: string, provider?: string) => call<RunHandle>("resume_run", { sessionId, campaign, cwd, ...(provider ? { provider } : {}) }),
  /** `vajra.providers/1`: each adapter with install state, version, capabilities (and `limits` reasons) and the CLI's own login check. Parse with `parseProviderList`. */
  providerList: () => call<ProviderList>("provider_list"),
  // Multi-provider accounts. Fixture-backed until the core commands land; answers are parsed with `parseAccounts`, `parseUsage` and `parseAgents`.
  providerAccounts: () => call<unknown>("provider_accounts"),
  providerUsage: () => call<unknown>("provider_usage"),
  /** Hands the pasted key to the core, which writes it to the Keychain. Nothing answers with it, and nothing here keeps it. */
  providerKeySaved: (accountId: string) => call<unknown>("provider_key_saved", { accountId }),
  providerKeySave: (accountId: string, key: string) => call<void>("provider_key_save", { accountId, key }),
  /** Overwrites the stored key. Save refuses a second key, so a saved account's Replace must come here. */
  providerKeyReplace: (accountId: string, key: string) => call<void>("provider_key_replace", { accountId, key }),
  providerKeyRemove: (accountId: string) => call<void>("provider_key_remove", { accountId }),
  providerBaseUrlSave: (accountId: string, baseUrl: string) => call<void>("provider_base_url_save", { accountId, baseUrl }),
  providerAgents: (projectId: string) => call<unknown>("provider_agents", { projectId }),
  providerAgentsSave: (projectId: string, agents: unknown) => call<unknown>("provider_agents_save", { projectId, agents }),
  crew: (slug: string, runId: string) => call<CrewNodeDto>("crew", { slug, runId }),
  tail: (stream: string, afterSeq: number, maxBytes = 65536) => call<Tail>("tail", { stream, afterSeq, maxBytes }),
  /** The lines just before `beforeSeq` (at most `maxLines`), for Load earlier; `at_start` when nothing older exists. */
  readSpillBefore: (stream: string, beforeSeq: number, maxLines: number) => call<{ lines: Line[]; at_start: boolean; gap: boolean }>("read_spill_before", { stream, beforeSeq, maxLines }),
  /** Up to `maxLines` lines starting EXACTLY at seq `from` (clamped to the oldest kept line, then `gap`), or the newest when `from` is null. */
  streamWindow: (stream: string, from: number | null, maxLines: number, maxBytes = 1048576) => call<StreamWindow>("stream_window", { stream, from, maxLines, maxBytes }),
  readSpill: (stream: string, offset: number, maxBytes = 65536) => call<Json>("read_spill", { stream, offset, maxBytes }),
  task: (slug: string, taskId: string) => call<Json>("task", { slug, taskId }),
  /** A worker's crew worktree path, branch and diff base; refused for any directory outside the crew worktrees. */
  worktreeInfo: (worker: string) => call<WorktreeInfo>("worktree_info", { worker }),
  /** Every acceptance criterion of a campaign with its proof status (bounded checks on the core side). */
  evidenceList: (slug: string) => call<{ slug: string; stale: boolean; pending?: number; rows: EvidenceRow[] }>("evidence_list", { slug }),
  runOverview: (slug: string) => call<RunOverview>("run_overview", { slug }),
  evidenceDetail: (slug: string, taskId: string) => call<EvidenceDetail>("evidence_detail", { slug, taskId }),
  /** The run's check-command approval (N20): its state, and while the core holds it the exact list. */
  evidenceApproval: (runId: string) => call<EvidenceApproval>("evidence_approval", { runId }),
  /** Approve or decline the list the dialog showed, by its sha: refused (`list_changed`) if the core now holds another. */
  actAnswerEvidenceApproval: (envelope: Envelope, runId: string, sha256: string, approve: boolean) =>
    call<ActResult>("act_answer_evidence_approval", { envelope, runId, sha256, approve }),
  // User terminals (core module `terminal`; never reachable by agents). Output arrives as raw bytes on the channel.
  termOpen: (cwd: string, rows: number, cols: number, onMsg: (m: TermMsg) => void) => termStream("term_open", { cwd, rows, cols }, onMsg),
  termAttach: (id: number, onMsg: (m: TermMsg) => void) => termStream("term_attach", { id }, onMsg),
  /** A CLI's own sign-in in a terminal tab (ADR-17). Only a catalog harness id goes over; the core builds the argv. */
  setupSignIn: (id: string, rows: number, cols: number, onMsg: (m: TermMsg) => void) => termStream("setup_sign_in", { id, rows, cols }, onMsg),
  /** `vajra.harness_setup/1`: Settings > Providers > Set up. Parse with `parseSetupList`. */
  setupList: () => call<unknown>("setup_list"),
  /** `vajra.setup_plan/1`: the one-click plan for a catalog harness. Parse with `parseSetupPlan`. Installs nothing. */
  setupPlan: (id: string) => call<unknown>("setup_plan", { id }),
  /** The user's Install click on the plan with `hash`: a single-use consent token. Keep it in a local only. */
  setupConsent: (id: string, hash: string) => call<{ token: string }>("setup_consent", { id, hash }),
  /** Run the consented install; output streams on `setup-<id>`. Parse with `parseSetupRun`. */
  setupRun: (id: string, token: string) => call<unknown>("setup_run", { id, token }),
  /** Keep a changed engine-placed agent or skill as the owner's, or add a removed one back on the next engine install. */
  setupPlaced: (kind: "agent" | "skill", name: string, action: "keep" | "offer") => call<unknown>("setup_placed", { kind, name, action }),
  /** `vajra.sandbox_plan/1` (AC-3.4.10): the exact change to Claude Code's settings that turns the OS sandbox on. Read only. */
  sandboxPlan: (guardOnly = false, projectId?: string) => call<unknown>("sandbox_plan", guardOnly ? { guardOnly, ...(projectId ? { projectId } : {}) } : undefined),
  /** The user's Apply click on the sandbox plan with `hash`: a single-use consent token. Keep it in a local only. */
  sandboxConsent: (hash: string) => call<{ token: string }>("sandbox_consent", { hash }),
  /** Apply the consented change; the core backs up, writes, runs the doctor and rolls back on failure. */
  sandboxApply: (token: string, guardOnly = false, projectId?: string) => call<unknown>("sandbox_apply", { token, ...(guardOnly ? { guardOnly, ...(projectId ? { projectId } : {}) } : {}) }),
  recoverOrphans: (pids: number[]) => call<{ results: { pid: number; result: string | { survived: { remaining: number } } }[] }>("recover_orphans", { pids }),
  diagnosticsPreview: () => call<{ text: string }>("diagnostics_preview"),
  lifecycle: () => call<Lifecycle>("lifecycle"),
  termList: () => call<{ terminals: TermInfo[] }>("term_list"),
  termWrite: (id: number, data: string) => call<Json>("term_write", { id, data }),
  termResize: (id: number, rows: number, cols: number) => call<Json>("term_resize", { id, rows, cols }),
  /** The pane is shown or hidden; `alt` says it was on the alternate screen when it hid. */
  termVisible: (id: number, visible: boolean, alt = false) => call<Json>("term_visible", { id, visible, alt }),
  termAck: (id: number, bytes: number) => call<Json>("term_ack", { id, bytes }),
  termClose: (id: number) => call<Json>("term_close", { id }),
  diff: (cwd: string, base: string) => call<{ code: number | null; diff: string; truncated: boolean; timed_out: boolean; untracked?: string[]; untracked_truncated?: boolean }>("diff", { cwd, base }),
  controlMessage: (worker: string, text: string) => call<Json>("control_message", { worker, text }),
  controlRedirect: (worker: string, text: string) => call<Json>("control_redirect", { worker, text }),
  controlStop: (worker: string, reason?: string) => call<Json>("control_stop", { worker, reason: reason ?? null }),
  confirmStop: (actionId: string) => call<Json>("confirm_stop", { actionId }),
  cancelStop: (actionId: string) => call<Json>("cancel_stop", { actionId }),
  /** The Director-General's messages to Run leads in a project, newest last (bhishma steer verdict M4). */
  relays: (projectId: string) => call<{ relays: Relay[] }>("relays", { projectId, runId: null }),
  /** The same, for one run: what its Run lead pane lists. */
  runRelays: (runId: string) => call<{ relays: Relay[] }>("relays", { projectId: null, runId }),
  /** Send a held Director-General message to its Run lead (M3: no owner message covered it). */
  confirmRelay: (actionId: string) => call<Json>("confirm_relay", { actionId }),
  /** Drop a held Director-General message: it reaches no one. */
  cancelRelay: (actionId: string) => call<Json>("cancel_relay", { actionId }),
  resumeWorker: (worker: string) => call<Json>("resume_worker", { worker }),
  ledger: () => call<{ records: Json[] }>("ledger"),
  kbSearch: (query: string, k: number, repo: string) => call<{ hits: unknown; code: number | null }>("kb_search", { query, k, repo }),
  /** J7 Memory inbox (AC-7.1.1): read-only. Approving happens in the owner's own terminal (AC-7.1.7). */
  memoryInbox: (repo: string) => call<MemoryInbox>("memory_inbox", { repo }),
  /** J7 Rules (AC-7.2.1): read-only; Retire and Supersede happen in the owner's terminal (AC-7.2.2). */
  memoryRules: (repo: string) => call<MemoryRules>("memory_rules", { repo }),
  /** J7 Rules (AC-7.2.3): the read-only stale flag of at most 50 visible rules. */
  memoryRulesStale: (repo: string, ids: string[]) => call<{ stale: Record<string, boolean> }>("memory_rules_stale", { repo, ids }),
  takeOver: (stream: string, on: boolean) => call<Json>("take_over", { stream, on }),
  /** Keys the human typed into a run's terminal (P-01). The core refuses them unless Take over is on for that stream. */
  runInput: (stream: string, data: string, paste = false) => call<Json>("run_input", { stream, data, paste }),
  /** The session and directory of each campaign this app started (absent: started elsewhere). */
  resumeTargets: () => call<{ targets: Record<string, ResumeTarget> }>("resume_targets"),
  activeRuns: () => call<ActiveRuns>("active_runs"),
  /** Runs this app started whose workflow ended in error, with the reason in plain words (the core ended their session). */
  runFailures: () => call<{ runs: { run_id: string; campaign: string; message: string; project: string | null }[] }>("run_failures"),
  /** Stop a run this app started, by its run id. Refused for a run that is not live in this app. */
  stopRun: (runId: string) => call<{ run_id: string; stopped: number }>("stop_run", { runId }),
  /** ADR-15 2: one headless turn of the run's project's Director-General per question. The reply streams into
   *  `stream` (`orchestrator-<project>-g<generation>`). */
  askLead: (runId: string, text: string) => call<AskStarted>("ask_lead", { runId, text }),
  cancelAsk: (askId: string) => call<Json>("cancel_ask", { askId }),
  leadStatus: (runId: string) => call<LeadStatus>("lead_status", { runId }),
  /** The project's Director-General with no run (FG-02c, M6). Its stream is rebuilt after a restart too. */
  leadStatusForProject: (projectId: string) => call<LeadStatus>("lead_status", { projectId }),
  /** M6: ask the project's Director-General with no run. Same turn, guards and stream as `askLead`; it can propose a
   *  run, and only a human starts one. */
  askLeadForProject: (projectId: string, text: string) => call<AskStarted>("ask_lead", { projectId, text }),
  /** M6: the project's Director-General starts generation n+1 with no run. */
  newConversationForProject: (projectId: string) => call<NewConversation>("new_conversation", { projectId }),
  /** Guarded Director-General actions (FG-02c, decision Q2): at most once per `action_id`. `envelope.project_id` is
   *  the run's project and `expect_generation` the conversation shown (`stale_generation` when it moved on). */
  actAskLead: (envelope: Envelope, runId: string, text: string) => call<ActResult<AskStarted>>("act_ask_lead", { envelope, runId, text }),
  actNewConversation: (envelope: Envelope, runId: string) => call<ActResult<NewConversation>>("act_new_conversation", { envelope, runId }),
  actCancelAsk: (envelope: Envelope, askId: string) => call<ActResult>("act_cancel_ask", { envelope, askId }),
  /** `envelope.project_id` is the project the inbox lists the proposal under. */
  actStartProposal: (envelope: Envelope, id: string, proposalSha256: string) => call<ActResult<{ action_id: string; state: string; run: Json }>>("act_start_proposal", { envelope, id, proposalSha256 }),
  actDismissProposal: (envelope: Envelope, id: string) => call<ActResult<{ action_id: string; state: string }>>("act_dismiss_proposal", { envelope, id }),
  /** The run's project's Director-General starts generation n+1, on an empty stream. Refused (`lead_busy`) mid-turn. */
  newConversation: (runId: string) => call<NewConversation>("new_conversation", { runId }),
  /** Everything waiting on the human, oldest first. Derived on each call; poll it like `crew`. */
  /** Approve plan `id` as shown: starts the approved action as a new turn. Refused (`plan_changed`) if the plan changed since `inbox` showed it. */
  approvePlan: (id: string, planSha256: string) => call<{ action_id: string; state: string; via: string }>("approve_plan", { id, planSha256 }),
  /** Reject plan `id` with a reason (1 to 500 characters). */
  rejectPlan: (id: string, reason: string) => call<{ action_id: string; state: string }>("reject_plan", { id, reason }),
  /** ADR-15 2.4: start a proposed run as shown. Refused (`proposal_changed`) unless `proposalSha256` is the shown hash. */
  startProposal: (id: string, proposalSha256: string, overrides: ProposalOverride[] = [], approveChecker = false) =>
    call<{ action_id: string; state: string; run: Json; seats?: StartReceiptSeat[]; evidence_seat?: string; evidence_trust?: string; campaign_slug?: string }>("start_proposal", { id, proposalSha256, ...(overrides.length > 0 ? { overrides } : {}), ...(approveChecker ? { approveChecker } : {}) }),
  dismissProposal: (id: string) => call<{ action_id: string; state: string }>("dismiss_proposal", { id }),
  inbox: () => call<{ count: number; campaign_count?: number; items: InboxItem[] }>("inbox"),
  /** Which record versions this build reads (`vajra.app_info/1`). */
  appInfo: () => call<AppInfo>("app_info"),
  /** Active projects, oldest first; `skipped` counts records that were damaged, foreign or from a newer version. */
  /** The project that owns a folder by the core's identity rules (symlink, linked worktree), else `p_unsorted`. Read only. */
  projectForFolder: (path: string) => call<{ project_id: string }>("project_for_folder", { path }),
  /** Whether an absolute folder is a git repository, by the same rule the project store uses. Read only; a run needs one. */
  folderIsGit: (path: string) => call<{ git: boolean }>("folder_is_git", { path }),
  /** The system folder picker (D5): one folder's absolute path, or null when the person cancels. The dialog plugin's
   *  `open` is the only plugin command the main window is granted. */
  chooseFolder: (title: string, defaultPath?: string) =>
    call<string | null>("plugin:dialog|open", { options: { directory: true, multiple: false, title, ...(defaultPath ? { defaultPath } : {}) } }),
  projectList: (includeArchived = false) => call<{ projects: Project[]; skipped: number; truncated: boolean }>("project_list", { includeArchived }),
  /** Git repositories on this Mac that are not projects yet, from the common code folders and any `extra` absolute folders. Read only; `truncated` means the scan stopped early. */
  projectDiscover: (extra: string[] = []) => call<{ found: { root: string; name: string; worktrees: number }[]; truncated: boolean }>("project_discover", { extra }),
  /** Import existing worktrees (US-1.4): repositories, their worktrees and the Claude Code sessions run in them. Read only; selects nothing. */
  importScan: (extra: string[] = []) => call<ImportScan>("import_scan", { extra }),
  /** Record only the confirmed items; each is checked again by the core and answered on its own. */
  importConfirm: (items: ImportItem[]) => call<{ results: ImportResult[] }>("import_confirm", { items }),
  /** Add a folder. Fails `nested` (with `with: {id, name}`) when it overlaps a project unless `confirmNested`; `refused_folder` for home, the Claude folder or Vajra's data. */
  projectAdd: (path: string, confirmNested = false) =>
    call<{ outcome: "created" | "existing" | "restored"; project: Project }>("project_add", { path, confirmNested }),
  /** Fails `conflict` (with `current_rev`) when `expectRev` is stale. */
  projectRename: (id: string, name: string, expectRev?: number) => call<{ project: Project }>("project_rename", { id, name, expectRev }),
  projectArchive: (id: string, expectRev?: number) => call<{ project: Project }>("project_archive", { id, expectRev }),
  /** Suggested projects for campaigns from before projects existed. Writes nothing; `done` once confirmed. `terminal` campaigns are read-only and never adopted. */
  projectMigrationSuggest: () =>
    call<{ done: boolean; groups: { root: string; name: string; campaigns: string[] }[]; unsorted: string[]; terminal: string[] }>("project_migration_suggest"),
  /** Confirm the accepted suggested roots, once. Fails `already_migrated` the second time. */
  projectMigrationConfirm: (roots: string[]) =>
    call<{ projects: { id: string; name: string; outcome: string; sessions: number }[]; nested: string[]; unknown: string[] }>("project_migration_confirm", { roots }),
  /** `skipped` counts unusable lines; `unsupported` means a newer build wrote records this one cannot read, so show "update needed"; `truncated` means the log is longer than the window read, so older sessions may be missing. */
  projectSessions: (id: string) => call<{ sessions: Session[]; skipped: number; unsupported: boolean; truncated: boolean }>("project_sessions", { id }),
};

/** The core says something changed under the Vajra state dir; payload is the list of changed campaign slugs. */
/** `inbox_new`: something new started waiting; carries ids, a kind and a count, never item text. Coalesced over 5 s in the core. */
export type InboxNew = { project_id: string; kind: string; count: number };
export const onInboxNew = (cb: (payload: InboxNew) => void) => transport.on("inbox_new", (p) => cb(p as InboxNew));
// ---- a core run's hash-chained log (W2) -----------------------------------------------------------------------------

/** One log entry as the core stores it. `kind` and `body` are typed per kind in the core; the UI reads them as data. */
export type RunLogEntry = { v: number; seq: number; prev: string; at_ms: number; source: unknown; kind: string; body?: unknown; hash: string };
export type RunLogBreak = { seq: number; why: "edited" | "dropped" | "reordered" | "unlinked" | "wrong_run" | "format" | "unanchored" };
export type RunLogPage = { run_id: string; entries: RunLogEntry[]; head_seq: number; broken: RunLogBreak | null; io_error: string | null };
/** `run_log`: the run's log is written up to `seq`, and `entries` are the written ones after `after` (at most 64). Critical
 *  entries are told at once, the rest at most every 100 ms. A view holding exactly `after` applies them with no call. */
export type RunLogNotice = { run_id: string; seq: number; after: number; entries: RunLogEntry[]; io_error: string | null; broken: RunLogBreak | null };
export const runLogSince = (runId: string, afterSeq: number, limit?: number) => call<RunLogPage>("run_log_since", { runId, afterSeq, limit });
/** `signed`: every anchor is the core's write and this session sent it. `unconfirmed`: the app restarted since, so read
 *  it as "hash-chained, anchors not confirmed by this session". Show `caveat` beside it: until the worker sandboxes land,
 *  an agent on this Mac could rewrite the log with its anchors. Never call it tamper-proof. */
export type RunLogStanding = "signed" | "unconfirmed" | "not_verified";
export type RunLogVerify = {
  run_id: string; head_seq: number; standing: RunLogStanding; verified: boolean; caveat: string;
  chain: { ok_to: number; broken: RunLogBreak | null }; broken: RunLogBreak | null;
  signed: { signed_to: number; unsigned_tail: number; mismatch: { seq: number; hash: string } | null } | null; record_error: string | null;
  /** A write or sync failed (`io_error`), so `skipped_anchors` anchors weren't sent: the run didn't finish logging cleanly. */
  io_error: string | null; skipped_anchors: number;
};
export const runLogVerify = (runId: string) => call<RunLogVerify>("run_log_verify", { runId });
export const onRunLog = (cb: (payload: RunLogNotice) => void) => transport.on("run_log", (p) => cb(p as RunLogNotice));

/** Every `changed` event, as the core sent it, hidden window or not. Only for code that defers on its own (`onChangedPaced`). */
export const onChangedRaw = (cb: (payload: unknown) => void) => transport.on("changed", cb);

type ChangedPayload = { streams?: unknown; snapshot_needed?: unknown; projects?: unknown; [k: string]: unknown };
const isObj = (p: unknown): p is ChangedPayload => typeof p === "object" && p !== null && !Array.isArray(p);
/** Two `changed` payloads as one that says at least as much: streams joined, a snapshot if either asked, each project at
 * its newest revision. A payload that names no list means "anything may have moved", and so does the merge. */
export function mergeChanged(a: unknown, b: unknown): unknown {
  if (!isObj(a) || !isObj(b)) return null;
  const out: ChangedPayload = { ...a, ...b };
  if (Array.isArray(a.streams) && Array.isArray(b.streams)) out.streams = [...new Set([...a.streams, ...b.streams])];
  else delete out.streams;
  if (a.snapshot_needed || b.snapshot_needed) out.snapshot_needed = true;
  if (Array.isArray(a.projects) && Array.isArray(b.projects)) {
    const by = new Map<unknown, { project_id?: unknown; rev?: unknown }>();
    for (const p of [...a.projects, ...b.projects] as { project_id?: unknown; rev?: unknown }[]) {
      const had = by.get(p?.project_id);
      if (!had || (typeof p?.rev === "number" && typeof had.rev === "number" && p.rev > had.rev)) by.set(p?.project_id, p);
    }
    out.projects = [...by.values()];
  } else delete out.projects;
  return out;
}

/** `changed`, held back while the window is hidden: nothing is read or drawn then. On showing, a listener that missed
 * events gets one, merged (`mergeChanged`), so it catches up once. */
export function onChanged(cb: (payload: unknown) => void): () => void {
  let held: { p: unknown } | undefined;
  const off = transport.on("changed", (p) => {
    if (typeof document !== "undefined" && document.hidden) held = held ? { p: mergeChanged(held.p, p) } : { p };
    else cb(p);
  });
  if (typeof document === "undefined") return off;
  const onVisibility = () => {
    if (document.hidden || !held) return;
    const { p } = held;
    held = undefined;
    cb(p);
  };
  document.addEventListener("visibilitychange", onVisibility);
  return () => { off(); document.removeEventListener("visibilitychange", onVisibility); };
}
