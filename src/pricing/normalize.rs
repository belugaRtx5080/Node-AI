//! Model-name normalization and family taxonomy.
//!
//! Model identifiers arrive from many harnesses, so the same weights can show
//! up as `deepseek/deepseek-v4.1-flash-1017`, `deepseek-v4.1-flash-free`, or
//! `hf.co/user/MNN-Pocket-0.3B-GGUF:Q8_0`. Normalization strips routing
//! prefixes, `:free` markers, GGUF wrappers, and quantization tags so the
//! pricing table can recognize the underlying tier in every case.

/// Model family used by the Models Hub category icons. Provider names live in
/// this module so the rest of NodeAI can stay vendor-neutral.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    DeepSeek,
    Claude,
    OpenAI,
    Google,
    Qwen,
    Mistral,
    Meta,
    Nvidia,
    Zhipu,
    Moonshot,
    Xai,
    Tencent,
    Muse,
    Iceman,
    MiniMax,
    Reflection,
    Subquadratic,
    Local,
    Other,
}

impl Family {
    /// Distinct single-cell icon rendered in the Models Hub list.
    pub fn icon(self) -> char {
        match self {
            Family::DeepSeek => '◈',
            Family::Claude => '✦',
            Family::OpenAI => '◉',
            Family::Google => '◆',
            Family::Qwen => '❖',
            Family::Mistral => '▲',
            Family::Meta => '◇',
            Family::Nvidia => '▫',
            Family::Zhipu => '✧',
            Family::Moonshot => '✶',
            Family::Xai => '✷',
            Family::Tencent => '▴',
            Family::Muse => '✺',
            Family::Iceman => '❅',
            Family::MiniMax => '✹',
            Family::Reflection => '◍',
            Family::Subquadratic => '⬣',
            Family::Local => '⬢',
            Family::Other => '◌',
        }
    }

    /// Short label shown next to the icon in the profile header.
    pub fn label(self) -> &'static str {
        match self {
            Family::DeepSeek => "DeepSeek",
            Family::Claude => "Claude",
            Family::OpenAI => "OpenAI",
            Family::Google => "Google",
            Family::Qwen => "Qwen",
            Family::Mistral => "Mistral",
            Family::Meta => "Meta",
            Family::Nvidia => "NVIDIA",
            Family::Zhipu => "Zhipu",
            Family::Moonshot => "Moonshot",
            Family::Xai => "xAI",
            Family::Tencent => "Tencent",
            Family::Muse => "Muse",
            Family::Iceman => "Iceman",
            Family::MiniMax => "MiniMax",
            Family::Reflection => "Reflection",
            Family::Subquadratic => "Subquadratic",
            Family::Local => "Local",
            Family::Other => "Other",
        }
    }

    /// Conservative family guess for uncatalogued identifiers.
    pub fn from_name(model: &str) -> Self {
        let name = model.to_ascii_lowercase();
        let table: [(&str, Family); 30] = [
            ("deepseek", Family::DeepSeek),
            ("claude", Family::Claude),
            ("opus", Family::Claude),
            ("sonnet", Family::Claude),
            ("haiku", Family::Claude),
            ("gpt", Family::OpenAI),
            ("chatgpt", Family::OpenAI),
            ("o1", Family::OpenAI),
            ("o3", Family::OpenAI),
            ("o4", Family::OpenAI),
            ("gemini", Family::Google),
            ("gemma", Family::Google),
            ("qwen", Family::Qwen),
            ("mistral", Family::Mistral),
            ("ministral", Family::Mistral),
            ("codestral", Family::Mistral),
            ("llama", Family::Meta),
            ("nemotron", Family::Nvidia),
            ("glm", Family::Zhipu),
            ("kimi", Family::Moonshot),
            ("moonshot", Family::Moonshot),
            ("grok", Family::Xai),
            ("hy4", Family::Tencent),
            ("hunyuan", Family::Tencent),
            ("muse", Family::Muse),
            ("iceman", Family::Iceman),
            ("minimax", Family::MiniMax),
            ("reflection", Family::Reflection),
            ("subq", Family::Subquadratic),
            ("subquadratic", Family::Subquadratic),
        ];
        for (key, family) in table {
            if name.contains(key) {
                return family;
            }
        }
        Family::Other
    }

    /// Parse a family name from an external pricing override. Unknown names
    /// fall back to [`Family::Other`] so a typo never hides a model.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "deepseek" => Family::DeepSeek,
            "claude" | "anthropic" => Family::Claude,
            "openai" | "gpt" => Family::OpenAI,
            "google" | "gemini" => Family::Google,
            "qwen" | "alibaba" => Family::Qwen,
            "mistral" | "ministral" => Family::Mistral,
            "meta" | "llama" => Family::Meta,
            "nvidia" | "nemotron" => Family::Nvidia,
            "zhipu" | "glm" => Family::Zhipu,
            "moonshot" | "kimi" => Family::Moonshot,
            "xai" | "grok" => Family::Xai,
            "tencent" | "hy4" | "hunyuan" => Family::Tencent,
            "muse" => Family::Muse,
            "iceman" => Family::Iceman,
            "minimax" => Family::MiniMax,
            "reflection" => Family::Reflection,
            "subquadratic" | "subq" => Family::Subquadratic,
            "local" => Family::Local,
            _ => Family::Other,
        }
    }
}

