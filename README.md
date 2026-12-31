<div align="center">

<img src="assets/branding/openwave-icon-512.png" alt="OpenWave logo" width="112">

<h1>OpenWave for Android</h1>

<p><strong>A free, ad-free, local-first music player for Android — with Desktop sync and PC audio.</strong></p>

<p>
  <img src="https://img.shields.io/badge/status-closed%20beta-35d0b0?style=flat-square" alt="Status: closed beta">
  <img src="https://img.shields.io/badge/platform-Android%208%2B%20%C2%B7%20arm64--v8a-3ddc84?style=flat-square&logo=android" alt="Android 8+ arm64-v8a">
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20Dioxus%20%2B%20Kotlin-b7410e?style=flat-square&logo=rust" alt="Built with Rust, Dioxus and Kotlin">
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-35d0b0?style=flat-square" alt="License: MIT or Apache-2.0"></a>
</p>

<p>
  <a href="#download"><strong>Download</strong></a> &middot;
  <a href="#features">Features</a> &middot;
  <a href="#windows-desktop-companion--experimental-beta">Windows Companion</a> &middot;
  <a href="#sync-with-pc">Sync</a> &middot;
  <a href="#privacy">Privacy</a> &middot;
  <a href="#build-from-source">Build</a> &middot;
  <a href="#faq">FAQ</a>
</p>

</div>

