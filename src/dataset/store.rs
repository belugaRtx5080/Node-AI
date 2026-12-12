//! Portable, deduplicated event storage.
//!
//! Events are appended to `events.jsonl` and mirrored into `nodeai.db`
//! (SQLite). Both files live in the data directory, and both carry the machine
//! identifier on every record. Loading is tolerant: a truncated tail in the
//! JSONL log is skipped, and SQLite rows missing from the log are repaired.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{Local, TimeZone, Timelike};
use rusqlite::{params, Connection, OptionalExtension};

use crate::achievements::{is_code_edit_tool, AchievementStats};
use crate::core::metrics::{CostTotals, TokenCounts, UsageTotals};
use crate::core::time_window::TimeWindow;
use crate::dataset::model::{harness_display, Event, MessageRecord, SessionRecord, ToolCallRecord};
use crate::pricing;

/// One tool name and its exact call count inside a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolUsage {
    pub name: String,
    pub calls: u64,
}

/// One row in a grouped report (model, project, source).
#[derive(Debug, Clone)]
pub struct UsageGroup {
    pub key: String,
    pub secondary: String,
    pub totals: UsageTotals,
    pub cost: CostTotals,
    /// Tool calls attributed to this group, sorted by call count.
    pub tools: Vec<ToolUsage>,
    /// Model that burned the most tokens in this group.
    pub top_model: String,
}

#[derive(Debug, Clone)]
pub struct DayUsage {
    pub date: String,
    pub totals: UsageTotals,
    pub cost: CostTotals,
    /// Model that burned the most tokens on this day.
    pub top_model: String,
}

/// One day of usage attributed to a single model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelDaily {
    pub date: String,
    pub tokens: u64,
    pub usd_micros: u64,
}

/// One harness that drove a single model, with exact tokens and messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelHarnessUsage {
    pub name: String,
    pub tokens: u64,
    pub messages: u64,
}

/// Complete profile for one detected model, used by the `[9 Models Hub]` tab.
#[derive(Debug, Clone)]
pub struct ModelProfile {
    pub name: String,
    pub provider: String,
    pub totals: UsageTotals,
    pub cost: CostTotals,
    /// Resolved catalog tier, including rates and the family icon category.
    pub price: &'static pricing::PriceRule,
    /// True when the route is free (`:free`, `-free`): `$0.00` actual spend.
    pub free_route: bool,
    /// Daily token and spend series for the active window, oldest first.
    pub daily: Vec<ModelDaily>,
    /// Harnesses that used this model, ranked by tokens.
    pub harnesses: Vec<ModelHarnessUsage>,
    /// Tools attributed through the model's sessions, ranked by calls.
    pub tools: Vec<ToolUsage>,
}

/// Hour-of-day profile row. `hour` is the local wall-clock hour (0-23).
#[derive(Debug, Clone)]
pub struct HourUsage {
    pub hour: u8,
    pub totals: UsageTotals,
    pub cost: CostTotals,
    /// Model that burned the most tokens during this hour.
    pub top_model: String,
}

#[derive(Debug, Clone)]
pub struct Summary {
    pub window: TimeWindow,
    pub start_ms: Option<i64>,
    pub generated_ms: i64,
    pub totals: UsageTotals,
    pub cost: CostTotals,
    pub by_model: Vec<UsageGroup>,
    /// Rich per-model profiles for the interactive Models Hub.
    pub model_profiles: Vec<ModelProfile>,
    pub by_day: Vec<DayUsage>,
    pub by_project: Vec<UsageGroup>,
    pub by_source: Vec<UsageGroup>,
    /// Ranked harness breakdown with exact tokens, sessions, and spend.
    pub by_harness: Vec<UsageGroup>,
    /// Tool-call frequency inside the active window.
    pub by_tool: Vec<ToolUsage>,
    /// Local hour-of-day profile (always 24 rows) for the active window.
    pub by_hour: Vec<HourUsage>,
    /// Every active day ever recorded, oldest first. Drives the contribution
    /// heatmap and the active streak independently of the selected window.
    pub history_by_day: Vec<DayUsage>,
    /// Lifetime token totals per harness label, unaffected by the active
    /// window. Used by the live harness status diagnostics.
    pub all_time_harness_tokens: Vec<(String, u64)>,
    pub all_time_totals: UsageTotals,
    pub all_time_cost: CostTotals,
    pub all_time_models: u64,
    /// Agent tool calls that modified a source file.
    pub all_time_code_edits: u64,
    /// Messages with the `user` role, counted as prompts sent.
    pub all_time_prompts: u64,
    /// Largest cache-read count observed on a single message.
    pub all_time_max_cache_read: u64,
    /// Prompts sent between midnight and 06:00 local time.
    pub all_time_night_messages: u64,
}

impl Summary {
    /// Exact lifetime counters for achievements and progression titles.
    pub fn achievement_stats(&self) -> AchievementStats {
        let mut stats = AchievementStats::new(&self.all_time_totals);
        stats.code_edits = self.all_time_code_edits;
        stats.prompts = self.all_time_prompts;
        stats.max_cache_read = self.all_time_max_cache_read;
        stats.night_messages = self.all_time_night_messages;
        stats
    }

