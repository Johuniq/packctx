//! Task relevance: BM25 over path, symbol names and content, plus explicit
//! file mentions.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use crate::symbols::Analysis;
use crate::text::{idents, is_stopword, norm_term, subwords};
use crate::walk::SourceFile;

const K1: f64 = 1.2;
const B: f64 = 0.75;
const PATH_WEIGHT: f64 = 4.0;
const SYMBOL_WEIGHT: f64 = 3.0;

const QUERY_NOISE: &[&str] = &[
    "src", "rs", "py", "js", "ts", "tsx", "jsx", "go", "java", "md", "toml", "json", "yaml", "yml",
];

#[derive(Debug, Default, Clone)]
pub struct Query {
    pub terms: HashSet<String>,
}

pub fn parse_query(task: &str) -> Query {
    let mut terms = HashSet::new();
    for id in idents(task) {
        let lower = id.to_lowercase();
        if is_stopword(&lower) || QUERY_NOISE.contains(&lower.as_str()) {
            continue;
        }
        let subs = subwords(id);
        for s in &subs {
            if s.chars().count() >= 2 && !is_stopword(s) && !QUERY_NOISE.contains(&s.as_str()) {
                terms.insert(norm_term(s));
            }
        }
        if subs.len() > 1 {
            terms.insert(lower);
        }
    }
    Query { terms }
}

fn count_terms(
    text: &str,
    terms: &HashSet<String>,
    tf: &mut HashMap<String, f64>,
    weight: f64,
) -> usize {
    let mut len = 0;
    for id in idents(text) {
        let subs = subwords(id);
        len += subs.len();
        if subs.len() > 1 {
            let whole = id.to_lowercase();
            if terms.contains(&whole) {
                *tf.entry(whole).or_default() += weight;
            }
        }
        for s in subs {
            let t = norm_term(&s);
            if terms.contains(&t) {
                *tf.entry(t).or_default() += weight;
            }
        }
    }
    len
}

/// BM25F-style score per file, normalised to `0..=1` by the maximum.
pub fn bm25(files: &[SourceFile], analyses: &[Option<Analysis>], query: &Query) -> Vec<f64> {
    let n = files.len();
    if query.terms.is_empty() || n == 0 {
        return vec![0.0; n];
    }
    let docs: Vec<(HashMap<String, f64>, f64)> = files
        .par_iter()
        .enumerate()
        .map(|(i, f)| {
            let mut tf: HashMap<String, f64> = HashMap::new();
            let len = count_terms(&f.content, &query.terms, &mut tf, 1.0);
            count_terms(&f.rel, &query.terms, &mut tf, PATH_WEIGHT);
            if let Some(a) = &analyses[i] {
                for s in &a.symbols {
                    count_terms(&s.name, &query.terms, &mut tf, SYMBOL_WEIGHT);
                }
            }
            (tf, len.max(1) as f64)
        })
        .collect();

    let avg_len = docs.iter().map(|d| d.1).sum::<f64>() / n as f64;
    let mut df: HashMap<&str, usize> = HashMap::new();
    for (tf, _) in &docs {
        for t in tf.keys() {
            *df.entry(t.as_str()).or_default() += 1;
        }
    }
    let idf = |t: &str| -> f64 {
        let d = df.get(t).copied().unwrap_or(0) as f64;
        (1.0 + (n as f64 - d + 0.5) / (d + 0.5)).ln()
    };

    let mut scores: Vec<f64> = docs
        .iter()
        .map(|(tf, len)| {
            tf.iter()
                .map(|(t, &f)| idf(t) * (f * (K1 + 1.0)) / (f + K1 * (1.0 - B + B * len / avg_len)))
                .sum()
        })
        .collect();
    let max = scores.iter().cloned().fold(0.0, f64::max);
    if max > 0.0 {
        for s in &mut scores {
            *s /= max;
        }
    }
    scores
}

/// Files whose paths are explicitly mentioned in the task text.
pub fn mentioned_files(files: &[SourceFile], task: &str) -> HashSet<usize> {
    let mut out = HashSet::new();
    for raw in task.split(|c: char| c.is_whitespace() || "`'\",;()[]{}<>".contains(c)) {
        let tok = raw.trim_matches(|c: char| c == '.' || c == ':' || c == '?' || c == '!');
        let tok = tok.trim_start_matches("./");
        let looks_like_path = tok.contains('/')
            || tok.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty()
                    && (1..=5).contains(&ext.len())
                    && ext.chars().all(|c| c.is_ascii_alphanumeric())
            });
        if !looks_like_path || tok.len() < 3 {
            continue;
        }
        let suffix = format!("/{tok}");
        let matches: Vec<usize> = files
            .iter()
            .enumerate()
            .filter(|(_, f)| f.rel == tok || f.rel.ends_with(&suffix))
            .map(|(i, _)| i)
            .collect();
        if matches.len() <= 5 {
            out.extend(matches);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Language;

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
    fn query_terms_split_identifiers() {
        let q = parse_query("fix the AuthMiddleware token_refresh handlers in src/lib.rs");
        assert!(q.terms.contains("auth"));
        assert!(q.terms.contains("middleware"));
        assert!(q.terms.contains("authmiddleware"));
        assert!(q.terms.contains("token"));
        assert!(q.terms.contains("handler"));
        assert!(!q.terms.contains("fix"));
        assert!(!q.terms.contains("src"));
    }

    #[test]
    fn bm25_prefers_relevant_files() {
        let files = vec![
            sf(
                "src/auth/session.rs",
                "fn refresh_token() { validate_session(); }",
            ),
            sf("src/ui/button.rs", "fn render_button() {}"),
            sf("src/db.rs", "fn connect() { pool(); }"),
        ];
        let analyses = vec![None, None, None];
        let s = bm25(&files, &analyses, &parse_query("refresh the session token"));
        assert!(s[0] > s[1] && s[0] > s[2]);
        assert!((s[0] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn finds_mentioned_paths() {
        let files = vec![
            sf("src/a/mod.rs", "x"),
            sf("src/b.rs", "y"),
            sf("README.md", "z"),
        ];
        let m = mentioned_files(&files, "look at `a/mod.rs` and README.md, not b");
        assert!(m.contains(&0) && m.contains(&2) && !m.contains(&1));
    }
}
