//! Dashboard shell: frame, header, key bar, and tab dispatch.
//!
//! Every value shown by a tab comes from exact integer records and is formatted
//! with commas; charts are proportional but never replace a textual counter.

use chrono::TimeZone;

use crate::achievements::{self, AchievementStats};
use crate::core::metrics::format_int;
use crate::core::time_window::{AppState, Tab, TimeWindow};
use crate::dataset::store::Summary;
use crate::sources::SourceHealth;
use crate::ui::canvas::Canvas;
use crate::ui::tabs;
use crate::ui::theme;

pub struct View<'a> {
    pub summary: &'a Summary,
    pub state: &'a AppState,
    pub health: &'a [SourceHealth],
    pub machine_id: &'a str,
    pub data_dir: &'a str,
    pub stored_events: u64,
    pub now_ms: i64,
}

pub fn draw(canvas: &mut Canvas, view: &View<'_>) {
    let width = i32::from(canvas.width);
    let height = i32::from(canvas.height);
    let stats = view.summary.achievement_stats();
    let prestige = view.state.overlord_theme && stats.ai_overlord_unlocked();
    canvas.set_prestige(prestige);
    canvas.frame();

    if width < 68 || height < 16 {
        draw_too_small(canvas, width, height);
        return;
    }

    let bottom = height - 4;
    draw_header(canvas, view, width, &stats, prestige);
    canvas.separator(2);
    canvas.separator(height - 3);

    match view.state.tab {
        Tab::Overview => tabs::overview::draw(canvas, view, width, bottom),
        Tab::Models => tabs::models::draw(canvas, view, width, bottom),
        Tab::Daily => tabs::daily::draw(canvas, view, width, bottom),
        Tab::Projects => tabs::projects::draw(canvas, view, width, bottom),
        Tab::Charts => tabs::charts::draw(canvas, view, width, bottom),
        Tab::Achievements => tabs::achievements::draw(canvas, view, width, bottom),
        Tab::Trends => tabs::trends::draw(canvas, view, width, bottom),
        Tab::Growth => tabs::growth::draw(canvas, view, width, bottom),
        Tab::ModelsHub => tabs::hub::draw(canvas, view, width, bottom),
        Tab::SkillTree => tabs::skills::draw(canvas, view, width, bottom),
        Tab::Settings => tabs::settings::draw(canvas, view, width, bottom),
    }

    draw_keybar(canvas, view, width, height);
}

/// Draw the top title line, equipped title badge, tab strip, and window pills.
fn draw_header(
    canvas: &mut Canvas,
    view: &View<'_>,
    width: i32,
    stats: &AchievementStats,
    prestige: bool,
) {
    let title = format!(" NodeAI v{} ", env!("CARGO_PKG_VERSION"));
    canvas.text(2, 0, &title, theme::TEXT, true);
    let subtitle = "local AI usage monitor ";
    let subtitle_x = 2 + title.chars().count() as i32 + 1;

    let clock_start = if width >= 72 {
        let clock = chrono::Local
            .timestamp_millis_opt(view.now_ms)
            .single()
            .map(|value| value.format("%H:%M:%S").to_string())
            .unwrap_or_else(|| "--:--:--".to_string());
        let live = format!("● LIVE {} ", clock);
        let start = width - 2 - live.chars().count() as i32;
        if start > 22 {
            canvas.text(start, 0, &live, theme::ACCENT, false);
            Some(start)
        } else {
            None
        }
    } else {
        None
    };

    let limit = clock_start.unwrap_or(width - 2);
    let banner = view
        .state
        .banner
        .as_ref()
        .filter(|banner| banner.visible(view.now_ms));
    if let Some(banner) = banner {
        // Transient confirmations replace the subtitle so they fit on narrow
        // terminals and never collide with the live clock.
        let text = format!(" ◆ {} ", banner.text);
        canvas.text_limit(
            subtitle_x,
            0,
            (limit - subtitle_x).max(0),
            &text,
            theme::ELECTRIC_CYAN,
            true,
        );
    } else {
        canvas.text(subtitle_x, 0, subtitle, theme::MUTED, false);
        let mut badge_x = subtitle_x + subtitle.chars().count() as i32 + 1;
        let list = achievements::evaluate(stats);
        if let Some(equipped) =
            achievements::equipped_title(&list, view.state.equipped_title.as_deref())
        {
            let badge = format!(" ◆ {equipped} ");
            if badge_x + badge.chars().count() as i32 <= limit {
                canvas.text(badge_x, 0, &badge, theme::ICE, true);
                badge_x += badge.chars().count() as i32;
            }
        }
        if prestige {
            let badge = " [AI OVERLORD] ";
            if badge_x + badge.chars().count() as i32 <= limit {
                canvas.text(badge_x, 0, badge, theme::ELECTRIC_CYAN, true);
            }
        }
    }

    let mut x = 2;
    let compact = width < 150;
    for tab in Tab::ALL {
        let label = if compact {
            tab.compact_label()
        } else {
            tab.numbered_label()
        };
        if x + label.chars().count() as i32 > width - 2 {
            break;
        }
        let active = tab == view.state.tab;
        let color = if active { theme::ACCENT } else { theme::MUTED };
        canvas.text(x, 1, &label, color, active);
        x += label.chars().count() as i32 + 1;
    }
    if compact {
        let name = format!(" {}", view.state.tab.label());
        canvas.text_limit(x + 1, 1, (width - 2 - x).max(0), &name, theme::ACCENT, true);
    }

    if width >= 92 {
        let labels: Vec<&str> = TimeWindow::ALL
            .iter()
            .map(|window| window.label())
            .collect();
        let total: i32 = labels
            .iter()
            .map(|label| label.chars().count() as i32)
            .sum::<i32>()
            + (labels.len() as i32 - 1) * 3;
        let mut start = width - 3 - total;
        if start > x {
            for (index, window) in TimeWindow::ALL.iter().enumerate() {
                let active = *window == view.state.window;
                let color = if active { theme::ACCENT } else { theme::MUTED };
                let label = labels[index];
                canvas.text(start, 1, label, color, active);
                start += label.chars().count() as i32 + 3;
            }
        }
    }
}

