//! `[1 Overview]`: animated mascot, headline metrics, cache share, and the
//! blue contribution heatmap.

use chrono::{Local, NaiveDate, TimeZone};

use crate::achievements;
use crate::core::metrics::{format_int, format_percent, format_usd_micros};
use crate::dataset::store::Summary;
use crate::sources::{SourceHealth, SourceState};
use crate::ui::canvas::{Canvas, DOWN, LEFT, RIGHT, UP};
use crate::ui::render::View;
use crate::ui::theme;
use crate::ui::{charts, mascot};

pub fn draw(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32) {
    let left = 3;
    let right = width - 3;
    let today = today(view.now_ms);

    // Reserve the bottom band for the 7-row contribution heatmap plus a heading
    // row and the separator above it.
    let show_heatmap = bottom >= 20 && width >= 76;
    let heat_heading = if show_heatmap { bottom - 7 } else { bottom };
    let heat_sep = heat_heading - 1;
    let below_top = if show_heatmap { heat_sep - 1 } else { bottom };

    // The middle band fills the former empty gap between the metric blocks and
    // the contribution heatmap with two joined-border panels.
    let available = below_top - 3 + 1;
    let middle_h = if show_heatmap && available >= 20 {
        7
    } else if show_heatmap && available >= 16 {
        5
    } else {
        0
    };
    let middle_bottom = below_top;
    let middle_top = middle_bottom - middle_h + 1;
    let top_bottom = if middle_h > 0 {
        middle_top - 1
    } else {
        below_top
    };

    let split = if width >= 84 {
        Some((left + ((right - left) * 38 / 100).clamp(26, 44)).min(right - 34))
    } else {
        None
    };

    if let Some(split) = split {
        let mascot_panel_right = split - 2;
        draw_mascot_panel(canvas, view, left + 1, 3, mascot_panel_right, top_bottom);
        draw_metrics_panel(canvas, view, split + 2, 3, right, top_bottom);
        canvas.divider(split, 3, top_bottom);
        canvas.add_dirs(split, 2, DOWN);
        if middle_h > 0 {
            canvas.add_dirs(split, middle_top - 1, UP);
        } else if show_heatmap {
            canvas.add_dirs(split, heat_sep, UP);
        }
    } else {
        draw_metrics_panel(canvas, view, left + 1, 3, right, top_bottom);
    }

    if middle_h > 0 {
        draw_middle_band(canvas, view, left, middle_top, right, middle_bottom);
    }

    if show_heatmap {
        draw_heatmap(canvas, view, left, heat_heading, right, today);
        canvas.separator(heat_sep);
    }
}

/// Two joined-border panels in the gap above the contribution heatmap.
fn draw_middle_band(
    canvas: &mut Canvas,
    view: &View<'_>,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) {
    if right - left < 24 || bottom - top < 3 {
        return;
    }
    let mid = left + (right - left) / 2;

    canvas.hline(left + 1, right - 1, top);
    canvas.hline(left + 1, right - 1, bottom);
    canvas.vline(left, top + 1, bottom - 1);
    canvas.vline(right, top + 1, bottom - 1);
    canvas.vline(mid, top + 1, bottom - 1);
    canvas.add_dirs(left, top, RIGHT | DOWN);
    canvas.add_dirs(right, top, LEFT | DOWN);
    canvas.add_dirs(left, bottom, RIGHT | UP);
    canvas.add_dirs(right, bottom, LEFT | UP);
    canvas.add_dirs(mid, top, DOWN);
    canvas.add_dirs(mid, bottom, UP);

    canvas.text(
        left + 2,
        top + 1,
        "TOP TOOLS & HARNESSES",
        theme::ACCENT,
        true,
    );
    canvas.text(
        mid + 2,
        top + 1,
        "ACTIVE TITLE MILESTONE",
        theme::ACCENT,
        true,
    );

    draw_top_tools(canvas, view, left + 2, top + 2, mid - 1, bottom - 1);
    draw_milestone(canvas, view, mid + 2, top + 2, right - 1, bottom - 1);
}

