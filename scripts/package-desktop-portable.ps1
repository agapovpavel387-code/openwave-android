# Packages the Windows Desktop Companion portable zip:
#   dist/OpenWave-Windows-Desktop-Companion-<version>-x64-portable.zip
#
# The companion is an Experimental Beta: unsigned, portable only, not self-updating, Windows x64.
# Build the executable first:
#   cargo build --release --locked
# then run:
#   powershell -ExecutionPolicy Bypass -File scripts/package-desktop-portable.ps1
#
# Use -Exe to point at a release executable built in a different CARGO_TARGET_DIR.

param(
    [string]$Exe = '',
    [string]$Version = ''
)

$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

if (-not $Version) {
    $line = Select-String -Path (Join-Path $Repo 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $line) { throw 'Could not read version from Cargo.toml' }
    $Version = $line.Matches[0].Groups[1].Value
}

if (-not $Exe) {
    $candidates = @()
    if ($env:CARGO_TARGET_DIR) { $candidates += (Join-Path $env:CARGO_TARGET_DIR 'release\openwave.exe') }
    $candidates += (Join-Path $Repo 'target\release\openwave.exe')
    $Exe = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
}
if (-not $Exe -or -not (Test-Path -LiteralPath $Exe)) {
    throw 'Release executable not found. Run "cargo build --release --locked" first or pass -Exe <path>.'
}
$Exe = (Resolve-Path -LiteralPath $Exe).Path

$Dist = Join-Path $Repo 'dist'
if (-not (Test-Path -LiteralPath $Dist)) { New-Item -ItemType Directory -Force -Path $Dist | Out-Null }

$assetBase = "OpenWave-Windows-Desktop-Companion-$Version-x64-portable"
$stageRoot = Join-Path $Dist $assetBase
$stage = Join-Path $stageRoot 'OpenWave-Desktop-Companion'
if (Test-Path -LiteralPath $stageRoot) { Remove-Item -LiteralPath $stageRoot -Recurse -Force }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

Copy-Item -LiteralPath $Exe -Destination (Join-Path $stage 'openwave.exe') -Force
foreach ($f in @('README.md', 'NOTICE', 'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md', 'CHANGELOG.md')) {
    Copy-Item -LiteralPath (Join-Path $Repo $f) -Destination (Join-Path $stage $f) -Force
}
foreach ($f in @('PRIVACY.md', 'BETA.md', 'SYNC_PROTOCOL.md', 'DIAGNOSTICS.md', 'PC_AUDIO_DOWNLOAD.md')) {
    Copy-Item -LiteralPath (Join-Path $Repo "docs\$f") -Destination (Join-Path $stage $f) -Force
}
foreach ($f in @('allow-firewall.ps1', 'allow-firewall.cmd', 'sync-lan-bridge.mjs')) {
    Copy-Item -LiteralPath (Join-Path $Repo "scripts\$f") -Destination (Join-Path $stage $f) -Force
}

$readmeFirst = @"
OpenWave Windows Desktop Companion - Experimental Beta
======================================================

Version: $Version (source tree: https://github.com/agapovpavel387-code/openwave-android)
This is an UNOFFICIAL, UNSIGNED, portable Experimental Beta companion for OpenWave Android.
It is NOT an official upstream OpenWave release. It is not self-updating and has no installer.

Why this build exists
---------------------
It adds the Desktop sync host (QR/link + UDP discovery on port 41286), PC-audio media server and
LAN helpers needed by the OpenWave Android beta. Upstream OpenWave 0.2.7 has no sync support and
cannot pair with the Android app.

Run
---
1. Extract the whole zip to a folder you can write to.
2. Run openwave.exe. Windows SmartScreen may warn because the build is unsigned; choose
   More info -> Run anyway only after checking SHA-256 against the release SHA256SUMS file.
3. Allow openwave.exe through Windows Firewall for the network profile you use (Private network
   is recommended). As administrator you can run:
     powershell -ExecutionPolicy Bypass -File allow-firewall.ps1 -Action allow
     powershell -ExecutionPolicy Bypass -File allow-firewall.ps1 -Action status
4. In OpenWave: Settings -> Storage -> Sync with Android -> Open. Keep the window open while
   pairing. On the phone open Sync with PC and connect to this PC (or scan the QR code).

Compatibility and privacy
-------------------------
- Use OpenWave Android 0.2.9-beta.1 (or another build explicitly using Sync Protocol v1) with
  this companion. The Android APK is distributed separately in the same GitHub pre-release.
- While the Desktop sync window is open, a plaintext UDP beacon (port 41286) is broadcast on the
  local subnet with the PC name and a one-time link containing the sync token. Any device in the
  same L2 network segment can see it and spoof it. Confirm only the 6-digit SAS code shown on
  the real PC screen, and do not open the sync window on shared/guest networks.
- This beta.7 build fixes the stale footer: the pairing token is in the QR code AND in the
  plaintext UDP discovery beacon; the Desktop confirmation dialog now also shows the host IP.
  Check the 6-digit SAS code against the real PC screen (see PRIVACY.md and BETA.md).
- No account, telemetry or developer server. Collection data stays on your PC; sync/PC-audio
  traffic stays on your LAN and is encrypted (AES-256-GCM).
- Other desktop features are the upstream OpenWave 0.2.7 baseline. The upstream Cloudflare share
  page and phone-remote relay are hosted upstream; this zip does not deploy them.

Documentation in this folder: README.md, PRIVACY.md, BETA.md, SYNC_PROTOCOL.md, DIAGNOSTICS.md,
PC_AUDIO_DOWNLOAD.md, THIRD_PARTY_NOTICES.md, LICENSE-MIT, LICENSE-APACHE, NOTICE.
"@
[System.IO.File]::WriteAllText((Join-Path $stage 'READ-ME-FIRST.txt'), $readmeFirst, (New-Object System.Text.UTF8Encoding($false)))

$zipPath = Join-Path $Dist "$assetBase.zip"
if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
Compress-Archive -Path $stageRoot -DestinationPath $zipPath -CompressionLevel Optimal

$zipSize = (Get-Item -LiteralPath $zipPath).Length
$zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$exeHash = (Get-FileHash -LiteralPath (Join-Path $stage 'openwave.exe') -Algorithm SHA256).Hash.ToLowerInvariant()

Write-Host ""
Write-Host "Stage dir:  $stage"
Write-Host "Exe SHA256: $exeHash"
Write-Host "Zip:        $zipPath"
Write-Host "Zip size:   $zipSize bytes"
Write-Host "Zip SHA256: $zipHash"
