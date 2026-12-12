//! Time window and tab state for the dashboard.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::achievements::Category;
use crate::skills::SkillTree;

const HOUR_MS: i64 = 60 * 60 * 1000;

/// Selectable reporting window. `AllTime` never filters records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TimeWindow {
    Last24h,
    Last7d,
    Last30d,
    AllTime,
}

impl TimeWindow {
    pub const ALL: [TimeWindow; 4] = [
        TimeWindow::Last24h,
        TimeWindow::Last7d,
        TimeWindow::Last30d,
        TimeWindow::AllTime,
    ];

    /// Short label used in the header pills.
    pub fn label(self) -> &'static str {
        match self {
            TimeWindow::Last24h => "24h",
            TimeWindow::Last7d => "7d",
            TimeWindow::Last30d => "30d",
            TimeWindow::AllTime => "All Time",
        }
    }

    /// Longer label used inside content headings.
    pub fn description(self) -> &'static str {
        match self {
            TimeWindow::Last24h => "Last 24 hours",
            TimeWindow::Last7d => "Last 7 days",
            TimeWindow::Last30d => "Last 30 days",
            TimeWindow::AllTime => "All time",
        }
    }

    /// Lower timestamp bound in milliseconds, if the window is bounded.
    pub fn start_ms(self, now_ms: i64) -> Option<i64> {
        match self {
            TimeWindow::Last24h => Some(now_ms.saturating_sub(24 * HOUR_MS)),
            TimeWindow::Last7d => Some(now_ms.saturating_sub(7 * 24 * HOUR_MS)),
            TimeWindow::Last30d => Some(now_ms.saturating_sub(30 * 24 * HOUR_MS)),
            TimeWindow::AllTime => None,
        }
    }

    pub fn includes(self, timestamp_ms: i64, now_ms: i64) -> bool {
        match self.start_ms(now_ms) {
            Some(start) => timestamp_ms >= start,
            None => true,
        }
    }

    /// Cycle to the next window, used by the `w` key binding.
    pub fn next(self) -> Self {
        match self {
            TimeWindow::Last24h => TimeWindow::Last7d,
            TimeWindow::Last7d => TimeWindow::Last30d,
            TimeWindow::Last30d => TimeWindow::AllTime,
            TimeWindow::AllTime => TimeWindow::Last24h,
        }
    }
}

/// Active top-level tab. Numeric labels are rendered as `[1 Overview]` etc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tab {
    Overview,
    Models,
    Daily,
    Projects,
    Charts,
    Achievements,
    Trends,
    Growth,
    ModelsHub,
    SkillTree,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 11] = [
        Tab::Overview,
        Tab::Models,
        Tab::Daily,
        Tab::Projects,
        Tab::Charts,
        Tab::Achievements,
        Tab::Trends,
        Tab::Growth,
        Tab::ModelsHub,
        Tab::SkillTree,
        Tab::Settings,
    ];

    pub fn index(self) -> usize {
        match self {
            Tab::Overview => 1,
            Tab::Models => 2,
            Tab::Daily => 3,
            Tab::Projects => 4,
            Tab::Charts => 5,
            Tab::Achievements => 6,
            Tab::Trends => 7,
            Tab::Growth => 8,
            Tab::ModelsHub => 9,
            Tab::SkillTree => 10,
            Tab::Settings => 11,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Models => "Models",
            Tab::Daily => "Daily",
            Tab::Projects => "Projects",
            Tab::Charts => "Charts",
            Tab::Achievements => "Achievements",
            Tab::Trends => "Trends",
            Tab::Growth => "Growth",
            Tab::ModelsHub => "Models Hub",
            Tab::SkillTree => "Skill Tree",
            Tab::Settings => "Settings",
        }
    }

    /// Ready-to-render header label, for example `[1 Overview]`.
    pub fn numbered_label(self) -> String {
        format!("[{} {}]", self.index(), self.label())
    }

    /// Narrow-terminal label, for example `[1]`. Used when the full strip does
    /// not fit so every tab stays visible and clickable.
    pub fn compact_label(self) -> String {
        format!("[{}]", self.index())
    }

    pub fn from_number(number: u8) -> Option<Self> {
        match number {
            1 => Some(Tab::Overview),
            2 => Some(Tab::Models),
            3 => Some(Tab::Daily),
            4 => Some(Tab::Projects),
            5 => Some(Tab::Charts),
            6 => Some(Tab::Achievements),
            7 => Some(Tab::Trends),
            8 => Some(Tab::Growth),
            9 => Some(Tab::ModelsHub),
            10 => Some(Tab::SkillTree),
            11 => Some(Tab::Settings),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Tab::Overview => Tab::Models,
            Tab::Models => Tab::Daily,
            Tab::Daily => Tab::Projects,
            Tab::Projects => Tab::Charts,
            Tab::Charts => Tab::Achievements,
            Tab::Achievements => Tab::Trends,
            Tab::Trends => Tab::Growth,
            Tab::Growth => Tab::ModelsHub,
            Tab::ModelsHub => Tab::SkillTree,
            Tab::SkillTree => Tab::Settings,
            Tab::Settings => Tab::Overview,
        }
    }
}

