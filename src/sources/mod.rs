//! Real-time, non-blocking source discovery.
//!
//! NodeAI watches local agent stores and chat databases in the background. The
//! UI never blocks on disk or SQLite: a worker thread scans on a slow cadence
//! (a few seconds) and pushes normalized events through a channel.
//!
//! Integrations are intentionally isolated here. Source modules may refer to
//! product-specific storage formats; every record and UI label uses the
//! generic identifiers defined in `dataset::model`.

pub mod agent_db;
pub mod jsonl_agents;
pub mod webui_db;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use crate::dataset::backup::{self, BackupDirs};
use crate::dataset::model::Event;
use crate::dataset::SOURCE_AGENT_LOGS;
use crate::dataset::SOURCE_AGENT_SESSIONS;
use crate::dataset::SOURCE_AGENT_STORE;
use crate::dataset::SOURCE_WEB_CHAT;

/// Cadence of the background source scans. Everything a scan touches (files,
/// SQLite, `docker`) stays on the watcher thread; the dashboard is decoupled
/// from this interval and only consumes finished snapshots.
pub const POLL_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceState {
    Live,
    Missing,
    Error,
}

impl SourceState {
    pub fn label(self) -> &'static str {
        match self {
            SourceState::Live => "live",
            SourceState::Missing => "waiting",
            SourceState::Error => "error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SourceHealth {
    pub id: &'static str,
    pub label: &'static str,
    pub state: SourceState,
    pub detail: String,
    pub last_scan_ms: i64,
    /// Exact number of candidate files discovered during the last scan.
    pub files: usize,
    /// Exact discovered file paths, surfaced by the Overview diagnostics panel.
    pub paths: Vec<String>,
}

impl SourceHealth {
    pub fn new(
        id: &'static str,
        label: &'static str,
        state: SourceState,
        detail: impl Into<String>,
        now_ms: i64,
    ) -> Self {
        Self {
            id,
            label,
            state,
            detail: detail.into(),
            last_scan_ms: now_ms,
            files: 0,
            paths: Vec::new(),
        }
    }

