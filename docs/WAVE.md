# Wave — endless mood radio

Wave is OpenWave's local take on a personalised endless radio ("Моя волна" / My Wave):

- Home has a **Wave** card. One tap starts a station from the current track, recent/liked artists
  or a mood search; **Tune** opens the mood/colour sheet.
- Moods/colours: **Calm** (blue), **Focus** (teal), **Happy** (yellow), **Energy** (orange),
  **Romance** (pink), **Sad** (indigo), **Night** (violet).
- Sliders: **Energy** (calm ↔ energetic) and **Familiarity** (new ↔ familiar).
- Feedback in the sheet: **More like this** boosts the current track and its lead artist for the
  selected mood; **Less like this** down-weights them and skips to the next track. Normal likes,
  plays and early skips already recorded in library history also influence ranking.
- When a wave is playing, tuning replaces only the upcoming queue; the current track keeps
  playing. The queue is refilled ahead in batches so transitions do not wait for the network.
- If the catalog is unreachable, Wave falls back to local/library tracks (downloaded or liked) and
  does not spin network requests: refills respect a short retry cooldown.

## How ranking works (transparent heuristics)

The catalog exposes related tracks ("radio") and search, but no audio-feature/mood endpoint. Wave
therefore does not claim audio DSP mood detection. Candidates come from:

1. YouTube Music radio for the current and weighted recent/liked seeds;
2. a mood/energy search query (for discovery variety, and as a cold start on an empty library);
3. the local library (offline fallback).

`src/player/wave.rs` ranks them locally by:
- source/rank base score;
- matching mood keywords in title/album/artist (`calm`, `focus`, `dance`, `sad`, `night`, …,
  including basic Russian terms);
- per-mood feedback for track/lead artist;
- familiarity slider: boosts known tracks/artists at high values, favours new ones at low values;
- energy slider: favours energetic/dance keywords at high values and soft/acoustic keywords at low
  values;
- a small deterministic jitter per session, artist diversity (at most 2 tracks per lead artist),
  exclusion of queued/duplicate tracks, skipped artists and strongly down-voted artists.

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

`src/player/wave.rs` contains pure unit tests for mood/keyword ranking, exclusions, diversity,
familiarity/energy effects, persisted state defaults/clamping, feedback pruning, offline fallback
and seed selection.
