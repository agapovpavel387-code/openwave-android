#![cfg_attr(all(windows, not(debug_assertions), not(ow_mobile)), windows_subsystem = "windows")]

mod app;
mod backend;
mod diagnostics;
mod features;
mod i18n;
mod logging;
mod model;
mod platform;
mod player;
mod routes;
mod startup;
mod store;
mod sync;
mod theme;
mod ui;
mod util;

#[cfg(not(ow_mobile))]
use dioxus::desktop::tao::dpi::LogicalSize;
#[cfg(not(ow_mobile))]
use dioxus::desktop::{Config, WindowBuilder};

/// Smallest window the desktop layout is designed for. Mobile has no window to size.
#[cfg(not(ow_mobile))]
pub(crate) const MIN_SIZE: (f64, f64) = (960.0, 640.0);
#[cfg(not(ow_mobile))]
const START_SIZE: (f64, f64) = (1200.0, 800.0);

fn main() {
    let dir = platform::paths::data_dir();
    startup::install_panic_hook(dir.clone());
    if !startup::webview2_installed() {
        startup::report_missing_webview2();
        std::process::exit(1);
    }
    // Mark the folder as ours before anything else is created in it (the wipe checks this).
    store::datadir::ensure_marker(&dir, std::env::var_os("OPENWAVE_DATA_DIR").is_none());
    // A clicked share link (`openwave://s/<id>`) is picked up by the window, this one or the running one.
    // Android starts Rust on a native thread without process argv; `std::env::args()` panics there
    // (capacity overflow in std::sys::args::unix). Deep links arrive through the Intent bridge instead.
    #[cfg(not(ow_mobile))]
    features::share::hand_over(&dir, std::env::args().skip(1));
    // Two instances must never write the same files. Held until the process exits.
    let _instance = match startup::try_lock(&dir) {
        startup::Instance::First(guard) => guard,
        startup::Instance::Running => {
            startup::focus_running_window();
            return;
        }
    };
    // Runtime, media proxy and catalog client must exist before any screen calls the API.
    if let Err(e) = backend::init() {
        startup::report_init_failure(&dir, &e);
        std::process::exit(2);
    }
    launch();
    // Never reached: the window loop ends the process. Saving happens on close (see `WindowControls`).
}

// ---------------------------------------------------------------------------------------------
// Desktop: a frameless WebView2 window.
// ---------------------------------------------------------------------------------------------

/// Debug builds only: `OPENWAVE_SIZE=960x640` for reproducible screenshots.
#[cfg(not(ow_mobile))]
fn start_size() -> (f64, f64) {
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("OPENWAVE_SIZE") {
        if let Some((w, h)) = v.split_once('x') {
            if let (Ok(w), Ok(h)) = (w.parse(), h.parse()) {
                return (w, h);
            }
        }
    }
    START_SIZE
}

/// Debug builds only: Dioxus restores the last window position from `window-state.json` in the
/// temp folder. A window closed while minimized is saved at (-32000, -32000), so the next start
/// opens off screen (taskbar entry, nothing visible). Such a file is dropped before launch.
#[cfg(all(not(ow_mobile), debug_assertions))]
fn drop_offscreen_window_state() {
    const OFFSCREEN: i64 = -10_000;
    let path = std::env::temp_dir().join("window-state.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(state) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let coord = |k: &str| state[k].as_i64().unwrap_or(0);
    if coord("x") <= OFFSCREEN || coord("y") <= OFFSCREEN {
        // Best effort: if it cannot be removed the window is only misplaced, as before.
        let _ = std::fs::remove_file(&path);
    }
}

/// The app icon for the window and the taskbar (the exe icon only covers Explorer, and only in
/// builds that embed it).
#[cfg(not(ow_mobile))]
fn window_icon() -> Option<dioxus::desktop::tao::window::Icon> {
    const PNG: &[u8] = include_bytes!("../assets/branding/openwave-icon-512.png");
    let img = image::load_from_memory(PNG)
        .ok()?
        .resize(256, 256, image::imageops::FilterType::Lanczos3);
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    dioxus::desktop::tao::window::Icon::from_rgba(rgba.into_raw(), w, h).ok()
}

#[cfg(not(ow_mobile))]
fn window_config() -> Config {
    #[cfg(debug_assertions)]
    drop_offscreen_window_state();
    let (width, height) = start_size();
    let window = WindowBuilder::new()
        .with_title("OpenWave")
        .with_decorations(false)
        // Transparent so the page can round the window corners itself (Windows 10 has no
        // rounded corners for frameless windows); see `html { clip-path }` in the stylesheet.
        .with_transparent(true)
        .with_inner_size(LogicalSize::new(width, height))
        .with_min_inner_size(LogicalSize::new(MIN_SIZE.0, MIN_SIZE.1));
    // The "undecorated shadow" makes Windows 10 draw a square 1px frame around the window, which
    // shows outside the rounded corners. Without it tao still handles resizing on every edge.
    #[cfg(windows)]
    let window = {
        use dioxus::desktop::tao::platform::windows::WindowBuilderExtWindows;
        window.with_undecorated_shadow(false)
    };
    let window = window.with_window_icon(window_icon());
    let config = Config::new()
        .with_window(window)
        .with_menu(None)
        .with_background_color((0, 0, 0, 0))
        .with_custom_head(app::head_html())
        .with_windows_browser_args(app::browser_args())
        // macOS hands clicked `openwave://` links to the app as an event, not as arguments.
        .with_custom_event_handler(|event, _| {
            if let dioxus::desktop::tao::event::Event::Opened { urls } = event {
                features::share::hand_over(
                    &backend::data_dir(),
                    urls.iter().map(|u| u.to_string()),
                );
            }
        });
    with_debug_cdp(config)
}

/// Debug builds only: `OPENWAVE_CDP=9333` opens the WebView2 DevTools port so
/// a local DevTools client can drive real input and capture screenshots.
#[cfg(not(ow_mobile))]
fn with_debug_cdp(config: Config) -> Config {
    #[cfg(debug_assertions)]
    if let Ok(port) = std::env::var("OPENWAVE_CDP") {
        let args = format!("{} --remote-debugging-port={port}", app::browser_args());
        return config.with_windows_browser_args(args);
    }
    config
}

// ---------------------------------------------------------------------------------------------
// Launch: one function per platform family.
// ---------------------------------------------------------------------------------------------

#[cfg(not(ow_mobile))]
fn launch() {
    crate::logging::info("app", "desktop_launch");
    // Serve PC-local audio files to the paired Android device while OpenWave is open.
    sync::media::start_global(backend::data_dir());
    dioxus::LaunchBuilder::desktop()
        .with_cfg(window_config())
        .launch(app::App);
}

/// Android/iOS: Dioxus launches the mobile webview. The page carries its own styles and scripts
/// (see `App`), because the mobile entry point has no `with_custom_head` equivalent.
#[cfg(ow_mobile)]
fn launch() {
    crate::logging::info("app", "mobile_launch");
    // Start the raw-tokio playback/media-key workers before the WebView/Dioxus scheduler exists:
    // they must keep consuming events while the Activity is paused (screen off/locked).
    #[cfg(target_os = "android")]
    crate::player::shared::boot_android();
    dioxus::launch(app::App);
}