    /// Cached input tokens in the active window.
    pub fn cached_tokens(&self) -> u64 {
        self.totals.tokens.cache_read
    }

    /// Input tokens that were not served from cache.
    pub fn uncached_tokens(&self) -> u64 {
        self.totals.tokens.input
    }

    /// Consecutive active days ending today (or yesterday when today is still
    /// empty). Days with messages or tool calls count as active.
    pub fn active_streak(&self, today: chrono::NaiveDate) -> u64 {
        let active: HashSet<&str> = self
            .history_by_day
            .iter()
            .filter(|day| day.totals.messages > 0 || day.totals.tool_calls > 0)
            .map(|day| day.date.as_str())
            .collect();
        if active.is_empty() {
            return 0;
        }
        let today_key = today.format("%Y-%m-%d").to_string();
        let yesterday_key = (today - chrono::Duration::days(1))
            .format("%Y-%m-%d")
            .to_string();
        let mut cursor = if active.contains(today_key.as_str()) {
            today
        } else if active.contains(yesterday_key.as_str()) {
            today - chrono::Duration::days(1)
        } else {
            return 0;
        };
        let mut streak = 0u64;
        loop {
            let key = cursor.format("%Y-%m-%d").to_string();
            if !active.contains(key.as_str()) {
                break;
            }
            streak = streak.saturating_add(1);
            cursor -= chrono::Duration::days(1);
        }
        streak
    }

