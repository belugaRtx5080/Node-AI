//! Reusable ice-blue chart widgets shared by every dashboard tab.
//!
//! All widgets draw into the joined-border [`Canvas`], never allocate their own
//! frame, and remain exact: bar lengths are proportional while every textual
//! counter keeps its full comma-separated value.

use std::collections::BTreeMap;

use chrono::{Datelike, Duration, NaiveDate};
use crossterm::style::Color;

use crate::core::metrics::{format_int, format_percent};
use crate::ui::canvas::Canvas;
use crate::ui::theme;

/// Five-step ice-blue intensity ramp used by the contribution heatmap.
pub const HEAT_LEVELS: [Color; 5] = [
    theme::HEAT_1,
    theme::HEAT_2,
    theme::HEAT_3,
    theme::HEAT_4,
    theme::HEAT_5,
];

/// Partial block glyphs used to smooth vertical bar tops (1/8 through 7/8).
const PARTIALS: [char; 8] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇'];

/// Width in cells of the day labels on the left of the heatmap.
const HEAT_LABEL_WIDTH: i32 = 4;

/// Draw a GitHub-style 7-row (Mon-Sun) contribution heatmap and return the
/// number of rows used. Each column is one week; `weeks` is clamped to the
/// available width so the grid always fits without wrapping.
pub fn contribution_heatmap(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    days: &[(NaiveDate, u64)],
    weeks: i32,
    today: NaiveDate,
) -> i32 {
    let columns = ((width - HEAT_LABEL_WIDTH - 1) / 2).clamp(1, 52);
    let weeks = weeks.clamp(1, columns);
    let grid_x = x + HEAT_LABEL_WIDTH;

    let mut values: BTreeMap<NaiveDate, u64> = BTreeMap::new();
    for (date, value) in days {
        values.insert(*date, *value);
    }

    // The last column is the current week (Monday-Sunday); earlier columns walk
    // back one week at a time so labels stay truthful and today is always shown.
    let last_monday = today - Duration::days(i64::from(today.weekday().num_days_from_monday()));
    let start = last_monday - Duration::days(i64::from(weeks - 1) * 7);

    let max = values.values().copied().max().unwrap_or(0);

    // Day labels on the left.
    for (row, label) in [(0usize, "Mon"), (2, "Wed"), (4, "Fri")] {
        canvas.text(x, y + row as i32, label, theme::MUTED, false);
    }

    for column in 0..weeks {
        for row in 0..7i64 {
            let date = start + Duration::days(i64::from(column) * 7 + row);
            if date > today {
                continue;
            }
            let value = values.get(&date).copied().unwrap_or(0);
            let color = heat_color(value, max);
            canvas.put(grid_x + column * 2, y + row as i32, '▪', color, false);
        }
    }

    7
}

fn heat_color(value: u64, max: u64) -> Color {
    if value == 0 || max == 0 {
        return theme::HEAT_0;
    }
    let level = ((u128::from(value) * 5 + u128::from(max) - 1) / u128::from(max)).clamp(1, 5);
    HEAT_LEVELS[usize::try_from(level - 1).unwrap_or(0)]
}

/// Draw the `Less ▪ ▪ ▪ ▪ ▪ More` legend ending at `x_end`. Returns its width.
pub fn heat_legend(canvas: &mut Canvas, x_end: i32, y: i32) -> i32 {
    let total = 4 + 1 + 5 * 2 - 1 + 1 + 4;
    let mut x = x_end - total;
    x = canvas.text(x, y, "Less", theme::MUTED, false);
    x += 1;
    for level in HEAT_LEVELS {
        canvas.put(x, y, '▪', level, false);
        x += 2;
    }
    x += 1;
    canvas.text(x, y, "More", theme::MUTED, false);
    total
}

