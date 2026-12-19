# Installs the dev-tools MCP server (storylight-dev-mcp) where Claude sessions
# start it from, and proves it did (#573). Run it through dev-mcp-install.cmd
# (which sets -ExecutionPolicy Bypass; this machine's policy blocks plain scripts).
#
# WHY IT LOOKS THE WAY IT DOES (measured 2026-09-12, docs/design/dev-mcp.md
# "Install and the Claude package"): Claude desktop is a packaged app. A session
# starts the server from ${LOCALAPPDATA}\Storylight\bin as the package sees it,
# which is Packages\Claude_<id>\LocalCache\Local\Storylight\bin whenever a file
# exists there, and only falls through to the real folder when it doesn't. Inside
# the package both paths are ONE object, so an install run from a session cannot
# touch the real folder, and one run from a normal shell never reached the
# sessions. So every write and every check here is done by a process started
# OUTSIDE the package (through WMI), wherever this script was started: one path,
# the same result from a session and from JW's own shell.
#
# What it does:  writes the built exe to the real folder AND to every
# Packages\Claude_*\LocalCache\Local\Storylight\bin (made if missing); renames a
# running exe aside (Windows lets a running exe be renamed, not overwritten) so
# running sessions keep their old process and new sessions get the new one; deletes
# stale .old-* / .keep-* files that are no longer locked, and says which it kept;
# then VERIFIES each target: sha256 equals the build's, and a server started from
# that exact path answers MCP initialize + tools/list with the build's version.
# Prints, per target: path, file id, sha, version, tool count.
#
# Build first, under a build lease (leases are made with the build_lease_add tool):
#   storylight-dev-mcp lease-run --agent <you> -- cargo build -j 2 -p storylight-devtools
# Install:  scripts\dev-mcp-install.cmd [-Source <exe>]   (default: target\debug\storylight-dev-mcp.exe of this checkout)
# Done = a session started AFTER this reports the new version; this script cannot see that.
#
# The same install serves the storylight-mcp relay (#709 F): `-Exe storylight-mcp -Source <green's
# target\debug\storylight-mcp.exe>`. Claude Code starts the relay from the command path in %USERPROFILE%\.claude.json,
# so that path must be an installed copy under Storylight\bin, never a target\ folder (a build stops the processes
# it would overwrite, and the build script's retention deletes old target\ folders). The relay has no --version:
# its version is what its initialize answer reports.
#
# Exit: 0 every target installed and verified, 1 no built server, 2 a target failed.
param(
    [Alias('Exe')][string]$ExeName = 'storylight-dev-mcp',   # or storylight-mcp, the relay (#709 F). Not $Exe: PowerShell variables ignore case, and the loop's own $exe would overwrite it
    [string]$Source = (Join-Path (Split-Path -Parent $PSScriptRoot) "target\debug\$ExeName.exe"),
    [string]$LocalAppData = $env:LOCALAPPDATA,   # tests point this at a throwaway folder
    [switch]$Worker,                              # internal: the part that runs outside the package
    [string]$ResultFile = ''
)
$ErrorActionPreference = 'Stop'

if (-not $Worker) {
    if (-not (Test-Path -LiteralPath $Source)) {
        Write-Host "No built server at $Source. Build it first, under a lease:"
        Write-Host "  storylight-dev-mcp lease-run --agent <you> -- cargo build -j 2 -p storylight-devtools"
        exit 1
    }
    $Source = (Resolve-Path -LiteralPath $Source).Path
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) "sl-dev-mcp-install-$PID"
    $log = "$tmp.log"; $res = "$tmp.exit"
    Remove-Item $log, $res -ErrorAction SilentlyContinue
    $self = (Resolve-Path -LiteralPath $PSCommandPath).Path
    $cmd = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$self`" -Worker -Exe `"$ExeName`" -Source `"$Source`" -LocalAppData `"$LocalAppData`" -ResultFile `"$res`" > `"$log`" 2>&1"
    # Through cmd.exe, which does the redirect to the log the entry reads back.
    $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{
        CommandLine = "cmd.exe /c $cmd"; CurrentDirectory = (Split-Path -Parent $self) }
    if ($r.ReturnValue -ne 0) { Write-Host "Could not start the worker outside the package (WMI Create returned $($r.ReturnValue))."; exit 2 }
    $shown = 0
    $deadline = (Get-Date).AddMinutes(3)
    while (-not (Test-Path $res) -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
        if (Test-Path $log) {
            $all = @(Get-Content $log -ErrorAction SilentlyContinue)
            for (; $shown -lt $all.Count; $shown++) { Write-Host $all[$shown] }
        }
    }
    if (Test-Path $log) {
        $all = @(Get-Content $log -ErrorAction SilentlyContinue)
        for (; $shown -lt $all.Count; $shown++) { Write-Host $all[$shown] }
    }
    if (-not (Test-Path $res)) { Write-Host "The worker did not finish in 3 minutes (log: $log)."; exit 2 }
    $code = [int](Get-Content $res -Raw).Trim()
    Remove-Item $log, $res -ErrorAction SilentlyContinue
    exit $code
}

