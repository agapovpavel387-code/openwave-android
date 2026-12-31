//! The user's library (`library.json`): playlists, likes, history, recent searches, the last
//! queue and local files. All operations are pure: they take `&self` and return a new `Library`.
pub use super::library_io::cap_queue;
use crate::{
    model::{Id, Playlist, Text, Track},
    player::queue::QueueSnapshot,
};
use serde::{Deserialize, Serialize};

/// The last queue lives in its own small file so the 10-second position saves never rewrite the
/// whole library.
pub const LAST_QUEUE_FILE: &str = "last-queue.json";
/// At most this many queue entries are persisted (a window around the current one).
pub const QUEUE_PERSIST_CAP: usize = 500;
pub const HISTORY_CAP: usize = 200;
pub const SEARCH_CAP: usize = 12;
pub const PLAYLIST_NAME_MAX: usize = 120;
pub const LYRIC_OFFSET_CAP: usize = 300;
pub const LYRIC_OFFSET_MAX_MS: i32 = 30_000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryEntry {
    pub track: Track,
    pub played_at_ms: u64,
    /// How many times the track was played; 0 in files written before plays were counted.
    pub plays: u32,
    /// How many times it was skipped within its first seconds.
    pub skips: u32,
}

impl HistoryEntry {
    /// Plays, counting entries from older files (no count) as one.
    pub fn play_count(&self) -> u32 {
        self.plays.max(1)
    }
}

/// Where an imported playlist came from. Additive, optional metadata: old `library.json` and
/// old backups decode with an empty list; older OpenWave versions ignore the extra fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistSource {
    /// `spotify`, `youtube`, `apple_music`, `openwave_share`, ...
    pub service: String,
    pub link: Option<String>,
    pub external_id: Option<String>,
    pub imported_ms: u64,
    pub complete: bool,
}

/// Source identity of one track imported from an external service. Kept in a side table of
/// `Library` keyed by the stored track id, so `Track` itself and existing UI code need no extra
/// fields. For an unmatched source track the stored track id is `pending:<service>:<key>`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackOrigin {
    pub service: String,
    pub external_id: Option<String>,
    pub url: Option<String>,
    pub title: String,
    pub artists: String,
    pub album: Option<String>,
    /// `true`: the stored track id is a playable match; `false`: placeholder awaiting rematch.
    pub matched: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistSourceRecord {
    pub playlist_id: Id,
    pub source: PlaylistSource,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackOriginRecord {
    pub track_id: Id,
    pub origin: TrackOrigin,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub playlists: Vec<Playlist>,
    /// Newest like first.
    pub liked: Vec<Track>,
    /// Most recent play first; one entry per track, capped at [`HISTORY_CAP`].
    pub history: Vec<HistoryEntry>,
    /// Most recent search first, case-insensitively unique, capped at [`SEARCH_CAP`].
    pub recent_searches: Vec<String>,
    /// Persisted in [`LAST_QUEUE_FILE`]; still read from `library.json` of older versions.
    #[serde(
        deserialize_with = "super::library_io::lenient_queue",
        skip_serializing
    )]
    pub last_queue: Option<QueueSnapshot>,
    pub local_files: Vec<Track>,
    /// Per-track lyrics shift in ms (positive: lines later), most recently set first.
    pub lyric_offsets: Vec<(Id, i32)>,
    /// Provenance of imported playlists (side table; empty in older files).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub playlist_sources: Vec<PlaylistSourceRecord>,
    /// Provenance of imported tracks (side table; empty in older files).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub track_origins: Vec<TrackOriginRecord>,
    /// Local tracks synced from another device whose audio file is not on this device yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_local: Vec<Id>,
    /// Remote-local ids that were linked to imported local files (`old -> new`). Kept so a later
    /// sync merge does not resurrect the placeholder and undo the link.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relinked: Vec<(Id, Id)>,
}

fn clean_name(name: &str) -> Text {
    name.trim()
        .chars()
        .take(PLAYLIST_NAME_MAX)
        .collect::<String>()
        .into()
}

