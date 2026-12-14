//! Resolve raw import specifiers to files inside the repository.
//!
//! Resolution is intentionally heuristic and conservative: an import that
//! cannot be matched to a repo file is treated as external and ignored.

use std::collections::HashMap;

use crate::lang::Language;
use crate::symbols::{Analysis, RawImport};
use crate::walk::SourceFile;

const JS_EXTS: &[&str] = &["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"];
const MAX_DIR_IMPORT: usize = 12;

struct CrateInfo {
    /// Crate name with `-` normalised to `_`.
    name: String,
    /// Directory containing Cargo.toml (repo-relative, `""` for the root).
    dir: String,
}

pub struct Resolver {
    paths: HashMap<String, usize>,
    dirs: HashMap<String, Vec<usize>>,
    /// Every directory-aligned suffix of a Python/Java module path.
    stems: HashMap<String, Vec<usize>>,
    langs: Vec<Language>,
    crates: Vec<CrateInfo>,
    go_modules: Vec<(String, String)>,
}

struct RustCtx {
    base: String,
    segs: Vec<String>,
    root: Option<usize>,
}

impl Resolver {
    pub fn new(files: &[SourceFile]) -> Self {
        let mut paths = HashMap::with_capacity(files.len());
        let mut dirs: HashMap<String, Vec<usize>> = HashMap::new();
        let mut stems: HashMap<String, Vec<usize>> = HashMap::new();
        let mut crates = Vec::new();
        let mut go_modules = Vec::new();
        let mut langs = Vec::with_capacity(files.len());

        for (i, f) in files.iter().enumerate() {
            paths.insert(f.rel.clone(), i);
            dirs.entry(dir_of(&f.rel).to_string()).or_default().push(i);
            langs.push(f.lang);

            let name = f.rel.rsplit('/').next().unwrap_or(&f.rel);
            if name == "Cargo.toml" {
                if let Some(c) = parse_cargo(&f.rel, &f.content) {
                    crates.push(c);
                }
            } else if name == "go.mod"
                && let Some(m) = parse_go_mod(&f.content)
            {
                go_modules.push((m, dir_of(&f.rel).to_string()));
            }

            if matches!(f.lang, Language::Python | Language::Java) {
                let ext_len = if f.lang == Language::Python { 3 } else { 5 };
                let mut stem = f.rel[..f.rel.len() - ext_len.min(f.rel.len())].to_string();
                if f.lang == Language::Python && stem.ends_with("/__init__") {
                    stem.truncate(stem.len() - "/__init__".len());
                } else if f.lang == Language::Python && stem == "__init__" {
                    continue;
                }
                insert_suffixes(&mut stems, &stem, i);
            }
        }
        Self {
            paths,
            dirs,
            stems,
            langs,
            crates,
            go_modules,
        }
    }

