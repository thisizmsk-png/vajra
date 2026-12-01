//! Runs that wait on the human at their own terminal (P-01), and Director-General stop requests that wait on the
//! human's confirm (P-03).
//!
//! A classic run is an interactive Claude Code session in a PTY. When Claude Code stops at one of its own prompts
//! (whether to trust the folder, or whether to allow a command or an edit), nothing moves until a person answers it in
//! that terminal. `waiting_prompt` reads the newest lines of the run's terminal stream (already stripped of escape codes
//! and redacted by the supervisor) and says which kind of prompt it is. The inbox item it raises carries only that kind,
//! a fixed title the core writes, and ids: no terminal text ever reaches it (AC-5.1.6). A run that prints prompt-shaped
//! text can at most raise an item that opens its own Raw output; it cannot answer anything, because answering takes the
//! human's Take over click and the human's own keys.
//!
//! `run_input` is the only way keys reach a run's terminal, and the supervisor refuses it unless the human turned Take
//! over on for that stream. Both commands are registered for the main window only.

use serde_json::{Value, json};

use super::{App, Res, fail, invalid, lock};
use crate::bus;

/// Bytes of a run's newest terminal output read to decide whether it waits on a prompt.
const RECENT_BYTES: usize = 8 * 1024;
/// The prompt's choices must be among the newest non-empty lines: a prompt that has scrolled away was answered.
const CHOICE_WINDOW: usize = 8;
/// The question must sit just above its choices.
const QUESTION_WINDOW: usize = 16;
/// Most bytes one `run_input` call carries (a paste of an answer, never a file).
pub(super) const INPUT_MAX: usize = 4 * 1024;

/// Builds one inbox item's common fields `(id, kind, seen key, run folder)` and returns its first-seen time with them.
pub(super) type ItemBase<'a> = dyn FnMut(&str, &str, String, Option<&std::path::Path>) -> (i64, Value) + 'a;

/// Which of Claude Code's own prompts a run's terminal stopped at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    /// Whether to trust the files in the run's folder (the first run in a folder).
    FolderTrust,
    /// Whether to allow a command, an edit or another tool call.
    Permission,
}

impl PromptKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FolderTrust => "folder_trust",
            Self::Permission => "permission",
        }
    }
}

/// A numbered first choice the way Claude Code draws it: `1. Yes`, with an optional pointer or box border in front.
fn is_first_choice(line: &str) -> bool {
    let t = line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '❯' | '>' | '›' | '▶' | '*'));
    t.strip_prefix("1.").is_some_and(|rest| rest.trim_start().to_ascii_lowercase().starts_with("yes"))
}

/// A line that is still part of an open prompt below its first choice: another numbered choice, a box border, or the
/// key hint. Anything else means the run printed on, so the prompt was answered.
fn is_prompt_tail(line: &str) -> bool {
    let t = line.trim_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '❯' | '>' | '›' | '▶' | '*'));
    let numbered = t.split_once('.').is_some_and(|(n, _)| !n.is_empty() && n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit()));
    let border = !t.is_empty() && t.chars().all(|c| matches!(c, '─' | '╭' | '╮' | '╰' | '╯' | '-' | '='));
    numbered || border || t.is_empty() || t.to_ascii_lowercase().contains("esc")
}

fn is_question(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l.contains("do you want to") || l.contains("do you trust") || l.contains("trust this folder") || l.contains("one you trust")
}

fn is_trust(line: &str) -> bool {
    line.to_ascii_lowercase().contains("trust")
}

/// Whether these terminal lines (oldest first) end on a Claude Code prompt, and which kind. The choices must be the
/// newest lines and the question just above them, so output that merely quotes a prompt and runs on is not one.
pub fn waiting_prompt<S: AsRef<str>>(lines: &[S]) -> Option<PromptKind> {
    let shown: Vec<&str> = lines.iter().map(AsRef::as_ref).filter(|l| !l.trim().is_empty()).collect();
    let n = shown.len();
    let choice = (n.saturating_sub(CHOICE_WINDOW)..n).rev().find(|&i| is_first_choice(shown[i]))?;
    if !shown[choice + 1..].iter().all(|l| is_prompt_tail(l)) {
        return None;
    }
    let from = choice.saturating_sub(QUESTION_WINDOW);
    let question = (from..choice).rev().find(|&i| is_question(shown[i]))?;
    let trust = shown[question..=choice].iter().any(|l| is_trust(l)) || shown.get(choice + 1).is_some_and(|l| is_trust(l));
    Some(if trust { PromptKind::FolderTrust } else { PromptKind::Permission })
}

/// What a paste sends to a run's terminal (bhishma-331 L1): the clipboard's text with every control character dropped
/// except tab and newline (so no ESC, no CSI in either form, no Ctrl key and no carriage return that would submit a
/// line), wrapped in the terminal's bracketed-paste markers so Claude Code takes it as pasted text. `None` when nothing
/// is left to send.
pub fn paste_bytes(text: &str) -> Option<String> {
    let clean: String = text.chars().filter(|&c| c == '\t' || c == '\n' || !c.is_control()).collect();
    if clean.is_empty() {
        return None;
    }
    Some(format!("\x1b[200~{clean}\x1b[201~"))
}

