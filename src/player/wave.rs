//! "Wave": an endless, locally-personalised radio station with mood/color tuning.
//!
//! The Rust queue stays the single owner of playback order. Wave only supplies fresh batches:
//! radio results for the current/weighted seeds, a mood search for discovery, and local-library
//! fallback when the network is unavailable. Candidates are ranked locally by mood keywords,
//! per-mood feedback, energy, familiarity and a small deterministic jitter. All state stays on
//! the device (`wave-state.json`); no account or telemetry is involved.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

use super::controller::{
    advance, commit_queue, current_track, is_latest_play, play_now, play_request, queue_snapshot,
    set_status, status, with_core, Status,
};
use super::dispatch::with_ops;
use super::shared;
use crate::backend::api::{self, SearchKind};
use crate::i18n::t;
use crate::model::Track;
use crate::store::library::Library;
use crate::store::persist::{self, Read};
use crate::ui::{toast, toast_error, toast_success};

pub const WAVE_FILE: &str = "wave-state.json";
pub const SCHEMA_VERSION: u32 = 1;
/// Keep a healthy buffer of upcoming tracks so the radio never waits at a track boundary.
const WAVE_MIN_AHEAD: usize = 5;
const WAVE_BATCH: usize = 12;
pub const MAX_FEEDBACK: usize = 400;
/// Search and radio have independent budgets so a slow radio lookup never throws away tracks
/// that the mood search already returned.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(5);
const RADIO_TIMEOUT: Duration = Duration::from_secs(4);
const RADIO_SEEDS: usize = 2;
const LOCAL_MATCH_LIMIT: usize = 48;
const LOCAL_PERSONAL_LIMIT: usize = 24;
const REFILL_RETRY_COOLDOWN: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveMood {
    #[default]
    Calm,
    Focus,
    Happy,
    Energy,
    Romance,
    Sad,
    Night,
}

impl WaveMood {
    pub const ALL: [WaveMood; 7] = [
        WaveMood::Calm,
        WaveMood::Focus,
        WaveMood::Happy,
        WaveMood::Energy,
        WaveMood::Romance,
        WaveMood::Sad,
        WaveMood::Night,
    ];

    pub fn key(self) -> &'static str {
        match self {
            WaveMood::Calm => "calm",
            WaveMood::Focus => "focus",
            WaveMood::Happy => "happy",
            WaveMood::Energy => "energy",
            WaveMood::Romance => "romance",
            WaveMood::Sad => "sad",
            WaveMood::Night => "night",
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            WaveMood::Calm => "wave.mood.calm",
            WaveMood::Focus => "wave.mood.focus",
            WaveMood::Happy => "wave.mood.happy",
            WaveMood::Energy => "wave.mood.energy",
            WaveMood::Romance => "wave.mood.romance",
            WaveMood::Sad => "wave.mood.sad",
            WaveMood::Night => "wave.mood.night",
        }
    }

    /// Accent colour of the mood chip/orb (used inline in the UI).
    pub fn accent(self) -> &'static str {
        match self {
            WaveMood::Calm => "#4f8cff",
            WaveMood::Focus => "#2dd4bf",
            WaveMood::Happy => "#f5c542",
            WaveMood::Energy => "#ff7a3d",
            WaveMood::Romance => "#ff5f9e",
            WaveMood::Sad => "#7c6cff",
            WaveMood::Night => "#9d6bff",
        }
    }

    /// Heuristic title/artist/album keywords for this mood. The catalog has no audio-feature
    /// endpoint, so this is deliberately a transparent, local heuristic, not DSP analysis.
    fn keywords(self) -> &'static [&'static str] {
        match self {
            WaveMood::Calm => &[
                "calm", "chill", "relax", "ambient", "acoustic", "soft", "lofi", "lo-fi", "sleep",
                "piano", "спокой", "расслаб", "тих",
            ],
            WaveMood::Focus => &[
                "focus", "study", "instrumental", "lofi", "lo-fi", "ambient", "piano", "concentration",
                "фокус", "учеб", "инструмент",
            ],
            WaveMood::Happy => &[
                "happy", "sunny", "upbeat", "pop", "smile", "summer", "dance", "весел", "счасть",
                "лето",
            ],
            WaveMood::Energy => &[
                "energy", "workout", "gym", "dance", "party", "club", "remix", "rock", "phonk",
                "bass", "драйв", "энерг", "трениров", "клуб",
            ],
            WaveMood::Romance => &[
                "love", "romance", "romantic", "heart", "kiss", "ballad", "любов", "романт",
                "сердц", "нежн",
            ],
            WaveMood::Sad => &[
                "sad", "cry", "tears", "melancholy", "lonely", "ballad", "blue", "груст", "печаль",
                "слез", "тоск",
            ],
            WaveMood::Night => &[
                "night", "midnight", "moon", "dark", "synthwave", "neon", "drive", "dream",
                "ноч", "луна", "темн",
            ],
        }
    }

    /// Search term for discovery candidates; energy changes the query between softer and more
    /// driving variants so the catalog returns a noticeably different pool.
    pub fn search_query(self, energy: u8) -> String {
        let high = energy >= 67;
        let low = energy <= 33;
        let mood = match self {
            WaveMood::Calm => match (low, high) {
                (true, _) => "calm sleep ambient piano",
                (_, true) => "upbeat chill acoustic pop",
                _ => "calm chill acoustic music",
            },
            WaveMood::Focus => match (low, high) {
                (true, _) => "soft ambient focus music",
                (_, true) => "upbeat instrumental study music",
                _ => "focus instrumental lo-fi music",
            },
            WaveMood::Happy => match (low, high) {
                (true, _) => "soft happy acoustic songs",
                (_, true) => "happy upbeat pop dance hits",
                _ => "happy upbeat pop songs",
            },
            WaveMood::Energy => match (low, high) {
                (true, _) => "chill workout warm up music",
                (_, true) => "high energy workout dance music",
                _ => "energetic workout music",
            },
            WaveMood::Romance => match (low, high) {
                (true, _) => "soft romantic ballads",
                (_, true) => "upbeat romantic pop love songs",
                _ => "romantic love songs",
            },
            WaveMood::Sad => match (low, high) {
                (true, _) => "slow sad piano acoustic songs",
                (_, true) => "emotional sad rock ballads",
                _ => "sad emotional songs",
            },
            WaveMood::Night => match (low, high) {
                (true, _) => "calm night ambient music",
                (_, true) => "night club synthwave dance music",
                _ => "night drive synthwave music",
            },
        };
        mood.to_owned()
    }
}

