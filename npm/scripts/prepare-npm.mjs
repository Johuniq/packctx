#!/usr/bin/env node
// Builds the publishable npm packages from compiled binaries.
//
//   node npm/scripts/prepare-npm.mjs --version 0.1.0 --bin-dir dist --out npm/dist [--scope @packctx] [--only <rust-target>,...]
//
// Expects <bin-dir>/<rust-target>/packctx[.exe] for every target. Produces one package per platform
// (<scope>/cli-<os>-<cpu>) plus the `packctx` launcher package whose optionalDependencies point at them.
// Prints the directories in publish order (platform packages first, launcher last).

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "..", "..");

export const TARGETS = {
  "x86_64-unknown-linux-gnu": { key: "linux-x64", os: "linux", cpu: "x64", libc: "glibc", exe: "packctx" },
  "aarch64-unknown-linux-gnu": { key: "linux-arm64", os: "linux", cpu: "arm64", libc: "glibc", exe: "packctx" },
  "x86_64-apple-darwin": { key: "darwin-x64", os: "darwin", cpu: "x64", exe: "packctx" },
  "aarch64-apple-darwin": { key: "darwin-arm64", os: "darwin", cpu: "arm64", exe: "packctx" },
  "x86_64-pc-windows-msvc": { key: "win32-x64", os: "win32", cpu: "x64", exe: "packctx.exe" },
};

function parseArgs(argv) {
  const args = {};
  for (let i = 0; i < argv.length; i += 2) {
    const flag = argv[i];
    if (!flag?.startsWith("--") || argv[i + 1] === undefined) {
      throw new Error(`bad arguments near '${flag}'`);
    }
    args[flag.slice(2)] = argv[i + 1];
  }
  return args;
}

function writeJson(file, value) {
  fs.writeFileSync(file, JSON.stringify(value, null, 2) + "\n");
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const version = args.version;
  if (!version || !/^\d+\.\d+\.\d+([-+].+)?$/.test(version)) {
    throw new Error("--version X.Y.Z is required");
  }
  const binDir = path.resolve(args["bin-dir"] ?? "dist");
  const outDir = path.resolve(args.out ?? path.join(repoRoot, "npm", "dist"));
  const scope = args.scope ?? "@packctx";
  if (!/^@[a-z0-9][a-z0-9-_.]*$/.test(scope)) throw new Error(`invalid npm scope '${scope}'`);
  const only = args.only ? new Set(args.only.split(",")) : null;

  const main = JSON.parse(fs.readFileSync(path.join(repoRoot, "npm", "packctx", "package.json"), "utf8"));
  fs.rmSync(outDir, { recursive: true, force: true });
  fs.mkdirSync(outDir, { recursive: true });

  const published = [];
  const optionalDependencies = {};
  for (const [target, info] of Object.entries(TARGETS)) {
    if (only && !only.has(target)) continue;
    const src = path.join(binDir, target, info.exe);
    if (!fs.existsSync(src)) {
      throw new Error(`missing binary for ${target}: expected ${src}`);
    }
    const name = `${scope}/cli-${info.key}`;
    const dir = path.join(outDir, `cli-${info.key}`);
    fs.mkdirSync(path.join(dir, "bin"), { recursive: true });
    fs.copyFileSync(src, path.join(dir, "bin", info.exe));
    fs.chmodSync(path.join(dir, "bin", info.exe), 0o755);
    for (const f of ["LICENSE-MIT", "LICENSE-APACHE"]) {
      fs.copyFileSync(path.join(repoRoot, f), path.join(dir, f));
    }
    const pkg = {
      name,
      version,
      description: `packctx prebuilt binary for ${info.os} ${info.cpu}`,
      os: [info.os],
      cpu: [info.cpu],
      ...(info.libc ? { libc: [info.libc] } : {}),
      files: ["bin", "LICENSE-MIT", "LICENSE-APACHE"],
      license: main.license,
      repository: main.repository,
      homepage: main.homepage,
      publishConfig: { access: "public" },
    };
    writeJson(path.join(dir, "package.json"), pkg);
    fs.writeFileSync(
      path.join(dir, "README.md"),
      `# ${name}\n\nPrebuilt \`packctx\` binary for ${info.os} ${info.cpu}. Do not install directly: use [\`packctx\`](https://www.npmjs.com/package/packctx).\n`,
    );
    optionalDependencies[name] = version;
    published.push(dir);
  }
  if (published.length === 0) throw new Error("no targets selected");

  const mainDir = path.join(outDir, "packctx");
  fs.mkdirSync(path.join(mainDir, "bin"), { recursive: true });
  fs.copyFileSync(path.join(repoRoot, "npm", "packctx", "bin", "packctx.js"), path.join(mainDir, "bin", "packctx.js"));
  fs.chmodSync(path.join(mainDir, "bin", "packctx.js"), 0o755);
  for (const f of ["README.md", "LICENSE-MIT", "LICENSE-APACHE"]) {
    fs.copyFileSync(path.join(repoRoot, f), path.join(mainDir, f));
  }
  writeJson(path.join(mainDir, "package.json"), { ...main, version, optionalDependencies });
  published.push(mainDir);

  for (const dir of published) console.log(dir);
}

try {
  main();
} catch (err) {
  console.error(`prepare-npm: ${err.message}`);
  process.exit(1);
}
