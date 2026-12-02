//! Claude Code transcript records -> StreamLines, with the schema
//! fingerprint: a record whose shape is not one we know returns `None`, and
//! the caller switches that file to the raw view.
//!
//! Also the workflow `journal.jsonl` and `agent-*.meta.json` readers.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    User,
    Text,
    Tool,
    ToolResult,
    /// Hook context (`hook_additional_context`), where steer messages land.
    Hook,
    /// Unparsed line, shown when the format is not recognized.
    Raw,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamLine {
    pub kind: LineKind,
    pub text: String,
}

impl StreamLine {
    /// The text pushed to the bus: a short kind prefix, then the text.
    pub fn display(&self) -> String {
        let p = match self.kind {
            LineKind::User => "[user] ",
            LineKind::Tool => "[tool] ",
            LineKind::ToolResult => "[result] ",
            LineKind::Hook => "[hook] ",
            LineKind::Text | LineKind::Raw => "",
        };
        format!("{p}{}", self.text)
    }
}

/// Record types that carry no stream text but are a known shape.
const QUIET_TYPES: [&str; 8] = [
    "system",
    "summary",
    "file-history-snapshot",
    "progress",
    "queue-operation",
    "custom-title",
    "tag",
    "last-prompt",
];

const BLOCK_TYPES: [&str; 7] =
    ["text", "thinking", "redacted_thinking", "tool_use", "tool_result", "image", "document"];

/// Parse one record. `None` = fingerprint mismatch (unknown shape).
pub fn parse(v: &Value) -> Option<Vec<StreamLine>> {
    let obj = v.as_object()?;
    let ty = obj.get("type")?.as_str()?;
    match ty {
        "user" | "assistant" => {
            let content = v.get("message")?.as_object()?.get("content")?;
            if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
                // Harness-injected reminders: known shape, not shown.
                return (content.is_string() || content.is_array()).then(Vec::new);
            }
            content_lines(ty, content)
        }
        "attachment" => {
            let a = v.get("attachment")?.as_object()?;
            let aty = a.get("type")?.as_str()?;
            if aty != "hook_additional_context" {
                return Some(Vec::new());
            }
            let text = match a.get("content")? {
                Value::String(s) => s.clone(),
                Value::Array(xs) => xs.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"),
                _ => return None,
            };
            Some(vec![StreamLine { kind: LineKind::Hook, text }])
        }
        t if QUIET_TYPES.contains(&t) => Some(Vec::new()),
        _ => None,
    }
}

/// Codex session-file record types that carry no stream text (or repeat what a `response_item` already shows).
const CODEX_QUIET: [&str; 4] = ["session_meta", "turn_context", "event_msg", "compacted"];

