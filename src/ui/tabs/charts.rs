//! `[5 Charts]`: interactive, joined-border analytics panels.
//!
//! Four panels share one 2x2 joined grid. Clicking a bar stores an absolute
//! bucket index in [`AppState::chart_selection`]; the footer then shows the
//! exact token count, USD value, and top model for that bucket.

use crate::core::metrics::{format_int, format_percent, format_usd_micros};
use crate::core::time_window::{ChartKind, ChartSelection};
use crate::dataset::store::{DayUsage, Summary};
use crate::ui::canvas::Canvas;
use crate::ui::charts::{self, short_date};
use crate::ui::render::View;
use crate::ui::theme;

/// Inclusive cell rectangle for one panel.
#[derive(Debug, Clone, Copy)]
pub struct PanelRect {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

impl PanelRect {
    fn inner_x1(&self) -> i32 {
        self.x1 + 1
    }

    fn inner_y1(&self) -> i32 {
        self.y1 + 1
    }

    fn inner_x2(&self) -> i32 {
        self.x2 - 1
    }

    fn inner_y2(&self) -> i32 {
        self.y2 - 1
    }

    fn inner_width(&self) -> i32 {
        (self.inner_x2() - self.inner_x1() + 1).max(1)
    }

    fn contains(&self, x: i32, y: i32) -> bool {
        x > self.x1 && x < self.x2 && y > self.y1 && y < self.y2
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ChartsLayout {
    pub timeline: PanelRect,
    pub cost: PanelRect,
    pub hourly: PanelRect,
    pub harness: PanelRect,
    pub footer_sep: i32,
    pub footer_y: i32,
}

/// Shared layout used by both rendering and mouse hit-testing.
pub fn layout(width: i32, bottom: i32) -> ChartsLayout {
    let left = 3;
    let right = (width - 3).max(left + 2);
    let top = 3;
    let footer_y = bottom.max(top + 4);
    let footer_sep = (footer_y - 1).max(top + 3);
    let grid_bottom = (footer_sep - 1).max(top + 1);
    let mid_x = left + (right - left) / 2;
    let mid_y = top + (grid_bottom - top) / 2;
    ChartsLayout {
        timeline: PanelRect {
            x1: left,
            y1: top,
            x2: mid_x,
            y2: mid_y,
        },
        cost: PanelRect {
            x1: mid_x,
            y1: top,
            x2: right,
            y2: mid_y,
        },
        hourly: PanelRect {
            x1: left,
            y1: mid_y,
            x2: mid_x,
            y2: grid_bottom,
        },
        harness: PanelRect {
            x1: mid_x,
            y1: mid_y,
            x2: right,
            y2: grid_bottom,
        },
        footer_sep,
        footer_y,
    }
}

pub fn draw(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32) {
    let summary = view.summary;
    if width < 68 || bottom < 14 {
        canvas.text(
            3,
            4,
            "Not enough space for the charts tab.",
            theme::MUTED,
            false,
        );
        return;
    }

    let layout = layout(width, bottom);
    draw_grid(canvas, &layout);
    draw_timeline(canvas, view, layout.timeline);
    draw_cost_cache(canvas, view, layout.cost);
    draw_hourly(canvas, view, layout.hourly);
    draw_harness(canvas, view, layout.harness);

    canvas.separator(layout.footer_sep);
    let line = match view.state.chart_selection {
        Some(selection) => inspection_line(summary, selection),
        None => "Click any bar or data point to inspect exact tokens, USD, and the top model."
            .to_string(),
    };
    let color = if view.state.chart_selection.is_some() {
        theme::ICE
    } else {
        theme::MUTED
    };
    canvas.text_limit(
        3,
        layout.footer_y,
        (width - 6).max(1),
        &line,
        color,
        view.state.chart_selection.is_some(),
    );
}

fn draw_grid(canvas: &mut Canvas, layout: &ChartsLayout) {
    let left = layout.timeline.x1;
    let right = layout.cost.x2;
    let top = layout.timeline.y1;
    let grid_bottom = layout.hourly.y2;
    let mid_x = layout.timeline.x2;
    let mid_y = layout.timeline.y2;

    canvas.hline(left + 1, right - 1, top);
    canvas.hline(left + 1, right - 1, grid_bottom);
    canvas.hline(left + 1, right - 1, mid_y);
    canvas.vline(left, top + 1, grid_bottom - 1);
    canvas.vline(right, top + 1, grid_bottom - 1);
    canvas.vline(mid_x, top + 1, grid_bottom - 1);

    canvas.add_dirs(
        left,
        top,
        crate::ui::canvas::RIGHT | crate::ui::canvas::DOWN,
    );
    canvas.add_dirs(
        right,
        top,
        crate::ui::canvas::LEFT | crate::ui::canvas::DOWN,
    );
    canvas.add_dirs(
        left,
        grid_bottom,
        crate::ui::canvas::RIGHT | crate::ui::canvas::UP,
    );
    canvas.add_dirs(
        right,
        grid_bottom,
        crate::ui::canvas::LEFT | crate::ui::canvas::UP,
    );
    canvas.add_dirs(mid_x, top, crate::ui::canvas::DOWN);
    canvas.add_dirs(mid_x, grid_bottom, crate::ui::canvas::UP);
    canvas.add_dirs(left, mid_y, crate::ui::canvas::RIGHT);
    canvas.add_dirs(right, mid_y, crate::ui::canvas::LEFT);
}

fn draw_title(canvas: &mut Canvas, rect: &PanelRect, title: &str) {
    let width = usize::try_from(rect.inner_width().saturating_sub(1)).unwrap_or(0);
    let text: String = title.chars().take(width).collect();
    canvas.text(
        rect.inner_x1(),
        rect.inner_y1(),
        &format!(" {text}"),
        theme::ACCENT,
        true,
    );
}

/// Day buckets that fit the panel, oldest first, with their absolute index.
pub fn day_window(summary: &Summary, inner_width: i32) -> Vec<(usize, &DayUsage)> {
    if summary.by_day.is_empty() {
        return Vec::new();
    }
    let max_bars = usize::try_from((inner_width / 3).max(4)).unwrap_or(4);
    let start = summary.by_day.len().saturating_sub(max_bars);
    summary.by_day.iter().enumerate().skip(start).collect()
}

fn highlight(selection: Option<ChartSelection>, kind: ChartKind, index: usize) -> Option<usize> {
    selection
        .filter(|selection| selection.kind == kind && selection.index == index)
        .map(|_| index)
}

fn draw_timeline(canvas: &mut Canvas, view: &View<'_>, rect: PanelRect) {
    let summary = view.summary;
    let buckets = day_window(summary, rect.inner_width());
    let title = format!("TOKEN BURN TIMELINE · {}", view.state.window.description());
    draw_title(canvas, &rect, &title);
    if buckets.is_empty() {
        canvas.text(
            rect.inner_x1(),
            rect.inner_y1() + 1,
            "No daily activity in this window.",
            theme::MUTED,
            false,
        );
        return;
    }

    let chart_top = rect.inner_y1() + 2;
    let label_y = rect.inner_y2();
    let height = label_y - chart_top;
    if height <= 0 {
        return;
    }
    let values: Vec<u64> = buckets
        .iter()
        .map(|(_, day)| day.totals.tokens.total())
        .collect();
    let selected = view
        .state
        .chart_selection
        .filter(|selection| selection.kind == ChartKind::Timeline)
        .and_then(|selection| {
            buckets
                .iter()
                .position(|(index, _)| *index == selection.index)
        });
    charts::vertical_bars_highlight(
        canvas,
        rect.inner_x1(),
        chart_top,
        rect.inner_width(),
        height,
        &values,
        theme::HEAT_3,
        selected,
    );
    let labels: Vec<String> = buckets
        .iter()
        .map(|(_, day)| short_date(&day.date))
        .collect();
    charts::bar_labels(
        canvas,
        rect.inner_x1(),
        label_y,
        rect.inner_width(),
        &labels,
        theme::FAINT,
    );
}

fn draw_cost_cache(canvas: &mut Canvas, view: &View<'_>, rect: PanelRect) {
    let summary = view.summary;
    let buckets = day_window(summary, rect.inner_width());
    let title = "COST & CACHE EFFICIENCY CURVE";
    draw_title(canvas, &rect, title);
    if buckets.is_empty() {
        canvas.text(
            rect.inner_x1(),
            rect.inner_y1() + 1,
            "No daily activity in this window.",
            theme::MUTED,
            false,
        );
        return;
    }

    let chart_top = rect.inner_y1() + 3;
    let label_y = rect.inner_y2() - 1;
    let height = label_y - chart_top;
    if height <= 0 {
        return;
    }
    let values: Vec<u64> = buckets.iter().map(|(_, day)| cache_tenths(day)).collect();
    let selected = view
        .state
        .chart_selection
        .filter(|selection| selection.kind == ChartKind::CostCache)
        .and_then(|selection| {
            buckets
                .iter()
                .position(|(index, _)| *index == selection.index)
        });
    canvas.text(
        rect.inner_x1(),
        rect.inner_y1() + 1,
        " CACHE HIT · block bars",
        theme::MUTED,
        false,
    );
    charts::vertical_bars_highlight(
        canvas,
        rect.inner_x1(),
        chart_top,
        rect.inner_width(),
        height,
        &values,
        theme::HEAT_4,
        selected,
    );
    charts::bar_labels(
        canvas,
        rect.inner_x1(),
        label_y,
        rect.inner_width(),
        &buckets
            .iter()
            .map(|(_, day)| short_date(&day.date))
            .collect::<Vec<_>>(),
        theme::FAINT,
    );

    let usd_values: Vec<u64> = buckets
        .iter()
        .map(|(_, day)| day.cost.value_micros())
        .collect();
    let usd_label = format!("USD {} ", format_usd_micros(summary.cost.value_micros()));
    let spark_x = rect.inner_x1() + usd_label.chars().count() as i32;
    canvas.text(
        rect.inner_x1(),
        rect.inner_y2(),
        &usd_label,
        theme::MUTED,
        false,
    );
    charts::sparkline(
        canvas,
        spark_x,
        rect.inner_y2(),
        (rect.inner_x2() - spark_x + 1).max(1),
        &usd_values,
        theme::HEAT_3,
    );
}

fn draw_hourly(canvas: &mut Canvas, view: &View<'_>, rect: PanelRect) {
    let summary = view.summary;
    let title = "HOURLY ACTIVITY DISTRIBUTION · 00:00-23:00";
    draw_title(canvas, &rect, title);

    let chart_top = rect.inner_y1() + 2;
    let label_y = rect.inner_y2() - 1;
    let height = label_y - chart_top;
    if height <= 0 {
        return;
    }
    let values: Vec<u64> = summary
        .by_hour
        .iter()
        .map(|hour| hour.totals.tokens.total())
        .collect();
    let selected = view
        .state
        .chart_selection
        .filter(|selection| selection.kind == ChartKind::Hourly)
        .map(|selection| selection.index)
        .filter(|index| *index < 24);
    canvas.text(
        rect.inner_x1(),
        rect.inner_y1() + 1,
        " LOCAL HOUR · token burn",
        theme::MUTED,
        false,
    );
    charts::vertical_bars_highlight(
        canvas,
        rect.inner_x1(),
        chart_top,
        rect.inner_width(),
        height,
        &values,
        theme::HEAT_4,
        selected,
    );
    let labels: Vec<String> = (0..24).map(|hour| format!("{hour:02}")).collect();
    charts::bar_labels(
        canvas,
        rect.inner_x1(),
        label_y,
        rect.inner_width(),
        &labels,
        theme::FAINT,
    );
    let axis_y = rect.inner_y2();
    canvas.text(rect.inner_x1(), axis_y, "00:00", theme::FAINT, false);
    let inner_width = rect.inner_width();
    for (hour, label) in [(6, "06:00"), (12, "12:00"), (18, "18:00")] {
        let tick_x = rect.inner_x1() + inner_width * hour / 24 - 2;
        if tick_x > rect.inner_x1() + 6 && tick_x + 5 < rect.inner_x2() {
            canvas.text(tick_x, axis_y, label, theme::FAINT, false);
        }
    }
    canvas.right_text(rect.inner_x2(), axis_y, "23:00", theme::FAINT, false);
}

fn draw_harness(canvas: &mut Canvas, view: &View<'_>, rect: PanelRect) {
    let summary = view.summary;
    let title = "HARNESS SHARE COMPARISON · ranked";
    draw_title(canvas, &rect, title);
    let groups = harness_groups(summary);
    if groups.is_empty() {
        canvas.text(
            rect.inner_x1(),
            rect.inner_y1() + 1,
            "No harness activity in this window.",
            theme::MUTED,
            false,
        );
        return;
    }

    let rows_top = rect.inner_y1() + 1;
    let rows_bottom = rect.inner_y2();
    let capacity = usize::try_from((rows_bottom - rows_top + 1).max(0)).unwrap_or(0);
    let max = groups
        .iter()
        .map(|group| group.totals.tokens.total())
        .max()
        .unwrap_or(0);
    let total = summary.totals.tokens.total().max(1);
    let inner_width = rect.inner_width();

    for (index, group) in groups.iter().take(capacity).enumerate() {
        let y = rows_top + i32::try_from(index).unwrap_or(0);
        let selected = view.state.chart_selection
            == Some(ChartSelection {
                kind: ChartKind::Harness,
                index,
            });
        let color = if selected { theme::ICE } else { theme::TEXT };
        let tokens = group.totals.tokens.total();
        let tokens_text = format_int(tokens);
        let percent = format_percent(tokens, total);
        let name_width = (inner_width / 4).clamp(8, 18);
        let tokens_width = 13;
        let percent_width = 6;
        let bar_width = (inner_width - name_width - tokens_width - percent_width - 3).clamp(0, 30);

        canvas.text(
            rect.inner_x1(),
            y,
            &super::ellipsize(&group.key, usize::try_from(name_width).unwrap_or(8)),
            color,
            selected,
        );
        let bar_x = rect.inner_x1() + name_width + 1;
        if bar_width > 0 {
            charts::horizontal_bar(
                canvas,
                bar_x,
                y,
                bar_width,
                tokens,
                max,
                if selected { theme::ICE } else { theme::HEAT_3 },
            );
        }
        let percent_x = bar_x + bar_width + 1;
        canvas.text(
            percent_x,
            y,
            &percent,
            if selected { theme::ICE } else { theme::MUTED },
            selected,
        );
        canvas.right_text(
            rect.inner_x2(),
            y,
            &tokens_text,
            if selected { theme::ICE } else { theme::TEXT },
            selected,
        );
    }
}

/// Non-empty harness groups in ranked order. Zero-token legacy groups are
/// filtered so share bars stay meaningful.
fn harness_groups(summary: &Summary) -> Vec<&crate::dataset::store::UsageGroup> {
    summary
        .by_harness
        .iter()
        .filter(|group| group.totals.tokens.total() > 0)
        .collect()
}

fn cache_tenths(day: &DayUsage) -> u64 {
    let cached = day.totals.tokens.cache_read;
    let fresh = day.totals.tokens.input;
    let total = cached.saturating_add(fresh);
    if total == 0 {
        return 0;
    }
    let scaled = (cached as u128) * 1000;
    u64::try_from((scaled + (total as u128) / 2) / (total as u128)).unwrap_or(0)
}

/// Resolve the exact inspection text for the selected bucket.
pub fn inspection_line(summary: &Summary, selection: ChartSelection) -> String {
    match selection.kind {
        ChartKind::Timeline | ChartKind::CostCache => match summary.by_day.get(selection.index) {
            Some(day) => {
                let tokens = day.totals.tokens.total();
                let mut line = format!(
                    "INSPECT · {} · {} tokens · {} · top model {} · {} messages",
                    day.date,
                    format_int(tokens),
                    format_usd_micros(day.cost.value_micros()),
                    if day.top_model.is_empty() {
                        "unknown"
                    } else {
                        day.top_model.as_str()
                    },
                    format_int(day.totals.messages),
                );
                if selection.kind == ChartKind::CostCache {
                    line.push_str(&format!(
                        " · cache {}",
                        format_percent(
                            day.totals.tokens.cache_read,
                            day.totals.tokens.cache_read + day.totals.tokens.input
                        )
                    ));
                }
                line
            }
            None => "No bucket selected.".to_string(),
        },
        ChartKind::Hourly => match summary.by_hour.get(selection.index) {
            Some(hour) => format!(
                "INSPECT · {:02}:00 · {} tokens · {} · top model {}",
                hour.hour,
                format_int(hour.totals.tokens.total()),
                format_usd_micros(hour.cost.value_micros()),
                if hour.top_model.is_empty() {
                    "unknown"
                } else {
                    hour.top_model.as_str()
                },
            ),
            None => "No bucket selected.".to_string(),
        },
        ChartKind::Harness => match harness_groups(summary).get(selection.index) {
            Some(group) => format!(
                "INSPECT · {} · {} tokens · {} · {} sessions · top model {}",
                group.key,
                format_int(group.totals.tokens.total()),
                format_usd_micros(group.cost.value_micros()),
                format_int(group.totals.sessions),
                if group.top_model.is_empty() {
                    "unknown"
                } else {
                    group.top_model.as_str()
                },
            ),
            None => "No bucket selected.".to_string(),
        },
    }
}

/// Map a mouse cell to an absolute chart bucket.
pub fn hit_test(
    width: i32,
    bottom: i32,
    x: i32,
    y: i32,
    summary: &Summary,
) -> Option<ChartSelection> {
    if width < 68 || bottom < 14 {
        return None;
    }
    let layout = layout(width, bottom);

    if layout.timeline.contains(x, y) {
        return bar_hit(summary, layout.timeline, x, y, ChartKind::Timeline);
    }
    if layout.cost.contains(x, y) {
        return bar_hit(summary, layout.cost, x, y, ChartKind::CostCache);
    }
    if layout.hourly.contains(x, y) {
        return bar_hit(summary, layout.hourly, x, y, ChartKind::Hourly);
    }
    if layout.harness.contains(x, y) {
        let row = y - (layout.harness.y1 + 2);
        if row >= 0 {
            let index = usize::try_from(row).ok()?;
            if index < harness_groups(summary).len() {
                return Some(ChartSelection {
                    kind: ChartKind::Harness,
                    index,
                });
            }
        }
    }
    None
}

fn bar_hit(
    summary: &Summary,
    rect: PanelRect,
    x: i32,
    y: i32,
    kind: ChartKind,
) -> Option<ChartSelection> {
    let inner_x = rect.inner_x1();
    if x < inner_x || x > rect.inner_x2() {
        return None;
    }
    let inner_width = rect.inner_width();
    match kind {
        ChartKind::Timeline | ChartKind::Hourly => {
            let chart_top = rect.inner_y1() + 2;
            let chart_bottom = rect.inner_y2();
            if y < chart_top || y > chart_bottom {
                return None;
            }
            if kind == ChartKind::Timeline {
                let buckets = day_window(summary, inner_width);
                let local = charts::index_at(inner_width, buckets.len(), x - inner_x)?;
                buckets.get(local).map(|(absolute, _)| ChartSelection {
                    kind,
                    index: *absolute,
                })
            } else {
                let local = charts::index_at(inner_width, 24, x - inner_x)?;
                Some(ChartSelection { kind, index: local })
            }
        }
        ChartKind::CostCache => {
            let chart_top = rect.inner_y1() + 3;
            let chart_bottom = rect.inner_y2();
            if y < chart_top || y > chart_bottom {
                return None;
            }
            let buckets = day_window(summary, inner_width);
            let local = charts::index_at(inner_width, buckets.len(), x - inner_x)?;
            buckets.get(local).map(|(absolute, _)| ChartSelection {
                kind,
                index: *absolute,
            })
        }
        ChartKind::Harness => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::{CostTotals, TokenCounts, UsageTotals};
    use crate::core::time_window::TimeWindow;
    use crate::dataset::store::{HourUsage, UsageGroup};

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
        let cost = CostTotals {
            api_micros: 1_500_000,
            local_micros: 0,
            cache_saved_micros: 200_000,
        };
        let day = DayUsage {
            date: "2026-12-10".to_string(),
            totals,
            cost,
            top_model: "sample-model".to_string(),
        };
        let group = UsageGroup {
            key: "OpenCode".to_string(),
            secondary: String::new(),
            totals,
            cost,
            tools: Vec::new(),
            top_model: "sample-model".to_string(),
        };
        Summary {
            window: TimeWindow::AllTime,
            start_ms: None,
            generated_ms: 0,
            totals,
            cost,
            by_model: vec![group.clone()],
            model_profiles: Vec::new(),
            by_day: vec![day.clone()],
            by_project: Vec::new(),
            by_source: Vec::new(),
            by_harness: vec![group],
            by_tool: Vec::new(),
            by_hour: (0u8..24)
                .map(|hour| HourUsage {
                    hour,
                    totals: if hour == 12 {
                        totals
                    } else {
                        UsageTotals::default()
                    },
                    cost: if hour == 12 {
                        cost
                    } else {
                        CostTotals::default()
                    },
                    top_model: if hour == 12 {
                        "sample-model".to_string()
                    } else {
                        String::new()
                    },
                })
                .collect(),
            history_by_day: vec![day],
            all_time_harness_tokens: Vec::new(),
            all_time_totals: totals,
            all_time_cost: cost,
            all_time_models: 1,
            all_time_code_edits: 0,
            all_time_max_cache_read: 0,
            all_time_prompts: 0,
            all_time_night_messages: 0,
        }
    }

    #[test]
    fn inspection_lines_carry_exact_tokens_usd_and_top_model() {
        let summary = sample_summary();

        let day = inspection_line(
            &summary,
            ChartSelection {
                kind: ChartKind::Timeline,
                index: 0,
            },
        );
        assert!(day.contains("2026-12-10"), "{day}");
        assert!(day.contains("4,530 tokens"), "{day}");
        assert!(day.contains("$1.50"), "{day}");
        assert!(day.contains("top model sample-model"), "{day}");

        let cache = inspection_line(
            &summary,
            ChartSelection {
                kind: ChartKind::CostCache,
                index: 0,
            },
        );
        assert!(cache.contains("cache 75.0%"), "{cache}");

        let hour = inspection_line(
            &summary,
            ChartSelection {
                kind: ChartKind::Hourly,
                index: 12,
            },
        );
        assert!(hour.contains("12:00"), "{hour}");
        assert!(hour.contains("4,530 tokens"), "{hour}");
        assert!(hour.contains("sample-model"), "{hour}");

        let harness = inspection_line(
            &summary,
            ChartSelection {
                kind: ChartKind::Harness,
                index: 0,
            },
        );
        assert!(harness.contains("OpenCode"), "{harness}");
        assert!(harness.contains("4,530 tokens"), "{harness}");
        assert!(harness.contains("1 sessions"), "{harness}");
        assert!(harness.contains("sample-model"), "{harness}");
    }

    #[test]
    fn day_window_keeps_absolute_indices() {
        let summary = sample_summary();
        let buckets = day_window(&summary, 40);
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0].0, 0);
    }
}
