// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::config::KnownHostRecord;
use crate::error::RemoteError;
use crate::identity::DeviceIdentity;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::pbkdf2::{self, PBKDF2_HMAC_SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

pub const BDRKEY_MAGIC: &[u8; 8] = b"BDRKEY01";
pub const DEFAULT_BDRKEY_PBKDF2_ITERS: u32 = 210_000;
pub const MAX_BDRKEY_PBKDF2_ITERS: u32 = 2_000_000;
pub const MAX_BDRKEY_BLOB_BYTES: usize = 65_536;

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const HEADER_LEN: usize = 8 + 4 + SALT_LEN + NONCE_LEN;
const MIN_PASSPHRASE_CHARS: usize = 8;

#[derive(Debug, Clone)]
pub struct BackupBundle {
    pub identity: DeviceIdentity,
    pub known_hosts: Vec<KnownHostRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupWirePayload {
    pkcs8_der_hex: String,
    #[serde(default)]
    known_hosts: Vec<KnownHostRecord>,
}

pub fn export_bdrkey(
    identity: &DeviceIdentity,
    known_hosts: &[KnownHostRecord],
    passphrase: &str,
) -> Result<Vec<u8>, RemoteError> {
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(RemoteError::Config(format!(
            "Backup passphrase must be at least {MIN_PASSPHRASE_CHARS} characters"
        )));
    }

    let normalized_hosts: Vec<KnownHostRecord> = known_hosts
        .iter()
        .cloned()
        .map(|mut h| {
            h.endpoints = h.effective_endpoints();
            h
        })
        .collect();

    let payload = BackupWirePayload {
        pkcs8_der_hex: hex_encode(identity.pkcs8_der()),
        known_hosts: normalized_hosts,
    };
    let mut in_out = serde_json::to_vec(&payload)?;

    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    rng.fill(&mut salt)
        .map_err(|_| RemoteError::Tls("CSPRNG salt generation failed".to_string()))?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rng.fill(&mut nonce_bytes)
        .map_err(|_| RemoteError::Tls("CSPRNG nonce generation failed".to_string()))?;

    let Some(iters_nz) = NonZeroU32::new(DEFAULT_BDRKEY_PBKDF2_ITERS) else {
        return Err(RemoteError::Config(
            "Invalid default PBKDF2 iteration count".to_string(),
        ));
    };
    let mut key_bytes = [0u8; 32];
    pbkdf2::derive(
        PBKDF2_HMAC_SHA256,
        iters_nz,
        &salt,
        passphrase.as_bytes(),
        &mut key_bytes,
    );

    let unbound = UnboundKey::new(&CHACHA20_POLY1305, &key_bytes)
        .map_err(|_| RemoteError::Tls("AEAD key initialization failed".to_string()))?;
    let aead_key = LessSafeKey::new(unbound);
    aead_key
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(BDRKEY_MAGIC),
            &mut in_out,
        )
        .map_err(|_| RemoteError::Tls("AEAD encryption failed".to_string()))?;

    let mut out = Vec::with_capacity(HEADER_LEN + in_out.len());
    out.extend_from_slice(BDRKEY_MAGIC);
    out.extend_from_slice(&DEFAULT_BDRKEY_PBKDF2_ITERS.to_be_bytes());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&in_out);
    Ok(out)
}

pub fn import_bdrkey(blob: &[u8], passphrase: &str) -> Result<BackupBundle, RemoteError> {
    if blob.len() < HEADER_LEN + TAG_LEN || blob.len() > MAX_BDRKEY_BLOB_BYTES {
        return Err(RemoteError::ProtocolViolation(
            "Invalid .bdrkey backup size".to_string(),
        ));
    }
    if &blob[..8] != BDRKEY_MAGIC {
        return Err(RemoteError::ProtocolViolation(
            "Invalid .bdrkey file header magic".to_string(),
        ));
    }
    let iters = u32::from_be_bytes([blob[8], blob[9], blob[10], blob[11]]);
    if !(DEFAULT_BDRKEY_PBKDF2_ITERS..=MAX_BDRKEY_PBKDF2_ITERS).contains(&iters) {
        return Err(RemoteError::SafetyViolation(format!(
            ".bdrkey PBKDF2 iterations ({iters}) outside safe bounds"
        )));
    }
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(RemoteError::AuthenticationFailed(
            "Invalid .bdrkey passphrase".to_string(),
        ));
    }

    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&blob[12..12 + SALT_LEN]);
    let mut nonce_bytes = [0u8; NONCE_LEN];
    nonce_bytes.copy_from_slice(&blob[12 + SALT_LEN..HEADER_LEN]);

    let Some(iters_nz) = NonZeroU32::new(iters) else {
        return Err(RemoteError::SafetyViolation(
            "Zero PBKDF2 iterations rejected".to_string(),
        ));
    };
    let mut key_bytes = [0u8; 32];
    pbkdf2::derive(
        PBKDF2_HMAC_SHA256,
        iters_nz,
        &salt,
        passphrase.as_bytes(),
        &mut key_bytes,
    );

    let unbound = UnboundKey::new(&CHACHA20_POLY1305, &key_bytes)
        .map_err(|_| RemoteError::Tls("AEAD key initialization failed".to_string()))?;
    let aead_key = LessSafeKey::new(unbound);

    let mut ciphertext = blob[HEADER_LEN..].to_vec();
    let plaintext = aead_key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(BDRKEY_MAGIC),
            &mut ciphertext,
        )
        .map_err(|_| {
            RemoteError::AuthenticationFailed(
                "Wrong passphrase or corrupted .bdrkey backup".to_string(),
            )
        })?;

    let mut parsed: BackupWirePayload = serde_json::from_slice(plaintext)?;
    let pkcs8_der = hex_decode(&parsed.pkcs8_der_hex)?;
    let identity = DeviceIdentity::from_pkcs8_der(&pkcs8_der)?;
    for host in &mut parsed.known_hosts {
        host.endpoints = host.effective_endpoints();
    }

    Ok(BackupBundle {
        identity,
        known_hosts: parsed.known_hosts,
    })
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn hex_decode(hex: &str) -> Result<Vec<u8>, RemoteError> {
    let clean = hex.trim();
    if clean.is_empty() || clean.len() % 2 != 0 {
        return Err(RemoteError::ProtocolViolation(
            "Malformed hex key in .bdrkey payload".to_string(),
        ));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for idx in 0..(clean.len() / 2) {
        let byte = u8::from_str_radix(&clean[idx * 2..idx * 2 + 2], 16).map_err(|_| {
            RemoteError::ProtocolViolation("Invalid hex byte in .bdrkey payload".to_string())
        })?;
        out.push(byte);
    }
    Ok(out)
}
