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
# After a successful build it prunes this checkout's target/ with cargo-sweep:
# build products not used for $SweepDays days are deleted, so a target/ that
# has seen months of builds (the main checkout's reached 73 GB) stops growing.
# Third-party crates come from sccache (the repo's .cargo/config.toml sets it as
# the rustc wrapper), so a pruned target/ refills in about half the time.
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

# The green worktree's build is the one that becomes JW's exe: it must carry the bundled models (the B1 region
# model for the AI masks, app/src-tauri/build.rs), so a missing file fails this build instead of shipping an app whose
# Sky mask says it has no model. Any other checkout only warns.
if ((Split-Path -Leaf (Split-Path -Parent $PSScriptRoot)) -eq 'green') { $env:STORYLIGHT_BUNDLE_MODELS = '1' }

# #1007 (JW 254): our builds run in the IDLE priority class, so JW's Storylight gets the machine first; cargo and
# the test binaries inherit it. Only the cost harness keeps its own priority (its runs measure load on purpose).
# The class this process had is put back when the script ends: run from a long-lived shell, the script runs in that shell's own process.
$priorClass = $null
if (-not ($CargoArgs | Where-Object { "$_" -like '*storylight-costharness*' })) {
    try { $priorClass = (Get-Process -Id $PID).PriorityClass; (Get-Process -Id $PID).PriorityClass = 'Idle' } catch { Write-Host "could not lower the priority: $($_.Exception.Message)" }
}

try {
    # jobs = 2 comes from .cargo/config.toml (#278); hold a build lease first.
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
} finally {
    if ($priorClass) { try { (Get-Process -Id $PID).PriorityClass = $priorClass } catch {} }
}