# ---- everything below runs OUTSIDE the package ---------------------------------
# An uncaught error still has to end the entry's wait.
trap { Write-Host "FAIL  $($_.Exception.Message)"; "2" | Set-Content $ResultFile; exit 2 }
$failed = 0
function Say([string]$s) { Write-Host $s }
function Fail([string]$s) { $script:failed++; Write-Host "FAIL  $s" }
function Sha([string]$f) { (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash.ToLowerInvariant() }
function FileId([string]$f) { ((& fsutil file queryfileid $f 2>$null) -join ' ') -replace '^File ID is ', '' }
function IsLocked([string]$f) {
    try { $fs = [IO.File]::Open($f, 'Open', 'Write', 'None'); $fs.Dispose(); return $false } catch { return $true }
}

# Start the exe exactly as a session does, send initialize + tools/list, read both answers.
function Handshake([string]$exe) {
    $r = @{ version = $null; tools = 0; hasLease = $false; error = $null }
    $pr = $null
    try {
        $psi = New-Object System.Diagnostics.ProcessStartInfo $exe
        $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true
        $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
        $pr = [System.Diagnostics.Process]::Start($psi)
        $send = {
            param($j) $pr.StandardInput.WriteLine($j); $pr.StandardInput.Flush()
            $t = $pr.StandardOutput.ReadLineAsync()
            if ($t.Wait(8000)) { $t.Result } else { $null }
        }
        $a = & $send '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"dev-mcp-install","version":"0"}}}'
        if ($a -match '"serverInfo"\s*:\s*\{[^}]*"version"\s*:\s*"([^"]*)"') { $r.version = $Matches[1] } else { $r.error = "no initialize answer: $a" }
        $pr.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}'); $pr.StandardInput.Flush()
        $b = & $send '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'
        if ($b) {
            $r.tools = ([regex]::Matches($b, '"name"\s*:\s*"[a-z_]+"')).Count
            $r.hasLease = $b -match 'build_lease_add'
        } else { $r.error = "no tools/list answer" }
    } catch { $r.error = $_.Exception.Message }
    finally { if ($pr) { try { $pr.StandardInput.Close() } catch {}; if (-not $pr.WaitForExit(3000)) { try { $pr.Kill() } catch {} } } }
    return $r
}

$wantSha = Sha $Source
if ($ExeName -eq 'storylight-dev-mcp') {
    $ver = (& $Source --version 2>&1) -join ' '
    $wantVersion = ($ver -replace '^storylight-dev\s+', '').Trim()
} else {
    $wantVersion = (Handshake $Source).version   # the relay answers initialize without the app running
    $ver = "$ExeName $wantVersion"
}
Say "Source  : $Source"
Say "Version : $ver"
Say "sha256  : $($wantSha.Substring(0, 12))"
$pk = (Get-CimInstance Win32_Process -Filter "ProcessId=$PID" | ForEach-Object { $_.ParentProcessId })
Say "Running outside the package (parent pid $pk); LOCALAPPDATA = $LocalAppData"
$want = Handshake $Source
if ($want.error -or $want.version -ne $wantVersion -or $want.tools -lt 1) { Fail "the source exe itself does not answer a handshake with its own version ($($want.error))"; "2" | Set-Content $ResultFile; exit 2 }

