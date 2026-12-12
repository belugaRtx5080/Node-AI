//! Terminal dashboard, snapshot report, and preview renderer.

pub mod canvas;
pub mod charts;
pub mod mascot;
pub mod render;
pub mod tabs;
pub mod theme;

use std::fmt::Write as FmtWrite;
use std::io::{self, IsTerminal, Write};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode,
    KeyEventKind, MouseButton, MouseEventKind,
};
use crossterm::{cursor, execute, terminal, SynchronizedUpdate};

use crate::achievements;
use crate::core::metrics::{format_int, format_usd_micros};
use crate::core::time_window::{AppState, BackupChoice, Tab, TimeWindow};
use crate::dataset::store::Summary;
use crate::dataset::{BackupDirs, Store};
use crate::engine::{self, Snapshot};
use crate::sources::{SourceHealth, Watcher};
use crate::ui::render::HeaderHit;

use self::canvas::Canvas;
use self::render::View;

/// Wait briefly for the first watcher batch. Used by snapshot and preview modes
/// so their output reflects the initial scan instead of an empty store.
pub fn receive_initial(store: &mut Store, watcher: &Watcher) -> (Vec<SourceHealth>, u64) {
    let mut health = Vec::new();
    let mut applied = 0u64;
    // The first scan may read a large local database, so allow a generous
    // deadline while still returning as soon as a batch arrives.
    let deadline = Instant::now() + Duration::from_millis(12_000);

    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match watcher
            .receiver
            .recv_timeout(remaining.min(Duration::from_millis(500)))
        {
            Ok(batch) => {
                let mut batch_applied = store.ingest(batch.events).applied;
                for import in batch.imports {
                    batch_applied += store.ingest(import.events).applied;
                }
                applied += batch_applied;
                health = batch.source_health;
                break;
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    while let Ok(batch) = watcher.receiver.try_recv() {
        let mut batch_applied = store.ingest(batch.events).applied;
        for import in batch.imports {
            batch_applied += store.ingest(import.events).applied;
        }
        applied += batch_applied;
        health = batch.source_health;
    }

    (health, applied)
}

/// Render one static dashboard frame as plain text (no escape sequences).
pub fn preview_text(
    store: &mut Store,
    state: &AppState,
    health: &[SourceHealth],
    stored_events: u64,
) -> String {
    let now = crate::sources::now_ms();
    let mut canvas = Canvas::new(140, 42);
    let data_dir = store.data_dir().display().to_string();
    let machine = store.machine_id().to_string();
    // One-shot preview runs on the main thread and may safely inspect the
    // backup directory so `[11 Settings]` previews real files.
    let mut state = state.clone();
    let dirs = crate::dataset::backup::BackupDirs {
        root: store.data_dir().join("backup"),
        imported: store.data_dir().join("backup").join("imported"),
    };
    let backups: Vec<BackupChoice> = crate::dataset::backup::list_backups(&dirs)
        .iter()
        .map(|file| BackupChoice {
            name: file.name.clone(),
            path: file.path.clone(),
            size: file.size,
            modified_ms: file.modified_ms,
        })
        .collect();
    state.set_backups(backups);
    let summary = store.summary(state.window, now);
    let view = View {
        summary,
        state: &state,
        health,
        machine_id: &machine,
        data_dir: &data_dir,
        stored_events,
        now_ms: now,
    };
    render::draw(&mut canvas, &view);
    canvas.to_plain()
}

/// Build a one-shot exact report for non-interactive terminals.
pub fn snapshot_text(store: &mut Store, health: &[SourceHealth], stored_events: u64) -> String {
    let now = crate::sources::now_ms();
    let window = TimeWindow::AllTime;
    let data_dir = store.data_dir().display().to_string();
    let machine = store.machine_id().to_string();
    let warning = store.warning().map(str::to_string);
    let summary = store.summary(window, now);
    let mut out = String::new();

    let _ = writeln!(out, "NodeAI v{} · snapshot", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "Data directory: {data_dir}");
    let _ = writeln!(out, "Machine: {machine}");
    let _ = writeln!(out, "Window: {}", window.description());
    let _ = writeln!(out, "Stored events: {}", format_int(stored_events));
    if let Some(warning) = warning {
        let _ = writeln!(out, "Warning: {warning}");
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "SOURCES");
    if health.is_empty() {
        let _ = writeln!(out, "  scanning...");
    }
    for source in health {
        let _ = writeln!(
            out,
            "  {:<7} {:<15} {}",
            source.state.label(),
            source.label,
            source.detail
        );
        for path in source.paths.iter() {
            let _ = writeln!(out, "           {path}");
        }
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "HARNESSES");
    let _ = writeln!(
        out,
        "  {:<20} {:>16} {:>10} {:>12}",
        "HARNESS", "TOKENS", "SESSIONS", "USD"
    );
    for harness in &summary.by_harness {
        let _ = writeln!(
            out,
            "  {:<20} {:>16} {:>10} {:>12}",
            truncate(&harness.key, 20),
            format_int(harness.totals.tokens.total()),
            format_int(harness.totals.sessions),
            format_usd_micros(harness.cost.value_micros())
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "USAGE");
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Total tokens",
        format_int(summary.totals.tokens.total())
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Input tokens",
        format_int(summary.totals.tokens.input)
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Output tokens",
        format_int(summary.totals.tokens.output)
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Cache read tokens",
        format_int(summary.totals.tokens.cache_read)
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Cache write tokens",
        format_int(summary.totals.tokens.cache_write)
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Reasoning tokens",
        format_int(summary.totals.tokens.reasoning)
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Messages",
        format_int(summary.totals.messages)
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Tool calls",
        format_int(summary.totals.tool_calls)
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Sessions",
        format_int(summary.totals.sessions)
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "COST");
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "API spend",
        format_usd_micros(summary.cost.api_micros)
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Equivalent value",
        format_usd_micros(summary.cost.local_micros)
    );
    let _ = writeln!(
        out,
        "  {:<22}{:>18}",
        "Cache savings",
        format_usd_micros(summary.cost.cache_saved_micros)
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "MODELS");
    let _ = writeln!(
        out,
        "  {:<30} {:>9} {:>14} {:>14} {:>14} {:>12}",
        "MODEL", "MESSAGES", "INPUT", "OUTPUT", "CACHE READ", "VALUE"
    );
    for model in summary.by_model.iter().take(20) {
        let name = truncate(&model.key, 30);
        let _ = writeln!(
            out,
            "  {:<30} {:>9} {:>14} {:>14} {:>14} {:>12}",
            name,
            format_int(model.totals.messages),
            format_int(model.totals.tokens.input),
            format_int(model.totals.tokens.output),
            format_int(model.totals.tokens.cache_read),
            format_usd_micros(model.cost.value_micros())
        );
    }
    if summary.by_model.len() > 20 {
        let _ = writeln!(
            out,
            "  ... {} more models",
            format_int(u64::try_from(summary.by_model.len() - 20).unwrap_or(0))
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "MODEL PRICING (USD PER 1M TOKENS)");
    let _ = writeln!(
        out,
        "  {:<30} {:<22} {:<6} {:>8} {:>8} {:>8} {:>10} {:>10}",
        "MODEL", "CATALOG TIER", "ROUTE", "IN", "OUT", "CACHE R", "USD", "EQUIV"
    );
    for profile in summary.model_profiles.iter().take(20) {
        let route = if profile.price.local {
            "local"
        } else if profile.free_route {
            "free"
        } else {
            "api"
        };
        let _ = writeln!(
            out,
            "  {:<30} {:<22} {:<6} {:>8} {:>8} {:>8} {:>10} {:>10}",
            truncate(&crate::pricing::normalize::display_name(&profile.name), 30),
            truncate(profile.price.display, 22),
            route,
            crate::pricing::format_rate(profile.price.input),
            crate::pricing::format_rate(profile.price.output),
            crate::pricing::format_rate(profile.price.cache_read),
            format_usd_micros(profile.cost.api_micros),
            format_usd_micros(profile.cost.local_micros)
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "  Free and local routes bill $0.00 actual spend; EQUIV is the equivalent cloud API value."
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "PROJECTS");
    for project in summary.by_project.iter().take(10) {
        let _ = writeln!(
            out,
            "  {:<34} {:>10} {:>16} {:>12}",
            truncate(&project.key, 34),
            format_int(project.totals.messages),
            format_int(project.totals.tokens.total()),
            format_usd_micros(project.cost.value_micros())
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "DAILY (latest 10)");
    for day in summary.by_day.iter().rev().take(10) {
        let _ = writeln!(
            out,
            "  {:<10} {:>18} {:>10} {:>12}",
            day.date,
            format_int(day.totals.tokens.total()),
            format_int(day.totals.messages),
            format_usd_micros(day.cost.value_micros())
        );
    }
    let _ = writeln!(out);

    let skills = crate::skills::SkillTree::discover(std::path::Path::new(&data_dir));
    let _ = writeln!(out, "SKILL TREE (AI-created)");
    let collapsed = std::collections::HashSet::new();
    for row in skills.rows(&collapsed) {
        let mut prefix = String::new();
        for last in &row.ancestors_last {
            prefix.push_str(if *last { "    " } else { "│   " });
        }
        if row.depth > 0 {
            prefix.push_str(if row.is_last {
                "└── "
            } else {
                "├── "
            });
        }
        let marker = if row.depth == 0 || row.expandable() {
            if row.expanded {
                "▼ "
            } else {
                "▶ "
            }
        } else {
            ""
        };
        match &row.kind {
            crate::skills::TreeRowKind::Domain(domain) => {
                let _ = writeln!(out, "  {prefix}{marker}{domain}");
            }
            crate::skills::TreeRowKind::Skill(skill) => {
                let _ = writeln!(
                    out,
                    "  {prefix}{marker}{} · {} · {} invocations · {} tokens · {}",
                    skill.name,
                    skill.creator,
                    format_int(skill.invocations),
                    format_int(skill.token_cost),
                    skill.path
                );
            }
        }
    }
    let _ = writeln!(out);

    let list = achievements::evaluate(&summary.achievement_stats());
    let unlocked = achievements::unlocked_count(&list);
    let _ = writeln!(out, "ACHIEVEMENTS: {} of {} unlocked", unlocked, list.len());

    out
}

fn truncate(value: &str, width: usize) -> String {
    value.chars().take(width).collect()
}

/// Run the live dashboard. Requires a TTY with raw mode support.
///
/// This thread owns only the terminal. The store, source scanners, SQLite
/// mirror, `docker` probes, and drop-in backup imports all run on background
/// threads and reach the dashboard as [`Snapshot`] values on a channel. Input
/// handling and frame painting therefore never wait on disk or subprocesses.
pub fn run_tui(store: Store, watcher: Watcher, backup_dirs: BackupDirs) -> Result<()> {
    if !io::stdout().is_terminal() {
        bail!("the interactive dashboard requires a terminal; use --snapshot or --preview");
    }

    let machine_id = store.machine_id().to_string();
    let data_dir = store.data_dir().display().to_string();

    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    let _guard = TerminalGuard;
    // The screen is cleared exactly once, here at startup. Resizes request one
    // extra clear; the render loop itself only overwrites existing cells.
    execute!(
        stdout,
        terminal::EnterAlternateScreen,
        terminal::Clear(terminal::ClearType::All),
        EnableMouseCapture,
        EnableBracketedPaste,
        cursor::Hide
    )?;

    // Hand every disk, SQLite, and subprocess concern to the sync worker.
    let skills = crate::skills::SkillTree::discover(store.data_dir());
    let engine = engine::spawn(store, watcher, backup_dirs);

    let mut state = AppState::default();
    state.set_skills(skills);
    let mut snapshot: Option<Snapshot> = None;
    let mut dirty = true;
    let mut clear_pending = false;
    let mut last_draw = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);

    loop {
        // Apply every queued snapshot without blocking the frame loop. The
        // receiver is polled, never awaited, so a slow sync can not stall input
        // or rendering.
        while let Ok(update) = engine.snapshots.try_recv() {
            apply_snapshot(&mut state, &update);
            snapshot = Some(update);
            dirty = true;
        }

        if event::poll(Duration::from_millis(80))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if state.tab == Tab::Settings
                        && tabs::settings::handle_key(&mut state, &engine, key.code)
                    {
                        dirty = true;
                    } else {
                        match key.code {
                            KeyCode::Char('q') | KeyCode::Esc => break,
                            KeyCode::Char(ch @ '0'..='9') => {
                                let digit = ch as u8 - b'0';
                                state.select_tab_digit(digit, crate::sources::now_ms());
                                dirty = true;
                            }
                            KeyCode::Char('w') => {
                                state.cycle_window();
                                state.chart_selection = None;
                                state.growth_selection = None;
                                state.reset_models_hub();
                                dirty = true;
                            }
                            KeyCode::Char('m') => {
                                state.cycle_growth_window();
                                dirty = true;
                            }
                            KeyCode::Char('g') => {
                                state.cycle_trend_period();
                                dirty = true;
                            }
                            KeyCode::Char('r') => {
                                state.resync_requested = true;
                                // A channel send only; the worker asks the watcher to
                                // replay full history.
                                engine.rescan();
                                dirty = true;
                            }
                            KeyCode::Char('b') => {
                                // Disk export happens on the worker; the confirmation
                                // arrives as a notice in the next snapshot.
                                engine.export_backup();
                                dirty = true;
                            }
                            KeyCode::Char('t') => {
                                if let Some(summary) = snapshot
                                    .as_ref()
                                    .and_then(|item| item.summary(state.window))
                                {
                                    let list = achievements::evaluate(&summary.achievement_stats());
                                    let current = state.equipped_title.clone();
                                    state.equipped_title =
                                        achievements::cycle_title(&list, current.as_deref())
                                            .map(str::to_string);
                                }
                                dirty = true;
                            }
                            KeyCode::Char('s') => {
                                if let Some(summary) = snapshot
                                    .as_ref()
                                    .and_then(|item| item.summary(state.window))
                                {
                                    if summary.achievement_stats().ai_overlord_unlocked() {
                                        state.overlord_theme = !state.overlord_theme;
                                    } else {
                                        state.overlord_theme = false;
                                    }
                                } else {
                                    state.overlord_theme = false;
                                }
                                dirty = true;
                            }
                            KeyCode::Char('[') => {
                                state.previous_achievement_filter();
                                dirty = true;
                            }
                            KeyCode::Char('e') if state.tab == Tab::SkillTree => {
                                tabs::skills::expand_all(&mut state);
                                dirty = true;
                            }
                            KeyCode::Char('c') if state.tab == Tab::SkillTree => {
                                tabs::skills::collapse_all(&mut state);
                                dirty = true;
                            }
                            KeyCode::Enter if state.tab == Tab::SkillTree => {
                                tabs::skills::toggle_selected(&mut state);
                                dirty = true;
                            }
                            KeyCode::Char(']') | KeyCode::Char('/') => {
                                state.next_achievement_filter();
                                dirty = true;
                            }
                            KeyCode::Up => {
                                match state.tab {
                                    Tab::ModelsHub => hub_move(&mut state, snapshot.as_ref(), -1)?,
                                    Tab::SkillTree => {
                                        let (width, height) = terminal::size()?;
                                        tabs::skills::move_selection(
                                            &mut state,
                                            -1,
                                            i32::from(width),
                                            i32::from(height).saturating_sub(4),
                                        );
                                    }
                                    _ => {
                                        state.achievement_scroll =
                                            state.achievement_scroll.saturating_sub(1);
                                    }
                                }
                                dirty = true;
                            }
                            KeyCode::Down => {
                                match state.tab {
                                    Tab::ModelsHub => hub_move(&mut state, snapshot.as_ref(), 1)?,
                                    Tab::SkillTree => {
                                        let (width, height) = terminal::size()?;
                                        tabs::skills::move_selection(
                                            &mut state,
                                            1,
                                            i32::from(width),
                                            i32::from(height).saturating_sub(4),
                                        );
                                    }
                                    _ => {
                                        let count =
                                            filtered_achievement_count(snapshot.as_ref(), &state);
                                        state.achievement_scroll = state
                                            .achievement_scroll
                                            .saturating_add(1)
                                            .min(count.saturating_sub(1));
                                    }
                                }
                                dirty = true;
                            }
                            KeyCode::PageUp => {
                                match state.tab {
                                    Tab::ModelsHub => hub_move(&mut state, snapshot.as_ref(), -5)?,
                                    Tab::SkillTree => {
                                        let (width, height) = terminal::size()?;
                                        tabs::skills::move_selection(
                                            &mut state,
                                            -5,
                                            i32::from(width),
                                            i32::from(height).saturating_sub(4),
                                        );
                                    }
                                    _ => {
                                        state.achievement_scroll =
                                            state.achievement_scroll.saturating_sub(5);
                                    }
                                }
                                dirty = true;
                            }
                            KeyCode::PageDown => {
                                match state.tab {
                                    Tab::ModelsHub => hub_move(&mut state, snapshot.as_ref(), 5)?,
                                    Tab::SkillTree => {
                                        let (width, height) = terminal::size()?;
                                        tabs::skills::move_selection(
                                            &mut state,
                                            5,
                                            i32::from(width),
                                            i32::from(height).saturating_sub(4),
                                        );
                                    }
                                    _ => {
                                        let count =
                                            filtered_achievement_count(snapshot.as_ref(), &state);
                                        state.achievement_scroll = state
                                            .achievement_scroll
                                            .saturating_add(5)
                                            .min(count.saturating_sub(1));
                                    }
                                }
                                dirty = true;
                            }
                            KeyCode::Home if state.tab == Tab::ModelsHub => {
                                hub_move_to(&mut state, snapshot.as_ref(), 0)?;
                                dirty = true;
                            }
                            KeyCode::End if state.tab == Tab::ModelsHub => {
                                hub_move_to(&mut state, snapshot.as_ref(), usize::MAX)?;
                                dirty = true;
                            }
                            KeyCode::Home if state.tab == Tab::SkillTree => {
                                let (width, height) = terminal::size()?;
                                tabs::skills::move_to(
                                    &mut state,
                                    0,
                                    i32::from(width),
                                    i32::from(height).saturating_sub(4),
                                );
                                dirty = true;
                            }
                            KeyCode::End if state.tab == Tab::SkillTree => {
                                let (width, height) = terminal::size()?;
                                tabs::skills::move_to(
                                    &mut state,
                                    usize::MAX,
                                    i32::from(width),
                                    i32::from(height).saturating_sub(4),
                                );
                                dirty = true;
                            }
                            KeyCode::Tab | KeyCode::Right => {
                                state.tab = state.tab.next();
                                state.settings_editing = false;
                                state.settings_modal = None;
                                dirty = true;
                            }
                            KeyCode::BackTab | KeyCode::Left => {
                                let tabs = Tab::ALL;
                                let index =
                                    tabs.iter().position(|tab| *tab == state.tab).unwrap_or(0);
                                state.tab = tabs[(index + tabs.len() - 1) % tabs.len()];
                                state.settings_editing = false;
                                state.settings_modal = None;
                                dirty = true;
                            }
                            _ => {}
                        }
                    }
                }
                Event::Mouse(mouse) => {
                    let (width, height) = terminal::size()?;
                    let x = i32::from(mouse.column);
                    let y = i32::from(mouse.row);
                    let bottom = i32::from(height).saturating_sub(4);
                    match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if state.settings_modal.is_some() {
                                if let Some(hit) =
                                    tabs::settings::hit_test(&state, i32::from(width), bottom, x, y)
                                {
                                    tabs::settings::apply_hit(&mut state, &engine, hit);
                                    dirty = true;
                                }
                            } else if let Some(hit) = render::header_hit(x, y, i32::from(width)) {
                                match hit {
                                    HeaderHit::Tab(number) => state.select_tab(number),
                                    HeaderHit::Window(window) => {
                                        state.window = window;
                                        state.chart_selection = None;
                                        state.growth_selection = None;
                                        state.reset_models_hub();
                                    }
                                }
                                dirty = true;
                            } else if state.tab == Tab::Settings {
                                if let Some(hit) =
                                    tabs::settings::hit_test(&state, i32::from(width), bottom, x, y)
                                {
                                    tabs::settings::apply_hit(&mut state, &engine, hit);
                                    dirty = true;
                                }
                            } else if state.tab == Tab::Charts {
                                // Hit testing uses the pre-computed snapshot
                                // summary; no SQLite work happens here.
                                if let Some(summary) = snapshot
                                    .as_ref()
                                    .and_then(|item| item.summary(state.window))
                                {
                                    if let Some(selection) = tabs::charts::hit_test(
                                        i32::from(width),
                                        bottom,
                                        x,
                                        y,
                                        summary,
                                    ) {
                                        state.chart_selection = Some(selection);
                                        dirty = true;
                                    }
                                }
                            } else if state.tab == Tab::Trends {
                                if let Some(summary) = snapshot
                                    .as_ref()
                                    .and_then(|item| item.summary(state.window))
                                {
                                    if let Some(hit) = tabs::trends::hit_test(
                                        i32::from(width),
                                        bottom,
                                        x,
                                        y,
                                        summary,
                                        state.trend_period,
                                    ) {
                                        match hit {
                                            tabs::trends::TrendsHit::Period(period) => {
                                                state.trend_period = period;
                                                state.trend_selection = None;
                                            }
                                            tabs::trends::TrendsHit::Bucket(index) => {
                                                state.trend_selection = Some(index);
                                            }
                                        }
                                        dirty = true;
                                    }
                                }
                            } else if state.tab == Tab::Growth {
                                let now = crate::sources::now_ms();
                                if let Some(summary) = snapshot
                                    .as_ref()
                                    .and_then(|item| item.summary(state.window))
                                {
                                    if let Some(hit) = tabs::growth::hit_test(
                                        i32::from(width),
                                        bottom,
                                        x,
                                        y,
                                        summary,
                                        state.growth_window,
                                        now,
                                    ) {
                                        match hit {
                                            tabs::growth::GrowthHit::Pill(pill) => {
                                                tabs::growth::apply_pill(&mut state, pill);
                                            }
                                            tabs::growth::GrowthHit::Point(index) => {
                                                state.growth_selection = Some(index);
                                            }
                                        }
                                        dirty = true;
                                    }
                                }
                            } else if state.tab == Tab::ModelsHub {
                                if let Some(summary) = snapshot
                                    .as_ref()
                                    .and_then(|item| item.summary(state.window))
                                {
                                    let list = tabs::hub::entries(summary);
                                    let scroll = tabs::hub::scroll_offset(
                                        &state,
                                        &list,
                                        i32::from(width),
                                        bottom,
                                    );
                                    if let Some(index) = tabs::hub::row_at(
                                        i32::from(width),
                                        bottom,
                                        x,
                                        y,
                                        scroll,
                                        list.len(),
                                    ) {
                                        tabs::hub::select(
                                            &mut state,
                                            &list,
                                            index,
                                            i32::from(width),
                                            bottom,
                                        );
                                        dirty = true;
                                    }
                                }
                            } else if state.tab == Tab::SkillTree {
                                let rows = tabs::skills::tree_rows(&state);
                                let count = rows.len();
                                let scroll =
                                    tabs::skills::scroll_offset(&state, i32::from(width), bottom);
                                if let Some(index) = tabs::skills::row_at(
                                    i32::from(width),
                                    bottom,
                                    x,
                                    y,
                                    scroll,
                                    count,
                                ) {
                                    let target = rows
                                        .get(index)
                                        .map(|row| (row.id.clone(), row.expandable()));
                                    drop(rows);
                                    if let Some((id, expandable)) = target {
                                        tabs::skills::select_index(
                                            &mut state,
                                            index,
                                            i32::from(width),
                                            bottom,
                                        );
                                        if expandable {
                                            tabs::skills::toggle_row(&mut state, &id);
                                        }
                                        dirty = true;
                                    }
                                }
                            }
                        }
                        MouseEventKind::Moved if state.tab == Tab::Growth => {
                            let now = crate::sources::now_ms();
                            if let Some(summary) = snapshot
                                .as_ref()
                                .and_then(|item| item.summary(state.window))
                            {
                                let hit = tabs::growth::hit_test(
                                    i32::from(width),
                                    bottom,
                                    x,
                                    y,
                                    summary,
                                    state.growth_window,
                                    now,
                                );
                                if let Some(tabs::growth::GrowthHit::Point(index)) = hit {
                                    if state.growth_selection != Some(index) {
                                        state.growth_selection = Some(index);
                                        dirty = true;
                                    }
                                }
                            }
                        }
                        MouseEventKind::Moved if state.tab == Tab::ModelsHub => {
                            if let Some(summary) = snapshot
                                .as_ref()
                                .and_then(|item| item.summary(state.window))
                            {
                                let list = tabs::hub::entries(summary);
                                let scroll = tabs::hub::scroll_offset(
                                    &state,
                                    &list,
                                    i32::from(width),
                                    bottom,
                                );
                                if let Some(index) = tabs::hub::row_at(
                                    i32::from(width),
                                    bottom,
                                    x,
                                    y,
                                    scroll,
                                    list.len(),
                                ) {
                                    if tabs::hub::selected_index(&state, &list) != index {
                                        tabs::hub::select(
                                            &mut state,
                                            &list,
                                            index,
                                            i32::from(width),
                                            bottom,
                                        );
                                        dirty = true;
                                    }
                                }
                            }
                        }
                        MouseEventKind::ScrollDown if state.tab == Tab::ModelsHub => {
                            hub_move(&mut state, snapshot.as_ref(), 3)?;
                            dirty = true;
                        }
                        MouseEventKind::ScrollUp if state.tab == Tab::ModelsHub => {
                            hub_move(&mut state, snapshot.as_ref(), -3)?;
                            dirty = true;
                        }
                        MouseEventKind::ScrollDown if state.tab == Tab::SkillTree => {
                            let (width, height) = terminal::size()?;
                            tabs::skills::move_selection(
                                &mut state,
                                3,
                                i32::from(width),
                                i32::from(height).saturating_sub(4),
                            );
                            dirty = true;
                        }
                        MouseEventKind::ScrollUp if state.tab == Tab::SkillTree => {
                            let (width, height) = terminal::size()?;
                            tabs::skills::move_selection(
                                &mut state,
                                -3,
                                i32::from(width),
                                i32::from(height).saturating_sub(4),
                            );
                            dirty = true;
                        }
                        MouseEventKind::ScrollDown if state.tab == Tab::Settings => {
                            state.move_settings_selection(3);
                            dirty = true;
                        }
                        MouseEventKind::ScrollUp if state.tab == Tab::Settings => {
                            state.move_settings_selection(-3);
                            dirty = true;
                        }
                        _ => {}
                    }
                }
                Event::Paste(text) => {
                    if state.tab == Tab::Settings {
                        tabs::settings::paste_text(&mut state, &text);
                        dirty = true;
                    }
                }
                Event::Resize(_, _) => {
                    // Allowed clear: the cell grid changed shape. This is the
                    // only clear after startup.
                    clear_pending = true;
                    dirty = true;
                }
                _ => {}
            }
        }
        state.expire_banner(crate::sources::now_ms());

        if dirty || last_draw.elapsed() >= Duration::from_millis(250) {
            let (mut width, mut height) = terminal::size()?;
            // Some multiplexers report a zero-sized window before the first
            // resize event; use a conservative default instead of drawing
            // nothing.
            if width == 0 || height == 0 {
                width = 100;
                height = 32;
            }
            let now = crate::sources::now_ms();
            let mut canvas = Canvas::new(width, height);

            // Before the first worker snapshot arrives, paint a zeroed summary
            // instead of blocking the render thread on the initial scan.
            let fallback;
            let summary = match snapshot
                .as_ref()
                .and_then(|item| item.summary(state.window))
            {
                Some(summary) => summary,
                None => {
                    fallback = Summary::empty(state.window, now);
                    &fallback
                }
            };
            let health: &[SourceHealth] = match snapshot.as_ref() {
                Some(item) => &item.health,
                None => &[],
            };
            let stored_events = snapshot
                .as_ref()
                .map(|item| item.stored_events)
                .unwrap_or(0);

            let view = View {
                summary,
                state: &state,
                health,
                machine_id: &machine_id,
                data_dir: &data_dir,
                stored_events,
                now_ms: now,
            };
            render::draw(&mut canvas, &view);

            if clear_pending {
                execute!(stdout, terminal::Clear(terminal::ClearType::All))?;
                clear_pending = false;
            }

            let frame = canvas.to_ansi();
            // One buffered write per frame, wrapped in a synchronized update so
            // the terminal composites the whole screen atomically. This is what
            // removes tearing and frame jumps on Kitty and compatible emulators.
            stdout.sync_update(|out| out.write_all(frame.as_bytes()))??;
            last_draw = Instant::now();
            dirty = false;
        }
    }

    Ok(())
}

