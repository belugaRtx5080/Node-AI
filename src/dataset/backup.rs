//! Drop-in backup export and ingestion.
//!
//! A backup is a portable, self-contained JSONL snapshot of every normalized
//! event. Dropping a `.json` or `.jsonl` file into `<data-dir>/backup/` merges
//! its records into the live dataset without duplicates, then moves the file to
//! `<data-dir>/backup/imported/` so it is processed exactly once.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::Local;
use serde_json::Value;

use crate::achievements;
use crate::core::time_window::TimeWindow;
use crate::dataset::model::Event;
use crate::dataset::Store;

/// Directories used by the drop-in backup workflow.
#[derive(Debug, Clone)]
pub struct BackupDirs {
    pub root: PathBuf,
    pub imported: PathBuf,
}

/// Create `backup/` and `backup/imported/` when missing.
pub fn ensure(data_dir: impl AsRef<Path>) -> Result<BackupDirs> {
    let root = data_dir.as_ref().join("backup");
    let imported = root.join("imported");
    fs::create_dir_all(&imported)
        .with_context(|| format!("cannot create backup directory {}", imported.display()))?;
    Ok(BackupDirs { root, imported })
}

/// Stable, filesystem-safe host label used in export file names.
pub fn hostname() -> String {
    let raw = std::env::var("HOSTNAME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/hostname")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_else(|| "nodeai".to_string());
    sanitize(&raw)
}

fn sanitize(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if ch == '.' {
            out.push('-');
        }
    }
    if out.is_empty() {
        "nodeai".to_string()
    } else {
        out
    }
}

/// Write a complete portable snapshot into `backup/` and return its path.
pub fn export(store: &Store, dirs: &BackupDirs) -> Result<PathBuf> {
    fs::create_dir_all(&dirs.root)
        .with_context(|| format!("cannot create backup directory {}", dirs.root.display()))?;
    fs::create_dir_all(&dirs.imported).with_context(|| {
        format!(
            "cannot create imported backup directory {}",
            dirs.imported.display()
        )
    })?;

    let stamp = Local::now().format("%Y%m%dT%H%M%S").to_string();
    let file_name = format!("nodeai_backup_{}_{stamp}.jsonl", hostname());
    let path = dirs.root.join(file_name);

    let file =
        File::create(&path).with_context(|| format!("cannot create backup {}", path.display()))?;
    let mut writer = std::io::BufWriter::new(file);
    for event in store.all_events() {
        let line = serde_json::to_string(&event)?;
        writer.write_all(line.as_bytes())?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    Ok(path)
}

/// One backup file that was parsed and moved out of the drop box.
#[derive(Debug, Clone)]
pub struct IncomingBackup {
    pub file_name: String,
    pub events: Vec<Event>,
}

/// Metadata for one file in the backup directory, shown by the Settings tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFileInfo {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub modified_ms: i64,
}

/// Events and player metadata decoded from a portable backup document.
#[derive(Debug, Clone, Default)]
pub struct ParsedBackup {
    pub events: Vec<Event>,
    pub equipped_title: Option<String>,
}

