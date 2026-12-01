//! "Ask the Lead" (ADR-13, option C): one headless `claude -p --resume <lead_sid>` turn per question, the framed
//! question on stdin, the reply read from stream-json.
//!
//! This file holds everything that does not need the app: the ask frame and its sanitiser, the ULID, the Lead's
//! generated `--settings` (guard hooks plus `//abs` deny rules), the `system/init` scan, and the process driver.
//! `desktop/lead.rs` wires it to the ledger, the bus and the three commands.

use std::fmt;

use super::{nonce, time};
use crate::crew::redact::Redactor;
use crate::ids;

pub use super::lead_settings::{deny_rules, deny_rules_iso, deny_rules_with, settings, settings_iso, settings_no_hooks, settings_no_hooks_iso, settings_no_hooks_with, settings_with};

/// Ask text length, in chars (ADR-13 Decision 3). Same bound as a worker message.
pub const MAX_TEXT: usize = super::service::MAX_TEXT;

/// Why an ask did not run. `code` is what the UI sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeadError {
    /// A field failed validation; the text says which.
    Invalid(String),
    /// The run is not one this app launched or resumed (S3 shows the input disabled).
    ReadOnly(&'static str),
    Busy,
    /// The app already runs `MAX_TURNS` Director-General turns (ADR-15 2.3).
    TurnsFull,
    /// No Lead is spawned without the Vajra guard (ADR-13 2a). The text says which precondition failed.
    GuardMissing(String),
    /// The doctor passes but doesn't report the OS sandbox with its denyWrite on the app dir as active (AC-3.4.10). Same
    /// code as `GuardMissing`, plus `action: "enable_sandbox"` so the window offers the reviewed settings change.
    SandboxOff,
    /// vajra-doctor itself fails (for example the hooks aren't registered yet). Same code, `reason: "doctor_failed"`, so
    /// the window can name the setup step rather than show free text.
    DoctorFailed,
    ClaudeNotFound,
    NoInit,
    ToolsMismatch,
    ModeMismatch,
    Timeout,
    Cancelled,
    /// The app is quitting: no new ask starts.
    ShuttingDown,
    /// The run's folder is not a project (FG-02c, decision Q1): nothing is created silently. The folder goes in its own
    /// field (`path`) with the `add_project` action, never in the detail text.
    NotAProject(String),
    ProjectArchived,
    /// The run's project record is gone from the store.
    ProjectMissing,
    /// The app's projects folder was refused at open (a symbolic link, not a folder; #106 review): what is wrong, what to
    /// do (the fix names the path), and the path in its own field. Nothing that needs the store can run until it is fixed.
    ProjectsUnavailable { detail: String, fix: String, path: String },
    /// A receipt-wrapped action aimed at an older conversation (FG-02c, decision Q2): the Director-General is at this
    /// generation now.
    StaleGeneration(u32),
    Io(String),
}