# Targets: the real folder, plus every Claude package's private copy of it.
$targets = @(Join-Path $LocalAppData 'Storylight\bin')
$pkgRoot = Join-Path $LocalAppData 'Packages'
foreach ($p in @(Get-ChildItem -LiteralPath $pkgRoot -Directory -Filter 'Claude_*' -ErrorAction SilentlyContinue)) {
    $targets += Join-Path $p.FullName 'LocalCache\Local\Storylight\bin'
}
if ($targets.Count -eq 1) { Say "No Claude_* package folder under ${pkgRoot}; only the real folder is written." }

foreach ($dir in $targets) {
    Say ""
    Say "== $dir"
    try {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $exe = Join-Path $dir "$ExeName.exe"

        # (Stale aside copies are deleted at the very end, only after every target verified.)
        Remove-Item -LiteralPath "$exe.new" -Force -ErrorAction SilentlyContinue

        if ((Test-Path -LiteralPath $exe) -and (Sha $exe) -eq $wantSha) {
            Say "already the build (same sha256), not rewritten"
        } else {
            $new = "$exe.new"
            Copy-Item -LiteralPath $Source -Destination $new -Force
            try {
                Move-Item -LiteralPath $new -Destination $exe -Force
                Say "installed"
            } catch {
                # In use by a running session: rename it aside, then move the new one in.
                $aside = "$exe.old-$(Get-Date -Format 'yyyyMMdd-HHmmss')"
                try {
                    Move-Item -LiteralPath $exe -Destination $aside -Force
                    Move-Item -LiteralPath $new -Destination $exe -Force
                    Say "installed; the running server keeps $(Split-Path -Leaf $aside) (deleted by a later run once it ends)"
                } catch {
                    Remove-Item -LiteralPath $new -Force -ErrorAction SilentlyContinue
                    if ((-not (Test-Path -LiteralPath $exe)) -and (Test-Path -LiteralPath $aside)) { Move-Item -LiteralPath $aside -Destination $exe -Force -ErrorAction SilentlyContinue }
                    throw
                }
            }
        }

        # Verify this exact path.
        $got = Sha $exe
        $h = Handshake $exe
        Say ("path    : {0}" -f $exe)
        Say ("file id : {0}" -f (FileId $exe))
        Say ("sha256  : {0}" -f $got.Substring(0, 12))
        Say ("version : {0}   tools: {1}" -f $h.version, $h.tools)
        if ($got -ne $wantSha) { Fail "sha256 differs from the build ($($wantSha.Substring(0,12)))" }
        elseif ($h.error) { Fail "handshake: $($h.error)" }
        elseif ($h.version -ne $wantVersion) { Fail "serverInfo.version '$($h.version)' is not the build's '$wantVersion'" }
        elseif ($h.tools -ne $want.tools) { Fail "tools/list gave $($h.tools) tools, the build gives $($want.tools)" }
        else { Say "OK" }
    } catch {
        Fail "$dir : $($_.Exception.Message) (at $($_.InvocationInfo.ScriptLineNumber): $($_.InvocationInfo.Line.Trim()))"
    }
}

Say ""
if ($failed -gt 0) { Say "$failed problem(s): not every target is verified; nothing was cleaned up (the .keep-*/.old-* rollback files stay)."; "2" | Set-Content $ResultFile; exit 2 }

# Every target verified: now delete the aside copies (.old-*, .keep-*) that nothing runs
# any more, and say which stay because a running server holds them.
foreach ($dir in $targets) {
    foreach ($old in @(Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -like "$ExeName.exe.old-*" -or $_.Name -like "$ExeName.exe.keep-*" })) {
        if (IsLocked $old.FullName) { Say "kept    $($old.FullName) (a running server holds it)" }
        else { Remove-Item -LiteralPath $old.FullName -Force; Say "deleted $($old.FullName)" }
    }
}
Say "All $($targets.Count) target(s) verified (sha256 and handshake). Proof of done: a session started after this reports $wantVersion."
"0" | Set-Content $ResultFile
exit 0
