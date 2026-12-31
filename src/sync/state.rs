//! Persistent sync identity and replay protection (`sync-state.json`), plus backup/covers writes.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::crypto::{b64url, random_bytes, token_from_b64};
use super::protocol::{decode_cover, MediaServerInfo, SyncPackage, MAX_COVER_FILE};
use super::SyncError;
use crate::model::Track;
use crate::store::backup;
use crate::store::library::Library;
use crate::store::settings::Settings;

pub const STATE_FILE: &str = "sync-state.json";
pub const BACKUP_DIR: &str = "sync-backups";
const APPLIED_CAP: usize = 50;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SyncState {
    /// Stable random id of this installation (generated once, survives restarts).
    pub device_id: String,
    pub last_sync_ms: u64,
    pub last_packet_id: Option<String>,
    pub last_revision: Option<String>,
    /// Recently applied packet ids: a captured package cannot be replayed into the library.
    pub applied_packets: Vec<String>,
    /// Desktop-only: secret for the persistent local-media server (base64url, 32 bytes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_token: Option<String>,
    /// Android: Desktop media server endpoint received with the last sync package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_server: Option<MediaServerInfo>,
}

impl SyncState {
    pub fn load(dir: &Path) -> Self {
        let mut state: Self = std::fs::read(dir.join(STATE_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if state.device_id.trim().is_empty() {
            state.device_id = uuid::Uuid::new_v4().to_string();
            let _ = state.save(dir);
        }
        state.applied_packets.truncate(APPLIED_CAP);
        crate::logging::info_data(
            "sync_state",
            "state_loaded",
            serde_json::json!({
                "device_id_present": !state.device_id.trim().is_empty(),
                "last_sync_ms": state.last_sync_ms,
                "applied_packets": state.applied_packets.len(),
                "media_token_present": state.media_token.is_some(),
                "media_server_present": state.media_server.is_some(),
            }),
        );
        state
    }

    pub fn save(&self, dir: &Path) -> Result<(), SyncError> {
        let bytes = serde_json::to_vec(self).map_err(|_| SyncError::Store)?;
        let mut last = None;
        let mut delay = std::time::Duration::from_millis(50);
        for attempt in 0..4 {
            match crate::store::persist::write_atomic(dir, STATE_FILE, &bytes) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last = Some(e);
                    if attempt < 3 {
                        std::thread::sleep(delay);
                        delay *= 2;
                    }
                }
            }
        }
        let e = last.expect("at least one attempt");
        eprintln!(
            "OpenWave: cannot write {}: {e}",
            dir.join(STATE_FILE).display()
        );
        crate::logging::error_data(
            "sync_state",
            "save_failed",
            serde_json::json!({
                "file": dir.join(STATE_FILE).display().to_string(),
                "error": e.to_string(),
                "raw_os_error": e.raw_os_error(),
            }),
        );
        Err(SyncError::Io(format!("{STATE_FILE}: {e}")))
    }

    /// Return the Desktop media token, creating and persisting it on first use.
    pub fn ensure_media_token(&mut self, dir: &Path) -> Result<[u8; 32], SyncError> {
        if let Some(raw) = self.media_token.as_deref() {
            if let Ok(token) = token_from_b64(raw) {
                return Ok(token);
            }
        }
        let token = random_bytes::<32>();
        self.media_token = Some(b64url(&token));
        self.save(dir)?;
        Ok(token)
    }

    pub fn is_applied(&self, packet_id: &str) -> bool {
        self.applied_packets.iter().any(|p| p == packet_id)
    }

    pub fn mark_applied(
        &mut self,
        packet_id: &str,
        revision: &str,
        now_ms: u64,
    ) -> Result<(), SyncError> {
        if self.is_applied(packet_id) {
            return Err(SyncError::AlreadyApplied);
        }
        self.applied_packets.insert(0, packet_id.to_owned());
        self.applied_packets.truncate(APPLIED_CAP);
        self.last_packet_id = Some(packet_id.to_owned());
        self.last_revision = Some(revision.to_owned());
        self.last_sync_ms = now_ms;
        Ok(())
    }
}

/// Write a normal OpenWave backup before touching the library. Returns the file path.
pub fn write_sync_backup(
    data_dir: &Path,
    library: &Library,
    settings: &Settings,
    now_ms: u64,
) -> Result<PathBuf, SyncError> {
    let dir = data_dir.join(BACKUP_DIR);
    std::fs::create_dir_all(&dir).map_err(|_| SyncError::Store)?;
    let doc = backup::to_backup(settings, library, now_ms);
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|_| SyncError::Store)?;
    let name = format!("sync-{now_ms}.json");
    crate::store::persist::write_atomic(&dir, &name, &bytes).map_err(|_| SyncError::Store)?;
    Ok(dir.join(name))
}

/// Existing cover hashes on disk (for merge preview/apply).
pub fn existing_cover_hashes(data_dir: &Path) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Ok(dir) = std::fs::read_dir(data_dir.join("covers")) {
        for entry in dir.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if let Some(hash) = name.strip_suffix(".jpg") {
                    if crate::backend::local_tags::valid_cover_hash(hash) {
                        out.insert(hash.to_owned());
                    }
                }
            }
        }
    }
    out
}

/// Write cover JPEGs carried by the package that are missing locally. Returns how many written.
pub fn write_package_covers(data_dir: &Path, package: &SyncPackage) -> Result<usize, SyncError> {
    let dir = data_dir.join("covers");
    std::fs::create_dir_all(&dir).map_err(|_| SyncError::Store)?;
    let mut written = 0;
    for blob in &package.data.covers {
        if !crate::backend::local_tags::valid_cover_hash(&blob.hash) {
            continue;
        }
        let path = dir.join(format!("{}.jpg", blob.hash));
        if path.is_file() {
            continue;
        }
        let bytes = decode_cover(blob)?;
        if bytes.is_empty() || bytes.len() > MAX_COVER_FILE {
            continue;
        }
        crate::store::persist::write_atomic(&dir, &format!("{}.jpg", blob.hash), &bytes)
            .map_err(|_| SyncError::Store)?;
        written += 1;
    }
    Ok(written)
}

/// Local track ids referenced by a package (used to mark remote-only local files).
pub fn local_track_ids(tracks: &[Track]) -> Vec<String> {
    tracks
        .iter()
        .filter(|t| t.is_local())
        .map(|t| t.id.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ow-sync-state-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn device_id_persists_and_packet_cannot_replay() {
        let dir = temp();
        let mut a = SyncState::load(&dir);
        assert!(!a.device_id.is_empty());
        a.mark_applied("p1", "r1", 5).unwrap();
        a.save(&dir).unwrap();
        let mut b = SyncState::load(&dir);
        assert_eq!(a.device_id, b.device_id);
        assert_eq!(b.mark_applied("p1", "r1", 6), Err(SyncError::AlreadyApplied));
        b.mark_applied("p2", "r2", 7).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_file_is_a_regular_openwave_backup() {
        let dir = temp();
        let lib = Library::default();
        let settings = Settings::default();
        let path = write_sync_backup(&dir, &lib, &settings, 42).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let (s, l) = backup::from_backup(&bytes).unwrap();
        assert_eq!(s, settings);
        assert_eq!(l, lib);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
