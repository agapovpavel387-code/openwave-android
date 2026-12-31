//! Native pick/save dialogs, behind one platform-neutral API.
//!
//! Desktop wraps `rfd::AsyncFileDialog`. Android uses the Storage Access Framework through the JNI
//! host bridge (`MainActivity` + `OpenWaveHost.platformCall`): picked documents are copied into the
//! app's private storage so the rest of OpenWave (lofty, local playback, backup import) receives
//! plain filesystem paths; saving writes a temporary file that Kotlin copies to the chosen document.

use std::path::PathBuf;

/// A dialog filter: display name plus file extensions *without* the dot (`&["json"]`).
#[derive(Clone, Copy)]
pub struct Filter<'a>(pub &'a str, pub &'a [&'a str]);

/// One file, `None` when the user cancels.
pub async fn pick_file(title: &str, filters: &[Filter<'_>]) -> Option<PathBuf> {
    imp::pick_file(title, filters).await
}

/// Several files at once, `None` when the user cancels.
pub async fn pick_files(title: &str, filters: &[Filter<'_>]) -> Option<Vec<PathBuf>> {
    imp::pick_files(title, filters).await
}

/// A folder, `None` when the user cancels.
pub async fn pick_folder(title: &str) -> Option<PathBuf> {
    imp::pick_folder(title).await
}

/// "Save as:", `None` when the user cancels.
///
/// Kept for callers that need a file path (`save_bytes` covers writing data directly).
#[allow(dead_code)]
pub async fn save_file(title: &str, file_name: &str, filters: &[Filter<'_>]) -> Option<PathBuf> {
    imp::save_file(title, file_name, filters).await
}

/// Save already-built bytes through the platform save dialog. Returns whether the user saved.
pub async fn save_bytes(
    title: &str,
    file_name: &str,
    filters: &[Filter<'_>],
    bytes: &[u8],
) -> bool {
    imp::save_bytes(title, file_name, filters, bytes).await
}

#[cfg(not(ow_mobile))]
mod imp {
    use super::Filter;
    use std::path::PathBuf;

    pub async fn pick_file(title: &str, filters: &[Filter<'_>]) -> Option<PathBuf> {
        let dialog = with_filters(rfd::AsyncFileDialog::new().set_title(title), filters);
        dialog.pick_file().await.map(|f| f.path().to_path_buf())
    }

    pub async fn pick_files(title: &str, filters: &[Filter<'_>]) -> Option<Vec<PathBuf>> {
        let dialog = with_filters(rfd::AsyncFileDialog::new().set_title(title), filters);
        dialog
            .pick_files()
            .await
            .map(|files| files.into_iter().map(|f| f.path().to_path_buf()).collect())
    }

    pub async fn pick_folder(title: &str) -> Option<PathBuf> {
        let dialog = rfd::AsyncFileDialog::new().set_title(title);
        dialog.pick_folder().await.map(|f| f.path().to_path_buf())
    }

    pub async fn save_file(
        title: &str,
        file_name: &str,
        filters: &[Filter<'_>],
    ) -> Option<PathBuf> {
        let dialog = with_filters(rfd::AsyncFileDialog::new().set_title(title), filters);
        let dialog = dialog.set_file_name(file_name);
        dialog.save_file().await.map(|f| f.path().to_path_buf())
    }

    pub async fn save_bytes(
        title: &str,
        file_name: &str,
        filters: &[Filter<'_>],
        bytes: &[u8],
    ) -> bool {
        let Some(path) = save_file(title, file_name, filters).await else {
            return false;
        };
        tokio::fs::write(path, bytes).await.is_ok()
    }

    fn with_filters<'a>(
        mut dialog: rfd::AsyncFileDialog,
        filters: &[Filter<'a>],
    ) -> rfd::AsyncFileDialog {
        for Filter(name, extensions) in filters {
            dialog = dialog.add_filter(*name, *extensions);
        }
        dialog
    }
}

/// Other mobile targets (iOS): the storage picker is not bridged yet.
#[cfg(all(ow_mobile, not(target_os = "android")))]
mod imp {
    use super::Filter;
    use std::path::PathBuf;

    pub async fn pick_file(title: &str, filters: &[Filter<'_>]) -> Option<PathBuf> {
        unavailable(title, filters);
        None
    }

    pub async fn pick_files(title: &str, filters: &[Filter<'_>]) -> Option<Vec<PathBuf>> {
        unavailable(title, filters);
        None
    }

    pub async fn pick_folder(title: &str) -> Option<PathBuf> {
        unavailable(title, &[]);
        None
    }

    pub async fn save_file(
        title: &str,
        _file_name: &str,
        filters: &[Filter<'_>],
    ) -> Option<PathBuf> {
        unavailable(title, filters);
        None
    }

    pub async fn save_bytes(
        title: &str,
        _file_name: &str,
        filters: &[Filter<'_>],
        _bytes: &[u8],
    ) -> bool {
        unavailable(title, filters);
        false
    }

    fn unavailable(title: &str, filters: &[Filter<'_>]) {
        let names: Vec<&str> = filters.iter().map(|Filter(name, _)| *name).collect();
        eprintln!(
            "file dialog '{title}' ({names:?}) is not bridged on mobile yet; \
             the native picker has to be added in the platform shell"
        );
    }
}

/// Android: Storage Access Framework through the JNI host bridge.
#[cfg(target_os = "android")]
mod imp {
    use super::Filter;
    use serde_json::json;
    use std::path::PathBuf;

    fn mime_for_ext(ext: &str) -> &'static str {
        match ext.to_ascii_lowercase().as_str() {
            "mp3" => "audio/mpeg",
            "flac" => "audio/flac",
            "wav" | "wave" => "audio/wav",
            "ogg" | "oga" | "opus" => "audio/ogg",
            "m4a" | "m4b" | "mp4" | "aac" | "alac" => "audio/mp4",
            "aiff" | "aif" => "audio/aiff",
            "wma" => "audio/x-ms-wma",
            "mka" => "audio/x-matroska",
            "json" => "application/json",
            "css" => "text/css",
            "txt" => "text/plain",
            "jpg" | "jpeg" | "png" | "webp" => "image/*",
            _ => "*/*",
        }
    }

    fn push_mime(out: &mut Vec<String>, mime: &str) {
        if !out.iter().any(|existing| existing == mime) {
            out.push(mime.to_string());
        }
    }

    fn mime_types(filters: &[Filter<'_>]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let (mut audio, mut json, mut css) = (false, false, false);
        for Filter(_, extensions) in filters {
            for ext in extensions.iter() {
                let mime = mime_for_ext(ext);
                audio |= mime.starts_with("audio/");
                json |= mime == "application/json";
                css |= mime == "text/css";
                push_mime(&mut out, mime);
            }
        }
        // Providers label files with many variants (`audio/x-wav`, `text/plain` for JSON on some
        // storage backends); a specific list would grey those files out in the picker.
        if audio {
            push_mime(&mut out, "audio/*");
        }
        if json {
            push_mime(&mut out, "text/plain");
        }
        if css {
            push_mime(&mut out, "text/css");
            push_mime(&mut out, "text/plain");
        }
        if out.is_empty() {
            push_mime(&mut out, "*/*");
        }
        out
    }

    async fn pick(title: &str, mode: &str, filters: &[Filter<'_>]) -> Vec<PathBuf> {
        let payload = json!({
            "mode": mode,
            "mimeTypes": mime_types(filters),
            "title": title,
        })
        .to_string();
        let Some(out) = crate::platform::android::request("pickFile", &payload).await else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<String>>(&out)
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .collect()
    }

    pub async fn pick_file(title: &str, filters: &[Filter<'_>]) -> Option<PathBuf> {
        pick(title, "file", filters).await.into_iter().next()
    }

    pub async fn pick_files(title: &str, filters: &[Filter<'_>]) -> Option<Vec<PathBuf>> {
        let files = pick(title, "files", filters).await;
        (!files.is_empty()).then_some(files)
    }

    pub async fn pick_folder(title: &str) -> Option<PathBuf> {
        eprintln!("openwave android: folder picker '{title}' is not bridged; choose files instead");
        None
    }

    pub async fn save_file(
        _title: &str,
        _file_name: &str,
        _filters: &[Filter<'_>],
    ) -> Option<PathBuf> {
        None
    }

    pub async fn save_bytes(
        _title: &str,
        file_name: &str,
        filters: &[Filter<'_>],
        bytes: &[u8],
    ) -> bool {
        let dir = crate::platform::paths::data_dir().join("export-tmp");
        if let Err(e) = tokio::fs::create_dir_all(&dir).await {
            eprintln!("openwave android: export-tmp dir failed: {e}");
            return false;
        }
        let token = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let safe_name = file_name.replace('/', "_").replace('\\', "_");
        let tmp = dir.join(format!("{token}-{safe_name}"));
        if let Err(e) = tokio::fs::write(&tmp, bytes).await {
            eprintln!("openwave android: export temp write failed: {e}");
            return false;
        }
        let mime = mime_types(filters)
            .into_iter()
            .next()
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let payload = json!({
            "mime": mime,
            "name": file_name,
            "source": tmp.to_string_lossy(),
        })
        .to_string();
        let ok = crate::platform::android::request("saveFile", &payload)
            .await
            .map(|out| out == "true")
            .unwrap_or(false);
        if !ok {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        ok
    }
}
