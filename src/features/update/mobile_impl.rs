//! Mobile: no self-update. Android and iOS ship through their stores, so the desktop updater (a
//! downloaded Windows setup, a relaunch, a release page) has no meaning here. The components keep
//! their names so the shell and the About card compile unchanged; they simply render nothing.

use dioxus::prelude::*;

/// Nothing to watch: the store updates the app.
#[component]
pub fn UpdateWatcher() -> Element {
    rsx! {}
}

/// No title-bar button on mobile (no title bar either).
#[component]
pub fn UpdateButton() -> Element {
    rsx! {}
}

/// The About card shows no update row on mobile. A store link can replace this later.
#[component]
pub fn UpdateControls() -> Element {
    rsx! {}
}

/// Called on shutdown by the shell; nothing to install.
pub fn install_on_exit() {}
