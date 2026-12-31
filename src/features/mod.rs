//! One module per screen. The shell owns `shell`; other milestones add theirs here.

pub mod album;
pub mod artist;
/// Desktop-only: Discord reads the local IPC socket of the desktop client.
#[cfg(not(ow_mobile))]
pub mod discord;
pub mod downloads;
pub mod home;
pub mod import;
pub mod library;
pub mod listen;
pub mod onboarding;
pub mod player;
pub mod remote;
pub mod search;
pub mod settings;
pub mod share;
pub mod shell;
pub mod stats;
pub mod store_health;
pub mod pc_downloads;
pub mod pc_downloads_ui;
pub mod sync;
pub mod tracks;
pub mod wave;
/// Desktop-only: installs a Windows setup / opens the release page. App stores update a mobile app.
pub mod update;
