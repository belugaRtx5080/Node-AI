//! `[8 Growth]`: cumulative running totals as smooth emerald curves.
//!
//! Two stacked joined-border panels plot the all-time (or windowed) cumulative
//! token count and API spend. Both use continuous Braille lines with a subtle
//! shaded area beneath them — never vertical bars — and every point can be
//! inspected with the mouse for its exact running total.

use chrono::{Local, TimeZone};

use crate::core::metrics::{format_int, format_usd_micros};
use crate::core::time_window::TimeWindow;
use crate::dataset::store::Summary;
use crate::ui::canvas::Canvas;
use crate::ui::charts;
use crate::ui::render::View;
use crate::ui::theme;

/// One cumulative sample. The first point is always the zero origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrowthPoint {
    pub label: String,
    pub tokens: u64,
    pub usd_micros: u64,
}

/// Build the running-total series from the complete daily history. `window`
/// acts as the cumulative mode: `AllTime` starts at zero and spans every day,
/// while a bounded window keeps only days inside its lower bound.
pub fn points(summary: &Summary, window: TimeWindow, now_ms: i64) -> Vec<GrowthPoint> {
    let start_date = window.start_ms(now_ms).map(|start| {
        Local
            .timestamp_millis_opt(start)
            .single()
            .map(|value| value.format("%Y-%m-%d").to_string())
            .unwrap_or_default()
    });

    let mut running_tokens = 0u64;
    let mut running_usd = 0u64;
    let mut out = vec![GrowthPoint {
        label: "start".to_string(),
        tokens: 0,
        usd_micros: 0,
    }];

    for day in &summary.history_by_day {
        if let Some(start) = start_date.as_deref() {
            if !start.is_empty() && day.date.as_str() < start {
                continue;
            }
        }
        running_tokens = running_tokens.saturating_add(day.totals.tokens.total());
        running_usd = running_usd.saturating_add(day.cost.value_micros());
        out.push(GrowthPoint {
            label: day.date.clone(),
            tokens: running_tokens,
            usd_micros: running_usd,
        });
    }
    out
}

/// Interactive pills on the growth tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrowthPill {
    AllTime,
    Window,
    Last24h,
    Last7d,
    Last30d,
}

impl GrowthPill {
    fn label(self, compact: bool) -> &'static str {
        match (self, compact) {
            (GrowthPill::AllTime, false) => "[ All Time Cumulative ]",
            (GrowthPill::AllTime, true) => "[ All ]",
            (GrowthPill::Window, false) => "[ Window Cumulative ]",
            (GrowthPill::Window, true) => "[ Win ]",
            (GrowthPill::Last24h, _) => "[ 24h ]",
            (GrowthPill::Last7d, _) => "[ 7d ]",
            (GrowthPill::Last30d, _) => "[ 30d ]",
        }
    }

    /// Resolve a click on this pill to a cumulative window.
    fn target(self, current: TimeWindow) -> TimeWindow {
        match self {
            GrowthPill::AllTime => TimeWindow::AllTime,
            GrowthPill::Window => {
                if current == TimeWindow::AllTime {
                    TimeWindow::Last7d
                } else {
                    current
                }
            }
            GrowthPill::Last24h => TimeWindow::Last24h,
            GrowthPill::Last7d => TimeWindow::Last7d,
            GrowthPill::Last30d => TimeWindow::Last30d,
        }
    }
}

/// Clickable pill rectangles that fit inside `[left, right]`.
pub fn pill_rects(left: i32, right: i32, compact: bool) -> Vec<(GrowthPill, i32, i32)> {
    let mut out = Vec::new();
    let mut x = left;
    for pill in [
        GrowthPill::AllTime,
        GrowthPill::Window,
        GrowthPill::Last24h,
        GrowthPill::Last7d,
        GrowthPill::Last30d,
    ] {
        let width = i32::try_from(pill.label(compact).chars().count()).unwrap_or(1);
        if x + width - 1 > right {
            break;
        }
        out.push((pill, x, x + width - 1));
        x += width + 1;
    }
    out
}

#[derive(Debug, Clone, Copy)]
pub struct GrowthLayout {
    pub left: i32,
    pub right: i32,
    pub pills_y: i32,
    pub head_sep: i32,
    pub top_title_y: i32,
    pub top_chart_top: i32,
    pub top_chart_bottom: i32,
    pub mid_sep: i32,
    pub sub_title_y: i32,
    pub sub_chart_top: i32,
    pub sub_chart_bottom: i32,
    pub detail_sep: i32,
    pub detail_y: i32,
}

