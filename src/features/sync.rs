//! Settings entry and dialog for Desktop ↔ Android library synchronization (Sync Protocol v1).

use dioxus::prelude::*;

use crate::i18n::{t, t_args};
use crate::ui::{Button, ButtonVariant, Dialog, DialogSize};

pub static SYNC_OPEN: GlobalSignal<bool> = Signal::global(|| false);

#[component]
pub fn SyncCard() -> Element {
    let title = if cfg!(ow_mobile) {
        t("sync.card.title.android")
    } else {
        t("sync.card.title.desktop")
    };
    let help = if cfg!(ow_mobile) {
        t("sync.card.help.android")
    } else {
        t("sync.card.help.desktop")
    };
    rsx! {
        super::settings::rows::Card { class: "mt-5",
            super::settings::rows::Row { label: title, help,
                Button {
                    variant: ButtonVariant::Secondary,
                    icon: "smartphone",
                    onclick: move |_| *SYNC_OPEN.write() = true,
                    {t("sync.open")}
                }
            }
        }
    }
}

#[component]
pub fn SyncDialog() -> Element {
    let open = SYNC_OPEN();
    rsx! {
        Dialog {
            open,
            on_close: move |_| *SYNC_OPEN.write() = false,
            title: t("sync.title"),
            size: DialogSize::Md,
            SyncBody {}
        }
    }
}

#[component]
fn SyncBody() -> Element {
    #[cfg(ow_mobile)]
    {
        return rsx! { MobileSyncBody {} };
    }
    #[cfg(not(ow_mobile))]
    {
        return rsx! { DesktopSyncBody {} };
    }
}

fn qr_svg(uri: &str) -> Option<(String, String)> {
    use std::fmt::Write;
    let code = qrcode::QrCode::new(uri.as_bytes()).ok()?;
    let n = code.width();
    let mut path = String::new();
    for y in 0..n {
        for x in 0..n {
            if code[(x, y)] == qrcode::Color::Dark {
                write!(path, "M{} {}h1v1h-1z", x + 4, y + 4).ok()?;
            }
        }
    }
    Some((format!("0 0 {} {}", n + 8, n + 8), path))
}

#[cfg(not(ow_mobile))]
mod desktop {
    use super::*;
    use crate::backend::api;
    use crate::store;
    use crate::sync::host::{start_host, HostController, HostEvent, HostStart};
    use crate::sync::state::SyncState;
    use std::rc::Rc;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Phase {
        Starting,
        Waiting,
        Pending,
        Paired,
        Delivered,
        Acked,
        Error,
        Expired,
    }

    pub(super) fn render_desktop() -> Element {
        DesktopSyncBody()
    }