/// List every `.json` / `.jsonl` file in the backup directory, newest first.
pub fn list_backups(dirs: &BackupDirs) -> Vec<BackupFileInfo> {
    let Ok(entries) = fs::read_dir(&dirs.root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .map(|value| value.to_ascii_lowercase())
            .unwrap_or_default();
        if extension != "json" && extension != "jsonl" {
            continue;
        }
        let metadata = entry.metadata().ok();
        let modified_ms = metadata
            .as_ref()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|age| i64::try_from(age.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        out.push(BackupFileInfo {
            name: path
                .file_name()
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_default(),
            path: path.display().to_string(),
            size: metadata.map(|metadata| metadata.len()).unwrap_or(0),
            modified_ms,
        });
    }
    out.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// Write a complete, portable backup bundle and return its exact path.
///
/// The bundle contains every normalized event (sessions, messages with exact
/// token metrics, and tool calls), the derived achievement list, the equipped
/// title, and a compact summary block. `tag` may be `Some("safety")` for the
/// pre-replace snapshot; otherwise the file is named
/// `nodeai_full_backup_<host>_<date>.json`.
pub fn export_full(
    store: &mut Store,
    dirs: &BackupDirs,
    equipped: Option<&str>,
    tag: Option<&str>,
) -> Result<PathBuf> {
    fs::create_dir_all(&dirs.root)
        .with_context(|| format!("cannot create backup directory {}", dirs.root.display()))?;
    fs::create_dir_all(&dirs.imported).with_context(|| {
        format!(
            "cannot create imported backup directory {}",
            dirs.imported.display()
        )
    })?;

    let now = chrono::Utc::now().timestamp_millis();
    let stamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
    let prefix = match tag {
        Some(tag) => format!("nodeai_{tag}"),
        None => "nodeai_full_backup".to_string(),
    };
    let path = dirs
        .root
        .join(format!("{prefix}_{}_{stamp}.json", hostname()));

    let summary = store.summary(TimeWindow::AllTime, now);
    let stats = summary.achievement_stats();
    let list = achievements::evaluate(&stats);
    let unlocked: Vec<&str> = achievements::available_titles(&list);
    let title = achievements::equipped_title(&list, equipped);
    let totals = summary.totals;
    let cost = summary.cost;

    let document = serde_json::json!({
        "format": "nodeai-full-backup-v1",
        "app": "NodeAI",
        "version": env!("CARGO_PKG_VERSION"),
        "machine": store.machine_id(),
        "exported_ms": now,
        "kind": tag.unwrap_or("full"),
        "summary": {
            "sessions": totals.sessions,
            "messages": totals.messages,
            "tool_calls": totals.tool_calls,
            "tokens": {
                "input": totals.tokens.input,
                "output": totals.tokens.output,
                "cache_read": totals.tokens.cache_read,
                "cache_write": totals.tokens.cache_write,
                "reasoning": totals.tokens.reasoning,
                "total": totals.tokens.total(),
            },
            "usd_micros": {
                "api": cost.api_micros,
                "equivalent": cost.local_micros,
                "cache_saved": cost.cache_saved_micros,
            }
        },
        "achievements": {
            "unlocked": unlocked,
            "unlocked_count": unlocked.len(),
            "equipped_title": title,
        },
        "events": store.all_events(),
    });

    let file =
        File::create(&path).with_context(|| format!("cannot create backup {}", path.display()))?;
    let mut writer = std::io::BufWriter::new(file);
    serde_json::to_writer(&mut writer, &document)
        .with_context(|| format!("cannot write backup {}", path.display()))?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(path)
}

/// Decode a full backup bundle, a JSON array of events, an `{ "events": [] }`
/// envelope, or a newline-delimited event log.
pub fn parse_backup(text: &str) -> ParsedBackup {
    let mut parsed = ParsedBackup::default();
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        if let Some(object) = value.as_object() {
            parsed.equipped_title = object
                .get("equipped_title")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    object
                        .get("achievements")
                        .and_then(|value| value.get("equipped_title"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
        }
        collect_value_events(&value, &mut parsed.events);
    }
    if parsed.events.is_empty() {
        parsed.events = parse_events(text);
    }
    parsed
}

/// Read and decode one backup file from disk.
pub fn read_backup(path: &Path) -> Result<ParsedBackup> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read backup {}", path.display()))?;
    Ok(parse_backup(&text))
}

/// Scan the drop box for new `.json` / `.jsonl` files, parse them, move them to
/// `backup/imported/`, and return their events. Files whose names start with
/// `skip_prefix` (our own exports) are left in place so a user can copy them
/// to another machine.
pub fn take_incoming(dirs: &BackupDirs, skip_prefix: &str) -> Vec<IncomingBackup> {
    take_incoming_settled(dirs, skip_prefix, 750)
}

/// Like [`take_incoming`] but with a configurable settle window. Files modified
/// more recently than `settle_ms` are left alone so a large copy can finish
/// before it is parsed and moved.
pub fn take_incoming_settled(
    dirs: &BackupDirs,
    skip_prefix: &str,
    settle_ms: u64,
) -> Vec<IncomingBackup> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&dirs.root) else {
        return out;
    };
    let now = std::time::SystemTime::now();
    let settled = |path: &Path| -> bool {
        if settle_ms == 0 {
            return true;
        }
        match fs::metadata(path).and_then(|metadata| metadata.modified()) {
            Ok(modified) => now
                .duration_since(modified)
                .map(|age| age.as_millis() >= u128::from(settle_ms))
                .unwrap_or(true),
            Err(_) => false,
        }
    };

    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    paths.sort();

    for path in paths {
        let name = path
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_default();
        if is_own_export(&name, skip_prefix) {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .map(|value| value.to_ascii_lowercase())
            .unwrap_or_default();
        if extension != "json" && extension != "jsonl" {
            continue;
        }
        if !settled(&path) {
            continue;
        }

        let Ok(text) = fs::read_to_string(&path) else {
            // A file may still be mid-copy; retry on the next scan.
            continue;
        };
        let events = parse_events(&text);
        if events.is_empty() {
            // Unknown or empty file. Move it aside so it does not loop forever.
            let _ = archive(&path, &dirs.imported, &name);
            continue;
        }
        if archive(&path, &dirs.imported, &name).is_ok() {
            out.push(IncomingBackup {
                file_name: name,
                events,
            });
        }
    }
    out
}

/// True for files NodeAI wrote itself. Own exports stay in `backup/` so they
/// can be copied to another machine instead of being consumed as drop-ins.
fn is_own_export(name: &str, skip_prefix: &str) -> bool {
    name.starts_with(skip_prefix)
        || name.starts_with("nodeai_full_backup_")
        || name.starts_with("nodeai_safety_snapshot_")
}

fn archive(path: &Path, imported: &Path, name: &str) -> Result<()> {
    fs::create_dir_all(imported)?;
    let mut target = imported.join(name);
    if target.exists() {
        let stamp = Local::now().format("%Y%m%dT%H%M%S%.3f");
        target = imported.join(format!("{stamp}_{name}"));
    }
    match fs::rename(path, &target) {
        Ok(()) => Ok(()),
        Err(_) => {
            fs::copy(path, &target)?;
            fs::remove_file(path)?;
            Ok(())
        }
    }
}

/// Parse a backup document. Accepts newline-delimited events, a JSON array of
/// events, or an object with an `events` array.
pub fn parse_events(text: &str) -> Vec<Event> {
    let mut events = Vec::new();

    // Newline-delimited event records first.
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(event) = serde_json::from_str::<Event>(trimmed) {
            events.push(event);
        }
    }
    if !events.is_empty() {
        return events;
    }

    // Whole-document JSON array or `{ "events": [...] }` envelope.
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        collect_value_events(&value, &mut events);
    }
    events
}

