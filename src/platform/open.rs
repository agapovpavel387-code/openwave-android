//! Handing a URL to the system browser / mail client, and opening a folder in the file manager.
//!
//! Desktop uses the `open` crate (`ShellExecute`, `xdg-open`, `open`). A mobile webview has no such
//! escape hatch in Rust, so we ask the page: `window.open` is normally routed to the system browser
//! by the Android WebView / WKWebView. When the native shell later adds an intent bridge, this is
//! the single place to call it instead.

/// Open `url` in the system browser. Best effort: failures are ignored on purpose (the caller is
/// usually a "learn more" button, and there is nothing sensible to show when a browser is absent).
pub fn open_url(url: &str) {
    imp::open_url(url);
}

/// Open a local folder in the file manager. Desktop only; on mobile the private app folder is not
/// browsable, so this is a no-op there.
pub fn open_folder(path: &std::path::Path) {
    imp::open_folder(path);
}

#[cfg(not(ow_mobile))]
mod imp {
    pub fn open_url(url: &str) {
        let _ = open::that(url);
    }

    pub fn open_folder(path: &std::path::Path) {
        let _ = open::that(path);
    }
}

#[cfg(all(ow_mobile, not(target_os = "android")))]
mod imp {
    pub fn open_url(url: &str) {
        // JSON-encode so quotes and backslashes in the URL cannot break out of the JS string.
        let Ok(quoted) = serde_json::to_string(url) else {
            return;
        };
        let _ = dioxus::document::eval(&format!("window.open({quoted}, '_blank');"));
    }

    pub fn open_folder(_path: &std::path::Path) {}
}

/// Android: system browser via `Intent.ACTION_VIEW` in the Kotlin host.
#[cfg(target_os = "android")]
mod imp {
    pub fn open_url(url: &str) {
        crate::platform::android::call_platform("openUrl", url);
    }

    pub fn open_folder(_path: &std::path::Path) {}
}
