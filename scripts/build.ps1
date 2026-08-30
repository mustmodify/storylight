# Dev build helper.
#
# A running exe can't be overwritten, so before building this stops the ones
# built here, and only those: processes whose file is under this checkout's
# target\. Other checkouts' apps and relays (another session's, JW's) are left
# alone. The app is asked to close its window, which runs its exit handler (the
# sidecar drain, CONTRIBUTING 3); if it is still open after 15 s the build stops
# and says so instead of killing it. The `storylight-mcp` relay is a stateless
# byte-pump with no window, so it is stopped outright (nothing to corrupt).
#
# After a successful build it prunes with cargo-sweep: build products not used
# for $SweepDays days are deleted, so a target/ that has seen months of builds
# (the main checkout's reached 73 GB) stops growing. In a worktree under the
# worktree root, the intermediates live in the shared build folder
# (<worktree root>\_build, set by <worktree root>\.cargo\config.toml, which
# scripts/setup-worktrees.ps1 writes; CONTRIBUTING section 1), so that folder is
# swept too. cargo-sweep 0.8 only knows target dirs, so it is pointed at the
# build folder with CARGO_TARGET_DIR (same layout). A worktree with no shared
# build folder gets a warning naming the setup script.
# Third-party crates come from sccache (the repo's .cargo/config.toml sets it as
# the rustc wrapper), so a pruned folder refills in about half the time.
#
# Usage:
#   .\scripts\build.ps1                 # build the whole workspace
#   .\scripts\build.ps1 -p storylight   # pass args straight through to cargo
#   $env:SWEEP_DAYS = 30; .\scripts\build.ps1   # keep more (default 14 days)
param([Parameter(ValueFromRemainingArguments = $true)] $CargoArgs)

$SweepDays = if ($env:SWEEP_DAYS) { [int]$env:SWEEP_DAYS } else { 14 }

$Target = Join-Path (Split-Path -Parent $PSScriptRoot) 'target'
$Target = [System.IO.Path]::GetFullPath($Target).TrimEnd('\') + '\'
function Built-Here($proc) {
    $path = $null
    try { $path = $proc.Path } catch {}
    return $path -and $path.StartsWith($Target, [System.StringComparison]::OrdinalIgnoreCase)
}

foreach ($p in Get-Process storylight -ErrorAction SilentlyContinue) {
    if (-not (Built-Here $p)) { continue }
    Write-Host "asking $($p.ProcessName) (pid $($p.Id)) to close"
    [void]$p.CloseMainWindow()
    if (-not $p.WaitForExit(15000)) {
        Write-Host "Storylight (pid $($p.Id), $($p.Path)) is still open. Close it, then build again."
        exit 1
    }
}
foreach ($p in Get-Process storylight-mcp -ErrorAction SilentlyContinue) {
    if (-not (Built-Here $p)) { continue }
    Write-Host "stopping the MCP relay (pid $($p.Id))"
    try { Stop-Process -Id $p.Id -ErrorAction Stop } catch {}
}
Start-Sleep -Milliseconds 300  # let the file locks release before cargo touches the exe

$repo = Split-Path -Parent $PSScriptRoot
$meta = $null
# Cargo finds its config from the folder it runs in, not from the manifest, so
# ask from inside the checkout.
Push-Location $repo
try { $meta = (cargo metadata --format-version 1 --no-deps) | ConvertFrom-Json } catch {} finally { Pop-Location }
$buildDir = if ($meta -and $meta.build_directory) { [System.IO.Path]::GetFullPath($meta.build_directory).TrimEnd('\') } else { $null }
$targetDir = if ($meta) { [System.IO.Path]::GetFullPath($meta.target_directory).TrimEnd('\') } else { $null }
$isWorktree = (git -C $repo rev-parse --git-dir) -ne (git -C $repo rev-parse --git-common-dir)
if ($isWorktree -and $buildDir -and $buildDir -eq $targetDir) {
    Write-Host "This worktree has no shared build folder, so its builds start cold. Run scripts\setup-worktrees.ps1 once (CONTRIBUTING section 1)."
}

if ($CargoArgs) { cargo build @CargoArgs } else { cargo build }
$built = $LASTEXITCODE

if ($built -eq 0) {
    if (Get-Command cargo-sweep -ErrorAction SilentlyContinue) {
        # Run from the repo root so it sweeps this checkout's target/.
        Push-Location $repo
        try {
            cargo sweep --time $SweepDays
            if ($buildDir -and $buildDir -ne $targetDir) {
                $env:CARGO_TARGET_DIR = $buildDir
                try { cargo sweep --time $SweepDays } finally { Remove-Item Env:CARGO_TARGET_DIR }
            }
        } finally { Pop-Location }
    } else {
        Write-Host "cargo-sweep is not installed, so target/ was not pruned (cargo install cargo-sweep)."
    }
}
exit $built
