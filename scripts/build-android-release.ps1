# Reproducible OpenWave Android build (Beta debug or signed release APK).
#
# All Gradle glue lives in the repository:
#   mobile/android/openwave-android.init.gradle  - manifest, Kotlin plugin, Beta version, signing
#   mobile/android/mirrors.init.gradle          - optional Google Maven mirror fallback
# The script copies them into a repo-local Gradle home (`.gradle-user/init.d`) and never relies
# on global init scripts or secrets committed to Git.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/build-android-release.ps1
#   powershell -ExecutionPolicy Bypass -File scripts/build-android-release.ps1 -DebugBuild
#
# Signing (release only): set OPENWAVE_KEYSTORE_PATH, OPENWAVE_KEYSTORE_PASSWORD,
# OPENWAVE_KEY_ALIAS and OPENWAVE_KEY_PASSWORD in the environment, or pass -PropsFile pointing to
# a key=value file outside the repository.
#
# Environment overrides:
#   OPENWAVE_TOOLCHAIN          toolchain root (auto-detected as ..\toolchain when present)
#   OPENWAVE_GRADLE_USER_HOME   repo-local Gradle home (default: <repo>\.gradle-user)
#   CARGO_TARGET_DIR            Cargo target dir (default: <repo>\target)
#   OPENWAVE_VERSION_NAME       default: 0.2.9-beta.4
#   OPENWAVE_VERSION_CODE       default: 20904

param(
    [switch]$DebugBuild,
    [string]$PropsFile = $env:OPENWAVE_RELEASE_PROPS,
    [string]$GradleUserHome = $env:OPENWAVE_GRADLE_USER_HOME,
    [string]$CargoTargetDir = $env:CARGO_TARGET_DIR,
    [switch]$NoSeed,
    [switch]$VerboseDx
)

$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Release = -not $DebugBuild

function Resolve-Toolchain {
    if ($env:OPENWAVE_TOOLCHAIN -and (Test-Path $env:OPENWAVE_TOOLCHAIN)) {
        return (Resolve-Path $env:OPENWAVE_TOOLCHAIN).Path
    }
    $sibling = Join-Path (Split-Path -Parent $Repo) 'toolchain'
    if (Test-Path $sibling) { return (Resolve-Path $sibling).Path }
    return $null
}

$Toolchain = Resolve-Toolchain

