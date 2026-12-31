//! Android JNI host bridge shared by platform services and the audio engine.
//!
//! `MainActivity.onCreate` calls `OpenWaveBridge.nativeInit(host, context)` once on a Java thread;
//! we keep global references to that host object (`OpenWaveHost`) and application context. Calling
//! instance methods on the cached host avoids `FindClass`, which on Android cannot see app classes
//! from threads attached to the JVM by native code.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::jlong;
use jni::JNIEnv;
use tokio::sync::{oneshot, Notify};

static HOST: Mutex<Option<GlobalRef>> = Mutex::new(None);
static CONTEXT: Mutex<Option<GlobalRef>> = Mutex::new(None);
static NEXT_REQUEST: AtomicI64 = AtomicI64::new(1);
static PENDING: Mutex<Option<HashMap<i64, oneshot::Sender<String>>>> = Mutex::new(None);
/// System Back presses forwarded by the activity (consumed by the mobile shell).
static BACK_PRESSES: AtomicUsize = AtomicUsize::new(0);
/// Back presses that only dismissed the soft keyboard (blur the text field, nothing else).
static KEYBOARD_BACKS: AtomicUsize = AtomicUsize::new(0);
/// Text handed to the app through Android intents (`ACTION_VIEW` deep links, `ACTION_SEND` text).
static INTENT_TEXTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Local file paths copied from shared audio attachments (`ACTION_SEND` + `EXTRA_STREAM`).
static SHARED_FILES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Stop the playback service and clear its SharedPreferences before a full data wipe.
pub(crate) fn wipe_playback_state() {
    call_platform("wipePlayback", "");
}

/// Free bytes available in the app data directory (Android `StatFs`), for per-job preflight.
pub(crate) async fn free_space(dir: &std::path::Path) -> Option<u64> {
    let payload = serde_json::json!({ "path": dir.to_string_lossy() }).to_string();
    let out = request("freeSpace", &payload).await?;
    match out.trim().parse::<u64>() {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            crate::logging::warn_data(
                "android_bridge",
                "free_space_parse_failed",
                serde_json::json!({ "raw": out }),
            );
            None
        }
    }
}

/// Log a PC-download start/checkpoint offset to logcat (resume verification on device).
pub(crate) fn log_pc_download(event: &str, id: &str, offset: u64, total: u64) {
    let payload = serde_json::json!({
        "event": event,
        "id": id,
        "offset": offset,
        "total": total,
    })
    .to_string();
    call_platform("logPcDownload", &payload);
}

/// Last network state pushed by Kotlin's ConnectivityManager callback.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NetworkState {
    pub online: bool,
    pub wifi: bool,
    pub metered: bool,
}

static NETWORK: Mutex<NetworkState> = Mutex::new(NetworkState {
    online: true,
    wifi: true,
    metered: false,
});
static NETWORK_SEQ: AtomicU64 = AtomicU64::new(0);
/// Set by Kotlin when a background `startForegroundService(OpenWaveDownloadService)` is refused.
static SERVICE_BLOCKED: AtomicBool = AtomicBool::new(false);
/// Incremented on every `MainActivity.onResume` so the Rust watcher can retry a blocked start.
static FOREGROUND_SEQ: AtomicU64 = AtomicU64::new(0);
/// Activity resumed/visible state; background work/UI ticks must not run when false.
static APP_FOREGROUND: AtomicBool = AtomicBool::new(true);
/// Event wake-ups replace the old 4 Hz / 8 Hz polling loops on Android.
static PC_EVENTS: OnceLock<Notify> = OnceLock::new();
static NAV_EVENTS: OnceLock<Notify> = OnceLock::new();
/// Notification action buttons (pause/cancel) pushed from Kotlin; drained on the Dioxus runtime.
static DOWNLOAD_ACTIONS: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(crate) fn app_foreground() -> bool {
    APP_FOREGROUND.load(Ordering::Relaxed)
}

pub(crate) fn notify_pc_event() {
    PC_EVENTS.get_or_init(Notify::new).notify_one();
}

pub(crate) async fn wait_for_pc_event() {
    PC_EVENTS.get_or_init(Notify::new).notified().await;
}

fn notify_nav_event() {
    NAV_EVENTS.get_or_init(Notify::new).notify_one();
}

pub(crate) async fn wait_for_nav_event() {
    NAV_EVENTS.get_or_init(Notify::new).notified().await;
}

pub(crate) fn network_snapshot() -> (NetworkState, u64) {
    let state = *NETWORK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    (state, NETWORK_SEQ.load(Ordering::Relaxed))
}

pub(crate) fn service_blocked() -> bool {
    SERVICE_BLOCKED.load(Ordering::Relaxed)
}

pub(crate) fn clear_service_blocked() {
    SERVICE_BLOCKED.store(false, Ordering::Relaxed);
}

pub(crate) fn foreground_seq() -> u64 {
    FOREGROUND_SEQ.load(Ordering::Relaxed)
}

