//! The Director-General relays the owner's words to a run's Run lead (`message_run_lead`). The owner decided on 17 Nov
//! that the Director-General is the lead of leads: it reads every Run lead and passes the owner's instructions down to
//! one. It never starts or stops a run. bhishma's steer verdict sets the conditions this file meets:
//!
//! - M2 and vajra-1's mitigation (a): a relay lands only while the run is live, steerable, has at least one live task
//!   worker, and no plan waits for the owner. The Run lead has then already started its Execute workflow, so the hook
//!   marking it a core worker cannot block that start as a nonce echo.
//! - M3: a relay is queued only inside a Director-General turn that began from the owner's chat message, at most one
//!   per run per such turn. Any other call is held for the owner to confirm, and nothing is queued until they do.
//! - M4: every relay is a ledger line with its owner turn and the text's sha256, and a card the owner can see.
//! - M5: at most one undelivered relay per run; 4000 characters; run through the nonce redactor.
//! - M6: only the Director-General's own project's live runs (the scope `call_tool_for_project` sets), only a Run lead
//!   the app launched on the Claude route. A relay still queued when the session ends or is resumed is retired.
//!
//! M1 and vajra-1's mitigation (b) live in `Service::resume_session`, with the helpers at the end of this file.

use super::*;

/// Most relays the owner's cards list (newest kept).
pub(super) const MAX_RELAYS: usize = 200;

/// A Director-General turn that began from the owner's chat message, while it runs.
#[derive(Clone, Debug)]
pub(super) struct OwnerTurn {
    pub(super) ask_id: String,
    /// Run ids this turn already relayed to.
    pub(super) relayed: Vec<String>,
    /// Worker keys this turn already messaged or redirected (bhishma on #300, L4).
    pub(super) steered: Vec<String>,
}

/// One relay as the owner's card shows it.
#[derive(Clone, Debug)]
pub(super) struct RelayView {
    pub(super) action_id: String,
    pub(super) project: String,
    pub(super) run_id: String,
    pub(super) session_id: String,
    pub(super) text: String,
    /// The owner turn it was sent in, or `None` for one held for the owner.
    pub(super) owner_turn: Option<String>,
    pub(super) state: State,
    pub(super) reason: Option<String>,
    pub(super) created: SystemTime,
}

impl Service {
    /// The app submitted the owner's chat message to `project`'s Director-General as ask `ask_id`: the turn may relay.
    pub fn begin_owner_turn(&mut self, project: &str, ask_id: &str) {
        self.owner_turns.insert(project.to_string(), OwnerTurn { ask_id: ask_id.to_string(), relayed: Vec::new(), steered: Vec::new() });
    }

    /// That turn ended (answered, failed or cancelled). Only the turn that began is ended: a later turn's token stays.
    pub fn end_owner_turn(&mut self, project: &str, ask_id: &str) {
        if self.owner_turns.get(project).is_some_and(|t| t.ask_id == ask_id) {
            self.owner_turns.remove(project);
        }
    }

    /// A run's own Lead was handed the owner's chat message as `ask_id`: until `end_run_owner_turn`, it may message or
    /// redirect each of that run's workers once (V162-1). Its budget is its own, apart from the project's
    /// Director-General's.
    pub fn begin_run_owner_turn(&mut self, run_id: &str, ask_id: &str) {
        self.run_turns.insert(run_id.to_string(), OwnerTurn { ask_id: ask_id.to_string(), relayed: Vec::new(), steered: Vec::new() });
    }

    /// That turn ended. Only the turn that began is ended.
    pub fn end_run_owner_turn(&mut self, run_id: &str, ask_id: &str) {
        if self.run_turns.get(run_id).is_some_and(|t| t.ask_id == ask_id) {
            self.run_turns.remove(run_id);
        }
    }

