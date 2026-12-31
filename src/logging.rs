//! Local diagnostic logger shared by Desktop and Android.
//!
//! Writes JSON Lines to `<data_dir>/logs/openwave.log` (rotated: `.1`, `.2`, `.3`, 2 MiB each),
//! never uploads anything, and keeps secrets out of call sites (callers must not pass QR/media
//! tokens). Android also has a separate Kotlin bridge log `logs/android.log`; bug reports combine
//! both with device/network/library/sync summaries.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};

pub const LOG_DIR: &str = "logs";
pub const LOG_FILE: &str = "openwave.log";
pub const LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const LOG_BACKUPS: u8 = 3;

static LOGGER: OnceLock<Mutex<FileLogger>> = OnceLock::new();
static DEBUG_MODE: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// Plain UTC timestamp (`2026-12-30T23:42:01.123Z`) without an external time crate.
pub fn iso_utc(ms: u64) -> String {
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let (hour, minute, second) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub struct FileLogger {
    dir: PathBuf,
    cap: u64,
    backups: u8,
}

impl FileLogger {
    pub fn new(data_dir: &Path, cap: u64, backups: u8) -> Self {
        let dir = data_dir.join(LOG_DIR);
        let _ = fs::create_dir_all(&dir);
        Self { dir, cap, backups }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(LOG_FILE)
    }

    fn rotate(&self, path: &Path) {
        let Ok(meta) = fs::metadata(path) else {
            return;
        };
        if meta.len() < self.cap {
            return;
        }
        let dir = path.parent().unwrap_or(&self.dir);
        let newest = dir.join(format!("{LOG_FILE}.{}", self.backups));
        let _ = fs::remove_file(&newest);
        for i in (1..self.backups).rev() {
            let from = dir.join(format!("{LOG_FILE}.{i}"));
            let to = dir.join(format!("{LOG_FILE}.{}", i + 1));
            if from.exists() {
                let _ = fs::rename(&from, &to);
            }
        }
        let _ = fs::rename(path, dir.join(format!("{LOG_FILE}.1")));
    }

    /// Append one structured JSON line. Returns the serialized line length on success.
    pub fn write(
        &self,
        level: Level,
        target: &str,
        msg: &str,
        data: Option<&Value>,
    ) -> std::io::Result<()> {
        let now = now_ms();
        let line = json!({
            "ts": now,
            "time": iso_utc(now),
            "level": level.as_str(),
            "target": target,
            "msg": msg,
            "data": data.cloned().unwrap_or(Value::Null),
        });
        let mut text = serde_json::to_string(&line).unwrap_or_default();
        text.push('\n');
        let path = self.path();
        self.rotate(&path);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        file.write_all(text.as_bytes())?;
        file.flush()?;
        Ok(())
    }
}

/// Initialise file logging for a data directory (called from `backend::init`).
pub fn init(data_dir: &Path) {
    let dir = data_dir.join(LOG_DIR);
    let _ = fs::create_dir_all(&dir);
    let debug = fs::read_to_string(dir.join("debug-mode"))
        .map(|s| s.trim() != "0")
        .unwrap_or(true);
    DEBUG_MODE.store(debug, Ordering::Relaxed);
    let _ = LOGGER.set(Mutex::new(FileLogger::new(
        data_dir,
        LOG_MAX_BYTES,
        LOG_BACKUPS,
    )));
}

pub fn is_initialized() -> bool {
    LOGGER.get().is_some()
}

pub fn debug_enabled() -> bool {
    DEBUG_MODE.load(Ordering::Relaxed)
}

/// Persist the verbose-logging toggle (`logs/debug-mode` = `1` / `0`).
pub fn set_debug_enabled(enabled: bool) {
    DEBUG_MODE.store(enabled, Ordering::Relaxed);
    if let Some(dir) = LOGGER.get().and_then(|l| l.lock().ok().map(|l| l.dir.clone())) {
        let _ = fs::write(dir.join("debug-mode"), if enabled { "1\n" } else { "0\n" });
    }
    info_data(
        "diagnostics",
        "debug_mode_changed",
        serde_json::json!({ "enabled": enabled }),
    );
}

pub fn log(level: Level, target: &str, msg: &str, data: Option<Value>) {
    if level == Level::Debug && !debug_enabled() {
        return;
    }
    let Some(lock) = LOGGER.get() else {
        return;
    };
    let guard = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = guard.write(level, target, msg, data.as_ref());
    drop(guard);
    // Desktop console mirror: warnings/errors and main events stay visible in terminal logs.
    #[cfg(not(ow_mobile))]
    if matches!(level, Level::Warn | Level::Error) {
        eprintln!("OpenWave [{}] {}: {}", level.as_str(), target, msg);
    }
}

pub fn debug(target: &str, msg: &str) {
    log(Level::Debug, target, msg, None);
}
pub fn info(target: &str, msg: &str) {
    log(Level::Info, target, msg, None);
}
pub fn warn(target: &str, msg: &str) {
    log(Level::Warn, target, msg, None);
}
pub fn error(target: &str, msg: &str) {
    log(Level::Error, target, msg, None);
}
pub fn debug_data(target: &str, msg: &str, data: Value) {
    log(Level::Debug, target, msg, Some(data));
}
pub fn info_data(target: &str, msg: &str, data: Value) {
    log(Level::Info, target, msg, Some(data));
}
pub fn warn_data(target: &str, msg: &str, data: Value) {
    log(Level::Warn, target, msg, Some(data));
}
pub fn error_data(target: &str, msg: &str, data: Value) {
    log(Level::Error, target, msg, Some(data));
}

/// Log a user-facing error object without leaking encrypted material.
pub fn coded_error(target: &str, context: &str, err: &dyn crate::backend::error::Coded) {
    error_data(
        target,
        context,
        json!({ "code": err.code() }),
    );
}

/// Directory containing `openwave.log` (after init).
pub fn log_dir() -> Option<PathBuf> {
    LOGGER.get().map(|l| {
        l.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .dir
            .clone()
    })
}

const ANDROID_LOG_FILE: &str = "android.log";
const ANDROID_LOG_BACKUPS: u8 = 3;

/// Read rotated log files oldest-to-newest and return the newest `max_bytes` text.
fn tail_logs(dir: &Path, file: &str, backups: u8, max_bytes: usize) -> String {
    let mut all = Vec::new();
    for i in (1..=backups).rev() {
        if let Ok(bytes) = fs::read(dir.join(format!("{file}.{i}"))) {
            all.extend_from_slice(&bytes);
        }
    }
    if let Ok(bytes) = fs::read(dir.join(file)) {
        all.extend_from_slice(&bytes);
    }
    if all.len() <= max_bytes {
        String::from_utf8_lossy(&all).into_owned()
    } else {
        String::from_utf8_lossy(&all[all.len() - max_bytes..]).into_owned()
    }
}

/// Newest `max_bytes` of the Rust `openwave.log` (including its rotated backups only).
pub fn tail_rust_text(max_bytes: usize) -> String {
    let Some(dir) = log_dir() else {
        return String::new();
    };
    tail_logs(&dir, LOG_FILE, LOG_BACKUPS, max_bytes)
}

/// Newest `max_bytes` of the Kotlin `android.log` (including `.1`..`.3` rotations).
/// Kept independent from the Rust tail so a noisy Kotlin log can never hide Rust events.
pub fn tail_android_text(max_bytes: usize) -> String {
    let Some(dir) = log_dir() else {
        return String::new();
    };
    tail_logs(&dir, ANDROID_LOG_FILE, ANDROID_LOG_BACKUPS, max_bytes)
}

/// Concatenate rotated log files from oldest to newest and return the newest `max_bytes` text.
pub fn tail_text(max_bytes: usize) -> String {
    let Some(dir) = log_dir() else {
        return String::new();
    };
    let rust = tail_logs(&dir, LOG_FILE, LOG_BACKUPS, usize::MAX);
    let android = tail_logs(&dir, ANDROID_LOG_FILE, ANDROID_LOG_BACKUPS, usize::MAX);
    let mut combined = rust.into_bytes();
    if !android.is_empty() {
        combined.extend_from_slice(b"\n--- android.log ---\n");
        combined.extend_from_slice(android.as_bytes());
    }
    if combined.len() <= max_bytes {
        String::from_utf8_lossy(&combined).into_owned()
    } else {
        String::from_utf8_lossy(&combined[combined.len() - max_bytes..]).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ow-log-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn iso_timestamps_are_utc() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_utc(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn json_lines_rotate_and_keep_newest_tail() {
        let d = temp();
        let logger = FileLogger::new(&d, 300, 2);
        for i in 0..20 {
            logger
                .write(
                    Level::Info,
                    "test",
                    &format!("event {i}"),
                    Some(&json!({ "i": i })),
                )
                .unwrap();
        }
        let path = logger.path();
        assert!(path.exists());
        assert!(fs::metadata(&path).unwrap().len() <= 300);
        assert!(d.join(LOG_DIR).join(format!("{LOG_FILE}.1")).exists());
        let newest = fs::read_to_string(&path).unwrap();
        assert!(newest.contains("event 19"));
        assert!(newest.lines().all(|l| serde_json::from_str::<Value>(l).is_ok()));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn log_tails_are_independent_per_source() {
        let d = temp();
        fs::write(d.join("openwave.log.1"), "RUST_OLD\n").unwrap();
        fs::write(d.join("openwave.log"), "RUST_NEW\n").unwrap();
        fs::write(d.join("android.log.1"), "KOTLIN_OLD\n").unwrap();
        fs::write(d.join("android.log"), "KOTLIN_NEW\n").unwrap();
        let rust = tail_logs(&d, LOG_FILE, LOG_BACKUPS, 1024);
        let android = tail_logs(&d, ANDROID_LOG_FILE, ANDROID_LOG_BACKUPS, 1024);
        assert!(rust.contains("RUST_OLD") && rust.contains("RUST_NEW"));
        assert!(!rust.contains("KOTLIN"));
        assert!(android.contains("KOTLIN_OLD") && android.contains("KOTLIN_NEW"));
        assert!(!android.contains("RUST"));
        let tiny = tail_logs(&d, LOG_FILE, LOG_BACKUPS, 9);
        assert_eq!(tiny.len(), 9);
        assert!(tiny.ends_with("RUST_NEW\n"));
        // A bloated android.log (well past the per-source quota) must not displace Rust lines;
        // the Android tail is clamped to the newest bytes of its own rotated files.
        fs::write(d.join("android.log"), "NOISE\n".repeat(40_000) + "ANDROID_END\n").unwrap();
        fs::write(d.join("android.log.2"), "ANDROID_OLDER\n").unwrap();
        let rust_after = tail_logs(&d, LOG_FILE, LOG_BACKUPS, 1024);
        assert_eq!(rust_after, rust, "Rust tail is unaffected by Kotlin log size");
        let android_after = tail_logs(&d, ANDROID_LOG_FILE, ANDROID_LOG_BACKUPS, 64);
        assert_eq!(android_after.len(), 64);
        assert!(android_after.ends_with("ANDROID_END\n"));
        assert!(!android_after.contains("RUST"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn debug_toggle_is_honoured_after_init() {
        let d = temp();
        init(&d);
        set_debug_enabled(false);
        let before = fs::metadata(d.join(LOG_DIR).join(LOG_FILE))
            .map(|m| m.len())
            .unwrap_or(0);
        debug("test", "hidden");
        let after = fs::metadata(d.join(LOG_DIR).join(LOG_FILE))
            .map(|m| m.len())
            .unwrap_or(0);
        assert_eq!(before, after);
        assert!(!debug_enabled());
        set_debug_enabled(true);
        let _ = fs::remove_dir_all(&d);
    }
}
