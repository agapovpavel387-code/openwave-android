# Changelog

All notable changes to OpenWave for Android (this independent fork) are documented here, followed by
the upstream OpenWave desktop changelog for the shared 0.2.7 baseline. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.9-beta.4] - 2026-12-31

### Fixed (Wave — mood changes and selection)

- **Changing the mood now changes the music immediately.** While Wave is active, the tuning
  sheet's primary action is **Switch wave** (`wave.apply_now`): `wave::retune()` fetches a fresh
  mood batch and calls `play_now` with its first track, replacing the old queue instead of
  silently keeping the current song. When Wave is inactive the sheet still only saves
  preferences. Repairing a stale refill from an old wave session can no longer clear the new
  session's `REFILLING`/`END_PENDING` flags.
- **Mood-first candidate pool:** `fetch_wave_batch` now starts with the mood/energy catalog search,
  then uses two distinct artists from those results as radio seeds; continuing refills also use
  the current Wave track as a radio seed. Local-library tracks are only appended when the catalog
  returned fewer than four candidates, and PC-only `remote_local` placeholders are skipped.
- **Stronger mood/energy ranking, weaker familiarity:** mood keyword score is now the primary
  component (up to +1.7 with a match bonus) and dwells above familiarity (`±0.4`); energy
  weighting is `±0.8`. The same candidate pool now yields different top tracks for calm, energy
  and sad moods (unit test).
- **Transparent UI and diagnostics:** the Wave sheet adds a "How Wave picks tracks" block
  (metadata search, similar artists, likes/history/feedback, no audio analysis; mood change
  switches immediately). Rust/Kotlin logs now include `wave_start`, `wave_fetch`,
  `wave_play`, `wave_retune`, `wave_refill` and `wave_error` events.

### Fixed (mobile touch gestures)

- Rewrote `assets/mobile_gestures.js` as a touch state machine using `touchstart`, `touchmove`,
  `touchend` and `touchcancel` (instead of relying only on `touchend`), with direction locking,
  movement thresholds and capture-phase click suppression. `touch-action: none` on the dock and
  fullscreen header prevents Android WebView from turning swipes into scroll/overscroll and
  cancelling them; `.ow-m-fs-scroll` keeps `touch-action: pan-y` so lyrics still scroll.
- Existing vertical gestures now work again: swipe up on the docked player opens fullscreen, swipe
  down from the fullscreen header closes it. Added horizontal swipe left/right on the fullscreen
  page for next/previous track via hidden proxy buttons (`data-ow-swipe-next` /
  `data-ow-swipe-prev`); seek sliders and other sliders never start a gesture.
- Version pair bumped to **0.2.9-beta.4 / 20904**; `cargo test --locked`: **326 passed, 0 failed,
  2 ignored**.

## [0.2.9-beta.3] - 2026-12-31

### Fixed (T1/T2 — controller serialization and dead-UI fallback)

- **T1 (P1) — controller ops serialization:** all state-mutating controller entry points
  (transport, queue edits, events, loader apply/failure, radio/Wave/refill, sleep timer, session
  persist and Android media-key apply) now run under a reentrant global ops lock
  (`player::dispatch::with_ops`; no lock is held across `.await`).
  UI scheduler and raw tokio workers can no longer interleave `advance`/`start_current` with
  `pause`/`resume` and leave the engine playing while `Live` says Paused. Unit tests cover
  reentrancy, parallel counter serialization and a boundary advance/pause/resume race.
- **T2 (P2) — dead UI consumer fallback:** foreground event/media-key channels are no longer
  one-shot receivers. `player::dispatch::UiBridge` stores the current sender and `bind()` creates
  a fresh receiver on every UI mount (PlayerRoot remount in a warm process); when the UI consumer
  is missing or its receiver is dead, the worker applies the event inline and logs
  `event_dropped_ui_dead` (`route=background_fallback`) instead of silently losing it. Covered by
  host tests for flip routing, dead-consumer fallback and re-binding.
