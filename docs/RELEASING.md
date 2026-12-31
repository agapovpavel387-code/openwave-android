# Releasing OpenWave for Android

**Every release step is performed manually by the repository owner.** Signed Android APKs are
built offline with an external keystore; no signing key, password or `release.properties` is ever
committed to Git or uploaded to GitHub Actions. CI only checks the repository (`cargo test`,
Tailwind CSS freshness, third-party notices).

Repository: `agapovpavel387-code/openwave-android` (personal portfolio fork of
`bebeyat/openwave`).

## Version scheme and tags

- Android app version: `0.2.8-beta.6` / `versionCode 20806` (encoded as `0.2.8-beta.6` and
  `20806` in `Cargo.toml`, `scripts/build-android-release.ps1` and
  `mobile/android/openwave-android.init.gradle`). Keep all three in sync.
- Android tags: `android-v<version>` (for example `android-v0.2.8-beta.6`). They are **not**
  `v*` tags, so they do not trigger any desktop release workflow and the Desktop updater's
  `releases/latest` parser ignores them.
- Every Android release is published as a GitHub **pre-release** (closed beta). Do not mark it as
  a stable latest release.
- Desktop companion releases use the same beta version in their asset names
  (`OpenWave-Desktop-<version>-windows-x64-portable.zip`); they are not self-updating.

## 1. Run every check locally

```powershell
cd tools; npm ci; npm run css; cd ..
git diff --exit-code assets/main.css
cargo test --locked                      # expected: 316 passed, 0 failed, 2 ignored (current tree)
node scripts/gen-notices.mjs --check     # rewrites THIRD_PARTY_NOTICES.md; commit if changed
cargo build --release --locked           # Desktop companion executable
```

The public tree must not contain personal paths, device serial numbers, hostnames, keystores,
`release.properties`, `dist/`, `target/` or `.gradle-user/`. Check `.gitignore` and run:

```powershell
git status --short
git ls-files | Select-String -Pattern '(\.jks|\.keystore|release\.properties|\.env$|^(dist|target|\.gradle-user)/)'
```

Before pushing, scan tracked files for personal paths, device serials, hostnames and test-network
markers; `scripts/check-public-tree.ps1` (run by CI) performs this guard automatically.

## 2. Android signed APK (offline)

