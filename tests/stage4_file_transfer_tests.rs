// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use banyux_remote_host::server::HostServer;
use remote_core::audit::SecurityAuditLog;
use remote_core::config::ConfigStore;
use remote_core::error::RemoteError;
use remote_core::identity::IdentityStore;
use remote_core::permissions::PermissionsMask;
use remote_core::transfer::{OverwritePolicy, TransferSandbox, FILE_CHUNK_SIZE};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn rejects_path_traversal_symlinks_and_sensitive_dotdirs() {
    assert_eq!(FILE_CHUNK_SIZE, 64 * 1024);
    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_home = tmp.path().join("home");
    let recv_dir = fake_home.join("Downloads/BanyuxRemote");
    fs::create_dir_all(&recv_dir).unwrap();

    for sensitive_rel in [
        ".ssh/id_ed25519",
        ".gnupg/secring.gpg",
        ".config/banyux-desktop-remote/identity.key",
        ".local/share/keyrings/login.keyring",
    ] {
        let p = fake_home.join(sensitive_rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"TOP_SECRET").unwrap();
    }

    let outside = tmp.path().join("outside_secret.txt");
    fs::write(&outside, b"OUTSIDE").unwrap();
    symlink(&outside, fake_home.join("escape_link.txt")).unwrap();

    let sandbox =
        TransferSandbox::new(recv_dir.clone(), vec![fake_home.clone()]).expect("create sandbox");

    // 1. Upload traversal, absolute paths, and subdirectories rejected
    for bad_upload in ["../evil.sh", "/etc/passwd", "sub/nested.bin", ".hidden_rc"] {
        let res = sandbox.begin_upload(
            1,
            bad_upload,
            10,
            "0000000000000000000000000000000000000000000000000000000000000000",
            OverwritePolicy::RejectIfExists,
        );
        assert!(
            matches!(res, Err(RemoteError::SafetyViolation(_))),
            "Expected SafetyViolation for upload '{bad_upload}'"
        );
    }

    // 2. Download traversal, symlink escape, and sensitive dotdirs rejected
    for bad_download in [
        "../outside_secret.txt",
        "escape_link.txt",
        ".ssh/id_ed25519",
        ".gnupg/secring.gpg",
        ".config/banyux-desktop-remote/identity.key",
        ".local/share/keyrings/login.keyring",
    ] {
        let res = sandbox.open_verified_download_source(Path::new(bad_download));
        assert!(
            matches!(res, Err(RemoteError::SafetyViolation(_))),
            "Expected SafetyViolation for download '{bad_download}', got {res:?}"
        );
    }
}

#[test]
fn mid_transfer_cancel_unlinks_partial_temp_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let recv_dir = tmp.path().join("incoming");
    let sandbox = TransferSandbox::new(recv_dir.clone(), Vec::new()).unwrap();

    let mut sink = sandbox
        .begin_upload(
            42,
            "big_archive.tar",
            200_000,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            OverwritePolicy::RejectIfExists,
        )
        .expect("begin upload");
    sink.write_chunk(&vec![0xAB; FILE_CHUNK_SIZE])
        .expect("chunk 1");
    sink.write_chunk(&vec![0xCD; FILE_CHUNK_SIZE])
        .expect("chunk 2");
    drop(sink); // Dropping unfinished upload without finalize MUST unlink .part file!

    let entries: Vec<_> = fs::read_dir(&recv_dir).unwrap().collect();
    assert!(
        entries.is_empty(),
        "Aborted upload must leave zero .part temp files in receive_dir, found {entries:?}"
    );
}

