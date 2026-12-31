//! Updates from GitHub releases: [`UpdateWatcher`] checks in the background, [`UpdateButton`]
//! appears in the title bar once a newer version is known, and [`UpdateControls`] shows the same
//! state in Settings > About with a manual check. On the installed Windows build the installer is
//! already downloaded: Update installs and restarts, and closing the app installs it silently.
//! Other builds open the release page.
//!
//! Desktop only: a mobile app is updated through its store, not by downloading a Windows setup, so
//! Android/iOS builds get empty controls (see `mobile_impl.rs`) and the settings card just does not
//! offer the button.

#[cfg(not(ow_mobile))]
mod desktop_impl;
#[cfg(not(ow_mobile))]
pub use desktop_impl::*;

#[cfg(ow_mobile)]
mod mobile_impl;
#[cfg(ow_mobile)]
pub use mobile_impl::*;
