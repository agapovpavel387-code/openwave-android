//! "Autoplay similar": when the queue ends, fetch songs like the last one and keep playing.

use std::collections::HashSet;
use std::sync::Mutex;

use super::controller::{
    advance, commit_queue, current_track, queue_snapshot, set_status, status, with_core, Status,
};
use super::dispatch::with_ops;
use super::policy;
use super::queue::{Queue, Repeat};
use crate::backend::{api, Coded};
use crate::model::Track;
use crate::store;
use crate::ui::toast_error;

// Global mutexes: background lookups issued through `spawn_forever` can resume on another thread
// on Android (Dioxus mobile runtime).
/// Similar songs fetched while the last song plays: (id of that song, the list). Only used
/// when the queue then really ends on the same song.
static AHEAD: Mutex<Option<(String, Vec<Track>)>> = Mutex::new(None);
/// Id of the song a background lookup is running for.
static AHEAD_FOR: Mutex<Option<String>> = Mutex::new(None);

/// While the second-to-last or last song of the queue plays, look the next batch up so the end of the queue does
/// not wait for the catalog (measured about 0.8 to 1.1 s).
pub(super) fn prefetch_radio() {
    let Some(id) = with_ops(|| {
        let queue = queue_snapshot();
        if queue.upcoming().len() > 1 || queue.repeat() != Repeat::Off {
            return None;
        }
        let seed = queue
            .upcoming()
            .last()
            .map(|e| e.track.clone())
            .or_else(|| queue.current().map(|e| e.track.clone()))?;
        if !store::settings().get().autoplay_similar || seed.is_local() {
            return None;
        }
        Some(seed.id.to_string())
    }) else {
        return;
    };
    let known = AHEAD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|(i, _)| *i == id)
        || AHEAD_FOR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_deref()
            == Some(id.as_str());
    if known {
        return;
    }
    *AHEAD_FOR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(id.clone());
    super::shared::spawn_player_task(async move {
        if let Ok(list) = api::radio(&id).await {
            *AHEAD
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((id, list));
        }
    });
}

fn take_ahead(id: &str) -> Option<Vec<Track>> {
    let mut slot = AHEAD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if slot.as_ref().is_some_and(|(i, _)| i == id) {
        slot.take().map(|(_, list)| list)
    } else {
        None
    }
}

/// Append songs similar to `seed` right away, while it plays. Skipped when the user has moved
/// on by the time the catalog answers, or when the queue already ended and the end-of-queue
/// lookup (`on_queue_end`) is filling it, so the two never race.
pub(super) fn queue_similar(seed: Track) {
    if seed.is_local() {
        return;
    }
    super::shared::spawn_player_task(async move {
        let Ok(list) = api::radio(&seed.id).await else {
            return;
        };
        with_ops(|| {
            let still_on_seed = current_track().is_some_and(|t| t.id == seed.id);
            if !still_on_seed || status() == Status::FindingSimilar {
                return;
            }
            let fresh = fresh_tracks(&queue_snapshot(), list);
            if fresh.is_empty() {
                return;
            }
            let queue = queue_snapshot().add_last(&fresh);
            commit_queue(queue);
        });
    });
}

pub(super) fn on_queue_end() {
    with_ops(|| {
        if super::wave::on_queue_end() {
            return;
        }
        set_status(Status::Paused);
        with_core(|c| c.ended = true);
        let settings = store::settings().get();
        let Some(track) = current_track() else { return };
        if !settings.autoplay_similar || track.is_local() {
            return;
        }
        if let Some(list) = take_ahead(&track.id) {
            apply_similar(Ok(list));
            return;
        }
        set_status(Status::FindingSimilar);
        let generation = with_core(|c| c.generation);
        super::shared::spawn_player_task(async move {
            let found = api::radio(&track.id).await;
            with_ops(|| {
                if with_core(|c| c.generation) != generation {
                    return;
                }
                apply_similar(found);
            });
        });
    });
}

/// Queue the similar songs that are new and play the first; stay paused when there are none.
fn apply_similar(found: Result<Vec<Track>, crate::backend::ApiError>) {
    with_ops(|| {
        let fresh = match found {
            Ok(list) => fresh_tracks(&queue_snapshot(), list),
            Err(e) => {
                toast_error(e.user_message());
                vec![]
            }
        };
        if fresh.is_empty() {
            set_status(Status::Paused);
            return;
        }
        let queue = queue_snapshot().add_last(&fresh);
        commit_queue(queue);
        advance(false);
    });
}

/// Radio results that are not already queued, capped to a batch.
pub(super) fn fresh_tracks(queue: &Queue, list: Vec<Track>) -> Vec<Track> {
    let known: HashSet<&str> = queue
        .entries()
        .iter()
        .map(|e| e.track.id.as_str())
        .collect();
    let mut seen = HashSet::new();
    list.into_iter()
        .filter(|t| !known.contains(t.id.as_str()) && seen.insert(t.id.to_string()))
        .take(policy::RADIO_BATCH)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: id.into(),
            ..Default::default()
        }
    }

    #[test]
    fn fresh_tracks_skips_queued_and_duplicates() {
        let q = Queue::new().add_last(&[track("a"), track("b")]);
        let list = vec![track("b"), track("c"), track("c"), track("d")];
        let ids: Vec<String> = fresh_tracks(&q, list)
            .iter()
            .map(|t| t.id.to_string())
            .collect();
        assert_eq!(ids, ["c", "d"]);
    }

    #[test]
    fn fresh_tracks_is_capped() {
        let list: Vec<Track> = (0..100).map(|i| track(&format!("t{i}"))).collect();
        assert_eq!(fresh_tracks(&Queue::new(), list).len(), policy::RADIO_BATCH);
    }
}
