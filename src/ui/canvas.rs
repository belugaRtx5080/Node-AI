//! A small cell canvas with joined Unicode box-drawing lines.
//!
//! Every border cell stores the directions it connects. The final glyph is
//! derived from those directions, so overlapping horizontal and vertical lines
//! become `┌`, `┬`, `┼`, `┴`, and so on without special-casing each layout.

use crossterm::style::Color;

use crate::ui::theme;

pub const UP: u8 = 1;
pub const DOWN: u8 = 2;
pub const LEFT: u8 = 4;
pub const RIGHT: u8 = 8;

/// Border glyph family. `Double` is reserved for the secret prestige theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderStyle {
    Single,
    Double,
}

#[derive(Clone, Copy)]
struct Cell {
    ch: char,
    fg: Color,
    /// Optional per-cell background. `None` means the pitch-black canvas
    /// background; trends charts use it for alternating column bands.
    bg: Option<Color>,
    bold: bool,
    dirs: u8,
}

impl Cell {
    fn blank() -> Self {
        Self {
            ch: ' ',
            fg: theme::TEXT,
            bg: None,
            bold: false,
            dirs: 0,
        }
    }
}

pub struct Canvas {
    pub width: u16,
    pub height: u16,
    cells: Vec<Cell>,
    border: BorderStyle,
    border_color: Color,
    rule_color: Color,
}