/// Period granularity on the `[7 Trends]` tab. Toggled with the `g` key or by
/// clicking the `[ Days ]`, `[ Months ]`, and `[ Years ]` pills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrendPeriod {
    Days,
    Months,
    Years,
}

impl TrendPeriod {
    pub const ALL: [TrendPeriod; 3] = [TrendPeriod::Days, TrendPeriod::Months, TrendPeriod::Years];

    /// Plain label, for example `Days`.
    pub fn label(self) -> &'static str {
        match self {
            TrendPeriod::Days => "Days",
            TrendPeriod::Months => "Months",
            TrendPeriod::Years => "Years",
        }
    }

    /// Ready-to-render pill, for example `[ Days ]`.
    pub fn pill(self) -> String {
        format!("[ {} ]", self.label())
    }

    pub fn next(self) -> Self {
        match self {
            TrendPeriod::Days => TrendPeriod::Months,
            TrendPeriod::Months => TrendPeriod::Years,
            TrendPeriod::Years => TrendPeriod::Days,
        }
    }

    /// Short unit used in delta captions, for example `day over day`.
    pub fn unit(self) -> &'static str {
        match self {
            TrendPeriod::Days => "day",
            TrendPeriod::Months => "month",
            TrendPeriod::Years => "year",
        }
    }
}

/// One interactive chart panel on the `[5 Charts]` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChartKind {
    Timeline,
    CostCache,
    Hourly,
    Harness,
}

impl ChartKind {
    pub fn label(self) -> &'static str {
        match self {
            ChartKind::Timeline => "Token Burn Timeline",
            ChartKind::CostCache => "Cost & Cache Efficiency",
            ChartKind::Hourly => "Hourly Activity",
            ChartKind::Harness => "Harness Share",
        }
    }
}

/// A highlighted bar or data point on the charts tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChartSelection {
    pub kind: ChartKind,
    pub index: usize,
}

/// One backup file surfaced on the `[11 Settings]` tab. This is a plain
/// presentation value; the engine owns all filesystem access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupChoice {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub modified_ms: i64,
}

impl BackupChoice {
    /// Compact byte size for the backup list.
    pub fn size_label(&self) -> String {
        match self.size {
            0..=1023 => format!("{} B", self.size),
            1024..=1_048_575 => format!("{:.1} KB", self.size as f64 / 1024.0),
            1_048_576..=1_073_741_823 => format!("{:.1} MB", self.size as f64 / 1_048_576.0),
            _ => format!("{:.1} GB", self.size as f64 / 1_073_741_824.0),
        }
    }

    /// Local timestamp for the backup list.
    pub fn modified_label(&self) -> String {
        use chrono::TimeZone;
        chrono::Local
            .timestamp_millis_opt(self.modified_ms)
            .single()
            .map(|value| value.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "-".to_string())
    }
}

/// The two modal dialogs owned by the Settings tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsModal {
    /// Choose merge or replace for the selected import.
    ImportMode,
    /// Confirm the destructive zero-out.
    ConfirmReset,
}

