//! Runtime pricing registry: external overrides and automatic fallback tiers.
//!
//! The built-in [`super::catalog::CATALOG`] stays a compile-time table. Two
//! dynamic layers sit on top of it:
//!
//! * `nodeai_data/pricing_override.json` can add or replace tiers without a
//!   rebuild. Entries are loaded once at startup by [`load_overrides`].
//! * Any model identifier that no static or override tier recognizes is
//!   registered on first sight with a family icon derived from its name and a
//!   smart tier-based fallback rate (`flash`/`mini`/`nano` versus
//!   `pro`/`opus`/`max`/`ultra`, local GGUF, and free routes).
//!
//! Rules are leaked into `'static` storage so the rest of the application can
//! keep using `&'static PriceRule` exactly like the compiled catalog. The
//! number of leaked rules is bounded by the number of distinct model names a
//! user has actually run.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result};
use serde_json::Value;

use super::normalize::{display_name, Family};
use super::table::PriceRule;

#[derive(Default)]
struct Registry {
    /// Externally loaded tiers, checked before the compiled catalog.
    overrides: Vec<&'static PriceRule>,
    /// Automatically registered unknown identifiers, keyed by route and name.
    dynamic: HashMap<String, &'static PriceRule>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}

fn leak(value: String) -> &'static str {
    Box::leak(value.into_boxed_str())
}

/// Convert an owned description into a leaked `'static` pricing tier.
#[allow(clippy::too_many_arguments)]
fn leak_rule(
    id: String,
    label: String,
    display: String,
    vendor: String,
    family: Family,
    keys: Vec<String>,
    rates: (f64, f64, f64, f64),
    local: bool,
) -> &'static PriceRule {
    let keys: Vec<&'static str> = keys.into_iter().map(leak).collect();
    let rule = PriceRule {
        id: leak(id),
        label: leak(label),
        display: leak(display),
        vendor: leak(vendor),
        family,
        keys: Box::leak(keys.into_boxed_slice()),
        input: rates.0,
        output: rates.1,
        cache_read: rates.2,
        cache_write: rates.3,
        local,
    };
    Box::leak(Box::new(rule))
}

/// Split an identifier into lowercase alphanumeric words. `qwen3:4b` becomes
/// `["qwen3", "4b"]`, so tier keywords match real words instead of accidental
/// substrings.
fn words(name: &str) -> Vec<&str> {
    name.split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect()
}

fn has_word(parts: &[&str], needles: &[&str]) -> bool {
    parts.iter().any(|part| needles.contains(part))
}

/// True when the name advertises a small, fast tier.
pub fn is_small_tier(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let parts = words(&lower);
    has_word(
        &parts,
        &[
            "flash", "lite", "mini", "nano", "haiku", "tiny", "small", "air", "micro", "pocket",
            "turbo", "1b", "1.5b", "2b", "3b", "4b", "5b", "6b", "7b", "8b", "9b", "e2b",
        ],
    )
}

/// True when the name advertises the largest, most expensive tier.
pub fn is_frontier_tier(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let parts = words(&lower);
    has_word(
        &parts,
        &[
            "pro", "opus", "max", "ultra", "large", "heavy", "thinking", "reasoner", "r1", "o1",
            "o3", "70b", "72b", "90b", "120b", "235b", "405b", "671b",
        ],
    )
}

/// Smart fallback rates in USD per one million tokens.
pub fn tier_rates(name: &str, local: bool) -> (f64, f64, f64, f64) {
    if local {
        if is_small_tier(name) {
            (0.05, 0.20, 0.01, 0.05)
        } else if is_frontier_tier(name) {
            (0.60, 2.40, 0.12, 0.60)
        } else {
            (0.20, 0.60, 0.04, 0.20)
        }
    } else if is_small_tier(name) {
        (0.10, 0.40, 0.02, 0.10)
    } else if is_frontier_tier(name) {
        (2.00, 10.00, 0.50, 2.00)
    } else {
        (0.30, 1.20, 0.06, 0.30)
    }
}

/// Best external override for a normalized identifier, if any.
pub fn match_override(normalized: &str, local: bool) -> Option<&'static PriceRule> {
    let registry = registry().lock().ok()?;
    let mut best: Option<&'static PriceRule> = None;
    let mut best_len = 0usize;
    for rule in registry
        .overrides
        .iter()
        .copied()
        .filter(|rule| rule.local == local)
    {
        for key in rule.keys {
            if normalized.contains(key) && key.len() > best_len {
                best = Some(rule);
                best_len = key.len();
            }
        }
    }
    best
}

