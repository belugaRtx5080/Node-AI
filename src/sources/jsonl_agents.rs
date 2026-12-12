//! Generic JSON / JSONL agent transcript collector.
//!
//! The same resilient parser serves both optional agent-log integrations. It
//! understands flat message records, nested `"message"` envelopes, session
//! header lines, chat transcripts with a `"messages"` array, tool-call arrays,
//! and Anthropic-style tool-use content blocks. Unknown files are ignored.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::core::metrics::{format_int, TokenCounts};
use crate::dataset::model::{Event, MessageRecord, SessionRecord, ToolCallRecord};
use crate::sources::{Collector, SourceHealth, SourceState};

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SQLITE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FILES: usize = 4_000;
/// Recursive discovery depth for `.db`, `.sqlite`, `.sqlite3`, `.jsonl`, and
/// `.json` files.
const MAX_DEPTH: usize = 4;
/// Upper bound on text rows read from one SQLite database per scan.
const MAX_SQLITE_ROWS: usize = 20_000;
/// Upper bound on the size of a single SQLite text cell treated as JSON.
const MAX_CELL_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified_ms: i64,
}

struct FileCtx {
    session_id: String,
    project: String,
    title: String,
    last_ts: i64,
    session_emitted: bool,
}

pub struct JsonlCollector {
    source: &'static str,
    label: &'static str,
    harness: &'static str,
    roots: Vec<PathBuf>,
    machine_id: String,
    files: HashMap<PathBuf, FileStamp>,
    errors: u64,
}

impl JsonlCollector {
    pub fn new(
        source: &'static str,
        label: &'static str,
        harness: &'static str,
        roots: Vec<PathBuf>,
        machine_id: String,
    ) -> Self {
        Self {
            source,
            label,
            harness,
            roots,
            machine_id,
            files: HashMap::new(),
            errors: 0,
        }
    }
}

impl Collector for JsonlCollector {
    fn scan(&mut self, force: bool, now_ms: i64) -> (Vec<Event>, SourceHealth) {
        let mut events = Vec::new();
        let mut candidates = Vec::new();
        let mut existing_roots = 0usize;

        for root in &self.roots {
            if root.is_dir() {
                existing_roots += 1;
                walk(root, 0, &mut candidates);
            }
        }
        candidates.truncate(MAX_FILES);
        let current: HashSet<PathBuf> = candidates.iter().cloned().collect();
        self.files.retain(|path, _| current.contains(path));

        let mut changed_files = 0usize;
        for path in &candidates {
            let metadata = match fs::metadata(path) {
                Ok(metadata) => metadata,
                Err(_) => {
                    self.errors = self.errors.saturating_add(1);
                    continue;
                }
            };
            let is_sqlite = sqlite_extension(path);
            let size_cap = if is_sqlite {
                MAX_SQLITE_BYTES
            } else {
                MAX_FILE_BYTES
            };
            if metadata.len() > size_cap {
                continue;
            }
            let modified_ms = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
                .unwrap_or(0);
            let stamp = FileStamp {
                len: metadata.len(),
                modified_ms,
            };
            if !force && self.files.get(path) == Some(&stamp) {
                continue;
            }

            if is_sqlite {
                let parsed =
                    parse_sqlite_harness(self.source, self.harness, &self.machine_id, path);
                changed_files += 1;
                events.extend(parsed);
                self.files.insert(path.clone(), stamp);
                continue;
            }

            match fs::read_to_string(path) {
                Ok(text) => {
                    let parsed = parse_document_harness(
                        self.source,
                        self.harness,
                        &self.machine_id,
                        path,
                        &text,
                    );
                    changed_files += 1;
                    events.extend(parsed);
                    self.files.insert(path.clone(), stamp);
                }
                Err(_) => {
                    // A file may be mid-write or invalid UTF-8. Retry next poll.
                    self.errors = self.errors.saturating_add(1);
                }
            }
        }

        let state = if existing_roots == 0 {
            SourceState::Missing
        } else {
            SourceState::Live
        };
        let file_count = candidates.len();
        let detail = if existing_roots == 0 {
            "waiting for log directory".to_string()
        } else if self.errors > 0 {
            format!(
                "{} files · {} read errors",
                format_int(u64::try_from(file_count).unwrap_or(0)),
                format_int(self.errors)
            )
        } else {
            format!(
                "{} files watched · {} changed this scan",
                format_int(u64::try_from(file_count).unwrap_or(0)),
                format_int(u64::try_from(changed_files).unwrap_or(0))
            )
        };

        let parts: Vec<String> = candidates
            .iter()
            .take(crate::sources::MAX_REPORTED_PATHS)
            .map(|path| path.display().to_string())
            .collect();

        (
            events,
            SourceHealth::new(self.source, self.label, state, detail, now_ms)
                .with_paths(file_count, parts),
        )
    }
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_FILES {
            return;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                "node_modules" | "target" | "__pycache__" | "venv" | ".venv"
            ) {
                continue;
            }
            walk(&path, depth + 1, out);
        } else if is_candidate(&path, &name) {
            out.push(path);
        }
    }
}

