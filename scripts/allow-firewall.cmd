@echo off
rem One-click wrapper for scripts\allow-firewall.ps1 (self-elevates via UAC).
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0allow-firewall.ps1" %*
if errorlevel 1 pause
