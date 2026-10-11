# Tests the build enforcement (#709) in a throwaway sandbox: nothing here touches the real worktrees, the real dev store
# or C:\ProgramData\StorylightBuild.
#
#   powershell -ExecutionPolicy Bypass -File scripts\test-build-script.ps1 [-RustcWrapper <built rustc-wrapper.exe>]
#
# Take a build lease for the checkout you run it from first (it builds the rustc wrapper and a tiny crate, as a build does).
# The sandbox is a git repo with a dev store, worktrees with fake target\ folders, a copy of tools/build as the
# "installed" folder (its own config.json with a tiny size limit), and the rustc wrapper built from tools/rustc-wrapper.
param([string]$RustcWrapper = '')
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
edition = "2021"' | Set-Content Cargo.toml
'fn main() { println!("hi"); }' | Set-Content src\main.rs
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

# 6b. landed folders go first (#725). Dev-3 has an unmerged branch (oldest), a landed clean one, a landed dirty one (newest).
# Without the landed rule the newest two stay and the unmerged one goes; with it the clean landed one goes instead.
$ua = New-Tree 'ua'; $lc = New-Tree 'landed' -Landed; $dd = New-Tree 'dirty' -Landed
foreach ($t in $ua, $lc, $dd) { Fake-Target $t 0 1 }
Set-Content (Join-Path $dd 'wip.txt') 'x'
foreach ($t in $ua, $lc, $dd) { $id = Lease 'Dev-3' $t; Release $id 'Dev-3'; Start-Sleep -Milliseconds 1100 }
$r = Build $main @('retain')
Check 'a merged-and-clean target goes before an unmerged older one' (-not (Test-Path "$lc\target") -and (Test-Path "$ua\target")) $r.Out
Check 'a merged but dirty worktree is kept' (Test-Path "$dd\target") $r.Out
Check 'the Dev-2 and Dev-1 folders are untouched by it' ((Test-Path "$($trees['c'])\target") -and (Test-Path "$($trees['d'])\target") -and (Test-Path "$($trees['e'])\target"))
$lg1 = New-Tree 'gone' -Landed; Fake-Target $lg1 0 1
Check 'green and staging never count as landed, though their branches are at main' ((Test-Path "$($trees['green'])\target") -and (Test-Path "$($trees['staging'])\target"))
git -C $main worktree remove --force $lg1 2>&1 | Out-Null
Fake-Target $lg1 0 1   # the worktree is gone from git but its folder still holds a target\
$r = Build $main @('retain')
Check 'a target whose worktree git no longer lists is deleted' (-not (Test-Path "$lg1\target")) $r.Out

# 6c. a place for an agent with none (#725). Folders now: green, staging, e (Dev-1), c d (Dev-2), ua dirty (Dev-3). Dev-1 gets a second: 8.
$f2 = New-Tree 'f'; Fake-Target $f2 0 1; $id = Lease 'Dev-1' $f2; Release $id 'Dev-1'; Start-Sleep -Milliseconds 1100
$g = New-Tree 'g'
$lgi = Lease 'Dev-4' $g
$r = Build $g @('-Lease', "$lgi", 'check')
Release $lgi 'Dev-4'
$holders = @{ 'Dev-1' = @($trees['e'], $f2); 'Dev-2' = @($trees['c'], $trees['d']); 'Dev-3' = @($ua, $dd) }
Check 'an agent with no folder is let in when another agent holds two' ($r.Code -eq 0 -and (Test-Path "$g\target")) $r.Out
Check 'it took the oldest folder of an agent holding two' (-not (Test-Path "$($trees['c'])\target") -and (Test-Path "$($trees['d'])\target")) $r.Out
Check 'no agent lost its only folder, and green and staging stayed' ((@($holders.Keys | Where-Object { -not (@($holders[$_] | Where-Object { Test-Path "$_\target" }).Count) }).Count -eq 0) -and (Test-Path "$($trees['green'])\target") -and (Test-Path "$($trees['staging'])\target")) $r.Out

# 6d. every agent holds one: nothing qualifies, the build is refused and nothing more is deleted
Remove-Item -Recurse -Force "$f2\target", "$dd\target"
$h = New-Tree 'h'; Fake-Target $h 0 1; $id = Lease 'Dev-5' $h; Release $id 'Dev-5'
$i = New-Tree 'i'; Fake-Target $i 0 1; $id = Lease 'Dev-6' $i; Release $id 'Dev-6'
$j = New-Tree 'j'
$lj = Lease 'Dev-7' $j
$r = Build $j @('-Lease', "$lj", 'check')
Release $lj 'Dev-7'
Check 'when every agent holds one folder the build is refused, naming the folders' ($r.Code -eq 2 -and $r.Out -match 'limit of 8' -and $r.Out -match [regex]::Escape("$h\target")) $r.Out
Check 'and no agent''s only folder was deleted to make room' ((Test-Path "$($trees['e'])\target") -and (Test-Path "$($trees['d'])\target") -and (Test-Path "$ua\target") -and (Test-Path "$g\target") -and (Test-Path "$h\target") -and (Test-Path "$i\target")) $r.Out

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
