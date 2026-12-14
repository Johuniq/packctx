//! Combine relevance, graph centrality, recency and path priors into one score.

use std::collections::HashSet;

use serde::Serialize;

use crate::git::GitInfo;
use crate::graph::{Graph, reference_edges};
use crate::lang::Language;
use crate::relevance::{self, Query};
use crate::symbols::Analysis;
use crate::walk::SourceFile;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Score {
    pub total: f64,
    pub relevance: f64,
    pub centrality: f64,
    pub recency: f64,
    pub prior: f64,
    pub pinned: bool,
}

pub struct RankInput<'a> {
    pub files: &'a [SourceFile],
    pub analyses: &'a [Option<Analysis>],
    /// Resolved import targets per file.
    pub imports: &'a [Vec<usize>],
    pub task: Option<&'a str>,
    pub focus: &'a [String],
    pub git: Option<&'a GitInfo>,
    pub diff: bool,
}

pub struct Ranking {
    /// File indices, best first.
    pub order: Vec<usize>,
    /// Scores indexed by file index.
    pub scores: Vec<Score>,
    pub edges: usize,
}

pub fn rank(input: &RankInput) -> Ranking {
    let files = input.files;
    let n = files.len();

    // --- relevance & pins -------------------------------------------------
    let query = input.task.map(relevance::parse_query).unwrap_or_default();
    let rel = relevance::bm25(files, input.analyses, &query);

    let mut pinned: HashSet<usize> = HashSet::new();
    if let Some(task) = input.task {
        pinned.extend(relevance::mentioned_files(files, task));
    }
    for f in input.focus {
        let f = f.trim_start_matches("./").trim_end_matches('/');
        let prefix = format!("{f}/");
        pinned.extend(
            files
                .iter()
                .enumerate()
                .filter(|(_, x)| x.rel == f || x.rel.starts_with(&prefix))
                .map(|(i, _)| i),
        );
    }
    let mut changed: HashSet<usize> = HashSet::new();
    if input.diff
        && let Some(g) = input.git
    {
        changed.extend(
            files
                .iter()
                .enumerate()
                .filter(|(_, f)| g.changed.contains(&f.rel))
                .map(|(i, _)| i),
        );
    }
    let targeted = rel.iter().any(|&r| r > 0.0) || !pinned.is_empty() || !changed.is_empty();

    // --- graph ------------------------------------------------------------
    let mut edges: Vec<(usize, usize, f64)> = Vec::new();
    for (i, targets) in input.imports.iter().enumerate() {
        edges.extend(targets.iter().map(|&t| (i, t, 1.0)));
    }
    edges.extend(reference_edges(files, input.analyses));
    let graph = Graph::build(n, edges);

    let personalization: Vec<f64> = if targeted {
        let mut p: Vec<f64> = (0..n)
            .map(|i| {
                0.01 / n as f64
                    + rel[i] * rel[i]
                    + if pinned.contains(&i) { 1.0 } else { 0.0 }
                    + if changed.contains(&i) { 0.6 } else { 0.0 }
            })
            .collect();
        let sum: f64 = p.iter().sum();
        p.iter_mut().for_each(|v| *v /= sum);
        p
    } else {
        Vec::new()
    };
    let pr = graph.pagerank(&personalization, 0.85, 100);
    let pr_max = pr.iter().cloned().fold(0.0, f64::max);

    // --- recency ----------------------------------------------------------
    let rec_raw: Vec<f64> = files
        .iter()
        .map(|f| {
            input
                .git
                .and_then(|g| g.recency.get(&f.rel))
                .copied()
                .unwrap_or(0.0)
        })
        .collect();
    let rec_max = rec_raw.iter().cloned().fold(0.0, f64::max);

    // --- combine ----------------------------------------------------------
    let mut scores: Vec<Score> = (0..n)
        .map(|i| {
            let centrality = if pr_max > 0.0 {
                (pr[i] / pr_max).sqrt()
            } else {
                0.0
            };
            let recency = if rec_max > 0.0 {
                rec_raw[i] / rec_max
            } else {
                0.0
            };
            let prior = path_prior(&files[i]);
            let is_pinned = pinned.contains(&i);
            let mut total = if targeted {
                rel[i] + 0.6 * centrality + 0.15 * recency + prior
            } else {
                centrality + 0.25 * recency + prior
            };
            if is_pinned {
                total += 1.5;
            }
            if changed.contains(&i) {
                total += 0.8;
            }
            Score {
                total,
                relevance: rel[i],
                centrality,
                recency,
                prior,
                pinned: is_pinned,
            }
        })
        .collect();

    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        scores[b]
            .total
            .partial_cmp(&scores[a].total)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| files[a].rel.cmp(&files[b].rel))
    });
    scores
        .iter_mut()
        .for_each(|s| s.total = (s.total * 1e6).round() / 1e6);
    Ranking {
        order,
        scores,
        edges: graph.edge_count(),
    }
}

