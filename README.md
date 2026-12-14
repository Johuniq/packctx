# packctx

**Pack a repository into a token-budgeted, task-ranked context bundle for LLMs.**

`packctx` walks your repo (respecting `.gitignore`), figures out which files matter for *your task*,
and emits a bundle that fits a hard token budget: the most relevant files in full, everything else as
compact signature outlines. It is a single, fast, dependency-free binary written in Rust.

```console
$ packctx -t "how does request context get pushed and popped" -b 30k -o context.md
packctx · flask
  task     how does request context get pushed and popped
  scanned  222 files (skipped 10: 5 binary, 4 empty, 1 sensitive)
  packed   16 full · 7 outline · 199 omitted
  tokens   28,509 / 30,000 (o200k_base) · redacted 3 · 221 ms
  wrote    context.md
```

## Quick start

```sh
cd your-project
packctx -t "describe what you want to do" -b 60k | pbcopy     # paste into your LLM
```

`pbcopy` is macOS; use `xclip -selection clipboard` or `wl-copy` on Linux, `clip` on Windows, or
write a file with `-o context.md`.

## Why packctx?

Dumping a whole repo into a prompt wastes tokens and buries the signal. Concatenating "the files you
think matter" does not scale. packctx ranks files the way a new teammate would: *what does the task
mention, what does that code depend on, and what depends on it?*

- **Task-aware**: BM25 over paths, symbol names and contents (camelCase / snake_case aware), plus
  explicit file mentions in your task text.
- **Graph-aware**: tree-sitter imports + identifier references build a dependency graph; personalised
  PageRank pulls in the files your task's files rely on, and the callers that rely on them.
- **Budget-exact**: the output is rendered, tokenised and verified. It never exceeds `--budget`.
- **Three tiers**: *full* files, *head* (first N lines of big docs/configs), and *outlines*
  (signatures without bodies, with line numbers) so the model still sees the whole API surface.
- **Git-aware**: recently changed files get a boost; `--diff` focuses on your uncommitted work.
- **Safe by default**: skips `.env`, keys and lockfiles; redacts common secret patterns.
- **Fast**: parallel parsing and tokenising; a 5,000-file Django checkout packs in a few seconds.
- **Agent-ready**: `npx packctx`, plus a built-in MCP server (`packctx mcp`) for Claude Code, Cursor and friends.

## Install

**macOS, and Linux with Homebrew**

```sh
brew install johuniq/tap/packctx
```

**Windows, with winget**

```powershell
winget install johuniq.packctx
```

**Linux, macOS, WSL, or Git Bash on Windows, with the install script**

```sh
curl -fsSL https://raw.githubusercontent.com/johuniq/packctx/main/install.sh | sh
```

**Windows, with PowerShell**

```powershell
irm https://raw.githubusercontent.com/johuniq/packctx/main/install.ps1 | iex
```

**Node.js** (no Rust needed): `npx packctx` or `npm install -g packctx`

**Rust**: `cargo install packctx` or `cargo binstall packctx`

**Debian / Ubuntu and Fedora / RHEL**

```sh
curl -fsSLO https://github.com/johuniq/packctx/releases/latest/download/packctx_amd64.deb && sudo dpkg -i packctx_amd64.deb
curl -fsSLO https://github.com/johuniq/packctx/releases/latest/download/packctx.x86_64.rpm && sudo rpm -i packctx.x86_64.rpm
```

(`arm64` / `aarch64` builds are published too.) Check it worked: `packctx --version`.

Every release ships static Linux binaries (x86_64, aarch64), macOS (Intel, Apple Silicon) and Windows
builds, plus `.deb`, `.rpm` and a `checksums.txt`. The installers verify SHA-256 sums before installing.
Pin a version with `PACKCTX_VERSION=v0.1.0`. Updating, uninstalling, mirrors and troubleshooting:
**[INSTALL.md](INSTALL.md)**.

