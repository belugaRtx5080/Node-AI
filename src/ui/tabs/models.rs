//! `[2 Models]`: ranked model table with horizontal ice-blue usage bars,
//! exact tokens, cache hit rate, average cost per session, and USD spend.

use crate::core::metrics::{format_int, format_percent, format_usd_micros};
use crate::dataset::store::{Summary, UsageGroup};
use crate::ui::canvas::Canvas;
use crate::ui::charts;
use crate::ui::render::View;
use crate::ui::theme;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Rank,
    Model,
    Usage,
    Tokens,
    Cache,
    PerSession,
    Usd,
}

impl Col {
    fn width(self) -> i32 {
        match self {
            Col::Rank => 4,
            Col::Model => 24,
            Col::Usage => 16,
            Col::Tokens => 14,
            Col::Cache => 8,
            Col::PerSession => 9,
            Col::Usd => 11,
        }
    }

    fn header(self) -> &'static str {
        match self {
            Col::Rank => "#",
            Col::Model => "MODEL",
            Col::Usage => "USAGE",
            Col::Tokens => "TOKENS",
            Col::Cache => "CACHE",
            Col::PerSession => "$/SESS",
            Col::Usd => "USD",
        }
    }
}

fn columns(width: i32) -> Vec<Col> {
    if width >= 104 {
        vec![
            Col::Rank,
            Col::Model,
            Col::Usage,
            Col::Tokens,
            Col::Cache,
            Col::PerSession,
            Col::Usd,
        ]
    } else if width >= 86 {
        vec![
            Col::Rank,
            Col::Model,
            Col::Usage,
            Col::Tokens,
            Col::Cache,
            Col::Usd,
        ]
    } else {
        vec![Col::Rank, Col::Model, Col::Tokens, Col::Usd]
    }
}

pub fn draw(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32) {
    let summary = view.summary;
    let left = 3;
    let right = width - 3;
    let content_width = right - left;

    let models = u64::try_from(summary.by_model.len()).unwrap_or(0);
    let heading = format!(
        "MODELS · {} · {} ranked by tokens",
        view.state.window.description(),
        super::count_label(models, "model", "models")
    );
    canvas.text_limit(left, 3, content_width, &heading, theme::ACCENT, true);

    if summary.by_model.is_empty() {
        canvas.text(
            left,
            5,
            "No model usage recorded in this window.",
            theme::MUTED,
            false,
        );
        return;
    }

    let cols = columns(content_width);
    let fixed: i32 = cols
        .iter()
        .filter(|col| **col != Col::Model)
        .map(|col| col.width())
        .sum();
    let gaps = i32::try_from(cols.len() - 1).unwrap_or(0) * 2;
    let model_width = content_width - fixed - gaps;
    if model_width < 10 {
        canvas.text(
            left,
            5,
            "Not enough width for the model table.",
            theme::MUTED,
            false,
        );
        return;
    }

    // Resolve column spans left to right.
    let mut spans: Vec<(Col, i32, i32)> = Vec::with_capacity(cols.len());
    let mut cursor = left;
    for col in cols {
        let col_width = if col == Col::Model {
            model_width
        } else {
            col.width()
        };
        spans.push((col, cursor, cursor + col_width - 1));
        cursor += col_width + 2;
    }

    let header_y = 4;
    for (col, start, end) in &spans {
        if matches!(col, Col::Rank | Col::Model) {
            canvas.text(*start, header_y, col.header(), theme::MUTED, false);
        } else {
            canvas.right_text(*end, header_y, col.header(), theme::MUTED, false);
        }
    }

    let has_footer = bottom - 6 >= 2;
    let footer_y = bottom;
    let rows_end = if has_footer { bottom - 2 } else { bottom };
    let max_tokens = summary
        .by_model
        .iter()
        .map(|model| model.totals.tokens.total())
        .max()
        .unwrap_or(0);

    let capacity = usize::try_from((rows_end - 6 + 1).max(0)).unwrap_or(0);
    for (index, model) in summary.by_model.iter().take(capacity).enumerate() {
        let y = 6 + i32::try_from(index).unwrap_or(0);
        for (col, start, end) in &spans {
            match col {
                Col::Rank => {
                    let rank = format_int(u64::try_from(index + 1).unwrap_or(u64::MAX));
                    canvas.text(*start, y, &rank, theme::FAINT, false);
                }
                Col::Model => {
                    let width = usize::try_from(*end - *start + 1).unwrap_or(1);
                    canvas.text(
                        *start,
                        y,
                        &super::ellipsize(&model.key, width),
                        theme::TEXT,
                        false,
                    );
                }
                Col::Usage => {
                    charts::horizontal_bar(
                        canvas,
                        *start,
                        y,
                        *end - *start,
                        model.totals.tokens.total(),
                        max_tokens,
                        theme::HEAT_3,
                    );
                }
                _ => {
                    canvas.right_text(*end, y, &value(*col, model), theme::TEXT, false);
                }
            }
        }
    }

    if has_footer {
        canvas.separator(bottom - 1);
        canvas.text(left, footer_y, "TOTAL", theme::ACCENT, true);
        for (col, start, end) in &spans {
            if *col == Col::Rank {
                let _ = start;
                continue;
            }
            canvas.right_text(*end, footer_y, &total(*col, summary), theme::ACCENT, true);
        }
    }

    // Joined column rules. Drawn last so they cross the header separator and
    // the footer rule with true `┼` junctions.
    for (_, _, end) in &spans {
        if *end + 1 >= right {
            continue;
        }
        canvas.divider(
            *end + 1,
            header_y,
            if has_footer { bottom - 1 } else { bottom },
        );
    }
    canvas.separator(header_y + 1);
}

fn value(col: Col, group: &UsageGroup) -> String {
    match col {
        Col::Rank | Col::Model | Col::Usage => String::new(),
        Col::Tokens => format_int(group.totals.tokens.total()),
        Col::Cache => super::cache_hit(group),
        Col::PerSession => super::usd_per_session(group),
        Col::Usd => format_usd_micros(group.cost.value_micros()),
    }
}

fn total(col: Col, summary: &Summary) -> String {
    match col {
        Col::Rank | Col::Model | Col::Usage => String::new(),
        Col::Tokens => format_int(summary.totals.tokens.total()),
        Col::Cache => format_percent(
            summary.totals.tokens.cache_read,
            summary
                .totals
                .tokens
                .cache_read
                .saturating_add(summary.totals.tokens.input),
        ),
        Col::PerSession => summary
            .cost
            .value_micros()
            .checked_div(summary.totals.sessions)
            .map(format_usd_micros)
            .unwrap_or_else(|| "$0.00".to_string()),
        Col::Usd => format_usd_micros(summary.cost.value_micros()),
    }
}
