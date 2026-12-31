//! Thread-safe playback state shared between the Dioxus/WebView UI and background tasks.
//!
//! On Android the Dioxus/WebView scheduler stops being polled while the Activity is paused
//! (screen off/locked), so playback consumers must not live in `use_future`/`spawn_forever`.
//! The authoritative playback state (`queue`, `status`, `position`, `duration`, `volume`,
//! `muted`, Wave view and sleep timer) lives here behind a plain `Mutex`. Foreground code keeps
//! working through the familiar Dioxus `GlobalSignal`s: mutations go through this module, which
//! updates the signals immediately when called on the Dioxus runtime thread and otherwise wakes
//! [`ui_sync_loop`] so the UI catches up as soon as the runtime is polled again.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use dioxus::prelude::*;
use tokio::sync::Notify;

use crate::player::controller::{NowPlaying, Status};
use crate::player::queue::Queue;
use crate::player::sleep::Sleep;
use crate::player::wave::WaveView;
use crate::ui::toast::ToastKind;

/// Dirty bits for the UI mirror: a position tick only copies the position signal instead of
/// comparing/cloning the whole queue and Wave view.
pub(crate) const D_QUEUE: u32 = 1 << 0;
pub(crate) const D_STATUS: u32 = 1 << 1;
pub(crate) const D_POSITION: u32 = 1 << 2;
pub(crate) const D_DURATION: u32 = 1 << 3;
pub(crate) const D_VOLUME: u32 = 1 << 4;
pub(crate) const D_MUTED: u32 = 1 << 5;
pub(crate) const D_WAVE: u32 = 1 << 6;
pub(crate) const D_SLEEP: u32 = 1 << 7;
pub(crate) const D_MINUTES: u32 = 1 << 8;
pub(crate) const D_ALL: u32 =
    D_QUEUE | D_STATUS | D_POSITION | D_DURATION | D_VOLUME | D_MUTED | D_WAVE | D_SLEEP | D_MINUTES;

/// Whether the current thread holds a Dioxus runtime context (UI/foreground tasks only).
pub(crate) fn on_dioxus() -> bool {
    dioxus::core::Runtime::try_current().is_some()
}

#[derive(Clone)]
pub struct Live {
    /// `Arc` keeps `snapshot()`/`Live::clone()` O(1); the queue is only deep-cloned when an
    /// operation actually needs an owned `Queue` (advance/queue edit), not on every UI read.
    pub queue: Arc<Queue>,
    pub status: Status,
    pub position: f64,
    pub duration: f64,
    pub volume: f64,
    pub muted: bool,
    pub wave: Arc<WaveView>,
    pub sleep: Option<Sleep>,
    pub minutes_left: Option<u64>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            queue: Arc::new(Queue::new()),
            status: Status::Idle,
            position: 0.0,
            duration: 0.0,
            volume: 0.8,
            muted: false,
            wave: Arc::new(WaveView::default()),
            sleep: None,
            minutes_left: None,
        }
    }
}

static LIVE: OnceLock<Mutex<Live>> = OnceLock::new();
static UI_NOTIFY: OnceLock<Notify> = OnceLock::new();
static DIRTY: AtomicU32 = AtomicU32::new(D_ALL);
static LIBRARY_DIRTY: AtomicBool = AtomicBool::new(false);
static PENDING_TOASTS: Mutex<Vec<(ToastKind, String)>> = Mutex::new(Vec::new());