fn with_playlist(lib: &Library, id: &str, f: impl Fn(&Playlist) -> Playlist) -> Library {
    Library {
        playlists: lib
            .playlists
            .iter()
            .map(|p| if p.id == id { f(p) } else { p.clone() })
            .collect(),
        ..lib.clone()
    }
}

impl Library {
    pub fn playlist(&self, id: &str) -> Option<&Playlist> {
        self.playlists.iter().find(|p| p.id == id)
    }

    /// Append an empty playlist. The caller supplies a unique `id` (see [`new_id`]) and the time.
    /// The UI is responsible for passing a non-empty, translated name.
    pub fn create_playlist(&self, id: &str, name: &str, now_ms: u64) -> Library {
        let playlist = Playlist {
            id: id.into(),
            name: clean_name(name),
            tracks: vec![],
            created_ms: now_ms,
            updated_ms: now_ms,
            cover: None,
        };
        Library {
            playlists: [self.playlists.clone(), vec![playlist]].concat(),
            ..self.clone()
        }
    }

    /// Set (or with `None` remove) the picture of a playlist.
    pub fn set_playlist_cover(&self, id: &str, cover: Option<String>, now_ms: u64) -> Library {
        with_playlist(self, id, |p| Playlist {
            cover: cover.clone(),
            updated_ms: now_ms,
            ..p.clone()
        })
    }

    pub fn rename_playlist(&self, id: &str, name: &str, now_ms: u64) -> Library {
        let name = clean_name(name);
        if name.is_empty() {
            return self.clone();
        }
        with_playlist(self, id, |p| Playlist {
            name: name.clone(),
            updated_ms: now_ms,
            ..p.clone()
        })
    }

    pub fn delete_playlist(&self, id: &str) -> Library {
        Library {
            playlists: self
                .playlists
                .iter()
                .filter(|p| p.id != id)
                .cloned()
                .collect(),
            ..self.clone()
        }
    }

    /// Append tracks that are not already in the playlist (a track appears once per playlist).
    pub fn add_to_playlist(&self, id: &str, tracks: &[Track], now_ms: u64) -> Library {
        with_playlist(self, id, |p| {
            let mut next = p.tracks.clone();
            for t in tracks {
                if !next.iter().any(|x| x.id == t.id) {
                    next.push(t.clone());
                }
            }
            Playlist {
                tracks: next,
                updated_ms: now_ms,
                ..p.clone()
            }
        })
    }

    pub fn remove_from_playlist(&self, id: &str, track_id: &str, now_ms: u64) -> Library {
        with_playlist(self, id, |p| Playlist {
            tracks: p
                .tracks
                .iter()
                .filter(|t| t.id != track_id)
                .cloned()
                .collect(),
            updated_ms: now_ms,
            ..p.clone()
        })
    }

    /// Move the track at index `from` so that it ends up at index `to` (drag-reorder).
    /// Out-of-range indexes leave the playlist unchanged.
    pub fn move_in_playlist(&self, id: &str, from: usize, to: usize, now_ms: u64) -> Library {
        with_playlist(self, id, |p| {
            if from >= p.tracks.len() || to >= p.tracks.len() || from == to {
                return p.clone();
            }
            let mut tracks = p.tracks.clone();
            let item = tracks.remove(from);
            tracks.insert(to, item);
            Playlist {
                tracks,
                updated_ms: now_ms,
                ..p.clone()
            }
        })
    }

    pub fn is_liked(&self, track_id: &str) -> bool {
        self.liked.iter().any(|t| t.id == track_id)
    }

    /// Like the track (newest first) or remove the like if it was already liked.
    pub fn toggle_like(&self, track: &Track) -> Library {
        let liked = if self.is_liked(&track.id) {
            self.liked
                .iter()
                .filter(|t| t.id != track.id)
                .cloned()
                .collect()
        } else {
            [vec![track.clone()], self.liked.clone()].concat()
        };
        Library {
            liked,
            ..self.clone()
        }
    }

