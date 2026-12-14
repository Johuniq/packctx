//! The packing pipeline: discover -> analyse -> rank -> budget -> render.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Result, bail};
use rayon::prelude::*;
use serde::Serialize;

use crate::budget::{self, Candidate, PlanParams, Tier};
use crate::git;
use crate::lang::fence_tag;
use crate::rank::{self, RankInput};
use crate::redact::Redactor;
use crate::render::{self, Format, Frame, Item, Order};
use crate::resolve::Resolver;
use crate::symbols::{self, Analysis};
use crate::tokens::{Tokenizer, TokenizerKind};
use crate::walk::{self, SkipStats, SourceFile, WalkOptions};

pub const DEFAULT_BUDGET: usize = 100_000;
pub const DEFAULT_MAX_FILE_SIZE: u64 = 1024 * 1024;
pub const DEFAULT_FULL_RATIO: f64 = 0.8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Full files for the best-ranked, outlines for the rest.
    Pack,
    /// Outlines only: a ranked repository map.
    Map,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub root: PathBuf,
    pub mode: Mode,
    pub task: Option<String>,
    pub budget: usize,
    pub format: Format,
    pub tokenizer: TokenizerKind,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub focus: Vec<String>,
    pub diff: bool,
    pub max_file_size: u64,
    pub full_ratio: f64,
    pub max_file_tokens: Option<usize>,
    pub symbols: bool,
    pub redact: bool,
    pub git: bool,
    pub line_numbers: bool,
    pub tree: bool,
    pub order: Order,
}

