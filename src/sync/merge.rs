//! Pure, testable merge of a Desktop sync package into the local library/settings.
//!
//! Rules for the initial (Desktop is source of truth) transfer:
//! * Desktop playlists are matched by their stable id: new ones are added, existing synced ones
//!   are updated in place (local edits to that id are reported as a conflict), playlists that
//!   exist only on Android are kept untouched;
//! * likes and history are merged as a union without duplicates (Desktop metadata/order wins for
//!   the same stable track id);
//! * platform-neutral settings from the package are applied;
//! * local tracks from Desktop are kept as `remote_local` placeholders (metadata only, no paths)
//!   until matching audio files are imported on Android;
//! * unmatched imported tracks (`pending:...` / `origin.matched == false`) stay in place as
//!   visible placeholders;
//! * covers referenced by `owcover:<hash>` are written separately.
//!
//! The merge is idempotent: merging the same package twice produces no duplicates and the second
//! merge reports `already_up_to_date = true`.

use std::collections::{HashMap, HashSet};

use super::protocol::{
    validate_package, SyncPackage, SyncSettings, SyncTrackEntry,
};
use super::SyncError;
use crate::model::{Id, Playlist};
use crate::store::library::{
    HistoryEntry, Library, PlaylistSource, PlaylistSourceRecord, TrackOrigin, TrackOriginRecord,
    HISTORY_CAP,
};
use crate::store::settings::Settings;
use crate::store::versioned::Versioned;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergePreview {
    pub device_name: String,
    pub device_platform: String,
    pub playlists_new: usize,
    pub playlists_updated: usize,
    pub playlists_unchanged: usize,
    pub playlist_conflicts: Vec<String>,
    pub tracks_in_playlists: usize,
    pub unmatched_tracks: usize,
    pub remote_local_tracks: usize,
    pub liked_added: usize,
    pub liked_total: usize,
    pub history_added: usize,
    pub history_total: usize,
    pub local_files_added: usize,
    pub settings_changed: usize,
    pub covers_new: usize,
    pub covers_total: usize,
    pub already_up_to_date: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct MergeOutput {
    pub library: Library,
    pub settings: Settings,
    pub preview: MergePreview,
    pub covers_to_write: Vec<String>,
}

fn put_origin(origins: &mut Vec<TrackOriginRecord>, track_id: &Id, origin: &TrackOrigin) {
    origins.retain(|r| r.track_id != *track_id);
    origins.push(TrackOriginRecord {
        track_id: track_id.clone(),
        origin: origin.clone(),
    });
}

fn put_playlist_source(
    sources: &mut Vec<PlaylistSourceRecord>,
    playlist_id: &Id,
    source: Option<&PlaylistSource>,
) {
    sources.retain(|r| r.playlist_id != *playlist_id);
    if let Some(source) = source {
        sources.push(PlaylistSourceRecord {
            playlist_id: playlist_id.clone(),
            source: source.clone(),
        });
    }
}

fn incoming_playlist(p: &super::protocol::SyncPlaylist) -> Playlist {
    Playlist {
        id: p.id.clone(),
        name: p.name.clone().into(),
        tracks: p.tracks.iter().map(|e| e.track.clone()).collect(),
        created_ms: p.created_ms,
        updated_ms: p.updated_ms,
        cover: p.cover.clone(),
    }
}

/// Follow `relinked` mappings (remote-local id → imported Android local id) when this device has
/// already linked a Desktop local track to a real file. Mapped entries are presented with the
/// local track's metadata so a later sync never resurrects the placeholder.
fn remap_track(track: &crate::model::Track, local: &Library, map: &HashMap<Id, Id>) -> crate::model::Track {
    if let Some(new_id) = map.get(&track.id) {
        if let Some(local_track) = local.local_files.iter().find(|t| t.id == *new_id) {
            return local_track.clone();
        }
    }
    track.clone()
}

fn remap_entry(e: &SyncTrackEntry, local: &Library, map: &HashMap<Id, Id>) -> SyncTrackEntry {
    SyncTrackEntry {
        track: remap_track(&e.track, local, map),
        origin: e.origin.clone(),
    }
}

/// Merge `package` into the local state. `existing_covers` are cover hashes already on disk.
pub fn merge(
    local: &Library,
    local_settings: &Settings,
    package: &SyncPackage,
    existing_covers: &HashSet<String>,
) -> Result<MergeOutput, SyncError> {
    validate_package(package)?;
    let mut warnings = Vec::new();
    let mut playlists = local.playlists.clone();
    let mut sources = local.playlist_sources.clone();
    let mut origins = local.track_origins.clone();
    let mut new_count = 0;
    let mut updated_count = 0;
    let mut unchanged_count = 0;
    let mut conflicts = Vec::new();
    let mut tracks_in_playlists = 0usize;
    let mut unmatched_ids: HashSet<Id> = HashSet::new();
    let mut local_ids_ordered: Vec<Id> = Vec::new();
    let mut local_ids_seen: HashSet<Id> = HashSet::new();
    let remap: HashMap<Id, Id> = local
        .relinked
        .iter()
        .filter(|(_, new)| local.local_files.iter().any(|t| t.id == *new))
        .cloned()
        .collect();

    let collect_entry = |e: &SyncTrackEntry,
                             origins: &mut Vec<TrackOriginRecord>,
                             unmatched: &mut HashSet<Id>,
                             local_order: &mut Vec<Id>,
                             local_seen: &mut HashSet<Id>| {
        if let Some(origin) = &e.origin {
            put_origin(origins, &e.track.id, origin);
            if !origin.matched {
                unmatched.insert(e.track.id.clone());
            }
        }
        if e.track.id.starts_with("pending:") {
            unmatched.insert(e.track.id.clone());
        }
        if e.track.is_local() && local_seen.insert(e.track.id.clone()) {
            local_order.push(e.track.id.clone());
        }
    };

    for p in &package.data.playlists {
        let mapped_tracks: Vec<SyncTrackEntry> = p
            .tracks
            .iter()
            .map(|e| remap_entry(e, local, &remap))
            .collect();
        let mut incoming = incoming_playlist(p);
        incoming.tracks = mapped_tracks.iter().map(|e| e.track.clone()).collect();
        tracks_in_playlists += incoming.tracks.len();
        for e in &mapped_tracks {
            collect_entry(
                e,
                &mut origins,
                &mut unmatched_ids,
                &mut local_ids_ordered,
                &mut local_ids_seen,
            );
        }
        if let Some(pos) = playlists.iter().position(|x| x.id == incoming.id) {
            if playlists[pos] == incoming {
                unchanged_count += 1;
                // still refresh provenance if the package carries it
                if p.source.is_some() {
                    put_playlist_source(&mut sources, &incoming.id, p.source.as_ref());
                }
            } else {
                updated_count += 1;
                conflicts.push(incoming.name.to_string());
                playlists[pos] = incoming;
                put_playlist_source(&mut sources, &p.id, p.source.as_ref());
            }
        } else {
            new_count += 1;
            playlists.push(incoming);
            put_playlist_source(&mut sources, &p.id, p.source.as_ref());
        }
    }

    // Likes: Desktop order first, then Android-only likes; dedupe by stable track id.
    let local_liked_ids: HashSet<Id> = local.liked.iter().map(|t| t.id.clone()).collect();
    let mut liked = Vec::new();
    let mut liked_seen = HashSet::new();
    let mut liked_added = 0;
    for raw in &package.data.liked {
        let e = &remap_entry(raw, local, &remap);
        if !liked_seen.insert(e.track.id.clone()) {
            continue;
        }
        if !local_liked_ids.contains(&e.track.id) {
            liked_added += 1;
        }
        liked.push(e.track.clone());
        collect_entry(
            e,
            &mut origins,
            &mut unmatched_ids,
            &mut local_ids_ordered,
            &mut local_ids_seen,
        );
    }
    for t in &local.liked {
        if liked_seen.insert(t.id.clone()) {
            liked.push(t.clone());
        }
    }
    let liked_total = liked.len();

    // History: one entry per track (the freshest one wins); union with Android-only entries.
    let local_hist_ids: HashSet<Id> = local.history.iter().map(|h| h.track.id.clone()).collect();
    let mut history_map: HashMap<Id, HistoryEntry> = local
        .history
        .iter()
        .map(|h| (h.track.id.clone(), h.clone()))
        .collect();
    let mut history_added = 0;
    let mut history_pkg_seen = HashSet::new();
    for e in &package.data.history {
        let entry = HistoryEntry {
            track: remap_track(&e.entry.track, local, &remap),
            ..e.entry.clone()
        };
        let id = &entry.track.id;
        if history_pkg_seen.insert(id.clone()) && !local_hist_ids.contains(id) {
            history_added += 1;
        }
        let take = history_map
            .get(id)
            .is_none_or(|cur| entry.played_at_ms >= cur.played_at_ms);
        if take {
            history_map.insert(id.clone(), entry.clone());
        }
        collect_entry(
            &SyncTrackEntry {
                track: entry.track.clone(),
                origin: e.origin.clone(),
            },
            &mut origins,
            &mut unmatched_ids,
            &mut local_ids_ordered,
            &mut local_ids_seen,
        );
    }
    let mut history: Vec<HistoryEntry> = history_map.into_values().collect();
    history.sort_by(|a, b| {
        b.played_at_ms
            .cmp(&a.played_at_ms)
            .then_with(|| a.track.id.cmp(&b.track.id))
    });
    history.truncate(HISTORY_CAP);
    let history_total = history.len();

    // Local files: keep actual Android files and add Desktop metadata (without paths).
    let mut local_files = local.local_files.clone();
    let mut local_file_ids: HashSet<Id> = local.local_files.iter().map(|t| t.id.clone()).collect();
    let mut local_files_added = 0;
    for raw in &package.data.local_files {
        if remap.contains_key(&raw.track.id) {
            // Already linked to a real local file on this device.
            continue;
        }
        let mapped = remap_entry(raw, local, &remap);
        collect_entry(
            &mapped,
            &mut origins,
            &mut unmatched_ids,
            &mut local_ids_ordered,
            &mut local_ids_seen,
        );
        if local_file_ids.insert(mapped.track.id.clone()) {
            local_files.push(mapped.track.clone());
            local_files_added += 1;
        }
    }

    // Local files from Desktop cannot exist on Android by this id: mark them remote-only unless
    // this installation already owns a real local file with the same id.
    let mut remote_local = local.remote_local.clone();
    let mut remote_seen: HashSet<Id> = remote_local.iter().cloned().collect();
    for id in &local_ids_ordered {
        let available_here =
            local.local_files.iter().any(|t| t.id == *id) && !local.remote_local.contains(id);
        if !available_here && remote_seen.insert(id.clone()) {
            remote_local.push(id.clone());
        }
    }
    let remote_local_tracks = remote_local.len();

    let mut lyric_offsets = package.data.lyric_offsets.clone();
    let mut offset_seen: HashSet<Id> = lyric_offsets.iter().map(|(id, _)| id.clone()).collect();
    for (id, ms) in &local.lyric_offsets {
        if offset_seen.insert(id.clone()) {
            lyric_offsets.push((id.clone(), *ms));
        }
    }

    let library = Library {
        playlists,
        liked,
        history,
        recent_searches: local.recent_searches.clone(),
        last_queue: local.last_queue.clone(),
        local_files,
        lyric_offsets,
        playlist_sources: sources,
        track_origins: origins,
        remote_local,
        relinked: local.relinked.clone(),
    };

    let mut settings = package.data.settings.apply_to(local_settings);
    settings = settings.sanitize();
    let settings_changed = if settings == *local_settings {
        0
    } else {
        package
            .data
            .settings
            .changed_fields(&SyncSettings::from_settings(local_settings))
            .max(1)
    };

    let covers_to_write: Vec<String> = package
        .data
        .covers
        .iter()
        .filter(|c| !existing_covers.contains(&c.hash))
        .map(|c| c.hash.clone())
        .collect();
    let covers_new = covers_to_write.len();
    let covers_total = package.data.covers.len();
    let already_up_to_date =
        library == *local && settings == *local_settings && covers_new == 0;
    if already_up_to_date {
        warnings.push("already_up_to_date".into());
    }

    let preview = MergePreview {
        device_name: package.source.name.clone(),
        device_platform: package.source.platform.clone(),
        playlists_new: new_count,
        playlists_updated: updated_count,
        playlists_unchanged: unchanged_count,
        playlist_conflicts: conflicts,
        tracks_in_playlists,
        unmatched_tracks: unmatched_ids.len(),
        remote_local_tracks,
        liked_added,
        liked_total: liked_total,
        history_added,
        history_total,
        local_files_added,
        settings_changed,
        covers_new,
        covers_total,
        already_up_to_date,
        warnings,
    };
    Ok(MergeOutput {
        library,
        settings,
        preview,
        covers_to_write,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Track;
    use crate::store::library::{PlaylistSource, TrackOrigin};
    use crate::sync::protocol::{build_package, SourceInfo, SyncData, SyncHistoryEntry};

    fn track(id: &str, title: &str) -> Track {
        Track {
            id: id.into(),
            title: title.into(),
            duration_ms: 1000,
            ..Default::default()
        }
    }

    fn package(mut data: SyncData) -> SyncPackage {
        SyncPackage {
            format: "openwave-sync-package".into(),
            schema_version: 1,
            protocol_version: 1,
            packet_id: "packet-1".into(),
            library_revision: "rev-1".into(),
            generated_ms: 10,
            source: SourceInfo {
                device_id: "pc".into(),
                name: "Windows PC".into(),
                platform: "windows".into(),
                app_version: "0.2.7".into(),
                git_commit: "abc".into(),
            },
            data: {
                data.covers.clear();
                data
            },
            media_server: None,
        }
    }

    fn empty_data() -> SyncData {
        SyncData {
            playlists: vec![],
            liked: vec![],
            history: vec![],
            local_files: vec![],
            settings: SyncSettings::default(),
            covers: vec![],
            lyric_offsets: vec![],
        }
    }

    #[test]
    fn first_transfer_brings_playlists_order_origins_and_settings() {
        let mut data = empty_data();
        let matched = track("yt1", "Matched");
        let placeholder = Track {
            id: "pending:spotify:abc".into(),
            title: "Missing source".into(),
            ..Default::default()
        };
        let local_pc = track("local-11111111-1111-1111-1111-111111111111", "Local PC");
        data.playlists.push(super::super::protocol::SyncPlaylist {
            id: "pl-1".into(),
            name: "Imported Spotify".into(),
            created_ms: 1,
            updated_ms: 2,
            cover: Some("owcover:0123456789abcdef".into()),
            source: Some(PlaylistSource {
                service: "spotify".into(),
                link: Some("https://open.spotify.com/playlist/x".into()),
                external_id: Some("x".into()),
                imported_ms: 3,
                complete: true,
            }),
            tracks: vec![
                SyncTrackEntry {
                    track: matched.clone(),
                    origin: Some(TrackOrigin {
                        service: "spotify".into(),
                        external_id: Some("sp1".into()),
                        matched: true,
                        ..Default::default()
                    }),
                },
                SyncTrackEntry {
                    track: placeholder.clone(),
                    origin: Some(TrackOrigin {
                        service: "spotify".into(),
                        external_id: Some("sp2".into()),
                        matched: false,
                        ..Default::default()
                    }),
                },
                SyncTrackEntry {
                    track: local_pc.clone(),
                    origin: None,
                },
            ],
        });
        data.liked = vec![
            SyncTrackEntry { track: matched.clone(), origin: None },
            SyncTrackEntry { track: local_pc.clone(), origin: None },
        ];
        data.history = vec![SyncHistoryEntry {
            entry: HistoryEntry {
                track: matched.clone(),
                played_at_ms: 100,
                plays: 3,
                skips: 0,
            },
            origin: None,
        }];
        data.local_files = vec![SyncTrackEntry { track: local_pc.clone(), origin: None }];
        data.settings.theme = crate::store::settings::ThemePref::Light;
        let pkg = package(data);
        let local = Library::default();
        let settings = Settings::default();
        let out = merge(&local, &settings, &pkg, &HashSet::new()).unwrap();
        assert_eq!(out.preview.playlists_new, 1);
        assert_eq!(out.preview.unmatched_tracks, 1);
        assert_eq!(out.preview.remote_local_tracks, 1);
        assert_eq!(out.library.playlists[0].tracks.len(), 3);
        assert_eq!(out.library.playlists[0].tracks[0].id, "yt1");
        assert!(out.library.playlist_source("pl-1").is_some());
        assert!(out.library.is_unmatched("pending:spotify:abc"));
        assert!(out.library.is_remote_local(&local_pc.id));
        assert_eq!(out.settings.theme, crate::store::settings::ThemePref::Light);

        // Second identical merge: no duplicates, nothing to apply.
        let out2 = merge(&out.library, &out.settings, &pkg, &HashSet::new()).unwrap();
        assert!(out2.preview.already_up_to_date);
        assert_eq!(out2.preview.playlists_new, 0);
        assert_eq!(out2.preview.playlists_updated, 0);
        assert_eq!(out2.library.playlists.len(), 1);
        assert_eq!(out2.library.liked.len(), 2);
    }

    #[test]
    fn existing_local_playlists_are_kept_and_same_id_conflicts_update() {
        let local = Library {
            playlists: vec![
                Playlist { id: "android-only".into(), name: "Android".into(), ..Default::default() },
                Playlist { id: "shared".into(), name: "Old name".into(), tracks: vec![track("a", "A")], ..Default::default() },
            ],
            liked: vec![track("android-like", "Android like")],
            ..Default::default()
        };
        let local_settings = Settings::default();
        let mut data = empty_data();
        data.playlists.push(super::super::protocol::SyncPlaylist {
            id: "shared".into(),
            name: "New name".into(),
            created_ms: 1,
            updated_ms: 2,
            cover: None,
            source: None,
            tracks: vec![SyncTrackEntry { track: track("b", "B"), origin: None }],
        });
        data.playlists.push(super::super::protocol::SyncPlaylist {
            id: "desktop-new".into(),
            name: "Desktop".into(),
            created_ms: 1,
            updated_ms: 2,
            cover: None,
            source: None,
            tracks: vec![],
        });
        data.liked.push(SyncTrackEntry {
            track: track("desktop-like", "Desktop like"),
            origin: None,
        });
        let out = merge(&local, &local_settings, &package(data), &HashSet::new()).unwrap();
        assert_eq!(out.preview.playlists_new, 1);
        assert_eq!(out.preview.playlists_updated, 1);
        assert_eq!(out.preview.playlist_conflicts, vec!["New name".to_string()]);
        assert_eq!(out.library.playlists.len(), 3);
        assert!(out.library.playlist("android-only").is_some());
        assert_eq!(out.library.playlist("shared").unwrap().name.as_str(), "New name");
        assert_eq!(out.library.playlist("shared").unwrap().tracks[0].id, "b");
        assert_eq!(out.library.liked.len(), 2);
        assert!(out.library.is_liked("android-like"));
        assert!(out.library.is_liked("desktop-like"));
    }

    #[test]
    fn corrupted_and_incompatible_packages_are_rejected() {
        let mut data = empty_data();
        data.playlists.push(super::super::protocol::SyncPlaylist {
            id: "p".into(),
            name: "P".into(),
            created_ms: 0,
            updated_ms: 0,
            cover: None,
            source: None,
            tracks: vec![],
        });
        let mut pkg = package(data);
        pkg.schema_version = 2;
        assert_eq!(
            merge(&Library::default(), &Settings::default(), &pkg, &HashSet::new()).unwrap_err(),
            SyncError::UnsupportedSchema
        );
        pkg.schema_version = 1;
        pkg.format = "bad".into();
        assert_eq!(
            merge(&Library::default(), &Settings::default(), &pkg, &HashSet::new()).unwrap_err(),
            SyncError::DamagedPackage
        );
    }

    #[test]
    fn relink_remote_local_replaces_placeholder_after_import() {
        let local_id = Id::from("local-11111111-1111-1111-1111-111111111111");
        let lib = Library {
            playlists: vec![Playlist {
                id: "p".into(),
                name: "P".into(),
                tracks: vec![Track {
                    id: local_id.clone(),
                    title: "Song".into(),
                    artists: vec![crate::model::ArtistRef { id: "".into(), name: "Artist".into() }],
                    duration_ms: 2000,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            local_files: vec![Track {
                id: local_id.clone(),
                title: "Song".into(),
                artists: vec![crate::model::ArtistRef { id: "".into(), name: "Artist".into() }],
                duration_ms: 2000,
                ..Default::default()
            }],
            remote_local: vec![local_id.clone()],
            ..Default::default()
        };
        let imported = Track {
            id: "local-new".into(),
            title: "Song".into(),
            artists: vec![crate::model::ArtistRef { id: "".into(), name: "Artist".into() }],
            duration_ms: 2100,
            ..Default::default()
        };
        let after = lib.add_local_files(&[imported]);
        assert!(after.remote_local.is_empty());
        assert_eq!(after.playlists[0].tracks[0].id, "local-new");
        assert!(after.local_files.iter().any(|t| t.id == "local-new"));
        assert!(!after.local_files.iter().any(|t| t.id == local_id));

        // Explicit relink by known id works even when tags/duration differ from the placeholder.
        let other = Track {
            id: "local-tagged".into(),
            title: "Different tags".into(),
            duration_ms: 9999,
            ..Default::default()
        };
        let forced = lib.relink_downloaded(local_id.as_str(), &other);
        assert_eq!(forced.playlists[0].tracks[0].id, "local-tagged");
        assert!(forced.remote_local.is_empty());
        assert!(!forced.local_files.iter().any(|t| t.id == local_id));
        assert!(forced.local_files.iter().any(|t| t.id == "local-tagged"));

        // A later sync from the PC (still carrying the old local id) must not undo the link.
        let old_track = lib.playlists[0].tracks[0].clone();
        let mut data = empty_data();
        data.playlists.push(super::super::protocol::SyncPlaylist {
            id: "p".into(),
            name: "P".into(),
            created_ms: 0,
            updated_ms: 0,
            cover: None,
            source: None,
            tracks: vec![SyncTrackEntry {
                track: old_track.clone(),
                origin: None,
            }],
        });
        data.local_files = vec![SyncTrackEntry {
            track: old_track,
            origin: None,
        }];
        let next = merge(&after, &Settings::default(), &package(data), &HashSet::new()).unwrap();
        assert_eq!(next.preview.playlists_updated, 0);
        assert_eq!(next.preview.playlists_unchanged, 1);
        assert_eq!(next.preview.local_files_added, 0);
        assert_eq!(next.library.playlists[0].tracks[0].id, "local-new");
        assert!(!next.library.is_remote_local(&local_id));
        assert!(!next.library.local_files.iter().any(|t| t.id == local_id));
        assert!(next.library.local_files.iter().any(|t| t.id == "local-new"));
    }

    #[test]
    fn build_package_is_deterministic_for_revision() {
        let lib = Library::default();
        let s = Settings::default();
        let src = SourceInfo {
            device_id: "d".into(),
            name: "PC".into(),
            platform: "windows".into(),
            app_version: "0.2.7".into(),
            git_commit: "".into(),
        };
        let a = build_package(std::path::Path::new("."), &lib, &s, src.clone(), "1".into(), 1);
        let b = build_package(std::path::Path::new("."), &lib, &s, src, "2".into(), 2);
        assert_eq!(a.library_revision, b.library_revision);
    }
}
