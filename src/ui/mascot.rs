//! Cute round blob mascot with blinking eyes, floating frames, and the
//! currently equipped title badge.
//!
//! The orb is drawn from compact block art; the eyes are overlaid at runtime so
//! a periodic blink and the floating offset can animate on every redraw. Braille
//! sparkles orbit the mascot and shift with the animation frame.

use crate::ui::canvas::Canvas;
use crate::ui::theme;

/// Full orb body (24 columns, 10 rows). `o` marks the eye row.
const FULL_ART: [&str; 10] = [
    "     ▄▄▄        ▄▄▄     ",
    "    █████      █████    ",
    "  ▄█████████████████▄   ",
    " ██████████████████████ ",
    "████████████████████████",
    "███████o██████o███████  ",
    "████████████████████████",
    " ██████████████████████ ",
    "  ▀██████████████████▀  ",
    "    ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀    ",
];

/// Medium orb (18 columns, 7 rows) for tighter panels.
const MEDIUM_ART: [&str; 7] = [
    "    ▄▄      ▄▄    ",
    "  ▄██████████████▄",
    " ██████████████████ ",
    "████████████████████",
    "██████o██████o█████",
    " ██████████████████ ",
    "   ▀████████████▀  ",
];

/// Mini orb (10 columns, 4 rows) for very small terminals.
const MINI_ART: [&str; 4] = ["  ▄▄  ▄▄  ", " ████████ ", "███o██o███", " ▀▀▀▀▀▀▀▀ "];

const SPARKLES: [char; 6] = ['⠂', '⠒', '⠲', '⠖', '⢀', '⡀'];

/// True when the eyes should be closed on this animation frame.
pub fn blinking(now_ms: i64) -> bool {
    now_ms.rem_euclid(4200) < 360
}

/// Vertical float offset: the mascot drifts one row every 900 ms.
pub fn float_offset(now_ms: i64) -> i32 {
    if now_ms.rem_euclid(900) < 450 {
        0
    } else {
        1
    }
}

