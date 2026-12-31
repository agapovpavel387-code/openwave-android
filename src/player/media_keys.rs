//! Media keys and the system media controls.
//!
//! Desktop: Windows SMTC / Linux MPRIS / macOS Now Playing through the `souvlaki` crate (MIT
//! licensed). The feature is optional: if the OS refuses to create the controls the app simply plays
//! without them (the reason is printed once to stderr).
//!
//! Mobile: the lock-screen / notification controls have to be registered with the platform media
//! session (Android `MediaSession`, iOS `MPRemoteCommandCenter`), which the pure-Rust side cannot do
//! yet. The transport functions stay no-ops so the player, the queue and the UI are unchanged; the
//! native bridge will call `controller` from its own module when it lands.

#[cfg(not(ow_mobile))]
mod imp {
    use std::cell::RefCell;
    use std::time::Duration;

    use dioxus::prelude::ReadableExt;
    use tokio::sync::mpsc::UnboundedReceiver;

    use crate::model::Track;
    use crate::player::controller::{self, Status, POSITION};

    /// What the OS asked for.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Key {
        Play,
        Pause,
        Toggle,
        Next,
        Previous,
        Stop,
        SeekBy(f64),
        SeekTo(f64),
    }

    /// Seconds skipped by the overlay's fast-forward / rewind buttons.
    const SKIP_SECS: f64 = 10.0;

    mod platform {
        use super::*;
        use souvlaki::{
            MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition,
            PlatformConfig, SeekDirection,
        };
        use std::ffi::c_void;

        thread_local! {
            static CONTROLS: RefCell<Option<MediaControls>> = const { RefCell::new(None) };
        }

        pub fn map(event: MediaControlEvent) -> Option<Key> {
            Some(match event {
                MediaControlEvent::Play => Key::Play,
                MediaControlEvent::Pause => Key::Pause,
                MediaControlEvent::Toggle => Key::Toggle,
                MediaControlEvent::Next => Key::Next,
                MediaControlEvent::Previous => Key::Previous,
                MediaControlEvent::Stop => Key::Stop,
                MediaControlEvent::Seek(SeekDirection::Forward) => Key::SeekBy(SKIP_SECS),
                MediaControlEvent::Seek(SeekDirection::Backward) => Key::SeekBy(-SKIP_SECS),
                MediaControlEvent::SeekBy(SeekDirection::Forward, d) => {
                    Key::SeekBy(d.as_secs_f64())
                }
                MediaControlEvent::SeekBy(SeekDirection::Backward, d) => {
                    Key::SeekBy(-d.as_secs_f64())
                }
                MediaControlEvent::SetPosition(MediaPosition(d)) => Key::SeekTo(d.as_secs_f64()),
                _ => return None,
            })
        }

        pub fn init(hwnd: isize) -> Result<UnboundedReceiver<Key>, String> {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let config = PlatformConfig {
                dbus_name: "openwave",
                display_name: "OpenWave",
                // Windows needs the window handle; MPRIS and Now Playing do not.
                hwnd: cfg!(windows).then_some(hwnd as *mut c_void),
            };
            let mut controls = MediaControls::new(config).map_err(|e| e.to_string())?;
            controls
                .attach(move |event| {
                    if let Some(key) = map(event) {
                        let _ = tx.send(key);
                    }
                })
                .map_err(|e| e.to_string())?;
            CONTROLS.with(|c| *c.borrow_mut() = Some(controls));
            Ok(rx)
        }

        pub fn set_track(track: Option<&Track>) {
            CONTROLS.with(|c| {
                let mut guard = c.borrow_mut();
                let Some(controls) = guard.as_mut() else {
                    return;
                };
                let artist = track.map(Track::artists_label).unwrap_or_default();
                let meta = match track {
                    Some(t) => MediaMetadata {
                        title: Some(t.title.as_str()),
                        artist: Some(artist.as_str()),
                        album: t.album.as_ref().map(|a| a.title.as_str()),
                        cover_url: t.cover.as_ref().map(|c| c.url.as_str()),
                        duration: (t.duration_ms > 0)
                            .then(|| Duration::from_millis(t.duration_ms)),
                    },
                    None => MediaMetadata::default(),
                };
                if let Err(e) = controls.set_metadata(meta) {
                    eprintln!("media overlay: {e}");
                }
            });
        }

        pub fn set_playback(status: Status, position_secs: f64) {
            CONTROLS.with(|c| {
                let mut guard = c.borrow_mut();
                let Some(controls) = guard.as_mut() else {
                    return;
                };
                let progress = Some(MediaPosition(Duration::from_secs_f64(
                    position_secs.max(0.0),
                )));
                let playback = match status {
                    Status::Playing | Status::Buffering => MediaPlayback::Playing { progress },
                    Status::Paused | Status::Loading | Status::FindingSimilar => {
                        MediaPlayback::Paused { progress }
                    }
                    Status::Idle => MediaPlayback::Stopped,
                };
                let _ = controls.set_playback(playback);
            });
        }
    }

    thread_local! {
        static ACTIVE: RefCell<bool> = const { RefCell::new(false) };
    }

    /// Create the OS controls for the window and apply their events until the app closes.
    /// Failure is not fatal: the player works without media keys.
    pub async fn run(hwnd: isize) {
        let mut rx = match platform::init(hwnd) {
            Ok(rx) => rx,
            Err(e) => {
                eprintln!("media keys unavailable: {e}");
                return;
            }
        };
        ACTIVE.with(|a| *a.borrow_mut() = true);
        update_track(controller::current_track().as_ref());
        update_playback(*controller::STATUS.peek(), *POSITION.peek());
        while let Some(key) = rx.recv().await {
            apply(key);
        }
    }

    fn apply(key: Key) {
        match key {
            Key::Play => controller::resume(),
            Key::Pause | Key::Stop => controller::pause(),
            Key::Toggle => controller::toggle_pause(),
            Key::Next => controller::next(),
            Key::Previous => controller::previous(),
            Key::SeekBy(d) => controller::seek_by(d),
            Key::SeekTo(p) => controller::seek_to(p),
        }
    }

    fn active() -> bool {
        ACTIVE.with(|a| *a.borrow())
    }

    /// Tell the overlay which song is current (`None` clears it).
    pub fn update_track(track: Option<&Track>) {
        if active() {
            platform::set_track(track);
        }
    }

    /// Tell the overlay whether audio is playing.
    pub fn update_playback(status: Status, position_secs: f64) {
        if active() {
            platform::set_playback(status, position_secs);
        }
    }

    #[cfg(all(test, windows))]
    mod tests {
        use super::*;
        use souvlaki::{MediaControlEvent, MediaPosition, SeekDirection};

        #[test]
        fn maps_overlay_events() {
            assert_eq!(platform::map(MediaControlEvent::Next), Some(Key::Next));
            assert_eq!(platform::map(MediaControlEvent::Toggle), Some(Key::Toggle));
            assert_eq!(
                platform::map(MediaControlEvent::Seek(SeekDirection::Backward)),
                Some(Key::SeekBy(-SKIP_SECS))
            );
            assert_eq!(
                platform::map(MediaControlEvent::SetPosition(MediaPosition(
                    Duration::from_secs(42)
                ))),
                Some(Key::SeekTo(42.0))
            );
            assert_eq!(platform::map(MediaControlEvent::Raise), None);
        }
    }
}

