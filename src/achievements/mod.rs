//! Lifetime achievements, progression titles, and secret unlocks for NodeAI.
//!
//! Every counter is a `u64`. Progress is always rendered with exact
//! comma-separated integers; the dashboard never abbreviates values to `M`,
//! `B`, or `T`.

use crate::core::metrics::{format_int, UsageTotals};

/// Progress categories exposed as scrollable filters on the achievements tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Tokens,
    ToolCalls,
    Prompts,
    CodeEdits,
    Secrets,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::Tokens,
        Category::ToolCalls,
        Category::Prompts,
        Category::CodeEdits,
        Category::Secrets,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Tokens => "Tokens",
            Category::ToolCalls => "Tool Calls",
            Category::Prompts => "Prompts",
            Category::CodeEdits => "Code Edits",
            Category::Secrets => "Secrets",
        }
    }

    pub fn next(self) -> Self {
        let index = Self::ALL
            .iter()
            .position(|category| *category == self)
            .unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub fn previous(self) -> Self {
        let index = Self::ALL
            .iter()
            .position(|category| *category == self)
            .unwrap_or(0);
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Raw counter used by an achievement definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Tokens,
    ToolCalls,
    Prompts,
    CodeEdits,
    MaxCacheRead,
    CacheHitTenths,
    NightMessages,
}

/// Progress is always rendered as exact `u64` integers. Cache rate
/// achievements store tenths of a percent as an integer so the bar and status
/// line stay exact too.
#[derive(Debug, Clone, Copy)]
pub struct Achievement {
    pub title: &'static str,
    pub description: &'static str,
    pub category: Category,
    pub metric: Metric,
    pub progress: u64,
    pub target: u64,
    pub secret: bool,
}

impl Achievement {
    pub fn unlocked(&self) -> bool {
        self.progress >= self.target
    }

    pub fn remaining(&self) -> u64 {
        self.target.saturating_sub(self.progress)
    }

    /// Bar fill in the range `0.0..=1.0`.
    pub fn fraction(&self) -> f64 {
        if self.target == 0 {
            1.0
        } else {
            (self.progress as f64 / self.target as f64).clamp(0.0, 1.0)
        }
    }

    /// Exact current value as a comma-separated `u64`.
    pub fn progress_text(&self) -> String {
        format_int(self.progress)
    }

    /// Exact target value as a comma-separated `u64`.
    pub fn target_text(&self) -> String {
        format_int(self.target)
    }

    /// Exact remaining value as a comma-separated `u64`.
    pub fn remaining_text(&self) -> String {
        format_int(self.remaining())
    }

    /// `<current> / <target>` with no abbreviation.
    pub fn progress_line(&self) -> String {
        format!("{} / {}", self.progress_text(), self.target_text())
    }

    /// Exact status line rendered directly below every progress bar.
    pub fn status_line(&self) -> String {
        if self.unlocked() {
            "UNLOCKED".to_string()
        } else {
            format!(
                "Current: {} | Remaining: {}",
                self.progress_text(),
                self.remaining_text()
            )
        }
    }
}

/// Exact lifetime counters that feed every achievement.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AchievementStats {
    pub tokens: u64,
    pub prompts: u64,
    pub tool_calls: u64,
    pub code_edits: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub input: u64,
    pub max_cache_read: u64,
    pub night_messages: u64,
}

impl AchievementStats {
    /// Build lifetime stats from the dashboard usage totals plus the extra
    /// all-time counters maintained by the store.
    pub fn new(totals: &UsageTotals) -> Self {
        Self {
            tokens: totals.tokens.total(),
            prompts: totals.messages,
            tool_calls: totals.tool_calls,
            code_edits: 0,
            cache_read: totals.tokens.cache_read,
            cache_write: totals.tokens.cache_write,
            input: totals.tokens.input,
            max_cache_read: 0,
            night_messages: 0,
        }
    }

    pub fn value(&self, metric: Metric) -> u64 {
        match metric {
            Metric::Tokens => self.tokens,
            Metric::ToolCalls => self.tool_calls,
            Metric::Prompts => self.prompts,
            Metric::CodeEdits => self.code_edits,
            Metric::MaxCacheRead => self.max_cache_read,
            Metric::CacheHitTenths => self.cache_hit_tenths(),
            Metric::NightMessages => self.night_messages,
        }
    }

    /// Cache hit rate in tenths of a percent, rounded to the nearest tenth.
    pub fn cache_hit_tenths(&self) -> u64 {
        let denominator = self.input.saturating_add(self.cache_read);
        if denominator == 0 {
            return 0;
        }
        let scaled = (self.cache_read as u128) * 1000;
        let rounded = (scaled + (denominator as u128) / 2) / denominator as u128;
        u64::try_from(rounded.min(1000)).unwrap_or(1000)
    }

