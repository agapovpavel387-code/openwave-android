//! Persistent download engine for PC-local audio files from the Desktop media server.
//!
//! One sequential queue lives in `pc-downloads.json` (`schema_version: 1`, additive serde
//! defaults). Rust owns states, persistence, retries and batch relinking; Kotlin only hosts the
//! foreground service later. Completed jobs are relinked in batches: one `add_local_files` call,
//! one `update_library` call and one `library.json` flush per batch instead of one write per
//! track (933 placeholders must not mean 933 full library rewrites).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::backend::{api, Coded};
use crate::features::tracks::state::update_library;
use crate::i18n::{t, t_args};
use crate::model::Track;
use crate::player::controller;
use crate::store::persist::{self, Read};
use crate::sync::media_client::{MediaClient, ResumeState};
use crate::sync::state::SyncState;
use crate::sync::SyncError;
use crate::ui::{toast, toast_error, toast_success};

pub const QUEUE_FILE: &str = "pc-downloads.json";
const SCHEMA_VERSION: u32 = 1;
/// Completed jobs are relinked in batches of at most this many tracks.
pub const BATCH_MAX: usize = 32;
/// Queue checkpoint cadence while chunks stream in (state changes always persist).
pub const PERSIST_EVERY_BYTES: u64 = 8 * 1024 * 1024;
/// Keep a small reserve so the device is not filled to the last byte.
pub const SPACE_MARGIN_BYTES: u64 = 8 * 1024 * 1024;
/// UI progress updates are throttled to keep the job list from re-rendering per chunk.
const PUBLISH_EVERY: Duration = Duration::from_millis(120);

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

/// Queue snapshot for the UI ("С ПК" section / settings badge).
pub static JOBS: GlobalSignal<Vec<Job>> = Signal::global(Vec::new);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    #[default]
    Queued,
    Downloading,
    Paused,
    WaitingForPc,
    Error,
    /// File is on disk, waiting for the batch relink into the library.
    Done,
}

/// One queued PC-local track. `title` is a minimal snapshot so the list/errors work even when
/// the library placeholder disappears (see C2: a missing placeholder becomes an explicit
/// `Error("sync.download.source_gone")`, never a silent drop).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    pub old_id: String,
    pub title: String,
    pub state: JobState,
    pub bytes: u64,
    pub total_size: u64,
    pub ext: String,
    pub error: Option<String>,
    pub attempts: u32,
}

impl Job {
    pub fn new(track: &Track) -> Self {
        Self {
            old_id: track.id.to_string(),
            title: track.title.to_string(),
            ..Self::default()
        }
    }

    /// Localized text for a stored error key (or the raw API message).
    pub fn error_text(&self) -> Option<String> {
        self.error.as_deref().map(|key| {
            if key.starts_with("sync.") {
                t(key)
            } else {
                key.to_owned()
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueDoc {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub jobs: Vec<Job>,
    /// Offer/queue preference: wait for unmetered Wi-Fi instead of downloading over mobile data.
    #[serde(default)]
    pub wifi_only: bool,
}

impl Default for QueueDoc {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            jobs: Vec::new(),
            wifi_only: false,
        }
    }
}

/// Sequential scan result for the single worker (C3: one active download at a time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scan {
    Run(usize),
    /// The first unfinished job is waiting for the PC; stop until it is retried.
    Blocked,
    Idle,
}

impl QueueDoc {
    fn sanitize(&mut self) {
        self.schema_version = SCHEMA_VERSION;
        let mut seen = HashSet::new();
        self.jobs.retain(|j| {
            !j.old_id.is_empty()
                && j.old_id.len() <= 128
                && !j.old_id.contains(['/', '\\', ':'])
                && seen.insert(j.old_id.clone())
        });
    }

    /// Interrupted `Downloading`/`WaitingForPc` jobs become `Queued` after a app restart so the
    /// queue resumes; `Paused` stays paused, `Error` stays visible until retried, `Done` waits
    /// for its batch relink (handled in [`boot`]).
    fn recover_after_restart(mut self) -> Self {
        for job in &mut self.jobs {
            if matches!(job.state, JobState::Downloading | JobState::WaitingForPc) {
                job.state = JobState::Queued;
                job.error = None;
            }
        }
        self
    }

    fn scan(&self) -> Scan {
        for (i, job) in self.jobs.iter().enumerate() {
            match job.state {
                JobState::Queued | JobState::Downloading => return Scan::Run(i),
                JobState::WaitingForPc => return Scan::Blocked,
                _ => {}
            }
        }
        Scan::Idle
    }
}

/// Load `pc-downloads.json`; missing/old/partial files decode additively. A file written by a
/// newer schema is backed up (`.vN.bak`) and not interpreted.
pub fn load_queue(dir: &Path) -> QueueDoc {
    match persist::read_json(dir, QUEUE_FILE) {
        Read::Missing => QueueDoc::default(),
        Read::Value(value) => match serde_json::from_value::<QueueDoc>(value.clone()) {
            Ok(doc) if doc.schema_version > SCHEMA_VERSION => {
                let _ = persist::copy_backup(
                    &dir.join(QUEUE_FILE),
                    &format!("v{}.bak", doc.schema_version),
                );
                QueueDoc::default()
            }
            Ok(mut doc) => {
                doc.sanitize();
                doc
            }
            Err(_) => {
                let _ = persist::backup(&dir.join(QUEUE_FILE), "corrupt");
                QueueDoc::default()
            }
        },
        Read::Corrupt { .. } => QueueDoc::default(),
        Read::Unreadable { .. } => QueueDoc::default(),
    }
}

/// Atomic write of the queue file (`persist::write_atomic`: temp + fsync + rename).
pub fn save_queue(dir: &Path, doc: &QueueDoc) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(doc).map_err(|e| std::io::Error::other(e.to_string()))?;
    persist::write_atomic(dir, QUEUE_FILE, &bytes)
}

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| crate::backend::media::LOCAL_EXTENSIONS.contains(&e.as_str()))
        .unwrap_or_default()
}

/// Find the finished audio file for `old_id` in `imports/` (ignores `.part` and foreign files).
pub fn final_path_for(dir: &Path, old_id: &str, ext: &str) -> Option<PathBuf> {
    if old_id.is_empty() || old_id.len() > 128 || old_id.contains(['/', '\\', ':']) {
        return None;
    }
    if !ext.is_empty()
        && crate::backend::media::LOCAL_EXTENSIONS.contains(&ext)
        && dir.join("imports").join(format!("{old_id}.{ext}")).is_file()
    {
        return Some(dir.join("imports").join(format!("{old_id}.{ext}")));
    }
    let imports = dir.join("imports");
    let entries = std::fs::read_dir(imports).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem != old_id {
            continue;
        }
        let ext = ext_of(&path);
        if !ext.is_empty() {
            return Some(path);
        }
    }
    None
}

#[derive(Clone, Debug)]
struct Completed {
    old_id: String,
    title: String,
    path: PathBuf,
}

#[derive(Default)]
struct Engine {
    dir: Option<PathBuf>,
    doc: QueueDoc,
    booted: bool,
    halted: bool,
    running: bool,
    cancel: Option<CancellationToken>,
    batch: Vec<Completed>,
    /// In-memory play contexts for interactive taps ("download and play").
    play_after: HashMap<String, (Vec<Track>, usize)>,
    /// Interactive jobs that get per-track start/done/error toasts; bulk jobs stay quiet.
    notify: HashSet<String>,
    /// Throttle for progress signal writes.
    last_publish: Option<Instant>,
    /// Dedupe/throttle for JNI service/notification snapshots (Android only).
    last_service_payload: Option<String>,
    last_service_key: Option<String>,
    last_service_push: Option<Instant>,
}

static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();