> [!IMPORTANT]
> **This repository is an independent fork of [OpenWave](https://github.com/bebeyat/openwave) by
> bebeyat.** It extends the original desktop music player with a native Android application,
> Android audio services and cross-device synchronization. It is not affiliated with, endorsed by
> or sponsored by the upstream project.
>
> OpenWave for Android shares the upstream Rust core (base: OpenWave **0.2.7**, MIT OR
> Apache-2.0) and adds the Android app, Desktop → Android sync, PC-audio downloads and on-device
> diagnostics. Current status: **Android — Beta** and **Windows Desktop Companion — Experimental
> Beta**, version **`0.2.9-beta.4`** (versionCode `20904`), Android 8.0+ (`minSdk 26`),
> **arm64-v8a only**, application ID `app.openwave.player`. There is no Google Play release.

## Download

Current release: **[OpenWave for Android 0.2.9-beta.4 — closed beta](https://github.com/agapovpavel387-code/openwave-android/releases/tag/android-v0.2.9-beta.4)** (GitHub pre-release).

| Platform / artifact | Download |
|---|---|
| **OpenWave Android — Beta** · Android 8+ · arm64-v8a · first-beta bundle (APK + Russian tester guide + scripts + checksums) | [`OpenWave-Android-0.2.9-beta.4-first-beta.zip`](https://github.com/agapovpavel387-code/openwave-android/releases/download/android-v0.2.9-beta.4/OpenWave-Android-0.2.9-beta.4-first-beta.zip) |
| **OpenWave Android — Beta** · Android 8+ · arm64-v8a · standalone APK | [`OpenWave-Android-0.2.9-beta.4-arm64-v8a-release.apk`](https://github.com/agapovpavel387-code/openwave-android/releases/download/android-v0.2.9-beta.4/OpenWave-Android-0.2.9-beta.4-arm64-v8a-release.apk) |
| **OpenWave Windows Desktop Companion — Experimental Beta** · Windows 10/11 · x64 · portable, unsigned | [`OpenWave-Windows-Desktop-Companion-0.2.9-beta.4-x64-portable.zip`](https://github.com/agapovpavel387-code/openwave-android/releases/download/android-v0.2.9-beta.4/OpenWave-Windows-Desktop-Companion-0.2.9-beta.4-x64-portable.zip) |
| Checksums for all release assets | [`SHA256SUMS`](https://github.com/agapovpavel387-code/openwave-android/releases/download/android-v0.2.9-beta.4/SHA256SUMS) |

- **OpenWave Android — Beta (APK)** — `23 562 012` bytes, SHA-256
  `34b8531e65c0ad34a2802baf29e4f77cb97e44576f132d56701a87fe5de5c7df`, build reference
  `af05fdb12d3a` (public code commit; the docs/release commit may be newer), signed with the
  project's fixed beta release key (`CN=OpenWave Beta`, V2 signature). **Not published through
  Google Play.**
- **Android bundle zip** — SHA-256 is in the release's `SHA256SUMS`; the archive contains the APK,
  `README-BETA.ru.md` (Russian tester instructions, install troubleshooting, privacy notes),
  `BUG-REPORT-TEMPLATE.txt`, `install-android.ps1/.cmd` (USB ADB installer) and an inner
  `SHA256SUMS.txt`.
- **OpenWave Windows Desktop Companion — Experimental Beta** — Windows x64 portable build from
  this repository, **unsigned** (SmartScreen may warn — verify against `SHA256SUMS`). It is a
  companion server/player for the Android beta, not an official upstream release and not a
  self-updating desktop build. Upstream desktop builds do **not** contain sync or PC-audio support;
  use this companion build for the Android beta.

> [!NOTE]
> The Windows Desktop Companion is intentionally labelled **Experimental Beta**: it is not built
> with the upstream Windows installer, is unsigned, is Windows-x64-only, and is not self-updating.
> Upstream OpenWave's macOS and Linux builds are not republished here. Desktop and Android must
> use compatible protocol versions: beta.4 (0.2.9-beta.4) Android pairs with the 0.2.9-beta.4
> Desktop companion (Sync Protocol v1). A stable upstream OpenWave desktop build cannot sync with
> this Android app.

## Original project and attribution

- **Upstream:** [bebeyat/openwave](https://github.com/bebeyat/openwave) — a free, ad-free desktop
  music player for Windows, macOS and Linux, written in Rust + Dioxus and licensed under
  **MIT OR Apache-2.0**. The upstream application, UI, brand and desktop features are the work of
  its author and contributors. See [NOTICE](NOTICE), [LICENSE-MIT](LICENSE-MIT) and
  [LICENSE-APACHE](LICENSE-APACHE).
- **This fork:** an independent Android port and Desktop companion maintained by
  `agapovpavel387-code` as a personal engineering portfolio project. It is not an official
  OpenWave release and is not endorsed by the upstream author.
- The desktop UI, catalog, player engine and existing desktop features below are inherited from
  upstream OpenWave 0.2.7. The Android app, sync/PC-audio subsystems, Kotlin/Android layer,
  diagnostics and build tooling are the fork's own additions.
- Upstream documentation that is still relevant to the shared desktop base (`docs/ARCHITECTURE.md`,
  `docs/CORE_API.md`, `docs/PRIVACY.md`, etc.) is kept in `docs/` with attribution.

## Features

### Android app

- **Standalone player.** Search YouTube Music via InnerTube (no login), local files through the
  Android file picker (SAF), playlists, likes, history, queue, themes and accent colors, fullscreen
  player, 15 languages.
- **Background playback.** ExoPlayer/Media3, `OpenWavePlaybackService` foreground service,
  `MediaSession`, notification and lock-screen controls, headset/Bluetooth buttons and next-track
  auto-advance.
- **Import playlists.** Spotify / Apple Music / YouTube / YouTube Music links and OpenWave share
  links; unmatched tracks are kept with a "Not found" badge.
- **Sound effects on device.** Speed/pitch, 10-band equalizer, bass boost, reverb, loudness; the
  settings are applied to the native ExoPlayer. Fullscreen visualizer where the device supports
  Android `Visualizer` (asks for microphone permission only when enabled).
- **Desktop → Android sync (Sync Protocol v1).** One-way sync of playlists, likes, history,
  settings whitelist, covers and local-track metadata (no audio files and no desktop paths).
  Discover a PC automatically on the local network, connect with one tap, confirm the 6-digit SAS
  code on both screens, preview changes, then apply with an automatic backup. QR scan and pasted
  link remain fallbacks.
- **PC audio on demand.** PC-local tracks are marked "PC only"; download them over the local
  network with an encrypted manifest/chunks, resumable `.part` files, persistent queue,
  Wi-Fi-only mode, pause/resume on network or PC changes, batch relink and a dedicated `dataSync`
  foreground service.
- **Wave (endless mood radio).** A personal station that never runs out: pick a mood/colour
  (calm, focus, happy, energy, romance, sad, night), tune **energy** and **familiarity**, and use
  “More like this” / “Less like this” to steer future picks. Ranking runs locally with transparent
  heuristics (catalog radio + mood search + local library fallback when offline); preferences and
  feedback stay in `wave-state.json` on the device. See [docs/WAVE.md](docs/WAVE.md).
- **On-device diagnostics.** Local JSONL/text logs with rotation, verbose debug toggle, optional
  complaint text and a bug-report export through SAF. Nothing is uploaded automatically; secrets,
  tokens and clipboard contents are not written into reports.
- **Manual backup/restore** of the collection (JSON).

### What this fork changes

- **Android mobile application** (`mobile/android/` + `src/` platform layer): native Android
  shell, Dioxus mobile UI, ExoPlayer/Media3 playback service, foreground download service,
  MediaSession/lock-screen controls, SAF file import, Android sound effects, visualizer, backup
  and diagnostics.
- **Desktop → Android sync (Sync Protocol v1)** (`src/sync/`): QR/link pairing, UDP discovery
  beacon on `41286`, automatic PC discovery, one-tap connect, 6-digit SAS confirmation, encrypted
  package delivery, preview, backup and additive apply.
- **PC audio on demand**: encrypted manifest/chunks served by the Desktop companion's local media
  server, resumable queue on Android, Wi-Fi-only mode, batch relink and `dataSync` foreground
  service.
- **Desktop companion additions**: sync host, discovery announcer, media server, fixed-port
  overrides and LAN troubleshooting scripts. All other desktop behaviour remains the upstream
  0.2.7 baseline.
- **On-device diagnostics**: rotating Rust/Kotlin logs, debug toggle, bug-report recorder and SAF
  export; nothing is uploaded automatically.
- **Build and release tooling**: reproducible Android release script with repo-local Gradle init
  scripts, USB ADB installer, beta-bundle builder and Windows companion packager.

## Architecture

```
┌──────────────────────────── Android APK ────────────────────────────┐
│  Dioxus mobile UI (Rust)  ──JNI/commands──►  Kotlin Android layer   │
│  shared core: catalog, library, player, sync client, diagnostics    │
│  mobile renderer (WebView)                  Media3/ExoPlayer service│
│                                             MediaSession, SAF, logs  │
└───────────────┬───────────────────────────────────────┬─────────────┘
                │ UDP 41286 discovery beacon (LAN)      │ HTTPS (catalog/audio/covers)
                ▼                                       ▼
┌──────────── Desktop Companion (Windows) ─────┐   YouTube Music / image hosts /
│  sync host + QR/link + SAS confirmation      │   lyric hosts (same as upstream)
│  LAN HTTP: encrypted sync package            │
│  media server: encrypted PC-audio chunks     │
│  upstream OpenWave desktop UI/player/engine  │
└──────────────────────────────────────────────┘
```

The Rust core owns library state, sync protocol/queue and crypto (AES-256-GCM/HKDF-SHA256 via
`ring`, SAS from `token` + `sid` + `device_id`); Kotlin owns Android audio, services,
notifications, SAF and platform logging. Sync Protocol v1 is documented in
[docs/SYNC_PROTOCOL.md](docs/SYNC_PROTOCOL.md); the Android port log is in
[docs/ANDROID_PORT.md](docs/ANDROID_PORT.md).

### Desktop companion additions (this fork)

- Desktop sync host and QR/link flow (`src/sync/`), plus the UDP discovery beacon (port `41286`)
  that lets the Android app find the PC without a QR code while the Desktop sync window is open.
- Local media server for encrypted PC-audio downloads.
- Fixed-port environment overrides and LAN troubleshooting scripts (`scripts/allow-firewall.ps1`,
  `scripts/sync-lan-bridge.mjs`) for networks where `openwave.exe` cannot receive inbound traffic
  directly.
- Everything else in the desktop tree is the upstream OpenWave 0.2.7 baseline, kept buildable and
  tested so the fork does not break the original app.

> [!CAUTION]
> **Privacy is documented honestly.** While the Desktop sync window is open, the Desktop broadcasts
> a plaintext UDP beacon every second on your local subnet (port `41286`) containing the PC name and
> a one-time link with the sync `token`. Any device in the same L2 network segment (including guest
> devices) can see it, and a device in that segment can spoof it. The only protection against a
> spoofed host is matching the 6-digit SAS code with the real PC screen. Do not open the sync window
> unnecessarily on shared/guest networks. Full details, including known limitations (P2/P3), are in
> [docs/BETA.md](docs/BETA.md#приватность-и-безопасность) and [docs/PRIVACY.md](docs/PRIVACY.md).

## Windows Desktop Companion — Experimental Beta

The Android beta's sync and PC-audio features need the Desktop companion from **this** repository /
release — upstream OpenWave 0.2.7 does not have `src/sync/` or the discovery beacon. This companion
is an **Experimental Beta** and is not an official upstream OpenWave release.

1. Download `OpenWave-Windows-Desktop-Companion-0.2.9-beta.4-x64-portable.zip` and extract it
   anywhere.
2. Run `openwave.exe`. The build is unsigned: if SmartScreen warns, choose **More info → Run
   anyway** only after checking the file against `SHA256SUMS`.
3. On first sync, allow `openwave.exe` through Windows Firewall for the network profile you use
   (Private is recommended; shared networks are unsafe for the beacon). If you have administrator
   rights, run from an elevated PowerShell:

   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts/allow-firewall.ps1 -Action allow
   powershell -ExecutionPolicy Bypass -File scripts/allow-firewall.ps1 -Action status
   ```

   If you cannot add a firewall rule but a TCP-capable allowed process such as Node.js exists,
   `scripts/sync-lan-bridge.mjs` plus the `OPENWAVE_*_PORT` overrides can bridge ports; this is a
   troubleshooting path for trusted LANs only.
4. In Desktop: **Settings → Storage → Sync with Android → Open**. Keep the window open while pairing;
   closing it stops the session and beacon.

## Sync with PC

1. Put the phone and PC on the same trusted LAN (no guest/client isolation).
2. Open the sync window on the Desktop companion (it starts broadcasting the UDP beacon on port
   `41286` and shows a QR as fallback).
3. On the phone, open the sync screen (the **Sync with PC** card on Home, **PC** in Library, or
   **Settings → Storage → Sync with PC**). The phone listens on UDP `41286`, finds the PC and shows
   **Connect to `<PC name>`**. Tap it, or use **Scan QR** / **Paste link** as fallback.
4. Compare the 6-digit code shown on the phone and on the PC, then confirm on the PC. Confirm only
   if the code matches and the device name is expected.
5. Review the changes on the phone and tap **Apply**. A backup is created automatically. After a
   sync, the phone offers to download PC audio.

Known discovery limits (P2/P3): a spoofed beacon is possible from the same subnet; verification of
the SAS code with the real PC is the only host protection, and the current UI does not yet show the
host IP in the confirmation dialog. The Android UDP listener runs for the lifetime of the app
process, not only while the sync dialog is open; if UDP port `41286` is already occupied,
auto-discovery fails silently (`discovery_listen_failed` in the log) while QR/link still works.

## Known limitations (closed beta)

- **Not a stable product promise.** Android is a closed beta installed manually from an APK
  (Play Protect / Samsung Auto Blocker may warn); the Desktop companion is an unsigned
  Experimental Beta (SmartScreen may warn). No Google Play, no Windows installer, no macOS/Linux
  companion builds.
- **Compatible versions required.** Beta.4 (0.2.9-beta.4) Android must be paired with the
  0.2.9-beta.4 Desktop companion; sync uses Sync Protocol v1. A different/upstream desktop build
  has no sync host.
- **One-way sync.** Desktop → Android only; playlists/likes/history created only on Android are
  not sent back to the PC.
- **Android 8.0+, arm64-v8a only**, tested on a Samsung Galaxy M22 (Android 13). No iOS.
- **Discovery privacy/security (P2/P3).** While the Desktop sync window is open, the UDP beacon
  broadcasts the PC name and one-time token in plaintext on the local subnet; any device in that
  segment can see and spoof it. Only matching the 6-digit SAS code with the real PC protects host
  selection; since 0.2.9-beta.1 the Desktop confirmation dialog also shows the host IP, and the
  UI note states that the token is in both the QR code and the beacon. The Android UDP listener
  runs for the app's lifetime (idle wait only, no periodic poll timer); if port `41286` is
  occupied, auto-discovery fails silently and QR/link fallback remains available.
- **Background playback / lock-screen (0.2.9-beta.2+, hardened in 0.2.9-beta.3/0.2.9-beta.4).**
  Automatic next-track transitions and lock-screen/notification Next/Previous are handled by raw tokio
  workers independent of the Dioxus/WebView scheduler (which pauses with the Activity); fixed and
  verified on device in `0.2.9-beta.2` (the `0.2.9-beta.1` pre-release had a known issue where
  playback stopped at the track boundary on a locked screen). `0.2.9-beta.3` serializes all
  controller mutations across UI/background threads, adds dead-UI fallback/rebinding and removes
  full-queue cloning from position ticks. Short transition wake/Wi-Fi locks are released on
  `load`/`play` and on a 45 s timeout; Wave refill, radio and sleep-timer tasks share the raw
  runtime. `0.2.9-beta.4` makes Wave mood changes switch immediately and rebuilds mobile touch
  gestures (swipe up/down fullscreen plus horizontal next/previous track swipes).
- **Background battery policy (0.2.9-beta.1+).** The download foreground service and its
  wake/Wi-Fi locks are held only while a transfer is running; waiting-for-PC queues are probed
  only while the app is in the foreground with exponential backoff. The visualizer runs only in
  the foreground while playing. See [CHANGELOG.md](CHANGELOG.md) and [docs/BETA.md](docs/BETA.md).
- **Limits of sync/PC audio.** PC audio requires the Desktop companion open on the same LAN;
  Android 15+ `dataSync` services have a 6-hour system limit and some vendors aggressively stop
  background services. Playlists with more than 500 songs may be truncated by public import
  sources; unmatched tracks are kept with a "Not found" badge.
- **Localization.** New sync UI strings are translated for English, Russian and Turkish; other
  locales fall back to English strings for those new elements.

## Privacy

OpenWave for Android has **no account, no telemetry, no analytics, no crash reporting and no online
storage**. Library, settings, playlists, caches, logs and bug reports stay in app-private storage
until you export a report yourself. Sync and PC-audio traffic stay on your local network and are
encrypted end to end (AES-256-GCM); account tokens and passwords are not synced and not logged.

The Android app uses the same Rust catalog/media code as Desktop for online music (YouTube Music
InnerTube, audio streams, cover images, lyrics if enabled, playlist imports). It does not use
`yt-dlp`, and Desktop-only features such as Phone Remote, Listen together, Spotify account sign-in
and self-update are not part of the Android beta surface. The full network table, Android storage
layout, sync details and the beacon/spoofing limitations are in [docs/PRIVACY.md](docs/PRIVACY.md).

## Installation

### Android (closed beta, outside Google Play)

1. Download the first-beta bundle zip (or the standalone APK). Copy the APK to the phone and open
   it in Files/your file manager.
2. If Android asks, allow installation from unknown sources for the app you are installing from.
3. Play Protect or Samsung Auto Blocker may warn or block a self-signed sideload APK. Choose
   **More info → Install anyway** when available; otherwise temporarily disable Play Protect app
   scanning (Google Play → profile → Play Protect → settings), install, then re-enable it. On
   Samsung One UI 6+, turn off Auto Blocker's unknown-source block temporarily. The Russian guide
   `README-BETA.ru.md` inside the bundle zip walks through every dialog.
4. At first launch allow notifications (Android 13+). Camera permission is requested only for QR
   scan; microphone/audio permission only if you enable the visualizer.
5. The most reliable route is USB/ADB from the extracted bundle on Windows:

   ```powershell
   scripts\install-android.cmd
   # or: powershell -ExecutionPolicy Bypass -File scripts/install-android.ps1
   ```

   The script finds `adb`, prints the APK SHA-256, installs with `adb install -r` and gives
   actionable errors. On the phone, enable Developer options → USB debugging and authorize the PC.
6. Check **Settings → About**: it should show `0.2.9-beta.4` and the build commit
   `af05fdb12d3a` (the public code commit the APK was built from; the docs/release commit may be
   newer).

### Windows Desktop Companion — Experimental Beta

See [Windows Desktop Companion — Experimental Beta](#windows-desktop-companion--experimental-beta)
above. The zip is portable (no installer), unsigned and not self-updating; it uses the Microsoft
Edge WebView2 Runtime already present on Windows 10/11.

## Build from source

Requirements: **Rust 1.95** (pinned in `rust-toolchain.toml`), Node.js 20+ only if you change
Tailwind styles (`tools/` is committed with `assets/main.css`), and for Android: JDK 17, Android
SDK (platform 34+, build-tools), NDK, Dioxus CLI (`dx` 0.7.x) and the `aarch64-linux-android`
Rust target. Details and environment variables are in [docs/ANDROID_PORT.md](docs/ANDROID_PORT.md)
and [docs/MOBILE.md](docs/MOBILE.md).

```powershell
# Desktop baseline (also validates the fork does not break upstream desktop code)
cargo test --locked
cargo build --release --locked

# Android debug APK (no signing secrets needed)
powershell -ExecutionPolicy Bypass -File scripts/build-android-release.ps1 -DebugBuild

# Android signed release APK (keystore/properties stay outside Git)
powershell -ExecutionPolicy Bypass -File scripts/build-android-release.ps1 -PropsFile C:\path\to\release.properties

# Assemble the first-beta bundle zip and SHA256SUMS.txt from a built APK
powershell -ExecutionPolicy Bypass -File scripts/build-beta-bundle.ps1
```

Android release signing uses environment variables (`OPENWAVE_KEYSTORE_PATH`,
`OPENWAVE_KEYSTORE_PASSWORD`, `OPENWAVE_KEY_ALIAS`, `OPENWAVE_KEY_PASSWORD`) or an external
`release.properties` file. **Never commit keystores, passwords, `release.properties` or personal
data directories** — `.gitignore` excludes them and CI does not sign releases.

## Repository layout

| Path | Purpose |
|---|---|
| `src/` | Shared Rust core: library, catalog, player, sync protocol/host/client/discovery, diagnostics |
| `mobile/android/` | Kotlin Android layer (`MainActivity`, playback/download services, diagnostics) and repo-local Gradle init scripts |
| `scripts/` | Android build, beta bundle and installer scripts, firewall/LAN bridge helpers, notices generation |
| `docs/` | Public beta, protocol, privacy, diagnostics, mobile build and release documentation |
| `assets/`, `tools/` | UI assets, translations (15 locales) and Tailwind/icon generation tooling |
| `installer/` | Upstream Windows installer definition (reference only for this beta portable zip) |
| `dist/`, `target/`, `.gradle-user/` | Build outputs — ignored, never committed |

The repository is public for portfolio and closed-beta distribution. Internal development reports
(`BETA2_REPORT.md`, `DEVELOPMENT_SUMMARY.md`, `SYNC_AUDIT.md`), the upstream Cloudflare share page
(`site/`) and the upstream remote worker (`remote-worker/`) are intentionally **not** part of the
public tree. Removing `site/` and `remote-worker/` does not break the shared Desktop baseline at
runtime: upstream OpenWave's share page (`openwave.pages.dev`) and remote relay
(`openwave-remote.vionic2.workers.dev`) are hosted upstream and remain referenced by the Desktop
code. What is intentionally excluded is the ability to **redeploy** those Cloudflare services from
this fork; the upstream-hosted services are still third-party dependencies documented in
[docs/PRIVACY.md](docs/PRIVACY.md). The ignored upstream relay smoke test
(`live_online_roundtrip`) requires an upstream checkout with `remote-worker/smoke.mjs`.

## FAQ

<details>
<summary><b>Do I need an account or Google Play?</b></summary>
No. There is no OpenWave account, no sign-in to YouTube/Google, and no Play Store listing. The APK
is distributed only from GitHub Releases as a pre-release.
</details>

<details>
<summary><b>Why does Android/Play Protect warn about the APK?</b></summary>
The APK is self-signed and installed outside Google Play, so Play Protect cannot verify its
publisher. Verify the SHA-256 against `SHA256SUMS` and use the install steps above.
</details>

<details>
<summary><b>Does sync work with the official upstream desktop app?</b></summary>
No. Upstream OpenWave 0.2.7 has no sync host, discovery beacon or media server. Use the OpenWave
Windows Desktop Companion — Experimental Beta from this repository's release. Both devices must be
on the same trusted LAN, must use compatible protocol versions (beta.4 / 0.2.9-beta.4 Android
+ 0.2.9-beta.4 companion), and the Desktop sync window must stay open.
</details>

<details>
<summary><b>What leaves my phone or PC?</b></summary>
Only what your actions require: catalog/search/stream/cover requests to the same hosts as upstream
OpenWave, and encrypted sync/PC-audio traffic to your own PC over the local network. The UDP
discovery beacon broadcasts the PC name and one-time sync token in plaintext on the local subnet
while the Desktop sync window is open. Nothing is sent to a developer server. See
[docs/PRIVACY.md](docs/PRIVACY.md).
</details>

<details>
<summary><b>Why arm64-v8a and Android 8.0+ only?</b></summary>
The closed beta ships only the arm64 native library and targets `minSdk 26`; it was tested on a
Samsung Galaxy M22 (Android 13). Other ABIs and iOS are not part of this beta.
</details>

## Legal notice

OpenWave for Android is an **unofficial** fork of OpenWave and is not affiliated with, endorsed by
or sponsored by the upstream OpenWave project, YouTube, Google, Spotify, Discord or LRCLIB; their
names and trademarks belong to their owners. It reaches YouTube Music through public,
undocumented interfaces without logging in. That access can break at any time and may not be
permitted by those services' terms in every situation. OpenWave is intended for **personal,
non-commercial use**: offline copies are for your own listening, and the project hosts or
redistributes no media content. **You are responsible for how you use it** and for following the
terms of the services you connect to and the laws where you live. The APK is distributed outside
Google Play, unsigned by Google, and signed with the project's own beta key. The software is
provided as is, without warranty.

## Contributing

Bug reports, translations and focused pull requests are welcome. Read
[CONTRIBUTING.md](CONTRIBUTING.md) first (clean-room provenance, DCO sign-off, dual licensing and
the Rust + Android checks), and the [Code of Conduct](CODE_OF_CONDUCT.md). Found a security problem?
See [SECURITY.md](SECURITY.md) — do not open a public issue.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your
option (SPDX: `MIT OR Apache-2.0`). Upstream OpenWave is copyright its contributors; modifications
in this fork are provided under the same dual license (see [NOTICE](NOTICE)). Third-party
components are listed with their licenses in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
