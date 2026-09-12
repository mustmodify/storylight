# Installs the dev-tools MCP server (storylight-dev-mcp) to a folder outside
# target\, so a rebuild of the app never fights a Claude session that is using it
# (docs/design/dev-mcp.md). The Claude sessions run the installed copy; they
# keep it open for the whole session, and Windows will not overwrite an exe that
# is running, so this refuses to touch a copy that is in use and says so instead
# of failing halfway. Run it again once those sessions have ended.
#
# Build first:   cargo build -p storylight-devtools
# Install:       .\scripts\install-dev-mcp.ps1
#
# -Source  the built exe   (default: <this checkout>\target\debug\storylight-dev-mcp.exe)
# -Dest    the install dir (default: %LOCALAPPDATA%\Storylight\bin)
param(
    [string]$Source = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target\debug\storylight-dev-mcp.exe'),
    [string]$Dest = (Join-Path $env:LOCALAPPDATA 'Storylight\bin')
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $Source)) {
    Write-Host "No built server at $Source. Build it first:  cargo build -p storylight-devtools"
    exit 1
}
New-Item -ItemType Directory -Force -Path $Dest | Out-Null
$Target = Join-Path (Resolve-Path -LiteralPath $Dest).Path 'storylight-dev-mcp.exe'

# In use: any running storylight-dev-mcp whose file is the installed copy.
$users = @(Get-Process storylight-dev-mcp -ErrorAction SilentlyContinue | Where-Object {
    $p = $null
    try { $p = $_.Path } catch {}
    $p -and ($p -ieq $Target)
})
if ($users.Count -gt 0) {
    $ids = ($users | ForEach-Object { $_.Id }) -join ', '
    Write-Host "Not installing: $Target is in use by $($users.Count) running server(s) (pid $ids), one per open Claude session."
    Write-Host "The installed copy is left as it was. Run this again after those sessions end."
    exit 2
}

# Copy beside it, then move into place: a failure leaves the old copy whole.
$New = "$Target.new"
Copy-Item -LiteralPath $Source -Destination $New -Force
try {
    Move-Item -LiteralPath $New -Destination $Target -Force
} catch {
    Remove-Item -LiteralPath $New -Force -ErrorAction SilentlyContinue
    Write-Host "Could not replace $Target ($($_.Exception.Message)). It is probably in use; the old copy is left as it was."
    exit 2
}
Write-Host "Installed $Target"
& $Target --version
exit 0
