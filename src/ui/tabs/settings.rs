//! `[11 Settings]`: database export, import, merge/replace, and reset.
//!
//! Every filesystem and SQLite operation is delegated to the background sync
//! engine through non-blocking commands. This tab only renders state, collects
//! a path or pasted JSON, and confirms destructive actions through a modal.
//!
//! Layout mirrors the other inspectors: an action list on the left and a
//! detailed explanation panel on the right. The apply-mode and reset dialogs
//! are drawn as joined Unicode boxes on the pitch-black canvas.

use crossterm::event::KeyCode;
use crossterm::style::Color;

use crate::core::time_window::{AppState, BackupChoice, SettingsModal};
use crate::engine::{Engine, ImportMode};
use crate::ui::canvas::Canvas;
use crate::ui::render::View;
use crate::ui::theme;

/// One selectable action row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsRow {
    /// Write a full portable backup bundle.
    Export,
    /// One available backup file, indexed into `AppState::backups`.
    Backup(usize),
    /// Focus the paste box.
    Input,
    /// Open the merge/replace dialog for the current target.
    Import,
    /// Open the reset confirmation dialog.
    Reset,
    /// Write the legacy newline-delimited export.
    Legacy,
}

/// Layout shared by drawing and mouse hit-testing.
#[derive(Debug, Clone, Copy)]
pub struct SettingsLayout {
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

pub fn layout(width: i32, bottom: i32) -> SettingsLayout {
    let left = 3;
    let right = (width - 3).max(left + 2);
    let content = (right - left + 1).max(12);
    let pane = (content * 2 / 5)
        .clamp(28, 52)
        .min(content.saturating_sub(22))
        .max(18);
    let split = left + pane;
    SettingsLayout {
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

/// Row for a selection index.
pub fn row_for(state: &AppState, index: usize) -> SettingsRow {
    let backups = state.backups.len();
    if index == 0 {
        return SettingsRow::Export;
    }
    if index <= backups {
        return SettingsRow::Backup(index - 1);
    }
    match index - backups {
        1 => SettingsRow::Input,
        2 => SettingsRow::Import,
        3 => SettingsRow::Reset,
        _ => SettingsRow::Legacy,
    }
}

/// Currently selected row, clamped to the live list.
pub fn selected_row(state: &AppState) -> SettingsRow {
    let index = state
        .settings_selection
        .min(state.settings_row_count().saturating_sub(1));
    row_for(state, index)
}

/// Effective scroll offset that keeps the selected row visible.
pub fn scroll_offset(state: &AppState, width: i32, bottom: i32) -> usize {
    let visible = visible_rows(width, bottom);
    let selected = state
        .settings_selection
        .min(state.settings_row_count().saturating_sub(1));
    selected.saturating_sub(visible.saturating_sub(1))
}

/// Map a mouse cell inside the left pane to a row index.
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
    if width < 68 || bottom < 10 {
        canvas.text(3, 3, "Not enough space for Settings.", theme::MUTED, false);
        return;
    }

    let l = layout(width, bottom);
    canvas.separator(l.top_sep);
    canvas.separator(l.head_sep);
    canvas.vline(l.split, l.header_y, bottom + 1);
    canvas.add_dirs(l.split, l.top_sep, crate::ui::canvas::DOWN);

    let heading = format!(
        "SETTINGS · DATABASE EXPORT / IMPORT · {} backups · {}",
        crate::core::metrics::format_int(u64::try_from(view.state.backups.len()).unwrap_or(0)),
        view.data_dir
    );
    canvas.text_limit(
        l.left,
        l.heading_y,
        (l.right - l.left + 1).max(1),
        &heading,
        theme::ACCENT,
        true,
    );

    let left_inner = (l.left_x2 - l.left_x1 + 1).max(1);
    canvas.text_limit(
        l.left_x1,
        l.header_y,
        left_inner,
        "ACTIONS",
        theme::MUTED,
        false,
    );

    let selected = selected_row(view.state);
    canvas.text_limit(
        l.right_x1,
        l.header_y,
        (l.right_x2 - l.right_x1 + 1).max(1),
        row_title(selected),
        theme::ICE,
        true,
    );

    draw_list(canvas, view, &l);
    draw_inspector(canvas, view, &l, selected);

    if let Some(modal) = view.state.settings_modal {
        draw_modal(canvas, view, width, bottom, modal);
    }
}

fn row_title(row: SettingsRow) -> &'static str {
    match row {
        SettingsRow::Export => "FULL BACKUP",
        SettingsRow::Backup(_) => "BACKUP FILE",
        SettingsRow::Input => "PASTE PATH OR JSON",
        SettingsRow::Import => "IMPORT SELECTED",
        SettingsRow::Reset => "RESET LOCAL STATS",
        SettingsRow::Legacy => "LEGACY JSONL EXPORT",
    }
}

/// Ready-to-render label for one row. The list uses the same text as the
/// clickable hitboxes.
fn row_label(state: &AppState, row: SettingsRow) -> String {
    match row {
        SettingsRow::Export => "[ Export Full Backup ]".to_string(),
        SettingsRow::Backup(index) => {
            let name = state
                .backups
                .get(index)
                .map(|backup| backup.name.as_str())
                .unwrap_or("missing.json");
            format!("◈ {name}")
        }
        SettingsRow::Input => {
            let typed = state.settings_input.trim();
            if typed.is_empty() {
                "[ Paste Path or JSON ]".to_string()
            } else {
                format!("[ {} ]", super::ellipsize(typed, 28))
            }
        }
        SettingsRow::Import => "[ Import Selected ]".to_string(),
        SettingsRow::Reset => "[ Reset Local Stats (Zero Out) ]".to_string(),
        SettingsRow::Legacy => "[ Export Legacy .jsonl ]".to_string(),
    }
}

fn draw_list(canvas: &mut Canvas, view: &View<'_>, l: &SettingsLayout) {
    let count = view.state.settings_row_count();
    let selected = view.state.settings_selection.min(count.saturating_sub(1));
    let scroll = scroll_offset(view.state, i32::from(canvas.width), l.body_bottom);
    let visible = visible_rows(i32::from(canvas.width), l.body_bottom);
    let width = (l.left_x2 - l.left_x1 + 1).max(1);

    for row in 0..visible {
        let index = scroll + row;
        if index >= count {
            break;
        }
        let y = l.body_top + i32::try_from(row).unwrap_or(0);
        let label = row_label(view.state, row_for(view.state, index));
        let text = super::ellipsize(&label, usize::try_from(width).unwrap_or(1));
        let active = index == selected;
        for (offset, ch) in text.chars().enumerate() {
            let x = l.left_x1 + i32::try_from(offset).unwrap_or(0);
            if active {
                canvas.put_shaded(
                    x,
                    y,
                    crate::ui::canvas::safe_glyph(ch),
                    theme::ICE,
                    theme::BAND,
                    true,
                );
            } else {
                canvas.put(
                    x,
                    y,
                    crate::ui::canvas::safe_glyph(ch),
                    if matches!(row_for(view.state, index), SettingsRow::Backup(_)) {
                        theme::TEXT
                    } else {
                        theme::MUTED
                    },
                    false,
                );
            }
        }
    }

    if count == 0 {
        canvas.text(l.left_x1, l.body_top, "No actions", theme::MUTED, false);
    }
}

struct Line {
    text: String,
    color: Color,
    bold: bool,
}

impl Line {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: theme::TEXT,
            bold: false,
        }
    }

    fn muted(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: theme::MUTED,
            bold: false,
        }
    }

    fn heading(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: theme::ICE,
            bold: true,
        }
    }
}

