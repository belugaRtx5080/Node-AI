//! `[7 Trends]`: period-over-period analytics with warm amber charts.
//!
//! The tab aggregates the full daily history into **Days**, **Months**, or
//! **Years** buckets. Period-over-period deltas (percentage, exact token delta,
//! and exact USD delta) are shown in the header, while the main panel renders
//! thick amber bars over alternating dark column bands with a faint shaded
//! moving-average area and a crisp dashed `Avg.` reference line. Two companion
//! panels add a cumulative Braille trajectory and a 24-hour intraday profile.
//! Clicking a bar highlights that column and writes exact values to the detail
//! strip.

use std::collections::BTreeMap;

use crate::core::metrics::{format_int, format_usd_micros};
use crate::core::time_window::TrendPeriod;
use crate::dataset::store::Summary;
use crate::ui::canvas::{self, Canvas};
use crate::ui::charts::{self, short_date};
use crate::ui::render::View;
use crate::ui::theme;

const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// One aggregated period bucket. `key` is the exact ISO identifier used for
/// stable ordering, `label` is the compact axis label, and `detail` is the
/// exact period name shown in the inspection strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrendBucket {
    pub key: String,
    pub label: String,
    pub detail: String,
    pub tokens: u64,
    pub usd_micros: u64,
    pub messages: u64,
}

/// Aggregate the full recorded day history into period buckets, oldest first.
/// Calendar gaps are materialised as zero buckets so period-over-period
/// comparisons always reference the immediately preceding day, month, or year.
pub fn buckets(summary: &Summary, period: TrendPeriod) -> Vec<TrendBucket> {
    let mut map: BTreeMap<String, TrendBucket> = BTreeMap::new();
    for day in &summary.history_by_day {
        let Some((key, label, detail)) = period_key(&day.date, period) else {
            continue;
        };
        let entry = map.entry(key.clone()).or_insert_with(|| TrendBucket {
            key,
            label,
            detail,
            tokens: 0,
            usd_micros: 0,
            messages: 0,
        });
        entry.tokens = entry.tokens.saturating_add(day.totals.tokens.total());
        entry.usd_micros = entry.usd_micros.saturating_add(day.cost.value_micros());
        entry.messages = entry.messages.saturating_add(day.totals.messages);
    }

    let Some(first) = map.keys().next().cloned() else {
        return Vec::new();
    };
    let last = map.keys().next_back().cloned().unwrap_or_default();
    let sequence = period_sequence(&first, &last, period);
    if sequence.is_empty() {
        return map.into_values().collect();
    }
    let mut series = Vec::with_capacity(map.len());
    for (key, label, detail) in sequence {
        match map.remove(&key) {
            Some(bucket) => series.push(bucket),
            None => series.push(TrendBucket {
                key,
                label,
                detail,
                tokens: 0,
                usd_micros: 0,
                messages: 0,
            }),
        }
    }
    series
}

/// Every calendar period from `start` through `end`, inclusive.
fn period_sequence(start: &str, end: &str, period: TrendPeriod) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    match period {
        TrendPeriod::Days => {
            let (Ok(start_date), Ok(end_date)) = (
                chrono::NaiveDate::parse_from_str(start, "%Y-%m-%d"),
                chrono::NaiveDate::parse_from_str(end, "%Y-%m-%d"),
            ) else {
                return out;
            };
            let mut cursor = start_date;
            while cursor <= end_date {
                let text = cursor.format("%Y-%m-%d").to_string();
                if let Some(item) = period_key(&text, period) {
                    out.push(item);
                }
                cursor += chrono::Duration::days(1);
            }
        }
        TrendPeriod::Months => {
            let (Some((start_year, start_month)), Some((end_year, end_month))) =
                (parse_month(start), parse_month(end))
            else {
                return out;
            };
            let mut index = start_year * 12 + i32::try_from(start_month).unwrap_or(1) - 1;
            let end_index = end_year * 12 + i32::try_from(end_month).unwrap_or(1) - 1;
            while index <= end_index {
                let year = index.div_euclid(12);
                let month = index.rem_euclid(12) + 1;
                let text = format!("{year:04}-{month:02}-01");
                if let Some(item) = period_key(&text, period) {
                    out.push(item);
                }
                index += 1;
            }
        }
        TrendPeriod::Years => {
            let (Ok(start_year), Ok(end_year)) = (start.parse::<i32>(), end.parse::<i32>()) else {
                return out;
            };
            for year in start_year..=end_year {
                let text = format!("{year:04}-01-01");
                if let Some(item) = period_key(&text, period) {
                    out.push(item);
                }
            }
        }
    }
    out
}