    /// bhishma on #300, L4, and V162-1: every Lead-actor message or redirect to a worker needs an owner turn, once per
    /// worker per turn, like a relay. Text a Lead read in a Run lead or worker tail could otherwise talk it into
    /// steering a worker on its own, and a caller that is no Lead at all (a worker under a Service root) must never get
    /// an unmetered steer. A project's Director-General spends its project's turn; any other caller spends the turn of
    /// the run it is bound to (`begin_run_owner_turn`). With no such turn it is refused. `send` is the message or
    /// redirect.
    pub(super) fn owner_turn_steer(&mut self, worker: &str, send: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        // The count is kept per resolved worker, never per name (bhishma on #308, N1): one worker answers to its agent
        // id, the `agent:` form, its task id or suffix and its engine id. A core worker has one name, `core:<ticket>`.
        // A name that resolves to nothing keeps itself as the key; its send fails and records nothing.
        let key = match worker.strip_prefix(CORE_PREFIX) {
            Some(_) => worker.to_string(),
            None => self.resolve(worker).map(|(sid, w)| format!("{sid}/{}", w.key())).unwrap_or_else(|_| worker.to_string()),
        };
        match self.steer_turn() {
            None => return Err(ControlError::RelayRefused(NO_OWNER_TURN)),
            Some(t) if t.steered.contains(&key) => return Err(ControlError::RelayRefused(ONE_PER_WORKER)),
            Some(_) => {}
        }
        let out = send(self)?;
        if let Some(t) = self.steer_turn() {
            t.steered.push(key);
        }
        Ok(out)
    }

    /// The owner turn a Lead steer now spends: the bound project's, else the bound run's, else none.
    fn steer_turn(&mut self) -> Option<&mut OwnerTurn> {
        match (&self.bound_project, &self.bound_run) {
            (Some((p, _)), _) => self.owner_turns.get_mut(p),
            (None, Some(r)) => self.run_turns.get_mut(r),
            (None, None) => None,
        }
    }

    /// `message_run_lead`: the bound Director-General passes `text` to `run_id`'s Run lead. Queued when an owner turn
    /// covers it, held for the owner otherwise. Every refusal says why in fixed words and writes nothing.
    pub fn message_run_lead(&mut self, actor: Actor, run_id: &str, text: &str) -> Result<Value> {
        if actor != Actor::Lead {
            return Err(ControlError::NotPermitted);
        }
        let Some((project, _)) = self.bound_project.clone() else { return Err(ControlError::NotPermitted) };
        let text = self.text_arg(text, MAX_TEXT, "text", false)?;
        let sid = self.relay_target(run_id)?;
        self.relay_gates(&sid, run_id)?;
        let now = SystemTime::now();
        let turn = self.owner_turns.get(&project).cloned();
        let mut a = self.relay_action(&sid, run_id, now)?;
        match turn {
            Some(t) if !t.relayed.iter().any(|r| r == run_id) => {
                let out = self.publish_relay(&mut a, &project, &text, Some(&t.ask_id), false, now)?;
                if let Some(t) = self.owner_turns.get_mut(&project) {
                    t.relayed.push(run_id.to_string());
                }
                Ok(out)
            }
            Some(_) => Err(ControlError::RelayRefused(ONE_PER_TURN)),
            None => {
                // M3: outside an owner turn nothing is queued. The owner reads the exact text on a card and confirms or
                // cancels it; until then (and after the TTL) it reaches no one.
                a.state = State::AwaitingHumanConfirm;
                self.relay_meta(&a, &project, &text, None, now);
                self.record(&a, State::AwaitingHumanConfirm, relay_extra(&project, &text, None), now)?;
                self.pending.insert(a.id.clone(), a.clone());
                Ok(json!({"action_id": a.id, "state": State::AwaitingHumanConfirm.as_str(), "detail": HELD}))
            }
        }
    }

    /// The owner confirmed a held relay. The gates are checked again now: the run may have moved on since.
    ///
    /// Confirmation is a retryable transition on the same action id (full-app review V02). The held action stays in
    /// `pending` until its queue entry is on disk, so a failed ledger append or queue write leaves the card held and
    /// the owner's Send tries again; the hold's time limit still runs from when it was made. Confirming a relay that
    /// was already published returns its receipt and publishes nothing again.
    pub fn confirm_relay(&mut self, actor: Actor, action_id: &str) -> Result<Value> {
        if actor != Actor::Human {
            return Err(ControlError::NotPermitted);
        }
        if !self.pending.get(action_id).is_some_and(|a| a.kind == Kind::Relay && a.state == State::AwaitingHumanConfirm) {
            // A retried Send after a publication that went through: the same receipt, never a second entry. A relay the
            // owner cancelled (or that expired or was refused) never carried the owner's confirmation and stays dead.
            if let Some(r) = self.relays.iter().rev().find(|r| r.action_id == action_id && r.owner_turn.as_deref() == Some(OWNER_CONFIRMED)) {
                return Ok(json!({"action_id": action_id, "state": r.state.as_str()}));
            }
        }
        let a = self.awaiting_relay(action_id)?;
        let view = self.relays.iter().rev().find(|r| r.action_id == action_id).cloned().ok_or(ControlError::ActionNotFound)?;
        let now = SystemTime::now();
        if let Err(e) = self.relay_gates(&a.session_id, &a.run_id) {
            let why = match &e {
                ControlError::RelayRefused(w) => *w,
                _ => "the run can no longer take a message",
            };
            if self.record(&a, State::Refused, json!({"reason": why}), now).is_ok() {
                self.pending.remove(action_id);
            }
            return Err(e);
        }
        // Recorded as the owner's own approval of the Director-General's words: the delivered entry still says it was
        // relayed by the Director-General (source lead-via-desktop), so the Run lead never reads it as the owner's.
        // `publish_relay` works on a copy and only replaces the held action once the entry is published.
        let mut q = a.clone();
        self.publish_relay(&mut q, &view.project, &view.text, Some(OWNER_CONFIRMED), true, now)
    }

