//! System clipboard: read a pasted link, write a share link.
//!
//! Desktop uses `arboard` and keeps the handle alive, because on X11 the clipboard text only lives
//! as long as its owning process. Mobile asks the webview's `navigator.clipboard`, which the
//! Android/iOS WebView implementations expose to the page; a failure is a normal result, never a
//! panic, because the dialog that calls this can ask the user to paste manually.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardError {
    /// There is no text on the clipboard.
    Empty,
    /// The clipboard could not be opened (another program holds it, or no access).
    Unavailable,
}

/// The clipboard text (capped to a sane length). Never panics; failures are values.
pub async fn read_text() -> Result<String, ClipboardError> {
    let text = imp::read_text().await?;
    if text.trim().is_empty() {
        return Err(ClipboardError::Empty);
    }
    Ok(text.chars().take(4096).collect())
}

/// Put `text` on the clipboard. Returns whether it worked.
pub async fn write_text(text: String) -> bool {
    imp::write_text(text).await
}

#[cfg(not(ow_mobile))]
mod imp {
    use super::ClipboardError;
    use std::sync::Mutex;

    /// Kept alive for the whole run: on Linux the clipboard text lives only as long as its owner.
    static BOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

    pub async fn read_text() -> Result<String, ClipboardError> {
        tokio::task::spawn_blocking(|| {
            let mut board = arboard::Clipboard::new().map_err(|_| ClipboardError::Unavailable)?;
            match board.get_text() {
                Ok(text) => Ok(text),
                Err(arboard::Error::ContentNotAvailable) => Err(ClipboardError::Empty),
                Err(_) => Err(ClipboardError::Unavailable),
            }
        })
        .await
        .map_err(|_| ClipboardError::Unavailable)?
    }

    pub async fn write_text(text: String) -> bool {
        tokio::task::spawn_blocking(move || {
            let mut board = BOARD.lock().unwrap_or_else(|e| e.into_inner());
            if board.is_none() {
                *board = arboard::Clipboard::new().ok();
            }
            board.as_mut().is_some_and(|b| b.set_text(text).is_ok())
        })
        .await
        .unwrap_or(false)
    }
}

#[cfg(all(ow_mobile, not(target_os = "android")))]
mod imp {
    use super::ClipboardError;
    use serde_json::Value;

    pub async fn read_text() -> Result<String, ClipboardError> {
        // `navigator.clipboard` needs a secure context; the mobile shells load the page from a local
        // origin, which qualifies. A denied permission or an unsupported engine arrives as `null`.
        let mut eval = dioxus::document::eval(
            "navigator.clipboard && navigator.clipboard.readText \
             ? navigator.clipboard.readText().then(function(t){dioxus.send(t)}) \
                 .catch(function(){dioxus.send(null)}) \
             : dioxus.send(null);",
        );
        match eval.recv::<Value>().await {
            Ok(Value::String(text)) => Ok(text),
            _ => Err(ClipboardError::Unavailable),
        }
    }

    pub async fn write_text(text: String) -> bool {
        let Ok(quoted) = serde_json::to_string(&text) else {
            return false;
        };
        let mut eval = dioxus::document::eval(&format!(
            "navigator.clipboard && navigator.clipboard.writeText \
             ? navigator.clipboard.writeText({quoted}) \
                 .then(function(){{dioxus.send(true)}}) \
                 .catch(function(){{dioxus.send(false)}}) \
             : dioxus.send(false);"
        ));
        eval.recv::<bool>().await.unwrap_or(false)
    }
}

/// Android: ClipboardManager through the JNI host (main-thread posted in Kotlin).
#[cfg(target_os = "android")]
mod imp {
    use super::ClipboardError;

    pub async fn read_text() -> Result<String, ClipboardError> {
        let Some(out) = crate::platform::android::request("clipboardRead", "{}").await else {
            return Err(ClipboardError::Unavailable);
        };
        let value: serde_json::Value =
            serde_json::from_str(&out).map_err(|_| ClipboardError::Unavailable)?;
        match value.get("text").and_then(serde_json::Value::as_str) {
            Some(text) if !text.trim().is_empty() => Ok(text.to_string()),
            Some(_) => Err(ClipboardError::Empty),
            None => Err(ClipboardError::Unavailable),
        }
    }

    pub async fn write_text(text: String) -> bool {
        crate::platform::android::call_platform("clipboardWrite", &text);
        true
    }
}
