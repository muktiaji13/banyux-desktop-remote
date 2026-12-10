// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use crate::fs_safe::{read_regular_file_nofollow, write_regular_file_atomic};
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ED25519};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Debug)]
pub struct DeviceIdentity {
    device_id: String,
    spki_sha256_hex: String,
    pkcs8_der: Vec<u8>,
    cert_der: Vec<u8>,
}

impl DeviceIdentity {
    pub fn generate() -> Result<Self, RemoteError> {
        let key_pair = KeyPair::generate_for(&PKCS_ED25519)
            .map_err(|e| RemoteError::Tls(format!("Ed25519 key generation failed: {e}")))?;
        Self::from_keypair(key_pair)
    }

    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self, RemoteError> {
        let key_pair = KeyPair::from_pkcs8_der_and_sign_algo(&der.into(), &PKCS_ED25519)
            .map_err(|e| RemoteError::Tls(format!("Invalid Ed25519 PKCS#8 key: {e}")))?;
        Self::from_keypair(key_pair)
    }

    fn from_keypair(key_pair: KeyPair) -> Result<Self, RemoteError> {
        let spki_der = key_pair.public_key_der();
        let spki_sha256_hex = sha256_hex(&spki_der);
        let device_id = format!("bdr-{}", &spki_sha256_hex[..16]);

        let mut params = CertificateParams::new(vec!["banyux.remote.local".to_string()])
            .map_err(|e| RemoteError::Tls(format!("Cert params failed: {e}")))?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, device_id.clone());
        params.distinguished_name = dn;

        let cert = params
            .self_signed(&key_pair)
            .map_err(|e| RemoteError::Tls(format!("Self-signed X.509 generation failed: {e}")))?;
        let pkcs8_der = key_pair.serialize_der();
        let cert_der = cert.der().to_vec();

        Ok(Self {
            device_id,
            spki_sha256_hex,
            pkcs8_der,
            cert_der,
        })
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn spki_sha256_hex(&self) -> &str {
        &self.spki_sha256_hex
    }

    pub fn pkcs8_der(&self) -> &[u8] {
        &self.pkcs8_der
    }

    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn extract_and_verify_cert_spki_hex(cert_der: &[u8]) -> Result<String, RemoteError> {
    let (_, x509) = x509_parser::parse_x509_certificate(cert_der)
        .map_err(|e| RemoteError::AuthenticationFailed(format!("Malformed X.509 cert: {e}")))?;
    let pub_bits = x509.public_key().subject_public_key.data.as_ref();
    let sig_bits = x509.signature_value.data.as_ref();
    let tbs_raw = x509.tbs_certificate.as_ref();
    let verifier = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, pub_bits);
    verifier.verify(tbs_raw, sig_bits).map_err(|_| {
        RemoteError::AuthenticationFailed("Invalid Ed25519 X.509 self-signature".to_string())
    })?;
    Ok(sha256_hex(x509.public_key().raw))
}

const IDENTITY_FILENAME: &str = "identity.key";

fn role_identity_filename(role: &str) -> String {
    let clean: String = role
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if clean.is_empty() {
        IDENTITY_FILENAME.to_string()
    } else {
        format!("{clean}_identity.key")
    }
}

pub struct IdentityStore;

impl IdentityStore {
    pub fn load_or_create_file_only(dir: &Path) -> Result<DeviceIdentity, RemoteError> {
        Self::load_or_create_named_file(dir, IDENTITY_FILENAME)
    }

    pub fn load_or_create_file_only_for_role(
        dir: &Path,
        role: &str,
    ) -> Result<DeviceIdentity, RemoteError> {
        let fname = role_identity_filename(role);
        Self::load_or_create_named_file(dir, &fname)
    }

    fn load_or_create_named_file(
        dir: &Path,
        filename: &str,
    ) -> Result<DeviceIdentity, RemoteError> {
        std::fs::create_dir_all(dir)?;
        if let Some((bytes, mode)) = read_regular_file_nofollow(dir, filename, 16_384)? {
            if mode & 0o077 != 0 {
                return Err(RemoteError::SafetyViolation(format!(
                    "Refusing '{}' with insecure permissions {:04o}; expected 0600",
                    dir.join(filename).display(),
                    mode & 0o777
                )));
            }
            return DeviceIdentity::from_pkcs8_der(&bytes);
        }

        let generated = DeviceIdentity::generate()?;
        write_regular_file_atomic(dir, filename, generated.pkcs8_der(), 0o600, 0o700)?;
        Ok(generated)
    }

