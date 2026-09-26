# Checks scripts/worktree.ps1 seed (#583) against a throwaway worktree root: it must
# finish when a native command writes to stderr (cargo clean's "Removed N files"),
# which a session's shell takes as an error, and from the .cmd launcher with no
# execution-policy flag of its own. Nothing here touches the real seed or worktrees:
# STORYLIGHT_WT_ROOT points the script at a temp folder.
#
#   .\scripts\test-worktree-seed.ps1
#
# It runs the script in a hosted runspace (as the PowerShell tool runs it: native
# stderr becomes an error record, which with $ErrorActionPreference Stop ended the
# script), twice (the second seed replaces the first), against a source with no
# build (refused), and, when the checkout has scripts\worktree.cmd, through it as a
# child process (as a Bash tool runs it).
$ErrorActionPreference = 'Stop'
$failures = @()
function Check([string]$what, [bool]$ok) { if ($ok) { Write-Host "ok    $what" } else { Write-Host "FAIL  $what"; $script:failures += $what } }
$here = $PSScriptRoot
$cmd = Join-Path $here 'worktree.cmd'
$ps1 = Join-Path $here 'worktree.ps1'

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) "sl-worktree-seed-test-$PID"
Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
$root = Join-Path $tmp 'wt'
$co = Join-Path $tmp 'checkout'
$deps = Join-Path $co 'target\debug\deps'
New-Item -ItemType Directory -Force -Path $root, $deps, (Join-Path $co 'target\release') | Out-Null
# cargo clean refuses a target folder without its CACHEDIR.TAG.
Set-Content -LiteralPath (Join-Path $co 'target\CACHEDIR.TAG') -Value "Signature: 8a477f597d28d172789f06886806bc55`n# This file is a cache directory tag created by cargo."
Set-Content -LiteralPath (Join-Path $deps 'dependency.rlib') -Value 'a third-party crate'
Set-Content -LiteralPath (Join-Path $co 'target\debug\ours.exe') -Value 'one of our binaries'
Set-Content -LiteralPath (Join-Path $co 'target\debug\ours.pdb') -Value 'its symbols'
$env:STORYLIGHT_WT_ROOT = $root
try {
    $seeded = Join-Path $root '_deps'
    # Run the script in a hosted runspace, as the PowerShell tool does: native stderr
    # is an error record there. Returns the error texts. (The runspace shares this
    # process's execution policy; this script does not change it.)
    function Hosted([string]$verb, [string]$arg) {
        $rs = [powershell]::Create()
        [void]$rs.AddCommand($ps1).AddParameter('Action', $verb).AddParameter('Arg', $arg)
        try { [void]$rs.Invoke() } catch { return @($_.Exception.InnerException.Message, $_.Exception.Message | Select-Object -First 1) }
        $e = @($rs.Streams.Error | ForEach-Object { $_.ToString() })
        $rs.Dispose()
        return $e
    }

    # 1. a hosted runspace
    $err = Hosted 'seed' $co
    Check "a hosted seed finishes with no error ($($err -join ' | '))" ($err.Count -eq 0)
    Check 'the seed has the third-party crate' (Test-Path (Join-Path $seeded 'debug\deps\dependency.rlib'))
    Check 'our binaries are not in the seed' (-not (Test-Path (Join-Path $seeded 'debug\ours.exe')) -and -not (Test-Path (Join-Path $seeded 'debug\ours.pdb')))
    Check 'no half-made seed is left' (-not (Test-Path (Join-Path $root '_deps.new')))
    Check 'the source keeps its files (the seed is hard links)' ((Test-Path (Join-Path $deps 'dependency.rlib')) -and (Test-Path (Join-Path $co 'target\debug\ours.exe')))

    # 2. again: the new seed replaces the old
    Set-Content -LiteralPath (Join-Path $deps 'second.rlib') -Value 'another'
    $err = Hosted 'seed' $co
    Check "a second seed finishes with no error ($($err -join ' | '))" ($err.Count -eq 0)
    Check 'the second seed replaced the first (it has the new crate)' (Test-Path (Join-Path $seeded 'debug\deps\second.rlib'))

    # 3. nothing to seed from: refused, and the seed is untouched
    $empty = Join-Path $tmp 'empty'
    New-Item -ItemType Directory -Force -Path (Join-Path $empty 'target') | Out-Null
    $err = Hosted 'seed' $empty
    Check "a source with no build is refused ($($err -join ' | '))" ($err | Where-Object { $_ -match 'no debug build' }).Count -gt 0
    Check 'and the seed is untouched' (Test-Path (Join-Path $seeded 'debug\deps\second.rlib'))

    # 4. the launcher, as a child process with its output taken (as a Bash tool runs
    # it), when the checkout has one
    if (Test-Path $cmd) {
        $p = Start-Process cmd -Wait -PassThru -WindowStyle Hidden -ArgumentList '/c', "`"`"$cmd`" seed `"$co`"`"" `
            -RedirectStandardOutput (Join-Path $tmp 'out.txt') -RedirectStandardError (Join-Path $tmp 'err.txt')
        Check "worktree.cmd seed exits 0 (got $($p.ExitCode))" ($p.ExitCode -eq 0)
        $p = Start-Process cmd -Wait -PassThru -WindowStyle Hidden -ArgumentList '/c', "`"`"$cmd`" seed `"$empty`"`"" `
            -RedirectStandardOutput (Join-Path $tmp 'out2.txt') -RedirectStandardError (Join-Path $tmp 'err2.txt')
        Check 'worktree.cmd seed of a source with no build exits nonzero' ($p.ExitCode -ne 0)
    } else {
        Write-Host 'skip  worktree.cmd is not in this checkout'
    }

    # 5. done (#633): a throwaway repo with its own copy of the script (the script finds its
    # repo from where it lives), so the real worktrees are never in play.
    $repo = Join-Path $tmp 'repo'
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'scripts') | Out-Null
    Copy-Item $ps1 (Join-Path $repo 'scripts\worktree.ps1')
    $git = { param($d, $a) & git -C $d -c user.name=t -c user.email=t@t @a 2>&1 | Out-Null }
    & $git $repo @('init', '-q', '-b', 'main')
    Set-Content -LiteralPath (Join-Path $repo 'a.txt') -Value 'one'
    & $git $repo @('add', '-A')
    & $git $repo @('commit', '-q', '-m', 'first')
    $rps1 = Join-Path $repo 'scripts\worktree.ps1'
    function RunHere([string]$verb, [string]$arg) {
        $p = Start-Process powershell -Wait -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$rps1`"", $verb, $arg `
            -RedirectStandardOutput (Join-Path $tmp 'o.txt') -RedirectStandardError (Join-Path $tmp 'e.txt')
        return @{ code = $p.ExitCode; out = ((Get-Content -Raw (Join-Path $tmp 'o.txt')) + (Get-Content -Raw (Join-Path $tmp 'e.txt'))) }
    }
    $rroot = "$repo-wt"
    $env:STORYLIGHT_WT_ROOT = $rroot
    [void](RunHere 'new' 'feat')
    $wt = Join-Path $rroot 'feat'
    Check 'new made the worktree' (Test-Path (Join-Path $wt '.git'))
    New-Item -ItemType Directory -Force -Path (Join-Path $wt 'target\debug') | Out-Null
    Set-Content -LiteralPath (Join-Path $wt 'target\debug\big.bin') -Value 'build output'
    Set-Content -LiteralPath (Join-Path $wt 'b.txt') -Value 'work'
    $r = RunHere 'done' 'feat'
    Check 'done refuses a tree with uncommitted changes' ($r.code -ne 0 -and (Test-Path $wt))
    & $git $wt @('add', '-A')
    & $git $wt @('commit', '-q', '-m', 'work')
    $r = RunHere 'done' 'feat'
    Check "done refuses a branch that is not in main yet ($($r.out.Trim()))" ($r.code -ne 0 -and (Test-Path $wt) -and ($r.out -match 'not in main'))
    & $git $repo @('merge', '-q', '--ff-only', 'wt/feat')
    $r = RunHere 'done' 'feat'
    Check "done removes a landed worktree ($($r.out.Trim()))" ($r.code -eq 0 -and -not (Test-Path $wt))
    $left = (& git -C $repo branch --list 'wt/feat') -join ''
    Check 'and its branch' ($left -eq '')
    $r = RunHere 'done' 'staging'
    Check 'done never touches staging' ($r.code -ne 0)

    # 6. prune (#633): examples and incremental go, the dependencies stay
    $pc = Join-Path $tmp 'prunable'
    foreach ($d in 'examples', 'incremental', 'deps') {
        New-Item -ItemType Directory -Force -Path (Join-Path $pc "target\debug\$d") | Out-Null
        Set-Content -LiteralPath (Join-Path $pc "target\debug\$d\f.bin") -Value 'x'
    }
    $err = Hosted 'prune' $pc
    Check "prune finishes with no error ($($err -join ' | '))" ($err.Count -eq 0)
    Check 'prune removes examples and incremental' (-not (Test-Path (Join-Path $pc 'target\debug\examples')) -and -not (Test-Path (Join-Path $pc 'target\debug\incremental')))
    Check 'prune keeps the dependencies' (Test-Path (Join-Path $pc 'target\debug\deps\f.bin'))
}
finally {
    Remove-Item Env:STORYLIGHT_WT_ROOT -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($failures.Count) { Write-Host "`n$($failures.Count) failed"; exit 1 }
Write-Host "`nall passed"
