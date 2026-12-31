//! Hakkında: version, audio engine (yt-dlp) status and update check, licences, repository.

use dioxus::prelude::*;

use super::rows::{Card, Row, SectionTitle};
use crate::backend::api;
use crate::backend::error::Coded;
use crate::features::onboarding::engine::{self, percent, Engine, ENGINE};
use crate::i18n::{t, t_args};
use crate::ui::{Button, ButtonVariant, ProgressBar, Spinner};

/// Placeholder until the owner publishes the repository (nothing is pushed without their go-ahead).
pub const REPO_URL: &str = "https://github.com/agapovpavel387-code/openwave-android";
pub const NOTICES_URL: &str =
    "https://github.com/agapovpavel387-code/openwave-android/blob/main/THIRD_PARTY_NOTICES.md";

pub fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// The user-facing release label (`0.2.7-beta.1` on Beta APKs).
pub fn release_version() -> &'static str {
    env!("OPENWAVE_VERSION_NAME")
}

/// Short Git commit embedded at build time (`dev` when built outside a checkout).
pub fn build_commit() -> &'static str {
    env!("OPENWAVE_BUILD_COMMIT")
}

fn open_link(url: &str) {
    crate::platform::open::open_url(url);
}

#[derive(Clone, PartialEq)]
enum Update {
    Idle,
    Checking,
    UpToDate,
    Available(String),
    Failed(String),
}

#[component]
fn EngineRow() -> Element {
    use_hook(engine::refresh);
    let update = use_signal(|| Update::Idle);
    let state = ENGINE();
    let (summary, controls) = match state {
        Engine::Checking => (
            rsx! { Spinner { size: 18, label: t("engine.checking") } },
            rsx! {},
        ),
        Engine::Ready { version, managed } => {
            let source = if managed {
                t("engine.source.data_dir")
            } else {
                t("engine.source.path")
            };
            // A yt-dlp found on PATH is not run, so its version is unknown: name only where it is.
            let summary = if version == crate::backend::ytdlp::UNVERIFIED_VERSION {
                source
            } else {
                format!(
                    "{} · {source}",
                    t_args("engine.version", &[("version", &version)])
                )
            };
            (
                rsx! { span { class: "text-sm text-fg", "{summary}" } },
                update_controls(update, version),
            )
        }
        Engine::Missing => (
            rsx! { span { class: "text-sm text-fg", {t("engine.missing")} } },
            install_controls(false),
        ),
        Engine::Installing {
            downloaded, total, ..
        } => (
            rsx! {
                div { class: "w-56",
                    ProgressBar { value: percent(downloaded, total), label: t("engine.preparing") }
                }
            },
            rsx! {},
        ),
        Engine::Failed { message } => (
            rsx! { span { class: "text-sm text-danger-text", "{message}" } },
            install_controls(true),
        ),
    };
    let note = match update() {
        Update::Idle => None,
        Update::Checking => Some(t("engine.checking")),
        Update::UpToDate => Some(t("engine.up_to_date")),
        Update::Available(v) => Some(t_args("engine.update_available", &[("version", &v)])),
        Update::Failed(m) => Some(m),
    };
    rsx! {
        Row { label: t("settings.about.engine"), help: t("settings.about.engine.help"), stack: true,
            div { class: "flex flex-wrap items-center gap-3",
                {summary}
                {controls}
                if let Some(n) = note {
                    span { class: "text-sm text-muted", role: "status", "{n}" }
                }
                if matches!(update(), Update::Available(_)) {
                    Button { icon: "download", onclick: move |_| engine::install(), {t("engine.update")} }
                }
            }
        }
    }
}

fn install_controls(retry: bool) -> Element {
    rsx! {
        Button {
            icon: "download",
            onclick: move |_| engine::install(),
            if retry { {t("engine.retry")} } else { {t("engine.install")} }
        }
        Button {
            variant: ButtonVariant::Secondary,
            icon: "folder-open",
            onclick: move |_| engine::pick_manual(),
            {t("engine.pick_manual")}
        }
    }
}

fn update_controls(mut update: Signal<Update>, version: String) -> Element {
    rsx! {
        Button {
            variant: ButtonVariant::Secondary,
            icon: "refresh-cw",
            loading: update() == Update::Checking,
            onclick: move |_| {
                update.set(Update::Checking);
                let known = Some(version.clone());
                spawn(async move {
                    update.set(match api::ytdlp_check_update(known).await {
                        Ok(c) if c.update_available => Update::Available(c.latest),
                        Ok(_) => Update::UpToDate,
                        Err(e) => Update::Failed(e.user_message()),
                    });
                });
            },
            {t("engine.check_update")}
        }
    }
}

#[component]
pub fn About() -> Element {
    #[cfg(not(ow_mobile))]
    let engine_row = rsx! { EngineRow {} };
    #[cfg(ow_mobile)]
    let engine_row = rsx! {};
    rsx! {
        SectionTitle { title: t("settings.section.about"), intro: t("settings.about.tagline"), icon: "info" }
        Card {
            Row { label: "OpenWave", help: t_args("settings.about.version", &[("version", &format!("{} · {}", release_version(), build_commit()))]),
                div { class: "flex flex-wrap items-center justify-end gap-3",
                    crate::features::update::UpdateControls {}
                    Button {
                        variant: ButtonVariant::Secondary,
                        icon: "external-link",
                        onclick: move |_| open_link(REPO_URL),
                        {t("settings.about.github")}
                    }
                }
            }
            {engine_row}
            Row { label: t("settings.about.licenses"), help: t("settings.about.licenses.help"),
                Button {
                    variant: ButtonVariant::Secondary,
                    icon: "external-link",
                    onclick: move |_| open_link(NOTICES_URL),
                    {t("settings.about.licenses.button")}
                }
            }
        }
        p { class: "mt-4 text-sm text-muted", {t("settings.about.tos_note")} }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comes_from_cargo() {
        assert_eq!(app_version(), env!("CARGO_PKG_VERSION"));
        assert!(!app_version().is_empty());
    }

    #[test]
    fn about_shows_release_version_and_commit() {
        assert!(!release_version().is_empty());
        assert!(!build_commit().is_empty());
    }

    #[test]
    fn links_are_https() {
        assert!(REPO_URL.starts_with("https://") && NOTICES_URL.starts_with(REPO_URL));
    }
}
