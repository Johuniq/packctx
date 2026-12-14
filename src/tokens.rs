//! Token counting.

use std::sync::Arc;

use anyhow::{Context, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use tiktoken_rs::CoreBPE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenizerKind {
    /// OpenAI `o200k_base` (GPT-4o family). Default; a good proxy for most modern models.
    O200k,
    /// OpenAI `cl100k_base` (GPT-4 / GPT-3.5).
    Cl100k,
    /// Fast heuristic (~3.5 bytes per token). No tokenizer tables, least accurate.
    Approx,
}

impl TokenizerKind {
    pub fn label(self) -> &'static str {
        match self {
            TokenizerKind::O200k => "o200k_base",
            TokenizerKind::Cl100k => "cl100k_base",
            TokenizerKind::Approx => "approx",
        }
    }
}

#[derive(Clone)]
pub struct Tokenizer {
    kind: TokenizerKind,
    bpe: Option<Arc<CoreBPE>>,
}

impl Tokenizer {
    pub fn new(kind: TokenizerKind) -> Result<Self> {
        let bpe = match kind {
            TokenizerKind::O200k => Some(Arc::new(
                tiktoken_rs::o200k_base().context("loading o200k_base")?,
            )),
            TokenizerKind::Cl100k => Some(Arc::new(
                tiktoken_rs::cl100k_base().context("loading cl100k_base")?,
            )),
            TokenizerKind::Approx => None,
        };
        Ok(Self { kind, bpe })
    }

    pub fn kind(&self) -> TokenizerKind {
        self.kind
    }

    pub fn count(&self, text: &str) -> usize {
        match &self.bpe {
            Some(bpe) => bpe.encode_ordinary(text).len(),
            None => approx(text),
        }
    }
}

fn approx(text: &str) -> usize {
    ((text.len() as f64) / 3.5).ceil() as usize
}

/// Parse human token counts: `50000`, `50k`, `1.5m`, `128_000`.
pub fn parse_count(s: &str) -> Result<usize, String> {
    let t = s.trim().to_ascii_lowercase().replace(['_', ','], "");
    if t.is_empty() {
        return Err("empty value".into());
    }
    let (num, mult) = match t.chars().last() {
        Some('k') => (&t[..t.len() - 1], 1_000.0),
        Some('m') => (&t[..t.len() - 1], 1_000_000.0),
        _ => (t.as_str(), 1.0),
    };
    let v: f64 = num
        .parse()
        .map_err(|_| format!("invalid number: '{s}' (try 50000, 50k or 1.5m)"))?;
    if v < 0.0 || !v.is_finite() {
        return Err(format!("invalid number: '{s}'"));
    }
    Ok((v * mult).round() as usize)
}

/// Parse human byte sizes: `1048576`, `512k`, `2m`, `1mb`.
pub fn parse_bytes(s: &str) -> Result<u64, String> {
    let t = s.trim().to_ascii_lowercase();
    let t = t.trim_end_matches('b');
    let (num, mult) = match t.chars().last() {
        Some('k') => (&t[..t.len() - 1], 1024.0),
        Some('m') => (&t[..t.len() - 1], 1024.0 * 1024.0),
        Some('g') => (&t[..t.len() - 1], 1024.0 * 1024.0 * 1024.0),
        _ => (t, 1.0),
    };
    let v: f64 = num
        .trim()
        .parse()
        .map_err(|_| format!("invalid size: '{s}' (try 512k, 2m)"))?;
    Ok((v * mult).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_counts() {
        assert_eq!(parse_count("50k").unwrap(), 50_000);
        assert_eq!(parse_count("1.5m").unwrap(), 1_500_000);
        assert_eq!(parse_count("128_000").unwrap(), 128_000);
        assert!(parse_count("abc").is_err());
    }

    #[test]
    fn parses_bytes() {
        assert_eq!(parse_bytes("1mb").unwrap(), 1024 * 1024);
        assert_eq!(parse_bytes("512k").unwrap(), 512 * 1024);
        assert_eq!(parse_bytes("100").unwrap(), 100);
    }

    #[test]
    fn counts_tokens() {
        let t = Tokenizer::new(TokenizerKind::O200k).unwrap();
        let n = t.count("hello world");
        assert!((2..=3).contains(&n));
        assert!(
            Tokenizer::new(TokenizerKind::Approx)
                .unwrap()
                .count("abcdefg")
                >= 2
        );
    }
}
