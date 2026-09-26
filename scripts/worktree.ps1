# Worktree helper (CONTRIBUTING section 1).
#
#   .\scripts\worktree.ps1 new <name>        # worktree <root>\<name> on a new branch wt/<name> from main,
#                                            # its target\ seeded with the already-built third-party crates
#   .\scripts\worktree.ps1 seed [<checkout>] # refresh the seed from a checkout's target\ (default: the
#                                            # staging worktree, after a green staging run)
#   .\scripts\worktree.ps1 staging           # create the staging branch + worktree if missing (seeded)
#   .\scripts\worktree.ps1 prune [<checkout>]  # delete a checkout's target\debug\incremental and examples (default: staging):
#                                            # about a third of a 60 GB staging target, rebuilt on the next run (#633)
#   .\scripts\worktree.ps1 done <name>       # after landing: remove worktree <name>, its target\ and its branch,
#                                            # refused unless wt/<name> is in main and the tree is clean (#633)
#
# <root> is the worktree root, <main checkout>-wt (the dev tools' default).
#
# THE SEED. A first build into an empty target\ compiles ~490 crates (885 s
# measured 2026-08-30). Nearly all are third-party crates that every branch
# builds identically, so `seed` keeps one copy of them, <root>\_deps: a copy of
# a checkout's target\ made of hard links (no extra disk, ~15 s), with our own
# workspace crates removed (`cargo clean -p` for each) and the incremental
# folders dropped. `new` hard-links that into the new worktree's target\, so
# its first build compiles only our crates, from its own sources (179 s
# measured). Each worktree keeps its own target\ after that.
#
# Why not one shared build folder for all worktrees: cargo decides a crate is
# up to date by file times, so a branch whose files are older than another
# branch's last build in the same folder silently reuses THAT branch's
# compiled code (reproduced 2026-08-30: a test binary held a test that was
# only in the other worktree). The seed holds only third-party crates, whose
# source never differs between branches, so reusing them is always right.
#
# Hard links share the file, so a build that rewrites a seeded file in place
# would change the seed too. Cargo writes a third-party crate again only when
# it rebuilds it under the same name (a changed compiler or tracked
# environment variable); if a seeded worktree ever behaves oddly, `seed` again.
param(
    [Parameter(Position = 0, Mandatory = $true)][ValidateSet('new', 'seed', 'staging', 'done', 'prune')] [string]$Action,
    [Parameter(Position = 1)] [string]$Arg
)

$ErrorActionPreference = 'Stop'

# Run a native command (git, cargo) so that what it writes to stderr is shown and
# is NOT an error: only its exit code is, which the caller reads ($LASTEXITCODE).
# git ("Preparing worktree ...") and cargo ("Removed N files", "Blocking waiting for
# file lock") report progress on stderr, and under $ErrorActionPreference Stop a
# host that takes a native command's stderr as error records (a Claude session's
# PowerShell tool) ended this script at the first such line, leaving a half-made
# seed (#583). Stdout is returned.
function Native([scriptblock]$Command) {
    $saved = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $Command 2>&1 | ForEach-Object {
            if ($_ -is [System.Management.Automation.ErrorRecord]) { Write-Host $_.ToString() } else { $_ }
        }
    } finally {
        $ErrorActionPreference = $saved
    }
}

$repo = Split-Path -Parent $PSScriptRoot
$common = (Native { git -C $repo rev-parse --path-format=absolute --git-common-dir } | Select-Object -First 1).Trim()
$main = [System.IO.Path]::GetFullPath((Split-Path -Parent $common))
# STORYLIGHT_WT_ROOT moves the worktree root (and the seed in it) for a test
# (scripts\test-worktree-seed.ps1); nothing else sets it.
$root = if ($env:STORYLIGHT_WT_ROOT) { $env:STORYLIGHT_WT_ROOT } else { "$main-wt" }
$seed = Join-Path $root '_deps'