    /// The owner cancelled a held relay: refused, nothing queued.
    pub fn cancel_relay(&mut self, actor: Actor, action_id: &str) -> Result<Value> {
        if actor != Actor::Human {
            return Err(ControlError::NotPermitted);
        }
        let a = self.awaiting_relay(action_id)?;
        self.record(&a, State::Refused, json!({"reason": "cancelled_by_human"}), SystemTime::now())?;
        self.pending.remove(action_id);
        Ok(json!({"action_id": action_id, "state": State::Refused.as_str()}))
    }

    /// The relays of `project` this app life saw, newest last: what its Director-General's chat shows as cards (M4).
    pub fn relays(&self, project: &str) -> Value {
        self.relays_where(|r| r.project == project)
    }

    /// The relays to one run's Run lead, newest last: what that run's Run lead pane lists (M4, the run's own record).
    pub fn run_relays(&self, run_id: &str) -> Value {
        self.relays_where(|r| r.run_id == run_id)
    }

    fn relays_where(&self, keep: impl Fn(&RelayView) -> bool) -> Value {
        let list: Vec<Value> = self
            .relays
            .iter()
            .filter(|r| keep(r))
            .map(|r| {
                json!({
                    "action_id": r.action_id, "run_id": r.run_id, "session_id": r.session_id, "text": r.text,
                    "owner_turn": r.owner_turn, "state": r.state.as_str(), "reason": r.reason,
                    "created": time::iso_secs(r.created),
                })
            })
            .collect();
        json!({"relays": list})
    }

    /// A relay held from a previous app life has no card to confirm it from, and its owner turn is gone: refuse it.
    pub(super) fn settle_relays_after_restart(&mut self, now: SystemTime) {
        let held: Vec<Action> = self.pending.values().filter(|a| a.kind == Kind::Relay && a.state == State::AwaitingHumanConfirm).cloned().collect();
        for a in held {
            if self.record(&a, State::Refused, json!({"reason": "app_restarted"}), now).is_ok() {
                self.pending.remove(&a.id);
            }
        }
    }

    /// `record` saw a relay change state: keep its card current.
    pub(super) fn relay_seen(&mut self, a: &Action, state: State, reason: Option<String>) {
        if let Some(r) = self.relays.iter_mut().rev().find(|r| r.action_id == a.id) {
            r.state = state;
            if reason.is_some() {
                r.reason = reason;
            }
        }
    }

    /// The project was archived (M6): its relays still queued expire and its held ones are refused, so none reaches a
    /// Run lead after the owner put the project away.
    pub fn retire_project_relays(&mut self, project: &str) {
        let now = SystemTime::now();
        let sids: Vec<String> = self.sessions.values().filter(|s| s.project.as_deref() == Some(project)).map(|s| s.id.clone()).collect();
        let mine: Vec<Action> = self.pending.values().filter(|a| a.kind == Kind::Relay && sids.contains(&a.session_id)).cloned().collect();
        for a in mine {
            if a.state == State::Queued {
                self.expire(&a.id, now, "project_archived");
            } else if self.record(&a, State::Refused, json!({"reason": "project_archived"}), now).is_ok() {
                self.pending.remove(&a.id);
            }
        }
        self.owner_turns.remove(project);
    }

    // ------------------------------------------------------------ gates

