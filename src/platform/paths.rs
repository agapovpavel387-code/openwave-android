//! Where OpenWave keeps its data, per platform.
//!
//! Desktop: `directories::BaseDirs::data_dir()/OpenWave` (`%APPDATA%\OpenWave` on Windows).
//! Mobile: there is no `BASE_DIRS` equivalent in a webview-only process, so the native shell has to
//! hand us the private files directory through the environment before Rust starts:
//!
//! * Android – `ANDROID_APP_FILES_DIR` (`context.getFilesDir().getAbsolutePath()`)
//! * iOS     – `IOS_APP_DATA_DIR` (the app's `Library/Application Support` path)
//!
//! `OPENWAVE_DATA_DIR` always wins (tests and the debug builds use it). When neither mobile
//! variable is set we fall back to a sub-folder of the process temporary directory so the app still
//! starts (the data will not survive a restart; a warning goes to `crash.log`).

use std::path::PathBuf;

#[cfg(ow_mobile)]
use crate::store::datadir::CRASH_LOG;

/// Resolve the per-user data directory (no side effects besides creating nothing).
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("OPENWAVE_DATA_DIR") {
        return PathBuf::from(p);
    }
    #[cfg(ow_mobile)]
    {
        mobile_data_dir()
    }
    #[cfg(not(ow_mobile))]
    {
        desktop_data_dir()
    }
}

#[cfg(not(ow_mobile))]
fn desktop_data_dir() -> PathBuf {
    // `%APPDATA%\OpenWave` (roaming app data), the folder the docs and the uninstaller name.
    directories::BaseDirs::new()
        .map(|d| d.data_dir().join("OpenWave"))
        .unwrap_or_else(|| std::env::temp_dir().join("OpenWave"))
}

#[cfg(ow_mobile)]
fn mobile_data_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("ANDROID_APP_FILES_DIR") {
        return PathBuf::from(base).join("OpenWave");
    }
    #[cfg(target_os = "android")]
    if let Some(base) = android_files_dir() {
        return base.join("OpenWave");
    }
    if let Some(base) = std::env::var_os("IOS_APP_DATA_DIR") {
        return PathBuf::from(base).join("OpenWave");
    }
    // Last resort: the app starts, but the library would be lost on restart. Say so in crash.log
    // instead of failing to launch.
    let dir = std::env::temp_dir().join("OpenWave");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(CRASH_LOG))
    {
        use std::io::Write;
        let _ = writeln!(
            f,
            "mobile: neither ANDROID_APP_FILES_DIR nor IOS_APP_DATA_DIR is set; \
             using {} (data will not persist)",
            dir.display()
        );
    }
    dir
}

/// Android: ask the `Context` handed to the native activity for `getFilesDir()`. This is the
/// authoritative app-private directory; the environment variable set by `MainActivity` is only a
/// fast path in case `System.setProperty` reaches the native environment on the current Android
/// version (it does not always do so).
#[cfg(target_os = "android")]
fn android_files_dir() -> Option<PathBuf> {
    use jni::objects::{JObject, JString};

    // `ndk_context` is initialized by tao/wry when the native activity starts. Guard against a
    // missing initialization instead of panicking during early startup.
    let ctx = std::panic::catch_unwind(ndk_context::android_context).ok()?;
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let context = unsafe { JObject::from_raw(ctx.context().cast()) };
    let files_dir = env
        .call_method(&context, "getFilesDir", "()Ljava/io/File;", &[])
        .ok()?
        .l()
        .ok()?;
    let path_obj = env
        .call_method(
            &files_dir,
            "getAbsolutePath",
            "()Ljava/lang/String;",
            &[],
        )
        .ok()?
        .l()
        .ok()?;
    let path_str: JString = path_obj.into();
    let path: String = env.get_string(&path_str).ok()?.into();
    let path = PathBuf::from(path);
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_is_absolute() {
        // Platform-independent invariant: the resolved folder is absolute on every target.
        assert!(data_dir().is_absolute());
    }
}
