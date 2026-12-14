//! Command-line interface definition and option resolution.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};

use crate::config::Config;
use crate::pack::{DEFAULT_BUDGET, DEFAULT_FULL_RATIO, DEFAULT_MAX_FILE_SIZE, Mode, Options};
use crate::render::{Format, Order};
use crate::tokens::{TokenizerKind, parse_bytes, parse_count};

const EXAMPLES: &str = "\
Examples:
  packctx -t \"fix the token refresh bug\" -b 60k | pbcopy
  packctx -t \"add rate limiting to the API\" -f xml -o context.xml
  packctx --diff -b 40k                  Focus on files you are changing right now
  packctx map -b 8k                      Ranked symbol map of the whole repo
  packctx stats --top 25                 Where do the tokens live?
  packctx init                           Write a starter .packctx.toml";

#[derive(Parser, Debug)]
#[command(
    name = "packctx",
    version,
    about = "Pack a repository into a token-budgeted, task-ranked context bundle for LLMs",
    long_about = "Walks a repository (respecting .gitignore), ranks files by relevance to your task \
using BM25, an import/reference graph (personalised PageRank) and git recency, then packs the best \
files in full and the rest as tree-sitter signature outlines, all within a hard token budget.",
    after_help = EXAMPLES,
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[command(flatten)]
    pub pack: PackArgs,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Pack a repository into a context bundle (default command)
    Pack(PackArgs),
    /// Emit a ranked symbol map: signatures only, no file bodies
    Map(PackArgs),
    /// Show where the tokens in a repository live
    Stats(StatsArgs),
    /// Write a starter .packctx.toml
    Init(InitArgs),
    /// Run as an MCP server over stdio so AI agents can call packctx as a tool
    Mcp,
    /// Generate shell completions
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
}

#[derive(Args, Debug, Clone)]
pub struct PackArgs {
    /// Repository root
    #[arg(value_name = "PATH", default_value = ".")]
    pub path: PathBuf,

    /// What you are trying to do; drives relevance ranking
    #[arg(short, long, value_name = "TEXT")]
    pub task: Option<String>,

    /// Read the task from a file ("-" for stdin)
    #[arg(long, value_name = "FILE")]
    pub task_file: Option<PathBuf>,

    /// Token budget for the whole bundle (50000, 50k, 1.5m) [default: 100k]
    #[arg(short, long, value_name = "TOKENS", value_parser = parse_count)]
    pub budget: Option<usize>,

    /// Output format [default: markdown]
    #[arg(short, long, value_enum)]
    pub format: Option<Format>,

    /// Write the bundle to FILE instead of stdout
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,

    /// Always include this file or directory, ranked first (repeatable)
    #[arg(short = 'F', long = "focus", value_name = "PATH")]
    pub focus: Vec<String>,

    /// Prioritise files with uncommitted changes (requires git)
    #[arg(long)]
    pub diff: bool,

    /// Only include paths matching this glob (repeatable)
    #[arg(short, long, value_name = "GLOB")]
    pub include: Vec<String>,

    /// Exclude paths matching this glob (repeatable)
    #[arg(short, long, value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Skip files larger than this [default: 1m]
    #[arg(long, value_name = "BYTES", value_parser = parse_bytes)]
    pub max_file_size: Option<u64>,

    /// Cap on tokens spent on any single file [default: 25% of the budget]
    #[arg(long, value_name = "TOKENS", value_parser = parse_count)]
    pub max_file_tokens: Option<usize>,

    /// Share of the budget for full file contents, 0.0-1.0 [default: 0.8]
    #[arg(long, value_name = "RATIO")]
    pub full_ratio: Option<f64>,

    /// Token counter [default: o200k]
    #[arg(long, value_enum)]
    pub tokenizer: Option<TokenizerKind>,

    /// File order inside the bundle [default: path]
    #[arg(long, value_enum)]
    pub order: Option<Order>,

    /// Config file (default: <PATH>/.packctx.toml if present)
    #[arg(long, value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// Disable tree-sitter parsing (no outlines, no import graph)
    #[arg(long)]
    pub no_symbols: bool,

    /// Do not redact likely secrets
    #[arg(long)]
    pub no_redact: bool,

    /// Do not read git history
    #[arg(long)]
    pub no_git: bool,

    /// Omit line numbers from outlines
    #[arg(long)]
    pub no_line_numbers: bool,

    /// Omit the directory tree and omitted-files summary
    #[arg(long)]
    pub no_tree: bool,

    /// Print the ranking breakdown to stderr
    #[arg(long)]
    pub explain: bool,

    /// Suppress the summary on stderr
    #[arg(short, long)]
    pub quiet: bool,
}

#[derive(Args, Debug, Clone)]
pub struct StatsArgs {
    /// Repository root
    #[arg(value_name = "PATH", default_value = ".")]
    pub path: PathBuf,

    /// How many of the largest files to list
    #[arg(long, default_value_t = 15)]
    pub top: usize,

