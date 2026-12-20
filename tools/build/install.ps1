# Installs the build enforcement (#709 D). JW runs this from his own terminal; no session does, and the hook denies a
# session that tries. It raises the Windows administrator prompt (UAC): approving it is JW's permission.
#
#   powershell -ExecutionPolicy Bypass -File <checkout>\tools\build\install.ps1 -Commit <sha or branch> [-Repo <checkout>]
#
# It takes tools/build, tools/rustc-wrapper and .cargo/config.toml from the commit you name (not from anyone's working
# folder), so what is installed is exactly what was reviewed. It:
#   1. builds the rustc wrapper (tools/rustc-wrapper) from that commit, in a temp folder outside the repo, with your own cargo;
#   2. writes C:\ProgramData\StorylightBuild\: build.ps1, config.json, hook.ps1, install.ps1, rustc-wrapper.exe, manifest.json,
#      and the run\ and logs\ folders (the only places a normal user may write there);
#   3. writes Claude Code's managed-settings drop-in (C:\Program Files\ClaudeCode\managed-settings.d\50-storylight-build.json):
#      the PreToolUse hook, and allowManagedHooksOnly, so hooks from user, project or plugin settings no longer run;
#   4. records the SHA-256 of every enforcement file in manifest.json. build.ps1 refuses every build when one differs.
# Run it again, from a newer commit, to approve a change. To unlock a reviewed edit meanwhile, put a future time in
# C:\ProgramData\StorylightBuild\unlock.txt (hook.ps1).
param(
    [Parameter(Mandatory = $true)][string]$Commit,
    [string]$Repo = '',
    [string]$Dest = 'C:\ProgramData\StorylightBuild',
    [string]$ManagedDir = 'C:\Program Files\ClaudeCode\managed-settings.d',
    [switch]$Elevated
)
$ErrorActionPreference = 'Stop'
# $PSScriptRoot is empty inside a param() default on Windows PowerShell 5.1, so -Repo is resolved here.
if (-not $Repo) { $Repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot) }

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
    if ($Elevated) { throw 'Could not get administrator rights.' }
    Write-Host 'Asking Windows for administrator rights (approve the prompt)...'
    $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-Commit', "`"$Commit`"", '-Repo', "`"$Repo`"", '-Dest', "`"$Dest`"", '-ManagedDir', "`"$ManagedDir`"", '-Elevated')
    $p = Start-Process powershell -Verb RunAs -ArgumentList $a -Wait -PassThru
    exit $p.ExitCode
}

try {
    $sha = (git -C $Repo rev-parse --verify "$Commit^{commit}").Trim()
    $tmp = Join-Path ([IO.Path]::GetTempPath()) "sl-build-install-$PID"
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    Write-Host "Installing from commit $sha"

    # What the commit holds, exactly.
    $paths = @('tools/build', 'tools/rustc-wrapper', '.cargo/config.toml')
    foreach ($opt in 'rust-toolchain.toml', 'rust-toolchain') { if (git -C $Repo ls-tree --name-only $sha $opt) { $paths += $opt } }
    $tar = Join-Path $tmp 'commit.tar'
    git -C $Repo archive --format=tar -o $tar $sha @paths
    & tar -xf $tar -C $tmp
    $src = $tmp

    # 1. The rustc wrapper, built from that source outside the repo (so no wrapper is in force).
    Write-Host 'Building the rustc wrapper...'
    $env:CARGO_TARGET_DIR = Join-Path $tmp 'wrapper-target'
    $env:RUSTC_WRAPPER = ''
    & cargo build --release --manifest-path (Join-Path $src 'tools\rustc-wrapper\Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw 'the rustc wrapper did not build' }
    Remove-Item Env:\CARGO_TARGET_DIR, Env:\RUSTC_WRAPPER -ErrorAction SilentlyContinue
    $wrapper = Join-Path $tmp 'wrapper-target\release\storylight-rustc-wrapper.exe'

    # 2. The install folder: administrators write, everyone reads; users also write run\ and logs\.
    New-Item -ItemType Directory -Force -Path $Dest, (Join-Path $Dest 'run'), (Join-Path $Dest 'logs') | Out-Null
    & icacls $Dest /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-545:(OI)(CI)RX' | Out-Null
    foreach ($d in 'run', 'logs') { & icacls (Join-Path $Dest $d) /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null }
    foreach ($f in 'build.ps1', 'config.json', 'hook.ps1', 'install.ps1') { Copy-Item (Join-Path $src "tools\build\$f") (Join-Path $Dest $f) -Force }
    Copy-Item $wrapper (Join-Path $Dest 'rustc-wrapper.exe') -Force
    Remove-Item (Join-Path $Dest 'unlock.txt') -Force -ErrorAction SilentlyContinue

    # 3. Claude Code's managed settings.
    # removed 2026-12-20 jw - New-Item -ItemType Directory -Force -Path $ManagedDir | Out-Null
    # removed 2026-12-20 jw - Copy-Item (Join-Path $src 'tools\build\managed-settings.json') (Join-Path $ManagedDir '50-storylight-build.json') -Force

    # 4. The manifest.
    function Sha([string]$f) {
        # Text files are hashed with LF line ends: a checkout may have turned them into CRLF (core.autocrlf), and that is not a change.
        if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { return '-' }
        if ($f -like '*.exe') { return (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash.ToLowerInvariant() }
        $text = [IO.File]::ReadAllText($f).Replace("`r`n", "`n")
        $sha = [Security.Cryptography.SHA256]::Create()
        return (($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($text)) | ForEach-Object { $_.ToString('x2') }) -join '')
    }
    $files = [ordered]@{}
    foreach ($f in 'build.ps1', 'config.json', 'hook.ps1', 'install.ps1', 'rustc-wrapper.exe') { $files["root:$f"] = Sha (Join-Path $Dest $f) }
    $files['repo:.cargo/config.toml'] = Sha (Join-Path $src '.cargo\config.toml')
    foreach ($opt in 'rust-toolchain.toml', 'rust-toolchain') { $files["repo:$opt"] = Sha (Join-Path $src $opt) }
    foreach ($dir in 'tools/build', 'tools/rustc-wrapper') {
        foreach ($rel in (git -C $Repo ls-tree -r --name-only $sha $dir)) { $files["repo:$rel"] = Sha (Join-Path $src ($rel -replace '/', '\')) }
    }
    [ordered]@{ commit = $sha; installed = (Get-Date -Format 's'); dirs = @('tools/build', 'tools/rustc-wrapper'); files = $files } |
        ConvertTo-Json -Depth 5 | Set-Content -Path (Join-Path $Dest 'manifest.json') -Encoding ascii

    Write-Host ''
    Write-Host "Installed commit $sha into $Dest."
    Write-Host "Claude Code reads $ManagedDir when a session starts: running sessions pick it up on restart."
    Write-Host "Reminder: the repo's .cargo/config.toml must name $Dest\rustc-wrapper.exe as the rustc wrapper (it does, in this commit),"
    Write-Host "and worktrees whose .cargo/config.toml or tools/build differ will refuse to build until they merge it."
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
} catch {
    Write-Host "Install failed: $($_.Exception.Message)"
    exit 1
}
if ($Elevated) { Read-Host 'Done. Press Enter to close' | Out-Null }
exit 0