Shell completions: `packctx completions bash|zsh|fish|powershell|elvish`.

## Usage

```sh
packctx                                   # whole-repo overview, 100k token budget, stdout
packctx -t "fix the token refresh bug"    # rank for a task
packctx -t "add rate limiting" -b 60k -f xml -o context.xml
packctx -t "..." | pbcopy                 # straight to the clipboard (macOS; use xclip/wl-copy on Linux)
packctx --diff -b 40k                     # prioritise files you are changing right now
packctx -F src/auth -t "harden login"     # pin a directory or file
packctx map -b 8k                         # ranked repo map: signatures only
packctx stats --top 25                    # where do the tokens live?
packctx init                              # write a starter .packctx.toml
```

Pipe a task in from anywhere: `gh issue view 123 | packctx --task-file - -b 80k`.

### Options

| Flag | Meaning |
|------|---------|
| `-t, --task TEXT` / `--task-file FILE` | What you are doing; drives relevance (`-` reads stdin) |
| `-b, --budget TOKENS` | Hard limit for the whole bundle: `50000`, `50k`, `1.5m` (default `100k`) |
| `-f, --format` | `markdown` (default), `xml`, `plain`, `json` |
| `-o, --output FILE` | Write to a file (never re-packed on the next run) |
| `-F, --focus PATH` | Always rank this file/dir first (repeatable) |
| `--diff` | Boost files with uncommitted changes (needs git) |
| `-i, --include GLOB` / `-e, --exclude GLOB` | Extra filters, gitignore syntax (repeatable) |
| `--tokenizer` | `o200k` (default), `cl100k`, `approx` (fastest) |
| `--full-ratio R` | Share of budget for full files (default `0.8`) |
| `--max-file-tokens N` | Cap per file (default 40% of the usable budget) |
| `--max-file-size BYTES` | Skip bigger files (default `1m`) |
| `--order path\|rank` | File order inside the bundle |
| `--no-symbols` / `--no-redact` / `--no-git` / `--no-tree` / `--no-line-numbers` | Turn features off |
| `--explain` | Print the per-file ranking breakdown to stderr |
| `-q, --quiet` | No summary on stderr |

Run `packctx --help` for the full list.

### Configuration

`packctx init` writes a documented `.packctx.toml`. CLI flags override it. Add a `.packctxignore`
(gitignore syntax) to exclude files only for packctx.

## Use it from AI agents (MCP)

`packctx mcp` runs a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio, so
coding agents can ask for ranked context themselves instead of crawling files one by one.

```sh
# Claude Code
claude mcp add packctx -- npx -y packctx mcp
```

Claude Desktop, Cursor, Windsurf and most other MCP clients take this JSON (`mcpServers`):

```json
{
  "mcpServers": {
    "packctx": { "command": "npx", "args": ["-y", "packctx", "mcp"] }
  }
}
```

VS Code (`.vscode/mcp.json`) uses `"servers": { "packctx": { "type": "stdio", "command": "npx", "args": ["-y", "packctx", "mcp"] } }`,
and Codex CLI uses `[mcp_servers.packctx]` with `command = "npx"` and `args = ["-y", "packctx", "mcp"]` in `~/.codex/config.toml`.

The server exposes three read-only tools. It works on the directory it was started in, or on the
`path` argument.

| Tool | What it does |
|------|--------------|
| `pack_context` | `task` (required), `budget` (default 30k), `format`, `focus`, `diff`, `include`, `exclude`: the ranked bundle |
| `repo_map` | `task`, `budget` (default 8k): signatures only, a cheap overview before reading files |
| `repo_stats` | where the tokens live, by file, directory and language |

Tell your agent when to use it, for example in `CLAUDE.md` / `AGENTS.md`:

```markdown
Before exploring an unfamiliar area of this repo, call the packctx `pack_context` tool with a short
description of the task (budget 20-40k). Use `repo_map` for a quick overview. Read individual files
only for what the bundle shows as an outline.
```

