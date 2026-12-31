//! On-device bug reports: complaint text + diagnostic snapshot + recent logs, stored locally in
//! `bug-reports/` and optionally exported through Android's document picker. Nothing is uploaded
//! automatically; tokens/secrets are never included.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::logging;
use crate::store::library::Library;
use crate::sync::state::SyncState;

pub const REPORT_DIR: &str = "bug-reports";
/// Independent quotas: a noisy android.log must never hide Rust playback/sync events.
const RUST_LOG_TAIL_BYTES: usize = 128 * 1024;
const ANDROID_LOG_TAIL_BYTES: usize = 128 * 1024;

pub struct BugReport {
    pub path: PathBuf,
    pub file_name: String,
    pub text: String,
}

fn library_summary_text(lib: &Library) -> String {
    format!(
        "playlists={} liked={} history={} local_files={} remote_local={} relinked={}",
        lib.playlists.len(),
        lib.liked.len(),
        lib.history.len(),
        lib.local_files.len(),
        lib.remote_local.len(),
        lib.relinked.len()
    )
}

fn sync_summary_text(state: &SyncState) -> String {
    let media = state
        .media_server
        .as_ref()
        .map(|m| format!("host={} port={}", m.host, m.port))
        .unwrap_or_else(|| "none".to_owned());
    format!(
        "device_id_present={} last_sync_ms={} last_packet_id={} applied_packets={} media_token_present={} media_server={}",
        !state.device_id.trim().is_empty(),
        state.last_sync_ms,
        state.last_packet_id.as_deref().unwrap_or("none"),
        state.applied_packets.len(),
        state.media_token.is_some(),
        media,
    )
}

fn queue_summary_text(dir: &Path) -> String {
    let doc = crate::features::pc_downloads::load_queue(dir);
    let mut out = format!("wifi_only={} jobs={}", doc.wifi_only, doc.jobs.len());
    for job in doc.jobs.iter().take(30) {
        out.push_str(&format!(
            "\n  job id={} state={:?} bytes={}/{} attempts={} error={} title={}",
            job.old_id,
            job.state,
            job.bytes,
            job.total_size,
            job.attempts,
            job.error.as_deref().unwrap_or(""),
            job.title,
        ));
    }
    if doc.jobs.len() > 30 {
        out.push_str(&format!("\n  ... and {} more", doc.jobs.len() - 30));
    }
    out
}

