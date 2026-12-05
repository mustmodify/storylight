# Tests the build enforcement (#709) in a throwaway sandbox: nothing here touches the real worktrees, the real dev store
# or C:\ProgramData\StorylightBuild.
#
#   powershell -ExecutionPolicy Bypass -File scripts\test-build-script.ps1 [-RustcWrapper <built rustc-wrapper.exe>]
#
# Take a build lease for the checkout you run it from first (it builds the rustc wrapper and a tiny crate, as a build does).
# The sandbox is a git repo with a dev store, worktrees with fake target\ folders, a copy of tools/build as the
# "installed" folder (its own config.json with a tiny size limit), and the rustc wrapper built from tools/rustc-wrapper.
param([string]$RustcWrapper = '', [string]$BuildScript = '')   # -BuildScript: test another copy of build.ps1 (a red run against the one before a change)
# Continue, not Stop: cargo writes its progress to stderr, which Stop would turn into an error.
$ErrorActionPreference = 'Continue'
$repoRoot = Split-Path -Parent $PSScriptRoot
$failures = @()
function Check([string]$what, [bool]$ok, [string]$detail = '') { if ($ok) { Write-Host "ok    $what" } else { Write-Host "FAIL  $what"; if ($detail) { Write-Host ('      ' + ($detail.Trim() -replace "`n", "`n      ")) }; $script:failures += $what } }
function Run-Ps([string]$cwd, [string[]]$a) {
    Push-Location $cwd
    try { $o = & powershell -NoProfile -ExecutionPolicy Bypass @a 2>&1 | Out-String; return [pscustomobject]@{ Code = $LASTEXITCODE; Out = $o } } finally { Pop-Location }
}
$mcp = Join-Path $env:LOCALAPPDATA 'Storylight\bin\storylight-dev-mcp.exe'

$sb = Join-Path ([IO.Path]::GetTempPath()) "sl-build-script-test-$PID"
Remove-Item -Recurse -Force $sb -ErrorAction SilentlyContinue
$main = Join-Path $sb 'main'; $wt = Join-Path $sb 'wt'; $inst = Join-Path $sb 'install'
New-Item -ItemType Directory -Force -Path $main, $wt, $inst, "$inst\run", "$inst\logs" | Out-Null

# --- the rustc wrapper -----------------------------------------------------------------------------------------------------
if (-not $RustcWrapper) {
    # Built from a copy outside the repo, as install.ps1 does: the repo's own .cargo/config.toml names the installed wrapper.
    $gt = Join-Path ([IO.Path]::GetTempPath()) 'sl-rustc-wrapper-test-target'   # kept between runs
    $srcCopy = Join-Path $sb 'rustc-wrapper-src'
    Copy-Item (Join-Path $repoRoot 'tools\rustc-wrapper') $srcCopy -Recurse -Exclude target
    $env:CARGO_TARGET_DIR = $gt
    Push-Location $srcCopy
    try { & cargo test --release 2>&1 | Out-Null; Check 'the rustc wrapper crate tests pass' ($LASTEXITCODE -eq 0); & cargo build --release 2>&1 | Out-Null } finally { Pop-Location }
    Remove-Item Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    $RustcWrapper = Join-Path $gt 'release\storylight-rustc-wrapper.exe'
}
Copy-Item $RustcWrapper "$inst\rustc-wrapper.exe"

# --- the "installed" folder: the real script and hook, a test config ---------------------------------------------
foreach ($f in 'build.ps1', 'hook.ps1') { Copy-Item (Join-Path $repoRoot "tools\build\$f") "$inst\$f" }
if ($BuildScript) { Copy-Item $BuildScript "$inst\build.ps1" -Force }
function Write-Config([int]$limit) {
    @{ roots = @($main, $wt); limit_gb = $limit } | ConvertTo-Json | Set-Content "$inst\config.json" -Encoding ascii
}
Write-Config 400

# --- a repo, a tiny crate, worktrees ---------------------------------------------------------------------------------------
Push-Location $main
git init -q -b main 2>$null
git config user.email t@t; git config user.name t
New-Item -ItemType Directory -Force -Path src, .cargo, scripts | Out-Null
'[package]
name = "hello"
version = "0.1.0"
edition = "2021"