/// Parse one Codex session-file (rollout) record, for a Codex Run lead's thread (#300). `None` = an unknown top-level
/// shape, and the caller switches to the raw view as for a Claude transcript. A `response_item` of a kind this does not
/// show (reasoning, web search, one Codex adds later) is a known shape with no text: the thread stays parsed.
pub fn parse_codex(v: &Value) -> Option<Vec<StreamLine>> {
    let ty = v.as_object()?.get("type")?.as_str()?;
    if CODEX_QUIET.contains(&ty) {
        return Some(Vec::new());
    }
    if ty != "response_item" {
        return None;
    }
    let p = v.get("payload")?.as_object()?;
    let line = |kind, text: String| Some(vec![StreamLine { kind, text }]);
    match p.get("type")?.as_str()? {
        "message" => {
            let kind = match p.get("role")?.as_str()? {
                "user" => LineKind::User,
                "assistant" => LineKind::Text,
                // Developer and system text is the harness's own instructions: known, not shown.
                _ => return Some(Vec::new()),
            };
            let text: Vec<&str> = p
                .get("content")?
                .as_array()?
                .iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                // The environment and instructions blocks Codex injects as user text are context, not the ask.
                .filter(|t| !(t.starts_with("<environment_context>") || t.starts_with("<user_instructions>") || t.starts_with("# AGENTS.md")))
                .collect();
            if text.is_empty() { Some(Vec::new()) } else { line(kind, text.join("\n")) }
        }
        "function_call" | "custom_tool_call" => {
            let name = p.get("name")?.as_str()?;
            let raw = p.get("arguments").or_else(|| p.get("input")).and_then(Value::as_str).unwrap_or_default();
            let args: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
            let detail = match args.get("command") {
                Some(Value::Array(xs)) => xs.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
                Some(Value::String(s)) => s.clone(),
                _ => raw.to_string(),
            };
            line(LineKind::Tool, format!("{name}: {detail}"))
        }
        "local_shell_call" => {
            let cmd = p.get("action")?.get("command")?.as_array()?.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
            line(LineKind::Tool, format!("shell: {cmd}"))
        }
        "function_call_output" | "custom_tool_call_output" => {
            let text = match p.get("output") {
                Some(Value::String(s)) => serde_json::from_str::<Value>(s)
                    .ok()
                    .and_then(|o| o.get("output").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_else(|| s.clone()),
                Some(o) => output_text(o.get("content").or_else(|| o.get("output")).unwrap_or(o))?,
                None => String::new(),
            };
            line(LineKind::ToolResult, text)
        }
        _ => Some(Vec::new()),
    }
}

/// The text of a Codex tool output value: a string, or an array of content blocks (an MCP tool's result without
/// structured content is persisted as `input_text` blocks; PR 346 review), their texts joined by newlines. A non-text
/// block (an image) is named, not dropped silently. Any other shape is `None`: the thread switches to the raw view
/// rather than lose the result.
fn output_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(blocks) => Some(
            blocks
                .iter()
                .map(|b| match b.get("text").and_then(Value::as_str) {
                    Some(t) => Some(t.to_string()),
                    None => b.get("type").and_then(Value::as_str).map(|ty| format!("[{ty}]")),
                })
                .collect::<Option<Vec<_>>>()?
                .join("\n"),
        ),
        _ => None,
    }
}

fn content_lines(ty: &str, content: &Value) -> Option<Vec<StreamLine>> {
    let text_kind = if ty == "user" { LineKind::User } else { LineKind::Text };
    match content {
        Value::String(s) => Some(vec![StreamLine { kind: text_kind, text: s.clone() }]),
        Value::Array(blocks) => {
            let mut out = Vec::new();
            for b in blocks {
                let bty = b.get("type")?.as_str()?;
                if !BLOCK_TYPES.contains(&bty) {
                    return None;
                }
                match bty {
                    "text" => out.push(StreamLine { kind: text_kind, text: b.get("text")?.as_str()?.to_string() }),
                    "tool_use" => out.push(StreamLine { kind: LineKind::Tool, text: tool_use_text(b)? }),
                    "tool_result" => out.push(StreamLine { kind: LineKind::ToolResult, text: result_text(b) }),
                    _ => {} // thinking and media are not shown in the stream
                }
            }
            Some(out)
        }
        _ => None,
    }
}

