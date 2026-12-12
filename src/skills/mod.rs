//! AI-created skill discovery and hierarchy model.
//!
//! NodeAI watches the local agent workspaces for skills that AI models have
//! authored or updated. Skills are plain markdown files (`SKILL.md` or
//! `*.md`) living inside `.opencode/skills/`, `skills/`, `~/.hermes/skills/`,
//! `~/.openclaw/skills/`, `~/.claude/skills/`, and the portable data
//! directory. Each file is parsed for its name, domain, creator model,
//! timestamps, trigger, and instruction preview. Session logs are also scanned
//! for generated skill definitions, and a rich built-in sample hierarchy is
//! merged in whenever only a handful of real files exist.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Hard caps keep a runaway workspace from stalling the background scan.
const MAX_FILES: usize = 500;
const MAX_DEPTH: usize = 6;
const MAX_SESSION_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SESSION_SKILLS: usize = 20;
/// Reference price used to turn an estimated token cost into USD. Hosted
/// frontier routes average roughly $3 per million tokens.
const TOKEN_RATE_MICROS: u64 = 3;

/// Creator family used for the per-node color coding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CreatorFamily {
    DeepSeek,
    Claude,
    Qwen,
    Mistral,
    OpenAI,
    Google,
    Llama,
    Grok,
    Local,
    Other,
}

impl CreatorFamily {
    pub fn from_creator(creator: &str) -> Self {
        let value = creator.to_lowercase();
        if value.contains("deepseek") {
            CreatorFamily::DeepSeek
        } else if value.contains("claude") || value.contains("anthropic") {
            CreatorFamily::Claude
        } else if value.contains("qwen") || value.contains("alibaba") {
            CreatorFamily::Qwen
        } else if value.contains("mistral") || value.contains("ministral") {
            CreatorFamily::Mistral
        } else if value.contains("gpt") || value.contains("openai") || value.contains("codex") {
            CreatorFamily::OpenAI
        } else if value.contains("gemini") || value.contains("google") || value.contains("bard") {
            CreatorFamily::Google
        } else if value.contains("llama") || value.contains("meta") {
            CreatorFamily::Llama
        } else if value.contains("grok") || value.contains("xai") {
            CreatorFamily::Grok
        } else if value.contains("local")
            || value.contains("ollama")
            || value.contains("gguf")
            || value.contains("lmstudio")
        {
            CreatorFamily::Local
        } else {
            CreatorFamily::Other
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CreatorFamily::DeepSeek => "DeepSeek",
            CreatorFamily::Claude => "Claude",
            CreatorFamily::Qwen => "Qwen",
            CreatorFamily::Mistral => "Mistral",
            CreatorFamily::OpenAI => "OpenAI",
            CreatorFamily::Google => "Gemini",
            CreatorFamily::Llama => "Llama",
            CreatorFamily::Grok => "Grok",
            CreatorFamily::Local => "Local",
            CreatorFamily::Other => "Other",
        }
    }

    pub fn icon(self) -> char {
        match self {
            CreatorFamily::DeepSeek => '◈',
            CreatorFamily::Claude => '✦',
            CreatorFamily::Qwen => '❖',
            CreatorFamily::Mistral => '▲',
            CreatorFamily::OpenAI => '◉',
            CreatorFamily::Google => '✧',
            CreatorFamily::Llama => '✶',
            CreatorFamily::Grok => '✺',
            CreatorFamily::Local => '⬢',
            CreatorFamily::Other => '◆',
        }
    }
}

/// Where a skill node came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillOrigin {
    /// A markdown file discovered in an agent skill directory.
    File,
    /// A generated definition referenced by a session log.
    SessionLog,
    /// A built-in sample node used to seed the tree.
    Builtin,
}

impl SkillOrigin {
    pub fn label(self) -> &'static str {
        match self {
            SkillOrigin::File => "skill file",
            SkillOrigin::SessionLog => "session log",
            SkillOrigin::Builtin => "built-in sample",
        }
    }
}

/// One node in the AI-created skill hierarchy.
#[derive(Debug, Clone)]
pub struct Skill {
    /// Stable identifier: `file:<path>`, `session:<path>`, or `builtin:<slug>`.
    pub id: String,
    pub name: String,
    pub domain: String,
    /// Identifier of the parent skill, if this node is a sub-skill.
    pub parent: Option<String>,
    /// Creator model name exactly as discovered or inferred.
    pub creator: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// Exact number of recorded invocations.
    pub invocations: u64,
    /// Estimated tokens spent executing the skill.
    pub token_cost: u64,
    /// Estimated USD cost in micro-dollars.
    pub cost_micros: u64,
    pub path: String,
    pub trigger: String,
    pub instructions: Vec<String>,
    pub origin: SkillOrigin,
}

impl Skill {
    pub fn family(&self) -> CreatorFamily {
        CreatorFamily::from_creator(&self.creator)
    }

    pub fn is_sub_skill(&self) -> bool {
        self.parent.is_some()
    }
}

/// Aggregate view used by the inspector when a domain row is selected.
#[derive(Debug, Clone, Default)]
pub struct DomainSummary {
    pub skills: u64,
    pub invocations: u64,
    pub tokens: u64,
    pub cost_micros: u64,
    /// Creator model names ranked by the number of skills they authored.
    pub creators: Vec<(String, u64)>,
}