    /// Attach the discovered file count and paths for diagnostics.
    pub fn with_paths(mut self, files: usize, paths: Vec<String>) -> Self {
        self.files = files;
        self.paths = paths;
        self
    }
}

/// Maximum number of discovered paths retained for the diagnostics panel. The
/// reported file count always stays exact.
pub const MAX_REPORTED_PATHS: usize = 64;

/// Convert discovered paths into display strings for `SourceHealth`.
pub fn reported_paths<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> Vec<String> {
    paths
        .into_iter()
        .take(MAX_REPORTED_PATHS)
        .map(|path| path.display().to_string())
        .collect()
}

pub trait Collector: Send {
    /// Scan for new or revised events. Implementations must be incremental and
    /// must not block for long. Returning an empty batch is normal.
    fn scan(&mut self, force: bool, now_ms: i64) -> (Vec<Event>, SourceHealth);
}

/// Summary of one drop-in backup file processed by the watcher.
#[derive(Debug, Clone)]
pub struct BackupImport {
    pub file_name: String,
    pub events: Vec<Event>,
}

impl BackupImport {
    pub fn scanned_events(&self) -> u64 {
        u64::try_from(self.events.len()).unwrap_or(u64::MAX)
    }
}

pub struct ScanBatch {
    pub events: Vec<Event>,
    pub source_health: Vec<SourceHealth>,
    /// Backup files merged during this scan; the UI shows a confirmation
    /// banner for each one.
    pub imports: Vec<BackupImport>,
    pub scan_started_ms: i64,
    pub scan_duration_ms: u64,
    pub forced: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum Control {
    Rescan,
}

pub struct Watcher {
    pub receiver: Receiver<ScanBatch>,
    pub control: Sender<Control>,
}

/// Spawn the background watcher. The first scan is immediate; subsequent scans
/// run every 500 ms. A manual rescan request forces sources to replay their
/// full visible history, with deduplication handled by the store.
pub fn spawn(
    mut collectors: Vec<Box<dyn Collector>>,
    backup_dirs: BackupDirs,
    skip_prefix: String,
) -> Watcher {
    let (sender, receiver) = mpsc::channel();
    let (control, control_rx) = mpsc::channel();

    thread::Builder::new()
        .name("nodeai-watcher".to_string())
        .spawn(move || {
            let mut force = true;
            loop {
                let mut requested = false;
                while let Ok(Control::Rescan) = control_rx.try_recv() {
                    requested = true;
                }
                let effective_force = force || requested;
                let started = now_ms();
                let mut events = Vec::new();
                let mut health = Vec::with_capacity(collectors.len());

                for collector in collectors.iter_mut() {
                    let (mut batch, status) = collector.scan(effective_force, started);
                    events.append(&mut batch);
                    health.push(status);
                }

                // Drop-in backup files are merged in the same scan so the UI
                // only needs one ingestion path for every record.
                let mut imports = Vec::new();
                for incoming in backup::take_incoming(&backup_dirs, &skip_prefix) {
                    imports.push(BackupImport {
                        file_name: incoming.file_name,
                        events: incoming.events,
                    });
                }

                let finished = now_ms();
                let _ = sender.send(ScanBatch {
                    events,
                    source_health: health,
                    imports,
                    scan_started_ms: started,
                    scan_duration_ms: u64::try_from(finished - started).unwrap_or(0),
                    forced: effective_force,
                });

                force = false;
                // Keep the loop responsive to control messages without letting
                // it spin. Between cycles the watcher sleeps for the full scan
                // interval; a manual rescan request wakes it early.
                let mut waited = Duration::ZERO;
                let tick = Duration::from_millis(50);
                while waited < POLL_INTERVAL {
                    thread::sleep(tick);
                    waited += tick;
                    if matches!(control_rx.try_recv(), Ok(Control::Rescan)) {
                        force = true;
                        break;
                    }
                }
            }
        })
        .expect("spawn source watcher");

    Watcher { receiver, control }
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Discovered paths for every supported integration. Missing entries are safe
/// stubs: collectors keep reporting `waiting` and pick the location up if it
/// appears later.
#[derive(Debug, Clone, Default)]
pub struct Discovery {
    pub agent_db_candidates: Vec<PathBuf>,
    pub webui_db_candidates: Vec<PathBuf>,
    pub claude_roots: Vec<PathBuf>,
    pub codex_roots: Vec<PathBuf>,
    pub qwen_roots: Vec<PathBuf>,
    pub deepseek_roots: Vec<PathBuf>,
    pub vibe_roots: Vec<PathBuf>,
    pub ollama_roots: Vec<PathBuf>,
    pub hermes_roots: Vec<PathBuf>,
    pub openclaw_roots: Vec<PathBuf>,
}

fn home() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}

fn xdg_data_home() -> Option<PathBuf> {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| home().map(|home| home.join(".local").join("share")))
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn push_if_absent(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.iter().any(|existing| existing == &path) {
        paths.push(path);
    }
}

/// Recursively locate a database file under a harness root. Bounded by depth
/// and result count so discovery stays cheap.
fn find_named_files(root: &Path, name: &str, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 || out.len() >= 8 || !root.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            find_named_files(&path, name, depth + 1, out);
        } else if path.file_name().and_then(|value| value.to_str()) == Some(name) {
            push_if_absent(out, path);
        }
    }
}

/// Append `webui.db` candidates found inside Docker volume directories whose
/// name mentions Open WebUI. Both rootful and rootless Docker layouts use the
/// same `volumes/<name>/_data` shape, so a missing base directory is harmless.
fn push_webui_volume_databases(base: &Path, paths: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.contains("open-webui")
            && !name.contains("open_webui")
            && !name.contains("openwebui")
        {
            continue;
        }
        push_if_absent(paths, entry.path().join("_data").join("webui.db"));
    }
}

