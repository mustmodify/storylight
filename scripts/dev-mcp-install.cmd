@echo off
rem Installs the dev-tools MCP server (storylight-dev-mcp) for every Claude session.
rem Double-click it, or run:  scripts\dev-mcp-install.cmd [-Source <built exe>]
rem See scripts\dev-mcp-install.ps1 and docs\design\dev-mcp.md ("Install and the Claude package").
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0dev-mcp-install.ps1" %*
exit /b %ERRORLEVEL%