/// A rendered row of the flattened tree.
#[derive(Debug, Clone)]
pub enum TreeRowKind<'a> {
    Domain(&'a str),
    Skill(&'a Skill),
}

/// One flattened, expandable tree row.
#[derive(Debug, Clone)]
pub struct TreeRow<'a> {
    /// `d:<domain>` for domains, the skill id for skills.
    pub id: String,
    pub depth: usize,
    pub is_last: bool,
    /// For every ancestor level, whether that ancestor was its parent's last
    /// child. Drives the `│` guides in the branch prefix.
    pub ancestors_last: Vec<bool>,
    pub kind: TreeRowKind<'a>,
    pub children: usize,
    pub expanded: bool,
}

impl<'a> TreeRow<'a> {
    pub fn label(&self) -> &str {
        match self.kind {
            TreeRowKind::Domain(domain) => domain,
            TreeRowKind::Skill(skill) => skill.name.as_str(),
        }
    }

    pub fn expandable(&self) -> bool {
        self.children > 0
    }

    pub fn skill(&self) -> Option<&'a Skill> {
        match self.kind {
            TreeRowKind::Skill(skill) => Some(skill),
            TreeRowKind::Domain(_) => None,
        }
    }
}

/// The complete discovered hierarchy, or the built-in sample set.
#[derive(Debug, Clone, Default)]
pub struct SkillTree {
    pub skills: Vec<Skill>,
}

