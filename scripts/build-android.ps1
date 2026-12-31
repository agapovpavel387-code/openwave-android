# Build helpers for the mobile fork.
#
# These scripts only wrap the standard commands; nothing here is required to build.

$ErrorActionPreference = 'Stop'

function Require-Tool([string]$name) {
    $cmd = Get-Command $name -ErrorAction SilentlyContinue
    if (-not $cmd) { throw "Missing tool: $name. See docs/MOBILE.md for prerequisites." }
    return $cmd.Source
}

$dx = Require-Tool 'dx'
$cargo = Require-Tool 'cargo'

if (-not $env:ANDROID_HOME) { throw 'ANDROID_HOME is not set.' }
if (-not $env:ANDROID_NDK_HOME) { throw 'ANDROID_NDK_HOME is not set.' }

Write-Host "dx:    $dx"
Write-Host "cargo: $cargo"
Write-Host "ANDROID_HOME=$env:ANDROID_HOME"

Write-Host '› Adding the Android Rust targets (idempotent)…'
& rustup target add aarch64-linux-android armv7-linux-androideabi

Write-Host '› Desktop check first (must pass before the mobile build)…'
& $cargo check
if ($LASTEXITCODE -ne 0) { throw 'cargo check (desktop) failed.' }

if ($args -contains '--bundle') {
    Write-Host '› Bundling a release APK/AAB…'
    & $dx bundle --platform android --release
} else {
    Write-Host '› Serving on the connected device/emulator…'
    & $dx serve --platform android
}
if ($LASTEXITCODE -ne 0) { throw 'dx failed.' }