/// Persistent UI state. Stats live in the dataset store; this is only the
/// view selection and lifecycle flags required by the core state contract.
#[derive(Debug, Clone)]
pub struct AppState {
    pub tab: Tab,
    pub window: TimeWindow,
    pub running: bool,
    /// Set when the user requests a manual resync.
    pub resync_requested: bool,
    pub last_sync_ms: i64,
    pub last_scan_ms: u64,
    pub ingested_events: u64,
    /// Active scrollable category filter on the achievements tab.
    pub achievement_filter: Category,
    /// First achievement row visible in the filtered list.
    pub achievement_scroll: usize,
    /// Player-selected title; `None` means the newest unlocked title.
    pub equipped_title: Option<String>,
    /// Secret prestige theme. Only effective after `AI Overlord` unlocks.
    pub overlord_theme: bool,
    /// Highlighted bar on the charts tab.
    pub chart_selection: Option<ChartSelection>,
    /// Period granularity on the trends tab.
    pub trend_period: TrendPeriod,
    /// Highlighted bucket index on the trends tab (into the aggregated series).
    pub trend_selection: Option<usize>,
    /// Cumulative mode on the growth tab. `AllTime` shows the full running
    /// total; the other variants show the selected bounded window.
    pub growth_window: TimeWindow,
    /// Highlighted cumulative point on the growth tab.
    pub growth_selection: Option<usize>,
    /// Selected row in the `[9 Models Hub]` list. The key is stable across
    /// redraws: `m:<provider>|<model>` for detected models and `t:<tier>` for
    /// catalog-only tiers.
    pub models_hub_selection: Option<String>,
    /// First visible row in the `[9 Models Hub]` list.
    pub models_hub_scroll: usize,
    /// Discovered AI-created skill hierarchy for `[10 Skill Tree]`.
    pub skills: SkillTree,
    /// Selected row in the `[10 Skill Tree]` (`d:<domain>` or a skill id).
    pub skill_selection: Option<String>,
    /// First visible row in the `[10 Skill Tree]` pane.
    pub skill_scroll: usize,
    /// Collapsed domains and skills on the `[10 Skill Tree]`.
    pub skill_collapsed: HashSet<String>,
    /// Backup files available on the `[11 Settings]` tab, newest first.
    pub backups: Vec<BackupChoice>,
    /// Exact path of the most recent export or safety snapshot.
    pub last_backup_path: Option<String>,
    /// Selected action row on `[11 Settings]`.
    pub settings_selection: usize,
    /// Last explicitly selected backup path, independent of the action row so
    /// `[ Import Selected ]` keeps its target while the cursor moves.
    pub settings_backup: Option<String>,
    /// Path or raw JSON typed into the import box.
    pub settings_input: String,
    /// True while the import box owns keystrokes.
    pub settings_editing: bool,
    /// Open modal dialog on `[11 Settings]`, if any.
    pub settings_modal: Option<SettingsModal>,
    /// First digit of a two-digit tab shortcut (`1` then `1` selects tab 11).
    pub tab_digit: Option<(u8, i64)>,
    /// Short confirmation message shown in the header until it expires.
    pub banner: Option<Banner>,
}

/// Transient header banner, for example a backup import confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    pub text: String,
    pub until_ms: i64,
}

impl Banner {
    pub fn visible(&self, now_ms: i64) -> bool {
        now_ms < self.until_ms
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            tab: Tab::Overview,
            window: TimeWindow::AllTime,
            running: true,
            resync_requested: false,
            last_sync_ms: 0,
            last_scan_ms: 0,
            ingested_events: 0,
            achievement_filter: Category::Tokens,
            achievement_scroll: 0,
            equipped_title: None,
            overlord_theme: false,
            chart_selection: None,
            trend_period: TrendPeriod::Days,
            trend_selection: None,
            growth_window: TimeWindow::AllTime,
            growth_selection: None,
            models_hub_selection: None,
            models_hub_scroll: 0,
            skills: SkillTree::builtin(),
            skill_selection: None,
            skill_scroll: 0,
            skill_collapsed: HashSet::new(),
            backups: Vec::new(),
            last_backup_path: None,
            settings_selection: 0,
            settings_backup: None,
            settings_input: String::new(),
            settings_editing: false,
            settings_modal: None,
            tab_digit: None,
            banner: None,
        }
    }
}