Add-Type -Namespace SlWt -Name Native -MemberDefinition @'
[DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
public static extern bool CreateHardLink(string lpFileName, string lpExistingFileName, IntPtr lpSecurityAttributes);
'@

# Hard-link every file under $from into $to, skipping incremental folders
# (they hold only our own crates).
function Copy-Linked([string]$from, [string]$to) {
    $from = [System.IO.Path]::GetFullPath($from).TrimEnd('\')
    $n = 0
    Get-ChildItem -LiteralPath $from -Recurse -File -Force | ForEach-Object {
        $rel = $_.FullName.Substring($from.Length + 1)
        if ($rel -match '(^|\\)incremental\\') { return }
        $dst = Join-Path $to $rel
        $dir = Split-Path -Parent $dst
        if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Force $dir | Out-Null }
        if (-not [SlWt.Native]::CreateHardLink($dst, $_.FullName, [IntPtr]::Zero)) {
            throw "could not link $dst -> $($_.FullName) (error $([System.Runtime.InteropServices.Marshal]::GetLastWin32Error()))"
        }
        $n++
    }
    return $n
}


# A checkout's target\debug\examples (every example links the whole library: 18 GB of staging's 60) and
# target\debug\incremental (9 GB) are only caches of work cargo repeats on the next run. Remove them and
# say how much that freed. #633.
function Prune-Target([string]$checkout) {
    $debug = Join-Path (Join-Path $checkout 'target') 'debug'
    $freed = 0
    foreach ($sub in 'examples', 'incremental') {
        $dir = Join-Path $debug $sub
        if (-not (Test-Path -LiteralPath $dir)) { continue }
        $size = (Get-ChildItem -LiteralPath $dir -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
        cmd /c rmdir /s /q "$dir"
        if (Test-Path -LiteralPath $dir) { throw "could not remove $dir (is a build running there?)" }
        $freed += $size
    }
    Write-Host ("pruned {0}: {1:N1} GB freed (examples and incremental; the next build recreates them)" -f $checkout, ($freed / 1GB))
}

function Ensure-Staging {
    $dir = Join-Path $root 'staging'
    Native { git -C $repo rev-parse --verify --quiet refs/heads/staging } | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Native { git -C $repo branch staging main }
        if ($LASTEXITCODE -ne 0) { throw "git branch staging failed" }
        Write-Host "created branch staging at main"
    }
    if (Test-Path (Join-Path $dir '.git')) {
        Write-Host "staging worktree: $dir"
    } else {
        Native { git -C $repo worktree add $dir staging }
        if ($LASTEXITCODE -ne 0) { throw "git worktree add failed" }
        Write-Host "created the staging worktree at $dir"
        Seed-Into $dir
    }
}

function Seed-Into([string]$dir) {
    if (Test-Path $seed) {
        $n = Copy-Linked $seed (Join-Path $dir 'target')
        Write-Host "seeded $dir\target from $seed ($n files): the first build compiles only our crates"
    } else {
        Write-Host "no seed at $seed, so the first build is cold; after a staging run, .\scripts\worktree.ps1 seed"
    }
}

switch ($Action) {
    'staging' { Ensure-Staging }

    'seed' {
        $from = if ($Arg) { $Arg } else { Join-Path $root 'staging' }
        $src = Join-Path $from 'target'
        if (-not (Test-Path (Join-Path $src 'debug'))) { throw "$src has no debug build to seed from" }
        $tmp = "$seed.new"
        if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
        $n = Copy-Linked $src $tmp
        # Our own crates out, by cargo's own list of their files.
        $manifest = Join-Path $repo 'Cargo.toml'
        $json = (Native { cargo metadata --format-version 1 --no-deps --manifest-path $manifest }) -join "`n"
        if ($LASTEXITCODE -ne 0) { Remove-Item -Recurse -Force $tmp; throw "cargo metadata failed; seed not replaced" }
        $names = ($json | ConvertFrom-Json).packages | ForEach-Object { $_.name }
        $pkgs = @(); foreach ($p in $names) { $pkgs += @('-p', $p) }
        Native { cargo clean --manifest-path $manifest --target-dir $tmp @pkgs }
        if ($LASTEXITCODE -ne 0) { Remove-Item -Recurse -Force $tmp; throw "cargo clean failed; seed not replaced" }
        # Uplifted exes, pdbs and .d files at a profile's top level are our binaries.
        Get-ChildItem $tmp -Directory | ForEach-Object {
            Get-ChildItem $_.FullName -File | Where-Object { $_.Extension -in '.exe', '.pdb', '.d' } | Remove-Item -Force
        }
        if (Test-Path $seed) { Remove-Item -Recurse -Force $seed }  # removes links only; the source keeps its files
        Rename-Item $tmp (Split-Path -Leaf $seed)
        Write-Host "seed $seed refreshed from $src ($n files linked, our crates removed)"
        # The seed is done with the source's examples and incremental folders: below 100 GB free they go.
        $free = (Get-PSDrive -Name ([System.IO.Path]::GetPathRoot($src).Substring(0, 1))).Free
        if ($free -lt 100GB) { Prune-Target $from }
    }

    'done' {
        # A landed worktree's target\ is 10 to 100 GB; C: hit 0 bytes free on 2026-09-20 (#633).
        if (-not $Arg) { throw "usage: worktree.ps1 done <name>" }
        if ($Arg -in 'staging', 'green', '_deps') { throw "'$Arg' is not a builder worktree" }
        $dir = Join-Path $root $Arg
        $branch = "wt/$Arg"
        if (-not (Test-Path (Join-Path $dir '.git'))) { throw "no worktree at $dir" }
        $dirty = @(Native { git -C $dir status --porcelain })
        if ($dirty.Count -gt 0) { throw "$dir has uncommitted changes; commit or discard them first:`n$($dirty -join "`n")" }
        Native { git -C $repo merge-base --is-ancestor $branch main } | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "$branch is not in main yet (land it first); nothing removed" }
        $target = Join-Path $dir 'target'
        $before = (Get-PSDrive -Name ([System.IO.Path]::GetPathRoot($dir).Substring(0, 1))).Free
        if (Test-Path $target) {
            # cmd's rmdir is much faster than Remove-Item on a build folder; hard links drop one name each.
            cmd /c rmdir /s /q "$target"
            if (Test-Path $target) { throw "could not remove $target (is a build or an exe still running there?)" }
        }
        Native { git -C $repo worktree remove --force $dir }
        if ($LASTEXITCODE -ne 0) { throw "git worktree remove failed" }
        Native { git -C $repo branch -d $branch }
        if ($LASTEXITCODE -ne 0) { throw "git branch -d $branch failed" }
        $after = (Get-PSDrive -Name ([System.IO.Path]::GetPathRoot($dir).Substring(0, 1))).Free
        Write-Host ("removed worktree {0} and branch {1}; {2:N1} GB freed ({3:N1} GB free now)" -f $dir, $branch, (($after - $before) / 1GB), ($after / 1GB))
    }

    'prune' {
        $from = if ($Arg) { $Arg } else { Join-Path $root 'staging' }
        Prune-Target $from
    }

    'new' {
        if (-not $Arg) { throw "usage: worktree.ps1 new <name>" }
        $dir = Join-Path $root $Arg
        Native { git -C $repo worktree add $dir -b "wt/$Arg" main }
        if ($LASTEXITCODE -ne 0) { throw "git worktree add failed" }
        Seed-Into $dir
    }
}
