# Measure what one cargo command costs the machine (docs/design/landing-flow.md 4.3).
#
# Runs the command, and every 2 s records to a CSV: the summed working set of the
# build's processes (cargo, rustc, sccache, link, lld-link, cl), available
# memory, total processor time, and free bytes on the drive the command runs on.
# At the end it prints wall time, peak build memory, lowest available memory,
# mean and peak CPU, and the disk the run used. Peak build memory says how many
# builds fit in RAM; mean CPU says how many fit on the cores (a build averaging
# 35% of twelve threads leaves room for a second, one averaging 70% does not).
#
# Usage (from a worktree; the command runs in the current folder):
#   .\scripts\measure-build.ps1 -- cargo test -j 2 -p storylight --no-run
#   .\scripts\measure-build.ps1 -Out C:\temp\run1 -- cargo test -j 2 --no-fail-fast --workspace
#
# Writes <Out>.csv (the samples) and <Out>.log (the command's output, with
# <Out>.log.err beside it for stderr). Out defaults to measure-<time> in %TEMP%.
# The command's exit code is this script's. Take a build lease first; this
# measures a build, it does not queue one.
param(
    [string]$Out,
    [Parameter(ValueFromRemainingArguments = $true)] $Command
)

$Command = @($Command | Where-Object { $_ -ne '--' })
if ($Command.Count -eq 0) { throw "usage: measure-build.ps1 [-Out <path>] -- <command> [args]" }
if (-not $Out) { $Out = Join-Path $env:TEMP ("measure-" + (Get-Date -Format 'yyyyMMdd-HHmmss')) }
$Csv = "$Out.csv"; $Log = "$Out.log"

$buildNames = @('cargo', 'rustc', 'sccache', 'link', 'lld-link', 'cl')
$drive = (Get-Location).Drive.Name
$freeNow = { (Get-PSDrive -Name $drive).Free }

function Quote([string]$a) { if ($a -match '\s') { '"' + $a + '"' } else { $a } }
$argLine = (($Command | Select-Object -Skip 1) | ForEach-Object { Quote ([string]$_) }) -join ' '

"time_s,build_rss_mb,avail_mb,cpu_pct,free_gb" | Set-Content -Encoding ascii $Csv
$freeBefore = & $freeNow
$t0 = Get-Date
$p = Start-Process -FilePath $Command[0] -ArgumentList $argLine -NoNewWindow -PassThru `
    -RedirectStandardOutput $Log -RedirectStandardError "$Log.err"

$null = $p.Handle   # keeps the exit code readable once the process has ended
$rss = @(); $avail = @(); $cpu = @()
while (-not $p.HasExited) {
    $ws = (Get-Process -Name $buildNames -ErrorAction SilentlyContinue | Measure-Object WorkingSet64 -Sum).Sum
    $os = Get-CimInstance Win32_OperatingSystem
    $c = (Get-Counter '\Processor(_Total)\% Processor Time' -ErrorAction SilentlyContinue).CounterSamples[0].CookedValue
    $rssMb = [math]::Round($ws / 1MB); $availMb = [math]::Round($os.FreePhysicalMemory / 1KB)
    $rss += $rssMb; $avail += $availMb; $cpu += $c
    $line = '{0:N0},{1},{2},{3:N0},{4:N1}' -f ((Get-Date) - $t0).TotalSeconds, $rssMb, $availMb, $c, ((& $freeNow) / 1GB)
    Add-Content -Encoding ascii $Csv $line
    Start-Sleep -Milliseconds 1000   # Get-Counter itself takes about 1 s
}
$p.WaitForExit()
$wall = ((Get-Date) - $t0).TotalSeconds
$freeAfter = & $freeNow

function Or0($a, $f) { if ($a.Count) { & $f $a } else { 0 } }
"wall time        : {0:N0} s ({1:N1} min)" -f $wall, ($wall / 60)
"peak build RSS   : {0:N0} MB" -f (Or0 $rss { param($a) ($a | Measure-Object -Maximum).Maximum })
"lowest available : {0:N0} MB" -f (Or0 $avail { param($a) ($a | Measure-Object -Minimum).Minimum })
"mean CPU         : {0:N0} %" -f (Or0 $cpu { param($a) ($a | Measure-Object -Average).Average })
"peak CPU         : {0:N0} %" -f (Or0 $cpu { param($a) ($a | Measure-Object -Maximum).Maximum })
"disk used        : {0:N1} GB (free {1:N1} -> {2:N1} GB on {3}:)" -f (($freeBefore - $freeAfter) / 1GB), ($freeBefore / 1GB), ($freeAfter / 1GB), $drive
"exit code        : $($p.ExitCode)"
"samples          : $Csv ($($cpu.Count) rows); output: $Log"
exit $p.ExitCode