fn collect_value_events(value: &Value, events: &mut Vec<Event>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_value_events(item, events);
            }
        }
        Value::Object(map) => {
            if let Some(Value::Array(items)) = map.get("events") {
                for item in items {
                    collect_value_events(item, events);
                }
                return;
            }
            if let Ok(event) = serde_json::from_value::<Event>(value.clone()) {
                events.push(event);
            }
        }
        _ => {}
    }
}

/// Count readable events in a file without moving it, used by diagnostics.
pub fn count_events(path: &Path) -> u64 {
    let Ok(file) = File::open(path) else {
        return 0;
    };
    let reader = BufReader::new(file);
    let mut count = 0u64;
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if serde_json::from_str::<Event>(trimmed).is_ok() {
            count = count.saturating_add(1);
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::TokenCounts;
    use crate::dataset::model::MessageRecord;
    use crate::dataset::SOURCE_AGENT_LOGS;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nodeai-backup-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn message(native: &str, ts: i64, tokens: u64) -> Event {
        Event::Message(MessageRecord::new(
            "m-test",
            SOURCE_AGENT_LOGS,
            native,
            "session-1",
            "/work/backup",
            "assistant",
            "model-x",
            "provider-y",
            ts,
            &TokenCounts {
                input: tokens,
                ..TokenCounts::default()
            },
        ))
    }

    #[test]
    fn ensure_creates_drop_box_and_imported_directory() {
        let dir = temp_dir("ensure");
        let dirs = ensure(&dir).expect("ensure");
        assert!(dirs.root.is_dir());
        assert!(dirs.imported.is_dir());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn export_and_drop_in_round_trip() {
        let dir = temp_dir("roundtrip");
        let mut store = Store::open(&dir, "m-test".to_string()).expect("store");
        store.ingest(vec![message("msg-1", 1_700_000_000_000, 120)]);
        let dirs = ensure(&dir).expect("ensure");

        let path = export(&store, &dirs).expect("export");
        assert!(path.is_file());
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("nodeai_backup_"));
        assert!(name.ends_with(".jsonl"));
        assert!(path.starts_with(&dirs.root));
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("exported: {}", path.display());
        }
        let text = fs::read_to_string(&path).expect("read backup");
        assert_eq!(parse_events(&text).len(), 1);

        // Move the export into the drop box under a foreign name so it is
        // treated as a genuine drop-in file.
        let drop_path = dirs.root.join("laptop.jsonl");
        fs::write(&drop_path, text).expect("write drop");
        let incoming = take_incoming_settled(&dirs, "nodeai_backup_", 0);
        assert_eq!(incoming.len(), 1);
        assert!(!drop_path.exists());
        assert!(dirs.imported.join("laptop.jsonl").exists());

        let report = store.merge_backup(incoming[0].events.clone());
        assert_eq!(report.applied, 0, "duplicate event must not double count");
        assert_eq!(store.stored_messages(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn own_exports_are_left_in_place() {
        let dir = temp_dir("skip");
        let dirs = ensure(&dir).expect("ensure");
        let path = dirs.root.join("nodeai_backup_self_20260101.jsonl");
        fs::write(&path, "not important").expect("write");
        let full = dirs
            .root
            .join("nodeai_full_backup_host_20260101_101010.json");
        fs::write(&full, "{}").expect("write");
        let safety = dirs
            .root
            .join("nodeai_safety_snapshot_host_20260101_101010.json");
        fs::write(&safety, "{}").expect("write");
        let incoming = take_incoming_settled(&dirs, "nodeai_backup_self_", 0);
        assert!(incoming.is_empty());
        assert!(path.exists());
        assert!(full.exists());
        assert!(safety.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn full_backup_round_trip_keeps_events_and_equipped_title() {
        let dir = temp_dir("full");
        let mut store = Store::open(&dir, "m-test".to_string()).expect("store");
        store.ingest(vec![message("msg-1", 1_700_000_000_000, 400_000_000_001)]);
        let dirs = ensure(&dir).expect("ensure");

        let path = export_full(&mut store, &dirs, Some("AI Lord"), None).expect("export full");
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("nodeai_full_backup_"), "{name}");
        assert!(name.ends_with(".json"), "{name}");
        assert!(path.starts_with(&dirs.root));

        let text = fs::read_to_string(&path).expect("read full backup");
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("full backup: {}", path.display());
        }
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["format"], "nodeai-full-backup-v1");
        assert_eq!(value["summary"]["tokens"]["input"], 400_000_000_001u64);
        assert_eq!(value["achievements"]["equipped_title"], "AI Lord");
        assert!(value["achievements"]["unlocked"].is_array());

        let parsed = parse_backup(&text);
        assert_eq!(parsed.events.len(), 1);
        assert_eq!(parsed.equipped_title.as_deref(), Some("AI Lord"));

        // The file is listed for the Settings tab and is not consumed as a
        // drop-in import.
        let list = list_backups(&dirs);
        assert!(list
            .iter()
            .any(|file| file.path == path.display().to_string()));
        let incoming = take_incoming_settled(&dirs, "nodeai_backup_host_", 0);
        assert!(incoming.is_empty());
        assert!(path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn safety_snapshot_uses_a_distinct_name() {
        let dir = temp_dir("safety");
        let mut store = Store::open(&dir, "m-test".to_string()).expect("store");
        let dirs = ensure(&dir).expect("ensure");
        let path =
            export_full(&mut store, &dirs, None, Some("safety_snapshot")).expect("safety snapshot");
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("nodeai_safety_snapshot_"), "{name}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_array_and_envelope_documents() {
        let first = serde_json::to_string(&message("a", 1, 5)).unwrap();
        let second = serde_json::to_string(&message("b", 2, 6)).unwrap();
        let array = format!("[{first},{second}]");
        assert_eq!(parse_events(&array).len(), 2);
        let envelope = format!(r#"{{"events":[{first}]}}"#);
        assert_eq!(parse_events(&envelope).len(), 1);
    }
}
