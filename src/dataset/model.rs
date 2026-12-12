//! Normalized, portable event records.
//!
//! Each record carries a `machine_id`, but its deterministic identity hash
//! deliberately excludes the machine. Copying a data directory between a
//! laptop and a desktop therefore merges the same events instead of double
//! counting them. Records themselves are upsertable: re-ingesting a message
//! with fuller token counts keeps one row and updates its counters.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Generic source identifiers. Provider names stay inside `src/sources/`.
pub const SOURCE_AGENT_STORE: &str = "agent-store";
pub const SOURCE_WEB_CHAT: &str = "web-chat";
pub const SOURCE_AGENT_LOGS: &str = "agent-logs";
pub const SOURCE_AGENT_SESSIONS: &str = "agent-sessions";

/// Stable identifier for one physical machine. Stored on every record so a
/// merged directory can still show where usage came from.
pub fn machine_tag(machine_id: &str) -> String {
    machine_id.to_string()
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Deterministic SHA-256 over canonical fields separated by unit separators.
pub fn exact_hash(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0x1f]);
    }
    hex_lower(&hasher.finalize())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub native_id: String,
    pub machine_id: String,
    pub source: String,
    /// Human-readable harness that produced the record, for example
    /// `OpenCode` or `Claude Code`. Empty on legacy records.
    #[serde(default)]
    pub harness: String,
    pub project: String,
    pub title: String,
    pub model: String,
    pub provider: String,
    pub started_ms: i64,
    pub updated_ms: i64,
}

impl SessionRecord {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        machine_id: &str,
        source: &str,
        native_id: &str,
        project: &str,
        title: &str,
        model: &str,
        provider: &str,
        started_ms: i64,
        updated_ms: i64,
    ) -> Self {
        let id = exact_hash(&["session", source, native_id]);
        Self {
            id,
            native_id: native_id.to_string(),
            machine_id: machine_tag(machine_id),
            source: source.to_string(),
            harness: String::new(),
            project: clean_project(project),
            title: clean_text(title, 160),
            model: clean_text(model, 120),
            provider: clean_text(provider, 80),
            started_ms,
            updated_ms,
        }
    }

    /// Attach the concrete harness label without changing record identity.
    pub fn with_harness(mut self, harness: &str) -> Self {
        self.harness = clean_text(harness, 80);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageRecord {
    pub id: String,
    pub native_id: String,
    pub machine_id: String,
    pub source: String,
    #[serde(default)]
    pub harness: String,
    pub session_id: String,
    pub project: String,
    pub role: String,
    pub model: String,
    pub provider: String,
    pub ts_ms: i64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
}

impl MessageRecord {
    /// Construct a message record. Identity excludes token counters because
    /// agents stream and revise assistant messages; `Store::ingest` upserts the
    /// latest counters into the same logical row.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        machine_id: &str,
        source: &str,
        native_id: &str,
        session_id: &str,
        project: &str,
        role: &str,
        model: &str,
        provider: &str,
        ts_ms: i64,
        tokens: &crate::core::metrics::TokenCounts,
    ) -> Self {
        let role = if role.is_empty() { "unknown" } else { role };
        let id = exact_hash(&[
            "message",
            source,
            native_id,
            session_id,
            role,
            &ts_ms.to_string(),
        ]);
        Self {
            id,
            native_id: native_id.to_string(),
            machine_id: machine_tag(machine_id),
            source: source.to_string(),
            harness: String::new(),
            session_id: session_id.to_string(),
            project: clean_project(project),
            role: clean_text(role, 32),
            model: clean_text(model, 120),
            provider: clean_text(provider, 80),
            ts_ms,
            input_tokens: tokens.input,
            output_tokens: tokens.output,
            cache_read_tokens: tokens.cache_read,
            cache_write_tokens: tokens.cache_write,
            reasoning_tokens: tokens.reasoning,
        }
    }

    /// Attach the concrete harness label without changing record identity.
    pub fn with_harness(mut self, harness: &str) -> Self {
        self.harness = clean_text(harness, 80);
        self
    }

    pub fn tokens(&self) -> crate::core::metrics::TokenCounts {
        crate::core::metrics::TokenCounts {
            input: self.input_tokens,
            output: self.output_tokens,
            cache_read: self.cache_read_tokens,
            cache_write: self.cache_write_tokens,
            reasoning: self.reasoning_tokens,
        }
    }

    pub fn is_assistant(&self) -> bool {
        self.role.eq_ignore_ascii_case("assistant")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub id: String,
    pub native_id: String,
    pub machine_id: String,
    pub source: String,
    #[serde(default)]
    pub harness: String,
    pub session_id: String,
    pub message_id: String,
    pub project: String,
    pub name: String,
    pub ts_ms: i64,
}

impl ToolCallRecord {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        machine_id: &str,
        source: &str,
        native_id: &str,
        session_id: &str,
        message_id: &str,
        project: &str,
        name: &str,
        ts_ms: i64,
    ) -> Self {
        let id = exact_hash(&["tool", source, session_id, native_id]);
        Self {
            id,
            native_id: native_id.to_string(),
            machine_id: machine_tag(machine_id),
            source: source.to_string(),
            harness: String::new(),
            session_id: session_id.to_string(),
            message_id: message_id.to_string(),
            project: clean_project(project),
            name: clean_text(if name.is_empty() { "tool" } else { name }, 64),
            ts_ms,
        }
    }

    /// Attach the concrete harness label without changing record identity.
    pub fn with_harness(mut self, harness: &str) -> Self {
        self.harness = clean_text(harness, 80);
        self
    }
}