/// Persisted preferences and per-mood feedback (additive JSON, cleared by wipe).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaveState {
    pub schema_version: u32,
    pub mood: WaveMood,
    pub energy: u8,
    pub familiarity: u8,
    /// Keys are `<mood>:t:<track id>` and `<mood>:a:<lead artist>`.
    pub feedback: BTreeMap<String, f64>,
}

impl Default for WaveState {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            mood: WaveMood::Calm,
            energy: 50,
            familiarity: 50,
            feedback: BTreeMap::new(),
        }
    }
}

impl WaveState {
    pub fn clamp(&mut self) {
        self.schema_version = SCHEMA_VERSION;
        self.energy = self.energy.min(100);
        self.familiarity = self.familiarity.min(100);
        self.feedback.retain(|_, v| v.is_finite() && v.abs() >= 0.05);
        while self.feedback.len() > MAX_FEEDBACK {
            let Some(key) = self
                .feedback
                .iter()
                .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()).then_with(|| a.0.cmp(b.0)))
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.feedback.remove(&key);
        }
    }

    pub fn feedback_for(&self, mood: WaveMood, track: &Track) -> f64 {
        let track_key = format!("{}:t:{}", mood.key(), track.id);
        let mut sum = self.feedback.get(&track_key).copied().unwrap_or(0.0);
        if let Some(artist) = lead_artist(track) {
            sum += self
                .feedback
                .get(&format!("{}:a:{}", mood.key(), artist))
                .copied()
                .unwrap_or(0.0);
        }
        sum
    }

    /// Apply thumbs-up / thumbs-down (or "less like this") for the current mood. Both the track
    /// and its lead artist learn; the artist change is half of the track change.
    pub fn record_feedback(&mut self, mood: WaveMood, track: &Track, delta: f64) {
        if delta == 0.0 || track.id.is_empty() {
            return;
        }
        let track_key = format!("{}:t:{}", mood.key(), track.id);
        *self.feedback.entry(track_key).or_insert(0.0) += delta;
        if let Some(artist) = lead_artist(track) {
            let artist_key = format!("{}:a:{}", mood.key(), artist);
            *self.feedback.entry(artist_key).or_insert(0.0) += delta * 0.5;
        }
        self.clamp();
    }

    pub fn load(dir: &Path) -> Self {
        let mut state = match persist::read_json(dir, WAVE_FILE) {
            Read::Value(value) => match serde_json::from_value::<WaveState>(value) {
                Ok(parsed) if parsed.schema_version > SCHEMA_VERSION => {
                    let _ = persist::copy_backup(
                        &dir.join(WAVE_FILE),
                        &format!("v{}.bak", parsed.schema_version),
                    );
                    Self::default()
                }
                Ok(parsed) => parsed,
                Err(_) => Self::default(),
            },
            _ => Self::default(),
        };
        state.clamp();
        state
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        persist::write_atomic(dir, WAVE_FILE, &bytes)
    }
}

/// Reactive view of the wave for the UI. Persisted preferences live in [`WaveState`].
#[derive(Clone, Debug, PartialEq)]
pub struct WaveView {
    pub active: bool,
    pub busy: bool,
    pub mood: WaveMood,
    pub energy: u8,
    pub familiarity: u8,
}

impl Default for WaveView {
    fn default() -> Self {
        Self {
            active: false,
            busy: false,
            mood: WaveMood::Calm,
            energy: 50,
            familiarity: 50,
        }
    }
}

pub static WAVE: GlobalSignal<WaveView> = Signal::global(WaveView::default);
pub static WAVE_OPEN: GlobalSignal<bool> = Signal::global(|| false);

fn view() -> WaveView {
    shared::read(|l| (*l.wave).clone())
}

fn update_view(f: impl FnOnce(&mut WaveView)) {
    with_ops(|| {
        shared::update(shared::D_WAVE, |l| {
            f(std::sync::Arc::make_mut(&mut l.wave))
        });
        shared::publish();
    });
}

static STATE: Mutex<Option<WaveState>> = Mutex::new(None);
/// Bumped when a wave starts/stops/retunes; stale async results compare it before committing.
static SESSION: AtomicU64 = AtomicU64::new(0);
static REFILLING: AtomicBool = AtomicBool::new(false);
static END_PENDING: AtomicBool = AtomicBool::new(false);
static LAST_FAIL: Mutex<Option<Instant>> = Mutex::new(None);

fn runtime_state() -> WaveState {
    let mut guard = STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .get_or_insert_with(|| WaveState::load(&api::data_dir()))
        .clone()
}

