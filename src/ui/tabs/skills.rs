//! `[10 Skill Tree]`: interactive AI-created skill hierarchy.
//!
//! The left pane is a clickable tree grouped by domain, with joined
//! box-drawing branches and `▼` / `▶` expand markers. Nodes are color-coded by
//! their creator model family, and the invocation counter carries a small
//! frequency glyph. The right pane is a full node inspector with the creator
//! model, timestamps, exact invocation count, token cost, source path, trigger,
//! and an instruction preview.

use std::collections::HashSet;

use crossterm::style::Color;

use crate::core::metrics::{format_int, format_usd_micros};
use crate::core::time_window::AppState;
use crate::skills::{CreatorFamily, Skill, SkillTree, TreeRow, TreeRowKind};
use crate::ui::canvas::{safe_glyph, Canvas};
use crate::ui::render::View;
use crate::ui::theme;

/// Geometry shared by drawing and mouse hit-testing.
#[derive(Debug, Clone, Copy)]
pub struct SkillLayout {
    pub left: i32,
    pub right: i32,
    pub split: i32,
    pub heading_y: i32,
    pub top_sep: i32,
    pub header_y: i32,
    pub head_sep: i32,
    pub body_top: i32,
    pub body_bottom: i32,
    pub left_x1: i32,
    pub left_x2: i32,
    pub right_x1: i32,
    pub right_x2: i32,
}

pub fn layout(width: i32, bottom: i32) -> SkillLayout {
    let left = 3;
    let right = (width - 3).max(left + 2);
    let content = (right - left + 1).max(12);
    let pane = (content * 3 / 5)
        .clamp(28, 72)
        .min(content.saturating_sub(20))
        .max(16);
    let split = left + pane;
    SkillLayout {
        left,
        right,
        split,
        heading_y: 3,
        top_sep: 4,
        header_y: 5,
        head_sep: 6,
        body_top: 7,
        body_bottom: bottom,
        left_x1: left,
        left_x2: split - 1,
        right_x1: split + 1,
        right_x2: right,
    }
}

fn visible_rows(width: i32, bottom: i32) -> usize {
    let l = layout(width, bottom);
    usize::try_from((l.body_bottom - l.body_top + 1).max(1)).unwrap_or(1)
}

/// Flatten the tree using the current collapse state.
pub fn tree_rows(state: &AppState) -> Vec<TreeRow<'_>> {
    state.skills.rows(&state.skill_collapsed)
}