impl App {
    /// The runs this app started that are live and stopped at a Claude Code prompt: `(stream, run, kind)`.
    pub(super) fn prompt_waits(&self) -> Vec<(String, super::Run, PromptKind)> {
        let runs = lock(&self.runs).clone();
        let mut out: Vec<(String, super::Run, PromptKind)> = runs
            .into_iter()
            .filter(|(s, _)| self.sup.is_running(s).unwrap_or(false))
            .filter_map(|(s, r)| {
                let recent = self.bus.recent(&s, RECENT_BYTES);
                let texts: Vec<&str> = recent.iter().map(|l| &*l.text).collect();
                waiting_prompt(&texts).map(|k| (s, r, k))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Keys the human typed into a run's terminal after Take over. Only a run stream this app started, only text, at
    /// most `INPUT_MAX` bytes, and the supervisor refuses it unless Take over is on for that stream. A `paste` is the
    /// clipboard's text: it goes through `paste_bytes`, so it arrives as one bracketed paste and never as keys.
    pub fn run_input(&self, stream: &str, data: &str, paste: bool) -> Res {
        if !stream.starts_with("run-") || !bus::valid_stream_id(stream) || !lock(&self.runs).contains_key(stream) {
            return Err(invalid("stream", "not a run this app started"));
        }
        if data.is_empty() || data.len() > INPUT_MAX {
            return Err(invalid("data", "between 1 byte and 4 KiB of keys"));
        }
        let bytes = if paste {
            paste_bytes(data).ok_or_else(|| invalid("data", "a paste with no text in it"))?
        } else {
            data.to_string()
        };
        self.sup.write(stream, bytes.as_bytes()).map_err(|e| fail("session_error", e))?;
        Ok(json!({"stream": stream, "bytes": bytes.len()}))
    }

    /// Turns Take over off for every session (bhishma-331 L2). Called when the main window's page loads, so a reload,
    /// which forgets which terminal the human had taken over, never leaves one taking keys behind their back.
    pub fn release_take_overs(&self) -> usize {
        self.sup.release_take_overs()
    }

    /// Inbox items for runs stopped at a prompt (`prompt:<run>`) and for the Director-General's stop requests that
    /// wait on the human (`stop:<action id>`). Every text field is the core's own words or a cleaned, capped name;
    /// nothing is copied from a terminal. `base(id, kind, key, cwd)` places and dates an item like the others.
    pub(super) fn control_waits(&self, base: &mut ItemBase<'_>) -> Vec<(i64, String, Value)> {
        let mut items = Vec::new();
        for (stream, r, kind) in self.prompt_waits() {
            let id = format!("prompt:{}", r.run_id);
            let (first, mut v) = base(&id, "prompt", format!("{id}@{}", kind.as_str()), Some(&r.cwd));
            v["campaign"] = json!(r.campaign);
            v["run_id"] = json!(r.run_id);
            v["stream"] = json!(stream);
            v["prompt"] = json!(kind.as_str());
            v["source"] = json!("the run's terminal");
            v["title"] = json!(match kind {
                PromptKind::FolderTrust => "A run is waiting: Claude Code asks whether to trust its folder",
                PromptKind::Permission => "A run is waiting on a permission prompt",
            });
            v["actions"] = json!(["take_over"]);
            items.push((first, id, v));
        }
        let held = lock(&self.control).held_stops();
        if held.is_empty() {
            return items;
        }
        let runs = lock(&self.runs).clone();
        let index = super::runindex::entries(&self.data.join("runs.jsonl"));
        for h in held {
            let sid = h["session_id"].as_str().unwrap_or_default();
            let action = h["action_id"].as_str().unwrap_or_default().to_string();
            let (campaign, cwd) = runs
                .values()
                .find(|r| r.session_id == sid)
                .map(|r| (r.campaign.clone(), Some(r.cwd.clone())))
                .or_else(|| index.iter().rev().find(|e| e.session_id == sid).map(|e| (e.campaign.clone(), Some(e.cwd.clone()))))
                .unwrap_or_default();
            let id = format!("stop:{action}");
            let (first, mut v) = base(&id, "stop_request", id.clone(), cwd.as_deref());
            v["campaign"] = json!(campaign);
            v["run_id"] = h["run_id"].clone();
            v["action_id"] = json!(action);
            v["worker"] = h["worker"].clone();
            v["worker_name"] = json!(super::inbox::clean(h["role"].as_str().unwrap_or_default(), 80));
            v["task"] = json!(super::inbox::clean(h["task_id"].as_str().unwrap_or_default(), 80));
            v["source"] = json!("the Director-General");
            v["title"] = json!("The Director-General asks to stop a worker");
            v["body"] = json!(super::inbox::clean(h["reason"].as_str().unwrap_or_default(), 500));
            v["actions"] = json!(["confirm_stop", "cancel_stop"]);
            items.push((first, id, v));
        }
        items
    }
}

#[cfg(test)]
#[path = "prompt_wait_tests.rs"]
mod tests;
