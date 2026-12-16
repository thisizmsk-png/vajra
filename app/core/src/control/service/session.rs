//! Session lifecycle: start, resume and end a session, its nonce and redactor, the worker list and signals. Several run
//! sessions can be live at once (ADR-15 2.6); every call here names the one it is about.

use super::*;

impl Service {
    // ------------------------------------------------------------ session

    /// Take control of a run session: create its dirs and a fresh nonce. An existing nonce (app restart, or a resume
    /// into the same session) is kept. Other live sessions are untouched.
    pub fn start_session(&mut self, session_id: &str, run_id: &str) -> Result<&str> {
        if !queue::valid_session_id(session_id) {
            return Err(ControlError::InvalidArgs("session_id".into()));
        }
        let dir = SessionDir::create(&self.control_root, session_id)?;
        let n = match nonce::read(&dir.root) {
            Ok(n) => n,
            Err(_) => nonce::rotate(&dir.root)?,
        };
        dir.sweep_temp();
        // bhishma on #308, N2: every nonce this session rotated out, across app restarts, is redacted again.
        for old in nonce::read_retired(&dir.root) {
            self.retire_nonce(old);
        }
        self.seq = self.seq.max(dir.max_seq());
        let s = Session {
            id: session_id.into(),
            run_id: run_id.into(),
            dir,
            nonce: n,
            workers: Vec::new(),
            lead_lines: Vec::new(),
            lead_unreadable: false,
            project: None,
            steerable: false,
            plan_waiting: false,
        };
        self.sessions.insert(session_id.into(), s);
        self.log("control_session_start", &[]);
        Ok(self.nonce(session_id).unwrap_or_default())
    }

    /// The run session was resumed (`claude --resume`): rotate its nonce. Only this session's pending actions retire.
    ///
    /// Every resume path comes here, under the control lock and before the spawn (the resume_run command and the
    /// plan-approval resume both go through `launch_kind` with rotation). The order is bhishma's steer verdict M1:
    /// 1. retire the session's pending actions (queued Run-lead relays expire, held ones are refused);
    /// 2. move any entry still in its queue that names the session to expired (one the ledger no longer knows, left
    ///    by a crash, must not re-mark the resumed Run lead on its first tool call);
    /// 3. remove the hook's core-worker marker, so the resumed Run lead's workflow start is not taken for a nonce echo
    ///    (vajra-1 mitigation b): it was marked by a relay to its previous self;
    /// 4. rotate the nonce.
    ///
    /// A failure at 2 or 3 refuses the resume (the launch does not spawn), so a resume never runs with a marker left.
    pub fn resume_session(&mut self, session_id: &str) -> Result<&str> {
        self.session(session_id)?;
        self.retire_pending(session_id);
        let s = self.sessions.get_mut(session_id).ok_or(ControlError::ControlDisabled)?;
        s.plan_waiting = false;
        let dir = s.dir.clone();
        relay::sweep_session_entries(&dir, session_id)?;
        relay::clear_core_marker(&dir.root)?;
        let s = self.sessions.get_mut(session_id).ok_or(ControlError::ControlDisabled)?;
        // bhishma on #308, N2: the outgoing nonce is written to the session's retired file before the rotation, so a
        // later app restart still knows it. A failed write only loses that redaction (the hook honours no retired
        // nonce), so it is logged, never a refused resume.
        let persisted = s.nonce.is_empty() || nonce::retire(&s.dir.root, &s.nonce).is_ok();
        let old = std::mem::take(&mut s.nonce);
        s.nonce = nonce::rotate(&s.dir.root)?;
        if !persisted {
            self.log("control_retired_nonce_unsaved", &[]);
        }
        // bhishma on #300, L2: the rotated-out nonce is still in the Run lead's transcript (its slash command and every
        // workflow input before the resume). It joins the bounded retired set every redactor read carries.
        if !old.is_empty() {
            self.retire_nonce(old);
        }
        self.log("control_nonce_rotated", &[]);
        Ok(self.nonce(session_id).unwrap_or_default())
    }

