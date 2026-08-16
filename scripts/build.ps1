# Dev build helper.
#
# Storylight's MCP server now lives in the running app, reached by the thin
# `storylight-mcp` relay. The relay is a stateless byte-pump, so it is always safe
# to hard-stop (nothing to corrupt) — and, having no window, there is nothing to
# close by hand; a stale one would only lock its own storylight-mcp.exe. The GUI
# app locks storylight.exe. This stops both so `cargo build` is never blocked by
# an "Access is denied" on a running exe.
#
# Usage:
#   .\scripts\build.ps1                 # build the whole workspace
#   .\scripts\build.ps1 -p storylight   # pass args straight through to cargo
param([Parameter(ValueFromRemainingArguments = $true)] $CargoArgs)

foreach ($p in Get-Process storylight, storylight-mcp -ErrorAction SilentlyContinue) {
    Write-Host "stopping $($p.ProcessName) (pid $($p.Id))"
    try { Stop-Process -Id $p.Id -Force -ErrorAction Stop } catch {}
}
Start-Sleep -Milliseconds 300  # let the file locks release before cargo touches the exe

if ($CargoArgs) { cargo build @CargoArgs } else { cargo build }
