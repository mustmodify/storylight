@echo off
rem Runs scripts\worktree.ps1 from any shell or session (cmd, Bash, PowerShell), where
rem a bare "powershell -File" is refused by the execution policy (#583):
rem   scripts\worktree.cmd new <name> | seed [<checkout>] | staging
rem See scripts\worktree.ps1 and CONTRIBUTING.md section 1.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0worktree.ps1" %*
exit /b %ERRORLEVEL%
