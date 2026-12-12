//! Local agent event database collector.
//!
//! Supports the current SQLite event store used by local agent runtimes. The
//! schema is inspected at runtime and read with `query_only` enabled. New and
//! revised messages are fetched incrementally so a periodic poll stays cheap
//! even with tens of thousands of stored messages.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, Row};

use crate::core::metrics::{format_int, TokenCounts};
use crate::dataset::model::{Event, MessageRecord, SessionRecord, ToolCallRecord};
use crate::dataset::SOURCE_AGENT_STORE;
use crate::sources::{Collector, SourceHealth, SourceState};

/// One `session_message` row, ordered as selected by `load_messages`.
type MessageRow = (
    String,
    String,
    String,
    i64,
    i64,
    Option<String>,
    Option<String>,
    u64,
    u64,
    u64,
    u64,
    u64,
);

/// One `session_part` tool row, ordered as selected by `load_parts`.
type PartRow = (
    Option<String>,
    String,
    String,
    i64,
    i64,
    i64,
    Option<String>,
);

struct SessionMeta {
    project: String,
    title: String,
    model: String,
    provider: String,
    started_ms: i64,
}

pub struct AgentDbCollector {
    candidates: Vec<PathBuf>,
    harness: &'static str,
    machine_id: String,
    path: Option<PathBuf>,
    connection: Option<Connection>,
    session_meta: HashMap<String, SessionMeta>,
    seen_sessions: HashMap<String, i64>,
    seen_messages: HashMap<String, i64>,
    seen_parts: HashMap<String, i64>,
    last_message_update: i64,
    last_part_update: i64,
    error: Option<String>,
}

impl AgentDbCollector {
    pub fn new(candidates: Vec<PathBuf>, harness: &'static str, machine_id: String) -> Self {
        Self {
            candidates,
            harness,
            machine_id,
            path: None,
            connection: None,
            session_meta: HashMap::new(),
            seen_sessions: HashMap::new(),
            seen_messages: HashMap::new(),
            seen_parts: HashMap::new(),
            last_message_update: 0,
            last_part_update: 0,
            error: None,
        }
    }

    fn candidate(&self) -> Option<PathBuf> {
        if let Some(path) = &self.path {
            if path.is_file() {
                return Some(path.clone());
            }
        }
        self.candidates.iter().find(|path| path.is_file()).cloned()
    }

    fn ensure_connection(&mut self) -> bool {
        let Some(path) = self.candidate() else {
            self.connection = None;
            self.path = None;
            self.error = None;
            return false;
        };

        if self.path.as_ref() == Some(&path) && self.connection.is_some() {
            return true;
        }

        self.connection = None;
        self.path = Some(path.clone());
        self.session_meta.clear();
        self.seen_sessions.clear();
        self.seen_messages.clear();
        self.seen_parts.clear();
        self.last_message_update = 0;
        self.last_part_update = 0;
        self.error = None;

        let connection = match Connection::open(&path) {
            Ok(connection) => connection,
            Err(err) => {
                self.error = Some(format!("cannot open database: {err}"));
                return false;
            }
        };
        let _ = connection.busy_timeout(std::time::Duration::from_millis(750));
        let _ = connection.pragma_update(None, "query_only", "ON");

        let has_messages = table_exists(&connection, "session_message");
        let has_sessions = table_exists(&connection, "session_v2");
        if !has_messages || !has_sessions {
            self.error = Some("unrecognized agent schema; waiting for compatible data".to_string());
            return false;
        }

        self.connection = Some(connection);
        true
    }

    fn load_sessions(&mut self, events: &mut Vec<Event>) -> rusqlite::Result<()> {
        let mut loaded = Vec::new();
        {
            let Some(connection) = self.connection.as_ref() else {
                return Ok(());
            };
            let mut statement = connection.prepare(
                "SELECT s.id, s.title, s.directory, s.model, s.time_created, s.time_updated,
                        COALESCE(NULLIF(p.name, ''), p.worktree, s.directory)
                 FROM session_v2 s
                 LEFT JOIN project p ON p.id = s.project_id",
            )?;
            let rows = statement.query_map([], |row| {
                let id: String = row.get(0)?;
                let title: Option<String> = row.get(1)?;
                let directory: Option<String> = row.get(2)?;
                let model_raw: Option<String> = row.get(3)?;
                let started: i64 = row.get(4)?;
                let updated: i64 = row.get(5)?;
                let project: Option<String> = row.get(6)?;
                Ok((id, title, directory, model_raw, started, updated, project))
            })?;

            for row in rows {
                let (id, title, directory, model_raw, started, updated, project) = row?;
                let (model, provider) = parse_model(model_raw.as_deref());
                let project = project
                    .or(directory)
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "Unassigned".to_string());
                let meta = SessionMeta {
                    project: project.clone(),
                    title: title.unwrap_or_default(),
                    model: model.clone(),
                    provider: provider.clone(),
                    started_ms: started,
                };
                loaded.push((id, project, meta, started, updated));
            }
        }