/// Wrap text to the inspector width, accepting embedded newlines and capping
/// the number of rows so a pasted document cannot push the help text away.
fn wrapped(text: &str, width: usize, max_lines: usize, color: Color) -> Vec<Line> {
    let width = width.max(8);
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\n' || ch == '\r' {
            if !current.is_empty() {
                out.push(Line {
                    text: std::mem::take(&mut current),
                    color,
                    bold: false,
                });
                if out.len() >= max_lines {
                    if chars.peek().is_some() {
                        let last = out.last_mut().expect("line");
                        last.text.push_str(" ...");
                    }
                    return out;
                }
            }
            continue;
        }
        current.push(ch);
        if current.chars().count() >= width {
            out.push(Line {
                text: std::mem::take(&mut current),
                color,
                bold: false,
            });
            if out.len() >= max_lines {
                if chars.peek().is_some() {
                    let last = out.last_mut().expect("line");
                    last.text.push_str(" ...");
                }
                return out;
            }
        }
    }
    if !current.is_empty() {
        out.push(Line {
            text: current,
            color,
            bold: false,
        });
    }
    out
}

fn inspector_lines(state: &AppState, row: SettingsRow, width: usize) -> Vec<Line> {
    match row {
        SettingsRow::Export => {
            let saved = state
                .last_backup_path
                .clone()
                .unwrap_or_else(|| "none yet".to_string());
            let mut lines = vec![
                Line::plain("Writes one portable JSON bundle with every session,"),
                Line::plain("exact token metric, tool call, unlocked achievement,"),
                Line::plain("and your equipped title."),
                Line::muted("Folder: <data-dir>/backup/"),
                Line::heading("Last saved"),
            ];
            lines.extend(wrapped(&saved, width, 8, theme::MUTED));
            lines.push(Line::plain("Enter: write the backup now."));
            lines
        }
        SettingsRow::Backup(index) => match state.backups.get(index) {
            Some(backup) => backup_lines(backup, width),
            None => vec![Line::muted("This backup file is no longer available.")],
        },
        SettingsRow::Input => {
            let text = if state.settings_input.is_empty() {
                "empty"
            } else {
                state.settings_input.as_str()
            };
            let mut lines = vec![
                Line::plain("Type or paste an absolute path, a ~/path, or a raw"),
                Line::plain("JSON backup document. This box wins over the list."),
                Line::heading("Current input"),
            ];
            lines.extend(wrapped(text, width, 6, theme::MUTED));
            if state.settings_editing {
                lines.push(Line {
                    text: "EDITING · type, Backspace, Enter or Esc to finish".to_string(),
                    color: theme::AMBER,
                    bold: true,
                });
            } else {
                lines.push(Line::plain("Enter: start editing."));
            }
            lines
        }
        SettingsRow::Import => {
            let target = state.settings_target_ref().unwrap_or("none selected");
            let mut lines = vec![Line::heading("Import target")];
            lines.extend(wrapped(target, width, 6, theme::MUTED));
            lines.push(Line::plain("Enter opens the apply-mode dialog:"));
            lines.push(Line::plain("  1. Merge & Sum Into Current"));
            lines.push(Line::plain("  2. Replace Current Database"));
            lines.push(Line::muted("Replace writes a safety snapshot first."));
            lines
        }
        SettingsRow::Reset => vec![
            Line::plain("Deletes every local event from events.jsonl and the"),
            Line::plain("SQLite mirror, zeroing all charts and achievements."),
            Line::muted("Export a backup first if you need a safety copy."),
            Line {
                text: "Enter opens the confirmation dialog.".to_string(),
                color: theme::NEGATIVE,
                bold: true,
            },
        ],
        SettingsRow::Legacy => vec![
            Line::plain("Writes newline-delimited events used by the drop-in"),
            Line::plain("backup/ folder. Full backups also carry achievements."),
            Line::muted("Enter: write the legacy .jsonl export now."),
        ],
    }
}

