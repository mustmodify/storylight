# Checks scripts/install-dev-mcp.ps1 against a throwaway %LOCALAPPDATA% (#570): it
# updates the real copy and each existing Claude_* private copy, each on its own,
# creates none, and a copy that is in use is renamed aside (.old-<stamp>) and
# replaced, the running server keeping its old file (#572).
#
#   .\scripts\test-install-dev-mcp.ps1                 # tests the installer next to this file
#   .\scripts\test-install-dev-mcp.ps1 -Script <path>  # tests another copy of it
#
# Nothing here touches the real %LOCALAPPDATA%: the script is run with
# LOCALAPPDATA, -Dest and -PackagesRoot all pointing into a temp folder. The "old"
# servers are copies of ping.exe, the "new" one a copy of whoami.exe, so they differ
# and an old copy can be left running (ping -t) to stand for a Claude session.
param([string]$Script = (Join-Path $PSScriptRoot 'install-dev-mcp.ps1'))

$ErrorActionPreference = 'Stop'
$failures = @()
function Check([string]$what, [bool]$ok) {
    if ($ok) { Write-Host "ok    $what" } else { Write-Host "FAIL  $what"; $script:failures += $what }
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) "sl-install-test-$PID"
Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
$local = Join-Path $tmp 'Local'
$sys = [Environment]::GetFolderPath('System')
$oldExe = Join-Path $sys 'ping.exe'
$newExe = Join-Path $tmp 'built.exe'
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
Copy-Item (Join-Path $sys 'whoami.exe') $newExe

$real = Join-Path $local 'Storylight\bin'
$pkgs = Join-Path $local 'Packages'
$copies = @{
    real  = $real
    a     = Join-Path $pkgs 'Claude_aaa\LocalCache\Local\Storylight\bin'
    b     = Join-Path $pkgs 'Claude_bbb\LocalCache\Local\Storylight\bin'
    other = Join-Path $pkgs 'Other_ccc\LocalCache\Local\Storylight\bin'
}
$bare = Join-Path $pkgs 'Claude_ddd\LocalCache\Local'   # a Claude package with no copy yet

