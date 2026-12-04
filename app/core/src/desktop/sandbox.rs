//! Turn on the OS sandbox and register the guard hooks from the app (AC-3.4.10): `sandbox_plan`, `sandbox_consent`,
//! `sandbox_apply`. Main window only (the app manifest and the main window's capability), never an MCP tool or a
//! control message.
//!
//! The same consent the one-click installs use: a click mints a single-use token bound to this change's plan hash;
//! apply recomputes the plan, spends the token on it and refuses if the file moved since the user looked. Apply holds
//! the engine exclusion, so no run launches and no terminal opens meanwhile, and refuses while anything is live. An
//! apply a crash cut short is finished first, on the next plan or apply, under the same in-flight slot.

use serde_json::json;

use super::{App, Res, fail};
use crate::lock;
use crate::providers::install::consent::ConsentError;
use crate::providers::install::engine::flow::campaign_open;
use crate::providers::install::sandbox::{self, Applied, Doctor, Offer, Pinned};
use crate::vajra::bridge::Request;

impl App {
    /// What counts as live for a settings change: an active run, a live session (but a Setup one), a Director-General
    /// ask, an open campaign or a user terminal. The one-click engine install's rule, plus the Director-General.
    fn sandbox_busy(&self) -> bool {
        self.active_run_count() > 0 || self.sup.any_running_besides_setup() || !lock(&self.lead.active).is_empty() || campaign_open(&self.home) || self.terminals_live()
    }

    /// Finish a crashed apply, if there is one; the caller holds the in-flight slot and the engine exclusion. Its
    /// restore writes the settings file, so like an apply it runs only while nothing is live (bhishma-327 L4); a busy
    /// moment leaves the journal for a later plan or apply. Audited like an apply.
    fn sandbox_recover(&self) -> Option<Applied> {
        if self.sandbox_busy() {
            return None;
        }
        let doctor = || self.sandbox_doctor();
        let r = sandbox::recover_for_project(&self.home, &self.data, &doctor, &|id| self.check_setup_project_hooks(id))?;
        self.lead.forget_doctor();
        self.sandbox_audit(&r, None);
        Some(r)
    }

    fn sandbox_audit(&self, r: &Applied, prep: Option<&sandbox::Prepared>) {
        let what = prep.map(|p| format!(" blocks={} changes={}", if p.plan.blocks.is_empty() { "none".into() } else { p.plan.blocks.join(",") }, p.plan.changes.len())).unwrap_or_default();
        let reason = format!("sandbox-settings outcome={}{what}{}", r.outcome, r.reason.map(|x| format!(" reason={x}")).unwrap_or_default());
        let _ = crate::control::audit::append_line(&self.claude.join("vajra/audit.log"), if r.outcome == "applied" { "ALLOW" } else { "DENY" }, &reason, std::time::SystemTime::now());
    }

    /// `sandbox_plan` (`vajra.sandbox_plan/1`): the exact change to Claude Code's user settings, both blocks, or why it
    /// can't be offered (`manual`). `busy` says whether apply would refuse right now; `recovered` is how a crashed apply
    /// was just finished. Read only, but for that recovery.
    pub fn sandbox_plan(&self) -> Res {
        self.sandbox_plan_mode(true, None)
    }

    pub fn sandbox_plan_mode(&self, include_sandbox: bool, project_id: Option<&str>) -> Res {
        // Recovery only with the in-flight slot AND the engine exclusion, so no run launches and no terminal opens
        // while it may write the settings file (bhishma-327 L4). Either held elsewhere: try again next plan.
        let (recovered, recovery_pending) = self.consents.begin(sandbox::ID).ok().and_then(|_slot| {
            let _excl = match self.engine_excl.try_write() {
                Ok(g) => g,
                Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => return None,
            };
            let recovered = self.sandbox_recover();
            Some((recovered, sandbox::recovery_pending(&self.data)))
        }).unwrap_or_default();
        // Without the slot, presence is useful evidence but absence is not a completed recovery verdict.
        let pending_before_preview = recovery_pending.or_else(|| sandbox::recovery_pending(&self.data).filter(|pending| *pending));
        let mut out = match self.sandbox_offer(include_sandbox, project_id) {
            Offer::Plan(p) => json!({ "schema": sandbox::SCHEMA, "plan": p.plan, "busy": self.sandbox_busy() }),
            Offer::Manual(code) => json!({ "schema": sandbox::SCHEMA, "manual": code }),
        };
        if let Some(r) = recovered {
            out["recovered"] = serde_json::to_value(r).map_err(|e| fail("internal", e))?;
        }
        // A write may publish while the preview reads settings. Its journal precedes the write.
        let pending_after_preview = sandbox::recovery_pending(&self.data);
        let pending = match (pending_before_preview, pending_after_preview) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        };
        out["recovery_pending"] = json!(pending);
        Ok(out)
    }

    /// `sandbox_consent`: the user clicked Apply on the plan whose hash is `hash`. A single-use token, two minutes.
    pub fn sandbox_consent(&self, hash: &str) -> Res {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(fail("bad_hash", "a plan hash is 64 hex digits"));
        }
        Ok(json!({ "token": self.consents.mint(sandbox::ID, hash, std::time::Instant::now()) }))
    }

    /// `sandbox_apply`: re-plan, spend `token` on that plan's hash, then back up, journal, write atomically, run the
    /// doctor and roll back unless it confirms every block the plan changed. Audited with the outcome only.
    pub fn sandbox_apply(&self, token: &str) -> Res {
        self.sandbox_apply_mode(token, true, None)
    }

    fn sandbox_offer(&self, include_sandbox: bool, project_id: Option<&str>) -> Offer {
        sandbox::plan_for_project(&self.home, &self.data, &Pinned::BUILT, include_sandbox, project_id,
            &|id| self.check_setup_project_hooks(id))
    }

    pub fn sandbox_apply_mode(&self, token: &str, include_sandbox: bool, project_id: Option<&str>) -> Res {
        let _running = self.consents.begin(sandbox::ID).map_err(|e| fail(e.code(), "the sandbox change is already being applied"))?;
        let _excl = match self.engine_excl.try_write() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err(fail("sandbox_in_use", "a run, a terminal or an install is starting")),
        };
        // A crashed apply is finished first; if that changed the file, the consent below no longer matches.
        let blocked_recovery = match self.sandbox_recover().and_then(|r| r.reason) {
            Some("doctor_interrupted") => Some(("doctor_interrupted", "the interrupted change still needs a completed engine self-check")),
            Some("journal_unreadable") => Some(("journal_unreadable", "the recovery journal is unreadable")),
            _ => None,
        };
        if let Some((code, detail)) = blocked_recovery {
            let _ = self.consents.take(token, sandbox::ID, "", std::time::Instant::now());
            return Err(fail(code, detail));
        }
        let prep = match self.sandbox_offer(include_sandbox, project_id) {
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
        let r = sandbox::apply_for_project(&self.home, &self.data, &prep, now, &doctor,
            &|id| self.check_setup_project_hooks(id));
        // The Director-General reads the doctor again on its next ask.
        self.lead.forget_doctor();
        self.sandbox_audit(&r, Some(&prep));
        serde_json::to_value(r).map_err(|e| fail("internal", e))
    }

    /// Run `vajra-doctor.sh` and read its verdicts on the sandbox rule and the hooks.
    fn sandbox_doctor(&self) -> Doctor {
        match self.bridge.run(&Request::Doctor) {
            Ok(o) => Doctor::from_output(&o),
            Err(_) => Doctor::read("", None),
        }
    }
}