fn backup_lines(backup: &BackupChoice, width: usize) -> Vec<Line> {
    let mut lines = vec![
        Line::heading(backup.name.clone()),
        Line::plain(format!(
            "Size {}  ·  Modified {}",
            backup.size_label(),
            backup.modified_label()
        )),
        Line::heading("Path"),
    ];
    lines.extend(wrapped(&backup.path, width, 6, theme::MUTED));
    lines.push(Line::plain("Enter: choose Merge & Sum or Replace."));
    lines
}

fn draw_inspector(canvas: &mut Canvas, view: &View<'_>, l: &SettingsLayout, row: SettingsRow) {
    let inner = (l.right_x2 - l.right_x1 + 1).max(1);
    for (offset, line) in inspector_lines(view.state, row, usize::try_from(inner).unwrap_or(1))
        .into_iter()
        .enumerate()
    {
        let y = l.body_top + i32::try_from(offset).unwrap_or(0);
        if y > l.body_bottom {
            break;
        }
        canvas.text_limit(l.right_x1, y, inner, &line.text, line.color, line.bold);
    }
}

/// Geometry for the two modal dialogs, shared by drawing and hit-testing.
#[derive(Debug, Clone, Copy)]
pub struct ModalLayout {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
    pub merge_y: i32,
    pub replace_y: i32,
    pub confirm_y: i32,
    pub cancel_y: i32,
}