Agents that only have a shell can run the CLI instead: `npx packctx -t "<goal>" -b 30k -q`.

## How it works

```
walk (.gitignore, .packctxignore, defaults)
  -> filter (binary, minified, oversized, secrets files) -> redact secrets
  -> parse with tree-sitter -> symbols + imports
  -> resolve imports to files  +  identifier-reference edges
  -> rank = BM25(task) + 0.6 * personalised PageRank + 0.15 * git recency + path priors
  -> plan tiers under the budget -> render -> count tokens -> trim until it fits
```

**Ranking.** For a task, each file gets a BM25 score over its path (weight 4x), symbol names (3x)
and body. Files named in the task (`src/auth.rs`, `README.md`) and `--focus` paths are pinned.
Personalised PageRank then spreads relevance across the import/reference graph (dependencies at full
weight, dependents at 40%). Without a task, plain PageRank gives a "most central files" overview.
Path priors lift READMEs, manifests and entry points, and demote tests, fixtures, vendored and
generated code.

**Budgeting.** Files are taken best-first: full contents up to `--full-ratio` of the usable budget,
outlines for the rest, head views for big high-ranked files without symbols (docs, configs), then
leftover budget upgrades outlines to full files. Oversized outlines degrade gracefully (collapsed
signatures, then a prefix with a "+N more symbols" note). The rendered bundle is tokenised and
lowest-ranked entries are dropped until it fits.

**Languages with outlines and import graphs:** Rust (Cargo workspaces, `mod`/`use`), Python
(absolute + relative imports), JavaScript / TypeScript / TSX (relative, `@/` and `~/` aliases,
`require`), Go (`go.mod` modules), Java (packages, wildcard and static imports). All other text
files are still ranked (BM25, git, priors) and packed.

## Output formats

- **markdown**: sections for tree, outlines, files; the task is repeated at the end.
- **xml**: `<repository><symbol_outlines>...<files>...<task>`; handy for Claude-style prompts.
- **plain**: banner-separated text. **json**: machine-readable, includes per-file tokens and scores.

## Library

```rust
use packctx::{Options, pack};

let mut opts = Options::new(".");
opts.task = Some("fix the refresh token bug".into());
opts.budget = 50_000;
let packed = pack(&opts)?;
println!("{}", packed.text);
eprintln!("{} / {} tokens", packed.report.tokens, packed.report.budget);
# Ok::<(), anyhow::Error>(())
```

## Performance

Measured on a **single-vCPU** sandbox, release build, exact `o200k_base` tokenising, shallow clones:

| Repo | Files scanned | Time |
|------|--------------:|-----:|
| ripgrep | 220 | ~0.5 s |
| cargo | 2,153 | ~1.8 s |
| django | 5,045 | ~3.6 s |

Work is parallelised with rayon, so multi-core machines are faster. `--tokenizer approx` skips the
BPE tables. `packctx stats` and `--no-symbols` are the cheapest modes.

## Notes and limits

- Token counts use OpenAI BPE tables (`o200k_base` / `cl100k_base`). They are a close proxy for
  other models but not exact; leave headroom if you are near a context limit.
- Import resolution is heuristic and conservative; unresolved imports are ignored rather than guessed.
  TypeScript `paths` from `tsconfig.json` are not read yet.
- Secret redaction is best effort. Review bundles before sharing them.
- Binary, minified, oversized, `.env`, key and lock files are skipped by default.

## Roadmap

C/C++, Ruby, PHP and C# grammars; MCP resources and prompts; `tsconfig` path aliases; doc-comment summaries in outlines;
incremental cache for very large monorepos.

## Contributing and releases

See [CONTRIBUTING.md](CONTRIBUTING.md). Maintainers: [docs/RELEASING.md](docs/RELEASING.md).

## License

Copyright 2026 Johuniq Labs. Dual-licensed under [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), at your option.
