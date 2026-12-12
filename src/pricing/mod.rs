//! Detailed pricing for hosted and locally hosted models.
//!
//! All third-party provider and model identifiers are confined to this module
//! and to `src/sources/`. The rest of NodeAI refers to generic models and
//! prices only.
//!
//! Spend is tracked as integer micro-dollars. Free routes (`:free`, `-free`)
//! bill `$0.00` actual spend while still reporting their equivalent cloud API
//! value, exactly like local GGUF inference.

pub mod catalog;
pub mod normalize;
pub mod registry;
pub mod table;

use normalize::is_free_route;
use table::resolve;

use crate::core::metrics::TokenCounts;

pub use normalize::Family;
pub use registry::load_overrides;
pub use table::{format_rate, PriceRule};

/// Result of pricing one message or aggregate.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PriceQuote {
    pub api_micros: u64,
    pub local_micros: u64,
    pub cache_saved_micros: u64,
}

impl PriceQuote {
    pub fn add_assign(&mut self, other: &Self) {
        self.api_micros = self.api_micros.saturating_add(other.api_micros);
        self.local_micros = self.local_micros.saturating_add(other.local_micros);
        self.cache_saved_micros = self
            .cache_saved_micros
            .saturating_add(other.cache_saved_micros);
    }
}

fn micros_for(tokens: u64, usd_per_million: f64) -> u64 {
    if tokens == 0 || usd_per_million <= 0.0 {
        return 0;
    }
    // One dollar per million tokens equals one micro-dollar per token, so the
    // per-million rate is directly usable as a micro-dollar multiplier.
    (tokens as f64 * usd_per_million).round() as u64
}

/// Price a token bundle. Cache reads are charged at their discounted rate;
/// cache writes use the provider's cache-write rate. Reasoning tokens reported
/// separately are charged at the output rate.
///
/// Free routes and local inference produce zero actual spend and are reported
/// as `local_micros`, the equivalent cloud API value of the same tokens.
pub fn quote(provider: &str, model: &str, tokens: &TokenCounts) -> PriceQuote {
    let rule = resolve(provider, model);
    let free_route = is_free_route(model);

    let input_cost = micros_for(tokens.input, rule.input);
    let output_cost = micros_for(tokens.output, rule.output);
    let reasoning_cost = micros_for(tokens.reasoning, rule.output);
    let cache_read_cost = micros_for(tokens.cache_read, rule.cache_read);
    let cache_write_cost = micros_for(tokens.cache_write, rule.cache_write);

    let total = input_cost
        .saturating_add(output_cost)
        .saturating_add(reasoning_cost)
        .saturating_add(cache_read_cost)
        .saturating_add(cache_write_cost);

    // Savings are measured against the normal input rate. If a provider
    // charges more for a cache read than a fresh input token, do not report
    // negative savings.
    let cache_saved = if rule.input > rule.cache_read {
        let normal = micros_for(tokens.cache_read, rule.input);
        normal.saturating_sub(cache_read_cost)
    } else {
        0
    };

    if free_route || rule.local {
        PriceQuote {
            api_micros: 0,
            local_micros: total,
            cache_saved_micros: cache_saved,
        }
    } else {
        PriceQuote {
            api_micros: total,
            local_micros: 0,
            cache_saved_micros: cache_saved,
        }
    }
}

/// Combined price quote for an aggregate token bundle.
pub fn quote_totals(provider: &str, model: &str, tokens: &TokenCounts) -> PriceQuote {
    quote(provider, model, tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(input: u64, output: u64, cache_read: u64, cache_write: u64) -> TokenCounts {
        TokenCounts {
            input,
            output,
            cache_read,
            cache_write,
            reasoning: 0,
        }
    }

    #[test]
    fn prices_sonnet_at_published_rates() {
        let priced = quote(
            "anthropic",
            "claude-sonnet-4-5",
            &tokens(1_000_000, 1_000_000, 0, 0),
        );
        assert_eq!(priced.api_micros, 18_000_000);
        assert_eq!(priced.local_micros, 0);

        let cache = quote(
            "anthropic",
            "claude-sonnet-4-5",
            &tokens(0, 0, 1_000_000, 0),
        );
        assert_eq!(cache.api_micros, 300_000);
        assert_eq!(cache.cache_saved_micros, 2_700_000);
    }

    #[test]
    fn local_providers_produce_reference_value_not_api_spend() {
        let priced = quote("ollama", "qwen3:4b", &tokens(1_000_000, 1_000_000, 0, 0));
        assert_eq!(priced.api_micros, 0);
        assert!(priced.local_micros > 0);
    }

    #[test]
    fn free_routes_bill_zero_but_report_equivalent_value() {
        let priced = quote(
            "opencode",
            "deepseek-v4.1-flash-free",
            &tokens(5_000_000, 1_000_000, 0, 0),
        );
        assert_eq!(priced.api_micros, 0);
        // 5M input at $0.14 plus 1M output at $0.28.
        assert_eq!(priced.local_micros, 980_000);
    }

    #[test]
    fn normalized_names_select_the_same_tier() {
        let routed = quote(
            "polza",
            "deepseek/deepseek-v4.1-flash-1017",
            &tokens(1_000_000, 1_000_000, 0, 0),
        );
        let plain = quote(
            "polza",
            "deepseek-v4.1-flash",
            &tokens(1_000_000, 1_000_000, 0, 0),
        );
        assert_eq!(routed, plain);
        assert_eq!(routed.api_micros, 420_000);
    }

    #[test]
    fn unknown_free_routes_bill_zero_but_report_value() {
        let priced = quote(
            "acme",
            "mystery-flash:free",
            &tokens(1_000_000, 1_000_000, 0, 0),
        );
        assert_eq!(priced.api_micros, 0);
        assert!(priced.local_micros > 0);
        // Cheap flash tier: $0.10 input + $0.40 output per million.
        assert_eq!(priced.local_micros, 500_000);
    }

    #[test]
    fn longest_key_match_wins() {
        let haiku = table::resolve("polza", "anthropic/claude-haiku-5.5");
        assert_eq!(haiku.label, "claude-haiku");
        assert!(!haiku.local);
    }
}
