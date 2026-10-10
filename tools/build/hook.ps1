# Claude Code PreToolUse hook for #709 (C): refuses, at the tool call, what would go around the build script.
#
# Installed to C:\ProgramData\StorylightBuild\hook.ps1 and run from Claude Code's managed settings (a file only an
# administrator can write, which user and project settings cannot override: tools/build/managed-settings.json).
# It reads the tool call as JSON on stdin and answers with a deny decision and the reason, or says nothing (allow).
# It acts only on sessions working under the roots in config.json, so JW's other projects are untouched.
#
# Denied (each with "#709" and what to do instead):
#   * cargo with a compiling subcommand, or rustc, except as `build.ps1 <subcommand> ...` alone on the command line
#   * overriding the rustc wrapper or the repo's build settings: RUSTC_WRAPPER, CARGO_TARGET_DIR, CARGO_HOME, --config build.*
#   * writing a protected file: .cargo/config.toml, rust-toolchain(.toml), tools/build/**, tools/rustc-wrapper/**, and
#     anything under C:\ProgramData\StorylightBuild or the managed settings folder
#   * running install.ps1 (JW runs it, from his own terminal)
# JW lets a change through by creating C:\ProgramData\StorylightBuild\unlock.txt (an administrator-only folder) with an
# ISO time in it: protected writes pass until then. Nothing else is relaxed.
$ErrorActionPreference = 'Stop'

function Deny([string]$why) {
    $out = @{ hookSpecificOutput = @{ hookEventName = 'PreToolUse'; permissionDecision = 'deny'; permissionDecisionReason = "$why (#709, CONTRIBUTING section 0)" } }
    [Console]::Out.Write(($out | ConvertTo-Json -Depth 5 -Compress))
    exit 0
}

try {
    $in = [Console]::In.ReadToEnd() | ConvertFrom-Json
    $cfg = Get-Content (Join-Path $PSScriptRoot 'config.json') -Raw | ConvertFrom-Json
    $roots = @($cfg.roots | ForEach-Object { ($_ -replace '/', '\').TrimEnd('\') })
    function Norm([string]$p) { if (-not $p) { return '' } ($p -replace '/', '\').TrimEnd('\') }
    function InRoots([string]$p) {
        $p = Norm $p
        foreach ($r in $roots) { if ($p -eq $r -or $p.StartsWith($r + '\', [System.StringComparison]::OrdinalIgnoreCase)) { return $true } }
        return $false
    }
    $tool = [string]$in.tool_name
    $cwd = Norm ([string]$in.cwd)

    # The unlock JW can leave for a reviewed change: a future time in unlock.txt.
    $unlocked = $false
    $u = Join-Path $PSScriptRoot 'unlock.txt'
    if (Test-Path $u) {
        $t = [datetime]::MinValue
        if ([datetime]::TryParse((Get-Content $u -Raw).Trim(), [ref]$t) -and $t -gt (Get-Date)) { $unlocked = $true }
    }

    $protectedPath = '(?i)(\.cargo[\\/]config\.toml|rust-toolchain(\.toml)?$|[\\/]tools[\\/]build([\\/]|$)|[\\/]tools[\\/]rustc-wrapper([\\/]|$)|StorylightBuild|[\\/]ClaudeCode[\\/])'

    if ($tool -in 'Edit', 'Write', 'MultiEdit', 'NotebookEdit') {
        $file = [string]($in.tool_input.file_path)
        if (-not $file) { $file = [string]($in.tool_input.notebook_path) }
        $file = Norm $file
        if (-not $file) { exit 0 }
        $isSystem = $file -match '(?i)StorylightBuild|[\\/]ClaudeCode[\\/]'
        if (($isSystem -or ((InRoots $file) -and ($file -match $protectedPath))) -and -not ($unlocked -and -not $isSystem)) {
            Deny "$file is part of the build enforcement and is changed only with JW's own permission (he unlocks it, a reviewed change, then runs install.ps1)"
        }
        exit 0
    }

    if ($tool -in 'Bash', 'PowerShell') {
        $c = [string]$in.tool_input.command
        $mentionsRoot = $false
        foreach ($r in $roots) { if ($c.IndexOf($r, [System.StringComparison]::OrdinalIgnoreCase) -ge 0 -or $c.IndexOf(($r -replace '\\', '/'), [System.StringComparison]::OrdinalIgnoreCase) -ge 0) { $mentionsRoot = $true } }
        if (-not ((InRoots $cwd) -or $mentionsRoot)) { exit 0 }

        # `build.ps1 <args>` alone (optionally through powershell -File), with no second command after it.
        $viaScript = ($c -match '(?i)^\s*(&\s*)?((powershell|pwsh)(\.exe)?\s+(-\w+\s+(Bypass\s+|RemoteSigned\s+)?)*-File\s+)?[''"]?[^\s;&|]*build\.ps1[''"]?(\s|$)') -and ($c -notmatch '[;&|`\r\n]') -and ($c -notmatch '(?i)\bcargo\b')

        if (-not $viaScript) {
            $cargo = '(?i)(^|[\s;&|(`''"])cargo(\.exe)?\s+(\+\S+\s+)?(build|b|test|t|run|r|check|c|clippy|bench|doc|rustc|fix|install)(\s|$)'
            if ($c -match $cargo) { Deny 'Direct cargo is refused. Run it through build.ps1, e.g. powershell -NoProfile -ExecutionPolicy Bypass -File C:\ProgramData\StorylightBuild\build.ps1 test -p <crate>, with a build lease' }
            if (($c -match '(?i)(^|[\s;&|(`''"])rustc(\.exe)?(\s|$)') -and ($c -notmatch '(?i)(-vV|-V|--version|--print)')) { Deny 'Direct rustc is refused. Builds go through build.ps1' }
        }
        if ($c -match '(?i)\b(RUSTC_WRAPPER|CARGO_BUILD_RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|CARGO_TARGET_DIR|CARGO_BUILD_TARGET_DIR|CARGO_HOME|STORYLIGHT_BUILD_RUN)\b' -or $c -match '(?i)--config[\s=]+\S*build\.') {
            Deny 'Overriding the compiler wrapper, the target folder, cargo home, or the build run token is refused'
        }
        if ($c -match '(?i)(&\s*|powershell(\.exe)?\s.*-File\s+|pwsh\s.*-File\s+|\bbash\s+|\bsh\s+|\.\\|cmd\s*/c\s+)[''"]?\S*install\.ps1') {
            Deny 'install.ps1 is run by JW from his own terminal, never by a session'
        }
        $write = '(?i)(Set-Content|Add-Content|Out-File|New-Item|Remove-Item|Copy-Item|Move-Item|Rename-Item|icacls|takeown|attrib|\bcp\b|\bmv\b|\brm\b|\bsed\s+-i|\btee\b|\bdel\b|\bcopy\b|\bmove\b|\bren\b|\berase\b|\brd\b|\brmdir\b|>>?\s*[''"]?\S*)'
        if ($c -match $protectedPath -and $c -match $write -and $c -notmatch '(?i)^\s*git\s') {
            if (-not $unlocked -or $c -match '(?i)StorylightBuild|[\\/]ClaudeCode[\\/]') {
                Deny 'That command writes a protected build-enforcement file (.cargo/config.toml, rust-toolchain, tools/build, tools/rustc-wrapper, C:\ProgramData\StorylightBuild); it needs JW''s own permission'
            }
        }
    }
} catch {
    # A hook that crashes must not stop all work: say so on stderr and allow.
    [Console]::Error.WriteLine("storylight build hook: $($_.Exception.Message)")
}
exit 0
