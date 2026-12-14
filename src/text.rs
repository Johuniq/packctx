//! Small text utilities shared by ranking and graph construction.

/// Iterate identifier-like tokens (`[A-Za-z_][A-Za-z0-9_]*`, plus any non-ASCII
/// bytes so Unicode identifiers survive intact).
pub fn idents(s: &str) -> impl Iterator<Item = &str> {
    let bytes = s.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < bytes.len() && !is_start(bytes[i]) {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let start = i;
        while i < bytes.len() && is_continue(bytes[i]) {
            i += 1;
        }
        Some(&s[start..i])
    })
}

fn is_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Split an identifier into lowercase subwords on `_`, `-`, case changes and
/// acronym boundaries: `HTTPServerError` -> `http`, `server`, `error`.
pub fn subwords(ident: &str) -> Vec<String> {
    let chars: Vec<char> = ident.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' || c == '-' || c == '.' || c == '/' {
            flush(&mut cur, &mut out);
            continue;
        }
        if !cur.is_empty() && c.is_uppercase() {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                flush(&mut cur, &mut out);
            }
        }
        cur.push(c);
    }
    flush(&mut cur, &mut out);
    out
}

fn flush(cur: &mut String, out: &mut Vec<String>) {
    if !cur.is_empty() {
        out.push(cur.to_lowercase());
        cur.clear();
    }
}

/// Very light normalisation so `handlers` and `handler` match.
pub fn norm_term(t: &str) -> String {
    let t = t.to_lowercase();
    if t.len() > 3 && t.ends_with('s') && !t.ends_with("ss") {
        t[..t.len() - 1].to_string()
    } else {
        t
    }
}

pub const STOPWORDS: &[&str] = &[
    "a",
    "an",
    "the",
    "and",
    "or",
    "of",
    "to",
    "in",
    "on",
    "for",
    "with",
    "from",
    "by",
    "at",
    "as",
    "is",
    "are",
    "be",
    "it",
    "this",
    "that",
    "these",
    "those",
    "how",
    "what",
    "why",
    "where",
    "when",
    "which",
    "who",
    "do",
    "does",
    "can",
    "should",
    "would",
    "could",
    "i",
    "we",
    "you",
    "my",
    "our",
    "your",
    "me",
    "not",
    "no",
    "if",
    "so",
    "but",
    "all",
    "any",
    "some",
    "into",
    "use",
    "using",
    "make",
    "add",
    "fix",
    "update",
    "change",
    "implement",
    "new",
    "want",
    "need",
    "please",
    "get",
    "set",
    "has",
    "have",
    "was",
    "were",
    "will",
    "also",
    "than",
    "then",
    "there",
];

pub fn is_stopword(t: &str) -> bool {
    STOPWORDS.contains(&t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_subwords() {
        assert_eq!(subwords("HTTPServerError"), vec!["http", "server", "error"]);
        assert_eq!(subwords("snake_case_name"), vec!["snake", "case", "name"]);
        assert_eq!(subwords("camelCase2x"), vec!["camel", "case2x"]);
        assert_eq!(
            subwords("src/auth/mod.rs"),
            vec!["src", "auth", "mod", "rs"]
        );
    }

    #[test]
    fn scans_idents() {
        let v: Vec<_> = idents("fn foo_bar(x: i32) -> Baz { 12 }").collect();
        assert_eq!(v, vec!["fn", "foo_bar", "x", "i32", "Baz"]);
    }

    #[test]
    fn normalises_plurals() {
        assert_eq!(norm_term("Handlers"), "handler");
        assert_eq!(norm_term("class"), "class");
        assert_eq!(norm_term("ids"), "ids");
    }
}
