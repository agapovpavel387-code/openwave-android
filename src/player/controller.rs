//! The single entry point screens use to start or queue music, and the owner of playback state.
//!
//! The queue state machine (`queue.rs`) decides *what* plays; this module talks to the audio
//! engine (`engine.rs`), reacts to its events and publishes state as global signals. Signatures
//! of `play_now`, `add_next`, `add_last`, `toggle_pause` and `NOW_PLAYING` are a stable contract.

use std::sync::Mutex;

use dioxus::prelude::*;

use super::dispatch::with_ops;
use super::shared;
use super::engine;
use super::policy;
use super::queue::{fresh_seed, Action, Queue};
use super::radio::on_queue_end;
use super::{media_keys, session};
use crate::model::{Id, Track};

pub use super::events::handle_event;
pub use super::loader::prefetch_tracks;
pub(super) use super::loader::{on_failure, prefetch_next, start_current, stop_engine};
pub use super::queue_edit::{
    clear_queue, cycle_repeat, move_uid_before, move_uid_by, remove_uid, toggle_shuffle,
};

/// What the rest of the UI needs to know about playback (highlighting the playing row, etc.).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub track_id: Option<Id>,
    pub playing: bool,
}

pub static NOW_PLAYING: GlobalSignal<NowPlaying> = Signal::global(NowPlaying::default);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// Nothing is loaded in the engine (empty queue, or a restored queue not started yet).
    #[default]
    Idle,
    /// Asking the backend for the stream address.
    Loading,
    Playing,
    /// Playing but waiting for data.
    Buffering,
    Paused,
    /// The queue ended and "autoplay similar" is looking for more songs.
    FindingSimilar,
}

impl Status {
    /// Audio is (or should be) coming out of the speakers.
    pub fn is_active(self) -> bool {
        matches!(self, Status::Playing | Status::Buffering)
    }
}

pub static QUEUE: GlobalSignal<Queue> = Signal::global(Queue::new);
pub static STATUS: GlobalSignal<Status> = Signal::global(Status::default);
/// Playing position in seconds (updated about four times a second while playing only).
pub static POSITION: GlobalSignal<f64> = Signal::global(|| 0.0);
/// Length in seconds (from the engine once known, else from the track metadata).
pub static DURATION: GlobalSignal<f64> = Signal::global(|| 0.0);
pub static VOLUME: GlobalSignal<f64> = Signal::global(|| 0.8);
pub static MUTED: GlobalSignal<bool> = Signal::global(|| false);

/// Non-reactive bookkeeping (the UI thread is the only user).
#[derive(Default)]
pub(super) struct Core {
    /// Bumped for every load; stale engine events and async results are dropped.
    pub generation: u64,
    /// The engine holds the current track's source.
    pub loaded: bool,
    pub retried: bool,
    pub fail_streak: u32,
    /// Position to start from when a restored (not yet loaded) queue is played.
    pub resume_secs: f64,
    pub recorded: bool,
    pub last_persist_ms: u64,
    pub persist_token: u64,
    /// The last song finished and nothing followed; cleared once audio plays again.
    pub ended: bool,
    /// Bumped by every `play_now`, so a slower "look up, then play" never overrides a newer play.
    pub play_request: u64,
}

// Global rather than thread-local: on Android Dioxus resumes a future on a different thread
// after `.await`, so a per-thread `Core` would lose the generation/play-request counters.
static CORE: Mutex<Option<Core>> = Mutex::new(None);

pub(super) fn with_core<R>(f: impl FnOnce(&mut Core) -> R) -> R {
    let mut guard = CORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let core = guard.get_or_insert_with(Core::default);
    f(core)
}

// ---- shared state access -----------------------------------------------------------------

pub(crate) fn queue_snapshot() -> Queue {
    shared::read(|l| (*l.queue).clone())
}

pub(crate) fn status() -> Status {
    shared::read(|l| l.status)
}

pub(crate) fn position() -> f64 {
    shared::read(|l| l.position)
}

pub(crate) fn duration() -> f64 {
    shared::read(|l| l.duration)
}

pub(crate) fn volume() -> f64 {
    shared::read(|l| l.volume)
}

pub(crate) fn muted() -> bool {
    shared::read(|l| l.muted)
}

pub(crate) fn set_position(pos: f64) {
    shared::update(shared::D_POSITION, |l| l.position = pos);
    shared::publish();
}

pub(crate) fn set_duration(dur: f64) {
    shared::update(shared::D_DURATION, |l| l.duration = dur);
    shared::publish();
}

pub(crate) fn set_volume_state(volume: f64) {
    shared::update(shared::D_VOLUME, |l| l.volume = volume);
    shared::publish();
}