[workspace]
members = ["costharness"]' | Set-Content Cargo.toml
$mainRs = 'fn main() { if std::env::args().nth(1).as_deref() == Some("class") { let o = std::process::Command::new("powershell").args(["-NoProfile", "-Command", "(Get-Process -Id $PID).PriorityClass"]).output().unwrap(); print!("class={}", String::from_utf8_lossy(&o.stdout).trim()); } else { println!("hi"); } }'
$mainRs | Set-Content src\main.rs
# #1007: a second package named like the cost harness, which keeps its own priority
New-Item -ItemType Directory -Force -Path costharness\src | Out-Null
$mainRs | Set-Content costharness\src\main.rs
"[package]`nname = `"storylight-costharness`"`nversion = `"0.1.0`"`nedition = `"2021`"" | Set-Content costharness\Cargo.toml
"[build]`nrustc-wrapper = `"$($inst -replace '\\','\\')\\rustc-wrapper.exe`"`njobs = 2" | Set-Content .cargo\config.toml
'/target' | Set-Content .gitignore
# worktree.cmd seed is a no-op here: a worktree without target\ would call it.
'@echo off' | Set-Content scripts\worktree.cmd -Encoding ascii
git add -A; git commit -q -m init
# A worktree has one commit of its own, so its branch is NOT in main (retention keeps it); -Landed leaves it at main's tip, as a landed branch is (#725).
function New-Tree([string]$name, [switch]$Landed) {
    $p = Join-Path $wt $name
    git -C $main worktree add -q -b "b-$name" $p main 2>&1 | Out-Null
    if (-not $Landed) { Set-Content (Join-Path $p "work-$name.txt") 'x'; git -C $p add -A 2>&1 | Out-Null; git -C $p commit -q -m work 2>&1 | Out-Null }
    $p
}
function Fake-Target([string]$tree, [int]$ageDays = 0, [int]$mb = 1) {
    $t = Join-Path $tree 'target\debug'
    New-Item -ItemType Directory -Force -Path $t | Out-Null
    $f = Join-Path $t 'x.bin'; [IO.File]::WriteAllBytes($f, (New-Object byte[] ($mb * 1MB)))
    (Get-Item $f).LastWriteTime = (Get-Date).AddDays(-$ageDays)
    (Get-Item (Split-Path $t)).LastWriteTime = (Get-Date).AddMinutes(-$ageDays)
}
Pop-Location

# --- a dev store, and leases in it (through the real MCP server, over stdio) -------------------------------------------
function Mcp([string]$cwd, [string]$tool, $arguments) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo $mcp
    $psi.WorkingDirectory = $cwd; $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true; $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $send = { param($j) $p.StandardInput.WriteLine($j); $p.StandardInput.Flush(); $t = $p.StandardOutput.ReadLineAsync(); if ($t.Wait(15000)) { $t.Result } else { $null } }
    [void](& $send '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}')
    $p.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
    $call = @{ jsonrpc = '2.0'; id = 2; method = 'tools/call'; params = @{ name = $tool; arguments = $arguments } } | ConvertTo-Json -Depth 6 -Compress
    $r = & $send $call
    try { $p.StandardInput.Close() } catch {}
    if (-not $p.WaitForExit(3000)) { $p.Kill() }
    return [string]$r
}
function Lease([string]$agent, [string]$tree) {
    $r = Mcp $main 'build_lease_add' @{ agent = $agent; why = 'test'; worktree_path = $tree; command = 'cargo build'; estimate_min = 10; cold = $false }
    if ($r -match ('\\n(\d+) \| ' + [regex]::Escape($agent))) { return [int]$Matches[1] }
    throw "no lease id in: $r"
}
function Release([int]$id, [string]$agent) { [void](Mcp $main 'build_lease_set' @{ id = $id; agent = $agent; state = 'released' }) }

$B = "$inst\build.ps1"
$first = Lease 'Dev-2' $main; Release $first 'Dev-2'   # makes the store, so the next refusal is about the lease, not the store
function Build([string]$tree, [string[]]$a) { Run-Ps $tree (@('-File', $B) + $a) }