fn parse_month(key: &str) -> Option<(i32, u32)> {
    let (year, month) = key.split_once('-')?;
    Some((year.parse().ok()?, month.parse().ok()?))
}

/// Map one `YYYY-MM-DD` date to a `(key, axis label, exact detail)` triple.
fn period_key(date: &str, period: TrendPeriod) -> Option<(String, String, String)> {
    let date = date.trim();
    if date.len() < 10 {
        return None;
    }
    let year = date.get(0..4)?;
    let month = date.get(5..7)?;
    match period {
        TrendPeriod::Days => Some((date.to_string(), short_date(date), date.to_string())),
        TrendPeriod::Months => {
            let index = month.parse::<usize>().ok()?;
            let short = MONTHS_SHORT.get(index.checked_sub(1)?)?;
            let key = format!("{year}-{month}");
            Some((
                key.clone(),
                (*short).to_string(),
                format!("{key} ({short} {year})"),
            ))
        }
        TrendPeriod::Years => Some((year.to_string(), year.to_string(), year.to_string())),
    }
}

fn sign_prefix(delta: i128) -> &'static str {
    if delta > 0 {
        "+"
    } else if delta < 0 {
        "-"
    } else {
        ""
    }
}

/// Signed percentage change with one decimal digit, for example `+24.8%`.
/// Returns `new` when the previous period had no activity at all.
fn signed_percent(current: u64, previous: u64) -> String {
    if previous == 0 {
        return if current == 0 {
            "0.0%".to_string()
        } else {
            "new".to_string()
        };
    }
    let delta = i128::from(current) - i128::from(previous);
    let tenths = (delta.unsigned_abs() * 1000 + u128::from(previous) / 2) / u128::from(previous);
    let whole = u64::try_from(tenths / 10).unwrap_or(u64::MAX);
    format!(
        "{}{}.{}%",
        sign_prefix(delta),
        format_int(whole),
        tenths % 10
    )
}

fn signed_int_delta(current: u64, previous: u64) -> String {
    let delta = i128::from(current) - i128::from(previous);
    let magnitude = u64::try_from(delta.unsigned_abs()).unwrap_or(u64::MAX);
    format!("{}{}", sign_prefix(delta), format_int(magnitude))
}

fn signed_usd_delta(current: u64, previous: u64) -> String {
    let delta = i128::from(current) - i128::from(previous);
    let magnitude = u64::try_from(delta.unsigned_abs()).unwrap_or(u64::MAX);
    format!("{}{}", sign_prefix(delta), format_usd_micros(magnitude))
}

fn delta_color(current: u64, previous: u64) -> crossterm::style::Color {
    match current.cmp(&previous) {
        std::cmp::Ordering::Greater => theme::POSITIVE,
        std::cmp::Ordering::Less => theme::NEGATIVE,
        std::cmp::Ordering::Equal => theme::MUTED,
    }
}

/// Shared geometry for rendering and mouse hit-testing.
#[derive(Debug, Clone, Copy)]
pub struct TrendsLayout {
    pub left: i32,
    pub right: i32,
    pub pills_y: i32,
    pub delta_y: i32,
    pub head_sep: i32,
    pub main_top: i32,
    pub main_sep: i32,
    pub main_chart_top: i32,
    pub mid_x: i32,
    pub sub_top: i32,
    pub sub_bottom: i32,
    pub detail_sep: i32,
    pub detail_y: i32,
    pub has_sub: bool,
}

/// Compute the joined grid used by the trends tab.
pub fn layout(width: i32, bottom: i32) -> TrendsLayout {
    let left = 3;
    let right = (width - 3).max(left + 2);
    let pills_y = 4;
    let delta_y = 5;
    let head_sep = 6;
    let main_top = 7;
    let detail_y = bottom.max(main_top + 3);
    let detail_sep = detail_y - 1;
    let sub_bottom = detail_sep - 1;
    let available = (sub_bottom - main_top + 1).max(0);
    let has_sub = available >= 11;
    let main_sep = if has_sub {
        (main_top + (available * 3 / 5).max(4)).min(sub_bottom)
    } else {
        detail_sep
    };
    let mid_x = left + (right - left) / 2;
    TrendsLayout {
        left,
        right,
        pills_y,
        delta_y,
        head_sep,
        main_top,
        main_sep,
        main_chart_top: main_top + 1,
        mid_x,
        sub_top: main_sep + 1,
        sub_bottom,
        detail_sep,
        detail_y,
        has_sub,
    }
}