fn mutate_state(f: impl FnOnce(&mut WaveState)) -> WaveState {
    let mut guard = STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = guard.get_or_insert_with(|| WaveState::load(&api::data_dir()));
    f(state);
    state.clamp();
    let copy = state.clone();
    drop(guard);
    if let Err(err) = copy.save(&api::data_dir()) {
        crate::logging::warn_data(
            "wave",
            "state_save_failed",
            serde_json::json!({ "error": err.to_string() }),
        );
    }
    copy
}

/// Load the persisted preferences into the UI view. Call once from the app root hook.
pub fn boot() {
    let state = runtime_state();
    update_view(|view| {
        view.mood = state.mood;
        view.energy = state.energy;
        view.familiarity = state.familiarity;
    });
}

/// Called when playback is started outside Wave (search result, album, etc.), so the old wave
/// does not keep refilling the new queue.
pub(crate) fn deactivate() {
    with_ops(|| {
        SESSION.fetch_add(1, Ordering::SeqCst);
        END_PENDING.store(false, Ordering::SeqCst);
        REFILLING.store(false, Ordering::SeqCst);
        update_view(|view| {
            if view.active || view.busy {
                view.active = false;
                view.busy = false;
            }
        });
    });
}

fn set_view(mood: WaveMood, energy: u8, familiarity: u8, busy: bool) {
    update_view(|view| {
        view.mood = mood;
        view.energy = energy;
        view.familiarity = familiarity;
        view.busy = busy;
    });
}

fn lead_artist(track: &Track) -> Option<String> {
    let name = track.artists.first()?.name.trim().to_lowercase();
    (!name.is_empty()).then_some(name)
}

fn artist_names(track: &Track) -> impl Iterator<Item = String> + '_ {
    track.artists.iter().filter_map(|a| {
        let n = a.name.trim().to_lowercase();
        (!n.is_empty()).then_some(n)
    })
}

fn haystack(track: &Track) -> String {
    let mut s = track.title.to_lowercase();
    if let Some(album) = &track.album {
        s.push(' ');
        s.push_str(&album.title.to_lowercase());
    }
    for a in &track.artists {
        s.push(' ');
        s.push_str(&a.name.to_lowercase());
    }
    s
}

fn keyword_hits(hay: &str, words: &[&str]) -> usize {
    words.iter().filter(|w| hay.contains(**w)).count()
}

/// Small deterministic jitter so retunes do not always produce the exact same permutation.
fn jitter(id: &str, salt: u64) -> f64 {
    let h = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64 ^ salt, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    (h % 10_000) as f64 / 10_000.0
}

const ENERGY_HIGH: &[&str] = &[
    "dance", "remix", "club", "party", "workout", "gym", "phonk", "bass", "hard", "rock", "metal",
    "drum", "edm", "techno", "house", "upbeat", "fast", "energy", "drive", "speed", "бодр",
    "энерг", "танц", "рок",
];
const ENERGY_LOW: &[&str] = &[
    "acoustic", "piano", "ambient", "lofi", "lo-fi", "sleep", "calm", "soft", "ballad", "slow",
    "sad", "chill", "relax", "lullaby", "meditation", "спокой", "тих", "медлен", "груст",
];

fn energy_fit(hay: &str, energy: u8) -> f64 {
    let lifted = (energy.min(100) as f64 / 100.0) - 0.5; // -0.5..0.5
    let high = keyword_hits(hay, ENERGY_HIGH).min(2) as f64;
    let low = keyword_hits(hay, ENERGY_LOW).min(2) as f64;
    ((high - low) * 0.8 * lifted).clamp(-0.8, 0.8)
}

#[derive(Clone, Debug)]
pub struct RankContext {
    pub mood: WaveMood,
    pub energy: u8,
    pub familiarity: u8,
    pub feedback: BTreeMap<String, f64>,
    pub known_ids: HashSet<String>,
    pub known_artists: HashSet<String>,
    pub avoided_artists: HashSet<String>,
    pub exclude_ids: HashSet<String>,
    pub salt: u64,
}

impl RankContext {
    pub fn from_library(
        lib: &Library,
        state: &WaveState,
        exclude_ids: HashSet<String>,
        salt: u64,
    ) -> Self {
        let mut known_ids = HashSet::new();
        let mut known_artists = HashSet::new();
        for t in lib
            .liked
            .iter()
            .chain(lib.history.iter().map(|h| &h.track))
            .chain(lib.local_files.iter())
        {
            known_ids.insert(t.id.to_string());
            known_artists.extend(artist_names(t));
        }
        let mut avoided_artists = skipped_artists(&lib.history);
        for (key, weight) in &state.feedback {
            if *weight <= -3.0 {
                if let Some(artist) = key.strip_prefix(&format!("{}:a:", state.mood.key())) {
                    avoided_artists.insert(artist.to_owned());
                }
            }
        }
        Self {
            mood: state.mood,
            energy: state.energy,
            familiarity: state.familiarity,
            feedback: state.feedback.clone(),
            known_ids,
            known_artists,
            avoided_artists,
            exclude_ids,
            salt,
        }
    }

    fn feedback_for(&self, track: &Track) -> f64 {
        let mut sum = self
            .feedback
            .get(&format!("{}:t:{}", self.mood.key(), track.id))
            .copied()
            .unwrap_or(0.0);
        if let Some(artist) = lead_artist(track) {
            sum += self
                .feedback
                .get(&format!("{}:a:{}", self.mood.key(), artist))
                .copied()
                .unwrap_or(0.0);
        }
        sum
    }
}

