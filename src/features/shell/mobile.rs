//! Mobile shell: a compact top strip, one scrolling column and a bottom tab bar.
//!
//! It replaces the desktop chrome (`Shell` in `layout.rs`): the 248px sidebar becomes four tabs, the
//! floating player bar docks above them, and the window buttons / drag regions are gone. The routes,
//! the player and the dialogs are the same components the desktop build uses, so a screen only has
//! to survive a narrow width, not be rewritten.

use dioxus::prelude::*;

use super::sidebar::Wordmark;
use super::slots::PlayerBarSlot;
use crate::i18n::t;
use crate::routes::Route;
use crate::ui::{Icon, SearchInput};

/// Same id as the desktop field: `ui::js` focuses it for `/`, and the search page keeps it in sync.
const SEARCH_ID: &str = "ow-global-search";

/// Which tab a route belongs to (detail pages belong to their list).
fn tab_of(route: &Route) -> &'static str {
    match route {
        Route::Home {} => "home",
        Route::Library { .. } | Route::Playlist { .. } | Route::Album { .. } => "library",
        Route::Stats {} => "stats",
        Route::Settings { .. } => "settings",
        Route::Search { .. } | Route::Artist { .. } => "",
    }
}

#[component]
pub fn MobileShell() -> Element {
    use_hook(|| {
        document::eval(include_str!("../../../assets/mobile_gestures.js"));
    });
    // #ow-main is the scrolling container (not the window), so a route change has to reset it
    // explicitly: otherwise a detail page opened after scrolling a list starts midway down.
    let route = use_route::<Route>();
    use_effect(use_reactive!(|route| {
        let _ = route;
        document::eval("var m=document.getElementById('ow-main');if(m){m.scrollTop=0;m.scrollLeft=0;}");
    }));
    // Android system Back: close an open dialog/menu first, then walk the in-app history, and from
    // the root screen send the task to the background (music keeps playing in the service).
    #[cfg(target_os = "android")]
    {
        let nav = navigator();
        let router = router();
        use_future(move || async move {
            loop {
                if crate::platform::android::take_keyboard_backs() > 0 {
                    document::eval("if(document.activeElement&&document.activeElement.blur)document.activeElement.blur();");
                    continue;
                }
                if crate::platform::android::take_back_presses() == 0 {
                    // Event-driven: JNI wakes this future on Back/keyboard events (no polling).
                    crate::platform::android::wait_for_nav_event().await;
                    continue;
                }
                let mut eval = document::eval(
                    r#"(() => {
                        const d = document.querySelector('[role="dialog"], [role="menu"]');
                        if (!d) { dioxus.send(false); return; }
                        const target = document.activeElement && d.contains(document.activeElement) ? document.activeElement : d;
                        target.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true, cancelable: true }));
                        dioxus.send(true);
                    })()"#,
                );
                if eval.recv::<bool>().await.unwrap_or(false) {
                    continue;
                }
                // Fullscreen player, queue/lyrics drawer and shortcut popover live in Rust
                // signals rather than DOM dialogs; close the topmost one before navigating.
                if crate::features::player::state::close_top_overlay() {
                    continue;
                }
                if nav.can_go_back() {
                    nav.go_back();
                } else if !matches!(router.current::<Route>(), Route::Home {}) {
                    nav.replace(Route::Home {});
                } else {
                    crate::platform::android::call_platform("minimize", "");
                }
            }
        });
    }
    // Also keep the dock-height observer above the real IME/insets as before.
    rsx! {
        div { class: "ow-m-root relative z-10",
            MobileTop {}
            div { id: "ow-main", class: "ow-m-content",
                crate::features::onboarding::Onboarding {}
                crate::features::store_health::StoreHealthBanner {}
                Outlet::<Route> {}
            }
            div { class: "ow-m-player", PlayerBarSlot {} }
            BottomNav {}
            crate::features::import::ImportDialog {}
            crate::features::share::ShareDialog {}
            crate::features::share::LinkInbox {}
            crate::features::remote::RemoteDialog {}
            crate::features::listen::ListenDialog {}
            crate::features::sync::SyncDialog {}
        }
    }
}

/// Wordmark on the left, the global search pill taking the rest of the strip.
#[component]
fn MobileTop() -> Element {
    let nav = navigator();
    let mut query = use_signal(String::new);
    let route = use_route::<Route>();

    // Keep the field in sync when the route (not the user) changes the query.
    use_effect(use_reactive!(|route| {
        if let Route::Search { q } = route {
            if *query.peek() != q {
                query.set(q);
            }
        }
    }));

    rsx! {
        header { class: "ow-m-top",
            Wordmark {}
            SearchInput {
                id: SEARCH_ID,
                class: "ow-search",
                value: query(),
                aria_label: t("search.aria_label"),
                placeholder: t("search.placeholder"),
                // Enter/search key dismisses the soft keyboard so the results get the screen.
                onsubmit: move |_| {
                    document::eval("if(document.activeElement&&document.activeElement.blur)document.activeElement.blur()");
                },
                // A phone has no Ctrl+K: focusing the field opens the search page instead.
                onfocus: move |_| {
                    if !matches!(router().current::<Route>(), Route::Search { .. }) {
                        nav.push(Route::Search { q: query.peek().clone() });
                    }
                },
                oninput: move |q: String| {
                    query.set(q.clone());
                    let target = Route::Search { q };
                    if matches!(router().current::<Route>(), Route::Search { .. }) {
                        nav.replace(target);
                    } else {
                        nav.push(target);
                    }
                },
            }
        }
    }
}

/// Home, Library, Stats and Settings as a thumb-reachable tab bar.
#[component]
fn BottomNav() -> Element {
    let current = use_route::<Route>();
    let here = tab_of(&current);
    // Built per render so the routes stay owned values; four entries, no allocation pressure.
    let tabs: [(&'static str, &'static str, String); 4] = [
        ("home", "house", t("nav.home")),
        ("library", "library", t("nav.library")),
        ("stats", "chart-column", t("stats.title")),
        ("settings", "settings", t("nav.settings")),
    ];
    rsx! {
        nav { class: "ow-m-nav", "aria-label": t("nav.label"),
            for (id, icon, label) in tabs.into_iter() {
                {
                    let route = match id {
                        "home" => Route::Home {},
                        "library" => Route::Library { tab: "playlists".into() },
                        "stats" => Route::Stats {},
                        _ => Route::Settings { section: "general".into() },
                    };
                    let active = here == id;
                    rsx! {
                        Link {
                            to: route,
                            class: "ow-m-nav-item",
                            "aria-current": active.then_some("page"),
                            Icon { name: icon, size: 22 }
                            span { "{label}" }
                        }
                    }
                }
            }
        }
    }
}