/// Shared geometry for rendering and mouse hit-testing.
pub fn layout(width: i32, bottom: i32) -> GrowthLayout {
    let left = 3;
    let right = (width - 3).max(left + 2);
    let pills_y = 4;
    let head_sep = 5;
    let detail_y = bottom.max(head_sep + 5);
    let detail_sep = detail_y - 1;
    let span = (detail_sep - head_sep).max(4);
    let mid_sep = (head_sep + span / 2).clamp(head_sep + 2, (detail_sep - 2).max(head_sep + 3));
    let top_title_y = head_sep + 1;
    let top_chart_top = head_sep + 2;
    let top_chart_bottom = (mid_sep - 1).max(top_chart_top);
    let sub_title_y = mid_sep + 1;
    let sub_chart_top = mid_sep + 2;
    let sub_chart_bottom = (detail_sep - 1).max(sub_chart_top);
    GrowthLayout {
        left,
        right,
        pills_y,
        head_sep,
        top_title_y,
        top_chart_top,
        top_chart_bottom,
        mid_sep,
        sub_title_y,
        sub_chart_top,
        sub_chart_bottom,
        detail_sep,
        detail_y,
    }
}

/// Result of clicking or hovering the growth tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrowthHit {
    Pill(GrowthPill),
    Point(usize),
}

pub fn draw(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32) {
    if width < 68 || bottom < 12 {
        canvas.text(
            3,
            4,
            "Not enough space for the growth tab.",
            theme::MUTED,
            false,
        );
        return;
    }

    let l = layout(width, bottom);
    let series = points(view.summary, view.state.growth_window, view.now_ms);
    let compact = width < 92;

    canvas.separator(l.head_sep);
    canvas.separator(l.mid_sep);
    canvas.separator(l.detail_sep);

    let window = view.state.growth_window;
    let mode = if window == TimeWindow::AllTime {
        "All Time Cumulative".to_string()
    } else {
        format!("Window Cumulative · {}", window.label())
    };
    let title = format!("GROWTH · cumulative running totals · {mode}");
    canvas.text_limit(
        l.left,
        3,
        (l.right - l.left + 1).max(1),
        &title,
        theme::GROWTH_2,
        true,
    );

    for (pill, x1, x2) in pill_rects(l.left, l.right, compact) {
        let active = match pill {
            GrowthPill::AllTime => window == TimeWindow::AllTime,
            GrowthPill::Window => window != TimeWindow::AllTime,
            GrowthPill::Last24h => window == TimeWindow::Last24h,
            GrowthPill::Last7d => window == TimeWindow::Last7d,
            GrowthPill::Last30d => window == TimeWindow::Last30d,
        };
        let label = pill.label(compact);
        let color = if active {
            theme::GROWTH_3
        } else {
            theme::MUTED
        };
        canvas.text(x1, l.pills_y, label, color, active);
        // Keep the rectangle metadata visible to the compiler while preserving
        // the exact rendered width used by `pill_rects`.
        let _ = x2;
    }
    if l.right - l.left > 60 {
        canvas.right_text(l.right, l.pills_y, "m switch", theme::MUTED, false);
    }

    let token_values: Vec<u64> = series.iter().map(|point| point.tokens).collect();
    let usd_values: Vec<u64> = series.iter().map(|point| point.usd_micros).collect();
    let final_tokens = token_values.last().copied().unwrap_or(0);
    let final_usd = usd_values.last().copied().unwrap_or(0);
    let content_width = (l.right - l.left + 1).max(1);

    canvas.text_limit(
        l.left,
        l.top_title_y,
        content_width,
        "CUMULATIVE TOKENS GROWTH CURVE",
        theme::GROWTH_2,
        true,
    );
    if content_width >= 48 {
        let total = format!("0 → {} TOKENS", format_int(final_tokens));
        canvas.right_text(l.right, l.top_title_y, &total, theme::GROWTH_3, true);
    }
    draw_curve(
        canvas,
        l.left,
        l.top_chart_top,
        content_width,
        l.top_chart_bottom - l.top_chart_top + 1,
        &token_values,
    );

    canvas.text_limit(
        l.left,
        l.sub_title_y,
        content_width,
        "CUMULATIVE API SPEND ($) GROWTH CURVE",
        theme::GROWTH_2,
        true,
    );
    if content_width >= 48 {
        let total = format!("0 → {} USD", format_usd_micros(final_usd));
        canvas.right_text(l.right, l.sub_title_y, &total, theme::GROWTH_3, true);
    }
    draw_curve(
        canvas,
        l.left,
        l.sub_chart_top,
        content_width,
        l.sub_chart_bottom - l.sub_chart_top + 1,
        &usd_values,
    );

    let line = match view
        .state
        .growth_selection
        .and_then(|index| series.get(index))
    {
        Some(point) => format!(
            "INSPECT · {} · {} tokens · {} cumulative",
            point.label,
            format_int(point.tokens),
            format_usd_micros(point.usd_micros)
        ),
        None if content_width >= 80 => {
            "Hover or click any point to inspect exact running totals · m switches cumulative mode."
                .to_string()
        }
        None => "Hover or click a point to inspect exact running totals.".to_string(),
    };
    let color = if view.state.growth_selection.is_some() {
        theme::GROWTH_3
    } else {
        theme::MUTED
    };
    canvas.text_limit(
        l.left,
        l.detail_y,
        content_width,
        &line,
        color,
        view.state.growth_selection.is_some(),
    );
}

