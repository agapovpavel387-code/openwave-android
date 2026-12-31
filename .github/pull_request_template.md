## What and why

<!-- What does this change, and why? Link the issue. Add screenshots for UI changes if useful. -->

## Checklist

- [ ] Focused change, described above; no APK, `dist/`, `.gradle-user/`, keystore, `release.properties`, logs, device serials or local paths
- [ ] I wrote this myself or it comes from a compatible-licensed source recorded in `THIRD_PARTY_NOTICES.md`; nothing copied from GPL or other incompatible apps (clean-room rule, see CONTRIBUTING.md)
- [ ] Commits are signed off (`git commit -s`); I agree my contribution is dual-licensed MIT OR Apache-2.0
- [ ] `cargo test --locked`, CSS freshness (`npm run css` in `tools/`) and `node scripts/gen-notices.mjs --check` pass
- [ ] Android debug build checked if Kotlin/Gradle/Android sources changed (`scripts/build-android-release.ps1 -DebugBuild`)
- [ ] Tests added or updated; new UI strings exist in the locale files (at least English/Russian/Turkish, with fallback noted)
- [ ] `docs/PRIVACY.md` updated if a network request or data flow was added or changed; `docs/SYNC_PROTOCOL.md` stays additive/compatible
- [ ] `docs/beta/README-BETA.ru.md` updated if tester-facing steps or known limitations changed
- [ ] `CHANGELOG.md` updated under "Unreleased"
- [ ] Does not break the upstream desktop baseline (`cargo build --release --locked` still works)
