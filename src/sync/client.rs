//! Android/client side of Sync Protocol v1.

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{json, Value};

use super::crypto::{open_json, sas_code, seal_json, sha256_hex};
use super::protocol::{
    decode_payload, AckRequest, Envelope, PackageRequest, PackageResponse, PairHello, PairOk,
    SyncLink, SyncPackage, PROTOCOL_VERSION, SCHEMA_VERSION,
};
use super::SyncError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairInfo {
    pub code: String,
    pub library_revision: String,
}

pub struct ClientSession {
    pub link: SyncLink,
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    http: reqwest::Client,
    #[cfg(test)]
    pub fail_package_attempts: std::sync::atomic::AtomicUsize,
}

fn retryable(e: &SyncError) -> bool {
    matches!(e, SyncError::Network(_) | SyncError::Timeout | SyncError::Server(500..=599))
}

impl ClientSession {
    pub fn new(link: SyncLink, device_id: String, device_name: String) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            link,
            device_id,
            device_name,
            platform: if cfg!(target_os = "android") {
                "android".into()
            } else {
                std::env::consts::OS.to_owned()
            },
            app_version: super::app_version().to_owned(),
            http,
            #[cfg(test)]
            fail_package_attempts: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub fn sas_code(&self) -> String {
        sas_code(&self.link.token, &self.link.sid, &self.device_id)
    }

    fn map_status(status: StatusCode, body: &str) -> SyncError {
        let code = serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or_default();
        match code.as_str() {
            "unsupported_protocol" => SyncError::UnsupportedProtocol,
            "unsupported_schema" => SyncError::UnsupportedSchema,
            "expired" => SyncError::Expired,
            "not_paired" => SyncError::NotPaired,
            "rejected" => SyncError::Rejected,
            "forbidden" | "crypto" | "bad_request" => {
                if status == StatusCode::REQUEST_TIMEOUT {
                    SyncError::Timeout
                } else {
                    SyncError::Rejected
                }
            }
            _ => match status {
                StatusCode::REQUEST_TIMEOUT => SyncError::Timeout,
                StatusCode::GONE => SyncError::Expired,
                s => SyncError::Server(s.as_u16()),
            },
        }
    }