fn lock() -> MutexGuard<'static, Engine> {
    ENGINE
        .get_or_init(|| Mutex::new(Engine::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn publish(jobs: Vec<Job>) {
    *JOBS.write() = jobs;
    #[cfg(target_os = "android")]
    sync_download_service();
}

fn save_engine(engine: &Engine) {
    if engine.halted {
        return;
    }
    let Some(dir) = engine.dir.as_ref() else {
        return;
    };
    if let Err(err) = save_queue(dir, &engine.doc) {
        eprintln!("OpenWave: cannot save {QUEUE_FILE}: {err}");
    }
}

fn has_work(engine: &Engine) -> bool {
    !engine.batch.is_empty() || engine.doc.jobs.iter().any(|j| j.state == JobState::Queued)
}

/// Free-space preflight (C5): a job must fit with a small reserve; when the size is not known
/// yet we still require at least the reserve to be free.
pub fn space_ok(free: u64, total_size: u64) -> bool {
    let needed = if total_size > 0 {
        total_size.saturating_add(SPACE_MARGIN_BYTES)
    } else {
        SPACE_MARGIN_BYTES
    };
    free >= needed
}

/// Persist the queue every ~8 MiB of progress (plus on every state change).
pub fn should_persist_progress(old_bytes: u64, new_bytes: u64) -> bool {
    new_bytes >= old_bytes
        && new_bytes / PERSIST_EVERY_BYTES > old_bytes / PERSIST_EVERY_BYTES
}

#[cfg(target_os = "android")]
async fn free_space_bytes(dir: &Path) -> Option<u64> {
    crate::platform::android::free_space(dir).await
}

#[cfg(not(target_os = "android"))]
async fn free_space_bytes(_dir: &Path) -> Option<u64> {
    None
}

fn log_download(event: &str, id: &str, offset: u64, total: u64) {
    crate::logging::info_data(
        "pc_download",
        event,
        serde_json::json!({ "id": id, "offset": offset, "total": total }),
    );
    #[cfg(target_os = "android")]
    crate::platform::android::log_pc_download(event, id, offset, total);
    #[cfg(not(target_os = "android"))]
    let _ = (event, id, offset, total);
}

/// Whether transfers are allowed under the current network state ("only over Wi-Fi" requires
/// an unmetered Wi-Fi/ethernet transport, not mobile data).
pub fn network_allowed(wifi_only: bool, online: bool, wifi_ok: bool) -> bool {
    online && (!wifi_only || wifi_ok)
}

/// Stable pause key when the network forbids transfers; `None` when allowed.
pub fn network_pause_key(wifi_only: bool, online: bool, wifi_ok: bool) -> Option<&'static str> {
    if !online {
        Some("sync.download.no_network")
    } else if !network_allowed(wifi_only, online, wifi_ok) {
        Some("sync.download.wifi_wait")
    } else {
        None
    }
}

/// Pause every active/waiting job for a network pause key, preserving bytes and `.part` for resume.
/// Returns whether anything changed.
#[cfg(any(target_os = "android", test))]
fn pause_jobs_for_network(doc: &mut QueueDoc, key: &str) -> bool {
    let mut changed = false;
    for job in &mut doc.jobs {
        if matches!(
            job.state,
            JobState::Queued | JobState::Downloading | JobState::WaitingForPc
        ) {
            job.state = JobState::Paused;
            job.error = Some(key.to_owned());
            changed = true;
        }
    }
    changed
}

#[cfg(target_os = "android")]
#[derive(Clone, Copy)]
struct NetInfo {
    online: bool,
    wifi_ok: bool,
}

#[cfg(target_os = "android")]
fn current_net() -> NetInfo {
    let (state, _) = crate::platform::android::network_snapshot();
    NetInfo {
        online: state.online,
        wifi_ok: state.wifi && !state.metered,
    }
}

#[cfg(target_os = "android")]
static PROBING_PC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Notification/service snapshot sent to `OpenWaveDownloadService` (start/update/stop).
#[cfg(target_os = "android")]
fn service_payload() -> String {
    let (jobs, halted) = {
        let engine = lock();
        (engine.doc.jobs.clone(), engine.halted)
    };
    let live = jobs.iter().any(|job| {
        matches!(
            job.state,
            JobState::Queued | JobState::Downloading | JobState::WaitingForPc
        )
    });
    if halted || !live {
        return serde_json::json!({ "state": "stop" }).to_string();
    }
    let count = jobs.len();
    let title = t("pc.jobs.title");
    if let Some(job) = jobs.iter().find(|job| job.state == JobState::Downloading) {
        let text = t_args("pc.jobs.notify_running", &[("title", job.title.as_str())]);
        return serde_json::json!({
            "state": "running",
            "title": title,
            "text": text,
            "channel": title,
            "done": job.bytes,
            "total": job.total_size,
            "count": count,
            "pause_label": t("downloads.queue.pause"),
            "cancel_label": t("downloads.cancel_all"),
        })
        .to_string();
    }
    if let Some(job) = jobs.iter().find(|job| job.state == JobState::WaitingForPc) {
        let text = job
            .error_text()
            .unwrap_or_else(|| t("pc.jobs.status.waiting"));
        return serde_json::json!({
            "state": "waiting",
            "title": title,
            "text": text,
            "channel": title,
            "count": count,
        })
        .to_string();
    }
    serde_json::json!({
        "state": "queued",
        "title": title,
        "text": t("pc.jobs.status.queued"),
        "channel": title,
        "count": count,
        "pause_label": t("downloads.queue.pause"),
        "cancel_label": t("downloads.cancel_all"),
    })
    .to_string()
}

#[cfg(target_os = "android")]
fn sync_download_service() {
    // While Kotlin marked the FGS start as blocked (background restriction), do not spam more
    // start attempts; the watcher retries after nativeOnAppForeground.
    if crate::platform::android::service_blocked() {
        return;
    }
    let payload = service_payload();
    let value: serde_json::Value = serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null);
    let state = value["state"].as_str().unwrap_or("");
    let key = format!("{state}|{}", value["text"].as_str().unwrap_or(""));
    {
        let mut engine = lock();
        if engine.last_service_payload.as_deref() == Some(payload.as_str()) {
            return;
        }
        let state_changed = engine.last_service_key.as_deref() != Some(key.as_str());
        let due = engine
            .last_service_push
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
        // Progress ticks during an active download update the notification at most once a second;
        // state/track changes (queued/running/waiting/paused/stop) always go through immediately.
        if state == "running" && !state_changed && !due {
            return;
        }
        engine.last_service_payload = Some(payload.clone());
        engine.last_service_key = Some(key);
        engine.last_service_push = Some(Instant::now());
    }
    crate::platform::android::sync_download_service(&payload);
}

/// C7: the background service start was refused. Keep jobs Queued (cancel the in-flight one
/// back to Queued, preserving `.part`) and let the watcher retry when the app is foreground.
#[cfg(target_os = "android")]
fn enforce_service_blocked() {
    crate::logging::warn("pc_download", "service_start_blocked_background");
    let (jobs, token) = {
        let mut engine = lock();
        if engine.halted {
            return;
        }
        let mut changed = false;
        for job in &mut engine.doc.jobs {
            if job.state == JobState::Downloading {
                job.state = JobState::Queued;
                job.error = None;
                changed = true;
            }
        }
        let token = engine.cancel.take();
        if changed {
            save_engine(&engine);
        }
        (engine.doc.jobs.clone(), token)
    };
    if let Some(token) = token {
        token.cancel();
    }
    publish(jobs);
}

/// Apply a ConnectivityManager state change: pause on airplane/Wi-Fi-only violation and resume
/// auto-paused jobs when the network is usable again.
#[cfg(target_os = "android")]
fn handle_network_change(net: NetInfo) {
    crate::logging::info_data(
        "pc_download",
        "network_changed",
        serde_json::json!({ "online": net.online, "wifi_ok": net.wifi_ok }),
    );
    let (jobs, token, toast_key, resumed) = {
        let mut engine = lock();
        if engine.halted {
            return;
        }
        if let Some(key) = network_pause_key(engine.doc.wifi_only, net.online, net.wifi_ok) {
            let had = pause_jobs_for_network(&mut engine.doc, key);
            let token = engine.cancel.take();
            if had {
                save_engine(&engine);
            }
            (engine.doc.jobs.clone(), token, had.then_some(key), false)
        } else {
            let mut changed = false;
            for job in &mut engine.doc.jobs {
                if job.state == JobState::Paused
                    && matches!(
                        job.error.as_deref(),
                        Some("sync.download.no_network") | Some("sync.download.wifi_wait")
                    )
                {
                    job.state = JobState::Queued;
                    job.error = None;
                    changed = true;
                }
            }
            if changed {
                save_engine(&engine);
            }
            (engine.doc.jobs.clone(), None, None, changed)
        }
    };
    if let Some(token) = token {
        token.cancel();
    }
    publish(jobs);
    if let Some(key) = toast_key {
        toast_error(t(key));
    }
    if resumed {
        start_worker();
    }
}

#[cfg(target_os = "android")]
fn resume_waiting_pc() {
    crate::logging::info("pc_download", "pc_reachable_resume_waiting");
    let (jobs, changed) = {
        let mut engine = lock();
        if engine.halted {
            return;
        }
        let mut changed = false;
        for job in &mut engine.doc.jobs {
            if job.state == JobState::WaitingForPc {
                job.state = JobState::Queued;
                job.error = None;
                changed = true;
            }
        }
        if changed {
            save_engine(&engine);
        }
        (engine.doc.jobs.clone(), changed)
    };
    if changed {
        publish(jobs);
        start_worker();
    }
}

/// Worker-side guard: if the network is currently forbidden, pause queued jobs and stop.
#[cfg(target_os = "android")]
fn try_pause_for_network() -> bool {
    let (jobs, token) = {
        let mut engine = lock();
        if engine.halted {
            return true;
        }
        let net = current_net();
        let Some(key) = network_pause_key(engine.doc.wifi_only, net.online, net.wifi_ok) else {
            return false;
        };
        let mut changed = false;
        for job in &mut engine.doc.jobs {
            if matches!(job.state, JobState::Queued | JobState::Downloading) {
                job.state = JobState::Paused;
                job.error = Some(key.to_owned());
                changed = true;
            }
        }
        let token = engine.cancel.take();
        if changed {
            save_engine(&engine);
        }
        engine.running = false;
        (engine.doc.jobs.clone(), token)
    };
    if let Some(token) = token {
        token.cancel();
    }
    publish(jobs);
    true
}