pub fn modal_layout(width: i32, bottom: i32, modal: SettingsModal) -> ModalLayout {
    let w = (width - 14).clamp(34, 76).min((width - 4).max(20));
    let h = match modal {
        SettingsModal::ImportMode => 8,
        SettingsModal::ConfirmReset => 6,
    };
    let x1 = ((width - w) / 2).max(1);
    let x2 = (x1 + w - 1).min(width - 2);
    let available = bottom.saturating_sub(3).max(0);
    let y1 = (3 + (available.saturating_sub(h) + 1) / 2).max(3);
    let y2 = (y1 + h - 1).min(bottom);
    ModalLayout {
        x1,
        y1,
        x2,
        y2,
        merge_y: y1 + 3,
        replace_y: y1 + 4,
        confirm_y: y1 + 3,
        cancel_y: y1 + 5,
    }
}

fn draw_modal(canvas: &mut Canvas, view: &View<'_>, width: i32, bottom: i32, modal: SettingsModal) {
    let m = modal_layout(width, bottom, modal);
    let inner = (m.x2 - m.x1 - 1).max(1);

    // Clear the dialog interior first so no underlying text bleeds through.
    for y in m.y1..=m.y2 {
        for x in m.x1..=m.x2 {
            canvas.put(x, y, ' ', theme::TEXT, false);
        }
    }
    for x in (m.x1 + 1)..m.x2 {
        canvas.add_dirs(x, m.y1, crate::ui::canvas::LEFT | crate::ui::canvas::RIGHT);
        canvas.add_dirs(x, m.y2, crate::ui::canvas::LEFT | crate::ui::canvas::RIGHT);
    }
    for y in (m.y1 + 1)..m.y2 {
        canvas.add_dirs(m.x1, y, crate::ui::canvas::UP | crate::ui::canvas::DOWN);
        canvas.add_dirs(m.x2, y, crate::ui::canvas::UP | crate::ui::canvas::DOWN);
    }
    canvas.add_dirs(
        m.x1,
        m.y1,
        crate::ui::canvas::RIGHT | crate::ui::canvas::DOWN,
    );
    canvas.add_dirs(
        m.x2,
        m.y1,
        crate::ui::canvas::LEFT | crate::ui::canvas::DOWN,
    );
    canvas.add_dirs(m.x1, m.y2, crate::ui::canvas::RIGHT | crate::ui::canvas::UP);
    canvas.add_dirs(m.x2, m.y2, crate::ui::canvas::LEFT | crate::ui::canvas::UP);

    match modal {
        SettingsModal::ImportMode => {
            canvas.text_limit(m.x1 + 2, m.y1 + 1, inner, "APPLY BACKUP", theme::ICE, true);
            let source = view
                .state
                .settings_target_ref()
                .unwrap_or("no source selected");
            canvas.text_limit(
                m.x1 + 2,
                m.y1 + 2,
                inner,
                &super::ellipsize(source, usize::try_from(inner).unwrap_or(1)),
                theme::MUTED,
                false,
            );
            canvas.text_limit(
                m.x1 + 2,
                m.merge_y,
                inner,
                "[ 1. Merge & Sum Into Current ]",
                theme::ACCENT,
                true,
            );
            canvas.text_limit(
                m.x1 + 2,
                m.replace_y,
                inner,
                "[ 2. Replace Current Database ]",
                theme::AMBER,
                true,
            );
            canvas.text_limit(
                m.x1 + 2,
                m.cancel_y,
                inner,
                "[ Esc Cancel ]",
                theme::MUTED,
                false,
            );
        }
        SettingsModal::ConfirmReset => {
            canvas.text_limit(
                m.x1 + 2,
                m.y1 + 1,
                inner,
                "RESET LOCAL STATS",
                theme::NEGATIVE,
                true,
            );
            canvas.text_limit(
                m.x1 + 2,
                m.y1 + 2,
                inner,
                "Deletes every local event and zeroes all stats.",
                theme::TEXT,
                false,
            );
            canvas.text_limit(
                m.x1 + 2,
                m.confirm_y,
                inner,
                "[ Y Confirm Reset ]",
                theme::NEGATIVE,
                true,
            );
            canvas.text_limit(
                m.x1 + 2,
                m.cancel_y,
                inner,
                "[ Esc Cancel ]",
                theme::MUTED,
                false,
            );
        }
    }
}

