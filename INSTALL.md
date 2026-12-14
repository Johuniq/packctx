# Installing packctx

packctx is a single static binary. Pick whichever method suits you.

| Method | Command | Platforms |
|--------|---------|-----------|
| Homebrew | `brew install johuniq/tap/packctx` | macOS, Linux |
| winget | `winget install johuniq.packctx` | Windows |
| Install script | `curl -fsSL https://raw.githubusercontent.com/johuniq/packctx/main/install.sh \| sh` | Linux, macOS, WSL, Git Bash |
| PowerShell script | `irm https://raw.githubusercontent.com/johuniq/packctx/main/install.ps1 \| iex` | Windows |
| npm | `npx packctx` / `npm install -g packctx` | Linux (glibc), macOS, Windows |
| Cargo | `cargo install packctx` | any (needs Rust 1.90+ and a C compiler) |
| cargo-binstall | `cargo binstall packctx` | Linux, macOS, Windows |
| `.deb` | `sudo dpkg -i packctx_amd64.deb` (or `_arm64`) | Debian, Ubuntu |
| `.rpm` | `sudo rpm -i packctx.x86_64.rpm` (or `.aarch64`) | Fedora, RHEL, openSUSE |
| Manual | download from [Releases](https://github.com/johuniq/packctx/releases) | all |
| From source | `git clone https://github.com/johuniq/packctx && cd packctx && cargo install --path .` | all |

Verify the install:

```sh
packctx --version
packctx --help
```

## Release assets

Every [release](https://github.com/johuniq/packctx/releases) contains (names are version-free so
`releases/latest/download/<name>` always works):

| Asset | For |
|-------|-----|
| `packctx-x86_64-unknown-linux-musl.tar.gz`, `packctx-aarch64-unknown-linux-musl.tar.gz` | Linux, fully static (any distro, including Alpine) |
| `packctx-x86_64-unknown-linux-gnu.tar.gz`, `packctx-aarch64-unknown-linux-gnu.tar.gz` | Linux, glibc |
| `packctx-x86_64-apple-darwin.tar.gz`, `packctx-aarch64-apple-darwin.tar.gz` | macOS Intel / Apple Silicon |
| `packctx-x86_64-pc-windows-msvc.zip` | Windows (also runs on ARM64 via emulation) |
| `packctx_amd64.deb`, `packctx_arm64.deb`, `packctx.x86_64.rpm`, `packctx.aarch64.rpm` | Linux packages (static binaries) |
| `checksums.txt` | SHA-256 of everything above |

Each archive contains `packctx` (`packctx.exe`), `README.md` and both licence files.

## Install script options

| Variable | Meaning |
|----------|---------|
| `PACKCTX_VERSION` | Install a specific tag, e.g. `v0.1.0` (default: latest release) |
| `PACKCTX_INSTALL_DIR` | Target directory (default `~/.local/bin`) |
| `PACKCTX_SKIP_CHECKSUM=1` | Skip SHA-256 verification (not recommended) |
| `PACKCTX_BASE_URL` | Download from a mirror (requires `PACKCTX_VERSION`) |

```sh
curl -fsSL https://raw.githubusercontent.com/johuniq/packctx/main/install.sh | PACKCTX_VERSION=v0.1.0 sh
```

The script refuses to install if `checksums.txt` is missing or the sum does not match.

## Verify a download by hand

```sh
curl -fsSLO https://github.com/johuniq/packctx/releases/latest/download/packctx-x86_64-unknown-linux-musl.tar.gz
curl -fsSLO https://github.com/johuniq/packctx/releases/latest/download/checksums.txt
sha256sum -c --ignore-missing checksums.txt          # macOS: shasum -a 256 -c --ignore-missing checksums.txt
```

## Update

Re-run the installer, or: `brew upgrade packctx`, `winget upgrade johuniq.packctx`,
`npm update -g packctx`, `cargo install packctx --force`, or install the newer `.deb` / `.rpm`.

## Uninstall

| Installed with | Remove with |
|----------------|-------------|
| install script / manual | delete `~/.local/bin/packctx` (or your install directory) |
| PowerShell script | delete `%LOCALAPPDATA%\Programs\packctx` and remove it from your user `PATH` |
| Homebrew | `brew uninstall packctx` |
| winget | `winget uninstall johuniq.packctx` |
| npm | `npm uninstall -g packctx` |
| Cargo | `cargo uninstall packctx` |
| `.deb` / `.rpm` | `sudo apt remove packctx` / `sudo rpm -e packctx` |

Project config is just `.packctx.toml` and `.packctxignore` files in your repositories.

## Troubleshooting

- **`packctx: command not found`**: the install directory is not on your `PATH`. For the install script:
  `export PATH="$HOME/.local/bin:$PATH"` (add it to your shell profile).
- **Behind a proxy or offline**: download the archive and `checksums.txt` on another machine, or point
  the script at an internal mirror with `PACKCTX_BASE_URL`.
- **GitHub API rate limit** while resolving the latest version: set `PACKCTX_VERSION=vX.Y.Z`.
- **Alpine / musl**: the install script, Homebrew, `.deb` and `.rpm` already use static builds. The npm
  package only ships glibc binaries; use the install script or Cargo instead.
- **Windows**: use winget or the PowerShell script. The shell script also works from Git Bash.
