//! File dependency graph and (personalised) PageRank.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::symbols::Analysis;
use crate::text::idents;
use crate::walk::SourceFile;

/// Weight of the reverse direction relative to the forward edge. Dependencies
/// matter most, but dependents (callers) are useful context too.
const REVERSE_WEIGHT: f64 = 0.4;
const MAX_DEF_FILES: usize = 3;

const COMMON_NAMES: &[&str] = &[
    "main",
    "test",
    "tests",
    "init",
    "new",
    "default",
    "from",
    "into",
    "list",
    "name",
    "type",
    "data",
    "file",
    "path",
    "item",
    "items",
    "value",
    "values",
    "self",
    "this",
    "none",
    "some",
    "true",
    "false",
    "null",
    "undefined",
    "string",
    "error",
    "result",
    "option",
    "index",
    "type_",
    "config",
    "setup",
    "teardown",
    "handle",
    "handler",
    "build",
    "parse",
    "format",
    "write",
    "read",
    "load",
    "save",
    "close",
    "open",
    "start",
    "stop",
    "run",
    "call",
    "next",
    "iter",
];

pub struct Graph {
    adj: Vec<Vec<(usize, f64)>>,
}

impl Graph {
    pub fn build(n: usize, edges: impl IntoIterator<Item = (usize, usize, f64)>) -> Self {
        let mut merged: HashMap<(usize, usize), f64> = HashMap::new();
        for (a, b, w) in edges {
            if a == b || w <= 0.0 {
                continue;
            }
            *merged.entry((a, b)).or_default() += w;
            *merged.entry((b, a)).or_default() += w * REVERSE_WEIGHT;
        }
        let mut adj = vec![Vec::new(); n];
        for ((a, b), w) in merged {
            adj[a].push((b, w));
        }
        for row in &mut adj {
            row.sort_by(|x, y| x.0.cmp(&y.0));
        }
        Graph { adj }
    }

    pub fn len(&self) -> usize {
        self.adj.len()
    }

    pub fn is_empty(&self) -> bool {
        self.adj.is_empty()
    }

    pub fn edge_count(&self) -> usize {
        self.adj.iter().map(Vec::len).sum()
    }

    /// Personalised PageRank. `personalization` must sum to 1 (or be empty for
    /// the uniform distribution). Dangling mass is redistributed according to
    /// the personalisation vector.
    pub fn pagerank(&self, personalization: &[f64], damping: f64, max_iter: usize) -> Vec<f64> {
        let n = self.len();
        if n == 0 {
            return Vec::new();
        }
        let uniform = 1.0 / n as f64;
        let p: Vec<f64> = if personalization.len() == n {
            personalization.to_vec()
        } else {
            vec![uniform; n]
        };
        let out_weight: Vec<f64> = self
            .adj
            .iter()
            .map(|row| row.iter().map(|e| e.1).sum())
            .collect();
        let mut rank = p.clone();
        for _ in 0..max_iter {
            let mut next = vec![0.0; n];
            let mut dangling = 0.0;
            for i in 0..n {
                if out_weight[i] == 0.0 {
                    dangling += rank[i];
                    continue;
                }
                let share = rank[i] / out_weight[i];
                for &(j, w) in &self.adj[i] {
                    next[j] += share * w;
                }
            }
            let mut delta = 0.0;
            for i in 0..n {
                let v = (1.0 - damping) * p[i] + damping * (next[i] + dangling * p[i]);
                delta += (v - rank[i]).abs();
                next[i] = v;
            }
            rank = next;
            if delta < 1e-9 {
                break;
            }
        }
        rank
    }
}

/// Edges from files that mention an identifier to the files defining it.
pub fn reference_edges(
    files: &[SourceFile],
    analyses: &[Option<Analysis>],
) -> Vec<(usize, usize, f64)> {
    let mut defs: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, a) in analyses.iter().enumerate() {
        let Some(a) = a else { continue };
        for s in &a.symbols {
            let min_len = if s.depth == 0 { 4 } else { 6 };
            if !s.is_def
                || s.name.len() < min_len
                || COMMON_NAMES.contains(&s.name.to_lowercase().as_str())
            {
                continue;
            }
            let v = defs.entry(s.name.as_str()).or_default();
            if !v.contains(&i) {
                v.push(i);
            }
        }
    }
    defs.retain(|_, v| v.len() <= MAX_DEF_FILES);
    if defs.is_empty() {
        return Vec::new();
    }
    files
        .par_iter()
        .enumerate()
        .flat_map_iter(|(i, f)| {
            let mut counts: HashMap<usize, u32> = HashMap::new();
            for id in idents(&f.content) {
                if let Some(targets) = defs.get(id) {
                    for &t in targets {
                        if t != i {
                            *counts.entry(t).or_default() += 1;
                        }
                    }
                }
            }
            counts
                .into_iter()
                .map(move |(t, c)| (i, t, 0.3 * (1.0 + (c as f64).ln())))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagerank_favours_widely_imported_nodes() {
        // 1,2,3 all import 0.
        let g = Graph::build(4, vec![(1, 0, 1.0), (2, 0, 1.0), (3, 0, 1.0)]);
        let pr = g.pagerank(&[], 0.85, 100);
        let sum: f64 = pr.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "sum = {sum}");
        for i in 1..4 {
            assert!(pr[0] > pr[i]);
        }
    }

    #[test]
    fn personalisation_pulls_mass_toward_seed() {
        // chain 0 -> 1 -> 2 and isolated pair 3 -> 4
        let g = Graph::build(5, vec![(0, 1, 1.0), (1, 2, 1.0), (3, 4, 1.0)]);
        let mut p = vec![0.0; 5];
        p[0] = 1.0;
        let pr = g.pagerank(&p, 0.85, 100);
        assert!(pr[1] > pr[4]);
        assert!(pr[2] > pr[4]);
    }

    #[test]
    fn empty_graph_is_fine() {
        let g = Graph::build(0, Vec::new());
        assert!(g.pagerank(&[], 0.85, 10).is_empty());
    }
}