function Find-Tool([string]$name, [string[]]$candidates) {
    foreach ($c in $candidates) {
        if ($c -and (Test-Path $c)) { return (Resolve-Path $c).Path }
    }
    $cmd = Get-Command $name -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

if (-not $GradleUserHome) { $GradleUserHome = Join-Path $Repo '.gradle-user' }
if (-not (Test-Path $GradleUserHome)) { New-Item -ItemType Directory -Force -Path $GradleUserHome | Out-Null }
$GradleUserHome = (Resolve-Path $GradleUserHome).Path
if (-not $CargoTargetDir) { $CargoTargetDir = Join-Path $Repo 'target' }
if (-not (Test-Path $CargoTargetDir)) { New-Item -ItemType Directory -Force -Path $CargoTargetDir | Out-Null }
$CargoTargetDir = (Resolve-Path $CargoTargetDir).Path

# Repo-local user directories so Java/dx/Gradle never need manual global state.
$owhome = Join-Path $GradleUserHome 'owhome'
foreach ($d in @($owhome, "$owhome\dxhome", "$owhome\profile", "$owhome\appdata", "$owhome\localappdata", "$owhome\temp", "$GradleUserHome\android-user")) {
    if (-not (Test-Path $d)) { New-Item -ItemType Directory -Force -Path $d | Out-Null }
}

$env:GRADLE_USER_HOME = $GradleUserHome
$env:ANDROID_USER_HOME = Join-Path $GradleUserHome 'android-user'
$env:DX_HOME = Join-Path $owhome 'dxhome'
$env:USERPROFILE = Join-Path $owhome 'profile'
$env:HOME = $env:USERPROFILE
$env:APPDATA = Join-Path $owhome 'appdata'
$env:LOCALAPPDATA = Join-Path $owhome 'localappdata'
$env:TEMP = Join-Path $owhome 'temp'
$env:TMP = $env:TEMP
$env:CARGO_TARGET_DIR = $CargoTargetDir

if ($Toolchain) {
    if (-not $env:RUSTUP_HOME -and (Test-Path "$Toolchain\rustup")) { $env:RUSTUP_HOME = "$Toolchain\rustup" }
    if (-not $env:CARGO_HOME -and (Test-Path "$Toolchain\cargo")) { $env:CARGO_HOME = "$Toolchain\cargo" }
    if (-not $env:RUSTUP_TOOLCHAIN -and (Test-Path "$Toolchain\rustup\toolchains\1.95.0-x86_64-pc-windows-gnu")) {
        $env:RUSTUP_TOOLCHAIN = '1.95.0-x86_64-pc-windows-gnu'
    }
    if (-not $env:JAVA_HOME -and (Test-Path "$Toolchain\jdk")) { $env:JAVA_HOME = "$Toolchain\jdk" }
    if (-not $env:ANDROID_HOME -and (Test-Path "$Toolchain\android-sdk")) { $env:ANDROID_HOME = "$Toolchain\android-sdk" }
}

if (-not $env:JAVA_HOME -or -not (Test-Path $env:JAVA_HOME)) { throw 'JAVA_HOME is not set. See docs/ANDROID_PORT.md.' }
if (-not $env:ANDROID_HOME -or -not (Test-Path $env:ANDROID_HOME)) { throw 'ANDROID_HOME is not set. See docs/ANDROID_PORT.md.' }
$env:ANDROID_SDK_ROOT = $env:ANDROID_HOME

if (-not $env:ANDROID_NDK_HOME -or -not (Test-Path $env:ANDROID_NDK_HOME)) {
    $ndks = @(Get-ChildItem (Join-Path $env:ANDROID_HOME 'ndk') -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending)
    if ($ndks.Count -eq 0) { throw 'ANDROID_NDK_HOME is not set and no NDK was found under ANDROID_HOME\ndk.' }
    $env:ANDROID_NDK_HOME = $ndks[0].FullName
}
$NdkBin = Join-Path $env:ANDROID_NDK_HOME 'toolchains\llvm\prebuilt\windows-x86_64\bin'
if (-not (Test-Path $NdkBin)) { throw "NDK LLVM toolchain not found at $NdkBin" }

$cargo = Find-Tool 'cargo' @("$env:CARGO_HOME\bin\cargo.exe", "$Toolchain\cargo\bin\cargo.exe")
$dx = Find-Tool 'dx' @("$Toolchain\dx\dx.exe", "$Toolchain\dx\dx")
if (-not $cargo) { throw 'cargo was not found (set CARGO_HOME or PATH).' }
if (-not $dx) { throw 'dx was not found (set OPENWAVE_TOOLCHAIN or PATH).' }

$pathPrefix = @()
if ($env:CARGO_HOME) { $pathPrefix += (Join-Path $env:CARGO_HOME 'bin') }
if ($env:RUSTUP_HOME) { $pathPrefix += (Join-Path $env:RUSTUP_HOME 'bin') }
$pathPrefix += @((Split-Path -Parent $dx), (Join-Path $env:JAVA_HOME 'bin'), $NdkBin, (Join-Path $env:ANDROID_HOME 'platform-tools'))
if ($Toolchain -and (Test-Path "$Toolchain\mingw64\bin")) { $pathPrefix += "$Toolchain\mingw64\bin" }
$env:PATH = (($pathPrefix + $env:PATH) -join ';')

# Android cross-compilation tools for C dependencies (ring).
$clang = Join-Path $NdkBin 'aarch64-linux-android24-clang.cmd'
if (-not (Test-Path $clang)) {
    $clang = (Get-ChildItem $NdkBin -Filter 'aarch64-linux-android*-clang.cmd' | Sort-Object Name | Select-Object -First 1).FullName
}
if (-not $clang) { throw 'aarch64-linux-android clang wrapper not found in the NDK.' }
$env:CC_aarch64_linux_android = $clang
$env:AR_aarch64_linux_android = Join-Path $NdkBin 'llvm-ar.exe'
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $clang

# Beta version + Git commit embedded in Rust (About) and the APK (Gradle init script).
if (-not $env:OPENWAVE_VERSION_NAME) { $env:OPENWAVE_VERSION_NAME = '0.2.9-beta.4' }
if (-not $env:OPENWAVE_VERSION_CODE) { $env:OPENWAVE_VERSION_CODE = '20904' }
$commit = 'dev'
try {
    $commit = (& git -C $Repo rev-parse --short=12 HEAD 2>$null | Select-Object -First 1).Trim()
    if (-not $commit) { $commit = 'dev' }
    $dirty = & git -C $Repo status --porcelain 2>$null
    if ($dirty) { $commit = "$commit-dirty" }
} catch { $commit = 'dev' }
if (-not $env:OPENWAVE_BUILD_COMMIT) { $env:OPENWAVE_BUILD_COMMIT = $commit }

# Signing material: read only from the environment or an external props file.
function Import-Props([string]$propsPath) {
    foreach ($line in Get-Content -LiteralPath $propsPath) {
        $t = $line.Trim()
        if (-not $t -or $t.StartsWith('#') -or $t.StartsWith(';')) { continue }
        $idx = $t.IndexOf('=')
        if ($idx -lt 1) { continue }
        $k = $t.Substring(0, $idx).Trim()
        $v = $t.Substring($idx + 1).Trim().Trim('"')
        switch -Exact ($k) {
            'keystore' { $k = 'OPENWAVE_KEYSTORE_PATH' }
            'storePassword' { $k = 'OPENWAVE_KEYSTORE_PASSWORD' }
            'keyAlias' { $k = 'OPENWAVE_KEY_ALIAS' }
            'keyPassword' { $k = 'OPENWAVE_KEY_PASSWORD' }
        }
        if ($k -like 'OPENWAVE_*' -and -not [Environment]::GetEnvironmentVariable($k)) {
            [Environment]::SetEnvironmentVariable($k, $v, 'Process')
        }
    }
}

if ($Release) {
    if (-not $PropsFile) {
        $defaultProps = Join-Path (Split-Path -Parent $Repo) 'openwave-release\release.properties'
        if (Test-Path $defaultProps) { $PropsFile = $defaultProps }
    }
    if ($PropsFile -and (Test-Path -LiteralPath $PropsFile)) {
        $resolvedProps = (Resolve-Path -LiteralPath $PropsFile).Path
        Import-Props -propsPath $resolvedProps
    }
    if (-not $env:OPENWAVE_KEYSTORE_PATH -or -not (Test-Path -LiteralPath $env:OPENWAVE_KEYSTORE_PATH)) {
        throw 'Release signing keystore is missing. Set OPENWAVE_KEYSTORE_PATH or pass -PropsFile (keystore lives outside Git).'
    }
    if (-not $env:OPENWAVE_KEYSTORE_PASSWORD) { throw 'OPENWAVE_KEYSTORE_PASSWORD is not set.' }
    if (-not $env:OPENWAVE_KEY_ALIAS) { $env:OPENWAVE_KEY_ALIAS = 'openwave' }
    if (-not $env:OPENWAVE_KEY_PASSWORD) { $env:OPENWAVE_KEY_PASSWORD = $env:OPENWAVE_KEYSTORE_PASSWORD }
} else {
    # Debug builds never need release secrets.
    Remove-Item Env:OPENWAVE_KEYSTORE_PATH -ErrorAction SilentlyContinue
    Remove-Item Env:OPENWAVE_KEYSTORE_PASSWORD -ErrorAction SilentlyContinue
    Remove-Item Env:OPENWAVE_KEY_PASSWORD -ErrorAction SilentlyContinue
}

# Repo-local Gradle init scripts (replaces the old global toolchain init.d setup).
$initDir = Join-Path $GradleUserHome 'init.d'
if (-not (Test-Path $initDir)) { New-Item -ItemType Directory -Force -Path $initDir | Out-Null }
Copy-Item (Join-Path $Repo 'mobile\android\openwave-android.init.gradle') (Join-Path $initDir 'openwave-android.init.gradle') -Force
Copy-Item (Join-Path $Repo 'mobile\android\mirrors.init.gradle') (Join-Path $initDir 'mirrors.init.gradle') -Force

# Speed up first run: reuse the toolchain Gradle wrapper distribution and read-only cache if present.
if (-not $NoSeed -and $Toolchain) {
    $seed = "$Toolchain\gradle-home"
    if ((Test-Path $seed) -and -not (Test-Path (Join-Path $GradleUserHome 'wrapper'))) {
        Write-Host "Seeding repo-local Gradle wrapper from $seed (one-time)..."
        Copy-Item (Join-Path $seed 'wrapper') (Join-Path $GradleUserHome 'wrapper') -Recurse -Force
    }
    if ((Test-Path "$seed\caches") -and -not $env:GRADLE_RO_DEP_CACHE) {
        $env:GRADLE_RO_DEP_CACHE = "$seed\caches"
    }
}

Write-Host "Build:      $(if ($Release) { 'release' } else { 'debug' })"
Write-Host "Version:    $env:OPENWAVE_VERSION_NAME ($env:OPENWAVE_VERSION_CODE), commit $env:OPENWAVE_BUILD_COMMIT"
Write-Host "Repo:       $Repo"
Write-Host "Gradle:     $GradleUserHome"
Write-Host "Target dir: $CargoTargetDir"
Write-Host "dx:         $dx"

# dx 0.7.10's `build --release` Android bundling fails on Windows after Rust linking
# (extract_symbols_from_file gets a bad artifact path), so dx is used to generate the Gradle
# project and assemble the debug build; the release native library is then compiled by cargo
# and packaged by Gradle `assembleRelease` with the repo-local init scripts.
$dxArgs = @('build', '--platform', 'android', '--target', 'aarch64-linux-android')
if ($VerboseDx) { $dxArgs += '--verbose' }
# Extra Kotlin sources next to MainActivity.kt (dx only copies the one configured file);
# the copied init script places OpenWaveDownloadService.kt into the generated project.
$env:OPENWAVE_ANDROID_EXTRA_DIR = Join-Path $Repo 'mobile\android'
& $dx @dxArgs
if ($LASTEXITCODE -ne 0) { throw "dx build failed with exit code $LASTEXITCODE" }

$gradleProject = Join-Path $CargoTargetDir 'dx\openwave\debug\android\app'
$moduleDir = Join-Path $gradleProject 'app'
if (-not (Test-Path (Join-Path $gradleProject 'gradlew.bat'))) {
    throw "Generated Gradle project not found at $gradleProject"
}

if ($Release) {
    Write-Host 'Building release Rust library (arm64-v8a)...'
    # The Android Activity loads libmain.so and resolves JNI entry points by name, so the
    # release executable must export its dynamic symbols (dx adds the same linker flag in debug).
    & $cargo rustc --release --target aarch64-linux-android --bin openwave `
        --config profile.release.lto=false --config profile.release.codegen-units=16 `
        -- -C link-arg=-Wl,--export-dynamic
    if ($LASTEXITCODE -ne 0) { throw "cargo release build failed with exit code $LASTEXITCODE" }
    $releaseLib = Join-Path $CargoTargetDir 'aarch64-linux-android\release\openwave'
    if (-not (Test-Path $releaseLib)) { throw "Release library not found at $releaseLib" }
    $jniRoot = Join-Path $moduleDir 'src\main\jniLibs'
    $armDir = Join-Path $jniRoot 'arm64-v8a'
    if (-not (Test-Path $armDir)) { New-Item -ItemType Directory -Force -Path $armDir | Out-Null }
    Copy-Item $releaseLib (Join-Path $armDir 'libmain.so') -Force
    Get-ChildItem $jniRoot -Directory | Where-Object { $_.Name -ne 'arm64-v8a' } | Remove-Item -Recurse -Force

    Write-Host 'Assembling signed release APK with Gradle...'
    Push-Location $gradleProject
    try {
        & .\gradlew.bat assembleRelease --console=plain
        $gradleCode = $LASTEXITCODE
    } finally {
        Pop-Location
    }
    if ($gradleCode -ne 0) { throw "Gradle assembleRelease failed with exit code $gradleCode" }
    $apk = Get-Item (Join-Path $moduleDir 'build\outputs\apk\release\app-release.apk') -ErrorAction SilentlyContinue
    $profile = 'release'
} else {
    $apk = Get-Item (Join-Path $moduleDir 'build\outputs\apk\debug\app-debug.apk') -ErrorAction SilentlyContinue
    $profile = 'debug'
}
if (-not $apk) { throw "APK not found under $moduleDir\build\outputs\apk\$profile" }

$dist = Join-Path $Repo 'dist'
if (-not (Test-Path $dist)) { New-Item -ItemType Directory -Force -Path $dist | Out-Null }
$suffix = if ($Release) { 'release' } else { 'debug' }
$outName = "OpenWave-Android-$($env:OPENWAVE_VERSION_NAME)-arm64-v8a-$suffix.apk"
$outPath = Join-Path $dist $outName
Copy-Item $apk.FullName $outPath -Force

$sha = (Get-FileHash $outPath -Algorithm SHA256).Hash.ToLowerInvariant()
$sigLine = ''
$apksigner = Get-ChildItem (Join-Path $env:ANDROID_HOME 'build-tools') -Filter 'apksigner.bat' -Recurse -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1
if ($apksigner) {
    $verifyOut = & $apksigner.FullName verify --verbose --print-certs $outPath 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { throw "APK signature verification failed:`n$verifyOut" }
    $sigLine = ($verifyOut -split "`r?`n" | Where-Object { $_ -match 'Verified using|Signer #1 certificate SHA-256|Signer #1 certificate DN' } | Select-Object -First 4) -join '; '
}
$sizeMb = [math]::Round((Get-Item $outPath).Length / 1MB, 2)
Write-Host ''
Write-Host "APK:    $outPath"
Write-Host "Size:   $sizeMb MB"
Write-Host "SHA256: $sha"
if ($sigLine) { Write-Host "Signer: $sigLine" }