/// True when the identifier is a local runtime (Ollama, llama.cpp, ...).
/// These providers never produce a bill; NodeAI reports equivalent value.
pub fn is_local_provider(provider: &str) -> bool {
    matches!(
        provider.trim().to_ascii_lowercase().as_str(),
        "ollama"
            | "lmstudio"
            | "lm-studio"
            | "llamacpp"
            | "llama-cpp"
            | "llama.cpp"
            | "vllm"
            | "local"
            | "mlx"
            | "jan"
            | "kobold"
            | "koboldcpp"
            | "oobabooga"
            | "text-generation-webui"
            | "sglang"
            | "docker-model-runner"
    )
}

/// Quantization and route tags that carry no model identity.
const TAG_TAGS: &[&str] = &[
    "q2_k", "q3_k", "q3_k_m", "q3_k_s", "q4_0", "q4_1", "q4_k", "q4_k_m", "q4_k_s", "q5_k",
    "q5_k_m", "q5_k_s", "q6_k", "q8_0", "iq2_xxs", "iq3_xs", "iq4_xs", "fp16", "fp32", "bf16",
    "f16", "f32", "int4", "int8", "awq", "gptq", "mlx", "4bit", "8bit",
];

/// Wrapper and packaging suffixes stripped from the end of an identifier.
const WRAPPER_SUFFIXES: &[&str] = &[
    "-gguf", ".gguf", "-awq", "-gptq", "-fp16", "-bf16", "-fp8", "-int4", "-int8", "-4bit",
    "-8bit", "-mlx",
];

fn is_tag(tag: &str) -> bool {
    TAG_TAGS.contains(&tag)
}

/// Lowercase, routing-free identifier used for pricing lookups.
///
/// Handles OpenRouter/vendor prefixes (`deepseek/`, `anthropic/`, `z-ai/`),
/// hf.co paths, `:free` markers, `:latest`, GGUF wrappers, and quantization
/// tags. Parameter sizes such as `qwen3:4b` survive normalization because they
/// are meaningful for local models.
pub fn normalize_model(model: &str) -> String {
    let mut name = model.trim().to_ascii_lowercase();
    if let Some((_, last)) = name.rsplit_once('/') {
        name = last.to_string();
    }
    if let Some((base, tag)) = name.rsplit_once(':') {
        if tag == "free" || tag == "latest" || tag == "preview" || is_tag(tag) {
            name = base.to_string();
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for suffix in WRAPPER_SUFFIXES {
            if let Some(rest) = name.strip_suffix(suffix) {
                name = rest.to_string();
                changed = true;
            }
        }
    }
    // Free routes are a billing property, not a different set of weights.
    if let Some(rest) = name.strip_suffix("-free") {
        name = rest.to_string();
    }
    // Strip a trailing numeric build tag such as `-1017` while keeping model
    // version numbers that are part of a dotted name (`-4.1`).
    if let Some((base, tail)) = name.rsplit_once('-') {
        if tail.len() >= 4 && tail.chars().all(|ch| ch.is_ascii_digit()) {
            name = base.to_string();
        }
    }
    name
}

/// True when the model is served through a zero-cost route. Free routes are
/// billed at `$0.00` but still report their equivalent cloud API value.
pub fn is_free_route(model: &str) -> bool {
    model
        .to_ascii_lowercase()
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|part| part == "free")
}