/// Android watcher: event-driven JNI-pushed network/foreground/service-blocked state (no polling),
/// enforces Wi-Fi/airplane rules and probes a waiting PC with exponential backoff only while the
/// app is in the foreground.
#[cfg(target_os = "android")]
async fn watch_android() {
    use std::sync::atomic::Ordering;
    let mut last_net_seq = crate::platform::android::network_snapshot().1;
    let mut last_fg_seq = crate::platform::android::foreground_seq();
    let mut blocked_seen = false;
    let mut probe_delay = Duration::from_secs(5);
    let mut next_probe: Option<Instant> = None;
    loop {
        for action in crate::platform::android::take_download_actions() {
            notification_action(&action);
        }
        if lock().halted {
            return;
        }
        let fg = crate::platform::android::foreground_seq();
        if fg != last_fg_seq {
            last_fg_seq = fg;
            crate::logging::info("pc_download", "app_foreground");
            crate::platform::android::clear_service_blocked();
            blocked_seen = false;
            sync_download_service();
            start_worker();
            probe_delay = Duration::from_secs(5);
            next_probe = None;
        }
        let blocked = crate::platform::android::service_blocked();
        if blocked && !blocked_seen {
            blocked_seen = true;
            enforce_service_blocked();
        } else if !blocked {
            blocked_seen = false;
        }
        let (net, seq) = crate::platform::android::network_snapshot();
        let net_info = NetInfo {
            online: net.online,
            wifi_ok: net.wifi && !net.metered,
        };
        if seq != last_net_seq {
            last_net_seq = seq;
            handle_network_change(net_info);
            probe_delay = Duration::from_secs(5);
            next_probe = None;
        }
        let (has_waiting, wifi_only) = {
            let engine = lock();
            if engine.halted {
                return;
            }
            (
                engine.doc.jobs.iter().any(|j| j.state == JobState::WaitingForPc),
                engine.doc.wifi_only,
            )
        };
        let can_probe = has_waiting
            && crate::platform::android::app_foreground()
            && network_allowed(wifi_only, net_info.online, net_info.wifi_ok)
            && !blocked;
        if !can_probe {
            crate::platform::android::wait_for_pc_event().await;
            probe_delay = Duration::from_secs(5);
            next_probe = None;
            continue;
        }
        let wait = match next_probe {
            Some(at) => at.saturating_duration_since(Instant::now()),
            None => probe_delay,
        };
        tokio::select! {
            _ = crate::platform::android::wait_for_pc_event() => {
                probe_delay = Duration::from_secs(5);
                next_probe = None;
            }
            _ = tokio::time::sleep(wait) => {
                if PROBING_PC.swap(true, Ordering::SeqCst) {
                    continue;
                }
                next_probe = Some(Instant::now() + probe_delay);
                probe_delay = (probe_delay * 2).min(Duration::from_secs(60));
                spawn_forever(async move {
                    let dir = api::data_dir();
                    let state = SyncState::load(&dir);
                    let ok = match MediaClient::from_state(&state) {
                        Some(client) => client.ping().await.is_ok(),
                        None => false,
                    };
                    PROBING_PC.store(false, Ordering::SeqCst);
                    if ok {
                        crate::platform::android::notify_pc_event();
                        resume_waiting_pc();
                    }
                });
            }
        }
    }
}

/// Load the queue on app start, recover interrupted jobs and start the worker when work exists.
/// Called from the app root hook (so the worker can use the Dioxus runtime).
pub fn boot() {
    let (first_boot, has_jobs) = {
        let mut engine = lock();
        if engine.booted {
            (false, false)
        } else {
            engine.booted = true;
            let dir = api::data_dir();
            engine.dir = Some(dir.clone());
            let raw = load_queue(&dir);
            let mut doc = raw.clone().recover_after_restart();
            let mut changed = doc != raw;
            let mut batch = Vec::new();
            for job in &mut doc.jobs {
                if job.state != JobState::Done {
                    continue;
                }
                // A crash after the rename but before the Done record/relink: pick the finished
                // file up again; a missing file is re-queued instead of silently skipped.
                if let Some(path) = final_path_for(&dir, &job.old_id, &job.ext) {
                    if let Ok(meta) = std::fs::metadata(&path) {
                        job.bytes = meta.len();
                        job.total_size = meta.len();
                        if job.ext.is_empty() {
                            job.ext = ext_of(&path);
                        }
                        batch.push(Completed {
                            old_id: job.old_id.clone(),
                            title: job.title.clone(),
                            path,
                        });
                        continue;
                    }
                }
                job.state = JobState::Queued;
                job.error = None;
                changed = true;
            }
            engine.doc = doc;
            engine.batch = batch;
            if changed {
                save_engine(&engine);
            }
            crate::logging::info_data(
                "pc_download",
                "boot",
                serde_json::json!({
                    "jobs": engine.doc.jobs.len(),
                    "wifi_only": engine.doc.wifi_only,
                    "batch": engine.batch.len(),
                    "changed": changed,
                }),
            );
            (true, !engine.doc.jobs.is_empty())
        }
    };
    #[cfg(target_os = "android")]
    if first_boot {
        spawn_forever(async move { watch_android().await });
    }
    #[cfg(not(target_os = "android"))]
    let _ = first_boot;
    if has_jobs {
        spawn_forever(async move {
            // Publish the live snapshot (not a value captured before enqueue could add jobs).
            let jobs = lock().doc.jobs.clone();
            publish(jobs);
            start_worker();
        });
    }
}

fn start_worker() {
    let mut engine = lock();
    if engine.halted || engine.running || engine.dir.is_none() || !has_work(&engine) {
        return;
    }
    engine.running = true;
    drop(engine);
    spawn_forever(async move { run_worker().await });
}

/// Lightweight job plan produced by the offer UI from library placeholders + manifest sizes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedJob {
    pub old_id: String,
    pub title: String,
    pub total_size: u64,
    pub ext: String,
}

/// Queue planned jobs (bulk offer: all / liked / playlist). The manifest size/ext are stored
/// upfront so per-job free-space preflight knows the exact need before the first chunk.
/// Returns how many jobs were added; duplicates are skipped.
pub fn enqueue_plan(items: &[PlannedJob]) -> usize {
    if items.is_empty() {
        return 0;
    }
    boot_if_needed();
    let mut added = 0usize;
    let jobs = {
        let mut engine = lock();
        if engine.halted {
            return 0;
        }
        let known: HashSet<String> = engine.doc.jobs.iter().map(|j| j.old_id.clone()).collect();
        let mut seen = HashSet::new();
        for item in items {
            if item.old_id.is_empty()
                || item.old_id.len() > 128
                || item.old_id.contains(['/', '\\', ':'])
                || known.contains(&item.old_id)
                || !seen.insert(item.old_id.clone())
            {
                continue;
            }
            let ext = item.ext.trim().to_ascii_lowercase();
            let ext = if crate::backend::media::LOCAL_EXTENSIONS.contains(&ext.as_str()) {
                ext
            } else {
                String::new()
            };
            engine.doc.jobs.push(Job {
                old_id: item.old_id.clone(),
                title: item.title.clone(),
                state: JobState::Queued,
                total_size: item.total_size,
                ext,
                ..Job::default()
            });
            added += 1;
        }
        if added > 0 {
            save_engine(&engine);
        }
        engine.doc.jobs.clone()
    };
    if added > 0 {
        crate::logging::info_data(
            "pc_download",
            "plan_enqueued",
            serde_json::json!({ "added": added, "total_jobs": jobs.len() }),
        );
        publish(jobs);
        start_worker();
    }
    added
}

/// Current "only over Wi-Fi" preference stored in the queue document.
pub fn wifi_only() -> bool {
    boot_if_needed();
    lock().doc.wifi_only
}