pub(crate) fn set_muted_state(muted: bool) {
    shared::update(shared::D_MUTED, |l| l.muted = muted);
    shared::publish();
}

// ---- reading state -----------------------------------------------------------------------

pub fn current_track() -> Option<Track> {
    shared::read(|l| l.queue.current().map(|e| e.track.clone()))
}

/// Duration to show: the engine's, else the catalog's.
pub fn display_duration() -> f64 {
    shared::read(|l| {
        if l.duration > 0.0 {
            l.duration
        } else {
            l.queue
                .current()
                .map_or(0.0, |e| e.track.duration_ms as f64 / 1000.0)
        }
    })
}

// ---- state plumbing ----------------------------------------------------------------------

pub(super) fn set_status(status: Status) {
    with_ops(|| {
        if status == Status::Playing {
            with_core(|c| c.ended = false);
        }
        shared::update(shared::D_STATUS, |l| l.status = status);
        shared::publish();
        media_keys::update_playback(status, shared::read(|l| l.position));
    });
}

/// Store a new queue value, keep dependants in sync and schedule saving it.
pub(super) fn commit_queue(next: Queue) {
    with_ops(|| {
        let changed_track =
            next.current().map(|e| e.track.id.clone()) != current_track().map(|t| t.id);
        shared::update(shared::D_QUEUE, |l| l.queue = std::sync::Arc::new(next));
        shared::publish();
        if changed_track {
            media_keys::update_track(current_track().as_ref());
        }
        session::schedule_persist();
    });
}

// ---- public transport (stable contract) --------------------------------------------------

/// Replace the queue with `tracks` and start playing at `start`.
pub fn play_now(tracks: &[Track], start: usize) {
    with_ops(|| {
        super::wave::deactivate();
        with_core(|c| c.play_request += 1);
        let next = queue_snapshot().play_now(tracks, start, fresh_seed());
        let empty = next.is_empty();
        commit_queue(next);
        if empty {
            stop_engine();
        } else {
            start_current(0.0, true);
        }
    });
}

/// Listen together (guest): replace the queue with `tracks` and start the first at `secs`.
pub fn play_now_at(tracks: &[Track], secs: f64, autoplay: bool) {
    with_ops(|| {
        super::wave::deactivate();
        with_core(|c| c.play_request += 1);
        let next = queue_snapshot().play_now(tracks, 0, fresh_seed());
        let empty = next.is_empty();
        commit_queue(next);
        if empty {
            stop_engine();
        } else {
            start_current(secs, autoplay);
        }
    });
}

/// Keep the playing song and replace everything after it.
pub fn replace_upcoming(tracks: &[Track]) {
    with_ops(|| {
        let next = queue_snapshot().clear_upcoming().add_last(tracks);
        commit_queue(next);
        prefetch_next();
    });
}

/// Ticket for a "look the songs up, then play" request; check it with [`is_latest_play`]
/// before playing the result.
pub fn play_request() -> u64 {
    with_core(|c| c.play_request)
}

/// No play started since `ticket` was taken.
pub fn is_latest_play(ticket: u64) -> bool {
    with_core(|c| c.play_request == ticket)
}

/// Play `track` alone and queue songs similar to it behind it (from the catalog radio), so
/// "next" and the end of the song continue with something like it. Used for songs started from
/// search, where the other results are unrelated.
pub fn play_with_similar(track: &Track) {
    with_ops(|| {
        play_now(std::slice::from_ref(track), 0);
        super::radio::queue_similar(track.clone());
    });
}

/// Insert after the current track.
pub fn add_next(tracks: &[Track]) {
    add_tracks(tracks, true);
}

/// Append to the end of the queue.
pub fn add_last(tracks: &[Track]) {
    add_tracks(tracks, false);
}

fn add_tracks(tracks: &[Track], next: bool) {
    with_ops(|| {
        // A listen-together guest's queue mirrors the host's: the songs go to the host instead.
        if tracks.is_empty() || crate::features::listen::suggest(tracks) {
            return;
        }
        let was_empty = queue_snapshot().is_empty();
        // After the queue ended, Play would restart the finished song: move on to the added one.
        let ended = with_core(|c| c.ended) && !status().is_active();
        let base = queue_snapshot();
        let updated = if next {
            base.add_next(tracks)
        } else {
            base.add_last(tracks)
        };
        commit_queue(updated);
        if was_empty {
            let step = queue_snapshot().next(false);
            commit_queue(step.queue);
            start_current(0.0, true);
        } else if ended {
            advance(false);
        } else {
            prefetch_next();
        }
    });
}

