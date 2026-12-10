// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::session::{handle_authenticated_session_with_leases, SessionControlHandle};
use remote_core::audit::SecurityAuditLog;
use remote_core::config::{ConfigStore, TrustedDeviceRecord};
use remote_core::error::RemoteError;
use remote_core::fs_safe::{ensure_current_process_not_root, sanitize_text};
use remote_core::identity::{extract_and_verify_cert_spki_hex, DeviceIdentity};
use remote_core::network::validate_bind_addrs;
use remote_core::pairing::{
    decode_hex_32, encode_hex_32, PairWireRequest, PairWireResponse, PairingManager, PairingTicket,
    PAIRING_EXPORTER_LABEL,
};
use remote_core::permissions::PermissionsMask;
use remote_core::protocol::{read_frame, write_frame, Channel, RawFrame};
use remote_core::transport::{build_mtls_server_config, TrustedPeerSet, ALPN_PAIR, ALPN_SESSION};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Notify, Semaphore};
use tokio_rustls::rustls::server::Acceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::server::TlsStream;
use tokio_rustls::LazyConfigAcceptor;

struct ActiveLeaseEntry {
    lease_id: u64,
    device_id: String,
    device_name: String,
    preempted: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

#[derive(Clone, Default)]
pub struct DesktopLeaseManager {
    next_id: Arc<AtomicU64>,
    active: Arc<Mutex<Option<ActiveLeaseEntry>>>,
}

pub struct DesktopLeaseGuard {
    lease_id: u64,
    preempted: Arc<AtomicBool>,
    notify: Arc<Notify>,
    active: Arc<Mutex<Option<ActiveLeaseEntry>>>,
}

impl DesktopLeaseGuard {
    pub fn is_preempted(&self) -> bool {
        self.preempted.load(Ordering::SeqCst)
    }

    pub fn preempt_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.notify)
    }
}

impl Drop for DesktopLeaseGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = self.active.lock() {
            if g.as_ref().map(|e| e.lease_id) == Some(self.lease_id) {
                *g = None;
            }
        }
    }
}

