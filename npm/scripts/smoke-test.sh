#!/usr/bin/env bash
# Packs the npm packages around a locally built binary, installs them into a fresh
# project exactly like a user would, and checks the launcher, exit codes and MCP mode.
#
#   npm/scripts/smoke-test.sh target/release/packctx
#
# Linux x64 only (it fakes a single-platform release); CI runs it on ubuntu-latest.
set -euo pipefail

BIN=$(realpath "${1:?usage: smoke-test.sh PATH_TO_PACKCTX_BINARY}")
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TARGET=x86_64-unknown-linux-gnu
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/dist/$TARGET"
cp "$BIN" "$WORK/dist/$TARGET/packctx"
node "$ROOT/npm/scripts/prepare-npm.mjs" --version 0.0.1 --bin-dir "$WORK/dist" --out "$WORK/out" --only "$TARGET" >/dev/null

(cd "$WORK/out/cli-linux-x64" && npm pack --silent >/dev/null)
(cd "$WORK/out/packctx" && npm pack --silent >/dev/null)

mkdir "$WORK/proj" && cd "$WORK/proj"
npm init -y >/dev/null
npm install --no-audit --no-fund \
  "$WORK/out/cli-linux-x64/"*.tgz "$WORK/out/packctx/"*.tgz >/dev/null

echo "version:   $(npx --no-install packctx --version)"

# Exit codes must pass through the launcher.
if npx --no-install packctx /definitely/not/a/dir 2>/dev/null; then
  echo "expected a non-zero exit code" >&2
  exit 1
fi

# The MCP server must answer on stdout with nothing but JSON-RPC.
REPLY=$(printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}' \
  | npx --no-install packctx mcp)
node -e 'const m = JSON.parse(process.argv[1]); if (m.result.serverInfo.name !== "packctx") process.exit(1)' "$REPLY"
echo "mcp:       ok"

# Packing a real directory end to end.
mkdir src && printf 'pub fn hello() {}\n' > src/lib.rs
npx --no-install packctx . -q -t hello | grep -q "src/lib.rs"
echo "pack:      ok"
echo "npm launcher smoke test passed"