    /// The one live, in-scope session running `run_id`. Not one this caller may see is refused like no run (M6).
    fn relay_target(&self, run_id: &str) -> Result<String> {
        if !crate::ids::valid_run_id(run_id) {
            return Err(ControlError::InvalidArgs("run_id".into()));
        }
        let hits: Vec<&Session> = self.in_scope().filter(|s| s.run_id == run_id).collect();
        let [s] = hits.as_slice() else { return Err(ControlError::RunNotCurrent) };
        Ok(s.id.clone())
    }

    /// M2, M5, M6 and vajra-1's mitigation (a), checked when the relay is made and again when a held one is confirmed.
    fn relay_gates(&self, sid: &str, run_id: &str) -> Result<()> {
        let s = self.sessions.get(sid).filter(|s| s.run_id == run_id).ok_or(ControlError::RunNotCurrent)?;
        if !s.steerable {
            return Err(ControlError::RelayRefused(NOT_STEERABLE));
        }
        if s.plan_waiting {
            return Err(ControlError::RelayRefused(PLAN_WAITING));
        }
        if !s.workers.iter().any(|w| is_task_label(&w.worker.label) && !w.finished()) {
            return Err(ControlError::RelayRefused(NO_LIVE_WORKERS));
        }
        if self.pending.values().any(|a| a.kind == Kind::Relay && a.session_id == sid && a.state == State::Queued) {
            return Err(ControlError::RelayRefused(ONE_PENDING));
        }
        Ok(())
    }

    fn awaiting_relay(&self, action_id: &str) -> Result<Action> {
        match self.pending.get(action_id) {
            Some(a) if a.kind == Kind::Relay && a.state == State::AwaitingHumanConfirm && self.sessions.contains_key(&a.session_id) => Ok(a.clone()),
            _ => Err(ControlError::ActionNotFound),
        }
    }

    // ------------------------------------------------------------ publication

    fn relay_action(&self, sid: &str, run_id: &str, now: SystemTime) -> Result<Action> {
        let mut a = self.new_action(Kind::Relay, Actor::Lead, None, now)?;
        (a.session_id, a.run_id, a.worker) = (sid.to_string(), run_id.to_string(), RUN_LEAD_KEY.to_string());
        Ok(a)
    }

    /// Record then publish, as for a worker message: a session-keyed queue entry the hook delivers to the Run lead on
    /// its next tool call, labelled as relayed by the Director-General.
    ///
    /// `held`: `a` is a copy of a relay the owner confirmed, whose held original is still in `pending`. Nothing touches
    /// that original before the entry is on disk, so a failure on the way leaves it held for a retry. An entry an
    /// earlier attempt already left for this action id (a write reported failed after it landed) is not written
    /// again: it is recorded queued once and the watcher settles it like any other, so the Run lead gets it once.
    fn publish_relay(&mut self, a: &mut Action, project: &str, text: &str, turn: Option<&str>, held: bool, now: SystemTime) -> Result<Value> {
        let sid = a.session_id.clone();
        let entry = json!({
            "v": 1, "action_id": a.id, "kind": Kind::Message.as_str(),
            "created": time::iso_secs(now), "expires": time::iso_secs(now + self.ttl),
            "source": Actor::Lead.source(), "match": {"session": sid}, "text": text,
        });
        let sdir = self.session(&sid)?.dir.clone();
        let published = held && (sdir.queued(&a.id)?.is_some() || sdir.inflight(&a.id)?.is_some() || sdir.expired(&a.id)?.is_some() || fs::symlink_metadata(sdir.ack_path(&a.id)).is_ok());
        let dir = sdir.dir("queue");
        self.seq += 1;
        let name = format!("{:06}-{}.json", self.seq, a.id);
        a.state = State::Queued;
        if !self.relays.iter().any(|r| r.action_id == a.id) {
            self.relay_meta(a, project, text, turn, now);
        }
        // A held relay goes back to waiting for the owner, under the same id and the same time limit, so the owner's
        // words are not lost to a transient write error. A relay made inside an owner turn was never held: it ends not
        // delivered and the Director-General can send it again in a later turn. The card says so even when the ledger
        // line saying so could not be written.
        let back = if held { State::AwaitingHumanConfirm } else { State::NotDelivered };
        if let Err(e) = self.record(a, State::Queued, relay_extra(project, text, turn), now) {
            self.relay_card_failed(&a.id, back);
            return Err(e);
        }
        if !published {
            if let Err(e) = fsx::write_atomic(&dir, &name, entry.to_string().as_bytes()) {
                let _ = self.record(a, back, json!({"reason": "publish_failed"}), now);
                self.relay_card_failed(&a.id, back);
                return Err(e.into());
            }
        }
        if let Some(r) = self.relays.iter_mut().rev().find(|r| r.action_id == a.id) {
            (r.owner_turn, r.reason) = (turn.map(str::to_string), None);
        }
        self.pending.insert(a.id.clone(), a.clone());
        self.log("control_queued", &[("seq", self.seq)]);
        Ok(json!({"action_id": a.id, "state": State::Queued.as_str()}))
    }