fn tool_use_text(b: &Value) -> Option<String> {
    let name = b.get("name")?.as_str()?;
    let input = b.get("input")?;
    let detail = input
        .get("command")
        .or_else(|| input.get("file_path"))
        .or_else(|| input.get("pattern"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| input.to_string());
    Some(format!("{name}: {detail}"))
}

fn result_text(b: &Value) -> String {
    match b.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(xs)) => xs
            .iter()
            .filter_map(|x| x.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod codex_tests {
    use super::*;
    use serde_json::json;

    fn one(v: Value) -> Vec<String> {
        parse_codex(&v).expect("known shape").iter().map(StreamLine::display).collect()
    }

    #[test]
    fn codex_records_become_thread_lines() {
        let msg = |role: &str, text: &str| json!({"type": "response_item", "payload": {"type": "message", "role": role, "content": [{"type": "input_text", "text": text}]}});
        assert_eq!(one(msg("assistant", "hello")), vec!["hello"]);
        assert_eq!(one(msg("user", "do it")), vec!["[user] do it"]);
        assert!(one(msg("user", "<environment_context>cwd</environment_context>")).is_empty(), "injected context is not the ask");
        assert!(one(msg("developer", "instructions")).is_empty());
        let call = json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"ls\",\"-la\"]}"}});
        assert_eq!(one(call), vec!["[tool] shell: ls -la"]);
        let out = json!({"type": "response_item", "payload": {"type": "function_call_output", "output": "{\"output\":\"total 0\",\"metadata\":{}}"}});
        assert_eq!(one(out), vec!["[result] total 0"]);
        let plain = json!({"type": "response_item", "payload": {"type": "function_call_output", "output": "plain text"}});
        assert_eq!(one(plain), vec!["[result] plain text"]);
        // PR 346 review: an MCP tool's result without structured content is an array of text blocks.
        let blocks = json!({"type": "response_item", "payload": {"type": "function_call_output", "output": [{"type": "input_text", "text": "error: tool failed"}, {"type": "input_text", "text": "second"}]}});
        assert_eq!(one(blocks), vec!["[result] error: tool failed\nsecond"]);
        let image = json!({"type": "response_item", "payload": {"type": "function_call_output", "output": [{"type": "input_image", "image_url": "data:x"}]}});
        assert_eq!(one(image), vec!["[result] [input_image]"]);
        let odd = json!({"type": "response_item", "payload": {"type": "function_call_output", "output": {"weird": 1}}});
        assert!(parse_codex(&odd).is_none(), "an output shape it can't read switches to raw, never drops silently");
        assert!(one(json!({"type": "response_item", "payload": {"type": "reasoning"}})).is_empty(), "reasoning is not shown");
        assert!(one(json!({"type": "turn_context", "payload": {}})).is_empty());
        assert!(parse_codex(&json!({"type": "something_new"})).is_none(), "an unknown top-level shape switches to raw");
    }
}

/// The text of a non-meta user prompt record, if `v` is one.
pub fn user_prompt(v: &Value) -> Option<&str> {
    if v.get("type")?.as_str()? != "user" || v.get("isMeta").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    match v.get("message")?.get("content")? {
        Value::String(s) => Some(s),
        Value::Array(xs) => xs.iter().find(|b| b.get("type").and_then(Value::as_str) == Some("text"))?.get("text")?.as_str(),
        _ => None,
    }
}

/// `agent-<id>.meta.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub agent_type: String,
    pub description: String,
}

pub fn parse_meta(s: &str) -> Option<Meta> {
    let v: Value = serde_json::from_str(s).ok()?;
    Some(Meta {
        agent_type: v.get("agentType")?.as_str()?.to_string(),
        description: v.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
    })
}

/// One workflow agent from `journal.jsonl`: `started` gives the label,
/// a later `result` for the same agent marks it finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalEntry {
    pub agent_id: String,
    pub label: String,
    pub phase: String,
    pub finished: bool,
}

pub fn parse_journal(s: &str) -> Vec<JournalEntry> {
    let mut out: Vec<JournalEntry> = Vec::new();
    for v in s.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        let Some(id) = v.get("agentId").and_then(Value::as_str) else { continue };
        match v.get("type").and_then(Value::as_str) {
            Some("started") => out.push(JournalEntry {
                agent_id: id.to_string(),
                label: v.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
                phase: v.get("phase").and_then(Value::as_str).unwrap_or("").to_string(),
                finished: false,
            }),
            Some("result") => {
                if let Some(e) = out.iter_mut().rev().find(|e| e.agent_id == id) {
                    e.finished = true;
                }
            }
            _ => {}
        }
    }
    out
}