- **T3 (P2) — hot-path reads:** `Live` stores the queue and Wave view in `Arc` (O(1) snapshot),
  point getters (`shared::read`) replace whole-state clones for status/position/duration/volume/
  current track, and `sync_ui_from_live` uses per-field dirty bits, so a position tick only
  touches the position signal instead of comparing/cloning the queue. Unit test covers
  position-only dirty sync.
- **T4 (P2) — testable routing core:** routing/boot/ops logic moved out of `#[cfg(android)]` into
  `src/player/dispatch.rs` and is exercised by host `cargo test`: foreground↔background flip
  applies each event exactly once, dead UI fallback, re-binding, idempotent boot gate,
  serialization and boundary race.
- **T5 (P2/P3) — Phone Remote limitation documented:** `src/features/remote/mod.rs` remains on the
  Dioxus UI task and does not process remote commands while the app is backgrounded/locked; this
  is now recorded in `docs/BETA.md`.
- **T6 (P3) — hygiene:** `spawn_detached` warns when the backend runtime is not initialized;
  listen-together guest state is mirrored in an atomic flag so `controller::add_tracks` no longer
  reads the Dioxus `SESSION` signal; pending background toasts are capped (8) and identical
  consecutive toasts coalesced.
- Version pair bumped to **0.2.9-beta.3 / 20903**; `cargo test --locked`: **325 passed, 0 failed,
  2 ignored**.

## [0.2.9-beta.2] - 2026-12-31

### Fixed (area 2 — background auto-next and media keys on the lock screen)

- **Root cause confirmed (H1):** the engine-event and media-key consumers were `use_future`
  tasks on the Dioxus/WebView scheduler, which stops being polled while the Activity is paused
  (screen off/locked). Kotlin logs and the 45 s transition lock were alive, events accumulated,
  and they were applied ~0.7 s after `onResume`.
- Engine events (`ended`, `state_*`, errors, time/volume) and media keys are now consumed by raw
  tokio workers spawned on the backend runtime in `launch()` **before** Dioxus starts
  (`src/player/shared.rs`, `engine.rs`, `media_keys.rs`). In the background they apply the same
  controller logic directly; in the foreground they forward to the existing UI consumers.
  Loader, radio, Wave refill, sleep timer and session persistence tasks run on the same runtime.
- Authoritative playback state (queue, status, position/duration, volume, Wave view, sleep timer)
  lives in a thread-safe `Live` state (`player::shared`); foreground Dioxus `GlobalSignal`s are
  updated immediately on the Dioxus thread and mirrored by `ui_sync_loop` after background
  changes (toasts and library revisions are deferred the same way). No signal is touched from a
  raw tokio thread; `Cargo test` covers off-thread update → signal sync.
- Diagnostics: `event_deliver` (JNI entry) and `event_consumed` (`route=background|ui`) for
  state/media-key events plus `advance`, `load_start/resolved/failed`, `ended` and
  `media_key_apply` are mirrored to Kotlin `DiagLog`/logcat via `platformCall("diagLog")`.
  `media_key_dropped_no_runtime` previously stayed silent because the sender existed while the
  Dioxus consumer was frozen; the raw worker now starts at process launch before any JNI event.
- Live acceptance on Galaxy M22 (Android 13, `0.2.9-beta.2`/20902): with the screen off in
  `Dozing` and `foreground=false`, track boundary produced
  `ended → advance auto=true action=play → load_start g=4 → load_resolved 4 ms → command load →
  transition_lock_release reason=load → ready → is_playing=true` on the next online track;
  `input keyevent 87/88` (next/previous) applied in the background with
  `event_deliver/event_consumed kind=media_key route=background` and updated lock-screen metadata;
  returning to the app showed the new track and playing position. Back matrix on device:
  fullscreen, Wave sheet, queue drawer and keyboard-dismiss all handled by Back without leaving
  the app; idle `dumpsys power` has no `openwave:download`/`openwave:transition` locks and no
  download/playback service in the background.
- Version pair bumped to **0.2.9-beta.2 / 20902** for Android and Windows Desktop Companion.
  `cargo test --locked`: **319 passed, 0 failed, 2 ignored**.

