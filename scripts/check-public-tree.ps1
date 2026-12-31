# Guards the public tree before publishing/CI:
# - forbidden private-development files/directories are absent
# - no ignored build/signing files are tracked
# - no personal paths/test-host/device identifiers appear in tracked files
# - Android version defaults match Cargo.toml (single version for source, script and Gradle init)
#
# Usage: powershell -ExecutionPolicy Bypass -File scripts/check-public-tree.ps1

$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $Repo

$errors = @()

$forbiddenPaths = @(
    'docs/BETA2_REPORT.md',
    'docs/DEVELOPMENT_SUMMARY.md',
    'docs/SYNC_AUDIT.md',
    'site',
    'remote-worker'
)
foreach ($p in $forbiddenPaths) {
    if (Test-Path -LiteralPath $p) {
        $errors += "Forbidden path exists in public tree: $p"
    }
}

# Build/signing directories (`dist/`, `target/`, `.gradle-user/`, `.release/`) may exist locally but
# must never be tracked; the tracked-file checks below reject them.

$tracked = @(& git ls-files)
foreach ($f in $tracked) {
    $leaf = Split-Path -Leaf $f
    if ($leaf -match '\.(jks|keystore|p12|pfx)$' -or $leaf -eq 'release.properties') {
        $errors += "Tracked secret/signing file: $f"
    }
    if ($f -match '^(dist|target|\.gradle-user|\.release|site|remote-worker)/') {
        $errors += "Tracked build/private/upstream-hosted path: $f"
    }
    if ($f -match '^(\.env$|\.env\.[^.]+)$' -and $f -ne '.env.example') {
        $errors += "Tracked environment file: $f"
    }
}

$versionLine = Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
if (-not $versionLine) { $errors += 'Cargo.toml version not found' }
$cargoVersion = if ($versionLine) { $versionLine.Matches[0].Groups[1].Value } else { '' }

$scriptLine = Select-String -Path 'scripts/build-android-release.ps1' -Pattern "OPENWAVE_VERSION_NAME = '([^']+)'" | Select-Object -First 1
$initLine = Select-String -Path 'mobile/android/openwave-android.init.gradle' -Pattern "betaVersionName = System\.getenv\('OPENWAVE_VERSION_NAME'\) \?: '([^']+)'" | Select-Object -First 1
$codeLine = Select-String -Path 'scripts/build-android-release.ps1' -Pattern "OPENWAVE_VERSION_CODE = '([^']+)'" | Select-Object -First 1
$codeInitLine = Select-String -Path 'mobile/android/openwave-android.init.gradle' -Pattern "OPENWAVE_VERSION_CODE'\) \?: '([^']+)'" | Select-Object -First 1

if ($cargoVersion -and $scriptLine -and $scriptLine.Matches[0].Groups[1].Value -ne $cargoVersion) {
    $errors += "scripts/build-android-release.ps1 version default ($($scriptLine.Matches[0].Groups[1].Value)) != Cargo.toml ($cargoVersion)"
}
if ($cargoVersion -and $initLine -and $initLine.Matches[0].Groups[1].Value -ne $cargoVersion) {
    $errors += "mobile/android/openwave-android.init.gradle version default ($($initLine.Matches[0].Groups[1].Value)) != Cargo.toml ($cargoVersion)"
}
if ($codeLine -and $codeInitLine -and $codeLine.Matches[0].Groups[1].Value -ne $codeInitLine.Matches[0].Groups[1].Value) {
    $errors += "versionCode defaults differ: build script ($($codeLine.Matches[0].Groups[1].Value)) vs init.gradle ($($codeInitLine.Matches[0].Groups[1].Value))"
}

# Suspicious personal/secret patterns. Keep only generic patterns here so this guard never embeds
# private markers (local usernames, device serials, hostnames or test-network IP addresses).
$forbiddenPatterns = @(
    @{ Name = 'personal Windows user path'; Pattern = '[A-Za-z]:\\Users\\[^\\\s"''`]+' },
    @{ Name = 'development drive path'; Pattern = '[A-Za-z]:\\(?:Unity|Projects|Games)\\' },
    @{ Name = 'GitHub token'; Pattern = '\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b' },
    @{ Name = 'AWS access key'; Pattern = '\bAKIA[0-9A-Z]{16}\b' },
    @{ Name = 'private key block'; Pattern = '-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----' }
)
foreach ($f in $tracked) {
    if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { continue }
    $raw = [System.IO.File]::ReadAllText((Join-Path $Repo $f))
    foreach ($p in $forbiddenPatterns) {
        if ($raw -match $p.Pattern) {
            $errors += "Personal/secret marker ($($p.Name)) found in tracked file: $f"
        }
    }
}

if ($errors.Count -gt 0) {
    $errors | ForEach-Object { Write-Error $_ }
    exit 1
}
Write-Host "Public tree OK: $($tracked.Count) tracked files, version $cargoVersion, no forbidden paths/secrets/local markers."
