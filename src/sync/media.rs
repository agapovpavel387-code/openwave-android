//! Desktop-side on-demand local-media server.
//!
//! Runs for the lifetime of the Desktop app on a fixed port and serves audio files from the
//! user's `local-files.json` registry to the paired Android device. Requests and responses are
//! encrypted with AES-256-GCM using a key derived from the media token that travelled only inside
//! the encrypted sync package (never in clear over the network). Chunks are read on demand, so
//! the phone downloads only the PC-local tracks it actually wants to keep.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::crypto::{b64, open_json, seal_json};
use super::protocol::{
    Envelope, MediaChunkRequest, MediaChunkResponse, MediaManifestEntry, MediaManifestRequest,
    MediaManifestResponse, MEDIA_CHUNK_MAX, MEDIA_PORT, MEDIA_SID, PROTOCOL_VERSION,
};
use super::state::SyncState;
use super::SyncError;

struct Shared {
    data_dir: PathBuf,
    token: [u8; 32],
    networks: Vec<crate::backend::remote::Network>,
}

pub struct MediaHost {
    pub port: u16,
    cancel: CancellationToken,
}

impl Drop for MediaHost {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn err(status: StatusCode, code: &'static str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": code })))
}

fn allowed_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            crate::backend::media::LOCAL_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
        })
}

fn registry(data_dir: &Path) -> HashMap<String, String> {
    std::fs::read(data_dir.join("local-files.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn peer_allowed(networks: &[crate::backend::remote::Network], addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(ip) if ip.is_loopback() => true,
        IpAddr::V4(ip) if ip.is_private() => networks.iter().any(|n| n.accepts(ip)),
        _ => false,
    }
}

fn open_envelope(
    shared: &Shared,
    addr: &SocketAddr,
    purpose: &str,
    env: &Envelope,
) -> Result<Value, (StatusCode, Json<Value>)> {
    if !peer_allowed(&shared.networks, addr.ip()) {
        crate::logging::warn_data(
            "media",
            "peer_denied",
            json!({ "peer": addr.to_string(), "purpose": purpose }),
        );
        return Err(err(StatusCode::FORBIDDEN, "forbidden"));
    }
    if env.v != PROTOCOL_VERSION || env.sid != MEDIA_SID {
        crate::logging::warn_data(
            "media",
            "envelope_rejected",
            json!({ "peer": addr.to_string(), "purpose": purpose, "version": env.v }),
        );
        return Err(err(StatusCode::FORBIDDEN, "crypto"));
    }
    open_json(&shared.token, MEDIA_SID, purpose, &env.n, &env.ct).map_err(|_| {
        crate::logging::warn_data(
            "media",
            "crypto_rejected",
            json!({ "peer": addr.to_string(), "purpose": purpose }),
        );
        err(StatusCode::FORBIDDEN, "crypto")
    })
}

fn wrap(shared: &Shared, purpose: &str, value: &Value) -> Result<Json<Envelope>, (StatusCode, Json<Value>)> {
    let (n, ct) = seal_json(&shared.token, MEDIA_SID, purpose, value)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "crypto"))?;
    Ok(Json(Envelope {
        v: PROTOCOL_VERSION,
        sid: MEDIA_SID.to_owned(),
        n,
        ct,
    }))
}

async fn ping_handler(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(env): Json<Envelope>,
) -> Result<Json<Envelope>, (StatusCode, Json<Value>)> {
    let _: Value = open_envelope(&shared, &addr, "media-ping", &env)?;
    wrap(&shared, "media-ping", &json!({ "ok": true }))
}

