//! Android/client side of the Desktop on-demand local-media server.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::crypto::{from_b64, open_json, seal_json, token_from_b64};
use super::protocol::{
    Envelope, MediaChunkRequest, MediaChunkResponse, MediaManifestRequest, MediaManifestResponse,
    MEDIA_CHUNK_MAX, MEDIA_SID, PROTOCOL_VERSION,
};
use super::state::SyncState;
use super::SyncError;

const PING_TIMEOUT: Duration = Duration::from_secs(4);
const CHUNK_TIMEOUT: Duration = Duration::from_secs(45);
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(15);

pub struct MediaClient {
    host: String,
    port: u16,
    token: [u8; 32],
    http: reqwest::Client,
    /// Base URL that worked last (LAN address or loopback tunnel fallback).
    base: std::sync::Mutex<Option<String>>,
}

/// Where to continue an interrupted PC-local download (`imports/<id>.part`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResumeState {
    pub offset: u64,
    pub total_size: u64,
    pub ext: String,
}

fn valid_ext(raw: &str) -> Option<String> {
    let ext = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    (!ext.is_empty() && crate::backend::media::LOCAL_EXTENSIONS.contains(&ext.as_str()))
        .then_some(ext)
}

impl MediaClient {
    pub fn new(host: &str, port: u16, token_b64: &str) -> Result<Self, SyncError> {
        let token = token_from_b64(token_b64).map_err(|_| SyncError::BadKey)?;
        if host.parse::<std::net::Ipv4Addr>().is_err() || port == 0 {
            return Err(SyncError::BadKey);
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Ok(Self {
            host: host.to_owned(),
            port,
            token,
            http,
            base: std::sync::Mutex::new(None),
        })
    }

    /// Build a client from the media endpoint stored by the last successful sync.
    pub fn from_state(state: &SyncState) -> Option<Self> {
        let info = state.media_server.as_ref()?;
        Self::new(&info.host, info.port, &info.token).ok()
    }

    fn urls(&self) -> Vec<String> {
        let primary = format!("http://{}:{}/media/v1", self.host, self.port);
        if self.host == "127.0.0.1" {
            vec![primary]
        } else {
            // Fallback works when the phone reaches the PC through an adb reverse tunnel; on a
            // normal LAN the first URL succeeds and the loopback one is never tried.
            vec![primary, format!("http://127.0.0.1:{}/media/v1", self.port)]
        }
    }

    async fn post_to(
        &self,
        base: &str,
        path: &str,
        purpose: &str,
        value: &Value,
        timeout: Duration,
    ) -> Result<Value, SyncError> {
        let (n, ct) = seal_json(&self.token, MEDIA_SID, purpose, value)?;
        let env = Envelope {
            v: PROTOCOL_VERSION,
            sid: MEDIA_SID.to_owned(),
            n,
            ct,
        };
        let url = format!("{base}/{path}");
        let mut last = SyncError::NoNetwork;
        for attempt in 0..2 {
            let resp = match self.http.post(&url).timeout(timeout).json(&env).send().await {
                Ok(r) => r,
                Err(e) => {
                    last = if e.is_timeout() {
                        SyncError::Timeout
                    } else {
                        SyncError::Network(e.without_url().to_string())
                    };
                    crate::logging::debug_data(
                        "media_client",
                        "http_attempt_failed",
                        json!({
                            "path": path,
                            "base": base,
                            "attempt": attempt + 1,
                            "error": last.key(),
                            "detail": last.detail(),
                        }),
                    );
                    continue;
                }
            };
            let status = resp.status();
            if !status.is_success() {
                let _body = resp.text().await.unwrap_or_default();
                last = match status.as_u16() {
                    401 | 403 => SyncError::Rejected,
                    404 => SyncError::Server(404),
                    code => SyncError::Server(code),
                };
                crate::logging::warn_data(
                    "media_client",
                    "http_status_error",
                    json!({
                        "path": path,
                        "base": base,
                        "status": status.as_u16(),
                        "error": last.key(),
                    }),
                );
                if status.is_client_error() {
                    return Err(last);
                }
                continue;
            }
            let env: Envelope = resp
                .json()
                .await
                .map_err(|e| SyncError::Network(e.without_url().to_string()))?;
            if env.v != PROTOCOL_VERSION || env.sid != MEDIA_SID {
                return Err(SyncError::Crypto);
            }
            return open_json(&self.token, MEDIA_SID, purpose, &env.n, &env.ct);
        }
        Err(last)
    }

    async fn post(&self, path: &str, purpose: &str, value: &Value, timeout: Duration) -> Result<Value, SyncError> {
        let cached = self
            .base
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(base) = cached {
            match self.post_to(&base, path, purpose, value, timeout).await {
                Ok(v) => return Ok(v),
                Err(e) if matches!(e, SyncError::Network(_) | SyncError::Timeout) => {
                    *self.base.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                }
                Err(e) => return Err(e),
            }
        }
        let mut last = SyncError::NoNetwork;
        for base in self.urls() {
            match self.post_to(&base, path, purpose, value, timeout).await {
                Ok(v) => {
                    *self.base.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                        Some(base);
                    return Ok(v);
                }
                Err(e) => {
                    let retry = matches!(e, SyncError::Network(_) | SyncError::Timeout);
                    last = e;
                    if !retry {
                        return Err(last);
                    }
                }
            }
        }
        Err(last)
    }

    pub async fn ping(&self) -> Result<(), SyncError> {
        let _ = self.post("ping", "media-ping", &json!({}), PING_TIMEOUT).await?;
        Ok(())
    }

    /// Fetch the full PC-local media manifest (encrypted, loopback/private peers only).
    /// The complete registry is returned; filtering by the phone's placeholders happens locally.
    pub async fn manifest(&self) -> Result<MediaManifestResponse, SyncError> {
        let req = serde_json::to_value(MediaManifestRequest::default())
            .map_err(|_| SyncError::DamagedPackage)?;
        let raw = self
            .post("manifest", "media-manifest", &req, MANIFEST_TIMEOUT)
            .await
            .map_err(|e| {
                crate::logging::warn_data(
                    "media_client",
                    "manifest_failed",
                    json!({ "error": e.key(), "detail": e.detail() }),
                );
                e
            })?;
        let response: MediaManifestResponse =
            serde_json::from_value(raw).map_err(|_| SyncError::DamagedPackage)?;
        let available = response.files.values().filter(|e| e.available).count();
        let total_bytes: u64 = response
            .files
            .values()
            .filter(|e| e.available)
            .map(|e| e.size)
            .sum();
        crate::logging::info_data(
            "media_client",
            "manifest_ok",
            json!({
                "files": response.files.len(),
                "available": available,
                "total_bytes": total_bytes,
            }),
        );
        Ok(response)
    }

    /// Download one PC-local track into `dest_dir` (`<id>.<ext>`), returning the final file path.
    /// A failed download removes its `.part` file (simple wrapper for tests/callers).
    pub async fn download(&self, track_id: &str, dest_dir: &Path) -> Result<PathBuf, SyncError> {
        let no_meta = |_: u64, _: &str| {};
        let no_progress = |_: u64, _: u64| {};
        let no_restart = |_: u64, _: &str| {};
        let result = self
            .download_resumable(
                track_id,
                dest_dir,
                None,
                None,
                &no_meta,
                &no_progress,
                &no_restart,
            )
            .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(dest_dir.join(format!("{track_id}.part"))).await;
        }
        result
    }