/// Clickable pill rectangles for the granularity switcher.
pub fn pill_rects(left: i32) -> Vec<(TrendPeriod, i32, i32)> {
    let mut rects = Vec::with_capacity(3);
    let mut x = left;
    for period in TrendPeriod::ALL {
        let width = i32::try_from(period.pill().chars().count()).unwrap_or(1);
        rects.push((period, x, x + width - 1));
        x += width + 2;
    }
    rects
}

/// Result of clicking the trends tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrendsHit {
    /// Switch the period granularity.
    Period(TrendPeriod),
    /// Highlight an absolute bucket index.
    Bucket(usize),
}

pub fn draw(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32) {
    if width < 68 || bottom < 12 {
        canvas.text(
            3,
            4,
            "Not enough space for the trends tab.",
            theme::MUTED,
            false,
        );
        return;
    }

    let l = layout(width, bottom);
    let period = view.state.trend_period;
    let series = buckets(view.summary, period);

    canvas.separator(l.head_sep);
    canvas.separator(l.detail_sep);
    if l.has_sub {
        canvas.separator(l.main_sep);
        canvas.divider(l.mid_x, l.main_sep + 1, l.detail_sep - 1);
        canvas.add_dirs(l.mid_x, l.main_sep, canvas::DOWN);
        canvas.add_dirs(l.mid_x, l.detail_sep, canvas::UP);
    }

    draw_header(canvas, view, &l, &series);

    if series.is_empty() {
        canvas.text(
            l.left,
            l.main_top + 1,
            "No activity recorded yet. Trends appear once a source has data.",
            theme::MUTED,
            false,
        );
        draw_detail(canvas, view, &l, &series, 0);
        return;
    }

    let content_width = (l.right - l.left + 1).max(1);
    let count = visible_count(content_width, series.len());
    let start = series.len() - count;
    draw_main(canvas, view, &l, &series[start..], start, content_width);
    if l.has_sub {
        let left_width = (l.mid_x - l.left).max(1);
        let right_x = l.mid_x + 1;
        let right_width = (l.right - right_x + 1).max(1);
        let sub_height = (l.sub_bottom - l.sub_top + 1).max(0);
        draw_cumulative(
            canvas,
            l.left,
            l.sub_top,
            left_width,
            sub_height,
            &series[start..],
        );
        draw_intraday(
            canvas,
            right_x,
            l.sub_top,
            right_width,
            sub_height,
            view.summary,
        );
    }

    let average = average_tokens(&series[start..]);
    draw_detail(canvas, view, &l, &series, average);
}

fn visible_count(content_width: i32, total: usize) -> usize {
    let max_bars = usize::try_from((content_width / 3).max(4)).unwrap_or(4);
    max_bars.min(total).max(1)
}

fn average_tokens(shown: &[TrendBucket]) -> u64 {
    if shown.is_empty() {
        return 0;
    }
    let total: u128 = shown.iter().map(|bucket| u128::from(bucket.tokens)).sum();
    u64::try_from(total / u128::try_from(shown.len()).unwrap_or(1)).unwrap_or(u64::MAX)
}

fn draw_header(canvas: &mut Canvas, view: &View<'_>, l: &TrendsLayout, series: &[TrendBucket]) {
    let period = view.state.trend_period;
    let content_width = l.right - l.left + 1;
    let title = format!(
        "TRENDS · period over period · {} · full history",
        period.label().to_uppercase()
    );
    canvas.text_limit(l.left, 3, content_width, &title, theme::ACCENT, true);

    for (pill_period, x1, _) in pill_rects(l.left) {
        let active = pill_period == period;
        canvas.text(
            x1,
            l.pills_y,
            &pill_period.pill(),
            if active { theme::ORANGE } else { theme::MUTED },
            active,
        );
    }
    canvas.right_text(l.right, l.pills_y, "g switch", theme::MUTED, false);

    if let (Some(current), Some(previous)) = (
        series.last(),
        series.len().checked_sub(2).and_then(|i| series.get(i)),
    ) {
        let color = delta_color(current.tokens, previous.tokens);
        let percent = signed_percent(current.tokens, previous.tokens);
        let tokens = signed_int_delta(current.tokens, previous.tokens);
        let usd = signed_usd_delta(current.usd_micros, previous.usd_micros);
        let mut x = l.left;
        x = canvas.text(x, l.delta_y, "Δ ", theme::MUTED, false);
        x = canvas.text(x, l.delta_y, &percent, color, true);
        x = canvas.text(x, l.delta_y, " · ", theme::MUTED, false);
        x = canvas.text(x, l.delta_y, &tokens, color, true);
        x = canvas.text(x, l.delta_y, " tokens · ", theme::MUTED, false);
        x = canvas.text(x, l.delta_y, &usd, color, true);
        x = canvas.text(x, l.delta_y, " USD · ", theme::MUTED, false);
        let versus = format!("vs previous {} {}", period.unit(), previous.detail);
        canvas.text_limit(
            x,
            l.delta_y,
            (l.right - x + 1).max(1),
            &versus,
            theme::MUTED,
            false,
        );
    } else {
        canvas.text_limit(
            l.left,
            l.delta_y,
            content_width,
            "Δ collect at least two periods to compare.",
            theme::MUTED,
            false,
        );
    }
}