# 1. refusals that need no build
$t1 = New-Tree 'one'
$r = Build $t1 @('metadata'); Check 'a subcommand that is not a build is refused' ($r.Code -eq 2 -and $r.Out -match 'not a build')
$r = Build $t1 @('-Lease', '1', 'test', '--config', 'build.rustc-wrapper=x'); Check '--config is refused' ($r.Code -eq 2 -and $r.Out -match '--config')
$env:RUSTC_WRAPPER = 'sccache'; $r = Build $t1 @('check'); Remove-Item Env:\RUSTC_WRAPPER
Check 'RUSTC_WRAPPER in the environment is refused' ($r.Code -eq 2 -and $r.Out -match 'RUSTC_WRAPPER')
$r = Build $t1 @('check'); Check 'a build without a holding lease is refused' ($r.Code -eq 2 -and $r.Out -match 'lease')

# 2. the rustc wrapper: direct cargo fails with the #709 message, the same through build.ps1 passes
$l1 = Lease 'Dev-2' $t1
Push-Location $t1
$env:CARGO_TARGET_DIR = ''; Remove-Item Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
$direct = & cargo build 2>&1 | Out-String; $directCode = $LASTEXITCODE
Check 'a direct cargo build fails at the rustc wrapper with the #709 message' ($directCode -ne 0 -and $direct -match '#709') $direct
$env:STORYLIGHT_BUILD_RUN = 'forged-0000'
$forged = & cargo build 2>&1 | Out-String; $forgedCode = $LASTEXITCODE
Remove-Item Env:\STORYLIGHT_BUILD_RUN
Check 'a forged run token with no live process fails' ($forgedCode -ne 0 -and $forged -match '#709') $forged
Set-Content "$inst\run\dead-0001.json" '{"pid": 4294967290}'
$env:STORYLIGHT_BUILD_RUN = 'dead-0001'; $dead = & cargo build 2>&1 | Out-String; $deadCode = $LASTEXITCODE; Remove-Item Env:\STORYLIGHT_BUILD_RUN
Check 'a run file naming a dead process fails' ($deadCode -ne 0) $dead
$meta = & cargo metadata --format-version 1 --no-deps 2>&1 | Out-String; Check 'cargo metadata still works directly' ($LASTEXITCODE -eq 0)
Pop-Location
$r = Build $t1 @('-Lease', "$l1", 'build'); Check 'the same build through build.ps1 passes' ($r.Code -eq 0 -and (Test-Path "$t1\target\debug\hello.exe")) $r.Out
Release $l1 'Dev-2'

# 2b. #1007 (JW 254): a build runs at idle priority, and so does everything it starts; the cost harness keeps its own
$l1b = Lease 'Dev-2' $t1
Add-Content "$t1\src\main.rs" '// touch'; Add-Content "$t1\costharness\src\main.rs" '// touch'
$proc = Start-Process powershell -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $B, '-Lease', "$l1b", 'build') -WorkingDirectory $t1 -PassThru -WindowStyle Hidden
$seen = @{}
while (-not $proc.HasExited) {
    # only this tree's compilers: other sessions' builds run on the same machine (and not yet at Idle) while this one does
    foreach ($q in (Get-CimInstance Win32_Process -Filter "Name='rustc.exe'" -ErrorAction SilentlyContinue)) {
        if ([string]$q.CommandLine -notlike "*$t1*") { continue }
        try { $seen["$($q.ProcessId)"] = [string](Get-Process -Id $q.ProcessId -ErrorAction Stop).PriorityClass } catch {}
    }
    Start-Sleep -Milliseconds 20
}
$classes = @($seen.Values | Sort-Object -Unique)
Check 'every rustc of a build through build.ps1 reads the Idle class' ($seen.Count -gt 0 -and $classes.Count -eq 1 -and $classes[0] -eq 'Idle') ("seen $($seen.Count) rustc: " + ($classes -join ','))
Release $l1b 'Dev-2'
$l1c = Lease 'Dev-2' $t1
$r = Build $t1 @('-Lease', "$l1c", 'run', '-p', 'hello', '--', 'class'); Check 'a program run by a build inherits the Idle class' ($r.Code -eq 0 -and $r.Out -match 'class=Idle') $r.Out
$r = Build $t1 @('-Lease', "$l1c", 'run', '-p', 'storylight-costharness', '--', 'class'); Check 'the cost harness keeps its own priority (not lowered)' ($r.Code -eq 0 -and $r.Out -match 'class=Normal') $r.Out
# a caller that runs the script inside its own long-lived shell (& script, not -File) gets that shell back at the class it had
$r = Run-Ps $t1 @('-Command', "& '$B' -Lease $l1c check; 'after=' + (Get-Process -Id `$PID).PriorityClass")
Check 'run inside the caller''s own shell, build.ps1 puts the shell back to the class it had' ($r.Out -match 'after=Normal') $r.Out
Release $l1c 'Dev-2'

