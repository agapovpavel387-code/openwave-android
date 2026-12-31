//! Local-network discovery for Sync Protocol v1.
//!
//! While the Desktop sync host is waiting, it broadcasts a small UDP beacon (port 41286) with
//! its display name and one-shot pairing link. The Android sync screen listens for these beacons
//! and offers a one-tap "Connect to <PC>" button, so ordinary users do not need to scan a QR code
//! or paste a link. The beacon carries the same one-shot token that is in the QR; it never
//! leaves the local subnet and is ignored after the host session is cancelled/expired.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use dioxus::prelude::*;
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;

use super::protocol::SyncLink;

pub const DISCOVERY_PORT: u16 = 41286;
const MAX_BEACON_BYTES: usize = 2048;
const STALE_AFTER: Duration = Duration::from_secs(6);
const ANNOUNCE_EVERY: Duration = Duration::from_secs(1);
const KIND: &str = "openwave-sync";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredPc {
    pub name: String,
    pub link: String,
}

/// PCs currently announcing a waiting sync session. Updated by [`ensure_listener`].
pub static DISCOVERED: GlobalSignal<Vec<DiscoveredPc>> = Signal::global(Vec::new);

#[derive(Serialize, Deserialize)]
struct Beacon {
    kind: String,
    v: u8,
    name: String,
    link: String,
}

fn clean_name(raw: &str) -> Option<String> {
    let name: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(64)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Build a discovery datagram for `link_uri`; the embedded sync link must be a valid v1 link.
pub fn encode_beacon(name: &str, link_uri: &str) -> Option<Vec<u8>> {
    let name = clean_name(name)?;
    SyncLink::from_uri(link_uri).ok()?;
    let bytes = serde_json::to_vec(&Beacon {
        kind: KIND.to_owned(),
        v: 1,
        name,
        link: link_uri.to_owned(),
    })
    .ok()?;
    (bytes.len() <= MAX_BEACON_BYTES).then_some(bytes)
}

/// Parse and validate one discovery datagram. Malformed/foreign packets and invalid links are
/// ignored.
pub fn parse_beacon(bytes: &[u8]) -> Option<DiscoveredPc> {
    if bytes.is_empty() || bytes.len() > MAX_BEACON_BYTES {
        return None;
    }
    let beacon: Beacon = serde_json::from_slice(bytes).ok()?;
    if beacon.kind != KIND || beacon.v != 1 {
        return None;
    }
    let name = clean_name(&beacon.name)?;
    SyncLink::from_uri(&beacon.link).ok()?;
    Some(DiscoveredPc {
        name,
        link: beacon.link,
    })
}

/// Subnet-directed broadcast address for a /prefix network (e.g. 192.168.0.10/24 -> .255).
pub fn broadcast_addr(ip: Ipv4Addr, mask: Ipv4Addr) -> Option<Ipv4Addr> {
    let mask = u32::from(mask);
    let host_bits = !mask;
    if host_bits == 0 {
        return None;
    }
    Some(Ipv4Addr::from(u32::from(ip) | host_bits))
}

/// Display name of this PC for the phone's discovery list.
pub fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .and_then(|s| clean_name(&s))
        .unwrap_or_else(|| "OpenWave PC".to_owned())
}

/// Broadcast the waiting-session beacon once per second on every local subnet until `cancel`.
pub async fn announce(
    link_uri: String,
    name: String,
    networks: Vec<crate::backend::remote::Network>,
    cancel: CancellationToken,
) {
    let Some(packet) = encode_beacon(&name, &link_uri) else {
        return;
    };
    let targets: Vec<SocketAddr> = networks
        .iter()
        .filter_map(|n| broadcast_addr(n.ip, n.mask))
        .map(|ip| SocketAddr::from((ip, DISCOVERY_PORT)))
        .collect();
    if targets.is_empty() {
        return;
    }
    let socket = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await {
        Ok(socket) => socket,
        Err(e) => {
            crate::logging::warn_data(
                "sync_host",
                "discovery_bind_failed",
                serde_json::json!({ "error": e.to_string() }),
            );
            return;
        }
    };
    let _ = socket.set_broadcast(true);
    crate::logging::info_data(
        "sync_host",
        "discovery_started",
        serde_json::json!({
            "port": DISCOVERY_PORT,
            "name": name,
            "targets": targets.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
        }),
    );
    loop {
        for target in &targets {
            let _ = socket.send_to(&packet, target).await;
        }
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(ANNOUNCE_EVERY) => {}
        }
    }
}

