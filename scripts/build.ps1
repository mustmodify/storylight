# Dev build helper.
#
# Storylight's MCP server now lives in the running app, reached by the thin
# `storylight-mcp` relay. The relay is a stateless byte-pump, so it is always safe
# to hard-stop (nothing to corrupt) — and, having no window, there is nothing to
# close by hand; a stale one would only lock its own storylight-mcp.exe. The GUI
# app locks storylight.exe. This stops both so `cargo build` is never blocked by
# an "Access is denied" on a running exe.
#
# After a successful build it prunes this checkout's target/ with cargo-sweep:
# build products not used for $SweepDays days are deleted, so a target/ that
# has seen months of builds (the main checkout's reached 73 GB) stops growing.
# Third-party crates come from sccache when it is installed (.cargo/config.toml
# sets it as the rustc wrapper), so a pruned or fresh target/ refills quickly.
#
# Usage:
#   .\scripts\build.ps1                 # build the whole workspace
#   .\scripts\build.ps1 -p storylight   # pass args straight through to cargo
#   $env:SWEEP_DAYS = 30; .\scripts\build.ps1   # keep more (default 14 days)
param([Parameter(ValueFromRemainingArguments = $true)] $CargoArgs)

$SweepDays = if ($env:SWEEP_DAYS) { [int]$env:SWEEP_DAYS } else { 14 }

foreach ($p in Get-Process storylight, storylight-mcp -ErrorAction SilentlyContinue) {
    Write-Host "stopping $($p.ProcessName) (pid $($p.Id))"
    try { Stop-Process -Id $p.Id -Force -ErrorAction Stop } catch {}
}
Start-Sleep -Milliseconds 300  # let the file locks release before cargo touches the exe

if ($CargoArgs) { cargo build @CargoArgs } else { cargo build }
$built = $LASTEXITCODE

if ($built -eq 0) {
    if (Get-Command cargo-sweep -ErrorAction SilentlyContinue) {
        # Run from the repo root so it sweeps this checkout's target/.
        Push-Location (Split-Path -Parent $PSScriptRoot)
        try { cargo sweep --time $SweepDays } finally { Pop-Location }
    } else {
        Write-Host "cargo-sweep is not installed, so target/ was not pruned (cargo install cargo-sweep)."
    }
}
exit $built
