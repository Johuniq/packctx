//! Bundle rendering: Markdown, XML, plain text and JSON.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::budget::Tier;
use crate::lang::fence_tag;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// Markdown with fenced code blocks (default).
    Markdown,
    /// XML-tagged sections; works especially well with Claude.
    Xml,
    /// Plain text with banner separators.
    Plain,
    /// Machine-readable JSON.
    Json,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    /// Alphabetical by path (default): easy to scan, groups related files.
    Path,
    /// Most relevant first.
    Rank,
}

/// One packed file.
#[derive(Clone, Debug)]
pub struct Item {
    pub path: String,
    pub tier: Tier,
    /// Rendered body for this tier (contents, outline or head).
    pub body: String,
    pub total_lines: usize,
    pub tokens: usize,
    pub score: f64,
}

pub struct Frame<'a> {
    pub repo: &'a str,
    pub task: Option<&'a str>,
    pub budget: usize,
    pub tokenizer: &'a str,
    pub items: &'a [Item],
    pub omitted: &'a [String],
    pub scanned: usize,
    pub map_only: bool,
    pub show_tree: bool,
    pub order: Order,
}

impl Frame<'_> {
    fn counts(&self) -> (usize, usize, usize) {
        let full = self.items.iter().filter(|i| i.tier == Tier::Full).count();
        let outline = self
            .items
            .iter()
            .filter(|i| i.tier == Tier::Outline)
            .count();
        let head = self.items.len() - full - outline;
        (full, outline, head)
    }

    fn ordered(&self) -> Vec<&Item> {
        let mut v: Vec<&Item> = self.items.iter().collect();
        if self.order == Order::Path {
            v.sort_by(|a, b| a.path.cmp(&b.path));
        }
        v
    }

    fn summary(&self) -> String {
        let (full, outline, head) = self.counts();
        let mut parts = Vec::new();
        if full > 0 {
            parts.push(format!("{full} in full"));
        }
        if head > 0 {
            parts.push(format!("{head} truncated"));
        }
        if outline > 0 {
            parts.push(format!("{outline} as signature outlines"));
        }
        if parts.is_empty() {
            parts.push("no files".to_string());
        }
        format!(
            "{} of {} files packed ({}) within a {}-token budget ({} tokenizer); {} omitted.",
            self.items.len(),
            self.scanned,
            parts.join(", "),
            group(self.budget),
            self.tokenizer,
            self.omitted.len()
        )
    }
}

pub fn render(format: Format, f: &Frame) -> String {
    match format {
        Format::Markdown => markdown(f),
        Format::Xml => xml(f),
        Format::Plain => plain(f),
        Format::Json => json(f),
    }
}

const GUIDE: &str = "Files are ranked by relevance to the task and by how central they are in the \
import/reference graph. *Outlines* list signatures only (bodies elided); \
request the full file if you need the implementation. Omitted files are summarised by directory.";

fn markdown(f: &Frame) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "# Repository context: {}\n", f.repo);
    let _ = writeln!(
        o,
        "> Packed by packctx v{}. {}",
        env!("CARGO_PKG_VERSION"),
        f.summary()
    );
    if let Some(t) = f.task {
        let _ = writeln!(o, ">\n> Task: {}", one_line(t, 300));
    }
    let _ = writeln!(o, "\n{GUIDE}\n");

    if f.show_tree {
        let _ = writeln!(o, "## Directory tree\n\n```text\n{}```\n", tree(f));
        if !f.omitted.is_empty() {
            let _ = writeln!(o, "{}", omitted_summary(f.omitted, "- "));
        }
    }

    let items = f.ordered();
    let outlines: Vec<&&Item> = items.iter().filter(|i| i.tier == Tier::Outline).collect();
    if !outlines.is_empty() {
        let _ = writeln!(o, "## Symbol outlines\n");
        for i in outlines {
            let _ = writeln!(o, "### {}\n\n```text\n{}```\n", i.path, i.body);
        }
    }
    let files: Vec<&&Item> = items.iter().filter(|i| i.tier != Tier::Outline).collect();
    if !files.is_empty() {
        let _ = writeln!(o, "## Files\n");
        for i in files {
            let fence = fence_for(&i.body);
            let _ = write!(
                o,
                "### {}\n\n{fence}{}\n{}",
                i.path,
                fence_tag(&i.path),
                i.body
            );
            if !i.body.ends_with('\n') {
                o.push('\n');
            }
            if let Tier::Head(n) = i.tier {
                let _ = writeln!(o, "… [truncated: first {n} of {} lines]", i.total_lines);
            }
            let _ = writeln!(o, "{fence}\n");
        }
    }
    if let Some(t) = f.task {
        let _ = writeln!(o, "## Task\n\n{}\n", t.trim());
    }
    o
}

