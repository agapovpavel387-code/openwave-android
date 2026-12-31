//! Sync Protocol v1 wire/payload types and the package builder (desktop → package).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::net::Ipv4Addr;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::crypto::{b64, b64url, from_b64, sha256_hex, token_from_b64};
use super::SyncError;
use crate::backend::local_tags::{valid_cover_hash, COVER_SCHEME};
use crate::model::{Id, Track};
use crate::store::library::{
    HistoryEntry, Library, PlaylistSource, TrackOrigin,
};
use crate::store::settings::{
    AudioQuality, DoubleClickAction, EqPreset, LanguagePref, ReverbPreset, Settings, ThemePref,
    EQ_BANDS,
};

pub const PROTOCOL_VERSION: u32 = 1;
pub const SCHEMA_VERSION: u32 = 1;
pub const PACKAGE_FORMAT: &str = "openwave-sync-package";
pub const MAX_COVER_FILE: usize = 1024 * 1024;
pub const MAX_COVERS_TOTAL: usize = 40 * 1024 * 1024;
pub const MAX_PACKAGE_BYTES: usize = 96 * 1024 * 1024;

/// What the QR code carries. `token` never goes over the network; it is only key material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncLink {
    pub host: String,
    pub port: u16,
    pub sid: String,
    pub token: [u8; 32],
}

impl SyncLink {
    pub fn new(host: impl Into<String>, port: u16, sid: String, token: [u8; 32]) -> Self {
        Self {
            host: host.into(),
            port,
            sid,
            token,
        }
    }

    pub fn to_uri(&self) -> String {
        format!(
            "openwave-sync://v1/{}?h={}&p={}&t={}",
            self.sid,
            self.host,
            self.port,
            b64url(&self.token)
        )
    }

