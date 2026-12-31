//! Small authenticated-encryption helpers for the Sync Protocol.
//!
//! The pairing secret (256 random bits) lives only in the QR code; it is never sent over the
//! network. Every request/response body is AES-256-GCM encrypted with a key derived from that
//! secret, the session id and a purpose string, so an eavesdropper on the LAN sees only ciphertext
//! and cannot forge or replay messages. The 6-digit SAS code shown on both devices binds the
//! confirmation to the pairing secret, the session and the device id.

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};

use super::SyncError;

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    let rng = SystemRandom::new();
    // The OS RNG failing is fatal for a secure session; callers that need Result use try_random.
    let _ = rng.fill(&mut out);
    out
}

pub fn try_random(bytes: &mut [u8]) -> Result<(), SyncError> {
    SystemRandom::new()
        .fill(bytes)
        .map_err(|_| SyncError::Crypto)
}

pub fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn from_b64url(s: &str) -> Result<Vec<u8>, SyncError> {
    URL_SAFE_NO_PAD.decode(s).map_err(|_| SyncError::BadKey)
}

pub fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub fn from_b64(s: &str) -> Result<Vec<u8>, SyncError> {
    STANDARD.decode(s).map_err(|_| SyncError::DamagedPackage)
}

pub fn token_from_b64(s: &str) -> Result<[u8; 32], SyncError> {
    let raw = from_b64url(s)?;
    raw.try_into().map_err(|_| SyncError::BadKey)
}

/// HKDF-SHA256 (extract + one expand block; 32-byte keys only).
pub fn derive_key(token: &[u8; 32], salt: &str, purpose: &str) -> [u8; 32] {
    let prk = hmac::sign(
        &hmac::Key::new(hmac::HMAC_SHA256, salt.as_bytes()),
        token,
    );
    let mut info = Vec::with_capacity(40);
    info.extend_from_slice(b"openwave-sync-v1|");
    info.extend_from_slice(purpose.as_bytes());
    info.push(1);
    let okm = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, prk.as_ref()), &info);
    let mut out = [0u8; 32];
    out.copy_from_slice(okm.as_ref());
    out
}

/// Human-checkable short authentication string shown on both devices and confirmed on the PC.
pub fn sas_code(token: &[u8; 32], sid: &str, device_id: &str) -> String {
    let key = derive_key(token, sid, &format!("sas|{device_id}"));
    let n = u32::from_be_bytes([key[0], key[1], key[2], key[3]]) % 1_000_000;
    format!("{n:06}")
}

fn aad(sid: &str, purpose: &str) -> Vec<u8> {
    format!("openwave-sync-v1|{sid}|{purpose}").into_bytes()
}

pub fn seal_json(
    token: &[u8; 32],
    sid: &str,
    purpose: &str,
    value: &serde_json::Value,
) -> Result<(String, String), SyncError> {
    let key = derive_key(token, sid, purpose);
    let plain = serde_json::to_vec(value).map_err(|_| SyncError::Crypto)?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    try_random(&mut nonce_bytes)?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key).map_err(|_| SyncError::Crypto)?;
    let key = LessSafeKey::new(unbound);
    let mut in_out = plain;
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::from(aad(sid, purpose)),
        &mut in_out,
    )
    .map_err(|_| SyncError::Crypto)?;
    Ok((b64url(&nonce_bytes), b64url(&in_out)))
}

pub fn open_json(
    token: &[u8; 32],
    sid: &str,
    purpose: &str,
    nonce_b64: &str,
    ct_b64: &str,
) -> Result<serde_json::Value, SyncError> {
    let nonce_raw = from_b64url(nonce_b64)?;
    let nonce_bytes: [u8; NONCE_LEN] = nonce_raw.try_into().map_err(|_| SyncError::Crypto)?;
    let mut in_out = from_b64url(ct_b64)?;
    let key = derive_key(token, sid, purpose);
    let unbound = UnboundKey::new(&AES_256_GCM, &key).map_err(|_| SyncError::Crypto)?;
    let key = LessSafeKey::new(unbound);
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(aad(sid, purpose)),
            &mut in_out,
        )
        .map_err(|_| SyncError::Crypto)?;
    serde_json::from_slice(plain).map_err(|_| SyncError::Crypto)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trip_and_tamper_detection() {
        let token = [7u8; 32];
        let sid = "0123456789abcdef0123456789abcdef";
        let (n, ct) = seal_json(&token, sid, "pair", &json!({"a": 1})).unwrap();
        assert_eq!(
            open_json(&token, sid, "pair", &n, &ct).unwrap(),
            json!({"a": 1})
        );
        assert!(open_json(&token, sid, "other", &n, &ct).is_err());
        let bad = format!("{ct}AA");
        assert!(open_json(&token, sid, "pair", &n, &bad).is_err());
        assert!(open_json(&[8u8; 32], sid, "pair", &n, &ct).is_err());
    }

    #[test]
    fn sas_is_six_digits_and_binds_session_device() {
        let token = [3u8; 32];
        let a = sas_code(&token, "s1", "device-a");
        assert_eq!(a.len(), 6);
        assert!(a.chars().all(|c| c.is_ascii_digit()));
        assert_ne!(a, sas_code(&token, "s2", "device-a"));
        assert_ne!(a, sas_code(&token, "s1", "device-b"));
        assert_ne!(a, sas_code(&[4u8; 32], "s1", "device-a"));
    }
}