/// Result of clicking the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderHit {
    Tab(u8),
    Window(TimeWindow),
}

/// Map a mouse cell on the header to a tab or window pill. Mirrors the exact
/// layout used by [`draw_header`].
pub fn header_hit(x: i32, y: i32, width: i32) -> Option<HeaderHit> {
    if y != 1 {
        return None;
    }
    let mut cursor = 2;
    let compact = width < 150;
    for tab in Tab::ALL {
        let label = if compact {
            tab.compact_label()
        } else {
            tab.numbered_label()
        };
        let label_width = label.chars().count() as i32;
        if cursor + label_width > width - 2 {
            break;
        }
        if x >= cursor && x < cursor + label_width {
            return Some(HeaderHit::Tab(tab.index() as u8));
        }
        cursor += label_width + 1;
    }

    if width >= 92 {
        let labels: Vec<&str> = TimeWindow::ALL
            .iter()
            .map(|window| window.label())
            .collect();
        let total: i32 = labels
            .iter()
            .map(|label| label.chars().count() as i32)
            .sum::<i32>()
            + (labels.len() as i32 - 1) * 3;
        let mut start = width - 3 - total;
        if start > cursor {
            for window in TimeWindow::ALL {
                let label_width = window.label().chars().count() as i32;
                if x >= start && x < start + label_width {
                    return Some(HeaderHit::Window(window));
                }
                start += label_width + 3;
            }
        }
    }
    None
}

fn draw_too_small(canvas: &mut Canvas, width: i32, height: i32) {
    if height > 2 {
        canvas.text_limit(
            3,
            height / 2,
            width - 6,
            "Terminal too small. Need at least 68x16.",
            theme::MUTED,
            false,
        );
    }
}

fn draw_keybar(canvas: &mut Canvas, view: &View<'_>, width: i32, height: i32) {
    let y = height - 2;
    let mut x = 2;
    x = draw_key(canvas, x, y, "1-11", " tabs");
    x = draw_key(canvas, x, y, "w", " window");
    x = draw_key(canvas, x, y, "g", " period");
    x = draw_key(canvas, x, y, "b", " backup");
    x = draw_key(canvas, x, y, "t", " title");
    x = draw_key(canvas, x, y, "s", " theme");
    x = draw_key(canvas, x, y, "r", " sync");
    if view.state.tab == Tab::Settings && width >= 110 {
        x = draw_key(canvas, x, y, "enter", " activate");
        x = draw_key(canvas, x, y, "/", " paste");
    }
    if view.state.tab == Tab::SkillTree && width >= 120 {
        x = draw_key(canvas, x, y, "enter", " toggle");
        x = draw_key(canvas, x, y, "e/c", " all");
    }
    if width >= 96 && view.state.tab != Tab::Settings {
        x = draw_key(canvas, x, y, "/", " filter");
    }
    let _ = draw_key(canvas, x, y, "q", " quit");

    if width >= 96 {
        let status = format!(
            "sync {} ms · {} events",
            format_int(view.state.last_scan_ms),
            format_int(view.stored_events)
        );
        let start = width - 3 - status.chars().count() as i32;
        if start > x + 2 {
            canvas.text(start, y, &status, theme::MUTED, false);
        }
    }
}

