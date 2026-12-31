//! UI for saving PC-local audio on the device: the post-sync/re-openable offer dialog and the
//! "From PC" section in the downloads tab. All downloading logic lives in
//! `features::pc_downloads`; this module only renders manifest summaries and builds a job plan.

use dioxus::prelude::*;

use crate::backend::api;
use crate::features::pc_downloads::{self, Job, JobState, PlannedJob, JOBS};
use crate::i18n::{t, t_args};
use crate::store::Library;
use crate::sync::media_client::MediaClient;
use crate::sync::protocol::MediaManifestResponse;
use crate::sync::state::SyncState;
use crate::sync::SyncError;
use crate::ui::{
    toast, Button, ButtonVariant, Dialog, DialogSize, IconButton, IconButtonSize, Select,
    SelectOption, Spinner, Switch,
};

/// The offer dialog is opened automatically after a successful sync and re-openable from
/// Settings → Storage and the "From PC" section of Downloads.
pub static OFFER_OPEN: GlobalSignal<bool> = Signal::global(|| false);

pub fn open_offer() {
    *OFFER_OPEN.write() = true;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferItem {
    pub old_id: String,
    pub title: String,
    pub size: u64,
    pub ext: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OfferSelection {
    pub items: Vec<OfferItem>,
    pub bytes: u64,
}

impl OfferSelection {
    fn new(items: Vec<OfferItem>) -> Self {
        let bytes = items.iter().map(|i| i.size).sum();
        Self { items, bytes }
    }

    pub fn count(&self) -> usize {
        self.items.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferPlaylist {
    pub id: String,
    pub name: String,
    pub selection: OfferSelection,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OfferData {
    /// All remote-local placeholders that exist on the PC and can be downloaded.
    pub all: OfferSelection,
    /// Those of them that are in liked tracks.
    pub liked: OfferSelection,
    /// Playlists that contain at least one downloadable PC-local placeholder.
    pub playlists: Vec<OfferPlaylist>,
    /// Placeholders whose files are missing/unsupported on the PC.
    pub missing: usize,
    pub free: Option<u64>,
}

impl OfferData {
    pub fn selection(&self, choice: &str) -> &OfferSelection {
        if choice == "liked" {
            &self.liked
        } else if let Some(id) = choice.strip_prefix("playlist:") {
            self.playlists
                .iter()
                .find(|p| p.id == id)
                .map(|p| &p.selection)
                .unwrap_or(&self.all)
        } else {
            &self.all
        }
    }

    pub fn fits(&self, selection: &OfferSelection) -> bool {
        self.free
            .is_none_or(|free| pc_downloads::space_ok(free, selection.bytes))
    }
}

/// Build the offer from the phone's remote-local placeholders and the PC manifest. Pure and
/// tested: only `available` files with a non-zero size and a whitelisted extension are offered;
/// the rest are counted in `missing`.
pub fn build_offer(
    library: &Library,
    manifest: &MediaManifestResponse,
    free: Option<u64>,
) -> OfferData {
    let mut items = Vec::new();
    let mut missing = 0usize;
    for id in &library.remote_local {
        let Some(entry) = manifest.files.get(id.as_str()) else {
            missing += 1;
            continue;
        };
        let allowed = crate::backend::media::LOCAL_EXTENSIONS
            .contains(&entry.ext.to_ascii_lowercase().as_str());
        if !entry.available || entry.size == 0 || !allowed {
            missing += 1;
            continue;
        }
        let title = library
            .find_track(id.as_str())
            .map(|track| track.title.to_string())
            .unwrap_or_else(|| id.to_string());
        items.push(OfferItem {
            old_id: id.to_string(),
            title,
            size: entry.size,
            ext: entry.ext.to_ascii_lowercase(),
        });
    }
    let liked: Vec<OfferItem> = items
        .iter()
        .filter(|item| {
            library
                .liked
                .iter()
                .any(|track| track.id.as_str() == item.old_id)
        })
        .cloned()
        .collect();
    let playlists: Vec<OfferPlaylist> = library
        .playlists
        .iter()
        .filter_map(|playlist| {
            let selected: Vec<OfferItem> = items
                .iter()
                .filter(|item| {
                    playlist
                        .tracks
                        .iter()
                        .any(|track| track.id.as_str() == item.old_id)
                })
                .cloned()
                .collect();
            (!selected.is_empty()).then(|| OfferPlaylist {
                id: playlist.id.to_string(),
                name: playlist.name.to_string(),
                selection: OfferSelection::new(selected),
            })
        })
        .collect();
    OfferData {
        all: OfferSelection::new(items),
        liked: OfferSelection::new(liked),
        playlists,
        missing,
        free,
    }
}

/// Convert the chosen offer slice into the engine's job plan (sizes/ext from the manifest).
pub fn plan_for(selection: &OfferSelection) -> Vec<PlannedJob> {
    selection
        .items
        .iter()
        .map(|item| PlannedJob {
            old_id: item.old_id.clone(),
            title: item.title.clone(),
            total_size: item.size,
            ext: item.ext.clone(),
        })
        .collect()
}

#[cfg(target_os = "android")]
async fn free_space_opt(dir: &std::path::Path) -> Option<u64> {
    crate::platform::android::free_space(dir).await
}

#[cfg(not(target_os = "android"))]
async fn free_space_opt(_dir: &std::path::Path) -> Option<u64> {
    None
}

async fn fetch_offer() -> Result<OfferData, String> {
    let dir = api::data_dir();
    let state = SyncState::load(&dir);
    if state.media_server.is_none() {
        return Err("pc.offer.no_sync".to_owned());
    }
    let client = MediaClient::from_state(&state).ok_or_else(|| "pc.offer.no_sync".to_owned())?;
    let manifest = client.manifest().await.map_err(|err| match err {
        SyncError::Network(_) | SyncError::NoNetwork | SyncError::Timeout => {
            "sync.download.no_server".to_owned()
        }
        other => other.key().to_owned(),
    })?;
    let library = crate::store::library().get();
    let free = free_space_opt(&dir).await;
    Ok(build_offer(&library, &manifest, free))
}

pub fn size_text(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else if mb >= 10.0 {
        format!("{:.0} MB", mb)
    } else {
        format!("{:.1} MB", mb)
    }
}

#[component]
pub fn PcOfferDialog() -> Element {
    let open = OFFER_OPEN();
    if !open {
        return rsx! {};
    }
    rsx! {
        Dialog {
            open,
            on_close: move |_| *OFFER_OPEN.write() = false,
            title: t("pc.offer.title"),
            size: DialogSize::Md,
            PcOfferBody {}
        }
    }
}

#[component]
fn PcOfferBody() -> Element {
    let mut offer = use_resource(fetch_offer);
    let mut choice = use_signal(|| "all".to_string());
    let mut wifi = use_signal(pc_downloads::wifi_only);
    let state = offer.read().clone();
    match state {
        None => rsx! {
            div { class: "flex items-center gap-3 py-4",
                Spinner { size: 20, label: t("pc.offer.loading") }
                p { class: "text-sm text-muted", {t("pc.offer.loading")} }
            }
        },
        Some(Err(key)) => rsx! {
            div { class: "flex flex-col gap-3 py-2",
                p { class: "text-sm text-muted", {t(&key)} }
                div { class: "flex justify-end gap-2",
                    Button {
                        variant: ButtonVariant::Ghost,
                        onclick: move |_| *OFFER_OPEN.write() = false,
                        {t("common.cancel")}
                    }
                    Button {
                        variant: ButtonVariant::Secondary,
                        icon: "refresh-cw",
                        onclick: move |_| offer.restart(),
                        {t("common.retry")}
                    }
                }
            }
        },
        Some(Ok(data)) => {
            let options: Vec<SelectOption> = offer_options(&data);
            let current = if choice() == "liked"
                || data
                    .playlists
                    .iter()
                    .any(|p| format!("playlist:{}", p.id) == choice())
            {
                choice()
            } else {
                "all".to_owned()
            };
            let selected = data.selection(&current).clone();
            let count = selected.count();
            let fits = data.fits(&selected);
            let planned = plan_for(&selected);
            let total_text = size_text(data.all.bytes);
            let summary = t_args(
                "pc.offer.summary",
                &[
                    ("count", &data.all.count().to_string()),
                    ("size", &total_text),
                ],
            );
            let selected_text = t_args(
                "pc.offer.selected",
                &[("count", &count.to_string()), ("size", &size_text(selected.bytes))],
            );
            let free_text = data
                .free
                .map(|free| t_args("pc.offer.free", &[("size", &size_text(free))]));
            let no_space = data.free.and_then(|free| {
                (!fits).then(|| {
                    let need = selected.bytes.saturating_add(pc_downloads::SPACE_MARGIN_BYTES);
                    t_args(
                        "pc.offer.no_space",
                        &[("need", &size_text(need)), ("free", &size_text(free))],
                    )
                })
            });
            let missing_text = (data.missing > 0).then(|| {
                t_args(
                    "pc.offer.missing",
                    &[("count", &data.missing.to_string())],
                )
            });
            let nothing = data.all.count() == 0;
            let start_enabled = count > 0 && fits;
            let on_start = move |_| {
                pc_downloads::set_wifi_only(wifi());
                let added = pc_downloads::enqueue_plan(&planned);
                if added > 0 {
                    *OFFER_OPEN.write() = false;
                    toast(t_args(
                        "pc.offer.queued",
                        &[("count", &added.to_string())],
                    ));
                } else {
                    toast(t("pc.offer.nothing"));
                }
            };
            rsx! {
                div { class: "flex flex-col gap-3 py-1",
                    p { class: "text-sm font-medium text-fg", {summary} }
                    if let Some(text) = free_text {
                        p { class: "text-sm text-muted", {text} }
                    }
                    if let Some(text) = missing_text {
                        p { class: "text-xs text-muted", {text} }
                    }
                    if nothing {
                        p { class: "rounded-md bg-surface p-2 text-sm text-muted", {t("pc.offer.nothing")} }
                    } else {
                        div { class: "flex flex-col gap-1.5",
                            p { class: "text-xs font-semibold text-muted", {t("pc.offer.select")} }
                            Select {
                                options,
                                value: current,
                                aria_label: t("pc.offer.select"),
                                on_change: move |v: String| choice.set(v),
                            }
                        }
                        p { class: "text-sm text-fg", {selected_text} }
                        if let Some(text) = no_space {
                            p { class: "text-sm font-medium text-danger-text", {text} }
                        }
                        div { class: "flex items-center justify-between gap-3 rounded-lg border border-line bg-surface px-3 py-2",
                            span { class: "text-sm text-fg", {t("pc.offer.wifi_only")} }
                            Switch {
                                checked: wifi(),
                                label: t("pc.offer.wifi_only"),
                                on_change: move |v: bool| {
                                    wifi.set(v);
                                    pc_downloads::set_wifi_only(v);
                                },
                            }
                        }
                    }
                    div { class: "flex justify-end gap-2 pt-1",
                        Button {
                            variant: ButtonVariant::Ghost,
                            onclick: move |_| *OFFER_OPEN.write() = false,
                            {t("pc.offer.close")}
                        }
                        Button {
                            variant: ButtonVariant::Primary,
                            icon: "download",
                            disabled: !start_enabled,
                            onclick: on_start,
                            {t("pc.offer.start")}
                        }
                    }
                }
            }
        }
    }
}

fn offer_options(data: &OfferData) -> Vec<SelectOption> {
    let mut options = vec![SelectOption {
        value: "all".to_owned(),
        label: t_args(
            "pc.offer.all",
            &[("count", &data.all.count().to_string())],
        ),
        icon: None,
        image: None,
    }];
    if data.liked.count() > 0 {
        options.push(SelectOption {
            value: "liked".to_owned(),
            label: t_args(
                "pc.offer.liked",
                &[("count", &data.liked.count().to_string())],
            ),
            icon: None,
            image: None,
        });
    }
    for playlist in &data.playlists {
        options.push(SelectOption {
            value: format!("playlist:{}", playlist.id),
            label: t_args(
                "pc.offer.playlist",
                &[
                    ("name", &playlist.name),
                    ("count", &playlist.selection.count().to_string()),
                ],
            ),
            icon: None,
            image: None,
        });
    }
    options
}

/// Settings → Storage card: re-open the offer at any time after the first sync.
#[component]
pub fn PcAudioCard() -> Element {
    if !cfg!(ow_mobile) {
        return rsx! {};
    }
    let active = {
        let jobs = JOBS.read();
        jobs.iter()
            .filter(|job| {
                matches!(
                    job.state,
                    JobState::Queued
                        | JobState::Downloading
                        | JobState::WaitingForPc
                        | JobState::Paused
                )
            })
            .count()
    };
    let help = if active > 0 {
        t_args("pc.section.help_active", &[("count", &active.to_string())])
    } else {
        t("pc.section.help")
    };
    rsx! {
        super::settings::rows::Card { class: "mt-5",
            super::settings::rows::Row { label: t("pc.section.title"), help,
                Button {
                    variant: ButtonVariant::Secondary,
                    icon: "download",
                    onclick: move |_| open_offer(),
                    {t("pc.section.button")}
                }
            }
        }
    }
}

/// "From PC" section in Library → Downloads: queue progress and controls.
#[component]
pub fn PcDownloadsPanel() -> Element {
    if !cfg!(ow_mobile) {
        return rsx! {};
    }
    let jobs: Vec<Job> = JOBS.read().clone();
    let wifi = pc_downloads::wifi_only();
    let queue_count = jobs.len();
    let waiting = jobs
        .iter()
        .filter(|j| matches!(j.state, JobState::WaitingForPc | JobState::Error))
        .count();
    let paused = jobs.iter().any(|j| j.state == JobState::Paused);
    let active = jobs.iter().any(|j| {
        matches!(
            j.state,
            JobState::Queued | JobState::Downloading | JobState::WaitingForPc | JobState::Paused
        )
    });
    let total: u64 = jobs.iter().map(|j| j.total_size).sum();
    let done: u64 = jobs.iter().map(|j| j.bytes).sum();
    let percent = (total > 0).then(|| ((done.min(total) * 100) / total) as u32);
    let visible: Vec<Job> = jobs.iter().take(60).cloned().collect();
    let hidden = queue_count.saturating_sub(visible.len());
    let remaining = total.saturating_sub(done);
    let large_queue_hint = if queue_count >= 8 || remaining >= 1024 * 1024 * 1024 {
        // Conservative 2 MB/s LAN estimate; only a rough duration hint for the user.
        let minutes = ((remaining as f64) / (2.0 * 1024.0 * 1024.0) / 60.0)
            .ceil()
            .max(1.0) as u64;
        Some(t_args(
            "pc.jobs.large_queue",
            &[("total", &size_text(remaining)), ("minutes", &minutes.to_string())],
        ))
    } else {
        None
    };
    rsx! {
        section {
            class: "mb-6 flex flex-col gap-3 rounded-lg border border-line bg-surface p-4",
            "aria-label": t("pc.jobs.title"),
            div { class: "flex flex-wrap items-center gap-2",
                div { class: "min-w-0 flex-1",
                    h3 { class: "font-semibold text-fg", {t("pc.jobs.title")} }
                    if queue_count > 0 {
                        p { class: "text-xs tabular-nums text-muted",
                            {t_args("pc.jobs.queue_count", &[("count", &queue_count.to_string())])}
                            if total > 0 {
                                " · "
                                {t_args("pc.jobs.progress", &[("done", &size_text(done.min(total))), ("total", &size_text(total))])}
                            }
                        }
                    } else {
                        p { class: "text-xs text-muted", {t("pc.jobs.empty")} }
                    }
                }
                Button {
                    variant: ButtonVariant::Secondary,
                    icon: "download",
                    onclick: move |_| open_offer(),
                    {t("pc.jobs.choose")}
                }
            }
            if queue_count > 0 {
                if let Some(p) = percent {
                    div { class: "h-1 overflow-hidden rounded-full bg-line", "aria-hidden": "true",
                        div { class: "ow-accent-fill h-full rounded-full", style: "width: {p}%" }
                    }
                }
                div { class: "flex flex-wrap gap-2",
                    if active {
                        if paused {
                            Button {
                                variant: ButtonVariant::Secondary,
                                icon: "play",
                                onclick: move |_| pc_downloads::resume_all(),
                                {t("downloads.queue.resume")}
                            }
                        } else {
                            Button {
                                variant: ButtonVariant::Secondary,
                                icon: "pause",
                                onclick: move |_| pc_downloads::pause_all(),
                                {t("downloads.queue.pause")}
                            }
                        }
                        Button {
                            variant: ButtonVariant::Ghost,
                            icon: "x",
                            onclick: move |_| pc_downloads::cancel_all(),
                            {t("downloads.cancel_all")}
                        }
                    }
                    if waiting > 0 {
                        Button {
                            variant: ButtonVariant::Ghost,
                            icon: "refresh-cw",
                            onclick: move |_| {
                                pc_downloads::retry_all();
                            },
                            {t("downloads.queue.retry_all")}
                        }
                    }
                }
                ul { class: "max-h-96 divide-y divide-line overflow-y-auto",
                    for job in visible {
                        JobRow { key: "{job.old_id}", job }
                    }
                }
                if hidden > 0 {
                    p { class: "text-xs text-muted",
                        {t_args("pc.jobs.more", &[("count", &hidden.to_string())])}
                    }
                }
                if wifi {
                    p { class: "text-xs text-muted", {t("pc.jobs.wifi_only_note")} }
                }
                if let Some(hint) = large_queue_hint {
                    p { class: "text-xs text-muted", {hint} }
                }
                p { class: "text-xs text-muted", {t("pc.jobs.battery_note")} }
            }
        }
    }
}

fn job_state_text(job: &Job) -> String {
    match job.state {
        JobState::Queued => t("pc.jobs.status.queued"),
        JobState::Downloading => {
            if job.total_size > 0 {
                format!(
                    "{} · {} / {}",
                    t("downloads.queue.downloading"),
                    size_text(job.bytes),
                    size_text(job.total_size)
                )
            } else {
                t("downloads.queue.downloading")
            }
        }
        JobState::Paused => match job.error_text() {
            Some(err) => format!("{} · {}", t("downloads.queue.paused"), err),
            None => t("downloads.queue.paused"),
        },
        JobState::WaitingForPc => t("pc.jobs.status.waiting"),
        JobState::Error => job
            .error_text()
            .unwrap_or_else(|| t("downloads.queue.failed")),
        JobState::Done => t("pc.jobs.status.saving"),
    }
}

#[component]
fn JobRow(job: Job) -> Element {
    let title = job.title.clone();
    let state_text = job_state_text(&job);
    let percent = (job.total_size > 0)
        .then(|| ((job.bytes.min(job.total_size) * 100) / job.total_size) as u32);
    let can_retry = matches!(
        job.state,
        JobState::Error | JobState::WaitingForPc | JobState::Paused
    );
    let can_remove = job.state != JobState::Done;
    let retry_id = job.old_id.clone();
    let remove_id = job.old_id.clone();
    rsx! {
        li { class: "flex items-center gap-2 py-2",
            div { class: "min-w-0 flex-1",
                p { class: "truncate text-sm font-medium text-fg", "{title}" }
                p { class: "truncate text-xs text-muted", "{state_text}" }
                if let Some(p) = percent {
                    div { class: "mt-1 flex items-center gap-2",
                        div { class: "h-1 flex-1 overflow-hidden rounded-full bg-line", "aria-hidden": "true",
                            div { class: "ow-accent-fill h-full rounded-full", style: "width: {p}%" }
                        }
                        span { class: "text-xs tabular-nums text-muted", "{p}%" }
                    }
                }
            }
            if can_retry {
                IconButton {
                    icon: "refresh-cw",
                    label: t("downloads.queue.retry"),
                    size: IconButtonSize::Sm,
                    onclick: move |_| {
                        pc_downloads::retry(&retry_id);
                    }
                }
            }
            if can_remove {
                IconButton {
                    icon: "x",
                    label: t("downloads.queue.remove"),
                    size: IconButtonSize::Sm,
                    onclick: move |_| {
                        pc_downloads::cancel_job(&remove_id);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Playlist, Track};
    use crate::sync::protocol::{MediaManifestEntry, MediaManifestResponse};
    use std::collections::BTreeMap;

    fn track(id: &str, title: &str) -> Track {
        Track {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    fn entry(size: u64, ext: &str, available: bool) -> MediaManifestEntry {
        MediaManifestEntry {
            size,
            ext: ext.into(),
            available,
            mtime_ms: 1,
        }
    }

    #[test]
    fn offer_builds_all_liked_playlists_and_missing_counts() {
        let a = track("local-a", "Alpha");
        let b = track("local-b", "Beta");
        let c = track("local-c", "Gamma");
        let lib = Library {
            local_files: vec![a.clone(), b.clone(), c.clone()],
            remote_local: vec![
                "local-a".into(),
                "local-b".into(),
                "local-c".into(),
                "local-d".into(),
            ],
            liked: vec![b.clone()],
            playlists: vec![
                Playlist {
                    id: "p1".into(),
                    name: "Road".into(),
                    tracks: vec![a.clone(), c.clone()],
                    ..Default::default()
                },
                Playlist {
                    id: "p2".into(),
                    name: "Fav".into(),
                    tracks: vec![b.clone()],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut files = BTreeMap::new();
        files.insert("local-a".into(), entry(1_000_000, "mp3", true));
        files.insert("local-b".into(), entry(2_000_000, "flac", true));
        files.insert("local-c".into(), entry(500, "mp3", false));
        files.insert("local-d".into(), entry(100, "exe", true));
        let manifest = MediaManifestResponse { files };

        let free = 3 * 1024 * 1024;
        let offer = build_offer(&lib, &manifest, Some(free));
        assert_eq!(offer.all.count(), 2, "only available allowed files");
        assert_eq!(offer.all.bytes, 3_000_000);
        assert_eq!(offer.missing, 2, "unavailable + disallowed ext");
        assert_eq!(offer.liked.count(), 1);
        assert_eq!(offer.liked.items[0].old_id, "local-b");
        assert_eq!(offer.playlists.len(), 2);
        assert_eq!(offer.playlists[0].selection.count(), 1);
        assert_eq!(offer.playlists[0].selection.items[0].old_id, "local-a");
        assert_eq!(offer.playlists[1].selection.items[0].old_id, "local-b");
        assert_eq!(offer.selection("liked").count(), 1);
        assert_eq!(offer.selection("playlist:p1").count(), 1);
        assert_eq!(offer.selection("unknown").count(), 2, "falls back to all");
        // 3 MB + 8 MiB reserve does not fit in 3 MiB free; without a manifest free value
        // (desktop/no bridge) the preflight is skipped.
        assert!(!offer.fits(&offer.all));
        assert!(build_offer(&lib, &manifest, None).fits(&offer.all));

        let plan = plan_for(&offer.selection("liked"));
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].old_id, "local-b");
        assert_eq!(plan[0].total_size, 2_000_000);
        assert_eq!(plan[0].ext, "flac");
    }
}
