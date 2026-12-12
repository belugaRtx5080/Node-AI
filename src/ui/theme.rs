//! Dashboard palette. Pitch black, dark slate borders, off-white text, and a
//! restrained blue accent.

use crossterm::style::Color;

pub const BACKGROUND: Color = Color::Rgb { r: 5, g: 5, b: 8 };
pub const BORDER: Color = Color::Rgb {
    r: 30,
    g: 36,
    b: 48,
};
pub const TEXT: Color = Color::Rgb {
    r: 226,
    g: 232,
    b: 240,
};
pub const ACCENT: Color = Color::Rgb {
    r: 59,
    g: 130,
    b: 246,
};
pub const MUTED: Color = Color::Rgb {
    r: 110,
    g: 122,
    b: 140,
};
pub const FAINT: Color = Color::Rgb {
    r: 55,
    g: 64,
    b: 80,
};

/// Ice-blue data visualization ramp. Intensity levels run from a near-black
/// deep blue (`HEAT_0`) up to a crisp ice highlight (`HEAT_5`). The brighter
/// steps mirror the core accent palette used across the dashboard.
pub const HEAT_0: Color = Color::Rgb {
    r: 14,
    g: 22,
    b: 40,
};
pub const HEAT_1: Color = Color::Rgb {
    r: 30,
    g: 58,
    b: 138,
};
pub const HEAT_2: Color = Color::Rgb {
    r: 37,
    g: 99,
    b: 235,
};
pub const HEAT_3: Color = Color::Rgb {
    r: 59,
    g: 130,
    b: 246,
};
pub const HEAT_4: Color = Color::Rgb {
    r: 96,
    g: 165,
    b: 250,
};
pub const HEAT_5: Color = Color::Rgb {
    r: 147,
    g: 197,
    b: 253,
};

/// Brightest ice-blue highlight used for emphasized values.
pub const ICE: Color = HEAT_5;

/// Warm amber/orange ramp used by the `[7 Trends]` bar charts. The two bright
/// steps mirror the battery-activity inspired design language: `#F59E0B` for
/// the body of a bar and `#FB923C` for highlights and hovered columns.
pub const AMBER: Color = Color::Rgb {
    r: 245,
    g: 158,
    b: 11,
};
pub const ORANGE: Color = Color::Rgb {
    r: 251,
    g: 146,
    b: 60,
};
/// Muted amber used for the shaded moving-average area.
pub const AMBER_DIM: Color = Color::Rgb {
    r: 120,
    g: 74,
    b: 12,
};
/// Barely visible amber used for background shading and trendlines.
pub const AMBER_FAINT: Color = Color::Rgb {
    r: 74,
    g: 47,
    b: 14,
};
/// Alternating dark column band drawn behind the trends chart.
pub const BAND: Color = Color::Rgb {
    r: 11,
    g: 14,
    b: 20,
};

/// Delta indicators: growth is mint green, decline is soft red.
pub const POSITIVE: Color = Color::Rgb {
    r: 52,
    g: 211,
    b: 153,
};

/// Emerald growth ramp used by the `[8 Growth]` cumulative curves.
/// `#10B981` body, `#34D399` highlight, `#6EE7B7` peak, plus a deep
/// emerald tint for the shaded area beneath each line.
pub const GROWTH_1: Color = Color::Rgb {
    r: 16,
    g: 185,
    b: 129,
};
pub const GROWTH_2: Color = Color::Rgb {
    r: 52,
    g: 211,
    b: 153,
};
pub const GROWTH_3: Color = Color::Rgb {
    r: 110,
    g: 231,
    b: 183,
};
pub const GROWTH_FILL: Color = Color::Rgb { r: 6, g: 78, b: 59 };
pub const NEGATIVE: Color = Color::Rgb {
    r: 248,
    g: 113,
    b: 113,
};

/// Secret prestige palette unlocked by the `AI Overlord` milestone.
pub const ROYAL_GOLD: Color = Color::Rgb {
    r: 222,
    g: 184,
    b: 66,
};
pub const ELECTRIC_CYAN: Color = Color::Rgb {
    r: 0,
    g: 226,
    b: 255,
};