fn draw_top_tools(canvas: &mut Canvas, view: &View<'_>, x: i32, y: i32, right: i32, bottom: i32) {
    if right <= x || y > bottom {
        return;
    }
    let summary = view.summary;
    let split = x + (right - x) / 2;

    canvas.text(x, y, "TOOLS", theme::MUTED, false);
    let mut row = y + 1;
    for tool in summary.by_tool.iter() {
        if row > bottom {
            break;
        }
        let name_width = usize::try_from((split - x - 8).max(4)).unwrap_or(4);
        canvas.text(
            x,
            row,
            &super::ellipsize(&tool.name, name_width),
            theme::TEXT,
            false,
        );
        canvas.right_text(split - 1, row, &format_int(tool.calls), theme::ICE, false);
        row += 1;
    }
    if summary.by_tool.is_empty() && row <= bottom {
        canvas.text(x, row, "no tool calls yet", theme::FAINT, false);
    }

    let hx = split + 1;
    canvas.text(hx, y, "HARNESS SHARE", theme::MUTED, false);
    let total = summary.totals.tokens.total().max(1);
    let groups: Vec<&crate::dataset::store::UsageGroup> = summary
        .by_harness
        .iter()
        .filter(|group| group.totals.tokens.total() > 0)
        .collect();
    let max = groups
        .iter()
        .map(|group| group.totals.tokens.total())
        .max()
        .unwrap_or(0);
    let mut row = y + 1;
    for group in &groups {
        if row > bottom {
            break;
        }
        let tokens = group.totals.tokens.total();
        let percent = format_percent(tokens, total);
        let percent_width = percent.chars().count() as i32;
        let name_width = (right - hx - percent_width - 10).clamp(4, 16);
        canvas.text(
            hx,
            row,
            &super::ellipsize(&group.key, usize::try_from(name_width).unwrap_or(4)),
            theme::TEXT,
            false,
        );
        let bar_x = hx + name_width + 1;
        let bar_width = (right - bar_x - percent_width - 1).max(0);
        if bar_width > 0 {
            charts::horizontal_bar(canvas, bar_x, row, bar_width, tokens, max, theme::HEAT_3);
        }
        canvas.right_text(right, row, &percent, theme::HEAT_4, false);
        row += 1;
    }
    if groups.is_empty() && row <= bottom {
        canvas.text(hx, row, "waiting for harnesses", theme::FAINT, false);
    }
}

fn draw_milestone(canvas: &mut Canvas, view: &View<'_>, x: i32, y: i32, right: i32, bottom: i32) {
    if right <= x || y > bottom {
        return;
    }
    let stats = view.summary.achievement_stats();
    let list = achievements::evaluate(&stats);
    let tokens: Vec<&achievements::Achievement> = list
        .iter()
        .filter(|achievement| achievement.category == achievements::Category::Tokens)
        .collect();
    let milestone = tokens
        .iter()
        .copied()
        .find(|achievement| !achievement.unlocked())
        .or_else(|| tokens.last().copied());
    let Some(milestone) = milestone else {
        return;
    };

    canvas.text(x, y, milestone.title, theme::ICE, true);
    canvas.right_text(
        right,
        y,
        if milestone.unlocked() {
            "UNLOCKED"
        } else {
            "IN PROGRESS"
        },
        if milestone.unlocked() {
            theme::ELECTRIC_CYAN
        } else {
            theme::MUTED
        },
        false,
    );

    let progress_text = milestone.progress_line();
    let text_width = progress_text.chars().count() as i32;
    let bar_width = (right - x - text_width - 3).clamp(6, 34);
    let filled = (milestone.fraction() * bar_width as f64).round() as i32;
    let bar_y = y + 1;
    if bar_y <= bottom {
        for index in 0..bar_width {
            let (ch, color) = if index < filled {
                (
                    '█',
                    if milestone.unlocked() {
                        theme::ROYAL_GOLD
                    } else {
                        theme::ACCENT
                    },
                )
            } else {
                ('░', theme::FAINT)
            };
            canvas.put(x + index, bar_y, ch, color, false);
        }
        let text_x = x + bar_width + 2;
        if text_x + text_width <= right {
            canvas.text(text_x, bar_y, &progress_text, theme::TEXT, false);
        } else {
            canvas.right_text(right, bar_y, &progress_text, theme::TEXT, false);
        }
    }

    if y + 2 <= bottom {
        let remaining = format!(
            "Remaining: {} tokens to the next rank",
            milestone.remaining_text()
        );
        canvas.text_limit(
            x,
            y + 2,
            right - x,
            &remaining,
            if milestone.unlocked() {
                theme::ELECTRIC_CYAN
            } else {
                theme::MUTED
            },
            false,
        );
    }
    if y + 3 <= bottom {
        let width = usize::try_from((right - x).max(8)).unwrap_or(8);
        canvas.text(
            x,
            y + 3,
            &super::ellipsize(milestone.description, width),
            theme::FAINT,
            false,
        );
    }
}

