# Assembles the OpenWave Android first-beta bundle for testers:
#   dist/OpenWave-Android-<version>-first-beta/
#     OpenWave-Android-<version>-arm64-v8a-release.apk
#     README-BETA.ru.md, BUG-REPORT-TEMPLATE.txt, install-android.ps1/.cmd
#     SHA256SUMS.txt
#   dist/OpenWave-Android-<version>-first-beta.zip
#
# Sources for the README and bug-report template live in docs/beta/ (tracked in Git), so the
# bundle never drifts from the public repository. The APK is an already-built artifact in dist/.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/build-beta-bundle.ps1
#   powershell -ExecutionPolicy Bypass -File scripts/build-beta-bundle.ps1 -Version 0.2.9-beta.4 -Apk path\to\app.apk

param(
    [string]$Version = '0.2.9-beta.4',
    [string]$Apk = ''
)

$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Dist = Join-Path $Repo 'dist'
if (-not (Test-Path -LiteralPath $Dist)) { New-Item -ItemType Directory -Force -Path $Dist | Out-Null }

$apkName = "OpenWave-Android-$Version-arm64-v8a-release.apk"
if (-not $Apk) { $Apk = Join-Path $Dist $apkName }
if (-not (Test-Path -LiteralPath $Apk)) {
    throw "Release APK not found: $Apk. Build it first with scripts/build-android-release.ps1 or pass -Apk."
}
$Apk = (Resolve-Path -LiteralPath $Apk).Path
$apkName = Split-Path -Leaf $Apk

$bundleName = "OpenWave-Android-$Version-first-beta"
$bundleDir = Join-Path $Dist $bundleName
if (Test-Path -LiteralPath $bundleDir) { Remove-Item -LiteralPath $bundleDir -Recurse -Force }
New-Item -ItemType Directory -Force -Path $bundleDir | Out-Null

Copy-Item -LiteralPath $Apk -Destination (Join-Path $bundleDir $apkName) -Force
Copy-Item -LiteralPath (Join-Path $Repo 'docs\beta\README-BETA.ru.md') -Destination (Join-Path $bundleDir 'README-BETA.ru.md') -Force
Copy-Item -LiteralPath (Join-Path $Repo 'docs\beta\BUG-REPORT-TEMPLATE.txt') -Destination (Join-Path $bundleDir 'BUG-REPORT-TEMPLATE.txt') -Force
Copy-Item -LiteralPath (Join-Path $Repo 'scripts\install-android.ps1') -Destination (Join-Path $bundleDir 'install-android.ps1') -Force
Copy-Item -LiteralPath (Join-Path $Repo 'scripts\install-android.cmd') -Destination (Join-Path $bundleDir 'install-android.cmd') -Force

$files = @(
    $apkName,
    'README-BETA.ru.md',
    'BUG-REPORT-TEMPLATE.txt',
    'install-android.ps1',
    'install-android.cmd'
)
$lines = foreach ($f in $files) {
    $h = (Get-FileHash -LiteralPath (Join-Path $bundleDir $f) -Algorithm SHA256).Hash.ToLowerInvariant()
    "$h *$f"
}
$sumsPath = Join-Path $bundleDir 'SHA256SUMS.txt'
[System.IO.File]::WriteAllLines($sumsPath, $lines, (New-Object System.Text.UTF8Encoding($false)))

$zipPath = Join-Path $Dist "$bundleName.zip"
if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
Compress-Archive -Path $bundleDir -DestinationPath $zipPath -CompressionLevel Optimal

$zipSize = (Get-Item -LiteralPath $zipPath).Length
$zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$apkSize = (Get-Item -LiteralPath $Apk).Length
$apkHash = (Get-FileHash -LiteralPath $Apk -Algorithm SHA256).Hash.ToLowerInvariant()

Write-Host ""
Write-Host "Bundle dir: $bundleDir"
Write-Host "APK:        $apkName ($apkSize bytes)"
Write-Host "APK SHA256: $apkHash"
Write-Host "Zip:        $zipPath"
Write-Host "Zip size:   $zipSize bytes"
Write-Host "Zip SHA256: $zipHash"
Write-Host "Sums file:  $sumsPath (verified against bundle contents)"
