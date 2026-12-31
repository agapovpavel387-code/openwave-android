//! Platform boundary for the mobile fork.
//!
//! Everything the app needs from the operating system that differs between a desktop window and a
//! mobile webview lives here behind one small, testable API:
//!
//! * [`paths`]  – where the user data lives (`%APPDATA%` on desktop, app-private storage on mobile)
//! * [`open`]   – hand a URL/extra link to the system browser
//! * [`file_dialog`] – native pick/save dialogs (desktop `rfd`; mobile needs a native bridge)
//! * [`clipboard`] – read text from the system clipboard
//!
//! Call sites never import `rfd`, `arboard` or `open` directly: those crates only exist in the
//! desktop dependency section of `Cargo.toml`, so a direct import would break the Android build.
//!
//! The `ow_mobile` cfg is set by `build.rs` for `target_os = "android" | "ios"`.

#[cfg(target_os = "android")]
pub mod android;
pub mod clipboard;
pub mod file_dialog;
pub mod open;
pub mod paths;

/// True when this build targets Android or iOS.
pub const IS_MOBILE: bool = cfg!(ow_mobile);
