//! Minimal dependency-free command line parsing.

use anyhow::{bail, Context, Result};
use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Args {
    pub data_dir: PathBuf,
    pub snapshot: bool,
    pub preview: bool,
    /// Optional tab number used by `--preview` (1-11).
    pub tab: Option<u8>,
    /// Optional window label for `--preview` (24h, 7d, 30d, all).
    pub window: Option<String>,
    /// Optional trends granularity for `--preview` (days, months, years).
    pub period: Option<String>,
    pub help: bool,
    pub version: bool,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("./nodeai_data"),
            snapshot: false,
            preview: false,
            tab: None,
            window: None,
            period: None,
            help: false,
            version: false,
        }
    }
}

pub fn parse() -> Result<Args> {
    parse_args(env::args().skip(1).collect())
}

pub fn parse_args(arguments: Vec<String>) -> Result<Args> {
    let mut args = Args::default();
    let mut index = 0usize;

    while index < arguments.len() {
        let argument = &arguments[index];
        match argument.as_str() {
            "--data-dir" => {
                let value = arguments
                    .get(index + 1)
                    .context("--data-dir requires a PATH argument")?;
                args.data_dir = expand_path(value);
                index += 2;
                continue;
            }
            "--tab" => {
                let value = arguments
                    .get(index + 1)
                    .context("--tab requires a NUMBER argument (1-11)")?;
                let tab: u8 = value
                    .parse()
                    .with_context(|| format!("invalid tab number: {value}"))?;
                if !(1..=11).contains(&tab) {
                    bail!("--tab must be between 1 and 11");
                }
                args.tab = Some(tab);
                index += 2;
                continue;
            }
            "--window" => {
                let value = arguments
                    .get(index + 1)
                    .context("--window requires one of: 24h, 7d, 30d, all")?;
                if !matches!(value.as_str(), "24h" | "7d" | "30d" | "all") {
                    bail!("--window must be one of: 24h, 7d, 30d, all");
                }
                args.window = Some(value.clone());
                index += 2;
                continue;
            }
            "-h" | "--help" => args.help = true,
            "-V" | "--version" => args.version = true,
            "--period" => {
                let value = arguments
                    .get(index + 1)
                    .context("--period requires one of: days, months, years")?;
                if !matches!(value.as_str(), "days" | "months" | "years") {
                    bail!("--period must be one of: days, months, years");
                }
                args.period = Some(value.clone());
                index += 2;
                continue;
            }
            "--snapshot" => args.snapshot = true,
            "--preview" => args.preview = true,
            other if other.starts_with("--data-dir=") => {
                let value = other.trim_start_matches("--data-dir=");
                if value.is_empty() {
                    bail!("--data-dir requires a non-empty PATH argument");
                }
                args.data_dir = expand_path(value);
            }
            other => bail!("unknown argument: {other}. Try --help."),
        }
        index += 1;
    }

    Ok(args)
}

fn expand_path(value: &str) -> PathBuf {
    if value == "~" {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = value.strip_prefix("~/") {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(value)
}

pub fn help() -> String {
    format!(
        "NodeAI v{} — local AI usage dashboard

Usage: nodeai [options]

Options:
  --data-dir <PATH>  Portable data directory (default: ./nodeai_data)
  --snapshot         Print a one-shot exact report and exit
  --preview          Render one plain-text dashboard frame and exit
  --tab <1-11>       Preview tab: 1 Overview, 2 Models, 3 Daily, 4 Projects,
                     5 Charts, 6 Achievements, 7 Trends, 8 Growth,
                     9 Models Hub, 10 Skill Tree, 11 Settings (with --preview)
  --window <W>       Preview window: 24h, 7d, 30d, or all
  --period <P>       Trends granularity: days, months, or years
  -h, --help         Show this help
  -V, --version      Show version

Keys:
  1-9,0 tabs (press 1 twice for 11 Settings)   w window   m cumulative
  g period   b backup   t title   s theme   r sync   q quit
  Enter/click toggle skill branch   e/c expand/collapse all
  Settings: Enter activate, type a path/JSON, Esc cancel, y confirm reset
  Mouse: click tabs, window filters, bars on [5 Charts] / [7 Trends],
         hover/click points on [8 Growth], models in [9 Models Hub],
         skill rows in [10 Skill Tree], and export/import/reset in [11 Settings].

NodeAI stores normalized events in <data-dir>/events.jsonl and
<data-dir>/nodeai.db. Copy the folder between machines to merge usage;
deterministic hashes prevent duplicates. Drop a .jsonl export into
<data-dir>/backup/ to merge it automatically.

Pricing: built-in families are matched fuzzily; unknown models receive smart
fallback tiers. Optional overrides live in <data-dir>/pricing_override.json.
",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_defaults_and_flags() {
        let args = parse_args(vec!["--snapshot".to_string()]).unwrap();
        assert!(args.snapshot);
        assert_eq!(args.data_dir, PathBuf::from("./nodeai_data"));

        let args = parse_args(vec!["--data-dir".to_string(), "/tmp/data".to_string()]).unwrap();
        assert_eq!(args.data_dir, PathBuf::from("/tmp/data"));

        let args = parse_args(vec!["--data-dir=/tmp/other".to_string()]).unwrap();
        assert_eq!(args.data_dir, PathBuf::from("/tmp/other"));

        let args = parse_args(vec![
            "--preview".to_string(),
            "--tab".to_string(),
            "7".to_string(),
            "--period".to_string(),
            "months".to_string(),
        ])
        .unwrap();
        assert_eq!(args.tab, Some(7));
        assert_eq!(args.period.as_deref(), Some("months"));
    }

    #[test]
    fn accepts_the_growth_tab_number() {
        let args = parse_args(vec![
            "--preview".to_string(),
            "--tab".to_string(),
            "8".to_string(),
        ])
        .unwrap();
        assert_eq!(args.tab, Some(8));
    }

    #[test]
    fn accepts_the_models_hub_tab_number() {
        let args = parse_args(vec![
            "--preview".to_string(),
            "--tab".to_string(),
            "9".to_string(),
        ])
        .unwrap();
        assert_eq!(args.tab, Some(9));
    }

    #[test]
    fn accepts_the_skill_tree_tab_number() {
        let args = parse_args(vec![
            "--preview".to_string(),
            "--tab".to_string(),
            "10".to_string(),
        ])
        .unwrap();
        assert_eq!(args.tab, Some(10));
    }

    #[test]
    fn accepts_the_settings_tab_number() {
        let args = parse_args(vec![
            "--preview".to_string(),
            "--tab".to_string(),
            "11".to_string(),
        ])
        .unwrap();
        assert_eq!(args.tab, Some(11));
    }

    #[test]
    fn rejects_unknown_arguments_and_missing_values() {
        assert!(parse_args(vec!["--nope".to_string()]).is_err());
        assert!(parse_args(vec!["--data-dir".to_string()]).is_err());
        assert!(parse_args(vec!["--tab".to_string(), "12".to_string()]).is_err());
        assert!(parse_args(vec!["--period".to_string(), "weeks".to_string()]).is_err());
    }
}