fn is_candidate(path: &Path, name: &str) -> bool {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(
        extension.as_str(),
        "jsonl" | "ndjson" | "json" | "db" | "sqlite" | "sqlite3"
    ) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let excluded = [
        "config",
        "credential",
        "auth",
        "secret",
        "key",
        "settings",
        "index",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    !excluded
}

/// Parse one transcript document into normalized events with an empty harness
/// label. Kept for tests and callers that only care about the generic source.
pub fn parse_document(source: &str, machine_id: &str, path: &Path, text: &str) -> Vec<Event> {
    parse_document_harness(source, "", machine_id, path, text)
}

/// Parse one transcript document into normalized events tagged with a harness.
pub fn parse_document_harness(
    source: &str,
    harness: &str,
    machine_id: &str,
    path: &Path,
    text: &str,
) -> Vec<Event> {
    let mut events = Vec::new();
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("session")
        .to_string();
    let project = default_project(path);
    let mut ctx = FileCtx {
        session_id: stem.clone(),
        project,
        title: String::new(),
        last_ts: 0,
        session_emitted: false,
    };

    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_default();

    if extension == "jsonl" || extension == "ndjson" {
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            process_value(
                source,
                harness,
                machine_id,
                path,
                &stem,
                index,
                &value,
                &mut ctx,
                &mut events,
            );
        }
    } else {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return events;
        };
        process_root_value(
            source,
            harness,
            machine_id,
            path,
            &stem,
            &value,
            &mut ctx,
            &mut events,
        );
    }

    finalize_sessions(&mut events, &ctx);
    events
}

/// Parse a SQLite database belonging to a harness. Every table is inspected,
/// and text columns that hold JSON payloads are fed into the same normalized
/// event pipeline as transcript files. The connection is strictly read-only so
/// a running harness keeps ownership of the database.
fn parse_sqlite_harness(
    source: &'static str,
    harness: &'static str,
    machine_id: &str,
    path: &Path,
) -> Vec<Event> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(connection) = Connection::open_with_flags(path, flags) else {
        return Vec::new();
    };
    let _ = connection.busy_timeout(Duration::from_millis(750));

    let mut events = Vec::new();
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("session")
        .to_string();
    let mut ctx = FileCtx {
        session_id: stem.clone(),
        project: default_project(path),
        title: String::new(),
        last_ts: 0,
        session_emitted: false,
    };

    let mut budget = MAX_SQLITE_ROWS;
    for table in sqlite_tables(&connection) {
        if budget == 0 {
            break;
        }
        for column in sqlite_text_columns(&connection, &table) {
            if budget == 0 {
                break;
            }
            let sql = format!(
                "SELECT \"{}\" FROM \"{}\" WHERE \"{}\" IS NOT NULL LIMIT {}",
                escape_ident(&column),
                escape_ident(&table),
                escape_ident(&column),
                budget
            );
            let Ok(mut statement) = connection.prepare(&sql) else {
                continue;
            };
            let Ok(mut rows) = statement.query([]) else {
                continue;
            };
            loop {
                match rows.next() {
                    Ok(Some(row)) => {
                        let Ok(text) = row.get::<_, String>(0) else {
                            continue;
                        };
                        budget = budget.saturating_sub(1);
                        if text.len() > MAX_CELL_BYTES {
                            continue;
                        }
                        let trimmed = text.trim_start();
                        if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
                            continue;
                        }
                        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                            continue;
                        };
                        process_root_value(
                            source,
                            harness,
                            machine_id,
                            path,
                            &stem,
                            &value,
                            &mut ctx,
                            &mut events,
                        );
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }

    finalize_sessions(&mut events, &ctx);
    events
}

fn sqlite_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .map(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "db" | "sqlite" | "sqlite3"
            )
        })
        .unwrap_or(false)
}

fn sqlite_tables(connection: &Connection) -> Vec<String> {
    let Ok(mut statement) = connection.prepare(
        "SELECT name FROM sqlite_master
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
         ORDER BY name",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = statement.query_map([], |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn sqlite_text_columns(connection: &Connection, table: &str) -> Vec<String> {
    let sql = format!("PRAGMA table_info(\"{}\")", escape_ident(table));
    let Ok(mut statement) = connection.prepare(&sql) else {
        return Vec::new();
    };
    let Ok(rows) = statement.query_map([], |row| {
        let name: String = row.get(1)?;
        let declared: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
        Ok((name, declared))
    }) else {
        return Vec::new();
    };
    rows.flatten()
        .filter(|(name, declared)| {
            let declared = declared.to_ascii_uppercase();
            let name_lower = name.to_ascii_lowercase();
            let textual = declared.is_empty()
                || declared.contains("TEXT")
                || declared.contains("JSON")
                || declared.contains("CHAR")
                || declared.contains("CLOB");
            textual
                && !name_lower.contains("embedding")
                && !name_lower.contains("blob")
                && name_lower != "id"
        })
        .map(|(name, _)| name)
        .collect()
}

fn escape_ident(value: &str) -> String {
    value.replace('"', "\"\"")
}

/// Normalize a root JSON value. Objects may be a single message, a session
/// header, or a container of messages; arrays are processed element by element.
#[allow(clippy::too_many_arguments)]
fn process_root_value(
    source: &str,
    harness: &str,
    machine_id: &str,
    path: &Path,
    stem: &str,
    value: &Value,
    ctx: &mut FileCtx,
    events: &mut Vec<Event>,
) {
    match value {
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                process_value(
                    source, harness, machine_id, path, stem, index, item, ctx, events,
                );
            }
        }
        Value::Object(_) => {
            absorb_metadata(value, ctx);
            if let Some(items) = message_container(value) {
                if let Some(id) = first_str(
                    value,
                    &[
                        "id",
                        "session_id",
                        "sessionId",
                        "conversation_id",
                        "conversationId",
                    ],
                ) {
                    ctx.session_id = id;
                }
                for (index, item) in items.iter().enumerate() {
                    process_value(
                        source, harness, machine_id, path, stem, index, item, ctx, events,
                    );
                }
            } else {
                process_value(
                    source, harness, machine_id, path, stem, 0, value, ctx, events,
                );
            }
        }
        _ => {}
    }
}