fn today(now_ms: i64) -> NaiveDate {
    Local
        .timestamp_millis_opt(now_ms)
        .single()
        .map(|value| value.date_naive())
        .unwrap_or_else(|| Local::now().date_naive())
}

fn draw_mascot_panel(
    canvas: &mut Canvas,
    view: &View<'_>,
    x: i32,
    y: i32,
    right: i32,
    bottom: i32,
) {
    if right <= x || y > bottom {
        return;
    }
    let width = right - x;
    let stats = view.summary.achievement_stats();
    let list = achievements::evaluate(&stats);
    let title = achievements::equipped_title(&list, view.state.equipped_title.as_deref())
        .unwrap_or("Unranked");
    let prestige = view.state.overlord_theme && stats.ai_overlord_unlocked();
    let unlocked = achievements::unlocked_count(&list);

    canvas.text(x, y, "COMPANION", theme::MUTED, false);
    let mut cursor = y + 1;
    // Reserve rows for the harness list, its heading, and the titles line so
    // every detected source stays visible. On shorter terminals the mascot
    // automatically drops to a smaller art tier.
    let available = bottom - cursor + 1;
    let reserve = i32::try_from(view.health.len()).unwrap_or(0).max(1) + 3;
    let mascot_height = (available - reserve).clamp(6, 14).min(available).max(1);
    let used = mascot::draw(
        canvas,
        x,
        cursor,
        width,
        mascot_height,
        view.now_ms,
        title,
        prestige,
    );
    cursor += used.max(1);

    if cursor <= bottom {
        let line = format!("TITLES {unlocked}/{}", list.len());
        canvas.text(x, cursor, &line, theme::FAINT, false);
        cursor += 1;
    }

    cursor += 1;
    if cursor <= bottom {
        canvas.text(x, cursor, "SOURCES / HARNESSES", theme::MUTED, false);
        cursor += 1;
    }
    if view.health.is_empty() && cursor <= bottom {
        canvas.text(x, cursor, "scanning...", theme::FAINT, false);
        cursor += 1;
    }
    // One row per harness with an explicit detection status: ACTIVE with the
    // exact lifetime token count, IDLE when the path exists but has no tokens,
    // and MISSING when no database or log directory was found. The discovered
    // file count is always shown so the SOURCES panel is a real diagnostic.
    let mut health_list: Vec<(&str, u8, u64, usize, &'static str, crossterm::style::Color)> = view
        .health
        .iter()
        .map(|health| {
            let tokens = view
                .summary
                .all_time_harness_tokens
                .iter()
                .find(|(key, _)| key == health.label)
                .map(|(_, tokens)| *tokens)
                .unwrap_or(0);
            match health.state {
                SourceState::Live if tokens > 0 => (
                    health.label,
                    0,
                    tokens,
                    health.files,
                    "ACTIVE",
                    theme::ACCENT,
                ),
                SourceState::Live => (health.label, 1, 0, health.files, "IDLE", theme::ICE),
                SourceState::Error => (health.label, 2, tokens, health.files, "ERROR", theme::TEXT),
                SourceState::Missing => (health.label, 3, 0, health.files, "MISSING", theme::FAINT),
            }
        })
        .collect();
    health_list.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(b.0))
    });
    let rows_available = usize::try_from((bottom - cursor + 1).max(0)).unwrap_or(0);
    let hidden = health_list.len().saturating_sub(rows_available);
    let limit = if hidden > 0 {
        rows_available.saturating_sub(1)
    } else {
        rows_available
    };
    for (label, _, tokens, files, status, color) in health_list.iter().take(limit) {
        let token_text = if *tokens > 0 {
            format!(" {status} {}", format_int(*tokens))
        } else {
            format!(" {status}")
        };
        let right_label = if *files > 0 {
            format!("{files}f{token_text}")
        } else {
            token_text.trim_start().to_string()
        };
        let dot = match *status {
            "MISSING" => '○',
            "ERROR" => '!',
            _ => '●',
        };
        canvas.put(x, cursor, dot, *color, false);
        let right_len = i32::try_from(right_label.chars().count()).unwrap_or(0);
        let label_width = (width - 2 - right_len - 1).max(1);
        canvas.text(
            x + 2,
            cursor,
            &super::ellipsize(label, usize::try_from(label_width).unwrap_or(1)),
            theme::TEXT,
            false,
        );
        canvas.right_text(right, cursor, &right_label, *color, false);
        cursor += 1;
    }
    if hidden > 0 && cursor <= bottom {
        canvas.text(
            x,
            cursor,
            &format!("+{} more harnesses", hidden),
            theme::FAINT,
            false,
        );
        cursor += 1;
    }

    // Exact discovered file paths. The count in the harness rows above is
    // always exact; this section lists the concrete paths that produced it.
    let with_paths: Vec<&SourceHealth> = view
        .health
        .iter()
        .filter(|health| !health.paths.is_empty())
        .collect();
    if !with_paths.is_empty() && cursor <= bottom {
        let total_files: usize = with_paths.iter().map(|health| health.files).sum();
        canvas.text(
            x,
            cursor,
            &format!(
                "DISCOVERED FILES · {}",
                format_int(u64::try_from(total_files).unwrap_or(0))
            ),
            theme::MUTED,
            false,
        );
        cursor += 1;
        let rows_left = usize::try_from((bottom - cursor + 1).max(0)).unwrap_or(0);
        let mut printed = 0usize;
        'sources: for health in &with_paths {
            for path in &health.paths {
                if printed >= rows_left {
                    break 'sources;
                }
                let line = format!("{} {} · {}", health.label, health.files, path);
                canvas.text_limit(
                    x,
                    cursor,
                    width,
                    &super::ellipsize(&line, usize::try_from(width.max(1)).unwrap_or(1)),
                    theme::FAINT,
                    false,
                );
                cursor += 1;
                printed += 1;
            }
        }
        if printed < rows_left {
            cursor += 1;
        }
    }

    if cursor + 2 <= bottom {
        cursor += 1;
        canvas.text(x, cursor, "MACHINE", theme::MUTED, false);
        cursor += 1;
        canvas.text(
            x,
            cursor,
            &super::short_machine(view.machine_id),
            theme::TEXT,
            false,
        );
        cursor += 1;
        if cursor <= bottom {
            let available = usize::try_from(width).unwrap_or(0);
            canvas.text(
                x,
                cursor,
                &super::ellipsize(view.data_dir, available),
                theme::FAINT,
                false,
            );
        }
    }
}

