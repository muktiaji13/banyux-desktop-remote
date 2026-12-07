// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_remote_host::server::HostServer;
use banyux_remote_jni::session_core::{AndroidSessionManager, RawVideoPacket};
use remote_backends::capture::DamageRect;
use remote_backends::codec::{create_encoder, CodecKind};
use remote_core::audit::SecurityAuditLog;
use remote_core::config::{ConfigStore, TrustedDeviceRecord};
use remote_core::error::RemoteError;
use remote_core::identity::{DeviceIdentity, IdentityStore};
use remote_core::permissions::PermissionsMask;
use remote_core::protocol::{read_frame, write_frame, Channel, ControlMessage, RawFrame};
use remote_core::transfer::{xfer_msg, DownloadMetaWire, OverwritePolicy};
use remote_core::transport::{build_mtls_server_config, TrustedPeerSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

fn dup_fd(fd: i32) -> i32 {
    let d = unsafe { libc::dup(fd) };
    assert!(d >= 0, "dup failed");
    d
}

fn hex_decode_test(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn test_ffi_pair_connect_shell_and_dirty_tiles_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let store_cfg = ConfigStore::open(tmp.path().join("cfg")).unwrap();
    let audit = SecurityAuditLog::open(tmp.path().join("logs/sec.log")).unwrap();
    let host_id = IdentityStore::load_or_create_file_only(&tmp.path().join("hid")).unwrap();

    let (addr, ticket_code, srv_guard) = rt.block_on(async {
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
        ctrl.set_pairing_approver(Arc::new(|_| Some(PermissionsMask::all())));
        let ticket = ctrl.issue_pairing_code(Duration::from_secs(60));
        let jh = tokio::spawn(async move { server.serve().await });
        (addr, ticket.code, jh)
    });

    // Generate identity & verify JSON backup helpers
    let id_json = AndroidSessionManager::generate_identity_json().unwrap();
    let parsed_id: serde_json::Value = serde_json::from_str(&id_json).unwrap();
    let pkcs8_hex = parsed_id["pkcs8_hex"].as_str().unwrap();
    let pkcs8_der = hex_decode_test(pkcs8_hex);

    let bdrkey = AndroidSessionManager::export_bdrkey_json(pkcs8_hex, "[]", "passphrase-aman")
        .expect("export bdrkey json");
    let imported_json =
        AndroidSessionManager::import_bdrkey_json(&bdrkey, "passphrase-aman").unwrap();
    assert!(imported_json.contains(parsed_id["device_id"].as_str().unwrap()));

    let mgr = AndroidSessionManager::global();
    let preview = mgr
        .pair_begin(&addr.to_string(), &pkcs8_der, "Android-Kos", &ticket_code)
        .expect("pair_begin");
    assert_eq!(preview.host_spki_sha256, host_id.spki_sha256_hex());
    assert_eq!(preview.sas_6char.len(), 6);

    let handle = mgr
        .connect_endpoints(
            &[addr.to_string()],
            &pkcs8_der,
            &preview.host_spki_sha256,
            1500,
        )
        .expect("connect_endpoints");
    assert_eq!(mgr.connected_endpoint(handle).unwrap(), addr.to_string());

    mgr.open_shell(handle, 80, 24).expect("open_shell");
    mgr.shell_resize(handle, 90, 28).expect("shell_resize");
    mgr.shell_write(handle, b"printf 'BDR_ANDROID_OK\\n'\n")
        .expect("shell_write");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_marker = false;
    while Instant::now() < deadline {
        let snap = mgr.shell_snapshot(handle, 0).expect("shell_snapshot");
        let text: String = snap
            .packed_cells
            .chunks_exact(4)
            .filter_map(|c| char::from_u32(c[0] as u32))
            .collect();
        if text.contains("BDR_ANDROID_OK") {
            saw_marker = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(saw_marker, "Expected BDR_ANDROID_OK in terminal VtScreen");

    // Verify per-session DirtyTiles compositor via composite_dirty_tiles_rgba
    let mut enc = create_encoder(CodecKind::DirtyTiles, 64, 64, 85).unwrap();
    let solid = vec![42u8; 64 * 64 * 4];
    let pkt = enc
        .encode_rgba(
            &solid,
            64,
            64,
            &[DamageRect {
                x: 0,
                y: 0,
                width: 64,
                height: 64,
            }],
            true,
        )
        .unwrap();
    let raw_pkt = RawVideoPacket {
        codec_id: 1,
        is_keyframe: true,
        width: 64,
        height: 64,
        wire_bytes: pkt.to_wire_bytes(),
    };
    let rgba = mgr
        .composite_dirty_tiles_rgba(handle, &raw_pkt, |_, _, _| Ok(Vec::new()))
        .expect("composite_dirty_tiles_rgba");
    assert_eq!(rgba.len(), 64 * 64 * 4);
    assert_eq!(&rgba[..4], &[42, 42, 42, 42]);

    mgr.disconnect(handle);
    srv_guard.abort();
}

#[test]
fn test_connect_endpoints_falls_back_on_colliding_ip_spki_mismatch() {
    let tmp = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let rogue_id = DeviceIdentity::generate().unwrap();
    let real_host_id = DeviceIdentity::generate().unwrap();
    let client_id = DeviceIdentity::generate().unwrap();

    let store_rogue = ConfigStore::open(tmp.path().join("rogue_cfg")).unwrap();
    let store_real = ConfigStore::open(tmp.path().join("real_cfg")).unwrap();
    store_real
        .upsert_paired_device(
            TrustedDeviceRecord {
                device_id: client_id.device_id().to_string(),
                name: "Phone".to_string(),
                spki_sha256: client_id.spki_sha256_hex().to_string(),
                paired_at_unix: 1_700_000_000,
                revoked: false,
                last_addresses: Vec::new(),
            },
            PermissionsMask::SHELL,
        )
        .unwrap();

    let audit_a = SecurityAuditLog::open(tmp.path().join("a.log")).unwrap();
    let audit_b = SecurityAuditLog::open(tmp.path().join("b.log")).unwrap();

    let (rogue_addr, real_addr, g1, g2) = rt.block_on(async {
        let s1 = HostServer::bind_with_store(
            ([127, 0, 0, 1], 0).into(),
            rogue_id,
            store_rogue,
            audit_a,
        )
        .await
        .unwrap();
        let a1 = s1.local_addr();
        let s2 = HostServer::bind_with_store(
            ([127, 0, 0, 1], 0).into(),
            real_host_id.clone(),
            store_real,
            audit_b,
        )
        .await
        .unwrap();
        let a2 = s2.local_addr();
        (
            a1,
            a2,
            tokio::spawn(async move { s1.serve().await }),
            tokio::spawn(async move { s2.serve().await }),
        )
    });

    let mgr = AndroidSessionManager::global();
    let endpoints = vec![
        "127.0.0.1:1".to_string(), // closed port (fast ECONNREFUSED)
        rogue_addr.to_string(),    // colliding LAN IP with WRONG host SPKI!
        real_addr.to_string(),     // Tailscale overlay IP with expected pinned SPKI!
    ];
    let handle = mgr
        .connect_endpoints(
            &endpoints,
            client_id.pkcs8_der(),
            real_host_id.spki_sha256_hex(),
            1200,
        )
        .expect("fallback across colliding SPKI to real pinned endpoint");
    assert_eq!(
        mgr.connected_endpoint(handle).unwrap(),
        real_addr.to_string()
    );

    mgr.disconnect(handle);
    g1.abort();
    g2.abort();
}

#[test]
fn test_ffi_upload_from_unseekable_pipe_fd_succeeds() {
    let tmp = tempfile::tempdir().unwrap();
    let recv_dir = tmp.path().join("recv");
    let scratch_dir = tmp.path().join("scratch");
    fs::create_dir_all(&recv_dir).unwrap();
    fs::create_dir_all(&scratch_dir).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let host_id = DeviceIdentity::generate().unwrap();
    let client_id = DeviceIdentity::generate().unwrap();
    let store = ConfigStore::open(tmp.path().join("cfg")).unwrap();
    let mut hcfg = store.host_config();
    hcfg.receive_dir = Some(recv_dir.clone());
    store.save_host_config(hcfg).unwrap();
    store
        .upsert_paired_device(
            TrustedDeviceRecord {
                device_id: client_id.device_id().to_string(),
                name: "Phone".to_string(),
                spki_sha256: client_id.spki_sha256_hex().to_string(),
                paired_at_unix: 1_700_000_000,
                revoked: false,
                last_addresses: Vec::new(),
            },
            PermissionsMask::FILE_WRITE,
        )
        .unwrap();
    let audit = SecurityAuditLog::open(tmp.path().join("sec.log")).unwrap();

    let (addr, srv_guard) = rt.block_on(async {
        let s =
            HostServer::bind_with_store(([127, 0, 0, 1], 0).into(), host_id.clone(), store, audit)
                .await
                .unwrap();
        let a = s.local_addr();
        (a, tokio::spawn(async move { s.serve().await }))
    });

    let mgr = AndroidSessionManager::global();
    let handle = mgr
        .connect_endpoints(
            &[addr.to_string()],
            client_id.pkcs8_der(),
            host_id.spki_sha256_hex(),
            1200,
        )
        .unwrap();

    // Create real unseekable POSIX pipe (lseek fails with ESPIPE)
    let mut fds = [0i32; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let read_fd = fds[0];
    let write_fd = fds[1];

    let payload: Vec<u8> = (0..(150 * 1024)).map(|i| ((i * 7 + 3) & 0xFF) as u8).collect();
    let payload_writer = payload.clone();
    let writer_thread = std::thread::spawn(move || {
        let mut wf = unsafe { std::fs::File::from_raw_fd(write_fd) };
        wf.write_all(&payload_writer).unwrap();
        // wf drops and closes write_fd
    });
    use std::os::fd::FromRawFd;

    let saved = mgr
        .upload_fd(
            handle,
            read_fd,
            "campus-notes.bin",
            OverwritePolicy::RenameUnique,
            &scratch_dir,
            None,
        )
        .expect("upload from unseekable pipe fd");
    writer_thread.join().unwrap();

    assert_eq!(saved, "campus-notes.bin");
    let on_disk = fs::read(recv_dir.join("campus-notes.bin")).unwrap();
    assert_eq!(on_disk, payload);

    mgr.disconnect(handle);
    srv_guard.abort();
}

#[test]
fn test_ffi_download_fd_truncates_on_corrupt_sha256() {
    let tmp = tempfile::tempdir().unwrap();
    let share_dir = tmp.path().join("share");
    let recv_dir = tmp.path().join("recv");
    fs::create_dir_all(&share_dir).unwrap();
    fs::create_dir_all(&recv_dir).unwrap();
    let expected_data = b"BANYUX verified download payload 1234567890".to_vec();
    fs::write(share_dir.join("report.txt"), &expected_data).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let host_id = DeviceIdentity::generate().unwrap();
    let client_id = DeviceIdentity::generate().unwrap();
    let store = ConfigStore::open(tmp.path().join("cfg")).unwrap();
    let mut hcfg = store.host_config();
    hcfg.receive_dir = Some(recv_dir);
    hcfg.allowed_share_dirs = vec![share_dir];
    store.save_host_config(hcfg).unwrap();
    store
        .upsert_paired_device(
            TrustedDeviceRecord {
                device_id: client_id.device_id().to_string(),
                name: "Phone".to_string(),
                spki_sha256: client_id.spki_sha256_hex().to_string(),
                paired_at_unix: 1_700_000_000,
                revoked: false,
                last_addresses: Vec::new(),
            },
            PermissionsMask::FILE_READ,
        )
        .unwrap();
    let audit = SecurityAuditLog::open(tmp.path().join("sec.log")).unwrap();

    let (real_addr, real_guard) = rt.block_on(async {
        let s =
            HostServer::bind_with_store(([127, 0, 0, 1], 0).into(), host_id.clone(), store, audit)
                .await
                .unwrap();
        let a = s.local_addr();
        (a, tokio::spawn(async move { s.serve().await }))
    });

    // 1. Happy path download_fd
    let mgr = AndroidSessionManager::global();
    let h_ok = mgr
        .connect_endpoints(
            &[real_addr.to_string()],
            client_id.pkcs8_der(),
            host_id.spki_sha256_hex(),
            1200,
        )
        .unwrap();
    let ok_path = tmp.path().join("out_ok.txt");
    let ok_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&ok_path)
        .unwrap();
    let written = mgr
        .download_fd(h_ok, "report.txt", dup_fd(ok_file.as_raw_fd()), None)
        .expect("happy download_fd");
    assert_eq!(written, expected_data.len() as u64);
    assert_eq!(fs::read(&ok_path).unwrap(), expected_data);
    mgr.disconnect(h_ok);
    real_guard.abort();

    // 2. Corrupt SHA-256 server: writes 64 KiB chunk then mismatches SHA-256 -> download_fd MUST ftruncate(fd, 0)!
    let corrupt_host_id = DeviceIdentity::generate().unwrap();
    let trusted = TrustedPeerSet::new();
    trusted.insert_trusted(client_id.spki_sha256_hex().to_string());
    let srv_cfg = build_mtls_server_config(&corrupt_host_id, trusted, false).unwrap();
    let acceptor = TlsAcceptor::from(srv_cfg);

    let corrupt_spki = corrupt_host_id.spki_sha256_hex().to_string();
    let hid = corrupt_host_id.device_id().to_string();
    let (corrupt_addr, corrupt_guard) = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let jh = tokio::spawn(async move {
            if let Ok((tcp, _)) = listener.accept().await {
                if let Ok(mut tls) = acceptor.accept(tcp).await {
                    let ready = RawFrame::control_json(&ControlMessage::SessionReady {
                        protocol_version: 1,
                        host_device_id: hid,
                        permissions_bits: PermissionsMask::FILE_READ.bits(),
                    })
                    .unwrap();
                    let _ = write_frame(&mut tls, &ready).await;
                    if let Ok(Some(req)) = read_frame(&mut tls).await {
                        let sid = req.stream_id;
                        let meta = serde_json::to_vec(&DownloadMetaWire {
                            filename: "bad.bin".to_string(),
                            total_bytes: 65_536,
                            sha256: "ff".repeat(32),
                        })
                        .unwrap();
                        let _ = write_frame(
                            &mut tls,
                            &RawFrame {
                                channel: Channel::FileTransfer,
                                msg_type: xfer_msg::DOWNLOAD_META,
                                stream_id: sid,
                                payload: meta,
                            },
                        )
                        .await;
                        let _ = write_frame(
                            &mut tls,
                            &RawFrame {
                                channel: Channel::FileTransfer,
                                msg_type: xfer_msg::CHUNK,
                                stream_id: sid,
                                payload: vec![0xAB; 65_536],
                            },
                        )
                        .await;
                        let _ = write_frame(
                            &mut tls,
                            &RawFrame {
                                channel: Channel::FileTransfer,
                                msg_type: xfer_msg::DOWNLOAD_EOF,
                                stream_id: sid,
                                payload: Vec::new(),
                            },
                        )
                        .await;
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            }
        });
        (addr, jh)
    });

    let h_bad = mgr
        .connect_endpoints(
            &[corrupt_addr.to_string()],
            client_id.pkcs8_der(),
            &corrupt_spki,
            1200,
        )
        .unwrap();

    let bad_path = tmp.path().join("out_corrupt.bin");
    let mut bad_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&bad_path)
        .unwrap();
    bad_file.write_all(&[0x99; 1024]).unwrap();
    bad_file.flush().unwrap();

    let err = mgr.download_fd(h_bad, "bad.bin", dup_fd(bad_file.as_raw_fd()), None);
    assert!(
        matches!(err, Err(RemoteError::ProtocolViolation(_))),
        "Expected SHA-256 ProtocolViolation, got {err:?}"
    );
    assert_eq!(
        fs::metadata(&bad_path).unwrap().len(),
        0,
        "download_fd MUST ftruncate(fd, 0) when SHA-256 verification fails"
    );

    mgr.disconnect(h_bad);
    corrupt_guard.abort();
}
