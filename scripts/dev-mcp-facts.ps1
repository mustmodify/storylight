# Prints facts about the installed dev-tools MCP server (storylight-dev-mcp) as seen
# from THIS process, and changes nothing (#573). Run it from every context that
# matters and compare the outputs: a Claude desktop session's shell, JW's own
# PowerShell, and the shell of a freshly started session. Different contexts have
# been seen to disagree about the same path (Claude desktop is a packaged app).
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\dev-mcp-facts.ps1 [-Out <file>] [-Handshake]
#
# -Handshake  also starts each installed exe, sends an MCP initialize, and prints the
#             serverInfo.version it answers (what a new session would be told).
param(
    [string]$Out = '',
    [switch]$Handshake
)
$ErrorActionPreference = 'Continue'
$lines = New-Object System.Collections.Generic.List[string]
function Say([string]$s) { $lines.Add($s); Write-Host $s }

Add-Type -Namespace SL -Name Pkg -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
public static extern int GetCurrentPackageFullName(ref int len, System.Text.StringBuilder name);
'@
$len = 256; $sb = New-Object System.Text.StringBuilder 256
$rc = [SL.Pkg]::GetCurrentPackageFullName([ref]$len, $sb)
$pkg = if ($rc -eq 0) { $sb.ToString() } else { "(none: not packaged, rc=$rc)" }

Say "== context =="
Say "when:             $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
Say "user:             $([Environment]::UserName)  pid $PID"
Say "package identity: $pkg"
Say "LOCALAPPDATA:     $env:LOCALAPPDATA"
$chain = @(); $id = $PID
for ($i = 0; $i -lt 6 -and $id; $i++) {
    $p = Get-CimInstance Win32_Process -Filter "ProcessId=$id" -ErrorAction SilentlyContinue
    if (-not $p) { break }
    $chain += "$($p.Name)($($p.ProcessId))"; $id = $p.ParentProcessId
}
Say "process chain:    $($chain -join ' <- ')"

$real = Join-Path $env:LOCALAPPDATA 'Storylight\bin'
$dirs = @($real)
foreach ($pk in Get-ChildItem (Join-Path $env:LOCALAPPDATA 'Packages') -Directory -Filter 'Claude_*' -ErrorAction SilentlyContinue) {
    $dirs += Join-Path $pk.FullName 'LocalCache\Local\Storylight\bin'
}

function Fileid([string]$f) {
    try { (& fsutil file queryfileid $f 2>$null) -join ' ' } catch { '?' }
}
function Hs([string]$exe) {
    # Start the server, send initialize, read the answer's serverInfo.version.
    try {
        $psi = New-Object System.Diagnostics.ProcessStartInfo $exe
        $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true
        $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
        $pr = [System.Diagnostics.Process]::Start($psi)
        $pr.StandardInput.WriteLine('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"facts","version":"0"}}}')
        $pr.StandardInput.Flush()
        $task = $pr.StandardOutput.ReadLineAsync()
        $ans = if ($task.Wait(5000)) { $task.Result } else { '(no answer in 5 s)' }
        try { $pr.Kill() } catch {}
        if ($ans -match '"version"\s*:\s*"([^"]*)"') { $Matches[1] } else { $ans }
    } catch { "(handshake failed: $($_.Exception.Message))" }
}

foreach ($d in $dirs) {
    Say ""
    Say "== folder $d =="
    if (-not (Test-Path -LiteralPath $d)) { Say "(missing)"; continue }
    $di = Get-Item -LiteralPath $d
    Say "folder created $($di.CreationTime.ToString('o'))  modified $($di.LastWriteTime.ToString('o'))  fileid $(Fileid $d)"
    foreach ($f in Get-ChildItem -LiteralPath $d -File) {
        $h = (Get-FileHash -LiteralPath $f.FullName).Hash.Substring(0, 12)
        $ver = ''
        if ($f.Name -eq 'storylight-dev-mcp.exe') { try { $ver = (& $f.FullName --version 2>&1) -join ' ' } catch { $ver = '(--version failed)' } }
        Say ("{0,-44} {1,9} bytes  {2}  sha256 {3}  fileid {4}  {5}" -f $f.Name, $f.Length, $f.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss'), $h, (Fileid $f.FullName), $ver)
        if ($Handshake -and $f.Name -eq 'storylight-dev-mcp.exe') { Say "    handshake serverInfo.version: $(Hs $f.FullName)" }
    }
}

Say ""
Say "== which copy do the running servers hold? (open for write, share none: a running exe refuses) =="
foreach ($d in $dirs) {
    $f = Join-Path $d 'storylight-dev-mcp.exe'
    if (-not (Test-Path -LiteralPath $f)) { continue }
    try {
        $fs = [System.IO.File]::Open($f, 'Open', 'Write', 'None'); $fs.Dispose()
        Say "free   $f"
    } catch { Say "LOCKED $f  ($($_.Exception.InnerException.Message)$($_.Exception.Message.Substring(0,[Math]::Min(60,$_.Exception.Message.Length))))" }
}

Say ""
Say "== running storylight-dev-mcp =="
foreach ($p in Get-CimInstance Win32_Process -Filter "Name='storylight-dev-mcp.exe'") {
    $par = Get-CimInstance Win32_Process -Filter "ProcessId=$($p.ParentProcessId)" -ErrorAction SilentlyContinue
    Say ("pid {0}  started {1}  parent {2}({3})  image {4}  cmd {5}" -f $p.ProcessId, $p.CreationDate.ToString('MM-dd HH:mm:ss'), $par.Name, $p.ParentProcessId, $p.ExecutablePath, $p.CommandLine)
}

Say ""
Say "== what .mcp.json resolves to =="
$mcp = Join-Path (Split-Path -Parent $PSScriptRoot) '.mcp.json'
if (Test-Path $mcp) {
    $cmd = (Get-Content $mcp -Raw | ConvertFrom-Json).mcpServers.'storylight-dev'.command
    $res = [Environment]::ExpandEnvironmentVariables(($cmd -replace '\$\{LOCALAPPDATA\}', '%LOCALAPPDATA%'))
    Say "command in .mcp.json: $cmd"
    Say "expanded here:        $res  exists=$(Test-Path -LiteralPath $res)"
} else { Say "(no .mcp.json at $mcp)" }

if ($Out) { $lines | Set-Content -Encoding utf8 -LiteralPath $Out; Write-Host "written to $Out" }