fn draw_main(
    canvas: &mut Canvas,
    view: &View<'_>,
    l: &TrendsLayout,
    shown: &[TrendBucket],
    start: usize,
    content_width: i32,
) {
    let period = view.state.trend_period;
    let chart_top = l.main_chart_top;
    let labels_y = l.main_sep - 1;
    let chart_height = (labels_y - chart_top).max(0);

    let title = format!(
        "TOKEN BURN · {} · {}",
        period.label().to_uppercase(),
        super::count_label(u64::try_from(shown.len()).unwrap_or(0), "period", "periods")
    );
    canvas.text_limit(
        l.left,
        l.main_top,
        content_width,
        &title,
        theme::ORANGE,
        true,
    );
    if content_width >= 90 {
        if let Some(peak) = shown.iter().max_by_key(|bucket| bucket.tokens) {
            let peak_label = format!("PEAK {} · {}", peak.label, format_int(peak.tokens));
            canvas.right_text(l.right, l.main_top, &peak_label, theme::AMBER, false);
        }
    }

    let values: Vec<u64> = shown.iter().map(|bucket| bucket.tokens).collect();
    let max = values.iter().copied().max().unwrap_or(0);
    let selected = view
        .state
        .trend_selection
        .and_then(|absolute| absolute.checked_sub(start))
        .filter(|local| *local < shown.len());

    if chart_height > 0 {
        charts::column_bands(
            canvas,
            l.left,
            chart_top,
            content_width,
            chart_height,
            shown.len(),
            theme::BAND,
        );
        draw_moving_average(
            canvas,
            l.left,
            chart_top,
            content_width,
            chart_height,
            &values,
        );
        let (slot, _) = charts::slot_for(content_width, shown.len());
        let bar_cap = (slot - 1).clamp(1, 10);
        charts::vertical_bars_tinted(
            canvas,
            l.left,
            chart_top,
            content_width,
            chart_height,
            &values,
            theme::AMBER,
            selected,
            theme::ORANGE,
            bar_cap,
        );
        let average = average_tokens(shown);
        let label = format!("Avg: {}", format_int(average));
        charts::average_line(
            canvas,
            l.left,
            chart_top,
            content_width,
            chart_height,
            average,
            max,
            theme::AMBER_DIM,
            theme::ORANGE,
            &label,
        );
    }

    let labels: Vec<String> = shown.iter().map(|bucket| bucket.label.clone()).collect();
    charts::bar_labels(
        canvas,
        l.left,
        labels_y.max(chart_top),
        content_width,
        &labels,
        theme::FAINT,
    );
}

/// Faint shaded area under the trailing moving average so spikes above and
/// dips below the baseline are immediately obvious.
fn draw_moving_average(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    values: &[u64],
) {
    if values.is_empty() || height <= 0 || width <= 0 {
        return;
    }
    let max = values.iter().copied().max().unwrap_or(0);
    if max == 0 {
        return;
    }
    let (slot, offset) = charts::slot_for(width, values.len());
    let baseline = y + height - 1;
    let height_u = u128::try_from(height).unwrap_or(1);
    let max_u = u128::from(max);
    for (index, _) in values.iter().enumerate() {
        let start = index.saturating_sub(2);
        let window = &values[start..=index];
        let sum: u128 = window.iter().map(|value| u128::from(*value)).sum();
        let moving = sum / u128::try_from(window.len()).unwrap_or(1);
        let level = (moving * height_u * 8 + max_u / 2) / max_u;
        let rows = i32::try_from(level / 8).unwrap_or(0).clamp(0, height);
        let top = (baseline - rows).max(y);
        let column = x + offset + i32::try_from(index).unwrap_or(0) * slot;
        for row in (top + 1)..=baseline {
            for dot in 0..slot {
                canvas.put_on_background(column + dot, row, '░', theme::AMBER_FAINT, false);
            }
        }
    }
}

