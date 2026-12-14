# packctx installer for Windows (PowerShell 5.1+).
#
#   irm https://raw.githubusercontent.com/johuniq/packctx/main/install.ps1 | iex
#
# Environment variables:
#   PACKCTX_VERSION      tag to install, e.g. v0.1.0 (default: latest release)
#   PACKCTX_INSTALL_DIR  install directory (default: %LOCALAPPDATA%\Programs\packctx)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = 'johuniq/packctx'
$Bin = 'packctx'
$Target = 'x86_64-pc-windows-msvc'   # also runs on Windows ARM64 via emulation

$Tag = $env:PACKCTX_VERSION
if (-not $Tag) {
    $Tag = (Invoke-RestMethod "https://api.github.com/repos/$Repo/releases/latest").tag_name
}
if (-not $Tag.StartsWith('v')) { $Tag = "v$Tag" }

$Dest = if ($env:PACKCTX_INSTALL_DIR) { $env:PACKCTX_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\packctx' }
$Archive = "$Bin-$Target.zip"
$Base = "https://github.com/$Repo/releases/download/$Tag"
$Tmp = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Path $Tmp | Out-Null

try {
    Write-Host "Installing $Bin $Tag ($Target) to $Dest"
    Invoke-WebRequest "$Base/$Archive" -OutFile (Join-Path $Tmp $Archive)

    $Sums = (Invoke-WebRequest "$Base/checksums.txt" -UseBasicParsing).Content
    $Line = ($Sums -split "`n") | Where-Object { $_.Trim().EndsWith($Archive) } | Select-Object -First 1
    if (-not $Line) { throw "no checksum for $Archive in checksums.txt; refusing to install" }
    $Expected = ($Line.Trim() -split '\s+')[0].ToLower()
    $Actual = (Get-FileHash (Join-Path $Tmp $Archive) -Algorithm SHA256).Hash.ToLower()
    if ($Expected -ne $Actual) { throw "checksum mismatch for $Archive" }

    Expand-Archive -Path (Join-Path $Tmp $Archive) -DestinationPath $Tmp -Force
    New-Item -ItemType Directory -Path $Dest -Force | Out-Null
    Copy-Item (Join-Path $Tmp "$Bin.exe") (Join-Path $Dest "$Bin.exe") -Force

    $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($UserPath -split ';') -notcontains $Dest) {
        [Environment]::SetEnvironmentVariable('Path', "$UserPath;$Dest", 'User')
        Write-Host "Added $Dest to your user PATH. Restart your terminal to use '$Bin'."
    }
    & (Join-Path $Dest "$Bin.exe") --version
} finally {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}