impl Canvas {
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            cells: vec![Cell::blank(); usize::from(width) * usize::from(height)],
            border: BorderStyle::Single,
            border_color: theme::BORDER,
            rule_color: theme::BORDER,
        }
    }

    /// Switch between the default slate frame and the royal gold / electric
    /// cyan double-line prestige frame.
    pub fn set_prestige(&mut self, enabled: bool) {
        if enabled {
            self.border = BorderStyle::Double;
            self.border_color = theme::ROYAL_GOLD;
            self.rule_color = theme::ELECTRIC_CYAN;
        } else {
            self.border = BorderStyle::Single;
            self.border_color = theme::BORDER;
            self.rule_color = theme::BORDER;
        }
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= i32::from(self.width) || y >= i32::from(self.height) {
            return None;
        }
        Some(y as usize * usize::from(self.width) + x as usize)
    }

    pub fn put(&mut self, x: i32, y: i32, ch: char, fg: Color, bold: bool) {
        if let Some(index) = self.index(x, y) {
            self.cells[index] = Cell {
                ch,
                fg,
                bg: None,
                bold,
                dirs: 0,
            };
        }
    }

    /// Draw one cell with an explicit background color. Used by the trends
    /// column bands so the pitch-black canvas can alternate with `#0B0E14`.
    pub fn put_shaded(&mut self, x: i32, y: i32, ch: char, fg: Color, bg: Color, bold: bool) {
        if let Some(index) = self.index(x, y) {
            self.cells[index] = Cell {
                ch,
                fg,
                bg: Some(bg),
                bold,
                dirs: 0,
            };
        }
    }

    /// Draw one cell while keeping any background already painted at that
    /// position. Used so bars and the moving-average shade never erase the
    /// alternating column bands behind them.
    pub fn put_on_background(&mut self, x: i32, y: i32, ch: char, fg: Color, bold: bool) {
        if let Some(index) = self.index(x, y) {
            let bg = self.cells[index].bg;
            self.cells[index] = Cell {
                ch,
                fg,
                bg,
                bold,
                dirs: 0,
            };
        }
    }

    /// Fill a rectangle with a background color without disturbing glyphs that
    /// were already drawn. `put` clears the background, so charts call this
    /// before drawing bars.
    pub fn fill_bg(&mut self, x: i32, y: i32, width: i32, height: i32, bg: Color) {
        for row in 0..height.max(0) {
            for column in 0..width.max(0) {
                if let Some(index) = self.index(x + column, y + row) {
                    self.cells[index].bg = Some(bg);
                }
            }
        }
    }

    /// Draw text. Control characters and non-ASCII characters are replaced so
    /// that foreign file names can never break alignment or inject escapes.
    pub fn text(&mut self, x: i32, y: i32, value: &str, fg: Color, bold: bool) -> i32 {
        self.text_limit(x, y, i32::MAX, value, fg, bold)
    }

    pub fn text_limit(
        &mut self,
        x: i32,
        y: i32,
        max_width: i32,
        value: &str,
        fg: Color,
        bold: bool,
    ) -> i32 {
        let mut cursor = x;
        let end = x.saturating_add(max_width.max(0));
        for ch in value.chars() {
            if cursor >= end {
                break;
            }
            self.put(cursor, y, safe_glyph(ch), fg, bold);
            cursor += 1;
        }
        cursor
    }

    /// Draw right-aligned text ending immediately before `x_end`.
    pub fn right_text(&mut self, x_end: i32, y: i32, value: &str, fg: Color, bold: bool) -> i32 {
        let width = i32::try_from(value.chars().count()).unwrap_or(i32::MAX);
        let start = x_end.saturating_sub(width);
        self.text(start, y, value, fg, bold);
        start
    }

    pub fn add_dirs(&mut self, x: i32, y: i32, bits: u8) {
        self.add_dirs_colored(x, y, bits, self.border_color);
    }

    fn add_dirs_colored(&mut self, x: i32, y: i32, bits: u8, color: Color) {
        if let Some(index) = self.index(x, y) {
            let cell = &mut self.cells[index];
            cell.dirs |= bits;
            cell.fg = color;
            if cell.ch == ' ' {
                cell.bold = false;
            }
        }
    }

    pub fn hline(&mut self, x1: i32, x2: i32, y: i32) {
        self.hline_colored(x1, x2, y, self.border_color);
    }

    fn hline_colored(&mut self, x1: i32, x2: i32, y: i32, color: Color) {
        if x2 < x1 {
            return;
        }
        for x in x1..=x2 {
            self.add_dirs_colored(x, y, LEFT | RIGHT, color);
        }
    }

    pub fn vline(&mut self, x: i32, y1: i32, y2: i32) {
        self.vline_colored(x, y1, y2, self.border_color);
    }

    fn vline_colored(&mut self, x: i32, y1: i32, y2: i32, color: Color) {
        if y2 < y1 {
            return;
        }
        for y in y1..=y2 {
            self.add_dirs_colored(x, y, UP | DOWN, color);
        }
    }

    /// Outer frame with correctly joined corners.
    pub fn frame(&mut self) {
        if self.width < 2 || self.height < 2 {
            return;
        }
        let right = i32::from(self.width) - 1;
        let bottom = i32::from(self.height) - 1;
        self.hline(1, right - 1, 0);
        self.hline(1, right - 1, bottom);
        self.vline(0, 1, bottom - 1);
        self.vline(right, 1, bottom - 1);
        self.add_dirs(0, 0, RIGHT | DOWN);
        self.add_dirs(right, 0, LEFT | DOWN);
        self.add_dirs(0, bottom, RIGHT | UP);
        self.add_dirs(right, bottom, LEFT | UP);
    }

    /// Full-width horizontal separator joined to both outer verticals.
    pub fn separator(&mut self, y: i32) {
        if self.width < 2 {
            return;
        }
        let right = i32::from(self.width) - 1;
        self.hline_colored(1, right - 1, y, self.rule_color);
        self.add_dirs_colored(0, y, RIGHT, self.rule_color);
        self.add_dirs_colored(right, y, LEFT, self.rule_color);
    }

    /// Vertical divider that can be joined to the header and footer lines.
    pub fn divider(&mut self, x: i32, y1: i32, y2: i32) {
        self.vline_colored(x, y1, y2, self.rule_color);
    }

    pub fn junction(dirs: u8) -> char {
        Self::junction_style(dirs, BorderStyle::Single)
    }

    pub fn junction_style(dirs: u8, style: BorderStyle) -> char {
        // Bit patterns: UP 1, DOWN 2, LEFT 4, RIGHT 8.
        match style {
            BorderStyle::Single => match dirs {
                0 => ' ',
                12 => '─',
                3 => '│',
                10 => '┌',
                6 => '┐',
                9 => '└',
                5 => '┘',
                14 => '┬',
                13 => '┴',
                11 => '├',
                7 => '┤',
                15 => '┼',
                4 | 8 => '─',
                1 | 2 => '│',
                _ => ' ',
            },
            BorderStyle::Double => match dirs {
                0 => ' ',
                12 => '═',
                3 => '║',
                10 => '╔',
                6 => '╗',
                9 => '╚',
                5 => '╝',
                14 => '╦',
                13 => '╩',
                11 => '╠',
                7 => '╣',
                15 => '╬',
                4 | 8 => '═',
                1 | 2 => '║',
                _ => ' ',
            },
        }
    }

    fn cell_glyph(&self, cell: &Cell) -> char {
        if cell.dirs != 0 {
            Self::junction_style(cell.dirs, self.border)
        } else {
            cell.ch
        }
    }

    /// Serialize a full frame with truecolor ANSI escapes and absolute cursor
    /// positioning. The caller may wrap this in a synchronized-update sequence.
    pub fn to_ansi(&self) -> String {
        let mut out = String::with_capacity(usize::from(self.width) * usize::from(self.height) * 8);
        for y in 0..self.height {
            out.push_str(&format!("\x1b[{};1H", y + 1));
            // Reset styling first so the row always starts from a known state,
            // then paint the pitch-black canvas background.
            out.push_str("\x1b[0m");
            out.push_str(&background_escape());
            let mut last_fg: Option<Color> = None;
            let mut last_bold = false;
            let mut last_bg = Some(theme::BACKGROUND);
            for x in 0..self.width {
                let index = usize::from(y) * usize::from(self.width) + usize::from(x);
                let cell = self.cells[index];
                let bg = cell.bg.unwrap_or(theme::BACKGROUND);
                if last_bg != Some(bg) {
                    out.push_str(&background_escape_for(bg));
                    last_bg = Some(bg);
                }
                if last_fg != Some(cell.fg) {
                    out.push_str(&color_escape(cell.fg));
                    last_fg = Some(cell.fg);
                }
                if last_bold != cell.bold {
                    out.push_str(if cell.bold { "\x1b[1m" } else { "\x1b[22m" });
                    last_bold = cell.bold;
                }
                out.push(self.cell_glyph(&cell));
            }
            out.push_str("\x1b[0m");
        }
        out
    }

    /// Plain text rendering used by `--preview` and unit tests.
    pub fn to_plain(&self) -> String {
        let mut lines = Vec::with_capacity(usize::from(self.height));
        for y in 0..self.height {
            let mut line = String::with_capacity(usize::from(self.width));
            for x in 0..self.width {
                let index = usize::from(y) * usize::from(self.width) + usize::from(x);
                line.push(self.cell_glyph(&self.cells[index]));
            }
            lines.push(line.trim_end().to_string());
        }
        lines.join("\n")
    }
}