/// Horizontal cached-versus-fresh input token bar plus an exact legend.
/// Returns the number of rows used (always 2).
pub fn cache_share_bar(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    cached: u64,
    fresh: u64,
) -> i32 {
    let width = width.max(1);
    let total = cached.saturating_add(fresh);
    if total == 0 {
        for index in 0..width {
            canvas.put(x + index, y, '░', theme::FAINT, false);
        }
    } else {
        let filled = i32::try_from(
            (u128::from(cached) * u128::try_from(width).unwrap_or(1) + u128::from(total) / 2)
                / u128::from(total),
        )
        .unwrap_or(width)
        .clamp(0, width);
        for index in 0..width {
            if index < filled {
                canvas.put(x + index, y, '█', theme::HEAT_3, false);
            } else {
                canvas.put(x + index, y, '▓', theme::HEAT_1, false);
            }
        }
    }

    let percent = format_percent(cached, total);
    let mut cursor = x;
    cursor = canvas.text(cursor, y + 1, "cached ", theme::ICE, false);
    cursor = canvas.text(cursor, y + 1, &format_int(cached), theme::TEXT, false);
    cursor = canvas.text(cursor, y + 1, "  fresh ", theme::MUTED, false);
    cursor = canvas.text(cursor, y + 1, &format_int(fresh), theme::TEXT, false);
    cursor = canvas.text(cursor, y + 1, "  hit ", theme::MUTED, false);
    canvas.text(cursor, y + 1, &percent, theme::ICE, true);
    2
}

/// Slot geometry shared by bars and their labels.
fn slot_geometry(width: i32, count: usize) -> (i32, i32) {
    if count == 0 || width <= 0 {
        return (1, 0);
    }
    let count_i32 = i32::try_from(count).unwrap_or(i32::MAX);
    let slot = (width / count_i32).max(1);
    let used = slot.saturating_mul(count_i32);
    (slot, (width - used).max(0) / 2)
}

/// Block bar chart. Bars grow from the bottom of the `height`-row band and use
/// partial blocks for a smooth profile. Returns the height used.
pub fn vertical_bars(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    values: &[u64],
    color: Color,
) -> i32 {
    vertical_bars_highlight(canvas, x, y, width, height, values, color, None)
}

/// Block bar chart with one highlighted bucket drawn in ice blue.
#[allow(clippy::too_many_arguments)]
pub fn vertical_bars_highlight(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    values: &[u64],
    color: Color,
    highlight: Option<usize>,
) -> i32 {
    vertical_bars_tinted(
        canvas,
        x,
        y,
        width,
        height,
        values,
        color,
        highlight,
        theme::ICE,
        4,
    )
}

/// Block bar chart with a caller-chosen highlight color and maximum bar width.
/// The trends tab uses it to draw thick amber columns when only a few periods
/// are visible (for example monthly or yearly granularity).
#[allow(clippy::too_many_arguments)]
pub fn vertical_bars_tinted(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    values: &[u64],
    color: Color,
    highlight: Option<usize>,
    highlight_color: Color,
    max_bar_width: i32,
) -> i32 {
    if height <= 0 || values.is_empty() || width <= 0 {
        return 0;
    }
    let height = height.max(1);
    let max = values.iter().copied().max().unwrap_or(0);
    let (slot, offset) = slot_geometry(width, values.len());
    let bar_width = (slot - 1).clamp(1, max_bar_width.max(1));
    let start_x = x + offset;
    let baseline = y + height - 1;

    for (index, value) in values.iter().copied().enumerate() {
        let column = start_x + i32::try_from(index).unwrap_or(0) * slot;
        if column >= x + width {
            break;
        }
        let bar_color = if highlight == Some(index) {
            highlight_color
        } else {
            color
        };
        if max == 0 || value == 0 {
            for offset in 0..bar_width {
                canvas.put_on_background(
                    column + offset,
                    baseline,
                    if highlight == Some(index) {
                        '▪'
                    } else {
                        '·'
                    },
                    if highlight == Some(index) {
                        highlight_color
                    } else {
                        theme::FAINT
                    },
                    false,
                );
            }
            continue;
        }
        let eighths = (u128::from(value) * u128::try_from(height).unwrap_or(1) * 8
            + u128::from(max) / 2)
            / u128::from(max);
        let full = i32::try_from(eighths / 8)
            .unwrap_or(height)
            .clamp(0, height);
        let fraction = usize::try_from(eighths % 8).unwrap_or(0);
        for offset in 0..bar_width {
            for level in 0..full {
                canvas.put_on_background(column + offset, baseline - level, '█', bar_color, false);
            }
            if full < height && fraction > 0 {
                canvas.put_on_background(
                    column + offset,
                    baseline - full,
                    PARTIALS[fraction],
                    bar_color,
                    false,
                );
            }
        }
    }
    height
}