    /// The secret prestige theme unlocks at the final token milestone.
    pub fn ai_overlord_unlocked(&self) -> bool {
        self.tokens >= AI_OVERLORD_TARGET
    }
}

/// Exact token target for the secret prestige theme.
pub const AI_OVERLORD_TARGET: u64 = 100_000_000_000_000;

struct Definition {
    title: &'static str,
    description: &'static str,
    category: Category,
    metric: Metric,
    target: u64,
    secret: bool,
}

const fn definition(
    title: &'static str,
    description: &'static str,
    category: Category,
    metric: Metric,
    target: u64,
) -> Definition {
    Definition {
        title,
        description,
        category,
        metric,
        target,
        secret: false,
    }
}

const fn secret(
    title: &'static str,
    description: &'static str,
    metric: Metric,
    target: u64,
) -> Definition {
    Definition {
        title,
        description,
        category: Category::Secrets,
        metric,
        target,
        secret: true,
    }
}

const TOKEN_LADDER: [Definition; 13] = [
    definition(
        "Token Spark",
        "Use one billion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        1_000_000_000,
    ),
    definition(
        "Context Walker",
        "Use twenty billion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        20_000_000_000,
    ),
    definition(
        "Prompt Weaver",
        "Use fifty billion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        50_000_000_000,
    ),
    definition(
        "Neural Adept",
        "Use one hundred billion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        100_000_000_000,
    ),
    definition(
        "Tensor Baron",
        "Use two hundred billion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        200_000_000_000,
    ),
    definition(
        "AI Lord",
        "Use four hundred billion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        400_000_000_000,
    ),
    definition(
        "Weights Duke",
        "Use eight hundred billion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        800_000_000_000,
    ),
    definition(
        "Silicon Archon",
        "Use one point two trillion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        1_200_000_000_000,
    ),
    definition(
        "Cluster Sovereign",
        "Use two trillion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        2_000_000_000_000,
    ),
    definition(
        "Epoch Warden",
        "Use five trillion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        5_000_000_000_000,
    ),
    definition(
        "Hyperparameter King",
        "Use ten trillion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        10_000_000_000_000,
    ),
    definition(
        "Void Singularity",
        "Use twenty trillion tokens across every model.",
        Category::Tokens,
        Metric::Tokens,
        20_000_000_000_000,
    ),
    definition(
        "AI Overlord",
        "Use one hundred trillion tokens and unlock the secret prestige theme.",
        Category::Tokens,
        Metric::Tokens,
        100_000_000_000_000,
    ),
];

const TOOL_LADDER: [Definition; 6] = [
    definition(
        "Tool Initiate",
        "Complete one hundred terminal, file, or search calls.",
        Category::ToolCalls,
        Metric::ToolCalls,
        100,
    ),
    definition(
        "Tool Adept",
        "Complete one thousand terminal, file, or search calls.",
        Category::ToolCalls,
        Metric::ToolCalls,
        1_000,
    ),
    definition(
        "Terminal Tactician",
        "Complete ten thousand terminal, file, or search calls.",
        Category::ToolCalls,
        Metric::ToolCalls,
        10_000,
    ),
    definition(
        "Command Architect",
        "Complete fifty thousand terminal, file, or search calls.",
        Category::ToolCalls,
        Metric::ToolCalls,
        50_000,
    ),
    definition(
        "Execution Sage",
        "Complete two hundred fifty thousand terminal, file, or search calls.",
        Category::ToolCalls,
        Metric::ToolCalls,
        250_000,
    ),
    definition(
        "Toolcall Titan",
        "Complete one million terminal, file, or search calls.",
        Category::ToolCalls,
        Metric::ToolCalls,
        1_000_000,
    ),
];

const PROMPT_LADDER: [Definition; 5] = [
    definition(
        "First Words",
        "Send one hundred prompts.",
        Category::Prompts,
        Metric::Prompts,
        100,
    ),
    definition(
        "Prompt Pilot",
        "Send one thousand prompts.",
        Category::Prompts,
        Metric::Prompts,
        1_000,
    ),
    definition(
        "Dialogue Duke",
        "Send ten thousand prompts.",
        Category::Prompts,
        Metric::Prompts,
        10_000,
    ),
    definition(
        "Conversation Sage",
        "Send fifty thousand prompts.",
        Category::Prompts,
        Metric::Prompts,
        50_000,
    ),
    definition(
        "Language Lord",
        "Send two hundred fifty thousand prompts.",
        Category::Prompts,
        Metric::Prompts,
        250_000,
    ),
];