fn draw_cumulative(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    shown: &[TrendBucket],
) {
    canvas.text_limit(x, y, width, "CUMULATIVE TRAJECTORY", theme::ORANGE, true);
    if height < 2 || width <= 0 {
        return;
    }

    let mut running_tokens = 0u64;
    let token_values: Vec<u64> = shown
        .iter()
        .map(|bucket| {
            running_tokens = running_tokens.saturating_add(bucket.tokens);
            running_tokens
        })
        .collect();
    let mut running_usd = 0u64;
    let usd_values: Vec<u64> = shown
        .iter()
        .map(|bucket| {
            running_usd = running_usd.saturating_add(bucket.usd_micros);
            running_usd
        })
        .collect();
    let final_tokens = token_values.last().copied().unwrap_or(0);
    let final_usd = usd_values.last().copied().unwrap_or(0);

    if height < 5 {
        if height >= 3 {
            canvas.text_limit(
                x,
                y + 1,
                width,
                &format!(
                    "TOKENS {} · USD {}",
                    format_int(final_tokens),
                    format_usd_micros(final_usd)
                ),
                theme::MUTED,
                false,
            );
            let curve_y = y + 2;
            let curve_height = (y + height - curve_y).max(1);
            charts::braille_curve(
                canvas,
                x,
                curve_y,
                width,
                curve_height,
                &token_values,
                theme::AMBER,
            );
        }
        return;
    }

    let curves_height = ((height - 3) / 2).max(1);
    let token_label_y = y + 1;
    let token_curve_y = y + 2;
    let usd_label_y = token_curve_y + curves_height;
    let usd_curve_y = usd_label_y + 1;

    canvas.text_limit(
        x,
        token_label_y,
        width,
        &format!("TOKENS {}", format_int(final_tokens)),
        theme::AMBER,
        false,
    );
    charts::braille_curve(
        canvas,
        x,
        token_curve_y,
        width,
        curves_height,
        &token_values,
        theme::AMBER,
    );
    charts::trendline(
        canvas,
        x,
        token_curve_y,
        width,
        curves_height,
        &token_values,
        theme::AMBER_FAINT,
    );

    if usd_curve_y < y + height {
        canvas.text_limit(
            x,
            usd_label_y,
            width,
            &format!("USD {}", format_usd_micros(final_usd)),
            theme::ORANGE,
            false,
        );
        charts::braille_curve(
            canvas,
            x,
            usd_curve_y,
            width,
            (y + height - usd_curve_y).max(1),
            &usd_values,
            theme::ORANGE,
        );
        charts::trendline(
            canvas,
            x,
            usd_curve_y,
            width,
            (y + height - usd_curve_y).max(1),
            &usd_values,
            theme::AMBER_FAINT,
        );
    }
}

fn draw_intraday(canvas: &mut Canvas, x: i32, y: i32, width: i32, height: i32, summary: &Summary) {
    canvas.text_limit(x, y, width, "24-HOUR INTRADAY PROFILE", theme::ORANGE, true);
    if height < 3 || width <= 0 {
        return;
    }
    canvas.text_limit(
        x,
        y + 1,
        width,
        "token intensity · 12 AM to 11 PM",
        theme::MUTED,
        false,
    );

    let chart_top = y + 2;
    let label_y = y + height - 1;
    let chart_height = (label_y - chart_top).max(0);
    let values: Vec<u64> = summary
        .by_hour
        .iter()
        .map(|hour| hour.totals.tokens.total())
        .collect();

    if chart_height > 0 {
        charts::vertical_bars(
            canvas,
            x,
            chart_top,
            width,
            chart_height,
            &values,
            theme::ORANGE,
        );
    }

    canvas.text(x, label_y, "12 AM", theme::FAINT, false);
    let middle = x + width / 2 - 2;
    if middle > x + 6 && middle + 5 < x + width - 6 {
        canvas.text(middle, label_y, "12 PM", theme::FAINT, false);
    }
    canvas.right_text(x + width - 1, label_y, "11 PM", theme::FAINT, false);
}

