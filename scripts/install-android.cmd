@echo off
rem Installs the newest release APK in dist\ over USB with adb.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-android.ps1" %*
if errorlevel 1 pause