        for (id, project, meta, started, updated) in loaded {
            self.session_meta.insert(id.clone(), meta);
            if self.seen_sessions.get(&id) == Some(&updated) {
                continue;
            }
            self.seen_sessions.insert(id.clone(), updated);
            let meta = self.session_meta.get(&id).expect("session meta present");
            events.push(Event::Session(
                SessionRecord::new(
                    &self.machine_id,
                    SOURCE_AGENT_STORE,
                    &id,
                    &project,
                    &meta.title,
                    &meta.model,
                    &meta.provider,
                    started,
                    updated,
                )
                .with_harness(self.harness),
            ));
        }
        Ok(())
    }

    fn load_messages(&mut self, force: bool, events: &mut Vec<Event>) -> rusqlite::Result<()> {
        let cutoff = if force { 0 } else { self.last_message_update };
        let collected: Vec<MessageRow> = {
            let Some(connection) = self.connection.as_ref() else {
                return Ok(());
            };
            let mut statement = connection.prepare(
                "SELECT m.id, m.session_id, m.type, m.time_created, m.time_updated,
                        json_extract(m.data, '$.model.id'),
                        json_extract(m.data, '$.model.providerID'),
                        json_extract(m.data, '$.tokens.input'),
                        json_extract(m.data, '$.tokens.output'),
                        json_extract(m.data, '$.tokens.reasoning'),
                        json_extract(m.data, '$.tokens.cache.read'),
                        json_extract(m.data, '$.tokens.cache.write')
                 FROM session_message m
                 WHERE m.type IN ('user', 'assistant') AND m.time_updated >= ?1
                 ORDER BY m.time_updated ASC, m.id ASC",
            )?;
            let rows = statement.query_map([cutoff], |row| {
                let id: String = row.get(0)?;
                let session_id: String = row.get(1)?;
                let role: String = row.get(2)?;
                let created: i64 = row.get(3)?;
                let updated: i64 = row.get(4)?;
                let model: Option<String> = row.get(5)?;
                let provider: Option<String> = row.get(6)?;
                let input = token_value(row, 7)?;
                let output = token_value(row, 8)?;
                let reasoning = token_value(row, 9)?;
                let cache_read = token_value(row, 10)?;
                let cache_write = token_value(row, 11)?;
                Ok((
                    id,
                    session_id,
                    role,
                    created,
                    updated,
                    model,
                    provider,
                    input,
                    output,
                    reasoning,
                    cache_read,
                    cache_write,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut highest_update = self.last_message_update;
        for (
            id,
            session_id,
            role,
            created,
            updated,
            model,
            provider,
            input,
            output,
            reasoning,
            cache_read,
            cache_write,
        ) in collected
        {
            if !force {
                if let Some(seen) = self.seen_messages.get(&id) {
                    if *seen >= updated {
                        continue;
                    }
                }
            }
            self.seen_messages.insert(id.clone(), updated);
            highest_update = highest_update.max(updated);

            let meta = self.session_meta.get(&session_id);
            let project = meta
                .map(|meta| meta.project.as_str())
                .unwrap_or("Unassigned");
            let model = model
                .or_else(|| meta.map(|meta| meta.model.clone()))
                .unwrap_or_default();
            let provider = provider
                .or_else(|| meta.map(|meta| meta.provider.clone()))
                .unwrap_or_default();

            let tokens = TokenCounts {
                input,
                output,
                cache_read,
                cache_write,
                reasoning,
            };
            events.push(Event::Message(
                MessageRecord::new(
                    &self.machine_id,
                    SOURCE_AGENT_STORE,
                    &id,
                    &session_id,
                    project,
                    &role,
                    &model,
                    &provider,
                    created,
                    &tokens,
                )
                .with_harness(self.harness),
            ));
        }
        self.last_message_update = highest_update;
        Ok(())
    }

    fn load_parts(&mut self, force: bool, events: &mut Vec<Event>) -> rusqlite::Result<()> {
        let cutoff = if force { 0 } else { self.last_part_update };
        let collected: Vec<PartRow> = {
            let Some(connection) = self.connection.as_ref() else {
                return Ok(());
            };
            let mut statement = connection.prepare(
                "SELECT p.call_id, p.message_id, p.session_id, p.ordinal, p.time_created,
                        p.time_updated, json_extract(p.data, '$.name')
                 FROM session_part p
                 WHERE p.type = 'tool' AND p.time_updated >= ?1
                 ORDER BY p.time_updated ASC, p.ordinal ASC",
            )?;
            let rows = statement.query_map([cutoff], |row| {
                let call_id: Option<String> = row.get(0)?;
                let message_id: String = row.get(1)?;
                let session_id: String = row.get(2)?;
                let ordinal: i64 = row.get(3)?;
                let created: i64 = row.get(4)?;
                let updated: i64 = row.get(5)?;
                let name: Option<String> = row.get(6)?;
                Ok((
                    call_id, message_id, session_id, ordinal, created, updated, name,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut highest_update = self.last_part_update;
        for (call_id, message_id, session_id, ordinal, created, updated, name) in collected {
            let native_id = call_id
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| format!("{message_id}#{ordinal}"));
            if !force {
                if let Some(seen) = self.seen_parts.get(&native_id) {
                    if *seen >= updated {
                        continue;
                    }
                }
            }
            self.seen_parts.insert(native_id.clone(), updated);
            highest_update = highest_update.max(updated);

            let project = self
                .session_meta
                .get(&session_id)
                .map(|meta| meta.project.as_str())
                .unwrap_or("Unassigned");
            events.push(Event::ToolCall(
                ToolCallRecord::new(
                    &self.machine_id,
                    SOURCE_AGENT_STORE,
                    &native_id,
                    &session_id,
                    &message_id,
                    project,
                    name.as_deref().unwrap_or("tool"),
                    created,
                )
                .with_harness(self.harness),
            ));
        }
        self.last_part_update = highest_update;
        Ok(())
    }

    fn counts(&self) -> (u64, u64, u64) {
        let Some(connection) = self.connection.as_ref() else {
            return (0, 0, 0);
        };
        let sessions = connection
            .query_row("SELECT COUNT(*) FROM session_v2", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0)
            .max(0);
        let messages = connection
            .query_row(
                "SELECT COUNT(*) FROM session_message WHERE type IN ('user', 'assistant')",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0);
        let tools = connection
            .query_row(
                "SELECT COUNT(*) FROM session_part WHERE type = 'tool'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0);
        (
            u64::try_from(sessions).unwrap_or(0),
            u64::try_from(messages).unwrap_or(0),
            u64::try_from(tools).unwrap_or(0),
        )
    }
}

impl Collector for AgentDbCollector {
    fn scan(&mut self, force: bool, now_ms: i64) -> (Vec<Event>, SourceHealth) {
        let mut events = Vec::new();

        if !self.ensure_connection() {
            let state = if self.candidate().is_some() {
                SourceState::Error
            } else {
                SourceState::Missing
            };
            let detail = self
                .error
                .clone()
                .unwrap_or_else(|| "waiting for local agent database".to_string());
            let existing: Vec<String> = self
                .candidates
                .iter()
                .filter(|path| path.is_file())
                .take(crate::sources::MAX_REPORTED_PATHS)
                .map(|path| path.display().to_string())
                .collect();
            let files = existing.len();
            return (
                events,
                SourceHealth::new(SOURCE_AGENT_STORE, self.harness, state, detail, now_ms)
                    .with_paths(files, existing),
            );
        }

        if force {
            self.seen_sessions.clear();
            self.seen_messages.clear();
            self.seen_parts.clear();
            self.last_message_update = 0;
            self.last_part_update = 0;
        }

        let mut error = None;
        if let Err(err) = self.load_sessions(&mut events) {
            error = Some(format!("session query failed: {err}"));
        }
        if error.is_none() {
            if let Err(err) = self.load_messages(force, &mut events) {
                error = Some(format!("message query failed: {err}"));
            }
        }
        if error.is_none() {
            if let Err(err) = self.load_parts(force, &mut events) {
                error = Some(format!("tool query failed: {err}"));
            }
        }
        self.error = error;

        let (sessions, messages, tools) = self.counts();
        let detail = format!(
            "{} sessions · {} messages · {} tools",
            format_int(sessions),
            format_int(messages),
            format_int(tools)
        );
        let state = if self.error.is_some() {
            SourceState::Error
        } else {
            SourceState::Live
        };
        let detail = self.error.clone().unwrap_or(detail);
        let existing: Vec<String> = self
            .candidates
            .iter()
            .filter(|path| path.is_file())
            .take(crate::sources::MAX_REPORTED_PATHS)
            .map(|path| path.display().to_string())
            .collect();
        let files = existing.len();

        (
            events,
            SourceHealth::new(SOURCE_AGENT_STORE, self.harness, state, detail, now_ms)
                .with_paths(files, existing),
        )
    }
}

fn table_exists(connection: &Connection, name: &str) -> bool {
    connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |_| Ok(()),
        )
        .is_ok()
}

fn token_value(row: &Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value: Option<f64> = row.get(index)?;
    Ok(value.unwrap_or(0.0).max(0.0).round() as u64)
}

fn parse_model(raw: Option<&str>) -> (String, String) {
    let Some(raw) = raw else {
        return (String::new(), String::new());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if value.is_object() {
            let id = value
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            let provider = value
                .get("providerID")
                .or_else(|| value.get("providerId"))
                .or_else(|| value.get("provider"))
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            return (id, provider);
        }
    }
    (trimmed.to_string(), String::new())
}

/// Expose a path for diagnostics and tests.
pub fn database_exists(path: &Path) -> bool {
    path.is_file()
}