/// Row index of the current selection. A missing selection falls back to the
/// first skill node so the inspector always shows meaningful metadata.
pub fn selected_index(state: &AppState, rows: &[TreeRow<'_>]) -> usize {
    if let Some(id) = state.skill_selection.as_deref() {
        if let Some(index) = rows.iter().position(|row| row.id == id) {
            return index;
        }
    }
    rows.iter()
        .position(|row| matches!(row.kind, TreeRowKind::Skill(_)))
        .unwrap_or(0)
}

/// Effective scroll offset, keeping the selected row visible.
pub fn scroll_offset(state: &AppState, width: i32, bottom: i32) -> usize {
    let rows = tree_rows(state);
    if rows.is_empty() {
        return 0;
    }
    let visible = visible_rows(width, bottom);
    let selected = selected_index(state, &rows).min(rows.len() - 1);
    let scroll = state.skill_scroll.min(rows.len().saturating_sub(visible));
    if selected < scroll {
        selected
    } else if selected >= scroll + visible {
        selected + 1 - visible
    } else {
        scroll
    }
}

fn apply_scroll(state: &mut AppState, width: i32, bottom: i32, selected: usize, count: usize) {
    let visible = visible_rows(width, bottom);
    let scroll = state.skill_scroll.min(count.saturating_sub(visible));
    state.skill_scroll = if selected < scroll {
        selected
    } else if selected >= scroll + visible {
        selected + 1 - visible
    } else {
        scroll
    };
}

/// Move the selection by `delta` rows (arrow keys, mouse wheel).
pub fn move_selection(state: &mut AppState, delta: isize, width: i32, bottom: i32) {
    let rows = tree_rows(state);
    if rows.is_empty() {
        return;
    }
    let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let fallback = rows
        .iter()
        .position(|row| matches!(row.kind, TreeRowKind::Skill(_)))
        .unwrap_or(0);
    drop(rows);
    let current = state
        .skill_selection
        .as_ref()
        .and_then(|id| ids.iter().position(|row_id| row_id == id))
        .unwrap_or(fallback);
    let last = ids.len() as isize - 1;
    let next = (current as isize + delta).clamp(0, last) as usize;
    state.skill_selection = Some(ids[next].clone());
    apply_scroll(state, width, bottom, next, ids.len());
}

/// Select a specific flattened row by index (click).
pub fn select_index(state: &mut AppState, index: usize, width: i32, bottom: i32) {
    let rows = tree_rows(state);
    let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    drop(rows);
    if let Some(id) = ids.get(index) {
        state.skill_selection = Some(id.clone());
        apply_scroll(state, width, bottom, index, ids.len());
    }
}

/// Jump to the first or last row (`Home` / `End`).
pub fn move_to(state: &mut AppState, index: usize, width: i32, bottom: i32) {
    let count = tree_rows(state).len();
    if count == 0 {
        return;
    }
    select_index(state, index.min(count - 1), width, bottom);
}

/// Toggle one expandable node by id.
pub fn toggle_row(state: &mut AppState, id: &str) {
    let key = id.to_string();
    if state.skill_collapsed.contains(&key) {
        state.skill_collapsed.remove(&key);
    } else {
        state.skill_collapsed.insert(key);
    }
}

/// `Enter`: expand or collapse the selected node when it has children.
pub fn toggle_selected(state: &mut AppState) {
    let target = {
        let rows = tree_rows(state);
        let index = selected_index(state, &rows);
        rows.get(index)
            .filter(|row| row.expandable())
            .map(|row| row.id.clone())
    };
    if let Some(id) = target {
        toggle_row(state, &id);
    }
}

/// `e`: expand every domain and skill.
pub fn expand_all(state: &mut AppState) {
    state.skill_collapsed.clear();
}

/// `c`: collapse every expandable node.
pub fn collapse_all(state: &mut AppState) {
    state.skill_collapsed = state.skills.expandable_ids().into_iter().collect();
}

/// Map a mouse cell inside the left pane to a flattened row index.
pub fn row_at(
    width: i32,
    bottom: i32,
    x: i32,
    y: i32,
    scroll: usize,
    count: usize,
) -> Option<usize> {
    let l = layout(width, bottom);
    if x < l.left_x1 || x > l.left_x2 || y < l.body_top || y > l.body_bottom {
        return None;
    }
    let row = usize::try_from(y - l.body_top).ok()?;
    let index = scroll + row;
    (index < count).then_some(index)
}

pub fn draw(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32) {
    if width < 68 || bottom < 12 {
        canvas.text(
            3,
            3,
            "Not enough space for the Skill Tree.",
            theme::MUTED,
            false,
        );
        return;
    }

    let l = layout(width, bottom);
    let tree = &view.state.skills;
    let rows = tree.rows(&view.state.skill_collapsed);
    let selected = selected_index(view.state, &rows);
    let visible = visible_rows(width, bottom);
    let scroll = scroll_offset(view.state, width, bottom);

    canvas.separator(l.top_sep);
    canvas.separator(l.head_sep);
    canvas.vline(l.split, l.header_y, bottom + 1);
    canvas.add_dirs(l.split, l.top_sep, crate::ui::canvas::DOWN);

    let heading = format!(
        "SKILL TREE · {} skills · {} domains · AI-created hierarchy · invocation-ranked",
        format_int(u64::try_from(tree.skills.len()).unwrap_or(0)),
        format_int(u64::try_from(tree.domain_count()).unwrap_or(0)),
    );
    canvas.text_limit(
        l.left,
        l.heading_y,
        (l.right - l.left + 1).max(1),
        &heading,
        theme::ACCENT,
        true,
    );

    // Left pane header.
    let left_inner = (l.left_x2 - l.left_x1 + 1).max(1);
    let left_title = format!(
        "SKILL HIERARCHY · {} nodes",
        format_int(u64::try_from(rows.len()).unwrap_or(0))
    );
    canvas.text_limit(
        l.left_x1,
        l.header_y,
        left_inner,
        &left_title,
        theme::MUTED,
        false,
    );
    if left_inner >= 16 && !rows.is_empty() {
        let position = format!(
            "{}/{}",
            format_int(u64::try_from(selected + 1).unwrap_or(0)),
            format_int(u64::try_from(rows.len()).unwrap_or(0))
        );
        canvas.right_text(l.left_x2, l.header_y, &position, theme::FAINT, false);
    }

    // Right pane header.
    if let Some(row) = rows.get(selected) {
        draw_inspector_header(canvas, &l, row);
    }

    for row_index in 0..visible {
        let index = scroll + row_index;
        let Some(row) = rows.get(index) else {
            break;
        };
        let y = l.body_top + i32::try_from(row_index).unwrap_or(0);
        draw_tree_row(canvas, &l, row, y, index == selected);
    }

    if let Some(row) = rows.get(selected) {
        draw_inspector(canvas, &l, row, tree);
    }
}

fn family_color(family: CreatorFamily) -> Color {
    match family {
        CreatorFamily::DeepSeek => theme::HEAT_4,
        CreatorFamily::Claude => theme::AMBER,
        CreatorFamily::Qwen => theme::ICE,
        CreatorFamily::Mistral => theme::ORANGE,
        CreatorFamily::OpenAI => theme::POSITIVE,
        CreatorFamily::Google => theme::HEAT_5,
        CreatorFamily::Llama => theme::GROWTH_2,
        CreatorFamily::Grok => theme::NEGATIVE,
        CreatorFamily::Local => theme::GROWTH_2,
        CreatorFamily::Other => theme::MUTED,
    }
}

fn frequency_glyph(invocations: u64) -> char {
    if invocations >= 200 {
        '█'
    } else if invocations >= 120 {
        '▆'
    } else if invocations >= 70 {
        '▄'
    } else if invocations >= 20 {
        '▂'
    } else {
        '▁'
    }
}

fn frequency_color(invocations: u64) -> Color {
    if invocations >= 200 {
        theme::ICE
    } else if invocations >= 120 {
        theme::HEAT_4
    } else if invocations >= 70 {
        theme::HEAT_3
    } else if invocations >= 20 {
        theme::HEAT_2
    } else {
        theme::MUTED
    }
}

fn row_line(row: &TreeRow<'_>) -> String {
    let mut line = String::new();
    if row.depth == 0 {
        line.push(if row.expanded { '▼' } else { '▶' });
        line.push(' ');
        line.push_str(row.label());
        return line;
    }
    for last in &row.ancestors_last {
        line.push_str(if *last { "    " } else { "│   " });
    }
    line.push_str(if row.is_last {
        "└── "
    } else {
        "├── "
    });
    if row.expandable() {
        line.push(if row.expanded { '▼' } else { '▶' });
        line.push(' ');
    }
    line.push_str(row.label());
    line
}

fn row_metrics(row: &TreeRow<'_>) -> String {
    match &row.kind {
        TreeRowKind::Domain(_) => format!(
            "{} skill{}",
            format_int(row.children as u64),
            if row.children == 1 { "" } else { "s" }
        ),
        TreeRowKind::Skill(skill) => format!(
            "{} {}×",
            frequency_glyph(skill.invocations),
            format_int(skill.invocations)
        ),
    }
}

fn draw_tree_row(canvas: &mut Canvas, l: &SkillLayout, row: &TreeRow<'_>, y: i32, selected: bool) {
    let width = l.left_x2 - l.left_x1 + 1;
    if width <= 0 {
        return;
    }
    let metrics = row_metrics(row);
    let metrics_width = i32::try_from(metrics.chars().count()).unwrap_or(0);
    let name_room = (width - metrics_width - 1).max(1) as usize;
    let line = super::ellipsize(&row_line(row), name_room);
    let domain = matches!(row.kind, TreeRowKind::Domain(_));

    if selected {
        for x in l.left_x1..=l.left_x2 {
            canvas.put_shaded(x, y, ' ', theme::TEXT, theme::BAND, false);
        }
    }

    let color = if selected {
        theme::ICE
    } else if domain {
        theme::ACCENT
    } else if let TreeRowKind::Skill(skill) = &row.kind {
        family_color(skill.family())
    } else {
        theme::TEXT
    };
    let bold = selected || domain;
    for (offset, ch) in line.chars().enumerate() {
        let x = l.left_x1 + i32::try_from(offset).unwrap_or(0);
        if x > l.left_x2 {
            break;
        }
        canvas.put(x, y, safe_glyph(ch), color, bold);
    }
    let metric_color = if selected {
        theme::ICE
    } else if domain {
        theme::MUTED
    } else if let TreeRowKind::Skill(skill) = &row.kind {
        frequency_color(skill.invocations)
    } else {
        theme::HEAT_3
    };
    canvas.right_text(l.left_x2, y, &metrics, metric_color, selected);
}

fn draw_inspector_header(canvas: &mut Canvas, l: &SkillLayout, row: &TreeRow<'_>) {
    let inner = (l.right_x2 - l.right_x1 + 1).max(1);
    match &row.kind {
        TreeRowKind::Domain(domain) => {
            canvas.text(l.right_x1, l.header_y, "◆ ", theme::ACCENT, true);
            canvas.text_limit(
                l.right_x1 + 2,
                l.header_y,
                (inner - 2).max(1),
                domain,
                theme::TEXT,
                true,
            );
        }
        TreeRowKind::Skill(skill) => {
            let family = skill.family();
            let mut x = canvas.text(
                l.right_x1,
                l.header_y,
                &format!("{} ", family.icon()),
                family_color(family),
                true,
            );
            let chip = format!(" {} ", family.label());
            let chip_width = i32::try_from(chip.chars().count()).unwrap_or(0);
            let name_width = (inner - 2 - chip_width).max(4);
            x = canvas.text_limit(x, l.header_y, name_width, &skill.name, theme::TEXT, true);
            let _ = x;
            canvas.right_text(l.right_x2, l.header_y, &chip, theme::MUTED, false);
        }
    }
}

/// Vertical flow helper for the inspector pane.
struct Pane {
    x: i32,
    inner: i32,
    y: i32,
    bottom: i32,
}

impl Pane {
    fn fits(&self, rows: i32) -> bool {
        self.y + rows - 1 <= self.bottom && rows > 0
    }

    fn line(&mut self, canvas: &mut Canvas, text: &str, color: Color, bold: bool) {
        if self.y > self.bottom {
            return;
        }
        canvas.text_limit(self.x, self.y, self.inner, text, color, bold);
        self.y += 1;
    }

    fn gap(&mut self) {
        if self.y <= self.bottom {
            self.y += 1;
        }
    }

    fn wrapped(&mut self, canvas: &mut Canvas, text: &str, color: Color, bold: bool) {
        let width = usize::try_from(self.inner.max(4)).unwrap_or(4);
        for line in wrap_text(text, width) {
            if !self.fits(1) {
                break;
            }
            self.line(canvas, &format!("  {line}"), color, bold);
        }
    }

    fn label_value(&mut self, canvas: &mut Canvas, label: &str, value: &str) {
        if !self.fits(1) {
            return;
        }
        let prefix = format!("{label:<12}");
        let used = i32::try_from(prefix.chars().count()).unwrap_or(0);
        let room = (self.inner - used).max(4) as usize;
        let value = super::ellipsize(value, room);
        self.line(canvas, &format!("{prefix}{value}"), theme::TEXT, false);
    }
}

fn draw_inspector(canvas: &mut Canvas, l: &SkillLayout, row: &TreeRow<'_>, tree: &SkillTree) {
    let mut pane = Pane {
        x: l.right_x1,
        inner: (l.right_x2 - l.right_x1 + 1).max(1),
        y: l.body_top,
        bottom: l.body_bottom,
    };
    match &row.kind {
        TreeRowKind::Domain(domain) => draw_domain_inspector(canvas, &mut pane, tree, domain),
        TreeRowKind::Skill(skill) => draw_skill_inspector(canvas, &mut pane, skill, tree),
    }
}

fn draw_skill_inspector(canvas: &mut Canvas, pane: &mut Pane, skill: &Skill, tree: &SkillTree) {
    let family = skill.family();
    pane.line(
        canvas,
        &format!("{} {} · {}", family.icon(), skill.creator, family.label()),
        family_color(family),
        true,
    );
    pane.gap();

    pane.line(canvas, "IDENTITY", theme::ICE, true);
    pane.label_value(canvas, "Domain", &skill.domain);
    let parent = skill
        .parent
        .as_deref()
        .and_then(|id| tree.find(id))
        .map(|parent| parent.name.clone())
        .unwrap_or_else(|| "root skill".to_string());
    pane.label_value(canvas, "Parent", &parent);
    pane.label_value(canvas, "Origin", skill.origin.label());
    pane.label_value(canvas, "Creator AI", &skill.creator);
    pane.label_value(canvas, "Created", &format_ts(skill.created_ms));
    pane.label_value(canvas, "Updated", &format_ts(skill.updated_ms));
    pane.gap();

    pane.line(canvas, "USAGE", theme::ICE, true);
    pane.label_value(
        canvas,
        "Invocations",
        &format!("{} (exact)", format_int(skill.invocations)),
    );
    pane.label_value(
        canvas,
        "Token cost",
        &format!(
            "{} tokens · {}",
            format_int(skill.token_cost),
            format_usd_micros(skill.cost_micros)
        ),
    );
    pane.label_value(canvas, "Source", &skill.path);
    pane.gap();

    pane.line(canvas, "TRIGGER", theme::ICE, true);
    pane.wrapped(canvas, &skill.trigger, theme::TEXT, false);
    pane.gap();

    if pane.fits(1) {
        pane.line(canvas, "CAPABILITIES", theme::ICE, true);
        for instruction in &skill.instructions {
            if !pane.fits(1) {
                break;
            }
            for line in wrap_text(
                instruction,
                usize::try_from((pane.inner - 2).max(4)).unwrap_or(4),
            ) {
                if !pane.fits(1) {
                    break;
                }
                pane.line(canvas, &format!("· {line}"), theme::MUTED, false);
            }
        }
    }
}

fn draw_domain_inspector(canvas: &mut Canvas, pane: &mut Pane, tree: &SkillTree, domain: &str) {
    let summary = tree.domain_summary(domain);
    pane.line(canvas, "◆ DOMAIN GROUP", theme::ACCENT, true);
    pane.gap();
    pane.line(canvas, domain, theme::TEXT, true);
    pane.gap();
    pane.label_value(
        canvas,
        "Skills",
        &format!("{} nodes", format_int(summary.skills)),
    );
    pane.label_value(
        canvas,
        "Invocations",
        &format!("{} (exact)", format_int(summary.invocations)),
    );
    pane.label_value(
        canvas,
        "Token cost",
        &format!(
            "{} tokens · {}",
            format_int(summary.tokens),
            format_usd_micros(summary.cost_micros)
        ),
    );
    pane.gap();

    pane.line(canvas, "CREATOR MODELS", theme::ICE, true);
    for (creator, count) in summary.creators.iter().take(4) {
        if !pane.fits(1) {
            return;
        }
        let family = CreatorFamily::from_creator(creator);
        pane.line(
            canvas,
            &format!(
                "{:<10} {} {} · {} skill{}",
                creator,
                family.icon(),
                family.label(),
                format_int(*count),
                if *count == 1 { "" } else { "s" }
            ),
            family_color(family),
            false,
        );
    }
    pane.gap();

    if pane.fits(1) {
        pane.line(canvas, "TOP SKILLS", theme::ICE, true);
        let mut skills: Vec<&Skill> = tree
            .skills
            .iter()
            .filter(|skill| skill.domain == domain)
            .collect();
        skills.sort_by_key(|skill| std::cmp::Reverse(skill.invocations));
        for skill in skills.into_iter().take(5) {
            if !pane.fits(1) {
                break;
            }
            let family = skill.family();
            pane.line(
                canvas,
                &format!(
                    "{} {:<22} {:>7}× · {} tok",
                    family.icon(),
                    super::ellipsize(&skill.name, 22),
                    format_int(skill.invocations),
                    format_int(skill.token_cost)
                ),
                family_color(family),
                false,
            );
        }
    }
}

fn format_ts(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|value| value.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "-".to_string())
}