/// Artists the user keeps skipping early: at least 3 skips and more skips than plays.
fn skipped_artists(history: &[crate::store::library::HistoryEntry]) -> HashSet<String> {
    let mut tally: HashMap<String, (u32, u32)> = HashMap::new();
    for h in history {
        if let Some(key) = lead_artist(&h.track) {
            let slot = tally.entry(key).or_default();
            slot.0 += h.skips;
            slot.1 += h.play_count();
        }
    }
    tally
        .into_iter()
        .filter(|(_, (skips, plays))| *skips >= 3 && skips >= plays)
        .map(|(key, _)| key)
        .collect()
}

/// Pure ranking step used by the live wave and unit tests.
pub fn rank_candidates(candidates: Vec<Track>, ctx: &RankContext, max: usize) -> Vec<Track> {
    let total = candidates.len().max(1) as f64;
    let mut seen = HashSet::new();
    let mut scored: Vec<(f64, usize, Track)> = Vec::new();
    for (idx, track) in candidates.into_iter().enumerate() {
        if max == 0 || track.id.is_empty() {
            continue;
        }
        if ctx.exclude_ids.contains(track.id.as_str()) || !seen.insert(track.id.to_string()) {
            continue;
        }
        if lead_artist(&track).is_some_and(|a| ctx.avoided_artists.contains(&a)) {
            continue;
        }
        let feedback = ctx.feedback_for(&track);
        if feedback <= -2.0 {
            continue;
        }
        let hay = haystack(&track);
        let base = 1.0 - (idx as f64 / total) * 0.7;
        let mood_hits = keyword_hits(&hay, ctx.mood.keywords());
        // Mood is the primary lever of Wave: a clear metadata match must beat catalog order,
        // while a result returned by the mood search still gets a small discovery credit.
        let mood_score = if mood_hits > 0 {
            0.35 + mood_hits.min(3) as f64 * 0.45
        } else {
            0.0
        };
        let known = ctx.known_ids.contains(track.id.as_str())
            || artist_names(&track).any(|a| ctx.known_artists.contains(&a));
        let familiarity = (ctx.familiarity.min(100) as f64 / 100.0) - 0.5;
        // Familiarity is a nudge, never stronger than the mood itself.
        let familiarity_score = familiarity * 0.8 * if known { 1.0 } else { -1.0 };
        let energy_score = energy_fit(&hay, ctx.energy);
        let jitter_score = jitter(&track.id, ctx.salt) * 0.08;
        let score = base + mood_score + feedback + familiarity_score + energy_score + jitter_score;
        scored.push((score, idx, track));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut per_artist: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for (_, _, track) in scored {
        let artist = lead_artist(&track).unwrap_or_default();
        let count = per_artist.entry(artist).or_default();
        if *count >= 2 {
            continue;
        }
        *count += 1;
        out.push(track);
        if out.len() >= max {
            break;
        }
    }
    out
}

/// Tracks from the local library that can be used when the catalog is unreachable.
pub fn library_candidates(lib: &Library) -> Vec<Track> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for t in lib
        .local_files
        .iter()
        .chain(lib.liked.iter())
        .chain(lib.history.iter().map(|h| &h.track))
    {
        if !t.id.is_empty() && seen.insert(t.id.to_string()) {
            out.push(t.clone());
        }
    }
    out
}

/// Local-library candidates that match the selected mood/energy. When nothing matches, prefer
/// liked/history tracks instead of dumping the whole local scan into the wave.
pub fn mood_library_candidates(lib: &Library, mood: WaveMood, energy: u8) -> Vec<Track> {
    let personal_ids: HashSet<&str> = lib
        .liked
        .iter()
        .chain(lib.history.iter().map(|h| &h.track))
        .map(|t| t.id.as_str())
        .collect();
    let mut seen = HashSet::new();
    let mut matched = Vec::new();
    let mut personal = Vec::new();
    for t in lib
        .local_files
        .iter()
        .chain(lib.liked.iter())
        .chain(lib.history.iter().map(|h| &h.track))
    {
        if t.id.is_empty() || lib.is_remote_local(t.id.as_str()) || !seen.insert(t.id.to_string()) {
            continue;
        }
        let hay = haystack(t);
        let mood_match = keyword_hits(&hay, mood.keywords()) > 0;
        let energy_match = energy_fit(&hay, energy).abs() > 0.05;
        if mood_match || energy_match {
            if matched.len() < LOCAL_MATCH_LIMIT {
                matched.push(t.clone());
            }
        } else if personal_ids.contains(t.id.as_str()) && personal.len() < LOCAL_PERSONAL_LIMIT {
            personal.push(t.clone());
        }
    }
    if matched.is_empty() {
        personal
    } else {
        matched
    }
}

/// Radio seeds: the current wave track (for continuation/refill) first, then distinct artists
/// from the mood search results. Excluded/queued and local ids are never used as seeds.
fn radio_seed_ids(
    search_tracks: &[Track],
    current: Option<&Track>,
    exclude: &HashSet<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut seen_artists = HashSet::new();
    if let Some(t) = current {
        // The explicit current seed is allowed even though it is excluded as a candidate (refill
        // continues the wave around the playing track; start/retune pass `None` instead).
        if !t.is_local() && seen_ids.insert(t.id.to_string()) {
            out.push(t.id.to_string());
            if let Some(a) = lead_artist(t) {
                seen_artists.insert(a);
            }
        }
    }
    for t in search_tracks {
        if out.len() >= RADIO_SEEDS {
            break;
        }
        if t.is_local() || exclude.contains(t.id.as_str()) || !seen_ids.insert(t.id.to_string()) {
            continue;
        }
        let key = lead_artist(t).unwrap_or_else(|| t.id.to_string());
        if seen_artists.insert(key) {
            out.push(t.id.to_string());
        }
    }
    out.truncate(RADIO_SEEDS);
    out
}

