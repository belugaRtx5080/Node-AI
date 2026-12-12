//! Background synchronization engine.
//!
//! The dashboard must never touch SQLite, the filesystem, or `docker` from the
//! render thread. This module owns those responsibilities instead:
//!
//! * A dedicated `nodeai-sync` thread takes ownership of the [`Store`] and of
//!   the source [`Watcher`].
//! * It merges every scan batch (including drop-in `backup/` imports) into the
//!   store, recomputes the windowed summaries, and publishes an immutable
//!   [`Snapshot`] through an `mpsc` channel.
//! * The UI thread only drains the channel with `try_recv` and renders the
//!   latest snapshot, so disk I/O and subprocesses can never stall a frame.
//!
//! Timed refreshes keep the rolling windows accurate even when no new events
//! arrive, while a small idle tick keeps user commands (rescan, export)
//! responsive without polling in a busy loop.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use crate::core::metrics::format_int;
use crate::core::time_window::TimeWindow;
use crate::dataset::backup::{self, BackupDirs, BackupFileInfo};
use crate::dataset::store::{Store, Summary};
use crate::sources::{now_ms, Control, ScanBatch, SourceHealth, Watcher};

/// Summaries are re-derived at least this often so rolling windows (24h, 7d,
/// 30d) stay exact even when the store is otherwise idle.
const SUMMARY_REFRESH_MS: i64 = 15_000;

/// Maximum time the worker sleeps while waiting for the next scan batch. Scan
/// batches themselves arrive every 3-5 seconds; this tick only bounds how long
/// a control command can sit in the queue.
const IDLE_TICK: Duration = Duration::from_millis(250);

/// Short confirmation shown in the dashboard header (imports, backup export).
#[derive(Debug, Clone)]
pub struct Notice {
    pub text: String,
    pub at_ms: i64,
}

/// Immutable view of the whole application state at one sync point.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// Pre-computed summary for every selectable window. Switching windows in
    /// the UI is a pure map lookup, never a SQLite query.
    pub summaries: HashMap<TimeWindow, Summary>,
    pub health: Vec<SourceHealth>,
    pub stored_events: u64,
    pub ingested_events: u64,
    pub last_sync_ms: i64,
    pub last_scan_ms: u64,
    /// True when the batch that produced this snapshot was a forced rescan.
    pub resync_finished: bool,
    /// One-shot banner text; consumed by the UI when the snapshot is applied.
    pub notice: Option<Notice>,
    /// Files currently available in `<data-dir>/backup/`, newest first.
    pub backup_files: Vec<BackupFileInfo>,
    /// Exact path of the most recent full export or safety snapshot.
    pub last_backup_path: Option<String>,
    /// Title restored from an imported backup, applied once by the UI.
    pub imported_title: Option<String>,
}

impl Snapshot {
    pub fn summary(&self, window: TimeWindow) -> Option<&Summary> {
        self.summaries.get(&window)
    }
}

/// How an imported backup is applied to the live dataset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    /// Deduplicate by event hash and add every imported counter on top.
    Merge,
    /// Write a safety snapshot, then replace the active dataset.
    Replace,
}

/// Work the UI can request without doing any I/O itself.
#[derive(Debug, Clone)]
pub enum Command {
    /// Ask the source watcher to replay full history.
    Rescan,
    /// Write a portable newline-delimited backup snapshot into `backup/`.
    ExportBackup,
    /// Write a complete full-backup bundle with achievements and title.
    ExportFullBackup { title: Option<String> },
    /// Merge or replace from a file path or pasted JSON document.
    Import { source: String, mode: ImportMode },
    /// Zero out every local statistic after UI confirmation.
    ResetStats,
    /// Finish the current cycle and stop the worker (sent on UI shutdown).
    Shutdown,
}