fn draw_curve(canvas: &mut Canvas, x: i32, y: i32, width: i32, height: i32, values: &[u64]) {
    if height <= 0 || width <= 0 {
        return;
    }
    charts::braille_area_curve(
        canvas,
        x,
        y,
        width,
        height,
        values,
        [theme::GROWTH_1, theme::GROWTH_2, theme::GROWTH_3],
        theme::GROWTH_FILL,
    );
}

/// Map a mouse cell on the growth tab to a pill or cumulative point.
pub fn hit_test(
    width: i32,
    bottom: i32,
    x: i32,
    y: i32,
    summary: &Summary,
    window: TimeWindow,
    now_ms: i64,
) -> Option<GrowthHit> {
    if width < 68 || bottom < 12 {
        return None;
    }
    let l = layout(width, bottom);
    let compact = width < 92;
    if y == l.pills_y {
        for (pill, x1, x2) in pill_rects(l.left, l.right, compact) {
            if x >= x1 && x <= x2 {
                return Some(GrowthHit::Pill(pill));
            }
        }
    }
    let in_top = y >= l.top_chart_top && y <= l.top_chart_bottom;
    let in_sub = y >= l.sub_chart_top && y <= l.sub_chart_bottom;
    if in_top || in_sub {
        let series = points(summary, window, now_ms);
        let content_width = (l.right - l.left + 1).max(1);
        let index = charts::curve_index_at(content_width, series.len(), x - l.left)?;
        return Some(GrowthHit::Point(index));
    }
    None
}