/// Static, path-derived adjustments: orientation files up, noise down.
pub fn path_prior(f: &SourceFile) -> f64 {
    let path = f.rel.to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or(&path);
    let depth = path.matches('/').count();
    let mut p = 0.0;

    const ORIENTATION: &[&str] = &[
        "readme.md",
        "readme",
        "readme.rst",
        "cargo.toml",
        "package.json",
        "pyproject.toml",
        "go.mod",
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
        "setup.py",
        "agents.md",
        "claude.md",
        "architecture.md",
        "contributing.md",
    ];
    const ENTRYPOINTS: &[&str] = &[
        "main.rs",
        "lib.rs",
        "main.go",
        "main.py",
        "__main__.py",
        "app.py",
        "index.ts",
        "index.js",
        "main.ts",
        "main.js",
        "server.ts",
        "server.js",
        "app.ts",
        "main.java",
        "application.java",
    ];
    if ORIENTATION.contains(&name) {
        p += if depth == 0 { 0.30 } else { 0.10 };
    }
    if ENTRYPOINTS.contains(&name) {
        p += 0.12;
    }
    p -= (depth as f64 * 0.015).min(0.1);

    let is_test = path.contains("/test/")
        || path.contains("/tests/")
        || path.starts_with("test/")
        || path.starts_with("tests/")
        || path.contains("__tests__")
        || path.contains("/spec/")
        || path.contains("/fixtures/")
        || path.contains("/testdata/")
        || name.contains("_test.")
        || name.contains(".test.")
        || name.contains(".spec.")
        || name.starts_with("test_");
    if is_test {
        p -= 0.2;
    }
    if path.contains("/vendor/") || path.contains("/third_party/") || path.starts_with("vendor/") {
        p -= 0.5;
    }
    if f.generated {
        p -= 0.6;
    }
    if path.starts_with("docs/") || path.starts_with("examples/") || path.contains("/examples/") {
        p -= 0.05;
    }
    if f.lang == Language::Other
        && matches!(
            name.rsplit('.').next(),
            Some("json" | "csv" | "tsv" | "xml" | "txt" | "sql")
        )
    {
        p -= 0.08;
    }
    if f.bytes > 60_000 {
        p -= 0.1;
    }
    p
}

pub fn parse_task_terms(task: &str) -> Query {
    relevance::parse_query(task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbols::analyze;

    fn sf(rel: &str, content: &str) -> SourceFile {
        SourceFile {
            rel: rel.to_string(),
            lang: Language::from_path(rel),
            content: content.to_string(),
            bytes: content.len(),
            lines: 1,
            generated: false,
        }
    }

    #[test]
    fn task_boosts_relevant_file_and_its_neighbours() {
        let files = vec![
            sf("src/auth.rs", "pub fn refresh_token() {}"),
            sf("src/session.rs", "pub fn open_session() {}"),
            sf("src/ui.rs", "pub fn draw() {}"),
            sf("tests/auth_test.rs", "fn t() { refresh_token(); }"),
        ];
        let analyses: Vec<_> = files.iter().map(|f| analyze(f.lang, &f.content)).collect();
        let imports = vec![vec![1], vec![], vec![], vec![0]];
        let r = rank(&RankInput {
            files: &files,
            analyses: &analyses,
            imports: &imports,
            task: Some("fix refresh token expiry"),
            focus: &[],
            git: None,
            diff: false,
        });
        assert_eq!(r.order[0], 0);
        // session.rs is imported by auth.rs, so it must outrank the unrelated ui.rs.
        let pos = |i| r.order.iter().position(|&x| x == i).unwrap();
        assert!(pos(1) < pos(2));
    }

    #[test]
    fn untargeted_ranking_uses_centrality() {
        let files = vec![
            sf("a.rs", "pub fn a() {}"),
            sf("b.rs", "pub fn b() {}"),
            sf("core.rs", "pub fn core() {}"),
        ];
        let analyses: Vec<_> = files.iter().map(|f| analyze(f.lang, &f.content)).collect();
        let imports = vec![vec![2], vec![2], vec![]];
        let r = rank(&RankInput {
            files: &files,
            analyses: &analyses,
            imports: &imports,
            task: None,
            focus: &[],
            git: None,
            diff: false,
        });
        assert_eq!(r.order[0], 2);
    }

    #[test]
    fn focus_pins_directories() {
        let files = vec![sf("src/a/x.rs", "fn x() {}"), sf("src/b/y.rs", "fn y() {}")];
        let analyses = vec![None, None];
        let imports = vec![vec![], vec![]];
        let r = rank(&RankInput {
            files: &files,
            analyses: &analyses,
            imports: &imports,
            task: None,
            focus: &["src/b".to_string()],
            git: None,
            diff: false,
        });
        assert_eq!(r.order[0], 1);
        assert!(r.scores[1].pinned);
    }
}