## [0.2.9-beta.1] - 2026-12-31

### Changed (beta.7 hotfixes + Wave)

- **Diagnostics (area 1):** bug reports now include independent 128 KiB tails of Rust
  `openwave.log` and Kotlin `android.log` (with `.1..3` rotations; buffered Kotlin writes), so a
  noisy Kotlin log can no longer hide Rust playback/sync events. Added `app_state` platform
  snapshot (Activity foreground state, playback/download service state, wake/Wi-Fi/transition
  locks, visualizer, queue), events for `ended`, media keys, `load_start/resolved/failed`,
  `advance`, lock acquire/release, visualizer start/release and activity lifecycle; removed
  high-frequency INFO `platformCall` spam for `downloadService`/`freeSpace`/`appState`.
- **Background / lock screen (area 2):** `OpenWavePlaybackService` takes a 45 s partial-WakeLock +
  Wi-Fi lock from `ended` / media-key next/prev until `load`/`play`/error (logged acquire/release),
  logs playback state transitions and media-key delivery/application, and runs the UI position
  tick only in the foreground at 1 Hz (was 4 Hz even in the background).
- **Battery (area 3):** `OpenWaveDownloadService` holds wake/Wi-Fi locks only while a transfer is
  actually `running` (10 min wake-lock timeout renewed by progress), uses plain `WIFI_MODE_FULL`
  instead of low-latency, uses no locks for `queued`/`waiting`/`paused`, and stops foreground +
  locks when waiting/paused/stopped; added notification Pause/Cancel actions routed to Rust via
  JNI. Replaced the 250 ms `watch_android` and 120 ms mobile Back/keyboard polling loops with
  event-driven notifications; PC probing for a waiting queue happens only in the foreground with
  exponential backoff (5 s → 60 s); idle UDP discovery waits on the socket without a timer;
  visualizer runs only in the foreground while playing and is released on pause/background;
  large queues show a size/time/charger hint.
- **Sync backlog (area 4):** `sync.desktop.security_note` corrected in all 15 locales (QR + UDP
  beacon token disclosure); Desktop SAS confirmation shows the host IP.
- **Wave P1/P2/P3:** listen-together guest deactivates Wave before replacing the host queue;
  retune after an ended queue advances to the new track instead of leaving Play dead; energy
  keyword duplicates removed and inactive-restart documented.

### Added (Wave — endless mood radio)

- **Wave** card on Home and tuning sheet: seven mood/colour presets, energy and familiarity
  sliders, “More like this” / “Less like this” feedback that learns per mood, endless queue
  refill with local ranking from catalog radio + mood search + local-library fallback.
- Local `wave-state.json` (additive, schema_version 1) for preferences and per-mood feedback;
  no new network destinations or telemetry. Documented in `docs/WAVE.md` and `docs/PRIVACY.md`.
  Unit tests for ranking, mood/energy/familiarity effects, exclusions/diversity, persistence and
  offline fallback.

### Added (GitHub public release preparation)

- Public repository for the independent **OpenWave for Android** fork: English main README with
  provenance/attribution, architecture, known limitations and Windows Desktop Companion labelling;
  honest privacy documentation for the UDP discovery beacon, SAS flow and Android storage;
  contributing/security/code-of-conduct docs adapted to the fork; Android-focused issue/PR
  templates; tracked beta tester README and bug-report template under `docs/beta/`.
- Tracked release tooling: `scripts/build-beta-bundle.ps1` (deterministic tester bundle and
  `SHA256SUMS.txt`) and `scripts/package-desktop-portable.ps1` (Experimental Beta Windows
  portable zip with `READ-ME-FIRST.txt`). Android APK is unchanged (`a921a249…33d3`).
- Removed internal development reports (`BETA2_REPORT.md`, `DEVELOPMENT_SUMMARY.md`,
  `SYNC_AUDIT.md`), the upstream Cloudflare share page (`site/`) and the upstream remote worker
  (`remote-worker/`) from the public tree. Upstream hosted services remain documented third-party
  dependencies of the shared Desktop baseline.