/// Extract message objects from any common transcript container: a top-level
/// `messages` array or map, Open WebUI's `history.messages`, and wrapped
/// `chat.messages` objects.
fn message_container(value: &Value) -> Option<Vec<Value>> {
    if let Some(items) = value.get("messages").and_then(container_values) {
        return Some(items);
    }
    if let Some(history) = value.get("history") {
        if let Some(items) = history.get("messages").and_then(container_values) {
            return Some(items);
        }
        if let Some(items) = container_values(history) {
            return Some(items);
        }
    }
    if let Some(chat) = value.get("chat") {
        if let Some(items) = chat.get("messages").and_then(container_values) {
            return Some(items);
        }
    }
    None
}

fn container_values(value: &Value) -> Option<Vec<Value>> {
    match value {
        Value::Array(items) => Some(items.clone()),
        Value::Object(map) => {
            let mut out = Vec::new();
            for (key, item) in map {
                if item.is_object() {
                    out.push(item.clone());
                } else if key == "currentId" {
                    continue;
                }
            }
            (!out.is_empty()).then_some(out)
        }
        _ => None,
    }
}

fn finalize_sessions(events: &mut [Event], ctx: &FileCtx) {
    if !ctx.session_emitted {
        return;
    }
    if let Some(session) = events.iter_mut().find_map(|event| match event {
        Event::Session(record) => Some(record),
        _ => None,
    }) {
        session.title = ctx.title.clone();
        if session.started_ms == 0 {
            session.started_ms = ctx.last_ts;
        }
        session.updated_ms = session.updated_ms.max(ctx.last_ts);
    }
}