async fn fetch_wave_batch(
    state: WaveState,
    lib: Arc<Library>,
    radio_seed: Option<&Track>,
    exclude: HashSet<String>,
    salt: u64,
) -> Vec<Track> {
    let started = Instant::now();
    let ctx = RankContext::from_library(&lib, &state, exclude.clone(), salt);
    let mut raw: Vec<Track> = Vec::new();
    let mut search_tracks: Vec<Track> = Vec::new();
    let query = state.mood.search_query(state.energy);
    match tokio::time::timeout(SEARCH_TIMEOUT, api::search(SearchKind::Track, &query)).await {
        Ok(Ok(results)) => {
            search_tracks = results.tracks;
            raw.extend(search_tracks.iter().cloned());
        }
        Ok(Err(err)) => crate::logging::warn_data(
            "wave",
            "search_failed",
            serde_json::json!({ "error": err.to_string() }),
        ),
        Err(_) => crate::logging::warn("wave", "search_timeout"),
    }
    let seeds = radio_seed_ids(&search_tracks, radio_seed, &exclude);
    if !seeds.is_empty() {
        let calls = seeds.iter().map(|id| {
            let id = id.clone();
            async move { tokio::time::timeout(RADIO_TIMEOUT, api::radio(&id)).await }
        });
        let results = futures_util::future::join_all(calls).await;
        let mut failed = 0usize;
        for result in results {
            match result {
                Ok(Ok(list)) => raw.extend(list),
                _ => failed += 1,
            }
        }
        if failed > 0 {
            crate::logging::warn_data(
                "wave",
                "radio_failed",
                serde_json::json!({ "failed": failed, "seeds": seeds.len() }),
            );
        }
    }
    // Local tracks are a fallback for when the catalog gave us nothing, never filler mixed into
    // an online mood wave (PC-only placeholders and missing files must not leak into the queue).
    let local = if raw.len() < 4 {
        mood_library_candidates(&lib, state.mood, state.energy)
    } else {
        Vec::new()
    };
    let local_count = local.len();
    raw.extend(local);
    let candidates = raw.len();
    let ranked = rank_candidates(raw, &ctx, WAVE_BATCH);
    crate::logging::info_data(
        "wave",
        "fetch",
        serde_json::json!({
            "mood": state.mood.key(),
            "energy": state.energy,
            "search": search_tracks.len(),
            "radio_seeds": seeds.len(),
            "local": local_count,
            "candidates": candidates,
            "ranked": ranked.len(),
            "elapsed_ms": started.elapsed().as_millis() as u64,
        }),
    );
    super::shared::diag(&format!(
        "wave_fetch mood={} search={} seeds={} local={} ranked={} elapsed_ms={}",
        state.mood.key(),
        search_tracks.len(),
        seeds.len(),
        local_count,
        ranked.len(),
        started.elapsed().as_millis()
    ));
    ranked
}

fn salt_for(session: u64, state: &WaveState) -> u64 {
    let mut h = session ^ ((state.energy as u64) << 32) ^ ((state.familiarity as u64) << 16);
    for b in state.mood.key().bytes() {
        h = h.wrapping_mul(0x0100_0000_01b3) ^ u64::from(b);
    }
    h
}

fn set_busy(busy: bool) {
    update_view(|view| view.busy = busy);
}

fn set_active(active: bool, mood: WaveMood, energy: u8, familiarity: u8) {
    update_view(|view| {
        view.active = active;
        view.busy = false;
        view.mood = mood;
        view.energy = energy;
        view.familiarity = familiarity;
    });
}