    /// A zeroed summary for the requested window. The dashboard renders this
    /// immediately on startup, before the background sync thread has published
    /// its first real snapshot, so the first frame never has to block.
    pub fn empty(window: TimeWindow, now_ms: i64) -> Self {
        Self {
            window,
            start_ms: window.start_ms(now_ms),
            generated_ms: now_ms,
            totals: UsageTotals::default(),
            cost: CostTotals::default(),
            by_model: Vec::new(),
            model_profiles: Vec::new(),
            by_day: Vec::new(),
            by_project: Vec::new(),
            by_source: Vec::new(),
            by_harness: Vec::new(),
            by_tool: Vec::new(),
            by_hour: (0u8..24)
                .map(|hour| HourUsage {
                    hour,
                    totals: UsageTotals::default(),
                    cost: CostTotals::default(),
                    top_model: String::new(),
                })
                .collect(),
            history_by_day: Vec::new(),
            all_time_harness_tokens: Vec::new(),
            all_time_totals: UsageTotals::default(),
            all_time_cost: CostTotals::default(),
            all_time_models: 0,
            all_time_code_edits: 0,
            all_time_prompts: 0,
            all_time_max_cache_read: 0,
            all_time_night_messages: 0,
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct IngestReport {
    pub scanned: u64,
    pub applied: u64,
}

#[derive(Default)]
struct GroupAcc {
    tokens: TokenCounts,
    messages: u64,
    tool_calls: u64,
    sessions: HashSet<String>,
    cost: CostTotals,
    tools: HashMap<String, u64>,
    models: HashMap<String, u64>,
}

impl GroupAcc {
    fn add_message(&mut self, message: &MessageRecord) {
        let tokens = message.tokens();
        self.tokens.add_assign(&tokens);
        self.messages = self.messages.saturating_add(1);
        self.sessions.insert(message.session_id.clone());
        let model = if message.model.trim().is_empty() {
            "unknown".to_string()
        } else {
            message.model.clone()
        };
        let entry = self.models.entry(model).or_insert(0);
        *entry = entry.saturating_add(tokens.total());
        let quote = pricing::quote(&message.provider, &message.model, &tokens);
        self.cost.api_micros = self.cost.api_micros.saturating_add(quote.api_micros);
        self.cost.local_micros = self.cost.local_micros.saturating_add(quote.local_micros);
        self.cost.cache_saved_micros = self
            .cost
            .cache_saved_micros
            .saturating_add(quote.cache_saved_micros);
    }

    fn add_tool(&mut self, tool: &ToolCallRecord) {
        self.tool_calls = self.tool_calls.saturating_add(1);
        self.sessions.insert(tool.session_id.clone());
        let entry = self.tools.entry(tool.name.clone()).or_insert(0);
        *entry = entry.saturating_add(1);
    }

    fn add_session(&mut self, session: &SessionRecord) {
        self.sessions.insert(session.native_id.clone());
    }

    fn totals(&self) -> UsageTotals {
        UsageTotals {
            tokens: self.tokens,
            messages: self.messages,
            tool_calls: self.tool_calls,
            sessions: u64::try_from(self.sessions.len()).unwrap_or(u64::MAX),
        }
    }

    /// Model that burned the most tokens in this accumulator.
    fn top_model(&self) -> String {
        self.models
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
            .map(|(model, _)| model.clone())
            .unwrap_or_default()
    }

    /// Tool counts sorted by frequency, highest first, limited to `limit`.
    fn tool_list(&self, limit: usize) -> Vec<ToolUsage> {
        let mut tools: Vec<ToolUsage> = self
            .tools
            .iter()
            .map(|(name, calls)| ToolUsage {
                name: name.clone(),
                calls: *calls,
            })
            .collect();
        tools.sort_by(|a, b| b.calls.cmp(&a.calls).then_with(|| a.name.cmp(&b.name)));
        tools.truncate(limit);
        tools
    }
}

/// Per-model accumulator that also keeps a daily series and a harness split.
#[derive(Default)]
struct ModelAcc {
    tokens: TokenCounts,
    messages: u64,
    tool_calls: u64,
    sessions: HashSet<String>,
    cost: CostTotals,
    tools: HashMap<String, u64>,
    days: BTreeMap<String, (u64, u64)>,
    harnesses: HashMap<String, (u64, u64)>,
    /// Provider token counts, so merged profiles can name their dominant route.
    providers: HashMap<String, u64>,
}

impl ModelAcc {
    fn add_message(&mut self, message: &MessageRecord) {
        let tokens = message.tokens();
        self.tokens.add_assign(&tokens);
        self.messages = self.messages.saturating_add(1);
        self.sessions.insert(message.session_id.clone());

        let quote = pricing::quote(&message.provider, &message.model, &tokens);
        self.cost.api_micros = self.cost.api_micros.saturating_add(quote.api_micros);
        self.cost.local_micros = self.cost.local_micros.saturating_add(quote.local_micros);
        self.cost.cache_saved_micros = self
            .cost
            .cache_saved_micros
            .saturating_add(quote.cache_saved_micros);

        if message.ts_ms > 0 {
            let entry = self.days.entry(day_key(message.ts_ms)).or_insert((0, 0));
            entry.0 = entry.0.saturating_add(tokens.total());
            entry.1 = entry
                .1
                .saturating_add(quote.api_micros.saturating_add(quote.local_micros));
        }

        let harness = harness_display(&message.harness, &message.source);
        let entry = self.harnesses.entry(harness).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(tokens.total());
        entry.1 = entry.1.saturating_add(1);

        let provider = self.providers.entry(message.provider.clone()).or_insert(0);
        *provider = provider.saturating_add(tokens.total());
    }

    fn totals(&self) -> UsageTotals {
        UsageTotals {
            tokens: self.tokens,
            messages: self.messages,
            tool_calls: self.tool_calls,
            sessions: u64::try_from(self.sessions.len()).unwrap_or(u64::MAX),
        }
    }
}

struct CacheEntry {
    revision: u64,
    bucket: i64,
    summary: Summary,
}

pub struct Store {
    data_dir: PathBuf,
    machine_id: String,
    events_path: PathBuf,
    events_file: File,
    db: Option<Connection>,
    db_warning: Option<String>,
    sessions: HashMap<String, SessionRecord>,
    messages: HashMap<String, MessageRecord>,
    tool_calls: HashMap<String, ToolCallRecord>,
    revision: u64,
    cache: HashMap<TimeWindow, CacheEntry>,
}

impl Store {
    /// Open (or create) a portable data directory and load every known event.
    pub fn open(data_dir: impl AsRef<Path>, machine_id: String) -> Result<Self> {
        let data_dir = data_dir.as_ref().to_path_buf();
        fs::create_dir_all(&data_dir)
            .with_context(|| format!("cannot create data directory {}", data_dir.display()))?;

        let events_path = data_dir.join("events.jsonl");
        let events_file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&events_path)
            .with_context(|| format!("cannot open {}", events_path.display()))?;

        let mut store = Self {
            data_dir,
            machine_id,
            events_path,
            events_file,
            db: None,
            db_warning: None,
            sessions: HashMap::new(),
            messages: HashMap::new(),
            tool_calls: HashMap::new(),
            revision: 1,
            cache: HashMap::new(),
        };

        store.load_jsonl();
        store.open_sqlite();
        store.write_meta();
        Ok(store)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn machine_id(&self) -> &str {
        &self.machine_id
    }

    pub fn warning(&self) -> Option<&str> {
        self.db_warning.as_deref()
    }

    pub fn stored_events(&self) -> u64 {
        let count = self.sessions.len() + self.messages.len() + self.tool_calls.len();
        u64::try_from(count).unwrap_or(u64::MAX)
    }

    pub fn stored_messages(&self) -> u64 {
        u64::try_from(self.messages.len()).unwrap_or(u64::MAX)
    }

    /// Snapshot every in-memory event, ordered by timestamp, for portable
    /// backups and cross-machine sync.
    pub fn all_events(&self) -> Vec<Event> {
        let mut events: Vec<Event> = self
            .sessions
            .values()
            .cloned()
            .map(Event::Session)
            .chain(self.messages.values().cloned().map(Event::Message))
            .chain(self.tool_calls.values().cloned().map(Event::ToolCall))
            .collect();
        events.sort_by(|a, b| {
            a.timestamp_ms()
                .cmp(&b.timestamp_ms())
                .then_with(|| a.id().cmp(b.id()))
        });
        events
    }

    /// Merge a batch produced by a portable backup file. Identity hashes make
    /// this idempotent across machines.
    pub fn merge_backup(&mut self, events: Vec<Event>) -> IngestReport {
        self.ingest(events)
    }

    /// Remove every event from the in-memory maps, the JSONL log, and the
    /// SQLite mirror. Used by `Replace Current Database` after the caller has
    /// written a safety snapshot, and by `Reset Local Stats`.
    pub fn clear_events(&mut self) -> Result<()> {
        self.events_file
            .set_len(0)
            .context("cannot truncate events.jsonl")?;
        self.events_file
            .seek(SeekFrom::Start(0))
            .context("cannot rewind events.jsonl")?;
        self.events_file
            .flush()
            .context("cannot flush events.jsonl")?;

        if let Some(connection) = self.db.as_ref() {
            connection
                .execute("DELETE FROM events", [])
                .context("cannot clear the sqlite mirror")?;
        } else {
            // Without a live connection, remove the stale mirror so a later
            // reopen cannot resurrect the rows that were just cleared.
            let _ = fs::remove_file(self.data_dir.join("nodeai.db"));
        }

        self.sessions.clear();
        self.messages.clear();
        self.tool_calls.clear();
        self.cache.clear();
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    /// Replace the whole dataset with imported events. Deduplication still
    /// applies inside the imported batch, and tracking continues immediately
    /// from the new baseline.
    pub fn replace_with(&mut self, events: Vec<Event>) -> Result<IngestReport> {
        self.clear_events()?;
        Ok(self.ingest(events))
    }

    /// Zero out every local statistic while keeping the data directory and its
    /// metadata intact.
    pub fn reset_stats(&mut self) -> Result<()> {
        self.clear_events()
    }

    /// Ingest a batch, appending only new or revised records. Logical identity
    /// hashes prevent duplicates; revised token counters update one row.
    pub fn ingest(&mut self, events: Vec<Event>) -> IngestReport {
        let mut report = IngestReport {
            scanned: u64::try_from(events.len()).unwrap_or(u64::MAX),
            applied: 0,
        };
        let mut changed = Vec::new();

        for event in events {
            if self.event_changed(&event) {
                changed.push(event);
            }
        }
        if changed.is_empty() {
            return report;
        }

        let mut log = String::new();
        for event in &changed {
            match serde_json::to_string(event) {
                Ok(line) => {
                    log.push_str(&line);
                    log.push('\n');
                }
                Err(err) => {
                    self.db_warning = Some(format!("could not serialize event: {err}"));
                }
            }
        }

        if let Err(err) = self.events_file.write_all(log.as_bytes()) {
            self.db_warning = Some(format!("jsonl append failed: {err}"));
        }
        if let Err(err) = self.events_file.flush() {
            self.db_warning = Some(format!("jsonl flush failed: {err}"));
        }

        self.mirror_sqlite(&changed);

        for event in changed {
            self.upsert_memory(event);
            report.applied = report.applied.saturating_add(1);
        }
        self.revision = self.revision.wrapping_add(1);
        report
    }

    fn event_changed(&self, event: &Event) -> bool {
        match event {
            Event::Session(record) => self.sessions.get(&record.id) != Some(record),
            Event::Message(record) => self.messages.get(&record.id) != Some(record),
            Event::ToolCall(record) => self.tool_calls.get(&record.id) != Some(record),
        }
    }

    fn contains_id(&self, id: &str) -> bool {
        self.sessions.contains_key(id)
            || self.messages.contains_key(id)
            || self.tool_calls.contains_key(id)
    }

    fn upsert_memory(&mut self, event: Event) {
        match event {
            Event::Session(record) => {
                self.sessions.insert(record.id.clone(), record);
            }
            Event::Message(record) => {
                self.messages.insert(record.id.clone(), record);
            }
            Event::ToolCall(record) => {
                self.tool_calls.insert(record.id.clone(), record);
            }
        }
    }

    fn load_jsonl(&mut self) {
        let file = match File::open(&self.events_path) {
            Ok(file) => file,
            Err(_) => return,
        };
        let reader = BufReader::new(file);
        let mut skipped = 0u64;

        for line in reader.lines() {
            let line = match line {
                Ok(line) => line,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<Event>(trimmed) {
                Ok(event) => self.upsert_memory(event),
                Err(_) => {
                    // Tolerate a truncated final line or a manually edited row.
                    skipped += 1;
                }
            }
        }

        if skipped > 0 {
            self.db_warning = Some(format!(
                "skipped {skipped} unreadable event line(s) in {}",
                self.events_path.display()
            ));
        }
    }

    fn open_sqlite(&mut self) {
        let path = self.data_dir.join("nodeai.db");
        let connection = match Connection::open(&path) {
            Ok(connection) => connection,
            Err(err) => {
                self.db_warning = Some(format!("sqlite unavailable, jsonl only: {err}"));
                return;
            }
        };
        let _ = connection.busy_timeout(std::time::Duration::from_millis(750));
        let _ = connection.pragma_update(None, "journal_mode", "DELETE");
        let _ = connection.pragma_update(None, "synchronous", "NORMAL");

        let schema = "CREATE TABLE IF NOT EXISTS events (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                source TEXT NOT NULL,
                session_id TEXT NOT NULL,
                ts_ms INTEGER NOT NULL,
                machine_id TEXT NOT NULL,
                data TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS events_ts_idx ON events(ts_ms);
            CREATE INDEX IF NOT EXISTS events_source_idx ON events(source);";
        if let Err(err) = connection.execute_batch(schema) {
            self.db_warning = Some(format!("sqlite schema failed, jsonl only: {err}"));
            return;
        }

        // Repair the JSONL log from SQLite when records are missing from it.
        let mut missing: Vec<Event> = Vec::new();
        {
            let mut statement =
                match connection.prepare("SELECT data FROM events ORDER BY ts_ms, id") {
                    Ok(statement) => statement,
                    Err(err) => {
                        self.db_warning = Some(format!("sqlite read failed, jsonl only: {err}"));
                        return;
                    }
                };
            let rows = statement.query_map([], |row| row.get::<_, String>(0));
            if let Ok(rows) = rows {
                for data in rows.flatten() {
                    if let Ok(event) = serde_json::from_str::<Event>(&data) {
                        if !self.contains_id(event.id()) {
                            self.upsert_memory(event.clone());
                            missing.push(event);
                        }
                    }
                }
            }
        }

        if !missing.is_empty() {
            let mut log = String::new();
            for event in &missing {
                if let Ok(line) = serde_json::to_string(event) {
                    log.push_str(&line);
                    log.push('\n');
                }
            }
            let _ = self.events_file.write_all(log.as_bytes());
            let _ = self.events_file.flush();
        }

        self.db = Some(connection);
    }

    fn mirror_sqlite(&mut self, events: &[Event]) {
        let Some(connection) = self.db.as_mut() else {
            return;
        };
        if let Err(err) = write_events_sqlite(connection, events) {
            self.db_warning = Some(format!("sqlite mirror failed: {err}"));
        }
    }

    fn write_meta(&self) {
        let path = self.data_dir.join("nodeai.json");
        if path.exists() {
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        let meta = serde_json::json!({
            "schema": 1,
            "format": "nodeai-events-v1",
            "app": "NodeAI",
            "version": env!("CARGO_PKG_VERSION"),
            "created_ms": now,
        });
        let _ = fs::write(path, format!("{meta}\n"));
    }

    /// Return a cached summary for the requested window. The cache refreshes
    /// when events change and at least every fifteen seconds.
    pub fn summary(&mut self, window: TimeWindow, now_ms: i64) -> &Summary {
        let bucket = now_ms.div_euclid(15_000);
        let fresh = self
            .cache
            .get(&window)
            .map(|entry| entry.revision == self.revision && entry.bucket == bucket)
            .unwrap_or(false);

        if !fresh {
            let summary = self.compute_summary(window, now_ms);
            self.cache.insert(
                window,
                CacheEntry {
                    revision: self.revision,
                    bucket,
                    summary,
                },
            );
        }
        &self.cache.get(&window).expect("summary cached").summary
    }

    fn compute_summary(&self, window: TimeWindow, now_ms: i64) -> Summary {
        let start_ms = window.start_ms(now_ms);
        let in_window = |ts: i64| start_ms.map(|start| ts >= start).unwrap_or(true);

        let mut totals = GroupAcc::default();
        let mut models: HashMap<(String, String), GroupAcc> = HashMap::new();
        let mut model_accs: HashMap<(String, bool), ModelAcc> = HashMap::new();
        let mut session_models: HashMap<String, HashMap<(String, bool), u64>> = HashMap::new();
        let mut projects: HashMap<String, GroupAcc> = HashMap::new();
        let mut sources: HashMap<String, GroupAcc> = HashMap::new();
        let mut harnesses: HashMap<String, GroupAcc> = HashMap::new();
        let mut days: BTreeMap<String, GroupAcc> = BTreeMap::new();
        let mut hours: BTreeMap<u8, GroupAcc> = BTreeMap::new();

        for message in self.messages.values() {
            if !in_window(message.ts_ms) {
                continue;
            }
            totals.add_message(message);

            let model_key = (
                if message.model.is_empty() {
                    "unknown".to_string()
                } else {
                    message.model.clone()
                },
                message.provider.clone(),
            );
            models
                .entry(model_key.clone())
                .or_default()
                .add_message(message);
            // The hub merges the same weights reported under different
            // provider labels (for example an empty provider and `ollama`),
            // while keeping hosted and local inference separate for pricing.
            let local = pricing::table::resolve(&model_key.1, &model_key.0).local;
            let hub_key = (model_key.0.clone(), local);
            model_accs
                .entry(hub_key.clone())
                .or_default()
                .add_message(message);
            session_models
                .entry(message.session_id.clone())
                .or_default()
                .entry(hub_key)
                .and_modify(|tokens| *tokens = tokens.saturating_add(message.tokens().total()))
                .or_insert_with(|| message.tokens().total());

            projects
                .entry(message.project.clone())
                .or_default()
                .add_message(message);

            sources
                .entry(message.source.clone())
                .or_default()
                .add_message(message);

            harnesses
                .entry(harness_display(&message.harness, &message.source))
                .or_default()
                .add_message(message);

            if message.ts_ms > 0 {
                days.entry(day_key(message.ts_ms))
                    .or_default()
                    .add_message(message);
                if let Some(hour) = hour_of_day(message.ts_ms) {
                    hours.entry(hour).or_default().add_message(message);
                }
            }
        }

        for tool in self.tool_calls.values() {
            if !in_window(tool.ts_ms) {
                continue;
            }
            totals.add_tool(tool);
            // Tools do not carry a model. Attribute each call to the model that
            // burned the most tokens in the same session.
            let dominant = session_models
                .get(&tool.session_id)
                .and_then(|per_session| {
                    per_session
                        .iter()
                        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
                        .map(|(key, _)| key.clone())
                });
            if let Some(key) = dominant {
                if let Some(acc) = model_accs.get_mut(&key) {
                    acc.tool_calls = acc.tool_calls.saturating_add(1);
                    let entry = acc.tools.entry(tool.name.clone()).or_insert(0);
                    *entry = entry.saturating_add(1);
                }
            }
            projects
                .entry(tool.project.clone())
                .or_default()
                .add_tool(tool);
            sources
                .entry(tool.source.clone())
                .or_default()
                .add_tool(tool);
            harnesses
                .entry(harness_display(&tool.harness, &tool.source))
                .or_default()
                .add_tool(tool);
            if tool.ts_ms > 0 {
                days.entry(day_key(tool.ts_ms)).or_default().add_tool(tool);
                if let Some(hour) = hour_of_day(tool.ts_ms) {
                    hours.entry(hour).or_default().add_tool(tool);
                }
            }
        }

        for session in self.sessions.values() {
            // A session belongs to a window when it was active in it, not only
            // when it started there.
            let activity_ms = session.updated_ms.max(session.started_ms);
            if in_window(activity_ms) {
                totals.add_session(session);
                projects
                    .entry(session.project.clone())
                    .or_default()
                    .add_session(session);
                sources
                    .entry(session.source.clone())
                    .or_default()
                    .add_session(session);
                harnesses
                    .entry(harness_display(&session.harness, &session.source))
                    .or_default()
                    .add_session(session);
            }
        }

        let mut by_model: Vec<UsageGroup> = models
            .into_iter()
            .map(|((model, provider), acc)| UsageGroup {
                key: model,
                secondary: provider,
                totals: acc.totals(),
                cost: acc.cost,
                top_model: acc.top_model(),
                tools: acc.tool_list(8),
            })
            .collect();
        by_model.sort_by(|a, b| {
            b.totals
                .tokens
                .total()
                .cmp(&a.totals.tokens.total())
                .then_with(|| a.key.cmp(&b.key))
                .then_with(|| a.secondary.cmp(&b.secondary))
        });

        let mut model_profiles: Vec<ModelProfile> = model_accs
            .into_iter()
            .map(|((name, _local), acc)| {
                let totals = acc.totals();
                let cost = acc.cost;
                let provider = acc
                    .providers
                    .iter()
                    .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
                    .map(|(provider, _)| provider.clone())
                    .unwrap_or_default();
                let mut daily: Vec<ModelDaily> = acc
                    .days
                    .into_iter()
                    .map(|(date, (tokens, usd_micros))| ModelDaily {
                        date,
                        tokens,
                        usd_micros,
                    })
                    .collect();
                daily.sort_by(|a, b| a.date.cmp(&b.date));

                let mut ranked: Vec<ModelHarnessUsage> = acc
                    .harnesses
                    .into_iter()
                    .map(|(name, (tokens, messages))| ModelHarnessUsage {
                        name,
                        tokens,
                        messages,
                    })
                    .collect();
                ranked.sort_by(|a, b| {
                    b.tokens
                        .cmp(&a.tokens)
                        .then_with(|| b.messages.cmp(&a.messages))
                        .then_with(|| a.name.cmp(&b.name))
                });
                ranked.truncate(8);

                let mut tools: Vec<ToolUsage> = acc
                    .tools
                    .iter()
                    .map(|(name, calls)| ToolUsage {
                        name: name.clone(),
                        calls: *calls,
                    })
                    .collect();
                tools.sort_by(|a, b| b.calls.cmp(&a.calls).then_with(|| a.name.cmp(&b.name)));
                tools.truncate(8);

                ModelProfile {
                    price: pricing::table::resolve(&provider, &name),
                    free_route: pricing::normalize::is_free_route(&name),
                    name,
                    provider,
                    totals,
                    cost,
                    daily,
                    harnesses: ranked,
                    tools,
                }
            })
            .collect();
        model_profiles.sort_by(|a, b| {
            b.totals
                .tokens
                .total()
                .cmp(&a.totals.tokens.total())
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.provider.cmp(&b.provider))
        });

        let mut by_project: Vec<UsageGroup> = projects
            .into_iter()
            .map(|(project, acc)| UsageGroup {
                key: project,
                secondary: String::new(),
                totals: acc.totals(),
                cost: acc.cost,
                top_model: acc.top_model(),
                tools: acc.tool_list(8),
            })
            .collect();
        by_project.sort_by(|a, b| {
            b.totals
                .tokens
                .total()
                .cmp(&a.totals.tokens.total())
                .then_with(|| a.key.cmp(&b.key))
        });

        let mut by_source: Vec<UsageGroup> = sources
            .into_iter()
            .map(|(source, acc)| UsageGroup {
                key: source,
                secondary: String::new(),
                totals: acc.totals(),
                cost: acc.cost,
                top_model: acc.top_model(),
                tools: acc.tool_list(8),
            })
            .collect();
        by_source.sort_by(|a, b| {
            b.totals
                .tokens
                .total()
                .cmp(&a.totals.tokens.total())
                .then_with(|| a.key.cmp(&b.key))
        });

        let mut by_harness: Vec<UsageGroup> = harnesses
            .into_iter()
            .map(|(harness, acc)| UsageGroup {
                key: harness,
                secondary: String::new(),
                totals: acc.totals(),
                cost: acc.cost,
                top_model: acc.top_model(),
                tools: acc.tool_list(8),
            })
            .collect();
        by_harness.sort_by(|a, b| {
            b.totals
                .tokens
                .total()
                .cmp(&a.totals.tokens.total())
                .then_with(|| a.key.cmp(&b.key))
        });

        let by_day = days
            .into_iter()
            .map(|(date, acc)| DayUsage {
                date,
                totals: acc.totals(),
                cost: acc.cost,
                top_model: acc.top_model(),
            })
            .collect();

        let by_tool = totals.tool_list(12);

        let by_hour = (0u8..24)
            .map(|hour| match hours.get(&hour) {
                Some(acc) => HourUsage {
                    hour,
                    totals: acc.totals(),
                    cost: acc.cost,
                    top_model: acc.top_model(),
                },
                None => HourUsage {
                    hour,
                    totals: UsageTotals::default(),
                    cost: CostTotals::default(),
                    top_model: String::new(),
                },
            })
            .collect();

        // All-time totals for achievements and the header summary. The same
        // pass builds the complete daily history used by the heatmap and the
        // streak counter, so those widgets never change with the window.
        let mut all = GroupAcc::default();
        let mut all_models: HashSet<(String, String)> = HashSet::new();
        let mut max_cache_read = 0u64;
        let mut night_messages = 0u64;
        let mut prompts = 0u64;
        let mut history: BTreeMap<String, GroupAcc> = BTreeMap::new();
        let mut all_harness: HashMap<String, u64> = HashMap::new();
        for message in self.messages.values() {
            all.add_message(message);
            let entry = all_harness
                .entry(harness_display(&message.harness, &message.source))
                .or_insert(0);
            *entry = entry.saturating_add(message.tokens().total());
            all_models.insert((message.model.clone(), message.provider.clone()));
            max_cache_read = max_cache_read.max(message.tokens().cache_read);
            let is_prompt = message.role.eq_ignore_ascii_case("user");
            if is_prompt {
                prompts = prompts.saturating_add(1);
                if is_late_night(message.ts_ms) {
                    night_messages = night_messages.saturating_add(1);
                }
            }
            if message.ts_ms > 0 {
                history
                    .entry(day_key(message.ts_ms))
                    .or_default()
                    .add_message(message);
            }
        }
        let mut code_edits = 0u64;
        for tool in self.tool_calls.values() {
            all.add_tool(tool);
            if is_code_edit_tool(&tool.name) {
                code_edits = code_edits.saturating_add(1);
            }
            if tool.ts_ms > 0 {
                history
                    .entry(day_key(tool.ts_ms))
                    .or_default()
                    .add_tool(tool);
            }
        }
        for session in self.sessions.values() {
            all.add_session(session);
        }

        let history_by_day = history
            .into_iter()
            .map(|(date, acc)| DayUsage {
                date,
                totals: acc.totals(),
                cost: acc.cost,
                top_model: acc.top_model(),
            })
            .collect();

        let mut all_time_harness_tokens: Vec<(String, u64)> = all_harness.into_iter().collect();
        all_time_harness_tokens.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        Summary {
            window,
            start_ms,
            generated_ms: now_ms,
            totals: totals.totals(),
            cost: totals.cost,
            by_model,
            model_profiles,
            by_day,
            by_project,
            by_source,
            by_harness,
            by_tool,
            by_hour,
            history_by_day,
            all_time_harness_tokens,
            all_time_totals: all.totals(),
            all_time_cost: all.cost,
            all_time_models: u64::try_from(all_models.len()).unwrap_or(u64::MAX),
            all_time_code_edits: code_edits,
            all_time_prompts: prompts,
            all_time_max_cache_read: max_cache_read,
            all_time_night_messages: night_messages,
        }
    }
}

/// True when a timestamp falls in the late-night coding window.
fn is_late_night(ts_ms: i64) -> bool {
    Local
        .timestamp_millis_opt(ts_ms)
        .single()
        .map(|value| value.hour() < 6)
        .unwrap_or(false)
}

fn write_events_sqlite(connection: &mut Connection, events: &[Event]) -> Result<()> {
    let transaction = connection.transaction()?;
    {
        let mut statement = transaction.prepare(
            "INSERT INTO events (id, kind, source, session_id, ts_ms, machine_id, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
               kind = excluded.kind,
               source = excluded.source,
               session_id = excluded.session_id,
               ts_ms = excluded.ts_ms,
               machine_id = excluded.machine_id,
               data = excluded.data",
        )?;
        for event in events {
            let data = serde_json::to_string(event)?;
            statement.execute(params![
                event.id(),
                event.kind(),
                event.source(),
                event.session_id(),
                event.timestamp_ms(),
                event.machine_id(),
                data,
            ])?;
        }
    }
    transaction.commit()?;
    Ok(())
}

fn day_key(ts_ms: i64) -> String {
    Local
        .timestamp_millis_opt(ts_ms)
        .single()
        .unwrap_or_else(|| Local.timestamp_millis_opt(0).single().unwrap())
        .format("%Y-%m-%d")
        .to_string()
}

/// Local wall-clock hour (0-23) for a timestamp.
fn hour_of_day(ts_ms: i64) -> Option<u8> {
    Local
        .timestamp_millis_opt(ts_ms)
        .single()
        .map(|value| value.hour() as u8)
}

/// Read a single event by id, primarily for diagnostics.
pub fn read_event(path: &Path, id: &str) -> Result<Option<Event>> {
    let connection = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )?;
    let data: Option<String> = connection
        .query_row(
            "SELECT data FROM events WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(data.and_then(|data| serde_json::from_str(&data).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::TokenCounts;
    use crate::dataset::SOURCE_AGENT_STORE;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nodeai-store-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn message(native: &str, input: u64) -> Event {
        Event::Message(MessageRecord::new(
            "m-test",
            SOURCE_AGENT_STORE,
            native,
            "session-1",
            "/work/project",
            "assistant",
            "deepseek-v4.1-flash",
            "polza",
            1_700_000_000_000,
            &TokenCounts {
                input,
                ..TokenCounts::default()
            },
        ))
    }

    #[test]
    fn empty_summary_is_renderable_before_the_first_sync() {
        let now = 1_700_000_000_000i64;
        let summary = Summary::empty(TimeWindow::Last7d, now);
        assert_eq!(summary.window, TimeWindow::Last7d);
        assert_eq!(summary.start_ms, TimeWindow::Last7d.start_ms(now));
        assert_eq!(summary.totals.tokens.total(), 0);
        assert_eq!(summary.totals.messages, 0);
        assert_eq!(summary.by_hour.len(), 24);
        assert!(summary.by_model.is_empty());
        assert!(summary.history_by_day.is_empty());
    }

    #[test]
    fn reset_zeroes_and_replace_rebuilds_both_stores() {
        let dir = temp_dir("replace");
        let now = 1_700_000_000_000i64;
        let mut store = Store::open(&dir, "m-test".to_string()).expect("store");
        store.ingest(vec![message("a", 100), message("b", 50)]);
        assert_eq!(
            store.summary(TimeWindow::AllTime, now).totals.tokens.input,
            150
        );

        store.reset_stats().expect("reset");
        assert_eq!(store.stored_events(), 0);
        assert_eq!(store.summary(TimeWindow::AllTime, now).totals.messages, 0);
        assert_eq!(fs::read_to_string(dir.join("events.jsonl")).unwrap(), "");

        // Tracking resumes cleanly after a reset.
        store.ingest(vec![message("c", 10)]);
        assert_eq!(
            store.summary(TimeWindow::AllTime, now).totals.tokens.input,
            10
        );

        let report = store
            .replace_with(vec![message("d", 7), message("e", 3)])
            .expect("replace");
        assert_eq!(report.applied, 2);
        assert_eq!(
            store.summary(TimeWindow::AllTime, now).totals.tokens.input,
            10
        );
        assert_eq!(store.stored_messages(), 2);
        drop(store);

        // Reopening must reflect only the imported replacement dataset: the
        // JSONL and the SQLite mirror were both cleared.
        let mut reopened = Store::open(&dir, "m-test".to_string()).expect("reopen");
        assert_eq!(reopened.stored_messages(), 2);
        assert_eq!(
            reopened
                .summary(TimeWindow::AllTime, now)
                .totals
                .tokens
                .input,
            10
        );
        let _ = fs::remove_dir_all(dir);
    }
}
