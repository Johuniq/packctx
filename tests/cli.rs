use std::fs;
use std::path::Path;
use std::process::Command as Proc;

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

use packctx::pack::{Mode, Options, pack};
use packctx::render::Format;
use packctx::tokens::{Tokenizer, TokenizerKind};

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

/// A small but realistic Rust project.
fn fixture() -> TempDir {
    let dir = TempDir::new().unwrap();
    let r = dir.path();
    write(
        r,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    write(
        r,
        "README.md",
        "# demo\nA demo service with sessions and a UI.\n",
    );
    write(r, ".gitignore", "ignored/\n*.log\n");
    write(
        r,
        "src/main.rs",
        "mod auth;\nmod session;\nmod ui;\nfn main() {\n    let s = session::Session::new();\n    auth::refresh_token(&s);\n    ui::draw();\n}\n",
    );
    write(
        r,
        "src/auth.rs",
        "use crate::session::Session;\n\n/// Refresh the OAuth token when it is about to expire.\npub fn refresh_token(s: &Session) -> bool {\n    s.token_expiry() < 60\n}\n\npub fn revoke_token(s: &Session) {\n    let _ = s;\n}\n",
    );
    write(
        r,
        "src/session.rs",
        "pub struct Session { expiry: u64 }\nimpl Session {\n    pub fn new() -> Self { Session { expiry: 0 } }\n    pub fn token_expiry(&self) -> u64 { self.expiry }\n}\n",
    );
    write(
        r,
        "src/ui.rs",
        "pub fn draw() {\n    println!(\"hello\");\n}\n",
    );
    write(r, "src/unrelated.rs", &"pub fn filler() {}\n".repeat(600));
    write(r, "ignored/hidden.rs", "pub fn hidden_by_gitignore() {}\n");
    write(r, "debug.log", "log noise\n");
    write(r, "target/debug/junk.rs", "fn junk() {}\n");
    write(r, "node_modules/pkg/index.js", "module.exports = 1;\n");
    write(r, ".env", "SECRET=supersecretvalue1234567890\n");
    write(
        r,
        "src/settings.rs",
        "pub const KEY: &str = \"x\";\n// api_key = \"abcd1234efgh5678ijkl9012mnop\"\n",
    );
    write(r, "assets/logo.bin", "\u{0}\u{1}\u{2}binary\u{0}");
    dir
}

fn packctx() -> Command {
    Command::cargo_bin("packctx").unwrap()
}

#[test]
fn packs_relevant_files_and_respects_ignores() {
    let dir = fixture();
    let assert = packctx()
        .arg(dir.path())
        .args(["-t", "fix the refresh token expiry", "-b", "20k", "-q"])
        .assert()
        .success();
    let out = String::from_utf8(assert.get_output().stdout.clone()).unwrap();

    assert!(out.contains("### src/auth.rs"), "auth.rs missing:\n{out}");
    assert!(out.contains("refresh_token"));
    assert!(
        out.contains("### src/session.rs"),
        "dependency should be pulled in"
    );
    for forbidden in [
        "hidden_by_gitignore",
        "log noise",
        "fn junk",
        "module.exports",
        "supersecretvalue",
        "logo.bin",
    ] {
        assert!(!out.contains(forbidden), "leaked {forbidden}");
    }
    assert!(
        out.contains("[REDACTED:generic-secret]"),
        "secret not redacted"
    );
    assert!(!out.contains("abcd1234efgh5678ijkl9012mnop"));
    // The task is repeated at the end of the bundle.
    assert!(out.trim_end().ends_with("fix the refresh token expiry"));
}

#[test]
fn budget_is_a_hard_limit_for_every_format() {
    let dir = fixture();
    let tok = Tokenizer::new(TokenizerKind::O200k).unwrap();
    for format in [Format::Markdown, Format::Xml, Format::Plain, Format::Json] {
        for budget in [600, 900, 1_500, 3_000, 10_000, 100_000] {
            let mut o = Options::new(dir.path());
            o.task = Some("refresh token".into());
            o.budget = budget;
            o.format = format;
            let packed = pack(&o).unwrap();
            assert_eq!(tok.count(&packed.text), packed.report.tokens);
            // Tiny budgets can be smaller than the framing text itself; that is
            // flagged by `over_budget` rather than silently ignored.
            if !packed.report.over_budget {
                assert!(
                    packed.report.tokens <= budget,
                    "{format:?} @ {budget}: {}",
                    packed.report.tokens
                );
            } else {
                assert!(packed.report.full + packed.report.outline + packed.report.head == 0);
            }
        }
    }
}

#[test]
fn smaller_budgets_keep_the_most_relevant_file() {
    let dir = fixture();
    let mut o = Options::new(dir.path());
    o.task = Some("refresh token expiry".into());
    o.budget = 1_200;
    let packed = pack(&o).unwrap();
    assert!(packed.text.contains("src/auth.rs"));
    assert!(packed.report.omitted > 0);
}

#[test]
fn map_mode_emits_outlines_only() {
    let dir = fixture();
    let mut o = Options::new(dir.path());
    o.mode = Mode::Map;
    let packed = pack(&o).unwrap();
    assert!(packed.text.contains("## Symbol outlines"));
    assert!(!packed.text.contains("## Files"));
    assert!(
        packed
            .text
            .contains("pub fn refresh_token(s: &Session) -> bool")
    );
    assert!(
        !packed.text.contains("s.token_expiry() < 60"),
        "bodies must be elided"
    );
    assert_eq!(packed.report.full, 0);
}

#[test]
fn json_output_is_valid() {
    let dir = fixture();
    let out = packctx()
        .arg(dir.path())
        .args(["-f", "json", "-q", "-t", "session"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["tokenizer"], "o200k_base");
    assert!(
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "src/session.rs")
    );
}

#[test]
fn include_and_exclude_globs() {
    let dir = fixture();
    let out = packctx()
        .arg(dir.path())
        .args(["-q", "-i", "src/**", "-e", "src/ui.rs", "--no-tree"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("### src/auth.rs"));
    assert!(!out.contains("### src/ui.rs"));
    assert!(!out.contains("README.md"));
}

#[test]
fn focus_pins_files() {
    let dir = fixture();
    let out = packctx()
        .arg(dir.path())
        .args([
            "-q",
            "-F",
            "src/ui.rs",
            "-b",
            "1500",
            "--order",
            "rank",
            "--no-tree",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("hello"),
        "focused file should be packed in full"
    );
}

#[test]
fn output_file_is_not_repacked() {
    let dir = fixture();
    let out = dir.path().join("bundle.md");
    for _ in 0..2 {
        packctx()
            .arg(dir.path())
            .args(["-q", "-o"])
            .arg(&out)
            .assert()
            .success();
    }
    let text = fs::read_to_string(&out).unwrap();
    assert!(!text.contains("### bundle.md"));
}

#[test]
fn diff_mode_prioritises_changed_files() {
    let dir = fixture();
    let r = dir.path();
    let git = |args: &[&str]| {
        let s = Proc::new("git")
            .args([
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(r)
            .output()
            .unwrap();
        assert!(
            s.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&s.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    write(
        r,
        "src/ui.rs",
        "pub fn draw() {\n    println!(\"CHANGED_MARKER\");\n}\n",
    );

    let out = packctx()
        .arg(r)
        .args(["--diff", "-b", "1100", "-q", "--no-tree"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(String::from_utf8(out).unwrap().contains("CHANGED_MARKER"));
}

#[test]
fn stats_command() {
    let dir = fixture();
    let out = packctx()
        .arg("stats")
        .arg(dir.path())
        .arg("--json")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert!(v["total_tokens"].as_u64().unwrap() > 0);
    assert_eq!(v["files"][0]["path"], "src/unrelated.rs");

    packctx()
        .arg("stats")
        .arg(dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Largest files"));
}

#[test]
fn init_writes_config_once() {
    let dir = fixture();
    packctx().arg("init").arg(dir.path()).assert().success();
    assert!(dir.path().join(".packctx.toml").is_file());
    packctx()
        .arg("init")
        .arg(dir.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
    packctx()
        .arg("init")
        .arg(dir.path())
        .arg("--force")
        .assert()
        .success();
    // The generated config must itself be accepted by the packer.
    packctx().arg(dir.path()).arg("-q").assert().success();
}

#[test]
fn config_file_is_applied_and_cli_overrides_it() {
    let dir = fixture();
    write(
        dir.path(),
        ".packctx.toml",
        "format = \"xml\"\nexclude = [\"src/ui.rs\"]\n",
    );
    let out = packctx()
        .arg(dir.path())
        .arg("-q")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8(out).unwrap();
    assert!(out.starts_with("<repository"));
    assert!(!out.contains("path=\"src/ui.rs\""));

    let out = packctx()
        .arg(dir.path())
        .args(["-q", "-f", "plain"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(String::from_utf8(out).unwrap().starts_with("REPOSITORY:"));
}

#[test]
fn errors_are_friendly() {
    packctx()
        .arg("/definitely/not/a/dir")
        .assert()
        .failure()
        .stderr(predicate::str::contains("error:"));
    let dir = fixture();
    packctx()
        .arg(dir.path())
        .args(["-b", "100"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("at least 500"));
    let empty = TempDir::new().unwrap();
    packctx()
        .arg(empty.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("no readable text files"));
}

#[test]
fn completions_generate() {
    packctx()
        .args(["completions", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("packctx"));
}

#[test]
fn task_from_stdin() {
    let dir = fixture();
    let out = packctx()
        .arg(dir.path())
        .args(["--task-file", "-", "-q", "-b", "5k"])
        .write_stdin("revoke the token")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(String::from_utf8(out).unwrap().contains("revoke the token"));
}

#[test]
fn mcp_server_speaks_json_rpc_over_stdio() {
    let dir = fixture();
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.to_string(),
        format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"pack_context","arguments":{{"task":"refresh token expiry","path":{},"budget":4000}}}}}}"#,
            serde_json::to_string(dir.path().to_str().unwrap()).unwrap()
        ),
        r#"not json"#.to_string(),
    ]
    .join("\n");

    let out = packctx()
        .arg("mcp")
        .write_stdin(requests)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let lines: Vec<serde_json::Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).expect("every stdout line must be valid JSON-RPC"))
        .collect();
    // initialize, tools/list, tools/call, parse error: the notification gets no reply.
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "packctx");
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 3);
    assert_eq!(lines[2]["result"]["isError"], false);
    let text = lines[2]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("### src/auth.rs"));
    assert_eq!(lines[3]["error"]["code"], -32700);
}