/// Map a cell inside a bar band to its bucket index. Mirrors the slot geometry
/// used by [`vertical_bars`] so click hit-testing matches the drawing exactly.
pub fn index_at(width: i32, count: usize, x: i32) -> Option<usize> {
    if count == 0 || width <= 0 || x < 0 {
        return None;
    }
    let (slot, offset) = slot_geometry(width, count);
    if slot <= 0 || x < offset {
        return None;
    }
    let index = usize::try_from((x - offset) / slot).ok()?;
    if index < count {
        Some(index)
    } else {
        None
    }
}

/// Draw labels beneath a bar band, sampling every 1st, 2nd, or 4th label so
/// text never collides. Returns the rows used (0 or 1).
pub fn bar_labels(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    labels: &[String],
    color: Color,
) -> i32 {
    if labels.is_empty() || width <= 0 {
        return 0;
    }
    let (slot, offset) = slot_geometry(width, labels.len());
    if slot < 3 {
        return 0;
    }
    let step = if slot >= 6 {
        1
    } else if slot >= 4 {
        2
    } else {
        4
    };
    let start_x = x + offset;
    for (index, label) in labels.iter().enumerate() {
        if index % step != 0 {
            continue;
        }
        let column = start_x + i32::try_from(index).unwrap_or(0) * slot;
        let remaining = (x + width - column).max(1);
        let available = (slot * i32::try_from(step).unwrap_or(1) - 1)
            .min(remaining)
            .max(1);
        let text: String = label
            .chars()
            .take(usize::try_from(available).unwrap_or(1))
            .collect();
        canvas.text(column, y, &text, color, false);
    }
    1
}

/// Braille time-series sparkline. Two samples and four levels per cell. Short
/// series are stretched across the full width so a handful of days still reads
/// as a proper trend line.
pub fn sparkline(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    values: &[u64],
    color: Color,
) -> i32 {
    if width <= 0 || values.is_empty() {
        return 0;
    }
    let capacity = usize::try_from(width).unwrap_or(0) * 2;
    let samples: Vec<u64> = if capacity == 0 {
        Vec::new()
    } else if values.len() >= capacity {
        (0..capacity)
            .map(|index| {
                let start = index * values.len() / capacity;
                let end = ((index + 1) * values.len() / capacity).max(start + 1);
                values[start..end.min(values.len())]
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or(0)
            })
            .collect()
    } else if values.len() == 1 {
        vec![values[0]; capacity]
    } else {
        (0..capacity)
            .map(|index| {
                let position = index * (values.len() - 1) / (capacity - 1);
                values[position]
            })
            .collect()
    };

    let max = samples.iter().copied().max().unwrap_or(0);
    let mut cells = vec![0u16; usize::try_from(width).unwrap_or(0)];

    if max > 0 {
        for (index, value) in samples.iter().copied().enumerate() {
            let column = index / 2;
            if column >= cells.len() {
                break;
            }
            let level = (u128::from(value) * 3 / u128::from(max)).min(3) as usize;
            let row = 3 - level;
            let bit = if index % 2 == 0 {
                [0x01u16, 0x02, 0x04, 0x40][row]
            } else {
                [0x08u16, 0x10, 0x20, 0x80][row]
            };
            cells[column] |= bit;
        }
    }

    for (index, bits) in cells.iter().enumerate() {
        let ch = char::from_u32(0x2800 + u32::from(*bits)).unwrap_or(' ');
        let shade = if *bits == 0 { theme::FAINT } else { color };
        canvas.put(x + i32::try_from(index).unwrap_or(0), y, ch, shade, false);
    }
    1
}

