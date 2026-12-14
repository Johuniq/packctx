//! Tree-sitter powered symbol and import extraction.
//!
//! The walker is deliberately hand-written instead of query based: it is
//! resilient to grammar version bumps and gives precise control over what ends
//! up in an outline (signatures, never bodies).

use tree_sitter::{Node, Parser};

use crate::lang::Language;

const MAX_SYMBOLS: usize = 600;
const MAX_DEPTH: u8 = 3;
const MAX_SIG_CHARS: usize = 200;

#[derive(Debug, Clone)]
pub struct Symbol {
    pub kind: &'static str,
    pub name: String,
    /// Signature text; may span several lines for type-like definitions.
    pub signature: String,
    pub line: usize,
    pub depth: u8,
    /// Whether this symbol defines a name other files can reference.
    pub is_def: bool,
}

/// An import as written in source, before resolution to a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawImport {
    /// Module specifier: `crate::a::b`, `./foo`, `com.acme.Foo`, `pkg.mod`, ...
    pub spec: String,
    /// Python relative-import level (number of leading dots).
    pub level: usize,
    /// Imported names (Python `from x import a, b`).
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Analysis {
    pub symbols: Vec<Symbol>,
    pub imports: Vec<RawImport>,
}

fn ts_language(lang: Language) -> Option<tree_sitter::Language> {
    Some(match lang {
        Language::Rust => tree_sitter_rust::LANGUAGE.into(),
        Language::Python => tree_sitter_python::LANGUAGE.into(),
        Language::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        Language::Go => tree_sitter_go::LANGUAGE.into(),
        Language::Java => tree_sitter_java::LANGUAGE.into(),
        Language::Other => return None,
    })
}

/// Parse `src` and extract symbols and imports. Returns `None` for languages
/// without a grammar or when parsing fails outright.
pub fn analyze(lang: Language, src: &str) -> Option<Analysis> {
    let mut parser = Parser::new();
    parser.set_language(&ts_language(lang)?).ok()?;
    let tree = parser.parse(src, None)?;
    let mut cx = Cx {
        src,
        lang,
        out: Analysis::default(),
    };
    cx.visit_children(tree.root_node(), 0);
    Some(cx.out)
}

struct Cx<'a> {
    src: &'a str,
    lang: Language,
    out: Analysis,
}