impl SkillTree {
    /// Scan every known skill workspace plus the portable data directory.
    pub fn discover(data_dir: &Path) -> Self {
        let session_text = read_session_text(data_dir);
        let lower_session = session_text.to_lowercase();
        let mut skills = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for (base, label) in candidate_dirs(data_dir) {
            if !base.is_dir() {
                continue;
            }
            let mut files = Vec::new();
            walk_markdown(&base, 0, &mut files);
            files.truncate(MAX_FILES);
            for path in files {
                if skills.len() >= MAX_FILES {
                    break;
                }
                if let Some(skill) = load_skill_file(&base, label, &path, &lower_session, &mut seen)
                {
                    skills.push(skill);
                }
            }
        }

        // A workspace-root `SKILL.md` is a valid standalone skill definition.
        for (path, label) in candidate_files(data_dir) {
            if skills.len() >= MAX_FILES {
                break;
            }
            let base = path.parent().unwrap_or(Path::new("."));
            if let Some(skill) = load_skill_file(base, label, &path, &lower_session, &mut seen) {
                skills.push(skill);
            }
        }

        // Generated definitions referenced from session logs.
        let mut session_skills = parse_session_skills(&session_text, &lower_session);
        for skill in session_skills.drain(..) {
            if seen.insert(skill.id.clone()) {
                skills.push(skill);
            }
        }

        // Split real files from samples so the sample set only fills gaps.
        let real_count = skills
            .iter()
            .filter(|skill| skill.origin != SkillOrigin::Builtin)
            .count();
        if real_count < 6 {
            let existing: HashSet<String> = skills
                .iter()
                .map(|skill| skill.name.to_lowercase())
                .collect();
            for sample in builtin_skills() {
                if !existing.contains(&sample.name.to_lowercase()) {
                    skills.push(sample);
                }
            }
        }

        let mut tree = SkillTree { skills };
        tree.resolve_parents();
        tree.skills.sort_by(|a, b| {
            a.domain
                .cmp(&b.domain)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
        tree
    }

    /// The built-in sample hierarchy used by previews and early startups.
    pub fn builtin() -> Self {
        let mut tree = SkillTree {
            skills: builtin_skills(),
        };
        tree.resolve_parents();
        tree
    }

    /// Shared immutable sample tree for render-only contexts and tests.
    pub fn fallback() -> &'static SkillTree {
        static FALLBACK: OnceLock<SkillTree> = OnceLock::new();
        FALLBACK.get_or_init(SkillTree::builtin)
    }

    /// Number of domains (top-level groups).
    pub fn domain_count(&self) -> usize {
        self.domain_names().len()
    }

    /// Domains in stable alphabetical order.
    pub fn domain_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .skills
            .iter()
            .map(|skill| skill.domain.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        names.sort();
        names
    }

    pub fn find(&self, id: &str) -> Option<&Skill> {
        self.skills.iter().find(|skill| skill.id == id)
    }

    pub fn domain_summary(&self, domain: &str) -> DomainSummary {
        let mut summary = DomainSummary::default();
        let mut creators: HashMap<String, u64> = HashMap::new();
        for skill in self.skills.iter().filter(|skill| skill.domain == domain) {
            summary.skills = summary.skills.saturating_add(1);
            summary.invocations = summary.invocations.saturating_add(skill.invocations);
            summary.tokens = summary.tokens.saturating_add(skill.token_cost);
            summary.cost_micros = summary.cost_micros.saturating_add(skill.cost_micros);
            let entry = creators.entry(skill.creator.clone()).or_insert(0);
            *entry = entry.saturating_add(1);
        }
        let mut creators: Vec<(String, u64)> = creators.into_iter().collect();
        creators.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        summary.creators = creators;
        summary
    }

    /// Skills in a domain that have no discovered parent.
    fn roots<'a>(&'a self, domain_skills: &[&'a Skill]) -> Vec<&'a Skill> {
        let ids: HashSet<&str> = domain_skills
            .iter()
            .map(|skill| skill.id.as_str())
            .collect();
        let mut roots: Vec<&Skill> = domain_skills
            .iter()
            .copied()
            .filter(|skill| match skill.parent.as_deref() {
                Some(parent) => !ids.contains(parent),
                None => true,
            })
            .collect();
        roots.sort_by(|a, b| {
            b.invocations
                .cmp(&a.invocations)
                .then_with(|| a.name.cmp(&b.name))
        });
        roots
    }

    fn children<'a>(&'a self, domain_skills: &[&'a Skill], parent: &str) -> Vec<&'a Skill> {
        let mut children: Vec<&Skill> = domain_skills
            .iter()
            .copied()
            .filter(|skill| skill.parent.as_deref() == Some(parent))
            .collect();
        children.sort_by(|a, b| {
            b.invocations
                .cmp(&a.invocations)
                .then_with(|| a.name.cmp(&b.name))
        });
        children
    }

    /// Flatten the hierarchy into render rows, honoring collapsed groups.
    pub fn rows(&self, collapsed: &HashSet<String>) -> Vec<TreeRow<'_>> {
        let mut out = Vec::new();
        let mut domains: BTreeMap<&str, Vec<&Skill>> = BTreeMap::new();
        for skill in &self.skills {
            domains
                .entry(skill.domain.as_str())
                .or_default()
                .push(skill);
        }
        for (domain, domain_skills) in domains {
            let domain_id = format!("d:{domain}");
            let expanded = !collapsed.contains(&domain_id);
            out.push(TreeRow {
                id: domain_id,
                depth: 0,
                is_last: true,
                ancestors_last: Vec::new(),
                kind: TreeRowKind::Domain(domain),
                children: domain_skills.len(),
                expanded,
            });
            if !expanded {
                continue;
            }
            let roots = self.roots(&domain_skills);
            let count = roots.len();
            for (index, skill) in roots.iter().enumerate() {
                let mut ancestors = Vec::new();
                self.push_skill(
                    &mut out,
                    skill,
                    &domain_skills,
                    collapsed,
                    1,
                    index + 1 == count,
                    &mut ancestors,
                );
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn push_skill<'a>(
        &'a self,
        out: &mut Vec<TreeRow<'a>>,
        skill: &'a Skill,
        domain_skills: &[&'a Skill],
        collapsed: &HashSet<String>,
        depth: usize,
        is_last: bool,
        ancestors: &mut Vec<bool>,
    ) {
        if depth > 24 {
            return;
        }
        let children = self.children(domain_skills, &skill.id);
        let expanded = !children.is_empty() && !collapsed.contains(&skill.id);
        out.push(TreeRow {
            id: skill.id.clone(),
            depth,
            is_last,
            ancestors_last: ancestors.clone(),
            kind: TreeRowKind::Skill(skill),
            children: children.len(),
            expanded,
        });
        if expanded {
            ancestors.push(is_last);
            let count = children.len();
            for (index, child) in children.iter().enumerate() {
                self.push_skill(
                    out,
                    child,
                    domain_skills,
                    collapsed,
                    depth + 1,
                    index + 1 == count,
                    ancestors,
                );
            }
            ancestors.pop();
        }
    }

    /// Every domain and every skill with children. Used by `c` (collapse all).
    pub fn expandable_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .domain_names()
            .into_iter()
            .map(|domain| format!("d:{domain}"))
            .collect();
        let with_children: HashSet<&str> = self
            .skills
            .iter()
            .filter_map(|skill| skill.parent.as_deref())
            .collect();
        for skill in &self.skills {
            if with_children.contains(skill.id.as_str()) {
                ids.push(skill.id.clone());
            }
        }
        ids
    }

    /// Replace name-based parent references with stable skill ids and break any
    /// accidental cycles in the discovered hierarchy.
    fn resolve_parents(&mut self) {
        let lookup: HashMap<(String, String), String> = self
            .skills
            .iter()
            .map(|skill| ((skill.domain.clone(), skill.name.clone()), skill.id.clone()))
            .collect();
        let by_id: HashMap<String, (String, String)> = self
            .skills
            .iter()
            .map(|skill| (skill.id.clone(), (skill.domain.clone(), skill.name.clone())))
            .collect();

        for skill in &mut self.skills {
            let Some(raw) = skill.parent.clone() else {
                continue;
            };
            let resolved = lookup
                .get(&(skill.domain.clone(), raw.clone()))
                .cloned()
                .or_else(|| {
                    by_id
                        .iter()
                        .find(|(_, (domain, name))| *domain == skill.domain && *name == raw)
                        .map(|(id, _)| id.clone())
                })
                .or_else(|| by_id.keys().find(|id| id.as_str() == raw).cloned());
            if resolved.as_deref() == Some(skill.id.as_str()) {
                skill.parent = None;
            } else {
                skill.parent = resolved;
            }
        }

        // Break cycles by walking up to a bounded depth.
        for index in 0..self.skills.len() {
            let start = self.skills[index].id.clone();
            let mut cursor = self.skills[index].parent.clone();
            let mut steps = 0;
            while let Some(parent) = cursor {
                if parent == start || steps > 64 {
                    self.skills[index].parent = None;
                    break;
                }
                cursor = self
                    .skills
                    .iter()
                    .find(|skill| skill.id == parent)
                    .and_then(|skill| skill.parent.clone());
                steps += 1;
            }
        }
    }
}

/// One (directory, domain label) scanning target.
fn candidate_dirs(data_dir: &Path) -> Vec<(PathBuf, &'static str)> {
    let mut dirs = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        for (rel, label) in [
            (".opencode/skills", "Workspace"),
            ("skills", "Workspace"),
            (".claude/skills", "Claude"),
            (".config/opencode/skills", "OpenCode"),
        ] {
            dirs.push((cwd.join(rel), label));
        }
    }
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        for (rel, label) in [
            (".hermes/skills", "Hermes"),
            (".openclaw/skills", "OpenClaw"),
            (".claude/skills", "Claude"),
            (".opencode/skills", "OpenCode"),
            (".config/opencode/skills", "OpenCode"),
        ] {
            dirs.push((home.join(rel), label));
        }
    }
    dirs.push((data_dir.join("skills"), "Workspace"));
    dirs
}

/// Standalone `SKILL.md` files that do not live inside a skills directory.
fn candidate_files(data_dir: &Path) -> Vec<(PathBuf, &'static str)> {
    let mut files = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        files.push((cwd.join("SKILL.md"), "Workspace"));
    }
    files.push((data_dir.join("SKILL.md"), "Workspace"));
    files
        .into_iter()
        .filter(|(path, _)| path.is_file())
        .collect()
}

/// Read one candidate file and parse it into a skill node.
fn load_skill_file(
    base: &Path,
    label: &str,
    path: &Path,
    lower_session: &str,
    seen: &mut HashSet<String>,
) -> Option<Skill> {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    if file_name.eq_ignore_ascii_case("readme.md") {
        return None;
    }
    if !seen.insert(format!("file:{}", path.display())) {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    parse_skill_file(base, label, path, &text, lower_session)
}

/// Recursively collect markdown files, never following directory symlinks.
fn walk_markdown(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_FILES {
            return;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            let name = path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("");
            if name == "node_modules" || name == "target" || name == ".git" {
                continue;
            }
            walk_markdown(&path, depth + 1, out);
        } else if file_type.is_file()
            && path
                .extension()
                .and_then(|value| value.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("md"))
                .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

/// Parse one skill markdown file into a node.
fn parse_skill_file(
    base: &Path,
    label: &str,
    path: &Path,
    text: &str,
    lower_session: &str,
) -> Option<Skill> {
    let meta = parse_frontmatter(text);
    let body = skill_body(text);
    let file_name = path.file_name().and_then(|value| value.to_str())?;
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("skill");
    let parent_dir = path
        .parent()
        .and_then(|value| value.file_name())
        .and_then(|value| value.to_str())
        .unwrap_or("");

    let name = meta
        .get("name")
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .or_else(|| first_heading(text))
        .unwrap_or_else(|| {
            if file_name.eq_ignore_ascii_case("SKILL.md") && !parent_dir.is_empty() {
                parent_dir.to_string()
            } else {
                stem.to_string()
            }
        });

    let domain = meta
        .get("category")
        .or_else(|| meta.get("domain"))
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| domain_from_path(base, path, label));

    let creator = meta
        .get("author")
        .or_else(|| meta.get("creator"))
        .or_else(|| meta.get("created_by"))
        .or_else(|| meta.get("model"))
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| infer_creator(text));

    let trigger = meta
        .get("description")
        .or_else(|| meta.get("trigger"))
        .or_else(|| meta.get("when_to_use"))
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .or_else(|| first_paragraph(body))
        .unwrap_or_else(|| format!("AI-created skill at {file_name}"));

    let parent = meta
        .get("parent")
        .or_else(|| meta.get("extends"))
        .filter(|value| !value.trim().is_empty())
        .cloned();

    let metadata = fs::metadata(path).ok();
    let modified = metadata
        .as_ref()
        .and_then(|value| value.modified().ok())
        .and_then(system_ms)
        .unwrap_or_else(now_ms);
    let created = metadata
        .as_ref()
        .and_then(|value| value.created().ok())
        .and_then(system_ms)
        .unwrap_or(modified);

    let key = name.to_lowercase();
    let mut invocations = 0u64;
    if key.chars().count() >= 3 {
        invocations = lower_session.matches(&key).count() as u64;
    }
    invocations = invocations.clamp(1, 1_000_000);
    let per_run = (body.chars().count() as u64 / 4).max(1);
    let token_cost = per_run.saturating_mul(invocations);

    Some(Skill {
        id: format!("file:{}", path.display()),
        name,
        domain,
        parent,
        creator,
        created_ms: created,
        updated_ms: modified,
        invocations,
        token_cost,
        cost_micros: token_cost.saturating_mul(TOKEN_RATE_MICROS),
        path: display_path(path),
        trigger: trigger.trim().to_string(),
        instructions: instruction_lines(body),
        origin: SkillOrigin::File,
    })
}

/// Extract a simple `key: value` YAML frontmatter block.
fn parse_frontmatter(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let trimmed = text.trim_start_matches('\u{feff}');
    if !trimmed.starts_with("---") {
        return map;
    }
    let mut lines = trimmed.lines();
    lines.next();
    for line in lines {
        let line = line.trim();
        if line == "---" || line == "..." {
            break;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim().to_lowercase();
            if key.is_empty() || key.contains(' ') {
                continue;
            }
            let value = value
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string();
            if !value.is_empty() && !value.starts_with('[') && !value.starts_with('{') {
                map.insert(key, value);
            }
        }
    }
    map
}

/// Body after the closing frontmatter delimiter.
fn skill_body(text: &str) -> &str {
    let trimmed = text.trim_start_matches('\u{feff}');
    if trimmed.starts_with("---") {
        let mut parts = trimmed.splitn(3, "---");
        let _ = parts.next();
        let _ = parts.next();
        parts.next().unwrap_or("")
    } else {
        trimmed
    }
}

fn first_heading(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("# ") {
            let value = rest.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn first_paragraph(body: &str) -> Option<String> {
    let mut collected: Vec<&str> = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with("```") {
            if collected.is_empty() {
                continue;
            }
            break;
        }
        if line.is_empty() {
            if collected.is_empty() {
                continue;
            }
            break;
        }
        collected.push(strip_markdown_prefix(line));
        if collected.len() >= 2 {
            break;
        }
    }
    if collected.is_empty() {
        None
    } else {
        Some(collected.join(" "))
    }
}

/// Strip heading, bullet, and ordered-list markers from one line.
fn strip_markdown_prefix(line: &str) -> &str {
    let mut line = line.trim();
    while let Some(rest) = line.strip_prefix('#') {
        line = rest.trim_start();
    }
    for prefix in ["- ", "* ", "+ ", "• "] {
        if let Some(rest) = line.strip_prefix(prefix) {
            line = rest.trim();
            break;
        }
    }
    if let Some((head, tail)) = line.split_once(". ") {
        if head.chars().all(|ch| ch.is_ascii_digit()) {
            line = tail.trim();
        }
    }
    line
}

fn instruction_lines(body: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with("```")
            || line.starts_with('>')
        {
            continue;
        }
        let line = strip_markdown_prefix(line);
        if line.is_empty() {
            continue;
        }
        let clipped: String = line.chars().take(200).collect();
        lines.push(clipped);
        if lines.len() >= 10 {
            break;
        }
    }
    lines
}

/// Domain derived from the first path component below the skills directory.
fn domain_from_path(base: &Path, path: &Path, label: &str) -> String {
    if let Ok(relative) = path.strip_prefix(base) {
        let components: Vec<String> = relative
            .components()
            .filter_map(|component| component.as_os_str().to_str().map(str::to_string))
            .collect();
        if components.len() > 1 {
            return components[0].clone();
        }
    }
    label.to_string()
}

/// Best-effort creator inference from the skill body.
fn infer_creator(text: &str) -> String {
    let lower = text.to_lowercase();
    let candidates = [
        ("deepseek", "DeepSeek"),
        ("claude", "Claude"),
        ("anthropic", "Claude"),
        ("qwen", "Qwen"),
        ("mistral", "Mistral"),
        ("ministral", "Mistral"),
        ("gpt-", "GPT"),
        ("openai", "OpenAI"),
        ("gemini", "Gemini"),
        ("llama", "Llama"),
        ("grok", "Grok"),
    ];
    for (needle, label) in candidates {
        if lower.contains(needle) {
            return label.to_string();
        }
    }
    "unknown model".to_string()
}

fn read_session_text(data_dir: &Path) -> String {
    let path = data_dir.join("events.jsonl");
    let Ok(metadata) = fs::metadata(&path) else {
        return String::new();
    };
    let length = metadata.len();
    if length == 0 {
        return String::new();
    }
    let Ok(bytes) = fs::read(&path) else {
        return String::new();
    };
    let start = if bytes.len() as u64 > MAX_SESSION_BYTES {
        bytes.len() - MAX_SESSION_BYTES as usize
    } else {
        0
    };
    String::from_utf8_lossy(&bytes[start..]).to_string()
}

/// Look for generated skill definitions referenced from JSON session records.
fn parse_session_skills(session_text: &str, lower_session: &str) -> Vec<Skill> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in session_text.lines() {
        if out.len() >= MAX_SESSION_SKILLS {
            break;
        }
        let lower = line.to_lowercase();
        if !(lower.contains("/skills/")
            || lower.contains("skill.md")
            || lower.contains("\"skill\""))
        {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let model = first_string_for_keys(&value, &["model", "creator", "author"])
            .unwrap_or_else(|| infer_creator(line));
        let mut candidates = Vec::new();
        collect_strings(&value, &mut candidates);
        for raw in candidates {
            let lower_raw = raw.to_lowercase();
            if !lower_raw.ends_with(".md")
                || !(lower_raw.contains("/skills/") || lower_raw.contains("skill.md"))
            {
                continue;
            }
            let name = Path::new(&raw)
                .parent()
                .and_then(|value| value.file_name())
                .and_then(|value| value.to_str())
                .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("skills"))
                .map(str::to_string)
                .or_else(|| {
                    Path::new(&raw)
                        .file_stem()
                        .and_then(|value| value.to_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "generated-skill".to_string());
            let id = format!("session:{raw}");
            if !seen.insert(id.clone()) {
                continue;
            }
            let key = name.to_lowercase();
            let invocations = if key.chars().count() >= 3 {
                (lower_session.matches(&key).count() as u64).clamp(1, 1_000_000)
            } else {
                1
            };
            let token_cost = (line.chars().count() as u64 / 4).max(1) * invocations;
            let domain = Path::new(&raw)
                .parent()
                .and_then(|value| value.parent())
                .and_then(|value| value.file_name())
                .and_then(|value| value.to_str())
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "Session Logs".to_string());
            out.push(Skill {
                id,
                name,
                domain,
                parent: None,
                creator: model.clone(),
                created_ms: now_ms(),
                updated_ms: now_ms(),
                invocations,
                token_cost,
                cost_micros: token_cost.saturating_mul(TOKEN_RATE_MICROS),
                path: raw,
                trigger: "Generated skill definition discovered in a session log".to_string(),
                instructions: vec![
                    "Captured from an agent session transcript".to_string(),
                    "Open the source session for the full definition".to_string(),
                ],
                origin: SkillOrigin::SessionLog,
            });
            if out.len() >= MAX_SESSION_SKILLS {
                break;
            }
        }
    }
    out
}

fn collect_strings(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(text) => out.push(text.clone()),
        serde_json::Value::Array(items) => {
            for item in items {
                collect_strings(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for value in map.values() {
                collect_strings(value, out);
            }
        }
        _ => {}
    }
}

fn first_string_for_keys(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                if keys.iter().any(|want| key.eq_ignore_ascii_case(want)) {
                    if let serde_json::Value::String(text) = value {
                        if !text.trim().is_empty() {
                            return Some(text.clone());
                        }
                    }
                }
            }
            map.values()
                .find_map(|value| first_string_for_keys(value, keys))
        }
        serde_json::Value::Array(items) => items
            .iter()
            .find_map(|value| first_string_for_keys(value, keys)),
        _ => None,
    }
}

