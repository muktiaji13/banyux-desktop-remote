// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ED25519};
use sha2::{Digest, Sha256};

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
