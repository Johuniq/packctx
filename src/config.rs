//! `.packctx.toml` project configuration.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::render::{Format, Order};
use crate::tokens::{TokenizerKind, parse_bytes, parse_count};

pub const FILE_NAME: &str = ".packctx.toml";

/// A number that may be written as `50000` or `"50k"`.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Amount {
    Int(u64),
    Text(String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub budget: Option<Amount>,
    pub format: Option<Format>,
    pub tokenizer: Option<TokenizerKind>,
    pub order: Option<Order>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub max_file_size: Option<Amount>,
    pub max_file_tokens: Option<Amount>,
    pub full_ratio: Option<f64>,
    pub symbols: Option<bool>,
    pub redact: Option<bool>,
    pub git: Option<bool>,
    pub line_numbers: Option<bool>,
    pub tree: Option<bool>,
}

impl Config {
    /// Load `explicit`, or `<root>/.packctx.toml` if present, else defaults.
    pub fn load(root: &Path, explicit: Option<&Path>) -> Result<Config> {
        let path = match explicit {
            Some(p) => p.to_path_buf(),
            None => {
                let p = root.join(FILE_NAME);
                if !p.is_file() {
                    return Ok(Config::default());
                }
                p
            }
        };
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn budget(&self) -> Result<Option<usize>> {
        self.budget.as_ref().map(count).transpose()
    }

    pub fn max_file_tokens(&self) -> Result<Option<usize>> {
        self.max_file_tokens.as_ref().map(count).transpose()
    }

    pub fn max_file_size(&self) -> Result<Option<u64>> {
        self.max_file_size
            .as_ref()
            .map(|a| match a {
                Amount::Int(i) => Ok(*i),
                Amount::Text(s) => parse_bytes(s).map_err(anyhow::Error::msg),
            })
            .transpose()
    }
}

fn count(a: &Amount) -> Result<usize> {
    match a {
        Amount::Int(i) => Ok(*i as usize),
        Amount::Text(s) => parse_count(s).map_err(anyhow::Error::msg),
    }
}

pub const TEMPLATE: &str = r#"# packctx configuration. Every key is optional; CLI flags override these values.

# Token budget for the whole bundle (accepts 50000, "50k", "1.5m").
budget = "100k"

# Output format: "markdown" | "xml" | "plain" | "json".
format = "markdown"

# Token counter: "o200k" | "cl100k" | "approx".
tokenizer = "o200k"

# File order inside the bundle: "path" | "rank".
order = "path"

# Extra glob filters (gitignore syntax). `include` acts as a whitelist.
include = []
exclude = ["**/*.generated.*", "docs/archive/**"]

# Skip files larger than this (bytes; accepts "512k", "2m").
max_file_size = "1m"

# Share of the budget reserved for full file contents (the rest holds outlines).
full_ratio = 0.8

# Features.
symbols = true        # tree-sitter outlines + import graph
redact = true         # scrub likely secrets from file contents
git = true            # use git history to boost recently changed files
line_numbers = true   # line-number gutter in outlines
tree = true           # directory tree + omitted-files summary
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses() {
        let c: Config = toml::from_str(TEMPLATE).unwrap();
        assert_eq!(c.budget().unwrap(), Some(100_000));
        assert_eq!(c.format, Some(Format::Markdown));
        assert_eq!(c.max_file_size().unwrap(), Some(1024 * 1024));
        assert_eq!(c.exclude.len(), 2);
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(toml::from_str::<Config>("budgett = 5").is_err());
    }
}