/// Push the PC-download foreground service snapshot (start/update/stop) to Kotlin.
pub(crate) fn sync_download_service(payload: &str) {
    call_platform("downloadService", payload);
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnNetworkState(json: String)`.
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnNetworkState(
    mut env: JNIEnv,
    _class: JClass,
    json: JString,
) {
    let Ok(text) = env.get_string(&json) else {
        return;
    };
    let text: String = text.into();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let state = NetworkState {
        online: value["online"].as_bool().unwrap_or(true),
        wifi: value["wifi"].as_bool().unwrap_or(false),
        metered: value["metered"].as_bool().unwrap_or(false),
    };
    crate::logging::info_data(
        "android_bridge",
        "network_state",
        serde_json::json!({
            "online": state.online,
            "wifi": state.wifi,
            "metered": state.metered,
        }),
    );
    *NETWORK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = state;
    NETWORK_SEQ.fetch_add(1, Ordering::Relaxed);
    notify_pc_event();
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnDownloadServiceBlocked()`.
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnDownloadServiceBlocked(
    _env: JNIEnv,
    _class: JClass,
) {
    crate::logging::warn("android_bridge", "download_service_blocked_callback");
    SERVICE_BLOCKED.store(true, Ordering::Relaxed);
    notify_pc_event();
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnAppForeground()`.
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnAppForeground(
    _env: JNIEnv,
    _class: JClass,
) {
    crate::logging::debug("android_bridge", "app_foreground_callback");
    APP_FOREGROUND.store(true, Ordering::Relaxed);
    FOREGROUND_SEQ.fetch_add(1, Ordering::Relaxed);
    notify_pc_event();
}

/// Drain notification-button actions received from Kotlin since the last call.
pub(crate) fn take_download_actions() -> Vec<String> {
    std::mem::take(
        &mut DOWNLOAD_ACTIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnDownloadAction(action: String)` ("pause" | "cancel").
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnDownloadAction(
    mut env: JNIEnv,
    _class: JClass,
    action: JString,
) {
    let Ok(text) = env.get_string(&action) else {
        return;
    };
    let action: String = text.into();
    crate::logging::info_data(
        "android_bridge",
        "download_notification_action",
        serde_json::json!({ "action": action }),
    );
    DOWNLOAD_ACTIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(action);
    notify_pc_event();
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnAppBackground()`.
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnAppBackground(
    _env: JNIEnv,
    _class: JClass,
) {
    crate::logging::debug("android_bridge", "app_background_callback");
    APP_FOREGROUND.store(false, Ordering::Relaxed);
    notify_pc_event();
}

/// Match the Android status/navigation bars to the app theme (dark or light).
pub(crate) fn set_system_bars(dark: bool) {
    call_platform("systemBars", &format!("{{\"dark\":{dark}}}"));
}

/// Ask for RECORD_AUDIO (required by Android's `Visualizer` effect). Returns whether granted.
pub(crate) async fn request_audio_permission() -> bool {
    request("requestAudioPermission", "{}")
        .await
        .map(|s| s.trim() == "true")
        .unwrap_or(false)
}

/// Ask the Kotlin activity to scan a QR code with the camera. `None` on cancel/error.
pub(crate) async fn scan_qr() -> Option<String> {
    let out = request("scanQr", "{}").await?;
    serde_json::from_str::<Option<String>>(&out).ok().flatten()
}

/// Device label from Kotlin (`Manufacturer Model`, Android version, SDK).
pub(crate) async fn device_info() -> Option<serde_json::Value> {
    let out = request("deviceInfo", "{}").await?;
    serde_json::from_str(&out).ok()
}

/// Snapshot of Activity playback/download services, locks and visualizer for bug reports.
pub(crate) async fn app_state() -> Option<serde_json::Value> {
    let out = request("appState", "{}").await?;
    serde_json::from_str(&out).ok()
}

/// Take text delivered by intents since the last call (drained by the link inbox).
pub(crate) fn take_intent_texts() -> Vec<String> {
    let mut texts = INTENT_TEXTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::mem::take(&mut *texts)
}

/// Take local paths of files shared into the app since the last call.
pub(crate) fn take_shared_files() -> Vec<String> {
    let mut files = SHARED_FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::mem::take(&mut *files)
}

/// Number of system Back presses received since the last poll.
pub(crate) fn take_back_presses() -> usize {
    BACK_PRESSES.swap(0, Ordering::Relaxed)
}

/// Number of Back presses that dismissed the soft keyboard since the last poll.
pub(crate) fn take_keyboard_backs() -> usize {
    KEYBOARD_BACKS.swap(0, Ordering::Relaxed)
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnKeyboardBack()`.
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnKeyboardBack(
    _env: JNIEnv,
    _class: JClass,
) {
    KEYBOARD_BACKS.fetch_add(1, Ordering::Relaxed);
    notify_nav_event();
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnKeyboardHidden()` (IME inset went away: blur the field).
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnKeyboardHidden(
    _env: JNIEnv,
    _class: JClass,
) {
    KEYBOARD_BACKS.fetch_add(1, Ordering::Relaxed);
    notify_nav_event();
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnBackPressed()`.
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnBackPressed(
    _env: JNIEnv,
    _class: JClass,
) {
    BACK_PRESSES.fetch_add(1, Ordering::Relaxed);
    notify_nav_event();
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnIntentText(text: String)`.
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnIntentText(
    mut env: JNIEnv,
    _class: JClass,
    text: JString,
) {
    let Ok(text) = env.get_string(&text) else {
        return;
    };
    let text: String = text.into();
    INTENT_TEXTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(text);
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnSharedFiles(json: String)` (JSON array of local paths).
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnSharedFiles(
    mut env: JNIEnv,
    _class: JClass,
    json: JString,
) {
    let Ok(json) = env.get_string(&json) else {
        return;
    };
    let json: String = json.into();
    let Ok(paths) = serde_json::from_str::<Vec<String>>(&json) else {
        return;
    };
    SHARED_FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend(paths);
}

fn with_env<R>(f: impl FnOnce(&mut JNIEnv) -> R) -> Option<R> {
    let ctx = std::panic::catch_unwind(ndk_context::android_context).ok()?;
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
    let mut guard = vm.attach_current_thread().ok()?;
    Some(f(&mut guard))
}

/// Called once from `MainActivity.onCreate`.
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeInit(
    mut env: JNIEnv,
    _class: JClass,
    host: JObject,
    context: JObject,
) {
    let Ok(host) = env.new_global_ref(&host) else {
        return;
    };
    let Ok(context) = env.new_global_ref(&context) else {
        return;
    };
    *HOST.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(host);
    *CONTEXT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(context);
}

fn host_and_context() -> Option<(GlobalRef, GlobalRef)> {
    let host = HOST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()?;
    let context = CONTEXT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()?;
    Some((host, context))
}

/// Forward one audio-engine command JSON to `OpenWaveHost.dispatchCommand(context, json)`.
pub(crate) fn dispatch_command(json: &str) {
    let Some((host, context)) = host_and_context() else {
        eprintln!("openwave android: bridge not initialized yet");
        return;
    };
    let attached = with_env(|env| {
        let jtext = match env.new_string(json) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("openwave android: NewStringUTF failed: {e}");
                return;
            }
        };
        let args = [JValue::Object(context.as_obj()), JValue::Object(&jtext)];
        if let Err(e) = env.call_method(
            host.as_obj(),
            "dispatchCommand",
            "(Landroid/content/Context;Ljava/lang/String;)V",
            &args,
        ) {
            eprintln!("openwave android: dispatchCommand failed: {e}");
        }
    });
    if attached.is_none() {
        eprintln!("openwave android: cannot attach JNI thread");
    }
}

fn platform_call(request_id: i64, action: &str, payload: &str) -> bool {
    let Some((host, _context)) = host_and_context() else {
        eprintln!("openwave android: platform bridge not initialized yet");
        return false;
    };
    with_env(|env| {
        let Ok(jaction) = env.new_string(action) else {
            return false;
        };
        let Ok(jpayload) = env.new_string(payload) else {
            return false;
        };
        let args = [
            JValue::Long(request_id),
            JValue::Object(&jaction),
            JValue::Object(&jpayload),
        ];
        match env.call_method(
            host.as_obj(),
            "platformCall",
            "(JLjava/lang/String;Ljava/lang/String;)V",
            &args,
        ) {
            Ok(_) => true,
            Err(e) => {
                eprintln!("openwave android: platformCall {action} failed: {e}");
                false
            }
        }
    })
    .unwrap_or_else(|| {
        eprintln!("openwave android: cannot attach JNI thread");
        false
    })
}

/// Mirror a short diagnostic line into Android's Kotlin `DiagLog` (visible in `adb logcat -s
/// OpenWave` even on release builds where the Rust log file is not readable without root).
pub(crate) fn diag_log(tag: &str, line: &str) {
    if HOST
        .lock()
        .map(|guard| guard.is_none())
        .unwrap_or(true)
    {
        return;
    }
    let payload = serde_json::json!({ "tag": tag, "line": line }).to_string();
    call_platform("diagLog", &payload);
}

/// Fire-and-forget platform action (open URL, write clipboard).
pub(crate) fn call_platform(action: &str, payload: &str) {
    platform_call(0, action, payload);
}

/// Platform request that completes asynchronously via `nativeOnPlatformResult(requestId, json)`.
pub(crate) async fn request(action: &str, payload: &str) -> Option<String> {
    let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    PENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(id, tx);
    if !platform_call(id, action, payload) {
        if let Some(map) = PENDING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            map.remove(&id);
        }
        return None;
    }
    rx.await.ok()
}

/// JNI: Kotlin `OpenWaveBridge.nativeOnPlatformResult(requestId: Long, json: String)`.
#[no_mangle]
pub extern "system" fn Java_dev_dioxus_main_OpenWaveBridge_nativeOnPlatformResult(
    mut env: JNIEnv,
    _class: JClass,
    request_id: jlong,
    json: JString,
) {
    let Ok(text) = env.get_string(&json) else {
        return;
    };
    let text: String = text.into();
    let sender = PENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_mut()
        .and_then(|map| map.remove(&(request_id as i64)));
    if let Some(tx) = sender {
        let _ = tx.send(text);
    }
}