/// Proportional horizontal bar with a faint remainder track.
pub fn horizontal_bar(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    value: u64,
    max: u64,
    color: Color,
) {
    if width <= 0 {
        return;
    }
    let filled = if max == 0 {
        0
    } else {
        i32::try_from(
            (u128::from(value) * u128::try_from(width).unwrap_or(1) + u128::from(max) / 2)
                / u128::from(max),
        )
        .unwrap_or(width)
        .clamp(0, width)
    };
    for index in 0..width {
        let (ch, fg) = if index < filled {
            ('█', color)
        } else {
            ('·', theme::FAINT)
        };
        canvas.put(x + index, y, ch, fg, false);
    }
}

/// `2026-12-12` becomes `12-12` for dense axis labels.
pub fn short_date(date: &str) -> String {
    if date.len() >= 10 {
        date[5..10].to_string()
    } else {
        date.to_string()
    }
}

/// Slot geometry (slot width and centred offset) shared with the bar and
/// hit-testing helpers. Exposed so the trends chart can paint alternating
/// background bands that line up exactly with the bars.
pub fn slot_for(width: i32, count: usize) -> (i32, i32) {
    slot_geometry(width, count)
}

/// Paint alternating dark vertical column bands behind a bar chart. The first
/// band starts at bucket zero so the band index stays stable across redraws.
pub fn column_bands(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    count: usize,
    bg: Color,
) {
    if height <= 0 || width <= 0 || count == 0 {
        return;
    }
    let (slot, offset) = slot_geometry(width, count);
    let mut index = 0usize;
    while index < count {
        let column = x + offset + i32::try_from(index).unwrap_or(0) * slot;
        if column >= x + width {
            break;
        }
        let band_width = slot.min(x + width - column).max(1);
        canvas.fill_bg(column, y, band_width, height, bg);
        index += 2;
    }
}

/// Crisp horizontal dashed `Avg.` reference line with an exact comma-separated
/// label. Returns the row it was drawn on, if any.
#[allow(clippy::too_many_arguments)]
pub fn average_line(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    value: u64,
    max: u64,
    line_color: Color,
    label_color: Color,
    label: &str,
) -> Option<i32> {
    if height <= 0 || width <= 0 {
        return None;
    }
    let height_u = u128::try_from(height).unwrap_or(1);
    let level = if max == 0 {
        0
    } else {
        (u128::from(value) * height_u * 8 + u128::from(max) / 2) / u128::from(max)
    };
    let row = y + height - 1 - i32::try_from(level / 8).unwrap_or(0).clamp(0, height - 1);
    for column in 0..width {
        canvas.put_on_background(x + column, row, '┄', line_color, false);
    }
    if !label.is_empty() {
        let text = format!("┄┄┄ {label}");
        let available = (width - 1).max(1);
        canvas.text_limit(x + 1, row, available, &text, label_color, true);
    }
    Some(row)
}

/// One braille dot in a multi-row curve grid.
fn set_braille_dot(cells: &mut [u16], width: i32, x_dot: usize, y_dot: usize, dots_y: usize) {
    if y_dot >= dots_y {
        return;
    }
    let cell_x = x_dot / 2;
    let cell_y = y_dot / 4;
    let index = cell_y * usize::try_from(width).unwrap_or(0) + cell_x;
    if index >= cells.len() {
        return;
    }
    let bit = if x_dot.is_multiple_of(2) {
        [0x01u16, 0x02, 0x04, 0x40][y_dot % 4]
    } else {
        [0x08u16, 0x10, 0x20, 0x80][y_dot % 4]
    };
    cells[index] |= bit;
}