fn color_escape(color: Color) -> String {
    match color {
        Color::Rgb { r, g, b } => format!("\x1b[38;2;{r};{g};{b}m"),
        Color::Reset => "\x1b[39m".to_string(),
        other => format!("\x1b[38;5;{:?}m", other),
    }
}

fn background_escape() -> String {
    background_escape_for(theme::BACKGROUND)
}

fn background_escape_for(color: Color) -> String {
    match color {
        Color::Rgb { r, g, b } => format!("\x1b[48;2;{r};{g};{b}m"),
        Color::Reset => "\x1b[49m".to_string(),
        _ => "\x1b[49m".to_string(),
    }
}

/// Curated single-cell glyphs used for status markers, charts, and the mascot.
/// Any other non-ASCII character is replaced so that foreign file names cannot
/// disturb alignment or inject escape sequences.
pub fn safe_glyph(ch: char) -> char {
    if ch.is_ascii() {
        return if ch.is_control() { ' ' } else { ch };
    }
    match ch {
        // Status markers and separators.
        '·' | '•' | '●' | '○' | '◆' | '◇' | '→' | 'Δ' => ch,
        // Model family icons used by the Models Hub.
        '◈' | '✦' | '❖' | '▲' | '⬢' | '◉' | '✧' | '✶' | '✷' | '▴' | '✺' | '❅' | '▸' | '✹' | '◍'
        | '⬣' | '◌' => ch,
        // Block elements, used for bars, the orb mascot, and gauges.
        '▀' | '▁' | '▂' | '▃' | '▄' | '▅' | '▆' | '▇' | '█' | '░' | '▒' | '▓' => {
            ch
        }
        // Heatmap cells.
        '▪' | '▫' => ch,
        // Joining rules may be drawn directly by widgets.
        '─' | '│' => ch,
        // Skill tree branches and expand markers.
        '├' | '└' | '▼' | '▶' => ch,
        // Skill invocation multiplier used by the Skill Tree metrics.
        '×' => ch,
        // Dashed and heavy rules used by the trends average reference line.
        '┄' | '┅' | '╌' | '╍' | '━' | '┉' => ch,
        // Unicode Braille patterns: sparklines and mascot sparkles.
        '\u{2800}'..='\u{28FF}' => ch,
        _ => '?',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_join_into_box_characters() {
        let mut canvas = Canvas::new(20, 8);
        canvas.frame();
        canvas.separator(3);
        canvas.divider(10, 4, 6);
        canvas.add_dirs(10, 3, DOWN);
        canvas.add_dirs(10, 7, UP);
        let plain = canvas.to_plain();
        let rows: Vec<&str> = plain.lines().collect();
        assert!(rows[0].starts_with('┌'));
        assert!(rows[0].ends_with('┐'));
        assert!(rows[3].starts_with('├'));
        assert!(rows[3].ends_with('┤'));
        assert!(rows[3].chars().nth(10) == Some('┬'));
        assert_eq!(rows[4].chars().nth(10), Some('│'));
        assert_eq!(rows[7].chars().nth(10), Some('┴'));
        assert!(rows[7].starts_with('└'));
    }

    #[test]
    fn overlay_keeps_background_bands() {
        let mut canvas = Canvas::new(4, 1);
        canvas.fill_bg(0, 0, 2, 1, theme::BAND);
        canvas.put_on_background(0, 0, '█', theme::AMBER, false);
        let ansi = canvas.to_ansi();
        assert!(ansi.contains("\x1b[48;2;11;14;20m"));
        assert!(ansi.contains("\x1b[38;2;245;158;11m"));
        assert_eq!(canvas.to_plain().chars().next(), Some('█'));
    }

    #[test]
    fn text_never_injects_control_or_wide_glyphs() {
        let mut canvas = Canvas::new(30, 2);
        canvas.text(0, 0, "a\nb\tc\u{1b}d", theme::TEXT, false);
        canvas.text(0, 1, "é界x", theme::TEXT, false);
        let plain = canvas.to_plain();
        assert_eq!(plain.lines().next().unwrap(), "a b c d");
        assert_eq!(plain.lines().nth(1).unwrap(), "??x");
    }
}