impl LeadError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "invalid_args",
            Self::ReadOnly(_) => "read_only",
            Self::Busy => "lead_busy",
            Self::TurnsFull => "turns_full",
            Self::GuardMissing(_) | Self::SandboxOff | Self::DoctorFailed => "lead_guard_missing",
            Self::ClaudeNotFound => "claude_not_found",
            Self::NoInit => "lead_no_init",
            Self::ToolsMismatch => "lead_tools_mismatch",
            Self::ModeMismatch => "lead_mode_mismatch",
            Self::Timeout => "lead_timeout",
            Self::Cancelled => "cancelled",
            Self::ShuttingDown => "shutting_down",
            Self::NotAProject(_) => "not_a_project",
            Self::ProjectArchived => "project_archived",
            Self::ProjectMissing => "project_missing",
            Self::ProjectsUnavailable { .. } => "projects_unavailable",
            Self::StaleGeneration(_) => "stale_generation",
            Self::Io(_) => "io_error",
        }
    }

    /// The detail shown next to the code. Never a path: an I/O error text can carry one.
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Invalid(d) | Self::GuardMissing(d) => Some(d.clone()),
            Self::ReadOnly(d) => Some((*d).to_string()),
            Self::SandboxOff => Some(SANDBOX_NEEDED.into()),
            Self::DoctorFailed => Some(DOCTOR_FAILED.into()),
            Self::TurnsFull => Some("Two Director-General turns are running, the most the app runs at once. Ask again when one finishes.".into()),
            Self::NotAProject(_) => Some(NOT_A_PROJECT.into()),
            Self::ProjectArchived => Some(PROJECT_ARCHIVED.into()),
            Self::ProjectMissing => Some(PROJECT_MISSING.into()),
            Self::ProjectsUnavailable { detail, .. } => Some(detail.clone()),
            Self::StaleGeneration(_) => Some(STALE_CONVERSATION.into()),
            _ => None,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        if let Self::NotAProject(path) = self {
            return not_a_project_json(path);
        }
        if let Self::ProjectsUnavailable { detail, fix, path } = self {
            return serde_json::json!({"error": self.code(), "detail": detail, "fix": fix, "path": path});
        }
        // Typed reasons, so the window maps them to a setup step instead of reading the detail text.
        if let Self::SandboxOff = self {
            return serde_json::json!({"error": self.code(), "reason": "sandbox_off", "detail": SANDBOX_NEEDED, "action": "enable_sandbox"});
        }
        if let Self::DoctorFailed = self {
            return serde_json::json!({"error": self.code(), "reason": "doctor_failed", "detail": DOCTOR_FAILED});
        }
        if let Self::StaleGeneration(g) = self {
            return serde_json::json!({"error": self.code(), "detail": STALE_CONVERSATION, "current_generation": g});
        }
        match self.detail() {
            Some(d) => serde_json::json!({"error": self.code(), "detail": d}),
            None => serde_json::json!({"error": self.code()}),
        }
    }
}

/// What the human sees when the doctor doesn't report the OS sandbox (with its denyWrite on the app dir) as active. One
/// line: why, and what to do. The window puts a "Turn on the sandbox" action beside it (AC-3.4.10); `/sandbox` alone
/// doesn't add the denyWrite, so the line doesn't send the user there.
pub const SANDBOX_NEEDED: &str = "The Director-General needs the safety sandbox: a local setting that keeps agents out of files outside your project, including this app's data. Turn it on in Setup, then ask again.";
pub const DOCTOR_FAILED: &str = "Vajra's setup isn't finished, so the Director-General can't start yet. Finish the steps in Setup, then ask again.";
pub const NOT_A_PROJECT: &str = "This folder is not a project. Add it as a project first.";
pub const PROJECT_ARCHIVED: &str = "This project is archived. Restore it to use it again.";
pub const PROJECT_MISSING: &str = "This project is no longer in the app's project list.";
pub const STALE_CONVERSATION: &str = "The Director-General started a new conversation since you looked. Refresh and try again.";

/// `not_a_project` with the one-click action the UI offers (decision Q1, a UX default the owner can flip).
pub fn not_a_project_json(path: &str) -> serde_json::Value {
    serde_json::json!({"error": "not_a_project", "detail": NOT_A_PROJECT, "action": "add_project", "path": path})
}

impl fmt::Display for LeadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code())?;
        if let Some(d) = self.detail() {
            write!(f, ": {d}")?;
        }
        Ok(())
    }
}

impl std::error::Error for LeadError {}

impl From<std::io::Error> for LeadError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.kind().to_string())
    }
}

// ------------------------------------------------------------ ask id

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// `^[0-9A-HJKMNP-TV-Z]{26}$`: the only shape an ask id may have in the frame header.
pub fn valid_ulid(s: &str) -> bool {
    s.len() == 26 && s.bytes().all(|b| CROCKFORD.contains(&b))
}

/// A ULID: 48 bits of milliseconds, 80 random bits, Crockford base32 (time-ordered like an action id).
pub fn new_ulid(now: std::time::SystemTime) -> std::io::Result<String> {
    ulid_from(time::unix_ms(now), &nonce::random_hex(10)?)
}

fn ulid_from(ms: u64, rand_hex: &str) -> std::io::Result<String> {
    let mut v: u128 = (u128::from(ms) & 0xFFFF_FFFF_FFFF) << 80;
    for (i, c) in rand_hex.bytes().take(20).enumerate() {
        let d = (c as char).to_digit(16).ok_or_else(|| std::io::Error::other("hex"))?;
        v |= u128::from(d) << (76 - 4 * i);
    }
    // 26 base32 digits hold 130 bits; the top digit carries only 3.
    Ok((0..26).rev().map(|i| CROCKFORD[((v >> (5 * i)) & 31) as usize] as char).collect())
}