/// Register (or reuse) the automatic fallback tier for an unknown identifier.
pub fn fallback(provider: &str, model: &str, normalized: &str, local: bool) -> &'static PriceRule {
    let cache_key = format!("{}:{normalized}", if local { "local" } else { "api" });
    if let Ok(registry) = registry().lock() {
        if let Some(rule) = registry.dynamic.get(&cache_key).copied() {
            return rule;
        }
    }

    let family = Family::from_name(normalized);
    let rates = tier_rates(normalized, local);
    let name = display_name(model);
    let vendor = if local {
        family.label().to_string()
    } else if !provider.trim().is_empty() {
        provider.trim().to_string()
    } else {
        family.label().to_string()
    };
    let rule = leak_rule(
        format!("auto-{cache_key}"),
        normalized.to_string(),
        name,
        vendor,
        family,
        Vec::new(),
        rates,
        local,
    );

    if let Ok(mut registry) = registry().lock() {
        // Another thread may have won the race; reuse its rule so identity is
        // stable for the whole process.
        return registry.dynamic.entry(cache_key).or_insert(rule);
    }
    rule
}

/// Load optional external overrides. A missing file is not an error and simply
/// leaves the built-in catalog untouched.
pub fn load_overrides(path: &Path) -> Result<usize> {
    if !path.exists() {
        return Ok(0);
    }
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read pricing override {}", path.display()))?;
    parse_overrides(&text).with_context(|| format!("invalid pricing override {}", path.display()))
}

/// Parse and install an override document. Accepts a bare array of entries, an
/// `{ "models": [...] }` envelope, an `{ "models": { "name": {...} } }` map,
/// or an `{ "overrides": [...] }` envelope.
pub fn parse_overrides(text: &str) -> Result<usize> {
    let value: Value = serde_json::from_str(text)?;
    let mut items: Vec<(Option<String>, &Value)> = Vec::new();
    collect_items(&value, &mut items);

    let mut installed = 0usize;
    let mut rules = Vec::new();
    for (fallback_id, item) in items {
        if let Some(rule) = parse_entry(fallback_id.as_deref(), item) {
            rules.push(rule);
            installed += 1;
        }
    }
    if installed > 0 {
        if let Ok(mut registry) = registry().lock() {
            registry.overrides.extend(rules);
        }
    }
    Ok(installed)
}

fn collect_items<'a>(value: &'a Value, out: &mut Vec<(Option<String>, &'a Value)>) {
    match value {
        Value::Array(items) => {
            for item in items {
                if item.is_object() {
                    out.push((None, item));
                }
            }
        }
        Value::Object(map) => {
            for key in ["models", "overrides", "pricing"] {
                if let Some(section) = map.get(key) {
                    match section {
                        Value::Array(_) => collect_items(section, out),
                        Value::Object(entries) => {
                            for (name, entry) in entries {
                                if entry.is_object() {
                                    out.push((Some(name.clone()), entry));
                                }
                            }
                        }
                        _ => {}
                    }
                    return;
                }
            }
            if map.contains_key("input") || map.contains_key("output") {
                out.push((None, value));
            }
        }
        _ => {}
    }
}

fn number(item: &Value, keys: &[&str]) -> Option<f64> {
    for key in keys {
        if let Some(value) = item.get(*key) {
            if let Some(number) = value.as_f64() {
                return Some(number.max(0.0));
            }
            if let Some(text) = value.as_str() {
                if let Ok(number) = text.trim().parse::<f64>() {
                    return Some(number.max(0.0));
                }
            }
        }
    }
    None
}