fn xml(f: &Frame) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "<repository name=\"{}\" generator=\"packctx {}\">",
        esc(f.repo),
        env!("CARGO_PKG_VERSION")
    );
    let _ = writeln!(o, "<summary>{}</summary>", esc(&f.summary()));
    let _ = writeln!(o, "<guide>{}</guide>", esc(&GUIDE.replace('*', "")));
    if f.show_tree {
        let _ = writeln!(
            o,
            "<directory_structure>\n{}</directory_structure>",
            esc(&tree(f))
        );
        if !f.omitted.is_empty() {
            let _ = writeln!(
                o,
                "<omitted>\n{}</omitted>",
                esc(&omitted_summary(f.omitted, ""))
            );
        }
    }
    let items = f.ordered();
    let outlines: Vec<&&Item> = items.iter().filter(|i| i.tier == Tier::Outline).collect();
    if !outlines.is_empty() {
        let _ = writeln!(o, "<symbol_outlines>");
        for i in outlines {
            let _ = writeln!(
                o,
                "<file path=\"{}\">\n{}</file>",
                esc(&i.path),
                cdata(&i.body)
            );
        }
        let _ = writeln!(o, "</symbol_outlines>");
    }
    let files: Vec<&&Item> = items.iter().filter(|i| i.tier != Tier::Outline).collect();
    if !files.is_empty() {
        let _ = writeln!(o, "<files>");
        for i in files {
            let extra = match i.tier {
                Tier::Head(n) => format!(
                    " truncated=\"true\" shown_lines=\"{n}\" total_lines=\"{}\"",
                    i.total_lines
                ),
                _ => String::new(),
            };
            let _ = writeln!(
                o,
                "<file path=\"{}\"{extra}>\n{}</file>",
                esc(&i.path),
                cdata(&i.body)
            );
        }
        let _ = writeln!(o, "</files>");
    }
    if let Some(t) = f.task {
        let _ = writeln!(o, "<task>{}</task>", esc(t.trim()));
    }
    let _ = writeln!(o, "</repository>");
    o
}

fn plain(f: &Frame) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "REPOSITORY: {}\n{}\n", f.repo, f.summary());
    if let Some(t) = f.task {
        let _ = writeln!(o, "TASK: {}\n", one_line(t, 300));
    }
    if f.show_tree {
        let _ = writeln!(o, "==== DIRECTORY TREE ====\n{}", tree(f));
        if !f.omitted.is_empty() {
            let _ = writeln!(o, "{}", omitted_summary(f.omitted, "- "));
        }
    }
    for i in f.ordered() {
        let label = match i.tier {
            Tier::Full => "",
            Tier::Outline => " [outline]",
            Tier::Head(_) => " [truncated]",
        };
        let _ = write!(o, "==== {}{label} ====\n{}", i.path, i.body);
        if !i.body.ends_with('\n') {
            o.push('\n');
        }
        o.push('\n');
    }
    if let Some(t) = f.task {
        let _ = writeln!(o, "==== TASK ====\n{}", t.trim());
    }
    o
}

#[derive(Serialize)]
struct JsonFile<'a> {
    path: &'a str,
    tier: &'static str,
    tokens: usize,
    score: f64,
    content: &'a str,
}

#[derive(Serialize)]
struct JsonBundle<'a> {
    generator: String,
    repository: &'a str,
    task: Option<&'a str>,
    budget: usize,
    tokenizer: &'a str,
    scanned_files: usize,
    omitted_count: usize,
    /// A budget-scaled sample (at most 100) of omitted paths, best-ranked first.
    omitted_sample: &'a [String],
    files: Vec<JsonFile<'a>>,
}

fn json(f: &Frame) -> String {
    let files = f
        .ordered()
        .into_iter()
        .map(|i| JsonFile {
            path: &i.path,
            tier: match i.tier {
                Tier::Full => "full",
                Tier::Outline => "outline",
                Tier::Head(_) => "head",
            },
            tokens: i.tokens,
            score: i.score,
            content: &i.body,
        })
        .collect();
    let b = JsonBundle {
        generator: format!("packctx {}", env!("CARGO_PKG_VERSION")),
        repository: f.repo,
        task: f.task,
        budget: f.budget,
        tokenizer: f.tokenizer,
        scanned_files: f.scanned,
        omitted_count: f.omitted.len(),
        omitted_sample: &f.omitted[..f.omitted.len().min((f.budget / 200).min(100))],
        files,
    };
    let mut s = serde_json::to_string_pretty(&b).unwrap_or_else(|_| "{}".into());
    s.push('\n');
    s
}

// ------------------------------------------------------------------ helpers

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn cdata(s: &str) -> String {
    format!("<![CDATA[{}]]>", s.replace("]]>", "]]]]><![CDATA[>"))
}

fn one_line(s: &str, max: usize) -> String {
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > max {
        let mut c: String = t.chars().take(max).collect();
        c.push('…');
        c
    } else {
        t
    }
}