    pub(crate) async fn post_once(
        &self,
        path: &str,
        purpose: &str,
        value: &Value,
        response_purpose: &str,
        timeout: Duration,
    ) -> Result<Value, SyncError> {
        let (n, ct) = seal_json(&self.link.token, &self.link.sid, purpose, value)?;
        let env = Envelope {
            v: PROTOCOL_VERSION,
            sid: self.link.sid.clone(),
            n,
            ct,
        };
        let url = format!("{}/sync/v1/{path}", self.link.base_url());
        crate::logging::debug_data(
            "sync_client",
            "request_send",
            json!({
                "path": path,
                "purpose": purpose,
                "host": self.link.host,
                "port": self.link.port,
            }),
        );
        let response = self
            .http
            .post(&url)
            .timeout(timeout)
            .json(&env)
            .send()
            .await
            .map_err(|e| {
                let err = if e.is_timeout() {
                    SyncError::Timeout
                } else {
                    SyncError::Network(e.without_url().to_string())
                };
                crate::logging::warn_data(
                    "sync_client",
                    "request_transport_error",
                    json!({
                        "path": path,
                        "host": self.link.host,
                        "port": self.link.port,
                        "error": err.key(),
                        "detail": err.detail(),
                    }),
                );
                err
            })?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let err = Self::map_status(status, &body);
            crate::logging::warn_data(
                "sync_client",
                "request_http_error",
                json!({
                    "path": path,
                    "host": self.link.host,
                    "port": self.link.port,
                    "status": status.as_u16(),
                    "error": err.key(),
                }),
            );
            return Err(err);
        }
        let env: Envelope = response
            .json()
            .await
            .map_err(|e| SyncError::Network(e.without_url().to_string()))?;
        if env.v != PROTOCOL_VERSION || env.sid != self.link.sid {
            crate::logging::warn_data(
                "sync_client",
                "response_envelope_mismatch",
                json!({ "path": path, "version": env.v }),
            );
            return Err(SyncError::Crypto);
        }
        open_json(
            &self.link.token,
            &self.link.sid,
            response_purpose,
            &env.n,
            &env.ct,
        )
        .map_err(|e| {
            crate::logging::warn_data(
                "sync_client",
                "response_decrypt_failed",
                json!({ "path": path, "purpose": response_purpose }),
            );
            e
        })
    }

    async fn post_retry(
        &self,
        path: &str,
        purpose: &str,
        value: &Value,
        response_purpose: &str,
        timeout: Duration,
        attempts: usize,
    ) -> Result<Value, SyncError> {
        let mut last = SyncError::Timeout;
        for i in 0..attempts {
            match self
                .post_once(path, purpose, value, response_purpose, timeout)
                .await
            {
                Ok(v) => return Ok(v),
                Err(e) => {
                    let can_retry = retryable(&e) && i + 1 < attempts;
                    crate::logging::warn_data(
                        "sync_client",
                        "request_failed",
                        json!({
                            "path": path,
                            "purpose": purpose,
                            "attempt": i + 1,
                            "attempts": attempts,
                            "will_retry": can_retry,
                            "error": e.key(),
                            "detail": e.detail(),
                        }),
                    );
                    last = e;
                    if !can_retry {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(300 + 400 * i as u64)).await;
                }
            }
        }
        Err(last)
    }

    /// Send the hello and wait while the user confirms the SAS code on the PC.
    pub async fn pair(&self) -> Result<PairInfo, SyncError> {
        crate::logging::info_data(
            "sync_client",
            "pair_start",
            json!({
                "host": self.link.host,
                "port": self.link.port,
                "device_id": self.device_id,
                "device_name": self.device_name,
                "platform": self.platform,
                "app_version": self.app_version,
            }),
        );
        let hello = serde_json::to_value(PairHello {
            protocol: PROTOCOL_VERSION,
            schema: SCHEMA_VERSION,
            device_id: self.device_id.clone(),
            device_name: self.device_name.clone(),
            platform: self.platform.clone(),
            app_version: self.app_version.clone(),
        })
        .map_err(|_| SyncError::Crypto)?;
        let value = self
            .post_once(
                "pair",
                "pair",
                &hello,
                "pair",
                Duration::from_secs(120),
            )
            .await?;
        let ok: PairOk = serde_json::from_value(value).map_err(|_| SyncError::Crypto)?;
        if !ok.ok || ok.protocol != PROTOCOL_VERSION || ok.schema != SCHEMA_VERSION {
            crate::logging::warn("sync_client", "pair_bad_response");
            return Err(SyncError::Crypto);
        }
        let expected = self.sas_code();
        if ok.code != expected {
            crate::logging::warn("sync_client", "pair_sas_mismatch");
            return Err(SyncError::Crypto);
        }
        crate::logging::info_data(
            "sync_client",
            "pair_ok",
            json!({ "library_revision": ok.library_revision }),
        );
        Ok(PairInfo {
            code: ok.code,
            library_revision: ok.library_revision,
        })
    }

    async fn fetch_package_once(&self) -> Result<SyncPackage, SyncError> {
        #[cfg(test)]
        {
            if self
                .fail_package_attempts
                .fetch_update(
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                    |v| v.checked_sub(1),
                )
                .is_ok()
            {
                return Err(SyncError::Network("simulated interrupted transfer".into()));
            }
        }
        let req = serde_json::to_value(PackageRequest {
            device_id: self.device_id.clone(),
            protocol: PROTOCOL_VERSION,
            schema: SCHEMA_VERSION,
        })
        .map_err(|_| SyncError::Crypto)?;
        let value = self
            .post_once(
                "package",
                "package-request",
                &req,
                "package-response",
                Duration::from_secs(120),
            )
            .await?;
        let resp: PackageResponse = serde_json::from_value(value).map_err(|_| SyncError::Crypto)?;
        if resp.protocol_version != PROTOCOL_VERSION {
            return Err(SyncError::UnsupportedProtocol);
        }
        if resp.schema_version != SCHEMA_VERSION {
            return Err(SyncError::UnsupportedSchema);
        }
        let package = decode_payload(&resp.payload_b64, &resp.sha256)?;
        if package.packet_id != resp.packet_id
            || package.library_revision != resp.library_revision
            || package.schema_version != resp.schema_version
        {
            crate::logging::warn_data(
                "sync_client",
                "package_id_mismatch",
                json!({ "packet_id": resp.packet_id, "schema": resp.schema_version }),
            );
            return Err(SyncError::DamagedPackage);
        }
        let revision = serde_json::to_vec(&package.data)
            .map(|b| sha256_hex(&b))
            .map_err(|_| SyncError::DamagedPackage)?;
        if revision != package.library_revision {
            crate::logging::warn("sync_client", "package_revision_mismatch");
            return Err(SyncError::DamagedPackage);
        }
        crate::logging::info_data(
            "sync_client",
            "package_received",
            json!({
                "packet_id": package.packet_id,
                "payload_b64_bytes": resp.payload_b64.len(),
                "playlists": package.data.playlists.len(),
                "liked": package.data.liked.len(),
                "local_files": package.data.local_files.len(),
                "covers": package.data.covers.len(),
            }),
        );
        Ok(package)
    }

    /// Fetch, decrypt, verify checksum/schema and parse the library package. Retries transient
    /// network failures (same session is safe to retry; the server keeps the snapshot).
    pub async fn fetch_package(&self) -> Result<SyncPackage, SyncError> {
        let mut last = SyncError::Timeout;
        for attempt in 0..3u64 {
            match self.fetch_package_once().await {
                Ok(pkg) => return Ok(pkg),
                Err(e) => {
                    let can_retry = retryable(&e) && attempt < 2;
                    crate::logging::warn_data(
                        "sync_client",
                        "package_fetch_failed",
                        json!({
                            "attempt": attempt + 1,
                            "will_retry": can_retry,
                            "error": e.key(),
                            "detail": e.detail(),
                        }),
                    );
                    last = e;
                    if !can_retry {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(300 + 400 * attempt)).await;
                }
            }
        }
        Err(last)
    }

    pub async fn ack(&self, packet_id: &str, applied: bool) -> Result<(), SyncError> {
        let req = serde_json::to_value(AckRequest {
            device_id: self.device_id.clone(),
            packet_id: packet_id.to_owned(),
            applied,
        })
        .map_err(|_| SyncError::Crypto)?;
        self.post_retry(
            "ack",
            "ack",
            &req,
            "ack",
            Duration::from_secs(15),
            2,
        )
        .await?;
        crate::logging::info_data(
            "sync_client",
            "ack_sent",
            json!({ "packet_id": packet_id, "applied": applied }),
        );
        Ok(())
    }
}

/// True when an error is worth retrying with a fresh attempt/dialog.
pub fn is_retryable(e: &SyncError) -> bool {
    retryable(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_classification_is_narrow() {
        assert!(is_retryable(&SyncError::Network("x".into())));
        assert!(is_retryable(&SyncError::Timeout));
        assert!(is_retryable(&SyncError::Server(503)));
        assert!(!is_retryable(&SyncError::BadQr));
        assert!(!is_retryable(&SyncError::UnsupportedSchema));
        assert!(!is_retryable(&SyncError::ChecksumMismatch));
        assert!(!is_retryable(&SyncError::Rejected));
    }
}
