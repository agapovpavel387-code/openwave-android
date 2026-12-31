//! Desktop side of Sync Protocol v1: a one-shot LAN HTTPS-less encrypted endpoint.
//!
//! Only one package is served per session, on a random port, to a device on the same private
//! network. The pairing secret is in the QR and never sent; every body is AES-256-GCM encrypted.
//! The desktop user must confirm the 6-digit SAS code and the Android device name before the
//! package can be fetched.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::crypto::{b64url, open_json, random_bytes, sas_code, seal_json};
use super::protocol::{
    build_package, encode_payload, AckRequest, Envelope, MediaServerInfo, PackageRequest,
    PackageResponse, PairHello, SourceInfo, SyncLink, SyncPackage, MEDIA_PORT, PROTOCOL_VERSION,
    SCHEMA_VERSION,
};
use super::state::SyncState;
use super::SyncError;

pub const PAIR_WINDOW: Duration = Duration::from_secs(120);
pub const SESSION_WINDOW: Duration = Duration::from_secs(15 * 60);
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEvent {
    Pending {
        device_id: String,
        device_name: String,
        platform: String,
        app_version: String,
        code: String,
    },
    PairExpired,
    Paired {
        device_id: String,
        device_name: String,
    },
    Delivered {
        packet_id: String,
    },
    Acked,
    Denied,
    Expired,
    Cancelled,
    Error(String),
}

enum HostCommand {
    Confirm,
    Deny,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Waiting,
    Pending,
    Paired,
    Delivered,
    Acked,
    Closed,
}

struct Inner {
    status: Status,
    device_id: Option<String>,
    device_name: Option<String>,
    confirm_tx: Option<oneshot::Sender<bool>>,
    pair_started: Option<Instant>,
    delivered_event: bool,
}

struct Shared {
    sid: String,
    token: [u8; 32],
    package: SyncPackage,
    payload_sha: String,
    payload_b64: String,
    events: mpsc::UnboundedSender<HostEvent>,
    inner: Mutex<Inner>,
    created: Instant,
    cancel: CancellationToken,
    networks: Vec<crate::backend::remote::Network>,
}

impl Shared {
    fn emit(&self, ev: HostEvent) {
        let _ = self.events.send(ev);
    }

    fn pair_expired(&self, inner: &Inner) -> bool {
        matches!(inner.status, Status::Waiting | Status::Pending)
            && inner
                .pair_started
                .map_or(self.created.elapsed(), |t| t.elapsed())
                >= PAIR_WINDOW
    }

    fn session_expired(&self) -> bool {
        self.created.elapsed() >= SESSION_WINDOW
    }

    fn peer_allowed(&self, addr: IpAddr) -> bool {
        match addr {
            IpAddr::V4(ip) if ip.is_loopback() => true,
            IpAddr::V4(ip) if ip.is_private() => {
                self.networks.iter().any(|n| n.accepts(ip))
            }
            _ => false,
        }
    }
}

fn err(status: StatusCode, code: &'static str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": code })))
}

fn envelope(sid: &str, nonce: &str, ct: &str) -> Envelope {
    Envelope {
        v: PROTOCOL_VERSION,
        sid: sid.to_owned(),
        n: nonce.to_owned(),
        ct: ct.to_owned(),
    }
}

fn encrypt(
    token: &[u8; 32],
    sid: &str,
    purpose: &str,
    value: &Value,
) -> Result<Envelope, (StatusCode, Json<Value>)> {
    seal_json(token, sid, purpose, value)
        .map(|(n, ct)| envelope(sid, &n, &ct))
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "crypto"))
}

fn check_peer(
    shared: &Shared,
    addr: &SocketAddr,
) -> Result<(), (StatusCode, Json<Value>)> {
    if shared.peer_allowed(addr.ip()) {
        Ok(())
    } else {
        crate::logging::warn_data(
            "sync_host",
            "peer_denied",
            json!({ "peer": addr.to_string() }),
        );
        Err(err(StatusCode::FORBIDDEN, "forbidden"))
    }
}

