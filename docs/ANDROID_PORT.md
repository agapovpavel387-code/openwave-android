# OpenWave for Android — architecture and build notes

This document describes how this independent fork adds the Android application and the Desktop
companion additions on top of the upstream OpenWave **0.2.7** baseline
(<https://github.com/bebeyat/openwave>, MIT OR Apache-2.0). For user-facing beta instructions see
[README-MOBILE.md](../README-MOBILE.md), [BETA.md](BETA.md) and the English [README.md](../README.md);
for sync details see [SYNC_PROTOCOL.md](SYNC_PROTOCOL.md).

## What the fork adds

| Area | Files / crates | Notes |
|---|---|---|
| Platform split | `Cargo.toml` target sections, `build.rs` (`cfg(ow_mobile)`) | Mobile target uses Dioxus `mobile` renderer; desktop-only crates (tray, media keys, native dialogs, clipboard, updater, Discord presence) are desktop-only |
| Platform layer | `src/platform/` | Data directory (`ANDROID_APP_FILES_DIR` set from Kotlin or JNI `Context.getFilesDir()`), URL/file opening, pickers, clipboard |
| Mobile UI | `src/features/shell/mobile.rs`, `assets/mobile.css`, `cfg!(ow_mobile)` branches | Single-column mobile shell, safe areas, bottom navigation, mobile player/fullscreen |
| Android entry | `mobile/android/MainActivity.kt` | `WryActivity` subclass; sets app files dir before Rust starts; owns ExoPlayer/Media3, MediaSession, `OpenWavePlaybackService`, SAF/intents, effects, visualizer, QR intent bridge |
| Download service | `mobile/android/OpenWaveDownloadService.kt` | Foreground `dataSync` service for PC-audio downloads (progress notification, pause/resume, stop) |
| Diagnostics | `mobile/android/DiagLog.kt`, `src/logging/`, `src/features/settings/diagnostics.rs` | Rotating Rust JSONL log and Kotlin log; local bug report with SAF export; no tokens/QR/clipboard |
| Wave | `src/player/wave.rs`, `src/features/wave.rs` | Endless mood/colour radio: local ranking (mood keywords, energy, familiarity, per-mood feedback), catalog radio/search + local fallback, `wave-state.json` |
| Sync | `src/sync/` (`protocol`, `client`, `host`, `media`, `discovery`, `merge`, `state`, `crypto`), `src/features/sync.rs` | Sync Protocol v1, QR/link, UDP discovery beacon on `41286`, SAS confirmation, AES-256-GCM/HKDF-SHA256, preview/backup/apply, PC-audio media server |
| PC audio UI | `src/features/pc_downloads_ui.rs`, `src/pc_downloads/` | On-demand queue, resumable `.part`, Wi-Fi-only, pause/resume, batch relink |
| Build scripts | `scripts/build-android-release.ps1`, `scripts/build-beta-bundle.ps1`, `scripts/package-desktop-portable.ps1`, `scripts/install-android.ps1/.cmd` | Repo-local Gradle init scripts, external signing material, deterministic beta bundle and Desktop companion zip |
| Tests | `src/**` unit/contract tests | `cargo test --locked` runs the shared Rust logic on the desktop host (current tree: 317 passed, 2 ignored; beta.6 release reported 306) |

The desktop application remains the upstream OpenWave desktop UI/player/engine. The fork adds the
sync host, discovery announcer, media server, configurable bind/public port environment variables
(`OPENWAVE_SYNC_BIND_PORT`, `OPENWAVE_SYNC_PUBLIC_PORT`, `OPENWAVE_MEDIA_BIND_PORT`,
`OPENWAVE_MEDIA_PUBLIC_PORT`) and LAN helper scripts.

## Android build environment

The Android build is driven by `scripts/build-android-release.ps1`. It needs:

- Rust **1.95.0** from `rust-toolchain.toml`, with target `aarch64-linux-android`;
- Dioxus CLI **0.7.x** (`dx`; generated Gradle template uses AGP 8.7.0 and Kotlin plugin bumped to
  2.2.10 by the repo-local init script);
- JDK **17** (`JAVA_HOME`);
- Android SDK (`ANDROID_HOME`, platform 34+/37, build-tools with `apksigner`/`aapt2`) and NDK
  (`ANDROID_NDK_HOME` or auto-detected under `ANDROID_HOME\ndk`);
- `cargo`, `dx`, `adb` available via `PATH` or `OPENWAVE_TOOLCHAIN` (a directory containing
  `cargo`, `dx`, `jdk`, `android-sdk`); `CARGO_TARGET_DIR` and `OPENWAVE_GRADLE_USER_HOME` can
  redirect build outputs and the repo-local Gradle home (`.gradle-user/` by default).

The script copies `mobile/android/openwave-android.init.gradle` and `mirrors.init.gradle` into the
repo-local Gradle home, injects the manifest services/intents, applies the fixed application id
`app.openwave.player`, versionName/versionCode and arm64-only packaging, and compiles the Kotlin
sources from `mobile/android/*.kt` (except `MainActivity.kt`, which dx places itself).

```powershell
# Debug APK (no signing secrets)
powershell -ExecutionPolicy Bypass -File scripts/build-android-release.ps1 -DebugBuild

# Signed release APK (signing material only from env or external -PropsFile)
powershell -ExecutionPolicy Bypass -File scripts/build-android-release.ps1 -PropsFile C:\path\to\release.properties

# Tester bundle + SHA256SUMS + zip (after the release APK exists in dist/)
powershell -ExecutionPolicy Bypass -File scripts/build-beta-bundle.ps1
```

Release outputs go to `dist/` (ignored by Git). The release APK is built for `arm64-v8a` only,
minSdk 26, targetSdk 37, non-minified bytecode (JNI names must stay stable), V2-signed with the
external beta keystore. Version defaults live in `Cargo.toml`,
`scripts/build-android-release.ps1` and `mobile/android/openwave-android.init.gradle`; run
`scripts/check-public-tree.ps1` (also part of CI) to verify they agree.

## Desktop build and tests

```powershell
cargo test --locked          # shared Rust logic, sync protocol/crypto/queue, desktop baseline
cargo build --release --locked
powershell -ExecutionPolicy Bypass -File scripts/package-desktop-portable.ps1
```

The Desktop Companion zip is an unsigned portable Experimental Beta built from the same source;
it is not self-updating (releases use `android-v*` pre-release tags, which the updater's
`v<version>` parser ignores). Upstream macOS/Linux desktop builds are not republished by this fork.

## Testing and verification status (0.2.8-beta.6)

- `cargo test --locked`: **317 passed, 0 failed, 2 ignored** on the current public tree (including
  Wave tests added after the beta.6 release, which reported 306; 2 ignored are the upstream live
  online / remote tests; the remote smoke test requires an upstream checkout with
  `remote-worker/smoke.mjs`).
- Android release build: `app.openwave.player`, `0.2.8-beta.6` / `20806`, arm64-v8a, APK
  23 362 068 bytes, SHA-256
  `a921a2498e325dbde491f1f7f0bb7726f012e5ddf43d9cd7f1b25899225133d3`, certificate
  `CN=OpenWave Beta` SHA-256
  `a151114523d94df992e798a972212b89e502aed08fd0a63bb231ae0649bd2b4f`.
- Live device verification on a Samsung Galaxy M22 (Android 13): install/upgrade through
  `scripts/install-android.ps1`, UDP discovery, one-tap connect, SAS match on both screens,
  preview, apply/ack, PC-audio manifest offer. Details in [BETA.md](BETA.md),
  [DIAGNOSTICS.md](DIAGNOSTICS.md), [PC_AUDIO_DOWNLOAD.md](PC_AUDIO_DOWNLOAD.md).
- Known limitations and privacy disclosures (beacon token, P2/P3, stale UI string) are in
  [BETA.md](BETA.md) and [PRIVACY.md](PRIVACY.md).

## What is intentionally excluded from this public tree

- Internal development reports and private branch history (`master` is local only and is never
  pushed); the public repository has a clean history rooted at the public release snapshot.
- The upstream Cloudflare share page (`site/`) and remote worker (`remote-worker/`) sources. The
  upstream-hosted services remain referenced by the shared desktop baseline; see
  [PRIVACY.md](PRIVACY.md) for network implications. The ignored upstream live relay test is not
  runnable without an upstream checkout.