Signing material lives outside the repository (for the original beta build:
`..\openwave-release\release.properties` with a PKCS#12 keystore). Never copy it into the repo
or into a release asset.

```powershell
$env:OPENWAVE_RELEASE_PROPS = 'C:\path\to\release.properties'
powershell -ExecutionPolicy Bypass -File scripts/build-android-release.ps1
```

Verify the result with Android build-tools:

```powershell
& "$env:ANDROID_HOME\build-tools\37.0.0\apksigner.bat" verify --verbose --print-certs `
  dist\OpenWave-Android-0.2.8-beta.6-arm64-v8a-release.apk
& "$env:ANDROID_HOME\build-tools\37.0.0\aapt2.exe" dump badging `
  dist\OpenWave-Android-0.2.8-beta.6-arm64-v8a-release.apk | Select-Object -First 6
```

Expected for beta.6: `versionCode=20806`, `versionName=0.2.8-beta.6`,
`package: name='app.openwave.player'`, `native-code: 'arm64-v8a'`, and V2 certificate
`CN=OpenWave Beta` with SHA-256
`a151114523d94df992e798a972212b89e502aed08fd0a63bb231ae0649bd2b4f`.
APK SHA-256: `a921a2498e325dbde491f1f7f0bb7726f012e5ddf43d9cd7f1b25899225133d3` (23 362 068 bytes).

## 3. Assemble the Android first-beta bundle

The tester README and bug-report template are tracked under `docs/beta/`; do not edit the copies in
`dist/` directly. After changing the APK, scripts, or `docs/beta/*`, rebuild the bundle:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/build-beta-bundle.ps1
```

This creates `dist/OpenWave-Android-<version>-first-beta/` with the APK, `README-BETA.ru.md`,
`BUG-REPORT-TEMPLATE.txt`, `install-android.ps1/.cmd` and a fresh `SHA256SUMS.txt` (UTF-8, no
BOM), then zips it to `dist/OpenWave-Android-<version>-first-beta.zip`. It prints the zip size and
SHA-256. Update those values in `docs/BETA.md`, `docs/DIAGNOSTICS.md`,
`docs/PC_AUDIO_DOWNLOAD.md` and the release `SHA256SUMS` when they change.

The Android APK binary is unchanged by bundle regeneration; only the documentation/scripts inside
the archive change.

## 4. Windows Desktop companion portable zip

The Desktop companion is clearly separated as **OpenWave Windows Desktop Companion — Experimental
Beta** (not an official upstream desktop release): it is unsigned and not self-updating, Windows
x64 only, portable (no installer), and intended to pair with the Android beta over Sync Protocol
v1.

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-desktop-portable.ps1
```

The script reads `Cargo.toml`'s version, stages `openwave.exe` plus `README.md`, `NOTICE`,
licenses, `THIRD_PARTY_NOTICES.md`, `CHANGELOG.md`, `docs/PRIVACY.md`, `docs/BETA.md`,
`docs/SYNC_PROTOCOL.md`, `docs/DIAGNOSTICS.md`, `docs/PC_AUDIO_DOWNLOAD.md`,
`scripts/allow-firewall.ps1/.cmd`, `scripts/sync-lan-bridge.mjs` and a `READ-ME-FIRST.txt` that
labels the artifact "OpenWave Windows Desktop Companion — Experimental Beta" into
`dist/OpenWave-Windows-Desktop-Companion-<version>-x64-portable.zip`. Builds are unsigned;
SmartScreen may warn. Verify against `SHA256SUMS` before running.

## 5. Release assets and SHA256SUMS

Collect release assets in `dist/` and write a top-level `SHA256SUMS` (ASCII, `sha256sum -b`
style: `<hash> *<filename>`):

- `OpenWave-Android-0.2.8-beta.6-first-beta.zip`
- `OpenWave-Android-0.2.8-beta.6-arm64-v8a-release.apk`
- `OpenWave-Windows-Desktop-Companion-0.2.8-beta.6-x64-portable.zip`

The inner bundle `SHA256SUMS.txt` lists only the files inside the zip; the top-level release
`SHA256SUMS` lists the downloadable assets. Both must match their files byte for byte.

## 6. Commit, tag and publish the GitHub pre-release

1. Move `CHANGELOG.md` "Unreleased" entries under the dated version section if needed; commit
   source/docs on `main`. Never push the local `master` development branch.
2. Push `main` and create an annotated tag on the release commit:

   ```powershell
   git tag -a android-v0.2.8-beta.6 -m "OpenWave for Android 0.2.8-beta.6 - closed beta"
   git push origin main android-v0.2.8-beta.6
   ```

3. Create the pre-release and attach the assets:

   ```powershell
   gh release create android-v0.2.8-beta.6 `
     dist/OpenWave-Android-0.2.8-beta.6-first-beta.zip `
     dist/OpenWave-Android-0.2.8-beta.6-arm64-v8a-release.apk `
     dist/OpenWave-Windows-Desktop-Companion-0.2.8-beta.6-x64-portable.zip `
     dist/SHA256SUMS `
     --repo agapovpavel387-code/openwave-android `
     --prerelease `
     --title "OpenWave Android 0.2.8-beta.6 - Beta + Windows Desktop Companion - Experimental Beta" `
     --notes-file dist/RELEASE-NOTES.md
   ```

4. Release notes must state: closed beta / no Google Play; arm64-v8a Android 8+; unsigned Desktop
   companion required for sync/PC-audio (upstream desktop 0.2.7 does not work); install/Play
   Protect guidance; privacy disclosure about the plaintext UDP beacon token and SAS requirement;
   known limitations (stale `sync.desktop.security_note` UI string in beta.6 Android APK, host IP
   not yet shown in confirmation, Android UDP listener lifetime/port 41286 conflict); APK was built
   and verified before GitHub publication and is unchanged (`a921a249…33d3`).

5. Download every asset back from GitHub and verify SHA-256/size against `SHA256SUMS`. Confirm the
   release page, README links and `install-android.ps1` work without authentication.

## Repository settings for a public release

- Enable **Private vulnerability reporting** (SECURITY.md relies on it), Dependabot alerts and
  security updates, secret scanning and push protection.
- Actions permissions: read-only by default (`contents: read` in CI). No release workflow needs
  write access.
- Protect `main` with required status check `CI / check` once CI is green.
- Issues enabled; Discussions optional (the issue-template config points to Discussions only if
  you enable them — edit `.github/ISSUE_TEMPLATE/config.yml` accordingly).

## What is intentionally not in this public repository

- Internal development reports (`BETA2_REPORT.md`, `DEVELOPMENT_SUMMARY.md`, `SYNC_AUDIT.md`) —
  kept only in the private development history.
- The upstream Cloudflare share page (`site/`, deployed at `openwave.pages.dev`) and the upstream
  remote worker (`remote-worker/`) — those remain upstream infrastructure; shared links and the
  upstream phone-remote relay in the Desktop baseline still use the upstream hosted services.
- Signing keystores, `release.properties`, personal `%APPDATA%\OpenWave` data and test-device logs.

## If something goes wrong

A published tag and release should not be silently moved or replaced. Delete a broken draft
release, fix the issue, bump the version, tag a new `android-v<version>` and publish a new
pre-release. For a mistaken pre-release, delete it and the tag (`git push origin
:refs/tags/android-v...`, `git tag -d android-v...`) before re-creating.
