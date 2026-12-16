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

/// The last sandbox apply or recovery that did not end applied, in the app data folder (bhishma-335 N5).
const LAST_APPLY: &str = "sandbox-last-apply.json";
/// An `Applied` is a few hundred bytes (the doctor's lines are capped); anything larger is not one.
const LAST_APPLY_CAP: u64 = 64 * 1024;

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
        self.sandbox_keep_last(&r);
        Some(r)
    }

    /// bhishma-335 N5: an apply or recovery that did not end applied is kept in the app data folder, so after a relaunch
    /// Setup and Settings still read it (never On from the plan alone). One that ends applied clears it. Best effort: a
    /// failed write leaves the in-session reading, which the UI holds anyway.
    fn sandbox_keep_last(&self, r: &Applied) {
        let path = self.data.join(LAST_APPLY);
        if r.outcome == "applied" {
            let _ = std::fs::remove_file(path);
        } else if let Ok(bytes) = serde_json::to_vec(r) {
            let _ = crate::control::fsx::write_atomic(&self.data, LAST_APPLY, &bytes);
        }
    }

    /// The kept result, if there is one: a regular file, no link, capped, and a JSON object (the UI parses its fields).
    fn sandbox_last(&self) -> Option<serde_json::Value> {
        let bytes = crate::control::fsx::read_nofollow_capped(&self.data.join(LAST_APPLY), LAST_APPLY_CAP).ok()?;
        serde_json::from_slice::<serde_json::Value>(&bytes).ok().filter(serde_json::Value::is_object)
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
        // Keep the slot for the preview and journal read, so an Apply cannot publish and roll back between them.
        // Recovery also needs the engine exclusion, in the same order as Apply, and never waits for it.
        let slot = self.consents.begin(sandbox::ID).ok();
        let recovered = slot.as_ref().and_then(|_| {
            let _excl = match self.engine_excl.try_write() {
                Ok(g) => g,
                Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => return None,
            };
            self.sandbox_recover()
        });
        let mut out = match self.sandbox_offer(include_sandbox, project_id) {
            Offer::Plan(p) => json!({ "schema": sandbox::SCHEMA, "plan": p.plan, "busy": slot.is_none() || self.sandbox_busy() }),
            Offer::Manual(code) => json!({ "schema": sandbox::SCHEMA, "manual": code }),
        };
        if let Some(r) = recovered {
            out["recovered"] = serde_json::to_value(r).map_err(|e| fail("internal", e))?;
        }
        // Without the slot, presence is useful evidence but absence cannot confirm the preview is settled.
        let pending = sandbox::recovery_pending(&self.data).filter(|pending| *pending || slot.is_some());
        out["recovery_pending"] = json!(pending);
        if slot.is_some() && pending == Some(true)
            && let Some(guard_only) = sandbox::pending_recovery_guard_only(&self.data)
        {
            out["recovery_guard_only"] = json!(guard_only);
        }
        if let Some(last) = self.sandbox_last() {
            out["last_apply"] = last;
        }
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
        self.sandbox_keep_last(&r);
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
