# One-time (idempotent) setup of the worktree root, CONTRIBUTING section 1.
#
# 1. The shared build folder. Writes <worktree root>\.cargo\config.toml with
#      [build] build-dir = "<worktree root>/_build"
#    Cargo reads config from the folder it runs in and every folder above it,
#    so this applies to every worktree under the root and never to the main
#    checkout (main keeps its own target\, which JW's running exe locks). The
#    repo's own .cargo\config.toml (sccache) still applies alongside it.
#    build-dir moves only the intermediate files (dependencies, incremental,
#    test binaries); each worktree's finished exes stay in its own target\,
#    hard-linked from the build folder, so `<worktree>\target\debug\storylight.exe`
#    still finds `<worktree>\models` and its own checkout. Cargo locks the
#    build folder, so two worktree builds never run at once: the second prints
#    "Blocking waiting for file lock on build directory" and waits.
# 2. The `staging` branch and its worktree, <worktree root>\staging (section 1,
#    "Landing through staging"), created from main if missing.
#
# An existing config.toml is left alone (and printed) rather than overwritten.
#
# Usage, from any checkout of the repo:
#   .\scripts\setup-worktrees.ps1                  # root = <main checkout>-wt
#   .\scripts\setup-worktrees.ps1 -Root D:\wt      # another worktree root
param([string]$Root)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$common = (git -C $repo rev-parse --path-format=absolute --git-common-dir).Trim()
$main = Split-Path -Parent $common
if (-not $Root) { $Root = "$main-wt" }
$Root = [System.IO.Path]::GetFullPath($Root).TrimEnd('\')

# 1. Shared build folder.
$cfgDir = Join-Path $Root '.cargo'
$cfg = Join-Path $cfgDir 'config.toml'
if (Test-Path $cfg) {
    Write-Host "$cfg already exists; left as it is:"
    Get-Content $cfg | ForEach-Object { Write-Host "  $_" }
} else {
    New-Item -ItemType Directory -Force $cfgDir | Out-Null
    $build = ($Root -replace '\\', '/') + '/_build'
    $text = @"
# Written by scripts/setup-worktrees.ps1 in the Storylight repo (CONTRIBUTING
# section 1). Every worktree under this folder shares one cargo build folder,
# so a new worktree's first build reuses the dependencies other branches built
# instead of compiling everything. Finished exes stay in each worktree's own
# target\. The main checkout is not under this folder and keeps its target\.
[build]
build-dir = "$build"
"@
    # Plain UTF-8 without a BOM (Windows PowerShell's Set-Content would write
    # ANSI, and its UTF8 encoding a BOM).
    [System.IO.File]::WriteAllText($cfg, $text + "`n", (New-Object System.Text.UTF8Encoding $false))
    Write-Host "wrote $cfg (build-dir = $build)"
}

# 2. The staging branch and worktree.
$stagingDir = Join-Path $Root 'staging'
git -C $repo rev-parse --verify --quiet refs/heads/staging | Out-Null
if ($LASTEXITCODE -ne 0) {
    git -C $repo branch staging main
    Write-Host "created branch staging at main"
}
if (Test-Path (Join-Path $stagingDir '.git')) {
    Write-Host "staging worktree: $stagingDir"
} else {
    git -C $repo worktree add $stagingDir staging
    Write-Host "created the staging worktree at $stagingDir"
}
