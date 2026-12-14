#!/usr/bin/env node
"use strict";

// Thin launcher: finds the prebuilt native binary that npm installed for this
// platform (via optionalDependencies) and runs it with stdio passed through.
// That makes `npx packctx ...` and `npx -y packctx mcp` work with no Rust toolchain.

const { spawn } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

function fail(message) {
  process.stderr.write(`packctx: ${message}\n`);
  process.exit(1);
}

function platformPackage() {
  const key = `${process.platform}-${process.arch}`;
  const optional = Object.keys(require("../package.json").optionalDependencies || {});
  const name = optional.find((n) => n.endsWith(`-${key}`));
  if (!name) {
    fail(
      `no prebuilt binary for ${key}. Install from source instead:\n` +
        "  cargo install packctx   (https://github.com/johuniq/packctx)",
    );
  }
  return name;
}

function binaryPath() {
  if (process.env.PACKCTX_BINARY) return process.env.PACKCTX_BINARY;
  const name = platformPackage();
  const exe = process.platform === "win32" ? "packctx.exe" : "packctx";
  try {
    const pkgJson = require.resolve(`${name}/package.json`);
    return path.join(path.dirname(pkgJson), "bin", exe);
  } catch {
    fail(
      `the platform package ${name} is not installed.\n` +
        "This usually means optional dependencies were skipped (npm --no-optional / --omit=optional).\n" +
        "Reinstall without that flag, or set PACKCTX_BINARY to a packctx executable.",
    );
  }
}

const bin = binaryPath();
if (process.platform !== "win32") {
  try {
    fs.chmodSync(bin, 0o755);
  } catch {
    // Read-only install location: the file is probably already executable.
  }
}

const child = spawn(bin, process.argv.slice(2), { stdio: "inherit", windowsHide: true });
child.on("error", (err) => fail(`could not start ${bin}: ${err.message}`));

// Forward termination signals so `mcp` (a long-running stdio server) shuts down cleanly.
for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(sig, () => child.kill(sig));
}
child.on("exit", (code, signal) => {
  if (signal) process.exit(128 + (os.constants.signals[signal] || 1));
  process.exit(code === null ? 1 : code);
});
