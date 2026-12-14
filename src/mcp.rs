//! A minimal Model Context Protocol (MCP) server over stdio.
//!
//! Speaks newline-delimited JSON-RPC 2.0 and exposes three read-only tools so
//! coding agents can fetch ranked repository context on demand:
//! `pack_context`, `repo_map` and `repo_stats`.

use std::io::{self, BufRead, Write};

use anyhow::Result;
use serde_json::{Value, json};

use crate::pack::{Mode, Options, pack};
use crate::render::Format;
use crate::stats::{StatsOptions, format_report, stats};
use crate::tokens::TokenizerKind;

const SUPPORTED_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
const DEFAULT_PACK_BUDGET: usize = 30_000;
const DEFAULT_MAP_BUDGET: usize = 8_000;

/// Run the server until stdin closes.
pub fn serve() -> Result<()> {
    let stdin = io::stdin();
    let mut out = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg),
            Err(e) => Some(error_reply(
                Value::Null,
                -32700,
                &format!("parse error: {e}"),
            )),
        };
        if let Some(r) = reply {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// Handle one JSON-RPC message. Returns `None` for notifications.
pub fn handle(msg: &Value) -> Option<Value> {
    let method = msg.get("method").and_then(Value::as_str)?;
    let id = msg.get("id").cloned();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    // Notifications (no id) never get a response.
    let id = id?;

    let result = match method {
        "initialize" => Ok(initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => Ok(call_tool(&params)),
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, m)) => error_reply(id, code, &m),
    })
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn initialize(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = requested
        .filter(|v| SUPPORTED_VERSIONS.contains(v))
        .unwrap_or("2025-06-18");
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "packctx", "version": env!("CARGO_PKG_VERSION") },
        "instructions": "Call pack_context with a natural-language task to get the most relevant \
    files (full) and signature outlines of the rest, within a token budget. Use repo_map for a cheap \
    overview and repo_stats to see where tokens live."
    })
}

fn tools() -> Value {
    let path = json!({
        "type": "string",
        "description": "Repository root. Defaults to the server's working directory."
    });
    json!([
        {
            "name": "pack_context",
            "description": "Pack the repository into a token-budgeted context bundle ranked for a \
    task: the most relevant files in full, the rest as signature outlines. Respects .gitignore and \
    redacts secrets.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": { "type": "string", "description": "What you are trying to do, in plain language or with identifiers/paths." },
                    "path": path,
                    "budget": { "type": "integer", "minimum": 500, "description": "Token budget (default 30000)." },
                    "format": { "type": "string", "enum": ["markdown", "xml", "plain"], "description": "Output format (default markdown)." },
                    "focus": { "type": "array", "items": { "type": "string" }, "description": "Files or directories to always include first." },
                    "diff": { "type": "boolean", "description": "Prioritise files with uncommitted changes (needs git)." },
                    "include": { "type": "array", "items": { "type": "string" }, "description": "Only include paths matching these globs." },
                    "exclude": { "type": "array", "items": { "type": "string" }, "description": "Exclude paths matching these globs." }
                },
                "required": ["task"]
            },
            "annotations": { "readOnlyHint": true, "idempotentHint": true, "openWorldHint": false }
        },
        {
            "name": "repo_map",
            "description": "Ranked symbol map of the repository: signatures only, no file bodies. \
    A cheap way to orient yourself before asking for specific files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": path,
                    "task": { "type": "string", "description": "Optional task to rank the map for." },
                    "budget": { "type": "integer", "minimum": 500, "description": "Token budget (default 8000)." }
                }
            },
            "annotations": { "readOnlyHint": true, "idempotentHint": true, "openWorldHint": false }
        },
        {
            "name": "repo_stats",
            "description": "Token usage by file, directory and language.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": path,
                    "top": { "type": "integer", "minimum": 1, "description": "Rows per table (default 15)." }
                }
            },
            "annotations": { "readOnlyHint": true, "idempotentHint": true, "openWorldHint": false }
        }
    ])
}

fn call_tool(params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let outcome = match name {
        "pack_context" => run_pack(&args, Mode::Pack),
        "repo_map" => run_pack(&args, Mode::Map),
        "repo_stats" => run_stats(&args),
        other => Err(anyhow::anyhow!("unknown tool: {other}")),
    };
    match outcome {
        Ok(text) => json!({ "content": [{ "type": "text", "text": text }], "isError": false }),
        Err(e) => {
            json!({ "content": [{ "type": "text", "text": format!("error: {e:#}") }], "isError": true })
        }
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

fn strings(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn int_arg(args: &Value, key: &str) -> Option<usize> {
    args.get(key).and_then(Value::as_u64).map(|n| n as usize)
}

fn run_pack(args: &Value, mode: Mode) -> Result<String> {
    let mut o = Options::new(str_arg(args, "path").unwrap_or("."));
    o.mode = mode;
    o.task = str_arg(args, "task").map(String::from);
    if mode == Mode::Pack && o.task.is_none() {
        anyhow::bail!("`task` is required");
    }
    o.budget = int_arg(args, "budget").unwrap_or(if mode == Mode::Map {
        DEFAULT_MAP_BUDGET
    } else {
        DEFAULT_PACK_BUDGET
    });
    anyhow::ensure!(o.budget >= 500, "`budget` must be at least 500 tokens");
    o.format = match str_arg(args, "format") {
        None | Some("markdown") => Format::Markdown,
        Some("xml") => Format::Xml,
        Some("plain") => Format::Plain,
        Some(other) => anyhow::bail!("unsupported format: {other}"),
    };
    o.focus = strings(args, "focus");
    o.include = strings(args, "include");
    o.exclude = strings(args, "exclude");
    o.diff = args.get("diff").and_then(Value::as_bool).unwrap_or(false);
    Ok(pack(&o)?.text)
}

fn run_stats(args: &Value) -> Result<String> {
    let report = stats(&StatsOptions {
        root: str_arg(args, "path").unwrap_or(".").into(),
        include: Vec::new(),
        exclude: Vec::new(),
        max_file_size: crate::pack::DEFAULT_MAX_FILE_SIZE,
        tokenizer: TokenizerKind::O200k,
    })?;
    Ok(format_report(&report, int_arg(args, "top").unwrap_or(15)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(method: &str, params: Value) -> Value {
        handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).unwrap()
    }

    #[test]
    fn initialize_negotiates_version() {
        let r = call("initialize", json!({ "protocolVersion": "2025-03-26" }));
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(r["result"]["serverInfo"]["name"], "packctx");
        let r = call("initialize", json!({ "protocolVersion": "1999-01-01" }));
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    }

    #[test]
    fn notifications_get_no_reply() {
        assert!(
            handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none()
        );
    }

    #[test]
    fn lists_tools() {
        let r = call("tools/list", Value::Null);
        let names: Vec<_> = r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["pack_context", "repo_map", "repo_stats"]);
    }

    #[test]
    fn unknown_method_is_an_error() {
        let r = call("nope", Value::Null);
        assert_eq!(r["error"]["code"], -32601);
    }

    #[test]
    fn tool_errors_are_reported_in_band() {
        let r = call(
            "tools/call",
            json!({ "name": "pack_context", "arguments": {} }),
        );
        assert_eq!(r["result"]["isError"], true);
        let r = call(
            "tools/call",
            json!({ "name": "pack_context", "arguments": { "task": "x", "path": "/no/such/dir" } }),
        );
        assert_eq!(r["result"]["isError"], true);
        let r = call("tools/call", json!({ "name": "wat", "arguments": {} }));
        assert_eq!(r["result"]["isError"], true);
    }
}