impl DesktopLeaseManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn acquire_or_preempt_same_device(
        &self,
        device_id: &str,
        device_name: &str,
    ) -> Result<DesktopLeaseGuard, RemoteError> {
        let mut g = self
            .active
            .lock()
            .map_err(|_| RemoteError::Io("DesktopLeaseManager lock poisoned".to_string()))?;

        if let Some(existing) = g.as_ref() {
            if existing.device_id != device_id {
                return Err(RemoteError::SessionBusy(format!(
                    "Desktop Mode is currently in use by '{}'",
                    existing.device_name
                )));
            }
            existing.preempted.store(true, Ordering::SeqCst);
            existing.notify.notify_waiters();
        }

        let lease_id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let preempted = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        *g = Some(ActiveLeaseEntry {
            lease_id,
            device_id: device_id.to_string(),
            device_name: device_name.to_string(),
            preempted: Arc::clone(&preempted),
            notify: Arc::clone(&notify),
        });

        Ok(DesktopLeaseGuard {
            lease_id,
            preempted,
            notify,
            active: Arc::clone(&self.active),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingPairApproval {
    pub client_device_id: String,
    pub client_spki_sha256: String,
    pub client_name: String,
    pub client_os: String,
    pub sas_6char: String,
    pub peer_addr: SocketAddr,
}

pub type PairingApproverFn =
    Arc<dyn Fn(&PendingPairApproval) -> Option<PermissionsMask> + Send + Sync>;

struct PendingIpcPairWaiter {
    info: PendingPairApproval,
    tx: oneshot::Sender<Option<PermissionsMask>>,
}

#[derive(Debug, Clone)]
pub struct HostStatusSnapshot {
    pub host_device_id: String,
    pub listen_addr: String,
    pub paired_devices: usize,
    pub active_sessions: usize,
}

struct SharedHostState {
    host_device_id: String,
    host_spki_hex: String,
    listen_addr: SocketAddr,
    trusted: TrustedPeerSet,
    store: Option<ConfigStore>,
    audit: Option<SecurityAuditLog>,
    pairing_mgr: Mutex<PairingManager>,
    approver: Mutex<Option<PairingApproverFn>>,
    pending_ipc_pairings: Mutex<HashMap<String, PendingIpcPairWaiter>>,
    desktop_dialog_fallback: AtomicBool,
    last_ipc_poll_ms: AtomicU64,
    live_sessions: Mutex<Vec<SessionControlHandle>>,
    desktop_leases: DesktopLeaseManager,
}

#[derive(Clone)]
pub struct HostController {
    shared: Arc<SharedHostState>,
}

impl HostController {
    pub fn issue_pairing_code(&self, ttl: Duration) -> PairingTicket {
        if let Ok(mut mgr) = self.shared.pairing_mgr.lock() {
            if let Ok(t) = mgr.issue_code(ttl) {
                return t;
            }
        }
        PairingTicket {
            code: "ERR0-0000".to_string(),
            ttl: Duration::ZERO,
        }
    }

    pub fn set_pairing_approver(&self, cb: PairingApproverFn) {
        if let Ok(mut g) = self.shared.approver.lock() {
            *g = Some(cb);
        }
    }

    pub fn enable_desktop_dialog_fallback(&self, enabled: bool) {
        self.shared
            .desktop_dialog_fallback
            .store(enabled, Ordering::Relaxed);
    }

    pub fn list_pending_pairings(&self) -> Vec<PendingPairApproval> {
        self.shared
            .last_ipc_poll_ms
            .store(now_epoch_ms(), Ordering::Relaxed);
        let Ok(g) = self.shared.pending_ipc_pairings.lock() else {
            return Vec::new();
        };
        g.values().map(|w| w.info.clone()).collect()
    }

    pub fn decide_pending_pairing(
        &self,
        client_device_id: &str,
        decision: Option<PermissionsMask>,
    ) -> Result<(), RemoteError> {
        let waiter = self
            .shared
            .pending_ipc_pairings
            .lock()
            .map_err(|_| RemoteError::Io("Pending pairing lock poisoned".to_string()))?
            .remove(client_device_id);
        let Some(w) = waiter else {
            return Err(RemoteError::NotFound(format!(
                "No pending pairing request for '{client_device_id}'"
            )));
        };
        let _ = w.tx.send(decision);
        Ok(())
    }

    pub fn revoke_device(&self, device_id: &str) -> Result<(), RemoteError> {
        if let Some(store) = &self.shared.store {
            if let Some(spki) = store.revoke_device(device_id)? {
                self.shared.trusted.remove_trusted(&spki);
            }
        }
        if let Ok(mut sessions) = self.shared.live_sessions.lock() {
            sessions.retain(|s| {
                if s.device_id == device_id {
                    s.revoke_now();
                    false
                } else {
                    !s.is_closed()
                }
            });
        }
        if let Some(audit) = &self.shared.audit {
            let _ = audit.record(
                "device_revoked",
                "local-control",
                Some(device_id),
                "Device revoked and active sessions terminated",
            );
        }
        Ok(())
    }

    pub fn update_permissions(
        &self,
        device_id: &str,
        mask: PermissionsMask,
    ) -> Result<(), RemoteError> {
        if let Some(store) = &self.shared.store {
            store.update_permissions(device_id, mask)?;
        }
        if let Ok(mut sessions) = self.shared.live_sessions.lock() {
            sessions.retain(|s| !s.is_closed());
            for s in sessions.iter() {
                if s.device_id == device_id {
                    s.set_permissions(mask);
                }
            }
        }
        if let Some(audit) = &self.shared.audit {
            let _ = audit.record(
                "permissions_updated",
                "local-control",
                Some(device_id),
                &format!("bits=0x{:02x}", mask.bits()),
            );
        }
        Ok(())
    }

    pub fn list_devices(&self) -> Vec<(TrustedDeviceRecord, PermissionsMask)> {
        self.shared
            .store
            .as_ref()
            .map(ConfigStore::list_devices)
            .unwrap_or_default()
    }

    pub fn status_snapshot(&self) -> HostStatusSnapshot {
        let active_sessions = if let Ok(mut g) = self.shared.live_sessions.lock() {
            g.retain(|s| !s.is_closed());
            g.len()
        } else {
            0
        };
        let paired_devices = self
            .shared
            .store
            .as_ref()
            .map(ConfigStore::active_paired_count)
            .unwrap_or(0);
        HostStatusSnapshot {
            host_device_id: self.shared.host_device_id.clone(),
            listen_addr: self.shared.listen_addr.to_string(),
            paired_devices,
            active_sessions,
        }
    }
}

pub struct HostServer {
    listener: TcpListener,
    local_addr: SocketAddr,
    session_tls_cfg: Arc<ServerConfig>,
    pair_tls_cfg: Option<Arc<ServerConfig>>,
    shared: Arc<SharedHostState>,
}

impl HostServer {
    pub async fn bind_loopback(
        host_identity: DeviceIdentity,
        trusted: TrustedPeerSet,
    ) -> Result<Self, RemoteError> {
        let addr = SocketAddr::from(([127, 0, 0, 1], 0));
        Self::bind_addr(addr, host_identity, trusted).await
    }

    pub async fn bind_validated(
        addr: SocketAddr,
        allow_all_interfaces: bool,
        host_identity: DeviceIdentity,
        trusted: TrustedPeerSet,
    ) -> Result<Self, RemoteError> {
        validate_bind_addrs(&[addr], allow_all_interfaces)?;
        Self::bind_addr(addr, host_identity, trusted).await
    }

    pub async fn bind_addr(
        addr: SocketAddr,
        host_identity: DeviceIdentity,
        trusted: TrustedPeerSet,
    ) -> Result<Self, RemoteError> {
        ensure_current_process_not_root()?;
        let session_tls_cfg = build_mtls_server_config(&host_identity, trusted.clone(), false)?;
        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        let shared = Arc::new(SharedHostState {
            host_device_id: host_identity.device_id().to_string(),
            host_spki_hex: host_identity.spki_sha256_hex().to_string(),
            listen_addr: local_addr,
            trusted,
            store: None,
            audit: None,
            pairing_mgr: Mutex::new(PairingManager::new()),
            approver: Mutex::new(None),
            pending_ipc_pairings: Mutex::new(HashMap::new()),
            desktop_dialog_fallback: AtomicBool::new(false),
            last_ipc_poll_ms: AtomicU64::new(0),
            live_sessions: Mutex::new(Vec::new()),
            desktop_leases: DesktopLeaseManager::new(),
        });
        Ok(Self {
            listener,
            local_addr,
            session_tls_cfg,
            pair_tls_cfg: None,
            shared,
        })
    }

    pub async fn bind_with_store(
        addr: SocketAddr,
        host_identity: DeviceIdentity,
        store: ConfigStore,
        audit: SecurityAuditLog,
    ) -> Result<Self, RemoteError> {
        ensure_current_process_not_root()?;
        validate_bind_addrs(&[addr], store.host_config().allow_all_interfaces)?;
        let trusted = TrustedPeerSet::new();
        store.sync_trusted_peer_set(&trusted);
        let session_tls_cfg = build_mtls_server_config(&host_identity, trusted.clone(), false)?;
        let pair_tls_cfg = Some(build_mtls_server_config(
            &host_identity,
            trusted.clone(),
            true,
        )?);
        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        let shared = Arc::new(SharedHostState {
            host_device_id: host_identity.device_id().to_string(),
            host_spki_hex: host_identity.spki_sha256_hex().to_string(),
            listen_addr: local_addr,
            trusted,
            store: Some(store),
            audit: Some(audit),
            pairing_mgr: Mutex::new(PairingManager::new()),
            approver: Mutex::new(None),
            pending_ipc_pairings: Mutex::new(HashMap::new()),
            desktop_dialog_fallback: AtomicBool::new(false),
            last_ipc_poll_ms: AtomicU64::new(0),
            live_sessions: Mutex::new(Vec::new()),
            desktop_leases: DesktopLeaseManager::new(),
        });
        Ok(Self {
            listener,
            local_addr,
            session_tls_cfg,
            pair_tls_cfg,
            shared,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn controller(&self) -> HostController {
        HostController {
            shared: Arc::clone(&self.shared),
        }
    }

    pub async fn serve(self) -> Result<(), RemoteError> {
        let handshake_sem = Arc::new(Semaphore::new(64));
        loop {
            let (tcp, peer_addr) = self.listener.accept().await?;
            let _ = tcp.set_nodelay(true);
            let Ok(permit) = Arc::clone(&handshake_sem).try_acquire_owned() else {
                continue;
            };
            let session_cfg = Arc::clone(&self.session_tls_cfg);
            let pair_cfg = self.pair_tls_cfg.clone();
            let shared = Arc::clone(&self.shared);
            tokio::spawn(async move {
                let hs_res = tokio::time::timeout(Duration::from_secs(5), async {
                    let lazy = LazyConfigAcceptor::new(Acceptor::default(), tcp);
                    let start = lazy.await?;
                    let wants_pair = start.client_hello().alpn().is_some_and(|mut it| {
                        it.any(|proto| proto == ALPN_PAIR)
                            && !start
                                .client_hello()
                                .alpn()
                                .is_some_and(|mut it2| it2.any(|p| p == ALPN_SESSION))
                    });
                    let chosen = match (wants_pair, pair_cfg) {
                        (true, Some(pcfg)) => pcfg,
                        _ => session_cfg,
                    };
                    start.into_stream(chosen).await
                })
                .await;
                drop(permit);

                let Ok(Ok(tls_stream)) = hs_res else {
                    if let Some(audit) = &shared.audit {
                        let _ = audit.record(
                            "tls_handshake_failed",
                            &peer_addr.to_string(),
                            None,
                            "TLS 1.3 handshake rejected or timed out",
                        );
                    }
                    return;
                };

                let alpn = tls_stream.get_ref().1.alpn_protocol().map(|b| b.to_vec());

                match alpn.as_deref() {
                    Some(ALPN_PAIR) => {
                        let _ = handle_pairing_connection(tls_stream, peer_addr, &shared).await;
                    }
                    Some(ALPN_SESSION) => {
                        let (_, conn) = tls_stream.get_ref();
                        let Some(peer_cert) = conn.peer_certificates().and_then(|c| c.first())
                        else {
                            return;
                        };
                        let Ok(peer_spki) = extract_and_verify_cert_spki_hex(peer_cert.as_ref())
                        else {
                            return;
                        };
                        if !shared.trusted.is_trusted(&peer_spki) {
                            if let Some(audit) = &shared.audit {
                                let _ = audit.record(
                                    "session_auth_rejected",
                                    &peer_addr.to_string(),
                                    None,
                                    "Untrusted or revoked client SPKI attempted ALPN_SESSION",
                                );
                            }
                            return;
                        }

                        let (client_device_id, client_name, init_perms) = if let Some(store) =
                            &shared.store
                        {
                            let Some((rec, mask)) = store.lookup_active_by_spki(&peer_spki) else {
                                return;
                            };
                            (rec.device_id, rec.name, mask)
                        } else {
                            (
                                format!("bdr-{}", &peer_spki[..16]),
                                "DirectPeer".to_string(),
                                PermissionsMask::SHELL,
                            )
                        };

                        let ctrl_handle = SessionControlHandle::new(
                            client_device_id.clone(),
                            Arc::new(AtomicU32::new(init_perms.bits())),
                            Arc::new(Notify::new()),
                        )
                        .with_device_name(client_name);

                        // Register into live_sessions BEFORE final re-check to eliminate revocation TOCTOU!
                        if let Ok(mut g) = shared.live_sessions.lock() {
                            g.retain(|s| !s.is_closed());
                            g.push(ctrl_handle.clone());
                        }
                        if !shared.trusted.is_trusted(&peer_spki) {
                            ctrl_handle.revoke_now();
                            ctrl_handle.mark_closed();
                            return;
                        }
                        if let Some(store) = &shared.store {
                            match store.lookup_active_by_spki(&peer_spki) {
                                Some((_, latest_mask)) => ctrl_handle.set_permissions(latest_mask),
                                None => {
                                    ctrl_handle.revoke_now();
                                    ctrl_handle.mark_closed();
                                    return;
                                }
                            }
                        }

                        if let Some(audit) = &shared.audit {
                            let _ = audit.record(
                                "session_connected",
                                &peer_addr.to_string(),
                                Some(&client_device_id),
                                "Authenticated TLS 1.3 mTLS session started",
                            );
                        }

                        let host_cfg = shared
                            .store
                            .as_ref()
                            .map(ConfigStore::host_config)
                            .unwrap_or_default();

                        let _ = handle_authenticated_session_with_leases(
                            tls_stream,
                            shared.host_device_id.clone(),
                            host_cfg,
                            ctrl_handle.clone(),
                            shared.desktop_leases.clone(),
                        )
                        .await;
                        ctrl_handle.mark_closed();
                    }
                    _ => {}
                }
            });
        }
    }
}

async fn handle_pairing_connection(
    mut tls_stream: TlsStream<TcpStream>,
    peer_addr: SocketAddr,
    shared: &Arc<SharedHostState>,
) -> Result<(), RemoteError> {
    let (client_spki_hex, exporter) = {
        let (_, conn) = tls_stream.get_ref();
        let Some(peer_cert) = conn.peer_certificates().and_then(|c| c.first()) else {
            return Err(RemoteError::AuthenticationFailed(
                "Missing client certificate".to_string(),
            ));
        };
        let spki = extract_and_verify_cert_spki_hex(peer_cert.as_ref())?;
        let mut exp = [0u8; 32];
        conn.export_keying_material(&mut exp, PAIRING_EXPORTER_LABEL, None)
            .map_err(|e| RemoteError::Tls(format!("TLS exporter failed: {e}")))?;
        (spki, exp)
    };
    let client_device_id = format!("bdr-{}", &client_spki_hex[..16]);

    let Some(frame) = tokio::time::timeout(Duration::from_secs(10), read_frame(&mut tls_stream))
        .await
        .map_err(|_| RemoteError::Io("Pairing request timed out".to_string()))??
    else {
        return Ok(());
    };
    if frame.channel != Channel::Control {
        return Err(RemoteError::ProtocolViolation(
            "Expected Control channel during pairing".to_string(),
        ));
    }
    let req: PairWireRequest = serde_json::from_slice(&frame.payload)?;
    let proof_bytes = match decode_hex_32(&req.proof_hmac_hex) {
        Ok(b) => b,
        Err(e) => {
            send_pair_response(
                &mut tls_stream,
                &PairWireResponse::Rejected {
                    code: "bad_proof".to_string(),
                    message: e.to_string(),
                },
            )
            .await?;
            return Ok(());
        }
    };

    let verify_res = {
        let mut mgr = shared
            .pairing_mgr
            .lock()
            .map_err(|_| RemoteError::Io("Pairing lock poisoned".to_string()))?;
        mgr.verify_and_consume_with_server_proof(
            peer_addr.ip(),
            &exporter,
            &shared.host_spki_hex,
            &client_spki_hex,
            &proof_bytes,
        )
    };

    let (sas_6char, srv_proof) = match verify_res {
        Ok(pair) => pair,
        Err(RemoteError::RateLimited(msg)) => {
            if let Some(audit) = &shared.audit {
                let _ = audit.record(
                    "rate_limited",
                    &peer_addr.to_string(),
                    Some(&client_device_id),
                    &msg,
                );
            }
            send_pair_response(
                &mut tls_stream,
                &PairWireResponse::Rejected {
                    code: "rate_limited".to_string(),
                    message: msg,
                },
            )
            .await?;
            return Ok(());
        }
        Err(err) => {
            if let Some(audit) = &shared.audit {
                let _ = audit.record(
                    "pairing_failed",
                    &peer_addr.to_string(),
                    Some(&client_device_id),
                    &err.to_string(),
                );
            }
            send_pair_response(
                &mut tls_stream,
                &PairWireResponse::Rejected {
                    code: "auth_failed".to_string(),
                    message: err.to_string(),
                },
            )
            .await?;
            return Ok(());
        }
    };

    let pending = PendingPairApproval {
        client_device_id: client_device_id.clone(),
        client_spki_sha256: client_spki_hex.clone(),
        client_name: sanitize_text(&req.client_name),
        client_os: sanitize_text(&req.client_os),
        sas_6char,
        peer_addr,
    };

    let approver_opt = shared.approver.lock().ok().and_then(|g| g.clone());
    let granted_opt = if let Some(cb) = approver_opt {
        let pending_cb = pending.clone();
        tokio::task::spawn_blocking(move || cb(&pending_cb))
            .await
            .ok()
            .flatten()
    } else {
        let (tx, mut rx) = oneshot::channel();
        if let Ok(mut map) = shared.pending_ipc_pairings.lock() {
            map.insert(
                client_device_id.clone(),
                PendingIpcPairWaiter {
                    info: pending.clone(),
                    tx,
                },
            );
        }

        let decision = match tokio::time::timeout(Duration::from_millis(1200), &mut rx).await {
            Ok(Ok(dec)) => dec,
            Ok(Err(_)) => None,
            Err(_) => {
                let gui_actively_polling = now_epoch_ms()
                    .saturating_sub(shared.last_ipc_poll_ms.load(Ordering::Relaxed))
                    <= 1600;
                let use_fallback = shared.desktop_dialog_fallback.load(Ordering::Relaxed)
                    && !gui_actively_polling
                    && (std::env::var_os("DISPLAY").is_some()
                        || std::env::var_os("WAYLAND_DISPLAY").is_some());

                if use_fallback {
                    let pending_fb = pending.clone();
                    let mut fb_handle = tokio::task::spawn_blocking(move || {
                        prompt_native_desktop_pairing_dialog(&pending_fb)
                    });
                    tokio::select! {
                        ipc_res = tokio::time::timeout(Duration::from_secs(23), &mut rx) => {
                            ipc_res.ok().and_then(Result::ok).flatten()
                        }
                        fb_res = &mut fb_handle => {
                            fb_res.ok().flatten()
                        }
                    }
                } else {
                    tokio::time::timeout(Duration::from_secs(23), &mut rx)
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .flatten()
                }
            }
        };

        if let Ok(mut map) = shared.pending_ipc_pairings.lock() {
            map.remove(&client_device_id);
        }
        decision
    };

    let Some(granted_mask) = granted_opt else {
        if let Some(audit) = &shared.audit {
            let _ = audit.record(
                "pairing_declined",
                &peer_addr.to_string(),
                Some(&client_device_id),
                "Host owner declined or timed out pairing request",
            );
        }
        send_pair_response(
            &mut tls_stream,
            &PairWireResponse::Rejected {
                code: "declined".to_string(),
                message: "Pairing declined by host owner".to_string(),
            },
        )
        .await?;
        return Ok(());
    };

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let host_name = if let Some(store) = &shared.store {
        store.upsert_paired_device(
            TrustedDeviceRecord {
                device_id: client_device_id.clone(),
                name: pending.client_name.clone(),
                spki_sha256: client_spki_hex.clone(),
                paired_at_unix: now_unix,
                revoked: false,
                last_addresses: vec![peer_addr.ip().to_string()],
            },
            granted_mask,
        )?;
        store.host_config().device_name
    } else {
        "BANYUX-Host".to_string()
    };

    shared.trusted.insert_trusted(client_spki_hex);
    if let Some(audit) = &shared.audit {
        let _ = audit.record(
            "pairing_approved",
            &peer_addr.to_string(),
            Some(&client_device_id),
            &format!(
                "Paired '{}' with permissions 0x{:02x}",
                pending.client_name,
                granted_mask.bits()
            ),
        );
    }

    send_pair_response(
        &mut tls_stream,
        &PairWireResponse::Accepted {
            host_device_id: shared.host_device_id.clone(),
            host_name,
            granted_permissions_bits: granted_mask.bits(),
            server_proof_hmac_hex: encode_hex_32(&srv_proof),
        },
    )
    .await?;
    Ok(())
}

async fn send_pair_response<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    resp: &PairWireResponse,
) -> Result<(), RemoteError> {
    let payload = serde_json::to_vec(resp)?;
    write_frame(
        writer,
        &RawFrame {
            channel: Channel::Control,
            msg_type: 0x02,
            stream_id: 0,
            payload,
        },
    )
    .await
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn default_approved_remote_permissions() -> PermissionsMask {
    PermissionsMask::SHELL
        | PermissionsMask::DESKTOP_VIEW
        | PermissionsMask::DESKTOP_INPUT
        | PermissionsMask::FILE_READ
        | PermissionsMask::FILE_WRITE
        | PermissionsMask::CLIPBOARD
}

fn prompt_native_desktop_pairing_dialog(pending: &PendingPairApproval) -> Option<PermissionsMask> {
    let prompt_text = format!(
        "Allow '{}' ({}) from {} to pair with BANYUX Desktop Remote?\n\nVerify 6-character SAS matches device: {}",
        pending.client_name, pending.client_os, pending.peer_addr, pending.sas_6char
    );

    if let Ok(st) = std::process::Command::new("zenity")
        .args([
            "--question",
            "--title=BANYUX Desktop Remote - Pairing Request",
            "--ok-label=Approve & Trust",
            "--cancel-label=Decline",
            "--timeout=22",
            "--no-markup",
        ])
        .arg(format!("--text={prompt_text}"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        return st.success().then(default_approved_remote_permissions);
    }

    if let Ok(st) = std::process::Command::new("kdialog")
        .args([
            "--title",
            "BANYUX Desktop Remote - Pairing Request",
            "--yes-label",
            "Approve & Trust",
            "--no-label",
            "Decline",
            "--yesno",
        ])
        .arg(&prompt_text)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        return st.success().then(default_approved_remote_permissions);
    }

    None
}
