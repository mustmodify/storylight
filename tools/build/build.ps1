# The one way to build, test or run examples (#709, CONTRIBUTING section 0).
#
#   build.ps1 -Lease <id> <cargo subcommand> [args]
#   build.ps1 -Lease 725 test -p storylight-pipeline lensfun
#   build.ps1 -Lease 725 build
#   build.ps1 -Lease 725 run --release -p storylight-pipeline --example lens_vs_lr -- <example args>
#
# Run it from inside the worktree you build in. Slice 1 of #709 (the lease check and the passthrough); the size
# limit, the retention, the gate and the admin-locked install come in later slices. Until JW installs those, nothing
# here is enforced against a session that goes around it.
#
# What it does:
#   1. Refuses unless the lease is yours to use: it is HOLDING and names this worktree. The dev's name comes from the
#      lease. The store is read, never written.
#   2. Refuses what would go around the script: a subcommand that is not a cargo compile or run, `--config`, and the
#      environment variables that replace the repo's compiler wrapper, target folder or cargo home.
#   3. Seeds a worktree that has no target\ (scripts\worktree.cmd seed), so the first build is warm.
#   4. Stops the exes built in THIS worktree's target\ (a running exe can't be overwritten): the app is asked to
#      close (its exit handler drains the sidecars, CONTRIBUTING 3; after 15 s the build stops and says so), the
#      stateless storylight-mcp relay is stopped outright. Other worktrees' apps and relays are left alone.
#   5. Runs `cargo <args>` under `storylight-dev-mcp lease-run`, so the lease's hold cap stops it (CONTRIBUTING 2).
#      jobs = 2 comes from .cargo/config.toml (#278). The green worktree's build bundles the models.
#   6. After a success, prunes this worktree's target\ with cargo-sweep ($env:SWEEP_DAYS, default 14).
# No param() block with attributes: that turns on PowerShell's common parameters, and cargo's `-p` would bind to
# -PipelineVariable. The arguments are read by hand: `-Lease <id>` first, then everything is cargo's.
$ErrorActionPreference = 'Stop'
if ($args.Count -lt 2 -or $args[0] -ne '-Lease' -or "$($args[1])" -notmatch '^\d+$') {
    [Console]::Error.WriteLine('usage: build.ps1 -Lease <id> <cargo subcommand> [args]')
    exit 2
}
$Lease = [int]$args[1]
$CargoArgs = @($args | Select-Object -Skip 2)
$Compiles = @('build', 'b', 'test', 't', 'run', 'r', 'check', 'c', 'clippy', 'bench', 'doc', 'rustc')

function Refuse($why) {
    [Console]::Error.WriteLine("build.ps1 refused: $why")
    exit 2
}

$sub = if ($CargoArgs) { [string]$CargoArgs[0] } else { 'build' }
if ($Compiles -notcontains $sub) {
    Refuse "'$sub' is not a build, test or run subcommand. Allowed: $($Compiles -join ', ')."
}
if ($CargoArgs | Where-Object { "$_" -like '--config*' }) {
    Refuse "--config can replace the repo's build settings (#709)."
}
foreach ($name in 'RUSTC_WRAPPER', 'CARGO_BUILD_RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER', 'CARGO_TARGET_DIR', 'CARGO_HOME', 'CARGO_BUILD_TARGET_DIR') {
    if ([Environment]::GetEnvironmentVariable($name)) { Refuse "the environment variable $name replaces a repo build setting (#709). Unset it." }
}

# --- the lease ---------------------------------------------------------------------------------------------------
function Full($p) { [System.IO.Path]::GetFullPath(($p -replace '/', '\')).TrimEnd('\') }
$Top = (git rev-parse --show-toplevel 2>$null)
if (-not $Top) { Refuse 'run it from inside a worktree.' }
$Top = Full $Top
$common = (git rev-parse --path-format=absolute --git-common-dir 2>$null)
$store = Join-Path (Full $common) 'storylight-dev.sqlite'
if (-not (Test-Path $store)) { Refuse "no dev store at $store." }
$sqlite = (Get-Command sqlite3 -ErrorAction SilentlyContinue).Source
if (-not $sqlite) { $sqlite = (Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\SQLite*\sqlite3.exe" -ErrorAction SilentlyContinue | Select-Object -First 1).FullName }
if (-not $sqlite) { Refuse 'sqlite3 is not installed, so the lease cannot be checked.' }
$row = & $sqlite -readonly -separator '|' $store "SELECT agent, state, worktree_path FROM leases WHERE id = $Lease"
if (-not $row) { Refuse "there is no lease $Lease." }
$agent, $state, $leaseTree = ([string]$row).Split('|', 3)
if ($state -ne 'holding') { Refuse "lease $Lease is $state, not holding. Queue one with build_lease_add and wait until it holds." }
if ((Full $leaseTree) -ne $Top) { Refuse "lease $Lease is for $leaseTree, and this worktree is $Top." }

# --- a warm start ------------------------------------------------------------------------------------------------
$Target = $Top + '\target\'
if (-not (Test-Path $Target)) {
    Write-Host "seeding $Top (no target\ yet)"
    & cmd /c "`"$Top\scripts\worktree.cmd`" seed"
}

# --- stop what this worktree built -------------------------------------------------------------------------------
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
        Refuse "Storylight (pid $($p.Id), $($p.Path)) is still open. Close it, then build again."
    }
}
foreach ($p in Get-Process storylight-mcp -ErrorAction SilentlyContinue) {
    if (-not (Built-Here $p)) { continue }
    Write-Host "stopping the MCP relay (pid $($p.Id))"
    try { Stop-Process -Id $p.Id -ErrorAction Stop } catch {}
}
Start-Sleep -Milliseconds 300  # let the file locks release before cargo touches the exe

# The green worktree's build becomes JW's exe: it must carry the bundled models (app/src-tauri/build.rs).
if ((Split-Path -Leaf $Top) -eq 'green') { $env:STORYLIGHT_BUNDLE_MODELS = '1' }

# --- build -------------------------------------------------------------------------------------------------------
$mcp = Join-Path $env:LOCALAPPDATA 'Storylight\bin\storylight-dev-mcp.exe'
if (-not (Test-Path $mcp)) { Refuse "$mcp is not installed (scripts\dev-mcp-install.cmd)." }
$cargoArgs = if ($CargoArgs) { @($CargoArgs) } else { @('build') }
Write-Host "build.ps1: $agent, lease $Lease, cargo $($cargoArgs -join ' ')"
& $mcp lease-run --agent $agent -- cargo @cargoArgs
$built = $LASTEXITCODE

if ($built -eq 0 -and (Get-Command cargo-sweep -ErrorAction SilentlyContinue)) {
    $days = if ($env:SWEEP_DAYS) { [int]$env:SWEEP_DAYS } else { 14 }
    Push-Location $Top
    try { cargo sweep --time $days } finally { Pop-Location }
}
exit $built
