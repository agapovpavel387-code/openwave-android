//! Reading text from the system clipboard (Rust side, so no webview permission prompt).
//! The text stays on this device; the dialog only looks at it for a playlist link.
//!
//! The actual platform call lives in `crate::platform::clipboard` (desktop `arboard`, mobile
//! `navigator.clipboard`); this module keeps the import dialog's small error type and entry point.

pub use crate::platform::clipboard::ClipboardError;

/// The clipboard text (capped to a sane length). Never panics; failures are values.
pub async fn read_text() -> Result<String, ClipboardError> {
    crate::platform::clipboard::read_text().await
}