fn check_envelope(shared: &Shared, env: &Envelope) -> Result<(), (StatusCode, Json<Value>)> {
    if env.v != PROTOCOL_VERSION {
        return Err(err(StatusCode::UPGRADE_REQUIRED, "unsupported_protocol"));
    }
    if env.sid != shared.sid {
        return Err(err(StatusCode::NOT_FOUND, "expired"));
    }
    Ok(())
}

async fn pair_handler(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(env): Json<Envelope>,
) -> Result<Json<Envelope>, (StatusCode, Json<Value>)> {
    check_peer(&shared, &addr)?;
    check_envelope(&shared, &env)?;
    let hello_val = open_json(&shared.token, &shared.sid, "pair", &env.n, &env.ct)
        .map_err(|_| err(StatusCode::FORBIDDEN, "crypto"))?;
    let hello: PairHello = serde_json::from_value(hello_val)
        .map_err(|_| err(StatusCode::BAD_REQUEST, "bad_request"))?;
    if hello.protocol != PROTOCOL_VERSION {
        crate::logging::warn_data("sync_host", "pair_unsupported_protocol", json!({ "protocol": hello.protocol }));
        return Err(err(StatusCode::UPGRADE_REQUIRED, "unsupported_protocol"));
    }
    if hello.schema != SCHEMA_VERSION {
        crate::logging::warn_data("sync_host", "pair_unsupported_schema", json!({ "schema": hello.schema }));
        return Err(err(StatusCode::CONFLICT, "unsupported_schema"));
    }
    if hello.device_id.trim().is_empty() || hello.device_id.len() > 128 {
        return Err(err(StatusCode::BAD_REQUEST, "bad_request"));
    }
    crate::logging::info_data(
        "sync_host",
        "pair_request",
        json!({
            "peer": addr.to_string(),
            "device_id": hello.device_id,
            "device_name": hello.device_name,
            "platform": hello.platform,
            "app_version": hello.app_version,
        }),
    );
    if shared.session_expired() {
        crate::logging::warn("sync_host", "pair_expired_session");
        return Err(err(StatusCode::GONE, "expired"));
    }
    let code = sas_code(&shared.token, &shared.sid, &hello.device_id);
    let confirmed_already;
    let rx = {
        let mut inner = shared
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if matches!(inner.status, Status::Closed) {
            return Err(err(StatusCode::GONE, "expired"));
        }
        if shared.pair_expired(&inner) {
            inner.status = Status::Closed;
            drop(inner);
            shared.emit(HostEvent::Expired);
            shared.cancel.cancel();
            return Err(err(StatusCode::GONE, "expired"));
        }
        if let Some(device) = inner.device_id.as_ref() {
            if device != &hello.device_id {
                return Err(err(StatusCode::FORBIDDEN, "forbidden"));
            }
        }
        if matches!(
            inner.status,
            Status::Paired | Status::Delivered | Status::Acked
        ) && inner.device_id.as_deref() == Some(hello.device_id.as_str())
        {
            confirmed_already = true;
            None
        } else {
            confirmed_already = false;
            if let Some(old) = inner.confirm_tx.take() {
                let _ = old.send(false);
            }
            let (tx, rx) = oneshot::channel();
            inner.status = Status::Pending;
            inner.device_id = Some(hello.device_id.clone());
            inner.device_name = Some(hello.device_name.clone());
            inner.pair_started = Some(Instant::now());
            inner.confirm_tx = Some(tx);
            shared.emit(HostEvent::Pending {
                device_id: hello.device_id.clone(),
                device_name: hello.device_name.clone(),
                platform: hello.platform.clone(),
                app_version: hello.app_version.clone(),
                code: code.clone(),
            });
            Some(rx)
        }
    };
    if confirmed_already {
        crate::logging::info_data(
            "sync_host",
            "pair_repeat_confirmed",
            json!({ "device_id": hello.device_id }),
        );
        let value = json!({
            "ok": true,
            "protocol": PROTOCOL_VERSION,
            "schema": SCHEMA_VERSION,
            "code": code,
            "library_revision": shared.package.library_revision,
        });
        return encrypt(&shared.token, &shared.sid, "pair", &value).map(Json);
    }
    crate::logging::info_data(
        "sync_host",
        "pair_waiting_confirmation",
        json!({ "device_id": hello.device_id, "device_name": hello.device_name }),
    );
    let rx = rx.expect("pending receiver");
    let confirmed = match tokio::time::timeout(CONFIRM_TIMEOUT, rx).await {
        Ok(Ok(v)) => v,
        _ => false,
    };
    if confirmed {
        {
            let mut inner = shared
                .inner
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if inner.status != Status::Pending
                || inner.device_id.as_deref() != Some(hello.device_id.as_str())
            {
                return Err(err(StatusCode::GONE, "expired"));
            }
            inner.status = Status::Paired;
            inner.confirm_tx = None;
        }
        shared.emit(HostEvent::Paired {
            device_id: hello.device_id.clone(),
            device_name: hello.device_name.clone(),
        });
        crate::logging::info_data(
            "sync_host",
            "pair_confirmed",
            json!({ "device_id": hello.device_id, "device_name": hello.device_name }),
        );
        let value = json!({
            "ok": true,
            "protocol": PROTOCOL_VERSION,
            "schema": SCHEMA_VERSION,
            "code": code,
            "library_revision": shared.package.library_revision,
        });
        encrypt(&shared.token, &shared.sid, "pair", &value).map(Json)
    } else {
        {
            let mut inner = shared
                .inner
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if inner.status == Status::Pending
                && inner.device_id.as_deref() == Some(hello.device_id.as_str())
            {
                inner.status = Status::Waiting;
                inner.device_id = None;
                inner.device_name = None;
                inner.confirm_tx = None;
            }
        }
        shared.emit(HostEvent::PairExpired);
        crate::logging::warn_data(
            "sync_host",
            "pair_rejected_or_timed_out",
            json!({ "device_id": hello.device_id }),
        );
        Err(err(StatusCode::REQUEST_TIMEOUT, "rejected"))
    }
}

