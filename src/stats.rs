//! `packctx stats`: where do the tokens in this repository live?

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Result, bail};
use rayon::prelude::*;
use serde::Serialize;

use crate::lang::fence_tag;
use crate::render::group;
use crate::tokens::{Tokenizer, TokenizerKind};
use crate::walk::{self, SkipStats, WalkOptions};

pub struct StatsOptions {
    pub root: PathBuf,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub max_file_size: u64,
    pub tokenizer: TokenizerKind,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileStat {
    pub path: String,
    pub language: String,
    pub lines: usize,
    pub bytes: usize,
    pub tokens: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Group {
    pub name: String,
    pub files: usize,
    pub tokens: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsReport {
    pub tokenizer: &'static str,
    pub total_files: usize,
    pub total_tokens: usize,
    pub skipped: SkipStats,
    /// Sorted by tokens, descending.
    pub files: Vec<FileStat>,
    pub by_directory: Vec<Group>,
    pub by_language: Vec<Group>,
}

pub fn stats(opts: &StatsOptions) -> Result<StatsReport> {
    let tok = Tokenizer::new(opts.tokenizer)?;
    let (files, skipped) = walk::discover(&WalkOptions {
        root: &opts.root,
        include: &opts.include,
        exclude: &opts.exclude,
        max_file_size: opts.max_file_size,
    })?;
    if files.is_empty() {
        bail!("no readable text files found under {}", opts.root.display());
    }
    let mut stats: Vec<FileStat> = files
        .par_iter()
        .map(|f| {
            let tag = fence_tag(&f.rel);
            FileStat {
                path: f.rel.clone(),
                language: if tag.is_empty() {
                    "other".into()
                } else {
                    tag.into()
                },
                lines: f.lines,
                bytes: f.bytes,
                tokens: tok.count(&f.content),
            }
        })
        .collect();
    stats.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.path.cmp(&b.path)));

    let group = |key: &dyn Fn(&FileStat) -> String| -> Vec<Group> {
        let mut m: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for s in &stats {
            let e = m.entry(key(s)).or_default();
            e.0 += 1;
            e.1 += s.tokens;
        }
        let mut v: Vec<Group> = m
            .into_iter()
            .map(|(name, (files, tokens))| Group {
                name,
                files,
                tokens,
            })
            .collect();
        v.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
        v
    };
    let by_directory = group(&|s| {
        let parts: Vec<&str> = s.path.split('/').collect();
        if parts.len() == 1 {
            "(root)".to_string()
        } else {
            parts[..parts.len().min(3) - 1].join("/") + "/"
        }
    });
    let by_language = group(&|s| s.language.clone());

    Ok(StatsReport {
        tokenizer: tok.kind().label(),
        total_files: stats.len(),
        total_tokens: stats.iter().map(|s| s.tokens).sum(),
        skipped,
        files: stats,
        by_directory,
        by_language,
    })
}

fn bar(value: usize, max: usize) -> String {
    const W: usize = 24;
    let filled = if max == 0 {
        0
    } else {
        ((value as f64 / max as f64) * W as f64).round() as usize
    };
    format!("{}{}", "█".repeat(filled), "░".repeat(W - filled.min(W)))
}

pub fn format_report(r: &StatsReport, top: usize) -> String {
    use std::fmt::Write as _;
    let mut o = String::new();
    let _ = writeln!(
        o,
        "{} tokens across {} files ({} tokenizer; {} files skipped)\n",
        group(r.total_tokens),
        group(r.total_files),
        r.tokenizer,
        r.skipped.total()
    );
    let _ = writeln!(o, "Largest files");
    let max = r.files.first().map(|f| f.tokens).unwrap_or(0);
    for f in r.files.iter().take(top) {
        let pct = f.tokens as f64 * 100.0 / r.total_tokens.max(1) as f64;
        let _ = writeln!(
            o,
            "  {:>9}  {:>5.1}%  {}  {}",
            group(f.tokens),
            pct,
            bar(f.tokens, max),
            f.path
        );
    }
    for (title, groups) in [
        ("By directory", &r.by_directory),
        ("By language", &r.by_language),
    ] {
        let _ = writeln!(o, "\n{title}");
        let max = groups.first().map(|g| g.tokens).unwrap_or(0);
        for g in groups.iter().take(top.min(12)) {
            let pct = g.tokens as f64 * 100.0 / r.total_tokens.max(1) as f64;
            let _ = writeln!(
                o,
                "  {:>9}  {:>5.1}%  {}  {} ({} files)",
                group(g.tokens),
                pct,
                bar(g.tokens, max),
                g.name,
                group(g.files)
            );
        }
    }
    o
}