    /// Put the track at the top of the history (replacing its older entry, keeping its count).
    pub fn record_play(&self, track: &Track, now_ms: u64) -> Library {
        let earlier = self.history.iter().find(|h| h.track.id == track.id);
        let entry = HistoryEntry {
            track: track.clone(),
            played_at_ms: now_ms,
            plays: earlier.map_or(0, HistoryEntry::play_count) + 1,
            skips: earlier.map_or(0, |h| h.skips),
        };
        let history = std::iter::once(entry)
            .chain(
                self.history
                    .iter()
                    .filter(|h| h.track.id != track.id)
                    .cloned(),
            )
            .take(HISTORY_CAP)
            .collect();
        Library {
            history,
            ..self.clone()
        }
    }

    /// Count a skip for the track's history entry (no entry: nothing to count against).
    pub fn record_skip(&self, track_id: &str) -> Library {
        let history = self
            .history
            .iter()
            .map(|h| HistoryEntry {
                skips: h.skips + u32::from(h.track.id == track_id),
                ..h.clone()
            })
            .collect();
        Library {
            history,
            ..self.clone()
        }
    }

    pub fn clear_history(&self) -> Library {
        Library {
            history: vec![],
            ..self.clone()
        }
    }

    pub fn remember_search(&self, term: &str) -> Library {
        let term = term.trim();
        if term.is_empty() {
            return self.clone();
        }
        let same = |s: &str| s.to_lowercase() == term.to_lowercase();
        let searches = std::iter::once(term.to_owned())
            .chain(self.recent_searches.iter().filter(|s| !same(s)).cloned())
            .take(SEARCH_CAP)
            .collect();
        Library {
            recent_searches: searches,
            ..self.clone()
        }
    }

    pub fn forget_search(&self, term: &str) -> Library {
        Library {
            recent_searches: self
                .recent_searches
                .iter()
                .filter(|s| *s != term)
                .cloned()
                .collect(),
            ..self.clone()
        }
    }

    pub fn clear_searches(&self) -> Library {
        Library {
            recent_searches: vec![],
            ..self.clone()
        }
    }

    pub fn lyric_offset(&self, track_id: &str) -> i32 {
        self.lyric_offsets
            .iter()
            .find(|(id, _)| *id == track_id)
            .map_or(0, |(_, ms)| *ms)
    }

    /// Remember the lyrics shift of a track (0 forgets it); bounded to [`LYRIC_OFFSET_CAP`].
    pub fn set_lyric_offset(&self, track_id: &str, ms: i32) -> Library {
        let ms = ms.clamp(-LYRIC_OFFSET_MAX_MS, LYRIC_OFFSET_MAX_MS);
        let rest = self.lyric_offsets.iter().filter(|(id, _)| *id != track_id);
        let lyric_offsets = (ms != 0)
            .then(|| (Id::from(track_id), ms))
            .into_iter()
            .chain(rest.cloned())
            .take(LYRIC_OFFSET_CAP)
            .collect();
        Library {
            lyric_offsets,
            ..self.clone()
        }
    }

    pub fn set_last_queue(&self, snapshot: Option<QueueSnapshot>) -> Library {
        Library {
            last_queue: snapshot.map(cap_queue),
            ..self.clone()
        }
    }

    pub fn add_local_files(&self, tracks: &[Track]) -> Library {
        // Imported files may be the missing audio of synced remote-local placeholders.
        let relinked = self.relink_remote_local(tracks);
        let mut files = relinked.local_files.clone();
        for t in tracks {
            if !files.iter().any(|f| f.id == t.id) {
                files.push(t.clone());
            }
        }
        Library {
            local_files: files,
            ..relinked
        }
    }

    /// Replace the stored copies of these local tracks (new tags) wherever they appear: the local
    /// list, likes, playlists and history.
    pub fn refresh_local_tracks(&self, fresh: &[Track]) -> Library {
        let pick = |t: &Track| {
            fresh
                .iter()
                .find(|f| f.id == t.id)
                .cloned()
                .unwrap_or_else(|| t.clone())
        };
        Library {
            local_files: self.local_files.iter().map(pick).collect(),
            liked: self.liked.iter().map(pick).collect(),
            playlists: self
                .playlists
                .iter()
                .map(|p| crate::model::Playlist {
                    tracks: p.tracks.iter().map(pick).collect(),
                    ..p.clone()
                })
                .collect(),
            history: self
                .history
                .iter()
                .map(|h| HistoryEntry {
                    track: pick(&h.track),
                    ..h.clone()
                })
                .collect(),
            ..self.clone()
        }
    }