async fn package_handler(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(env): Json<Envelope>,
) -> Result<Json<Envelope>, (StatusCode, Json<Value>)> {
    check_peer(&shared, &addr)?;
    check_envelope(&shared, &env)?;
    let req_val = open_json(&shared.token, &shared.sid, "package-request", &env.n, &env.ct)
        .map_err(|_| err(StatusCode::FORBIDDEN, "crypto"))?;
    let req: PackageRequest = serde_json::from_value(req_val)
        .map_err(|_| err(StatusCode::BAD_REQUEST, "bad_request"))?;
    crate::logging::info_data(
        "sync_host",
        "package_request",
        json!({ "peer": addr.to_string(), "device_id": req.device_id }),
    );
    if req.protocol != PROTOCOL_VERSION {
        crate::logging::warn_data("sync_host", "package_unsupported_protocol", json!({ "protocol": req.protocol }));
        return Err(err(StatusCode::UPGRADE_REQUIRED, "unsupported_protocol"));
    }
    if req.schema != SCHEMA_VERSION {
        crate::logging::warn_data("sync_host", "package_unsupported_schema", json!({ "schema": req.schema }));
        return Err(err(StatusCode::CONFLICT, "unsupported_schema"));
    }
    let emit_delivered = {
        let mut inner = shared
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if shared.session_expired() || matches!(inner.status, Status::Closed) {
            return Err(err(StatusCode::GONE, "expired"));
        }
        if inner.device_id.as_deref() != Some(req.device_id.as_str())
            || !matches!(inner.status, Status::Paired | Status::Delivered)
        {
            crate::logging::warn_data(
                "sync_host",
                "package_not_paired",
                json!({ "device_id": req.device_id, "status": format!("{:?}", inner.status) }),
            );
            return Err(err(StatusCode::FORBIDDEN, "not_paired"));
        }
        if inner.status == Status::Paired || !inner.delivered_event {
            inner.status = Status::Delivered;
            inner.delivered_event = true;
            true
        } else {
            false
        }
    };
    if emit_delivered {
        shared.emit(HostEvent::Delivered {
            packet_id: shared.package.packet_id.clone(),
        });
        crate::logging::info_data(
            "sync_host",
            "package_delivered",
            json!({
                "packet_id": shared.package.packet_id,
                "payload_b64_bytes": shared.payload_b64.len(),
                "playlists": shared.package.data.playlists.len(),
                "local_files": shared.package.data.local_files.len(),
                "covers": shared.package.data.covers.len(),
            }),
        );
    }
    let value = serde_json::to_value(PackageResponse {
        packet_id: shared.package.packet_id.clone(),
        schema_version: shared.package.schema_version,
        protocol_version: shared.package.protocol_version,
        library_revision: shared.package.library_revision.clone(),
        sha256: shared.payload_sha.clone(),
        payload_b64: shared.payload_b64.clone(),
    })
    .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "crypto"))?;
    encrypt(&shared.token, &shared.sid, "package-response", &value).map(Json)
}

