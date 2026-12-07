// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use hmac::{Hmac, Mac};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

pub const PAIRING_EXPORTER_LABEL: &[u8] = b"EXPORTER-banyux-pair-v1";
pub const MAX_PAIRING_ATTEMPTS_PER_MIN: usize = 5;
const UNAMBIGUOUS_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

#[derive(Debug, Clone)]
pub struct PairingTicket {
    pub code: String,
    pub ttl: Duration,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairWireRequest {
    pub client_name: String,
    pub client_os: String,
    pub proof_hmac_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PairWireResponse {
    Accepted {
        host_device_id: String,
        host_name: String,
        granted_permissions_bits: u32,
        #[serde(default)]
        server_proof_hmac_hex: String,
    },
    Rejected {
        code: String,
        message: String,
    },
}

pub fn normalize_pairing_code(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn generate_pairing_code() -> Result<String, RemoteError> {
    let rng = SystemRandom::new();
    let mut rnd = [0u8; 8];
    rng.fill(&mut rnd)
        .map_err(|_| RemoteError::Tls("CSPRNG failure generating pairing code".to_string()))?;
    let mut out = String::with_capacity(9);
    for (i, &b) in rnd.iter().enumerate() {
        if i == 4 {
            out.push('-');
        }
        out.push(UNAMBIGUOUS_ALPHABET[(b & 0x1F) as usize] as char);
    }
    Ok(out)
}

pub fn compute_pairing_hmac(
    code: &str,
    tls_exporter: &[u8; 32],
    host_spki_hex: &str,
    client_spki_hex: &str,
) -> [u8; 32] {
    let norm_code = normalize_pairing_code(code);
    let mut mac = match HmacSha256::new_from_slice(norm_code.as_bytes()) {
        Ok(m) => m,
        Err(_) => return [0u8; 32],
    };
    mac.update(b"bdr-pair-v1:");
    mac.update(tls_exporter);
    mac.update(b":");
    mac.update(host_spki_hex.to_ascii_lowercase().as_bytes());
    mac.update(b":");
    mac.update(client_spki_hex.to_ascii_lowercase().as_bytes());
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

pub fn verify_pairing_hmac(
    code: &str,
    tls_exporter: &[u8; 32],
    host_spki_hex: &str,
    client_spki_hex: &str,
    candidate_proof: &[u8; 32],
) -> bool {
    let expected = compute_pairing_hmac(code, tls_exporter, host_spki_hex, client_spki_hex);
    expected.ct_eq(candidate_proof).into()
}

pub fn compute_server_pairing_hmac(
    code: &str,
    tls_exporter: &[u8; 32],
    host_spki_hex: &str,
    client_spki_hex: &str,
) -> [u8; 32] {
    let norm_code = normalize_pairing_code(code);
    let mut mac = match HmacSha256::new_from_slice(norm_code.as_bytes()) {
        Ok(m) => m,
        Err(_) => return [0u8; 32],
    };
    mac.update(b"bdr-pair-srv-v1:");
    mac.update(tls_exporter);
    mac.update(b":");
    mac.update(host_spki_hex.to_ascii_lowercase().as_bytes());
    mac.update(b":");
    mac.update(client_spki_hex.to_ascii_lowercase().as_bytes());
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

pub fn verify_server_pairing_hmac(
    code: &str,
    tls_exporter: &[u8; 32],
    host_spki_hex: &str,
    client_spki_hex: &str,
    candidate_proof: &[u8; 32],
) -> bool {
    let expected = compute_server_pairing_hmac(code, tls_exporter, host_spki_hex, client_spki_hex);
    expected.ct_eq(candidate_proof).into()
}

pub fn derive_sas_6char(tls_exporter: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"bdr-sas-v1:");
    hasher.update(tls_exporter);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(6);
    for &b in digest.iter().take(6) {
        out.push(UNAMBIGUOUS_ALPHABET[(b & 0x1F) as usize] as char);
    }
    out
}

pub fn encode_hex_32(bytes: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn decode_hex_32(hex: &str) -> Result<[u8; 32], RemoteError> {
    if hex.len() != 64 {
        return Err(RemoteError::AuthenticationFailed(
            "Invalid pairing proof length".to_string(),
        ));
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        let byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| {
            RemoteError::AuthenticationFailed("Invalid hex in pairing proof".to_string())
        })?;
        out[i] = byte;
    }
    Ok(out)
}

struct ActiveTicketState {
    code: String,
    expires_at: Instant,
    failed_attempts: usize,
}

#[derive(Default)]
pub struct PairingManager {
    active: Option<ActiveTicketState>,
    ip_failures: HashMap<IpAddr, Vec<Instant>>,
}

impl PairingManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn issue_code(&mut self, ttl: Duration) -> Result<PairingTicket, RemoteError> {
        let code = generate_pairing_code()?;
        let now = Instant::now();
        self.active = Some(ActiveTicketState {
            code: code.clone(),
            expires_at: now + ttl,
            failed_attempts: 0,
        });
        Ok(PairingTicket { code, ttl })
    }

    pub fn verify_and_consume_attempt(
        &mut self,
        peer_ip: IpAddr,
        tls_exporter: &[u8; 32],
        host_spki_hex: &str,
        client_spki_hex: &str,
        proof_hmac: &[u8; 32],
    ) -> Result<String, RemoteError> {
        let (sas, _srv_proof) = self.verify_and_consume_with_server_proof(
            peer_ip,
            tls_exporter,
            host_spki_hex,
            client_spki_hex,
            proof_hmac,
        )?;
        Ok(sas)
    }

    pub fn verify_and_consume_with_server_proof(
        &mut self,
        peer_ip: IpAddr,
        tls_exporter: &[u8; 32],
        host_spki_hex: &str,
        client_spki_hex: &str,
        proof_hmac: &[u8; 32],
    ) -> Result<(String, [u8; 32]), RemoteError> {
        let now = Instant::now();
        let window = Duration::from_secs(60);
        if self.ip_failures.len() > 256 {
            self.ip_failures.retain(|_, v| {
                v.retain(|ts| now.saturating_duration_since(*ts) < window);
                !v.is_empty()
            });
        }
        let history = self.ip_failures.entry(peer_ip).or_default();
        history.retain(|ts| now.saturating_duration_since(*ts) < window);
        if history.len() >= MAX_PAIRING_ATTEMPTS_PER_MIN {
            return Err(RemoteError::RateLimited(format!(
                "Too many failed pairing attempts from {peer_ip}; retry in 60s"
            )));
        }

        let Some(ticket) = self.active.as_mut() else {
            history.push(now);
            return Err(RemoteError::AuthenticationFailed(
                "No active pairing code on host".to_string(),
            ));
        };

        if now >= ticket.expires_at {
            self.active = None;
            history.push(now);
            return Err(RemoteError::AuthenticationFailed(
                "Pairing code has expired".to_string(),
            ));
        }

        if !verify_pairing_hmac(
            &ticket.code,
            tls_exporter,
            host_spki_hex,
            client_spki_hex,
            proof_hmac,
        ) {
            history.push(now);
            ticket.failed_attempts += 1;
            if ticket.failed_attempts >= MAX_PAIRING_ATTEMPTS_PER_MIN {
                self.active = None;
            }
            return Err(RemoteError::AuthenticationFailed(
                "Invalid pairing code or TLS channel binding mismatch".to_string(),
            ));
        }

        let srv_proof =
            compute_server_pairing_hmac(&ticket.code, tls_exporter, host_spki_hex, client_spki_hex);
        // Valid single-use proof: consume ticket immediately so replay is impossible
        self.active = None;
        Ok((derive_sas_6char(tls_exporter), srv_proof))
    }
}