/// Describe one registered local file without reading its bytes: size, extension, availability
/// and modification time. Missing files stay in the manifest with `available: false` so the
/// phone can explain why a placeholder cannot be downloaded.
fn manifest_entry(raw: &str) -> MediaManifestEntry {
    fn unavailable(ext: String) -> MediaManifestEntry {
        MediaManifestEntry {
            size: 0,
            ext,
            available: false,
            mtime_ms: 0,
        }
    }
    let path = PathBuf::from(raw);
    if !allowed_extension(&path) {
        return unavailable(String::new());
    }
    let raw_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let Ok(canonical) = std::fs::canonicalize(&path) else {
        return unavailable(raw_ext);
    };
    if !allowed_extension(&canonical) {
        return unavailable(raw_ext);
    }
    let Ok(meta) = std::fs::metadata(&canonical) else {
        return unavailable(raw_ext);
    };
    if !meta.is_file() {
        return unavailable(raw_ext);
    }
    let ext = canonical
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .unwrap_or(raw_ext);
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    MediaManifestEntry {
        size: meta.len(),
        ext,
        available: true,
        mtime_ms,
    }
}

async fn manifest_handler(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(env): Json<Envelope>,
) -> Result<Json<Envelope>, (StatusCode, Json<Value>)> {
    let value = open_envelope(&shared, &addr, "media-manifest", &env)?;
    let _: MediaManifestRequest = serde_json::from_value(value)
        .map_err(|_| err(StatusCode::BAD_REQUEST, "bad_request"))?;
    let data_dir = shared.data_dir.clone();
    let manifest = tokio::task::spawn_blocking(move || MediaManifestResponse {
        files: registry(&data_dir)
            .into_iter()
            .filter(|(id, _)| !id.is_empty() && id.len() <= 128)
            .map(|(id, raw)| (id, manifest_entry(&raw)))
            .collect(),
    })
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "io"))?;
    let value =
        serde_json::to_value(&manifest).map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "crypto"))?;
    let available = manifest.files.values().filter(|e| e.available).count();
    let total_bytes: u64 = manifest
        .files
        .values()
        .filter(|e| e.available)
        .map(|e| e.size)
        .sum();
    crate::logging::info_data(
        "media",
        "manifest_served",
        json!({
            "peer": addr.to_string(),
            "files": manifest.files.len(),
            "available": available,
            "total_bytes": total_bytes,
        }),
    );
    wrap(&shared, "media-manifest", &value)
}

async fn chunk_handler(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(env): Json<Envelope>,
) -> Result<Json<Envelope>, (StatusCode, Json<Value>)> {
    let value = open_envelope(&shared, &addr, "media-chunk", &env)?;
    let req: MediaChunkRequest =
        serde_json::from_value(value).map_err(|_| err(StatusCode::BAD_REQUEST, "bad_request"))?;
    if req.id.is_empty() || req.id.len() > 128 {
        return Err(err(StatusCode::BAD_REQUEST, "bad_request"));
    }
    let data_dir = shared.data_dir.clone();
    let id = req.id.clone();
    let offset = req.offset;
    let len = req.len.clamp(1, MEDIA_CHUNK_MAX as u32) as usize;
    let read = tokio::task::spawn_blocking(move || -> Result<Option<MediaChunkResponse>, ()> {
        let map = registry(&data_dir);
        let Some(raw) = map.get(&id) else {
            crate::logging::warn_data(
                "media",
                "chunk_not_found",
                json!({ "id": id, "offset": offset }),
            );
            return Ok(None);
        };
        let path = PathBuf::from(raw);
        if !allowed_extension(&path) {
            return Ok(None);
        }
        let canonical = std::fs::canonicalize(&path).map_err(|_| ())?;
        if !allowed_extension(&canonical) {
            return Ok(None);
        }
        let mut file = std::fs::File::open(&canonical).map_err(|_| ())?;
        let meta = file.metadata().map_err(|_| ())?;
        if !meta.is_file() {
            return Ok(None);
        }
        let size = meta.len();
        let ext = canonical
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp3")
            .to_ascii_lowercase();
        if offset >= size {
            return Ok(Some(MediaChunkResponse {
                data: String::new(),
                size,
                eof: true,
                ext,
            }));
        }
        file.seek(SeekFrom::Start(offset)).map_err(|_| ())?;
        let want = (size - offset).min(len as u64) as usize;
        let mut buf = vec![0u8; want];
        file.read_exact(&mut buf).map_err(|_| ())?;
        let eof = offset + buf.len() as u64 >= size;
        Ok(Some(MediaChunkResponse {
            data: b64(&buf),
            size,
            eof,
            ext,
        }))
    })
    .await
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "io"))?;

    let Some(resp) = read.map_err(|_| err(StatusCode::NOT_FOUND, "not_found"))? else {
        return Err(err(StatusCode::NOT_FOUND, "not_found"));
    };
    crate::logging::debug_data(
        "media",
        "chunk_served",
        json!({
            "peer": addr.to_string(),
            "id": req.id,
            "offset": req.offset,
            "requested_len": req.len,
            "size": resp.size,
            "eof": resp.eof,
            "bytes": resp.data.len(),
        }),
    );
    let value = serde_json::to_value(&resp).map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "crypto"))?;
    wrap(&shared, "media-chunk", &value)
}