const CODE_LADDER: [Definition; 4] = [
    definition(
        "Patchhand",
        "Apply one hundred agent code edits.",
        Category::CodeEdits,
        Metric::CodeEdits,
        100,
    ),
    definition(
        "Code Smith",
        "Apply one thousand agent code edits.",
        Category::CodeEdits,
        Metric::CodeEdits,
        1_000,
    ),
    definition(
        "Refactor Ranger",
        "Apply ten thousand agent code edits.",
        Category::CodeEdits,
        Metric::CodeEdits,
        10_000,
    ),
    definition(
        "Repository Sage",
        "Apply fifty thousand agent code edits.",
        Category::CodeEdits,
        Metric::CodeEdits,
        50_000,
    ),
];

const SECRET_LADDER: [Definition; 5] = [
    secret(
        "Le Chonk",
        "Cache a single prompt with ten million tokens of context.",
        Metric::MaxCacheRead,
        10_000_000,
    ),
    secret(
        "Shell Gremlin",
        "Complete ten thousand terminal calls.",
        Metric::ToolCalls,
        10_000,
    ),
    secret(
        "Diff Surgeon",
        "Apply twenty five thousand agent code edits.",
        Metric::CodeEdits,
        25_000,
    ),
    Definition {
        title: "Cache Wizard",
        description: "Reach a cache hit rate above ninety five percent. Progress and target are exact tenths of a percent.",
        category: Category::Secrets,
        metric: Metric::CacheHitTenths,
        target: 950,
        secret: true,
    },
    secret(
        "Night Owl",
        "Send one hundred prompts between midnight and six in the morning.",
        Metric::NightMessages,
        100,
    ),
];

/// Evaluate the complete lifetime ladder against exact counters.
pub fn evaluate(stats: &AchievementStats) -> Vec<Achievement> {
    TOKEN_LADDER
        .iter()
        .chain(TOOL_LADDER.iter())
        .chain(PROMPT_LADDER.iter())
        .chain(CODE_LADDER.iter())
        .chain(SECRET_LADDER.iter())
        .map(|definition| {
            let progress = stats.value(definition.metric);
            Achievement {
                title: definition.title,
                description: definition.description,
                category: definition.category,
                metric: definition.metric,
                progress,
                target: definition.target,
                secret: definition.secret,
            }
        })
        .collect()
}

pub fn unlocked_count(achievements: &[Achievement]) -> usize {
    achievements.iter().filter(|a| a.unlocked()).count()
}

/// Titles the user can equip, in unlock order.
pub fn available_titles(achievements: &[Achievement]) -> Vec<&'static str> {
    achievements
        .iter()
        .filter(|achievement| achievement.unlocked())
        .map(|achievement| achievement.title)
        .collect()
}

/// Resolve the equipped title, falling back to the newest unlocked title.
pub fn equipped_title(
    achievements: &[Achievement],
    equipped: Option<&str>,
) -> Option<&'static str> {
    let titles = available_titles(achievements);
    if let Some(equipped) = equipped {
        if let Some(title) = titles.iter().copied().find(|title| *title == equipped) {
            return Some(title);
        }
    }
    titles.last().copied()
}

/// Cycle the equipped title. Returns the newly selected title.
pub fn cycle_title(achievements: &[Achievement], equipped: Option<&str>) -> Option<&'static str> {
    let titles = available_titles(achievements);
    if titles.is_empty() {
        return None;
    }
    let current = equipped
        .and_then(|equipped| titles.iter().position(|title| *title == equipped))
        .unwrap_or_else(|| titles.len() - 1);
    Some(titles[(current + 1) % titles.len()])
}