/// A backtick fence longer than any backtick run inside `body`.
fn fence_for(body: &str) -> String {
    let mut max_run = 0;
    let mut run = 0;
    for c in body.chars() {
        if c == '`' {
            run += 1;
            max_run = max_run.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((max_run + 1).max(3))
}

pub fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[derive(Default)]
struct Node {
    children: BTreeMap<String, Node>,
    marker: Option<&'static str>,
}

fn tree(f: &Frame) -> String {
    let mut root = Node::default();
    for i in f.items {
        let mut cur = &mut root;
        for part in i.path.split('/') {
            cur = cur.children.entry(part.to_string()).or_default();
        }
        cur.marker = Some(match i.tier {
            Tier::Full => "",
            Tier::Outline => " (outline)",
            Tier::Head(_) => " (truncated)",
        });
    }
    let mut out = String::new();
    print_node(&root, 0, &mut out);
    out
}

fn print_node(node: &Node, depth: usize, out: &mut String) {
    for (name, child) in &node.children {
        let indent = "  ".repeat(depth);
        if child.marker.is_some() {
            let _ = writeln!(out, "{indent}{name}{}", child.marker.unwrap_or(""));
            continue;
        }
        // Collapse chains of single-child directories: a/b/c/
        let mut label = name.clone();
        let mut cur = child;
        while cur.children.len() == 1 {
            let (n, c) = cur.children.iter().next().expect("one child");
            if c.marker.is_some() {
                break;
            }
            label.push('/');
            label.push_str(n);
            cur = c;
        }
        let _ = writeln!(out, "{indent}{label}/");
        print_node(cur, depth + 1, out);
    }
}

fn omitted_summary(omitted: &[String], bullet: &str) -> String {
    let mut by_dir: BTreeMap<String, usize> = BTreeMap::new();
    for p in omitted {
        let parts: Vec<&str> = p.split('/').collect();
        let dir = if parts.len() <= 1 {
            "(root)".to_string()
        } else {
            parts[..parts.len().min(3) - 1].join("/") + "/"
        };
        *by_dir.entry(dir).or_default() += 1;
    }
    let mut v: Vec<_> = by_dir.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out = format!("Omitted ({} files, by directory):\n", omitted.len());
    for (dir, n) in v.iter().take(15) {
        let _ = writeln!(out, "{bullet}{dir} — {n}");
    }
    if v.len() > 15 {
        let rest: usize = v[15..].iter().map(|x| x.1).sum();
        let _ = writeln!(out, "{bullet}… {} more directories — {rest}", v.len() - 15);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, tier: Tier, body: &str) -> Item {
        Item {
            path: path.into(),
            tier,
            body: body.into(),
            total_lines: 10,
            tokens: 5,
            score: 1.0,
        }
    }

    fn frame<'a>(items: &'a [Item], omitted: &'a [String]) -> Frame<'a> {
        Frame {
            repo: "demo",
            task: Some("fix the bug"),
            budget: 50_000,
            tokenizer: "o200k_base",
            items,
            omitted,
            scanned: 10,
            map_only: false,
            show_tree: true,
            order: Order::Path,
        }
    }

    #[test]
    fn markdown_has_sections_and_task_last() {
        let items = vec![
            item("src/b.rs", Tier::Full, "fn b() {}\n"),
            item("src/a.rs", Tier::Outline, "1: fn a()\n"),
        ];
        let omitted = vec!["docs/x.md".to_string()];
        let out = render(Format::Markdown, &frame(&items, &omitted));
        assert!(out.contains("## Symbol outlines"));
        assert!(out.contains("### src/b.rs"));
        assert!(out.contains("```rust"));
        assert!(out.trim_end().ends_with("fix the bug"));
        assert!(out.contains("Omitted (1 files"));
    }

    #[test]
    fn fence_grows_around_embedded_backticks() {
        let items = vec![item("README.md", Tier::Full, "```rust\nfn x(){}\n```\n")];
        let out = render(Format::Markdown, &frame(&items, &[]));
        assert!(out.contains("````markdown"));
    }

    #[test]
    fn xml_escapes_and_cdata_splits() {
        let items = vec![item("a&b.txt", Tier::Full, "x ]]> y")];
        let out = render(Format::Xml, &frame(&items, &[]));
        assert!(out.contains("path=\"a&amp;b.txt\""));
        assert!(out.contains("]]]]><![CDATA[>"));
    }

    #[test]
    fn json_is_valid() {
        let items = vec![item("a.rs", Tier::Head(3), "fn a(){}")];
        let out = render(Format::Json, &frame(&items, &[]));
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["files"][0]["tier"], "head");
        assert_eq!(v["repository"], "demo");
    }

    #[test]
    fn tree_collapses_single_child_dirs() {
        let items = vec![
            item("a/b/c/x.rs", Tier::Full, ""),
            item("a/b/c/y.rs", Tier::Outline, ""),
        ];
        let t = tree(&frame(&items, &[]));
        assert!(t.starts_with("a/b/c/\n"), "{t}");
        assert!(t.contains("  y.rs (outline)"));
    }

    #[test]
    fn groups_thousands() {
        assert_eq!(group(1234567), "1,234,567");
        assert_eq!(group(12), "12");
    }
}