- Metadata aligned to `0.2.8-beta.6`, fork repository URL in `Cargo.toml`, About/Privacy links,
  updater endpoint, installer metadata and third-party notices (including Android components).

## [0.2.8-beta.6] - 2026-12-31

### Changed (OpenWave for Android 0.2.8-beta.6 — Beta; Windows Desktop Companion — Experimental Beta)

- Simplified sync for ordinary users: the Desktop sync dialog broadcasts a UDP beacon on the
  local network (port 41286), the Android app finds the PC automatically and offers a one-tap
  "Connect to <PC>" button; QR scan and paste-link remain fallbacks. Added a "Sync with PC" card
  on the fresh Home screen and a "PC sync" shortcut in the mobile Library header.
- Android install guide: troubleshooting for "unknown sources", Play Protect blocks and Samsung
  Auto Blocker, plus `scripts/install-android.ps1/.cmd` for USB `adb install -r` (prints SHA-256
  and actionable errors). Windows sync helpers: `scripts/allow-firewall.ps1` and
  `scripts/sync-lan-bridge.mjs` with configurable sync/media bind and public ports.
- Privacy documentation corrected: the one-time sync token is included in the plaintext UDP
  beacon on port 41286 while the Desktop sync window is open, visible and spoofable from the same
  L2 subnet; only matching the 6-digit SAS code with the real PC protects host selection.
  Known limitations documented (P2 spoofing/IP not shown in confirmation, P3 listener lifetime
  and port conflict, stale `sync.desktop.security_note` UI string until the next APK rebuild).

### Android closed-beta baseline (0.2.8-beta.5)

- Android app (`app.openwave.player`, arm64-v8a, Android 8.0+): standalone player, background
  playback via Media3/ExoPlayer foreground service, lock-screen controls, sound effects and
  fullscreen visualizer.
- Desktop → Android Sync Protocol v1: QR/link pairing with 6-digit SAS confirmation, AES-256-GCM
  encrypted package (playlists, likes, history, settings, covers, local-track metadata), preview,
  backup and additive apply; one-way Desktop → Android.
- PC audio downloads: encrypted manifest and chunks, on-demand download of PC-local tracks with
  resumable `.part` files, persistent queue, Wi-Fi-only mode, pause/resume on network/PC changes,
  batch relink into the library and a separate `dataSync` foreground service.
- On-device diagnostics: JSONL Rust log and Kotlin log with rotation, verbose debug toggle,
  local bug-report recorder (complaint + device/network/library/sync snapshots + log tails,
  no secrets) with Android SAF export.
- Windows LAN troubleshooting: `scripts/allow-firewall.ps1` for the inbound firewall rule and
  optional `scripts/sync-lan-bridge.mjs` + fixed-port environment variables.

### Fixed

- PC downloads pause immediately when Wi-Fi-only is enabled on mobile data and when the phone
  loses its network (default-network callback, no stale `activeNetwork` race in airplane mode).
- Removed the 6-hour download WakeLock timeout; repeated tap on an active download shows the
  "already queued" toast.

## [0.2.7] - 2026-12-14

### Added

- OpenWave Remote lets you scan a QR code to control desktop playback in your phone's browser.
  No account or mobile app is required. Use mobile data or Wi-Fi, or choose local network only.
- View artwork, manage the queue, follow synced lyrics and tap a line to seek. The controller
  follows your browser language and supports all 15 OpenWave languages.
- Adjust the equalizer and effects from your phone. Playback stays on the computer by default.
  Switch to your phone from Devices when a direct WebRTC connection is available.

### Changed

- Simplified the desktop player bar to give track information and playback controls more room.
- Updated dependencies to address security advisories and replace withdrawn versions.

## [0.2.6] - 2026-11-30

### Added

- Paste a YouTube or YouTube Music link (`watch?v=`, `youtu.be`, Shorts) into search: OpenWave
  finds that song and plays it right away.

## [0.2.5] - 2026-11-25

### Added

