# The one way to build, test or run examples (#709, CONTRIBUTING section 0).
#
#   build.ps1 [-Lease <id>] <cargo subcommand> [args]
#   build.ps1 test -p storylight-pipeline lensfun
#   build.ps1 build
#   build.ps1 run --release -p storylight-pipeline --example lens_vs_lr -- <example args>
#   build.ps1 retain                      # the clean-up alone: after a landing, or on a timer later
#
# Run it from inside the worktree you build in. Installed, it lives in C:\ProgramData\StorylightBuild\ (a folder only
# an administrator can write, so no session can change it: tools/build/install.ps1, run by JW). The copy in the repo
# is the reviewed source and does nothing for enforcement until JW installs it.
#
# In order, a build:
#   1. Needs a build lease that is HOLDING and for this worktree (`-Lease <id>`, or the only one that is). The dev's name
#      comes from the lease. The store is read, never written.
#   2. Refuses what would go around the script: a subcommand that is not a cargo compile or run, `--config`, and the
#      environment variables that replace the repo's compiler wrapper, target folder or cargo home.
#   3. Checks the enforcement files against manifest.json (installed only). A mismatch refuses every build.
#   4. Retains: deletes the build folders (target\) beyond the rules below, for real, with no dry run and no prompt.
#   5. Refuses when the Storylight folders total more than the limit in config.json (after step 4 made room).
#   6. Seeds a worktree that has no target\ (scripts\worktree.cmd seed).
#   7. Stops the exes built in THIS worktree's target\; writes the run file the rustc wrapper (rustc-wrapper.exe) looks for; runs
#      `cargo <args>` under `storylight-dev-mcp lease-run`, so the lease's hold cap stops it (CONTRIBUTING 2).
#   8. After a success: cargo-sweep of this worktree's target\ (not green's), and after a green `build` the install of
#      the MCP relay to Storylight\bin (F). Logs the run.
#
# RETENTION (JW, #709: like Capistrano's keep_releases). A "build folder" is a target\ under the roots in config.json,
# the main checkout's included. Each agent keeps the target\ of its two most recently built worktrees; green and staging
# are always kept; the main checkout's target\ goes; a target\ nobody built from (no lease names its worktree) goes. Only
# when the limit would refuse the build (#725): first a target\ whose worktree is already in main and clean (or that git
# no longer lists) goes, then an agent with no build folder takes the place of the oldest folder of an agent holding two
# or more. Never
# deleted: a target\ whose worktree holds a lease, or that a running program uses (it is skipped, logged as in use, and
# counted). Only a folder named target directly inside a worktree is ever deleted, never sources, branches, _deps or
# _pictures. Inside a kept target\ (not green's), build products unused for 2 days go. The limit of 8 build folders is
# the constant below, not a setting: more than 8 after retention refuses the build.
$ErrorActionPreference = 'Stop'

$MaxBuilds = 8        # JW, #709: "that limit of 8 builds needs to be hard-coded". 3 devs x 2, green, staging.
$KeepPerAgent = 2
$SweepDays = 2        # JW: 2 days. Green is never swept (JW's Start-menu shortcut runs its exe).
$AlwaysKept = @('green', 'staging')
$Compiles = @('build', 'b', 'test', 't', 'run', 'r', 'check', 'c', 'clippy', 'bench', 'doc', 'rustc')

$Root = $PSScriptRoot
$Config = Get-Content (Join-Path $Root 'config.json') -Raw | ConvertFrom-Json
$LogFile = Join-Path $Root 'logs\build.log'
$RunDir = Join-Path $Root 'run'

