# Installs the dev-tools MCP server (storylight-dev-mcp) to a folder outside
# target\, so a rebuild of the app never fights a Claude session that is using it
# (docs/design/dev-mcp.md). The Claude sessions run the installed copy; they
# keep it open for the whole session, and Windows will not overwrite an exe that
# is running but does let it be RENAMED. So a copy in use is renamed aside
# (storylight-dev-mcp.exe.old-<stamp>) and the new one moved into place: running
# sessions keep their old process, new sessions get the new exe (#572). Each run
# first deletes the .old-* files no longer locked; one still locked stays.
#
# Claude desktop is a packaged app: its sessions see %LOCALAPPDATA% through a
# private copy under %LOCALAPPDATA%\Packages\Claude_<id>\LocalCache\Local\. A
# copy that already exists there is updated too (a missing one is not created: a
# session reads through to the real folder then), each on its own, so one copy in
# use does not stop the others (#570).
#
# Build first:   cargo build -p storylight-devtools
# Install:       .\scripts\install-dev-mcp.ps1
#
# -Source        the built exe   (default: <this checkout>\target\debug\storylight-dev-mcp.exe)
# -Dest          the install dir (default: %LOCALAPPDATA%\Storylight\bin)
# -PackagesRoot  where packaged apps keep their private copies (default: %LOCALAPPDATA%\Packages)
#
# Exit: 0 every copy installed, 1 no built server, 2 at least one copy left as it was.
param(
    [string]$Source = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target\debug\storylight-dev-mcp.exe'),
    [string]$Dest = (Join-Path $env:LOCALAPPDATA 'Storylight\bin'),
    [string]$PackagesRoot = (Join-Path $env:LOCALAPPDATA 'Packages')
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $Source)) {
    Write-Host "No built server at $Source. Build it first:  cargo build -p storylight-devtools"
    exit 1
}

# Every folder to install into: the real one, then each existing private copy of
# it (same path under the packaged app's LocalCache\Local).
$dirs = @($Dest)
$localRoot = [System.IO.Path]::GetFullPath($env:LOCALAPPDATA).TrimEnd('\') + '\'
$fullDest = [System.IO.Path]::GetFullPath($Dest)
if ($fullDest.StartsWith($localRoot, [System.StringComparison]::OrdinalIgnoreCase) -and (Test-Path -LiteralPath $PackagesRoot)) {
    $rel = $fullDest.Substring($localRoot.Length)
    foreach ($pkg in Get-ChildItem -LiteralPath $PackagesRoot -Directory -Filter 'Claude_*' -ErrorAction SilentlyContinue) {
        $copy = Join-Path (Join-Path $pkg.FullName 'LocalCache\Local') $rel
        if (Test-Path -LiteralPath $copy) { $dirs += $copy }
    }
}

# Install into one folder; returns 'installed' or 'left'.
function Install-One([string]$dir) {
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $Target = Join-Path (Resolve-Path -LiteralPath $dir).Path 'storylight-dev-mcp.exe'

    # Earlier renamed-aside copies: delete those no longer running (a running exe
    # cannot be deleted, so the failure just means "still in use").
    foreach ($old in Get-ChildItem -LiteralPath (Split-Path -Parent $Target) -Filter 'storylight-dev-mcp.exe.old-*' -ErrorAction SilentlyContinue) {
        Remove-Item -LiteralPath $old.FullName -Force -ErrorAction SilentlyContinue
    }

    # Copy beside it, then move into place: a failure leaves the old copy whole.
    $New = "$Target.new"
    Copy-Item -LiteralPath $Source -Destination $New -Force
    $aside = $null
    try {
        try {
            Move-Item -LiteralPath $New -Destination $Target -Force
        } catch {
            # In use (a running Claude session): rename the running exe aside,
            # then the new one fits into its place.
            $aside = "$Target.old-$(Get-Date -Format 'yyyyMMdd-HHmmss')"
            Move-Item -LiteralPath $Target -Destination $aside -Force
            Move-Item -LiteralPath $New -Destination $Target -Force
        }
    } catch {
        Remove-Item -LiteralPath $New -Force -ErrorAction SilentlyContinue
        if ($aside -and -not (Test-Path -LiteralPath $Target) -and (Test-Path -LiteralPath $aside)) {
            Move-Item -LiteralPath $aside -Destination $Target -Force -ErrorAction SilentlyContinue
        }
        Write-Host "Could not replace $Target ($($_.Exception.Message)); the old copy is left as it was."
        return 'left'
    }
    if ($aside) { Write-Host "$Target was in use: the running server keeps $aside (deleted by a later run once it ends)." }
    Write-Host "Installed $Target"
    try { & $Target --version } catch {}
    return 'installed'
}

$left = 0
foreach ($d in $dirs) {
    if ((Install-One $d) -ne 'installed') { $left++ }
}
if ($left -gt 0) {
    Write-Host "$left of $($dirs.Count) copies left as they were."
    exit 2
}
exit 0
