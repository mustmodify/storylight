# Measure what one cargo command costs the machine (docs/design/landing-flow.md 4.3).
#
# Runs the command, and every 2 s records to a CSV: the summed working set of the
# command's process tree (cargo, rustc, linkers, test binaries), available
# memory, the whole machine's processor time, the build's own processor share,
# and free bytes on the drive the command runs on. At the end it prints wall
# time, peak build memory, lowest available memory, mean and peak CPU for both,
# and the disk the run used. Peak build memory says how many builds fit in RAM;
# the build's own CPU share says how many fit on the cores (a build averaging
# 35% of twelve threads leaves room for a second, one averaging 70% does not).
# The machine total (cpu_pct) includes everything else running and is context
# only. build_cpu_pct counts CPU time the build's processes used between
# samples, over elapsed time x logical cores; a process that exits between two
# samples loses its last slice, so it reads slightly low.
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

$drive = (Get-Location).Drive.Name
$freeNow = { (Get-PSDrive -Name $drive).Free }

function Quote([string]$a) { if ($a -match '\s') { '"' + $a + '"' } else { $a } }
$argLine = (($Command | Select-Object -Skip 1) | ForEach-Object { Quote ([string]$_) }) -join ' '

"time_s,build_rss_mb,avail_mb,cpu_pct,build_cpu_pct,free_gb" | Set-Content -Encoding ascii $Csv
$freeBefore = & $freeNow
$t0 = Get-Date
$p = Start-Process -FilePath $Command[0] -ArgumentList $argLine -NoNewWindow -PassThru `
    -RedirectStandardOutput $Log -RedirectStandardError "$Log.err"

$null = $p.Handle   # keeps the exit code readable once the process has ended
$cores = [Environment]::ProcessorCount
$seen = @{}; $lastT = $t0
$rss = @(); $avail = @(); $cpu = @(); $bcpu = @()
while (-not $p.HasExited) {
    # The command's own process tree (cargo, rustc, linkers, test binaries), so a
    # build another session runs at the same time is not counted as ours. The
    # repo's rustc wrapper (sccache) runs compiles from its own server process, so
    # that server and its children count too; a compile another session sends it
    # at the same time is then counted as ours (the numbers read high, not low).
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name
    $ids = @{ $p.Id = $true }
    foreach ($r in $all) { if ($r.Name -like 'sccache*') { $ids[[int]$r.ProcessId] = $true } }
    $grew = $true
    while ($grew) {
        $grew = $false
        foreach ($r in $all) { if ($ids.ContainsKey([int]$r.ParentProcessId) -and -not $ids.ContainsKey([int]$r.ProcessId)) { $ids[[int]$r.ProcessId] = $true; $grew = $true } }
    }
    $procs = @(Get-Process -Id @($ids.Keys) -ErrorAction SilentlyContinue)
    $ws = ($procs | Measure-Object WorkingSet64 -Sum).Sum
    $used = 0.0
    foreach ($q in $procs) {
        try {
            $t = $q.TotalProcessorTime.TotalSeconds
            $key = "$($q.Id)-$($q.StartTime.Ticks)"
            # A process already running when we started (the sccache server) counts
            # only what it does from now on; one started since counts from zero.
            $base = if ($seen.ContainsKey($key)) { $seen[$key] } elseif ($q.StartTime -lt $t0) { $t } else { 0 }
            $used += $t - $base
            $seen[$key] = $t
        } catch {}
    }
    $now = Get-Date
    $span = ($now - $lastT).TotalSeconds; $lastT = $now
    $b = if ($span -gt 0) { 100.0 * $used / ($span * $cores) } else { 0 }
    $os = Get-CimInstance Win32_OperatingSystem
    $c = (Get-Counter '\Processor(_Total)\% Processor Time' -ErrorAction SilentlyContinue).CounterSamples[0].CookedValue
    $rssMb = [math]::Round($ws / 1MB); $availMb = [math]::Round($os.FreePhysicalMemory / 1KB)
    $rss += $rssMb; $avail += $availMb; $cpu += $c; $bcpu += $b
    $line = '{0:N0},{1},{2},{3:N0},{4:N0},{5:N1}' -f ((Get-Date) - $t0).TotalSeconds, $rssMb, $availMb, $c, $b, ((& $freeNow) / 1GB)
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
"build CPU        : mean {0:N0} %, peak {1:N0} % of {2} logical cores (the build's own processes)" -f (Or0 $bcpu { param($a) ($a | Measure-Object -Average).Average }), (Or0 $bcpu { param($a) ($a | Measure-Object -Maximum).Maximum }), $cores
"machine CPU      : mean {0:N0} %, peak {1:N0} % (everything running, context only)" -f (Or0 $cpu { param($a) ($a | Measure-Object -Average).Average }), (Or0 $cpu { param($a) ($a | Measure-Object -Maximum).Maximum })
"disk used        : {0:N1} GB (free {1:N1} -> {2:N1} GB on {3}:)" -f (($freeBefore - $freeAfter) / 1GB), ($freeBefore / 1GB), ($freeAfter / 1GB), $drive
"exit code        : $($p.ExitCode)"
"samples          : $Csv ($($cpu.Count) rows); output: $Log"
exit $p.ExitCode
