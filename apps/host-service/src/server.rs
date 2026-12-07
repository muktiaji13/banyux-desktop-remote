// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::session::handle_authenticated_session;
use remote_core::error::RemoteError;
use remote_core::fs_safe::ensure_current_process_not_root;
use remote_core::identity::{extract_and_verify_cert_spki_hex, DeviceIdentity};
use remote_core::transport::{build_mtls_server_config, TrustedPeerSet, ALPN_SESSION};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

pub struct HostServer {
    listener: TcpListener,
    local_addr: SocketAddr,
    host_device_id: String,
    acceptor: TlsAcceptor,
    trusted: TrustedPeerSet,
}

impl HostServer {
    pub async fn bind_loopback(
        host_identity: DeviceIdentity,
        trusted: TrustedPeerSet,
    ) -> Result<Self, RemoteError> {
        let addr = SocketAddr::from(([127, 0, 0, 1], 0));
        Self::bind_addr(addr, host_identity, trusted).await
    }

    pub async fn bind_addr(
        addr: SocketAddr,
        host_identity: DeviceIdentity,
        trusted: TrustedPeerSet,
    ) -> Result<Self, RemoteError> {
        ensure_current_process_not_root()?;
        let server_cfg = build_mtls_server_config(&host_identity, trusted.clone(), false)?;
        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        let acceptor = TlsAcceptor::from(server_cfg);
        Ok(Self {
            listener,
            local_addr,
            host_device_id: host_identity.device_id().to_string(),
            acceptor,
            trusted,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub async fn serve(self) -> Result<(), RemoteError> {
        loop {
            let (tcp, _peer_addr) = self.listener.accept().await?;
            let _ = tcp.set_nodelay(true);
            let acceptor = self.acceptor.clone();
            let trusted = self.trusted.clone();
            let host_dev_id = self.host_device_id.clone();
            tokio::spawn(async move {
                let Ok(tls_stream) = acceptor.accept(tcp).await else {
                    return;
                };
                let (_, conn) = tls_stream.get_ref();
                if conn.alpn_protocol() != Some(ALPN_SESSION) {
                    return;
                }
                let Some(peer_cert) = conn.peer_certificates().and_then(|c| c.first()) else {
                    return;
                };
                let Ok(peer_spki) = extract_and_verify_cert_spki_hex(peer_cert.as_ref()) else {
                    return;
                };
                if !trusted.is_trusted(&peer_spki) {
                    return;
                }
                let _ = handle_authenticated_session(tls_stream, host_dev_id, peer_spki).await;
            });
        }
    }
}
