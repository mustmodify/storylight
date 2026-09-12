# Checks scripts/dev-mcp-install.ps1 against a throwaway LOCALAPPDATA (#573): it
# writes the real folder and every Claude_* package copy (making a missing one),
# renames a running exe aside, deletes stale aside files once nothing holds them,
# and exits nonzero when a target cannot be verified. The servers are REAL dev-mcp
# builds, because the installer's last step is a real MCP handshake.
#
#   .\scripts\test-dev-mcp-install.ps1 -New <built exe> -Old <an older built exe>
#
# -New  the build to install (default: target\debug\storylight-dev-mcp.exe of this checkout)
# -Old  an OLDER dev-mcp build with a different sha (e.g. the installed copy before
#       an update); stands for the exe a running session holds.
# Nothing here touches the real %LOCALAPPDATA%: the installer gets -LocalAppData.
param(
    [string]$New = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target\debug\storylight-dev-mcp.exe'),
    [Parameter(Mandatory = $true)][string]$Old
)
$ErrorActionPreference = 'Stop'
$failures = @()
function Check([string]$what, [bool]$ok) { if ($ok) { Write-Host "ok    $what" } else { Write-Host "FAIL  $what"; $script:failures += $what } }
function Sha([string]$f) { (Get-FileHash -LiteralPath $f).Hash }
$install = Join-Path $PSScriptRoot 'dev-mcp-install.ps1'

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) "sl-devmcp-install-test-$PID"
Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
$local = Join-Path $tmp 'Local'
$real = Join-Path $local 'Storylight\bin'
$a = Join-Path $local 'Packages\Claude_aaa\LocalCache\Local\Storylight\bin'   # has an old exe (a session runs it)
$b = Join-Path $local 'Packages\Claude_bbb\LocalCache\Local'                  # no copy yet: must be made
$other = Join-Path $local 'Packages\Other_ccc\LocalCache\Local'               # not Claude: left alone
New-Item -ItemType Directory -Force -Path $real, $a, $b, $other | Out-Null
Copy-Item $Old (Join-Path $a 'storylight-dev-mcp.exe')
Copy-Item $Old (Join-Path $real 'storylight-dev-mcp.exe')
$newSha = Sha $New; $oldSha = Sha $Old
if ($newSha -eq $oldSha) { throw '-New and -Old are the same file' }

function Run([string]$src) {
    $p = Start-Process powershell -Wait -PassThru -WindowStyle Hidden `
        -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$install`"", '-Source', "`"$src`"", '-LocalAppData', "`"$local`"" `
        -RedirectStandardOutput (Join-Path $tmp 'out.txt') -RedirectStandardError (Join-Path $tmp 'err.txt')
    $p.ExitCode
}

# A rollback copy sits in the real folder. A run that fails must leave it; only a fully
# verified run may delete it.
Copy-Item $Old (Join-Path $real 'storylight-dev-mcp.exe.keep-old')
$bad = Join-Path $tmp 'not-a-server.exe'
Copy-Item (Join-Path ([Environment]::GetFolderPath('System')) 'whoami.exe') $bad
$code = Run $bad
Check 'a source that does not answer a handshake: nonzero exit' ($code -ne 0)
Check 'a failed run leaves the rollback .keep file and the old exe' ((Test-Path (Join-Path $real 'storylight-dev-mcp.exe.keep-old')) -and (Sha (Join-Path $real 'storylight-dev-mcp.exe')) -eq $oldSha)

$busy = $null
try {
    # 1. A running server holds the old exe in package copy aaa (as a session does).
    $psi = New-Object System.Diagnostics.ProcessStartInfo (Join-Path $a 'storylight-dev-mcp.exe')
    $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true; $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
    $busy = [System.Diagnostics.Process]::Start($psi)
    Start-Sleep -Milliseconds 500
    $code = Run $New
    $out = Get-Content (Join-Path $tmp 'out.txt') -Raw
    Check 'exit 0 when every target installs and verifies' ($code -eq 0)
    Check 'the real folder has the new build' ((Sha (Join-Path $real 'storylight-dev-mcp.exe')) -eq $newSha)
    Check 'the package copy that was in use has the new build' ((Sha (Join-Path $a 'storylight-dev-mcp.exe')) -eq $newSha)
    Check 'a Claude package with no copy gets one' ((Sha (Join-Path $b 'Storylight\bin\storylight-dev-mcp.exe')) -eq $newSha)
    Check 'a package that is not Claude is left alone' (-not (Test-Path (Join-Path $other 'Storylight')))
    $aside = @(Get-ChildItem $a -Filter 'storylight-dev-mcp.exe.old-*')
    Check 'the in-use exe was renamed aside, still the old build' ($aside.Count -eq 1 -and (Sha $aside[0].FullName) -eq $oldSha)
    Check 'the running server is still running' (-not $busy.HasExited)
    Check 'it prints a handshake version per target' (([regex]::Matches($out, 'version : ')).Count -eq 3)
    Check 'it said the aside file was kept' ($out -match 'kept|keeps')
    Check 'the rollback .keep file is deleted only after verification, and the run says so' ((-not (Test-Path (Join-Path $real 'storylight-dev-mcp.exe.keep-old'))) -and $out -match 'deleted\s+\S*exe\.keep-old')
    Check 'the real folder (not in use) has no aside file' (@(Get-ChildItem $real -Filter '*.old-*').Count -eq 0)

    # 2. Same build again while the server still runs: nothing to rewrite, the locked file stays.
    $code = Run $New
    $out = Get-Content (Join-Path $tmp 'out.txt') -Raw
    Check 'rerun: exit 0' ($code -eq 0)
    Check 'rerun: says it is already the build' ($out -match 'already the build')
    Check 'rerun: the locked aside file is kept, and says so' ($out -match 'kept\s+\S*storylight-dev-mcp\.exe\.old-')
} finally {
    if ($busy) { try { $busy.StandardInput.Close() } catch {}; if (-not $busy.WaitForExit(4000)) { try { $busy.Kill() } catch {} } }
}
# 3. Once the server has ended, the next run deletes the aside file.
$code = Run $New
$out = Get-Content (Join-Path $tmp 'out.txt') -Raw
Check 'after the server ended: exit 0' ($code -eq 0)
Check 'after the server ended: the aside file is deleted' (@(Get-ChildItem $a -Filter '*.old-*').Count -eq 0 -and $out -match 'deleted\s+\S*storylight-dev-mcp\.exe\.old-')

Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
if ($failures.Count -gt 0) { Write-Host "$($failures.Count) check(s) failed."; exit 1 }
Write-Host 'all checks passed'
exit 0
