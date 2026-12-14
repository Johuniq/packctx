# Releasing packctx

Releases are driven by [Conventional Commits](https://www.conventionalcommits.org/) and
[release-please](https://github.com/googleapis/release-please), then built and published by GitHub Actions.

```
commits land on main  ->  release-please opens/updates a "Release PR" (version bump + changelog)
merge the Release PR  ->  tag vX.Y.Z + GitHub release
                      ->  release.yml builds 7 targets, .deb/.rpm, checksums.txt and uploads them
                      ->  publishes: crates.io, npm, Homebrew tap, winget
```

You never edit the version by hand: merging the Release PR does it.

## One-time setup

1. **Create the repositories**: `johuniq/packctx` (this project, branch `main`) and an empty
   `johuniq/homebrew-tap` with a `Formula/` directory (so `brew install johuniq/tap/packctx` works).
2. **Re-check the name** is free on both registries right before the first release (`packctx` was free
   on 2026-12-14): `curl -s -o /dev/null -w '%{http_code}' https://crates.io/api/v1/crates/packctx` and
   `https://registry.npmjs.org/packctx` (404 = free).
3. **Repository settings**: Settings -> Actions -> General -> Workflow permissions: *Read and write*,
   and tick **Allow GitHub Actions to create and approve pull requests** (release-please needs it).
4. **Secrets** (Settings -> Secrets and variables -> Actions):

   | Secret | What | Used for |
   |--------|------|----------|
   | `CARGO_REGISTRY_TOKEN` | crates.io API token (publish-new, publish-update) | `cargo publish` |
   | `NPM_TOKEN` | npm automation token | npm packages (needs an npm org you own; scope is set in `npm/scripts/prepare-npm.mjs`, default `@packctx`) |
   | `HOMEBREW_TAP_TOKEN` | fine-grained PAT, *Contents: read & write* on `johuniq/homebrew-tap` | pushing `Formula/packctx.rb` |
   | `WINGET_TOKEN` | classic PAT with `public_repo`, from an account that has forked `microsoft/winget-pkgs` | winget updates |
   | `RELEASE_PLEASE_TOKEN` (optional) | PAT with *Contents* and *Pull requests* write | makes CI run on the Release PR |

## First release (v0.1.0)

`release-please-config.json` pins `"release-as": "0.1.0"` and `.release-please-manifest.json` starts at
`0.0.0`, so the first Release PR proposes exactly `0.1.0`.

1. Push `main` with the code (use conventional commit messages).
2. Open the Release PR that release-please creates, check the changelog, **merge it**.
3. Watch Actions -> *Release Please* -> *Build and publish*.
4. **Delete the `"release-as": "0.1.0"` line** from `release-please-config.json` (otherwise every later
   release would still try to be 0.1.0).
5. **winget (first version only)**: the automation can only *update* an existing winget package.
   Submit v0.1.0 once by hand with [wingetcreate](https://github.com/microsoft/winget-create):
   ```powershell
   wingetcreate new https://github.com/johuniq/packctx/releases/download/v0.1.0/packctx-x86_64-pc-windows-msvc.zip
   ```
   Use identifier `johuniq.packctx`, type `portable`, command alias `packctx`, then submit the PR to
   `microsoft/winget-pkgs`. After it is merged, later releases update it automatically (the job is
   `continue-on-error`, so a winget hiccup never fails a release).

## Every later release

Just merge the Release PR. Then smoke-test on a clean machine:

```sh
curl -fsSL https://raw.githubusercontent.com/johuniq/packctx/main/install.sh | sh && packctx --version
brew install johuniq/tap/packctx && packctx --version
npx packctx --version
```

## Manual runs

- **Re-run or rebuild a tag**: Actions -> *Release* -> *Run workflow* with `tag` (e.g. `v0.1.0`).
- **Pre-release / dry run** (build + GitHub release only; skips crates.io, npm, Homebrew and winget).
  The tag must exist first, because the workflow checks it out:
  ```sh
  git tag v0.0.0-rc.1 && git push origin v0.0.0-rc.1
  ```
  then Actions -> *Release* -> *Run workflow* with that tag and `prerelease` ticked. **Do this before your
  first real release**: it proves all 7 builds, the `.deb`/`.rpm` packaging and the static-binary check
  work on GitHub's runners. Delete the test release and tag afterwards.

## Artifact naming (installers depend on this)

`packctx-<target>.tar.gz` (`.zip` on Windows), version-free, containing `packctx` at the archive root,
plus `checksums.txt`, `packctx_{amd64,arm64}.deb` and `packctx.{x86_64,aarch64}.rpm`.
`install.sh`, `install.ps1`, `packaging/homebrew/generate-formula.sh`, the npm publish job and
`[package.metadata.binstall]` in `Cargo.toml` all rely on these names. Change them together.

## Later: Homebrew core and other channels

Once the project has traction, a PR to `Homebrew/homebrew-core` makes `brew install packctx` work without
the tap (core has notability requirements). AUR, Nix and Scoop packages are good community contributions.

## If a release fails

- A job failed before publishing: fix it, then re-run the *Release* workflow with the same tag.
- Versions already on crates.io or npm cannot be re-used; fix forward with a new patch release.