/// Apply a worker snapshot to the presentation state. Pure memory work: the
/// snapshot already contains every value the dashboard needs.
fn apply_snapshot(state: &mut AppState, snapshot: &Snapshot) {
    state.last_sync_ms = snapshot.last_sync_ms;
    state.last_scan_ms = snapshot.last_scan_ms;
    state.ingested_events = snapshot.ingested_events;
    if snapshot.resync_finished {
        state.resync_requested = false;
    }
    if let Some(notice) = &snapshot.notice {
        state.set_banner(notice.text.clone(), notice.at_ms);
    }
    let backups: Vec<BackupChoice> = snapshot
        .backup_files
        .iter()
        .map(|file| BackupChoice {
            name: file.name.clone(),
            path: file.path.clone(),
            size: file.size,
            modified_ms: file.modified_ms,
        })
        .collect();
    state.set_backups(backups);
    if snapshot.last_backup_path.is_some() {
        state.last_backup_path = snapshot.last_backup_path.clone();
    }
    if let Some(title) = &snapshot.imported_title {
        if !title.trim().is_empty() {
            state.equipped_title = Some(title.clone());
        }
    }
}

fn filtered_achievement_count(snapshot: Option<&Snapshot>, state: &AppState) -> usize {
    let Some(summary) = snapshot.and_then(|item| item.summary(state.window)) else {
        return 0;
    };
    achievements::evaluate(&summary.achievement_stats())
        .iter()
        .filter(|achievement| achievement.category == state.achievement_filter)
        .count()
}

