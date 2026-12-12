//! `[9 Models Hub]`: interactive model inspector.
//!
//! The left pane lists every detected model plus every catalog tier that has no
//! usage yet, with a family icon, the clean model name, and exact total tokens.
//! Selecting a row (click, arrow keys, or mouse wheel) fills the right pane
//! with the resolved pricing tier, exact token breakdown, USD burned, a mini
//! Braille usage and spend chart, and the harnesses/tools that drove it.

use crate::core::metrics::{
    format_int, format_percent, format_usd_micros, CostTotals, UsageTotals,
};
use crate::core::time_window::AppState;
use crate::dataset::store::{ModelProfile, Summary};
use crate::pricing::catalog::CATALOG;
use crate::pricing::normalize::display_name;
use crate::pricing::{format_rate, Family, PriceRule};
use crate::ui::canvas::{safe_glyph, Canvas};
use crate::ui::charts;
use crate::ui::render::View;
use crate::ui::theme;

/// One selectable row in the left pane.
#[derive(Debug, Clone, Copy)]
pub enum HubEntry<'a> {
    /// A model with recorded usage in the active window.
    Model(&'a ModelProfile),
    /// A catalog tier with no usage in the active window.
    Tier(&'static PriceRule),
}

impl HubEntry<'_> {
    /// Stable selection key. The provider keeps local and hosted routes apart
    /// when the same weights are served through both.
    pub fn key(&self) -> String {
        match self {
            HubEntry::Model(profile) => format!("m:{}|{}", profile.provider, profile.name),
            HubEntry::Tier(rule) => format!("t:{}", rule.id),
        }
    }

    fn icon(&self) -> char {
        self.family().icon()
    }

    fn family(&self) -> Family {
        match self {
            HubEntry::Model(profile) => profile.price.family,
            HubEntry::Tier(rule) => rule.family,
        }
    }

    fn name(&self) -> String {
        match self {
            HubEntry::Model(profile) => display_name(&profile.name),
            HubEntry::Tier(rule) => rule.display.to_string(),
        }
    }

    fn price(&self) -> &'static PriceRule {
        match self {
            HubEntry::Model(profile) => profile.price,
            HubEntry::Tier(rule) => rule,
        }
    }

    fn tokens(&self) -> u64 {
        match self {
            HubEntry::Model(profile) => profile.totals.tokens.total(),
            HubEntry::Tier(_) => 0,
        }
    }
}

/// Build the complete hub list: detected models first (ranked by tokens), then
/// catalog tiers that no detected model resolved to.
pub fn entries(summary: &Summary) -> Vec<HubEntry<'_>> {
    let mut out: Vec<HubEntry<'_>> = summary.model_profiles.iter().map(HubEntry::Model).collect();
    let matched: Vec<&str> = summary
        .model_profiles
        .iter()
        .map(|profile| profile.price.id)
        .collect();
    for rule in CATALOG {
        if !matched.contains(&rule.id) {
            out.push(HubEntry::Tier(rule));
        }
    }
    out
}

