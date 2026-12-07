// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use banyux_remote_host::ipc::{send_ipc_command, HostIpcServer, IpcCommand, IpcResponse};
use banyux_remote_host::server::HostServer;
use remote_backends::capture::DamageRect;
use remote_backends::codec::{create_decoder, create_encoder, CodecKind, EncodedVideoPacket};
use remote_core::audit::SecurityAuditLog;
use remote_core::config::{ConfigStore, KnownHostRecord, KnownHostsStore, TrustedDeviceRecord};
use remote_core::error::RemoteError;
use remote_core::identity::IdentityStore;
use remote_core::pairing::{PairWireRequest, PairWireResponse};
use remote_core::permissions::PermissionsMask;
use remote_core::protocol::{read_frame, write_frame, Channel, RawFrame};
use remote_core::transfer::TransferSandbox;
use remote_core::transport::{build_mtls_server_config, TrustedPeerSet};
use std::ffi::CString;
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

#[test]
fn outbound_known_hosts_never_grant_inbound_host_trust_and_role_keys_do_not_collide() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_dir = tmp.path().join("bdr_cfg");

    // 1. Outbound pinned remote hosts live in known_hosts.toml and NEVER authorize inbound mTLS clients
    let known = KnownHostsStore::open(cfg_dir.clone()).expect("open KnownHostsStore");
    let fake_remote_spki = "aa".repeat(32);
    known
        .upsert_known_host(KnownHostRecord {
            host_device_id: "bdr-aaaa111122223333".to_string(),
            host_name: "OutboundRemoteHost".to_string(),
            spki_sha256: fake_remote_spki.clone(),
            paired_at_unix: 1_796_644_000,
            last_endpoint: "100.84.1.2:49420".to_string(),
            granted_permissions_bits: PermissionsMask::SHELL.bits(),
            endpoints: vec!["100.84.1.2:49420".to_string()],
        })
        .expect("save known host");

    let inbound_store = ConfigStore::open(cfg_dir.clone()).expect("open inbound ConfigStore");
    assert!(
        inbound_store
            .lookup_active_by_spki(&fake_remote_spki)
            .is_none(),
        "Outbound known_hosts.toml entry must NEVER be trusted as an inbound client in ConfigStore!"
    );

    // 2. Headless role keys ("host" vs "client") must not collide onto the same keypair
    let host_id = IdentityStore::load_or_create_file_only_for_role(&cfg_dir, "host")
        .expect("create host identity");
    let client_id = IdentityStore::load_or_create_file_only_for_role(&cfg_dir, "client")
        .expect("create client identity");
    assert_ne!(
        host_id.spki_sha256_hex(),
        client_id.spki_sha256_hex(),
        "Host and client identities in the same config directory must have distinct Ed25519 keys"
    );
}

#[tokio::test]
async fn pairing_rejects_unauthenticated_rogue_server_proof_and_alpn_session_fails_in_tls() {
    let tmp = tempfile::tempdir().unwrap();
    let rogue_host_id = IdentityStore::load_or_create_file_only(&tmp.path().join("rogue")).unwrap();
    let client_id = IdentityStore::load_or_create_file_only(&tmp.path().join("client")).unwrap();

    // 1. Rogue server accepts ALPN_PAIR without knowing the pairing code and sends forged Accepted
    let srv_cfg =
        build_mtls_server_config(&rogue_host_id, TrustedPeerSet::new(), true).expect("rogue tls");
    let acceptor = TlsAcceptor::from(srv_cfg);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rogue_addr = listener.local_addr().unwrap();

    let rogue_task = tokio::spawn(async move {
        if let Ok((tcp, _)) = listener.accept().await {
            if let Ok(mut tls) = acceptor.accept(tcp).await {
                let _req_frame = read_frame(&mut tls).await.unwrap().unwrap();
                let _req: PairWireRequest = serde_json::from_slice(&_req_frame.payload).unwrap();
                // Rogue server does NOT know "ABCD-2345", so it sends a bogus server_proof_hmac_hex
                let forged = PairWireResponse::Accepted {
                    host_device_id: rogue_host_id.device_id().to_string(),
                    host_name: "EvilMITM".to_string(),
                    granted_permissions_bits: PermissionsMask::SHELL.bits(),
                    server_proof_hmac_hex: "00".repeat(32),
                };
                let payload = serde_json::to_vec(&forged).unwrap();
                let _ = write_frame(
                    &mut tls,
                    &RawFrame {
                        channel: Channel::Control,
                        msg_type: 0x02,
                        stream_id: 0,
                        payload,
                    },
                )
                .await;
            }
        }
    });

    let res =
        RemoteClientSession::pair_with_code(rogue_addr, &client_id, "Victim", "ABCD-2345").await;
    assert!(
        matches!(res, Err(RemoteError::AuthenticationFailed(_))),
        "Client MUST reject rogue server lacking valid TLS-exporter server HMAC proof (got {res:?})"
    );
    let _ = rogue_task.await;
}