    pub fn remove_local_file(&self, track_id: &str) -> Library {
        Library {
            local_files: self
                .local_files
                .iter()
                .filter(|t| t.id != track_id)
                .cloned()
                .collect(),
            remote_local: self
                .remote_local
                .iter()
                .filter(|id| id.as_str() != track_id)
                .cloned()
                .collect(),
            ..self.clone()
        }
    }

    pub fn playlist_source(&self, playlist_id: &str) -> Option<&PlaylistSource> {
        self.playlist_sources
            .iter()
            .find(|r| r.playlist_id == playlist_id)
            .map(|r| &r.source)
    }

    pub fn track_origin(&self, track_id: &str) -> Option<&TrackOrigin> {
        self.track_origins
            .iter()
            .find(|r| r.track_id == track_id)
            .map(|r| &r.origin)
    }

    /// True when a track is an unmatched placeholder from an external import.
    pub fn is_unmatched(&self, track_id: &str) -> bool {
        track_id.starts_with("pending:")
            || self
                .track_origin(track_id)
                .is_some_and(|origin| !origin.matched)
    }

    /// True when a local track's metadata came from another device and the file is not here.
    pub fn is_remote_local(&self, track_id: &str) -> bool {
        self.remote_local.iter().any(|id| id == track_id)
    }

    /// Store (replacing any earlier entry) provenance for a playlist.
    pub fn set_playlist_source(&self, playlist_id: &str, source: PlaylistSource) -> Library {
        let mut playlist_sources = self.playlist_sources.clone();
        playlist_sources.retain(|r| r.playlist_id != playlist_id);
        playlist_sources.push(PlaylistSourceRecord {
            playlist_id: playlist_id.into(),
            source,
        });
        Library {
            playlist_sources,
            ..self.clone()
        }
    }

    /// Store (replacing earlier entries) provenance for several tracks.
    pub fn set_track_origins(&self, origins: &[(Id, TrackOrigin)]) -> Library {
        let mut records = self.track_origins.clone();
        for (track_id, origin) in origins {
            records.retain(|r| r.track_id != *track_id);
            records.push(TrackOriginRecord {
                track_id: track_id.clone(),
                origin: origin.clone(),
            });
        }
        Library {
            track_origins: records,
            ..self.clone()
        }
    }

    /// Move synced local placeholders to real local tracks when matching audio files are imported
    /// on this device (same title/artist/duration; the old id cannot exist here).
    pub fn relink_remote_local(&self, fresh: &[Track]) -> Library {
        if self.remote_local.is_empty() || fresh.is_empty() {
            return self.clone();
        }
        let mut next = self.clone();
        let mut used: Vec<String> = vec![];
        for new in fresh {
            if used.iter().any(|u| u == new.id.as_str()) {
                continue;
            }
            let title = normalized_text(&new.title);
            let artists = normalized_text(&new.artists_label());
            let old = next.remote_local.iter().find_map(|old_id| {
                if used.iter().any(|u| u == old_id.as_str()) {
                    return None;
                }
                let old_track = next
                    .local_files
                    .iter()
                    .find(|t| t.id == *old_id)
                    .or_else(|| next.tracks_containing(old_id))
                    .cloned()?;
                let same_title = normalized_text(&old_track.title) == title;
                let same_artists = normalized_text(&old_track.artists_label()) == artists;
                let close_duration = old_track.duration_ms.abs_diff(new.duration_ms) <= 2000;
                (same_title && (artists.is_empty() || same_artists) && close_duration)
                    .then(|| old_id.clone())
            });
            let Some(old_id) = old else { continue };
            used.push(old_id.to_string());
            next = next.replace_track_id(&old_id, new);
            next.remote_local.retain(|id| *id != old_id);
            if old_id != new.id {
                next.relinked.retain(|(old, _)| *old != old_id);
                next.relinked.push((old_id, new.id.clone()));
            }
        }
        next
    }