impl AppState {
    pub fn select_tab(&mut self, number: u8) {
        if let Some(tab) = Tab::from_number(number) {
            if self.tab != tab {
                self.settings_editing = false;
                self.settings_modal = None;
            }
            self.tab = tab;
        }
    }

    /// Handle a numeric tab shortcut. Pressing `1` twice within a second
    /// selects tab `11 Settings`; `0` still selects `10 Skill Tree`.
    pub fn select_tab_digit(&mut self, digit: u8, now_ms: i64) {
        if digit == 1 {
            if let Some((1, at)) = self.tab_digit {
                if now_ms.saturating_sub(at) <= 900 {
                    self.select_tab(11);
                    self.tab_digit = None;
                    return;
                }
            }
            self.tab_digit = Some((1, now_ms));
            self.select_tab(1);
            return;
        }
        self.tab_digit = None;
        self.select_tab(if digit == 0 { 10 } else { digit });
    }

    /// Number of selectable rows on the Settings tab: export, one row per
    /// backup, paste box, import, reset, and the legacy JSONL export.
    pub fn settings_row_count(&self) -> usize {
        self.backups.len().saturating_add(5)
    }

    /// Backup index under the active row, if the cursor is on a backup row.
    pub fn selected_backup_index(&self) -> Option<usize> {
        if self.settings_selection >= 1 && self.settings_selection <= self.backups.len() {
            Some(self.settings_selection - 1)
        } else {
            None
        }
    }

    /// Remember a backup when the cursor lands on one, without disturbing a
    /// previously chosen target while the cursor is on the Import row.
    pub fn note_settings_row(&mut self) {
        if let Some(backup) = self.backup_at_selection() {
            self.settings_backup = Some(backup.path.clone());
        }
    }

    /// Backup selected in the list, based on the active row.
    pub fn backup_at_selection(&self) -> Option<&BackupChoice> {
        self.selected_backup_index()
            .and_then(|index| self.backups.get(index))
    }

    /// Import target reference: typed path/JSON wins, then the selected backup.
    pub fn settings_target_ref(&self) -> Option<&str> {
        let typed = self.settings_input.trim();
        if !typed.is_empty() {
            return Some(typed);
        }
        let selected = self.settings_backup.as_deref()?;
        self.backups
            .iter()
            .find(|backup| backup.path == selected)
            .map(|backup| backup.path.as_str())
    }

    /// Import target: the typed path/JSON wins, then the last selected backup.
    pub fn settings_target(&self) -> Option<String> {
        self.settings_target_ref().map(str::to_string)
    }

    /// Replace the available backups and keep the selection inside the list.
    pub fn set_backups(&mut self, backups: Vec<BackupChoice>) {
        self.backups = backups;
        self.clamp_settings_selection();
        if let Some(selected) = self.settings_backup.as_deref() {
            if !self.backups.iter().any(|backup| backup.path == selected) {
                self.settings_backup = None;
            }
        }
    }

    pub fn clamp_settings_selection(&mut self) {
        let last = self.settings_row_count().saturating_sub(1);
        if self.settings_selection > last {
            self.settings_selection = last;
        }
    }

    /// Step the Settings row selection and clamp it to the row count.
    pub fn move_settings_selection(&mut self, delta: isize) {
        let last = self.settings_row_count().saturating_sub(1) as isize;
        let next = (self.settings_selection as isize + delta).clamp(0, last.max(0));
        self.settings_selection = usize::try_from(next).unwrap_or(0);
        self.note_settings_row();
    }

    pub fn cycle_window(&mut self) {
        self.window = self.window.next();
    }

    /// Drop the Models Hub selection when the underlying data window changes.
    pub fn reset_models_hub(&mut self) {
        self.models_hub_selection = None;
        self.models_hub_scroll = 0;
    }

