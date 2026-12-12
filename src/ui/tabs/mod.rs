//! Tab-specific renderers.
//!
//! Each tab owns its content area (everything between the header separator and
//! the key bar). Structural lines are drawn by `render::draw` around this
//! content, so tabs never need to know the terminal frame geometry.

pub mod achievements;
pub mod charts;
pub mod daily;
pub mod growth;
pub mod hub;
pub mod models;
pub mod overview;
pub mod projects;
pub mod settings;
pub mod skills;
pub mod trends;

use std::path::Path;

use crate::core::metrics::{format_percent, format_usd_micros};
use crate::dataset::store::UsageGroup;

/// Clip text to an exact cell width, replacing unsafe glyphs first. Only the
/// visible prefix is cleaned so a multi-megabyte pasted document never gets
/// copied on every frame.
pub(crate) fn ellipsize(value: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let cleaned: String = value
        .chars()
        .take(width.saturating_add(4))
        .map(crate::ui::canvas::safe_glyph)
        .collect();
    let chars: Vec<char> = cleaned.chars().collect();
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

/// Friendly project label: the last two path components when they fit.
pub(crate) fn project_label(project: &str) -> String {
    if project == "Unassigned" || project.trim().is_empty() {
        return "Unassigned".to_string();
    }
    let path = Path::new(project);
    let base = path
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or(project);
    if base == project {
        return base.to_string();
    }
    if let Some(parent) = path.parent().and_then(|value| value.file_name()) {
        if let Some(parent) = parent.to_str() {
            if !parent.is_empty()
                && parent != "/"
                && base.chars().count() + parent.chars().count() < 32
            {
                return format!("{parent}/{base}");
            }
        }
    }
    base.to_string()
}

pub(crate) fn short_machine(machine: &str) -> String {
    let trimmed = machine.trim();
    if trimmed.chars().count() <= 16 {
        trimmed.to_string()
    } else {
        trimmed.chars().take(16).collect()
    }
}

/// Cache hit rate for a group: cached reads over all prompt-side input.
pub(crate) fn cache_hit(group: &UsageGroup) -> String {
    let cached = group.totals.tokens.cache_read;
    let fresh = group.totals.tokens.input;
    format_percent(cached, cached.saturating_add(fresh))
}

/// `1 model` versus `17 models` with an exact numeric prefix.
pub(crate) fn count_label(count: u64, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("{} {singular}", crate::core::metrics::format_int(count))
    } else {
        format!("{} {plural}", crate::core::metrics::format_int(count))
    }
}

/// Average spend per session in the group, or `$0.00` when it has none.
pub(crate) fn usd_per_session(group: &UsageGroup) -> String {
    group
        .cost
        .value_micros()
        .checked_div(group.totals.sessions)
        .map(format_usd_micros)
        .unwrap_or_else(|| "$0.00".to_string())
}