/// Recognize tool calls that modify source files and therefore count as code
/// edits. Matching is case-insensitive and provider-neutral.
pub fn is_code_edit_tool(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "edit",
        "write",
        "patch",
        "str_replace",
        "replace",
        "create_file",
        "multiedit",
    ]
    .iter()
    .any(|needle| name.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats_with_tokens(tokens: u64) -> AchievementStats {
        AchievementStats {
            tokens,
            ..AchievementStats::default()
        }
    }

    #[test]
    fn token_ladder_uses_exact_targets_and_titles() {
        let list = evaluate(&stats_with_tokens(0));
        let tokens: Vec<_> = list
            .iter()
            .filter(|a| a.category == Category::Tokens)
            .collect();
        assert_eq!(tokens.len(), 13);
        let expected = [
            (1_000_000_000u64, "Token Spark"),
            (20_000_000_000, "Context Walker"),
            (50_000_000_000, "Prompt Weaver"),
            (100_000_000_000, "Neural Adept"),
            (200_000_000_000, "Tensor Baron"),
            (400_000_000_000, "AI Lord"),
            (800_000_000_000, "Weights Duke"),
            (1_200_000_000_000, "Silicon Archon"),
            (2_000_000_000_000, "Cluster Sovereign"),
            (5_000_000_000_000, "Epoch Warden"),
            (10_000_000_000_000, "Hyperparameter King"),
            (20_000_000_000_000, "Void Singularity"),
            (100_000_000_000_000, "AI Overlord"),
        ];
        for (achievement, (target, title)) in tokens.iter().zip(expected) {
            assert_eq!(achievement.target, target);
            assert_eq!(achievement.title, title);
        }
    }

    #[test]
    fn progress_and_status_are_exact() {
        let list = evaluate(&AchievementStats {
            tokens: 407_529_420,
            input: 400_000_000,
            cache_read: 7_529_420,
            ..AchievementStats::default()
        });
        let spark = list
            .iter()
            .find(|achievement| achievement.title == "Token Spark")
            .unwrap();
        assert_eq!(spark.progress_line(), "407,529,420 / 1,000,000,000");
        assert_eq!(
            spark.status_line(),
            "Current: 407,529,420 | Remaining: 592,470,580"
        );
        assert!(!spark.unlocked());
        assert_eq!(spark.remaining_text(), "592,470,580");
    }

    #[test]
    fn unlocked_status_uses_the_exact_word() {
        let list = evaluate(&AchievementStats {
            tokens: 1_000_000_000,
            ..AchievementStats::default()
        });
        let spark = list
            .iter()
            .find(|achievement| achievement.title == "Token Spark")
            .unwrap();
        assert!(spark.unlocked());
        assert_eq!(spark.status_line(), "UNLOCKED");
        assert_eq!(spark.remaining_text(), "0");
    }

    #[test]
    fn tool_prompt_and_edit_ladders_use_exact_targets() {
        let list = evaluate(&AchievementStats::default());
        let targets = |category: Category| -> Vec<u64> {
            list.iter()
                .filter(|achievement| achievement.category == category)
                .map(|achievement| achievement.target)
                .collect()
        };
        assert_eq!(
            targets(Category::ToolCalls),
            vec![100, 1_000, 10_000, 50_000, 250_000, 1_000_000]
        );
        assert_eq!(
            targets(Category::Prompts),
            vec![100, 1_000, 10_000, 50_000, 250_000]
        );
        assert_eq!(
            targets(Category::CodeEdits),
            vec![100, 1_000, 10_000, 50_000]
        );
    }

    #[test]
    fn secret_titles_unlock_from_their_counters() {
        let stats = AchievementStats {
            tokens: AI_OVERLORD_TARGET,
            tool_calls: 10_000,
            code_edits: 25_000,
            max_cache_read: 10_000_000,
            input: 1_000,
            cache_read: 20_000,
            night_messages: 100,
            ..AchievementStats::default()
        };
        let list = evaluate(&stats);
        for title in [
            "Le Chonk",
            "Shell Gremlin",
            "Diff Surgeon",
            "Cache Wizard",
            "Night Owl",
        ] {
            let achievement = list
                .iter()
                .find(|achievement| achievement.title == title)
                .unwrap();
            assert!(achievement.unlocked(), "{title} should be unlocked");
        }
        assert!(stats.ai_overlord_unlocked());
        let titles = available_titles(&list);
        assert!(titles.contains(&"AI Overlord"));
        assert!(titles.contains(&"Night Owl"));
    }

    #[test]
    fn titles_cycle_and_fall_back_to_latest() {
        let list = evaluate(&AchievementStats {
            tool_calls: 100,
            ..AchievementStats::default()
        });
        assert_eq!(equipped_title(&list, None), Some("Tool Initiate"));
        assert_eq!(
            cycle_title(&list, Some("Tool Initiate")),
            Some("Tool Initiate")
        );
        let list = evaluate(&AchievementStats {
            tool_calls: 1_000,
            ..AchievementStats::default()
        });
        assert_eq!(equipped_title(&list, None), Some("Tool Adept"));
        assert_eq!(
            equipped_title(&list, Some("Tool Initiate")),
            Some("Tool Initiate")
        );
        assert_eq!(
            cycle_title(&list, Some("Tool Initiate")),
            Some("Tool Adept")
        );
    }

    #[test]
    fn code_edit_detection_is_case_insensitive() {
        assert!(is_code_edit_tool("Edit"));
        assert!(is_code_edit_tool("apply_patch"));
        assert!(is_code_edit_tool("str_replace_editor"));
        assert!(!is_code_edit_tool("read"));
        assert!(!is_code_edit_tool("bash"));
    }
}