    /// Emit JSON instead of a table
    #[arg(long)]
    pub json: bool,

    #[arg(short, long, value_name = "GLOB")]
    pub include: Vec<String>,

    #[arg(short, long, value_name = "GLOB")]
    pub exclude: Vec<String>,

    #[arg(long, value_name = "BYTES", value_parser = parse_bytes)]
    pub max_file_size: Option<u64>,

    #[arg(long, value_enum)]
    pub tokenizer: Option<TokenizerKind>,
}

#[derive(Args, Debug, Clone)]
pub struct InitArgs {
    /// Repository root
    #[arg(value_name = "PATH", default_value = ".")]
    pub path: PathBuf,

    /// Overwrite an existing config
    #[arg(long)]
    pub force: bool,
}

/// Merge CLI flags, `.packctx.toml` and defaults (in that priority order).
pub fn build_options(a: &PackArgs, mode: Mode) -> Result<Options> {
    let cfg = Config::load(&a.path, a.config.as_deref())?;
    let mut o = Options::new(a.path.clone());
    o.mode = mode;
    o.task = read_task(a)?;
    o.budget = a.budget.or(cfg.budget()?).unwrap_or(DEFAULT_BUDGET);
    if o.budget < 500 {
        bail!("--budget must be at least 500 tokens");
    }
    o.format = a.format.or(cfg.format).unwrap_or(Format::Markdown);
    o.tokenizer = a
        .tokenizer
        .or(cfg.tokenizer)
        .unwrap_or(TokenizerKind::O200k);
    o.order = a.order.or(cfg.order).unwrap_or(Order::Path);
    o.include = cfg.include.iter().chain(&a.include).cloned().collect();
    o.exclude = cfg.exclude.iter().chain(&a.exclude).cloned().collect();
    o.focus = a.focus.clone();
    o.diff = a.diff;
    o.max_file_size = a
        .max_file_size
        .or(cfg.max_file_size()?)
        .unwrap_or(DEFAULT_MAX_FILE_SIZE);
    o.max_file_tokens = a.max_file_tokens.or(cfg.max_file_tokens()?);
    o.full_ratio = a
        .full_ratio
        .or(cfg.full_ratio)
        .unwrap_or(DEFAULT_FULL_RATIO);
    if !(0.0..=1.0).contains(&o.full_ratio) {
        bail!("--full-ratio must be between 0.0 and 1.0");
    }
    o.symbols = !a.no_symbols && cfg.symbols.unwrap_or(true);
    o.redact = !a.no_redact && cfg.redact.unwrap_or(true);
    o.git = !a.no_git && cfg.git.unwrap_or(true);
    o.line_numbers = !a.no_line_numbers && cfg.line_numbers.unwrap_or(true);
    o.tree = !a.no_tree && cfg.tree.unwrap_or(true);
    if let Some(out) = &a.output
        && let Some(rel) = rel_inside(&a.path, out)
    {
        // Never pack a previous bundle into the next one.
        o.exclude.push(format!("/{rel}"));
    }
    Ok(o)
}

fn read_task(a: &PackArgs) -> Result<Option<String>> {
    match (&a.task, &a.task_file) {
        (Some(_), Some(_)) => bail!("use either --task or --task-file, not both"),
        (Some(t), None) => Ok(Some(t.clone())),
        (None, Some(p)) => {
            let text = if p.as_os_str() == "-" {
                let mut s = String::new();
                std::io::stdin()
                    .read_to_string(&mut s)
                    .context("reading task from stdin")?;
                s
            } else {
                std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?
            };
            Ok(Some(text))
        }
        (None, None) => Ok(None),
    }
}

/// `out` relative to `root` (with `/` separators) if it lies inside it.
fn rel_inside(root: &Path, out: &Path) -> Option<String> {
    let root = root.canonicalize().ok()?;
    let abs = std::path::absolute(out).ok()?;
    let parent = abs.parent()?.canonicalize().ok()?;
    let full = parent.join(abs.file_name()?);
    let rel = full.strip_prefix(&root).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn default_command_parses_pack_flags() {
        let cli = Cli::try_parse_from([
            "packctx", "-t", "fix bug", "-b", "50k", "--format", "xml", "repo",
        ])
        .unwrap();
        assert!(cli.command.is_none());
        assert_eq!(cli.pack.budget, Some(50_000));
        assert_eq!(cli.pack.format, Some(Format::Xml));
        assert_eq!(cli.pack.path, PathBuf::from("repo"));
    }

    #[test]
    fn subcommands_parse() {
        let cli = Cli::try_parse_from(["packctx", "map", "-b", "8k"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Map(_))));
        let cli = Cli::try_parse_from(["packctx", "stats", "--top", "5"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Stats(_))));
    }

    #[test]
    fn rejects_bad_budget() {
        assert!(Cli::try_parse_from(["packctx", "-b", "lots"]).is_err());
    }
}