    pub fn from_uri(input: &str) -> Result<Self, SyncError> {
        let s = input.trim();
        let rest = s
            .strip_prefix("openwave-sync://v1/")
            .ok_or(SyncError::BadQr)?;
        let (sid, query) = rest.split_once('?').ok_or(SyncError::BadQr)?;
        if sid.len() != 32 || !sid.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(SyncError::BadQr);
        }
        let (mut host, mut port, mut token) = (None, None, None);
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=').ok_or(SyncError::BadQr)?;
            match k {
                "h" => host = Some(v.to_owned()),
                "p" => port = v.parse::<u16>().ok().filter(|p| *p != 0),
                "t" => token = Some(token_from_b64(v).map_err(|_| SyncError::BadQr)?),
                _ => {}
            }
        }
        let host = host.ok_or(SyncError::BadQr)?;
        if host.parse::<Ipv4Addr>().is_err() {
            return Err(SyncError::BadQr);
        }
        Ok(Self {
            host,
            port: port.ok_or(SyncError::BadQr)?,
            sid: sid.to_ascii_lowercase(),
            token: token.ok_or(SyncError::BadQr)?,
        })
    }

    pub fn token_b64(&self) -> String {
        b64url(&self.token)
    }

    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceInfo {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub app_version: String,
    #[serde(default)]
    pub git_commit: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SyncTrackEntry {
    pub track: Track,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<TrackOrigin>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SyncPlaylist {
    pub id: Id,
    pub name: String,
    pub created_ms: u64,
    pub updated_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PlaylistSource>,
    pub tracks: Vec<SyncTrackEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SyncHistoryEntry {
    pub entry: HistoryEntry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<TrackOrigin>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CoverBlob {
    pub hash: String,
    /// Standard base64 of the JPEG stored under `covers/<hash>.jpg`.
    pub data: String,
}

/// Platform-neutral settings that make sense on both Desktop and Android. Credentials,
/// desktop-only options (tray, updater, Discord, Spotify client id) are never included.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncSettings {
    pub language: LanguagePref,
    pub theme: ThemePref,
    pub accent: String,
    pub low_power: bool,
    pub autoplay_similar: bool,
    pub double_click: DoubleClickAction,
    pub resume_queue: bool,
    pub pause_on_device_change: bool,
    pub audio_quality: AudioQuality,
    pub lyrics_enabled: bool,
    pub fx_reverb: ReverbPreset,
    pub fx_reverb_mix: u8,
    pub fx_bass_db: u8,
    pub fx_linked: bool,
    pub fx_eq: [i8; EQ_BANDS],
    pub eq_presets: Vec<EqPreset>,
    pub fx_drive: u8,
    pub fx_level: bool,
    pub fx_fade: u8,
}

impl Default for SyncSettings {
    fn default() -> Self {
        let s = Settings::default();
        Self::from_settings(&s)
    }
}

impl SyncSettings {
    pub fn from_settings(s: &Settings) -> Self {
        Self {
            language: s.language,
            theme: s.theme,
            accent: s.accent.clone(),
            low_power: s.low_power,
            autoplay_similar: s.autoplay_similar,
            double_click: s.double_click,
            resume_queue: s.resume_queue,
            pause_on_device_change: s.pause_on_device_change,
            audio_quality: s.audio_quality,
            lyrics_enabled: s.lyrics_enabled,
            fx_reverb: s.fx_reverb,
            fx_reverb_mix: s.fx_reverb_mix,
            fx_bass_db: s.fx_bass_db,
            fx_linked: s.fx_linked,
            fx_eq: s.fx_eq,
            eq_presets: s.eq_presets.clone(),
            fx_drive: s.fx_drive,
            fx_level: s.fx_level,
            fx_fade: s.fx_fade,
        }
    }

    pub fn apply_to(&self, s: &Settings) -> Settings {
        Settings {
            language: self.language,
            theme: self.theme,
            accent: self.accent.clone(),
            low_power: self.low_power,
            autoplay_similar: self.autoplay_similar,
            double_click: self.double_click,
            resume_queue: self.resume_queue,
            pause_on_device_change: self.pause_on_device_change,
            audio_quality: self.audio_quality,
            lyrics_enabled: self.lyrics_enabled,
            fx_reverb: self.fx_reverb,
            fx_reverb_mix: self.fx_reverb_mix,
            fx_bass_db: self.fx_bass_db,
            fx_linked: self.fx_linked,
            fx_eq: self.fx_eq,
            eq_presets: self.eq_presets.clone(),
            fx_drive: self.fx_drive,
            fx_level: self.fx_level,
            fx_fade: self.fx_fade,
            ..s.clone()
        }
    }

    /// Number of platform-neutral fields that differ (for the preview).
    pub fn changed_fields(&self, other: &SyncSettings) -> usize {
        [
            self.language == other.language,
            self.theme == other.theme,
            self.accent == other.accent,
            self.low_power == other.low_power,
            self.autoplay_similar == other.autoplay_similar,
            self.double_click == other.double_click,
            self.resume_queue == other.resume_queue,
            self.pause_on_device_change == other.pause_on_device_change,
            self.audio_quality == other.audio_quality,
            self.lyrics_enabled == other.lyrics_enabled,
            self.fx_reverb == other.fx_reverb,
            self.fx_reverb_mix == other.fx_reverb_mix,
            self.fx_bass_db == other.fx_bass_db,
            self.fx_linked == other.fx_linked,
            self.fx_eq == other.fx_eq,
            self.eq_presets == other.eq_presets,
            self.fx_drive == other.fx_drive,
            self.fx_level == other.fx_level,
            self.fx_fade == other.fx_fade,
        ]
        .into_iter()
        .filter(|same| !*same)
        .count()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SyncData {
    pub playlists: Vec<SyncPlaylist>,
    pub liked: Vec<SyncTrackEntry>,
    pub history: Vec<SyncHistoryEntry>,
    pub local_files: Vec<SyncTrackEntry>,
    pub settings: SyncSettings,
    pub covers: Vec<CoverBlob>,
    #[serde(default)]
    pub lyric_offsets: Vec<(Id, i32)>,
}

/// Address + secret of the Desktop's on-demand local-media server. Carried only inside the
/// encrypted sync package; used later by Android to download PC-local audio files over the LAN.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaServerInfo {
    pub host: String,
    pub port: u16,
    /// base64url of the 32-byte media token (never sent in clear).
    pub token: String,
}

/// Session id used by the media server envelopes; the key is derived from the media token.
pub const MEDIA_SID: &str = "openwave-media";
pub const MEDIA_PORT: u16 = 41239;
pub const MEDIA_CHUNK_MAX: usize = 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MediaChunkRequest {
    pub id: String,
    pub offset: u64,
    pub len: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MediaChunkResponse {
    /// Standard base64 of the chunk bytes.
    pub data: String,
    pub size: u64,
    pub eof: bool,
    /// Lower-case extension of the source file (mp3, flac, m4a, ...).
    pub ext: String,
}

/// Full local-media manifest request. Intentionally carries no ids: the response is always the
/// complete manifest and the client filters locally, so the encrypted request stays tiny even
/// for libraries with thousands of local files (media routes keep the 64 KiB body limit).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaManifestRequest {}

/// One PC-local file as seen by the Desktop media server. `size + mtime_ms` are enough to
/// estimate the offer and detect files that changed on the PC; chunk integrity is already
/// protected by AES-GCM, so no mandatory file hash is computed on every offer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaManifestEntry {
    pub size: u64,
    /// Lower-case allowed extension when known (empty for unsupported/missing files).
    pub ext: String,
    pub available: bool,
    #[serde(default)]
    pub mtime_ms: u64,
}

/// Response body for `media-manifest`: `{ "files": { "<id>": MediaManifestEntry } }`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaManifestResponse {
    #[serde(default)]
    pub files: BTreeMap<String, MediaManifestEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SyncPackage {
    pub format: String,
    pub schema_version: u32,
    pub protocol_version: u32,
    pub packet_id: String,
    pub library_revision: String,
    pub generated_ms: u64,
    pub source: SourceInfo,
    pub data: SyncData,
    /// Added in schema v1 as an optional field (old packages decode as `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_server: Option<MediaServerInfo>,
}

fn cover_hash_of(url: &str) -> Option<String> {
    let hash = url.strip_prefix(COVER_SCHEME)?;
    valid_cover_hash(hash).then(|| hash.to_owned())
}

fn entry(track: &Track, lib: &Library) -> SyncTrackEntry {
    SyncTrackEntry {
        track: track.clone(),
        origin: lib.track_origin(&track.id).cloned(),
    }
}

fn add_track_covers(out: &mut BTreeSet<String>, t: &Track) {
    if let Some(c) = &t.cover {
        if let Some(h) = cover_hash_of(c.url.as_str()) {
            out.insert(h);
        }
    }
}

fn referenced_covers(lib: &Library) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for p in &lib.playlists {
        if let Some(cover) = p.cover.as_deref().and_then(cover_hash_of) {
            out.insert(cover);
        }
        for t in &p.tracks {
            add_track_covers(&mut out, t);
        }
    }
    for t in &lib.liked {
        add_track_covers(&mut out, t);
    }
    for h in &lib.history {
        add_track_covers(&mut out, &h.track);
    }
    for t in &lib.local_files {
        add_track_covers(&mut out, t);
    }
    out
}

/// Snapshot the current library/settings into an immutable sync package. Only cover files
/// referenced by the transferred data are included; absolute Windows/Android paths are not.
pub fn build_package(
    data_dir: &Path,
    lib: &Library,
    settings: &Settings,
    source: SourceInfo,
    packet_id: String,
    generated_ms: u64,
) -> SyncPackage {
    let playlists = lib
        .playlists
        .iter()
        .map(|p| SyncPlaylist {
            id: p.id.clone(),
            name: p.name.to_string(),
            created_ms: p.created_ms,
            updated_ms: p.updated_ms,
            cover: p.cover.clone(),
            source: lib.playlist_source(&p.id).cloned(),
            tracks: p.tracks.iter().map(|t| entry(t, lib)).collect(),
        })
        .collect();
    let mut total = 0usize;
    let mut covers = Vec::new();
    let covers_dir = data_dir.join("covers");
    for hash in referenced_covers(lib) {
        let path = covers_dir.join(format!("{hash}.jpg"));
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if bytes.is_empty() || bytes.len() > MAX_COVER_FILE || total + bytes.len() > MAX_COVERS_TOTAL
        {
            continue;
        }
        total += bytes.len();
        covers.push(CoverBlob {
            hash,
            data: b64(&bytes),
        });
    }
    let data = SyncData {
        playlists,
        liked: lib.liked.iter().map(|t| entry(t, lib)).collect(),
        history: lib
            .history
            .iter()
            .map(|h| SyncHistoryEntry {
                entry: h.clone(),
                origin: lib.track_origin(&h.track.id).cloned(),
            })
            .collect(),
        local_files: lib.local_files.iter().map(|t| entry(t, lib)).collect(),
        settings: SyncSettings::from_settings(settings),
        covers,
        lyric_offsets: lib.lyric_offsets.clone(),
    };
    let revision = serde_json::to_vec(&data)
        .map(|bytes| sha256_hex(&bytes))
        .unwrap_or_default();
    SyncPackage {
        format: PACKAGE_FORMAT.to_owned(),
        schema_version: SCHEMA_VERSION,
        protocol_version: PROTOCOL_VERSION,
        packet_id,
        library_revision: revision,
        generated_ms,
        source,
        data,
        media_server: None,
    }
}

/// Serialize and checksum a package. `payload_b64` carries the exact bytes whose SHA-256 is
/// `sha256`; the receiver verifies both before parsing.
pub fn encode_payload(package: &SyncPackage) -> Result<(String, String), SyncError> {
    let bytes = serde_json::to_vec(package).map_err(|_| SyncError::DamagedPackage)?;
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(SyncError::DamagedPackage);
    }
    let sha = sha256_hex(&bytes);
    Ok((sha, b64(&bytes)))
}

pub fn decode_payload(payload_b64: &str, sha_expected: &str) -> Result<SyncPackage, SyncError> {
    let bytes = from_b64(payload_b64)?;
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(SyncError::DamagedPackage);
    }
    if sha256_hex(&bytes) != sha_expected.to_ascii_lowercase() {
        return Err(SyncError::ChecksumMismatch);
    }
    let package: SyncPackage =
        serde_json::from_slice(&bytes).map_err(|_| SyncError::DamagedPackage)?;
    validate_package(&package)?;
    Ok(package)
}

pub fn decode_cover(blob: &CoverBlob) -> Result<Vec<u8>, SyncError> {
    from_b64(&blob.data)
}

pub fn validate_package(package: &SyncPackage) -> Result<(), SyncError> {
    if package.format != PACKAGE_FORMAT {
        return Err(SyncError::DamagedPackage);
    }
    if package.protocol_version != PROTOCOL_VERSION {
        return Err(SyncError::UnsupportedProtocol);
    }
    if package.schema_version != SCHEMA_VERSION {
        return Err(SyncError::UnsupportedSchema);
    }
    let mut ids = HashSet::new();
    for p in &package.data.playlists {
        if p.id.is_empty() || !ids.insert(p.id.clone()) {
            return Err(SyncError::DamagedPackage);
        }
    }
    for b in &package.data.covers {
        if !valid_cover_hash(&b.hash) {
            return Err(SyncError::DamagedPackage);
        }
        let bytes = from_b64(&b.data).map_err(|_| SyncError::DamagedPackage)?;
        if bytes.is_empty() || bytes.len() > MAX_COVER_FILE {
            return Err(SyncError::DamagedPackage);
        }
    }
    if let Some(media) = &package.media_server {
        if media.host.parse::<Ipv4Addr>().is_err()
            || media.port == 0
            || token_from_b64(&media.token).is_err()
        {
            return Err(SyncError::DamagedPackage);
        }
    }
    Ok(())
}

/// Small envelopes used by HTTP endpoints (all bodies are encrypted with `crypto::*`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Envelope {
    pub v: u32,
    pub sid: String,
    pub n: String,
    pub ct: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairHello {
    pub protocol: u32,
    pub schema: u32,
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    #[serde(default)]
    pub app_version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairOk {
    pub ok: bool,
    pub protocol: u32,
    pub schema: u32,
    pub code: String,
    pub library_revision: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackageRequest {
    pub device_id: String,
    pub protocol: u32,
    pub schema: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackageResponse {
    pub packet_id: String,
    pub schema_version: u32,
    pub protocol_version: u32,
    pub library_revision: String,
    pub sha256: String,
    pub payload_b64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AckRequest {
    pub device_id: String,
    pub packet_id: String,
    pub applied: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Playlist;

    #[test]
    fn link_round_trips_and_rejects_garbage() {
        let link = SyncLink::new("192.168.1.20", 41234, "a".repeat(32), [9u8; 32]);
        let uri = link.to_uri();
        assert_eq!(SyncLink::from_uri(&uri).unwrap(), link);
        assert!(uri.contains("openwave-sync://v1/"));
        assert_eq!(SyncLink::from_uri("https://x").unwrap_err(), SyncError::BadQr);
        assert_eq!(
            SyncLink::from_uri(&uri.replace("openwave-sync://v1/", "openwave-sync://v2/"))
                .unwrap_err(),
            SyncError::BadQr
        );
    }

    #[test]
    fn package_round_trips_with_checksum_and_schema_checks() {
        let lib = Library {
            playlists: vec![Playlist {
                id: "p1".into(),
                name: "List".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let pkg = build_package(
            std::path::Path::new("."),
            &lib,
            &Settings::default(),
            SourceInfo {
                device_id: "d".into(),
                name: "PC".into(),
                platform: "windows".into(),
                app_version: "0.2.7".into(),
                git_commit: String::new(),
            },
            "packet-1".into(),
            1,
        );
        let (sha, b64) = encode_payload(&pkg).unwrap();
        assert_eq!(decode_payload(&b64, &sha).unwrap(), pkg);
        assert_eq!(
            decode_payload(&b64, "00").unwrap_err(),
            SyncError::ChecksumMismatch
        );
        let mut bad = pkg.clone();
        bad.schema_version = 99;
        let (sha, b64) = encode_payload(&bad).unwrap();
        assert_eq!(
            decode_payload(&b64, &sha).unwrap_err(),
            SyncError::UnsupportedSchema
        );
        let mut bad = pkg.clone();
        bad.protocol_version = 2;
        let (sha, b64) = encode_payload(&bad).unwrap();
        assert_eq!(
            decode_payload(&b64, &sha).unwrap_err(),
            SyncError::UnsupportedProtocol
        );
    }

    #[test]
    fn media_manifest_types_round_trip_and_old_empty_response_decodes() {
        assert_eq!(
            serde_json::to_value(MediaManifestRequest::default()).unwrap(),
            serde_json::json!({})
        );
        let mut files = BTreeMap::new();
        files.insert(
            "local-1".to_owned(),
            MediaManifestEntry {
                size: 1234,
                ext: "flac".into(),
                available: true,
                mtime_ms: 1_700_000_000_000,
            },
        );
        let response = MediaManifestResponse { files };
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(
            serde_json::from_value::<MediaManifestResponse>(value).unwrap(),
            response
        );
        // Additive schema: a response without "files" decodes to an empty manifest.
        let empty: MediaManifestResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.files.is_empty());
    }
}