    #[component]
    pub(super) fn DesktopSyncBody() -> Element {
        let mut phase = use_signal(|| Phase::Starting);
        let mut error_key = use_signal(String::new);
        let mut qr = use_signal(|| None::<(String, String)>);
        let mut device = use_signal(String::new);
        let mut platform = use_signal(String::new);
        let mut code = use_signal(String::new);
        let mut app_version = use_signal(String::new);
        let mut link = use_signal(String::new);
        let mut controller = use_signal(|| None::<Rc<HostController>>);
        let mut run = use_signal(|| 0u64);

        let restart = Callback::new(move |()| {
            let id = run.peek().wrapping_add(1);
            run.set(id);
            controller.set(None);
            qr.set(None);
            link.set(String::new());
            device.set(String::new());
            code.set(String::new());
            error_key.set(String::new());
            phase.set(Phase::Starting);
            spawn(async move {
                let data_dir = api::data_dir();
                let state = SyncState::load(&data_dir);
                let lib = store::library().get();
                let settings = store::settings().get();
                match start_host(data_dir, state.device_id.clone(), (*lib).clone(), (*settings).clone())
                    .await
                {
                    Ok(HostStart {
                        controller: ctrl,
                        mut events,
                        link_uri,
                        ..
                    }) => {
                        if *run.peek() != id {
                            return;
                        }
                        qr.set(qr_svg(&link_uri));
                        link.set(link_uri);
                        controller.set(Some(Rc::new(ctrl)));
                        phase.set(Phase::Waiting);
                        spawn(async move {
                            while let Some(ev) = events.recv().await {
                                if *run.peek() != id {
                                    break;
                                }
                                match ev {
                                    HostEvent::Pending {
                                        device_name,
                                        platform: p,
                                        app_version: v,
                                        code: c,
                                        ..
                                    } => {
                                        crate::logging::info_data(
                                            "sync_ui",
                                            "host_event_pending",
                                            serde_json::json!({
                                                "device_name": device_name.clone(),
                                                "platform": p.clone(),
                                                "app_version": v.clone(),
                                            }),
                                        );
                                        device.set(device_name);
                                        platform.set(p);
                                        app_version.set(v);
                                        code.set(c);
                                        phase.set(Phase::Pending);
                                    }
                                    HostEvent::PairExpired | HostEvent::Denied => {
                                        crate::logging::warn("sync_ui", "host_event_pair_expired_or_denied");
                                        device.set(String::new());
                                        platform.set(String::new());
                                        code.set(String::new());
                                        phase.set(Phase::Waiting);
                                    }
                                    HostEvent::Paired { device_name, .. } => {
                                        crate::logging::info("sync_ui", "host_event_paired");
                                        device.set(device_name);
                                        phase.set(Phase::Paired);
                                    }
                                    HostEvent::Delivered { .. } => {
                                        crate::logging::info("sync_ui", "host_event_delivered");
                                        phase.set(Phase::Delivered);
                                    }
                                    HostEvent::Acked => {
                                        crate::logging::info("sync_ui", "host_event_acked");
                                        phase.set(Phase::Acked);
                                    }
                                    HostEvent::Expired => {
                                        crate::logging::warn("sync_ui", "host_event_expired");
                                        phase.set(Phase::Expired);
                                        controller.set(None);
                                        break;
                                    }
                                    HostEvent::Cancelled => {
                                        crate::logging::info("sync_ui", "host_event_cancelled");
                                        break;
                                    }
                                    HostEvent::Error(e) => {
                                        crate::logging::error_data(
                                            "sync_ui",
                                            "host_event_error",
                                            serde_json::json!({ "error": e }),
                                        );
                                        error_key.set(e);
                                        phase.set(Phase::Error);
                                    }
                                }
                            }
                        });
                    }
                    Err(e) => {
                        crate::logging::error_data(
                            "sync_ui",
                            "host_start_failed",
                            serde_json::json!({ "error": e.key(), "detail": e.detail() }),
                        );
                        if *run.peek() == id {
                            error_key.set(e.key().to_owned());
                            phase.set(Phase::Error);
                        }
                    }
                }
            });
        });

        use_effect(move || restart.call(()));

        let p = phase();
        let qr_data = qr.read().clone();
        let show_qr = qr_data.is_some()
            && matches!(
                p,
                Phase::Waiting | Phase::Pending | Phase::Paired | Phase::Delivered
            );
        rsx! {
            div { class: "flex flex-col gap-4",
                match p {
                    Phase::Starting => rsx! {
                        div { class: "flex items-center gap-3 py-6",
                            crate::ui::Spinner { size: 20, label: t("sync.starting") }
                            p { class: "text-sm text-muted", {t("sync.starting")} }
                        }
                    },
                    Phase::Error => rsx! {
                        div { class: "flex flex-col gap-3 rounded-lg border border-line bg-surface p-4",
                            p { class: "text-sm font-semibold text-danger-text", {t("sync.error.title")} }
                            p { class: "text-sm text-muted", {t(&error_key())} }
                        }
                    },
                    Phase::Expired => rsx! {
                        p { class: "text-sm text-muted", {t("sync.desktop.expired")} }
                    },
                    _ => rsx! {
                        if show_qr {
                            if let Some((view, path)) = qr_data {
                                div { class: "flex flex-col items-center gap-2 rounded-lg bg-surface p-3",
                                    svg { width: "220", height: "220", view_box: "{view}", "shape-rendering": "crispEdges",
                                        rect { x: "0", y: "0", width: "100%", height: "100%", fill: "white" }
                                        path { fill: "black", d: "{path}" }
                                    }
                                }
                            }
                            p { class: "text-center text-sm text-muted", {t("sync.desktop.scan_hint")} }
                        }
                        match p {
                            Phase::Waiting => rsx! {
                                p { class: "text-center text-sm text-muted", {t("sync.desktop.waiting")} }
                                p { class: "text-center text-xs text-muted", {t("sync.desktop.discovery_hint")} }
                            },
                            Phase::Pending => rsx! {
                                div { class: "flex flex-col gap-3 rounded-lg border border-line bg-surface p-4",
                                    p { class: "text-sm font-semibold text-fg", {t("sync.desktop.pending_title")} }
                                    p { class: "text-sm text-muted", {device()} " (" {platform()} " · " {app_version()} ")" }
                                    if let Some(c) = controller.read().as_ref() {
                                        p { class: "text-xs text-muted", {t_args("sync.desktop.host_ip", &[("host", c.host.as_str())])} }
                                    }
                                    p { class: "text-xs text-muted", {t("sync.desktop.code_hint")} }
                                    p { class: "ow-display text-center text-4xl font-extrabold tracking-[0.25em] text-accent-text", {code()} }
                                    div { class: "flex justify-end gap-2",
                                        Button {
                                            variant: ButtonVariant::Ghost,
                                            onclick: move |_| {
                                                if let Some(c) = controller.read().as_ref() {
                                                    c.deny();
                                                }
                                            },
                                            {t("sync.desktop.deny")}
                                        }
                                        Button {
                                            variant: ButtonVariant::Primary,
                                            onclick: move |_| {
                                                if let Some(c) = controller.read().as_ref() {
                                                    c.confirm();
                                                }
                                            },
                                            {t("sync.desktop.confirm")}
                                        }
                                    }
                                }
                            },
                            Phase::Paired => rsx! { p { class: "text-center text-sm text-muted", {t("sync.desktop.paired")} } },
                            Phase::Delivered => rsx! { p { class: "text-center text-sm text-muted", {t("sync.desktop.delivered")} } },
                            Phase::Acked => rsx! {
                                div { class: "flex flex-col items-center gap-3 py-3",
                                    p { class: "text-base font-semibold text-accent-text", {t("sync.desktop.acked")} }
                                    Button {
                                        variant: ButtonVariant::Primary,
                                        onclick: move |_| *SYNC_OPEN.write() = false,
                                        {t("sync.desktop.close")}
                                    }
                                }
                            },
                            _ => rsx! {},
                        }
                    },
                }
                div { class: "flex flex-wrap justify-end gap-2",
                    if !link().is_empty() && matches!(p, Phase::Waiting | Phase::Pending | Phase::Paired | Phase::Delivered) {
                        Button {
                            variant: ButtonVariant::Secondary,
                            icon: "copy",
                            onclick: move |_| {
                                let uri = link();
                                spawn(async move {
                                    if crate::platform::clipboard::write_text(uri).await {
                                        crate::ui::toast_success(t("share.copied_short"));
                                    }
                                });
                            },
                            {t("sync.desktop.copy_link")}
                        }
                    }
                    Button {
                        variant: ButtonVariant::Ghost,
                        onclick: move |_| restart.call(()),
                        {t("sync.desktop.new_qr")}
                    }
                    Button {
                        variant: ButtonVariant::Ghost,
                        onclick: move |_| *SYNC_OPEN.write() = false,
                        {t("sync.desktop.close")}
                    }
                }
                p { class: "text-xs text-muted", {t("sync.desktop.security_note")} }
            }
        }
    }
}