/// Apply a pill click to the shared state.
pub fn apply_pill(state: &mut crate::core::time_window::AppState, pill: GrowthPill) {
    let target = pill.target(state.growth_window);
    state.set_growth_window(target);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::{CostTotals, TokenCounts, UsageTotals};
    use crate::core::time_window::AppState;
    use crate::dataset::store::DayUsage;

    fn day(date: &str, input: u64, api_micros: u64) -> DayUsage {
        DayUsage {
            date: date.to_string(),
            totals: UsageTotals {
                tokens: TokenCounts {
                    input,
                    ..TokenCounts::default()
                },
                messages: 1,
                tool_calls: 0,
                sessions: 1,
            },
            cost: CostTotals {
                api_micros,
                local_micros: 0,
                cache_saved_micros: 0,
            },
            top_model: "sample-model".to_string(),
        }
    }

    fn sample_summary() -> Summary {
        let history = vec![
            day("2026-12-10", 1_000, 1_000_000),
            day("2026-12-11", 2_000, 2_000_000),
            day("2026-12-12", 3_000, 3_000_000),
        ];
        Summary {
            window: TimeWindow::AllTime,
            start_ms: None,
            generated_ms: 0,
            totals: UsageTotals::default(),
            cost: CostTotals::default(),
            by_model: Vec::new(),
            model_profiles: Vec::new(),
            by_day: history.clone(),
            by_project: Vec::new(),
            by_source: Vec::new(),
            by_harness: Vec::new(),
            by_tool: Vec::new(),
            by_hour: Vec::new(),
            history_by_day: history,
            all_time_harness_tokens: Vec::new(),
            all_time_totals: UsageTotals::default(),
            all_time_cost: CostTotals::default(),
            all_time_models: 1,
            all_time_code_edits: 0,
            all_time_max_cache_read: 0,
            all_time_prompts: 0,
            all_time_night_messages: 0,
        }
    }

    #[test]
    fn cumulative_points_start_at_zero_and_never_decrease() {
        let series = points(&sample_summary(), TimeWindow::AllTime, 0);
        assert_eq!(series.len(), 4);
        assert_eq!(series[0].tokens, 0);
        assert_eq!(series[0].usd_micros, 0);
        assert_eq!(series[3].tokens, 6_000);
        assert_eq!(series[3].usd_micros, 6_000_000);
        for pair in series.windows(2) {
            assert!(pair[1].tokens >= pair[0].tokens);
            assert!(pair[1].usd_micros >= pair[0].usd_micros);
        }
    }

    #[test]
    fn window_cumulative_filters_the_history() {
        let now = 1_797_000_000_000i64;
        let series = points(&sample_summary(), TimeWindow::Last24h, now);
        assert!(series.len() >= 1);
        assert_eq!(series[0].tokens, 0);
        let all = points(&sample_summary(), TimeWindow::AllTime, now);
        assert!(series.last().unwrap().tokens <= all.last().unwrap().tokens);
    }

    #[test]
    fn pills_fit_and_resolve_to_windows() {
        let rects = pill_rects(3, 130, false);
        assert_eq!(rects.len(), 5);
        assert_eq!(rects[0].0, GrowthPill::AllTime);
        let mut state = AppState::default();
        apply_pill(&mut state, GrowthPill::AllTime);
        assert_eq!(state.growth_window, TimeWindow::AllTime);
        apply_pill(&mut state, GrowthPill::Window);
        assert_eq!(state.growth_window, TimeWindow::Last7d);
        apply_pill(&mut state, GrowthPill::Last30d);
        assert_eq!(state.growth_window, TimeWindow::Last30d);
    }

    #[test]
    fn hit_testing_finds_chart_points() {
        let summary = sample_summary();
        let width = 120;
        let bottom = 36;
        let l = layout(width, bottom);
        let hit = hit_test(
            width,
            bottom,
            l.left + 2,
            l.top_chart_top,
            &summary,
            TimeWindow::AllTime,
            0,
        );
        assert!(matches!(hit, Some(GrowthHit::Point(_))));
    }

    #[test]
    fn growth_renders_green_braille_curves_and_exact_totals() {
        let summary = sample_summary();
        let state = AppState {
            tab: crate::core::time_window::Tab::Growth,
            ..AppState::default()
        };
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(120, 36);
        crate::ui::render::draw(&mut canvas, &view);
        let plain = canvas.to_plain();
        assert!(plain.contains("[8]"), "{plain}");
        assert!(plain.contains("CUMULATIVE TOKENS GROWTH CURVE"), "{plain}");
        assert!(
            plain.contains("CUMULATIVE API SPEND ($) GROWTH CURVE"),
            "{plain}"
        );
        assert!(plain.contains("0 → 6,000 TOKENS"), "{plain}");
        assert!(plain.contains("0 → $6.00 USD"), "{plain}");
        assert!(
            plain
                .chars()
                .any(|ch| ('\u{2800}'..='\u{28FF}').contains(&ch)),
            "expected braille growth curve:\n{plain}"
        );
        assert!(plain.contains('░'), "expected shaded area fill:\n{plain}");
        assert!(!plain.contains('█'), "growth must not use bars:\n{plain}");

        let ansi = canvas.to_ansi();
        for escape in [
            "\x1b[38;2;16;185;129m",
            "\x1b[38;2;52;211;153m",
            "\x1b[38;2;110;231;183m",
            "\x1b[48;2;5;5;8m",
        ] {
            assert!(ansi.contains(escape), "missing color {escape:?}");
        }
    }

    #[test]
    fn inspection_shows_exact_running_totals() {
        let summary = sample_summary();
        let state = AppState {
            tab: crate::core::time_window::Tab::Growth,
            growth_selection: Some(3),
            ..AppState::default()
        };
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(120, 36);
        crate::ui::render::draw(&mut canvas, &view);
        let plain = canvas.to_plain();
        assert!(
            plain.contains("INSPECT · 2026-12-12 · 6,000 tokens · $6.00 cumulative"),
            "{plain}"
        );
    }

    #[test]
    fn window_mode_renders_the_window_cumulative_label() {
        let summary = sample_summary();
        let state = AppState {
            tab: crate::core::time_window::Tab::Growth,
            growth_window: TimeWindow::Last7d,
            ..AppState::default()
        };
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(120, 36);
        crate::ui::render::draw(&mut canvas, &view);
        let plain = canvas.to_plain();
        assert!(
            plain.contains("[ Window Cumulative ]"),
            "active window pill missing:\n{plain}"
        );
        assert!(
            plain.contains("Window Cumulative · 7d"),
            "window mode title missing:\n{plain}"
        );
    }
}