/// Build the Models Hub list for the current snapshot and window.
fn hub_entries<'a>(
    snapshot: Option<&'a Snapshot>,
    window: TimeWindow,
) -> Option<Vec<tabs::hub::HubEntry<'a>>> {
    let summary = snapshot?.summary(window)?;
    Some(tabs::hub::entries(summary))
}

/// Step the Models Hub selection from the keyboard or mouse wheel.
fn hub_move(state: &mut AppState, snapshot: Option<&Snapshot>, delta: isize) -> Result<()> {
    if let Some(list) = hub_entries(snapshot, state.window) {
        let (width, height) = terminal::size()?;
        let bottom = i32::from(height).saturating_sub(4);
        tabs::hub::move_selection(state, &list, delta, i32::from(width), bottom);
    }
    Ok(())
}

/// Jump the Models Hub selection to the first or last row.
fn hub_move_to(state: &mut AppState, snapshot: Option<&Snapshot>, index: usize) -> Result<()> {
    if let Some(list) = hub_entries(snapshot, state.window) {
        let (width, height) = terminal::size()?;
        let bottom = i32::from(height).saturating_sub(4);
        let target = index.min(list.len().saturating_sub(1));
        tabs::hub::select(state, &list, target, i32::from(width), bottom);
    }
    Ok(())
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = execute!(
            stdout,
            crossterm::event::DisableMouseCapture,
            DisableBracketedPaste,
            cursor::Show,
            crossterm::style::ResetColor,
            terminal::LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncation_keeps_width() {
        assert_eq!(truncate("abcdef", 3), "abc");
        assert_eq!(truncate("abc", 6), "abc");
    }
}