/// Replace the queue with a freshly built wave and start its first track. Must be called under
/// `with_ops`. `play_now` deactivates Wave as for any external start, so take over immediately.
fn adopt_fresh_wave(fresh: Vec<Track>, state: &WaveState) {
    play_now(&fresh, 0);
    SESSION.fetch_add(1, Ordering::SeqCst);
    set_active(true, state.mood, state.energy, state.familiarity);
    REFILLING.store(false, Ordering::SeqCst);
    END_PENDING.store(false, Ordering::SeqCst);
    *LAST_FAIL.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// Start a new wave from the selected mood/energy/familiarity. Replaces the queue immediately.
pub fn start(mood: WaveMood, energy: u8, familiarity: u8) {
    with_ops(|| {
        if view().busy {
            return;
        }
        let state = mutate_state(|s| {
            s.mood = mood;
            s.energy = energy.min(100);
            s.familiarity = familiarity.min(100);
        });
        set_view(state.mood, state.energy, state.familiarity, true);
        end_pending_clear();
        let ticket = play_request();
        let session = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
        let salt = salt_for(session, &state);
        let exclude: HashSet<String> = current_track()
            .map(|t| t.id.to_string())
            .into_iter()
            .collect();
        crate::logging::info_data(
            "wave",
            "start",
            serde_json::json!({
                "mood": state.mood.key(),
                "energy": state.energy,
                "familiarity": state.familiarity,
            }),
        );
        super::shared::diag(&format!(
            "wave_start mood={} energy={} familiarity={}",
            state.mood.key(),
            state.energy,
            state.familiarity
        ));
        shared::spawn_player_task(async move {
            let lib = crate::store::library().get();
            let fresh = fetch_wave_batch(state.clone(), lib, None, exclude, salt).await;
            with_ops(|| {
                if SESSION.load(Ordering::SeqCst) != session || !is_latest_play(ticket) {
                    return;
                }
                if fresh.is_empty() {
                    set_busy(false);
                    crate::logging::warn("wave", "empty_start");
                    super::shared::diag("wave_error reason=empty_start");
                    toast_error(t("wave.error"));
                    return;
                }
                crate::logging::info_data(
                    "wave",
                    "play",
                    serde_json::json!({
                        "reason": "start",
                        "track": fresh[0].id.as_str(),
                        "count": fresh.len(),
                    }),
                );
                super::shared::diag(&format!(
                    "wave_play reason=start track={} count={}",
                    fresh[0].id,
                    fresh.len()
                ));
                adopt_fresh_wave(fresh, &state);
            });
        });
    });
}

/// Save new tuning values. When a wave is playing, rebuild it immediately from the new mood and
/// start its first fresh track (the old song is replaced). When no wave is active this only
/// stores the preferences for the next start.
pub fn retune(mood: WaveMood, energy: u8, familiarity: u8) {
    with_ops(|| {
        let state = mutate_state(|s| {
            s.mood = mood;
            s.energy = energy.min(100);
            s.familiarity = familiarity.min(100);
        });
        let view_now = view();
        let (busy, active) = (view_now.busy, view_now.active);
        set_view(state.mood, state.energy, state.familiarity, busy);
        if !active || busy {
            return;
        }
        set_busy(true);
        end_pending_clear();
        let ticket = play_request();
        let session = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
        REFILLING.store(false, Ordering::SeqCst);
        let salt = salt_for(session, &state);
        let exclude: HashSet<String> = queue_snapshot()
            .entries()
            .iter()
            .map(|e| e.track.id.to_string())
            .collect();
        crate::logging::info_data(
            "wave",
            "retune",
            serde_json::json!({
                "mood": state.mood.key(),
                "energy": state.energy,
                "familiarity": state.familiarity,
            }),
        );
        super::shared::diag(&format!(
            "wave_retune mood={} energy={} familiarity={}",
            state.mood.key(),
            state.energy,
            state.familiarity
        ));
        shared::spawn_player_task(async move {
            let lib = crate::store::library().get();
            let fresh = fetch_wave_batch(state.clone(), lib, None, exclude, salt).await;
            with_ops(|| {
                if SESSION.load(Ordering::SeqCst) != session || !is_latest_play(ticket) {
                    return;
                }
                if fresh.is_empty() {
                    set_busy(false);
                    crate::logging::warn("wave", "empty_retune");
                    super::shared::diag("wave_error reason=empty_retune");
                    toast_error(t("wave.error"));
                    return;
                }
                crate::logging::info_data(
                    "wave",
                    "play",
                    serde_json::json!({
                        "reason": "retune",
                        "track": fresh[0].id.as_str(),
                        "count": fresh.len(),
                    }),
                );
                super::shared::diag(&format!(
                    "wave_play reason=retune track={} count={}",
                    fresh[0].id,
                    fresh.len()
                ));
                adopt_fresh_wave(fresh, &state);
            });
        });
    });
}

/// Thumbs-up for the current track in the selected mood.
pub fn like_current() {
    with_ops(|| {
        let Some(track) = current_track() else {
            toast(t("wave.need_track"));
            return;
        };
        let mood = runtime_state().mood;
        mutate_state(|s| s.record_feedback(mood, &track, 1.5));
        toast_success(t("wave.feedback_more"));
    });
}

/// "Less like this": down-weight the current track/artist for the mood and skip to the next one.
pub fn less_current() {
    with_ops(|| {
        let Some(track) = current_track() else {
            toast(t("wave.need_track"));
            return;
        };
        let mood = runtime_state().mood;
        mutate_state(|s| s.record_feedback(mood, &track, -2.0));
        toast(t("wave.feedback_less"));
        super::controller::next();
    });
}

fn end_pending_clear() {
    END_PENDING.store(false, Ordering::SeqCst);
}

/// Called from `loader::prefetch_next` after a track starts: keep the upcoming buffer full.
pub(super) fn ensure_ahead() {
    with_ops(|| {
        if !view().active || view().busy {
            return;
        }
        if queue_snapshot().upcoming().len() >= WAVE_MIN_AHEAD {
            return;
        }
        let last_fail = *LAST_FAIL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(at) = last_fail {
            if at.elapsed() < REFILL_RETRY_COOLDOWN {
                return;
            }
        }
        spawn_refill(false);
    });
}

/// Called when the queue ends while Wave is active. Returns true when Wave owns the transition.
pub(super) fn on_queue_end() -> bool {
    with_ops(|| {
        if !view().active {
            return false;
        }
        set_status(Status::FindingSimilar);
        with_core(|c| c.ended = true);
        spawn_refill(true);
        true
    })
}

fn spawn_refill(auto_advance: bool) {
    with_ops(|| {
        if auto_advance {
            END_PENDING.store(true, Ordering::SeqCst);
        }
        if REFILLING.swap(true, Ordering::SeqCst) {
            return;
        }
        let session = SESSION.load(Ordering::SeqCst);
        let state = runtime_state();
        let salt = salt_for(session, &state);
        shared::spawn_player_task(async move {
            let lib = crate::store::library().get();
            let current = current_track();
            let exclude: HashSet<String> = with_ops(|| {
                queue_snapshot()
                    .entries()
                    .iter()
                    .map(|e| e.track.id.to_string())
                    .collect()
            });
            let fresh = fetch_wave_batch(state, lib, current.as_ref(), exclude, salt).await;
            with_ops(|| {
                // A stale refill from an old wave/play must not clear the new session's flags.
                if SESSION.load(Ordering::SeqCst) != session {
                    return;
                }
                REFILLING.store(false, Ordering::SeqCst);
                if !view().active {
                    return;
                }
                let should_advance = END_PENDING.swap(false, Ordering::SeqCst);
                if fresh.is_empty() {
                    *LAST_FAIL.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                        Some(Instant::now());
                    crate::logging::warn("wave", "empty_refill");
                    super::shared::diag(&format!(
                        "wave_refill added=0 auto={should_advance}"
                    ));
                    if should_advance {
                        set_status(Status::Paused);
                        with_core(|c| c.ended = true);
                        if status() != Status::Playing {
                            toast_error(t("wave.error"));
                        }
                    }
                    return;
                }
                let added = fresh.len();
                let next = queue_snapshot().add_last(&fresh);
                commit_queue(next);
                *LAST_FAIL.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                crate::logging::info_data(
                    "wave",
                    "refill",
                    serde_json::json!({ "added": added, "auto": should_advance }),
                );
                super::shared::diag(&format!(
                    "wave_refill added={added} auto={should_advance}"
                ));
                if should_advance {
                    advance(false);
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ArtistRef;
    use crate::store::library::HistoryEntry;

    fn track(id: &str, artist: &str, title: &str) -> Track {
        Track {
            id: id.into(),
            title: title.into(),
            artists: vec![ArtistRef {
                id: String::new().into(),
                name: artist.into(),
            }],
            ..Default::default()
        }
    }

    fn ctx(mood: WaveMood, energy: u8, familiarity: u8) -> RankContext {
        RankContext {
            mood,
            energy,
            familiarity,
            feedback: BTreeMap::new(),
            known_ids: HashSet::new(),
            known_artists: HashSet::new(),
            avoided_artists: HashSet::new(),
            exclude_ids: HashSet::new(),
            salt: 0,
        }
    }

    #[test]
    fn mood_presets_are_distinct_and_have_colors() {
        let mut keys = HashSet::new();
        for mood in WaveMood::ALL {
            assert!(keys.insert(mood.key()));
            assert!(mood.accent().starts_with('#'));
            assert!(!mood.search_query(10).is_empty());
            assert!(!mood.search_query(90).is_empty());
        }
        assert_eq!(keys.len(), 7);
        assert_ne!(
            WaveMood::Energy.search_query(0),
            WaveMood::Energy.search_query(100)
        );
        assert_ne!(
            WaveMood::Calm.search_query(50),
            WaveMood::Sad.search_query(50)
        );
    }

    #[test]
    fn mood_change_picks_different_tracks_from_the_same_pool() {
        let input = vec![
            track("generic", "A", "Random Track"),
            track("calm", "B", "Calm Piano Sleep"),
            track("energy", "C", "Energetic Dance Workout"),
            track("sad", "D", "Sad Crying Ballad"),
        ];
        let calm = rank_candidates(input.clone(), &ctx(WaveMood::Calm, 50, 50), 4);
        let energy = rank_candidates(input.clone(), &ctx(WaveMood::Energy, 100, 50), 4);
        let sad = rank_candidates(input, &ctx(WaveMood::Sad, 50, 50), 4);
        assert_eq!(calm[0].id, "calm");
        assert_eq!(energy[0].id, "energy");
        assert_eq!(sad[0].id, "sad");
        assert_ne!(calm[0].id, energy[0].id);
        assert_ne!(calm[0].id, sad[0].id);
    }

    #[test]
    fn state_defaults_clamps_and_roundtrips() {
        let mut state = WaveState::default();
        state.energy = 250;
        state.familiarity = 200;
        state.record_feedback(WaveMood::Calm, &track("t1", "A", "Song"), -2.0);
        state.clamp();
        assert_eq!(state.energy, 100);
        assert_eq!(state.familiarity, 100);
        assert_eq!(state.schema_version, SCHEMA_VERSION);
        let json = serde_json::to_string(&state).unwrap();
        let back: WaveState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state);
        let partial: WaveState = serde_json::from_str("{}").unwrap();
        assert_eq!(partial, WaveState::default());
        let mut future: WaveState = serde_json::from_str(r#"{"schema_version":99}"#).unwrap();
        future.clamp();
        assert_eq!(future.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn state_save_load_and_feedback_learning() {
        let dir = std::env::temp_dir().join(format!(
            "ow-wave-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = WaveState::default();
        state.mood = WaveMood::Night;
        let t = track("t1", "Artist", "Midnight");
        state.record_feedback(WaveMood::Night, &t, 1.5);
        assert!(state.feedback_for(WaveMood::Night, &t) > 1.5);
        assert_eq!(state.feedback_for(WaveMood::Calm, &t), 0.0);
        state.save(&dir).unwrap();
        let loaded = WaveState::load(&dir);
        assert_eq!(loaded, state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rank_excludes_queued_duplicates_skipped_and_negative_feedback() {
        let mut c = ctx(WaveMood::Calm, 50, 50);
        c.exclude_ids.insert("queued".into());
        c.avoided_artists.insert("skipme".into());
        let input = vec![
            track("queued", "A", "Song"),
            track("dup", "B", "Song"),
            track("dup", "B", "Song"),
            track("skipped", "skipme", "Song"),
            track("bad", "C", "Song"),
            track("good", "D", "Calm song"),
        ];
        c.feedback.insert("calm:t:bad".into(), -3.0);
        let out = rank_candidates(input, &c, 10);
        let ids: Vec<String> = out.iter().map(|t| t.id.to_string()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"good".to_owned()));
        assert!(ids.contains(&"dup".to_owned()));
        assert!(!ids.iter().any(|id| ["queued", "skipped", "bad"].contains(&id.as_str())));
    }

    #[test]
    fn mood_keywords_and_feedback_affect_order() {
        let input = vec![
            track("generic", "A", "Random Track"),
            track("calm", "B", "Calm Piano Sleep"),
            track("sad", "C", "Sad Crying Ballad"),
        ];
        let calm = rank_candidates(input.clone(), &ctx(WaveMood::Calm, 50, 50), 3);
        assert_eq!(calm[0].id, "calm");
        let sad = rank_candidates(input.clone(), &ctx(WaveMood::Sad, 50, 50), 3);
        assert_eq!(sad[0].id, "sad");
        let mut with_feedback = ctx(WaveMood::Calm, 50, 50);
        with_feedback.feedback.insert("calm:t:generic".into(), 4.0);
        let boosted = rank_candidates(input, &with_feedback, 3);
        assert_eq!(boosted[0].id, "generic");
    }

    #[test]
    fn familiarity_and_energy_sliders_change_ranking() {
        let input = vec![
            track("known", "Known", "Plain Song"),
            track("new", "New", "Plain Song"),
        ];
        let mut c_new = ctx(WaveMood::Calm, 50, 0);
        c_new.known_ids.insert("known".into());
        let new_first = rank_candidates(input.clone(), &c_new, 2);
        assert_eq!(new_first[0].id, "new");
        let mut c_familiar = ctx(WaveMood::Calm, 50, 100);
        c_familiar.known_ids.insert("known".into());
        let familiar_first = rank_candidates(input, &c_familiar, 2);
        assert_eq!(familiar_first[0].id, "known");

        let energy_input = vec![
            track("soft", "A", "Slow Acoustic Piano"),
            track("banger", "B", "Energetic Dance Workout"),
        ];
        let high = rank_candidates(energy_input.clone(), &ctx(WaveMood::Energy, 100, 50), 2);
        assert_eq!(high[0].id, "banger");
        let low = rank_candidates(energy_input, &ctx(WaveMood::Energy, 0, 50), 2);
        assert_eq!(low[0].id, "soft");
    }

    #[test]
    fn ranking_is_diverse_per_artist_and_capped() {
        let input: Vec<Track> = (0..8)
            .map(|i| track(&format!("t{i}"), if i < 5 { "Same" } else { "Other" }, "Song"))
            .collect();
        let out = rank_candidates(input, &ctx(WaveMood::Calm, 50, 50), 4);
        assert_eq!(out.len(), 4);
        assert_eq!(
            out.iter().filter(|t| t.artists_label() == "Same").count(),
            2
        );
    }

    #[test]
    fn library_candidates_are_offline_fallback_and_skip_duplicates() {
        let mut lib = Library::default();
        let a = track("local-1", "A", "Calm local");
        lib.local_files.push(a.clone());
        lib.liked.push(track("online-1", "B", "Liked"));
        lib.history.push(HistoryEntry {
            track: a.clone(),
            played_at_ms: 1,
            ..Default::default()
        });
        let out = library_candidates(&lib);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].id, "local-1");
    }

    #[test]
    fn mood_library_candidates_prefer_matches_and_fall_back_to_personal() {
        let mut lib = Library::default();
        lib.local_files
            .push(track("local-calm", "A", "Calm Piano Sleep"));
        lib.local_files.push(track("local-random", "B", "Random Song"));
        lib.liked.push(track("liked-song", "C", "Liked Song"));
        lib.local_files
            .push(track("local-pc", "D", "Calm PC Placeholder"));
        lib.remote_local.push("local-pc".into());
        let matched = mood_library_candidates(&lib, WaveMood::Calm, 50);
        let ids: Vec<&str> = matched.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["local-calm"]);

        let mut personal = Library::default();
        personal.local_files.push(track("local-random", "B", "Random"));
        personal.liked.push(track("liked-song", "C", "Liked"));
        let fallback = mood_library_candidates(&personal, WaveMood::Calm, 50);
        let ids: Vec<&str> = fallback.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["liked-song"]);
    }

    #[test]
    fn radio_seed_ids_use_current_then_distinct_mood_search_artists() {
        let search = vec![
            track("s1", "A", "One"),
            track("s2", "A", "Two"),
            track("local-1", "B", "Local"),
            track("s3", "C", "Three"),
        ];
        let exclude = HashSet::new();
        let current = track("cur", "D", "Current");
        let seeds = radio_seed_ids(&search, Some(&current), &exclude);
        assert_eq!(seeds, ["cur", "s1"]);

        let local = track("local-2", "D", "Local");
        let seeds = radio_seed_ids(&search, Some(&local), &exclude);
        assert_eq!(seeds, ["s1", "s3"]);

        let mut exclude = HashSet::new();
        exclude.insert("cur".to_owned());
        exclude.insert("s1".to_owned());
        let seeds = radio_seed_ids(&search, Some(&current), &exclude);
        assert_eq!(seeds, ["cur", "s2"]);
    }

    #[test]
    fn feedback_pruning_is_bounded() {
        let mut state = WaveState::default();
        for i in 0..(MAX_FEEDBACK + 50) {
            state.record_feedback(
                WaveMood::Happy,
                &track(&format!("t{i}"), &format!("Artist{i}"), "Song"),
                1.0 + (i as f64) / 1000.0,
            );
        }
        assert!(state.feedback.len() <= MAX_FEEDBACK + 1);
    }
}