fn draw_detail(
    canvas: &mut Canvas,
    view: &View<'_>,
    l: &TrendsLayout,
    series: &[TrendBucket],
    average: u64,
) {
    let content_width = l.right - l.left + 1;
    let selection = view
        .state
        .trend_selection
        .and_then(|absolute| series.get(absolute));
    let (line, color, bold) = match selection {
        Some(bucket) => {
            let versus = signed_percent(bucket.tokens, average);
            let line = format!(
                "INSPECT · {} · {} tokens · {} · {} vs Avg.",
                bucket.detail,
                format_int(bucket.tokens),
                format_usd_micros(bucket.usd_micros),
                versus
            );
            (line, theme::ORANGE, true)
        }
        None => (
            if content_width >= 82 {
                "Click a bar to inspect exact period tokens, USD spend, and % vs Avg. · g switches period."
            } else {
                "Click a bar to inspect exact tokens, USD, and % vs Avg."
            }
            .to_string(),
            theme::MUTED,
            false,
        ),
    };
    canvas.text_limit(l.left, l.detail_y, content_width, &line, color, bold);
}

/// Map a mouse cell to a period pill or bar bucket.
pub fn hit_test(
    width: i32,
    bottom: i32,
    x: i32,
    y: i32,
    summary: &Summary,
    period: TrendPeriod,
) -> Option<TrendsHit> {
    if width < 68 || bottom < 12 {
        return None;
    }
    let l = layout(width, bottom);
    if y == l.pills_y {
        for (pill_period, x1, x2) in pill_rects(l.left) {
            if x >= x1 && x <= x2 {
                return Some(TrendsHit::Period(pill_period));
            }
        }
    }
    if y >= l.main_chart_top && y <= l.main_sep {
        let series = buckets(summary, period);
        if series.is_empty() {
            return None;
        }
        let content_width = (l.right - l.left + 1).max(1);
        let count = visible_count(content_width, series.len());
        let start = series.len() - count;
        let local = charts::index_at(content_width, count, x - l.left)?;
        return Some(TrendsHit::Bucket(start + local));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::{CostTotals, TokenCounts, UsageTotals};
    use crate::core::time_window::{AppState, TimeWindow};
    use crate::dataset::store::{DayUsage, HourUsage};

    fn day(date: &str, input: u64, api_micros: u64) -> DayUsage {
        DayUsage {
            date: date.to_string(),
            totals: UsageTotals {
                tokens: TokenCounts {
                    input,
                    ..TokenCounts::default()
                },
                messages: 2,
                tool_calls: 1,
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
            day("2025-11-30", 100, 1_000_000),
            day("2025-12-01", 200, 2_000_000),
            day("2026-12-10", 1_220_000_000, 1_000_000),
            day("2026-12-11", 1_500_000_000, 3_000_000),
            day("2026-12-12", 2_000_000_000, 12_000_000),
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
            by_hour: (0u8..24)
                .map(|hour| HourUsage {
                    hour,
                    totals: if hour == 12 {
                        UsageTotals {
                            tokens: TokenCounts {
                                input: 2_000_000_000,
                                ..TokenCounts::default()
                            },
                            ..UsageTotals::default()
                        }
                    } else {
                        UsageTotals::default()
                    },
                    cost: CostTotals::default(),
                    top_model: String::new(),
                })
                .collect(),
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
    fn buckets_aggregate_days_months_and_years() {
        let summary = sample_summary();
        let days = buckets(&summary, TrendPeriod::Days);
        assert_eq!(days.first().unwrap().key, "2025-11-30");
        assert_eq!(days.last().unwrap().key, "2026-12-12");
        assert_eq!(days.last().unwrap().tokens, 2_000_000_000);
        let december_11 = days
            .iter()
            .find(|bucket| bucket.key == "2026-12-11")
            .expect("active day bucket");
        assert_eq!(december_11.tokens, 1_500_000_000);
        // Calendar gaps are materialised as exact zero buckets.
        let gap = days
            .iter()
            .find(|bucket| bucket.key == "2026-12-09")
            .expect("gap bucket");
        assert_eq!(gap.tokens, 0);

        let months = buckets(&summary, TrendPeriod::Months);
        assert_eq!(months.len(), 14);
        assert_eq!(months.first().unwrap().key, "2025-11");
        assert_eq!(months.last().unwrap().key, "2026-12");
        assert_eq!(
            months.last().unwrap().tokens,
            1_220_000_000 + 1_500_000_000 + 2_000_000_000
        );
        assert_eq!(months.last().unwrap().label, "Dec");

        let years = buckets(&summary, TrendPeriod::Years);
        assert_eq!(years.len(), 2);
        assert_eq!(years[0].key, "2025");
        assert_eq!(years[1].key, "2026");
        assert_eq!(years[1].tokens, 4_720_000_000);
    }

    #[test]
    fn deltas_carry_signs_and_commas() {
        assert_eq!(signed_percent(2_000, 1_000), "+100.0%");
        assert_eq!(signed_percent(500, 1_000), "-50.0%");
        assert_eq!(signed_percent(0, 0), "0.0%");
        assert_eq!(signed_percent(10, 0), "new");
        assert_eq!(signed_percent(4_720_000_000, 300), "+1,573,333,233.3%");
        assert_eq!(signed_int_delta(142_890_120, 0), "+142,890,120");
        assert_eq!(signed_int_delta(0, 142_890_120), "-142,890,120");
        assert_eq!(signed_usd_delta(12_400_000, 0), "+$12.40");
        assert_eq!(signed_usd_delta(0, 12_400_000), "-$12.40");
    }

    #[test]
    fn pills_are_reachable_and_switch_periods() {
        let rects = pill_rects(3);
        assert_eq!(rects.len(), 3);
        assert_eq!(rects[0].0, TrendPeriod::Days);
        assert_eq!(rects[0].1, 3);
        assert_eq!(rects[1].0, TrendPeriod::Months);
        assert_eq!(rects[2].0, TrendPeriod::Years);
    }

    #[test]
    fn hit_testing_finds_buckets_and_pills() {
        let summary = sample_summary();
        let width = 130;
        let bottom = 36;
        let l = layout(width, bottom);

        let hit = hit_test(
            width,
            bottom,
            l.left,
            l.pills_y,
            &summary,
            TrendPeriod::Days,
        );
        assert_eq!(hit, Some(TrendsHit::Period(TrendPeriod::Days)));
        let hit = hit_test(
            width,
            bottom,
            l.left + 11,
            l.pills_y,
            &summary,
            TrendPeriod::Days,
        );
        assert_eq!(hit, Some(TrendsHit::Period(TrendPeriod::Months)));

        let bucket = hit_test(
            width,
            bottom,
            l.left + 2,
            l.main_chart_top + 1,
            &summary,
            TrendPeriod::Days,
        );
        match bucket {
            Some(TrendsHit::Bucket(index)) => {
                let series = buckets(&summary, TrendPeriod::Days);
                assert!(index < series.len());
            }
            other => panic!("expected bucket hit, got {other:?}"),
        }
    }

    #[test]
    fn rightmost_bar_click_selects_the_latest_period() {
        let summary = sample_summary();
        let width = 130;
        let bottom = 36;
        let l = layout(width, bottom);
        let series = buckets(&summary, TrendPeriod::Days);
        let content_width = l.right - l.left + 1;
        let count = visible_count(content_width, series.len());
        let start = series.len() - count;
        let (slot, offset) = charts::slot_for(content_width, count);
        let last = i32::try_from(count).unwrap_or(1) - 1;
        let bar_width = (slot - 1).clamp(1, 10);
        let x = l.left + offset + last * slot + bar_width / 2;
        let hit = hit_test(
            width,
            bottom,
            x,
            l.main_chart_top + 1,
            &summary,
            TrendPeriod::Days,
        );
        assert_eq!(hit, Some(TrendsHit::Bucket(start + count - 1)));
        assert_eq!(series[start + count - 1].key, "2026-12-12");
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

    fn render(state: &AppState, width: u16, height: u16) -> (String, String) {
        let summary = sample_summary();
        let view = view_for(&summary, state);
        let mut canvas = Canvas::new(width, height);
        draw(&mut canvas, &view, i32::from(width), i32::from(height) - 4);
        (canvas.to_plain(), canvas.to_ansi())
    }

    fn render_frame(state: &AppState, width: u16, height: u16) -> String {
        let summary = sample_summary();
        let view = view_for(&summary, state);
        let mut canvas = Canvas::new(width, height);
        crate::ui::render::draw(&mut canvas, &view);
        canvas.to_plain()
    }

    #[test]
    fn trends_render_pills_bars_average_and_companion_panels() {
        let state = AppState {
            tab: crate::core::time_window::Tab::Trends,
            ..AppState::default()
        };
        let (plain, ansi) = render(&state, 130, 40);
        assert!(
            plain.contains("TRENDS · period over period · DAYS"),
            "{plain}"
        );
        assert!(plain.contains("[ Days ]"), "{plain}");
        assert!(plain.contains("[ Months ]"), "{plain}");
        assert!(plain.contains("[ Years ]"), "{plain}");
        assert!(plain.contains("Δ +"), "missing period delta:\n{plain}");
        assert!(plain.contains("tokens"), "{plain}");
        assert!(plain.contains("Avg: "), "missing average line:\n{plain}");
        assert!(plain.contains('┄'), "missing dashed average rule:\n{plain}");
        assert!(plain.contains('░'), "missing shaded average area:\n{plain}");
        assert!(plain.contains('█'), "missing amber bars:\n{plain}");
        assert!(plain.contains("CUMULATIVE TRAJECTORY"), "{plain}");
        assert!(plain.contains("24-HOUR INTRADAY PROFILE"), "{plain}");
        assert!(plain.contains("12 AM"), "{plain}");
        assert!(plain.contains("12 PM"), "{plain}");
        assert!(plain.contains("11 PM"), "{plain}");
        assert!(!plain.contains('?'), "unsafe glyph:\n{plain}");

        // Warm amber bars and the alternating band background reach ANSI.
        assert!(ansi.contains("\x1b[38;2;245;158;11m"), "missing amber");
        assert!(ansi.contains("\x1b[38;2;251;146;60m"), "missing orange");
        assert!(
            ansi.contains("\x1b[48;2;11;14;20m"),
            "missing column band background"
        );
        assert!(
            ansi.contains("\x1b[48;2;5;5;8m"),
            "missing pitch-black background"
        );
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!(
                "band_bg={} amber_fg={} orange_fg={} black_bg={}",
                ansi.matches("\x1b[48;2;11;14;20m").count(),
                ansi.matches("\x1b[38;2;245;158;11m").count(),
                ansi.matches("\x1b[38;2;251;146;60m").count(),
                ansi.matches("\x1b[48;2;5;5;8m").count(),
            );
        }
    }

    #[test]
    fn clicking_a_bar_fills_the_exact_detail_strip() {
        let series = buckets(&sample_summary(), TrendPeriod::Days);
        let last = series.len() - 1;
        let state = AppState {
            tab: crate::core::time_window::Tab::Trends,
            trend_selection: Some(last),
            ..AppState::default()
        };
        let (plain, _) = render(&state, 130, 40);
        assert!(plain.contains("INSPECT · 2026-12-12"), "{plain}");
        assert!(plain.contains("2,000,000,000 tokens"), "{plain}");
        assert!(plain.contains("$12.00"), "{plain}");
        assert!(plain.contains("vs Avg."), "{plain}");
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("{plain}");
        }
    }

    #[test]
    fn months_and_years_switch_the_axis_and_delta_caption() {
        let months = AppState {
            tab: crate::core::time_window::Tab::Trends,
            trend_period: TrendPeriod::Months,
            ..AppState::default()
        };
        let (plain, _) = render(&months, 130, 40);
        assert!(
            plain.contains("TRENDS · period over period · MONTHS"),
            "{plain}"
        );
        assert!(plain.contains("vs previous month 2026-11"), "{plain}");
        assert!(plain.contains("Dec"), "{plain}");

        let years = AppState {
            tab: crate::core::time_window::Tab::Trends,
            trend_period: TrendPeriod::Years,
            ..AppState::default()
        };
        let (plain, _) = render(&years, 130, 40);
        assert!(
            plain.contains("TRENDS · period over period · YEARS"),
            "{plain}"
        );
        assert!(plain.contains("vs previous year 2025"), "{plain}");
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("=== YEARS ===\n{plain}");
        }
    }

    #[test]
    fn trends_fit_the_smallest_supported_terminal() {
        let state = AppState {
            tab: crate::core::time_window::Tab::Trends,
            ..AppState::default()
        };
        let (plain, _) = render(&state, 68, 16);
        assert!(!plain.contains('?'), "{plain}");
        let framed = render_frame(&state, 68, 16);
        let rows: Vec<&str> = framed.lines().collect();
        assert!(rows[0].starts_with('┌'));
        assert!(rows[rows.len() - 1].starts_with('└'));
        for row in &rows {
            assert!(
                matches!(row.chars().last(), Some('┐' | '│' | '┤' | '┘')),
                "right border broken: {row}"
            );
        }
    }
}
