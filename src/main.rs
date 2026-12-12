//! NodeAI — a local AI usage dashboard with exact metrics.
//!
//! Stage 1 exposes the complete metrics, pricing, storage, and health API.
//! Several helpers are exercised by tests today and wired into later stages.

#![allow(dead_code)]

mod achievements;
mod cli;
mod core;
mod dataset;
mod engine;
mod pricing;
mod skills;
mod sources;
mod ui;

use std::io::IsTerminal;

use anyhow::Result;

fn main() {
    if let Err(error) = run() {
        eprintln!("NodeAI: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = cli::parse()?;
    if args.help {
        print!("{}", cli::help());
        return Ok(());
    }
    if args.version {
        println!("NodeAI v{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let machine = dataset::machine_id();
    let mut store = dataset::Store::open(&args.data_dir, machine)?;
    if let Some(warning) = store.warning() {
        eprintln!("NodeAI: {warning}");
    }
    let override_path = store.data_dir().join("pricing_override.json");
    match pricing::load_overrides(&override_path) {
        Ok(0) => {}
        Ok(count) => {
            eprintln!(
                "NodeAI: loaded {count} pricing override(s) from {}",
                override_path.display()
            );
        }
        Err(error) => eprintln!("NodeAI: pricing override ignored: {error:#}"),
    }

    let backup_dirs = dataset::backup::ensure(store.data_dir())?;
    let skip_prefix = format!("nodeai_backup_{}_", dataset::backup::hostname());
    let discovery = sources::discover();
    let collectors = sources::build(discovery, store.machine_id());
    let watcher = sources::spawn(collectors, backup_dirs.clone(), skip_prefix);

    if args.preview {
        let (health, _) = ui::receive_initial(&mut store, &watcher);
        let mut state = core::AppState::default();
        state.set_skills(skills::SkillTree::discover(store.data_dir()));
        if let Some(tab) = args.tab {
            state.select_tab(tab);
        }
        if let Some(window) = args.window.as_deref() {
            state.window = match window {
                "24h" => core::time_window::TimeWindow::Last24h,
                "7d" => core::time_window::TimeWindow::Last7d,
                "30d" => core::time_window::TimeWindow::Last30d,
                _ => core::time_window::TimeWindow::AllTime,
            };
        }
        if let Some(period) = args.period.as_deref() {
            state.trend_period = match period {
                "months" => core::time_window::TrendPeriod::Months,
                "years" => core::time_window::TrendPeriod::Years,
                _ => core::time_window::TrendPeriod::Days,
            };
        }
        let stored = store.stored_events();
        println!("{}", ui::preview_text(&mut store, &state, &health, stored));
        return Ok(());
    }

    if args.snapshot || !std::io::stdout().is_terminal() {
        let (health, _) = ui::receive_initial(&mut store, &watcher);
        let stored = store.stored_events();
        println!("{}", ui::snapshot_text(&mut store, &health, stored));
        return Ok(());
    }

    ui::run_tui(store, watcher, backup_dirs)
}