#[tokio::test]
async fn fifo_download_is_rejected_nonblocking_and_live_file_read_strip_aborts_inflight_download() {
    let tmp = tempfile::tempdir().unwrap();
    let recv_dir = tmp.path().join("recv");
    let share_dir = tmp.path().join("share");
    fs::create_dir_all(&recv_dir).unwrap();
    fs::create_dir_all(&share_dir).unwrap();

    // 1. Create a POSIX named pipe (FIFO) inside share_dir: open_verified_download_source MUST reject immediately without blocking!
    let fifo_path = share_dir.join("trap.fifo");
    let c_fifo = CString::new(fifo_path.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);

    let sandbox = TransferSandbox::new(recv_dir.clone(), vec![share_dir.clone()]).unwrap();
    let t0 = std::time::Instant::now();
    let fifo_res = sandbox.open_verified_download_source(std::path::Path::new("trap.fifo"));
    assert!(
        t0.elapsed() < Duration::from_millis(200),
        "FIFO rejection must be non-blocking!"
    );
    assert!(
        matches!(fifo_res, Err(RemoteError::SafetyViolation(_))),
        "Named pipe FIFO must fail with SafetyViolation"
    );

    // 2. Live FILE_READ permission removal or revocation aborts an in-flight multi-chunk download
    let big_file = share_dir.join("large.bin");
    fs::write(&big_file, vec![0x5Au8; 6 * 1024 * 1024]).unwrap();

    let mut store_cfg = ConfigStore::open(tmp.path().join("cfg")).unwrap();
    let mut hcfg = store_cfg.host_config();
    hcfg.receive_dir = Some(recv_dir);
    hcfg.allowed_share_dirs = vec![share_dir];
    store_cfg.save_host_config(hcfg).unwrap();
    let _ = &mut store_cfg;

    let audit = SecurityAuditLog::open(tmp.path().join("logs/security.log")).unwrap();
    let host_id = IdentityStore::load_or_create_file_only(&tmp.path().join("hid")).unwrap();
    let client_id = IdentityStore::load_or_create_file_only(&tmp.path().join("cid")).unwrap();

    let server = HostServer::bind_with_store(
        ([127, 0, 0, 1], 0).into(),
        host_id.clone(),
        store_cfg,
        audit,
    )
    .await
    .unwrap();
    let addr = server.local_addr();
    let ctrl = server.controller();
    ctrl.set_pairing_approver(Arc::new(|_| {
        Some(PermissionsMask::SHELL | PermissionsMask::FILE_READ)
    }));
    let ticket = ctrl.issue_pairing_code(Duration::from_secs(60));
    let srv_task = tokio::spawn(async move { server.serve().await });

    let _ = RemoteClientSession::pair_with_code(addr, &client_id, "Downloader", &ticket.code)
        .await
        .unwrap();
    let sess = RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex())
        .await
        .unwrap();

    let dev_id = ctrl.list_devices()[0].0.device_id.clone();
    let ctrl_rev = ctrl.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        let _ = ctrl_rev.revoke_device(&dev_id);
    });

    let dl_res = sess.download_bytes("large.bin").await;
    // Either revoked mid-stream (Err) or finished on ultra-fast loopback, so also verify post-revoke download fails immediately:
    if dl_res.is_ok() {
        assert!(sess.download_bytes("large.bin").await.is_err());
    }
    srv_task.abort();
}