/// Start the media server on `port` (0 = ephemeral, used by tests). `cancel` is cancelled on
/// drop of the returned host or when the token expires.
pub async fn start_on(data_dir: PathBuf, port: u16) -> Result<MediaHost, SyncError> {
    let mut state = SyncState::load(&data_dir);
    let token = state.ensure_media_token(&data_dir)?;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        .await
        .map_err(|e| SyncError::Io(e.to_string()))?;
    let bound_port = listener
        .local_addr()
        .map_err(|e| SyncError::Io(e.to_string()))?
        .port();
    let cancel = CancellationToken::new();
    let shared = Arc::new(Shared {
        data_dir,
        token,
        networks: crate::backend::remote::networks(),
    });
    let router = Router::new()
        .route("/media/v1/ping", post(ping_handler))
        .route("/media/v1/manifest", post(manifest_handler))
        .route("/media/v1/chunk", post(chunk_handler))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(shared);
    let cancel_serve = cancel.clone();
    tokio::spawn(async move {
        let served = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(cancel_serve.cancelled_owned())
        .await;
        if let Err(e) = served {
            eprintln!("media server stopped: {e}");
        }
    });
    Ok(MediaHost {
        port: bound_port,
        cancel,
    })
}

/// Start the persistent Desktop media server (fixed port) on a background thread.
pub fn start_global(data_dir: PathBuf) {
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("openwave-media")
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("media server runtime failed: {e}");
                return;
            }
        };
        rt.block_on(async move {
            let bind_port = crate::sync::env_port("OPENWAVE_MEDIA_BIND_PORT").unwrap_or(MEDIA_PORT);
            let public_port =
                crate::sync::env_port("OPENWAVE_MEDIA_PUBLIC_PORT").unwrap_or(MEDIA_PORT);
            match start_on(data_dir, bind_port).await {
                Ok(host) => {
                    crate::logging::info_data(
                        "media",
                        "server_started",
                        json!({ "port": host.port, "public_port": public_port }),
                    );
                    // Keep the runtime (and the server task) alive for the app's lifetime.
                    std::future::pending::<()>().await;
                }
                Err(e) => {
                    eprintln!("media server not started: {e}");
                    crate::logging::error_data(
                        "media",
                        "server_not_started",
                        json!({ "port": bind_port, "error": e.key(), "detail": e.detail() }),
                    );
                }
            }
        });
    });
}