#[cfg(not(ow_mobile))]
use desktop::render_desktop as DesktopSyncBody;

#[cfg(ow_mobile)]
mod mobile {
    use super::*;
    use crate::backend::api;
    use crate::i18n::t_args;
    use crate::player::effects;
    use crate::store;
    use crate::sync::client::ClientSession;
    use crate::sync::merge::{merge, MergePreview};
    use crate::sync::protocol::SyncLink;
    use crate::sync::state::{
        existing_cover_hashes as cover_hashes, write_package_covers, write_sync_backup, SyncState,
    };
    use crate::sync::SyncError;
    use std::rc::Rc;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Phase {
        Idle,
        Pairing,
        Fetching,
        Preview,
        Applying,
        Done,
        Failed,
    }

    struct Pending {
        package: crate::sync::protocol::SyncPackage,
        session: Rc<ClientSession>,
        preview: MergePreview,
    }

    async fn apply_pending(pend: &Pending) -> Result<(), SyncError> {
        let dir = api::data_dir();
        let state = SyncState::load(&dir);
        if state.is_applied(&pend.package.packet_id) {
            crate::logging::warn_data(
                "sync_ui",
                "apply_already_applied",
                serde_json::json!({ "packet_id": pend.package.packet_id }),
            );
            return Err(SyncError::AlreadyApplied);
        }
        if store::library().is_read_only() || store::settings().is_read_only() {
            crate::logging::error("sync_ui", "apply_store_read_only");
            return Err(SyncError::Store);
        }
        crate::logging::info_data(
            "sync_ui",
            "apply_start",
            serde_json::json!({
                "packet_id": pend.package.packet_id,
                "playlists_new": pend.preview.playlists_new,
                "playlists_updated": pend.preview.playlists_updated,
                "remote_local": pend.preview.remote_local_tracks,
                "covers_new": pend.preview.covers_new,
            }),
        );
        let covers = cover_hashes(&dir);
        let lib = store::library().get();
        let settings = store::settings().get();
        let output = merge(&lib, &settings, &pend.package, &covers)?;
        let now = crate::store::library::now_ms();
        let backup = write_sync_backup(&dir, &lib, &settings, now)?;
        crate::logging::info_data(
            "sync_ui",
            "apply_backup_written",
            serde_json::json!({ "backup": backup.file_name().map(|n| n.to_string_lossy().into_owned()) }),
        );
        let covers_written = write_package_covers(&dir, &pend.package).map_err(|e| {
            crate::logging::error_data(
                "sync_ui",
                "apply_covers_failed",
                serde_json::json!({ "error": e.key(), "detail": e.detail() }),
            );
            e
        })?;
        store::settings()
            .update(|_| output.settings.clone())
            .map_err(|_| SyncError::Store)?;
        crate::features::tracks::state::update_library(|_| output.library.clone());
        store::flush_all();
        let mut state = SyncState::load(&dir);
        state.mark_applied(
            &pend.package.packet_id,
            &pend.package.library_revision,
            now,
        )?;
        if let Some(media) = pend.package.media_server.clone() {
            state.media_server = Some(media);
        }
        state.save(&dir)?;
        crate::features::settings::boot::apply_stored();
        let s = store::settings().get();
        effects::update(|fx| fx.with_saved(&s));
        let ack = pend.session.ack(&pend.package.packet_id, true).await;
        if let Err(e) = &ack {
            crate::logging::warn_data(
                "sync_ui",
                "apply_ack_failed",
                serde_json::json!({ "error": e.key(), "detail": e.detail() }),
            );
        }
        crate::logging::info_data(
            "sync_ui",
            "apply_done",
            serde_json::json!({
                "packet_id": pend.package.packet_id,
                "playlists": output.library.playlists.len(),
                "liked": output.library.liked.len(),
                "history": output.library.history.len(),
                "local_files": output.library.local_files.len(),
                "remote_local": output.library.remote_local.len(),
                "covers_written": covers_written,
                "ack_ok": ack.is_ok(),
                "media_server_present": state.media_server.is_some(),
            }),
        );
        Ok(())
    }

