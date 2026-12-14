//! Best-effort secret redaction. This is a safety net, not a guarantee:
//! review bundles before sending them anywhere you do not trust.

use regex::{Captures, Regex, RegexSet};

struct Rule {
    kind: &'static str,
    re: Regex,
    /// When set, only capture group 3 is replaced (generic key/value rule).
    generic: bool,
}

pub struct Redactor {
    set: RegexSet,
    rules: Vec<Rule>,
}

const PATTERNS: &[(&str, &str, bool)] = &[
    (
        "private-key",
        r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----[\s\S]*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----",
        false,
    ),
    ("aws-access-key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", false),
    ("github-token", r"\bgh[pousr]_[A-Za-z0-9]{36,}\b", false),
    ("github-token", r"\bgithub_pat_[A-Za-z0-9_]{50,}\b", false),
    ("slack-token", r"\bxox[abprs]-[A-Za-z0-9-]{10,}\b", false),
    ("google-api-key", r"\bAIza[0-9A-Za-z_\-]{35}\b", false),
    (
        "stripe-key",
        r"\b[sr]k_(?:live|test)_[0-9a-zA-Z]{20,}\b",
        false,
    ),
    (
        "llm-api-key",
        r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_\-]{32,}\b",
        false,
    ),
    (
        "jwt",
        r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\b",
        false,
    ),
    (
        "generic-secret",
        r#"(?i)\b((?:api[_-]?key|secret|token|passw(?:or)?d|auth[_-]?token|access[_-]?key|private[_-]?key|client[_-]?secret)[A-Za-z0-9_\-]*\s*[:=]\s*)(["'])([A-Za-z0-9_\-+/=.]{16,})(["'])"#,
        true,
    ),
];

const PLACEHOLDER_HINTS: &[&str] = &[
    "example",
    "your",
    "xxxx",
    "placeholder",
    "changeme",
    "replace",
    "dummy",
    "sample",
    "fake",
    "test",
    "<",
    "todo",
];

impl Default for Redactor {
    fn default() -> Self {
        Self::new()
    }
}

impl Redactor {
    pub fn new() -> Self {
        let set = RegexSet::new(PATTERNS.iter().map(|p| p.1)).expect("valid redaction patterns");
        let rules = PATTERNS
            .iter()
            .map(|(kind, re, generic)| Rule {
                kind,
                re: Regex::new(re).expect("valid redaction pattern"),
                generic: *generic,
            })
            .collect();
        Self { set, rules }
    }

    /// Returns the redacted text and the number of replacements made.
    pub fn redact(&self, text: &str) -> (String, usize) {
        let hits = self.set.matches(text);
        if !hits.matched_any() {
            return (text.to_string(), 0);
        }
        let mut out = text.to_string();
        let mut count = 0usize;
        for idx in hits.iter() {
            let rule = &self.rules[idx];
            let kind = rule.kind;
            if rule.generic {
                out = rule
                    .re
                    .replace_all(&out, |c: &Captures| {
                        let value = c[3].to_ascii_lowercase();
                        if PLACEHOLDER_HINTS.iter().any(|h| value.contains(h)) {
                            return c[0].to_string();
                        }
                        count += 1;
                        format!("{}{}[REDACTED:{kind}]{}", &c[1], &c[2], &c[4])
                    })
                    .into_owned();
            } else {
                out = rule
                    .re
                    .replace_all(&out, |_: &Captures| {
                        count += 1;
                        format!("[REDACTED:{kind}]")
                    })
                    .into_owned();
            }
        }
        (out, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_known_tokens() {
        let r = Redactor::new();
        let (out, n) =
            r.redact("key = AKIAABCDEFGHIJKLMNOP and ghp_abcdefghijklmnopqrstuvwxyz0123456789");
        assert_eq!(n, 2);
        assert!(out.contains("[REDACTED:aws-access-key]"));
        assert!(out.contains("[REDACTED:github-token]"));
    }

    #[test]
    fn redacts_generic_assignments_but_not_placeholders() {
        let r = Redactor::new();
        let (out, n) = r.redact(r#"api_key = "a1b2c3d4e5f6g7h8i9j0k1""#);
        assert_eq!(n, 1);
        assert!(out.contains("[REDACTED:generic-secret]"));
        let (out, n) = r.redact(r#"api_key = "YOUR_API_KEY_GOES_HERE_1234""#);
        assert_eq!(n, 0);
        assert!(out.contains("YOUR_API_KEY"));
    }

    #[test]
    fn redacts_private_key_blocks() {
        let r = Redactor::new();
        let (out, n) =
            r.redact("-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----");
        assert_eq!(n, 1);
        assert_eq!(out, "[REDACTED:private-key]");
    }

    #[test]
    fn leaves_clean_text_alone() {
        let r = Redactor::new();
        let (out, n) = r.redact("fn main() { println!(\"hi\"); }");
        assert_eq!(n, 0);
        assert_eq!(out, "fn main() { println!(\"hi\"); }");
    }
}