/// Used by tests and the sync host to verify that a file exists and is safe to serve.
pub fn local_file_available(data_dir: &Path, id: &str) -> bool {
    registry(data_dir)
        .get(id)
        .map(PathBuf::from)
        .filter(|p| allowed_extension(p))
        .and_then(|p| std::fs::canonicalize(p).ok())
        .is_some_and(|p| allowed_extension(&p) && p.metadata().is_ok_and(|m| m.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::media_client::MediaClient;

    #[tokio::test]
    async fn serves_chunks_only_to_authorized_peers() {
        let dir = std::env::temp_dir().join(format!("ow-media-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("song.mp3");
        let bytes: Vec<u8> = (0..(MEDIA_CHUNK_MAX + 1234)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&audio, &bytes).unwrap();
        let map = serde_json::json!({ "local-test": audio.to_string_lossy() });
        std::fs::write(dir.join("local-files.json"), serde_json::to_vec(&map).unwrap()).unwrap();
        let host = start_on(dir.clone(), 0).await.unwrap();
        let state = SyncState::load(&dir);
        let token = state.media_token.clone().unwrap();
        let client = MediaClient::new("127.0.0.1", host.port, &token).unwrap();
        client.ping().await.unwrap();
        let out_dir = dir.join("out");
        let path = client.download("local-test", &out_dir).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("mp3"));
        assert_eq!(
            client.download("local-missing", &out_dir).await.unwrap_err().key(),
            "sync.error.server"
        );
        // A wrong token is rejected before any data is returned.
        let bad = MediaClient::new(
            "127.0.0.1",
            host.port,
            &super::super::crypto::b64url(&[7u8; 32]),
        )
        .unwrap();
        assert!(bad.ping().await.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn manifest_reports_available_and_missing_files_under_encryption() {
        let dir = std::env::temp_dir().join(format!("ow-media-manifest-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("song.mp3");
        let bytes = vec![7u8; 5000];
        std::fs::write(&audio, &bytes).unwrap();
        let bad = dir.join("notes.exe");
        std::fs::write(&bad, b"not audio").unwrap();
        let mut map = serde_json::Map::new();
        map.insert("local-test".into(), audio.to_string_lossy().into_owned().into());
        map.insert(
            "local-missing".into(),
            dir.join("gone.mp3").to_string_lossy().into_owned().into(),
        );
        map.insert("local-bad".into(), bad.to_string_lossy().into_owned().into());
        // Large registries must work with the tiny (id-less) manifest request.
        for i in 0..1200 {
            map.insert(
                format!("local-miss-{i:04}"),
                dir.join(format!("gone-{i}.mp3"))
                    .to_string_lossy()
                    .into_owned()
                    .into(),
            );
        }
        std::fs::write(
            dir.join("local-files.json"),
            serde_json::to_vec(&serde_json::Value::Object(map)).unwrap(),
        )
        .unwrap();

        let host = start_on(dir.clone(), 0).await.unwrap();
        let state = SyncState::load(&dir);
        let token = state.media_token.clone().unwrap();
        let client = MediaClient::new("127.0.0.1", host.port, &token).unwrap();
        let manifest = client.manifest().await.unwrap();
        assert_eq!(manifest.files.len(), 1203);

        let ok = &manifest.files["local-test"];
        assert!(ok.available);
        assert_eq!(ok.size, bytes.len() as u64);
        assert_eq!(ok.ext, "mp3");
        assert!(ok.mtime_ms > 0);

        let missing = &manifest.files["local-missing"];
        assert!(!missing.available);
        assert_eq!(missing.size, 0);
        assert_eq!(missing.ext, "mp3");

        let wrong_ext = &manifest.files["local-bad"];
        assert!(!wrong_ext.available);
        assert_eq!(wrong_ext.size, 0);
        assert_eq!(wrong_ext.ext, "");

        // Wrong key is rejected before the manifest is returned.
        let bad_client = MediaClient::new(
            "127.0.0.1",
            host.port,
            &super::super::crypto::b64url(&[7u8; 32]),
        )
        .unwrap();
        assert!(bad_client.manifest().await.is_err());

        // Peer check is shared with the other media endpoints: loopback/private only.
        let nets = crate::backend::remote::networks();
        assert!(peer_allowed(&nets, IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!peer_allowed(&nets, IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn resumable_download_continues_from_part_and_guards_stale_prefix() {
        use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
        use crate::sync::media_client::ResumeState;
        use tokio_util::sync::CancellationToken;

        let dir = std::env::temp_dir().join(format!("ow-media-resume-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("song.mp3");
        let bytes: Vec<u8> = (0..(2 * MEDIA_CHUNK_MAX + 1234))
            .map(|i| (i % 251) as u8)
            .collect();
        std::fs::write(&audio, &bytes).unwrap();
        let map = serde_json::json!({ "local-resume": audio.to_string_lossy() });
        std::fs::write(dir.join("local-files.json"), serde_json::to_vec(&map).unwrap()).unwrap();
        let host = start_on(dir.clone(), 0).await.unwrap();
        let state = SyncState::load(&dir);
        let total = bytes.len() as u64;
        let client = MediaClient::new("127.0.0.1", host.port, &state.media_token.unwrap()).unwrap();

        // 1. Continue from a verified .part prefix: the first progress callback must be past
        // the initial offset (2 chunks) rather than one chunk from a silent restart.
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(
            out.join("local-resume.part"),
            &bytes[..MEDIA_CHUNK_MAX],
        )
        .unwrap();
        let restarts = AtomicUsize::new(0);
        let first_progress = AtomicU64::new(0);
        let calls = AtomicUsize::new(0);
        let meta_size = AtomicU64::new(0);
        let on_meta = |size: u64, ext: &str| {
            assert_eq!(ext, "mp3");
            meta_size.store(size, Ordering::SeqCst);
        };
        let on_progress = |done: u64, _total: u64| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                first_progress.store(done, Ordering::SeqCst);
            }
        };
        let on_restart = |_size: u64, _ext: &str| {
            restarts.fetch_add(1, Ordering::SeqCst);
        };
        let resume = ResumeState {
            offset: MEDIA_CHUNK_MAX as u64,
            total_size: total,
            ext: "mp3".into(),
        };
        let path = client
            .download_resumable(
                "local-resume",
                &out,
                Some(&resume),
                None,
                &on_meta,
                &on_progress,
                &on_restart,
            )
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(restarts.load(Ordering::SeqCst), 0);
        assert_eq!(meta_size.load(Ordering::SeqCst), total);
        assert!(
            first_progress.load(Ordering::SeqCst) > MEDIA_CHUNK_MAX as u64,
            "download must resume from the .part offset, not restart silently"
        );
        assert!(!out.join("local-resume.part").exists());

        // 2. A stale .part longer than the current PC file triggers the old server's
        // `offset >= size -> eof=true` response. The client must restart from 0 and never
        // finalize the oversized/truncated prefix as a successful download.
        let out2 = dir.join("out2");
        std::fs::create_dir_all(&out2).unwrap();
        let stale = total + 500;
        std::fs::write(out2.join("local-resume.part"), vec![9u8; stale as usize]).unwrap();
        let restarts2 = AtomicUsize::new(0);
        let meta2 = AtomicU64::new(0);
        let on_meta2 = |size: u64, ext: &str| {
            assert_eq!(ext, "mp3");
            meta2.store(size, Ordering::SeqCst);
        };
        let no_progress = |_: u64, _: u64| {};
        let on_restart2 = |size: u64, ext: &str| {
            assert_eq!(size, total);
            assert_eq!(ext, "mp3");
            restarts2.fetch_add(1, Ordering::SeqCst);
        };
        let stale_resume = ResumeState {
            offset: stale,
            total_size: stale,
            ext: "mp3".into(),
        };
        let path2 = client
            .download_resumable(
                "local-resume",
                &out2,
                Some(&stale_resume),
                None,
                &on_meta2,
                &no_progress,
                &on_restart2,
            )
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path2).unwrap(), bytes);
        assert_eq!(restarts2.load(Ordering::SeqCst), 1);
        assert_eq!(meta2.load(Ordering::SeqCst), total);
        assert!(!out2.join("local-resume.part").exists());

        // 3. Cancellation leaves .part for the engine to keep/discard; it is not deleted here.
        let out3 = dir.join("out3");
        std::fs::create_dir_all(&out3).unwrap();
        let part = out3.join("local-resume.part");
        std::fs::write(&part, &bytes[..1000]).unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let no_meta = |_: u64, _: &str| {};
        let no_prog = |_: u64, _: u64| {};
        let no_restart = |_: u64, _: &str| {};
        let cancelled = client
            .download_resumable(
                "local-resume",
                &out3,
                Some(&ResumeState {
                    offset: 1000,
                    total_size: total,
                    ext: "mp3".into(),
                }),
                Some(&cancel),
                &no_meta,
                &no_prog,
                &no_restart,
            )
            .await
            .unwrap_err();
        assert_eq!(cancelled, super::super::SyncError::Cancelled);
        assert_eq!(std::fs::read(&part).unwrap(), &bytes[..1000]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