/// Draw the mascot inside the given panel box and return the rows used
/// (orb + title badge). The caller owns the surrounding borders.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    now_ms: i64,
    title: &str,
    prestige: bool,
) -> i32 {
    if width <= 0 || height <= 0 {
        return 0;
    }

    let (art, _tier) = if width >= 26 && height >= 12 {
        (FULL_ART.as_slice(), 0)
    } else if width >= 20 && height >= 9 {
        (MEDIUM_ART.as_slice(), 1)
    } else if width >= 11 && height >= 6 {
        (MINI_ART.as_slice(), 2)
    } else {
        (MINI_ART.as_slice(), 3)
    };

    let art_height = i32::try_from(art.len()).unwrap_or(0);
    let art_width = art.iter().map(|row| row.chars().count()).max().unwrap_or(0) as i32;
    let badge_rows = if height >= art_height + 2 { 2 } else { 1 };
    let max_float = (height - art_height - badge_rows).clamp(0, 1);
    let float_y = if max_float > 0 {
        float_offset(now_ms)
    } else {
        0
    };

    let art_x = x + ((width - art_width) / 2).max(0);
    let art_y = y + float_y;
    let blink = blinking(now_ms);

    // Ground shadow between the orb and the badge.
    if art_y + art_height < y + height {
        let shadow_width = (art_width * 2 / 3).max(4);
        let shadow_x = art_x + (art_width - shadow_width) / 2;
        for index in 0..shadow_width {
            let ch = if index % 2 == 0 { '·' } else { ' ' };
            canvas.put(
                shadow_x + index,
                art_y + art_height,
                ch,
                theme::FAINT,
                false,
            );
        }
    }

    for (row_index, row) in art.iter().enumerate() {
        let row_width = row.chars().count() as i32;
        let row_x = x + ((width - row_width) / 2).max(0);
        let body_color = match row_index {
            0 | 1 => theme::HEAT_4,
            2..=3 => theme::HEAT_3,
            4..=5 => theme::HEAT_3,
            _ => theme::HEAT_2,
        };
        let mut eye_row = false;
        for (offset, ch) in row.chars().enumerate() {
            let column = row_x + i32::try_from(offset).unwrap_or(0);
            match ch {
                'o' => {
                    eye_row = true;
                    canvas.put(column, art_y + row_index as i32, '█', body_color, false);
                }
                ' ' => {}
                other => {
                    let glyph = match other {
                        '#' => '█',
                        value => value,
                    };
                    canvas.put(column, art_y + row_index as i32, glyph, body_color, false);
                }
            }
        }
        if eye_row {
            let eye_y = art_y + row_index as i32;
            let eye_char = if blink { '─' } else { '●' };
            for eye_x in [row_x + row_width / 3, row_x + row_width * 2 / 3] {
                canvas.put(eye_x, eye_y, eye_char, theme::ICE, true);
            }
            // Tiny whiskers when the panel has room outside the orb.
            if art_x - 2 > x {
                canvas.put(art_x - 2, eye_y + 1, '·', theme::ICE, false);
                canvas.put(art_x - 1, eye_y + 1, '·', theme::FAINT, false);
            }
            if art_x + art_width + 1 < x + width {
                canvas.put(art_x + art_width + 1, eye_y + 1, '·', theme::ICE, false);
                canvas.put(art_x + art_width, eye_y + 1, '·', theme::FAINT, false);
            }
        }
    }

    // Braille sparkles orbiting the orb.
    let phase = usize::try_from((now_ms / 140).rem_euclid(6)).unwrap_or(0);
    let sparkle_positions = [
        (art_x - 2, art_y + 1),
        (art_x + art_width + 1, art_y + 2),
        (art_x + 1, art_y + art_height + 1),
    ];
    for (index, (sx, sy)) in sparkle_positions.iter().enumerate() {
        if *sx >= x && *sx < x + width && *sy >= y && *sy < y + height {
            let ch = SPARKLES[(phase + index) % SPARKLES.len()];
            let color = if index % 2 == 0 {
                theme::ICE
            } else {
                theme::HEAT_4
            };
            canvas.put(*sx, *sy, ch, color, false);
        }
    }

    // Equipped title badge.
    let badge = if title.trim().is_empty() {
        "[ NodeAI ]".to_string()
    } else {
        format!("[ {title} ]")
    };
    let badge: String = badge
        .chars()
        .take(usize::try_from(width).unwrap_or(0))
        .collect();
    let badge_width = badge.chars().count() as i32;
    let badge_x = x + ((width - badge_width) / 2).max(0);
    let badge_y = art_y + art_height + 1;
    let badge_color = if prestige {
        theme::ROYAL_GOLD
    } else {
        theme::ICE
    };
    if badge_y < y + height {
        canvas.text(badge_x, badge_y, &badge, badge_color, true);
    }

    // Report every row the panel consumed, including the floating offset and
    // the shadow row above the badge, so callers never overlap the next block.
    let used = (art_y - y) + art_height + 1;
    let used = if badge_y < y + height { used + 1 } else { used };
    used.max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mascot_renders_eyes_and_title_badge() {
        let mut canvas = Canvas::new(40, 16);
        let rows = draw(&mut canvas, 1, 1, 36, 14, 1000, "AI Lord", false);
        assert!(rows >= 10);
        let plain = canvas.to_plain();
        assert!(plain.contains('●'), "expected open eyes:\n{plain}");
        assert!(
            plain.contains("[ AI Lord ]"),
            "missing title badge:\n{plain}"
        );
        assert!(plain.contains('█'));
    }

    #[test]
    fn mascot_blinks_and_floats() {
        assert!(blinking(0));
        assert!(!blinking(1000));
        let mut open = Canvas::new(40, 16);
        draw(&mut open, 1, 1, 36, 14, 1000, "Blob", false);
        let mut closed = Canvas::new(40, 16);
        draw(&mut closed, 1, 1, 36, 14, 0, "Blob", false);
        assert!(open.to_plain().contains('●'));
        assert!(closed.to_plain().contains('─'));
        assert_ne!(float_offset(0), float_offset(500));
    }

    #[test]
    fn mascot_survives_tiny_panels() {
        let mut canvas = Canvas::new(12, 6);
        let rows = draw(&mut canvas, 0, 0, 10, 6, 500, "Tiny", false);
        assert!(rows > 0);
        assert!(!canvas.to_plain().contains('?'));
    }
}