/// What a click inside the Settings tab resolved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsHit {
    Row(usize),
    ModalMerge,
    ModalReplace,
    ModalConfirmReset,
    ModalCancel,
}

pub fn hit_test(state: &AppState, width: i32, bottom: i32, x: i32, y: i32) -> Option<SettingsHit> {
    if let Some(modal) = state.settings_modal {
        let m = modal_layout(width, bottom, modal);
        if x < m.x1 || x > m.x2 || y < m.y1 || y > m.y2 {
            return None;
        }
        return match modal {
            SettingsModal::ImportMode => {
                if y == m.merge_y {
                    Some(SettingsHit::ModalMerge)
                } else if y == m.replace_y {
                    Some(SettingsHit::ModalReplace)
                } else if y == m.cancel_y {
                    Some(SettingsHit::ModalCancel)
                } else {
                    None
                }
            }
            SettingsModal::ConfirmReset => {
                if y == m.confirm_y {
                    Some(SettingsHit::ModalConfirmReset)
                } else if y == m.cancel_y {
                    Some(SettingsHit::ModalCancel)
                } else {
                    None
                }
            }
        };
    }

    let count = state.settings_row_count();
    let scroll = scroll_offset(state, width, bottom);
    row_at(width, bottom, x, y, scroll, count).map(SettingsHit::Row)
}

/// Activate the current row. Returns true when the view should redraw.
pub fn activate(state: &mut AppState, engine: &Engine) -> bool {
    let now = crate::sources::now_ms();
    match selected_row(state) {
        SettingsRow::Export => {
            engine.export_full_backup(state.equipped_title.clone());
            state.set_banner("Writing full backup to backup/ ...", now);
        }
        SettingsRow::Backup(_) => {}
        SettingsRow::Input => {
            state.settings_editing = true;
        }
        SettingsRow::Import => {
            if state.settings_target_ref().is_some() {
                state.settings_modal = Some(SettingsModal::ImportMode);
            } else {
                state.set_banner("Select a backup or paste a path first", now);
            }
        }
        SettingsRow::Reset => {
            state.settings_modal = Some(SettingsModal::ConfirmReset);
        }
        SettingsRow::Legacy => {
            engine.export_backup();
            state.set_banner("Writing legacy .jsonl export ...", now);
        }
    }
    true
}

/// Maximum size of a pasted backup document or path held in the input box.
/// A full JSON backup can be several megabytes, so the cap is generous while
/// still bounding memory.
const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;

