//! App shell: titlebar, sidebar, content frame, player-bar slot, shortcuts.
//!
//! `Shell` is the layout every route renders inside. Desktop gets the sidebar layout; mobile gets
//! the tab-bar layout from `mobile.rs`.

pub mod layout;
#[cfg(ow_mobile)]
pub mod mobile;
pub mod pages;
pub mod palette;
pub mod shortcut_list;
pub mod shortcuts;
pub mod sidebar;
pub mod slots;
pub mod titlebar;
pub mod window;

pub use layout::Shell;
