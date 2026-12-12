//! Web chat database collector.
//!
//! Reads a `webui.db` SQLite database without modifying it. Only chats whose
//! update timestamp advanced are parsed, and every message is normalized into
//! the shared record format. Missing integrations are safe: the collector
//! reports `waiting` until the database appears.

use std::collections::HashMap;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::core::metrics::{format_int, TokenCounts};
use crate::dataset::model::{exact_hash, Event, MessageRecord, SessionRecord, ToolCallRecord};
use crate::dataset::SOURCE_WEB_CHAT;
use crate::sources::{reported_paths, Collector, SourceHealth, SourceState};

/// Container database path inside the official Open WebUI image.
const DOCKER_DB_PATH: &str = "/app/backend/data/webui.db";
/// How often the live Docker database is re-copied. Docker `cp` reads the file
/// without taking a write lock, so the running container keeps serving chats.
const DOCKER_COPY_INTERVAL_MS: i64 = 3_000;

pub struct WebUiCollector {
    candidates: Vec<PathBuf>,
    harness: &'static str,
    machine_id: String,
    path: Option<PathBuf>,
    connection: Option<Connection>,
    seen_chats: HashMap<String, String>,
    error: Option<String>,
    /// Temporary copy of the container database (`/tmp/nodeai_openwebui.db`).
    docker_copy_path: PathBuf,
    /// Container id and name when a matching Open WebUI container is running.
    docker_container: Option<(String, String)>,
    /// Last successful Docker copy time.
    docker_copied_ms: i64,
    /// Last Docker detection probe time.
    docker_probed_ms: i64,
    /// Last Docker copy error, surfaced in the diagnostics detail.
    docker_error: Option<String>,
    /// Whether `localhost:8080` accepted a TCP connection during this scan.
    port_open: bool,
    /// Docker detection can be disabled for isolated unit tests.
    docker_enabled: bool,
}

impl WebUiCollector {
    pub fn new(candidates: Vec<PathBuf>, harness: &'static str, machine_id: String) -> Self {
        Self {
            candidates,
            harness,
            machine_id,
            path: None,
            connection: None,
            seen_chats: HashMap::new(),
            error: None,
            docker_copy_path: std::env::temp_dir().join("nodeai_openwebui.db"),
            docker_container: None,
            docker_copied_ms: 0,
            docker_probed_ms: 0,
            docker_error: None,
            port_open: false,
            docker_enabled: true,
        }
    }

    /// Disable Docker probing. Used by unit tests so a live container on the
    /// host can never shadow a temporary fixture database.
    pub fn without_docker(mut self) -> Self {
        self.docker_enabled = false;
        self
    }

    fn candidate(&self) -> Option<PathBuf> {
        // A live Docker copy takes priority: it always reflects the running
        // container instead of a stale host-side volume snapshot.
        if self.docker_enabled && self.docker_container.is_some() && self.docker_copy_path.is_file()
        {
            return Some(self.docker_copy_path.clone());
        }
        if let Some(path) = &self.path {
            if path.is_file() {
                return Some(path.clone());
            }
        }
        self.candidates.iter().find(|path| path.is_file()).cloned()
    }