/// Append a bracketed-paste payload to the import box.
pub fn paste_text(state: &mut AppState, text: &str) -> bool {
    if state.settings_modal.is_some() {
        return true;
    }
    state.settings_input.clear();
    for ch in text.chars() {
        if state.settings_input.len() + ch.len_utf8() > MAX_INPUT_BYTES {
            break;
        }
        state.settings_input.push(ch);
    }
    state.settings_selection = state.backups.len() + 1;
    state.settings_editing = true;
    true
}

/// Confirm the modal choice. Merge and replace both hand off to the worker.
pub fn confirm_import(state: &mut AppState, engine: &Engine, mode: ImportMode) -> bool {
    let Some(source) = state.settings_target() else {
        state.settings_modal = None;
        state.set_banner("No import source selected", crate::sources::now_ms());
        return true;
    };
    engine.import_backup(source, mode);
    state.settings_modal = None;
    state.settings_editing = false;
    state.set_banner(
        match mode {
            ImportMode::Merge => "Merging backup into the current database ...",
            ImportMode::Replace => "Replacing database after a safety snapshot ...",
        },
        crate::sources::now_ms(),
    );
    true
}

/// Confirm the destructive reset.
pub fn confirm_reset(state: &mut AppState, engine: &Engine) -> bool {
    engine.reset_stats();
    state.settings_modal = None;
    state.settings_editing = false;
    state.set_banner("Zeroing local stats ...", crate::sources::now_ms());
    true
}

/// Apply a resolved mouse hit. Used by the event loop for both list rows and
/// modal buttons.
pub fn apply_hit(state: &mut AppState, engine: &Engine, hit: SettingsHit) -> bool {
    match hit {
        SettingsHit::Row(index) => {
            state.settings_selection = index;
            state.note_settings_row();
            state.settings_editing = false;
            match selected_row(state) {
                SettingsRow::Input => state.settings_editing = true,
                SettingsRow::Backup(_) => {}
                _ => {
                    activate(state, engine);
                }
            }
        }
        SettingsHit::ModalMerge => {
            confirm_import(state, engine, ImportMode::Merge);
        }
        SettingsHit::ModalReplace => {
            confirm_import(state, engine, ImportMode::Replace);
        }
        SettingsHit::ModalConfirmReset => {
            confirm_reset(state, engine);
        }
        SettingsHit::ModalCancel => {
            state.settings_modal = None;
        }
    }
    true
}