// ------------------------------------------------------------ framing

/// Text after the header is dropped from: C0 and C1 controls except `\n` and `\t` (so ESC, DEL, `\r` and NUL go),
/// bidi overrides and isolates, the line and paragraph separators, and zero-width and byte-order-mark characters.
fn drop_char(c: char) -> bool {
    if c == '\n' || c == '\t' {
        return false;
    }
    c.is_control() || invisible(c)
}

/// Characters that render as nothing (or reorder what is around them) but that a model still reads: bidi marks,
/// overrides and isolates, zero-width and line/paragraph separators, the soft hyphen, fillers, variation selectors,
/// interlinear annotation marks, and the tag block (U+E0000..E0FFF, which spells ASCII invisibly).
pub fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
        | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
        | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0000}'..='\u{E0FFF}')
}

/// The ask text as it will be framed, ledgered and shown: controls gone, the steering nonce redacted.
///
/// The nonce is redacted twice. First on the raw text, where the redactor matches through escape sequences and
/// invisible characters (an ESC sequence inside the nonce must not survive as visible `[0m`). Then again after the
/// controls are dropped, because dropping a plain control byte can join the halves of a nonce it had split.
pub fn sanitise(text: &str, red: &Redactor) -> String {
    let kept: String = red.redact(text.to_string()).chars().filter(|c| !drop_char(*c)).collect();
    red.redact(kept)
}

/// The fixed first line of every Lead turn. It carries no ids: the ask and run ids are in the ledger, and nothing reads them
/// back from the model's context, so a changing id here was ~25 tokens of Vajra text per turn that told the model nothing.
/// Being one constant, it is also the same bytes on every turn. It must start with `[` (never `/`, see `frame`), and keep the
/// `[Vajra Desktop: question from the human` prefix, which `strip_header` in `desktop/lead.rs` uses to hide it in the transcript
/// (and which transcripts written by older headers also match).
pub(crate) const HEADER: &str = "[Vajra Desktop: question from the human. Answer with the read and control tools only.]\n";

/// The exact stdin body of one Lead turn: a fixed header line, then the sanitised text. The field is private and
/// the spawn function takes only this type, so no code path can write a raw `&str` to the Lead's stdin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FramedAsk {
    body: String,
    header_len: usize,
}

impl FramedAsk {
    pub fn as_bytes(&self) -> &[u8] {
        self.body.as_bytes()
    }

    /// The fixed first line, newline included.
    pub fn header(&self) -> &str {
        &self.body[..self.header_len]
    }

    /// The sanitised question after the header.
    pub fn text(&self) -> &str {
        &self.body[self.header_len..]
    }
}

/// Frame one question. Both header fields are checked before formatting, so neither can hold a newline or `/`, and
/// the first line is always the fixed header. The header is never trimmed and the text is never moved up to line 1:
/// the spike showed a stdin body whose first byte is `/` runs as a CLI slash command, so this frame is the defence.
pub fn frame(ask_id: &str, run_id: &str, text: &str, red: &Redactor) -> Result<FramedAsk, LeadError> {
    if !valid_ulid(ask_id) {
        return Err(LeadError::Invalid("ask_id: must be a ULID".into()));
    }
    if !ids::valid_run_id(run_id) {
        return Err(LeadError::Invalid("run_id: must be YYYYMMDD-HHMM".into()));
    }
    frame_for_project(ask_id, text, red)
}

/// `frame` for a project's Director-General asked with no run (M6). The body is exactly what `frame` builds: the fixed
/// header never names a run, so only the run id check is left out.
pub fn frame_for_project(ask_id: &str, text: &str, red: &Redactor) -> Result<FramedAsk, LeadError> {
    if !valid_ulid(ask_id) {
        return Err(LeadError::Invalid("ask_id: must be a ULID".into()));
    }
    let n = text.chars().count();
    if n == 0 || n > MAX_TEXT {
        return Err(LeadError::Invalid(format!("text: must be 1..={MAX_TEXT} chars")));
    }
    let clean = sanitise(text, red);
    if clean.trim().is_empty() {
        return Err(LeadError::Invalid("text: must not be empty".into()));
    }
    Ok(FramedAsk { body: format!("{HEADER}{clean}"), header_len: HEADER.len() })
}

#[cfg(test)]
#[path = "lead_tests.rs"]
mod tests;