/// Toggle play/pause of the current track.
pub fn toggle_pause() {
    with_ops(|| {
        if current_track().is_none() {
            return;
        }
        let (loaded, resume) = with_core(|c| (c.loaded, c.resume_secs));
        let status_now = status();
        let pos = position();
        match status_now {
            Status::Playing | Status::Buffering => pause(),
            Status::Paused if loaded => engine::play(),
            Status::Paused | Status::Idle => start_current(resume.max(pos), true),
            Status::Loading | Status::FindingSimilar => {}
        }
    });
}

pub fn pause() {
    with_ops(|| {
        if status().is_active() {
            engine::pause();
            set_status(Status::Paused);
            session::persist_now();
        }
    });
}

/// Resume without toggling (media key "Play").
pub fn resume() {
    with_ops(|| {
        if !status().is_active() {
            toggle_pause();
        }
    });
}

// ---- navigation --------------------------------------------------------------------------

/// Next song (the user pressed Next, or the song ended by itself when `auto`).
pub fn advance(auto: bool) {
    with_ops(|| {
        let step = queue_snapshot().next(auto);
        commit_queue(step.queue);
        match step.action {
            Action::Play => {
                crate::logging::info_data(
                    "player",
                    "advance",
                    serde_json::json!({ "auto": auto, "action": "play" }),
                );
                super::shared::diag(&format!("advance auto={auto} action=play"));
                start_current(0.0, true);
            }
            Action::Restart => {
                crate::logging::info_data(
                    "player",
                    "advance",
                    serde_json::json!({ "auto": auto, "action": "restart" }),
                );
                super::shared::diag(&format!("advance auto={auto} action=restart"));
                restart();
            }
            Action::Stop => {
                crate::logging::info_data(
                    "player",
                    "advance",
                    serde_json::json!({ "auto": auto, "action": "stop" }),
                );
                super::shared::diag(&format!("advance auto={auto} action=stop"));
                on_queue_end();
            }
        }
    });
}

pub fn next() {
    with_ops(|| {
        session::record_skip_if_early(position());
        advance(false);
    });
}

pub fn previous() {
    with_ops(|| {
        if policy::previous_restarts(position()) {
            restart();
            return;
        }
        let step = queue_snapshot().previous();
        commit_queue(step.queue);
        match step.action {
            Action::Play => start_current(0.0, true),
            Action::Restart | Action::Stop => restart(),
        }
    });
}

fn restart() {
    match policy::restart_plan(with_core(|c| c.loaded), current_track().is_some()) {
        policy::Restart::Seek => {
            seek_to(0.0);
            engine::play();
        }
        policy::Restart::Reload => start_current(0.0, true),
        policy::Restart::Nothing => {}
    }
}

/// Jump to a queue entry (click in the queue list).
pub fn play_uid(uid: u64) {
    with_ops(|| {
        let step = queue_snapshot().play_uid(uid);
        commit_queue(step.queue);
        match step.action {
            Action::Play => start_current(0.0, true),
            Action::Restart => restart(),
            Action::Stop => {}
        }
    });
}

// ---- position, volume --------------------------------------------------------------------

pub fn seek_to(seconds: f64) {
    with_ops(|| {
        let target = engine::seek_target(seconds, 0.0, display_duration());
        set_position(target);
        if with_core(|c| c.loaded) {
            engine::seek(target);
        } else {
            with_core(|c| c.resume_secs = target);
        }
    });
}

pub fn seek_by(delta: f64) {
    with_ops(|| {
        let target = engine::seek_target(position(), delta, display_duration());
        seek_to(target);
    });
}

pub fn set_volume(volume: f64) {
    with_ops(|| {
        let v = engine::clamp_volume(volume);
        set_volume_state(v);
        if v > 0.0 && muted() {
            set_muted(false);
        }
        engine::set_volume(v);
    });
}

pub fn volume_by(delta: f64) {
    with_ops(|| {
        // Read into a local first: a `peek()` guard alive during the call would block the write.
        let current = volume();
        set_volume(current + delta);
    });
}

pub fn set_muted(muted: bool) {
    with_ops(|| {
        set_muted_state(muted);
        engine::set_muted(muted);
    });
}

pub fn toggle_mute() {
    with_ops(|| {
        let muted_now = muted();
        set_muted(!muted_now);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_playing_and_buffering_are_active() {
        assert!(Status::Playing.is_active());
        assert!(Status::Buffering.is_active());
        assert!(!Status::Paused.is_active());
        assert!(!Status::Idle.is_active());
        assert!(!Status::Loading.is_active());
    }
}
