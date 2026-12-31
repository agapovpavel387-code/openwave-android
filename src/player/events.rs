//! Reacting to messages from the audio bridge.

use super::controller::{
    advance, current_track, on_failure, pause, position, set_duration, set_muted_state,
    set_position, set_status, set_volume_state, status, with_core, Status,
};
use super::engine::{AudioEvent, AudioState};
use super::session;
use crate::backend::error::MediaError;
use crate::backend::Coded;
use crate::store;
use dioxus::prelude::*;

/// Apply one message from the audio bridge.
pub fn handle_event(event: AudioEvent) {
    crate::player::dispatch::with_ops(|| handle_event_locked(event));
}

fn handle_event_locked(event: AudioEvent) {
    if let Some(g) = event.generation() {
        if g != with_core(|c| c.generation) {
            return;
        }
    }
    match event {
        AudioEvent::Time { pos, dur, .. } => on_time(pos, dur),
        AudioEvent::State { s, .. } => on_state(s),
        AudioEvent::Error { g, .. } => {
            if let Some(track) = current_track() {
                let at = position();
                on_failure(g, &track, at, MediaError::Unavailable.user_message());
            }
        }
        AudioEvent::Vol { v, muted } => {
            set_volume_state(v);
            set_muted_state(muted);
        }
        AudioEvent::FxFailed => {
            crate::ui::toast_error(crate::i18n::t("fx.error.unavailable"));
        }
        AudioEvent::DeviceLost => {
            if store::settings().get().pause_on_device_change {
                pause();
            }
        }
        AudioEvent::Viz { bars } => {
            // Spectrum bars only matter to the visible UI; drop them in background tasks.
            if crate::player::shared::on_dioxus() {
                let previous = super::visualizer::BARS_DATA.peek().clone();
                *super::visualizer::BARS_DATA.write() =
                    super::visualizer::to_bars(&bars, &previous);
            }
        }
    }
}

fn on_time(pos: f64, dur: Option<f64>) {
    set_position(pos);
    if let Some(d) = dur {
        if (super::controller::duration() - d).abs() > 0.5 {
            set_duration(d);
        }
    }
    session::position_tick();
    super::effects::refresh_overlay(pos);
}

fn on_state(state: AudioState) {
    let active = status().is_active();
    match state {
        AudioState::Playing => {
            crate::logging::info_data(
                "player",
                "state_playing",
                serde_json::json!({ "generation": with_core(|c| c.generation) }),
            );
            super::shared::diag(&format!(
                "state_playing generation={}",
                with_core(|c| c.generation)
            ));
            set_status(Status::Playing);
            session::record_play_once();
            with_core(|c| {
                c.fail_streak = 0;
                c.retried = false;
            });
        }
        AudioState::Buffering if active => set_status(Status::Buffering),
        AudioState::Paused if active => {
            crate::logging::info_data(
                "player",
                "state_paused",
                serde_json::json!({ "generation": with_core(|c| c.generation) }),
            );
            set_status(Status::Paused);
            session::persist_now();
        }
        AudioState::Ended if super::sleep::stop_at_track_end() => {
            crate::logging::info_data(
                "player",
                "ended",
                serde_json::json!({ "generation": with_core(|c| c.generation), "sleep_timer": true }),
            );
            pause();
        }
        AudioState::Ended => {
            crate::logging::info_data(
                "player",
                "ended",
                serde_json::json!({ "generation": with_core(|c| c.generation) }),
            );
            super::shared::diag(&format!(
                "ended generation={}",
                with_core(|c| c.generation)
            ));
            advance(true);
        }
        _ => {}
    }
}
