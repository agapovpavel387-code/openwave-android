# Installs the OpenWave beta APK over USB with adb. This bypasses the Android package-installer
# prompts ("install unknown apps" / Play Protect) and is the most reliable way for testers with a PC.
# Requirements: USB debugging enabled on the phone, the phone authorized for this PC, and adb
# available in PATH or under ANDROID_HOME / %LOCALAPPDATA%\Android\Sdk\platform-tools\adb.exe.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/install-android.ps1
#   powershell -ExecutionPolicy Bypass -File scripts/install-android.ps1 -Apk .\dist\OpenWave-Android-....apk
#   powershell -ExecutionPolicy Bypass -File scripts/install-android.ps1 -Serial R5CT123456A
param(
    [string]$Apk = '',
    [string]$Serial = ''
)
$ErrorActionPreference = 'Stop'

function Find-Adb {
    $cmd = Get-Command adb -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $candidates = @(
        @(
            $(if ($env:ANDROID_HOME) { Join-Path $env:ANDROID_HOME 'platform-tools\adb.exe' }),
            $(if ($env:ANDROID_SDK_ROOT) { Join-Path $env:ANDROID_SDK_ROOT 'platform-tools\adb.exe' }),
            (Join-Path $env:LOCALAPPDATA 'Android\Sdk\platform-tools\adb.exe')
        ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }
    )
    if ($candidates.Count -gt 0) { return (Resolve-Path -LiteralPath $candidates[0]).Path }
    throw 'adb not found. Install Android platform-tools or add adb.exe to PATH.'
}

if (-not $Apk) {
    $repo = Split-Path -Parent $PSScriptRoot
    $searchDirs = @(
        $PSScriptRoot,
        (Join-Path $PSScriptRoot 'dist'),
        (Join-Path $repo 'dist')
    ) | Where-Object { Test-Path -LiteralPath $_ }
    $latest = $searchDirs | ForEach-Object {
        Get-ChildItem -LiteralPath $_ -Filter 'OpenWave-Android-*-arm64-v8a-release.apk' -ErrorAction SilentlyContinue
    } | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $latest) { throw "No release APK found near $PSScriptRoot. Pass -Apk <path>." }
    $Apk = $latest.FullName
}
if (-not (Test-Path -LiteralPath $Apk)) { throw "APK not found: $Apk" }
$Apk = (Resolve-Path -LiteralPath $Apk).Path
$hash = (Get-FileHash -LiteralPath $Apk -Algorithm SHA256).Hash.ToLower()
Write-Host "APK:    $Apk"
Write-Host "SHA256: $hash"

$adb = Find-Adb
$devices = & $adb devices
if ($Serial) { $devices = $devices | Select-String $Serial }
if (-not ($devices | Select-String 'device$')) {
    Write-Host 'No authorized Android device found. Check:'
    Write-Host '  1. USB debugging is enabled (Settings -> About phone -> tap Build number 7 times -> Developer options -> USB debugging).'
    Write-Host '  2. The phone is unlocked and you tapped "Allow" for this PC RSA fingerprint.'
    Write-Host '  3. `adb devices` shows the phone as "device" (not "unauthorized" or "offline").'
    exit 1
}

$argsList = @()
if ($Serial) { $argsList += @('-s', $Serial) }
$argsList += @('install', '-r', $Apk)
& $adb @argsList
if ($LASTEXITCODE -ne 0) {
    Write-Host ''
    Write-Host 'Install failed. Common fixes:'
    Write-Host '  * INSTALL_FAILED_UPDATE_INCOMPATIBLE: a debug/old-key OpenWave is installed. Back up inside the app, uninstall the old app, then install again.'
    Write-Host '  * INSTALL_FAILED_INSUFFICIENT_STORAGE: free space on the phone.'
    Write-Host '  * INSTALL_FAILED_OLDER_SDK: the phone needs Android 8.0+ (arm64).'
    Write-Host '  * If the phone asks about installing via USB / Auto Blocker, allow it in Developer options or Security settings.'
    exit 1
}
Write-Host 'Installed. If this is an upgrade, open OpenWave and check Settings -> About for the version and commit.'
