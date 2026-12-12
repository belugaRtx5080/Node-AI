//! Per-million-token price resolution.
//!
//! [`PriceRule`] is one catalog tier. Resolution normalizes the incoming model
//! identifier (dropping vendor prefixes, `:free` markers, GGUF wrappers, and
//! quantization tags), chooses local or hosted rules, and then picks the
//! longest matching key so specific tiers always beat family fallbacks.

use super::catalog::CATALOG;
use super::normalize::{is_free_route, is_local_provider, normalize_model, Family};
use super::registry;

/// One pricing tier and its per-million-token rates in US dollars.
#[derive(Debug, Clone, Copy)]
pub struct PriceRule {
    /// Stable catalog identifier, unique across the table.
    pub id: &'static str,
    /// Short, brand-neutral label for diagnostics and tests.
    pub label: &'static str,
    /// Human-readable tier name, for example `DeepSeek V4.1 Flash`.
    pub display: &'static str,
    /// Vendor family name, for example `DeepSeek`.
    pub vendor: &'static str,
    /// Category used for the Models Hub icon.
    pub family: Family,
    /// Lowercase substrings matched against the normalized identifier.
    pub keys: &'static [&'static str],
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    /// True when this rate is a reference value for local inference.
    pub local: bool,
}

/// Resolve the catalog tier for a provider and model identifier.
///
/// Resolution order: external overrides, the compiled catalog, then an
/// automatically registered smart fallback tier. The fallback tier is cached,
/// so every message for the same unknown model shares one `'static` rule and
/// therefore one family icon and one price.
pub fn resolve(provider: &str, model: &str) -> &'static PriceRule {
    let normalized = normalize_model(model);
    let lower_model = model.to_ascii_lowercase();
    let local = is_local_provider(provider)
        || normalized.contains("local")
        || lower_model.contains("gguf")
        || (provider.trim().is_empty() && model.contains(':'));

    if let Some(rule) = registry::match_override(&normalized, local) {
        return rule;
    }

    let mut best: Option<&'static PriceRule> = None;
    let mut best_len = 0usize;
    for rule in CATALOG.iter().filter(|rule| rule.local == local) {
        for key in rule.keys {
            if normalized.contains(key) && key.len() > best_len {
                best = Some(rule);
                best_len = key.len();
            }
        }
    }

    if let Some(rule) = best {
        return rule;
    }

    // Unknown models are registered on first sight. Free routes are still
    // billed at `$0.00` by [`super::quote`]; the tier below only supplies the
    // equivalent cloud value and the family icon.
    let _ = is_free_route(model);
    registry::fallback(provider, model, &normalized, local)
}

/// Format a per-million-token rate without losing sub-cent precision.
/// `$0.028` stays exact, while whole-cent rates render as `$0.14`.
pub fn format_rate(rate: f64) -> String {
    if !rate.is_finite() || rate <= 0.0 {
        return "$0.00".to_string();
    }
    let rounded = (rate * 10_000.0).round() / 10_000.0;
    let cents = (rounded * 100.0).round() / 100.0;
    if (cents - rounded).abs() < 1e-9 {
        format!("${cents:.2}")
    } else if ((rounded * 1000.0).round() / 1000.0 - rounded).abs() < 1e-9 {
        format!("${rounded:.3}")
    } else {
        format!("${rounded:.4}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_local_provider_and_model_families() {
        assert!(resolve("ollama", "qwen3:4b").local);
        assert!(resolve("", "gemma4:e2b").local);
        assert!(!resolve("opencode", "deepseek-v4.1-flash-free").local);
        assert_eq!(resolve("ollama", "qwen3:4b").label, "qwen-local");
        assert_eq!(
            resolve("ollama", "qwen2.5-coder:3b").label,
            "qwen-coder-local"
        );
    }

    #[test]
    fn resolves_frontier_tiers_through_fuzzy_names() {
        assert_eq!(
            resolve("polza", "deepseek/deepseek-v4.1-flash-1017").id,
            "deepseek-v4.1-flash"
        );
        assert_eq!(
            resolve("opencode", "deepseek-v4.1-flash-free").id,
            "deepseek-v4.1-flash"
        );
        assert_eq!(
            resolve("polza", "anthropic/claude-haiku-5.5").label,
            "claude-haiku"
        );
        assert_eq!(resolve("polza", "z-ai/glm-5.4").label, "glm");
        assert_eq!(
            resolve("opencode", "nemotron-3.5-super-vl-free").label,
            "nemotron"
        );
        assert_eq!(resolve("opencode", "hy4-flash-free").label, "hy4");
        assert_eq!(resolve("opencode", "iceman-free").label, "iceman");
    }

    #[test]
    fn resolves_gguf_paths_to_local_tiers() {
        let rule = resolve("ollama", "hf.co/taobao-mnn/MNN-Pocket-0.3B-GGUF:Q8_0");
        assert!(rule.local);
        assert_eq!(rule.label, "mnn-local");
        assert_eq!(
            resolve("ollama", "deepseek-r1:1.5b").label,
            "deepseek-reasoner-local"
        );
    }

    #[test]
    fn catalog_covers_every_major_model_family() {
        let cases = [
            ("deepseek-v4.1-flash", Family::DeepSeek),
            ("claude-haiku-5.5", Family::Claude),
            ("gpt-5", Family::OpenAI),
            ("gemini-3-pro", Family::Google),
            ("qwen3-coder", Family::Qwen),
            ("ministral-8b", Family::Mistral),
            ("glm-5.4", Family::Zhipu),
            ("kimi-k2", Family::Moonshot),
            ("grok-4", Family::Xai),
            ("minimax-m2", Family::MiniMax),
            ("llama-4-maverick", Family::Meta),
            ("nemotron-3.5", Family::Nvidia),
            ("reflection-70b", Family::Reflection),
            ("subq-1", Family::Subquadratic),
            ("hy4-flash", Family::Tencent),
            ("muse-1.2", Family::Muse),
        ];
        for (model, family) in cases {
            let rule = resolve("acme", model);
            assert_eq!(rule.family, family, "{model}");
            assert!(!rule.local, "{model}");
            assert!(rule.input > 0.0 && rule.output > 0.0, "{model}");
        }
        assert!(resolve("ollama", "llama3.2:3b").local);
        assert!(resolve("ollama", "minimax-m2.gguf").local);
    }

    #[test]
    fn unknown_models_get_smart_fallbacks() {
        let rule = resolve("acme", "mystery-model");
        assert!(rule.id.starts_with("auto-api:"));
        assert!(rule.input > 0.0);
        assert_eq!(resolve("ollama", "mystery-model").label, "mystery-model");
        assert!(resolve("ollama", "mystery-model").local);
        assert!(resolve("acme", "future-mini").input < resolve("acme", "future-max").input);
    }

    #[test]
    fn rates_keep_exact_sub_cent_precision() {
        assert_eq!(format_rate(0.0), "$0.00");
        assert_eq!(format_rate(0.14), "$0.14");
        assert_eq!(format_rate(0.028), "$0.028");
        assert_eq!(format_rate(0.125), "$0.125");
        assert_eq!(format_rate(3.0), "$3.00");
    }

    #[test]
    fn catalog_identifiers_are_unique() {
        let mut ids: Vec<&str> = CATALOG.iter().map(|rule| rule.id).collect();
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count);
    }
}