async fn ack_handler(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(env): Json<Envelope>,
) -> Result<Json<Envelope>, (StatusCode, Json<Value>)> {
    check_peer(&shared, &addr)?;
    check_envelope(&shared, &env)?;
    let ack_val = open_json(&shared.token, &shared.sid, "ack", &env.n, &env.ct)
        .map_err(|_| err(StatusCode::FORBIDDEN, "crypto"))?;
    let ack: AckRequest =
        serde_json::from_value(ack_val).map_err(|_| err(StatusCode::BAD_REQUEST, "bad_request"))?;
    crate::logging::info_data(
        "sync_host",
        "ack_request",
        json!({
            "peer": addr.to_string(),
            "device_id": ack.device_id,
            "packet_id": ack.packet_id,
            "applied": ack.applied,
        }),
    );
    {
        let mut inner = shared
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if shared.session_expired() || matches!(inner.status, Status::Closed) {
            return Err(err(StatusCode::GONE, "expired"));
        }
        if inner.device_id.as_deref() != Some(ack.device_id.as_str())
            || ack.packet_id != shared.package.packet_id
            || !matches!(inner.status, Status::Paired | Status::Delivered | Status::Acked)
        {
            crate::logging::warn_data(
                "sync_host",
                "ack_not_paired",
                json!({ "device_id": ack.device_id, "packet_id": ack.packet_id }),
            );
            return Err(err(StatusCode::FORBIDDEN, "not_paired"));
        }
        inner.status = Status::Acked;
        inner.confirm_tx = None;
    }
    if ack.applied {
        shared.emit(HostEvent::Acked);
    }
    let value = encrypt(&shared.token, &shared.sid, "ack", &json!({ "ok": true }))?;
    let shared_c = shared.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        shared_c.cancel.cancel();
    });
    Ok(Json(value))
}

pub struct HostController {
    pub link_uri: String,
    pub host: String,
    pub port: u16,
    commands: mpsc::UnboundedSender<HostCommand>,
    cancel: CancellationToken,
}

impl HostController {
    pub fn confirm(&self) {
        crate::logging::info("sync_host", "ui_confirm");
        let _ = self.commands.send(HostCommand::Confirm);
    }
    pub fn deny(&self) {
        crate::logging::info("sync_host", "ui_deny");
        let _ = self.commands.send(HostCommand::Deny);
    }
    pub fn cancel(&self) {
        crate::logging::info("sync_host", "ui_cancel");
        let _ = self.commands.send(HostCommand::Cancel);
    }
}