fn live() -> MutexGuard<'static, Live> {
    LIVE.get_or_init(|| Mutex::new(Live::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn snapshot() -> Live {
    live().clone()
}

/// Cheap point read of one or more fields under the lock (never clone the queue just to read
/// status/position). The closure must not call back into `shared`.
pub(crate) fn read<R>(f: impl FnOnce(&Live) -> R) -> R {
    let guard = live();
    f(&guard)
}

/// Mutate the authoritative state and mark the given dirty bits; never touches Dioxus signals.
pub(crate) fn update<R>(bits: u32, f: impl FnOnce(&mut Live) -> R) -> R {
    let mut guard = live();
    let result = f(&mut guard);
    DIRTY.fetch_or(bits, Ordering::SeqCst);
    result
}

pub(crate) fn notify_ui() {
    UI_NOTIFY.get_or_init(Notify::new).notify_one();
}

/// Sync the UI signals now when on the Dioxus thread, else wake the UI sync task.
pub(crate) fn publish() {
    if on_dioxus() {
        sync_ui_from_live();
    } else {
        notify_ui();
    }
}

pub(crate) fn mark_library_dirty() {
    LIBRARY_DIRTY.store(true, Ordering::SeqCst);
}

fn take_library_dirty() -> bool {
    LIBRARY_DIRTY.swap(false, Ordering::SeqCst)
}

pub(crate) fn queue_toast(kind: ToastKind, text: String) {
    // Cap the queue so hours frozen in the background (auto-skip errors, retries) cannot turn
    // into an avalanche of toasts on resume. Coalesce an identical pending toast instead of
    // repeating it.
    const MAX_PENDING_TOASTS: usize = 8;
    let mut list = PENDING_TOASTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if list
        .last()
        .is_some_and(|(k, t)| *k == kind && *t == text)
    {
        return;
    }
    while list.len() >= MAX_PENDING_TOASTS {
        list.remove(0);
    }
    list.push((kind, text));
    drop(list);
    notify_ui();
}

fn drain_toasts() -> Vec<(ToastKind, String)> {
    std::mem::take(
        &mut *PENDING_TOASTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

/// Copy dirty authoritative fields into the Dioxus `GlobalSignal`s. Must run on the Dioxus
/// runtime thread.
pub(crate) fn sync_ui_from_live() {
    if !on_dioxus() {
        return;
    }
    let dirty = DIRTY.swap(0, Ordering::SeqCst);
    if dirty != 0 {
        // `snapshot()` clones Arcs only; no deep queue/Wave clone on a position tick.
        let snap = snapshot();
        if dirty & D_QUEUE != 0 {
            let q_now = { crate::player::controller::QUEUE.peek().clone() };
            if q_now != *snap.queue {
                *crate::player::controller::QUEUE.write() = (*snap.queue).clone();
            }
        }
        if dirty & D_STATUS != 0 {
            let status_now = { *crate::player::controller::STATUS.peek() };
            if status_now != snap.status {
                *crate::player::controller::STATUS.write() = snap.status;
            }
        }
        if dirty & D_POSITION != 0 {
            let pos_now = { *crate::player::controller::POSITION.peek() };
            if (pos_now - snap.position).abs() > 1e-9 {
                *crate::player::controller::POSITION.write() = snap.position;
            }
        }
        if dirty & D_DURATION != 0 {
            let dur_now = { *crate::player::controller::DURATION.peek() };
            if (dur_now - snap.duration).abs() > 1e-9 {
                *crate::player::controller::DURATION.write() = snap.duration;
            }
        }
        if dirty & D_VOLUME != 0 {
            let vol_now = { *crate::player::controller::VOLUME.peek() };
            if (vol_now - snap.volume).abs() > 1e-9 {
                *crate::player::controller::VOLUME.write() = snap.volume;
            }
        }
        if dirty & D_MUTED != 0 {
            let muted_now = { *crate::player::controller::MUTED.peek() };
            if muted_now != snap.muted {
                *crate::player::controller::MUTED.write() = snap.muted;
            }
        }
        if dirty & (D_QUEUE | D_STATUS) != 0 {
            let np = NowPlaying {
                track_id: snap.queue.current().map(|e| e.track.id.clone()),
                playing: snap.status.is_active(),
            };
            let np_now = { crate::player::controller::NOW_PLAYING.peek().clone() };
            if np_now != np {
                *crate::player::controller::NOW_PLAYING.write() = np;
            }
        }
        if dirty & D_WAVE != 0 {
            let wave_now = { crate::player::wave::WAVE.peek().clone() };
            if wave_now != *snap.wave {
                *crate::player::wave::WAVE.write() = (*snap.wave).clone();
            }
        }
        if dirty & D_SLEEP != 0 {
            let sleep_now = { *crate::player::sleep::SLEEP.peek() };
            if sleep_now != snap.sleep {
                *crate::player::sleep::SLEEP.write() = snap.sleep;
            }
        }
        if dirty & D_MINUTES != 0 {
            let left_now = { *crate::player::sleep::MINUTES_LEFT.peek() };
            if left_now != snap.minutes_left {
                *crate::player::sleep::MINUTES_LEFT.write() = snap.minutes_left;
            }
        }
    }
    if take_library_dirty() {
        *crate::features::tracks::state::LIBRARY_REV.write() += 1;
    }
    for (kind, text) in drain_toasts() {
        crate::ui::toast::show_local(kind, text);
    }
}

/// Long-lived Dioxus task: mirror background state changes into UI signals when the runtime polls.
pub async fn ui_sync_loop() {
    loop {
        sync_ui_from_live();
        UI_NOTIFY.get_or_init(Notify::new).notified().await;
    }
}

/// Spawn a player background task outside the Dioxus scheduler (used for loader/radio/Wave/
/// session work so it keeps running while the Activity/WebView is paused on Android).
pub(crate) fn spawn_player_task(fut: impl std::future::Future<Output = ()> + Send + 'static) {
    #[cfg(target_os = "android")]
    {
        crate::backend::api::spawn_detached(fut);
    }
    #[cfg(not(target_os = "android"))]
    {
        // Desktop keeps the Dioxus runtime so media-key overlays keep working; the future is
        // spawned on the root scope and never touches `Send`-only state.
        dioxus::core::spawn_forever(async move {
            fut.await;
        });
    }
}

#[cfg(target_os = "android")]
mod android_bg {
    use super::*;
    use serde_json::json;
    use tokio::sync::mpsc;

    use crate::player::controller;
    use crate::player::dispatch::{self, BootGate, Delivery, UiBridge};
    use crate::player::engine::{AudioEvent, AudioState};

    static BOOT: BootGate = BootGate::new();
    static ENGINE_RAW_TX: Mutex<Option<mpsc::UnboundedSender<AudioEvent>>> = Mutex::new(None);
    static ENGINE_UI: UiBridge<AudioEvent> = UiBridge::new();

    pub(crate) fn diag(line: &str) {
        crate::platform::android::diag_log("player", line);
    }

    fn event_kind(event: &AudioEvent) -> String {
        match event {
            AudioEvent::Time { .. } => "time".into(),
            AudioEvent::State { s, .. } => match s {
                AudioState::Playing => "state_playing".into(),
                AudioState::Paused => "state_paused".into(),
                AudioState::Buffering => "state_buffering".into(),
                AudioState::Ended => "state_ended".into(),
            },
            AudioEvent::Error { .. } => "error".into(),
            AudioEvent::Vol { .. } => "vol".into(),
            AudioEvent::DeviceLost => "device_lost".into(),
            AudioEvent::FxFailed => "fx_failed".into(),
            AudioEvent::Viz { .. } => "viz".into(),
        }
    }

    /// Start the raw-tokio consumer workers once (called from Android `launch()` before Dioxus).
    pub(crate) fn boot() {
        if !BOOT.enter() {
            return;
        }
        let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<AudioEvent>();
        *ENGINE_RAW_TX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(raw_tx);
        crate::player::media_keys::boot_android();
        crate::backend::api::spawn_detached(async move {
            crate::logging::info("player", "event_worker_started");
            diag("event_worker_started");
            while let Some(event) = raw_rx.recv().await {
                let foreground = crate::platform::android::app_foreground();
                let kind = event_kind(&event);
                let delivery = dispatch::route_event(
                    foreground,
                    &ENGINE_UI,
                    event,
                    || {
                        crate::logging::warn_data(
                            "player",
                            "event_dropped_ui_dead",
                            json!({ "kind": kind }),
                        );
                        diag(&format!("event_dropped_ui_dead kind={kind}"));
                    },
                    |event| {
                        dispatch::with_ops(|| controller::handle_event(event));
                    },
                );
                let route = match delivery {
                    Delivery::Ui => "ui",
                    Delivery::Background => "background",
                    Delivery::UiDeadFallback => "background_fallback",
                };
                if kind != "time" && kind != "viz" {
                    crate::logging::info_data(
                        "player",
                        "event_consumed",
                        json!({
                            "kind": kind,
                            "foreground": foreground,
                            "route": route,
                        }),
                    );
                    diag(&format!(
                        "event_consumed kind={kind} foreground={foreground} route={route}"
                    ));
                }
            }
        });
    }

    /// Called by the JNI `nativeOnEngineEvent` entry after parsing: logs diagnostic delivery
    /// evidence and feeds the raw worker.
    pub(crate) fn deliver_event(event: AudioEvent) {
        let foreground = crate::platform::android::app_foreground();
        let kind = event_kind(&event);
        if kind != "time" && kind != "viz" {
            crate::logging::info_data(
                "player",
                "event_deliver",
                json!({
                    "kind": kind,
                    "foreground": foreground,
                    "generation": event.generation(),
                }),
            );
            diag(&format!(
                "event_deliver kind={kind} foreground={foreground}"
            ));
        }
        let sender = ENGINE_RAW_TX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(tx) = sender {
            let _ = tx.send(event);
        } else {
            crate::logging::warn_data(
                "player",
                "event_dropped_no_runtime",
                json!({ "kind": kind }),
            );
            diag(&format!("event_dropped_no_runtime kind={kind}"));
        }
    }

    /// Bind a fresh foreground event receiver (also used after a PlayerRoot remount).
    pub(crate) fn bind_engine_ui() -> mpsc::UnboundedReceiver<AudioEvent> {
        ENGINE_UI.bind()
    }
}

/// Test-only helpers to inject authoritative playback state from unit tests that do not go
/// through the controller (e.g. remote-control snapshot tests).
#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;

    /// Serializes tests that mutate the process-wide `LIVE` state.
    pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

    pub(crate) fn set_queue(queue: Queue) {
        update(D_QUEUE, |l| l.queue = Arc::new(queue));
        publish();
    }
}

/// Mirror a short player diagnostic line into Android's Kotlin logcat (no-op on desktop).
#[cfg(target_os = "android")]
pub(crate) fn diag(line: &str) {
    android_bg::diag(line);
}

#[cfg(not(target_os = "android"))]
pub(crate) fn diag(_line: &str) {}

#[cfg(target_os = "android")]
pub(crate) use android_bg::{bind_engine_ui, boot as boot_android, deliver_event};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Track;

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: id.into(),
            ..Track::default()
        }
    }

    #[test]
    fn background_state_mirrors_to_signals_when_dioxus_polls() {
        use dioxus::prelude::*;

        let _guard = tests_support::TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let queue = Queue::new().play_now(&[track("bg-a"), track("bg-b")], 0, 1);
        let bg_queue = queue.clone();
        // Simulate the raw tokio consumer: mutate state on a plain thread with no Dioxus runtime.
        std::thread::spawn(move || {
            update(D_ALL, |live| {
                live.queue = Arc::new(bg_queue);
                live.status = Status::Playing;
                live.position = 12.0;
                live.duration = 100.0;
            });
            publish();
        })
        .join()
        .unwrap();

        let mut dom = VirtualDom::new(|| rsx! {});
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::ROOT, || {
            // The off-thread change must not have panicked touching Dioxus state; the sync
            // task/first poll mirrors it into GlobalSignals.
            sync_ui_from_live();
            assert_eq!(crate::player::controller::QUEUE.peek().len(), 2);
            assert_eq!(
                crate::player::controller::QUEUE.peek().current_uid(),
                Some(queue.current_uid().unwrap())
            );
            assert_eq!(*crate::player::controller::STATUS.peek(), Status::Playing);
            assert!((*crate::player::controller::POSITION.peek() - 12.0).abs() < 1e-9);
            assert!((*crate::player::controller::DURATION.peek() - 100.0).abs() < 1e-9);
            assert!(crate::player::controller::NOW_PLAYING.peek().playing);
        });
    }

    #[test]
    fn position_tick_only_marks_position_dirty_and_reads_are_point_cheap() {
        use dioxus::prelude::*;

        let _guard = tests_support::TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let queue = Queue::new().play_now(&[track("tick-a"), track("tick-b")], 0, 7);
        update(D_ALL, |live| {
            live.status = Status::Idle;
            live.position = 0.0;
            live.duration = 0.0;
        });
        tests_support::set_queue(queue.clone());
        let mut dom = VirtualDom::new(|| rsx! {});
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::ROOT, || {
            sync_ui_from_live();
            let before_q = crate::player::controller::QUEUE.peek().clone();
            update(D_POSITION, |live| live.position = 42.5);
            publish();
            assert!((*crate::player::controller::POSITION.peek() - 42.5).abs() < 1e-9);
            assert_eq!(crate::player::controller::QUEUE.peek().len(), 2);
            assert_eq!(crate::player::controller::QUEUE.peek().current_uid(), Some(0));
            assert_eq!(&*crate::player::controller::QUEUE.peek(), &before_q);
            assert_eq!(read(|l| l.status), Status::Idle);
            assert!((read(|l| l.position) - 42.5).abs() < 1e-9);
            assert!((crate::player::controller::position() - 42.5).abs() < 1e-9);
        });
    }
}