    /// Replace the discovered skill hierarchy and reset its view state.
    pub fn set_skills(&mut self, skills: SkillTree) {
        self.skills = skills;
        self.skill_selection = None;
        self.skill_scroll = 0;
        self.skill_collapsed.clear();
    }

    /// Switch the trends granularity, dropping any stale bar selection.
    pub fn cycle_trend_period(&mut self) {
        self.trend_period = self.trend_period.next();
        self.trend_selection = None;
    }

    /// Cycle the growth cumulative mode (`All Time`, `24h`, `7d`, `30d`),
    /// dropping any stale inspection point.
    pub fn cycle_growth_window(&mut self) {
        self.growth_window = self.growth_window.next();
        self.growth_selection = None;
    }

    /// Set an explicit growth window from a pill click.
    pub fn set_growth_window(&mut self, window: TimeWindow) {
        self.growth_window = window;
        self.growth_selection = None;
    }

    pub fn next_achievement_filter(&mut self) {
        self.achievement_filter = self.achievement_filter.next();
        self.achievement_scroll = 0;
    }

    pub fn previous_achievement_filter(&mut self) {
        self.achievement_filter = self.achievement_filter.previous();
        self.achievement_scroll = 0;
    }

    /// Show a short confirmation banner in the header.
    pub fn set_banner(&mut self, text: impl Into<String>, now_ms: i64) {
        self.banner = Some(Banner {
            text: text.into(),
            until_ms: now_ms.saturating_add(6_000),
        });
    }

