//! Achievements tab: scrollable category filters, exact progress bars, and
//! secret unlocks.

use crate::achievements::{self, Achievement, Category};
use crate::core::metrics::format_int;
use crate::ui::canvas::Canvas;
use crate::ui::render::View;
use crate::ui::theme;

const CARD_HEIGHT: i32 = 5;

pub fn draw(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32) {
    let left = 3;
    let right = width - 3;
    let list = achievements::evaluate(&view.summary.achievement_stats());
    let unlocked = achievements::unlocked_count(&list);
    let filter = view.state.achievement_filter;
    let filtered: Vec<&Achievement> = list
        .iter()
        .filter(|achievement| achievement.category == filter)
        .collect();
    let scroll = view
        .state
        .achievement_scroll
        .min(filtered.len().saturating_sub(1));

    let heading = format!(
        "ACHIEVEMENTS · all-time milestones · {} of {} unlocked",
        format_int(u64::try_from(unlocked).unwrap_or(u64::MAX)),
        format_int(u64::try_from(list.len()).unwrap_or(u64::MAX))
    );
    canvas.text_limit(left, 3, right - left, &heading, theme::ACCENT, true);

    draw_filters(canvas, view, left, right);

    let first = if filtered.is_empty() { 0 } else { scroll + 1 };
    let last = filtered.len();
    let capacity = if bottom < 10 {
        0usize
    } else {
        usize::try_from((bottom - 3 - 7) / CARD_HEIGHT + 1).unwrap_or(0)
    };
    let visible_end = (scroll + capacity).min(filtered.len());
    let scope = if filtered.is_empty() {
        format!("{} · no entries", filter.label())
    } else {
        format!(
            "{} · rows {}-{} of {}{}",
            filter.label(),
            format_int(u64::try_from(first).unwrap_or(u64::MAX)),
            format_int(u64::try_from(visible_end.max(first)).unwrap_or(u64::MAX)),
            format_int(u64::try_from(last).unwrap_or(u64::MAX)),
            if filtered.len() > capacity {
                " · up/down scroll"
            } else {
                ""
            }
        )
    };
    canvas.text_limit(left, 5, right - left, &scope, theme::MUTED, false);
    canvas.separator(6);

    let mut y = 7;
    for achievement in filtered.iter().skip(scroll) {
        if y + 3 > bottom {
            break;
        }
        draw_card(canvas, achievement, left, right, y);
        y += CARD_HEIGHT;
    }

    if filtered.is_empty() && y <= bottom {
        canvas.text(
            left,
            y,
            "No achievements in this category.",
            theme::MUTED,
            false,
        );
    }
}

fn draw_filters(canvas: &mut Canvas, view: &View<'_>, left: i32, right: i32) {
    let mut x = left;
    canvas.text(x, 4, "FILTER", theme::MUTED, false);
    x += 7;
    for category in Category::ALL {
        if x >= right {
            break;
        }
        let active = category == view.state.achievement_filter;
        let label = format!(" {} ", category.label());
        let color = if active { theme::ACCENT } else { theme::MUTED };
        canvas.text(x, 4, &label, color, active);
        x += label.chars().count() as i32;
    }
    if right - x > 18 {
        canvas.right_text(right, 4, "[/] filter ", theme::FAINT, false);
    }
}

fn draw_card(canvas: &mut Canvas, achievement: &Achievement, left: i32, right: i32, y: i32) {
    let (marker, color) = if achievement.unlocked() {
        ('●', theme::ACCENT)
    } else {
        ('○', theme::MUTED)
    };
    canvas.put(left, y, marker, color, false);
    canvas.text(left + 2, y, achievement.title, color, true);

    let label_end = left + 2 + achievement.title.chars().count() as i32 + 1;
    if achievement.secret {
        let tag = "[secret]";
        if label_end + tag.chars().count() as i32 + 1 < right - 12 {
            canvas.text(label_end, y, tag, theme::FAINT, false);
        }
    }
    if achievement.unlocked() {
        canvas.right_text(right, y, "UNLOCKED", theme::ACCENT, true);
    } else {
        canvas.right_text(right, y, "LOCKED", theme::MUTED, false);
    }

    // Exact progress bar. Fill width adapts to the terminal while the textual
    // counter always stays exact.
    let progress_text = achievement.progress_line();
    let text_width = progress_text.chars().count() as i32;
    let bar_width = (right - left - text_width - 4).clamp(8, 40);
    let filled = (achievement.fraction() * bar_width as f64).round() as i32;
    for index in 0..bar_width {
        let (ch, fg) = if index < filled {
            (
                '█',
                if achievement.unlocked() {
                    theme::ROYAL_GOLD
                } else {
                    theme::ACCENT
                },
            )
        } else {
            ('░', theme::FAINT)
        };
        canvas.put(left + index, y + 1, ch, fg, false);
    }
    let text_x = left + bar_width + 2;
    if text_x + text_width <= right {
        canvas.text(text_x, y + 1, &progress_text, theme::TEXT, false);
    } else {
        canvas.right_text(right, y + 1, &progress_text, theme::TEXT, false);
    }

    // The status line below every bar shows exact current and remaining values.
    let status = achievement.status_line();
    let status_color = if achievement.unlocked() {
        theme::ELECTRIC_CYAN
    } else {
        theme::MUTED
    };
    canvas.text_limit(left, y + 2, right - left, &status, status_color, false);

    let description_width = usize::try_from((right - left).max(10)).unwrap_or(10);
    canvas.text(
        left,
        y + 3,
        &ellipsize(achievement.description, description_width),
        theme::FAINT,
        false,
    );
}

