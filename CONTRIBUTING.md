# Contributing to packctx

Thanks for helping! Bug reports, feature ideas and pull requests are all welcome.

## Development setup

```sh
git clone https://github.com/johuniq/packctx && cd packctx
cargo build
cargo test
```

Requires Rust 1.90 or newer and a C compiler (tree-sitter grammars are compiled from C).

Before opening a PR, please run:

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

## npm packaging

`npm/packctx` is a small launcher; `npm/scripts/prepare-npm.mjs` turns compiled binaries into one
package per platform plus the launcher (see the `publish-npm` job in `.github/workflows/release.yml`).
To test locally after `cargo build --release`:

```sh
npm/scripts/smoke-test.sh target/release/packctx
```

## Project layout

| Module        | Responsibility                                                          |
|---------------|-------------------------------------------------------------------------|
| `walk`        | gitignore-aware discovery, binary/minified/sensitive file filtering     |
| `symbols`     | tree-sitter parsing: symbols, signatures and raw imports                |
| `resolve`     | maps raw imports to files in the repo (per language)                    |
| `graph`       | dependency/reference graph and personalised PageRank                    |
| `relevance`   | BM25 task relevance and explicit path mentions                          |
| `rank`        | combines relevance, centrality, recency and path priors                 |
| `budget`      | tier planner (full / head / outline) under a token budget               |
| `render`      | Markdown / XML / plain / JSON output                                    |
| `pack`        | the end-to-end pipeline and its report                                  |
| `mcp`         | stdio MCP server exposing the pipeline as agent tools                   |

## Adding a language

1. Add the grammar crate to `Cargo.toml` and a variant to `lang::Language`.
2. Implement a `visit_<lang>` walker in `symbols.rs` (symbols + raw imports) with unit tests.
3. Add import resolution in `resolve.rs` with a test.
4. Mention it in the README.

## Commit messages (Conventional Commits)

Releases are automated by [release-please](https://github.com/googleapis/release-please): the next
version and the changelog are derived from commit messages on `main`.

| Prefix | Effect |
|--------|--------|
| `fix: ...` | patch release |
| `feat: ...` | minor release |
| `feat!: ...` or a `BREAKING CHANGE:` footer | major release (while `0.x`, a minor bump) |
| `docs:`, `chore:`, `refactor:`, `test:`, `ci:` | no release on their own |

Squash-merge PRs with a conventional title, e.g. `feat(rank): boost files named in the task`.

## Guidelines

- Keep the binary fast and dependency-light; avoid network access at runtime.
- Every behaviour change needs a test. The budget guarantee (`tokens <= budget`) must never regress.
- Be conservative when resolving imports: an unresolved import is better than a wrong edge.