impl<'a> Cx<'a> {
    fn text(&self, n: Node) -> &'a str {
        self.src.get(n.start_byte()..n.end_byte()).unwrap_or("")
    }

    fn field(&self, n: Node, name: &str) -> String {
        n.child_by_field_name(name)
            .map(|c| self.text(c).to_string())
            .unwrap_or_default()
    }

    fn full(&self) -> bool {
        self.out.symbols.len() >= MAX_SYMBOLS
    }

    fn push(
        &mut self,
        kind: &'static str,
        name: String,
        sig: String,
        n: Node,
        depth: u8,
        is_def: bool,
    ) {
        if self.full() || sig.is_empty() {
            return;
        }
        self.out.symbols.push(Symbol {
            kind,
            name,
            signature: sig,
            line: n.start_position().row + 1,
            depth,
            is_def,
        });
    }

    /// Signature = source text from `anchor` up to the start of the body.
    fn sig_until_body(&self, anchor: usize, n: Node) -> String {
        let end = n
            .child_by_field_name("body")
            .map(|b| b.start_byte())
            .unwrap_or(n.end_byte());
        let end = end.max(anchor);
        clean_sig(self.src.get(anchor..end).unwrap_or(""))
    }

    /// Whole-definition text (structs, interfaces, enums, ...), comment lines
    /// stripped and truncated to `max_lines`.
    fn whole(&self, anchor: usize, n: Node, max_lines: usize) -> String {
        let raw = self.src.get(anchor..n.end_byte()).unwrap_or("");
        let col = n.start_position().column;
        let mut lines: Vec<String> = Vec::new();
        for (i, line) in raw.lines().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
                continue;
            }
            if t.is_empty() {
                continue;
            }
            if i == 0 {
                lines.push(line.trim_end().to_string());
            } else {
                let strip = line.len() - t.len();
                let cut = strip.min(col);
                lines.push(line[cut..].trim_end().to_string());
            }
        }
        if lines.len() > max_lines {
            lines.truncate(max_lines);
            lines.push("    …".to_string());
        }
        lines.join("\n")
    }

    fn visit_children(&mut self, node: Node<'a>, depth: u8) {
        let mut cur = node.walk();
        for child in node.named_children(&mut cur) {
            if self.full() {
                return;
            }
            self.visit(child, depth);
        }
    }

    fn recurse_body(&mut self, n: Node<'a>, depth: u8) {
        if depth < MAX_DEPTH
            && let Some(body) = n.child_by_field_name("body")
        {
            self.visit_children(body, depth + 1);
        }
    }

    fn visit(&mut self, n: Node<'a>, depth: u8) {
        match self.lang {
            Language::Rust => self.visit_rust(n, depth),
            Language::Python => self.visit_python(n, depth),
            Language::JavaScript | Language::TypeScript | Language::Tsx => {
                self.visit_js(n, depth, n.start_byte(), false)
            }
            Language::Go => self.visit_go(n, depth),
            Language::Java => self.visit_java(n, depth),
            Language::Other => {}
        }
    }

    // ---------------------------------------------------------------- Rust

    fn visit_rust(&mut self, n: Node<'a>, depth: u8) {
        let start = n.start_byte();
        match n.kind() {
            "function_item" | "function_signature_item" => {
                let sig = self.sig_until_body(start, n);
                self.push("fn", self.field(n, "name"), sig, n, depth, true);
            }
            "struct_item" => self.rust_whole("struct", n, depth, 14),
            "enum_item" => self.rust_whole("enum", n, depth, 16),
            "union_item" => self.rust_whole("union", n, depth, 12),
            "type_item" => self.rust_whole("type", n, depth, 3),
            "const_item" => self.rust_whole("const", n, depth, 2),
            "static_item" => self.rust_whole("static", n, depth, 2),
            "macro_definition" => {
                let name = self.field(n, "name");
                self.push(
                    "macro",
                    name.clone(),
                    format!("macro_rules! {name}"),
                    n,
                    depth,
                    true,
                );
            }
            "trait_item" => {
                let sig = self.sig_until_body(start, n);
                self.push("trait", self.field(n, "name"), sig, n, depth, true);
                self.recurse_body(n, depth);
            }
            "impl_item" => {
                let sig = self.sig_until_body(start, n);
                self.push("impl", self.field(n, "type"), sig, n, depth, false);
                self.recurse_body(n, depth);
            }
            "mod_item" => {
                let name = self.field(n, "name");
                if n.child_by_field_name("body").is_some() {
                    if name != "tests" && name != "test" {
                        let sig = self.sig_until_body(start, n);
                        self.push("mod", name, sig, n, depth, false);
                        self.recurse_body(n, depth);
                    }
                } else {
                    let sig = clean_sig(self.text(n));
                    self.push("mod", name.clone(), sig, n, depth, false);
                    self.out.imports.push(RawImport {
                        spec: format!("self::{name}"),
                        ..Default::default()
                    });
                }
            }
            "use_declaration" => {
                if let Some(arg) = n.child_by_field_name("argument") {
                    let mut paths = Vec::new();
                    self.flatten_use(arg, &[], &mut paths);
                    for p in paths {
                        self.out.imports.push(RawImport {
                            spec: p.join("::"),
                            ..Default::default()
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn rust_whole(&mut self, kind: &'static str, n: Node<'a>, depth: u8, max: usize) {
        let sig = self.whole(n.start_byte(), n, max);
        self.push(kind, self.field(n, "name"), sig, n, depth, true);
    }

    fn scoped_segments(&self, n: Node) -> Vec<String> {
        if n.kind() == "scoped_identifier" {
            let mut v = n
                .child_by_field_name("path")
                .map(|p| self.scoped_segments(p))
                .unwrap_or_default();
            if let Some(name) = n.child_by_field_name("name") {
                v.push(self.text(name).to_string());
            }
            v
        } else {
            vec![self.text(n).to_string()]
        }
    }

    fn flatten_use(&self, n: Node, prefix: &[String], out: &mut Vec<Vec<String>>) {
        let with = |segs: Vec<String>| -> Vec<String> {
            let mut v = prefix.to_vec();
            v.extend(segs);
            v
        };
        match n.kind() {
            "identifier" | "crate" | "super" | "metavariable" => {
                out.push(with(vec![self.text(n).to_string()]))
            }
            "self" => {
                if prefix.is_empty() {
                    out.push(vec!["self".to_string()]);
                } else {
                    out.push(prefix.to_vec());
                }
            }
            "scoped_identifier" => out.push(with(self.scoped_segments(n))),
            "scoped_use_list" => {
                let mut p = prefix.to_vec();
                if let Some(path) = n.child_by_field_name("path") {
                    p.extend(self.scoped_segments(path));
                }
                if let Some(list) = n.child_by_field_name("list") {
                    self.flatten_use(list, &p, out);
                }
            }
            "use_list" => {
                let mut cur = n.walk();
                for c in n.named_children(&mut cur) {
                    self.flatten_use(c, prefix, out);
                }
            }
            "use_as_clause" => {
                if let Some(path) = n.child_by_field_name("path") {
                    self.flatten_use(path, prefix, out);
                }
            }
            "use_wildcard" => match n.named_child(0) {
                Some(c) => out.push(with(self.scoped_segments(c))),
                None => out.push(prefix.to_vec()),
            },
            _ => {}
        }
    }

    // -------------------------------------------------------------- Python

    fn visit_python(&mut self, n: Node<'a>, depth: u8) {
        let start = n.start_byte();
        match n.kind() {
            "function_definition" => {
                let sig = self.sig_until_body(start, n);
                self.push("def", self.field(n, "name"), sig, n, depth, true);
            }
            "class_definition" => {
                let sig = self.sig_until_body(start, n);
                self.push("class", self.field(n, "name"), sig, n, depth, true);
                self.recurse_body(n, depth);
            }
            "decorated_definition" => {
                if let Some(d) = n.child_by_field_name("definition") {
                    self.visit_python(d, depth);
                }
            }
            "import_statement" => {
                let mut cur = n.walk();
                for c in n.named_children(&mut cur) {
                    let spec = match c.kind() {
                        "dotted_name" => self.text(c).to_string(),
                        "aliased_import" => self.field(c, "name"),
                        _ => continue,
                    };
                    self.out.imports.push(RawImport {
                        spec,
                        ..Default::default()
                    });
                }
            }
            "import_from_statement" => {
                let Some(m) = n.child_by_field_name("module_name") else {
                    return;
                };
                let (level, spec) = if m.kind() == "relative_import" {
                    let t = self.text(m);
                    let dots = t.chars().take_while(|c| *c == '.').count();
                    (dots, t[dots..].trim().to_string())
                } else {
                    (0, self.text(m).to_string())
                };
                let mut names = Vec::new();
                let mut cur = n.walk();
                for c in n.children_by_field_name("name", &mut cur) {
                    let nm = if c.kind() == "aliased_import" {
                        self.field(c, "name")
                    } else {
                        self.text(c).to_string()
                    };
                    if !nm.is_empty() {
                        names.push(nm);
                    }
                }
                self.out.imports.push(RawImport { spec, level, names });
            }
            "expression_statement" if depth == 0 => {
                if let Some(a) = n.named_child(0).filter(|a| a.kind() == "assignment") {
                    let name = self.field(a, "left");
                    let is_const = name.len() > 1
                        && name
                            .chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                    if is_const {
                        let first = self.text(n).lines().next().unwrap_or("").trim();
                        let sig = truncate_chars(first, 100);
                        self.push("const", name, sig, n, depth, true);
                    }
                }
            }
            "if_statement" | "try_statement" if depth == 0 => self.scan_py_imports(n),
            _ => {}
        }
    }

    fn scan_py_imports(&mut self, n: Node<'a>) {
        let mut cur = n.walk();
        for c in n.named_children(&mut cur) {
            match c.kind() {
                "import_statement" | "import_from_statement" => self.visit_python(c, 0),
                "function_definition" | "class_definition" => {}
                _ => self.scan_py_imports(c),
            }
        }
    }

    // ------------------------------------------------------------- JS / TS

    fn visit_js(&mut self, n: Node<'a>, depth: u8, anchor: usize, exported: bool) {
        match n.kind() {
            "export_statement" => {
                if let Some(src) = n.child_by_field_name("source") {
                    self.push_js_import(src);
                }
                if let Some(d) = n.child_by_field_name("declaration") {
                    self.visit_js(d, depth, n.start_byte(), true);
                }
            }
            "import_statement" => {
                if let Some(src) = n.child_by_field_name("source") {
                    self.push_js_import(src);
                }
            }
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                let sig = self.sig_until_body(anchor, n);
                self.push("fn", self.field(n, "name"), sig, n, depth, true);
            }
            "class_declaration" | "abstract_class_declaration" => {
                let sig = self.sig_until_body(anchor, n);
                self.push("class", self.field(n, "name"), sig, n, depth, true);
                self.recurse_body(n, depth);
            }
            "method_definition" => {
                let sig = self.sig_until_body(anchor, n);
                self.push("method", self.field(n, "name"), sig, n, depth, true);
            }
            "method_signature" | "abstract_method_signature" => {
                let sig = clean_sig(self.src.get(anchor..n.end_byte()).unwrap_or(""));
                self.push("method", self.field(n, "name"), sig, n, depth, true);
            }
            "interface_declaration" => {
                let sig = self.whole(anchor, n, 14);
                self.push("interface", self.field(n, "name"), sig, n, depth, true);
            }
            "type_alias_declaration" => {
                let sig = self.whole(anchor, n, 8);
                self.push("type", self.field(n, "name"), sig, n, depth, true);
            }
            "enum_declaration" => {
                let sig = self.whole(anchor, n, 12);
                self.push("enum", self.field(n, "name"), sig, n, depth, true);
            }
            "lexical_declaration" | "variable_declaration" => {
                let mut cur = n.walk();
                for d in n.named_children(&mut cur) {
                    if d.kind() == "variable_declarator" {
                        self.js_declarator(n, d, depth, anchor, exported);
                    }
                }
            }
            _ => {}
        }
    }

    fn js_declarator(
        &mut self,
        decl: Node<'a>,
        d: Node<'a>,
        depth: u8,
        anchor: usize,
        exported: bool,
    ) {
        let Some(value) = d.child_by_field_name("value") else {
            return;
        };
        let name = self.field(d, "name");
        match value.kind() {
            "arrow_function" | "function_expression" | "function" | "generator_function" => {
                let end = value
                    .child_by_field_name("body")
                    .map(|b| b.start_byte())
                    .unwrap_or(value.end_byte())
                    .max(anchor);
                let sig = clean_sig(self.src.get(anchor..end).unwrap_or(""));
                self.push("fn", name, sig, decl, depth, true);
            }
            _ => {
                // `const x = require('./y')` (optionally `.prop` chained).
                let mut v = value;
                while v.kind() == "member_expression" {
                    match v.child_by_field_name("object") {
                        Some(o) => v = o,
                        None => break,
                    }
                }
                if v.kind() == "call_expression" && self.field(v, "function") == "require" {
                    if let Some(arg) = v
                        .child_by_field_name("arguments")
                        .and_then(|a| a.named_child(0))
                        .filter(|a| a.kind() == "string")
                    {
                        self.push_js_import(arg);
                    }
                } else if exported && depth == 0 {
                    let first = self.src.get(anchor..decl.end_byte()).unwrap_or("");
                    let first = first.lines().next().unwrap_or("").trim();
                    self.push("const", name, truncate_chars(first, 100), decl, depth, true);
                }
            }
        }
    }

    fn push_js_import(&mut self, string_node: Node<'a>) {
        let spec = self
            .text(string_node)
            .trim_matches(|c| c == '"' || c == '\'' || c == '`')
            .to_string();
        if !spec.is_empty() {
            self.out.imports.push(RawImport {
                spec,
                ..Default::default()
            });
        }
    }

    // ------------------------------------------------------------------ Go

    fn visit_go(&mut self, n: Node<'a>, depth: u8) {
        let start = n.start_byte();
        match n.kind() {
            "function_declaration" => {
                let sig = self.sig_until_body(start, n);
                self.push("func", self.field(n, "name"), sig, n, depth, true);
            }
            "method_declaration" => {
                let sig = self.sig_until_body(start, n);
                self.push("method", self.field(n, "name"), sig, n, depth, true);
            }
            "type_declaration" => {
                let mut cur = n.walk();
                for spec in n.named_children(&mut cur) {
                    if spec.kind() != "type_spec" && spec.kind() != "type_alias" {
                        continue;
                    }
                    let kind = match spec.child_by_field_name("type").map(|t| t.kind()) {
                        Some("struct_type") => "struct",
                        Some("interface_type") => "interface",
                        _ => "type",
                    };
                    let body = self.whole(spec.start_byte(), spec, 14);
                    self.push(
                        kind,
                        self.field(spec, "name"),
                        format!("type {body}"),
                        spec,
                        depth,
                        true,
                    );
                }
            }
            "import_declaration" => self.go_imports(n),
            _ => {}
        }
    }

    fn go_imports(&mut self, n: Node<'a>) {
        let mut cur = n.walk();
        for c in n.named_children(&mut cur) {
            if c.kind() == "import_spec" {
                if let Some(p) = c.child_by_field_name("path") {
                    let spec = self
                        .text(p)
                        .trim_matches(|c| c == '"' || c == '`')
                        .to_string();
                    self.out.imports.push(RawImport {
                        spec,
                        ..Default::default()
                    });
                }
            } else {
                self.go_imports(c);
            }
        }
    }

    // ---------------------------------------------------------------- Java

    fn visit_java(&mut self, n: Node<'a>, depth: u8) {
        let start = n.start_byte();
        match n.kind() {
            "import_declaration" => {
                let t = self.text(n).trim();
                let t = t.strip_prefix("import").unwrap_or(t).trim();
                let t = t.strip_prefix("static").map(str::trim).unwrap_or(t);
                let spec = t.trim_end_matches(';').trim().to_string();
                if !spec.is_empty() {
                    self.out.imports.push(RawImport {
                        spec,
                        ..Default::default()
                    });
                }
            }
            "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration" => {
                let kind = match n.kind() {
                    "interface_declaration" => "interface",
                    "enum_declaration" => "enum",
                    "record_declaration" => "record",
                    "annotation_type_declaration" => "annotation",
                    _ => "class",
                };
                let sig = self.sig_until_body(start, n);
                self.push(kind, self.field(n, "name"), sig, n, depth, true);
                self.recurse_body(n, depth);
            }
            "enum_body_declarations" => self.visit_children(n, depth),
            "method_declaration"
            | "constructor_declaration"
            | "compact_constructor_declaration" => {
                let sig = self.sig_until_body(start, n);
                self.push("method", self.field(n, "name"), sig, n, depth, true);
            }
            _ => {}
        }
    }
}

/// Collapse whitespace, tidy punctuation spacing and cap the length.
fn clean_sig(raw: &str) -> String {
    let mut s = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    for (from, to) in [
        (", )", ")"),
        ("( ", "("),
        (" )", ")"),
        (" ,", ","),
        ("[ ", "["),
        (" ]", "]"),
    ] {
        s = s.replace(from, to);
    }
    let s = s.trim().trim_end_matches('{').trim_end_matches(';').trim();
    truncate_chars(s, MAX_SIG_CHARS)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

/// Render symbols as a compact outline, optionally with a line-number gutter.
pub fn render_outline(symbols: &[Symbol], line_numbers: bool) -> String {
    let width = symbols
        .iter()
        .map(|s| s.line)
        .max()
        .map(|m| m.to_string().len())
        .unwrap_or(1);
    let mut out = String::new();
    for s in symbols {
        let indent = "  ".repeat(s.depth as usize);
        for (i, line) in s.signature.lines().enumerate() {
            if line_numbers {
                if i == 0 {
                    out.push_str(&format!("{:>w$}: ", s.line, w = width));
                } else {
                    out.push_str(&" ".repeat(width + 2));
                }
            }
            out.push_str(&indent);
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(a: &Analysis) -> Vec<&str> {
        a.symbols.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn rust_symbols_and_imports() {
        let src = r#"
use crate::config::{Config, load as ld};
use std::collections::HashMap;
mod util;

/// A thing.
pub struct Foo { pub a: i32, b: String }

pub trait Speak { fn speak(&self) -> String; }

impl Speak for Foo {
    fn speak(&self) -> String { "x".into() }
}

pub fn run(
    cfg: &Config,
    n: usize,
) -> Result<(), Error> { Ok(()) }

#[cfg(test)]
mod tests { fn hidden() {} }
"#;
        let a = analyze(Language::Rust, src).unwrap();
        let n = names(&a);
        assert!(n.contains(&"Foo") && n.contains(&"Speak") && n.contains(&"run"));
        assert!(!n.contains(&"hidden"));
        let run = a.symbols.iter().find(|s| s.name == "run").unwrap();
        assert_eq!(
            run.signature,
            "pub fn run(cfg: &Config, n: usize,) -> Result<(), Error>".replace(",)", ")")
        );
        let specs: Vec<_> = a.imports.iter().map(|i| i.spec.as_str()).collect();
        assert!(specs.contains(&"crate::config::Config"));
        assert!(specs.contains(&"crate::config::load"));
        assert!(specs.contains(&"self::util"));
        assert!(specs.contains(&"std::collections::HashMap"));
        let imp = a.symbols.iter().find(|s| s.kind == "impl").unwrap();
        assert!(!imp.is_def);
    }

    #[test]
    fn python_symbols_and_imports() {
        let src = "import os, a.b as c\nfrom .sibling import thing, other as o\nfrom ..pkg.mod import x\nMAX_SIZE = 10\n\n@decorator\ndef top(a, b=1):\n    return a\n\nclass Foo(Base):\n    def method(self):\n        pass\n\ntry:\n    import ujson\nexcept ImportError:\n    pass\n";
        let a = analyze(Language::Python, src).unwrap();
        let n = names(&a);
        assert!(
            n.contains(&"top")
                && n.contains(&"Foo")
                && n.contains(&"method")
                && n.contains(&"MAX_SIZE")
        );
        let rel = a.imports.iter().find(|i| i.spec == "sibling").unwrap();
        assert_eq!(rel.level, 1);
        assert_eq!(rel.names, vec!["thing", "other"]);
        let rel2 = a.imports.iter().find(|i| i.spec == "pkg.mod").unwrap();
        assert_eq!(rel2.level, 2);
        assert!(a.imports.iter().any(|i| i.spec == "a.b"));
        assert!(a.imports.iter().any(|i| i.spec == "ujson"));
    }

    #[test]
    fn typescript_symbols_and_imports() {
        let src = r#"
import { a } from "./a";
export * from './re';
const lib = require('./lib');
export interface Props { x: number; y: string }
export type Id = string;
export async function load(id: Id): Promise<void> { await 1; }
export const handler = async (req: Request) => { return 1; };
export default class Widget extends Base {
  render(): void {}
}
"#;
        let a = analyze(Language::TypeScript, src).unwrap();
        let n = names(&a);
        for want in ["Props", "Id", "load", "handler", "Widget", "render"] {
            assert!(n.contains(&want), "missing {want}: {n:?}");
        }
        let specs: Vec<_> = a.imports.iter().map(|i| i.spec.as_str()).collect();
        assert_eq!(specs, vec!["./a", "./re", "./lib"]);
        let load = a.symbols.iter().find(|s| s.name == "load").unwrap();
        assert!(load.signature.starts_with("export async function load"));
    }

    #[test]
    fn go_symbols_and_imports() {
        let src = "package x\nimport (\n  \"fmt\"\n  \"example.com/m/util\"\n)\ntype Server struct {\n  Addr string\n}\ntype Handler interface { Serve() }\nfunc (s *Server) Start() error { return nil }\nfunc New() *Server { return nil }\n";
        let a = analyze(Language::Go, src).unwrap();
        let n = names(&a);
        for want in ["Server", "Handler", "Start", "New"] {
            assert!(n.contains(&want), "missing {want}: {n:?}");
        }
        let specs: Vec<_> = a.imports.iter().map(|i| i.spec.as_str()).collect();
        assert_eq!(specs, vec!["fmt", "example.com/m/util"]);
    }

    #[test]
    fn java_symbols_and_imports() {
        let src = "package a;\nimport com.acme.Foo;\nimport static com.acme.Util.helper;\nimport com.acme.model.*;\npublic class Main {\n  @Override\n  public String toString() { return \"\"; }\n  public static void main(String[] args) {}\n}\ninterface Svc { void run(); }\n";
        let a = analyze(Language::Java, src).unwrap();
        let n = names(&a);
        for want in ["Main", "toString", "main", "Svc", "run"] {
            assert!(n.contains(&want), "missing {want}: {n:?}");
        }
        let specs: Vec<_> = a.imports.iter().map(|i| i.spec.as_str()).collect();
        assert_eq!(
            specs,
            vec!["com.acme.Foo", "com.acme.Util.helper", "com.acme.model.*"]
        );
    }

    #[test]
    fn outline_rendering() {
        let a = analyze(
            Language::Rust,
            "pub fn a() {}\nimpl X { pub fn b(&self) {} }",
        )
        .unwrap();
        let o = render_outline(&a.symbols, true);
        assert!(o.contains("1: pub fn a()"));
        assert!(o.contains("  pub fn b(&self)"));
        let o2 = render_outline(&a.symbols, false);
        assert!(o2.starts_with("pub fn a()"));
    }
}