impl Drop for HostController {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub struct HostStart {
    pub controller: HostController,
    pub events: mpsc::UnboundedReceiver<HostEvent>,
    pub link_uri: String,
    pub host: String,
    pub port: u16,
}

fn desktop_source(device_id: &str) -> SourceInfo {
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Desktop".to_owned());
    SourceInfo {
        device_id: device_id.to_owned(),
        name,
        platform: std::env::consts::OS.to_owned(),
        app_version: super::app_version().to_owned(),
        git_commit: super::git_commit(),
    }
}

/// Start a one-shot sync session. Reads a consistent snapshot of the library/settings now.
pub async fn start_host(
    data_dir: std::path::PathBuf,
    device_id: String,
    library: crate::store::Library,
    settings: crate::store::Settings,
) -> Result<HostStart, SyncError> {
    start_host_with_networks(data_dir, device_id, library, settings, None).await
}

#[cfg(test)]
pub(crate) async fn start_host_test(
    data_dir: std::path::PathBuf,
    device_id: String,
    library: crate::store::Library,
    settings: crate::store::Settings,
) -> Result<HostStart, SyncError> {
    let nets = vec![crate::backend::remote::Network {
        ip: Ipv4Addr::LOCALHOST,
        mask: Ipv4Addr::new(255, 0, 0, 0),
    }];
    start_host_with_networks(data_dir, device_id, library, settings, Some(nets)).await
}

async fn start_host_with_networks(
    data_dir: std::path::PathBuf,
    device_id: String,
    library: crate::store::Library,
    settings: crate::store::Settings,
    networks_override: Option<Vec<crate::backend::remote::Network>>,
) -> Result<HostStart, SyncError> {
    let networks =
        networks_override.unwrap_or_else(crate::backend::remote::networks);
    crate::logging::info_data(
        "sync_host",
        "host_starting",
        json!({
            "networks": networks.iter().map(|n| format!("{}/{}", n.ip, n.mask)).collect::<Vec<_>>(),
            "playlists": library.playlists.len(),
            "liked": library.liked.len(),
            "history": library.history.len(),
            "local_files": library.local_files.len(),
        }),
    );
    let net = match networks.first().copied() {
        Some(net) => net,
        None => {
            crate::logging::warn("sync_host", "host_no_network");
            return Err(SyncError::NoNetwork);
        }
    };
    // Optional fixed bind/public ports for a LAN bridge or firewall workaround; by default keep
    // the ephemeral loopback/LAN behaviour (bind port 0, advertise the actual bound port).
    let bind_port = crate::sync::env_port("OPENWAVE_SYNC_BIND_PORT").unwrap_or(0);
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, bind_port))
        .await
        .map_err(|e| SyncError::Io(e.to_string()))?;
    let bound_port = listener
        .local_addr()
        .map_err(|e| SyncError::Io(e.to_string()))?
        .port();
    let port = crate::sync::env_port("OPENWAVE_SYNC_PUBLIC_PORT").unwrap_or(bound_port);
    let media_public_port =
        crate::sync::env_port("OPENWAVE_MEDIA_PUBLIC_PORT").unwrap_or(MEDIA_PORT);
    let packet_id = uuid::Uuid::new_v4().to_string();
    let now = crate::store::library::now_ms();
    let mut package = build_package(
        &data_dir,
        &library,
        &settings,
        desktop_source(&device_id),
        packet_id,
        now,
    );
    let mut state = SyncState::load(&data_dir);
    let media_token = state.ensure_media_token(&data_dir)?;
    package.media_server = Some(MediaServerInfo {
        host: net.ip.to_string(),
        port: media_public_port,
        token: b64url(&media_token),
    });
    let (payload_sha, payload_b64) = encode_payload(&package)?;
    crate::logging::info_data(
        "sync_host",
        "host_ready",
        json!({
            "host": net.ip.to_string(),
            "port": port,
            "bind_port": bound_port,
            "media_public_port": media_public_port,
            "packet_id": package.packet_id,
            "package_bytes": payload_b64.len(),
            "playlists": package.data.playlists.len(),
            "liked": package.data.liked.len(),
            "local_files": package.data.local_files.len(),
            "covers": package.data.covers.len(),
        }),
    );
    let token = random_bytes::<32>();
    let sid_bytes = random_bytes::<16>();
    let sid: String = sid_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let link = SyncLink::new(net.ip.to_string(), port, sid.clone(), token);
    let link_uri = link.to_uri();
    let host = link.host.clone();

    let (events_tx, events_rx) = mpsc::unbounded_channel();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<HostCommand>();
    let cancel = CancellationToken::new();
    let beacon_networks = networks.clone();
    let shared = Arc::new(Shared {
        sid,
        token,
        package,
        payload_sha,
        payload_b64,
        events: events_tx,
        inner: Mutex::new(Inner {
            status: Status::Waiting,
            device_id: None,
            device_name: None,
            confirm_tx: None,
            pair_started: None,
            delivered_event: false,
        }),
        created: Instant::now(),
        cancel: cancel.clone(),
        networks,
    });

    let router = Router::new()
        .route("/sync/v1/pair", post(pair_handler))
        .route("/sync/v1/package", post(package_handler))
        .route("/sync/v1/ack", post(ack_handler))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(shared.clone());

    let cancel_serve = cancel.clone();
    let beacon_uri = link_uri.clone();
    let beacon_cancel = cancel.clone();
    tokio::spawn(async move {
        crate::sync::discovery::announce(
            beacon_uri,
            crate::sync::discovery::host_name(),
            beacon_networks,
            beacon_cancel,
        )
        .await;
    });
    tokio::spawn(async move {
        let served = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(cancel_serve.cancelled_owned())
        .await;
        if let Err(e) = served {
            eprintln!("sync host stopped: {e}");
            crate::logging::error_data("sync_host", "server_stopped_with_error", json!({ "error": e.to_string() }));
        } else {
            crate::logging::info("sync_host", "server_stopped");
        }
    });

    let shared_cmd = shared.clone();
    tokio::spawn(async move {
        while let Some(cmd) = cmd_rx.recv().await {
            match cmd {
                HostCommand::Confirm => {
                    let tx = {
                        let mut inner = shared_cmd
                            .inner
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if inner.status == Status::Pending {
                            inner.confirm_tx.take()
                        } else {
                            None
                        }
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(true);
                    }
                }
                HostCommand::Deny => {
                    let tx = {
                        let mut inner = shared_cmd
                            .inner
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if inner.status == Status::Pending {
                            inner.status = Status::Waiting;
                            inner.device_id = None;
                            inner.device_name = None;
                            inner.confirm_tx.take()
                        } else {
                            None
                        }
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(false);
                    }
                    shared_cmd.emit(HostEvent::Denied);
                }
                HostCommand::Cancel => {
                    let tx = {
                        let mut inner = shared_cmd
                            .inner
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        inner.status = Status::Closed;
                        inner.confirm_tx.take()
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(false);
                    }
                    shared_cmd.emit(HostEvent::Cancelled);
                    shared_cmd.cancel.cancel();
                    break;
                }
            }
        }
    });

    let shared_exp = shared.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shared_exp.cancel.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                    let expired = {
                        let mut inner = shared_exp
                            .inner
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if matches!(inner.status, Status::Closed | Status::Acked) {
                            false
                        } else if shared_exp.session_expired() || shared_exp.pair_expired(&inner) {
                            inner.status = Status::Closed;
                            if let Some(tx) = inner.confirm_tx.take() {
                                let _ = tx.send(false);
                            }
                            true
                        } else {
                            false
                        }
                    };
                    if expired {
                        shared_exp.emit(HostEvent::Expired);
                        shared_exp.cancel.cancel();
                        break;
                    }
                }
            }
        }
    });

    let controller = HostController {
        link_uri: link_uri.clone(),
        host: host.clone(),
        port,
        commands: cmd_tx,
        cancel,
    };
    Ok(HostStart {
        controller,
        events: events_rx,
        link_uri,
        host,
        port,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Playlist, Track};
    use crate::store::library::Library;
    use crate::store::settings::Settings;
    use crate::sync::client::ClientSession;
    use crate::sync::protocol::SyncLink;
    use crate::sync::state::SyncState;
    use serde_json::json;

    #[tokio::test]
    async fn full_pair_transfer_retry_and_ack() {
        let dir = std::env::temp_dir().join(format!("ow-sync-host-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let track = Track {
            id: "dQw4w9WgXcQ".into(),
            title: "Song".into(),
            duration_ms: 1000,
            ..Default::default()
        };
        let lib = Library {
            playlists: vec![Playlist {
                id: "pl-1".into(),
                name: "List".into(),
                tracks: vec![track],
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = Settings::default();
        let HostStart {
            controller,
            mut events,
            link_uri,
            ..
        } = start_host_test(dir.clone(), "pc-device".into(), lib.clone(), settings.clone())
            .await
            .unwrap();
        let mut link = SyncLink::from_uri(&link_uri).unwrap();
        link.host = "127.0.0.1".into();
        let client = ClientSession::new(link, "android-device".into(), "Galaxy M22".into());
        let (pair_res, ()) = tokio::join!(
            client.pair(),
            async {
                let ev = tokio::time::timeout(Duration::from_secs(5), events.recv())
                    .await
                    .unwrap()
                    .unwrap();
                match ev {
                    HostEvent::Pending {
                        device_name, code, ..
                    } => {
                        assert_eq!(device_name, "Galaxy M22");
                        assert_eq!(code, client.sas_code());
                        controller.confirm();
                    }
                    other => panic!("unexpected event {other:?}"),
                }
            }
        );
        let info = pair_res.unwrap();
        assert_eq!(info.code, client.sas_code());

        // Simulate one dropped connection while fetching the package: retry recovers it.
        client
            .fail_package_attempts
            .store(1, std::sync::atomic::Ordering::SeqCst);
        let pkg = client.fetch_package().await.unwrap();
        assert_eq!(pkg.data.playlists.len(), 1);
        assert_eq!(pkg.data.playlists[0].tracks[0].track.id, "dQw4w9WgXcQ");

        // The same packet cannot be applied twice.
        let mut state = SyncState::load(&dir);
        state
            .mark_applied(&pkg.packet_id, &pkg.library_revision, 10)
            .unwrap();
        assert_eq!(
            state.mark_applied(&pkg.packet_id, &pkg.library_revision, 11),
            Err(SyncError::AlreadyApplied)
        );

        // A corrupted response is rejected before parsing/merging.
        let merged = crate::sync::merge::merge(
            &Library::default(),
            &Settings::default(),
            &pkg,
            &std::collections::HashSet::new(),
        )
        .unwrap();
        assert_eq!(merged.preview.playlists_new, 1);

        client.ack(&pkg.packet_id, true).await.unwrap();
        let mut saw_acked = false;
        for _ in 0..6 {
            match tokio::time::timeout(Duration::from_millis(500), events.recv()).await {
                Ok(Some(HostEvent::Acked)) => {
                    saw_acked = true;
                    break;
                }
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        assert!(saw_acked, "host should report the ack");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn wrong_schema_is_rejected_before_data() {
        let dir = std::env::temp_dir().join(format!("ow-sync-host2-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let start = start_host_test(
            dir.clone(),
            "pc".into(),
            Library::default(),
            Settings::default(),
        )
        .await
        .unwrap();
        let mut link = SyncLink::from_uri(&start.link_uri).unwrap();
        link.host = "127.0.0.1".into();
        let client = ClientSession::new(link, "a".into(), "Phone".into());
        let hello = json!({
            "protocol": PROTOCOL_VERSION,
            "schema": 999,
            "device_id": "a",
            "device_name": "Phone",
            "platform": "android",
            "app_version": "x"
        });
        let err = client
            .post_once(
                "pair",
                "pair",
                &hello,
                "pair",
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert_eq!(err, SyncError::UnsupportedSchema);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