    /// Stores/loads the PKCS#8 Ed25519 private key via Freedesktop Secret Service (`libsecret` / `secret-tool`)
    /// when a session keyring is active, while ALWAYS keeping the role-scoped `O_NOFOLLOW` `0600` key file on disk
    /// synchronized so early-boot `systemd --user` services (started before keyring unlock) never split-brain.
    pub fn load_or_create_prefer_keyring(
        dir: &Path,
        role: &str,
    ) -> Result<DeviceIdentity, RemoteError> {
        std::fs::create_dir_all(dir)?;
        let role_fname = role_identity_filename(role);
        let disk_existing = read_regular_file_nofollow(dir, &role_fname, 16_384)?;
        if let Some((_, mode)) = &disk_existing {
            if mode & 0o077 != 0 {
                return Err(RemoteError::SafetyViolation(format!(
                    "Refusing '{}' with insecure permissions {:04o}; expected 0600",
                    dir.join(&role_fname).display(),
                    mode & 0o777
                )));
            }
        }

        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
            if let Some(hex_key) = try_keyring_lookup(role) {
                if let Ok(der) = decode_hex_bytes(&hex_key) {
                    if let Ok(id) = DeviceIdentity::from_pkcs8_der(&der) {
                        let needs_disk_sync = match &disk_existing {
                            Some((disk_bytes, _)) => disk_bytes.as_slice() != id.pkcs8_der(),
                            None => true,
                        };
                        if needs_disk_sync {
                            write_regular_file_atomic(
                                dir,
                                &role_fname,
                                id.pkcs8_der(),
                                0o600,
                                0o700,
                            )?;
                        }
                        return Ok(id);
                    }
                }
            }

            if let Some((disk_bytes, _)) = disk_existing {
                let id = DeviceIdentity::from_pkcs8_der(&disk_bytes)?;
                let hex_key = encode_hex_bytes(id.pkcs8_der());
                let _ = try_keyring_store(role, &hex_key);
                return Ok(id);
            }

            let generated = DeviceIdentity::generate()?;
            write_regular_file_atomic(dir, &role_fname, generated.pkcs8_der(), 0o600, 0o700)?;
            let hex_key = encode_hex_bytes(generated.pkcs8_der());
            let _ = try_keyring_store(role, &hex_key);
            return Ok(generated);
        }

        if let Some((disk_bytes, _)) = disk_existing {
            return DeviceIdentity::from_pkcs8_der(&disk_bytes);
        }
        let generated = DeviceIdentity::generate()?;
        write_regular_file_atomic(dir, &role_fname, generated.pkcs8_der(), 0o600, 0o700)?;
        Ok(generated)
    }
}

fn encode_hex_bytes(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn decode_hex_bytes(hex: &str) -> Result<Vec<u8>, RemoteError> {
    let clean = hex.trim();
    if clean.len() % 2 != 0 || clean.is_empty() {
        return Err(RemoteError::Config("Invalid hex length".to_string()));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for i in 0..(clean.len() / 2) {
        let b = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16)
            .map_err(|_| RemoteError::Config("Invalid hex byte".to_string()))?;
        out.push(b);
    }
    Ok(out)
}

fn try_keyring_lookup(role: &str) -> Option<String> {
    let out = Command::new("secret-tool")
        .args([
            "lookup",
            "application",
            "org.banyux.DesktopRemote",
            "role",
            role,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let txt = String::from_utf8(out.stdout).ok()?;
    let trimmed = txt.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn try_keyring_store(role: &str, secret_hex: &str) -> bool {
    let Ok(mut child) = Command::new("secret-tool")
        .args([
            "store",
            "--label=BANYUX Desktop Remote Identity",
            "application",
            "org.banyux.DesktopRemote",
            "role",
            role,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(secret_hex.as_bytes());
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}