# 3. the size limit
$t2 = New-Tree 'two'; Fake-Target $t2 0 3
Write-Config -1   # a limit below zero: anything is over it
$l2 = Lease 'Dev-2' $t2
$r = Build $t2 @('-Lease', "$l2", 'check'); Check 'over the limit after the clean-up, build.ps1 refuses and builds nothing' ($r.Code -eq 2 -and $r.Out -match 'GB' -and -not (Test-Path "$t2\target\debug\hello.exe")) $r.Out
Write-Config 400
Release $l2 'Dev-2'

# 4. a changed protected file stops every build, naming it
function Sha-Lf([string]$f) {
    $t = [IO.File]::ReadAllText($f).Replace("`r`n", "`n")
    (([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($t)) | ForEach-Object { $_.ToString('x2') }) -join '')
}
$manifest = [ordered]@{ dirs = @(); files = [ordered]@{ 'repo:.cargo/config.toml' = (Sha-Lf "$main\.cargo\config.toml") } }
$manifest | ConvertTo-Json -Depth 4 | Set-Content "$inst\manifest.json" -Encoding ascii
Write-Config -1   # so a build that passes the manifest stops at the size limit: no cargo run for this check
$l3 = Lease 'Dev-2' $t1
$r = Build $t1 @('-Lease', "$l3", 'check'); Check 'an unchanged protected file passes the manifest (CRLF checkout or not)' ($r.Out -notmatch "JW's approval" -and $r.Out -match 'GB') $r.Out
Add-Content "$t1\.cargo\config.toml" '# changed'
$r = Build $t1 @('-Lease', "$l3", 'check'); Check 'a byte changed in .cargo/config.toml makes build.ps1 refuse, naming the file' ($r.Code -eq 2 -and $r.Out -match 'config\.toml' -and $r.Out -match "JW's approval") $r.Out
Push-Location $t1; git checkout -q -- .cargo/config.toml; Pop-Location
Write-Config 400
Release $l3 'Dev-2'
Remove-Item "$inst\manifest.json"

# 5. retention
# Dev-2 built a, b, c, d (newest first d); Dev-1 built e; green and staging exist; main has a target; an orphan has one.
$names = 'a', 'b', 'c', 'd', 'e', 'green', 'staging'
$trees = @{}; foreach ($n in $names) { $trees[$n] = New-Tree $n; Fake-Target $trees[$n] 0 1 }
Fake-Target $main 0 1
$orphan = Join-Path $wt 'orphan'; Fake-Target $orphan 0 1
Remove-Item -Recurse -Force "$t1\target", "$t2\target" -ErrorAction SilentlyContinue
$marks = @{ main = "$main\src\keep.txt"; a = "$($trees['a'])\keepme.txt"; deps = "$wt\_deps\x.txt"; pics = "$wt\_pictures\x.txt" }
foreach ($k in $marks.Keys) { New-Item -ItemType Directory -Force -Path (Split-Path $marks[$k]) | Out-Null; Set-Content $marks[$k] 'x' }
foreach ($n in 'a', 'b', 'c', 'd') { $id = Lease 'Dev-2' $trees[$n]; Release $id 'Dev-2'; Start-Sleep -Milliseconds 1100 }
$id = Lease 'Dev-1' $trees['e']; Release $id 'Dev-1'
$r = Build $main @('retain')
Check 'retain keeps each agent its newest 2 and deletes the rest of a dev''s targets' ((Test-Path "$($trees['d'])\target") -and (Test-Path "$($trees['c'])\target") -and -not (Test-Path "$($trees['b'])\target") -and -not (Test-Path "$($trees['a'])\target"))
Check 'retain keeps another agent''s target' (Test-Path "$($trees['e'])\target")
Check 'retain keeps green and staging' ((Test-Path "$($trees['green'])\target") -and (Test-Path "$($trees['staging'])\target"))
Check 'retain deletes the main checkout''s target and a target nobody built from' (-not (Test-Path "$main\target") -and -not (Test-Path "$orphan\target"))
Check 'retain never touches sources, _deps or _pictures, or a worktree and its branch' ((Test-Path $marks.main) -and (Test-Path $marks.a) -and (Test-Path $marks.deps) -and (Test-Path $marks.pics) -and (Test-Path $trees['a']) -and ((git -C $main branch --list 'b-a') -match 'b-a')) "main=$(Test-Path $marks.main) a=$(Test-Path $marks.a) deps=$(Test-Path $marks.deps) pics=$(Test-Path $marks.pics) tree=$(Test-Path $trees['a']) branch=$(git -C $main branch --list 'b-a')"
Check 'retain ran with no switch or prompt' ($r.Code -eq 0 -and $r.Out -match 'deleted')