/// Smooth continuous Braille curve across a full multi-row panel. Adjacent
/// samples are connected vertically so short series still read as a line.
pub fn braille_curve(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    values: &[u64],
    color: Color,
) -> i32 {
    if width <= 0 || height <= 0 || values.is_empty() {
        return 0;
    }
    let dots_x = usize::try_from(width).unwrap_or(0) * 2;
    let dots_y = usize::try_from(height).unwrap_or(0) * 4;
    if dots_x == 0 || dots_y == 0 {
        return 0;
    }
    let max = values.iter().copied().max().unwrap_or(0);
    let mut cells = vec![0u16; usize::try_from(width * height).unwrap_or(0)];

    if max > 0 {
        let samples: Vec<u64> = (0..dots_x)
            .map(|index| {
                let start = index * values.len() / dots_x;
                let end = (((index + 1) * values.len()) / dots_x)
                    .max(start + 1)
                    .min(values.len());
                values[start..end].iter().copied().max().unwrap_or(0)
            })
            .collect();
        let mut previous: Option<usize> = None;
        for (x_dot, value) in samples.iter().copied().enumerate() {
            let level = ((u128::from(value) * u128::try_from(dots_y - 1).unwrap_or(1)
                + u128::from(max) / 2)
                / u128::from(max))
            .min(u128::try_from(dots_y - 1).unwrap_or(1));
            let row = (dots_y - 1) - usize::try_from(level).unwrap_or(0);
            match previous {
                Some(previous_row) => {
                    let (from, to) = if previous_row <= row {
                        (previous_row, row)
                    } else {
                        (row, previous_row)
                    };
                    for dot in from..=to {
                        set_braille_dot(&mut cells, width, x_dot, dot, dots_y);
                    }
                }
                None => set_braille_dot(&mut cells, width, x_dot, row, dots_y),
            }
            previous = Some(row);
        }
    }

    let inner_width = usize::try_from(width).unwrap_or(0);
    for (index, bits) in cells.iter().enumerate() {
        let ch = char::from_u32(0x2800 + u32::from(*bits)).unwrap_or(' ');
        let cell_x = x + i32::try_from(index % inner_width).unwrap_or(0);
        let cell_y = y + i32::try_from(index / inner_width).unwrap_or(0);
        let shade = if *bits == 0 { theme::FAINT } else { color };
        canvas.put(cell_x, cell_y, ch, shade, false);
    }
    height
}

