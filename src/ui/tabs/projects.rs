//! `[4 Projects]`: per-project directory breakdown with exact tokens, USD
//! burned, top tools, and message counts.

use crate::core::metrics::{format_int, format_usd_micros};
use crate::dataset::store::ToolUsage;
use crate::ui::canvas::Canvas;
use crate::ui::render::View;
use crate::ui::theme;

pub fn draw(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32) {
    let summary = view.summary;
    let left = 3;
    let right = width - 3;
    let content_width = right - left + 1;

    let projects = u64::try_from(summary.by_project.len()).unwrap_or(0);
    let heading = format!(
        "PROJECTS · {} · {}",
        view.state.window.description(),
        super::count_label(projects, "directory", "directories")
    );
    canvas.text_limit(left, 3, content_width, &heading, theme::ACCENT, true);

    if summary.by_project.is_empty() {
        canvas.text(
            left,
            5,
            "No project activity recorded in this window.",
            theme::MUTED,
            false,
        );
        return;
    }

    let show_tools = content_width >= 84;
    let usd_end = right;
    let tokens_end = usd_end - 11 - 2;
    let messages_end = tokens_end - 14 - 2;
    let tools_span = if show_tools {
        let end = messages_end - 10 - 2;
        Some((end - 24 + 1, end))
    } else {
        None
    };
    let project_end = if let Some((start, _)) = tools_span {
        start - 3
    } else {
        messages_end - 10 - 2
    };
    let project_width = project_end - left + 1;
    if project_width < 10 {
        canvas.text(
            left,
            5,
            "Not enough width for the project table.",
            theme::MUTED,
            false,
        );
        return;
    }

    let header_y = 4;
    canvas.text(left, header_y, "PROJECT", theme::MUTED, false);
    if let Some((start, _)) = tools_span {
        canvas.text(start + 1, header_y, "TOP TOOLS", theme::MUTED, false);
    }
    canvas.right_text(messages_end, header_y, "MESSAGES", theme::MUTED, false);
    canvas.right_text(tokens_end, header_y, "TOKENS", theme::MUTED, false);
    canvas.right_text(usd_end, header_y, "USD", theme::MUTED, false);

    let has_footer = bottom - 6 >= 2;
    let rows_end = if has_footer { bottom - 2 } else { bottom };
    let capacity = usize::try_from((rows_end - 6 + 1).max(0)).unwrap_or(0);
    for (offset, project) in summary.by_project.iter().take(capacity).enumerate() {
        let y = 6 + i32::try_from(offset).unwrap_or(0);
        let label = super::project_label(&project.key);
        canvas.text(
            left,
            y,
            &super::ellipsize(&label, project_width as usize),
            theme::TEXT,
            false,
        );
        if let Some((start, end)) = tools_span {
            let preview = tools_preview(&project.tools, 2);
            let text = super::ellipsize(&preview, (end - start) as usize);
            canvas.text(start + 1, y, &text, theme::HEAT_4, false);
        }
        canvas.right_text(
            messages_end,
            y,
            &format_int(project.totals.messages),
            theme::TEXT,
            false,
        );
        canvas.right_text(
            tokens_end,
            y,
            &format_int(project.totals.tokens.total()),
            theme::TEXT,
            false,
        );
        canvas.right_text(
            usd_end,
            y,
            &format_usd_micros(project.cost.value_micros()),
            theme::TEXT,
            false,
        );
    }

    if has_footer {
        canvas.separator(bottom - 1);
        canvas.text(left, bottom, "TOTAL", theme::ACCENT, true);
        if let Some((_, end)) = tools_span {
            let calls = format!("{} calls", format_int(summary.totals.tool_calls));
            canvas.right_text(end, bottom, &calls, theme::FAINT, false);
        }
        canvas.right_text(
            messages_end,
            bottom,
            &format_int(summary.totals.messages),
            theme::ACCENT,
            true,
        );
        canvas.right_text(
            tokens_end,
            bottom,
            &format_int(summary.totals.tokens.total()),
            theme::ACCENT,
            true,
        );
        canvas.right_text(
            usd_end,
            bottom,
            &format_usd_micros(summary.cost.value_micros()),
            theme::ACCENT,
            true,
        );
    }

    // Joined column rules at the gap before each right-aligned column.
    let rule_end = if has_footer { bottom - 1 } else { bottom };
    if let Some((start, _)) = tools_span {
        canvas.divider(start - 1, header_y, rule_end);
    }
    canvas.divider(messages_end - 10, header_y, rule_end);
    canvas.divider(tokens_end - 14, header_y, rule_end);
    canvas.separator(header_y + 1);
}

/// Compact `tool count · tool count` preview from the top tools.
fn tools_preview(tools: &[ToolUsage], limit: usize) -> String {
    if tools.is_empty() {
        return "-".to_string();
    }
    tools
        .iter()
        .take(limit)
        .map(|tool| format!("{} {}", tool.name, format_int(tool.calls)))
        .collect::<Vec<_>>()
        .join(" · ")
}
