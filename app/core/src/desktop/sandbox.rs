//! Turn on the OS sandbox from the app (AC-3.4.10): `sandbox_plan`, `sandbox_consent`, `sandbox_apply`. Main window
//! only (the app manifest and the main window's capability), never an MCP tool or a control message.
//!
//! The same consent the one-click installs use: a click mints a single-use token bound to this change's plan hash;
//! apply recomputes the plan, spends the token on it and refuses if the file moved since the user looked. Apply holds
//! the engine exclusion, so no run launches and no terminal opens meanwhile, and refuses while anything is live.

use serde_json::json;

use super::{App, Res, fail};
use crate::lock;
use crate::providers::install::consent::ConsentError;
use crate::providers::install::engine::flow::campaign_open;
use crate::providers::install::sandbox::{self, Doctor, Offer};
use crate::vajra::bridge::Request;

impl App {
    /// What counts as live for a settings change: an active run, a live session (but a Setup one), a Director-General
    /// ask, an open campaign or a user terminal. The one-click engine install's rule, plus the Director-General.
    fn sandbox_busy(&self) -> bool {
        self.active_run_count() > 0 || self.sup.any_running_besides_setup() || !lock(&self.lead.active).is_empty() || campaign_open(&self.home) || self.terminals_live()
    }

    /// `sandbox_plan` (`vajra.sandbox_plan/1`): the exact change to Claude Code's user settings, or why it can't be
    /// offered (`manual`). Read only. `busy` says whether apply would refuse right now.
    pub fn sandbox_plan(&self) -> Res {
        Ok(match sandbox::plan(&self.home) {
            Offer::Plan(p) => json!({ "schema": sandbox::SCHEMA, "plan": p.plan, "busy": self.sandbox_busy() }),
            Offer::Manual(code) => json!({ "schema": sandbox::SCHEMA, "manual": code }),
        })
    }

    /// `sandbox_consent`: the user clicked Apply on the plan whose hash is `hash`. A single-use token, two minutes.
    pub fn sandbox_consent(&self, hash: &str) -> Res {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(fail("bad_hash", "a plan hash is 64 hex digits"));
        }
        Ok(json!({ "token": self.consents.mint(sandbox::ID, hash, std::time::Instant::now()) }))
    }

    /// `sandbox_apply`: re-plan, spend `token` on that plan's hash, then back up, write atomically, run the doctor and
    /// roll back unless it reports the rule active. Audited with the outcome only.
    pub fn sandbox_apply(&self, token: &str) -> Res {
        let _running = self.consents.begin(sandbox::ID).map_err(|e| fail(e.code(), "the sandbox change is already being applied"))?;
        let _excl = match self.engine_excl.try_write() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err(fail("sandbox_in_use", "a run, a terminal or an install is starting")),
        };
        let prep = match sandbox::plan(&self.home) {
            Offer::Plan(p) => p,
            Offer::Manual(code) => {
                // The token is spent either way.
                let _ = self.consents.take(token, sandbox::ID, "", std::time::Instant::now());
                return Err(fail(code, "the sandbox change can't be applied"));
            }
        };
        self.consents
            .take(token, sandbox::ID, &prep.plan.hash, std::time::Instant::now())
            .map_err(|e: ConsentError| fail(e.code(), "approve the change again: it was not approved, was used, or the settings file changed"))?;
        if self.sandbox_busy() {
            return Err(fail("sandbox_in_use", "close every run, session and terminal, then apply again"));
        }
        let now = crate::control::time::unix_ms(std::time::SystemTime::now());
        let doctor = || self.sandbox_doctor();
        let r = sandbox::apply(&self.home, &self.data, &prep, now, &doctor);
        // The Director-General reads the doctor again on its next ask.
        self.lead.forget_doctor();
        let reason = format!("sandbox-settings outcome={} changes={}{}", r.outcome, prep.plan.changes.len(), r.reason.map(|x| format!(" reason={x}")).unwrap_or_default());
        let _ = crate::control::audit::append_line(&self.claude.join("vajra/audit.log"), if r.outcome == "applied" { "ALLOW" } else { "DENY" }, &reason, std::time::SystemTime::now());
        serde_json::to_value(r).map_err(|e| fail("internal", e))
    }

    /// Run `vajra-doctor.sh` and read its verdict on the rule.
    fn sandbox_doctor(&self) -> Doctor {
        match self.bridge.run(&Request::Doctor) {
            Ok(o) => Doctor::read(&o.stdout, o.exit()),
            Err(_) => Doctor::default(),
        }
    }
}