/// Keyboard handling for the Settings tab. Returns true when the key was
/// consumed; false lets the global shortcuts (digits, Tab, `w`, `q`, ...) run.
pub fn handle_key(state: &mut AppState, engine: &Engine, code: KeyCode) -> bool {
    if let Some(modal) = state.settings_modal {
        match (modal, code) {
            (_, KeyCode::Esc) => state.settings_modal = None,
            (SettingsModal::ImportMode, KeyCode::Char('1'))
            | (SettingsModal::ImportMode, KeyCode::Enter) => {
                confirm_import(state, engine, ImportMode::Merge);
            }
            (SettingsModal::ImportMode, KeyCode::Char('2')) => {
                confirm_import(state, engine, ImportMode::Replace);
            }
            (SettingsModal::ConfirmReset, KeyCode::Char('y'))
            | (SettingsModal::ConfirmReset, KeyCode::Char('Y'))
            | (SettingsModal::ConfirmReset, KeyCode::Enter) => {
                confirm_reset(state, engine);
            }
            _ => {}
        }
        return true;
    }

    if state.settings_editing {
        match code {
            KeyCode::Esc | KeyCode::Enter => state.settings_editing = false,
            KeyCode::Backspace => {
                state.settings_input.pop();
            }
            KeyCode::Up => {
                state.settings_editing = false;
                state.move_settings_selection(-1);
            }
            KeyCode::Down => {
                state.settings_editing = false;
                state.move_settings_selection(1);
            }
            KeyCode::Char(ch)
                if !ch.is_control() && state.settings_input.len() < MAX_INPUT_BYTES =>
            {
                state.settings_input.push(ch);
            }
            _ => {}
        }
        return true;
    }

    match code {
        KeyCode::Up => state.move_settings_selection(-1),
        KeyCode::Down => state.move_settings_selection(1),
        KeyCode::PageUp => state.move_settings_selection(-5),
        KeyCode::PageDown => state.move_settings_selection(5),
        KeyCode::Home => {
            state.settings_selection = 0;
            state.note_settings_row();
        }
        KeyCode::End => {
            state.settings_selection = state.settings_row_count().saturating_sub(1);
            state.note_settings_row();
        }
        KeyCode::Enter => {
            activate(state, engine);
        }
        KeyCode::Char('/') => {
            state.settings_selection = state.backups.len() + 1;
            state.settings_editing = true;
        }
        KeyCode::Char('e') => {
            state.settings_selection = 0;
            activate(state, engine);
        }
        KeyCode::Char('i') => {
            state.settings_selection = state.backups.len() + 2;
            activate(state, engine);
        }
        KeyCode::Char('x') => {
            state.settings_selection = state.backups.len() + 3;
            state.settings_modal = Some(SettingsModal::ConfirmReset);
        }
        KeyCode::Char('l') => {
            state.settings_selection = state.settings_row_count().saturating_sub(1);
            activate(state, engine);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::{CostTotals, TokenCounts, UsageTotals};
    use crate::core::time_window::{Tab, TimeWindow};
    use crate::dataset::store::Summary as StoreSummary;

    fn backup(name: &str, size: u64) -> BackupChoice {
        BackupChoice {
            name: name.to_string(),
            path: format!("/tmp/{name}"),
            size,
            modified_ms: 1_797_000_000_000,
        }
    }

    fn summary() -> StoreSummary {
        let mut summary = StoreSummary::empty(TimeWindow::AllTime, 1_797_000_000_000);
        summary.totals = UsageTotals {
            tokens: TokenCounts {
                input: 1_000,
                output: 200,
                ..TokenCounts::default()
            },
            messages: 2,
            tool_calls: 1,
            sessions: 1,
        };
        summary.cost = CostTotals::default();
        summary
    }

    fn state() -> AppState {
        let mut state = AppState {
            tab: Tab::Settings,
            backups: vec![backup(
                "nodeai_full_backup_host_20261212_101010.json",
                4_096,
            )],
            last_backup_path: Some("/home/u/NodeAI/nodeai_data/backup/full.json".to_string()),
            ..AppState::default()
        };
        state.settings_selection = 1;
        state.settings_backup =
            Some("/tmp/nodeai_full_backup_host_20261212_101010.json".to_string());
        state
    }

    #[test]
    fn rows_map_export_backups_and_actions() {
        let state = state();
        assert_eq!(state.settings_row_count(), 6);
        assert_eq!(row_for(&state, 0), SettingsRow::Export);
        assert_eq!(row_for(&state, 1), SettingsRow::Backup(0));
        assert_eq!(row_for(&state, 2), SettingsRow::Input);
        assert_eq!(row_for(&state, 3), SettingsRow::Import);
        assert_eq!(row_for(&state, 4), SettingsRow::Reset);
        assert_eq!(row_for(&state, 5), SettingsRow::Legacy);

        // Moving from the backup row to Import keeps the selected target.
        let mut moving = state.clone();
        assert_eq!(
            moving.settings_target().as_deref(),
            Some("/tmp/nodeai_full_backup_host_20261212_101010.json")
        );
        moving.move_settings_selection(2);
        assert_eq!(selected_row(&moving), SettingsRow::Import);
        assert_eq!(
            moving.settings_target().as_deref(),
            Some("/tmp/nodeai_full_backup_host_20261212_101010.json")
        );
    }

    #[test]
    fn renders_export_import_and_selected_backup() {
        let summary = summary();
        let state = state();
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(120, 38);
        draw(&mut canvas, &view, 120, 34);
        let plain = canvas.to_plain();
        assert!(
            plain.contains("[11 Settings]") || plain.contains("SETTINGS"),
            "{plain}"
        );
        assert!(plain.contains("Export Full Backup"), "{plain}");
        assert!(plain.contains("Import Selected"), "{plain}");
        assert!(plain.contains("Reset Local Stats"), "{plain}");
        assert!(plain.contains("BACKUP FILE"), "{plain}");
        assert!(plain.contains("4.0 KB"), "{plain}");
        assert!(!plain.contains('?'), "unsafe glyph:\n{plain}");
    }

    #[test]
    fn small_terminal_renders_without_unsafe_glyphs() {
        let summary = summary();
        let state = state();
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(68, 16);
        draw(&mut canvas, &view, 68, 12);
        let plain = canvas.to_plain();
        assert!(plain.contains("SETTINGS"), "{plain}");
        assert!(!plain.contains('?'), "unsafe glyph:\n{plain}");
    }

    #[test]
    fn paste_fills_the_input_and_focuses_it() {
        let mut state = state();
        paste_text(&mut state, "/tmp/backup file.json");
        assert_eq!(state.settings_input, "/tmp/backup file.json");
        assert!(state.settings_editing);
        assert_eq!(state.settings_selection, state.backups.len() + 1);
        assert_eq!(
            state.settings_target().as_deref(),
            Some("/tmp/backup file.json")
        );
        state.settings_modal = Some(SettingsModal::ImportMode);
        paste_text(&mut state, "ignored");
        assert_eq!(state.settings_input, "/tmp/backup file.json");
    }

    #[test]
    fn modal_hit_testing_matches_drawn_rows() {
        let mut state = state();
        state.settings_selection = 2;
        state.settings_modal = Some(SettingsModal::ImportMode);
        let width = 120;
        let bottom = 34;
        let m = modal_layout(width, bottom, SettingsModal::ImportMode);
        assert_eq!(
            hit_test(&state, width, bottom, m.x1 + 3, m.merge_y),
            Some(SettingsHit::ModalMerge)
        );
        assert_eq!(
            hit_test(&state, width, bottom, m.x1 + 3, m.replace_y),
            Some(SettingsHit::ModalReplace)
        );
        assert_eq!(
            hit_test(&state, width, bottom, m.x1 + 3, m.cancel_y),
            Some(SettingsHit::ModalCancel)
        );
    }

    #[test]
    fn modal_renders_joined_border_and_both_apply_modes() {
        let summary = summary();
        let mut state = state();
        state.settings_selection = 2;
        state.settings_modal = Some(SettingsModal::ImportMode);
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(120, 38);
        draw(&mut canvas, &view, 120, 34);
        let plain = canvas.to_plain();
        assert!(plain.contains("APPLY BACKUP"), "{plain}");
        assert!(plain.contains("1. Merge & Sum Into Current"), "{plain}");
        assert!(plain.contains("2. Replace Current Database"), "{plain}");
        assert!(plain.contains("[ Esc Cancel ]"), "{plain}");
        assert!(plain.contains('┌') && plain.contains('┐'), "{plain}");
        assert!(!plain.contains('?'), "unsafe glyph:\n{plain}");
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("{plain}");
        }

        state.settings_modal = Some(SettingsModal::ConfirmReset);
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut reset = Canvas::new(120, 38);
        draw(&mut reset, &view, 120, 34);
        let plain = reset.to_plain();
        assert!(plain.contains("RESET LOCAL STATS"), "{plain}");
        assert!(plain.contains("[ Y Confirm Reset ]"), "{plain}");
        assert!(!plain.contains('?'), "unsafe glyph:\n{plain}");
    }

    #[test]
    fn list_hit_testing_selects_rows() {
        let state = state();
        let width = 120;
        let bottom = 34;
        let l = layout(width, bottom);
        assert_eq!(
            hit_test(&state, width, bottom, l.left_x1 + 1, l.body_top),
            Some(SettingsHit::Row(0))
        );
        assert_eq!(
            hit_test(&state, width, bottom, l.left_x1 + 1, l.body_top + 1),
            Some(SettingsHit::Row(1))
        );
    }
}