/// Clean, human-readable model name for the Models Hub list. Routing prefixes
/// and packaging noise are removed while route-distinguishing suffixes such as
/// `-free` or build numbers stay visible.
pub fn display_name(model: &str) -> String {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return "unknown".to_string();
    }
    let mut name = trimmed.to_string();
    if let Some((_, last)) = name.rsplit_once('/') {
        name = last.to_string();
    }
    let lower = name.to_ascii_lowercase();
    if let Some((base, tag)) = lower.rsplit_once(':') {
        if tag == "latest" || tag == "preview" || is_tag(tag) {
            name = name[..base.len()].to_string();
        }
    }
    let lowered = name.to_ascii_lowercase();
    for suffix in WRAPPER_SUFFIXES {
        if lowered.ends_with(suffix) {
            name.truncate(name.len() - suffix.len());
            break;
        }
    }
    if name.is_empty() {
        trimmed.to_string()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_vendor_prefixes_and_free_markers() {
        assert_eq!(
            normalize_model("deepseek/deepseek-v4.1-flash-1017"),
            "deepseek-v4.1-flash"
        );
        assert_eq!(
            normalize_model("deepseek-v4.1-flash-free"),
            "deepseek-v4.1-flash"
        );
        assert_eq!(
            normalize_model("anthropic/claude-haiku-5.5"),
            "claude-haiku-5.5"
        );
        assert_eq!(normalize_model("z-ai/glm-5.4"), "glm-5.4");
    }

    #[test]
    fn strips_gguf_wrappers_and_quant_tags() {
        let name = normalize_model("hf.co/taobao-mnn/MNN-Pocket-0.3B-GGUF:Q8_0");
        assert_eq!(name, "mnn-pocket-0.3b");
        assert_eq!(normalize_model("qwen3:4b"), "qwen3:4b");
        assert_eq!(normalize_model("gemma4:e2b"), "gemma4:e2b");
        assert_eq!(normalize_model("phi4-mini:latest"), "phi4-mini");
    }

    #[test]
    fn free_routes_are_detected_but_not_confused_with_substrings() {
        assert!(is_free_route("deepseek-v4.1-flash-free"));
        assert!(is_free_route("deepseek/deepseek-r1:free"));
        assert!(is_free_route("iceman-free"));
        assert!(!is_free_route("freedom-7b"));
        assert!(!is_free_route("deepseek-v4.1-flash"));
    }

    #[test]
    fn display_names_are_clean_but_still_distinct() {
        assert_eq!(
            display_name("deepseek/deepseek-v4.1-flash-1017"),
            "deepseek-v4.1-flash-1017"
        );
        assert_eq!(
            display_name("hf.co/taobao-mnn/MNN-Pocket-0.3B-GGUF:Q8_0"),
            "MNN-Pocket-0.3B"
        );
        assert_eq!(display_name(""), "unknown");
    }

    #[test]
    fn families_carry_distinct_icons() {
        let families = [
            Family::DeepSeek,
            Family::Claude,
            Family::OpenAI,
            Family::Google,
            Family::Qwen,
            Family::Mistral,
            Family::Meta,
            Family::Nvidia,
            Family::Zhipu,
            Family::Moonshot,
            Family::Xai,
            Family::Tencent,
            Family::Muse,
            Family::Iceman,
            Family::MiniMax,
            Family::Reflection,
            Family::Subquadratic,
            Family::Local,
            Family::Other,
        ];
        let mut seen = Vec::new();
        for family in families {
            assert!(
                !seen.contains(&family.icon()),
                "duplicate icon for {family:?}: {}",
                family.icon()
            );
            seen.push(family.icon());
        }
        assert_eq!(Family::from_name("deepseek-v4.1-flash"), Family::DeepSeek);
        assert_eq!(Family::from_name("claude-haiku-5.5"), Family::Claude);
        assert_eq!(Family::from_name("qwen3:4b"), Family::Qwen);
        assert_eq!(Family::from_name("minimax-m2"), Family::MiniMax);
        assert_eq!(Family::from_name("reflection-70b"), Family::Reflection);
        assert_eq!(Family::from_name("subq-1"), Family::Subquadratic);
        assert_eq!(Family::parse("anthropic"), Family::Claude);
        assert_eq!(Family::parse("not-a-family"), Family::Other);
    }
}
