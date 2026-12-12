//! Exact metrics primitives.
//!
//! Every counter is an unsigned 64-bit integer. Numbers are never rounded,
//! abbreviated, or converted to floating point for display. The dashboard may
//! show compact bars, but textual counters always use full comma-separated
//! values.

use serde::{Deserialize, Serialize};

/// The five independent token counters tracked by NodeAI.
///
/// `reasoning` is kept separately because some agents report it outside the
/// visible output stream. Billing treats it as output tokens when reported
/// separately; see `pricing::quote`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCounts {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
    #[serde(default)]
    pub reasoning: u64,
}

impl TokenCounts {
    /// Exact sum of every token counter.
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
            .saturating_add(self.reasoning)
    }

    pub fn is_zero(&self) -> bool {
        self.total() == 0
    }

    pub fn add_assign(&mut self, other: &Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
    }
}

/// Aggregate usage counters for one window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageTotals {
    pub tokens: TokenCounts,
    pub messages: u64,
    pub tool_calls: u64,
    pub sessions: u64,
}

impl UsageTotals {
    pub fn add_assign(&mut self, other: &Self) {
        self.tokens.add_assign(&other.tokens);
        self.messages = self.messages.saturating_add(other.messages);
        self.tool_calls = self.tool_calls.saturating_add(other.tool_calls);
        self.sessions = self.sessions.saturating_add(other.sessions);
    }
}

/// Money is stored as integer micro-dollars to avoid floating point drift.
/// One US dollar is 1,000,000 micros; one cent is 10,000 micros.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostTotals {
    /// Spend on hosted providers.
    pub api_micros: u64,
    /// Reference value of locally hosted inference (what it would cost at
    /// equivalent API rates).
    pub local_micros: u64,
    /// Money avoided by serving prompt tokens from a cache.
    pub cache_saved_micros: u64,
}

impl CostTotals {
    pub fn value_micros(&self) -> u64 {
        self.api_micros.saturating_add(self.local_micros)
    }

    pub fn add_assign(&mut self, other: &Self) {
        self.api_micros = self.api_micros.saturating_add(other.api_micros);
        self.local_micros = self.local_micros.saturating_add(other.local_micros);
        self.cache_saved_micros = self
            .cache_saved_micros
            .saturating_add(other.cache_saved_micros);
    }
}

/// Format an unsigned integer with comma thousands separators.
///
/// `407529420` becomes `407,529,420`. Values are never abbreviated to `M` or
/// `B`.
pub fn format_int(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Format integer micro-dollars as USD with exactly two decimal places and
/// comma-separated dollars, for example `$1,346.50`.
pub fn format_usd_micros(micros: u64) -> String {
    let cents = (micros as u128 + 5_000) / 10_000;
    format!("${}.{:02}", format_int(cents as u64 / 100), cents % 100)
}

/// Format a floating point USD amount. The value is rounded to cents first.
pub fn format_usd(usd: f64) -> String {
    let micros = if usd.is_finite() && usd > 0.0 {
        (usd * 1_000_000.0).round() as u64
    } else {
        0
    };
    format_usd_micros(micros)
}

/// Format a percentage with one decimal digit. Used only for secondary
/// annotations; all primary counters remain exact integers.
pub fn format_percent(part: u64, total: u64) -> String {
    if total == 0 {
        "0.0%".to_string()
    } else {
        let tenths = ((part as u128) * 1000 + (total as u128) / 2) / (total as u128);
        format!("{}.{}%", tenths / 10, tenths % 10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_exact_integers_with_commas() {
        assert_eq!(format_int(0), "0");
        assert_eq!(format_int(999), "999");
        assert_eq!(format_int(1_000), "1,000");
        assert_eq!(format_int(407_529_420), "407,529,420");
        assert_eq!(format_int(u64::MAX), "18,446,744,073,709,551,615");
    }

    #[test]
    fn formats_usd_without_rounding_counters() {
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(1346.5), "$1,346.50");
        assert_eq!(format_usd(1234567.891), "$1,234,567.89");
        assert_eq!(format_usd_micros(1_500_000), "$1.50");
        assert_eq!(format_usd_micros(9_999), "$0.01");
    }

    #[test]
    fn counters_saturate_instead_of_wrapping() {
        let mut totals = UsageTotals {
            tokens: TokenCounts {
                input: u64::MAX,
                ..TokenCounts::default()
            },
            ..UsageTotals::default()
        };
        totals.add_assign(&UsageTotals {
            tokens: TokenCounts {
                input: 10,
                output: 4,
                ..TokenCounts::default()
            },
            messages: 1,
            ..UsageTotals::default()
        });
        assert_eq!(totals.tokens.input, u64::MAX);
        assert_eq!(totals.tokens.output, 4);
        assert_eq!(totals.messages, 1);
    }

    #[test]
    fn percent_is_rounded_to_one_tenth() {
        assert_eq!(format_percent(1, 3), "33.3%");
        assert_eq!(format_percent(0, 0), "0.0%");
        assert_eq!(format_percent(2, 2), "100.0%");
    }
}