    /// Probe `localhost:8080` and (at most every few seconds) copy the live
    /// database out of a running Open WebUI container.
    fn refresh_docker(&mut self, now_ms: i64) {
        if !self.docker_enabled {
            return;
        }
        self.port_open = probe_port(8080);

        if self.docker_probed_ms != 0
            && now_ms.saturating_sub(self.docker_probed_ms) < DOCKER_COPY_INTERVAL_MS
        {
            return;
        }
        self.docker_probed_ms = now_ms;

        let Some((id, name)) = detect_docker_container() else {
            self.docker_container = None;
            self.docker_error = None;
            return;
        };
        self.docker_container = Some((id.clone(), name));

        let target = self.docker_copy_path.clone();
        let source = format!("{id}:{DOCKER_DB_PATH}");
        // `docker cp` prints `Successfully copied ...` on stdout in many Docker
        // releases. Because this runs while the TUI owns the raw alternate
        // screen, inherited output would write straight into the terminal
        // buffer and shove the frame down. Capturing both streams (and closing
        // stdin) keeps the terminal completely untouched.
        let status = Command::new("docker")
            .arg("cp")
            .arg(&source)
            .arg(&target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match status {
            Ok(status) if status.success() && target.is_file() => {
                self.docker_error = None;
                self.docker_copied_ms = now_ms;
                // Drop the connection so the next scan reopens the refreshed
                // copy. `seen_chats` is kept, so unchanged chats never re-emit.
                self.connection = None;
            }
            Ok(status) => {
                self.docker_error = Some(format!("docker cp exited with {status}"));
            }
            Err(err) => {
                self.docker_error = Some(format!("docker cp failed: {err}"));
            }
        }
    }

    fn existing_candidates(&self) -> Vec<String> {
        let mut paths: Vec<PathBuf> = Vec::new();
        if self.docker_enabled && self.docker_copy_path.is_file() {
            paths.push(self.docker_copy_path.clone());
        }
        for path in &self.candidates {
            if path.is_file() {
                paths.push(path.clone());
            }
        }
        reported_paths(paths.iter())
    }

    fn ensure_connection(&mut self) -> bool {
        let Some(path) = self.candidate() else {
            self.connection = None;
            self.path = None;
            self.error = None;
            return false;
        };
        let same_path = self.path.as_ref() == Some(&path);
        if same_path && self.connection.is_some() {
            return true;
        }

        self.connection = None;
        self.path = Some(path.clone());
        if !same_path {
            self.seen_chats.clear();
        }
        self.error = None;

        // Open read-only so Open WebUI can keep writing while NodeAI watches
        // the same database. NO_MUTEX avoids the shared-cache mutex, which is
        // unnecessary for a single-threaded reader.
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = match Connection::open_with_flags(&path, flags) {
            Ok(connection) => connection,
            Err(err) => {
                self.error = Some(format!("cannot open chat database: {err}"));
                return false;
            }
        };
        let _ = connection.busy_timeout(std::time::Duration::from_millis(750));

        match chat_columns(&connection) {
            Ok(columns) => {
                if !columns.iter().any(|name| name == "id") {
                    self.error = Some("chat database has no id column".to_string());
                    return false;
                }
                if !columns
                    .iter()
                    .any(|name| name == "chat" || name == "content")
                {
                    self.error = Some("chat database has no transcript column".to_string());
                    return false;
                }
            }
            Err(err) => {
                self.error = Some(format!("chat schema unavailable: {err}"));
                return false;
            }
        }

        self.connection = Some(connection);
        true
    }

    fn load_chats(&mut self, force: bool, events: &mut Vec<Event>) -> rusqlite::Result<()> {
        // Chat tables store timestamps inconsistently across installations
        // (integer epochs, RFC 3339 text, SQLite datetime text). Read every row
        // and detect changes with a body fingerprint instead of relying on SQL
        // time comparisons or a mutable update column.
        let collected: Vec<(String, String, String)> = {
            let Some(connection) = self.connection.as_ref() else {
                return Ok(());
            };
            let columns = chat_columns(connection)?;
            let json_column = if columns.iter().any(|name| name == "chat") {
                "chat"
            } else {
                "content"
            };
            let title_column = if columns.iter().any(|name| name == "title") {
                "title"
            } else {
                "''"
            };
            let sql = format!("SELECT id, {json_column}, {title_column} FROM chat ORDER BY id");
            let mut statement = connection.prepare(&sql)?;
            let rows = statement.query_map([], |row| {
                let id: String = row.get(0)?;
                let body: Option<String> = row.get(1)?;
                let title: Option<String> = row.get(2)?;
                Ok((id, body.unwrap_or_default(), title.unwrap_or_default()))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        for (chat_id, body, title) in collected {
            let fingerprint = exact_hash(&["chat", &chat_id, &body, &title]);
            if !force && self.seen_chats.get(&chat_id) == Some(&fingerprint) {
                continue;
            }
            self.seen_chats.insert(chat_id.clone(), fingerprint);
            if body.trim().is_empty() {
                continue;
            }
            let Ok(root) = serde_json::from_str::<Value>(&body) else {
                continue;
            };
            let messages = chat_messages(&root);
            let default_model = chat_model(&root);
            let mut session_started = 0i64;
            let mut session_updated = 0i64;
            let mut session_model = default_model.clone();

            for (native_id, message) in &messages {
                let role = message
                    .get("role")
                    .and_then(|value| value.as_str())
                    .unwrap_or("unknown");
                if !role.eq_ignore_ascii_case("user") && !role.eq_ignore_ascii_case("assistant") {
                    continue;
                }
                let ts = message_timestamp(message);
                if ts > 0 {
                    if session_started == 0 || ts < session_started {
                        session_started = ts;
                    }
                    session_updated = session_updated.max(ts);
                }
                let model = message
                    .get("model")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                    .or_else(|| {
                        message
                            .get("models")
                            .and_then(|value| value.as_array())
                            .and_then(|items| items.first())
                            .and_then(|value| value.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| default_model.clone());
                if !model.is_empty() {
                    session_model = model.clone();
                }
                let mut tokens = extract_usage(message);
                if tokens.is_zero() {
                    // Local models often omit usage metadata. A content-length
                    // estimate keeps those chats visible instead of reporting
                    // zero tokens for real conversations.
                    tokens = estimate_tokens(message, role);
                }
                let native = native_id.clone();

                events.push(Event::Message(
                    MessageRecord::new(
                        &self.machine_id,
                        SOURCE_WEB_CHAT,
                        &native,
                        &chat_id,
                        "Web chats",
                        role,
                        &model,
                        "",
                        ts,
                        &tokens,
                    )
                    .with_harness(self.harness),
                ));

                if role.eq_ignore_ascii_case("assistant") {
                    for (call_index, call) in tool_calls(message).iter().enumerate() {
                        let call_id = call
                            .get("id")
                            .and_then(|value| value.as_str())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("{native}:tool:{call_index}"));
                        let name = call
                            .get("name")
                            .and_then(|value| value.as_str())
                            .or_else(|| {
                                call.get("function")
                                    .and_then(|value| value.get("name"))
                                    .and_then(|value| value.as_str())
                            })
                            .unwrap_or("tool");
                        events.push(Event::ToolCall(
                            ToolCallRecord::new(
                                &self.machine_id,
                                SOURCE_WEB_CHAT,
                                &call_id,
                                &chat_id,
                                &native,
                                "Web chats",
                                name,
                                ts,
                            )
                            .with_harness(self.harness),
                        ));
                    }
                }
            }

            events.push(Event::Session(
                SessionRecord::new(
                    &self.machine_id,
                    SOURCE_WEB_CHAT,
                    &chat_id,
                    "Web chats",
                    &title,
                    &session_model,
                    "",
                    session_started,
                    session_updated,
                )
                .with_harness(self.harness),
            ));
        }

        Ok(())
    }

    fn chat_count(&self) -> u64 {
        let Some(connection) = self.connection.as_ref() else {
            return 0;
        };
        connection
            .query_row("SELECT COUNT(*) FROM chat", [], |row| row.get::<_, i64>(0))
            .ok()
            .and_then(|value| u64::try_from(value.max(0)).ok())
            .unwrap_or(0)
    }
}

impl Collector for WebUiCollector {
    fn scan(&mut self, force: bool, now_ms: i64) -> (Vec<Event>, SourceHealth) {
        let mut events = Vec::new();
        self.refresh_docker(now_ms);

        if !self.ensure_connection() {
            let state = if self.candidate().is_some() {
                SourceState::Error
            } else if self.docker_container.is_some() {
                SourceState::Error
            } else {
                SourceState::Missing
            };
            let mut detail = self
                .error
                .clone()
                .or_else(|| self.docker_error.clone())
                .unwrap_or_else(|| "waiting for web chat database".to_string());
            detail.push_str(&self.status_suffix());
            let paths = self.existing_candidates();
            let files = paths.len();
            return (
                events,
                SourceHealth::new(SOURCE_WEB_CHAT, self.harness, state, detail, now_ms)
                    .with_paths(files, paths),
            );
        }

        if force {
            self.seen_chats.clear();
        }

        if let Err(err) = self.load_chats(force, &mut events) {
            self.error = Some(format!("chat query failed: {err}"));
        } else {
            self.error = None;
        }

        let chats = self.chat_count();
        let state = if self.error.is_some() {
            SourceState::Error
        } else {
            SourceState::Live
        };
        let mut detail = self
            .error
            .clone()
            .unwrap_or_else(|| format!("{} chats", format_int(chats)));
        detail.push_str(&self.status_suffix());
        let paths = self.existing_candidates();
        let files = paths.len();

        (
            events,
            SourceHealth::new(SOURCE_WEB_CHAT, self.harness, state, detail, now_ms)
                .with_paths(files, paths),
        )
    }
}

impl WebUiCollector {
    /// Docker/port suffix appended to the diagnostics detail.
    fn status_suffix(&self) -> String {
        let mut parts = Vec::new();
        if let Some((_, name)) = &self.docker_container {
            parts.push(format!("docker {name}"));
        } else {
            parts.push("docker none".to_string());
        }
        parts.push(format!(
            "port 8080 {}",
            if self.port_open { "open" } else { "closed" }
        ));
        if let Some(error) = &self.docker_error {
            parts.push(error.clone());
        }
        format!(" · {}", parts.join(" · "))
    }
}

/// Match one `docker ps` line against Open WebUI by name, image, or the
/// canonical port `8080`. Returns the container id and name.
pub fn detect_container_line(line: &str) -> Option<(String, String)> {
    let mut parts = line.split_whitespace();
    let id = parts.next()?.to_string();
    if id.is_empty() {
        return None;
    }
    let name = parts.next().unwrap_or("").to_string();
    let remainder = parts.collect::<Vec<_>>().join(" ");
    let haystack = format!("{name} {remainder}").to_ascii_lowercase();
    let matches = haystack.contains("open-webui")
        || haystack.contains("open_webui")
        || haystack.contains("openwebui")
        || remainder.contains("8080");
    matches.then_some((id, name))
}

/// Run `docker ps` and return the first running Open WebUI container.
fn detect_docker_container() -> Option<(String, String)> {
    let output = Command::new("docker")
        .args(["ps", "--format", "{{.ID}} {{.Names}} {{.Image}} {{.Ports}}"])
        // stdout is captured by `output()` for parsing and is never inherited
        // by the terminal; stderr is discarded so daemon warnings cannot leak
        // into the dashboard either.
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().find_map(detect_container_line)
}

/// TCP reachability probe used by the status readout.
fn probe_port(port: u16) -> bool {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&address, Duration::from_millis(60)).is_ok()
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

fn chat_columns(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    if !table_exists(connection, "chat") {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let mut statement = connection.prepare("PRAGMA table_info(chat)")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
    rows.collect()
}

fn chat_messages(root: &Value) -> Vec<(String, Value)> {
    // Newer Open WebUI payloads keep the current branch in a `messages` array
    // and the complete tree in `history.messages`. Read both so switching
    // branches never hides older token usage, and deduplicate by native id.
    let containers = [
        root.get("messages"),
        root.get("history").and_then(|value| value.get("messages")),
    ];
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for container in containers.into_iter().flatten() {
        match container {
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    let native = message_native_id(item, index);
                    if seen.insert(native.clone()) {
                        out.push((native, item.clone()));
                    }
                }
            }
            Value::Object(map) => {
                for (key, item) in map {
                    let native = item
                        .get("id")
                        .and_then(|value| value.as_str())
                        .filter(|value| !value.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| key.clone());
                    if seen.insert(native.clone()) {
                        out.push((native, item.clone()));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn message_native_id(item: &Value, index: usize) -> String {
    item.get("id")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("message-{index}"))
}

fn chat_model(root: &Value) -> String {
    root.get("model")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .or_else(|| {
            root.get("models")
                .and_then(|value| value.as_array())
                .and_then(|items| items.first())
                .and_then(|value| value.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

fn message_timestamp(message: &Value) -> i64 {
    for key in ["timestamp", "created_at", "createdAt", "time", "ts"] {
        if let Some(value) = message.get(key) {
            if let Some(number) = value.as_i64() {
                return normalize_ms(number);
            }
            if let Some(text) = value.as_str() {
                if let Ok(number) = text.parse::<i64>() {
                    return normalize_ms(number);
                }
                if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(text) {
                    return parsed.timestamp_millis();
                }
            }
        }
    }
    0
}

pub fn normalize_ms(raw: i64) -> i64 {
    if raw <= 0 {
        0
    } else if raw < 10_000_000_000 {
        raw.saturating_mul(1000)
    } else {
        raw
    }
}

fn tool_calls(message: &Value) -> Vec<Value> {
    message
        .get("tool_calls")
        .or_else(|| message.get("toolCalls"))
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default()
}

/// Token counter keys that identify a usage object anywhere in a payload.
const USAGE_COUNTER_KEYS: &[&str] = &[
    "input_tokens",
    "output_tokens",
    "prompt_tokens",
    "completion_tokens",
    "prompt_eval_count",
    "eval_count",
    "cached_tokens",
    "reasoning_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
    "promptTokens",
    "completionTokens",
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

/// Locate a usage object at any depth, preferring conventional wrapper keys
/// such as `usage`, `token_usage`, `metrics`, and Open WebUI's `info` block.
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
        "metrics",
        "info",
        "tokens",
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

/// Fallback estimate for messages without usage metadata. Roughly four
/// characters per token; assistant text counts as output, everything else as
/// input.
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
    let input = first_u64(
        usage,
        &[
            "input",
            "input_tokens",
            "prompt_tokens",
            "prompt_eval_count",
            "promptTokenCount",
        ],
    );
    let output = first_u64(
        usage,
        &[
            "output",
            "output_tokens",
            "completion_tokens",
            "eval_count",
            "candidatesTokenCount",
        ],
    );
    let reasoning = first_u64(
        usage,
        &[
            "reasoning",
            "reasoning_tokens",
            "thoughtsTokenCount",
            "reasoningTokenCount",
        ],
    );
    let cache_read = nested_u64(usage, &["cache", "read"])
        .or_else(|| {
            let value = first_u64(
                usage,
                &[
                    "cache_read_input_tokens",
                    "cache_read_tokens",
                    "cached_tokens",
                ],
            );
            (value > 0).then_some(value)
        })
        .or_else(|| nested_u64(usage, &["prompt_tokens_details", "cached_tokens"]))
        .or_else(|| nested_u64(usage, &["input_tokens_details", "cached_tokens"]))
        .unwrap_or(0);
    let cache_write = nested_u64(usage, &["cache", "write"])
        .or_else(|| {
            let value = first_u64(
                usage,
                &["cache_creation_input_tokens", "cache_write_tokens"],
            );
            (value > 0).then_some(value)
        })
        .unwrap_or(0);
    TokenCounts {
        input,
        output,
        cache_read,
        cache_write,
        reasoning,
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_database(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nodeai-webui-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir.join("webui.db")
    }

    #[test]
    fn scans_chats_once_and_reuses_stable_identity() {
        let path = temp_database("scan");
        {
            let connection = Connection::open(&path).expect("create db");
            connection
                .execute_batch(
                    "CREATE TABLE chat (
                        id TEXT PRIMARY KEY,
                        title TEXT,
                        chat TEXT,
                        created_at TEXT,
                        updated_at TEXT
                    );",
                )
                .expect("create schema");
            let body = r#"{"messages":[
                {"id":"u1","role":"user","content":"hello","timestamp":1700000000},
                {"id":"a1","role":"assistant","content":"hi","timestamp":1700000001,
                 "model":"mystery-model",
                 "usage":{"prompt_tokens":100,"completion_tokens":50,"cache_read_input_tokens":20}}
            ]}"#;
            connection
                .execute(
                    "INSERT INTO chat (id, title, chat, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![
                        "chat-1",
                        "Demo",
                        body,
                        "2024-01-01 00:00:00",
                        "2024-01-01 00:00:00"
                    ],
                )
                .expect("insert chat");
        }

        let mut collector =
            WebUiCollector::new(vec![path.clone()], "Open WebUI", "m-test".to_string())
                .without_docker();
        let (events, health) = collector.scan(true, 1_700_000_100_000);
        assert_eq!(health.state, SourceState::Live);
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
            .find(|record| record.role == "assistant")
            .expect("assistant message");
        assert_eq!(assistant.input_tokens, 100);
        assert_eq!(assistant.output_tokens, 50);
        assert_eq!(assistant.cache_read_tokens, 20);
        assert_eq!(assistant.ts_ms, 1_700_000_001_000);

        let (again, _) = collector.scan(false, 1_700_000_200_000);
        assert!(again.is_empty(), "unchanged chats must not re-emit events");

        let _ = fs::remove_dir_all(path.parent().expect("db parent"));
    }

    #[test]
    fn parses_history_map_nested_info_and_estimates_missing_usage() {
        let path = temp_database("history");
        {
            let connection = Connection::open(&path).expect("create db");
            connection
                .execute_batch(
                    "CREATE TABLE chat (
                        id TEXT PRIMARY KEY,
                        title TEXT,
                        chat TEXT
                    );",
                )
                .expect("create schema");
            let body = r#"{"history":{"messages":{
                "user-1":{"role":"user","content":"aaaa bbbb cccc dddd","timestamp":1700000000},
                "assistant-1":{"role":"assistant","content":"abcdefgh","timestamp":1700000001,
                 "info":{"usage":{"prompt_tokens":7,"completion_tokens":3,"cached_tokens":2}}}
            }}}"#;
            connection
                .execute(
                    "INSERT INTO chat (id, title, chat) VALUES (?1, ?2, ?3)",
                    rusqlite::params!["chat-2", "History", body],
                )
                .expect("insert chat");
        }

        let mut collector =
            WebUiCollector::new(vec![path.clone()], "Open WebUI", "m-test".to_string())
                .without_docker();
        let (events, health) = collector.scan(true, 1_700_000_100_000);
        assert_eq!(health.state, SourceState::Live);
        let messages: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Message(record) => Some(record),
                _ => None,
            })
            .collect();
        assert_eq!(messages.len(), 2, "history map messages must be parsed");

        let user = messages
            .iter()
            .find(|record| record.role == "user")
            .expect("user message");
        // No usage metadata: 19 characters / 4 -> 4 estimated input tokens.
        assert_eq!(user.input_tokens, 4);
        assert_eq!(user.output_tokens, 0);

        let assistant = messages
            .iter()
            .find(|record| record.role == "assistant")
            .expect("assistant message");
        assert_eq!(assistant.input_tokens, 7);
        assert_eq!(assistant.output_tokens, 3);
        assert_eq!(assistant.cache_read_tokens, 2);

        let _ = fs::remove_dir_all(path.parent().expect("db parent"));
    }

    #[test]
    fn detects_open_webui_containers_by_name_or_port() {
        assert_eq!(
            detect_container_line(
                "a3d397fda66f open-webui ghcr.io/open-webui/open-webui:main 0.0.0.0:8080->8080/tcp"
            ),
            Some(("a3d397fda66f".to_string(), "open-webui".to_string()))
        );
        assert_eq!(
            detect_container_line("abc123 proxy nginx 0.0.0.0:8080->80/tcp"),
            Some(("abc123".to_string(), "proxy".to_string()))
        );
        assert_eq!(detect_container_line("def456 redis redis:7 6379/tcp"), None);
    }

    #[test]
    fn parses_ollama_counters_and_top_level_usage() {
        let path = temp_database("ollama");
        {
            let connection = Connection::open(&path).expect("create db");
            connection
                .execute_batch("CREATE TABLE chat (id TEXT PRIMARY KEY, title TEXT, chat TEXT);")
                .expect("create schema");
            let body = r#"{"messages":[
                {"id":"u1","role":"user","content":"hi","timestamp":1700000000},
                {"id":"a1","role":"assistant","content":"hello","timestamp":1700000001,
                 "prompt_eval_count":12,"eval_count":34}
            ]}"#;
            connection
                .execute(
                    "INSERT INTO chat (id, title, chat) VALUES (?1, ?2, ?3)",
                    rusqlite::params!["chat-3", "Ollama", body],
                )
                .expect("insert chat");
        }

        let mut collector =
            WebUiCollector::new(vec![path.clone()], "Open WebUI", "m-test".to_string())
                .without_docker();
        let (events, health) = collector.scan(true, 1_700_000_100_000);
        assert_eq!(health.state, SourceState::Live);
        assert_eq!(health.files, 1);
        assert_eq!(health.paths.len(), 1);
        let assistant = events
            .iter()
            .find_map(|event| match event {
                Event::Message(record) if record.role == "assistant" => Some(record),
                _ => None,
            })
            .expect("assistant message");
        assert_eq!(assistant.input_tokens, 12);
        assert_eq!(assistant.output_tokens, 34);

        let _ = fs::remove_dir_all(path.parent().expect("db parent"));
    }
}
