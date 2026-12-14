//! Repository discovery: gitignore-aware walking plus safe file loading.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ignore::WalkBuilder;
use ignore::overrides::OverrideBuilder;
use rayon::prelude::*;
use serde::Serialize;

use crate::lang::Language;

/// A text file loaded from the repository.
#[derive(Debug, Clone)]
pub struct SourceFile {
    /// Path relative to the repo root, always `/`-separated.
    pub rel: String,
    pub lang: Language,
    pub content: String,
    pub bytes: usize,
    pub lines: usize,
    /// Looks machine-generated (`@generated`, `DO NOT EDIT`, ...).
    pub generated: bool,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct SkipStats {
    pub binary: usize,
    pub too_large: usize,
    pub empty: usize,
    pub minified: usize,
    pub sensitive: usize,
    pub unreadable: usize,
}

impl SkipStats {
    pub fn total(&self) -> usize {
        self.binary + self.too_large + self.empty + self.minified + self.sensitive + self.unreadable
    }

    fn add(&mut self, r: Skip) {
        match r {
            Skip::Binary => self.binary += 1,
            Skip::TooLarge => self.too_large += 1,
            Skip::Empty => self.empty += 1,
            Skip::Minified => self.minified += 1,
            Skip::Sensitive => self.sensitive += 1,
            Skip::Unreadable => self.unreadable += 1,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Skip {
    Binary,
    TooLarge,
    Empty,
    Minified,
    Sensitive,
    Unreadable,
}

pub struct WalkOptions<'a> {
    pub root: &'a Path,
    pub include: &'a [String],
    pub exclude: &'a [String],
    pub max_file_size: u64,
}

/// Directories and files that are almost never useful context. Applied in
/// addition to `.gitignore`, so non-git directories get sane behaviour too.
const DEFAULT_EXCLUDES: &[&str] = &[
    ".git/",
    ".hg/",
    ".svn/",
    "node_modules/",
    "__pycache__/",
    ".venv/",
    "venv/",
    "target/",
    ".next/",
    ".nuxt/",
    ".turbo/",
    ".cache/",
    ".gradle/",
    ".idea/",
    ".vscode/",
    "coverage/",
    ".pytest_cache/",
    ".mypy_cache/",
    ".ruff_cache/",
    ".tox/",
    ".terraform/",
    ".DS_Store",
    "Cargo.lock",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lockb",
    "poetry.lock",
    "Pipfile.lock",
    "uv.lock",
    "Gemfile.lock",
    "composer.lock",
    "go.sum",
    "*.min.js",
    "*.min.css",
    "*.map",
    "*.svg",
    "*.snap",
];

pub fn discover(opts: &WalkOptions) -> Result<(Vec<SourceFile>, SkipStats)> {
    let root = opts.root;
    anyhow::ensure!(root.is_dir(), "{} is not a directory", root.display());

    let mut ov = OverrideBuilder::new(root);
    for pat in DEFAULT_EXCLUDES {
        ov.add(&format!("!{pat}"))?;
    }
    for pat in opts.include {
        ov.add(pat)
            .with_context(|| format!("invalid --include glob '{pat}'"))?;
    }
    for pat in opts.exclude {
        let pat = pat.strip_prefix('!').unwrap_or(pat);
        ov.add(&format!("!{pat}"))
            .with_context(|| format!("invalid --exclude glob '{pat}'"))?;
    }

    let walker = WalkBuilder::new(root)
        .hidden(false)
        .parents(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .ignore(true)
        .require_git(false)
        .follow_links(false)
        .add_custom_ignore_filename(".packctxignore")
        .overrides(ov.build()?)
        .build();

    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if entry.file_type().is_some_and(|t| t.is_file()) {
            paths.push(entry.into_path());
        }
    }

    let loaded: Vec<Result<SourceFile, Skip>> = paths
        .par_iter()
        .map(|p| load(root, p, opts.max_file_size))
        .collect();

    let mut stats = SkipStats::default();
    let mut files = Vec::with_capacity(loaded.len());
    for r in loaded {
        match r {
            Ok(f) => files.push(f),
            Err(s) => stats.add(s),
        }
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((files, stats))
}

fn load(root: &Path, path: &Path, max: u64) -> Result<SourceFile, Skip> {
    let rel = rel_path(root, path);
    if is_sensitive(&rel) {
        return Err(Skip::Sensitive);
    }
    let meta = fs::metadata(path).map_err(|_| Skip::Unreadable)?;
    if meta.len() > max {
        return Err(Skip::TooLarge);
    }
    let bytes = fs::read(path).map_err(|_| Skip::Unreadable)?;
    if bytes.is_empty() {
        return Err(Skip::Empty);
    }
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Err(Skip::Binary);
    }
    let content = String::from_utf8(bytes).map_err(|_| Skip::Binary)?;
    if content.trim().is_empty() {
        return Err(Skip::Empty);
    }
    let lines = content.lines().count().max(1);
    if content.len() > 2_000 && content.len() / lines > 400 {
        return Err(Skip::Minified);
    }
    let generated = looks_generated(&content);
    Ok(SourceFile {
        lang: Language::from_path(&rel),
        bytes: content.len(),
        lines,
        generated,
        rel,
        content,
    })
}

pub fn rel_path(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.to_string_lossy().replace('\\', "/")
}

fn is_sensitive(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    if name == ".env" || (name.starts_with(".env.") && !is_env_template(&name)) {
        return true;
    }
    matches!(
        name.as_str(),
        "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519" | ".npmrc" | ".pypirc" | ".netrc"
    ) || [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx"]
        .iter()
        .any(|ext| name.ends_with(ext))
}

fn is_env_template(name: &str) -> bool {
    name.ends_with(".example") || name.ends_with(".sample") || name.ends_with(".template")
}

fn looks_generated(content: &str) -> bool {
    // Only comment lines near the top count; the words may legitimately appear
    // in code (this very file, for instance).
    content.lines().take(12).any(|line| {
        let t = line.trim_start();
        let is_comment = ["//", "#", "/*", "*", "<!--", "--", ";"]
            .iter()
            .any(|p| t.starts_with(p));
        if !is_comment {
            return false;
        }
        let l = t.to_ascii_lowercase();
        l.contains("@generated")
            || l.contains("do not edit")
            || l.contains("code generated")
            || l.contains("auto-generated")
            || l.contains("autogenerated")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_sensitive_paths() {
        assert!(is_sensitive(".env"));
        assert!(is_sensitive("config/.env.production"));
        assert!(!is_sensitive(".env.example"));
        assert!(is_sensitive("keys/server.pem"));
        assert!(!is_sensitive("src/main.rs"));
    }

    #[test]
    fn detects_generated_headers() {
        assert!(looks_generated(
            "// Code generated by protoc. DO NOT EDIT.\npackage x"
        ));
        assert!(!looks_generated("fn main() {}"));
    }
}