    /// The app launched this session's Run lead on the Claude route with the relay framing in its system prompt
    /// (bhishma steer verdict M6, M7). Only such a Run lead can receive a Director-General relay.
    pub fn set_steerable(&mut self, session_id: &str, on: bool) {
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.steerable = on;
        }
    }

    /// Whether a plan of this session's run waits for the owner (M2). The app sets it from its plan inbox on every
    /// worker refresh, and before a live approval.
    pub fn set_plan_waiting(&mut self, session_id: &str, waiting: bool) {
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.plan_waiting = waiting;
        }
    }

    /// Whether this session's Run lead was ever sent a relay: the hook's core-worker marker is on it (M2). A live plan
    /// approval then must not reach it through a fixed turn, which starts the Execute workflow with the same nonce.
    pub fn run_lead_marked(&self, session_id: &str) -> bool {
        self.sessions.get(session_id).is_some_and(|s| relay::core_marker_present(&s.dir.root))
    }

    /// The run session belongs to `project` (ADR-15 2.3): that project's Director-General sees and steers it.
    pub fn set_project(&mut self, session_id: &str, project: &str) -> Result<()> {
        if !crate::ids::valid_project_ref(project) {
            return Err(ControlError::InvalidArgs("project".into()));
        }
        self.sessions.get_mut(session_id).ok_or(ControlError::ControlDisabled)?.project = Some(project.into());
        Ok(())
    }

    /// Install the store check every Director-General call passes first (FG-02c): an archived or missing project's
    /// calls are refused while the project is in that state, live, whatever generation they carry.
    pub fn set_project_gate(&mut self, gate: super::ProjectGate) {
        self.project_gate = Some(gate);
    }

    /// Install the seat defaults and launch checks `propose_run` uses for a proposal with worker picks.
    pub fn set_seat_policy(&mut self, policy: Arc<dyn SeatPolicy>) {
        self.seat_policy = Some(policy);
    }

    /// Let `propose_run` take seats (off in this build until the core route ships).
    pub fn set_seats_enabled(&mut self, on: bool) {
        self.seats_enabled = on;
    }

    /// Seats for the bound Director-General's project: on for every project with the core route, else per project
    /// through the seat policy's Labs switch.
    pub(super) fn seats_for_bound(&self) -> bool {
        self.seats_enabled || self.bound_project.as_ref().zip(self.seat_policy.as_ref()).is_some_and(|((p, _), pol)| pol.seats_on(p))
    }

    /// The project's Director-General is now on conversation `generation`; calls from any other generation are refused.
    pub fn set_generation(&mut self, project: &str, generation: u32) -> Result<()> {
        if !crate::ids::valid_project_ref(project) {
            return Err(ControlError::InvalidArgs("project".into()));
        }
        self.generations.insert(project.into(), generation);
        Ok(())
    }

    /// The live sessions, in no particular order.
    pub fn session_ids(&self) -> Vec<String> {
        self.sessions.keys().cloned().collect()
    }

    /// Whether `session_id` is a live session.
    pub fn has_session(&self, session_id: &str) -> bool {
        self.sessions.contains_key(session_id)
    }

    /// The run ended. Its queued messages will never be delivered; stops stay. Other sessions are untouched.
    pub fn end_session(&mut self, session_id: &str) {
        self.retire_pending(session_id);
        self.sessions.remove(session_id);
    }

    /// This session's queued messages expire and its unconfirmed Lead stops are refused: neither may reach a later
    /// session or the run after a nonce rotation. Confirmed stops stay (only resume_worker clears one).
    pub(super) fn retire_pending(&mut self, session_id: &str) {
        let now = SystemTime::now();
        let mine = |a: &&Action| a.session_id == session_id;
        let ids: Vec<String> = self.pending.values().filter(mine).filter(|a| a.kind.queued_text()).map(|a| a.id.clone()).collect();
        for id in ids {
            self.expire(&id, now, "session_ended");
        }
        let asks: Vec<Action> =
            self.pending.values().filter(mine).filter(|a| a.state == State::AwaitingHumanConfirm).cloned().collect();
        for a in asks {
            if self.record(&a, State::Refused, json!({"reason": "session_ended"}), now).is_ok() {
                self.pending.remove(&a.id);
            }
        }
    }

    /// The nonce for this session's worker brief. Never log or return it in a tool result.
    pub fn nonce(&self, session_id: &str) -> Option<&str> {
        self.sessions.get(session_id).map(|s| s.nonce.as_str())
    }

    /// A redactor for every live session's nonce, and every Claude core worker's steering nonce (#151 review): text
    /// bound for one session never carries another's either, and no queue entry, ledger line or Director-General
    /// reply carries a core worker's.
    pub fn redactor(&self) -> Redactor {
        let mut r = Redactor::default();
        for n in self.sessions.values().map(|s| &s.nonce).chain(self.core_dirs.values()).chain(self.retired_nonces.iter()) {
            r.add(Some(n));
        }
        r
    }

    /// Discovery's view of one session's workers. A worker that is no longer live has its queued messages expired
    /// here, the one production path that learns of completion (AC-3.2.5); it is idempotent, so every refresh may
    /// repeat it. Workers of a session that is not live are dropped.
    pub fn set_workers(&mut self, session_id: &str, workers: Vec<WorkerInfo>) {
        let finished: Vec<String> = workers.iter().filter(|w| !w.live).map(|w| w.key().to_string()).collect();
        let Some(s) = self.sessions.get_mut(session_id) else { return };
        s.workers = workers;
        for k in finished {
            self.worker_finished(&k);
        }
    }

    /// Discovery's view of one session's Run lead: its newest transcript lines. Ignored for a session that is not live.
    pub fn set_run_lead(&mut self, session_id: &str, lines: Vec<String>) {
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.lead_lines = lines;
            s.lead_unreadable = false;
        }
    }

    /// This session's Run lead thread cannot be read by the app (a Codex run): inspect reports it unavailable.
    pub fn set_run_lead_unreadable(&mut self, session_id: &str) {
        if let Some(s) = self.sessions.get_mut(session_id) {
            s.lead_lines.clear();
            s.lead_unreadable = true;
        }
    }

    /// What the crew tree overlays for one session: a worker with a stop in force (its stop file exists; a resume
    /// removes it) or a queued, not yet delivered message or redirect. Keyed by the worker key (agent id).
    pub fn signals(&self, session_id: &str) -> crate::crew::tree::Signals {
        let mut sig = crate::crew::tree::Signals::default();
        let Some(sess) = self.sessions.get(session_id) else { return sig };
        for w in &sess.workers {
            if fs::symlink_metadata(sess.dir.stop_path(w.key())).is_ok() {
                sig.stopped.insert(w.key().to_string());
            }
        }
        for a in self.pending.values() {
            if a.kind.queued_text() && a.state == State::Queued && a.session_id == session_id {
                sig.message_pending.insert(a.worker.clone());
            }
        }
        sig
    }

    /// The worker's transcript ended: its queued messages expire now so they
    /// are never applied later to a different worker. Its stop stays.
    pub fn worker_finished(&mut self, key: &str) {
        let now = SystemTime::now();
        let ids: Vec<String> = self
            .pending
            .values()
            .filter(|a| a.worker == key && a.kind.queued_text())
            .map(|a| a.id.clone())
            .collect();
        for id in ids {
            self.expire(&id, now, "worker_finished");
        }
        for s in self.sessions.values_mut() {
            for w in s.workers.iter_mut().filter(|w| w.key() == key) {
                w.live = false;
            }
        }
    }
}