# 6. a running program keeps its target\
Fake-Target $trees['b'] 0 1
$exe = Join-Path $trees['b'] 'target\debug\sleeper.exe'; Copy-Item "$env:SystemRoot\System32\ping.exe" $exe
$proc = Start-Process $exe -ArgumentList '-n', '60', '127.0.0.1' -PassThru -WindowStyle Hidden
Start-Sleep -Milliseconds 500
# Copying the exe touched the folders: make the target look old again, so only the running program protects it.
(Get-Item "$($trees['b'])\target\debug").LastWriteTime = (Get-Date).AddDays(-30); (Get-Item "$($trees['b'])\target").LastWriteTime = (Get-Date).AddDays(-30)
$r = Build $main @('retain')
Check 'a target with a running exe is skipped and logged as in use' ((Test-Path "$($trees['b'])\target") -and $r.Out -match 'in use by') $r.Out
$proc.Kill(); $proc.WaitForExit(); Start-Sleep -Milliseconds 500
$r = Build $main @('retain')
Check 'once the program exits, the next run deletes it' (-not (Test-Path "$($trees['b'])\target")) $r.Out

# 6b. landed folders are deleted only when the limit would refuse the build (#725). Folders now: green, staging, e (Dev-1),
# c d (Dev-2). Dev-3 gets ua (unmerged, older) and lc (landed, clean, newer): 7 folders, room to spare.
$ua = New-Tree 'ua'; $lc = New-Tree 'landed' -Landed
foreach ($t in $ua, $lc) { Fake-Target $t 0 1 }
foreach ($t in $ua, $lc) { $id = Lease 'Dev-3' $t; Release $id 'Dev-3'; Start-Sleep -Milliseconds 1100 }
$r = Build $main @('retain')
Check 'a landed, clean target is kept while there is room (a fresh worktree has no commits yet)' ((Test-Path "$lc\target") -and (Test-Path "$ua\target")) $r.Out
# Dev-5 has a landed but dirty worktree: 8 folders. Dev-4 then builds in a worktree with none: 9 would exist.
$dd = New-Tree 'dirty' -Landed; Fake-Target $dd 0 1; Set-Content (Join-Path $dd 'wip.txt') 'x'
$id = Lease 'Dev-5' $dd; Release $id 'Dev-5'; Start-Sleep -Milliseconds 1100
$g = New-Tree 'g'
$lgi = Lease 'Dev-4' $g
$r = Build $g @('-Lease', "$lgi", 'check')
Release $lgi 'Dev-4'
Check 'at the limit, the landed clean target goes first and the build runs' ($r.Code -eq 0 -and -not (Test-Path "$lc\target") -and (Test-Path "$g\target")) $r.Out
Check 'a landed but dirty worktree, an unmerged one, and the other agents'' folders are kept' ((Test-Path "$dd\target") -and (Test-Path "$ua\target") -and (Test-Path "$($trees['c'])\target") -and (Test-Path "$($trees['d'])\target") -and (Test-Path "$($trees['e'])\target")) $r.Out
Check 'green and staging never count as landed, though their branches are at main' ((Test-Path "$($trees['green'])\target") -and (Test-Path "$($trees['staging'])\target"))

# 6c. a place for an agent with none (#725). Folders now: green, staging, e, c d, ua, dd, g = 8. Dev-8 has none.
$k = New-Tree 'k'
$lk = Lease 'Dev-8' $k
$r = Build $k @('-Lease', "$lk", 'check')
Release $lk 'Dev-8'
Check 'an agent with no folder is let in when another agent holds two' ($r.Code -eq 0 -and (Test-Path "$k\target")) $r.Out
Check 'it took the oldest folder of the agent holding two' (-not (Test-Path "$($trees['c'])\target") -and (Test-Path "$($trees['d'])\target")) $r.Out
Check 'no other agent lost its only folder, and green and staging stayed' ((Test-Path "$($trees['e'])\target") -and (Test-Path "$ua\target") -and (Test-Path "$dd\target") -and (Test-Path "$g\target") -and (Test-Path "$($trees['green'])\target") -and (Test-Path "$($trees['staging'])\target")) $r.Out