    /// A publication failed before the entry was on disk: the card shows where the action really is.
    fn relay_card_failed(&mut self, id: &str, state: State) {
        if let Some(r) = self.relays.iter_mut().rev().find(|r| r.action_id == id) {
            (r.state, r.reason) = (state, Some("publish_failed".to_string()));
        }
    }

    fn relay_meta(&mut self, a: &Action, project: &str, text: &str, turn: Option<&str>, now: SystemTime) {
        self.relays.push_back(RelayView {
            action_id: a.id.clone(),
            project: project.to_string(),
            run_id: a.run_id.clone(),
            session_id: a.session_id.clone(),
            text: text.to_string(),
            owner_turn: turn.map(str::to_string),
            state: a.state,
            reason: None,
            created: now,
        });
        while self.relays.len() > MAX_RELAYS {
            self.relays.pop_front();
        }
    }
}

/// The ledger fields a relay adds (M4): its project, owner turn, text and the text's sha256.
fn relay_extra(project: &str, text: &str, turn: Option<&str>) -> Value {
    json!({"project": project, "owner_turn": turn, "text": text, "text_sha256": sha256::hex_digest(text.as_bytes())})
}

pub(super) const NOT_STEERABLE: &str = "this run's Run lead cannot take a message: the app did not start it on the Claude route";
pub(super) const PLAN_WAITING: &str = "a plan of this run waits for the owner's approval; a message can go once it is decided";
pub(super) const NO_LIVE_WORKERS: &str = "the run has no live task worker yet; a message can go once its Run lead has started its workers";
pub(super) const ONE_PENDING: &str = "a message to this Run lead is still waiting to be delivered";
pub(super) const ONE_PER_TURN: &str = "this owner message already sent one message to this Run lead";
pub(super) const NO_OWNER_TURN: &str = "no owner message covers this; a Lead messages a worker only while answering the owner";
pub(super) const ONE_PER_WORKER: &str = "this owner message already sent one message to this worker";
/// The owner turn a confirmed held relay records: the owner's own approval, not a chat turn.
const OWNER_CONFIRMED: &str = "owner_confirmed";
pub(super) const HELD: &str ="no owner message covers this; the owner sees it and confirms or cancels it";

// ------------------------------------------------------------ the resume helpers (M1, mitigation b)

/// Move every queue entry that names `session_id` as its match to expired/. `retire_pending` already did this for the
/// entries the ledger knows; this covers one it does not (left by a crash between publish and record, or from an
/// older app). The rename races the hook's claim exactly as `expire` does: whichever wins, the entry is not left
/// queued. Only a regular file is read, never through a link.
pub(super) fn sweep_session_entries(dir: &SessionDir, session_id: &str) -> io::Result<()> {
    let queue = dir.dir("queue");
    let d = match fsx::DirHandle::open(&queue) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for n in d.names()? {
        if n.starts_with('.') || !n.ends_with(".json") {
            continue;
        }
        let p = queue.join(&n);
        let Ok(b) = fsx::read_nofollow_capped(&p, 65_536) else { continue };
        let names_session = serde_json::from_slice::<Value>(&b).ok().and_then(|v| v.get("match").and_then(|m| m.get("session")).and_then(Value::as_str).map(str::to_string));
        if names_session.as_deref() == Some(session_id) {
            match fs::rename(&p, dir.dir("expired").join(&n)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {} // the hook claimed it first
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

/// Remove the hook's core-worker marker from a session dir. Absent is fine; anything else that will not go refuses.
pub(super) fn clear_core_marker(root: &Path) -> io::Result<()> {
    match fs::remove_file(root.join(CORE_MARKER)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether the hook marked this session a core worker (any marker file, trusted or not: the safe answer for M2).
pub(super) fn core_marker_present(root: &Path) -> bool {
    fs::symlink_metadata(root.join(CORE_MARKER)).is_ok()
}