/// Change and persist the "only over Wi-Fi" preference. On Android, turning it on while the
/// current network is not unmetered Wi-Fi/ethernet immediately stops the active transfer and
/// pauses queued/waiting jobs with `sync.download.wifi_wait` (same path as a network change).
pub fn set_wifi_only(value: bool) {
    boot_if_needed();
    let (jobs, token, toast_key) = {
        let mut engine = lock();
        if engine.halted || engine.doc.wifi_only == value {
            return;
        }
        engine.doc.wifi_only = value;
        let mut token: Option<CancellationToken> = None;
        let mut toast_key: Option<&'static str> = None;
        #[cfg(target_os = "android")]
        if value {
            let net = current_net();
            if let Some(key) = network_pause_key(true, net.online, net.wifi_ok) {
                if pause_jobs_for_network(&mut engine.doc, key) {
                    toast_key = Some(key);
                }
                token = engine.cancel.take();
            }
        }
        save_engine(&engine);
        (engine.doc.jobs.clone(), token, toast_key)
    };
    if let Some(token) = token {
        token.cancel();
    }
    #[cfg(target_os = "android")]
    {
        publish(jobs);
        if let Some(key) = toast_key {
            toast_error(t(key));
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = (jobs, toast_key);
}

/// Queue tracks for bulk download (quiet; no per-track toast). Returns how many were added.
pub fn enqueue_tracks(tracks: &[Track]) -> usize {
    if tracks.is_empty() {
        return 0;
    }
    boot_if_needed();
    let mut added = 0usize;
    let mut jobs = Vec::new();
    {
        let mut engine = lock();
        if engine.halted {
            return 0;
        }
        let known: HashSet<String> = engine.doc.jobs.iter().map(|j| j.old_id.clone()).collect();
        let mut seen = HashSet::new();
        for track in tracks {
            let id = track.id.to_string();
            if known.contains(&id) || !seen.insert(id.clone()) {
                continue;
            }
            engine.doc.jobs.push(Job::new(track));
            added += 1;
        }
        if added > 0 {
            save_engine(&engine);
            jobs = engine.doc.jobs.clone();
        }
    }
    if added > 0 {
        publish(jobs);
        start_worker();
    }
    added
}

/// Tap/play a "on PC only" track: download it and play it once saved. Keeps existing callers.
pub fn download_and_play(track: Track, context: Option<(Vec<Track>, usize)>) {
    interactive_download(track, context);
}

/// Download one PC-local track from its menu entry (interactive, with start/done toasts).
pub fn download_only(track: Track) {
    interactive_download(track, None);
}

fn interactive_download(track: Track, context: Option<(Vec<Track>, usize)>) {
    boot_if_needed();
    let id = track.id.to_string();
    let title = track.title.to_string();
    let notify = true;
    let mut requeued = false;
    let mut already_active = false;
    let jobs = {
        let mut engine = lock();
        if engine.halted {
            return;
        }
        engine.notify.insert(id.clone());
        if let Some(ctx) = context {
            engine.play_after.insert(id.clone(), ctx);
        }
        if let Some(job) = engine.doc.jobs.iter_mut().find(|j| j.old_id == id) {
            job.title = title.clone();
            if matches!(job.state, JobState::Queued | JobState::Downloading) {
                already_active = true;
            } else if matches!(
                job.state,
                JobState::Error | JobState::Paused | JobState::WaitingForPc
            ) {
                job.state = JobState::Queued;
                job.error = None;
                requeued = true;
            }
        } else {
            engine.doc.jobs.push(Job::new(&track));
            requeued = true;
        }
        if requeued {
            save_engine(&engine);
        }
        engine.doc.jobs.clone()
    };
    if already_active {
        toast(t("sync.download.already_queued"));
    } else if requeued {
        toast(t_args("sync.download.start", &[("title", title.as_str())]));
    }
    let _ = notify;
    publish(jobs);
    start_worker();
}

/// Retry one failed/waiting job (resets it to Queued and wakes the worker).
pub fn retry(old_id: &str) -> bool {
    boot_if_needed();
    let mut retried = false;
    let jobs = {
        let mut engine = lock();
        if engine.halted {
            return false;
        }
        if let Some(job) = engine.doc.jobs.iter_mut().find(|j| j.old_id == old_id) {
            if matches!(
                job.state,
                JobState::Error | JobState::WaitingForPc | JobState::Paused
            ) {
                job.state = JobState::Queued;
                job.error = None;
                retried = true;
                save_engine(&engine);
            }
        }
        engine.doc.jobs.clone()
    };
    if retried {
        publish(jobs);
        start_worker();
    }
    retried
}

/// Retry every failed/waiting job. Returns how many were re-queued.
pub fn retry_all() -> usize {
    boot_if_needed();
    let mut count = 0usize;
    let jobs = {
        let mut engine = lock();
        if engine.halted {
            return 0;
        }
        for job in &mut engine.doc.jobs {
            if matches!(
                job.state,
                JobState::Error | JobState::WaitingForPc | JobState::Paused
            ) {
                job.state = JobState::Queued;
                job.error = None;
                count += 1;
            }
        }
        if count > 0 {
            save_engine(&engine);
        }
        engine.doc.jobs.clone()
    };
    if count > 0 {
        publish(jobs);
        start_worker();
    }
    count
}

/// Remove one job from the queue (failed/pending). If it is the active download, cancel it.
pub fn cancel_job(old_id: &str) -> bool {
    boot_if_needed();
    let mut removed = false;
    let jobs = {
        let mut engine = lock();
        if engine.halted {
            return false;
        }
        if let Some(pos) = engine.doc.jobs.iter().position(|j| j.old_id == old_id) {
            if engine.doc.jobs[pos].state == JobState::Downloading {
                if let Some(token) = engine.cancel.take() {
                    token.cancel();
                }
            }
            engine.doc.jobs.remove(pos);
            engine.play_after.remove(old_id);
            engine.notify.remove(old_id);
            removed = true;
            save_engine(&engine);
        }
        engine.doc.jobs.clone()
    };
    if removed {
        publish(jobs);
    }
    removed
}

/// Clear all jobs except already-done ones waiting for relink, cancel the active download and
/// wake the worker (the done batch is still flushed).
pub fn cancel_all() {
    boot_if_needed();
    let jobs = {
        let mut engine = lock();
        if engine.halted {
            return;
        }
        if let Some(token) = engine.cancel.take() {
            token.cancel();
        }
        engine
            .doc
            .jobs
            .retain(|j| j.state == JobState::Done);
        engine.play_after.clear();
        engine.notify.clear();
        save_engine(&engine);
        engine.doc.jobs.clone()
    };
    publish(jobs);
    start_worker();
}

/// Apply a notification action button pushed from Kotlin ("pause" | "cancel"). Always called on
/// the Dioxus runtime by `watch_android`, never directly from the JNI thread.
pub(crate) fn notification_action(action: &str) {
    crate::logging::info_data(
        "pc_download",
        "notification_action",
        serde_json::json!({ "action": action }),
    );
    match action {
        "pause" => pause_all(),
        "cancel" => cancel_all(),
        other => crate::logging::warn_data(
            "pc_download",
            "notification_action_unknown",
            serde_json::json!({ "action": other }),
        ),
    }
}

/// Pause everything: queued jobs become Paused, the active download is cancelled between chunks
/// (its `.part` stays for resume once stage 3 lands; in stage 2 the client removes `.part`).
pub fn pause_all() {
    boot_if_needed();
    let jobs = {
        let mut engine = lock();
        if engine.halted {
            return;
        }
        for job in &mut engine.doc.jobs {
            match job.state {
                JobState::Queued => job.state = JobState::Paused,
                JobState::Downloading => job.state = JobState::Paused,
                _ => {}
            }
        }
        if let Some(token) = engine.cancel.take() {
            token.cancel();
        }
        save_engine(&engine);
        engine.doc.jobs.clone()
    };
    publish(jobs);
}

/// Resume every paused job and wake the worker.
pub fn resume_all() {
    boot_if_needed();
    let mut count = 0usize;
    let jobs = {
        let mut engine = lock();
        if engine.halted {
            return;
        }
        for job in &mut engine.doc.jobs {
            if job.state == JobState::Paused {
                job.state = JobState::Queued;
                count += 1;
            }
        }
        if count > 0 {
            save_engine(&engine);
        }
        engine.doc.jobs.clone()
    };
    publish(jobs);
    start_worker();
}

/// Wipe hook: stop everything and never write again. Does not touch the queue file (the wipe
/// deletes it along with `imports/`); the running worker drops its result when cancelled.
pub fn halt() {
    crate::logging::info("pc_download", "engine_halt");
    let mut engine = lock();
    engine.halted = true;
    engine.booted = true;
    if let Some(token) = engine.cancel.take() {
        token.cancel();
    }
    engine.doc = QueueDoc::default();
    engine.batch.clear();
    engine.play_after.clear();
    engine.notify.clear();
    drop(engine);
    publish(Vec::new());
}

fn boot_if_needed() {
    let need = {
        let engine = lock();
        !engine.booted
    };
    if need {
        boot();
    }
}

async fn run_worker() {
    loop {
        #[cfg(target_os = "android")]
        {
            let blocked = {
                let mut engine = lock();
                if engine.halted {
                    engine.running = false;
                    return;
                }
                let blocked = crate::platform::android::service_blocked();
                if blocked {
                    engine.running = false;
                }
                blocked
            };
            if blocked {
                return;
            }
            if try_pause_for_network() {
                if !lock().batch.is_empty() {
                    flush_batch().await;
                }
                return;
            }
        }
        let started = {
            let mut engine = lock();
            if engine.halted {
                engine.running = false;
                return;
            }
            match engine.doc.scan() {
                Scan::Blocked => {
                    let flush = !engine.batch.is_empty();
                    drop(engine);
                    if flush {
                        flush_batch().await;
                    }
                    let mut engine = lock();
                    if engine.halted {
                        engine.running = false;
                        return;
                    }
                    match engine.doc.scan() {
                        Scan::Run(_) => continue,
                        _ => {
                            engine.running = false;
                            return;
                        }
                    }
                }
                Scan::Run(idx) => {
                    let dir = engine.dir.clone().unwrap_or_default();
                    let old_id = engine.doc.jobs[idx].old_id.clone();
                    let part = dir.join("imports").join(format!("{old_id}.part"));
                    let part_len = std::fs::metadata(&part)
                        .ok()
                        .filter(|m| m.is_file())
                        .map(|m| m.len())
                        .unwrap_or(0);
                    {
                        let job = &mut engine.doc.jobs[idx];
                        job.state = JobState::Downloading;
                        job.error = None;
                        job.attempts = job.attempts.saturating_add(1);
                        // The actual .part length is authoritative after a crash (the queue
                        // checkpoint may lag by up to PERSIST_EVERY_BYTES).
                        job.bytes = part_len;
                    }
                    let token = CancellationToken::new();
                    engine.cancel = Some(token.clone());
                    engine.last_publish = None;
                    save_engine(&engine);
                    let title = engine.doc.jobs[idx].title.clone();
                    let notify = engine.notify.contains(&old_id);
                    let total_size = engine.doc.jobs[idx].total_size;
                    let ext = engine.doc.jobs[idx].ext.clone();
                    let jobs = engine.doc.jobs.clone();
                    Some((old_id, title, token, notify, jobs, dir, part_len, total_size, ext))
                }
                Scan::Idle => {
                    let flush = !engine.batch.is_empty();
                    drop(engine);
                    if flush {
                        flush_batch().await;
                    }
                    let mut engine = lock();
                    if engine.halted {
                        engine.running = false;
                        return;
                    }
                    match engine.doc.scan() {
                        Scan::Run(_) => continue,
                        Scan::Idle if !engine.batch.is_empty() => continue,
                        _ => {
                            engine.running = false;
                            return;
                        }
                    }
                }
            }
        };
        let Some((old_id, title, token, notify, jobs, dir, part_len, total_size, ext)) = started
        else {
            continue;
        };
        publish(jobs);
        if notify {
            toast(t_args("sync.download.start", &[("title", title.as_str())]));
        }
        log_download("start", &old_id, part_len, total_size);

        // C2: the placeholder may have vanished while the app was closed (relinked or removed).
        // It becomes an explicit visible error instead of silently disappearing.
        if !crate::store::library().get().is_remote_local(&old_id) {
            clear_cancel();
            let _ = tokio::fs::remove_file(dir.join("imports").join(format!("{old_id}.part"))).await;
            let jobs = mark_job_error(&old_id, "sync.download.source_gone");
            publish(jobs);
            if notify {
                toast_error(t("sync.download.source_gone"));
            }
            continue;
        }

        // A finished file left by a crash after rename or a failed relink: relink it without
        // touching the network. A truncated/stale file is removed and downloaded again.
        if let Some(final_path) = final_path_for(&dir, &old_id, &ext) {
            if let Ok(meta) = std::fs::metadata(&final_path) {
                let len = meta.len();
                if len > 0 && (total_size == 0 || len == total_size) {
                    if let Some(jobs) = queue_done_file(&old_id, &final_path) {
                        publish(jobs);
                        if lock().batch.len() >= BATCH_MAX {
                            flush_batch().await;
                        }
                        continue;
                    }
                } else if total_size > 0 && len != total_size {
                    let _ = std::fs::remove_file(&final_path);
                }
            }
        }

        let mut total_size = total_size;
        let mut ext = ext;
        let state = SyncState::load(&dir);
        let Some(client) = MediaClient::from_state(&state) else {
            fail_no_server(&old_id);
            flush_batch().await;
            if stop_if_idle() {
                return;
            }
            continue;
        };

        // A single tap (list/menu) usually starts without manifest metadata. Fetch it once so
        // the per-job free-space preflight knows the real size and missing files are caught
        // before any bytes are written.
        if total_size == 0 {
            if let Ok(manifest) = client.manifest().await {
                if let Some(entry) = manifest.files.get(old_id.as_str()) {
                    if !entry.available || entry.size == 0 {
                        clear_cancel();
                        let _ = tokio::fs::remove_file(
                            dir.join("imports").join(format!("{old_id}.part")),
                        )
                        .await;
                        let jobs = mark_job_error(&old_id, "sync.download.missing_on_pc");
                        publish(jobs);
                        if notify {
                            toast_error(t("sync.download.missing_on_pc"));
                        }
                        continue;
                    }
                    total_size = entry.size;
                    let entry_ext = entry.ext.trim().to_ascii_lowercase();
                    ext = crate::backend::media::LOCAL_EXTENSIONS
                        .contains(&entry_ext.as_str())
                        .then_some(entry_ext)
                        .unwrap_or_default();
                    let jobs = {
                        let mut engine = lock();
                        if let Some(job) =
                            engine.doc.jobs.iter_mut().find(|j| j.old_id == old_id)
                        {
                            job.total_size = total_size;
                            job.ext = ext.clone();
                        }
                        save_engine(&engine);
                        engine.doc.jobs.clone()
                    };
                    publish(jobs);
                    log_download("manifest", &old_id, part_len, total_size);
                }
            }
        }

        // C5: free-space preflight before EVERY job (one cheap JNI call on Android), so another
        // app eating storage mid-batch stops the next track instead of failing halfway through it.
        if let Some(free) = free_space_bytes(&dir).await {
            crate::logging::debug_data(
                "pc_download",
                "space_preflight",
                serde_json::json!({ "id": old_id, "free": free, "total_size": total_size }),
            );
            if !space_ok(free, total_size) {
                clear_cancel();
                let _ = tokio::fs::remove_file(dir.join("imports").join(format!("{old_id}.part"))).await;
                let jobs = mark_job_error(&old_id, "sync.download.no_space");
                publish(jobs);
                if notify {
                    toast_error(t("sync.download.no_space"));
                }
                continue;
            }
        }

        let dest = dir.join("imports");
        let resume = ResumeState {
            offset: part_len,
            total_size,
            ext: ext.clone(),
        };

        let meta_id = old_id.clone();
        let on_meta = move |size: u64, new_ext: &str| {
            let jobs = {
                let mut engine = lock();
                let mut changed = false;
                if let Some(job) = engine.doc.jobs.iter_mut().find(|j| j.old_id == meta_id) {
                    if job.total_size != size || job.ext != new_ext {
                        job.total_size = size;
                        job.ext = new_ext.to_owned();
                        changed = true;
                    }
                }
                if changed {
                    save_engine(&engine);
                    Some(engine.doc.jobs.clone())
                } else {
                    None
                }
            };
            if let Some(jobs) = jobs {
                publish(jobs);
            }
            log_download("meta", &meta_id, 0, size);
        };
        let prog_id = old_id.clone();
        let on_progress = move |bytes: u64, total: u64| {
            let (jobs, persist) = {
                let mut engine = lock();
                let mut persist = false;
                {
                    if let Some(job) = engine.doc.jobs.iter_mut().find(|j| j.old_id == prog_id) {
                        let old = job.bytes;
                        job.bytes = bytes;
                        if total > 0 {
                            job.total_size = total;
                        }
                        persist = should_persist_progress(old, bytes);
                    }
                }
                if persist {
                    save_engine(&engine);
                }
                let now = Instant::now();
                let due = engine
                    .last_publish
                    .is_none_or(|t| now.duration_since(t) >= PUBLISH_EVERY)
                    || (total > 0 && bytes >= total)
                    || persist;
                let jobs = if due {
                    engine.last_publish = Some(now);
                    Some(engine.doc.jobs.clone())
                } else {
                    None
                };
                (jobs, persist)
            };
            if let Some(jobs) = jobs {
                publish(jobs);
            }
            if persist {
                log_download("checkpoint", &prog_id, bytes, total);
            }
        };
        let restart_id = old_id.clone();
        let on_restart = move |size: u64, new_ext: &str| {
            let jobs = {
                let mut engine = lock();
                if let Some(job) = engine.doc.jobs.iter_mut().find(|j| j.old_id == restart_id) {
                    job.bytes = 0;
                    job.total_size = size;
                    job.ext = new_ext.to_owned();
                    job.error = None;
                }
                save_engine(&engine);
                engine.doc.jobs.clone()
            };
            publish(jobs);
            log_download("restart", &restart_id, 0, size);
            if notify {
                toast(t("sync.download.changed_restart"));
            }
        };

        let outcome = client
            .download_resumable(
                &old_id,
                &dest,
                Some(&resume),
                Some(&token),
                &on_meta,
                &on_progress,
                &on_restart,
            )
            .await;

        let halted = lock().halted;
        if halted {
            if let Ok(path) = &outcome {
                let _ = tokio::fs::remove_file(path).await;
            }
            let _ = tokio::fs::remove_file(dest.join(format!("{old_id}.part"))).await;
            clear_cancel();
            return;
        }

        match outcome {
            Ok(path) => match queue_done_file(&old_id, &path) {
                Some(jobs) => {
                    publish(jobs);
                    if lock().batch.len() >= BATCH_MAX {
                        flush_batch().await;
                    }
                }
                None => {
                    let job_exists = lock().doc.jobs.iter().any(|j| j.old_id == old_id);
                    clear_cancel();
                    if job_exists {
                        let jobs = mark_job_error(&old_id, "sync.error.store");
                        publish(jobs);
                        if notify {
                            toast_error(t("sync.error.store"));
                        }
                    } else {
                        // Cancelled/removed while the last chunk was in flight: keep no orphan.
                        let _ = tokio::fs::remove_file(&path).await;
                    }
                }
            },
            Err(SyncError::Cancelled) => {
                clear_cancel();
                // Keep the job and its .part when pause/network/service-blocked put it into
                // Paused or Queued. If cancel_job/cancel_all removed it, discard the partial file.
                let (jobs, delete_part) = {
                    let mut engine = lock();
                    let state = engine
                        .doc
                        .jobs
                        .iter()
                        .find(|j| j.old_id == old_id)
                        .map(|j| j.state);
                    match state {
                        Some(JobState::Paused) | Some(JobState::Queued) => {
                            (engine.doc.jobs.clone(), false)
                        }
                        Some(_) => {
                            let jobs =
                                mark_job_error_locked(&mut engine, &old_id, "sync.error.cancelled");
                            save_engine(&engine);
                            (jobs, true)
                        }
                        None => (engine.doc.jobs.clone(), true),
                    }
                };
                if delete_part {
                    let _ = tokio::fs::remove_file(dest.join(format!("{old_id}.part"))).await;
                }
                publish(jobs);
                continue;
            }
            Err(err) => {
                clear_cancel();
                let (state, key, stop) = classify_error(&err);
                crate::logging::warn_data(
                    "pc_download",
                    "download_error",
                    serde_json::json!({
                        "id": old_id,
                        "state": format!("{state:?}"),
                        "error": err.key(),
                        "detail": err.detail(),
                        "stop": stop,
                    }),
                );
                if state == JobState::WaitingForPc {
                    // Keep .part and bytes so the transfer resumes when the PC returns.
                    let jobs = mark_job(&old_id, state, key);
                    publish(jobs);
                } else {
                    // Terminal error: remove partial data and reset progress.
                    let _ = tokio::fs::remove_file(dest.join(format!("{old_id}.part"))).await;
                    let jobs = mark_job_error(&old_id, key);
                    publish(jobs);
                }
                if notify {
                    toast_error(t(key));
                }
                if stop {
                    if !lock().batch.is_empty() {
                        flush_batch().await;
                    }
                    if stop_if_idle() {
                        return;
                    }
                }
                continue;
            }
        }
    }
}

fn queue_done_file(old_id: &str, path: &Path) -> Option<Vec<Job>> {
    let meta = std::fs::metadata(path).ok()?;
    let len = meta.len();
    let ext = ext_of(path);
    crate::logging::info_data(
        "pc_download",
        "file_downloaded",
        serde_json::json!({ "id": old_id, "bytes": len, "ext": ext }),
    );
    let jobs = {
        let mut engine = lock();
        engine.cancel = None;
        let title = engine
            .doc
            .jobs
            .iter()
            .find(|j| j.old_id == old_id)
            .map(|j| j.title.clone())?;
        if let Some(job) = engine.doc.jobs.iter_mut().find(|j| j.old_id == old_id) {
            job.state = JobState::Done;
            job.bytes = len;
            job.total_size = len;
            job.ext = ext;
            job.error = None;
        }
        engine.batch.push(Completed {
            old_id: old_id.to_owned(),
            title,
            path: path.to_path_buf(),
        });
        save_engine(&engine);
        engine.doc.jobs.clone()
    };
    Some(jobs)
}

fn clear_cancel() {
    lock().cancel = None;
}

fn stop_if_idle() -> bool {
    let mut engine = lock();
    if engine.halted {
        engine.running = false;
        return true;
    }
    match engine.doc.scan() {
        Scan::Run(_) => false,
        Scan::Idle if !engine.batch.is_empty() => false,
        _ => {
            engine.running = false;
            true
        }
    }
}

fn classify_error(err: &SyncError) -> (JobState, &'static str, bool) {
    match err {
        SyncError::Server(404) => (JobState::Error, "sync.download.missing_on_pc", false),
        SyncError::Network(_) | SyncError::NoNetwork | SyncError::Timeout => {
            (JobState::WaitingForPc, "sync.download.no_server", true)
        }
        SyncError::Server(code) if *code >= 500 => {
            (JobState::WaitingForPc, "sync.download.no_server", true)
        }
        SyncError::Cancelled => (JobState::Error, "sync.error.cancelled", false),
        other => (JobState::Error, other.key(), false),
    }
}

fn mark_job_locked(engine: &mut Engine, old_id: &str, state: JobState, key: &str) -> Vec<Job> {
    if let Some(job) = engine.doc.jobs.iter_mut().find(|j| j.old_id == old_id) {
        job.state = state;
        job.error = Some(key.to_owned());
    }
    engine.doc.jobs.clone()
}

fn mark_job(old_id: &str, state: JobState, key: &str) -> Vec<Job> {
    let mut engine = lock();
    let jobs = mark_job_locked(&mut engine, old_id, state, key);
    save_engine(&engine);
    crate::logging::warn_data(
        "pc_download",
        "job_state",
        serde_json::json!({ "id": old_id, "state": format!("{state:?}"), "error": key }),
    );
    jobs
}

/// Terminal error after the partial file was removed: progress resets to zero.
fn mark_job_error_locked(engine: &mut Engine, old_id: &str, key: &str) -> Vec<Job> {
    if let Some(job) = engine.doc.jobs.iter_mut().find(|j| j.old_id == old_id) {
        job.state = JobState::Error;
        job.error = Some(key.to_owned());
        job.bytes = 0;
    }
    engine.doc.jobs.clone()
}

fn mark_job_error(old_id: &str, key: &str) -> Vec<Job> {
    let mut engine = lock();
    let jobs = mark_job_error_locked(&mut engine, old_id, key);
    save_engine(&engine);
    crate::logging::error_data(
        "pc_download",
        "job_error",
        serde_json::json!({ "id": old_id, "error": key }),
    );
    jobs
}

fn fail_no_server(old_id: &str) {
    let jobs = {
        let mut engine = lock();
        engine.cancel = None;
        for job in &mut engine.doc.jobs {
            if job.old_id == old_id || job.state == JobState::Queued {
                job.state = JobState::Error;
                job.error = Some("sync.download.no_server".into());
            }
        }
        save_engine(&engine);
        engine.doc.jobs.clone()
    };
    publish(jobs);
    toast_error(t("sync.download.no_server"));
}

/// Replace every occurrence of finished placeholder ids in a play queue/list and keep the
/// selected index. The rest of the queue stays intact.
pub fn replace_downloaded_many(
    list: &mut [Track],
    index: usize,
    pairs: &[(String, Track)],
) -> usize {
    if list.is_empty() {
        return 0;
    }
    let map: HashMap<&str, &Track> = pairs
        .iter()
        .map(|(old_id, new)| (old_id.as_str(), new))
        .collect();
    for track in list.iter_mut() {
        if let Some(new) = map.get(track.id.as_str()) {
            *track = (*new).clone();
        }
    }
    index.min(list.len() - 1)
}

/// Single-pair variant kept from the old downloader (tests use it too).
pub fn replace_downloaded(list: &mut [Track], index: usize, old_id: &str, new: &Track) -> usize {
    replace_downloaded_many(list, index, &[(old_id.to_owned(), new.clone())])
}

/// Relink a batch of completed jobs with one `add_local_files`, one `update_library` and one
/// `library.json` flush, then remove those jobs and apply pending play requests/toasts.
async fn flush_batch() {
    let (batch, _dir) = {
        let mut engine = lock();
        if engine.halted || engine.batch.is_empty() {
            return;
        }
        (std::mem::take(&mut engine.batch), engine.dir.clone().unwrap_or_default())
    };
    let paths: Vec<PathBuf> = batch.iter().map(|c| c.path.clone()).collect();
    crate::logging::info_data(
        "pc_download",
        "batch_relink_start",
        serde_json::json!({ "count": batch.len() }),
    );
    match api::add_local_files(paths).await {
        Ok(tracks) if tracks.len() == batch.len() => {
            let pairs: Vec<(String, Track)> = batch
                .iter()
                .zip(tracks.iter())
                .map(|(c, track)| (c.old_id.clone(), track.clone()))
                .collect();
            crate::logging::info_data(
                "pc_download",
                "batch_relink_done",
                serde_json::json!({ "count": pairs.len() }),
            );
            let halted = lock().halted;
            if halted {
                return;
            }
            update_library(|lib| lib.relink_downloaded_batch(&pairs));
            let _ = crate::store::library().flush();
            let (jobs, plays, notified) = {
                let mut engine = lock();
                if engine.halted {
                    return;
                }
                let done_ids: HashSet<&str> = batch.iter().map(|c| c.old_id.as_str()).collect();
                engine.doc.jobs.retain(|j| {
                    !(j.state == JobState::Done && done_ids.contains(j.old_id.as_str()))
                });
                let plays: Vec<(Vec<Track>, usize)> = batch
                    .iter()
                    .filter_map(|c| engine.play_after.remove(&c.old_id))
                    .collect();
                let notified: Vec<String> = batch
                    .iter()
                    .filter(|c| engine.notify.remove(&c.old_id))
                    .map(|c| c.title.clone())
                    .collect();
                save_engine(&engine);
                (engine.doc.jobs.clone(), plays, notified)
            };
            publish(jobs);
            for (mut list, index) in plays {
                let at = replace_downloaded_many(&mut list, index, &pairs);
                controller::play_now(&list, at);
            }
            for title in notified {
                toast_success(t_args(
                    "sync.download.done",
                    &[("title", title.as_str())],
                ));
            }
        }
        Ok(_) => {
            crate::logging::error("pc_download", "batch_add_local_mismatch");
            mark_batch_failed(&batch, "sync.error.damaged", Some(&t("sync.error.damaged")));
        }
        Err(err) => {
            let message = err.user_message();
            crate::logging::error_data(
                "pc_download",
                "batch_add_local_failed",
                serde_json::json!({ "code": err.code(), "message": message, "count": batch.len() }),
            );
            mark_batch_failed(&batch, &message, Some(&message));
        }
    }
}

fn mark_batch_failed(batch: &[Completed], key: &str, toast_msg: Option<&str>) {
    let (jobs, any_notify) = {
        let mut engine = lock();
        if engine.halted {
            return;
        }
        let ids: HashSet<&str> = batch.iter().map(|c| c.old_id.as_str()).collect();
        for job in &mut engine.doc.jobs {
            if ids.contains(job.old_id.as_str()) && job.state == JobState::Done {
                job.state = JobState::Error;
                job.error = Some(key.to_owned());
            }
        }
        let any_notify = batch.iter().any(|c| engine.notify.contains(&c.old_id));
        save_engine(&engine);
        (engine.doc.jobs.clone(), any_notify)
    };
    publish(jobs);
    if any_notify {
        if let Some(message) = toast_msg {
            toast_error(message.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ow-pc-dl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: id.into(),
            ..Default::default()
        }
    }

    #[test]
    fn queue_round_trips_additively_and_recovers_interrupted_jobs() {
        let dir = temp();
        let doc = QueueDoc {
            schema_version: 1,
            wifi_only: true,
            jobs: vec![
                Job {
                    old_id: "local-a".into(),
                    title: "A".into(),
                    state: JobState::Downloading,
                    bytes: 1024,
                    total_size: 4096,
                    ext: "mp3".into(),
                    attempts: 2,
                    error: None,
                },
                Job {
                    old_id: "local-b".into(),
                    title: "B".into(),
                    state: JobState::WaitingForPc,
                    error: Some("sync.download.no_server".into()),
                    ..Default::default()
                },
                Job {
                    old_id: "local-c".into(),
                    title: "C".into(),
                    state: JobState::Paused,
                    bytes: 2048,
                    total_size: 8192,
                    ext: "flac".into(),
                    ..Default::default()
                },
                Job {
                    old_id: "local-d".into(),
                    title: "D".into(),
                    state: JobState::Error,
                    error: Some("sync.download.missing_on_pc".into()),
                    ..Default::default()
                },
            ],
        };
        save_queue(&dir, &doc).unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(QUEUE_FILE)).unwrap()).unwrap();
        assert_eq!(raw["schema_version"], 1);
        assert_eq!(raw["jobs"][0]["state"], "downloading");
        assert_eq!(raw["jobs"][1]["state"], "waiting_for_pc");
        assert_eq!(raw["wifi_only"], true);

        let loaded = load_queue(&dir);
        assert_eq!(loaded, doc);
        assert!(loaded.wifi_only);
        let recovered = loaded.recover_after_restart();
        assert_eq!(recovered.jobs[0].state, JobState::Queued);
        assert_eq!(recovered.jobs[0].bytes, 1024, "resume offset survives restart");
        assert_eq!(recovered.jobs[1].state, JobState::Queued);
        assert_eq!(recovered.jobs[1].error, None);
        assert_eq!(recovered.jobs[2].state, JobState::Paused);
        assert_eq!(recovered.jobs[3].state, JobState::Error);
        assert_eq!(
            recovered.jobs[3].error.as_deref(),
            Some("sync.download.missing_on_pc")
        );

        // Partial old file (no schema_version, missing fields) decodes additively.
        std::fs::write(
            dir.join(QUEUE_FILE),
            br#"{"jobs":[{"old_id":"local-old","title":"Old"}]}"#,
        )
        .unwrap();
        let old = load_queue(&dir);
        assert_eq!(old.schema_version, 1);
        assert_eq!(old.jobs.len(), 1);
        assert_eq!(old.jobs[0].state, JobState::Queued);
        assert_eq!(old.jobs[0].title, "Old");
        assert_eq!(old.jobs[0].bytes, 0);
        assert!(!old.wifi_only, "wifi_only defaults to false for old files");

        // Newer schema is backed up and not interpreted.
        std::fs::write(dir.join(QUEUE_FILE), br#"{"schema_version":99,"jobs":[]}"#).unwrap();
        let newer = load_queue(&dir);
        assert!(newer.jobs.is_empty());
        assert!(dir.join("pc-downloads.json.v99.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_is_sequential_and_stops_at_waiting_blocker() {
        let queued = Job {
            old_id: "q".into(),
            state: JobState::Queued,
            ..Default::default()
        };
        let error = Job {
            old_id: "e".into(),
            state: JobState::Error,
            ..Default::default()
        };
        let wait = Job {
            old_id: "w".into(),
            state: JobState::WaitingForPc,
            ..Default::default()
        };
        let paused = Job {
            old_id: "p".into(),
            state: JobState::Paused,
            ..Default::default()
        };
        let doc = QueueDoc {
            schema_version: 1,
            jobs: vec![error.clone(), queued.clone(), queued.clone()],
            ..QueueDoc::default()
        };
        assert_eq!(doc.scan(), Scan::Run(1));
        let blocked = QueueDoc {
            schema_version: 1,
            jobs: vec![wait, queued.clone()],
            ..QueueDoc::default()
        };
        assert_eq!(blocked.scan(), Scan::Blocked);
        let idle = QueueDoc {
            schema_version: 1,
            jobs: vec![error, paused],
            ..QueueDoc::default()
        };
        assert_eq!(idle.scan(), Scan::Idle);
    }

    #[test]
    fn final_path_lookup_ignores_part_and_foreign_audio() {
        let dir = temp();
        let imports = dir.join("imports");
        std::fs::create_dir_all(&imports).unwrap();
        std::fs::write(imports.join("local-a.part"), b"x").unwrap();
        std::fs::write(imports.join("local-a.exe"), b"x").unwrap();
        assert_eq!(final_path_for(&dir, "local-a", "mp3"), None);
        std::fs::write(imports.join("local-a.m4a"), b"done").unwrap();
        let found = final_path_for(&dir, "local-a", "").unwrap();
        assert_eq!(found.extension().and_then(|e| e.to_str()), Some("m4a"));
        assert!(final_path_for(&dir, "local-a", "mp3").is_some(), "scans allowed ext");
        assert!(final_path_for(&dir, "../escape", "").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn space_preflight_and_progress_checkpoint_helpers() {
        let mb = 1024 * 1024;
        assert!(space_ok(100 * mb, 50 * mb));
        assert!(!space_ok(50 * mb, 50 * mb), "reserve margin is required");
        assert!(space_ok(SPACE_MARGIN_BYTES, 0));
        assert!(!space_ok(SPACE_MARGIN_BYTES - 1, 0));
        // Persist checks every ~8 MiB, never per 1 MiB chunk and never backwards.
        assert!(!should_persist_progress(0, mb));
        assert!(should_persist_progress(0, PERSIST_EVERY_BYTES));
        assert!(!should_persist_progress(
            PERSIST_EVERY_BYTES,
            PERSIST_EVERY_BYTES + mb
        ));
        assert!(should_persist_progress(
            PERSIST_EVERY_BYTES + mb,
            2 * PERSIST_EVERY_BYTES
        ));
        assert!(!should_persist_progress(2 * PERSIST_EVERY_BYTES, mb));
    }

    #[test]
    fn network_rules_pause_and_resume_keys() {
        assert!(network_allowed(false, true, false), "Wi-Fi off is ok unless wifi_only");
        assert!(!network_allowed(true, true, false), "wifi_only blocks mobile data");
        assert!(network_allowed(true, true, true));
        assert!(!network_allowed(false, false, true), "airplane mode blocks everything");
        assert_eq!(
            network_pause_key(false, false, false),
            Some("sync.download.no_network")
        );
        assert_eq!(
            network_pause_key(true, true, false),
            Some("sync.download.wifi_wait")
        );
        assert_eq!(network_pause_key(true, true, true), None);
        assert_eq!(network_pause_key(false, true, false), None);
    }

    #[test]
    fn network_pause_marks_active_jobs_and_preserves_progress() {
        let mut doc = QueueDoc {
            wifi_only: false,
            jobs: vec![
                Job {
                    old_id: "downloading".into(),
                    state: JobState::Downloading,
                    bytes: 1234,
                    total_size: 5000,
                    ..Default::default()
                },
                Job {
                    old_id: "queued".into(),
                    state: JobState::Queued,
                    ..Default::default()
                },
                Job {
                    old_id: "waiting".into(),
                    state: JobState::WaitingForPc,
                    ..Default::default()
                },
                Job {
                    old_id: "already-paused".into(),
                    state: JobState::Paused,
                    error: Some("sync.download.no_space".into()),
                    ..Default::default()
                },
                Job {
                    old_id: "done".into(),
                    state: JobState::Done,
                    bytes: 5000,
                    total_size: 5000,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert!(pause_jobs_for_network(&mut doc, "sync.download.wifi_wait"));
        for job in &doc.jobs[..3] {
            assert_eq!(job.state, JobState::Paused, "{}", job.old_id);
            assert_eq!(job.error.as_deref(), Some("sync.download.wifi_wait"));
        }
        assert_eq!(doc.jobs[0].bytes, 1234, "progress is kept for resume");
        assert_eq!(doc.jobs[0].total_size, 5000);
        assert_eq!(
            doc.jobs[3].error.as_deref(),
            Some("sync.download.no_space"),
            "unrelated paused jobs keep their own reason"
        );
        assert_eq!(doc.jobs[4].state, JobState::Done);
        assert!(!pause_jobs_for_network(&mut doc, "sync.download.no_network"));
    }

    #[test]
    fn wifi_only_toggle_contract_pauses_on_current_network() {
        let src = include_str!("pc_downloads.rs");
        let start = src.find("pub fn set_wifi_only").expect("set_wifi_only");
        let end = src[start..]
            .find("pub fn enqueue_tracks")
            .map(|i| start + i)
            .expect("enqueue_tracks");
        let body = &src[start..end];
        assert!(body.contains("let net = current_net()"));
        assert!(body.contains("network_pause_key(true, net.online, net.wifi_ok)"));
        assert!(body.contains("pause_jobs_for_network(&mut engine.doc, key)"));
        assert!(body.contains("token = engine.cancel.take()"));
        assert!(body.contains("token.cancel()"));
        assert!(body.contains("toast_error(t(key))"));
        assert!(
            body.contains("save_engine(&engine)"),
            "the new preference and pause reasons are persisted together"
        );
    }

    #[test]
    fn active_job_tap_shows_already_queued_toast() {
        let src = include_str!("pc_downloads.rs");
        let start = src.find("fn interactive_download").expect("interactive_download");
        let end = src[start..]
            .find("/// Retry one failed/waiting job")
            .map(|i| start + i)
            .expect("retry");
        let body = &src[start..end];
        assert!(body.contains("JobState::Queued | JobState::Downloading"));
        assert!(body.contains("already_active = true"));
        assert!(body.contains("if already_active"));
        assert!(body.contains("toast(t(\"sync.download.already_queued\"))"));
    }

    #[test]
    fn android_contract_covers_download_service_and_network_bridge() {
        let main = include_str!("../../mobile/android/MainActivity.kt");
        let service = include_str!("../../mobile/android/OpenWaveDownloadService.kt");
        let init = include_str!("../../mobile/android/openwave-android.init.gradle");
        let toml = include_str!("../../Dioxus.toml");
        let android_rs = include_str!("../platform/android.rs");
        let media_rs = include_str!("../sync/media.rs");
        let client_rs = include_str!("../sync/media_client.rs");

        // Every platform action emitted by Rust must have a Kotlin branch.
        for action in ["freeSpace", "logPcDownload", "downloadService", "appState"] {
            assert!(
                main.contains(&format!("\"{action}\" ->")),
                "MainActivity.platformCall is missing branch for {action}"
            );
            assert!(
                android_rs.contains(&format!("\"{action}\"")),
                "platform/android.rs does not use {action}"
            );
        }
        // New JNI callbacks declared in Kotlin and implemented in Rust.
        for cb in [
            "nativeOnNetworkState",
            "nativeOnDownloadServiceBlocked",
            "nativeOnAppForeground",
            "nativeOnAppBackground",
            "nativeOnDownloadAction",
        ] {
            assert!(
                main.contains(&format!("external fun {cb}")),
                "OpenWaveBridge is missing {cb}"
            );
            assert!(
                android_rs.contains(&format!(
                    "Java_dev_dioxus_main_OpenWaveBridge_{cb}"
                )),
                "Rust JNI export is missing {cb}"
            );
        }
        assert!(main.contains("OpenWaveNetworkMonitor.ensureRegistered"));
        assert!(main.contains("OpenWaveDownloadService.stopNow(appContext)"));
        assert!(main.contains("\"downloadService\" -> OpenWaveDownloadService.syncFromEngine"));

        // Separate FGS file, dataSync type + manifest injection, minimal permissions (C6).
        assert!(service.contains("class OpenWaveDownloadService : Service()"));
        assert!(service.contains("ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC"));
        // Beta.7 battery policy: plain WIFI_MODE_FULL, timeout-bounded wake lock only while
        // running, no locks for queued/waiting/paused, FGS stopped when not transferring.
        assert!(service.contains("WifiManager.WIFI_MODE_FULL"));
        assert!(
            !service.contains("WIFI_MODE_FULL_LOW_LATENCY"),
            "download queue must not hold the low-latency Wi-Fi lock"
        );
        assert!(service.contains("PARTIAL_WAKE_LOCK"));
        assert!(service.contains("setLocks(next.state == \"running\")"));
        assert!(service.contains("acquire(WAKE_TIMEOUT_MS)"));
        assert!(service.contains("releaseLocks("));
        assert!(service.contains("stopForeground(STOP_FOREGROUND_REMOVE)"));
        assert!(service.contains("private const val WAKE_TIMEOUT_MS"));
        assert!(service.contains("ACTION_PAUSE") && service.contains("ACTION_CANCEL"));
        assert!(service.contains("nativeOnDownloadAction"));
        assert!(service.contains("nativeOnDownloadServiceBlocked()"));
        assert!(service.contains("OpenWaveNetworkMonitor"));
        assert!(service.contains("ConnectivityManager.NetworkCallback"));
        assert!(
            service.contains("registerDefaultNetworkCallback(callback)"),
            "monitor must use the default-network callback (callback-scoped state)"
        );
        assert!(service.contains("private var currentNetwork: Network? = null"));
        assert!(service.contains("override fun onLost(network: Network)"));
        assert!(service.contains("emitOffline()"));
        assert!(service.contains("publishState(false, false, false)"));
        assert!(service.contains("startForegroundService(intent)"));
        assert!(!service.contains("getStringExtra"), "no Intent command channel");
        assert!(init.contains("dev.dioxus.main.OpenWaveDownloadService"));
        assert!(init.contains("android:exported=\"false\""));
        assert!(init.contains("android:foregroundServiceType=\"dataSync\""));
        assert!(init.contains("OPENWAVE_ANDROID_EXTRA_DIR"));
        assert!(init.contains("endsWith('.kt')"));
        let diag = include_str!("../../mobile/android/DiagLog.kt");
        assert!(diag.contains("object DiagLog"));
        assert!(diag.contains("android.log"));
        assert!(main.contains("DiagLog.init(applicationContext)"));
        assert!(service.contains("DiagLog.init(applicationContext)"));
        assert!(toml.contains("FOREGROUND_SERVICE_DATA_SYNC"));
        assert!(!toml.contains("ACCESS_WIFI_STATE"));

        // Stage 1/stage 3 contracts remain wired.
        assert!(media_rs.contains("/media/v1/manifest"));
        assert!(client_rs.contains("media-manifest"));
        assert!(client_rs.contains("download_resumable"));
        assert!(client_rs.contains("offset == size"));
        assert!(
            !std::path::Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/features/sync_download.rs"
            ))
            .exists(),
            "legacy sync_download.rs must stay removed"
        );
    }

    #[test]
    fn relink_replaces_placeholder_without_dropping_queue() {
        let mut list = vec![track("a"), track("local-old"), track("c")];
        let new = Track {
            id: "local-new".into(),
            title: "Downloaded".into(),
            ..Default::default()
        };
        let at = replace_downloaded(&mut list, 1, "local-old", &new);
        assert_eq!(at, 1);
        assert_eq!(list.len(), 3);
        assert_eq!(list[1].id, "local-new");
        assert_eq!(list[0].id, "a");
        assert_eq!(list[2].id, "c");
        assert_eq!(replace_downloaded(&mut [], 5, "x", &new), 0);

        let mut many = vec![track("a"), track("old-1"), track("old-2")];
        let pairs = vec![
            ("old-1".to_owned(), track("new-1")),
            ("old-2".to_owned(), track("new-2")),
        ];
        assert_eq!(replace_downloaded_many(&mut many, 2, &pairs), 2);
        assert_eq!(many[1].id, "new-1");
        assert_eq!(many[2].id, "new-2");
    }
}