fn sync_signal(seen: &HashMap<String, (Instant, DiscoveredPc)>) {
    let mut list: Vec<DiscoveredPc> = seen.values().map(|(_, pc)| pc.clone()).collect();
    list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.link.cmp(&b.link)));
    if *DISCOVERED.peek() != list {
        *DISCOVERED.write() = list;
    }
}

/// Start the Android-side UDP listener once for the app lifetime. Safe to call from an effect.
pub fn ensure_listener() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    dioxus::core::spawn_forever(async move {
        let socket = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT)).await {
            Ok(socket) => socket,
            Err(e) => {
                crate::logging::warn_data(
                    "sync_ui",
                    "discovery_listen_failed",
                    serde_json::json!({ "port": DISCOVERY_PORT, "error": e.to_string() }),
                );
                return;
            }
        };
        crate::logging::info_data(
            "sync_ui",
            "discovery_listening",
            serde_json::json!({ "port": DISCOVERY_PORT }),
        );
        let mut buf = [0u8; MAX_BEACON_BYTES + 1];
        let mut seen: HashMap<String, (Instant, DiscoveredPc)> = HashMap::new();
        loop {
            let received = if seen.is_empty() {
                // Idle listener: block on the socket only; no periodic wake-ups.
                match socket.recv_from(&mut buf).await {
                    Ok((len, from)) => Some((len, from)),
                    Err(_) => continue,
                }
            } else {
                tokio::select! {
                    received = socket.recv_from(&mut buf) => received.ok(),
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        let before = seen.len();
                        let now = Instant::now();
                        seen.retain(|_, (at, _)| now.duration_since(*at) < STALE_AFTER);
                        if seen.len() != before {
                            sync_signal(&seen);
                        }
                        None
                    }
                }
            };
            if let Some((len, _from)) = received {
                let Some(pc) = parse_beacon(&buf[..len]) else { continue };
                let is_new = !seen.contains_key(&pc.link);
                if is_new {
                    let (host, port) = SyncLink::from_uri(&pc.link)
                        .map(|l| (l.host, l.port))
                        .unwrap_or_default();
                    crate::logging::info_data(
                        "sync_ui",
                        "discovery_found_pc",
                        serde_json::json!({ "name": pc.name, "host": host, "port": port }),
                    );
                }
                seen.insert(pc.link.clone(), (Instant::now(), pc));
                sync_signal(&seen);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_link() -> String {
        SyncLink::new("192.168.1.10", 41238, "a".repeat(32), [7u8; 32]).to_uri()
    }

    #[test]
    fn beacon_round_trips_and_keeps_link_intact() {
        let link = sample_link();
        let bytes = encode_beacon("DESKTOP-PC", &link).unwrap();
        let pc = parse_beacon(&bytes).unwrap();
        assert_eq!(pc.name, "DESKTOP-PC");
        assert_eq!(pc.link, link);
    }

    #[test]
    fn beacon_rejects_garbage_foreign_and_invalid_links() {
        assert!(parse_beacon(b"").is_none());
        assert!(parse_beacon(b"not json").is_none());
        assert!(parse_beacon(&vec![b'x'; MAX_BEACON_BYTES + 1]).is_none());
        assert!(encode_beacon("PC", "openwave-sync://v1/not-a-link").is_none());
        let foreign = serde_json::to_vec(&serde_json::json!({
            "kind": "other", "v": 1, "name": "PC", "link": sample_link()
        }))
        .unwrap();
        assert!(parse_beacon(&foreign).is_none());
        let bad_v = serde_json::to_vec(&serde_json::json!({
            "kind": KIND, "v": 2, "name": "PC", "link": sample_link()
        }))
        .unwrap();
        assert!(parse_beacon(&bad_v).is_none());
        let bad_name = serde_json::to_vec(&serde_json::json!({
            "kind": KIND, "v": 1, "name": "  \n ", "link": sample_link()
        }))
        .unwrap();
        assert!(parse_beacon(&bad_name).is_none());
    }

    #[test]
    fn subnet_broadcast_address() {
        assert_eq!(
            broadcast_addr(Ipv4Addr::new(192, 168, 0, 106), Ipv4Addr::new(255, 255, 255, 0)),
            Some(Ipv4Addr::new(192, 168, 0, 255))
        );
        assert_eq!(
            broadcast_addr(Ipv4Addr::new(10, 0, 5, 4), Ipv4Addr::new(255, 255, 0, 0)),
            Some(Ipv4Addr::new(10, 0, 255, 255))
        );
        assert_eq!(
            broadcast_addr(Ipv4Addr::new(192, 168, 1, 1), Ipv4Addr::new(255, 255, 255, 255)),
            None
        );
    }
}
