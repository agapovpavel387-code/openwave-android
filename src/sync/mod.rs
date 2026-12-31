//! OpenWave Sync Protocol v1: secure local-network transfer of the library Desktop → Android.
//!
//! The protocol is separate from Phone Remote (playback control) and Listen Together (public
//! relays). See `docs/SYNC_PROTOCOL.md` for the full specification.

pub mod client;
pub mod crypto;
pub mod discovery;
pub mod host;
pub mod media;
pub mod media_client;
pub mod merge;
pub mod protocol;
pub mod state;

use std::fmt;

/// User-facing error codes (`sync.error.*` keys in the locale files).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncError {
    BadQr,
    UnsupportedProtocol,
    UnsupportedSchema,
    BadKey,
    Crypto,
    Network(String),
    Server(u16),
    Timeout,
    AlreadyApplied,
    DamagedPackage,
    ChecksumMismatch,
    Cancelled,
    NoNetwork,
    Expired,
    NotPaired,
    Rejected,
    Store,
    Io(String),
}

impl SyncError {
    pub fn key(&self) -> &'static str {
        match self {
            Self::BadQr => "sync.error.bad_qr",
            Self::UnsupportedProtocol => "sync.error.unsupported_protocol",
            Self::UnsupportedSchema => "sync.error.unsupported_schema",
            Self::BadKey => "sync.error.bad_key",
            Self::Crypto => "sync.error.crypto",
            Self::Network(_) => "sync.error.network",
            Self::Server(_) => "sync.error.server",
            Self::Timeout => "sync.error.timeout",
            Self::AlreadyApplied => "sync.error.already_applied",
            Self::DamagedPackage => "sync.error.damaged",
            Self::ChecksumMismatch => "sync.error.checksum",
            Self::Cancelled => "sync.error.cancelled",
            Self::NoNetwork => "sync.error.no_network",
            Self::Expired => "sync.error.expired",
            Self::NotPaired => "sync.error.not_paired",
            Self::Rejected => "sync.error.rejected",
            Self::Store => "sync.error.store",
            Self::Io(_) => "sync.error.store",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::Network(s) | Self::Io(s) => s.clone(),
            Self::Server(code) => format!("HTTP {code}"),
            _ => String::new(),
        }
    }
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(s) | Self::Io(s) => write!(f, "{} ({s})", self.key()),
            Self::Server(code) => write!(f, "{} (HTTP {code})", self.key()),
            _ => f.write_str(self.key()),
        }
    }
}

impl std::error::Error for SyncError {}

pub fn app_version() -> &'static str {
    option_env!("OPENWAVE_VERSION_NAME").unwrap_or(env!("CARGO_PKG_VERSION"))
}

pub fn git_commit() -> String {
    option_env!("OPENWAVE_BUILD_COMMIT")
        .unwrap_or("dev")
        .to_owned()
}

/// Parse a TCP port override (`0` is rejected: 0 means "pick an ephemeral port").
pub fn parse_port(raw: &str) -> Option<u16> {
    raw.trim().parse::<u16>().ok().filter(|p| *p != 0)
}

/// Optional port override from the environment, used by the LAN-bridge / fixed-port setups.
pub fn env_port(name: &str) -> Option<u16> {
    std::env::var(name).ok().and_then(|v| parse_port(&v))
}

#[cfg(test)]
mod port_tests {
    use super::*;

    #[test]
    fn port_overrides_are_validated() {
        assert_eq!(parse_port("41238"), Some(41238));
        assert_eq!(parse_port(" 41239\n"), Some(41239));
        assert_eq!(parse_port("0"), None, "0 must stay ephemeral");
        assert_eq!(parse_port("65536"), None);
        assert_eq!(parse_port("abc"), None);
        assert_eq!(parse_port(""), None);
    }
}