/// Newline-delimited event written to `events.jsonl` and mirrored into SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "record", rename_all = "snake_case")]
pub enum Event {
    Session(SessionRecord),
    Message(MessageRecord),
    ToolCall(ToolCallRecord),
}

impl Event {
    pub fn id(&self) -> &str {
        match self {
            Event::Session(record) => &record.id,
            Event::Message(record) => &record.id,
            Event::ToolCall(record) => &record.id,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Event::Session(_) => "session",
            Event::Message(_) => "message",
            Event::ToolCall(_) => "tool_call",
        }
    }

    pub fn source(&self) -> &str {
        match self {
            Event::Session(record) => &record.source,
            Event::Message(record) => &record.source,
            Event::ToolCall(record) => &record.source,
        }
    }

    pub fn machine_id(&self) -> &str {
        match self {
            Event::Session(record) => &record.machine_id,
            Event::Message(record) => &record.machine_id,
            Event::ToolCall(record) => &record.machine_id,
        }
    }

    pub fn harness(&self) -> &str {
        match self {
            Event::Session(record) => &record.harness,
            Event::Message(record) => &record.harness,
            Event::ToolCall(record) => &record.harness,
        }
    }

    pub fn timestamp_ms(&self) -> i64 {
        match self {
            Event::Session(record) => record.started_ms,
            Event::Message(record) => record.ts_ms,
            Event::ToolCall(record) => record.ts_ms,
        }
    }

    pub fn session_id(&self) -> &str {
        match self {
            Event::Session(record) => &record.native_id,
            Event::Message(record) => &record.session_id,
            Event::ToolCall(record) => &record.session_id,
        }
    }
}

/// Resolve a harness label, falling back to the generic source identifier for
/// legacy records written before harness tracking existed.
pub fn harness_display(harness: &str, source: &str) -> String {
    let trimmed = harness.trim();
    if trimmed.is_empty() {
        source.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Keep project labels readable and stable. Full paths remain intact so the
/// Projects tab can group by workspace.
pub fn clean_project(project: &str) -> String {
    let trimmed = project.trim();
    if trimmed.is_empty() {
        "Unassigned".to_string()
    } else {
        clean_text(trimmed, 300)
    }
}

/// Remove control characters and cap length for text that reaches the TUI.
pub fn clean_text(value: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in value.chars().take(max_chars) {
        if ch.is_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::TokenCounts;

    fn sample_message(tokens: TokenCounts) -> MessageRecord {
        MessageRecord::new(
            "machine-a",
            SOURCE_AGENT_STORE,
            "msg-1",
            "session-1",
            "/work/project",
            "assistant",
            "model-x",
            "provider-y",
            1_700_000_000_000,
            &tokens,
        )
    }

    #[test]
    fn identity_is_stable_and_ignores_machine_and_tokens() {
        let a = sample_message(TokenCounts {
            input: 1,
            ..TokenCounts::default()
        });
        let mut b = sample_message(TokenCounts {
            input: 999,
            output: 42,
            ..TokenCounts::default()
        });
        b.machine_id = "machine-b".to_string();
        assert_eq!(a.id, b.id);

        let c = MessageRecord::new(
            "machine-a",
            SOURCE_AGENT_STORE,
            "msg-1",
            "session-1",
            "/work/project",
            "user",
            "model-x",
            "provider-y",
            1_700_000_000_000,
            &TokenCounts::default(),
        );
        assert_ne!(a.id, c.id);
    }

    #[test]
    fn different_sources_do_not_collide() {
        let a = MessageRecord::new(
            "m",
            SOURCE_AGENT_STORE,
            "same-id",
            "s",
            "p",
            "user",
            "model",
            "provider",
            1,
            &TokenCounts::default(),
        );
        let b = MessageRecord::new(
            "m",
            SOURCE_WEB_CHAT,
            "same-id",
            "s",
            "p",
            "user",
            "model",
            "provider",
            1,
            &TokenCounts::default(),
        );
        assert_ne!(a.id, b.id);
        assert_eq!(a.id.len(), 64);
    }

    #[test]
    fn projects_and_text_are_sanitized() {
        assert_eq!(clean_project("   "), "Unassigned");
        assert_eq!(clean_text("a\nb\u{1b}c", 32), "a b c");
    }
}