fn system_ms(time: SystemTime) -> Option<i64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|value| value.as_millis().min(i64::MAX as u128) as i64)
}

fn now_ms() -> i64 {
    system_ms(SystemTime::now()).unwrap_or(0)
}

fn display_path(path: &Path) -> String {
    let raw = path.display().to_string();
    if let Some(home) = env::var_os("HOME") {
        let home = home.to_string_lossy().to_string();
        if let Some(rest) = raw.strip_prefix(&home) {
            return format!("~{rest}");
        }
    }
    raw
}

/// Rich sample hierarchy used when few skill files exist yet.
fn builtin_skills() -> Vec<Skill> {
    const BASE_MS: i64 = 1_796_000_000_000;
    const DAY_MS: i64 = 86_400_000;

    struct Sample {
        slug: &'static str,
        name: &'static str,
        domain: &'static str,
        parent: Option<&'static str>,
        creator: &'static str,
        days_ago: i64,
        updated_days_ago: i64,
        invocations: u64,
        token_cost: u64,
        path: &'static str,
        trigger: &'static str,
        instructions: &'static [&'static str],
    }

    let samples = [
        Sample {
            slug: "system-architect",
            name: "system-architect",
            domain: "Architecture",
            parent: None,
            creator: "Claude Opus 4.5",
            days_ago: 24,
            updated_days_ago: 2,
            invocations: 312,
            token_cost: 4_820_000,
            path: "~/.claude/skills/architecture/system-architect/SKILL.md",
            trigger:
                "Use when designing a service boundary, module split, or cross-cutting refactor.",
            instructions: &[
                "Map the current modules, owners, and data flow before proposing changes.",
                "Prefer the smallest structural change that removes the bottleneck.",
                "Write an explicit migration plan with rollback points.",
            ],
        },
        Sample {
            slug: "module-decomposer",
            name: "module-decomposer",
            domain: "Architecture",
            parent: Some("system-architect"),
            creator: "Qwen3 Coder 480B",
            days_ago: 18,
            updated_days_ago: 4,
            invocations: 148,
            token_cost: 1_260_000,
            path: "~/.opencode/skills/architecture/module-decomposer/SKILL.md",
            trigger: "Use after a system map exists to split it into shippable modules.",
            instructions: &[
                "Group behavior by change cadence, not by language.",
                "Keep public interfaces narrow and versioned.",
                "List every module's owner and test contract.",
            ],
        },
        Sample {
            slug: "migration-planner",
            name: "migration-planner",
            domain: "Architecture",
            parent: Some("system-architect"),
            creator: "DeepSeek V4.1 Flash",
            days_ago: 12,
            updated_days_ago: 1,
            invocations: 96,
            token_cost: 980_000,
            path: "~/.hermes/skills/architecture/migration-planner/SKILL.md",
            trigger: "Use when a refactor spans more than one deploy or data store.",
            instructions: &[
                "Sequence work into reversible steps with explicit checkpoints.",
                "Dual-write and shadow-read before switching traffic.",
                "Define the exact rollback command for every step.",
            ],
        },
        Sample {
            slug: "regression-hunter",
            name: "regression-hunter",
            domain: "Testing",
            parent: None,
            creator: "GPT-5 Codex",
            days_ago: 30,
            updated_days_ago: 3,
            invocations: 214,
            token_cost: 2_340_000,
            path: "~/.openclaw/skills/testing/regression-hunter/SKILL.md",
            trigger: "Use when a bug report references a recently working flow.",
            instructions: &[
                "Reproduce on the oldest known-good commit first.",
                "Bisect with a single deterministic command per step.",
                "Add the failing case to the permanent suite.",
            ],
        },
        Sample {
            slug: "flaky-test-triage",
            name: "flaky-test-triage",
            domain: "Testing",
            parent: Some("regression-hunter"),
            creator: "DeepSeek V4.1 Flash",
            days_ago: 9,
            updated_days_ago: 1,
            invocations: 121,
            token_cost: 760_000,
            path: "~/.opencode/skills/testing/flaky-test-triage/SKILL.md",
            trigger: "Use when a suite passes locally and fails intermittently in CI.",
            instructions: &[
                "Collect timing, seed, and concurrency from three failing runs.",
                "Quarantine the test before fixing it to unblock the queue.",
                "Fix the shared clock, port, or filesystem race at the root.",
            ],
        },
        Sample {
            slug: "schema-cartographer",
            name: "schema-cartographer",
            domain: "Data",
            parent: None,
            creator: "Gemini 3 Pro",
            days_ago: 21,
            updated_days_ago: 5,
            invocations: 188,
            token_cost: 3_120_000,
            path: "~/.claude/skills/data/schema-cartographer/SKILL.md",
            trigger: "Use before any query or migration against an unfamiliar database.",
            instructions: &[
                "Inventory tables, keys, and row counts in one pass.",
                "Draw the foreign-key graph and flag islands.",
                "Record which columns are nullable and which are derived.",
            ],
        },
        Sample {
            slug: "sql-optimizer",
            name: "sql-optimizer",
            domain: "Data",
            parent: Some("schema-cartographer"),
            creator: "Mistral Large 3",
            days_ago: 15,
            updated_days_ago: 2,
            invocations: 143,
            token_cost: 1_540_000,
            path: "~/.openclaw/skills/data/sql-optimizer/SKILL.md",
            trigger: "Use when a query is slow but the schema is already mapped.",
            instructions: &[
                "Capture the exact plan before changing anything.",
                "Prefer covering indexes over query rewrites.",
                "Re-measure with production-shaped data.",
            ],
        },
        Sample {
            slug: "threat-modeler",
            name: "threat-modeler",
            domain: "Security",
            parent: None,
            creator: "Claude Opus 4.5",
            days_ago: 27,
            updated_days_ago: 6,
            invocations: 87,
            token_cost: 1_180_000,
            path: "~/.claude/skills/security/threat-modeler/SKILL.md",
            trigger: "Use when a feature accepts untrusted input or crosses a trust boundary.",
            instructions: &[
                "Enumerate assets, actors, and entry points.",
                "Score each threat by impact and reachability.",
                "Attach one concrete mitigation to every high finding.",
            ],
        },
        Sample {
            slug: "secret-scanner",
            name: "secret-scanner",
            domain: "Security",
            parent: Some("threat-modeler"),
            creator: "Qwen3 Coder 480B",
            days_ago: 11,
            updated_days_ago: 1,
            invocations: 64,
            token_cost: 420_000,
            path: "~/.opencode/skills/security/secret-scanner/SKILL.md",
            trigger: "Use before every commit that touches configuration or CI.",
            instructions: &[
                "Scan the staged diff, not the whole tree, for new credentials.",
                "Check environment files, workflows, and test fixtures.",
                "Rotate first, then scrub history if a key leaked.",
            ],
        },
        Sample {
            slug: "release-notes-writer",
            name: "release-notes-writer",
            domain: "Ops",
            parent: None,
            creator: "DeepSeek V4.1 Flash",
            days_ago: 8,
            updated_days_ago: 0,
            invocations: 256,
            token_cost: 640_000,
            path: "~/.hermes/skills/ops/release-notes-writer/SKILL.md",
            trigger: "Use when tagging a release and the changelog needs to be exact.",
            instructions: &[
                "Group entries by user impact, not by commit author.",
                "Link every fix to its issue and every feature to its docs.",
                "Call out migrations and breaking changes first.",
            ],
        },
    ];

    samples
        .iter()
        .map(|sample| Skill {
            id: format!("builtin:{}", sample.slug),
            name: sample.name.to_string(),
            domain: sample.domain.to_string(),
            parent: sample.parent.map(str::to_string),
            creator: sample.creator.to_string(),
            created_ms: BASE_MS.saturating_sub(sample.days_ago * DAY_MS),
            updated_ms: BASE_MS.saturating_sub(sample.updated_days_ago * DAY_MS),
            invocations: sample.invocations,
            token_cost: sample.token_cost,
            cost_micros: sample.token_cost.saturating_mul(TOKEN_RATE_MICROS),
            path: sample.path.to_string(),
            trigger: sample.trigger.to_string(),
            instructions: sample
                .instructions
                .iter()
                .map(|line| (*line).to_string())
                .collect(),
            origin: SkillOrigin::Builtin,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_tree_groups_domains_and_skills() {
        let tree = SkillTree::builtin();
        assert!(tree.skills.len() >= 10);
        let domains = tree.domain_names();
        assert!(domains.contains(&"Architecture".to_string()));
        assert!(domains.contains(&"Testing".to_string()));
        let rows = tree.rows(&HashSet::new());
        assert!(rows
            .iter()
            .any(|row| row.depth == 0 && row.label() == "Architecture"));
        assert!(rows.iter().any(|row| row.depth >= 2), "missing sub-skills");
        assert!(rows.iter().any(|row| row.expandable()));
    }

    #[test]
    fn collapsing_hides_children_and_can_be_restored() {
        let tree = SkillTree::builtin();
        let mut collapsed = HashSet::new();
        let all = tree.rows(&collapsed).len();
        for id in tree.expandable_ids() {
            collapsed.insert(id);
        }
        let folded = tree.rows(&collapsed);
        assert!(folded.len() < all);
        assert!(folded.iter().all(|row| row.children == 0 || !row.expanded));
        collapsed.clear();
        assert_eq!(tree.rows(&collapsed).len(), all);
    }

    #[test]
    fn every_expandable_id_actually_has_children() {
        let tree = SkillTree::builtin();
        for id in tree.expandable_ids() {
            let rows = tree.rows(&HashSet::new());
            let row = rows.iter().find(|row| row.id == id).expect("row");
            assert!(row.children > 0, "{id} should have children");
        }
    }

    #[test]
    fn creator_families_map_to_icons() {
        assert_eq!(
            CreatorFamily::from_creator("DeepSeek V4"),
            CreatorFamily::DeepSeek
        );
        assert_eq!(
            CreatorFamily::from_creator("Claude Opus"),
            CreatorFamily::Claude
        );
        assert_eq!(
            CreatorFamily::from_creator("ollama/llama3"),
            CreatorFamily::Llama
        );
        assert_eq!(CreatorFamily::from_creator("mystery"), CreatorFamily::Other);
        assert_eq!(CreatorFamily::Claude.icon(), '✦');
    }

    #[test]
    fn frontmatter_and_body_are_parsed() {
        let text = "---\nname: sample-skill\ndescription: Use for tests\ncategory: Demo\nauthor: Claude\nparent: root-skill\n---\n# sample-skill\n\n- First step\n- Second step\n";
        let meta = parse_frontmatter(text);
        assert_eq!(meta.get("name").map(String::as_str), Some("sample-skill"));
        assert_eq!(meta.get("category").map(String::as_str), Some("Demo"));
        assert_eq!(meta.get("author").map(String::as_str), Some("Claude"));
        let body = skill_body(text);
        assert!(body.contains("First step"));
        assert_eq!(first_heading(text).as_deref(), Some("sample-skill"));
        assert_eq!(
            first_paragraph(body).as_deref(),
            Some("First step Second step")
        );
        let lines = instruction_lines(body);
        assert_eq!(lines[0], "First step");
    }

    #[test]
    fn session_logs_are_scanned_for_generated_skills() {
        let text = "{\"model\":\"Qwen3\",\"path\":\"/home/me/.opencode/skills/demo/generated/SKILL.md\"}\n";
        let lower = text.to_lowercase();
        let skills = parse_session_skills(text, &lower);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].origin, SkillOrigin::SessionLog);
        assert_eq!(skills[0].creator, "Qwen3");
        assert!(skills[0].path.ends_with("SKILL.md"));
    }

    #[test]
    fn discovery_merges_fallback_samples_for_an_empty_workspace() {
        let dir = std::env::temp_dir().join(format!(
            "nodeai-skills-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::create_dir_all(&dir);
        let tree = SkillTree::discover(&dir);
        assert!(tree.skills.len() >= 10);
        assert!(tree.domain_count() >= 3);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn discovers_real_skill_files_with_frontmatter_and_usage() {
        let dir = std::env::temp_dir().join(format!(
            "nodeai-skills-real-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let skill_dir = dir.join("skills").join("Automation").join("deploy-bot");
        fs::create_dir_all(&skill_dir).expect("create skill dir");
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: deploy-bot\ndescription: Use when shipping a release candidate\ncategory: Automation\nauthor: DeepSeek V4.1 Flash\n---\n# deploy-bot\n\n- Build the artifact\n- Verify the health check\n",
        )
        .expect("write skill");
        fs::write(
            dir.join("events.jsonl"),
            "{\"note\":\"deploy-bot\"}\n{\"note\":\"deploy-bot\"}\n",
        )
        .expect("write log");
        let tree = SkillTree::discover(&dir);
        let skill = tree
            .skills
            .iter()
            .find(|skill| skill.name == "deploy-bot")
            .expect("discovered skill");
        assert_eq!(skill.domain, "Automation");
        assert_eq!(skill.creator, "DeepSeek V4.1 Flash");
        assert_eq!(skill.origin, SkillOrigin::File);
        assert!(skill.invocations >= 2);
        assert!(skill.token_cost >= skill.invocations);
        assert!(!skill.instructions.is_empty());
        assert!(skill.path.ends_with("SKILL.md"));
        let rows = tree.rows(&HashSet::new());
        let row = rows
            .iter()
            .find(|row| row.id == skill.id)
            .expect("skill row");
        assert_eq!(row.depth, 1);
        let _ = fs::remove_dir_all(dir);
    }
}