fn draw_metrics_panel(
    canvas: &mut Canvas,
    view: &View<'_>,
    x: i32,
    y: i32,
    right: i32,
    bottom: i32,
) {
    if right <= x || y > bottom {
        return;
    }
    let summary = view.summary;
    let width = right - x;
    let heading = format!("AT A GLANCE · {}", view.state.window.description());
    canvas.text_limit(x, y, width, &heading, theme::ACCENT, true);

    let cached = summary.cached_tokens();
    let fresh = summary.uncached_tokens();
    let streak = summary.active_streak(today(view.now_ms));
    let metrics = [
        ("TOTAL TOKENS", format_int(summary.totals.tokens.total())),
        ("USD BURNED", format_usd_micros(summary.cost.value_micros())),
        (
            "CACHE SHARE",
            format_percent(cached, cached.saturating_add(fresh)),
        ),
        (
            "ACTIVE STREAK",
            if streak == 1 {
                "1 day".to_string()
            } else {
                format!("{} days", format_int(streak))
            },
        ),
        ("TOOL CALLS", format_int(summary.totals.tool_calls)),
        ("SESSIONS", format_int(summary.totals.sessions)),
    ];

    let mut cursor = y + 1;
    let available = bottom - cursor + 1;
    if available >= 6 && width >= 54 {
        let cell_width = (width / 3).max(12);
        for (index, (label, value)) in metrics.iter().enumerate() {
            let column = i32::try_from(index % 3).unwrap_or(0);
            let row = i32::try_from(index / 3).unwrap_or(0);
            let cell_x = x + column * cell_width;
            let cell_y = cursor + row * 3;
            if cell_y + 1 > bottom {
                break;
            }
            canvas.text(cell_x, cell_y, label, theme::MUTED, false);
            canvas.text_limit(
                cell_x,
                cell_y + 1,
                cell_width - 1,
                value,
                if index == 0 { theme::ICE } else { theme::TEXT },
                true,
            );
        }
        cursor += 6;
    } else if available >= 9 {
        let cell_width = (width / 2).max(12);
        for (index, (label, value)) in metrics.iter().enumerate() {
            let column = i32::try_from(index % 2).unwrap_or(0);
            let row = i32::try_from(index / 2).unwrap_or(0);
            let cell_x = x + column * cell_width;
            let cell_y = cursor + row * 3;
            if cell_y + 1 > bottom {
                break;
            }
            canvas.text(cell_x, cell_y, label, theme::MUTED, false);
            canvas.text_limit(
                cell_x,
                cell_y + 1,
                cell_width - 1,
                value,
                if index == 0 { theme::ICE } else { theme::TEXT },
                true,
            );
        }
        cursor += 9;
    } else {
        for (label, value) in &metrics {
            if cursor > bottom {
                break;
            }
            canvas.text(x, cursor, label, theme::MUTED, false);
            canvas.right_text(right, cursor, value, theme::TEXT, false);
            cursor += 1;
        }
    }

    // Cache share bar.
    if bottom - cursor + 1 >= 4 {
        cursor += 1;
        canvas.text(
            x,
            cursor,
            "CACHE INPUT · cached vs fresh prompt tokens",
            theme::MUTED,
            false,
        );
        cursor += 1;
        charts::cache_share_bar(canvas, x, cursor, width, cached, fresh);
        cursor += 2;
    }

    // Live source diagnostics: exact discovered file counts and paths. Placed
    // before the long text blocks so the Overview `SOURCES` evidence is always
    // visible when at least one integration found files.
    if bottom - cursor + 1 >= 3 && view.health.iter().any(|health| !health.paths.is_empty()) {
        let total_files: usize = view.health.iter().map(|health| health.files).sum();
        cursor += 1;
        canvas.text(
            x,
            cursor,
            &format!(
                "SOURCES · DISCOVERED FILES · {}",
                format_int(u64::try_from(total_files).unwrap_or(0))
            ),
            theme::MUTED,
            false,
        );
        cursor += 1;
        let mut printed = 0usize;
        for health in view.health.iter().filter(|health| !health.paths.is_empty()) {
            for path in &health.paths {
                if cursor > bottom || printed >= 2 {
                    break;
                }
                let line = format!("{} {}f · {}", health.label, health.files, path);
                canvas.text_limit(
                    x,
                    cursor,
                    (right - x + 1).max(1),
                    &line,
                    theme::FAINT,
                    false,
                );
                cursor += 1;
                printed += 1;
            }
        }
    }

    // Token mix.
    if bottom - cursor + 1 >= 7 {
        canvas.text(x, cursor, "TOKEN MIX", theme::MUTED, false);
        cursor += 1;
        let rows = [
            ("Input tokens", summary.totals.tokens.input),
            ("Output tokens", summary.totals.tokens.output),
            ("Cache read tokens", summary.totals.tokens.cache_read),
            ("Cache write tokens", summary.totals.tokens.cache_write),
            ("Reasoning tokens", summary.totals.tokens.reasoning),
        ];
        for (label, value) in rows {
            if cursor > bottom {
                break;
            }
            canvas.text(x, cursor, label, theme::FAINT, false);
            canvas.right_text(right, cursor, &format_int(value), theme::TEXT, false);
            cursor += 1;
        }
        cursor += 1;
    }

    // Cost detail.
    if bottom - cursor + 1 >= 4 {
        canvas.text(x, cursor, "COST", theme::MUTED, false);
        cursor += 1;
        let rows = [
            ("API spend", summary.cost.api_micros),
            ("Local value", summary.cost.local_micros),
            ("Cache saved", summary.cost.cache_saved_micros),
        ];
        for (label, value) in rows {
            if cursor > bottom {
                break;
            }
            canvas.text(x, cursor, label, theme::FAINT, false);
            canvas.right_text(right, cursor, &format_usd_micros(value), theme::TEXT, false);
            cursor += 1;
        }
    }
}

fn draw_heatmap(
    canvas: &mut Canvas,
    view: &View<'_>,
    left: i32,
    heading_y: i32,
    right: i32,
    today: NaiveDate,
) {
    let summary: &Summary = view.summary;
    let days: Vec<(NaiveDate, u64)> = summary
        .history_by_day
        .iter()
        .filter_map(|day| {
            NaiveDate::parse_from_str(&day.date, "%Y-%m-%d")
                .ok()
                .map(|date| (date, day.totals.tokens.total()))
        })
        .collect();

    let active_days = u64::try_from(summary.history_by_day.len()).unwrap_or(0);
    let heading = format!(
        "CONTRIBUTIONS · {} · all time",
        super::count_label(active_days, "active day", "active days")
    );
    canvas.text_limit(
        left,
        heading_y,
        right - left - 20,
        &heading,
        theme::ACCENT,
        true,
    );
    charts::heat_legend(canvas, right, heading_y);

    let weeks = ((right - left - 6) / 2).clamp(4, 52);
    charts::contribution_heatmap(
        canvas,
        left,
        heading_y + 1,
        right - left,
        &days,
        weeks,
        today,
    );
}
