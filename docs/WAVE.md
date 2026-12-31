# Wave — endless mood radio

Wave is OpenWave's local take on a personalised endless radio ("Моя волна" / My Wave):

- Home has a **Wave** card. One tap starts a station from the selected mood, energy and
  familiarity; **Tune** opens the mood/colour sheet.
- Moods/colours: **Calm** (blue), **Focus** (teal), **Happy** (yellow), **Energy** (orange),
  **Romance** (pink), **Sad** (indigo), **Night** (violet).
- Sliders: **Energy** (calm ↔ energetic) and **Familiarity** (new ↔ familiar).
- Feedback in the sheet: **More like this** boosts the current track and its lead artist for the
  selected mood; **Less like this** down-weights them and skips to the next track. Normal likes,
  plays and early skips already recorded in library history also influence ranking.
- **Changing the mood/energy/familiarity while Wave is playing rebuilds the station immediately:**
  the button becomes **Switch wave** and the new mood's first track replaces the currently playing
  one (the rest of the queue is rebuilt too). When Wave is not active the sheet only saves the
  preferences for the next start.
- The queue is refilled ahead in batches so transitions do not wait for the network. If the
  catalog is unreachable, Wave falls back to local/library tracks (matching the mood first, then
  liked/history personal tracks) and respects a short retry cooldown. PC-only placeholders
  (`remote_local`) and unmatched placeholders are never put into the Wave queue.

## How ranking works (transparent heuristics)

The catalog exposes related tracks ("radio") and search, but no audio-feature/mood endpoint. Wave
therefore does not claim audio DSP mood detection. Its sheet explains this in the UI ("How Wave
picks tracks"):

1. **Mood/energy search** — a YouTube Music track search for the selected mood and energy variant
   is the primary source.
2. **Radio around mood results** — two distinct artists from the mood search are used as radio
   seeds. When continuing an existing Wave, the current Wave track is the first radio seed as well.
3. **Local fallback** — only when the catalog returned fewer than four candidates: local tracks
   whose metadata matches the mood/energy, or liked/history tracks when nothing matches.

`src/player/wave.rs` ranks candidates locally by:
- source/rank base score (search results first, then radio);
- **mood keywords** in title/album/artist (`calm`, `focus`, `dance`, `sad`, `night`, …, including
  basic Russian terms) — a clear metadata match is the primary score component, stronger than
  catalog order or familiarity;
- per-mood feedback for track/lead artist;
- familiarity slider: a small nudge toward known tracks/artists at high values, new ones at low;
- energy slider: favours energetic/dance keywords at high values and soft/acoustic keywords at low
  values;
- a small deterministic jitter per session, artist diversity (at most 2 tracks per lead artist),
  exclusion of queued/duplicate tracks, skipped artists and strongly down-voted artists.

Tuning diagnostics log `wave_start`, `wave_fetch` (search/radio/local/ranked counts), `wave_play`,
`wave_retune`, `wave_refill` and `wave_error` to `openwave.log` and `android.log`.

## Storage and privacy

- Preferences and per-mood feedback are stored locally in `<data dir>/wave-state.json`
  (`schema_version: 1`, additive defaults; older files without the file use defaults). It is
  removed by **Delete all my data**.
- No new network destination is introduced: Wave uses the same YouTube Music catalog endpoints
  already documented in `docs/PRIVACY.md`. No account, telemetry or server-side profile exists.
- Wave state is not synced by Sync Protocol v1 in this version; existing library likes/history
  continue to sync as before.

## Limitations

- Mood/colour selection is heuristic, not acoustic analysis; results depend on catalog metadata
  and on feedback. Local files with title/artist metadata can be selected offline; there is no
  BPM/audio analysis yet.
- Wave is an endless queue stored in normal queue state; if you replace the queue or start an
  album/search track, Wave deactivates (saved preferences stay). A full app restart restores the
  saved queue paused but starts Wave inactive on purpose (no automatic network refill after
  restart); the selected mood/energy/familiarity and feedback remain loaded when you start Wave
  again.
- Background/lock-screen auto-transition and media keys are handled by raw tokio workers on the
  backend runtime, independent of the Dioxus/WebView scheduler (verified while the screen is off
  in `Dozing` in 0.2.9-beta.2); Wave refill tasks use the same runtime, and UI signals catch up
  when returning to the app.

## Tests

`src/player/wave.rs` contains pure unit tests for mood/keyword ranking (including a mood-change
test proving different moods pick different tracks from the same pool), exclusions, diversity,
familiarity/energy effects, persisted state defaults/clamping, feedback pruning, local fallback
filtering (PC placeholders skipped) and radio seed selection.
