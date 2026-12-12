//! `[3 Daily]`: daily token/USD burn charts, an hourly profile, peak-day
//! statistics, and the exact per-day breakdown for the active time window.

use crate::core::metrics::{format_int, format_usd_micros};
use crate::ui::canvas::Canvas;
use crate::ui::charts::{self, short_date};
use crate::ui::render::View;
use crate::ui::theme;

pub fn draw(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32) {
    let summary = view.summary;
    let left = 3;
    let right = width - 3;
    let content_width = right - left;

    let active_days = u64::try_from(summary.by_day.len()).unwrap_or(0);
    let heading = format!(
        "DAILY BURN · {} · {}",
        view.state.window.description(),
        super::count_label(active_days, "active day", "active days")
    );
    canvas.text_limit(left, 3, content_width, &heading, theme::ACCENT, true);

    if summary.by_day.is_empty() {
        canvas.text(
            left,
            5,
            "No daily activity recorded in this window.",
            theme::MUTED,
            false,
        );
        return;
    }

    let peak = summary
        .by_day
        .iter()
        .max_by_key(|day| day.totals.tokens.total());
    if let Some(peak) = peak {
        let active_days = u64::try_from(summary.by_day.len()).unwrap_or(1).max(1);
        let average = summary.totals.tokens.total() / active_days;
        let line = format!(
            "PEAK {} · {} tokens · {} · {} messages · avg {}/day",
            peak.date,
            format_int(peak.totals.tokens.total()),
            format_usd_micros(peak.cost.value_micros()),
            format_int(peak.totals.messages),
            format_int(average)
        );
        canvas.text_limit(left, 4, content_width, &line, theme::TEXT, false);
    }

    // Height budget: leave at least a heading, table header, and two rows for
    // the exact breakdown table at the bottom.
    let chart_space = (bottom - 8).max(0);
    let (daily_h, hourly_h, sparks) = chart_heights(chart_space);

    let mut y = 5;
    if daily_h > 0 && y + daily_h + 2 <= bottom - 3 {
        let max_bars = usize::try_from((content_width / 3).max(8)).unwrap_or(8);
        let shown: Vec<_> = summary.by_day.iter().rev().take(max_bars).rev().collect();
        let values: Vec<u64> = shown.iter().map(|day| day.totals.tokens.total()).collect();
        let labels: Vec<String> = shown.iter().map(|day| short_date(&day.date)).collect();

        canvas.text(left, y, "DAILY TOKENS · block bars", theme::MUTED, false);
        y += 1;
        charts::vertical_bars(
            canvas,
            left,
            y,
            content_width,
            daily_h,
            &values,
            theme::HEAT_3,
        );
        y += daily_h;
        charts::bar_labels(canvas, left, y, content_width, &labels, theme::FAINT);
        y += 2;
    }

    if sparks && y + 2 <= bottom - 3 {
        let usd_values: Vec<u64> = summary
            .by_day
            .iter()
            .map(|day| day.cost.value_micros())
            .collect();
        let tool_values: Vec<u64> = summary
            .by_day
            .iter()
            .map(|day| day.totals.tool_calls)
            .collect();
        let total_usd = summary.cost.value_micros();
        let usd_label = format!("USD BURN {} ", format_usd_micros(total_usd));
        let spark_x = left + usd_label.chars().count() as i32;
        canvas.text(left, y, &usd_label, theme::MUTED, false);
        charts::sparkline(
            canvas,
            spark_x,
            y,
            (right - spark_x).max(1),
            &usd_values,
            theme::HEAT_4,
        );
        y += 1;

        let tool_label = format!("TOOL CALLS {} ", format_int(summary.totals.tool_calls));
        let spark_x = left + tool_label.chars().count() as i32;
        canvas.text(left, y, &tool_label, theme::MUTED, false);
        charts::sparkline(
            canvas,
            spark_x,
            y,
            (right - spark_x).max(1),
            &tool_values,
            theme::HEAT_3,
        );
        y += 2;
    }

    if hourly_h > 0 && y + hourly_h + 3 <= bottom - 3 {
        canvas.text(
            left,
            y,
            "HOURLY TOKENS · local hour of day",
            theme::MUTED,
            false,
        );
        y += 1;
        let values: Vec<u64> = summary
            .by_hour
            .iter()
            .map(|hour| hour.totals.tokens.total())
            .collect();
        charts::vertical_bars(
            canvas,
            left,
            y,
            content_width,
            hourly_h,
            &values,
            theme::HEAT_4,
        );
        y += hourly_h;
        let labels: Vec<String> = (0..24).map(|hour| format!("{hour:02}")).collect();
        charts::bar_labels(canvas, left, y, content_width, &labels, theme::FAINT);
        y += 2;
    }

    // Exact daily breakdown table.
    let table_top = y.min(bottom - 3);
    canvas.separator(table_top);
    let header_y = table_top + 1;
    let usd_x = right;
    let messages_x = usd_x - 11;
    let tokens_x = messages_x - 14;
    canvas.text(left, header_y, "DATE", theme::MUTED, false);
    canvas.right_text(tokens_x, header_y, "TOKENS", theme::MUTED, false);
    canvas.right_text(messages_x, header_y, "MESSAGES", theme::MUTED, false);
    canvas.right_text(usd_x, header_y, "USD", theme::MUTED, false);

    let has_footer = bottom - header_y >= 4;
    let rows_end = if has_footer { bottom - 2 } else { bottom };
    canvas.separator(header_y + 1);

    let capacity = usize::try_from((rows_end - (header_y + 2) + 1).max(0)).unwrap_or(0);
    for (offset, day) in summary.by_day.iter().rev().take(capacity).enumerate() {
        let row = header_y + 2 + i32::try_from(offset).unwrap_or(0);
        canvas.text(left, row, &day.date, theme::TEXT, false);
        canvas.right_text(
            tokens_x,
            row,
            &format_int(day.totals.tokens.total()),
            theme::TEXT,
            false,
        );
        canvas.right_text(
            messages_x,
            row,
            &format_int(day.totals.messages),
            theme::TEXT,
            false,
        );
        canvas.right_text(
            usd_x,
            row,
            &format_usd_micros(day.cost.value_micros()),
            theme::TEXT,
            false,
        );
    }

    if has_footer {
        canvas.separator(bottom - 1);
        canvas.text(left, bottom, "TOTAL", theme::ACCENT, true);
        canvas.right_text(
            tokens_x,
            bottom,
            &format_int(summary.totals.tokens.total()),
            theme::ACCENT,
            true,
        );
        canvas.right_text(
            messages_x,
            bottom,
            &format_int(summary.totals.messages),
            theme::ACCENT,
            true,
        );
        canvas.right_text(
            usd_x,
            bottom,
            &format_usd_micros(summary.cost.value_micros()),
            theme::ACCENT,
            true,
        );
    }
}

/// Shrink chart bands until they fit the available space above the table.
fn chart_heights(chart_space: i32) -> (i32, i32, bool) {
    if chart_space >= 26 {
        (6, 5, true)
    } else if chart_space >= 20 {
        (5, 4, true)
    } else if chart_space >= 13 {
        (4, 4, false)
    } else if chart_space >= 11 {
        (3, 3, false)
    } else if chart_space >= 6 {
        (2, 0, false)
    } else {
        (1, 0, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_terminals_drop_chart_bands_before_the_table() {
        let (daily, hourly, sparks) = chart_heights(0);
        assert!(daily <= 1);
        assert_eq!(hourly, 0);
        assert!(!sparks);

        let (daily, hourly, sparks) = chart_heights(30);
        assert_eq!(daily, 6);
        assert_eq!(hourly, 5);
        assert!(sparks);

        let (daily, hourly, sparks) = chart_heights(17);
        assert_eq!(daily, 4);
        assert_eq!(hourly, 4);
        assert!(!sparks);
    }
}