    /// Resolve every import of `file` to the indices of repo files it depends on.
    pub fn resolve(&self, from: usize, file: &SourceFile, analysis: &Analysis) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        let rust_ctx = (file.lang == Language::Rust).then(|| self.rust_ctx(&file.rel));
        for imp in &analysis.imports {
            match file.lang {
                Language::Rust => {
                    let ctx = rust_ctx.as_ref().expect("rust ctx");
                    let segs: Vec<&str> = imp.spec.split("::").filter(|s| !s.is_empty()).collect();
                    if let Some(i) = self.resolve_rust(ctx, &segs) {
                        out.push(i);
                    }
                }
                Language::Python => out.extend(self.resolve_python(&file.rel, imp)),
                Language::JavaScript | Language::TypeScript | Language::Tsx => {
                    out.extend(self.resolve_js(&file.rel, &imp.spec))
                }
                Language::Go => out.extend(self.resolve_go(&imp.spec)),
                Language::Java => out.extend(self.resolve_java(&file.rel, &imp.spec)),
                Language::Other => {}
            }
        }
        out.retain(|&i| i != from);
        out.sort_unstable();
        out.dedup();
        out
    }

    // ---------------------------------------------------------------- Rust

    fn rust_ctx(&self, rel: &str) -> RustCtx {
        let self_idx = self.paths.get(rel).copied();
        let crate_dir = self.owning_crate_dir(rel);
        if let Some(cd) = crate_dir {
            let inside = if cd.is_empty() {
                rel
            } else {
                &rel[cd.len() + 1..]
            };
            if let Some(rest) = inside.strip_prefix("src/")
                && !rest.starts_with("bin/")
            {
                let base = join(cd, "src");
                let mut segs: Vec<String> = rest.split('/').map(str::to_string).collect();
                let last = segs.pop().unwrap_or_default();
                let is_top = segs.is_empty();
                match last.as_str() {
                    "mod.rs" => {}
                    "lib.rs" | "main.rs" if is_top => {}
                    other => segs.push(other.trim_end_matches(".rs").to_string()),
                }
                let root = ["lib.rs", "main.rs"]
                    .iter()
                    .find_map(|n| self.paths.get(&join(&base, n)).copied());
                return RustCtx { base, segs, root };
            }
        }
        RustCtx {
            base: dir_of(rel).to_string(),
            segs: Vec::new(),
            root: self_idx,
        }
    }

    fn owning_crate_dir(&self, rel: &str) -> Option<&str> {
        let mut dir = dir_of(rel);
        loop {
            if let Some(c) = self.crates.iter().find(|c| c.dir == dir) {
                return Some(&c.dir);
            }
            if dir.is_empty() {
                return None;
            }
            dir = dir_of(dir);
        }
    }

    fn module_file(&self, base: &str, segs: &[String]) -> Option<usize> {
        if segs.is_empty() {
            return ["lib.rs", "main.rs"]
                .iter()
                .find_map(|n| self.paths.get(&join(base, n)).copied());
        }
        let p = segs.join("/");
        self.paths
            .get(&join(base, &format!("{p}.rs")))
            .or_else(|| self.paths.get(&join(base, &format!("{p}/mod.rs"))))
            .copied()
    }

    fn resolve_rust(&self, ctx: &RustCtx, p: &[&str]) -> Option<usize> {
        let first = *p.first()?;
        let (base, prefix, rest): (String, Vec<String>, &[&str]) = match first {
            "crate" => (ctx.base.clone(), Vec::new(), &p[1..]),
            "self" => (ctx.base.clone(), ctx.segs.clone(), &p[1..]),
            "super" => {
                let k = p.iter().take_while(|s| **s == "super").count();
                let mut segs = ctx.segs.clone();
                for _ in 0..k {
                    segs.pop();
                }
                (ctx.base.clone(), segs, &p[k..])
            }
            name => {
                if let Some(c) = self.crates.iter().find(|c| c.name == name) {
                    (join(&c.dir, "src"), Vec::new(), &p[1..])
                } else {
                    // Uniform paths: `mod a; use a::b;`
                    let mut segs = ctx.segs.clone();
                    segs.push(name.to_string());
                    self.module_file(&ctx.base, &segs)?;
                    (ctx.base.clone(), ctx.segs.clone(), p)
                }
            }
        };
        for k in (0..=rest.len()).rev() {
            let mut segs = prefix.clone();
            segs.extend(rest[..k].iter().map(|s| s.to_string()));
            let found = if segs.is_empty() && base == ctx.base {
                ctx.root.or_else(|| self.module_file(&base, &segs))
            } else {
                self.module_file(&base, &segs)
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }

    // -------------------------------------------------------------- Python

    fn resolve_python(&self, from: &str, imp: &RawImport) -> Vec<usize> {
        let mut out = Vec::new();
        let mod_path = imp.spec.replace('.', "/");
        if imp.level > 0 {
            let mut base = dir_of(from).to_string();
            for _ in 1..imp.level {
                base = dir_of(&base).to_string();
            }
            let target = if mod_path.is_empty() {
                base
            } else {
                join(&base, &mod_path)
            };
            out.extend(self.py_exact(&target));
            for n in &imp.names {
                out.extend(self.py_exact(&join(&target, n)));
            }
        } else {
            out.extend(self.stem_lookup(&mod_path, Language::Python, from));
            for n in &imp.names {
                out.extend(self.stem_lookup(&format!("{mod_path}/{n}"), Language::Python, from));
            }
        }
        out
    }

    fn py_exact(&self, target: &str) -> Option<usize> {
        self.paths
            .get(&format!("{target}.py"))
            .or_else(|| self.paths.get(&join(target, "__init__.py")))
            .copied()
    }

    fn stem_lookup(&self, key: &str, lang: Language, from: &str) -> Option<usize> {
        if key.is_empty() {
            return None;
        }
        let cands: Vec<usize> = self
            .stems
            .get(key)?
            .iter()
            .copied()
            .filter(|&i| self.langs[i] == lang)
            .collect();
        match cands.len() {
            0 => None,
            1 => Some(cands[0]),
            _ => {
                let from_dir = dir_of(from);
                let rels: HashMap<usize, &String> = self
                    .paths
                    .iter()
                    .filter(|(_, i)| cands.contains(i))
                    .map(|(p, i)| (*i, p))
                    .collect();
                cands.into_iter().max_by_key(|i| {
                    let p = rels[i];
                    (common_prefix_len(from_dir, dir_of(p)), usize::MAX - p.len())
                })
            }
        }
    }

    // ------------------------------------------------------------- JS / TS

    fn resolve_js(&self, from: &str, spec: &str) -> Vec<usize> {
        let mut roots: Vec<String> = Vec::new();
        if spec.starts_with('.') {
            if let Some(p) = normalize(&join(dir_of(from), spec)) {
                roots.push(p);
            }
        } else if let Some(rest) = spec.strip_prefix("@/").or_else(|| spec.strip_prefix("~/")) {
            roots.push(join("src", rest));
            roots.push(rest.to_string());
        } else if !spec.starts_with('@') && !spec.contains(':') {
            roots.push(spec.to_string());
            roots.push(join("src", spec));
        }
        roots
            .iter()
            .find_map(|r| self.js_candidates(r))
            .into_iter()
            .collect()
    }

    fn js_candidates(&self, base: &str) -> Option<usize> {
        if let Some(&i) = self.paths.get(base) {
            return Some(i);
        }
        if let Some((stem, ext)) = base.rsplit_once('.')
            && matches!(ext, "js" | "jsx" | "mjs" | "cjs")
        {
            for e in JS_EXTS {
                if let Some(&i) = self.paths.get(&format!("{stem}.{e}")) {
                    return Some(i);
                }
            }
        }
        for e in JS_EXTS {
            if let Some(&i) = self.paths.get(&format!("{base}.{e}")) {
                return Some(i);
            }
        }
        for e in JS_EXTS {
            if let Some(&i) = self.paths.get(&format!("{base}/index.{e}")) {
                return Some(i);
            }
        }
        None
    }

    // ------------------------------------------------------------------ Go

    fn resolve_go(&self, spec: &str) -> Vec<usize> {
        for (module, dir) in &self.go_modules {
            let sub = if spec == module {
                ""
            } else if let Some(s) = spec.strip_prefix(&format!("{module}/")) {
                s
            } else {
                continue;
            };
            let target = join(dir, sub);
            return self
                .dirs
                .get(&target)
                .map(|v| {
                    v.iter()
                        .copied()
                        .filter(|&i| self.langs[i] == Language::Go)
                        .filter(|&i| !self.rel_of(i).ends_with("_test.go"))
                        .take(MAX_DIR_IMPORT)
                        .collect()
                })
                .unwrap_or_default();
        }
        Vec::new()
    }

    fn rel_of(&self, idx: usize) -> &str {
        self.paths
            .iter()
            .find(|(_, i)| **i == idx)
            .map(|(p, _)| p.as_str())
            .unwrap_or("")
    }

    // ---------------------------------------------------------------- Java

    fn resolve_java(&self, from: &str, spec: &str) -> Vec<usize> {
        if let Some(pkg) = spec.strip_suffix(".*") {
            let want = pkg.replace('.', "/");
            let mut out = Vec::new();
            for (dir, idxs) in &self.dirs {
                if dir == &want || dir.ends_with(&format!("/{want}")) {
                    out.extend(
                        idxs.iter()
                            .copied()
                            .filter(|&i| self.langs[i] == Language::Java),
                    );
                }
                if out.len() >= MAX_DIR_IMPORT {
                    break;
                }
            }
            out.truncate(MAX_DIR_IMPORT);
            return out;
        }
        let mut parts: Vec<&str> = spec.split('.').collect();
        while !parts.is_empty() {
            if let Some(i) = self.stem_lookup(&parts.join("/"), Language::Java, from) {
                return vec![i];
            }
            parts.pop();
            if parts.len() < 2 {
                break;
            }
        }
        Vec::new()
    }
}

fn parse_cargo(rel: &str, content: &str) -> Option<CrateInfo> {
    let table: toml::Table = toml::from_str(content).ok()?;
    let lib_name = table
        .get("lib")
        .and_then(|l| l.get("name"))
        .and_then(|n| n.as_str());
    let pkg_name = table
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str());
    let name = lib_name.or(pkg_name)?;
    Some(CrateInfo {
        name: name.replace('-', "_"),
        dir: dir_of(rel).to_string(),
    })
}