fn draw_key(canvas: &mut Canvas, x: i32, y: i32, key: &str, label: &str) -> i32 {
    let x = canvas.text(x, y, key, theme::ACCENT, true);
    canvas.text(x, y, label, theme::MUTED, false);
    x + label.chars().count() as i32 + 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::{CostTotals, TokenCounts, UsageTotals};
    use crate::dataset::store::{DayUsage, HourUsage, Summary, ToolUsage, UsageGroup};

    fn sample_summary() -> Summary {
        let totals = UsageTotals {
            tokens: TokenCounts {
                input: 1_000,
                output: 500,
                cache_read: 3_000,
                cache_write: 10,
                reasoning: 20,
            },
            messages: 3,
            tool_calls: 2,
            sessions: 1,
        };
        // Lifetime counters are large enough to unlock the `AI Lord` title so
        // the overview badge can be asserted.
        let all_time_totals = UsageTotals {
            tokens: TokenCounts {
                input: 400_000_000_001,
                ..totals.tokens
            },
            ..totals
        };
        let day = DayUsage {
            date: "2026-12-10".to_string(),
            totals,
            cost: CostTotals {
                api_micros: 1_500_000,
                local_micros: 0,
                cache_saved_micros: 200_000,
            },
            top_model: "sample-model".to_string(),
        };
        Summary {
            window: TimeWindow::AllTime,
            start_ms: None,
            generated_ms: 0,
            totals,
            cost: CostTotals {
                api_micros: 1_500_000,
                local_micros: 250_000,
                cache_saved_micros: 200_000,
            },
            by_model: vec![UsageGroup {
                key: "sample-model".to_string(),
                secondary: "sample-provider".to_string(),
                totals,
                cost: CostTotals::default(),
                tools: vec![ToolUsage {
                    name: "bash".to_string(),
                    calls: 2,
                }],
                top_model: "sample-model".to_string(),
            }],
            model_profiles: Vec::new(),
            by_day: vec![day.clone()],
            by_project: vec![UsageGroup {
                key: "/home/user/NodeAI".to_string(),
                secondary: String::new(),
                totals,
                cost: CostTotals::default(),
                tools: vec![ToolUsage {
                    name: "bash".to_string(),
                    calls: 2,
                }],
                top_model: "sample-model".to_string(),
            }],
            by_source: Vec::new(),
            by_harness: vec![UsageGroup {
                key: "OpenCode".to_string(),
                secondary: String::new(),
                totals,
                cost: CostTotals::default(),
                tools: vec![ToolUsage {
                    name: "bash".to_string(),
                    calls: 2,
                }],
                top_model: "sample-model".to_string(),
            }],
            by_tool: vec![ToolUsage {
                name: "bash".to_string(),
                calls: 2,
            }],
            by_hour: (0u8..24)
                .map(|hour| HourUsage {
                    hour,
                    totals: if hour == 12 {
                        totals
                    } else {
                        UsageTotals::default()
                    },
                    cost: CostTotals::default(),
                    top_model: if hour == 12 {
                        "sample-model".to_string()
                    } else {
                        String::new()
                    },
                })
                .collect(),
            history_by_day: vec![day],
            all_time_harness_tokens: Vec::new(),
            all_time_totals,
            all_time_cost: CostTotals::default(),
            all_time_models: 1,
            all_time_code_edits: 0,
            all_time_max_cache_read: 0,
            all_time_prompts: 0,
            all_time_night_messages: 0,
        }
    }

    fn view_for<'a>(summary: &'a Summary, state: &'a AppState) -> View<'a> {
        View {
            summary,
            state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        }
    }

    #[test]
    fn every_tab_renders_within_a_small_terminal() {
        let summary = sample_summary();
        for tab in Tab::ALL {
            let state = AppState {
                tab,
                ..AppState::default()
            };
            let view = view_for(&summary, &state);
            for (width, height) in [(68u16, 16u16), (100, 30), (160, 44)] {
                let mut canvas = Canvas::new(width, height);
                draw(&mut canvas, &view);
                let plain = canvas.to_plain();
                let rows: Vec<&str> = plain.lines().collect();
                assert_eq!(rows.len(), usize::from(height));
                assert!(rows[0].starts_with('┌'));
                assert!(rows[0].ends_with('┐'));
                assert!(rows[rows.len() - 1].starts_with('└'));
                assert!(rows[rows.len() - 1].ends_with('┘'));
                assert!(!plain.contains('?'), "unsafe glyph at {width}x{height}");
                for row in &rows {
                    assert!(
                        matches!(row.chars().next(), Some('┌' | '│' | '├' | '└')),
                        "left border broken at {width}x{height} ({tab:?}): {row}"
                    );
                    assert!(
                        matches!(row.chars().last(), Some('┐' | '│' | '┤' | '┘')),
                        "right border broken at {width}x{height} ({tab:?}): {row}"
                    );
                }
            }
        }
    }

    #[test]
    fn overview_shows_mascot_metrics_and_heatmap() {
        let summary = sample_summary();
        let state = AppState {
            equipped_title: Some("AI Lord".to_string()),
            ..AppState::default()
        };
        let mut canvas = Canvas::new(140, 42);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        assert!(
            plain.contains("COMPANION"),
            "missing mascot panel:\n{plain}"
        );
        assert!(plain.contains("[ AI Lord ]"), "missing badge:\n{plain}");
        assert!(plain.contains("TOTAL TOKENS"));
        assert!(plain.contains("USD BURNED"));
        assert!(plain.contains("CACHE SHARE"));
        assert!(plain.contains("ACTIVE STREAK"));
        assert!(plain.contains("TOOL CALLS"));
        assert!(plain.contains("CONTRIBUTIONS"), "missing heatmap:\n{plain}");
        assert!(plain.contains('▪'));
        assert!(plain.contains("Less"));
        assert!(plain.contains("More"));
        assert!(plain.contains('●'));
    }

    #[test]
    fn models_tab_shows_bars_percent_and_exact_tokens() {
        let summary = sample_summary();
        let state = AppState {
            tab: Tab::Models,
            ..AppState::default()
        };
        let mut canvas = Canvas::new(120, 32);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        assert!(plain.contains("sample-model"));
        assert!(
            plain.contains("4,530"),
            "exact token total missing:\n{plain}"
        );
        assert!(plain.contains("75.0%"), "cache hit missing:\n{plain}");
        assert!(plain.contains("USAGE"));
        assert!(plain.contains('█'));
        assert!(plain.contains('┼'));
    }

    #[test]
    fn daily_tab_renders_window_table_and_charts() {
        let summary = sample_summary();
        let state = AppState {
            tab: Tab::Daily,
            window: TimeWindow::Last7d,
            ..AppState::default()
        };
        let mut canvas = Canvas::new(120, 42);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        assert!(plain.contains("DAILY BURN"));
        assert!(plain.contains("Last 7 days"));
        assert!(plain.contains("PEAK 2026-12-10"));
        assert!(plain.contains("2026-12-10"));
        assert!(plain.contains("HOURLY"));
        assert!(plain.contains("TOTAL"));
    }

    #[test]
    fn projects_tab_shows_tools_and_exact_values() {
        let summary = sample_summary();
        let state = AppState {
            tab: Tab::Projects,
            ..AppState::default()
        };
        let mut canvas = Canvas::new(120, 28);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        assert!(plain.contains("PROJECTS"));
        assert!(plain.contains("NodeAI"));
        assert!(plain.contains("TOP TOOLS"));
        assert!(plain.contains("bash 2"));
        assert!(plain.contains("MESSAGES"));
        assert!(plain.contains("TOTAL"));
    }

    #[test]
    fn overlord_theme_renders_double_borders_and_badge() {
        let mut summary = sample_summary();
        summary.all_time_totals.tokens.input = crate::achievements::AI_OVERLORD_TARGET;
        let state = AppState {
            overlord_theme: true,
            equipped_title: Some("AI Overlord".to_string()),
            ..AppState::default()
        };
        let mut canvas = Canvas::new(160, 44);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        let rows: Vec<&str> = plain.lines().collect();
        assert!(rows[0].starts_with('╔'), "expected double frame:\n{plain}");
        assert!(rows[0].ends_with('╗'), "expected double frame:\n{plain}");
        assert!(rows[rows.len() - 1].starts_with('╚'));
        assert!(rows[rows.len() - 1].ends_with('╝'));
        assert!(plain.contains('║'));
        assert!(plain.contains('═'));
        assert!(
            plain.contains("[AI OVERLORD]"),
            "expected prestige badge:\n{plain}"
        );
        assert!(plain.contains("AI Overlord"));
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("{plain}");
        }
    }

    #[test]
    fn active_streak_counts_consecutive_days() {
        use chrono::NaiveDate;

        let mut summary = sample_summary();
        let base = summary.by_day[0].clone();
        summary.history_by_day = ["2026-12-10", "2026-12-11", "2026-12-12"]
            .iter()
            .map(|date| DayUsage {
                date: (*date).to_string(),
                ..base.clone()
            })
            .collect();
        let today = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        assert_eq!(summary.active_streak(today), 3);
        // A day that has not started yet still counts yesterday's streak.
        assert_eq!(
            summary.active_streak(NaiveDate::from_ymd_opt(2026, 12, 13).unwrap()),
            3
        );
        assert_eq!(
            summary.active_streak(NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()),
            0
        );
    }

    #[test]
    fn responsive_layout_dump() {
        if std::env::var_os("NODEAI_DUMP").is_none() {
            return;
        }
        let summary = sample_summary();
        for (tab, width, height) in [
            (Tab::Overview, 68u16, 16u16),
            (Tab::Overview, 100, 30),
            (Tab::Daily, 100, 30),
            (Tab::Projects, 68, 16),
            (Tab::Trends, 68, 16),
            (Tab::Trends, 100, 30),
            (Tab::ModelsHub, 68, 16),
            (Tab::ModelsHub, 100, 30),
            (Tab::ModelsHub, 140, 40),
            (Tab::SkillTree, 68, 16),
            (Tab::SkillTree, 100, 30),
            (Tab::SkillTree, 140, 40),
            (Tab::Settings, 68, 16),
            (Tab::Settings, 100, 30),
            (Tab::Settings, 140, 40),
        ] {
            let state = AppState {
                tab,
                ..AppState::default()
            };
            let mut canvas = Canvas::new(width, height);
            draw(&mut canvas, &view_for(&summary, &state));
            println!("=== {tab:?} {width}x{height} ===\n{}", canvas.to_plain());
        }
    }

    #[test]
    fn charts_tab_renders_panels_and_exact_inspection() {
        use crate::core::time_window::{ChartKind, ChartSelection};

        let summary = sample_summary();
        let cases = [
            ChartKind::Timeline,
            ChartKind::CostCache,
            ChartKind::Hourly,
            ChartKind::Harness,
        ];
        for kind in cases {
            let state = AppState {
                tab: Tab::Charts,
                chart_selection: Some(ChartSelection {
                    kind,
                    index: if kind == ChartKind::Hourly { 12 } else { 0 },
                }),
                ..AppState::default()
            };
            let mut canvas = Canvas::new(130, 40);
            draw(&mut canvas, &view_for(&summary, &state));
            let plain = canvas.to_plain();
            assert!(plain.contains("TOKEN BURN TIMELINE"), "{plain}");
            assert!(plain.contains("COST & CACHE EFFICIENCY"), "{plain}");
            assert!(plain.contains("HOURLY ACTIVITY DISTRIBUTION"), "{plain}");
            assert!(plain.contains("HARNESS SHARE COMPARISON"), "{plain}");
            assert!(plain.contains("INSPECT"), "missing inspection: {plain}");
            assert!(plain.contains("sample-model"), "{plain}");
        }
    }

    #[test]
    fn charts_hit_testing_maps_panels_to_buckets() {
        use crate::core::time_window::{ChartKind, ChartSelection};

        let summary = sample_summary();
        let width = 130;
        let bottom = 36;
        let layout = tabs::charts::layout(width, bottom);

        let timeline = tabs::charts::hit_test(
            width,
            bottom,
            layout.timeline.x1 + 6,
            layout.timeline.y1 + 7,
            &summary,
        );
        assert_eq!(
            timeline,
            Some(ChartSelection {
                kind: ChartKind::Timeline,
                index: 0,
            })
        );

        let cost = tabs::charts::hit_test(
            width,
            bottom,
            layout.cost.x1 + 6,
            layout.cost.y1 + 7,
            &summary,
        );
        assert_eq!(
            cost,
            Some(ChartSelection {
                kind: ChartKind::CostCache,
                index: 0,
            })
        );

        let hourly = tabs::charts::hit_test(
            width,
            bottom,
            layout.hourly.x1 + 10,
            layout.hourly.y1 + 7,
            &summary,
        );
        assert_eq!(
            hourly,
            Some(ChartSelection {
                kind: ChartKind::Hourly,
                index: 1,
            })
        );

        let harness = tabs::charts::hit_test(
            width,
            bottom,
            layout.harness.x1 + 6,
            layout.harness.y1 + 2,
            &summary,
        );
        assert_eq!(
            harness,
            Some(ChartSelection {
                kind: ChartKind::Harness,
                index: 0,
            })
        );
    }

    #[test]
    fn backup_banner_is_visible_in_the_top_status_bar() {
        let summary = sample_summary();
        let mut state = AppState::default();
        state.set_banner(
            "Imported 12 of 12 events from laptop.jsonl",
            1_797_000_000_000,
        );
        let mut canvas = Canvas::new(160, 20);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        assert!(
            plain.contains("Imported 12 of 12 events from laptop.jsonl"),
            "banner missing:\n{plain}"
        );
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("{plain}");
        }

        state.banner = None;
        let mut hidden = Canvas::new(160, 20);
        draw(&mut hidden, &view_for(&summary, &state));
        assert!(!hidden.to_plain().contains("Imported 12 of 12"));
    }

    #[test]
    fn compact_header_keeps_all_ten_tabs_visible_and_clickable() {
        let summary = sample_summary();
        let state = AppState {
            tab: Tab::Trends,
            ..AppState::default()
        };
        let mut canvas = Canvas::new(68, 16);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        let header = plain.lines().nth(1).expect("header row");
        assert!(
            header.contains("[7]"),
            "compact tab strip missing:\n{plain}"
        );
        assert!(header.contains("[10]"), "compact tab 10 missing:\n{plain}");
        assert!(header.contains("[11]"), "compact tab 11 missing:\n{plain}");
        assert!(
            header.contains("Trends"),
            "active tab name missing:\n{plain}"
        );
        let mut cursor = 2;
        for tab in Tab::ALL {
            let label = tab.compact_label();
            assert_eq!(
                header_hit(cursor, 1, 68),
                Some(HeaderHit::Tab(tab.index() as u8)),
                "compact tab {label} not hit-testable"
            );
            cursor += label.chars().count() as i32 + 1;
        }
    }

    #[test]
    fn skill_tree_tab_renders_branches_inspector_and_hitboxes() {
        let summary = sample_summary();
        let mut state = AppState {
            tab: Tab::SkillTree,
            ..AppState::default()
        };
        state.skill_collapsed.insert("d:Testing".to_string());
        let mut canvas = Canvas::new(180, 42);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        assert!(plain.contains("[10 Skill Tree]"), "{plain}");
        assert!(plain.contains("SKILL TREE · 10 skills"), "{plain}");
        assert!(plain.contains("Architecture"), "{plain}");
        assert!(plain.contains("├──") && plain.contains("└──"), "{plain}");
        assert!(plain.contains('▼') && plain.contains('▶'), "{plain}");
        assert!(plain.contains("Invocations"), "{plain}");
        assert!(plain.contains("Token cost"), "{plain}");
        assert!(plain.contains("Source"), "{plain}");
        assert!(plain.contains("CAPABILITIES"), "{plain}");
        assert!(!plain.contains('?'), "unsafe glyph:\n{plain}");

        // The tenth tab is reachable from the full header strip.
        let mut cursor = 2;
        let mut hit = None;
        let mut settings_hit = None;
        for tab in Tab::ALL {
            let label = tab.numbered_label();
            if tab == Tab::SkillTree {
                hit = header_hit(cursor, 1, 180);
            }
            if tab == Tab::Settings {
                settings_hit = header_hit(cursor, 1, 180);
            }
            cursor += label.chars().count() as i32 + 1;
        }
        assert_eq!(hit, Some(HeaderHit::Tab(10)));
        assert_eq!(settings_hit, Some(HeaderHit::Tab(11)));
    }

    #[test]
    fn header_mouse_hit_testing_selects_tabs_and_windows() {
        assert_eq!(header_hit(3, 1, 140), Some(HeaderHit::Tab(1)));
        // Every compact tab label is reachable by its rendered prefix.
        let mut cursor = 2;
        for tab in Tab::ALL {
            let label = tab.compact_label();
            assert_eq!(
                header_hit(cursor, 1, 140),
                Some(HeaderHit::Tab(tab.index() as u8)),
                "tab {label} not hit-testable"
            );
            cursor += label.chars().count() as i32 + 1;
        }
        // Full labels fit from 150 columns onward.
        let mut cursor = 2;
        for tab in Tab::ALL {
            let label = tab.numbered_label();
            assert_eq!(
                header_hit(cursor, 1, 180),
                Some(HeaderHit::Tab(tab.index() as u8)),
                "full tab {label} not hit-testable"
            );
            cursor += label.chars().count() as i32 + 1;
        }
        assert_eq!(header_hit(3, 0, 140), None);

        // Window pills sit to the right of the full tab strip. With eleven
        // tabs they need a wide terminal; 190 columns leaves room for both.
        let width = 190;
        let labels: Vec<&str> = TimeWindow::ALL
            .iter()
            .map(|window| window.label())
            .collect();
        let total: i32 = labels
            .iter()
            .map(|label| label.chars().count() as i32)
            .sum::<i32>()
            + (labels.len() as i32 - 1) * 3;
        let mut start = width - 3 - total;
        for window in TimeWindow::ALL {
            assert_eq!(
                header_hit(start, 1, width),
                Some(HeaderHit::Window(window)),
                "window pill {window:?} not hit-testable"
            );
            start += window.label().chars().count() as i32 + 3;
        }
    }

    #[test]
    fn overview_fills_the_gap_with_tools_and_milestone_panels() {
        let summary = sample_summary();
        let state = AppState::default();
        let mut canvas = Canvas::new(140, 42);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        assert!(plain.contains("TOP TOOLS & HARNESSES"), "{plain}");
        assert!(plain.contains("ACTIVE TITLE MILESTONE"), "{plain}");
        assert!(plain.contains("HARNESS SHARE"), "{plain}");
        assert!(plain.contains("Remaining:"), "{plain}");
        assert!(plain.contains("SOURCES / HARNESSES"), "{plain}");
    }

    #[test]
    fn small_terminal_is_reported_without_broken_frame() {
        let summary = sample_summary();
        let state = AppState::default();
        let mut canvas = Canvas::new(60, 12);
        draw(&mut canvas, &view_for(&summary, &state));
        let plain = canvas.to_plain();
        assert!(plain.contains("Terminal too small"));
    }

    #[test]
    fn overview_reports_active_idle_and_missing_harnesses() {
        use crate::sources::SourceState;

        let mut summary = sample_summary();
        summary.all_time_harness_tokens = vec![
            ("OpenCode".to_string(), 1_234_567),
            ("Hermes".to_string(), 0),
        ];
        let health = vec![
            SourceHealth::new(
                "agent-store",
                "OpenCode",
                SourceState::Live,
                String::new(),
                0,
            )
            .with_paths(
                1,
                vec!["/home/user/.local/share/opencode/opencode.db".to_string()],
            ),
            SourceHealth::new("agent-logs", "Hermes", SourceState::Live, String::new(), 0)
                .with_paths(2, vec!["/home/user/.hermes/hermes.jsonl".to_string()]),
            SourceHealth::new(
                "agent-sessions",
                "OpenClaw",
                SourceState::Missing,
                String::new(),
                0,
            ),
        ];
        let state = AppState::default();
        let view = View {
            summary: &summary,
            state: &state,
            health: &health,
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(140, 42);
        draw(&mut canvas, &view);
        let plain = canvas.to_plain();
        assert!(plain.contains("ACTIVE 1,234,567"), "{plain}");
        assert!(plain.contains("IDLE"), "{plain}");
        assert!(plain.contains("MISSING"), "{plain}");
        assert!(
            plain.contains("1f ACTIVE 1,234,567"),
            "missing discovered file count:\n{plain}"
        );
        assert!(plain.contains("DISCOVERED FILES"), "{plain}");
        assert!(
            plain.contains("/home/user/.local/share/opencode/opencode.db"),
            "missing discovered path:\n{plain}"
        );
    }
}