fn text(item: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = item.get(*key).and_then(Value::as_str) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn parse_entry(fallback_id: Option<&str>, item: &Value) -> Option<&'static PriceRule> {
    if !item.is_object() {
        return None;
    }
    let id =
        text(item, &["id", "key", "model", "name"]).or_else(|| fallback_id.map(str::to_string))?;
    let local = item.get("local").and_then(Value::as_bool).unwrap_or(false);
    let family = text(item, &["family"])
        .map(|value| Family::parse(&value))
        .unwrap_or_else(|| Family::from_name(&id));
    let display =
        text(item, &["display", "display_name", "title"]).unwrap_or_else(|| display_name(&id));
    let vendor = text(item, &["vendor", "provider"]).unwrap_or_else(|| family.label().to_string());

    let mut keys: Vec<String> = Vec::new();
    match item.get("keys") {
        Some(Value::Array(values)) => {
            for value in values {
                if let Some(key) = value.as_str() {
                    let key = key.trim().to_ascii_lowercase();
                    if !key.is_empty() && !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
        }
        Some(Value::String(key)) => {
            let key = key.trim().to_ascii_lowercase();
            if !key.is_empty() {
                keys.push(key);
            }
        }
        _ => {}
    }
    let lower_id = id.to_ascii_lowercase();
    if !lower_id.is_empty() && !keys.contains(&lower_id) {
        keys.push(lower_id.clone());
    }
    let lower_display = display.to_ascii_lowercase();
    if !lower_display.is_empty() && !keys.contains(&lower_display) {
        keys.push(lower_display);
    }

    let detected = tier_rates(&id, local);
    let rates = (
        number(item, &["input", "input_per_million", "prompt"]).unwrap_or(detected.0),
        number(item, &["output", "output_per_million", "completion"]).unwrap_or(detected.1),
        number(item, &["cache_read", "cache_read_per_million", "cached"]).unwrap_or(detected.2),
        number(item, &["cache_write", "cache_write_per_million"]).unwrap_or(detected.3),
    );

    Some(leak_rule(
        id.clone(),
        lower_id,
        display,
        vendor,
        family,
        keys,
        rates,
        local,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_tiers_detect_small_frontier_and_default_names() {
        assert!(is_small_tier("acme-flash-2"));
        assert!(is_small_tier("qwen3:4b"));
        assert!(is_frontier_tier("future-opus-9"));
        assert!(is_frontier_tier("huge-70b"));
        assert!(!is_small_tier("banana"));
        let small = tier_rates("future-mini", false);
        let frontier = tier_rates("future-ultra", false);
        assert!(small.0 < frontier.0);
        assert!(tier_rates("mystery-70b", true).0 > tier_rates("mystery-1b", true).0);
    }

    #[test]
    fn overrides_load_and_win_over_the_catalog() {
        let text = r#"{
            "models": [
                {
                    "id": "zz-override-model",
                    "display": "ZZ Override",
                    "vendor": "Acme",
                    "family": "claude",
                    "keys": ["zz-override-model"],
                    "input": 9.0,
                    "output": 11.0,
                    "cache_read": 1.0,
                    "cache_write": 9.0
                }
            ]
        }"#;
        assert_eq!(parse_overrides(text).expect("parse"), 1);
        let rule = super::super::table::resolve("acme", "zz-override-model-2027");
        assert_eq!(rule.input, 9.0);
        assert_eq!(rule.output, 11.0);
        assert_eq!(rule.family, Family::Claude);
        assert_eq!(rule.display, "ZZ Override");
    }

    #[test]
    fn override_files_and_map_sections_are_supported() {
        assert_eq!(
            load_overrides(Path::new("/nonexistent/nodeai/pricing_override.json")).unwrap(),
            0
        );
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "nodeai-pricing-{}-{stamp}.json",
            std::process::id()
        ));
        let text = r#"{
            "models": {
                "zz-map-model": {
                    "family": "minimax",
                    "input": 7.0,
                    "output": 8.0
                }
            }
        }"#;
        fs::write(&path, text).expect("write override");
        assert_eq!(load_overrides(&path).expect("load"), 1);
        let rule = super::super::table::resolve("acme", "zz-map-model-2028");
        assert_eq!(rule.input, 7.0);
        assert_eq!(rule.output, 8.0);
        assert_eq!(rule.family, Family::MiniMax);
        // Omitted cache rates fall back to the detected tier.
        assert!(rule.cache_read > 0.0);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn unknown_models_get_stable_family_and_tier_fallbacks() {
        let first = super::super::table::resolve("acme", "future-flash-2");
        let second = super::super::table::resolve("acme", "future-flash-2-1017");
        assert!(std::ptr::eq(first, second));
        assert_eq!(first.family, Family::Other);
        assert!(first.input < 0.30);
        assert_eq!(first.label, "future-flash-2");

        let local = super::super::table::resolve("ollama", "mystery-70b.gguf");
        assert!(local.local);
        assert!(local.input >= 0.60);
        // A GGUF route is local even when the provider label is unknown.
        assert!(super::super::table::resolve("acme", "mystery-7b.gguf").local);
    }
}