/// Mobile without a native media session yet (iOS): the functions keep the desktop signatures so
/// the player controller calls them without `cfg` noise.
#[cfg(all(ow_mobile, not(target_os = "android")))]
mod imp {
    use crate::model::Track;
    use crate::player::controller::Status;

    pub async fn run(_hwnd: isize) {}

    pub fn update_track(_track: Option<&Track>) {}

    pub fn update_playback(_status: Status, _position_secs: f64) {}
}

/// Android: the media session, notification and lock-screen controls live in
/// `OpenWavePlaybackService` (Media3); metadata is forwarded over the same JNI bridge as the
/// audio engine. Transport play/pause/seek stay native on ExoPlayer and flow back as engine
/// events, while next/previous are routed to OpenWave's Rust controller by `OpenWavePlayer`.
#[cfg(all(ow_mobile, target_os = "android"))]
mod imp {
    use std::sync::Mutex;

    use serde_json::json;
    use tokio::sync::mpsc;

    use crate::model::Track;
    use crate::player::controller::{self, Status};
    use crate::player::dispatch::{self, BootGate, Delivery, UiBridge};
    use crate::player::shared;

    static BOOT: BootGate = BootGate::new();
    static RAW_TX: Mutex<Option<mpsc::UnboundedSender<String>>> = Mutex::new(None);
    static KEY_UI: UiBridge<String> = UiBridge::new();