/// Layout shared by rendering and mouse hit-testing.
#[derive(Debug, Clone, Copy)]
pub struct HubLayout {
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

pub fn layout(width: i32, bottom: i32) -> HubLayout {
    let left = 3;
    let right = (width - 3).max(left + 2);
    let content = (right - left + 1).max(12);
    let pane = (content * 2 / 5)
        .clamp(22, 44)
        .min(content.saturating_sub(18))
        .max(14);
    let split = left + pane;
    HubLayout {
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

/// Effective scroll offset, clamped so the selected row is always visible.
pub fn scroll_offset(state: &AppState, entries: &[HubEntry<'_>], width: i32, bottom: i32) -> usize {
    if entries.is_empty() {
        return 0;
    }
    let visible = visible_rows(width, bottom);
    let selected = selected_index(state, entries).min(entries.len() - 1);
    let scroll = state
        .models_hub_scroll
        .min(entries.len().saturating_sub(visible));
    if selected < scroll {
        selected
    } else if selected >= scroll + visible {
        selected + 1 - visible
    } else {
        scroll
    }
}

/// Index of the selected row. Falls back to the first row.
pub fn selected_index(state: &AppState, entries: &[HubEntry<'_>]) -> usize {
    state
        .models_hub_selection
        .as_deref()
        .and_then(|key| entries.iter().position(|entry| entry.key() == key))
        .unwrap_or(0)
}

/// Move the selection by `delta` rows and keep it inside the visible band.
pub fn move_selection(
    state: &mut AppState,
    entries: &[HubEntry<'_>],
    delta: isize,
    width: i32,
    bottom: i32,
) {
    if entries.is_empty() {
        return;
    }
    let current = selected_index(state, entries) as isize;
    let last = entries.len() as isize - 1;
    let next = (current + delta).clamp(0, last) as usize;
    state.models_hub_selection = Some(entries[next].key());
    ensure_visible(state, entries, width, bottom);
}

/// Select a specific row index.
pub fn select(
    state: &mut AppState,
    entries: &[HubEntry<'_>],
    index: usize,
    width: i32,
    bottom: i32,
) {
    if let Some(entry) = entries.get(index) {
        state.models_hub_selection = Some(entry.key());
        ensure_visible(state, entries, width, bottom);
    }
}

fn ensure_visible(state: &mut AppState, entries: &[HubEntry<'_>], width: i32, bottom: i32) {
    if entries.is_empty() {
        state.models_hub_scroll = 0;
        return;
    }
    let visible = visible_rows(width, bottom);
    let selected = selected_index(state, entries).min(entries.len() - 1);
    let scroll = state
        .models_hub_scroll
        .min(entries.len().saturating_sub(visible));
    state.models_hub_scroll = if selected < scroll {
        selected
    } else if selected >= scroll + visible {
        selected + 1 - visible
    } else {
        scroll
    };
}

/// Map a mouse cell inside the left pane to an entry index.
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
            "Not enough space for the Models Hub.",
            theme::MUTED,
            false,
        );
        return;
    }

    let l = layout(width, bottom);
    let list = entries(view.summary);
    let selected = selected_index(view.state, &list);
    let detected = view.summary.model_profiles.len();
    let catalog = list.len().saturating_sub(detected);

    canvas.separator(l.top_sep);
    canvas.separator(l.head_sep);
    canvas.vline(l.split, l.header_y, bottom + 1);
    canvas.add_dirs(l.split, l.top_sep, crate::ui::canvas::DOWN);

    let heading = format!(
        "MODELS HUB · {} · {} detected · {} catalog tiers · fuzzy-matched pricing",
        view.state.window.description(),
        format_int(u64::try_from(detected).unwrap_or(0)),
        format_int(u64::try_from(catalog).unwrap_or(0)),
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
        "MODELS · {}",
        format_int(u64::try_from(list.len()).unwrap_or(0))
    );
    canvas.text_limit(
        l.left_x1,
        l.header_y,
        left_inner,
        &left_title,
        theme::MUTED,
        false,
    );
    if left_inner >= 16 {
        let position = format!(
            "{}/{}",
            format_int(u64::try_from(selected + 1).unwrap_or(0)),
            format_int(u64::try_from(list.len().max(1)).unwrap_or(0))
        );
        canvas.right_text(l.left_x2, l.header_y, &position, theme::FAINT, false);
    }

    // Right pane header: family icon, clean name, family chip.
    let right_inner = (l.right_x2 - l.right_x1 + 1).max(1);
    if let Some(entry) = list.get(selected) {
        draw_profile_header(canvas, &l, entry, right_inner);
    }

    draw_list(canvas, view, &l, &list, selected);
    if let Some(entry) = list.get(selected) {
        draw_profile(canvas, view, &l, entry);
    }
}

fn draw_profile_header(canvas: &mut Canvas, l: &HubLayout, entry: &HubEntry<'_>, inner: i32) {
    let family = entry.family();
    let mut x = canvas.text(
        l.right_x1,
        l.header_y,
        &format!("{} ", family.icon()),
        family_color(family),
        true,
    );
    let name = entry.name();
    let chip = format!(" {} ", family.label());
    let chip_width = i32::try_from(chip.chars().count()).unwrap_or(0);
    let name_width = (inner - 2 - chip_width).max(4);
    x = canvas.text_limit(x, l.header_y, name_width, &name, theme::TEXT, true);
    let _ = x;
    canvas.right_text(l.right_x2, l.header_y, &chip, theme::MUTED, false);
}

fn draw_list(
    canvas: &mut Canvas,
    view: &View<'_>,
    l: &HubLayout,
    list: &[HubEntry<'_>],
    selected: usize,
) {
    if list.is_empty() {
        canvas.text(
            l.left_x1,
            l.body_top,
            "No models recorded.",
            theme::MUTED,
            false,
        );
        return;
    }
    let scroll = scroll_offset(view.state, list, i32::from(canvas.width), l.body_bottom);
    let visible = visible_rows(i32::from(canvas.width), l.body_bottom);
    let width = l.left_x2 - l.left_x1 + 1;

    for row in 0..visible {
        let index = scroll + row;
        let Some(entry) = list.get(index) else {
            break;
        };
        let y = l.body_top + i32::try_from(row).unwrap_or(0);
        draw_list_row(canvas, l.left_x1, width, y, entry, index == selected);
    }
}

fn draw_list_row(
    canvas: &mut Canvas,
    x: i32,
    width: i32,
    y: i32,
    entry: &HubEntry<'_>,
    selected: bool,
) {
    let family = entry.family();
    let tokens = if entry.tokens() == 0 && matches!(entry, HubEntry::Tier(_)) {
        "catalog".to_string()
    } else {
        format_int(entry.tokens())
    };
    let name = entry.name();
    let name_room =
        usize::try_from(width - 2 - i32::try_from(tokens.chars().count()).unwrap_or(0) - 1)
            .unwrap_or(1)
            .max(1);
    let name = super::ellipsize(&name, name_room);
    let mut line = format!("{} {}", family.icon(), name);
    let used = i32::try_from(line.chars().count()).unwrap_or(0);
    let token_width = i32::try_from(tokens.chars().count()).unwrap_or(0);
    let pad = (width - used - token_width).max(1);
    line.push_str(&" ".repeat(usize::try_from(pad).unwrap_or(1)));
    line.push_str(&tokens);

    let background = theme::BAND;
    let text_color = if selected {
        theme::ICE
    } else if matches!(entry, HubEntry::Tier(_)) {
        theme::MUTED
    } else {
        theme::TEXT
    };
    let icon_color = if selected {
        theme::ICE
    } else {
        family_color(family)
    };

    let end = x + width;
    for (offset, ch) in line.chars().enumerate() {
        let cursor = x + i32::try_from(offset).unwrap_or(0);
        if cursor >= end {
            break;
        }
        let fg = if ch == family.icon() && cursor == x {
            icon_color
        } else {
            text_color
        };
        if selected {
            canvas.put_shaded(cursor, y, safe_glyph(ch), fg, background, true);
        } else {
            canvas.put(cursor, y, safe_glyph(ch), fg, false);
        }
    }
}

/// Vertical flow helper for the right pane.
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

    fn line(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        color: crossterm::style::Color,
        bold: bool,
    ) {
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
}

fn draw_profile(canvas: &mut Canvas, view: &View<'_>, l: &HubLayout, entry: &HubEntry<'_>) {
    let rule = entry.price();
    let (totals, cost, free_route, profile): (
        UsageTotals,
        CostTotals,
        bool,
        Option<&ModelProfile>,
    ) = match *entry {
        HubEntry::Model(profile) => (
            profile.totals,
            profile.cost,
            profile.free_route,
            Some(profile),
        ),
        HubEntry::Tier(_) => (UsageTotals::default(), Default::default(), false, None),
    };

    let mut pane = Pane {
        x: l.right_x1,
        inner: (l.right_x2 - l.right_x1 + 1).max(1),
        y: l.body_top,
        bottom: l.body_bottom,
    };
    let compact = pane.inner < 52;
    let cache_hit = format_percent(
        totals.tokens.cache_read,
        totals.tokens.cache_read.saturating_add(totals.tokens.input),
    );

    // Tier identity line, only when there is room for the detail blocks.
    if pane.fits(9) {
        let route = if rule.local {
            "LOCAL REFERENCE"
        } else if free_route {
            "FREE ROUTE · $0.00 ACTUAL"
        } else {
            "HOSTED API"
        };
        let provider = profile
            .map(|profile| {
                if profile.provider.trim().is_empty() {
                    "unknown provider".to_string()
                } else {
                    profile.provider.clone()
                }
            })
            .unwrap_or_else(|| "catalog".to_string());
        let meta = format!(
            "{} · {} · {} · {}",
            rule.vendor, rule.display, provider, route
        );
        pane.line(canvas, &meta, theme::MUTED, false);
        pane.gap();
    }

    // Pricing breakdown.
    let avail = pane.bottom - pane.y + 1;
    let pricing_cap = if avail >= 9 { 5 } else { 3 };
    let pricing_budget = avail.min(pricing_cap);
    if pricing_budget >= 2 {
        pane.line(canvas, "PRICING · USD PER 1M TOKENS", theme::ICE, true);
        let lines = pricing_lines(
            rule,
            compact,
            pane.inner,
            totals.tokens.cache_read,
            &cache_hit,
            cost.cache_saved_micros,
        );
        for line in lines
            .iter()
            .take(usize::try_from(pricing_budget - 1).unwrap_or(0))
        {
            pane.line(canvas, line, theme::TEXT, false);
        }
    }

    // Token breakdown and USD burned.
    let token_budget = (pane.bottom - pane.y + 1).min(5);
    if token_budget >= 2 {
        pane.line(canvas, "TOKENS & SPEND", theme::ICE, true);
        let lines = token_lines(&totals, &cost, &cache_hit, compact);
        for line in lines
            .iter()
            .take(usize::try_from(token_budget - 1).unwrap_or(0))
        {
            let (color, bold) = if line.starts_with("Equivalent") {
                (theme::GROWTH_2, false)
            } else if line.starts_with("Total") || line.starts_with("TOTAL") {
                (theme::TEXT, true)
            } else {
                (theme::TEXT, false)
            };
            pane.line(canvas, line, color, bold);
        }
    }

    // Mini Braille usage and daily spend chart, specific to this model. The
    // chart yields the last few rows to the harness/tool rankings.
    let mut spaced = false;
    let remaining = pane.bottom - pane.y + 1;
    if remaining >= 9 {
        if let Some(profile) = profile {
            let saved_bottom = pane.bottom;
            let reserve = if remaining >= 14 { 9 } else { 3 };
            pane.bottom = (pane.y + remaining - reserve - 1).max(pane.y);
            draw_chart(canvas, view, &mut pane, profile);
            pane.bottom = saved_bottom;
            pane.gap();
            spaced = true;
        }
    }

    // Top harnesses and top tools.
    let needed = if spaced { 2 } else { 3 };
    if pane.fits(needed) {
        if !spaced {
            pane.gap();
        }
        draw_ranked(canvas, &mut pane, profile);
    } else if pane.fits(2) {
        draw_ranked(canvas, &mut pane, profile);
    }
}

fn pricing_lines(
    rule: &PriceRule,
    compact: bool,
    inner: i32,
    cached: u64,
    cache_hit: &str,
    savings_micros: u64,
) -> Vec<String> {
    if compact {
        vec![
            format!(
                "IN {} · OUT {} · CR {}",
                format_rate(rule.input),
                format_rate(rule.output),
                format_rate(rule.cache_read)
            ),
            format!("CACHE HIT {cache_hit} · CACHED {}", format_int(cached)),
        ]
    } else if inner >= 76 {
        vec![
            format!(
                "Input {}    Output {}    Cache read {}    Write {}",
                format_rate(rule.input),
                format_rate(rule.output),
                format_rate(rule.cache_read),
                format_rate(rule.cache_write)
            ),
            format!(
                "Cache hit {cache_hit} · Cached {} tokens · Saves {}",
                format_int(cached),
                format_usd_micros(savings_micros)
            ),
        ]
    } else {
        vec![
            format!(
                "Input {}      Output {}",
                format_rate(rule.input),
                format_rate(rule.output)
            ),
            format!(
                "Cache read {}      Write {}",
                format_rate(rule.cache_read),
                format_rate(rule.cache_write)
            ),
            format!(
                "Cache hit {cache_hit} · Cached {} · Saves {}",
                format_int(cached),
                format_usd_micros(savings_micros)
            ),
        ]
    }
}

fn token_lines(
    totals: &UsageTotals,
    cost: &CostTotals,
    cache_hit: &str,
    compact: bool,
) -> Vec<String> {
    let actual = cost.api_micros;
    let equivalent = cost.local_micros;
    let mut lines = if compact {
        vec![
            format!(
                "IN {} · OUT {} · CACHED {}",
                format_int(totals.tokens.input),
                format_int(totals.tokens.output),
                format_int(totals.tokens.cache_read)
            ),
            format!(
                "TOTAL {} · USD BURNED {}",
                format_int(totals.tokens.total()),
                format_usd_micros(actual)
            ),
            format!(
                "REASONING {} · HIT {cache_hit}",
                format_int(totals.tokens.reasoning)
            ),
        ]
    } else {
        vec![
            format!(
                "Input {}   Output {}",
                format_int(totals.tokens.input),
                format_int(totals.tokens.output)
            ),
            format!(
                "Cached {}   Reasoning {}",
                format_int(totals.tokens.cache_read),
                format_int(totals.tokens.reasoning)
            ),
            format!(
                "Total {}   USD BURNED {}",
                format_int(totals.tokens.total()),
                format_usd_micros(actual)
            ),
        ]
    };
    if equivalent > 0 {
        lines.push(format!(
            "Equivalent cloud API value {} (actual spend {})",
            format_usd_micros(equivalent),
            format_usd_micros(actual)
        ));
    }
    lines
}

fn draw_ranked(canvas: &mut Canvas, pane: &mut Pane, profile: Option<&ModelProfile>) {
    let Some(profile) = profile else {
        pane.line(
            canvas,
            "TOP HARNESSES · no usage in this window",
            theme::MUTED,
            false,
        );
        pane.line(
            canvas,
            "TOP TOOLS · no usage in this window",
            theme::MUTED,
            false,
        );
        return;
    };

    // Detailed ranked rows when the profile has room; otherwise two compact
    // summary lines that still name the top harness and top tools.
    if pane.fits(6) {
        pane.line(canvas, "TOP HARNESSES", theme::ICE, true);
        for harness in profile.harnesses.iter().take(3) {
            if !pane.fits(1) {
                break;
            }
            pane.line(
                canvas,
                &format!(
                    "  {:<22} {:>15} tok · {} msgs",
                    harness.name,
                    format_int(harness.tokens),
                    format_int(harness.messages)
                ),
                theme::MUTED,
                false,
            );
        }
        pane.gap();
        if pane.fits(2) {
            pane.line(canvas, "TOP TOOLS", theme::ICE, true);
            let parts: Vec<String> = profile
                .tools
                .iter()
                .take(8)
                .map(|tool| format!("{} {}", tool.name, format_int(tool.calls)))
                .collect();
            let text = if parts.is_empty() {
                "  none".to_string()
            } else {
                format!("  {}", parts.join(" · "))
            };
            pane.line(canvas, &text, theme::MUTED, false);
        }
    } else {
        pane.line(canvas, &harness_line(profile), theme::MUTED, false);
        pane.line(canvas, &tool_line(profile), theme::MUTED, false);
    }
}

fn harness_line(profile: &ModelProfile) -> String {
    let parts: Vec<String> = profile
        .harnesses
        .iter()
        .take(2)
        .map(|harness| format!("{} {}", harness.name, format_int(harness.tokens)))
        .collect();
    if parts.is_empty() {
        "TOP HARNESSES · none".to_string()
    } else {
        format!("TOP HARNESSES · {}", parts.join(" · "))
    }
}

fn tool_line(profile: &ModelProfile) -> String {
    let parts: Vec<String> = profile
        .tools
        .iter()
        .take(4)
        .map(|tool| format!("{} {}", tool.name, format_int(tool.calls)))
        .collect();
    if parts.is_empty() {
        "TOP TOOLS · none".to_string()
    } else {
        format!("TOP TOOLS · {}", parts.join(" · "))
    }
}

fn draw_chart(canvas: &mut Canvas, view: &View<'_>, pane: &mut Pane, profile: &ModelProfile) {
    let (usage, spend) = daily_series(view.summary, profile);
    let peak_tokens = usage.iter().copied().max().unwrap_or(0);
    let peak_spend = spend.iter().copied().max().unwrap_or(0);
    let peak_day = usage
        .iter()
        .enumerate()
        .max_by_key(|(_, value)| **value)
        .and_then(|(index, _)| view.summary.by_day.get(index))
        .map(|day| day.date.as_str())
        .unwrap_or("-");

    pane.line(
        canvas,
        &format!(
            "DAILY USAGE & SPEND · PEAK {} TOK ON {} · {} PEAK",
            format_int(peak_tokens),
            peak_day,
            format_usd_micros(peak_spend)
        ),
        theme::ICE,
        true,
    );

    let rows = (pane.bottom - pane.y + 1).clamp(0, 10);
    if rows < 2 {
        return;
    }
    let usage_rows = ((rows * 3 + 4) / 5).clamp(1, (rows - 1).max(1));
    let spend_rows = (rows - usage_rows).max(0);
    let width = pane.inner.max(1);
    charts::braille_curve(
        canvas,
        pane.x,
        pane.y,
        width,
        usage_rows,
        &usage,
        theme::HEAT_3,
    );
    pane.y += usage_rows;
    if spend_rows > 0 {
        charts::braille_curve(
            canvas,
            pane.x,
            pane.y,
            width,
            spend_rows,
            &spend,
            theme::AMBER,
        );
        pane.y += spend_rows;
    }
}

/// Align the model's daily series with the window's day axis so gaps render as
/// zeroes instead of shifting the chart.
fn daily_series(summary: &Summary, profile: &ModelProfile) -> (Vec<u64>, Vec<u64>) {
    let mut usage = Vec::with_capacity(summary.by_day.len());
    let mut spend = Vec::with_capacity(summary.by_day.len());
    let mut cursor = 0usize;
    for day in &summary.by_day {
        while cursor < profile.daily.len() && profile.daily[cursor].date < day.date {
            cursor += 1;
        }
        if cursor < profile.daily.len() && profile.daily[cursor].date == day.date {
            usage.push(profile.daily[cursor].tokens);
            spend.push(profile.daily[cursor].usd_micros);
        } else {
            usage.push(0);
            spend.push(0);
        }
    }
    (usage, spend)
}

fn family_color(family: Family) -> crossterm::style::Color {
    match family {
        Family::DeepSeek => theme::HEAT_4,
        Family::Claude => theme::AMBER,
        Family::Qwen => theme::ICE,
        Family::Mistral => theme::ORANGE,
        Family::Local => theme::GROWTH_2,
        Family::Google => theme::HEAT_5,
        Family::OpenAI => theme::POSITIVE,
        _ => theme::ACCENT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::{CostTotals, TokenCounts};
    use crate::core::time_window::{AppState, Tab, TimeWindow};
    use crate::dataset::store::{DayUsage, ModelDaily, ModelHarnessUsage, ModelProfile, ToolUsage};
    use crate::ui::canvas::Canvas;

    fn day(date: &str, input: u64, usd_micros: u64) -> DayUsage {
        DayUsage {
            date: date.to_string(),
            totals: UsageTotals {
                tokens: TokenCounts {
                    input,
                    ..TokenCounts::default()
                },
                messages: 3,
                tool_calls: 1,
                sessions: 1,
            },
            cost: CostTotals {
                api_micros: usd_micros,
                local_micros: 0,
                cache_saved_micros: 0,
            },
            top_model: "deepseek/deepseek-v4.1-flash-1017".to_string(),
        }
    }

    fn profile() -> ModelProfile {
        let tokens = TokenCounts {
            input: 3_000_000,
            output: 1_500_000,
            cache_read: 9_000_000,
            cache_write: 0,
            reasoning: 10_000,
        };
        ModelProfile {
            name: "deepseek/deepseek-v4.1-flash-1017".to_string(),
            provider: "polza".to_string(),
            totals: UsageTotals {
                tokens,
                messages: 12,
                tool_calls: 4,
                sessions: 3,
            },
            cost: CostTotals {
                api_micros: 1_470_000,
                local_micros: 0,
                cache_saved_micros: 2_000_000,
            },
            price: crate::pricing::table::resolve("polza", "deepseek-v4.1-flash-1017"),
            free_route: false,
            daily: vec![
                ModelDaily {
                    date: "2026-12-10".to_string(),
                    tokens: 2_000_000,
                    usd_micros: 400_000,
                },
                ModelDaily {
                    date: "2026-12-12".to_string(),
                    tokens: 5_000_000,
                    usd_micros: 1_070_000,
                },
            ],
            harnesses: vec![ModelHarnessUsage {
                name: "OpenCode".to_string(),
                tokens: 5_000_000,
                messages: 8,
            }],
            tools: vec![ToolUsage {
                name: "bash".to_string(),
                calls: 4,
            }],
        }
    }

    fn summary() -> Summary {
        let model = profile();
        let mut summary = Summary::empty(TimeWindow::AllTime, 1_797_000_000_000);
        summary.by_day = vec![
            day("2026-12-10", 2_000_000, 400_000),
            day("2026-12-11", 0, 0),
            day("2026-12-12", 5_000_000, 1_070_000),
        ];
        summary.model_profiles = vec![model];
        summary
    }

    fn state() -> AppState {
        AppState {
            tab: Tab::ModelsHub,
            ..AppState::default()
        }
    }

    #[test]
    fn lists_detected_models_before_catalog_tiers() {
        let summary = summary();
        let list = entries(&summary);
        assert!(matches!(list[0], HubEntry::Model(_)));
        assert!(list
            .iter()
            .any(|entry| matches!(entry, HubEntry::Tier(rule) if rule.id == "claude-opus")));
        // The matched tier is not repeated in the catalog section.
        assert!(!list.iter().any(
            |entry| matches!(entry, HubEntry::Tier(rule) if rule.id == "deepseek-v4.1-flash")
        ));
    }

    #[test]
    fn selection_moves_and_clamps() {
        let summary = summary();
        let list = entries(&summary);
        let mut state = state();
        assert_eq!(selected_index(&state, &list), 0);
        move_selection(&mut state, &list, 1, 140, 42);
        assert_eq!(selected_index(&state, &list), 1);
        move_selection(&mut state, &list, -5, 140, 42);
        assert_eq!(selected_index(&state, &list), 0);
        move_selection(&mut state, &list, 9_999, 140, 42);
        assert_eq!(selected_index(&state, &list), list.len() - 1);
    }

    #[test]
    fn renders_pricing_tokens_chart_and_harness_panels() {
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
        let mut canvas = Canvas::new(150, 46);
        draw(&mut canvas, &view, 150, 42);
        let plain = canvas.to_plain();
        assert!(plain.contains("MODELS HUB"), "{plain}");
        assert!(plain.contains("PRICING"), "{plain}");
        assert!(plain.contains("TOKENS & SPEND"), "{plain}");
        assert!(plain.contains("USD BURNED"), "{plain}");
        assert!(plain.contains("DAILY USAGE & SPEND"), "{plain}");
        assert!(plain.contains("TOP HARNESSES"), "{plain}");
        assert!(plain.contains("TOP TOOLS"), "{plain}");
        assert!(plain.contains('◈'), "missing DeepSeek icon:\n{plain}");
        assert!(
            plain.contains("3,000,000"),
            "missing exact input tokens:\n{plain}"
        );
        assert!(
            plain.contains("13,510,000"),
            "missing exact total:\n{plain}"
        );
        assert!(
            plain
                .chars()
                .any(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch)),
            "missing Braille chart:\n{plain}"
        );
    }

    #[test]
    fn clicking_a_row_selects_it() {
        let width = 140;
        let bottom = 42;
        let l = layout(width, bottom);
        let summary = summary();
        let list = entries(&summary);
        let index =
            row_at(width, bottom, l.left_x1 + 2, l.body_top + 2, 0, list.len()).expect("row hit");
        assert_eq!(index, 2);
        let mut state = state();
        select(&mut state, &list, index, width, bottom);
        assert_eq!(selected_index(&state, &list), index);
        assert!(row_at(width, bottom, l.right_x1, l.body_top, 0, list.len()).is_none());
    }

    #[test]
    fn profile_at_100x30_keeps_chart_and_both_rankings() {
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
        let mut canvas = Canvas::new(100, 30);
        draw(&mut canvas, &view, 100, 26);
        let plain = canvas.to_plain();
        assert!(plain.contains("PRICING"), "{plain}");
        assert!(plain.contains("TOKENS & SPEND"), "{plain}");
        assert!(plain.contains("DAILY USAGE & SPEND"), "{plain}");
        assert!(plain.contains("TOP HARNESSES"), "{plain}");
        assert!(plain.contains("TOP TOOLS"), "{plain}");
    }

    #[test]
    fn free_route_profile_reports_zero_spend_and_equivalent_value() {
        let mut summary = summary();
        let mut model = profile();
        model.free_route = true;
        model.cost = CostTotals {
            api_micros: 0,
            local_micros: 1_470_000,
            cache_saved_micros: 2_000_000,
        };
        summary.model_profiles = vec![model];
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
        let mut canvas = Canvas::new(150, 46);
        draw(&mut canvas, &view, 150, 42);
        let plain = canvas.to_plain();
        assert!(plain.contains("USD BURNED $0.00"), "{plain}");
        assert!(
            plain.contains("Equivalent cloud API value $1.47"),
            "{plain}"
        );
        assert!(plain.contains("FREE ROUTE"), "{plain}");
        if std::env::var_os("NODEAI_DUMP").is_some() {
            println!("{plain}");
        }
    }

    #[test]
    fn catalog_tier_selection_renders_rates_without_usage() {
        let summary = summary();
        let list = entries(&summary);
        let index = list
            .iter()
            .position(|entry| matches!(entry, HubEntry::Tier(rule) if rule.id == "claude-opus"))
            .expect("catalog tier");
        let mut state = state();
        select(&mut state, &list, index, 150, 46);
        let view = View {
            summary: &summary,
            state: &state,
            health: &[],
            machine_id: "m-test",
            data_dir: "./nodeai_data",
            stored_events: 0,
            now_ms: 1_797_000_000_000,
        };
        let mut canvas = Canvas::new(150, 46);
        draw(&mut canvas, &view, 150, 42);
        let plain = canvas.to_plain();
        assert!(plain.contains("Claude Opus"), "{plain}");
        assert!(plain.contains("$15.00"), "{plain}");
        assert!(plain.contains("$75.00"), "{plain}");
        assert!(plain.contains("no usage in this window"), "{plain}");
    }
}