#[allow(clippy::too_many_arguments)]
fn process_value(
    source: &str,
    harness: &str,
    machine_id: &str,
    _path: &Path,
    stem: &str,
    index: usize,
    value: &Value,
    ctx: &mut FileCtx,
    events: &mut Vec<Event>,
) {
    if !value.is_object() {
        return;
    }
    let lower_type = value
        .get("type")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if lower_type.contains("session") || lower_type.contains("conversation_start") {
        absorb_metadata(value, ctx);
        let payload = value.get("payload").filter(|inner| inner.is_object());
        if let Some(payload) = payload {
            absorb_metadata(payload, ctx);
        }
        if let Some(id) = first_str(value, &["id", "session_id", "sessionId"]).or_else(|| {
            payload.and_then(|payload| first_str(payload, &["id", "session_id", "sessionId"]))
        }) {
            ctx.session_id = id;
        }
        if let Some(ts) = extract_timestamp(value) {
            if ts > 0 {
                ctx.last_ts = ts;
            }
        }
        ensure_session(source, harness, machine_id, ctx, events);
        return;
    }

    if lower_type == "tool" || lower_type == "tool_call" || lower_type == "toolcall" {
        let message_id = first_str(value, &["message_id", "messageId", "parent_id", "parentId"])
            .unwrap_or_default();
        emit_tool(
            source,
            harness,
            machine_id,
            value,
            &ctx.session_id,
            &ctx.project,
            &message_id,
            ctx.last_ts,
            index,
            events,
        );
        return;
    }

    // Some harnesses nest a whole transcript inside a log line. Expand the
    // container before looking for a message role.
    if first_str(value, &["role", "author", "sender"]).is_none() {
        if let Some(items) = message_container(value) {
            absorb_metadata(value, ctx);
            if let Some(id) = first_str(
                value,
                &[
                    "id",
                    "session_id",
                    "sessionId",
                    "conversation_id",
                    "conversationId",
                ],
            ) {
                ctx.session_id = id;
            }
            for (offset, item) in items.iter().enumerate() {
                process_value(
                    source,
                    harness,
                    machine_id,
                    _path,
                    stem,
                    index.saturating_mul(1_000).saturating_add(offset),
                    item,
                    ctx,
                    events,
                );
            }
            return;
        }
    }

    // OpenClaw, Codex rollouts, and several agent runtimes wrap the actual
    // message object in `message` or `payload`.
    let message = value
        .get("message")
        .or_else(|| value.get("payload"))
        .filter(|inner| inner.is_object());
    let body = message.unwrap_or(value);
    absorb_metadata(value, ctx);

    let role_owned = first_str(body, &["role", "author", "sender"])
        .or_else(|| {
            value
                .get("role")
                .and_then(|value| value.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    if !role_owned.eq_ignore_ascii_case("user") && !role_owned.eq_ignore_ascii_case("assistant") {
        return;
    }
    let role = role_owned.as_str();

    let ts = extract_timestamp(body)
        .or_else(|| extract_timestamp(value))
        .unwrap_or(ctx.last_ts);
    if ts > 0 {
        ctx.last_ts = ts;
    }
    let session_id = first_str(
        body,
        &[
            "session_id",
            "sessionId",
            "conversation_id",
            "conversationId",
            "thread_id",
        ],
    )
    .or_else(|| {
        value.get("session").and_then(|session| {
            session
                .get("id")
                .and_then(|id| id.as_str())
                .map(str::to_string)
        })
    })
    .unwrap_or_else(|| ctx.session_id.clone());
    ctx.session_id = session_id.clone();

    let project = first_str(body, &["cwd", "project", "workspace", "directory"])
        .unwrap_or_else(|| ctx.project.clone());
    ctx.project = project.clone();

    let (model, provider) = extract_model(body);
    let native_id = first_str(body, &["id", "message_id", "messageId", "uuid"])
        .unwrap_or_else(|| format!("{stem}#{index}"));
    let mut tokens = extract_usage(body);
    if tokens.is_zero() && !std::ptr::eq(body, value) {
        tokens = extract_usage(value);
    }
    if tokens.is_zero() {
        // No usage metadata: estimate from visible content so local and
        // self-hosted transcripts still contribute approximate counters.
        tokens = estimate_tokens(body, role);
    }

    ensure_session(source, harness, machine_id, ctx, events);

    events.push(Event::Message(
        MessageRecord::new(
            machine_id,
            source,
            &native_id,
            &session_id,
            &project,
            role,
            &model,
            &provider,
            ts,
            &tokens,
        )
        .with_harness(harness),
    ));

    emit_message_tools(
        source,
        harness,
        machine_id,
        body,
        &session_id,
        &project,
        &native_id,
        ts,
        index,
        events,
    );
}

fn ensure_session(
    source: &str,
    harness: &str,
    machine_id: &str,
    ctx: &mut FileCtx,
    events: &mut Vec<Event>,
) {
    if ctx.session_emitted {
        return;
    }
    events.push(Event::Session(
        SessionRecord::new(
            machine_id,
            source,
            &ctx.session_id,
            &ctx.project,
            &ctx.title,
            "",
            "",
            ctx.last_ts,
            ctx.last_ts,
        )
        .with_harness(harness),
    ));
    ctx.session_emitted = true;
}

#[allow(clippy::too_many_arguments)]
fn emit_message_tools(
    source: &str,
    harness: &str,
    machine_id: &str,
    message: &Value,
    session_id: &str,
    project: &str,
    message_id: &str,
    ts: i64,
    _index: usize,
    events: &mut Vec<Event>,
) {
    let mut seen: HashSet<String> = HashSet::new();
    // OpenAI, Anthropic, and harness-specific tool schemas all reduce to an
    // array (or single object) of calls with an id and a name.
    const CALL_KEYS: &[&str] = &[
        "tool_calls",
        "toolCalls",
        "tool_use",
        "toolUse",
        "function_call",
        "functionCall",
    ];
    let mut call_index = 0usize;
    for key in CALL_KEYS {
        let Some(raw) = message.get(*key) else {
            continue;
        };
        let calls: Vec<&Value> = match raw {
            Value::Array(items) => items.iter().collect(),
            Value::Object(_) => vec![raw],
            _ => continue,
        };
        for call in calls {
            call_index += 1;
            let native = first_str(call, &["id", "call_id", "callId", "tool_call_id"])
                .unwrap_or_else(|| format!("{message_id}:tool:{call_index}"));
            if !seen.insert(native.clone()) {
                continue;
            }
            let name = call
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(|value| value.as_str())
                .or_else(|| call.get("name").and_then(|value| value.as_str()))
                .or_else(|| call.get("tool").and_then(|value| value.as_str()))
                .or_else(|| call.get("tool_name").and_then(|value| value.as_str()))
                .unwrap_or("tool");
            events.push(Event::ToolCall(
                ToolCallRecord::new(
                    machine_id, source, &native, session_id, message_id, project, name, ts,
                )
                .with_harness(harness),
            ));
        }
    }

    if let Some(blocks) = message.get("content").and_then(|value| value.as_array()) {
        for (block_index, block) in blocks.iter().enumerate() {
            let block_type = block
                .get("type")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_call = block_type.contains("tool") || block_type.contains("function_call");
            if !is_call || block_type.contains("result") {
                continue;
            }
            let native = first_str(block, &["id", "tool_use_id", "toolUseId", "call_id"])
                .unwrap_or_else(|| format!("{message_id}:block:{block_index}"));
            if !seen.insert(native.clone()) {
                continue;
            }
            let name = first_str(block, &["name", "tool", "toolName"])
                .or_else(|| {
                    block
                        .get("function")
                        .and_then(|function| function.get("name"))
                        .and_then(|value| value.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "tool".to_string());
            events.push(Event::ToolCall(
                ToolCallRecord::new(
                    machine_id, source, &native, session_id, message_id, project, &name, ts,
                )
                .with_harness(harness),
            ));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_tool(
    source: &str,
    harness: &str,
    machine_id: &str,
    value: &Value,
    session_id: &str,
    project: &str,
    message_id: &str,
    ts: i64,
    index: usize,
    events: &mut Vec<Event>,
) {
    let native = first_str(value, &["id", "call_id", "callId", "tool_call_id"])
        .unwrap_or_else(|| format!("{message_id}#tool#{index}"));
    let name =
        first_str(value, &["name", "tool", "tool_name"]).unwrap_or_else(|| "tool".to_string());
    let ts = extract_timestamp(value).unwrap_or(ts);
    events.push(Event::ToolCall(
        ToolCallRecord::new(
            machine_id, source, &native, session_id, message_id, project, &name, ts,
        )
        .with_harness(harness),
    ));
}

fn absorb_metadata(value: &Value, ctx: &mut FileCtx) {
    if let Some(session) = value.get("session").and_then(|value| value.get("id")) {
        if let Some(id) = session.as_str() {
            ctx.session_id = id.to_string();
        }
    }
    if let Some(id) = first_str(
        value,
        &[
            "session_id",
            "sessionId",
            "conversation_id",
            "conversationId",
        ],
    ) {
        ctx.session_id = id;
    }
    if let Some(project) = first_str(
        value,
        &["cwd", "project", "workspace", "directory", "project_path"],
    ) {
        ctx.project = project;
    }
    if let Some(title) = first_str(value, &["title", "name", "summary"]) {
        if !title.is_empty() {
            ctx.title = title;
        }
    }
    if let Some(ts) = extract_timestamp(value) {
        if ts > 0 {
            ctx.last_ts = ts;
        }
    }
}

fn extract_model(value: &Value) -> (String, String) {
    let model = value.get("model");
    let model_id = model
        .and_then(|value| {
            value
                .as_str()
                .map(str::to_string)
                .or_else(|| {
                    value
                        .get("id")
                        .and_then(|id| id.as_str())
                        .map(str::to_string)
                })
                .or_else(|| {
                    value
                        .get("name")
                        .and_then(|name| name.as_str())
                        .map(str::to_string)
                })
        })
        .or_else(|| first_str(value, &["model_id", "modelId", "modelID", "model_name"]))
        .unwrap_or_default();
    let provider = first_str(
        value,
        &["provider", "provider_id", "providerId", "providerID"],
    )
    .or_else(|| {
        model.and_then(|model| {
            model
                .get("provider")
                .or_else(|| model.get("providerID"))
                .and_then(|value| value.as_str())
                .map(str::to_string)
        })
    })
    .unwrap_or_default();
    (model_id, provider)
}

/// Counter keys that identify a usage object anywhere in a payload.
const USAGE_COUNTER_KEYS: &[&str] = &[
    "input",
    "output",
    "input_tokens",
    "output_tokens",
    "inputTokens",
    "outputTokens",
    "prompt_tokens",
    "completion_tokens",
    "promptTokens",
    "completionTokens",
    "prompt_eval_count",
    "eval_count",
    "cached_tokens",
    "reasoning_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
    "total_tokens",
];

fn extract_usage(message: &Value) -> TokenCounts {
    if let Some(usage) = find_usage(message, 0) {
        let tokens = usage_tokens(usage);
        if !tokens.is_zero() {
            return tokens;
        }
    }
    TokenCounts::default()
}

/// Locate a usage object at any depth. Conventional wrappers are checked
/// first, then nested `info` and `metrics` blocks, then any child object.
fn find_usage(value: &Value, depth: usize) -> Option<&Value> {
    if depth > 4 {
        return None;
    }
    let object = value.as_object()?;
    const WRAPPER_KEYS: &[&str] = &[
        "usage",
        "usage_metadata",
        "usageMetadata",
        "token_usage",
        "tokenUsage",
        "metric",
        "metrics",
        "info",
        "tokens",
        "total_token_usage",
    ];
    for key in WRAPPER_KEYS {
        if let Some(inner) = object.get(*key) {
            if inner.is_object() && has_usage_counters(inner) {
                return Some(inner);
            }
        }
    }
    for key in WRAPPER_KEYS {
        if let Some(inner) = object.get(*key) {
            if let Some(found) = find_usage(inner, depth + 1) {
                return Some(found);
            }
        }
    }
    if has_usage_counters(value) {
        return Some(value);
    }
    for inner in object.values() {
        if inner.is_object() {
            if let Some(found) = find_usage(inner, depth + 1) {
                return Some(found);
            }
        }
    }
    None
}

fn has_usage_counters(value: &Value) -> bool {
    value.is_object()
        && USAGE_COUNTER_KEYS
            .iter()
            .any(|key| value.get(*key).is_some())
}

/// Estimate counters from visible content when a harness omits usage data.
/// Four characters per token; assistant text is output, prompts are input.
fn estimate_tokens(message: &Value, role: &str) -> TokenCounts {
    let chars = content_chars(message);
    let estimate = u64::try_from(chars / 4).unwrap_or(0);
    if estimate == 0 {
        return TokenCounts::default();
    }
    if role.eq_ignore_ascii_case("assistant") {
        TokenCounts {
            output: estimate,
            ..TokenCounts::default()
        }
    } else {
        TokenCounts {
            input: estimate,
            ..TokenCounts::default()
        }
    }
}

fn content_chars(message: &Value) -> usize {
    match message.get("content") {
        Some(Value::String(text)) => text.chars().count(),
        Some(Value::Array(blocks)) => blocks.iter().map(block_chars).sum(),
        Some(block @ Value::Object(_)) => block_chars(block),
        _ => 0,
    }
}

fn block_chars(block: &Value) -> usize {
    if let Some(text) = block.get("text").and_then(|value| value.as_str()) {
        return text.chars().count();
    }
    if let Some(text) = block.as_str() {
        return text.chars().count();
    }
    if let Some(content) = block.get("content") {
        if let Some(text) = content.as_str() {
            return text.chars().count();
        }
    }
    0
}

fn usage_tokens(usage: &Value) -> TokenCounts {
    TokenCounts {
        input: first_u64(
            usage,
            &[
                "input",
                "input_tokens",
                "inputTokens",
                "prompt_tokens",
                "promptTokens",
                "prompt_eval_count",
            ],
        ),
        output: first_u64(
            usage,
            &[
                "output",
                "output_tokens",
                "outputTokens",
                "completion_tokens",
                "completionTokens",
                "eval_count",
            ],
        ),
        cache_read: nested_u64(usage, &["cache", "read"])
            .or_else(|| nested_u64(usage, &["cache", "read_tokens"]))
            .or_else(|| nested_u64(usage, &["cache", "readTokens"]))
            .or_else(|| {
                let value = first_u64(
                    usage,
                    &[
                        "cache_read",
                        "cache_read_tokens",
                        "cacheRead",
                        "cacheReadTokens",
                        "cache_read_input_tokens",
                        "cacheReadInputTokens",
                        "cached_tokens",
                        "cachedTokens",
                    ],
                );
                (value > 0).then_some(value)
            })
            .or_else(|| nested_u64(usage, &["prompt_tokens_details", "cached_tokens"]))
            .or_else(|| nested_u64(usage, &["input_tokens_details", "cached_tokens"]))
            .unwrap_or(0),
        cache_write: nested_u64(usage, &["cache", "write"])
            .or_else(|| nested_u64(usage, &["cache", "write_tokens"]))
            .or_else(|| nested_u64(usage, &["cache", "writeTokens"]))
            .or_else(|| {
                let value = first_u64(
                    usage,
                    &[
                        "cache_write",
                        "cache_write_tokens",
                        "cacheWrite",
                        "cacheWriteTokens",
                        "cache_creation_input_tokens",
                        "cacheCreationInputTokens",
                    ],
                );
                (value > 0).then_some(value)
            })
            .unwrap_or(0),
        reasoning: first_u64(
            usage,
            &[
                "reasoning",
                "reasoning_tokens",
                "reasoningTokens",
                "thoughtsTokenCount",
                "reasoningTokenCount",
            ],
        )
        .max(nested_u64(usage, &["completion_tokens_details", "reasoning_tokens"]).unwrap_or(0)),
    }
}

fn first_str(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(item) = value.get(*key) {
            if let Some(text) = item.as_str() {
                if !text.trim().is_empty() {
                    return Some(text.trim().to_string());
                }
            }
        }
    }
    None
}

fn first_u64(value: &Value, keys: &[&str]) -> u64 {
    for key in keys {
        if let Some(item) = value.get(*key) {
            if let Some(number) = item.as_u64() {
                return number;
            }
            if let Some(number) = item.as_f64() {
                if number > 0.0 {
                    return number.round() as u64;
                }
            }
            if let Some(text) = item.as_str() {
                if let Ok(number) = text.parse::<u64>() {
                    return number;
                }
            }
        }
    }
    0
}

fn nested_u64(value: &Value, path: &[&str]) -> Option<u64> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    current.as_u64().or_else(|| {
        current
            .as_f64()
            .map(|number| number.max(0.0).round() as u64)
    })
}

fn extract_timestamp(value: &Value) -> Option<i64> {
    if let Some(time) = value.get("time") {
        if let Some(created) = time.get("created").and_then(|value| value.as_i64()) {
            return Some(normalize_ms(created));
        }
        if let Some(text) = time.as_str() {
            if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(text) {
                return Some(parsed.timestamp_millis());
            }
            if let Ok(number) = text.parse::<i64>() {
                return Some(normalize_ms(number));
            }
        }
    }
    for key in [
        "timestamp",
        "created_at",
        "createdAt",
        "created",
        "ts",
        "started_at",
    ] {
        if let Some(item) = value.get(key) {
            if let Some(number) = item.as_i64() {
                return Some(normalize_ms(number));
            }
            if let Some(text) = item.as_str() {
                if let Ok(number) = text.parse::<i64>() {
                    return Some(normalize_ms(number));
                }
                if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(text) {
                    return Some(parsed.timestamp_millis());
                }
            }
        }
    }
    None
}

fn normalize_ms(raw: i64) -> i64 {
    if raw <= 0 {
        0
    } else if raw < 10_000_000_000 {
        raw.saturating_mul(1000)
    } else {
        raw
    }
}

fn default_project(path: &Path) -> String {
    let mut parent = path.parent();
    if parent
        .and_then(|value| value.file_name())
        .and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case("sessions"))
        .unwrap_or(false)
    {
        parent = parent.and_then(|value| value.parent());
    }
    parent
        .map(|value| value.display().to_string())
        .unwrap_or_else(|| "Unassigned".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_session_messages_tokens_and_tools() {
        let text = r#"{"type":"session","id":"sess-1","cwd":"/work/demo","title":"Demo","timestamp":1700000000}
{"type":"message","message":{"id":"m1","role":"user","timestamp":1700000001,"content":[{"type":"text","text":"hello"}]}}
{"type":"message","message":{"id":"m2","role":"assistant","model":"claude-sonnet-4-5","provider":"anthropic","timestamp":1700000002,"usage":{"input_tokens":100,"output_tokens":50,"cache_read_input_tokens":20},"tool_calls":[{"id":"call-1","function":{"name":"shell"}}],"content":[{"type":"tool_use","id":"call-1","name":"shell"}]}}
"#;
        let events = parse_document("agent-logs", "m-test", Path::new("/tmp/sess-1.jsonl"), text);
        let messages: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Message(record) => Some(record),
                _ => None,
            })
            .collect();
        assert_eq!(messages.len(), 2);
        let assistant = messages
            .iter()
            .find(|message| message.role == "assistant")
            .unwrap();
        assert_eq!(assistant.input_tokens, 100);
        assert_eq!(assistant.output_tokens, 50);
        assert_eq!(assistant.cache_read_tokens, 20);
        assert_eq!(assistant.model, "claude-sonnet-4-5");
        assert_eq!(assistant.project, "/work/demo");

        let tools: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::ToolCall(record) => Some(record),
                _ => None,
            })
            .collect();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "shell");
    }

    #[test]
    fn parses_chat_transcript_json_and_camel_case_usage() {
        let text = r#"{
            "id": "chat-1",
            "title": "Work",
            "cwd": "/work/demo",
            "messages": [
                {"id":"a","role":"user","timestamp":1700000001},
                {"id":"b","role":"assistant","model":"gemma-local","timestamp":1700000002,
                 "usage":{"promptTokens":10,"completionTokens":20,"cacheRead":30,"cacheWrite":4,"reasoningTokens":5}}
            ]
        }"#;
        let events = parse_document(
            "agent-sessions",
            "m-test",
            Path::new("/tmp/chat.json"),
            text,
        );
        let assistant = events
            .iter()
            .find_map(|event| match event {
                Event::Message(record) if record.role == "assistant" => Some(record),
                _ => None,
            })
            .unwrap();
        assert_eq!(assistant.input_tokens, 10);
        assert_eq!(assistant.output_tokens, 20);
        assert_eq!(assistant.cache_read_tokens, 30);
        assert_eq!(assistant.cache_write_tokens, 4);
        assert_eq!(assistant.reasoning_tokens, 5);
        assert_eq!(assistant.session_id, "chat-1");
        assert_eq!(assistant.project, "/work/demo");
    }

    #[test]
    fn parses_wrapped_payload_and_ollama_counters() {
        let text = r#"{"type":"session_meta","payload":{"id":"codex-session","cwd":"/work/codex"}}
{"timestamp":1700000002,"type":"response_item","payload":{"id":"r1","role":"assistant","model":"gpt-5","content":[]}}
{"id":"o1","role":"assistant","model":"qwen3:4b","created_at":1700000003,"prompt_eval_count":12,"eval_count":34}
"#;
        let events = parse_document_harness(
            "agent-sessions",
            "Codex",
            "m-test",
            Path::new("/tmp/rollout.jsonl"),
            text,
        );
        let messages: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Message(record) => Some(record),
                _ => None,
            })
            .collect();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].session_id, "codex-session");
        assert_eq!(messages[0].project, "/work/codex");
        assert_eq!(messages[1].input_tokens, 12);
        assert_eq!(messages[1].output_tokens, 34);
        assert!(messages.iter().all(|message| message.harness == "Codex"));
    }

    #[test]
    fn ignores_config_files_and_non_messages() {
        assert!(!is_candidate(Path::new("/x/config.json"), "config.json"));
        assert!(is_candidate(
            Path::new("/x/session-1.jsonl"),
            "session-1.jsonl"
        ));
        assert!(is_candidate(Path::new("/x/session.db"), "session.db"));
        let events = parse_document(
            "agent-logs",
            "m-test",
            Path::new("/tmp/readme.json"),
            r#"{"settings":{"theme":"dark"}}"#,
        );
        assert!(events.is_empty());
    }

    #[test]
    fn recognizes_function_call_and_tool_use_schemas() {
        let text = r#"{"id":"fc1","role":"assistant","timestamp":1700000000,"function_call":{"name":"shell"}}
{"id":"tu1","role":"assistant","timestamp":1700000001,"tool_use":[{"id":"call-9","name":"read_file"}]}
"#;
        let events = parse_document_harness(
            "agent-sessions",
            "OpenClaw",
            "m-test",
            Path::new("/tmp/claw.jsonl"),
            text,
        );
        let tools: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::ToolCall(record) => Some(record.name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(tools, vec!["shell", "read_file"]);
    }

    #[test]
    fn parses_sqlite_harness_usage_and_tool_calls() {
        let stamp = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("nodeai-harness-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("hermes.db");
        {
            let connection = Connection::open(&path).expect("create db");
            connection
                .execute_batch("CREATE TABLE sessions (id TEXT PRIMARY KEY, payload TEXT);")
                .expect("create schema");
            let payload = r#"{"id":"sess-db","role":"assistant","model":"hermes-1","timestamp":1700000000,
                "usage":{"prompt_tokens":11,"completion_tokens":22,"cached_tokens":4},
                "tool_calls":[{"id":"call-db","function":{"name":"terminal"}}]}"#;
            connection
                .execute(
                    "INSERT INTO sessions (id, payload) VALUES (?1, ?2)",
                    rusqlite::params!["sess-db", payload],
                )
                .expect("insert payload");
        }

        let events = parse_sqlite_harness("agent-logs", "Hermes", "m-test", &path);
        let message = events
            .iter()
            .find_map(|event| match event {
                Event::Message(record) => Some(record),
                _ => None,
            })
            .expect("sqlite message");
        assert_eq!(message.input_tokens, 11);
        assert_eq!(message.output_tokens, 22);
        assert_eq!(message.cache_read_tokens, 4);
        assert_eq!(message.harness, "Hermes");
        let tool = events
            .iter()
            .find_map(|event| match event {
                Event::ToolCall(record) => Some(record),
                _ => None,
            })
            .expect("sqlite tool call");
        assert_eq!(tool.name, "terminal");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_metrics_and_info_usage_objects() {
        let text = r#"{"id":"m1","role":"assistant","timestamp":1700000000,"content":"","info":{"metrics":{"input_tokens":9,"output_tokens":5}}}"#;
        let events = parse_document("agent-logs", "m-test", Path::new("/tmp/info.jsonl"), text);
        let message = events
            .iter()
            .find_map(|event| match event {
                Event::Message(record) => Some(record),
                _ => None,
            })
            .expect("info usage message");
        assert_eq!(message.input_tokens, 9);
        assert_eq!(message.output_tokens, 5);
    }

    #[test]
    fn estimates_tokens_when_usage_is_absent() {
        let text =
            r#"{"id":"m1","role":"assistant","timestamp":1700000000,"content":"abcdefghijklmnop"}"#;
        let events = parse_document("agent-logs", "m-test", Path::new("/tmp/local.jsonl"), text);
        let message = events
            .iter()
            .find_map(|event| match event {
                Event::Message(record) => Some(record),
                _ => None,
            })
            .expect("estimated message");
        assert_eq!(message.output_tokens, 4);
    }

    #[test]
    fn collector_reports_exact_paths_and_respects_depth_four() {
        let stamp = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("nodeai-depth-{}-{stamp}", std::process::id()));
        let shallow = dir.join("d1/d2/d3/d4");
        let too_deep = shallow.join("d5");
        fs::create_dir_all(&too_deep).expect("create nested dirs");
        fs::write(dir.join("session.jsonl"), "").expect("root file");
        fs::write(shallow.join("deep.json"), "{}").expect("depth-4 file");
        fs::write(too_deep.join("ignored.jsonl"), "").expect("depth-5 file");

        let mut collector = JsonlCollector::new(
            "agent-logs",
            "Hermes",
            "Hermes",
            vec![dir.clone()],
            "m-test".to_string(),
        );
        let (_, health) = collector.scan(true, 1);
        assert_eq!(health.state, SourceState::Live);
        assert_eq!(health.files, 2, "depth > 4 must be ignored: {health:?}");
        assert_eq!(health.paths.len(), 2);
        assert!(health
            .paths
            .iter()
            .any(|path| path.ends_with("d1/d2/d3/d4/deep.json")));
        assert!(!health
            .paths
            .iter()
            .any(|path| path.contains("ignored.jsonl")));

        let _ = fs::remove_dir_all(dir);
    }
}