    /// Resumable download with cancellation and progress/meta/restart callbacks.
    ///
    /// - Resumes from `resume.offset` when `.part` has that exact length and the PC file still
    ///   matches (`size`/`ext`); if the file changed on the PC (size/extension mismatch or a
    ///   shorter file) it restarts once from offset 0 and reports `on_restart`.
    /// - Guards the old server's `offset >= size -> eof=true` behaviour: an empty `eof` response
    ///   is accepted as completion only when `offset == resp.size`, never for a short prefix.
    /// - Does not delete `.part` on error/cancel: the engine keeps it for pause/WaitingForPC and
    ///   cleans it on terminal errors or explicit cancel/wipe.
    #[allow(clippy::too_many_arguments)]
    pub async fn download_resumable(
        &self,
        track_id: &str,
        dest_dir: &Path,
        resume: Option<&ResumeState>,
        cancel: Option<&CancellationToken>,
        on_meta: &(dyn Fn(u64, &str) + Send + Sync),
        on_progress: &(dyn Fn(u64, u64) + Send + Sync),
        on_restart: &(dyn Fn(u64, &str) + Send + Sync),
    ) -> Result<PathBuf, SyncError> {
        if track_id.is_empty() || track_id.len() > 128 || track_id.contains(['/', '\\', ':']) {
            return Err(SyncError::DamagedPackage);
        }
        tokio::fs::create_dir_all(dest_dir)
            .await
            .map_err(|_| SyncError::Store)?;
        let cancelled = || cancel.is_some_and(CancellationToken::is_cancelled);
        let part = dest_dir.join(format!("{track_id}.part"));

        let (mut offset, mut expected_total, mut ext) = match resume {
            Some(r) => (
                r.offset,
                (r.total_size > 0).then_some(r.total_size),
                if r.ext.is_empty() {
                    None
                } else {
                    valid_ext(&r.ext)
                },
            ),
            None => (0, None, None),
        };
        crate::logging::info_data(
            "media_client",
            "download_start",
            json!({
                "id": track_id,
                "resume_offset": offset,
                "total_size": expected_total,
                "ext": ext,
            }),
        );
        if offset > 0 {
            let part_ok = tokio::fs::metadata(&part)
                .await
                .map(|m| m.is_file() && m.len() == offset)
                .unwrap_or(false);
            if !part_ok || expected_total.is_none() || ext.is_none() {
                // Without a recorded size/extension we cannot verify a prefix against a
                // changed PC file; start over (the first response persists fresh metadata).
                offset = 0;
                let _ = tokio::fs::remove_file(&part).await;
            }
        }

        let mut file: Option<tokio::fs::File> = None;
        let mut final_path: Option<PathBuf> = None;
        let mut restarts = 0u8;
        loop {
            if cancelled() {
                return Err(SyncError::Cancelled);
            }
            let req = MediaChunkRequest {
                id: track_id.to_owned(),
                offset,
                len: MEDIA_CHUNK_MAX as u32,
            };
            let value = serde_json::to_value(&req).map_err(|_| SyncError::DamagedPackage)?;
            let raw = self.post("chunk", "media-chunk", &value, CHUNK_TIMEOUT).await?;
            if cancelled() {
                return Err(SyncError::Cancelled);
            }
            let resp: MediaChunkResponse =
                serde_json::from_value(raw).map_err(|_| SyncError::DamagedPackage)?;
            let Some(new_ext) = valid_ext(&resp.ext) else {
                return Err(SyncError::DamagedPackage);
            };
            let size = resp.size;

            let changed = expected_total.is_some_and(|t| t != size)
                || ext.as_deref().is_some_and(|e| e != new_ext)
                || offset > size
                || (offset > 0 && expected_total.is_none());
            if changed {
                restarts += 1;
                crate::logging::warn_data(
                    "media_client",
                    "download_file_changed_restart",
                    json!({
                        "id": track_id,
                        "offset": offset,
                        "reported_size": size,
                        "expected_size": expected_total,
                        "restarts": restarts,
                    }),
                );
                if restarts > 1 {
                    return Err(SyncError::Io("file changed during download".into()));
                }
                if let Some(f) = file.take() {
                    drop(f);
                }
                let _ = tokio::fs::remove_file(&part).await;
                offset = 0;
                expected_total = (size > 0).then_some(size);
                ext = Some(new_ext.clone());
                final_path = Some(dest_dir.join(format!("{track_id}.{new_ext}")));
                on_meta(size, &new_ext);
                on_restart(size, &new_ext);
                continue;
            }

            if file.is_none() {
                if size == 0 {
                    return Err(SyncError::DamagedPackage);
                }
                let f = if offset > 0 {
                    tokio::fs::OpenOptions::new()
                        .append(true)
                        .open(&part)
                        .await
                        .map_err(|_| SyncError::Store)?
                } else {
                    tokio::fs::File::create(&part)
                        .await
                        .map_err(|_| SyncError::Store)?
                };
                file = Some(f);
                final_path = Some(dest_dir.join(format!("{track_id}.{new_ext}")));
                ext = Some(new_ext.clone());
                expected_total = Some(size);
                on_meta(size, &new_ext);
            }

            if resp.data.is_empty() {
                if resp.eof && size > 0 && offset == size && expected_total == Some(size) {
                    if cancelled() {
                        return Err(SyncError::Cancelled);
                    }
                    break;
                }
                // Never accept an empty eof for a short/stale prefix (old server behaviour).
                return Err(SyncError::DamagedPackage);
            }
            let bytes = from_b64(&resp.data)?;
            if bytes.is_empty() || bytes.len() > MEDIA_CHUNK_MAX {
                return Err(SyncError::DamagedPackage);
            }
            if cancelled() {
                return Err(SyncError::Cancelled);
            }
            {
                use tokio::io::AsyncWriteExt;
                let f = file.as_mut().expect("file opened");
                f.write_all(&bytes).await.map_err(|_| SyncError::Store)?;
            }
            offset += bytes.len() as u64;
            if offset > size {
                return Err(SyncError::DamagedPackage);
            }
            on_progress(offset, size);
            if resp.eof {
                if offset != size {
                    return Err(SyncError::DamagedPackage);
                }
                break;
            }
        }

        if cancelled() {
            return Err(SyncError::Cancelled);
        }
        let mut f = file.ok_or(SyncError::DamagedPackage)?;
        {
            use tokio::io::AsyncWriteExt;
            f.flush().await.map_err(|_| SyncError::Store)?;
        }
        let _ = f.sync_all().await;
        drop(f);
        let final_path = final_path.ok_or(SyncError::DamagedPackage)?;
        if let Some(expected) = expected_total {
            let len = tokio::fs::metadata(&part)
                .await
                .map(|m| m.len())
                .unwrap_or(0);
            if len != expected {
                return Err(SyncError::DamagedPackage);
            }
        }
        tokio::fs::rename(&part, &final_path)
            .await
            .map_err(|_| SyncError::Store)?;
        crate::logging::info_data(
            "media_client",
            "download_complete",
            json!({
                "id": track_id,
                "bytes": expected_total.unwrap_or(offset),
            }),
        );
        Ok(final_path)
    }
}

/// True when the last sync stored a Desktop media endpoint on this device.
pub fn has_saved_server(state: &SyncState) -> bool {
    state.media_server.is_some()
}