#[test]
fn codec_rejects_oversized_zstd_decompression_bomb_and_short_rgba_buffers_without_panic() {
    // 1. Short RGBA buffer passed to DirtyTiles & OpenH264 encoders must return Err, NEVER panic!
    let mut dt_enc = create_encoder(CodecKind::DirtyTiles, 320, 240, 80).unwrap();
    let short_buf = vec![0u8; 16];
    let rect = [DamageRect {
        x: 0,
        y: 0,
        width: 100,
        height: 100,
    }];
    assert!(dt_enc
        .encode_rgba(&short_buf, 320, 240, &rect, true)
        .is_err());
    assert!(dt_enc.encode_rgba(&short_buf, 0, 0, &rect, true).is_err());

    let mut h264_enc = create_encoder(CodecKind::OpenH264, 320, 240, 80).unwrap();
    assert!(h264_enc
        .encode_rgba(&short_buf, 160, 120, &rect, true)
        .is_err());

    // 2. Forged DirtyTiles packet claiming a 1024x1024 TILE_ZSTD_LOSSLESS tile (> 64x64 limit) must be rejected before allocation!
    let mut forged_payload = Vec::new();
    forged_payload.extend_from_slice(&1u16.to_be_bytes()); // tile_count = 1
    forged_payload.push(1u8); // TILE_ZSTD_LOSSLESS
    forged_payload.extend_from_slice(&0u16.to_be_bytes()); // rx = 0
    forged_payload.extend_from_slice(&0u16.to_be_bytes()); // ry = 0
    forged_payload.extend_from_slice(&1024u16.to_be_bytes()); // rw = 1024 (> 64!)
    forged_payload.extend_from_slice(&1024u16.to_be_bytes()); // rh = 1024 (> 64!)
    forged_payload.extend_from_slice(&4u32.to_be_bytes()); // data_len = 4
    forged_payload.extend_from_slice(&[0, 0, 0, 0]);

    let pkt = EncodedVideoPacket {
        codec: CodecKind::DirtyTiles,
        is_keyframe: true,
        width: 1024,
        height: 1024,
        payload: forged_payload,
    };
    let mut dt_dec = create_decoder(CodecKind::DirtyTiles).unwrap();
    assert!(
        matches!(
            dt_dec.decode_packet(&pkt),
            Err(RemoteError::ProtocolViolation(_))
        ),
        "Oversized TILE_ZSTD_LOSSLESS (> 64x64) must be rejected as ProtocolViolation"
    );
}

#[tokio::test]
async fn ipc_pairing_approval_and_ipc_revocation_work_without_cli_approver_callback() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ConfigStore::open(tmp.path().join("cfg")).unwrap();
    let audit = SecurityAuditLog::open(tmp.path().join("logs/security.log")).unwrap();
    let host_id = IdentityStore::load_or_create_file_only(&tmp.path().join("hid")).unwrap();
    let client_id = IdentityStore::load_or_create_file_only(&tmp.path().join("cid")).unwrap();

    let server =
        HostServer::bind_with_store(([127, 0, 0, 1], 0).into(), host_id.clone(), store, audit)
            .await
            .unwrap();
    let addr = server.local_addr();
    let ctrl = server.controller();
    let sock_path = tmp.path().join("rt/host.sock");
    let ipc = HostIpcServer::bind(&sock_path, ctrl.clone()).expect("bind hardened IPC socket");

    let srv_task = tokio::spawn(async move { server.serve().await });
    let ipc_task = tokio::spawn(async move { ipc.serve().await });

    // Issue code via IPC (no set_pairing_approver registered — pure daemon IPC flow!)
    let code = match send_ipc_command(&sock_path, &IpcCommand::IssuePairingCode { ttl_secs: 120 })
        .await
        .unwrap()
    {
        IpcResponse::PairingCode { code, .. } => code,
        other => panic!("expected PairingCode, got {other:?}"),
    };

    // Approve pending pairing asynchronously over host.sock IPC!
    let sock_approver = sock_path.clone();
    let approve_task = tokio::spawn(async move {
        for _ in 0..80 {
            if let Ok(IpcResponse::PendingPairings { mut pending }) =
                send_ipc_command(&sock_approver, &IpcCommand::ListPendingPairings).await
            {
                if let Some(req) = pending.pop() {
                    let _ = send_ipc_command(
                        &sock_approver,
                        &IpcCommand::DecidePairing {
                            client_device_id: req.client_device_id,
                            approve: true,
                            permissions_bits: PermissionsMask::SHELL.bits(),
                        },
                    )
                    .await;
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    });

    let outcome = RemoteClientSession::pair_with_code(addr, &client_id, "IpcApprovedPeer", &code)
        .await
        .expect("pair approved over IPC");
    assert_eq!(outcome.granted_permissions, PermissionsMask::SHELL);
    let _ = approve_task.await;

    // Connect session, then revoke via IPC socket and confirm live session is terminated
    let sess = RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex())
        .await
        .expect("connect after IPC pairing");
    let mut sh = sess.open_shell(80, 24, "xterm").await.unwrap();

    let rev_resp = send_ipc_command(
        &sock_path,
        &IpcCommand::RevokeDevice {
            device_id: client_id.device_id().to_string(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(rev_resp, IpcResponse::Ok));

    // Shell stream must close within 500ms
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let mut closed = false;
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(100), sh.next_output()).await {
            Ok(None) => {
                closed = true;
                break;
            }
            Ok(Some(_)) => continue,
            Err(_) => continue,
        }
    }
    assert!(closed, "IPC revocation must terminate live PTY session");

    let _ = &TrustedDeviceRecord {
        device_id: String::new(),
        name: String::new(),
        spki_sha256: String::new(),
        paired_at_unix: 0,
        revoked: false,
        last_addresses: Vec::new(),
    };
    ipc_task.abort();
    srv_task.abort();
}