    #[component]
    pub(super) fn MobileSyncBody() -> Element {
        let mut phase = use_signal(|| Phase::Idle);
        let mut error_key = use_signal(String::new);
        let mut error_detail = use_signal(String::new);
        let mut code = use_signal(String::new);
        let mut pending = use_signal(|| None::<Rc<Pending>>);
        use_effect(move || {
            crate::sync::discovery::ensure_listener();
        });
        let found = crate::sync::discovery::DISCOVERED();

        let begin = Callback::new(move |text: String| {
            let link = match SyncLink::from_uri(&text) {
                Ok(link) => link,
                Err(e) => {
                    crate::logging::warn_data(
                        "sync_ui",
                        "qr_or_link_invalid",
                        serde_json::json!({ "error": e.key(), "input_len": text.len() }),
                    );
                    error_key.set(e.key().to_owned());
                    error_detail.set(String::new());
                    phase.set(Phase::Failed);
                    return;
                }
            };
            crate::logging::info_data(
                "sync_ui",
                "sync_begin",
                serde_json::json!({
                    "host": link.host,
                    "port": link.port,
                    "sid_len": link.sid.len(),
                }),
            );
            pending.set(None);
            error_key.set(String::new());
            error_detail.set(String::new());
            code.set(String::new());
            phase.set(Phase::Pairing);
            spawn(async move {
                let dir = api::data_dir();
                let state = SyncState::load(&dir);
                let info = crate::platform::android::device_info().await;
                let name = info
                    .as_ref()
                    .and_then(|v| v.get("name").and_then(|x| x.as_str()))
                    .unwrap_or("Android")
                    .to_owned();
                let session = Rc::new(ClientSession::new(link, state.device_id.clone(), name));
                code.set(session.sas_code());
                if let Err(e) = session.pair().await {
                    crate::logging::error_data(
                        "sync_ui",
                        "pair_failed",
                        serde_json::json!({ "error": e.key(), "detail": e.detail() }),
                    );
                    error_key.set(e.key().to_owned());
                    error_detail.set(e.detail());
                    phase.set(Phase::Failed);
                    return;
                }
                phase.set(Phase::Fetching);
                let package = match session.fetch_package().await {
                    Ok(p) => p,
                    Err(e) => {
                        crate::logging::error_data(
                            "sync_ui",
                            "fetch_package_failed",
                            serde_json::json!({ "error": e.key(), "detail": e.detail() }),
                        );
                        error_key.set(e.key().to_owned());
                        error_detail.set(e.detail());
                        phase.set(Phase::Failed);
                        return;
                    }
                };
                let st = SyncState::load(&dir);
                if st.is_applied(&package.packet_id) {
                    crate::logging::warn_data(
                        "sync_ui",
                        "package_already_applied",
                        serde_json::json!({ "packet_id": package.packet_id }),
                    );
                    error_key.set(SyncError::AlreadyApplied.key().to_owned());
                    error_detail.set(String::new());
                    phase.set(Phase::Failed);
                    return;
                }
                let covers = cover_hashes(&dir);
                let lib = store::library().get();
                let settings = store::settings().get();
                match merge(&lib, &settings, &package, &covers) {
                    Ok(output) => {
                        let prev = output.preview.clone();
                        crate::logging::info_data(
                            "sync_ui",
                            "preview_ready",
                            serde_json::json!({
                                "packet_id": package.packet_id,
                                "playlists_new": prev.playlists_new,
                                "playlists_updated": prev.playlists_updated,
                                "playlists_unchanged": prev.playlists_unchanged,
                                "remote_local": prev.remote_local_tracks,
                                "unmatched": prev.unmatched_tracks,
                                "already_up_to_date": prev.already_up_to_date,
                            }),
                        );
                        pending.set(Some(Rc::new(Pending {
                            package,
                            session,
                            preview: prev,
                        })));
                        phase.set(Phase::Preview);
                    }
                    Err(e) => {
                        crate::logging::error_data(
                            "sync_ui",
                            "merge_failed",
                            serde_json::json!({ "error": e.key(), "detail": e.detail() }),
                        );
                        error_key.set(e.key().to_owned());
                        error_detail.set(e.detail());
                        phase.set(Phase::Failed);
                    }
                }
            });
        });

        let p = phase();
        rsx! {
            div { class: "flex flex-col gap-4",
                match p {
                    Phase::Idle => rsx! {
                        if found.is_empty() {
                            div { class: "flex items-center gap-2 text-sm text-muted",
                                crate::ui::Spinner { size: 16, label: t("sync.mobile.searching") }
                                span { {t("sync.mobile.searching")} }
                            }
                        } else {
                            div { class: "flex flex-col gap-2 rounded-lg border border-line bg-surface p-3",
                                p { class: "text-sm font-semibold text-fg", {t("sync.mobile.found_title")} }
                                for pc in found {
                                    Button {
                                        key: "{pc.name}",
                                        variant: ButtonVariant::Primary,
                                        icon: "refresh-cw",
                                        onclick: move |_| begin.call(pc.link.clone()),
                                        {t_args("sync.mobile.connect_pc", &[("name", pc.name.as_str())])}
                                    }
                                }
                            }
                        }
                        p { class: "text-sm text-muted", {t("sync.mobile.idle_hint")} }
                        div { class: "flex flex-wrap gap-2",
                            Button {
                                variant: ButtonVariant::Primary,
                                icon: "smartphone",
                                onclick: move |_| {
                                    spawn(async move {
                                        if let Some(text) = crate::platform::android::scan_qr().await {
                                            begin.call(text);
                                        }
                                    });
                                },
                                {t("sync.mobile.scan")}
                            }
                            Button {
                                variant: ButtonVariant::Secondary,
                                icon: "clipboard-paste",
                                onclick: move |_| {
                                    spawn(async move {
                                        match crate::platform::clipboard::read_text().await {
                                            Ok(text) => begin.call(text),
                                            Err(_) => {
                                                error_key.set(SyncError::BadQr.key().to_owned());
                                                error_detail.set(String::new());
                                                phase.set(Phase::Failed);
                                            }
                                        }
                                    });
                                },
                                {t("sync.mobile.paste")}
                            }
                        }
                        p { class: "text-xs text-muted", {t("sync.mobile.paste_hint")} }
                    },
                    Phase::Pairing => rsx! {
                        div { class: "flex flex-col items-center gap-3 rounded-lg border border-line bg-surface p-4",
                            crate::ui::Spinner { size: 20, label: t("sync.mobile.pairing") }
                            p { class: "text-sm font-semibold text-fg", {t("sync.mobile.pairing")} }
                            p { class: "text-xs text-muted", {t("sync.mobile.code_label")} }
                            p { class: "ow-display text-4xl font-extrabold tracking-[0.25em] text-accent-text", {code()} }
                            p { class: "text-center text-xs text-muted", {t("sync.mobile.pairing_hint")} }
                        }
                    },
                    Phase::Fetching => rsx! {
                        div { class: "flex items-center gap-3 py-4",
                            crate::ui::Spinner { size: 20, label: t("sync.mobile.fetching") }
                            p { class: "text-sm text-muted", {t("sync.mobile.fetching")} }
                        }
                    },
                    Phase::Preview => {
                        let prev = pending.read().as_ref().map(|p| p.preview.clone());
                        match prev {
                            Some(pv) => rsx! { PreviewView { preview: pv } },
                            None => rsx! {},
                        }
                    },
                    Phase::Applying => rsx! {
                        div { class: "flex items-center gap-3 py-4",
                            crate::ui::Spinner { size: 20, label: t("sync.mobile.applying") }
                            p { class: "text-sm text-muted", {t("sync.mobile.applying")} }
                        }
                    },
                    Phase::Done => rsx! {
                        div { class: "flex flex-col items-center gap-3 py-3 text-center",
                            p { class: "text-base font-semibold text-accent-text", {t("sync.mobile.done_title")} }
                            p { class: "text-sm text-muted", {t("sync.mobile.done_body")} }
                        }
                    },
                    Phase::Failed => rsx! {
                        div { class: "flex flex-col gap-2 rounded-lg border border-line bg-surface p-4",
                            p { class: "text-sm font-semibold text-danger-text", {t("sync.mobile.error_title")} }
                            p { class: "text-sm text-muted", {t(&error_key())} }
                            if !error_detail().is_empty() {
                                p { class: "text-xs text-muted break-all", {error_detail()} }
                            }
                        }
                    },
                }
                div { class: "flex flex-wrap justify-end gap-2",
                    match p {
                        Phase::Preview => {
                            let on_apply = pending.read().as_ref().cloned();
                            rsx! {
                                Button {
                                    variant: ButtonVariant::Ghost,
                                    onclick: move |_| {
                                        pending.set(None);
                                        phase.set(Phase::Idle);
                                    },
                                    {t("sync.mobile.cancel")}
                                }
                                Button {
                                    variant: ButtonVariant::Primary,
                                    onclick: move |_| {
                                        let Some(pend) = on_apply.clone() else { return };
                                        phase.set(Phase::Applying);
                                        spawn(async move {
                                            match apply_pending(&pend).await {
                                                Ok(()) => {
                                                    pending.set(None);
                                                    phase.set(Phase::Done);
                                                    crate::features::pc_downloads_ui::open_offer();
                                                }
                                                Err(e) => {
                                                    crate::logging::error_data(
                                                        "sync_ui",
                                                        "apply_failed",
                                                        serde_json::json!({ "error": e.key(), "detail": e.detail() }),
                                                    );
                                                    error_key.set(e.key().to_owned());
                                                    error_detail.set(e.detail());
                                                    phase.set(Phase::Failed);
                                                }
                                            }
                                        });
                                    },
                                    {t("sync.mobile.apply")}
                                }
                            }
                        }
                        Phase::Done => rsx! {
                            Button {
                                variant: ButtonVariant::Primary,
                                onclick: move |_| *SYNC_OPEN.write() = false,
                                {t("sync.mobile.done_close")}
                            }
                        },
                        Phase::Failed => rsx! {
                            Button {
                                variant: ButtonVariant::Secondary,
                                onclick: move |_| {
                                    pending.set(None);
                                    phase.set(Phase::Idle);
                                },
                                {t("sync.mobile.retry")}
                            }
                        },
                        Phase::Pairing | Phase::Fetching | Phase::Applying => rsx! {
                            Button {
                                variant: ButtonVariant::Ghost,
                                onclick: move |_| *SYNC_OPEN.write() = false,
                                {t("sync.mobile.cancel")}
                            }
                        },
                        _ => rsx! {},
                    }
                }
            }
        }
    }