/// Catmull-Rom interpolated sample for dot column `x_dot` across `dots_x`
/// sub-columns. `values` are treated as equally spaced control points, so the
/// curve passes exactly through each point while easing between them.
fn catmull_rom_at(values: &[u64], dots_x: usize, x_dot: usize) -> f64 {
    let count = values.len();
    if count == 0 || dots_x == 0 {
        return 0.0;
    }
    if count == 1 || dots_x == 1 {
        return values[0] as f64;
    }
    let span = (count - 1) as f64;
    let progress = x_dot as f64 * span / (dots_x - 1) as f64;
    let index = (progress.floor() as usize).min(count - 2);
    let t = (progress - index as f64).clamp(0.0, 1.0);
    let p0 = values[index.saturating_sub(1)] as f64;
    let p1 = values[index] as f64;
    let p2 = values[index + 1] as f64;
    let p3 = values[(index + 2).min(count - 1)] as f64;
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

/// Smooth continuous Braille curve with a subtle shaded area underneath. The
/// line is colored from a three-step ramp (low to high) and the area fill uses
/// a deep tint of the same hue, so cumulative growth reads as a filled slope
/// instead of a bar chart.
#[allow(clippy::too_many_arguments)]
pub fn braille_area_curve(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    values: &[u64],
    colors: [Color; 3],
    fill: Color,
) -> i32 {
    if width <= 0 || height <= 0 || values.is_empty() {
        return 0;
    }
    let dots_x = usize::try_from(width).unwrap_or(0) * 2;
    let dots_y = usize::try_from(height).unwrap_or(0) * 4;
    if dots_x == 0 || dots_y == 0 {
        return 0;
    }
    let max = values.iter().copied().max().unwrap_or(0);
    let mut cells = vec![0u16; usize::try_from(width * height).unwrap_or(0)];

    // Topmost braille cell occupied by the line in each column, plus the color
    // step for that column.
    let columns = usize::try_from(width).unwrap_or(0);
    let mut top_cell = vec![usize::MAX; columns];
    let mut color_step = vec![0usize; columns];

    if max > 0 {
        let max_unit = u128::try_from(dots_y - 1).unwrap_or(1);
        let mut previous: Option<usize> = None;
        for x_dot in 0..dots_x {
            // Catmull-Rom sampling turns the daily points into a genuinely
            // continuous slope instead of a staircase of flat plateaus.
            let value = catmull_rom_at(values, dots_x, x_dot);
            let scaled = (value * max_unit as f64 / max as f64)
                .round()
                .clamp(0.0, max_unit as f64);
            let level = usize::try_from(scaled as u128).unwrap_or(0);
            let row = (dots_y - 1) - level;
            match previous {
                Some(previous_row) => {
                    let (from, to) = if previous_row <= row {
                        (previous_row, row)
                    } else {
                        (row, previous_row)
                    };
                    for dot in from..=to {
                        set_braille_dot(&mut cells, width, x_dot, dot, dots_y);
                    }
                }
                None => set_braille_dot(&mut cells, width, x_dot, row, dots_y),
            }
            previous = Some(row);

            let column = x_dot / 2;
            if column < columns {
                let cell_row = row / 4;
                top_cell[column] = top_cell[column].min(cell_row);
                let fraction = (value * 3.0 / max as f64).clamp(0.0, 2.0);
                color_step[column] = usize::try_from(fraction.round() as u128).unwrap_or(2);
            }
        }
    }

    // Shade the area beneath the line before drawing the line itself.
    for column in 0..columns {
        let Some(start_row) = top_cell[column].checked_add(1) else {
            continue;
        };
        if top_cell[column] == usize::MAX {
            continue;
        }
        for row in start_row..usize::try_from(height).unwrap_or(0) {
            canvas.put(
                x + i32::try_from(column).unwrap_or(0),
                y + i32::try_from(row).unwrap_or(0),
                '░',
                fill,
                false,
            );
        }
    }

    let inner_width = usize::try_from(width).unwrap_or(0);
    for (index, bits) in cells.iter().enumerate() {
        if *bits == 0 {
            // Leave the shaded area (or the pitch-black canvas) untouched where
            // the line does not pass.
            continue;
        }
        let ch = char::from_u32(0x2800 + u32::from(*bits)).unwrap_or(' ');
        let cell_x = index % inner_width;
        let cell_y = index / inner_width;
        let line_color = colors[color_step[cell_x].min(2)];
        canvas.put(
            x + i32::try_from(cell_x).unwrap_or(0),
            y + i32::try_from(cell_y).unwrap_or(0),
            ch,
            line_color,
            false,
        );
    }
    height
}

/// Map a cell column inside a Braille curve band to its source sample index.
/// Mirrors the resampling used by [`braille_area_curve`] and [`braille_curve`].
pub fn curve_index_at(width: i32, count: usize, x: i32) -> Option<usize> {
    if width <= 0 || count == 0 || x < 0 || x >= width {
        return None;
    }
    let dots_x = usize::try_from(width).unwrap_or(0) * 2;
    if dots_x == 0 {
        return None;
    }
    let dot = usize::try_from(x).unwrap_or(0) * 2;
    let index = dot * count / dots_x;
    Some(index.min(count - 1))
}

pub fn trendline(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    values: &[u64],
    color: Color,
) -> i32 {
    let count = values.len();
    if count < 2 || width <= 0 || height <= 0 {
        return 0;
    }
    let max = values.iter().copied().max().unwrap_or(0);
    if max == 0 {
        return 0;
    }
    let x_mean = (count as f64 - 1.0) / 2.0;
    let y_mean = values.iter().map(|value| *value as f64).sum::<f64>() / count as f64;
    let mut numerator = 0.0f64;
    let mut denominator = 0.0f64;
    for (index, value) in values.iter().copied().enumerate() {
        let dx = index as f64 - x_mean;
        numerator += dx * (value as f64 - y_mean);
        denominator += dx * dx;
    }
    let slope = if denominator == 0.0 {
        0.0
    } else {
        numerator / denominator
    };
    let height_f = height as f64;
    for column in 0..width {
        let t = if width <= 1 {
            0.0
        } else {
            column as f64 / (width as f64 - 1.0)
        };
        let projected = (y_mean + slope * (t * (count as f64 - 1.0) - x_mean)).max(0.0);
        let level = (projected / max as f64 * height_f).floor();
        let row = y + height - 1 - (level as i32).clamp(0, height - 1);
        canvas.put(x + column, row, '·', color, false);
    }
    height
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn heatmap_uses_five_levels_and_fits_seven_rows() {
        let today = date(2026, 12, 12);
        let days: Vec<(NaiveDate, u64)> = (0..40)
            .map(|offset| {
                (
                    today - Duration::days(i64::from(offset)),
                    u64::try_from(offset).unwrap_or(0) * 10,
                )
            })
            .collect();
        let mut canvas = Canvas::new(60, 10);
        let rows = contribution_heatmap(&mut canvas, 2, 1, 50, &days, 8, today);
        assert_eq!(rows, 7);
        let plain = canvas.to_plain();
        assert!(plain.contains('▪'));
        assert!(plain.contains("Mon"));
    }

    #[test]
    fn cache_bar_reports_exact_tokens_and_hit_rate() {
        let mut canvas = Canvas::new(60, 4);
        let rows = cache_share_bar(&mut canvas, 1, 1, 40, 395_807_106, 14_084_927);
        assert_eq!(rows, 2);
        let plain = canvas.to_plain();
        assert!(plain.contains("395,807,106"));
        assert!(plain.contains("14,084,927"));
        assert!(plain.contains("96.6%"));
    }

    #[test]
    fn sparkline_emits_braille_and_bars_scale() {
        let mut canvas = Canvas::new(40, 8);
        sparkline(
            &mut canvas,
            0,
            0,
            20,
            &[0, 1, 2, 4, 8, 16, 32],
            theme::ACCENT,
        );
        let plain = canvas.to_plain();
        assert!(
            plain
                .chars()
                .any(|ch| ('\u{2800}'..='\u{28FF}').contains(&ch)),
            "expected braille sparkline:\n{plain}"
        );

        let mut bars = Canvas::new(40, 8);
        vertical_bars(&mut bars, 0, 2, 30, 4, &[10, 20, 40], theme::ACCENT);
        let bar_plain = bars.to_plain();
        assert!(bar_plain.contains('█'));
    }

    #[test]
    fn heatmap_uses_all_five_ice_blue_levels_in_ansi() {
        fn escape(color: Color) -> String {
            match color {
                Color::Rgb { r, g, b } => format!("\x1b[38;2;{r};{g};{b}m"),
                _ => String::new(),
            }
        }
        let today = date(2026, 12, 12);
        let days: Vec<(NaiveDate, u64)> = (1..=5)
            .map(|offset| {
                (
                    today - Duration::days(i64::from(offset)),
                    u64::try_from(offset).unwrap_or(0),
                )
            })
            .collect();
        let mut canvas = Canvas::new(40, 10);
        contribution_heatmap(&mut canvas, 1, 1, 36, &days, 4, today);
        let ansi = canvas.to_ansi();
        for color in HEAT_LEVELS {
            assert!(
                ansi.contains(&escape(color)),
                "missing heat level {color:?} in ANSI output"
            );
        }
    }

    #[test]
    fn partial_blocks_are_bounded() {
        let mut canvas = Canvas::new(10, 3);
        vertical_bars(&mut canvas, 0, 0, 6, 2, &[1], theme::ACCENT);
        let plain = canvas.to_plain();
        assert!(!plain.contains('?'));
    }
}