/// Handle used by the UI thread. Both operations are non-blocking channel
/// sends; results are delivered through the snapshot stream.
pub struct Engine {
    pub snapshots: Receiver<Snapshot>,
    commands: Sender<Command>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Engine {
    pub fn rescan(&self) {
        let _ = self.commands.send(Command::Rescan);
    }

    pub fn export_backup(&self) {
        let _ = self.commands.send(Command::ExportBackup);
    }

    /// Export a complete portable bundle with every event, achievement, and
    /// the currently equipped title.
    pub fn export_full_backup(&self, title: Option<String>) {
        let _ = self.commands.send(Command::ExportFullBackup { title });
    }

    /// Import a file path or pasted JSON document on the worker thread.
    pub fn import_backup(&self, source: String, mode: ImportMode) {
        let _ = self.commands.send(Command::Import { source, mode });
    }

    /// Zero out local statistics after the user confirms the modal dialog.
    pub fn reset_stats(&self) {
        let _ = self.commands.send(Command::ResetStats);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Let the worker finish any in-flight SQLite/JSONL write and publish
        // its last snapshot before the process exits.
        let _ = self.commands.send(Command::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Spawn the sync worker. The store and watcher are moved into the thread, so
/// no handle to the SQLite connection or the source scanners remains on the UI
/// side.
pub fn spawn(store: Store, watcher: Watcher, backup_dirs: BackupDirs) -> Engine {
    let (snapshot_tx, snapshot_rx) = mpsc::channel();
    let (command_tx, command_rx) = mpsc::channel();

    let handle = thread::Builder::new()
        .name("nodeai-sync".to_string())
        .spawn(move || {
            Worker::new(store, watcher, backup_dirs, command_rx, snapshot_tx).run();
        })
        .expect("spawn sync engine");

    Engine {
        snapshots: snapshot_rx,
        commands: command_tx,
        handle: Some(handle),
    }
}

/// Result of merging one scan batch into the store.
#[derive(Debug, Default)]
struct MergeOutcome {
    applied: u64,
    imported: u64,
    scanned: u64,
    file_count: usize,
    label: String,
    forced: bool,
    last_sync_ms: i64,
    last_scan_ms: u64,
    health: Vec<SourceHealth>,
}

/// Merge events and drop-in backup events into the store. All writes (JSONL
/// append and SQLite mirror) happen here, on the background thread.
fn merge_batch(store: &mut Store, batch: ScanBatch) -> MergeOutcome {
    let ScanBatch {
        events,
        source_health,
        imports,
        scan_started_ms,
        scan_duration_ms,
        forced,
    } = batch;

    let mut applied = store.ingest(events).applied;
    let file_count = imports.len();
    let label = match imports.first() {
        Some(import) if file_count == 1 => import.file_name.clone(),
        _ => format!("{file_count} backup files"),
    };

    let mut scanned = 0u64;
    let mut imported = 0u64;
    for import in imports {
        scanned = scanned.saturating_add(import.scanned_events());
        imported = imported.saturating_add(store.ingest(import.events).applied);
    }
    applied = applied.saturating_add(imported);

    MergeOutcome {
        applied,
        imported,
        scanned,
        file_count,
        label,
        forced,
        last_sync_ms: scan_started_ms,
        last_scan_ms: scan_duration_ms,
        health: source_health,
    }
}

struct Worker {
    store: Store,
    watcher: Watcher,
    backup_dirs: BackupDirs,
    commands: Receiver<Command>,
    snapshots: Sender<Snapshot>,
    health: Vec<SourceHealth>,
    ingested: u64,
    last_sync_ms: i64,
    last_scan_ms: u64,
    resync_finished: bool,
    notice: Option<Notice>,
    published_bucket: i64,
    dirty: bool,
    last_backup_path: Option<String>,
    imported_title: Option<String>,
}

impl Worker {
    fn new(
        store: Store,
        watcher: Watcher,
        backup_dirs: BackupDirs,
        commands: Receiver<Command>,
        snapshots: Sender<Snapshot>,
    ) -> Self {
        Self {
            store,
            watcher,
            backup_dirs,
            commands,
            snapshots,
            health: Vec::new(),
            ingested: 0,
            last_sync_ms: 0,
            last_scan_ms: 0,
            resync_finished: false,
            notice: None,
            published_bucket: i64::MIN,
            dirty: false,
            last_backup_path: None,
            imported_title: None,
        }
    }

    fn run(mut self) {
        // Publish the already-loaded store before waiting for the first scan so
        // the dashboard has real totals on its very first frame.
        if self.publish().is_err() {
            return;
        }

        loop {
            // Non-blocking command handling and batch draining.
            while let Ok(command) = self.commands.try_recv() {
                if matches!(command, Command::Shutdown) {
                    // Publish the freshest state, then let the UI join us.
                    let _ = self.publish();
                    return;
                }
                self.handle_command(command);
            }
            while let Ok(batch) = self.watcher.receiver.try_recv() {
                self.apply(batch);
            }

            let bucket = now_ms().div_euclid(SUMMARY_REFRESH_MS);
            if self.dirty || bucket != self.published_bucket {
                if self.publish().is_err() {
                    return;
                }
            }

            // Block only on the channel. Any batch wakes us immediately; the
            // timeout bounds command latency and timed window refreshes.
            match self.watcher.receiver.recv_timeout(IDLE_TICK) {
                Ok(batch) => self.apply(batch),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = self.publish();
                    return;
                }
            }
        }
    }

    fn handle_command(&mut self, command: Command) {
        match command {
            // Forwarding is a channel send; the watcher thread performs the
            // actual replay on its own cadence.
            Command::Rescan => {
                let _ = self.watcher.control.send(Control::Rescan);
            }
            Command::ExportBackup => {
                let at_ms = now_ms();
                let notice = match backup::export(&self.store, &self.backup_dirs) {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .map(|value| value.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.display().to_string());
                        self.last_backup_path = Some(path.display().to_string());
                        Notice {
                            text: format!("Backup exported: {name}"),
                            at_ms,
                        }
                    }
                    Err(error) => Notice {
                        text: format!("Backup failed: {error}"),
                        at_ms,
                    },
                };
                self.notice = Some(notice);
                self.dirty = true;
            }
            Command::ExportFullBackup { title } => {
                let at_ms = now_ms();
                let notice = match backup::export_full(
                    &mut self.store,
                    &self.backup_dirs,
                    title.as_deref(),
                    None,
                ) {
                    Ok(path) => {
                        self.last_backup_path = Some(path.display().to_string());
                        Notice {
                            text: format!("Full backup saved: {}", path.display()),
                            at_ms,
                        }
                    }
                    Err(error) => Notice {
                        text: format!("Full backup failed: {error:#}"),
                        at_ms,
                    },
                };
                self.notice = Some(notice);
                self.dirty = true;
            }
            Command::Import { source, mode } => self.import(&source, mode),
            Command::ResetStats => {
                let at_ms = now_ms();
                let notice = match self.store.reset_stats() {
                    Ok(()) => Notice {
                        text: "Local stats reset to zero · tracking a clean slate".to_string(),
                        at_ms,
                    },
                    Err(error) => Notice {
                        text: format!("Reset failed: {error:#}"),
                        at_ms,
                    },
                };
                self.notice = Some(notice);
                self.dirty = true;
            }
            // Handled by the run loop before dispatching.
            Command::Shutdown => {}
        }
    }

    /// Resolve the import source, then apply it with the requested mode. All
    /// file, JSON, and SQLite work stays on the sync thread.
    fn import(&mut self, source: &str, mode: ImportMode) {
        let at_ms = now_ms();
        let trimmed = source.trim();
        if trimmed.is_empty() {
            self.notice = Some(Notice {
                text: "Import failed: paste a path or JSON document first".to_string(),
                at_ms,
            });
            self.dirty = true;
            return;
        }

        let loaded = if trimmed.starts_with('{') || trimmed.starts_with('[') {
            Ok((String::from("pasted JSON"), backup::parse_backup(trimmed)))
        } else {
            let path = expand_user_path(trimmed);
            backup::read_backup(&path).map(|parsed| {
                let label = path
                    .file_name()
                    .map(|value| value.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.display().to_string());
                (label, parsed)
            })
        };

        let (label, parsed) = match loaded {
            Ok(value) => value,
            Err(error) => {
                self.notice = Some(Notice {
                    text: format!("Import failed: {error:#}"),
                    at_ms,
                });
                self.dirty = true;
                return;
            }
        };

        if parsed.events.is_empty() {
            self.notice = Some(Notice {
                text: format!("No readable events in {label}"),
                at_ms,
            });
            self.dirty = true;
            return;
        }

        let scanned = u64::try_from(parsed.events.len()).unwrap_or(u64::MAX);
        match mode {
            ImportMode::Merge => {
                let applied = self.store.merge_backup(parsed.events).applied;
                if parsed.equipped_title.is_some() {
                    self.imported_title = parsed.equipped_title;
                }
                self.notice = Some(Notice {
                    text: format!(
                        "Merged {} of {} events from {}",
                        format_int(applied),
                        format_int(scanned),
                        label
                    ),
                    at_ms,
                });
            }
            ImportMode::Replace => {
                // A safety snapshot is written before any destructive change.
                let safety = backup::export_full(
                    &mut self.store,
                    &self.backup_dirs,
                    None,
                    Some("safety_snapshot"),
                );
                let safety_path = match safety {
                    Ok(path) => {
                        self.last_backup_path = Some(path.display().to_string());
                        path
                    }
                    Err(error) => {
                        self.notice = Some(Notice {
                            text: format!("Replace aborted: safety snapshot failed: {error:#}"),
                            at_ms,
                        });
                        self.dirty = true;
                        return;
                    }
                };
                let applied = match self.store.replace_with(parsed.events) {
                    Ok(report) => report.applied,
                    Err(error) => {
                        self.notice = Some(Notice {
                            text: format!("Replace failed: {error:#}"),
                            at_ms,
                        });
                        self.dirty = true;
                        return;
                    }
                };
                if parsed.equipped_title.is_some() {
                    self.imported_title = parsed.equipped_title;
                }
                let safety_name = safety_path
                    .file_name()
                    .map(|value| value.to_string_lossy().to_string())
                    .unwrap_or_else(|| safety_path.display().to_string());
                self.notice = Some(Notice {
                    text: format!(
                        "Replaced database with {} events from {} · safety: {}",
                        format_int(applied),
                        label,
                        safety_name
                    ),
                    at_ms,
                });
            }
        }
        self.dirty = true;
    }

    fn apply(&mut self, batch: ScanBatch) {
        let outcome = merge_batch(&mut self.store, batch);
        self.ingested = self.ingested.saturating_add(outcome.applied);
        self.health = outcome.health;
        self.last_sync_ms = outcome.last_sync_ms;
        self.last_scan_ms = outcome.last_scan_ms;
        if outcome.forced {
            self.resync_finished = true;
        }
        if outcome.file_count > 0 {
            self.notice = Some(Notice {
                text: format!(
                    "Imported {} of {} events from {}",
                    format_int(outcome.imported),
                    format_int(outcome.scanned),
                    outcome.label
                ),
                at_ms: now_ms(),
            });
        }
        self.dirty = true;
    }

    fn publish(&mut self) -> Result<(), ()> {
        let now = now_ms();
        let mut summaries = HashMap::with_capacity(TimeWindow::ALL.len());
        for window in TimeWindow::ALL {
            summaries.insert(window, self.store.summary(window, now).clone());
        }

        let snapshot = Snapshot {
            summaries,
            health: self.health.clone(),
            stored_events: self.store.stored_events(),
            ingested_events: self.ingested,
            last_sync_ms: self.last_sync_ms,
            last_scan_ms: self.last_scan_ms,
            resync_finished: self.resync_finished,
            notice: self.notice.take(),
            backup_files: backup::list_backups(&self.backup_dirs),
            last_backup_path: self.last_backup_path.clone(),
            imported_title: self.imported_title.take(),
        };

        self.published_bucket = now.div_euclid(SUMMARY_REFRESH_MS);
        self.dirty = false;
        self.resync_finished = false;
        self.snapshots.send(snapshot).map_err(|_| ())
    }
}

/// Expand a leading `~` or `~/` in a user-pasted backup path.
fn expand_user_path(value: &str) -> PathBuf {
    if value == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = value.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::TokenCounts;
    use crate::dataset::model::{Event, MessageRecord};
    use crate::dataset::SOURCE_AGENT_SESSIONS;
    use crate::sources::BackupImport;
    use std::fs;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nodeai-engine-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn sample_event() -> Event {
        sample_event_named("backup-1")
    }

    fn sample_event_named(native: &str) -> Event {
        Event::Message(
            MessageRecord::new(
                "laptop",
                SOURCE_AGENT_SESSIONS,
                native,
                "backup-session",
                "/work/backup",
                "assistant",
                "claude-sonnet-4-5",
                "anthropic",
                1_800_000_000_000,
                &TokenCounts {
                    input: 400_000_000_001,
                    output: 50,
                    ..TokenCounts::default()
                },
            )
            .with_harness("Claude Code"),
        )
    }

    fn import_batch(events: Vec<Event>) -> ScanBatch {
        ScanBatch {
            events: Vec::new(),
            source_health: Vec::new(),
            imports: vec![BackupImport {
                file_name: "laptop.jsonl".to_string(),
                events,
            }],
            scan_started_ms: 0,
            scan_duration_ms: 0,
            forced: false,
        }
    }

    #[test]
    fn merge_batch_applies_imports_and_deduplicates() {
        let dir = temp_dir("merge");
        let mut store = Store::open(&dir, "m-test".to_string()).expect("store");

        let outcome = merge_batch(&mut store, import_batch(vec![sample_event()]));
        assert_eq!(outcome.applied, 1);
        assert_eq!(outcome.imported, 1);
        assert_eq!(outcome.scanned, 1);
        assert_eq!(outcome.file_count, 1);
        assert_eq!(store.stored_messages(), 1);

        // Re-merging the same record is idempotent and reports zero applied.
        let again = merge_batch(&mut store, import_batch(vec![sample_event()]));
        assert_eq!(again.applied, 0);
        assert_eq!(again.imported, 0);
        assert_eq!(again.scanned, 1);
        assert_eq!(store.stored_messages(), 1);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn worker_publishes_summaries_and_import_notices() {
        let dir = temp_dir("snapshot");
        let store = Store::open(&dir, "m-test".to_string()).expect("store");
        let dirs = backup::ensure(&dir).expect("backup dirs");

        let (_scan_tx, scan_rx) = mpsc::channel();
        let (control, _control_rx) = mpsc::channel();
        let watcher = Watcher {
            receiver: scan_rx,
            control,
        };
        let (_command_tx, command_rx) = mpsc::channel();
        let (snapshot_tx, snapshot_rx) = mpsc::channel();

        let mut worker = Worker::new(store, watcher, dirs, command_rx, snapshot_tx);

        worker.publish().expect("initial snapshot");
        let initial = snapshot_rx.try_recv().expect("initial snapshot");
        assert!(initial.summary(TimeWindow::AllTime).is_some());
        assert_eq!(initial.stored_events, 0);

        worker.apply(import_batch(vec![sample_event()]));
        worker.publish().expect("import snapshot");
        let imported = snapshot_rx.try_recv().expect("import snapshot");
        assert_eq!(imported.stored_events, 1);
        assert_eq!(
            imported
                .summary(TimeWindow::AllTime)
                .expect("summary")
                .totals
                .messages,
            1
        );
        let notice = imported.notice.expect("import notice");
        assert!(notice.text.contains("Imported 1 of 1 events"));
        assert!(notice.text.contains("laptop.jsonl"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn worker_merges_pasted_json_replaces_and_resets() {
        let dir = temp_dir("commands");
        let store = Store::open(&dir, "m-test".to_string()).expect("store");
        let dirs = backup::ensure(&dir).expect("backup dirs");

        let (_scan_tx, scan_rx) = mpsc::channel();
        let (control, _control_rx) = mpsc::channel();
        let watcher = Watcher {
            receiver: scan_rx,
            control,
        };
        let (_command_tx, command_rx) = mpsc::channel();
        let (snapshot_tx, snapshot_rx) = mpsc::channel();
        let mut worker = Worker::new(store, watcher, dirs.clone(), command_rx, snapshot_tx);
        worker.publish().expect("initial snapshot");
        let _ = snapshot_rx.try_recv();

        let pasted = serde_json::to_string(&vec![sample_event()]).expect("json");
        worker.handle_command(Command::Import {
            source: pasted.clone(),
            mode: ImportMode::Merge,
        });
        worker.publish().expect("merge snapshot");
        let merged = snapshot_rx.try_recv().expect("merge snapshot");
        assert_eq!(
            merged
                .summary(TimeWindow::AllTime)
                .expect("summary")
                .totals
                .messages,
            1
        );
        assert!(merged
            .notice
            .expect("notice")
            .text
            .starts_with("Merged 1 of 1 events from pasted JSON"));

        // Re-importing the same document must not double count.
        worker.handle_command(Command::Import {
            source: pasted,
            mode: ImportMode::Merge,
        });
        worker.publish().expect("duplicate snapshot");
        let duplicate = snapshot_rx.try_recv().expect("duplicate snapshot");
        assert_eq!(
            duplicate
                .summary(TimeWindow::AllTime)
                .expect("summary")
                .totals
                .messages,
            1
        );

        // Replace writes a safety snapshot and swaps in the new dataset.
        let replacement = serde_json::to_string(&vec![sample_event_named("backup-2")]).unwrap();
        worker.handle_command(Command::Import {
            source: replacement,
            mode: ImportMode::Replace,
        });
        worker.publish().expect("replace snapshot");
        let replaced = snapshot_rx.try_recv().expect("replace snapshot");
        assert_eq!(
            replaced
                .summary(TimeWindow::AllTime)
                .expect("summary")
                .totals
                .messages,
            1
        );
        assert!(replaced
            .backup_files
            .iter()
            .any(|file| file.name.starts_with("nodeai_safety_snapshot_")));
        assert!(replaced.last_backup_path.is_some());

        // Reset zeroes the dataset immediately.
        worker.handle_command(Command::ResetStats);
        worker.publish().expect("reset snapshot");
        let reset = snapshot_rx.try_recv().expect("reset snapshot");
        assert_eq!(reset.stored_events, 0);
        assert_eq!(
            reset
                .summary(TimeWindow::AllTime)
                .expect("summary")
                .totals
                .messages,
            0
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn worker_exports_and_reimports_a_full_backup_file() {
        let dir = temp_dir("fullfile");
        let store = Store::open(&dir, "m-test".to_string()).expect("store");
        let dirs = backup::ensure(&dir).expect("backup dirs");
        let (_scan_tx, scan_rx) = mpsc::channel();
        let (control, _control_rx) = mpsc::channel();
        let watcher = Watcher {
            receiver: scan_rx,
            control,
        };
        let (_command_tx, command_rx) = mpsc::channel();
        let (snapshot_tx, snapshot_rx) = mpsc::channel();
        let mut worker = Worker::new(store, watcher, dirs, command_rx, snapshot_tx);
        worker.publish().expect("initial snapshot");
        let _ = snapshot_rx.try_recv();

        let pasted = serde_json::to_string(&vec![sample_event()]).unwrap();
        worker.handle_command(Command::Import {
            source: pasted,
            mode: ImportMode::Merge,
        });
        worker.handle_command(Command::ExportFullBackup {
            title: Some("AI Lord".to_string()),
        });
        worker.publish().expect("export snapshot");
        let exported = snapshot_rx.try_recv().expect("export snapshot");
        let path = exported.last_backup_path.clone().expect("saved path");
        assert!(path.ends_with(".json"));
        assert!(exported
            .backup_files
            .iter()
            .any(|file| file.name.starts_with("nodeai_full_backup_")));

        worker.handle_command(Command::ResetStats);
        worker.handle_command(Command::Import {
            source: path,
            mode: ImportMode::Merge,
        });
        worker.publish().expect("reimport snapshot");
        let reimported = snapshot_rx.try_recv().expect("reimport snapshot");
        assert_eq!(
            reimported
                .summary(TimeWindow::AllTime)
                .expect("summary")
                .totals
                .messages,
            1
        );
        assert_eq!(reimported.imported_title.as_deref(), Some("AI Lord"));

        let _ = fs::remove_dir_all(dir);
    }
}