fn ellipsize(value: &str, width: usize) -> String {
    let cleaned: String = value.chars().map(crate::ui::canvas::safe_glyph).collect();
    let chars: Vec<char> = cleaned.chars().collect();
    if width == 0 {
        return String::new();
    }
    if chars.len() <= width {
        return cleaned;
    }
    if width <= 3 {
        return ".".repeat(width);
    }
    let mut out: String = chars.into_iter().take(width - 3).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::{CostTotals, TokenCounts, UsageTotals};
    use crate::core::time_window::{AppState, Tab};
    use crate::dataset::store::Summary;

    fn summary(tokens: u64) -> Summary {
        let totals = UsageTotals {
            tokens: TokenCounts {
                input: tokens,
                ..TokenCounts::default()
            },
            ..UsageTotals::default()
        };
        Summary {
            window: crate::core::time_window::TimeWindow::AllTime,
            start_ms: None,
            generated_ms: 0,
            totals,
            cost: CostTotals::default(),
            by_model: Vec::new(),
            model_profiles: Vec::new(),
            by_day: Vec::new(),
            by_project: Vec::new(),
            by_source: Vec::new(),
            by_harness: Vec::new(),
            by_tool: Vec::new(),
            by_hour: Vec::new(),
            history_by_day: Vec::new(),
            all_time_harness_tokens: Vec::new(),
            all_time_totals: totals,
            all_time_cost: CostTotals::default(),
            all_time_models: 0,
            all_time_code_edits: 0,
            all_time_max_cache_read: 0,
            all_time_prompts: 0,
            all_time_night_messages: 0,
        }
    }

    #[test]
    fn achievements_tab_renders_exact_counters_and_status_lines() {
        let summary = summary(407_529_420);
        let state = AppState {
            tab: Tab::Achievements,
            ..AppState::default()
        };
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 0,
        };
        let mut canvas = Canvas::new(132, 42);
        draw(&mut canvas, &view, 132, 38);
        let plain = canvas.to_plain();
        assert!(
            plain.contains("407,529,420 / 1,000,000,000"),
            "exact counter missing:\n{plain}"
        );
        assert!(
            plain.contains("Current: 407,529,420 | Remaining: 592,470,580"),
            "exact status line missing:\n{plain}"
        );
        assert!(!plain.contains("407.5M"));
        assert!(!plain.contains("1.0B"));
    }

    #[test]
    fn secret_category_lists_secret_titles() {
        let summary = summary(0);
        let state = AppState {
            tab: Tab::Achievements,
            achievement_filter: Category::Secrets,
            ..AppState::default()
        };
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 0,
        };
        let mut canvas = Canvas::new(132, 48);
        draw(&mut canvas, &view, 132, 44);
        let plain = canvas.to_plain();
        for title in [
            "Le Chonk",
            "Shell Gremlin",
            "Diff Surgeon",
            "Cache Wizard",
            "Night Owl",
        ] {
            assert!(plain.contains(title), "{title} missing:\n{plain}");
        }
    }

    #[test]
    fn cache_wizard_bar_uses_exact_u64_values() {
        let mut summary = summary(0);
        summary.all_time_totals.tokens.input = 1_000;
        summary.all_time_totals.tokens.cache_read = 1_000; // 50.0% = 500 tenths
        let state = AppState {
            tab: Tab::Achievements,
            achievement_filter: Category::Secrets,
            ..AppState::default()
        };
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 0,
        };
        let mut canvas = Canvas::new(132, 48);
        draw(&mut canvas, &view, 132, 44);
        let plain = canvas.to_plain();
        assert!(
            plain.contains("500 / 950"),
            "exact Cache Wizard counters missing:\n{plain}"
        );
        assert!(
            plain.contains("Current: 500 | Remaining: 450"),
            "exact Cache Wizard status missing:\n{plain}"
        );
        assert!(
            !plain.contains('%'),
            "no percentage formatting may appear in the achievements tab:\n{plain}"
        );
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("{plain}");
        }
    }
    #[test]
    fn dump_achievements_frame_when_requested() {
        let summary = summary(407_529_420);
        let state = AppState {
            tab: Tab::Achievements,
            ..AppState::default()
        };
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 0,
        };
        let mut canvas = Canvas::new(132, 44);
        draw(&mut canvas, &view, 132, 40);
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("{}", canvas.to_plain());
        }
    }
}