    /// Start the raw tokio consumer once (called from `player::shared::boot_android` before
    /// Dioxus launches). Background keys are applied directly; foreground keys are forwarded to
    /// the Dioxus consumer so the UI signals update synchronously. A dead/missing UI consumer
    /// falls back to inline application (`event_dropped_ui_dead`) instead of losing the key.
    pub(crate) fn boot_android() {
        if !BOOT.enter() {
            return;
        }
        let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<String>();
        *RAW_TX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(raw_tx);
        crate::backend::api::spawn_detached(async move {
            crate::logging::info("player", "media_key_worker_started");
            shared::diag("media_key_worker_started");
            while let Some(name) = raw_rx.recv().await {
                let foreground = crate::platform::android::app_foreground();
                let key_for_log = name.clone();
                let delivery = dispatch::route_event(
                    foreground,
                    &KEY_UI,
                    name,
                    || {
                        crate::logging::warn_data(
                            "player",
                            "event_dropped_ui_dead",
                            json!({ "kind": "media_key", "key": key_for_log }),
                        );
                        shared::diag(&format!(
                            "event_dropped_ui_dead kind=media_key key={key_for_log}"
                        ));
                    },
                    |name| {
                        dispatch::with_ops(|| apply_name(&name));
                    },
                );
                let route = match delivery {
                    Delivery::Ui => "ui",
                    Delivery::Background => "background",
                    Delivery::UiDeadFallback => "background_fallback",
                };
                crate::logging::info_data(
                    "player",
                    "event_consumed",
                    json!({ "kind": "media_key", "key": key_for_log, "foreground": foreground, "route": route }),
                );
                shared::diag(&format!(
                    "event_consumed kind=media_key key={key_for_log} foreground={foreground} route={route}"
                ));
            }
        });
    }

    /// Called from the JNI thread: only enqueue, never touch controller/signals directly.
    pub(super) fn deliver(name: &str) {
        if !matches!(
            name,
            "next" | "previous" | "toggle" | "play" | "pause" | "stop"
        ) {
            return;
        }
        let sender = RAW_TX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(tx) = sender {
            let _ = tx.send(name.to_owned());
        } else {
            crate::logging::warn_data(
                "player",
                "media_key_dropped_no_runtime",
                json!({ "key": name }),
            );
            shared::diag(&format!(
                "media_key_dropped_no_runtime key={name}"
            ));
        }
    }

    pub async fn run(_hwnd: isize) {
        boot_android();
        // Rebind on every mount: rebinding replaces the sender, so a remount in a warm process
        // gets a fresh receiver instead of the one-shot receiver of the previous UI tree.
        let mut rx = KEY_UI.bind();
        while let Some(name) = rx.recv().await {
            apply_name(&name);
        }
    }

    fn apply_name(name: &str) {
        crate::player::dispatch::with_ops(|| {
            crate::logging::info_data(
                "player",
                "media_key_apply",
                json!({
                    "key": name,
                    "foreground": crate::platform::android::app_foreground(),
                }),
            );
            shared::diag(&format!(
                "media_key_apply key={name} foreground={}",
                crate::platform::android::app_foreground()
            ));
            match name {
                "play" => controller::resume(),
                "pause" | "stop" => controller::pause(),
                "toggle" => controller::toggle_pause(),
                "next" => controller::next(),
                "previous" => controller::previous(),
                _ => {}
            }
        });
    }

    pub fn update_track(track: Option<&Track>) {
        if let Some(track) = track {
            // Same complete metadata shape as the playback loader (album/cover included).
            crate::player::engine::set_metadata(track);
        }
    }

    pub fn update_playback(_status: Status, _position_secs: f64) {}
}

#[cfg(all(ow_mobile, target_os = "android"))]
pub(crate) fn boot_android() {
    imp::boot_android();
}

#[cfg(all(ow_mobile, target_os = "android"))]
pub(crate) fn deliver_android_key(name: &str) {
    imp::deliver(name);
}

pub use imp::{run, update_playback, update_track};