    /// Drop the banner once it has expired.
    pub fn expire_banner(&mut self, now_ms: i64) {
        if self
            .banner
            .as_ref()
            .map(|banner| !banner.visible(now_ms))
            .unwrap_or(false)
        {
            self.banner = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_have_stable_bounds() {
        let now = 1_000_000_000_000i64;
        assert_eq!(TimeWindow::AllTime.start_ms(now), None);
        assert_eq!(
            TimeWindow::Last24h.start_ms(now),
            Some(now - 24 * 60 * 60 * 1000)
        );
        assert!(TimeWindow::Last24h.includes(now - 1000, now));
        assert!(!TimeWindow::Last24h.includes(now - 25 * 60 * 60 * 1000, now));
    }

    #[test]
    fn tabs_render_numbered_labels() {
        assert_eq!(Tab::Overview.numbered_label(), "[1 Overview]");
        assert_eq!(Tab::Charts.numbered_label(), "[5 Charts]");
        assert_eq!(Tab::Achievements.numbered_label(), "[6 Achievements]");
        assert_eq!(Tab::Trends.numbered_label(), "[7 Trends]");
        assert_eq!(Tab::Growth.numbered_label(), "[8 Growth]");
        assert_eq!(Tab::ModelsHub.numbered_label(), "[9 Models Hub]");
        assert_eq!(Tab::ModelsHub.compact_label(), "[9]");
        assert_eq!(Tab::SkillTree.numbered_label(), "[10 Skill Tree]");
        assert_eq!(Tab::SkillTree.compact_label(), "[10]");
        assert_eq!(Tab::Settings.numbered_label(), "[11 Settings]");
        assert_eq!(Tab::Settings.compact_label(), "[11]");
        assert_eq!(Tab::from_number(3), Some(Tab::Daily));
        assert_eq!(Tab::from_number(5), Some(Tab::Charts));
        assert_eq!(Tab::from_number(7), Some(Tab::Trends));
        assert_eq!(Tab::from_number(8), Some(Tab::Growth));
        assert_eq!(Tab::from_number(9), Some(Tab::ModelsHub));
        assert_eq!(Tab::from_number(10), Some(Tab::SkillTree));
        assert_eq!(Tab::from_number(11), Some(Tab::Settings));
        assert_eq!(Tab::from_number(12), None);
        assert_eq!(Tab::Achievements.next(), Tab::Trends);
        assert_eq!(Tab::Trends.next(), Tab::Growth);
        assert_eq!(Tab::Growth.next(), Tab::ModelsHub);
        assert_eq!(Tab::ModelsHub.next(), Tab::SkillTree);
        assert_eq!(Tab::SkillTree.next(), Tab::Settings);
        assert_eq!(Tab::Settings.next(), Tab::Overview);
        assert_eq!(Tab::ALL.len(), 11);
    }

    #[test]
    fn two_key_shortcut_reaches_tab_eleven() {
        let mut state = AppState::default();
        state.select_tab_digit(1, 1_000);
        assert_eq!(state.tab, Tab::Overview);
        state.select_tab_digit(1, 1_400);
        assert_eq!(state.tab, Tab::Settings);
        state.select_tab_digit(0, 2_000);
        assert_eq!(state.tab, Tab::SkillTree);
        state.select_tab_digit(1, 3_000);
        state.select_tab_digit(1, 9_000);
        assert_eq!(
            state.tab,
            Tab::Overview,
            "stale first digit must not combine"
        );
    }

    #[test]
    fn settings_selection_maps_backups_and_resets() {
        let mut state = AppState::default();
        state.set_backups(vec![BackupChoice {
            name: "one.json".to_string(),
            path: "/tmp/one.json".to_string(),
            size: 12,
            modified_ms: 0,
        }]);
        assert_eq!(state.settings_row_count(), 6);
        state.move_settings_selection(1);
        assert_eq!(
            state.backup_at_selection().map(|b| b.path.as_str()),
            Some("/tmp/one.json")
        );
        assert_eq!(state.settings_target().as_deref(), Some("/tmp/one.json"));
        state.settings_input = "  /tmp/two.json ".to_string();
        assert_eq!(state.settings_target().as_deref(), Some("/tmp/two.json"));
        state.settings_input.clear();
        state.move_settings_selection(99);
        assert_eq!(state.settings_selection, 5);
        // The backup target survives moving to another action row.
        assert_eq!(state.settings_target().as_deref(), Some("/tmp/one.json"));
        state.set_backups(Vec::new());
        assert_eq!(state.settings_selection, 4);
        assert_eq!(state.settings_target(), None);
    }

    #[test]
    fn skill_view_state_resets_with_a_new_tree() {
        let mut state = AppState {
            skill_selection: Some("d:Architecture".to_string()),
            skill_scroll: 4,
            ..AppState::default()
        };
        state.skill_collapsed.insert("d:Data".to_string());
        state.set_skills(SkillTree::builtin());
        assert_eq!(state.skill_selection, None);
        assert_eq!(state.skill_scroll, 0);
        assert!(state.skill_collapsed.is_empty());
    }

    #[test]
    fn trend_periods_cycle_and_reset_selection() {
        assert_eq!(TrendPeriod::Days.pill(), "[ Days ]");
        assert_eq!(TrendPeriod::Months.next(), TrendPeriod::Years);
        assert_eq!(TrendPeriod::Years.next(), TrendPeriod::Days);
        let mut state = AppState {
            trend_selection: Some(3),
            ..AppState::default()
        };
        state.cycle_trend_period();
        assert_eq!(state.trend_period, TrendPeriod::Months);
        assert_eq!(state.trend_selection, None);
    }

    #[test]
    fn banners_expire_after_the_deadline() {
        let mut state = AppState::default();
        state.set_banner("Imported 12 events", 1_000);
        assert!(state.banner.as_ref().unwrap().visible(5_000));
        state.expire_banner(7_001);
        assert!(state.banner.is_none());
    }

    #[test]
    fn growth_mode_cycles_from_all_time_through_windows() {
        let mut state = AppState::default();
        assert_eq!(state.growth_window, TimeWindow::AllTime);
        state.cycle_growth_window();
        assert_eq!(state.growth_window, TimeWindow::Last24h);
        state.cycle_growth_window();
        assert_eq!(state.growth_window, TimeWindow::Last7d);
        state.cycle_growth_window();
        assert_eq!(state.growth_window, TimeWindow::Last30d);
        state.cycle_growth_window();
        assert_eq!(state.growth_window, TimeWindow::AllTime);
    }
}