function Reset-Old {
    foreach ($d in $copies.Values) {
        New-Item -ItemType Directory -Force -Path $d | Out-Null
        Copy-Item $oldExe (Join-Path $d 'storylight-dev-mcp.exe') -Force
    }
    New-Item -ItemType Directory -Force -Path $bare | Out-Null
}
function Hash([string]$dir) { (Get-FileHash (Join-Path $dir 'storylight-dev-mcp.exe')).Hash }
function Run-Installer([switch]$Defaults) {
    $saved = $env:LOCALAPPDATA
    $env:LOCALAPPDATA = $local
    try {
        # Its output (and stderr, e.g. from the stand-in exe's --version) goes to files.
        # -Defaults leaves out -Dest and -PackagesRoot, so the script's own defaults
        # (built from LOCALAPPDATA) are what runs, as when JW runs it with no arguments.
        $args = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$Script`"", '-Source', "`"$newExe`"")
        if (-not $Defaults) { $args += @('-Dest', "`"$real`"", '-PackagesRoot', "`"$pkgs`"") }
        $p = Start-Process powershell -Wait -PassThru -WindowStyle Hidden `
            -ArgumentList $args `
            -RedirectStandardOutput (Join-Path $tmp 'installer.out') -RedirectStandardError (Join-Path $tmp 'installer.err')
        return $p.ExitCode
    } finally { $env:LOCALAPPDATA = $saved }
}

$oldHash = (Get-FileHash $oldExe).Hash
$newHash = (Get-FileHash $newExe).Hash

try {
    # 1. Nothing running: every Claude copy and the real one are updated.
    Reset-Old
    $code = Run-Installer
    Check 'exit 0 when every copy installs' ($code -eq 0)
    Check 'the real copy is updated' ((Hash $copies.real) -eq $newHash)
    Check 'a Claude package copy is updated' ((Hash $copies.a) -eq $newHash)
    Check 'a second Claude package copy is updated' ((Hash $copies.b) -eq $newHash)
    Check 'a Claude package with no copy gets none' (-not (Test-Path (Join-Path $bare 'Storylight')))
    Check 'a package that is not Claude is left alone' ((Hash $copies.other) -eq $oldHash)
    Check 'no .new file is left behind' (@(Get-ChildItem $tmp -Recurse -Filter '*.new' -ErrorAction SilentlyContinue).Count -eq 0)

    # 1b. The same with the script's DEFAULT -Dest and -PackagesRoot (no arguments but
    # -Source), which every other check here passes explicitly. A backslash lost in the
    # script (a \b turned into a backspace byte, CONTRIBUTING 7) shows only here.
    Reset-Old
    $code = Run-Installer -Defaults
    Check 'defaults: exit 0' ($code -eq 0)
    Check 'defaults: the real copy is updated' ((Hash $copies.real) -eq $newHash)
    Check 'defaults: a Claude package copy is updated' ((Hash $copies.a) -eq $newHash)
    $odd = @(Get-ChildItem $local -Recurse -Directory | Where-Object { $_.Name -match '[\x00-\x1f]' })
    Check 'defaults: no folder with a control character in its name' ($odd.Count -eq 0)

    # 2. One private copy is in use (a running Claude session): Windows lets a
    # running exe be renamed but not overwritten, so it is renamed aside and the
    # new one moved into place. Exit 0; the running server keeps its old file.
    Reset-Old
    $busy = Start-Process (Join-Path $copies.b 'storylight-dev-mcp.exe') -ArgumentList '-t', '127.0.0.1' -WindowStyle Hidden -PassThru
    try {
        Start-Sleep -Milliseconds 500
        $code = Run-Installer
        Check 'in use: exit 0, every copy installed' ($code -eq 0)
        Check 'in use: the copy is replaced' ((Hash $copies.b) -eq $newHash)
        $aside = @(Get-ChildItem $copies.b -Filter 'storylight-dev-mcp.exe.old-*')
        Check 'in use: the old file is renamed aside, one .old- file' ($aside.Count -eq 1)
        Check 'in use: the aside file is still the old build' ($aside.Count -eq 1 -and (Get-FileHash $aside[0].FullName).Hash -eq $oldHash)
        Check 'in use: the running server is still running' (-not $busy.HasExited)
        Check 'in use: the real copy is updated' ((Hash $copies.real) -eq $newHash)
        Check 'in use: the other Claude copy is updated' ((Hash $copies.a) -eq $newHash)
        Check 'not in use: no .old- file is left in the other copies' (@(Get-ChildItem $copies.a -Filter '*.old-*').Count -eq 0)

        # 3. While that server still runs, an .old- file is locked: a second install
        # leaves it, and installs again (a second .old- file for the new copy is not needed
        # when nothing runs it, so only the locked one remains).
        $code = Run-Installer
        Check 'locked leftover: exit 0' ($code -eq 0)
        Check 'locked leftover: still one .old- file, the running one' (@(Get-ChildItem $copies.b -Filter '*.old-*').Count -eq 1)
    } finally {
        Stop-Process -Id $busy.Id -Force -ErrorAction SilentlyContinue
    }
    # 4. Once the server has ended, the next install deletes the stale .old- file.
    Start-Sleep -Milliseconds 500
    $code = Run-Installer
    Check 'stale: exit 0' ($code -eq 0)
    Check 'stale: the .old- file is deleted when no longer locked' (@(Get-ChildItem $copies.b -Filter '*.old-*').Count -eq 0)
    Check 'stale: the copy is still the new build' ((Hash $copies.b) -eq $newHash)
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

if ($failures.Count -gt 0) {
    Write-Host "$($failures.Count) check(s) failed."
    exit 1
}
Write-Host 'all checks passed'
exit 0