# 6d. every agent holds one: nothing qualifies, the build is refused and nothing more is deleted. Folders: green, staging, e, d, ua, dd, g, k = 8.
$j = New-Tree 'j'
$lj = Lease 'Dev-7' $j
$r = Build $j @('-Lease', "$lj", 'check')
Release $lj 'Dev-7'
Check 'when every agent holds one folder the build is refused, naming the folders' ($r.Code -eq 2 -and $r.Out -match 'limit of 8' -and $r.Out -match [regex]::Escape("$ua\target")) $r.Out
Check 'and no agent''s only folder was deleted to make room' ((Test-Path "$($trees['e'])\target") -and (Test-Path "$($trees['d'])\target") -and (Test-Path "$ua\target") -and (Test-Path "$dd\target") -and (Test-Path "$g\target") -and (Test-Path "$k\target")) $r.Out

# 7. the cap of 8 is in the script's text and nothing overrides it
Check 'the cap of 8 is a constant in build.ps1' ((Get-Content $B -Raw) -match '\$MaxBuilds\s*=\s*8\b')
Check 'no config key or environment variable names the cap' (-not ((Get-Content "$inst\config.json" -Raw) -match 'max') -and -not ((Get-Content $B -Raw) -match 'env:\w*MAX'))
Write-Host 'skipped here (need the real folders): a ninth build folder refused with the folders named, 2-day sweep, green''s files byte-for-byte'