/// Build optional roots from an environment override plus standard per-user
/// locations. Every entry is checked lazily by its collector.
fn harness_roots(env_name: &str, home_paths: &[&str], xdg_paths: &[&str]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(explicit) = env_path(env_name) {
        push_if_absent(&mut roots, explicit);
    }
    if let Some(home) = home() {
        for path in home_paths {
            push_if_absent(&mut roots, home.join(path));
        }
    }
    if let Some(data) = xdg_data_home() {
        for path in xdg_paths {
            push_if_absent(&mut roots, data.join(path));
        }
    }
    roots
}

/// Supported harness identifiers covered by the broad discovery pass.
pub const HARNESS_NAMES: [&str; 9] = [
    "hermes", "openclaw", "vibe", "qwen", "deepseek", "ollama", "opencode", "claude", "codex",
];

/// Colon-separated extra scan roots from `NODEAI_SCAN_DIRS`.
pub fn scan_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(value) = env::var("NODEAI_SCAN_DIRS") {
        for part in value.split(':') {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                push_if_absent(&mut out, PathBuf::from(trimmed));
            }
        }
    }
    out
}

/// Broad standard roots for one harness: the environment override,
/// `~/.<name>`, `~/<name>*`, `~/.config/<name>`, `~/.local/share/<name>`,
/// `~/.local/state/<name>`, platform extras, and `NODEAI_SCAN_DIRS` entries.
fn broad_roots(env_name: &str, name: &str, extra_home: &[&str]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(explicit) = env_path(env_name) {
        push_if_absent(&mut roots, explicit);
    }
    if let Some(home) = home() {
        push_if_absent(&mut roots, home.join(format!(".{name}")));
        // `~/<name>*` wildcard: any directory whose name starts with the
        // harness name, with or without the leading dot.
        if let Ok(entries) = fs::read_dir(&home) {
            let mut matches: Vec<PathBuf> = entries
                .flatten()
                .filter_map(|entry| {
                    let candidate = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    let dotted = format!(".{name}");
                    let matches = candidate == name
                        || candidate == dotted
                        || candidate.starts_with(name)
                        || candidate.starts_with(&dotted);
                    matches.then(|| entry.path()).filter(|path| path.is_dir())
                })
                .collect();
            matches.sort();
            for path in matches {
                push_if_absent(&mut roots, path);
            }
        }
        for path in [
            format!(".config/{name}"),
            format!(".local/share/{name}"),
            format!(".local/state/{name}"),
        ] {
            push_if_absent(&mut roots, home.join(path));
        }
        for path in extra_home {
            push_if_absent(&mut roots, home.join(path));
        }
    }
    if let Some(data) = xdg_data_home() {
        push_if_absent(&mut roots, data.join(name));
    }
    if let Some(state) = env::var_os("XDG_STATE_HOME").map(PathBuf::from) {
        push_if_absent(&mut roots, state.join(name));
    }
    for base in scan_dirs() {
        push_if_absent(&mut roots, base.join(name));
        if base
            .file_name()
            .and_then(|value| value.to_str())
            .map(|value| value.eq_ignore_ascii_case(name))
            .unwrap_or(false)
        {
            push_if_absent(&mut roots, base.clone());
        }
    }
    roots
}