/// Word-wrap text to a maximum cell width, hard-splitting long words.
fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(4);
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let word_width = word.chars().count();
        if !line.is_empty() && line.chars().count() + 1 + word_width > width {
            out.push(std::mem::take(&mut line));
        }
        if word_width > width {
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
            }
            let chars: Vec<char> = word.chars().collect();
            for chunk in chars.chunks(width) {
                out.push(chunk.iter().collect());
            }
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

/// Build a fresh collapse set, used by the `c` shortcut and tests.
pub fn collapsed_all(tree: &SkillTree) -> HashSet<String> {
    tree.expandable_ids().into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::time_window::Tab;
    use crate::dataset::store::Summary;

    fn state() -> AppState {
        AppState {
            tab: Tab::SkillTree,
            ..AppState::default()
        }
    }

    fn render(state: &AppState, width: u16, height: u16) -> String {
        let summary = Summary::empty(crate::core::time_window::TimeWindow::AllTime, 0);
        let view = View {
            summary: &summary,
            state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(width, height);
        draw(&mut canvas, &view, i32::from(width), i32::from(height) - 4);
        canvas.to_plain()
    }

    #[test]
    fn renders_hierarchy_branches_and_inspector() {
        let state = state();
        let plain = render(&state, 130, 42);
        assert!(plain.contains("SKILL TREE"), "{plain}");
        assert!(plain.contains("Architecture"), "{plain}");
        assert!(plain.contains("├──") || plain.contains("└──"), "{plain}");
        assert!(plain.contains('▼'), "{plain}");
        assert!(
            plain.contains("SKILL NODE INSPECTOR") || plain.contains("IDENTITY"),
            "{plain}"
        );
        assert!(
            plain.contains("INVOCATIONS") || plain.contains("Invocations"),
            "{plain}"
        );
        assert!(
            plain.contains("SOURCE") || plain.contains("Source"),
            "{plain}"
        );
        assert!(plain.contains("CAPABILITIES"), "{plain}");
        assert!(!plain.contains('?'), "unsafe glyph:\n{plain}");
    }

    #[test]
    fn clicking_a_row_selects_and_toggles() {
        let mut state = state();
        let rows = tree_rows(&state);
        let target = rows
            .iter()
            .position(|row| row.expandable() && row.depth == 0)
            .expect("expandable domain");
        let l = layout(130, 42);
        let scroll = scroll_offset(&state, 130, 42);
        let index = row_at(
            130,
            42,
            l.left_x1 + 1,
            l.body_top + i32::try_from(target - scroll).unwrap_or(0),
            scroll,
            rows.len(),
        )
        .expect("hit");
        assert_eq!(index, target);
        let id = rows[index].id.clone();
        select_index(&mut state, index, 130, 42);
        toggle_row(&mut state, &id);
        assert!(state.skill_collapsed.contains(&id));
        toggle_row(&mut state, &id);
        assert!(!state.skill_collapsed.contains(&id));
    }

    #[test]
    fn keyboard_navigation_moves_and_clamps() {
        let mut state = state();
        let count = tree_rows(&state).len();
        // The default selection is the first skill node (index 1, after the
        // first domain row), so one step down lands on the next node.
        move_selection(&mut state, 1, 130, 42);
        let first = selected_index(&state, &tree_rows(&state));
        assert_eq!(first, 2);
        move_selection(&mut state, -5, 130, 42);
        assert_eq!(selected_index(&state, &tree_rows(&state)), 0);
        move_selection(&mut state, 10_000, 130, 42);
        let rows = tree_rows(&state);
        assert_eq!(selected_index(&state, &rows), rows.len() - 1);
        assert!(count >= rows.len());
    }

    #[test]
    fn expand_and_collapse_all_shortcuts_work() {
        let mut state = state();
        let expanded = tree_rows(&state).len();
        collapse_all(&mut state);
        let folded = tree_rows(&state).len();
        assert!(folded < expanded);
        expand_all(&mut state);
        assert_eq!(tree_rows(&state).len(), expanded);
    }

    #[test]
    fn inspector_shows_domain_aggregates() {
        let mut state = state();
        state.skill_selection = Some("d:Architecture".to_string());
        let plain = render(&state, 130, 42);
        assert!(plain.contains("DOMAIN GROUP"), "{plain}");
        assert!(plain.contains("CREATOR MODELS"), "{plain}");
        assert!(plain.contains("TOP SKILLS"), "{plain}");
    }

    #[test]
    fn fits_small_terminal_without_broken_glyphs() {
        let state = state();
        for (width, height) in [(68u16, 16u16), (100, 30), (160, 44)] {
            let plain = render(&state, width, height);
            assert!(!plain.contains('?'), "{width}x{height}:\n{plain}");
        }
    }

    #[test]
    fn selected_skill_shows_full_metadata_in_the_inspector() {
        let mut state = state();
        let skill = state
            .skills
            .skills
            .iter()
            .find(|skill| skill.name == "sql-optimizer")
            .expect("built-in skill")
            .clone();
        state.skill_selection = Some(skill.id.clone());
        let plain = render(&state, 140, 42);
        assert!(plain.contains("Mistral Large 3"), "{plain}");
        assert!(plain.contains("Invocations"), "{plain}");
        assert!(plain.contains("143"), "{plain}");
        assert!(plain.contains("1,540,000 tokens"), "{plain}");
        assert!(plain.contains("~/.openclaw/skills/data"), "{plain}");
        assert!(plain.contains("Prefer covering indexes"), "{plain}");
    }

    #[test]
    fn creator_families_and_invocation_frequency_are_color_coded() {
        let state = state();
        let summary = Summary::empty(crate::core::time_window::TimeWindow::AllTime, 0);
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(140, 42);
        draw(&mut canvas, &view, 140, 38);
        let ansi = canvas.to_ansi();
        // Claude amber and DeepSeek ice-blue family colors.
        assert!(
            ansi.contains("\x1b[38;2;245;158;11m"),
            "missing Claude color"
        );
        assert!(
            ansi.contains("\x1b[38;2;96;165;250m"),
            "missing DeepSeek color"
        );
        // The hottest invocation counter uses the brightest ice step.
        assert!(
            ansi.contains("\x1b[38;2;147;197;253m"),
            "missing high-frequency color"
        );
    }
}
