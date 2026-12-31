# Security policy

## Supported versions

OpenWave for Android is a pre-1.0 closed beta. Only the **latest published beta** receives
security fixes.

| Version | Supported |
|---|---|
| latest Android beta pre-release / matching Windows Desktop Companion beta | yes |
| older beta builds | no, please update |

This repository is an **independent fork** of [bebeyat/openwave](https://github.com/bebeyat/openwave).
Security issues that exist only in the unchanged upstream desktop baseline should be reported to the
upstream project at <https://github.com/bebeyat/openwave/security/advisories/new> as well.

## Reporting a vulnerability

Please **do not open a public issue** for security problems.

Report privately through GitHub's security advisories for this repository:
<https://github.com/agapovpavel387-code/openwave-android/security/advisories/new>

If private reporting is unavailable, open an issue that only asks for a private contact (no
details of the problem). Please include what you found, the version/build reference, steps to
reproduce, and the impact you expect. You will get an acknowledgement within about 7 days; this is
a personal portfolio/beta project maintained on a best-effort basis, so fix times vary.

## Scope

In scope:

- the Android APK (`app.openwave.player`), the tester bundle, the Windows Desktop Companion beta
  and the release/install scripts; signing and checksum handling;
- **Sync Protocol v1** on Android and the Desktop companion: QR/link pairing, UDP discovery beacon
  on port `41286`, SAS confirmation, encrypted package transfer, preview/apply/backup;
- **PC audio on demand**: manifest/chunk server, resumable download queue, `dataSync` service;
- on-device diagnostics/logs/bug reports (secret redaction, path traversal, unsafe exports);
- bundled third-party components where the issue is in our usage/configuration.

Out of scope / already documented known limitations (still welcome as hardening ideas, but not
treated as new vulnerabilities):

- **UDP beacon disclosure (by design, documented):** while the Desktop sync window is open, the
  PC name and one-time sync token (also in the QR/link) are broadcast in plaintext on the local
  subnet every second; any device in the same L2 segment can read and spoof it. Only matching the
  6-digit SAS code with the real PC protects host selection. Do not open the sync window on
  shared/guest networks.
- **Host IP is not yet shown in the Desktop confirmation UI** (planned improvement; the device
  name, platform, version and SAS code are shown).
- **Android UDP listener lifetime / port conflict:** the listener binds `0.0.0.0:41286` for the app
  process lifetime; if the port is occupied, discovery silently fails and QR/link remains.
- **Stale UI string in the beta.6 APK/Desktop source:** `sync.desktop.security_note` still says
  the pairing secret is only in the QR code; the token is also in the UDP beacon. Disclosed in
  `docs/BETA.md` and `docs/PRIVACY.md`; fix planned for the next APK rebuild.
- vulnerabilities in YouTube, Google, Spotify, LRCLIB, yt-dlp, Cloudflare-hosted upstream services,
  Microsoft Edge WebView2 or Android itself (report those upstream);
- social-engineering or physical-access scenarios.

What the apps contact on the network, including the beacon and local sync, is documented in
[docs/PRIVACY.md](docs/PRIVACY.md).