#[tokio::test]
async fn chunked_upload_and_download_verify_sha256_and_enforce_overwrite_and_permissions() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let incoming_dir = tmp.path().join("incoming");
    let shared_dir = tmp.path().join("shared");
    fs::create_dir_all(&incoming_dir).unwrap();
    fs::create_dir_all(&shared_dir).unwrap();

    let store = ConfigStore::open(tmp.path().join("cfg")).unwrap();
    let mut cfg = store.host_config();
    cfg.receive_dir = Some(incoming_dir.clone());
    cfg.allowed_share_dirs = vec![shared_dir.clone()];
    store.save_host_config(cfg).unwrap();

    let audit = SecurityAuditLog::open(tmp.path().join("logs/security.log")).unwrap();
    let host_id = IdentityStore::load_or_create_file_only(&tmp.path().join("hid")).unwrap();
    let client_id = IdentityStore::load_or_create_file_only(&tmp.path().join("cid")).unwrap();

    let server =
        HostServer::bind_with_store(([127, 0, 0, 1], 0).into(), host_id.clone(), store, audit)
            .await
            .unwrap();
    let addr = server.local_addr();
    let ctrl = server.controller();
    ctrl.set_pairing_approver(Arc::new(|_| {
        Some(PermissionsMask::FILE_READ | PermissionsMask::FILE_WRITE)
    }));
    let ticket = ctrl.issue_pairing_code(Duration::from_secs(180));
    let srv_task = tokio::spawn(async move { server.serve().await });

    let _ = RemoteClientSession::pair_with_code(addr, &client_id, "TransferClient", &ticket.code)
        .await
        .unwrap();
    let sess = RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex())
        .await
        .unwrap();

    // 1. Upload 300 KiB payload (5 x 64 KiB chunks) and verify bit-for-bit arrival
    let payload: Vec<u8> = (0..(300 * 1024))
        .map(|i| ((i * 31 + 7) & 0xFF) as u8)
        .collect();
    let saved_name = sess
        .upload_bytes("report.bin", &payload, OverwritePolicy::RejectIfExists)
        .await
        .expect("300 KiB multi-chunk upload");
    assert_eq!(saved_name, "report.bin");
    assert_eq!(fs::read(incoming_dir.join("report.bin")).unwrap(), payload);

    // 2. RejectIfExists refuses silent overwrite
    let clash = sess
        .upload_bytes("report.bin", b"short", OverwritePolicy::RejectIfExists)
        .await;
    assert!(
        clash.is_err(),
        "RejectIfExists must prevent silent file overwrite"
    );
    assert_eq!(fs::read(incoming_dir.join("report.bin")).unwrap(), payload);

    // 3. RenameUnique writes 'report (1).bin' without clobbering 'report.bin'
    let renamed = sess
        .upload_bytes(
            "report.bin",
            b"second-version",
            OverwritePolicy::RenameUnique,
        )
        .await
        .expect("RenameUnique upload");
    assert_eq!(renamed, "report (1).bin");
    assert_eq!(
        fs::read(incoming_dir.join("report (1).bin")).unwrap(),
        b"second-version"
    );

    // 4. Download 210 KiB file from allowed_share_dirs with end-to-end SHA-256 verification
    let dl_src: Vec<u8> = (0..(210 * 1024))
        .map(|i| ((i * 17 + 3) & 0xFF) as u8)
        .collect();
    fs::write(shared_dir.join("dataset.dat"), &dl_src).unwrap();
    let downloaded = sess
        .download_bytes("dataset.dat")
        .await
        .expect("210 KiB multi-chunk download");
    assert_eq!(downloaded, dl_src);

    // 5. Revoke FILE_WRITE live -> next upload fails with PermissionDenied
    ctrl.update_permissions(client_id.device_id(), PermissionsMask::FILE_READ)
        .unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let denied = sess
        .upload_bytes("blocked.bin", b"nope", OverwritePolicy::RejectIfExists)
        .await;
    assert!(
        matches!(denied, Err(RemoteError::PermissionDenied(_))),
        "Expected PermissionDenied after revoking FILE_WRITE, got {denied:?}"
    );

    sess.close().await;
    srv_task.abort();
}

#[test]
fn default_for_user_scopes_read_roots_to_receive_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let recv = tmp.path().join("Downloads/BanyuxRemote");
    let outside = tmp.path().join("private.txt");
    fs::create_dir_all(&recv).unwrap();
    fs::write(&outside, b"top_secret").unwrap();
    fs::write(recv.join("shared.txt"), b"ok").unwrap();

    let sb = TransferSandbox::default_for_user(Some(recv), Vec::new()).expect("default sandbox");
    assert!(sb
        .open_verified_download_source(Path::new("shared.txt"))
        .is_ok());
    assert!(
        sb.open_verified_download_source(&outside).is_err(),
        "default_for_user must not allow reading files outside receive_dir"
    );
}
