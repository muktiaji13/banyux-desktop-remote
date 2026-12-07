// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use crate::identity::{extract_and_verify_cert_spki_hex, DeviceIdentity};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName, Error as TlsError, ServerConfig,
    SignatureScheme,
};
use std::collections::HashSet;
use std::sync::{Arc, RwLock};
use subtle::ConstantTimeEq;

pub const ALPN_SESSION: &[u8] = b"banyux-remote/1";
pub const ALPN_PAIR: &[u8] = b"banyux-remote-pair/1";

#[allow(deprecated)]
fn ring_crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Clone, Debug, Default)]
pub struct TrustedPeerSet {
    inner: Arc<RwLock<HashSet<String>>>,
}

impl TrustedPeerSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_trusted(&self, spki_sha256_hex: String) {
        if let Ok(mut guard) = self.inner.write() {
            guard.insert(spki_sha256_hex.to_ascii_lowercase());
        }
    }

    pub fn remove_trusted(&self, spki_sha256_hex: &str) -> bool {
        if let Ok(mut guard) = self.inner.write() {
            guard.remove(&spki_sha256_hex.to_ascii_lowercase())
        } else {
            false
        }
    }

    pub fn is_trusted(&self, spki_sha256_hex: &str) -> bool {
        let needle = spki_sha256_hex.to_ascii_lowercase();
        if let Ok(guard) = self.inner.read() {
            guard
                .iter()
                .any(|cand| cand.as_bytes().ct_eq(needle.as_bytes()).into())
        } else {
            false
        }
    }
}

#[derive(Debug)]
struct TrustedClientCertVerifier {
    trusted: TrustedPeerSet,
    allow_unpaired_for_pairing: bool,
    supported_algs: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for TrustedClientCertVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, TlsError> {
        let spki_hex = extract_and_verify_cert_spki_hex(end_entity.as_ref())
            .map_err(|e| TlsError::General(e.to_string()))?;
        if !self.allow_unpaired_for_pairing && !self.trusted.is_trusted(&spki_hex) {
            return Err(TlsError::General(format!(
                "Client SPKI '{spki_hex}' is not a trusted paired device"
            )));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.supported_algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported_algs.supported_schemes()
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }
}

#[derive(Debug)]
struct PinnedServerCertVerifier {
    expected_spki_hex: Option<String>,
    supported_algs: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedServerCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let actual_hex = extract_and_verify_cert_spki_hex(end_entity.as_ref())
            .map_err(|e| TlsError::General(e.to_string()))?;
        if let Some(expected) = &self.expected_spki_hex {
            let exp_lc = expected.to_ascii_lowercase();
            let matches: bool = actual_hex.as_bytes().ct_eq(exp_lc.as_bytes()).into();
            if !matches {
                return Err(TlsError::General(format!(
                    "Host SPKI fingerprint mismatch (expected {exp_lc}, got {actual_hex})"
                )));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Err(TlsError::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.supported_algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported_algs.supported_schemes()
    }
}

pub fn build_mtls_server_config(
    host_identity: &DeviceIdentity,
    trusted: TrustedPeerSet,
    allow_pairing_alpn: bool,
) -> Result<Arc<ServerConfig>, RemoteError> {
    let provider = ring_crypto_provider();
    let verifier = Arc::new(TrustedClientCertVerifier {
        trusted,
        allow_unpaired_for_pairing: allow_pairing_alpn,
        supported_algs: provider.signature_verification_algorithms,
    });

    let cert = CertificateDer::from(host_identity.cert_der().to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(host_identity.pkcs8_der().to_vec()));

    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| RemoteError::Tls(format!("TLS 1.3 version setup failed: {e}")))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert], key)
        .map_err(|e| RemoteError::Tls(format!("Server cert load failed: {e}")))?;

    if allow_pairing_alpn {
        cfg.alpn_protocols = vec![ALPN_SESSION.to_vec(), ALPN_PAIR.to_vec()];
    } else {
        cfg.alpn_protocols = vec![ALPN_SESSION.to_vec()];
    }

    Ok(Arc::new(cfg))
}

pub fn build_pinned_client_config(
    client_identity: &DeviceIdentity,
    expected_host_spki_hex: Option<&str>,
    alpn: &[u8],
) -> Result<Arc<ClientConfig>, RemoteError> {
    let provider = ring_crypto_provider();
    let verifier = Arc::new(PinnedServerCertVerifier {
        expected_spki_hex: expected_host_spki_hex.map(|s| s.to_string()),
        supported_algs: provider.signature_verification_algorithms,
    });

    let cert = CertificateDer::from(client_identity.cert_der().to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        client_identity.pkcs8_der().to_vec(),
    ));

    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| RemoteError::Tls(format!("TLS 1.3 client setup failed: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![cert], key)
        .map_err(|e| RemoteError::Tls(format!("Client cert setup failed: {e}")))?;

    cfg.alpn_protocols = vec![alpn.to_vec()];
    Ok(Arc::new(cfg))
}
