# Run tests, or one example, outside the build script.
#
# JW, 2026-10-04: "Unblock devs so they can run tests manually outside the
# build script, including subsets of tests." Direct cargo is denied by the
# shared Claude settings (CONTRIBUTING section 0), so tests go through here.
# It works on the checkout you call it from, so run the main checkout's copy
# from your own worktree:
#
#   $t = 'C:\Users\jw\storylight\scripts\test.ps1'
#   powershell -ExecutionPolicy Bypass -File $t --workspace --no-fail-fast
#   powershell -ExecutionPolicy Bypass -File $t -p storylight-pipeline lensfun
#   powershell -ExecutionPolicy Bypass -File $t -p storylight-pipeline lensfun -- --exact some::test
#   powershell -ExecutionPolicy Bypass -File $t example hdr_dng_render -p storylight-pipeline --release -- <its args>
#
# Everything after the optional `example <name>` goes to cargo unchanged. Take
# a build lease first, as for any build (CONTRIBUTING section 2).
# SL_TEST_DRYRUN=1 prints the cargo command instead of running it.

$cargoArgs = @($args)
if ($cargoArgs.Count -ge 2 -and $cargoArgs[0] -eq 'example') {
    $cargoArgs = @('run', '--example', $cargoArgs[1]) + $cargoArgs[2..($cargoArgs.Count)]
} else {
    $cargoArgs = @('test') + $cargoArgs
}
$cargoArgs = @($cargoArgs | Where-Object { $null -ne $_ })

# #1007 (JW 254): tests run in the IDLE priority class, so JW's Storylight gets the machine first; what is started below
# inherits it (the installed build.ps1 lowers its own process too). Only the cost harness keeps its own priority.
# The class this process had, put back when the script ends: a dev calls this from a long-lived shell (the script then runs in that
# shell's own process), which must not stay Idle afterwards.
$priorClass = $null
if (-not ($cargoArgs | Where-Object { "$_" -like '*storylight-costharness*' })) {
    try { $priorClass = (Get-Process -Id $PID).PriorityClass; (Get-Process -Id $PID).PriorityClass = 'Idle' } catch { Write-Host "could not lower the priority: $($_.Exception.Message)" }
}

try {
    Write-Host "cargo $($cargoArgs -join ' ')"
    if ($env:SL_TEST_DRYRUN) { exit 0 }
    # Once JW has installed the build enforcement (#709), the rustc wrapper refuses a cargo that build.ps1 did not start: go through it.
    $installed = 'C:\ProgramData\StorylightBuild\build.ps1'
    if (Test-Path $installed) {
        & powershell -NoProfile -ExecutionPolicy Bypass -File $installed @cargoArgs
        exit $LASTEXITCODE
    }
    & cargo @cargoArgs
    exit $LASTEXITCODE
} finally {
    if ($priorClass) { try { (Get-Process -Id $PID).PriorityClass = $priorClass } catch {} }
}
