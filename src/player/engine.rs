//! Audio engine bridge.
//!
//! Desktop (and non-Android mobile builds): the single hidden `<audio>` element in the web view
//! (`assets/audio.js`). Events (JS -> Rust) arrive as JSON objects and are parsed into
//! [`AudioEvent`]; commands (Rust -> JS) are tiny one-shot `eval` calls to `window.owAudio.cmd`.
//!
//! Android: the same command/event protocol is carried over JNI to the native
//! `OpenWavePlaybackService` (Media3 ExoPlayer + MediaSession + foreground notification). The
//! controller, queue, session and UI are unchanged; only this transport differs.
//!
//! Every `load` carries a generation number; events echo it so late events of a replaced source
//! can be dropped by the controller.

use serde::Deserialize;
#[cfg(test)]
use serde_json::json;

/// The audio bridge script, injected once by [`run_events`] (desktop / webview engine).
pub const AUDIO_JS: &str = include_str!("../../assets/audio.js");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioState {
    Playing,
    Paused,
    Buffering,
    Ended,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum AudioEvent {
    Time {
        g: u64,
        pos: f64,
        dur: Option<f64>,
    },
    State {
        g: u64,
        s: AudioState,
    },
    Error {
        g: u64,
        #[serde(default)]
        code: u32,
    },
    Vol {
        v: f64,
        muted: bool,
    },
    DeviceLost,
    /// The sound effects could not start (Web Audio or the pitch worklet is unavailable).
    FxFailed,
    /// Spectrum bars pushed by the Android native `Visualizer`.
    Viz {
        #[serde(default)]
        bars: Vec<f32>,
    },
}

impl AudioEvent {
    /// Generation the event belongs to (`None` for events that are not tied to a source).
    pub fn generation(&self) -> Option<u64> {
        match self {
            AudioEvent::Time { g, .. }
            | AudioEvent::State { g, .. }
            | AudioEvent::Error { g, .. } => Some(*g),
            AudioEvent::Vol { .. }
            | AudioEvent::DeviceLost
            | AudioEvent::FxFailed
            | AudioEvent::Viz { .. } => None,
        }
    }
}

/// Parse one message from the bridge; unknown or malformed messages are ignored.
pub fn parse_event(value: serde_json::Value) -> Option<AudioEvent> {
    serde_json::from_value(value).ok()
}

/// Position after seeking by `delta` seconds, kept inside `0..=duration` (duration 0 = unknown).
pub fn seek_target(position: f64, delta: f64, duration: f64) -> f64 {
    let t = (position + delta).max(0.0);
    if duration > 0.0 {
        t.min(duration)
    } else {
        t
    }
}

/// Keep a volume inside `0.0..=1.0` (NaN becomes 0).
pub fn clamp_volume(v: f64) -> f64 {
    if v.is_nan() {
        0.0
    } else {
        v.clamp(0.0, 1.0)
    }
}

#[cfg(not(target_os = "android"))]
mod webview {
    use dioxus::prelude::*;
    use serde_json::json;

    use super::AudioEvent;

    /// Send a raw command object to the audio page (used by the effects).
    pub fn send(value: serde_json::Value) {
        cmd(value);
    }

    fn cmd(value: serde_json::Value) {
        document::eval(&format!("window.owAudio && window.owAudio.cmd({value});"));
    }

    /// Start the bridge and forward its events to `handler` until the page goes away.
    /// Call once, from a long-lived component (the player bar).
    pub async fn run_events(mut handler: impl FnMut(AudioEvent)) {
        let mut eval = document::eval(&format!(
            "{}\n{}",
            super::AUDIO_JS,
            crate::player::effects::SCRIPTS
        ));
        cmd(json!({ "c": "hello" }));
        crate::player::effects::push_current();
        while let Ok(value) = eval.recv::<serde_json::Value>().await {
            if let Some(event) = super::parse_event(value) {
                handler(event);
            }
        }
    }

    pub fn load(generation: u64, url: &str, start: f64, autoplay: bool) {
        cmd(json!({ "c": "load", "g": generation, "url": url, "start": start, "play": autoplay }));
    }

    pub fn play() {
        cmd(json!({ "c": "play" }));
    }

    pub fn pause() {
        cmd(json!({ "c": "pause" }));
    }

    pub fn stop() {
        cmd(json!({ "c": "stop" }));
    }

    pub fn seek(seconds: f64) {
        cmd(json!({ "c": "seek", "pos": seconds.max(0.0) }));
    }

    pub fn set_volume(volume: f64) {
        cmd(json!({ "c": "volume", "v": super::clamp_volume(volume) }));
    }

    pub fn set_muted(muted: bool) {
        cmd(json!({ "c": "mute", "on": muted }));
    }

    /// Desktop bridge has no OS media notification to fill; metadata is read from Rust state.
    pub fn set_metadata(_track: &crate::model::Track) {}
}

#[cfg(target_os = "android")]
mod android {
    use serde_json::{json, Value};

    use super::{clamp_volume, parse_event, AudioEvent};

    /// Foreground consumer: the raw tokio worker (started in `player::shared::boot_android`)
    /// consumes JNI events in the background and forwards them here only while the Activity is
    /// in the foreground. `use_future` therefore only drives UI signal updates, never playback.
    pub async fn run_events(mut handler: impl FnMut(AudioEvent)) {
        // Restore saved effects (EQ, bass, reverb, speed/pitch) on the native player at startup.
        crate::player::effects::push_current();
        // Bind a fresh receiver on every mount: a PlayerRoot remount in a warm process must not
        // leave the raw worker sending to a dropped receiver.
        let mut rx = crate::player::shared::bind_engine_ui();
        while let Some(event) = rx.recv().await {
            handler(event);
        }
    }

    /// Called from Kotlin (`OpenWaveBridge.nativeOnEngineEvent`) with the same JSON event schema
    /// as the desktop `assets/audio.js` bridge.
    fn deliver(json: &str) {
        let Ok(value) = serde_json::from_str::<Value>(json) else {
            return;
        };
        let Some(event) = parse_event(value) else {
            return;
        };
        crate::player::shared::deliver_event(event);
    }

    /// Send one command object to `OpenWaveHost.dispatchCommand(context, json)` in Kotlin.
    pub(crate) fn command(value: Value) {
        crate::platform::android::dispatch_command(&value.to_string());
    }

    pub fn send(value: Value) {
        command(value);
    }

    pub fn load(generation: u64, url: &str, mime: &str, start: f64, autoplay: bool) {
        command(json!({
            "c": "load",
            "g": generation,
            "url": url,
            "mime": mime,
            "start": start,
            "play": autoplay,
        }));
    }

    pub fn play() {
        command(json!({ "c": "play" }));
    }

    pub fn pause() {
        command(json!({ "c": "pause" }));
    }

    pub fn stop() {
        command(json!({ "c": "stop" }));
    }

    pub fn seek(seconds: f64) {
        command(json!({ "c": "seek", "pos": seconds.max(0.0) }));
    }

    pub fn set_volume(volume: f64) {
        command(json!({ "c": "volume", "v": clamp_volume(volume) }));
    }

    pub fn set_muted(muted: bool) {
        command(json!({ "c": "mute", "on": muted }));
    }

    /// Give the foreground service / MediaSession the track's title, artist, album, cover and
    /// duration so the lock screen and notification show real text and artwork.
    pub fn set_metadata(track: &crate::model::Track) {
        command(json!({
            "c": "meta",
            "title": track.title.as_str(),
            "artist": track.artists_label(),
            "album": track.album.as_ref().map(|a| a.title.as_str()),
            "cover": track.cover.as_ref().map(|c| c.url.as_str()),
            "duration_ms": track.duration_ms,
        }));
    }

    /// JNI: Kotlin `OpenWaveBridge.nativeOnEngineEvent(json: String)`.
    #[no_mangle]
    pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnEngineEvent(
        mut env: jni::JNIEnv,
        _class: jni::objects::JClass,
        json: jni::objects::JString,
    ) {
        if let Ok(text) = env.get_string(&json) {
            let text: String = text.into();
            deliver(&text);
        }
    }

    /// JNI: Kotlin `OpenWaveBridge.nativeOnMediaKey(key: String)` — called for the
    /// notification/lock-screen/Bluetooth next/previous commands intercepted by the
    /// `ForwardingPlayer`. The raw tokio worker applies it directly in the background or
    /// forwards it to the Dioxus UI consumer while the Activity is in the foreground.
    #[no_mangle]
    pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnMediaKey(
        mut env: jni::JNIEnv,
        _class: jni::objects::JClass,
        key: jni::objects::JString,
    ) {
        let Ok(text) = env.get_string(&key) else {
            return;
        };
        let key: String = text.into();
        let foreground = crate::platform::android::app_foreground();
        crate::logging::info_data(
            "player",
            "event_deliver",
            serde_json::json!({
                "kind": "media_key",
                "key": key,
                "foreground": foreground,
            }),
        );
        crate::player::shared::diag(&format!(
            "event_deliver kind=media_key key={key} foreground={foreground}"
        ));
        crate::player::media_keys::deliver_android_key(&key);
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    pub use super::webview::{
        pause, play, run_events, seek, send, set_metadata, set_muted, set_volume, stop,
    };

    pub fn load(generation: u64, url: &str, _mime: &str, start: f64, autoplay: bool) {
        super::webview::load(generation, url, start, autoplay);
    }
}

#[cfg(target_os = "android")]
mod imp {
    pub use super::android::{
        pause, play, run_events, seek, send, set_metadata, set_muted, set_volume, stop,
    };

    pub fn load(generation: u64, url: &str, mime: &str, start: f64, autoplay: bool) {
        super::android::load(generation, url, mime, start, autoplay);
    }
}

pub use imp::{
    load, pause, play, run_events, seek, send, set_metadata, set_muted, set_volume, stop,
};

/// Android-only raw command entry point for sibling modules (e.g. `player::media_keys`).
#[cfg(target_os = "android")]
pub(crate) fn platform_command(value: serde_json::Value) {
    android::command(value);
}

#[cfg(test)]
mod bridge_contract_tests {
    /// Regression guard for the Rust -> Kotlin command contract: every engine command must
    /// have a real branch in OpenWavePlaybackService (catching stubs like the old sleep fade),
    /// the pitch command must carry the Desktop-compatible factor, and commands may not be
    /// accepted from external Intent extras.
    #[test]
    fn android_service_handles_every_rust_command_without_intent_command_channel() {
        let kt = include_str!("../../mobile/android/MainActivity.kt");
        for cmd in [
            "load",
            "play",
            "pause",
            "stop",
            "seek",
            "volume",
            "mute",
            "meta",
            "fx",
            "viz",
            "fade_pause",
            "fade_cancel",
        ] {
            assert!(
                kt.contains(&format!("\"{cmd}\" ->")),
                "OpenWavePlaybackService is missing branch for command {cmd}"
            );
        }
        assert!(!kt.contains("sleep-timer DSP comes with the effects stage"));
        assert!(kt.contains("fun startFadePause"));
        assert!(kt.contains("pitch_param"));
        assert!(!kt.contains("getStringExtra(EXTRA_COMMAND)"));
        assert!(!kt.contains("putExtra(EXTRA_COMMAND"));
        assert!(kt.contains("fun queuePendingCommand"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bridge_messages() {
        let ev = parse_event(json!({"t":"time","g":3,"pos":12.5,"dur":200.0}));
        assert_eq!(
            ev,
            Some(AudioEvent::Time {
                g: 3,
                pos: 12.5,
                dur: Some(200.0)
            })
        );
        let ev = parse_event(json!({"t":"time","g":3,"pos":0,"dur":null}));
        assert_eq!(ev.and_then(|e| e.generation()), Some(3));
        assert_eq!(
            parse_event(json!({"t":"state","g":1,"s":"buffering"})),
            Some(AudioEvent::State {
                g: 1,
                s: AudioState::Buffering
            })
        );
        assert_eq!(
            parse_event(json!({"t":"vol","v":0.5,"muted":true})),
            Some(AudioEvent::Vol {
                v: 0.5,
                muted: true
            })
        );
        assert_eq!(
            parse_event(json!({"t":"device_lost","g":9})),
            Some(AudioEvent::DeviceLost)
        );
        assert_eq!(
            parse_event(json!({"t":"error","g":2})).and_then(|e| e.generation()),
            Some(2)
        );
        assert_eq!(
            parse_event(json!({"t":"fx_failed","g":9})),
            Some(AudioEvent::FxFailed)
        );
        assert_eq!(
            parse_event(json!({"t":"viz","bars":[0.25,1.0]})),
            Some(AudioEvent::Viz {
                bars: vec![0.25, 1.0]
            })
        );
    }

    #[test]
    fn ignores_unknown_messages() {
        assert_eq!(parse_event(json!({"t":"nope","g":1})), None);
        assert_eq!(parse_event(json!("text")), None);
        assert_eq!(parse_event(json!({"t":"state","g":1,"s":"weird"})), None);
    }

    #[test]
    fn seek_target_stays_in_range() {
        assert_eq!(seek_target(10.0, 5.0, 100.0), 15.0);
        assert_eq!(seek_target(2.0, -5.0, 100.0), 0.0);
        assert_eq!(seek_target(98.0, 5.0, 100.0), 100.0);
        assert_eq!(seek_target(98.0, 5.0, 0.0), 103.0);
    }

    #[test]
    fn volume_is_clamped() {
        assert_eq!(clamp_volume(1.7), 1.0);
        assert_eq!(clamp_volume(-1.0), 0.0);
        assert_eq!(clamp_volume(f64::NAN), 0.0);
        assert_eq!(clamp_volume(0.4), 0.4);
    }
}