/// Build the default candidate list from environment overrides and standard
/// per-user locations on Linux, macOS, and Windows.
pub fn discover() -> Discovery {
    let mut discovery = Discovery::default();

    let mut agent_dbs = Vec::new();
    if let Some(explicit) = env_path("OPENCODE_DB") {
        push_if_absent(&mut agent_dbs, explicit);
    }
    if let Some(explicit) = env_path("NODEAI_AGENT_DB") {
        push_if_absent(&mut agent_dbs, explicit);
    }
    let opencode_roots = broad_roots(
        "NODEAI_OPENCODE_DIR",
        "opencode",
        &[
            "Library/Application Support/opencode",
            "AppData/Local/opencode",
        ],
    );
    for root in &opencode_roots {
        push_if_absent(&mut agent_dbs, root.join("opencode.db"));
        find_named_files(root, "opencode.db", 0, &mut agent_dbs);
    }
    for base in scan_dirs() {
        find_named_files(&base, "opencode.db", 0, &mut agent_dbs);
    }
    discovery.agent_db_candidates = agent_dbs;

    // Open WebUI stores its SQLite database in several places depending on how
    // it was installed: a native per-user directory, a project checkout, a
    // container volume, or an explicit environment override. Docker containers
    // are handled separately by the collector, which copies the live database
    // out of the container without locking it.
    let mut webui_dbs = Vec::new();
    if let Some(explicit) = env_path("OPENWEBUI_DB") {
        push_if_absent(&mut webui_dbs, explicit);
    }
    if let Some(explicit) = env_path("NODEAI_WEBUI_DB") {
        push_if_absent(&mut webui_dbs, explicit);
    }
    if let Some(home) = home() {
        push_if_absent(&mut webui_dbs, home.join(".open-webui/webui.db"));
        push_if_absent(&mut webui_dbs, home.join(".webui/webui.db"));
        push_if_absent(
            &mut webui_dbs,
            home.join(".local/share/open-webui/webui.db"),
        );
        push_if_absent(
            &mut webui_dbs,
            home.join("open-webui/backend/data/webui.db"),
        );
        push_if_absent(
            &mut webui_dbs,
            home.join("Library/Application Support/open-webui/webui.db"),
        );
        push_webui_volume_databases(&home.join(".local/share/docker/volumes"), &mut webui_dbs);
        push_webui_volume_databases(&home.join("docker/volumes"), &mut webui_dbs);
    }
    if let Some(data) = xdg_data_home() {
        push_if_absent(&mut webui_dbs, data.join("open-webui").join("webui.db"));
    }
    // Project-local deployment and compose layouts.
    push_if_absent(&mut webui_dbs, PathBuf::from("./data/webui.db"));
    push_if_absent(&mut webui_dbs, PathBuf::from("./webui.db"));
    // Rootful Docker and Podman volume stores.
    push_webui_volume_databases(Path::new("/var/lib/docker/volumes"), &mut webui_dbs);
    push_webui_volume_databases(
        Path::new("/var/lib/containers/storage/volumes"),
        &mut webui_dbs,
    );
    for base in scan_dirs() {
        push_if_absent(&mut webui_dbs, base.join("webui.db"));
        find_named_files(&base, "webui.db", 0, &mut webui_dbs);
    }
    discovery.webui_db_candidates = webui_dbs;

    discovery.claude_roots = broad_roots(
        "NODEAI_CLAUDE_DIR",
        "claude",
        &[
            "Library/Application Support/Claude",
            "AppData/Roaming/Claude",
            "AppData/Local/Claude",
        ],
    );
    discovery.codex_roots = broad_roots(
        "NODEAI_CODEX_DIR",
        "codex",
        &[
            "Library/Application Support/Codex",
            "AppData/Roaming/Codex",
            "AppData/Local/Codex",
        ],
    );
    discovery.qwen_roots = broad_roots(
        "NODEAI_QWEN_DIR",
        "qwen",
        &[
            "Library/Application Support/qwen",
            "AppData/Roaming/qwen",
            "AppData/Local/qwen",
        ],
    );
    discovery.deepseek_roots = broad_roots(
        "NODEAI_DEEPSEEK_DIR",
        "deepseek",
        &[
            "Library/Application Support/DeepSeek",
            "AppData/Roaming/DeepSeek",
            "AppData/Local/DeepSeek",
        ],
    );
    discovery.vibe_roots = broad_roots(
        "NODEAI_VIBE_DIR",
        "vibe",
        &[
            "Library/Application Support/vibe",
            "AppData/Roaming/vibe",
            "AppData/Local/vibe",
        ],
    );
    discovery.ollama_roots = broad_roots(
        "NODEAI_OLLAMA_DIR",
        "ollama",
        &[".ollama/logs", "AppData/Local/Ollama"],
    );
    discovery.hermes_roots = broad_roots(
        "NODEAI_HERMES_DIR",
        "hermes",
        &[
            "Library/Application Support/hermes",
            "AppData/Roaming/hermes",
            "AppData/Local/hermes",
        ],
    );
    discovery.openclaw_roots = broad_roots(
        "NODEAI_OPENCLAW_DIR",
        "openclaw",
        &[
            ".clawdbot",
            ".moltbot",
            "Library/Application Support/openclaw",
            "AppData/Roaming/openclaw",
            "AppData/Local/openclaw",
        ],
    );

    discovery
}