    /// Link a remote-local placeholder to a freshly downloaded local file by its known old id
    /// (no metadata matching needed: the download came from that exact Desktop track).
    pub fn relink_downloaded(&self, old_id: &str, new: &Track) -> Library {
        if old_id == new.id.as_str() {
            return self.clone();
        }
        self.relink_downloaded_batch(&[(old_id.to_owned(), new.clone())])
    }

    /// Link many remote-local placeholders to freshly downloaded local files in one pass
    /// (`pairs` holds `(old_id, new_track)`). Replaces `relink_downloaded` in bulk download
    /// batches so the whole library is cloned and saved once per batch, not once per track.
    pub fn relink_downloaded_batch(&self, pairs: &[(String, Track)]) -> Library {
        let mut map: std::collections::HashMap<&str, &Track> = std::collections::HashMap::new();
        let mut ordered: Vec<(&str, &Track)> = Vec::new();
        for (old_id, new) in pairs {
            if old_id.as_str() == new.id.as_str() || map.contains_key(old_id.as_str()) {
                continue;
            }
            map.insert(old_id.as_str(), new);
            ordered.push((old_id.as_str(), new));
        }
        if map.is_empty() {
            return self.clone();
        }
        let replace = |t: &Track| {
            map.get(t.id.as_str())
                .map(|new| (*new).clone())
                .unwrap_or_else(|| t.clone())
        };
        let mut local_files: Vec<Track> = self.local_files.iter().map(replace).collect();
        let mut seen = std::collections::HashSet::new();
        local_files.retain(|t| seen.insert(t.id.clone()));
        for (_, new) in &ordered {
            if !local_files.iter().any(|t| t.id == new.id) {
                local_files.push((*new).clone());
            }
        }
        let lyric_offsets = self
            .lyric_offsets
            .iter()
            .map(|(id, ms)| match map.get(id.as_str()) {
                Some(new) => (new.id.clone(), *ms),
                None => (id.clone(), *ms),
            })
            .collect();
        let remote_local = self
            .remote_local
            .iter()
            .filter(|id| !map.contains_key(id.as_str()))
            .cloned()
            .collect();
        let mut relinked: Vec<(Id, Id)> = self
            .relinked
            .iter()
            .filter(|(old, _)| !map.contains_key(old.as_str()))
            .cloned()
            .collect();
        for (old_id, new) in &ordered {
            relinked.push((Id::from(*old_id), new.id.clone()));
        }
        Library {
            playlists: self
                .playlists
                .iter()
                .map(|p| Playlist {
                    tracks: p.tracks.iter().map(replace).collect::<Vec<_>>(),
                    ..p.clone()
                })
                .collect(),
            liked: self.liked.iter().map(replace).collect(),
            history: self
                .history
                .iter()
                .map(|h| HistoryEntry {
                    track: replace(&h.track),
                    ..h.clone()
                })
                .collect(),
            local_files,
            lyric_offsets,
            remote_local,
            relinked,
            ..self.clone()
        }
    }

    /// Find a stored track by id anywhere in the library (local metadata first).
    pub fn find_track(&self, id: &str) -> Option<&Track> {
        self.local_files
            .iter()
            .find(|t| t.id == id)
            .or_else(|| self.tracks_containing(id))
    }

    fn tracks_containing(&self, id: &str) -> Option<&Track> {
        self.liked
            .iter()
            .find(|t| t.id == id)
            .or_else(|| {
                self.playlists
                    .iter()
                    .flat_map(|p| p.tracks.iter())
                    .find(|t| t.id == id)
            })
            .or_else(|| self.history.iter().map(|h| &h.track).find(|t| t.id == id))
    }