fn parse_go_mod(content: &str) -> Option<String> {
    content
        .lines()
        .find_map(|l| l.trim().strip_prefix("module "))
        .map(|m| m.trim().trim_matches('"').to_string())
}

fn insert_suffixes(map: &mut HashMap<String, Vec<usize>>, stem: &str, idx: usize) {
    map.entry(stem.to_string()).or_default().push(idx);
    for (pos, _) in stem.match_indices('/') {
        map.entry(stem[pos + 1..].to_string())
            .or_default()
            .push(idx);
    }
}

fn dir_of(rel: &str) -> &str {
    rel.rsplit_once('/').map(|x| x.0).unwrap_or("")
}

fn join(dir: &str, rest: &str) -> String {
    if dir.is_empty() {
        rest.to_string()
    } else if rest.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}/{rest}")
    }
}

fn normalize(path: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            p => out.push(p),
        }
    }
    Some(out.join("/"))
}

fn common_prefix_len(a: &str, b: &str) -> usize {
    a.split('/')
        .zip(b.split('/'))
        .take_while(|(x, y)| x == y)
        .count()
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
            lines: content.lines().count().max(1),
            generated: false,
        }
    }

    fn targets(files: &[SourceFile], from: &str) -> Vec<String> {
        let r = Resolver::new(files);
        let i = files.iter().position(|f| f.rel == from).unwrap();
        let a = analyze(files[i].lang, &files[i].content).unwrap();
        let mut v: Vec<String> = r
            .resolve(i, &files[i], &a)
            .into_iter()
            .map(|j| files[j].rel.clone())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn rust_modules_and_workspace_crates() {
        let files = vec![
            sf(
                "Cargo.toml",
                "[workspace]\nmembers=[\"core\"]\n[package]\nname=\"app\"\n",
            ),
            sf("core/Cargo.toml", "[package]\nname=\"my-core\"\n"),
            sf("core/src/lib.rs", "pub mod store;\n"),
            sf(
                "core/src/store/mod.rs",
                "pub mod disk;\nuse super::helper;\n",
            ),
            sf("core/src/store/disk.rs", "use crate::store::Thing;\n"),
            sf("core/src/helper.rs", ""),
            sf(
                "src/main.rs",
                "mod cli;\nuse my_core::store::disk::Disk;\nuse crate::cli::Args;\n",
            ),
            sf("src/cli.rs", "use super::*;\n"),
        ];
        assert_eq!(
            targets(&files, "src/main.rs"),
            vec!["core/src/store/disk.rs", "src/cli.rs"]
        );
        assert_eq!(
            targets(&files, "core/src/lib.rs"),
            vec!["core/src/store/mod.rs"]
        );
        assert_eq!(
            targets(&files, "core/src/store/mod.rs"),
            vec!["core/src/helper.rs", "core/src/store/disk.rs"]
        );
        assert_eq!(
            targets(&files, "core/src/store/disk.rs"),
            vec!["core/src/store/mod.rs"]
        );
        assert_eq!(targets(&files, "src/cli.rs"), vec!["src/main.rs"]);
    }

    #[test]
    fn typescript_relative_and_alias() {
        let files = vec![
            sf(
                "src/app.ts",
                "import a from './util/a';\nimport b from './b.js';\nimport c from '@/lib/c';\nimport d from 'react';\n",
            ),
            sf("src/util/a.ts", ""),
            sf("src/b.ts", ""),
            sf("src/lib/c/index.tsx", ""),
        ];
        assert_eq!(
            targets(&files, "src/app.ts"),
            vec!["src/b.ts", "src/lib/c/index.tsx", "src/util/a.ts"]
        );
    }

    #[test]
    fn python_absolute_and_relative() {
        let files = vec![
            sf("pkg/__init__.py", ""),
            sf(
                "pkg/main.py",
                "from . import helpers\nfrom .models import User\nimport pkg.util\nimport requests\n",
            ),
            sf("pkg/helpers.py", ""),
            sf("pkg/models.py", ""),
            sf("pkg/util.py", ""),
        ];
        assert_eq!(
            targets(&files, "pkg/main.py"),
            vec![
                "pkg/__init__.py",
                "pkg/helpers.py",
                "pkg/models.py",
                "pkg/util.py"
            ]
        );
    }

    #[test]
    fn go_module_imports() {
        let files = vec![
            sf("go.mod", "module example.com/m\n\ngo 1.22\n"),
            sf(
                "main.go",
                "package main\nimport (\n \"fmt\"\n \"example.com/m/util\"\n)\n",
            ),
            sf("util/a.go", "package util"),
            sf("util/a_test.go", "package util"),
        ];
        assert_eq!(targets(&files, "main.go"), vec!["util/a.go"]);
    }

    #[test]
    fn java_imports() {
        let files = vec![
            sf(
                "src/main/java/com/acme/App.java",
                "import com.acme.model.User;\nimport com.acme.util.*;\nimport static com.acme.Util.helper;\n",
            ),
            sf("src/main/java/com/acme/model/User.java", ""),
            sf("src/main/java/com/acme/util/Strings.java", ""),
            sf("src/main/java/com/acme/Util.java", ""),
        ];
        assert_eq!(
            targets(&files, "src/main/java/com/acme/App.java"),
            vec![
                "src/main/java/com/acme/Util.java",
                "src/main/java/com/acme/model/User.java",
                "src/main/java/com/acme/util/Strings.java"
            ]
        );
    }

    #[test]
    fn normalizes_paths() {
        assert_eq!(normalize("a/b/../c/./d").as_deref(), Some("a/c/d"));
        assert_eq!(normalize("../x"), None);
    }
}