function Say([string]$s) { Write-Host $s }
function Log([string]$s) {
    try {
        New-Item -ItemType Directory -Force -Path (Split-Path $LogFile) | Out-Null
        Add-Content -Path $LogFile -Value ("{0:s} {1}" -f (Get-Date), $s)
    } catch {}
}
function Refuse([string]$why) {
    [Console]::Error.WriteLine("build.ps1 refused: $why")
    Log "REFUSED $why"
    exit 2
}
function Full([string]$p) { [System.IO.Path]::GetFullPath(($p -replace '/', '\')).TrimEnd('\') }
function Under([string]$path, [string]$dir) { $path.StartsWith($dir.TrimEnd('\') + '\', [System.StringComparison]::OrdinalIgnoreCase) }

# --- the arguments -------------------------------------------------------------------------------------------------
# No param() block with attributes: that turns on PowerShell's common parameters, and cargo's `-p` would bind to
# -PipelineVariable.
$rest = @($args)
$Lease = $null
if ($rest.Count -ge 2 -and $rest[0] -eq '-Lease') {
    if ("$($rest[1])" -notmatch '^\d+$') { Refuse '-Lease takes a lease number.' }
    $Lease = [int]$rest[1]
    $rest = @($rest | Select-Object -Skip 2)
}
$RetainOnly = ($rest.Count -eq 1 -and $rest[0] -eq 'retain')
if (-not $RetainOnly) {
    $sub = if ($rest.Count) { [string]$rest[0] } else { 'build' }
    if ($Compiles -notcontains $sub) { Refuse "'$sub' is not a build, test or run subcommand. Allowed: $($Compiles -join ', '), retain." }
    if ($rest | Where-Object { "$_" -like '--config*' }) { Refuse "--config can replace the repo's build settings (#709)." }
    foreach ($name in 'RUSTC_WRAPPER', 'CARGO_BUILD_RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER', 'CARGO_TARGET_DIR', 'CARGO_BUILD_TARGET_DIR', 'CARGO_HOME', 'STORYLIGHT_BUILD_RUN') {
        if ([Environment]::GetEnvironmentVariable($name)) { Refuse "the environment variable $name replaces a repo build setting (#709). Unset it." }
    }
}

# --- where we are, and the dev store ---------------------------------------------------------------------------------
$Top = (git rev-parse --show-toplevel 2>$null)
if (-not $Top) { Refuse 'run it from inside a worktree.' }
$Top = Full $Top
$common = Full (git rev-parse --path-format=absolute --git-common-dir 2>$null)
$Main = Full (Split-Path $common)                       # the main checkout: the folder that holds .git
$Store = Join-Path $common 'storylight-dev.sqlite'
$Sqlite = (Get-Command sqlite3 -ErrorAction SilentlyContinue).Source
if (-not $Sqlite) { $Sqlite = (Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\SQLite*\sqlite3.exe" -ErrorAction SilentlyContinue | Select-Object -First 1).FullName }
if (-not (Test-Path $Store)) { Refuse "no dev store at $Store." }
if (-not $Sqlite) { Refuse 'sqlite3 is not installed, so the lease cannot be checked.' }
function Query([string]$sql) { @(& $Sqlite -readonly -separator '|' $Store $sql) }

# --- 1. the lease --------------------------------------------------------------------------------------------------
$Agent = $null
if (-not $RetainOnly) {
    if ($null -eq $Lease) {
        $mine = @(Query "SELECT id, worktree_path FROM leases WHERE state = 'holding'" | Where-Object { (Full ($_.Split('|', 2)[1])) -eq $Top })
        if ($mine.Count -ne 1) { Refuse "no single holding lease for $Top (found $($mine.Count)). Queue one with build_lease_add, or pass -Lease <id>." }
        $Lease = [int]$mine[0].Split('|', 2)[0]
    }
    $row = @(Query "SELECT agent, state, worktree_path FROM leases WHERE id = $Lease")
    if (-not $row.Count) { Refuse "there is no lease $Lease." }
    $Agent, $state, $leaseTree = ([string]$row[0]).Split('|', 3)
    if ($state -ne 'holding') { Refuse "lease $Lease is $state, not holding. Queue one with build_lease_add and wait until it holds." }
    if ((Full $leaseTree) -ne $Top) { Refuse "lease $Lease is for $leaseTree, and this worktree is $Top." }
}

# --- 3. the enforcement files ------------------------------------------------------------------------------------------
function Sha([string]$f) {
    # Text files are hashed with LF line ends: a checkout may have turned them into CRLF (core.autocrlf), and that is not a change.
    if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { return '-' }
    if ($f -like '*.exe') { return (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash.ToLowerInvariant() }
    $text = [IO.File]::ReadAllText($f).Replace("`r`n", "`n")
    $sha = [Security.Cryptography.SHA256]::Create()
    return (($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($text)) | ForEach-Object { $_.ToString('x2') }) -join '')
}
$ManifestFile = Join-Path $Root 'manifest.json'
$Installed = Test-Path $ManifestFile
function Check-Manifest {
    $m = Get-Content $ManifestFile -Raw | ConvertFrom-Json
    $bad = @()
    $known = @($m.files.PSObject.Properties.Name)
    foreach ($p in $m.files.PSObject.Properties) {
        $kind, $name = $p.Name.Split(':', 2)
        $path = if ($kind -eq 'root') { Join-Path $Root $name } else { Join-Path $Top $name }
        if ((Sha $path) -ne $p.Value) { $bad += $p.Name }
    }
    # A file added under a protected folder is a change too.
    foreach ($dir in $m.dirs) {
        $d = Join-Path $Top $dir
        if (-not (Test-Path $d)) { continue }
        foreach ($f in Get-ChildItem $d -Recurse -File -Force -ErrorAction SilentlyContinue | Where-Object { $_.FullName -notlike '*\target\*' -and $_.FullName -notlike '*\run\*' -and $_.FullName -notlike '*\logs\*' }) {
            $rel = 'repo:' + ($f.FullName.Substring($Top.Length + 1) -replace '\\', '/')
            if ($known -notcontains $rel) { $bad += $rel }
        }
    }
    return $bad
}
if ($Installed -and -not $RetainOnly) {
    $bad = Check-Manifest
    if ($bad.Count) { Refuse ("these changed without JW's approval (#709): " + ($bad -join ', ') + ". JW approves a change by running install.ps1 for it.") }
} elseif (-not $Installed) {
    Say 'build.ps1: not installed (no manifest.json beside it), so the enforcement files are not verified.'
}

# --- 4. retention ----------------------------------------------------------------------------------------------------------
$script:ProcessList = $null
function Users-Of([string]$target) {
    if ($null -eq $script:ProcessList) { $script:ProcessList = @(Get-CimInstance Win32_Process | Select-Object ProcessId, Name, ExecutablePath, CommandLine) }
    foreach ($p in $script:ProcessList) {
        if ($p.ProcessId -eq $PID) { continue }
        if (($p.ExecutablePath -and (Under $p.ExecutablePath $target)) -or ($p.CommandLine -and $p.CommandLine.IndexOf($target + '\', [System.StringComparison]::OrdinalIgnoreCase) -ge 0)) {
            return "$($p.Name) pid $($p.ProcessId)"
        }
    }
    return $null
}
function Worktrees {
    $out = @($Main)
    foreach ($l in (git -C $Main worktree list --porcelain 2>$null)) { if ($l -like 'worktree *') { $out += Full $l.Substring(9) } }
    # Folders under the worktree root that git no longer lists but that still hold a target\ are build folders too.
    foreach ($r in $Config.roots) {
        if ((Full $r) -eq $Main) { continue }
        foreach ($d in (Get-ChildItem $r -Directory -ErrorAction SilentlyContinue)) { if ($d.Name -notlike '_*') { $out += Full $d.FullName } }
    }
    $out | Select-Object -Unique
}
$script:Deleted = @()
$script:Holding = @()
# #725: is this folder's work already in main with nothing left to lose? A worktree whose HEAD is in main and whose tree
# is clean, or one git no longer lists. Never green, staging or the main checkout.
function Is-Landed($f, $listed) {
    if ($f.Main -or $AlwaysKept -contains $f.Leaf) { return $false }
    if ($listed -notcontains $f.Tree) { return $true }
    git -C $f.Tree merge-base --is-ancestor HEAD refs/heads/main 2>$null
    if ($LASTEXITCODE -ne 0) { return $false }
    $dirty = @(git -C $f.Tree status --porcelain 2>$null)
    return ($LASTEXITCODE -eq 0 -and $dirty.Count -eq 0)
}
# Delete one target\ unless a lease holds its worktree or a program uses it. True when it is gone.
function Try-Delete($f, [string]$why = '') {
    if ($script:Holding -contains $f.Tree) { Say "retain: keeping $($f.Target) (a lease holds this worktree)"; return $false }
    $by = Users-Of $f.Target
    if ($by) { Say "retain: skipped $($f.Target): in use by $by"; Log "retain: $($f.Target) in use by $by"; return $false }
    # The only place anything is deleted: a folder named target directly inside a worktree.
    if ((Split-Path $f.Target -Leaf) -ne 'target' -or (Split-Path $f.Target -Parent) -ne $f.Tree) { return $false }
    & cmd /c "rd /s /q `"$($f.Target)`"" 2>$null | Out-Null
    if (Test-Path $f.Target) { Say "retain: could not fully delete $($f.Target)"; return $false }
    $script:Deleted += $f.Target
    Say "retain: deleted $($f.Target) (agent $($f.Agent)$why)"
    return $true
}
function Retain {
    $script:Holding = @(Query "SELECT worktree_path FROM leases WHERE state = 'holding'" | ForEach-Object { Full $_ })
    $holding = $script:Holding
    $listed = @(foreach ($l in (git -C $Main worktree list --porcelain 2>$null)) { if ($l -like 'worktree *') { Full $l.Substring(9) } })
    $owners = @{}   # worktree -> the agent of its latest lease and when
    foreach ($r in (Query "SELECT worktree_path, agent, MAX(COALESCE(started_at, created_at)) FROM leases GROUP BY worktree_path")) {
        $f = $r.Split('|'); $owners[(Full $f[0])] = @($f[1], [long]$f[2])
    }
    $folders = @()
    foreach ($w in Worktrees) {
        $t = Join-Path $w 'target'
        if (-not (Test-Path $t -PathType Container)) { continue }
        $last = (Get-Item $t).LastWriteTimeUtc
        foreach ($s in 'debug', 'release') { $p = Join-Path $t $s; if (Test-Path $p) { $x = (Get-Item $p).LastWriteTimeUtc; if ($x -gt $last) { $last = $x } } }
        $stamp = [DateTimeOffset]::new($last).ToUnixTimeSeconds()
        $owner = '(none)'
        if ($owners.ContainsKey($w)) { $owner = $owners[$w][0]; if ($owners[$w][1] -gt $stamp) { $stamp = $owners[$w][1] } }
        $folders += [pscustomobject]@{ Tree = $w; Target = $t; Agent = $owner; Stamp = $stamp; Leaf = (Split-Path $w -Leaf); Main = ($w -eq $Main) }
    }
    # The newest KeepPerAgent worktrees of each agent stay. Green and staging always stay. Everything else goes, unless
    # a lease holds its worktree or a program uses it.
    $keep = @{}
    foreach ($g in ($folders | Where-Object { -not $_.Main -and $AlwaysKept -notcontains $_.Leaf -and $_.Agent -ne '(none)' } | Group-Object Agent)) {
        $i = 0
        foreach ($f in ($g.Group | Sort-Object Stamp -Descending)) { $i++; if ($i -le $KeepPerAgent) { $keep[$f.Tree] = $true } }
    }
    $kept = @()
    foreach ($f in $folders) {
        if ((-not $f.Main) -and ($AlwaysKept -contains $f.Leaf -or $keep.ContainsKey($f.Tree))) { $kept += $f; continue }
        if (Try-Delete $f) { continue }
        $kept += $f
    }
    return $kept
}

function Sweep-Old([string]$tree) {
    if ((Split-Path $tree -Leaf) -eq 'green') { return }   # green is never swept
    if (-not (Get-Command cargo-sweep -ErrorAction SilentlyContinue)) { return }
    Push-Location $tree
    $ErrorActionPreference = 'Continue'   # cargo-sweep reports on stderr
    try { cargo sweep --time $SweepDays 2>&1 | ForEach-Object { Write-Host $_ } } finally { Pop-Location; $ErrorActionPreference = 'Stop' }
}

$KeptFolders = @(Retain)
if ($RetainOnly) {
    foreach ($f in $KeptFolders) { Sweep-Old $f.Tree }
    Log ("retain: kept $($KeptFolders.Count), deleted $($script:Deleted.Count)")
    Say "retain: $($KeptFolders.Count) build folder(s) kept, $($script:Deleted.Count) deleted."
    exit 0
}

$count = $KeptFolders.Count
if (-not ($KeptFolders | Where-Object { $_.Tree -eq $Top })) { $count++ }   # this build is about to make one
# #725, only when the limit would refuse the build: landed folders go first (HEAD in main, tree clean, or no longer a
# worktree), never this build's own, green, staging or the main checkout, never one a lease holds or a program uses.
if ($count -gt $MaxBuilds) {
    $listed = @(foreach ($l in (git -C $Main worktree list --porcelain 2>$null)) { if ($l -like 'worktree *') { Full $l.Substring(9) } })
    foreach ($f in @($KeptFolders | Sort-Object Stamp)) {
        if ($count -le $MaxBuilds) { break }
        if ($f.Tree -eq $Top -or -not (Is-Landed $f $listed)) { continue }
        if (Try-Delete $f ', landed in main, to make room') {
            $KeptFolders = @($KeptFolders | Where-Object { $_.Tree -ne $f.Tree })
            $count--
        }
    }
}
# Then an agent with no build folder gets a place: the oldest folder of an agent that holds two or more goes. Never an
# agent's only folder, never green, staging or the main checkout, never one a lease holds or a program uses.
if ($count -gt $MaxBuilds -and $Agent -and -not ($KeptFolders | Where-Object { $_.Agent -eq $Agent })) {
    $others = { param($f) (-not $f.Main) -and ($AlwaysKept -notcontains $f.Leaf) -and ($f.Agent -ne '(none)') }
    while ($count -gt $MaxBuilds) {
        $held = @{}
        foreach ($f in ($KeptFolders | Where-Object { & $others $_ })) { $held[$f.Agent] = 1 + [int]$held[$f.Agent] }
        $gone = $null
        foreach ($f in ($KeptFolders | Where-Object { (& $others $_) -and $held[$_.Agent] -ge 2 } | Sort-Object Stamp)) {
            if (Try-Delete $f ", the oldest of an agent with $($held[$f.Agent]), to make room for $Agent") { $gone = $f; break }
        }
        if (-not $gone) { break }
        $KeptFolders = @($KeptFolders | Where-Object { $_.Tree -ne $gone.Tree })
        $count--
    }
}
# Still more than the limit: refuse, and name them. Nothing more is deleted to make room.
if ($count -gt $MaxBuilds) {
    Refuse ("$count build folders would exist, and the limit of $MaxBuilds builds is fixed (JW, #709). They are: " + (($KeptFolders | ForEach-Object { $_.Target }) -join '; ') + '. Ask the Code Reviewer.')
}

# --- 5. the size limit ----------------------------------------------------------------------------------------------------
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
public static class SlSize {
    [StructLayout(LayoutKind.Sequential)] struct FILETIME { public uint lo, hi; }
    [StructLayout(LayoutKind.Sequential)] struct INFO { public uint attrs; public FILETIME c, a, w; public uint volume, sizeHigh, sizeLow, links, indexHigh, indexLow; }
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr sec, uint disp, uint flags, IntPtr tmpl);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetFileInformationByHandle(SafeFileHandle h, out INFO info);
    const long Big = 1L << 20;
    // Bytes under `dir`, a file with several hard links once (the seed links its files into every worktree).
    // Only files over 1 MB are opened to read their link count: that is where the bytes are.
    public static long Total(string dir) {
        var seen = new HashSet<string>();
        long total = 0;
        var stack = new Stack<string>();
        stack.Push(dir);
        while (stack.Count > 0) {
            var d = stack.Pop();
            IEnumerable<FileSystemInfo> entries;
            try { entries = new DirectoryInfo(d).EnumerateFileSystemInfos(); } catch { continue; }
            foreach (var e in entries) {
                try {
                    if ((e.Attributes & FileAttributes.ReparsePoint) != 0) continue;
                    if ((e.Attributes & FileAttributes.Directory) != 0) { stack.Push(e.FullName); continue; }
                    long len = ((FileInfo)e).Length;
                    if (len >= Big) {
                        using (var h = CreateFileW(@"\\?\" + e.FullName, 0x80, 7, IntPtr.Zero, 3, 0, IntPtr.Zero)) {
                            INFO i;
                            if (!h.IsInvalid && GetFileInformationByHandle(h, out i) && i.links > 1) {
                                if (!seen.Add(i.volume + ":" + i.indexHigh + ":" + i.indexLow)) continue;
                            }
                        }
                    }
                    total += len;
                } catch { }
            }
        }
        return total;
    }
}
'@
# A full count took 20 s on 334 GB (2026-10-04): builds that follow each other within 5 minutes reuse the last count,
# unless this run deleted something.
$SizeCache = Join-Path $Root 'logs\size.txt'
$clock = [Diagnostics.Stopwatch]::StartNew()
$gb = $null
if (-not $script:Deleted.Count -and (Test-Path $SizeCache)) {
    $c = (Get-Content $SizeCache -Raw).Trim().Split(' ')
    if ($c.Count -eq 2 -and ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - [long]$c[0]) -lt 300) { $gb = [double]$c[1] }
}
if ($null -eq $gb) {
    $bytes = 0L
    foreach ($r in $Config.roots) { if (Test-Path $r) { $bytes += [SlSize]::Total($r) } }
    $gb = [math]::Round($bytes / 1GB, 1)
    try { New-Item -ItemType Directory -Force -Path (Split-Path $SizeCache) | Out-Null; "$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds()) $gb" | Set-Content $SizeCache -Encoding ascii } catch {}
}
Say ("build.ps1: the Storylight folders total $gb GB (limit $($Config.limit_gb) GB, {0:N1} s)" -f $clock.Elapsed.TotalSeconds)
if ($gb -gt $Config.limit_gb) {
    Refuse "the Storylight folders total $gb GB, over the $($Config.limit_gb) GB limit (JW, #709), and the clean-up could not bring them under. Nothing was built."
}

# --- 6. a warm start ---------------------------------------------------------------------------------------------------
$Target = $Top + '\target\'
if (-not (Test-Path $Target)) {
    Say "build.ps1: seeding $Top (no target\ yet)"
    & cmd /c "`"$Top\scripts\worktree.cmd`" seed"
}

# --- 7. stop what this worktree built, then build ---------------------------------------------------------------------------
function Built-Here($proc) {
    $path = $null
    try { $path = $proc.Path } catch {}
    return $path -and $path.StartsWith($Target, [System.StringComparison]::OrdinalIgnoreCase)
}
foreach ($p in Get-Process storylight -ErrorAction SilentlyContinue) {
    if (-not (Built-Here $p)) { continue }
    Say "build.ps1: asking $($p.ProcessName) (pid $($p.Id)) to close"
    [void]$p.CloseMainWindow()
    if (-not $p.WaitForExit(15000)) { Refuse "Storylight (pid $($p.Id), $($p.Path)) is still open. Close it, then build again." }
}
foreach ($p in Get-Process storylight-mcp -ErrorAction SilentlyContinue) {
    if (-not (Built-Here $p)) { continue }
    Say "build.ps1: stopping the MCP relay (pid $($p.Id))"
    try { Stop-Process -Id $p.Id -ErrorAction Stop } catch {}
}
Start-Sleep -Milliseconds 300  # let the file locks release before cargo touches the exe

# The green worktree's build becomes JW's exe: it must carry the bundled models (app/src-tauri/build.rs).
$IsGreen = (Split-Path -Leaf $Top) -eq 'green'
if ($IsGreen) { $env:STORYLIGHT_BUNDLE_MODELS = '1' }

$mcp = Join-Path $env:LOCALAPPDATA 'Storylight\bin\storylight-dev-mcp.exe'
if (-not (Test-Path $mcp)) { Refuse "$mcp is not installed (scripts\dev-mcp-install.cmd)." }

# The run file is what the rustc wrapper checks: this process's id, which is alive for exactly as long as the build runs.
$Token = [guid]::NewGuid().ToString('N')
New-Item -ItemType Directory -Force -Path $RunDir | Out-Null
foreach ($old in Get-ChildItem $RunDir -Filter '*.json' -ErrorAction SilentlyContinue) {   # leftovers of a killed run
    if ($old.LastWriteTime -lt (Get-Date).AddDays(-1)) { Remove-Item $old.FullName -Force -ErrorAction SilentlyContinue }
}
$RunFile = Join-Path $RunDir "$Token.json"
@{ pid = $PID; agent = $Agent; lease = $Lease; worktree = $Top; started = (Get-Date -Format 's') } | ConvertTo-Json | Set-Content -Path $RunFile -Encoding ascii
$env:STORYLIGHT_BUILD_RUN = $Token

$cargoArgs = @(if ($rest.Count) { $rest } else { 'build' })   # @(...): a single word must stay an array, or it splats letter by letter
Say "build.ps1: $Agent, lease $Lease, cargo $($cargoArgs -join ' ')"
# #1007 (JW 254, store 231: "YES! Good idea!"): JW's Storylight and everything else he uses gets the machine first, so a build
# or test runs in the IDLE priority class. Everything started below this point (lease-run, cargo, the compilers, the linkers,
# the test binaries) inherits it. Only the cost harness keeps its own priority: its runs measure load on purpose.
# The class this process had is put back when the script ends (the outer finally below): run in a long-lived shell, the script is that
# shell's own process, which must not stay Idle afterwards.
$priorClass = $null
if (-not ($cargoArgs | Where-Object { "$_" -like '*storylight-costharness*' })) {
    try { $priorClass = (Get-Process -Id $PID).PriorityClass; (Get-Process -Id $PID).PriorityClass = 'Idle'; Say 'build.ps1: running at idle priority (JW 254)' } catch { Say "build.ps1: could not lower the priority: $($_.Exception.Message)" }
}
try {
try {
    & $mcp lease-run --agent $Agent -- cargo @cargoArgs
    $built = $LASTEXITCODE
} finally {
    Remove-Item $RunFile -Force -ErrorAction SilentlyContinue
    Remove-Item Env:\STORYLIGHT_BUILD_RUN -ErrorAction SilentlyContinue
}

# --- 8. after a success ------------------------------------------------------------------------------------------------------
if ($built -eq 0) {
    Sweep-Old $Top
    # F: JW's relay runs from an installed copy, never from a target\ (which retention deletes and a build overwrites).
    $relay = Join-Path $Top 'target\debug\storylight-mcp.exe'
    if ($IsGreen -and ($sub -eq 'build' -or $sub -eq 'b') -and (Test-Path $relay)) {
        Say 'build.ps1: installing the MCP relay from the green build'
        & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Top 'scripts\dev-mcp-install.ps1') -Exe storylight-mcp -Source $relay
    }
}
$after = [math]::Round(([SlSize]::Total($Top + '\target')) / 1GB, 1)
Log ("{0} lease {1} {2} cargo {3} exit {4}; Storylight folders {5} GB before; this target {6} GB after; build folders {7}; deleted: {8}" -f $Agent, $Lease, $Top, ($cargoArgs -join ' '), $built, $gb, $after, $count, ($script:Deleted -join ','))
exit $built
} finally {
    if ($priorClass) { try { (Get-Process -Id $PID).PriorityClass = $priorClass } catch {} }
}