    fn replace_track_id(&self, old_id: &str, new: &Track) -> Library {
        let replace = |t: &Track| if t.id == old_id { new.clone() } else { t.clone() };
        let mut local_files: Vec<Track> = self.local_files.iter().map(replace).collect();
        let mut seen = std::collections::HashSet::new();
        local_files.retain(|t| seen.insert(t.id.clone()));
        if !local_files.iter().any(|t| t.id == new.id) {
            local_files.push(new.clone());
        }
        let lyric_offsets = self
            .lyric_offsets
            .iter()
            .map(|(id, ms)| {
                if id == old_id {
                    (new.id.clone(), *ms)
                } else {
                    (id.clone(), *ms)
                }
            })
            .collect();
        Library {
            playlists: self
                .playlists
                .iter()
                .map(|p| Playlist {
                    tracks: p
                        .tracks
                        .iter()
                        .map(replace)
                        .collect::<Vec<_>>(),
                    ..p.clone()
                })
                .collect(),
            liked: self.liked.iter().map(replace).collect(),
            history: self
                .history
                .iter()
                .map(|h| HistoryEntry {
                    track: replace(&h.track),
                    ..h.clone()
                })
                .collect(),
            local_files,
            lyric_offsets,
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod relink_batch_tests {
    use super::*;

    fn track(id: &str, title: &str) -> Track {
        Track {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    #[test]
    fn batch_relink_matches_sequential_and_updates_every_surface_once() {
        let old_a = "local-a";
        let old_b = "local-b";
        let old_c = "local-c";
        let new_a = track("local-new-a", "A");
        let new_b = track("local-new-b", "B");
        let lib = Library {
            playlists: vec![Playlist {
                id: "p1".into(),
                name: "List".into(),
                tracks: vec![track(old_a, "A"), track(old_b, "B"), track(old_c, "C")],
                ..Default::default()
            }],
            liked: vec![track(old_b, "B"), track(old_a, "A")],
            history: vec![HistoryEntry {
                track: track(old_a, "A"),
                played_at_ms: 1,
                ..Default::default()
            }],
            local_files: vec![track(old_a, "A"), track(old_b, "B"), track(old_c, "C")],
            remote_local: vec![old_a.into(), old_b.into(), old_c.into()],
            lyric_offsets: vec![(old_a.into(), 500)],
            ..Default::default()
        };
        let pairs = vec![
            (old_a.to_owned(), new_a.clone()),
            (old_b.to_owned(), new_b.clone()),
        ];
        let batch = lib.relink_downloaded_batch(&pairs);
        let sequential = lib
            .relink_downloaded(old_a, &new_a)
            .relink_downloaded(old_b, &new_b);
        assert_eq!(batch, sequential, "batch == repeated single relinks");
        assert_eq!(batch.remote_local, vec![Id::from(old_c)]);
        assert_eq!(batch.lyric_offsets, vec![(new_a.id.clone(), 500)]);
        assert_eq!(
            batch.playlists[0]
                .tracks
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec![new_a.id.as_str(), new_b.id.as_str(), old_c]
        );
        assert_eq!(
            batch.liked.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec![new_b.id.as_str(), new_a.id.as_str()]
        );
        assert_eq!(batch.history[0].track.id, new_a.id);
        assert_eq!(
            batch.local_files.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec![new_a.id.as_str(), new_b.id.as_str(), old_c]
        );
        assert_eq!(
            batch.relinked,
            vec![
                (Id::from(old_a), new_a.id.clone()),
                (Id::from(old_b), new_b.id.clone())
            ]
        );

        // Self-mapping and empty batches are no-ops.
        assert_eq!(
            batch.relink_downloaded_batch(&[(new_a.id.to_string(), new_a.clone())]),
            batch
        );
        assert_eq!(lib.relink_downloaded_batch(&[]), lib);
    }
}

/// Lowercase alphanumeric words, for matching a local file to a synced placeholder.
fn normalized_text(s: &str) -> String {
    let mut out = String::new();
    for c in crate::util::fold(s).chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// Fresh random id for a user playlist.
pub fn new_id() -> Id {
    uuid::Uuid::new_v4().to_string().into()
}

/// Unix time in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

// Local-only tests (see build.rs); `include!` keeps rustfmt from looking for the file.
#[cfg(all(test, private_tests))]
mod skip_tests {
    include!("library_skip_tests.rs");
}

// Local-only tests (see build.rs).
#[cfg(all(test, private_tests))]
mod offset_tests {
    include!("library_offset_tests.rs");
}