    #[component]
    fn PreviewView(preview: MergePreview) -> Element {
        let device = if preview.device_platform.is_empty() {
            preview.device_name.clone()
        } else {
            format!("{} ({})", preview.device_name, preview.device_platform)
        };
        let playlists = t_args(
            "sync.mobile.preview_playlists",
            &[
                ("new", &preview.playlists_new.to_string()),
                ("updated", &preview.playlists_updated.to_string()),
                ("unchanged", &preview.playlists_unchanged.to_string()),
            ],
        );
        rsx! {
            div { class: "flex flex-col gap-2 text-sm",
                p { class: "font-semibold text-fg", {t("sync.mobile.preview_title")} }
                p { class: "text-muted break-all", {t_args("sync.mobile.preview_device", &[("device", &device)])} }
                p { class: "text-muted", {playlists} }
                p { class: "text-muted", {t_args("sync.mobile.preview_tracks", &[("count", &preview.tracks_in_playlists.to_string())])} }
                if preview.unmatched_tracks > 0 {
                    p { class: "text-muted", {t_args("sync.mobile.preview_unmatched", &[("count", &preview.unmatched_tracks.to_string())])} }
                }
                if preview.remote_local_tracks > 0 {
                    p { class: "text-muted", {t_args("sync.mobile.preview_remote_local", &[("count", &preview.remote_local_tracks.to_string())])} }
                }
                p { class: "text-muted", {t_args("sync.mobile.preview_likes", &[("added", &preview.liked_added.to_string()), ("total", &preview.liked_total.to_string())])} }
                p { class: "text-muted", {t_args("sync.mobile.preview_history", &[("added", &preview.history_added.to_string()), ("total", &preview.history_total.to_string())])} }
                p { class: "text-muted", {t_args("sync.mobile.preview_settings", &[("count", &preview.settings_changed.to_string())])} }
                p { class: "text-muted", {t_args("sync.mobile.preview_covers", &[("new", &preview.covers_new.to_string()), ("total", &preview.covers_total.to_string())])} }
                if !preview.playlist_conflicts.is_empty() {
                    div { class: "rounded-md border border-line bg-surface p-2 text-xs text-muted",
                        p { {t("sync.mobile.preview_conflicts")} }
                        for name in preview.playlist_conflicts {
                            p { key: "{name}", class: "truncate", "• {name}" }
                        }
                    }
                }
                if preview.already_up_to_date {
                    p { class: "rounded-md bg-surface p-2 text-xs text-muted", {t("sync.mobile.preview_up_to_date")} }
                }
                if preview.remote_local_tracks > 0 {
                    p { class: "text-xs text-muted", {t("sync.mobile.preview_local_note")} }
                }
                p { class: "text-xs text-muted", {t("sync.mobile.preview_backup")} }
            }
        }
    }
}

#[cfg(ow_mobile)]
use mobile::MobileSyncBody;
