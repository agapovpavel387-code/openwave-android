# Contributing to OpenWave for Android

Thanks for helping. This is a personal, independent Android fork of
[OpenWave by bebeyat](https://github.com/bebeyat/openwave) (MIT OR Apache-2.0), maintained as a
portfolio project and closed-beta distribution. Clear, focused pull requests and issue reports are
welcome. By taking part you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).

## Scope and provenance

- **Clean-room rule (important).** Do not copy code, text, strings, icons or assets from other
  applications unless their license is compatible and you record it. In particular never copy from
  GPL, AGPL, LGPL, PolyForm, BSD-4 or "source-available" players, proprietary software, decompiled
  or leaked sources. Write your own implementation from public documentation and your own
  understanding. Every new dependency or bundled asset needs a license compatible with
  MIT OR Apache-2.0 distribution; add it to `scripts/notices-header.md` / regenerate
  `THIRD_PARTY_NOTICES.md` in the same pull request (see "Dependencies" below).
- **Independent fork.** Upstream desktop features and bug reports belong to
  <https://github.com/bebeyat/openwave>. This repository owns the Android app, Sync Protocol v1,
  UDP discovery, PC-audio downloads, diagnostics, build/release tooling and the clearly labelled
  **OpenWave Windows Desktop Companion — Experimental Beta**.
- Do not include signing keystores, passwords, `release.properties`, personal `%APPDATA%\OpenWave`
  data, device serials, local absolute paths or unredacted tester logs in commits, issues or PRs.
- Report security problems privately (see [SECURITY.md](SECURITY.md)), not as a public issue.

## Dual license and DCO

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this fork is licensed under **MIT OR Apache-2.0**, without additional terms. Sign off each commit
with `git commit -s` (Developer Certificate of Origin 1.1, <https://developercertificate.org/>).
By signing off you certify that you wrote the contribution or have the right to submit it under
this license.

## Setup

- **Rust 1.95** (`rustup` reads `rust-toolchain.toml`) and Node.js 20+ only if you change Tailwind
  styles (`tools/`; `assets/main.css` is committed).
- **Desktop build/test:** Windows with MSVC build tools (upstream baseline), or
  `cargo test --locked` / `cargo build --release --locked` on the desktop target.
- **Android build:** JDK 17, Android SDK (platform 34+, build-tools), NDK, Dioxus CLI (`dx` 0.7.x),
  Rust target `aarch64-linux-android`. Environment details are in
  [docs/ANDROID_PORT.md](docs/ANDROID_PORT.md), [docs/MOBILE.md](docs/MOBILE.md) and
  `scripts/build-android-release.ps1`.

```powershell
# Desktop baseline tests (306 passed, 2 ignored expected at 0.2.8-beta.6)
cargo test --locked

# Android debug APK (no signing secrets needed)
powershell -ExecutionPolicy Bypass -File scripts/build-android-release.ps1 -DebugBuild

# Beta tester bundle and checksums (after a release APK exists in dist/)
powershell -ExecutionPolicy Bypass -File scripts/build-beta-bundle.ps1

# Windows Desktop Companion portable zip (after cargo build --release --locked)
powershell -ExecutionPolicy Bypass -File scripts/package-desktop-portable.ps1
```

Android release builds use `OPENWAVE_KEYSTORE_PATH`, `OPENWAVE_KEYSTORE_PASSWORD`,
`OPENWAVE_KEY_ALIAS`, `OPENWAVE_KEY_PASSWORD` or an external `-PropsFile release.properties`.
Never commit or upload those files.

## Checks (run before opening a pull request)

```powershell
cargo test --locked
node scripts/gen-notices.mjs --check     # rewrites THIRD_PARTY_NOTICES.md; commit if changed
cd tools; npm ci; npm run css; cd ..
git diff --exit-code assets/main.css
```

Recommended when touching Rust code: `cargo fmt --all -- --check`,
`cargo clippy --locked --all-targets -- -D warnings` (CI currently gates on tests, CSS freshness,
notices and the public-tree guard; see `.github/workflows/ci.yml`). When changing UI strings,
keep all locale files valid JSON and update English, Russian and Turkish for new sync UI strings;
other locales may fall back to English for new keys until translated. Never change the sync
protocol in a breaking way: JSON schemas are additive, see
[docs/SYNC_PROTOCOL.md](docs/SYNC_PROTOCOL.md).

## Dependencies and notices

After changing `Cargo.toml`, `Cargo.lock` or `scripts/notices-header.md`:

```powershell
node scripts/gen-notices.mjs --check    # regenerates THIRD_PARTY_NOTICES.md; fails on non-permissive licenses
```

Android Gradle dependencies are pinned in the Dioxus-generated project and documented in the
Android section of `scripts/notices-header.md`; update that section and
`docs/PRIVACY.md` if you add a network request or an Android component.

## Pull request checklist

- [ ] Focused change described (what and why; screenshots for UI changes if useful).
- [ ] I wrote this code myself or it comes from a compatible-licensed source recorded in
      `THIRD_PARTY_NOTICES.md`; nothing copied from GPL or another incompatible app.
- [ ] Commits are signed off (`git commit -s`), authored without personal secrets or local paths.
- [ ] `cargo test --locked`, CSS freshness and notices checks pass; Android debug build checked if
      the change touches Kotlin/Gradle/Android sources.
- [ ] Tests added or updated for new logic; protocol changes stay additive and compatible.
- [ ] `docs/PRIVACY.md` updated for any network/privacy change; `SECURITY.md` scope updated if
      needed; `docs/beta/README-BETA.ru.md` updated if tester-facing flow/limitations change.
- [ ] `CHANGELOG.md` has an entry under "Unreleased" for user-visible changes.
- [ ] No APK, `dist/`, `.gradle-user/`, keystore, `release.properties`, logs or device data.

## Reporting bugs and ideas

Use the issue templates. Include the app version/build reference from **Settings → About**, phone
model/Android version, and the in-app bug report from **Settings → Diagnostics** (it stays on
your device until you export and attach it). Redact personal information. For security problems
do **not** open a public issue; see [SECURITY.md](SECURITY.md).