- **Listen together** (the people button in the player bar): start a session and send the link, and
  friends who open it hear the same song at the same moment. Play, pause, seek and skip follow the
  host; guests' "Add to queue" goes to the host's queue. No account and no OpenWave server: the
  session runs over the same public relays as share links
  ([#43](https://github.com/bebeyat/openwave/issues/43)).
- Opening an invite link in a browser starts OpenWave and joins the session right away.

## [0.2.4] - 2026-11-24

### Added

- Download queue in **Library > Downloads**: the song downloading now (with its own progress bar and
  percent), the songs waiting and the ones that failed (with the reason), each in its own section. Every
  song can be cancelled or removed, failed ones retried one by one or all at once. The header shows overall
  progress, download speed and an estimate of the time left, with **Pause**, **Resume** and **Cancel all**
  ([#40](https://github.com/bebeyat/openwave/issues/40)).
- While songs download, the sidebar shows the progress above **Settings**; click it to open the queue.

### Changed

- Clicking the progress ring on a list now opens the download queue instead of cancelling all downloads.

## [0.2.3] - 2026-11-24

### Fixed

- In the EU, searching for artists, albums and playlists, opening artist pages, and the **Recommended for you**
  and **Mixes for you** sections failed with "The server sent an unexpected answer". YouTube Music showed its
  cookie consent page instead of answering; OpenWave now skips it
  ([#37](https://github.com/bebeyat/openwave/issues/37)).

### Changed

- Dependency updates.

## [0.2.2] - 2026-11-24

### Fixed

- The tray menu works again: **Play/Pause**, **Next**, **Previous**, **Show OpenWave** and **Quit** did nothing
  when clicked ([#33](https://github.com/bebeyat/openwave/issues/33)).
- Searching for artists, albums and playlists failed with "Could not reach the internet" while song search
  still worked. YouTube Music started refusing the connection OpenWave used; it now connects in a way it
  accepts ([#33](https://github.com/bebeyat/openwave/issues/33)).

### Changed

- Dependency updates and fixes for new RustSec advisories.
- macOS builds are made again (the build machine they used was retired).

## [0.2.0] - 2026-10-20

### Added

- Sound: 10-band equalizer with built-in and saved curves, distortion, loudness levelling, crossfade and a
  visualizer in the fullscreen player.
- Sleep timer: any length from a stepper or typed minutes, or "end of song", with a live countdown.
- Mini player (P): a small always-on-top window; when the pointer leaves it shows the current lyric line.
- System tray with "keep playing in the tray when closed"; media keys and system media controls on macOS and
  Linux too.
- Ctrl+K command palette, listening stats page and sorting in library lists.
- Backup and restore of settings and library in one file; your own CSS in Customize.
- Lyrics: YouTube Music's own timed lyrics first (LRCLIB as fallback), a per-song timing offset, translation,
  right-to-left lines and a disk cache.
- Import: Apple Music albums and playlists, Spotify playlists past 100 songs, and Liked Songs and playlists from
  your own Spotify account (PKCE with your own Client ID).
- SoundCloud search and playback, also used as a fallback when a YouTube song cannot be played.
- Downloads export to a folder as tagged `.m4a` files with covers.
- Search falls back to yt-dlp when YouTube Music does not answer.

### Changed

- Recommendations learn from songs you skip in their first seconds.
- Karaoke fill of a lyric line lasts until the next line starts.
- Changes in Settings > Sound effects apply to the playing song at once.

### Fixed

- The window's close button saves the queue and installs a downloaded update before quitting.

## [0.1.4] - 2026-10-20

### Fixed

- Playlists that contain a song without an artist page (for example the video charts on Home) opened with
  "unexpected response from the server". They now open; only a row that cannot be read at all is skipped.
- Playlist songs read this way keep their length.
- Settings > About no longer shows "unverified" as the version of a yt-dlp found on the computer.

## [0.1.3] - 2026-10-20

### Fixed

- Settings > About shows whether OpenWave itself has an update, with **Check for updates** and **Update** for the
  app (the buttons there were only for yt-dlp).
- The yt-dlp check no longer reports the installed version as a new one when yt-dlp answers slowly.
- Updating an all-users install (under Program Files) updates that copy instead of adding a per-user one.

## [0.1.2] - 2026-10-19

### Fixed

- Seeking: the position and volume bars show the right place again and a quick click on the bar seeks (0.1.1 kept
  the fill and the handle at the start).

## [0.1.1] - 2026-10-19

### Added

- Home: localized Discover rows (new releases, trending songs, charts, moods) for your country and language.
- Lyrics: word-by-word karaoke highlight with glow and smooth line transitions in full screen.
- Liked Songs pinned at the top of the sidebar playlists.
- Language picker uses the app menu and shows flags.
- Share links: "Share" on a playlist or in a song menu makes a short link (`https://openwave.pages.dev/#<id>`,
  38 characters whatever the list length) and copies it. Opening it starts OpenWave on the playlist preview
  (or plays the song); without OpenWave the page lists the songs. Lists are stored on public Nostr relays,
  no OpenWave server or account (see docs/PRIVACY.md). Clicking a song on the share page plays the list from
  that song in OpenWave.
- Automatic updates from GitHub releases. The installed Windows app downloads and verifies the new installer in
  the background and installs it from the **Update** button or when it closes; other builds link to the release.
  Can be turned off in Settings > General.

### Fixed

- macOS and Linux: audio plays (the window origin is allowed by the local proxy), the native yt-dlp build is
  downloaded and made executable, and a second copy of the app no longer starts.
- The queue and library are saved when the window closes.
- Data safety: local files list and downloads are written atomically; a damaged library is set aside with a
  notice; deleting all data stops downloads first.
- Search keeps "&" (R&B); album and artist pages reload when you switch between them; repeat-one skips a
  song that cannot play; fast shortcut presses are no longer dropped.
- Spotify rate limits are no longer reported as a private playlist.
- The title bar stays readable over bright and dark covers.

## [0.1.0] - 2026-10-17

First public version.

### Added

- Desktop music player for Windows 10/11 (x64), with experimental macOS (Apple Silicon) and Linux (x86_64)
  builds. Built with Rust and Dioxus 0.7.
- Interface in 15 languages; light and dark themes, accent colours from album covers, custom playlist covers
  and layout options.
- Search and playback of the YouTube Music catalog without any account, through a local loopback audio proxy;
  Home with recommendations, genre rows and personal mixes; artist, album and playlist pages; artist radio.
- Library: playlists, liked songs, listening history and local music files (MP3, M4A, FLAC and more, with tags
  and embedded covers); multi-select to queue, save, download or remove songs.
- Import of Spotify (public embed page, no account) and YouTube / YouTube Music playlist links, with preview
  and a report of songs that could not be matched.
- Offline downloads of songs, playlists or likes, with progress and cancellation.
- Sound effects: speed, pitch, reverb and bass boost, with presets such as *Slowed + reverb* and *Nightcore*.
- Queue, fullscreen player, optional synced lyrics from LRCLIB, optional Discord status, keyboard shortcuts,
  and Windows media keys and system media overlay.
- Optional yt-dlp audio engine, downloaded on request from the official release and verified by SHA-256.
- All data stored locally (for example `%APPDATA%\OpenWave` on Windows), with a wipe option; no telemetry,
  no analytics.
- Windows installer and portable zip, macOS app zip and Linux tarball, with SHA-256 checksums.

[Unreleased]: https://github.com/agapovpavel387-code/openwave-android/compare/android-v0.2.8-beta.6...HEAD
[0.2.8-beta.6]: https://github.com/agapovpavel387-code/openwave-android/releases/tag/android-v0.2.8-beta.6
[0.2.7]: https://github.com/bebeyat/openwave/releases/tag/v0.2.7
[0.2.2]: https://github.com/bebeyat/openwave/compare/v0.2.0...v0.2.2
[0.2.0]: https://github.com/bebeyat/openwave/compare/v0.1.4...v0.2.0
[0.1.4]: https://github.com/bebeyat/openwave/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/bebeyat/openwave/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/bebeyat/openwave/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/bebeyat/openwave/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/bebeyat/openwave/releases/tag/v0.1.0