fn downloads_summary_text(dir: &Path) -> String {
    let mut files = 0usize;
    let mut bytes = 0u64;
    if let Ok(entries) = std::fs::read_dir(dir.join("downloads")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("audio") {
                files += 1;
                bytes += path.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    format!("offline_downloads={files} bytes={bytes}")
}

async fn platform_snapshot(dir: &Path) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("os".into(), std::env::consts::OS.into());
    map.insert("arch".into(), std::env::consts::ARCH.into());
    map.insert("data_dir".into(), dir.display().to_string().into());
    map.insert("language".into(), crate::i18n::language().code().into());
    #[cfg(target_os = "android")]
    {
        if let Some(info) = crate::platform::android::device_info().await {
            map.insert("device".into(), info);
        }
        let (net, _) = crate::platform::android::network_snapshot();
        map.insert(
            "network".into(),
            json!({ "online": net.online, "wifi": net.wifi, "metered": net.metered }),
        );
        if let Some(free) = crate::platform::android::free_space(dir).await {
            map.insert("free_bytes".into(), free.into());
        }
        if let Some(state) = crate::platform::android::app_state().await {
            map.insert("app_state".into(), state);
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Ok(computer) = std::env::var("COMPUTERNAME") {
            map.insert("computer".into(), computer.into());
        }
    }
    Value::Object(map)
}

/// Build and write the report file. `complaint` is stored verbatim; `dir` is the OpenWave data dir.
pub async fn create_bug_report(dir: &Path, complaint: &str) -> Result<BugReport, String> {
    let now = logging::now_ms();
    let stamp = logging::iso_utc(now)
        .replace(['-', ':', '.'], "")
        .replace('T', "-")
        .replace('Z', "");
    let file_name = format!("openwave-bug-{stamp}.txt");
    let platform = platform_snapshot(dir).await;
    let lib = crate::store::library().get();
    let sync_state = SyncState::load(dir);
    let crash = std::fs::read_to_string(dir.join(crate::store::datadir::CRASH_LOG))
        .unwrap_or_default();
    let mut crash_tail = crash;
    if crash_tail.len() > 16 * 1024 {
        crash_tail = crash_tail[crash_tail.len() - 16 * 1024..].to_owned();
    }
    let rust_logs = logging::tail_rust_text(RUST_LOG_TAIL_BYTES);
    let android_logs = logging::tail_android_text(ANDROID_LOG_TAIL_BYTES);
    let logs = format!(
        "--- openwave.log ---\n{}\n--- android.log ---\n{}",
        rust_logs.trim_end(),
        android_logs.trim_end(),
    );
    let text = format!(
        "OpenWave bug report\n\
         Created: {}\n\
         App: {} ({})\n\
         Platform: {}\n\
         Library: {}\n\
         Sync: {}\n\
         PC downloads: {}\n\
         Online downloads: {}\n\
         \n=== Complaint ===\n{}\n\
         \n=== Crash log (tail) ===\n{}\n\
         \n=== Logs (tail) ===\n{}\n",
        logging::iso_utc(now),
        env!("OPENWAVE_VERSION_NAME"),
        env!("OPENWAVE_BUILD_COMMIT"),
        serde_json::to_string_pretty(&platform).unwrap_or_default(),
        library_summary_text(&lib),
        sync_summary_text(&sync_state),
        queue_summary_text(dir),
        downloads_summary_text(dir),
        complaint.trim(),
        crash_tail.trim(),
        logs.trim_end(),
    );
    let report_dir = dir.join(REPORT_DIR);
    std::fs::create_dir_all(&report_dir).map_err(|e| e.to_string())?;
    crate::store::persist::write_atomic(&report_dir, &file_name, text.as_bytes())
        .map_err(|e| e.to_string())?;
    let path = report_dir.join(&file_name);
    logging::info_data(
        "diagnostics",
        "bug_report_saved",
        json!({ "file": file_name, "bytes": text.len(), "complaint_len": complaint.trim().chars().count() }),
    );
    Ok(BugReport {
        path,
        file_name,
        text,
    })
}

/// Android: let the user pick where to save the report via SAF (`saveFile` platform action).
pub async fn export_report(report: &BugReport) -> bool {
    #[cfg(target_os = "android")]
    {
        let payload = json!({
            "mime": "text/plain",
            "name": report.file_name,
            "source": report.path.to_string_lossy(),
        })
        .to_string();
        let ok = crate::platform::android::request("saveFile", &payload)
            .await
            .map(|out| out == "true")
            .unwrap_or(false);
        if ok {
            logging::info_data(
                "diagnostics",
                "bug_report_exported",
                json!({ "file": report.file_name }),
            );
        } else {
            logging::warn_data(
                "diagnostics",
                "bug_report_not_exported",
                json!({ "file": report.file_name }),
            );
        }
        ok
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = report;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_never_include_secret_tokens() {
        let state = SyncState {
            device_id: "device-1".into(),
            last_packet_id: Some("packet-1".into()),
            applied_packets: vec!["packet-1".into()],
            media_token: Some("SECRET_MEDIA_TOKEN".into()),
            media_server: Some(crate::sync::protocol::MediaServerInfo {
                host: "192.168.1.5".into(),
                port: 41239,
                token: "SECRET_PC_TOKEN".into(),
            }),
            ..Default::default()
        };
        let text = sync_summary_text(&state);
        assert!(text.contains("device_id_present=true"));
        assert!(text.contains("host=192.168.1.5 port=41239"));
        assert!(text.contains("media_token_present=true"));
        assert!(!text.contains("SECRET_MEDIA_TOKEN"));
        assert!(!text.contains("SECRET_PC_TOKEN"));
    }

    #[test]
    fn library_summary_counts_collection() {
        let lib = Library::default();
        let text = library_summary_text(&lib);
        assert!(text.contains("playlists=0"));
        assert!(text.contains("remote_local=0"));
    }
}