/// Construct one collector per integration. Safe stubs are created even when
/// no directory exists.
pub fn build(discovery: Discovery, machine_id: &str) -> Vec<Box<dyn Collector>> {
    let machine = machine_id.to_string();
    let jsonl = |source: &'static str, harness: &'static str, roots: Vec<PathBuf>| {
        Box::new(jsonl_agents::JsonlCollector::new(
            source,
            harness,
            harness,
            roots,
            machine.clone(),
        )) as Box<dyn Collector>
    };
    vec![
        Box::new(agent_db::AgentDbCollector::new(
            discovery.agent_db_candidates,
            "OpenCode",
            machine.clone(),
        )),
        Box::new(webui_db::WebUiCollector::new(
            discovery.webui_db_candidates,
            "Open WebUI",
            machine.clone(),
        )),
        jsonl(SOURCE_AGENT_LOGS, "Ollama", discovery.ollama_roots),
        jsonl(SOURCE_AGENT_LOGS, "Vibe", discovery.vibe_roots),
        jsonl(SOURCE_AGENT_LOGS, "Qwen", discovery.qwen_roots),
        jsonl(SOURCE_AGENT_LOGS, "DeepSeek", discovery.deepseek_roots),
        jsonl(SOURCE_AGENT_LOGS, "Hermes", discovery.hermes_roots),
        jsonl(SOURCE_AGENT_SESSIONS, "OpenClaw", discovery.openclaw_roots),
        jsonl(SOURCE_AGENT_SESSIONS, "Claude Code", discovery.claude_roots),
        jsonl(SOURCE_AGENT_SESSIONS, "Codex", discovery.codex_roots),
    ]
}

/// Generic source labels used by the UI. No provider brands appear here.
pub fn source_label(source: &str) -> &'static str {
    match source {
        SOURCE_AGENT_STORE => "Agent store",
        SOURCE_WEB_CHAT => "Web chats",
        SOURCE_AGENT_LOGS => "Agent logs",
        SOURCE_AGENT_SESSIONS => "Agent sessions",
        _ => "Source",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_always_provides_safe_candidates() {
        let discovery = discover();
        assert!(!discovery.agent_db_candidates.is_empty());
        assert!(!discovery.webui_db_candidates.is_empty());
        assert!(!discovery.hermes_roots.is_empty());
        assert!(!discovery.openclaw_roots.is_empty());
        assert!(!discovery.claude_roots.is_empty());
        assert!(!discovery.codex_roots.is_empty());
        assert!(!discovery.qwen_roots.is_empty());
        assert!(!discovery.deepseek_roots.is_empty());
        assert!(!discovery.vibe_roots.is_empty());
        assert!(!discovery.ollama_roots.is_empty());
    }

    #[test]
    fn build_registers_every_requested_harness() {
        let collectors = build(discover(), "m-test");
        assert_eq!(collectors.len(), 10);
    }

    #[test]
    fn source_labels_are_generic() {
        assert_eq!(source_label(SOURCE_AGENT_STORE), "Agent store");
        assert_eq!(source_label("other"), "Source");
    }

    #[test]
    fn docker_volume_scan_finds_webui_databases() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let base =
            std::env::temp_dir().join(format!("nodeai-volumes-{}-{stamp}", std::process::id()));
        let webui = base.join("open-webui").join("_data");
        let other = base.join("unrelated").join("_data");
        fs::create_dir_all(&webui).expect("create webui volume");
        fs::create_dir_all(&other).expect("create other volume");
        fs::write(webui.join("webui.db"), b"").expect("touch webui db");
        fs::write(other.join("webui.db"), b"").expect("touch other db");

        let mut paths = Vec::new();
        push_webui_volume_databases(&base, &mut paths);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].ends_with("open-webui/_data/webui.db"));

        let _ = fs::remove_dir_all(&base);
    }
}