# 8. the hook, fed its JSON directly, and the `if` filters that decide when it runs at all (ordinary calls must not pay for it)
$H = "$inst\hook.ps1"
function Hook([string]$tool, $ti, [string]$cwd = $main) {
    $j = @{ tool_name = $tool; tool_input = $ti; cwd = $cwd } | ConvertTo-Json -Depth 5 -Compress
    return ($j | & powershell -NoProfile -ExecutionPolicy Bypass -File $H 2>&1 | Out-String)
}
# The filters as Claude Code reads them: one rule per handler, `Tool(pattern)`. Shell patterns match the whole command
# text ('*' is any text); Edit patterns are gitignore style on the path as /c/Users/... ('//c/...' absolute, '**/' any depth).
$managed = Get-Content (Join-Path $repoRoot 'tools\build\managed-settings.json') -Raw | ConvertFrom-Json
$filters = @(); foreach ($g in $managed.hooks.PreToolUse) { foreach ($hk in $g.hooks) { if ($hk.if -match '^(\w+)\((.*)\)$') { $filters += [pscustomobject]@{ Tool = $Matches[1]; Pattern = $Matches[2] } } } }
function Glob-Regex([string]$pat) {
    # A shell rule: the whole command text, '*' is any text.
    return '^' + ([regex]::Escape($pat) -replace '\\\*', '.*') + '$'
}
function Edit-Regex([string]$pat) {
    # An Edit rule on a path written /c/Users/...: '//c/...' is absolute, '**/...' is at any depth, '*' stays inside a folder.
    if ($pat.StartsWith('//')) { $prefix = '^'; $body = $pat.Substring(1) } else { $prefix = '^/(.*/)?'; $body = $pat -replace '^\*\*/', '' }
    $r = [regex]::Escape($body) -replace '\\\*\\\*', '.*' -replace '\\\*', '[^/]*'
    return $prefix + $r + '$'
}
function Filter-Runs([string]$tool, $ti) {
    $rule = switch ($tool) { 'Bash' { 'Bash' } 'PowerShell' { 'PowerShell' } default { 'Edit' } }
    foreach ($f in ($filters | Where-Object { $_.Tool -eq $rule })) {
        if ($rule -eq 'Edit') {
            $file = ([string]$ti.file_path) -replace '\\', '/'
            if ($file -match '^([A-Za-z]):') { $file = '/' + $Matches[1].ToLower() + $file.Substring(2) }
            if ([regex]::IsMatch($file, (Edit-Regex $f.Pattern), 'IgnoreCase')) { return $true }
        } else {
            $opt = if ($rule -eq 'PowerShell') { 'IgnoreCase' } else { 'None' }
            if ([regex]::IsMatch([string]$ti.command, (Glob-Regex $f.Pattern), $opt)) { return $true }
        }
    }
    return $false
}
$cfgP = "$main\.cargo\config.toml"
$denyCases = @(
    @('the hook denies cargo test', 'Bash', @{ command = 'cargo test -p x' }),
    @('the hook denies RUSTC_WRAPPER= cargo build', 'PowerShell', @{ command = '$env:RUSTC_WRAPPER=""; cargo build' }),
    @('the hook denies CARGO_TARGET_DIR', 'Bash', @{ command = 'CARGO_TARGET_DIR=x some-tool' }),
    @('the hook denies a direct rustc', 'Bash', @{ command = 'rustc main.rs' }),
    @('the hook denies an Edit of .cargo/config.toml', 'Edit', @{ file_path = $cfgP }),
    @('the hook denies a Write of rust-toolchain.toml', 'Write', @{ file_path = "$main\rust-toolchain.toml" }),
    @('the hook denies an Edit under tools/build', 'Edit', @{ file_path = "$main\tools\build\build.ps1" }),
    @('the hook denies an Edit under tools/rustc-wrapper', 'Edit', @{ file_path = "$main\tools\rustc-wrapper\src\main.rs" }),
    @('the hook denies Set-Content on tools/build/build.ps1', 'PowerShell', @{ command = "Set-Content $main\tools\build\build.ps1 'x'" }),
    @('the hook denies a Bash write to .cargo/config.toml', 'Bash', @{ command = "echo x >> $($main -replace '\\','/')/.cargo/config.toml" }),
    @('the hook denies running install.ps1', 'PowerShell', @{ command = "powershell -File $main\tools\build\install.ps1 -Commit x" }),
    @('the hook denies a write into the install folder', 'PowerShell', @{ command = "Copy-Item x C:\ProgramData\StorylightBuild\build.ps1" }),
    @('the hook denies a write into the managed settings folder', 'Bash', @{ command = 'cp x "C:/Program Files/ClaudeCode/managed-settings.d/50-x.json"' })
)
foreach ($c in $denyCases) {
    $tool = $c[1]; $ti = $c[2]
    # Edit-tool calls must be in a root to count: the cases above are
    Check $c[0] ((Hook $tool $ti) -match 'deny') (Hook $tool $ti)
    Check ("  ... and an if filter makes it run: " + $c[0]) (Filter-Runs $tool $ti)
}
$okCases = @(
    @('the hook allows build.ps1 test', 'PowerShell', @{ command = "powershell -NoProfile -ExecutionPolicy Bypass -File $inst\build.ps1 test -p x" }),
    @('the hook allows an edit of an ordinary file', 'Edit', @{ file_path = "$main\src\main.rs" })
)
foreach ($c in $okCases) { Check $c[0] ((Hook $c[1] $c[2]) -notmatch 'deny') }
Check 'the hook leaves another project alone' ((Hook 'Bash' @{ command = 'cargo test' } 'C:\Users\jw\other-project') -notmatch 'deny')
foreach ($c in @(@('git status', 'Bash', @{ command = 'git status --short' }), @('ls', 'PowerShell', @{ command = 'Get-ChildItem ui' }), @('an ordinary Edit', 'Edit', @{ file_path = "$main\ui\main.js" }), @('an ordinary Write', 'Write', @{ file_path = "C:\Users\jw\storylight-wt\x\docs\a.md" }))) {
    Check ("no if filter runs the hook for " + $c[0]) (-not (Filter-Runs $c[1] $c[2]))
}
# What an ordinary call costs with the filters: nothing (the hook is not started). Without them, every call paid this:
$ms = (Measure-Command { 1..5 | ForEach-Object { '{"tool_name":"Bash","tool_input":{"command":"git status"},"cwd":"x"}' | & powershell -NoProfile -ExecutionPolicy Bypass -File $H | Out-Null } }).TotalMilliseconds / 5
Write-Host ("info  the hook alone costs {0:N0} ms per call when it does run; the if filters keep it from running on ordinary calls" -f $ms)

Remove-Item -Recurse -Force $sb -ErrorAction SilentlyContinue
if ($failures.Count) { Write-Host "$($failures.Count) check(s) failed."; exit 1 }
Write-Host 'All checks passed.'
exit 0
