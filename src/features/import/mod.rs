//! The import experience: ONE dialog (`ImportDialog`, opened through `OPEN_IMPORT`) for Spotify,
//! YouTube / YouTube Music links and local files, plus drag-and-drop of audio files.

pub mod account;
mod brand;
mod clipboard;
mod dialog;
mod drop;
mod flow;
mod link_step;
mod result_steps;
mod save;
pub mod state;

pub use dialog::ImportDialog;
pub use drop::{handle_drag_over, handle_drop};

use dioxus::prelude::*;

/// Link delivered from outside the UI (Android share sheet / deep link): the import dialog opens
/// on the link step prefilled with it.
pub static PENDING_LINK: GlobalSignal<Option<String>> = Signal::global(|| None);