impl Options {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            mode: Mode::Pack,
            task: None,
            budget: DEFAULT_BUDGET,
            format: Format::Markdown,
            tokenizer: TokenizerKind::O200k,
            include: Vec::new(),
            exclude: Vec::new(),
            focus: Vec::new(),
            diff: false,
            max_file_size: DEFAULT_MAX_FILE_SIZE,
            full_ratio: DEFAULT_FULL_RATIO,
            max_file_tokens: None,
            symbols: true,
            redact: true,
            git: true,
            line_numbers: true,
            tree: true,
            order: Order::Path,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RankedRow {
    pub path: String,
    pub tier: &'static str,
    pub score: f64,
    pub relevance: f64,
    pub centrality: f64,
    pub recency: f64,
    pub prior: f64,
    pub pinned: bool,
    pub tokens: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub repo: String,
    pub scanned: usize,
    pub skipped: SkipStats,
    pub full: usize,
    pub outline: usize,
    pub head: usize,
    pub omitted: usize,
    /// Exact token count of the rendered bundle.
    pub tokens: usize,
    pub budget: usize,
    pub tokenizer: &'static str,
    pub redactions: usize,
    pub graph_edges: usize,
    pub used_git: bool,
    pub elapsed_ms: u128,
    pub languages: Vec<(String, usize)>,
    pub ranked: Vec<RankedRow>,
    pub over_budget: bool,
}

#[derive(Debug)]
pub struct Packed {
    pub text: String,
    pub report: Report,
}

pub fn pack(opts: &Options) -> Result<Packed> {
    let started = Instant::now();
    let tok = Tokenizer::new(opts.tokenizer)?;

    let (mut files, skipped) = walk::discover(&WalkOptions {
        root: &opts.root,
        include: &opts.include,
        exclude: &opts.exclude,
        max_file_size: opts.max_file_size,
    })?;
    if files.is_empty() {
        bail!(
            "no readable text files found under {} (after .gitignore, --include/--exclude and size filters)",
            opts.root.display()
        );
    }
    let n = files.len();

    let redactions: usize = if opts.redact {
        let r = Redactor::new();
        files
            .par_iter_mut()
            .map(|f| {
                let (text, count) = r.redact(&f.content);
                if count > 0 {
                    f.bytes = text.len();
                    f.content = text;
                }
                count
            })
            .sum()
    } else {
        0
    };

    let analyses: Vec<Option<Analysis>> = if opts.symbols {
        files
            .par_iter()
            .map(|f| {
                f.lang
                    .has_grammar()
                    .then(|| symbols::analyze(f.lang, &f.content))
                    .flatten()
            })
            .collect()
    } else {
        vec![None; n]
    };

    let resolver = Resolver::new(&files);
    let imports: Vec<Vec<usize>> = (0..n)
        .into_par_iter()
        .map(|i| {
            analyses[i]
                .as_ref()
                .map(|a| resolver.resolve(i, &files[i], a))
                .unwrap_or_default()
        })
        .collect();

    let git_info = if opts.git || opts.diff {
        git::gather(&opts.root, opts.diff)
    } else {
        None
    };
    if opts.diff && git_info.is_none() {
        bail!("--diff needs a git repository and the `git` binary on PATH");
    }

    let task = opts
        .task
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let ranking = rank::rank(&RankInput {
        files: &files,
        analyses: &analyses,
        imports: &imports,
        task,
        focus: &opts.focus,
        git: git_info.as_ref(),
        diff: opts.diff,
    });

    // --- token costs -------------------------------------------------------
    let task_cost = task.map(|t| tok.count(t) * 2).unwrap_or(0);
    let reserve = 400 + opts.budget / 25 + task_cost;
    let avail = opts.budget.saturating_sub(reserve);
    let max_file_tokens = opts
        .max_file_tokens
        .unwrap_or_else(|| ((avail as f64 * 0.4) as usize).max(2_000));

    let outline_cap = (avail / 10).max(400);
    let outlines: Vec<Option<String>> = analyses
        .par_iter()
        .map(|a| {
            a.as_ref()
                .filter(|a| !a.symbols.is_empty())
                .map(|a| fit_outline(&a.symbols, opts.line_numbers, &tok, outline_cap))
        })
        .collect();
    // Exact counts are only needed for files that could plausibly be packed in
    // full: walk the ranking until the (conservatively low) cumulative size is
    // several times the budget. The rest get a pessimistic estimate; the verify
    // loop below guarantees the final bundle fits regardless.
    let full_tokens: Vec<usize> = if opts.mode == Mode::Map {
        vec![0; n]
    } else {
        let limit = avail.saturating_mul(4);
        let mut cum = 0usize;
        let mut exact_upto = n;
        for (k, &i) in ranking.order.iter().enumerate() {
            cum += files[i].bytes / 3;
            if cum > limit {
                exact_upto = k + 1;
                break;
            }
        }
        let mut v: Vec<usize> = files
            .iter()
            .map(|f| (f.bytes as f64 / 2.8).ceil() as usize)
            .collect();
        let exact: Vec<(usize, usize)> = ranking.order[..exact_upto]
            .par_iter()
            .map(|&i| (i, tok.count(&files[i].content)))
            .collect();
        for (i, t) in exact {
            v[i] = t;
        }
        v
    };
    let outline_tokens: Vec<Option<usize>> = outlines
        .par_iter()
        .map(|o| o.as_ref().map(|s| tok.count(s)))
        .collect();

    let cands: Vec<Candidate> = ranking
        .order
        .iter()
        .map(|&i| Candidate {
            idx: i,
            full_tokens: full_tokens[i],
            outline_tokens: outline_tokens[i],
            overhead: 14 + 2 * tok.count(&files[i].rel),
        })
        .collect();

    let planned = budget::plan(
        &cands,
        PlanParams {
            avail,
            full_ratio: opts.full_ratio,
            max_file_tokens,
            outline_only: opts.mode == Mode::Map,
        },
        &|idx, max| head_view(&files[idx], &tok, max),
    );

    let mut idxs: Vec<usize> = planned.iter().map(|p| p.idx).collect();
    let mut items: Vec<Item> = planned
        .iter()
        .map(|p| {
            let f = &files[p.idx];
            let body = match p.tier {
                Tier::Full => f.content.clone(),
                Tier::Outline => outlines[p.idx].clone().unwrap_or_default(),
                Tier::Head(k) => {
                    let mut s = f.content.lines().take(k).collect::<Vec<_>>().join("\n");
                    s.push('\n');
                    s
                }
            };
            Item {
                path: f.rel.clone(),
                tier: p.tier,
                body,
                total_lines: f.lines,
                tokens: p.tokens,
                score: ranking.scores[p.idx].total,
            }
        })
        .collect();

    let repo_name = repo_name(&opts.root);
    let render_now = |items: &[Item], idxs: &[usize]| -> String {
        let included: HashSet<usize> = idxs.iter().copied().collect();
        let omitted: Vec<String> = ranking
            .order
            .iter()
            .filter(|i| !included.contains(i))
            .map(|&i| files[i].rel.clone())
            .collect();
        render::render(
            opts.format,
            &Frame {
                repo: &repo_name,
                task,
                budget: opts.budget,
                tokenizer: tok.kind().label(),
                items,
                omitted: &omitted,
                scanned: n,
                map_only: opts.mode == Mode::Map,
                show_tree: opts.tree,
                order: opts.order,
            },
        )
    };

    // Planning uses estimates; trim lowest-ranked entries until the real
    // rendered size fits.
    let mut text = render_now(&items, &idxs);
    let mut total = tok.count(&text);
    let mut rounds = 0;
    while total > opts.budget && !items.is_empty() && rounds < 16 {
        let margin = (opts.budget / 100).max(20);
        let mut excess = total - opts.budget + margin;
        while excess > 0 {
            match items.pop() {
                Some(it) => {
                    idxs.pop();
                    excess = excess.saturating_sub(it.tokens.max(8));
                }
                None => break,
            }
        }
        text = render_now(&items, &idxs);
        total = tok.count(&text);
        rounds += 1;
    }

    // --- report ------------------------------------------------------------
    let tiers: HashMap<usize, (&'static str, usize)> = idxs
        .iter()
        .zip(&items)
        .map(|(&i, it)| {
            let label = match it.tier {
                Tier::Full => "full",
                Tier::Outline => "outline",
                Tier::Head(_) => "head",
            };
            (i, (label, it.tokens))
        })
        .collect();
    let ranked: Vec<RankedRow> = ranking
        .order
        .iter()
        .take(60)
        .map(|&i| {
            let s = &ranking.scores[i];
            let (tier, tokens) = tiers.get(&i).copied().unwrap_or(("-", 0));
            RankedRow {
                path: files[i].rel.clone(),
                tier,
                score: s.total,
                relevance: s.relevance,
                centrality: s.centrality,
                recency: s.recency,
                prior: s.prior,
                pinned: s.pinned,
                tokens,
            }
        })
        .collect();

    let mut lang_counts: BTreeMap<String, usize> = BTreeMap::new();
    for f in &files {
        let tag = fence_tag(&f.rel);
        *lang_counts
            .entry(if tag.is_empty() {
                "other".into()
            } else {
                tag.to_string()
            })
            .or_default() += 1;
    }
    let mut languages: Vec<(String, usize)> = lang_counts.into_iter().collect();
    languages.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    languages.truncate(8);

    let count = |t: fn(&Tier) -> bool| items.iter().filter(|i| t(&i.tier)).count();
    let report = Report {
        repo: repo_name,
        scanned: n,
        skipped,
        full: count(|t| *t == Tier::Full),
        outline: count(|t| *t == Tier::Outline),
        head: count(|t| matches!(t, Tier::Head(_))),
        omitted: n - items.len(),
        tokens: total,
        budget: opts.budget,
        tokenizer: tok.kind().label(),
        redactions,
        graph_edges: ranking.edges,
        used_git: git_info.is_some(),
        elapsed_ms: started.elapsed().as_millis(),
        languages,
        ranked,
        over_budget: total > opts.budget,
    };
    Ok(Packed { text, report })
}

/// Render an outline that fits in `cap` tokens: full detail if possible, then
/// first-line-only signatures, then a prefix of symbols plus a remainder note.
fn fit_outline(
    syms: &[symbols::Symbol],
    line_numbers: bool,
    tok: &Tokenizer,
    cap: usize,
) -> String {
    let full = symbols::render_outline(syms, line_numbers);
    if tok.count(&full) <= cap {
        return full;
    }
    let compact: Vec<symbols::Symbol> = syms
        .iter()
        .map(|s| symbols::Symbol {
            signature: s.signature.lines().next().unwrap_or("").to_string(),
            ..s.clone()
        })
        .collect();
    let c = symbols::render_outline(&compact, line_numbers);
    if tok.count(&c) <= cap {
        return c;
    }
    let (mut lo, mut hi, mut best) = (1usize, compact.len(), 1usize);
    while lo <= hi {
        let mid = (lo + hi) / 2;
        if tok.count(&symbols::render_outline(&compact[..mid], line_numbers)) <= cap {
            best = mid;
            lo = mid + 1;
        } else {
            hi = mid - 1;
        }
    }
    let mut out = symbols::render_outline(&compact[..best], line_numbers);
    out.push_str(&format!(
        "… {} more symbols omitted\n",
        compact.len() - best
    ));
    out
}

/// Largest prefix (in whole lines) of `f` that fits in `max_tokens`.
fn head_view(f: &SourceFile, tok: &Tokenizer, max_tokens: usize) -> Option<(usize, usize)> {
    let lines: Vec<&str> = f.content.lines().collect();
    let (mut lo, mut hi) = (1usize, lines.len().min(4_000));
    let mut best = None;
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let t = tok.count(&lines[..mid].join("\n"));
        if t <= max_tokens {
            best = Some((mid, t));
            lo = mid + 1;
        } else {
            hi = mid - 1;
        }
    }
    best
}

pub fn repo_name(root: &std::path::Path) -> String {
    root.canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "repository".to_string())
}
