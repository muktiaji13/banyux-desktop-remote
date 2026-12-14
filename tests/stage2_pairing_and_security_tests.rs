// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use banyux_remote_host::ipc::{send_ipc_command, HostIpcServer, IpcCommand, IpcResponse};
use banyux_remote_host::server::HostServer;
use remote_core::audit::SecurityAuditLog;
use remote_core::config::ConfigStore;
use remote_core::error::RemoteError;
use remote_core::identity::IdentityStore;
use remote_core::pairing::{compute_pairing_hmac, derive_sas_6char, verify_pairing_hmac};
use remote_core::permissions::PermissionsMask;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[test]
fn mitm_relayed_pairing_proof_across_different_tls_exporter_is_rejected() {
    let exporter_a = [0x11u8; 32];
    let exporter_b = [0x22u8; 32];
    let host_spki = "aaaa1111bbbb2222cccc3333dddd4444eeee5555ffff66667777888899990000";
    let client_spki = "1111222233334444555566667777888899990000aaaabbbbccccddddeeeeffff";
    let code = "K7M9-P4X2";

    let proof_a = compute_pairing_hmac(code, &exporter_a, host_spki, client_spki);
    assert!(verify_pairing_hmac(
        code,
        &exporter_a,
        host_spki,
        client_spki,
        &proof_a
    ));
    // MITM relays valid code proof onto a separate TLS 1.3 handshake (exporter_b != exporter_a)
    assert!(
        !verify_pairing_hmac(code, &exporter_b, host_spki, client_spki, &proof_a),
        "Relayed pairing proof across distinct TLS exporter must fail"
    );
    assert_ne!(derive_sas_6char(&exporter_a), derive_sas_6char(&exporter_b));
}

#[test]
fn identity_file_fallback_rejects_group_or_world_readable_key() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let id1 = IdentityStore::load_or_create_file_only(tmp.path()).expect("create 0600 identity");
    let key_path = tmp.path().join("identity.key");
    let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // Reloading returns exact same device_id & SPKI
    let id2 = IdentityStore::load_or_create_file_only(tmp.path()).expect("reload 0600 identity");
    assert_eq!(id1.device_id(), id2.device_id());
    assert_eq!(id1.spki_sha256_hex(), id2.spki_sha256_hex());

    // Tamper permissions to 0644 -> must refuse with SafetyViolation!
    let mut bad_perms = fs::metadata(&key_path).unwrap().permissions();
    bad_perms.set_mode(0o644);
    fs::set_permissions(&key_path, bad_perms).unwrap();
    let res = IdentityStore::load_or_create_file_only(tmp.path());
    assert!(
        matches!(res, Err(RemoteError::SafetyViolation(_))),
        "Expected SafetyViolation on 0644 private key, got {res:?}"
    );
}

#[tokio::test]
async fn full_pairing_flow_with_tls_exporter_sas_and_owner_approval_persists_device() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = ConfigStore::open(tmp.path().join("cfg")).expect("open config store");
    let audit = SecurityAuditLog::open(tmp.path().join("logs/security.log")).expect("open audit");
    let host_id =
        IdentityStore::load_or_create_file_only(&tmp.path().join("host_id")).expect("host id");
    let client_id =
        IdentityStore::load_or_create_file_only(&tmp.path().join("client_id")).expect("client id");

    let server = HostServer::bind_with_store(
        ([127, 0, 0, 1], 0).into(),
        host_id.clone(),
        store.clone(),
        audit,
    )
    .await
    .expect("bind host with store");
    let addr = server.local_addr();
    let ctrl = server.controller();

    let host_seen_sas: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let sas_slot = Arc::clone(&host_seen_sas);
    ctrl.set_pairing_approver(Arc::new(move |req| {
        *sas_slot.lock().unwrap() = Some(req.sas_6char.clone());
        Some(PermissionsMask::SHELL) // Grant ONLY Shell, NOT DesktopView!
    }));

    let ticket = ctrl.issue_pairing_code(Duration::from_secs(180));
    assert_eq!(ticket.code.len(), 9); // XXXX-XXXX

    let srv_task = tokio::spawn(async move { server.serve().await });

    let outcome =
        RemoteClientSession::pair_with_code(addr, &client_id, "Campus-ThinkPad", &ticket.code)
            .await
            .expect("pairing over ALPN_PAIR succeeds");
    assert_eq!(outcome.host_device_id, host_id.device_id());
    assert_eq!(outcome.host_spki_sha256, host_id.spki_sha256_hex());
    assert_eq!(outcome.granted_permissions, PermissionsMask::SHELL);
    assert_eq!(
        Some(outcome.sas_6char.clone()),
        *host_seen_sas.lock().unwrap(),
        "Host and Client TLS Exporter SAS must match identically"
    );

    // Connect over ALPN_SESSION with newly paired identity
    let sess = RemoteClientSession::connect_pinned(addr, &client_id, &outcome.host_spki_sha256)
        .await
        .expect("connect_pinned after pairing");
    assert_eq!(sess.granted_permissions(), PermissionsMask::SHELL);

    let mut sh = sess.open_shell(80, 24, "xterm-256color").await.unwrap();
    sh.write_input(b"echo STAGE2_OK; exit 0\n").await.unwrap();
    let mut out = String::new();
    while let Some(c) = sh.next_output().await {
        out.push_str(&String::from_utf8_lossy(&c));
        if out.contains("STAGE2_OK") {
            break;
        }
    }
    assert!(out.contains("STAGE2_OK"));

    // Requesting DesktopView when only SHELL was granted must be denied!
    let dv_err = sess.request_desktop_stream_probe().await;
    assert!(
        matches!(dv_err, Err(RemoteError::PermissionDenied(_))),
        "Expected PermissionDenied for ungranted DESKTOP_VIEW, got {dv_err:?}"
    );

    sess.close().await;
    srv_task.abort();
}

#[tokio::test]
async fn expired_code_and_sixth_brute_force_attempt_are_rejected_and_logged() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = ConfigStore::open(tmp.path().join("cfg")).expect("store");
    let log_path = tmp.path().join("logs/security.log");
    let audit = SecurityAuditLog::open(log_path.clone()).expect("audit");
    let host_id = IdentityStore::load_or_create_file_only(&tmp.path().join("hid")).unwrap();
    let client_id = IdentityStore::load_or_create_file_only(&tmp.path().join("cid")).unwrap();

    let server = HostServer::bind_with_store(([127, 0, 0, 1], 0).into(), host_id, store, audit)
        .await
        .unwrap();
    let addr = server.local_addr();
    let ctrl = server.controller();
    let srv_task = tokio::spawn(async move { server.serve().await });

    // 1. Expired code rejected
    let expired = ctrl.issue_pairing_code(Duration::ZERO);
    let exp_res =
        RemoteClientSession::pair_with_code(addr, &client_id, "Phone", &expired.code).await;
    assert!(exp_res.is_err(), "Expired pairing code must be rejected");

    // 2. 5 wrong proofs burn active code and trigger per-IP RateLimited on 6th attempt
    let _active = ctrl.issue_pairing_code(Duration::from_secs(180));
    let mut saw_rate_limit = false;
    for i in 0..6 {
        let bad_res =
            RemoteClientSession::pair_with_code(addr, &client_id, "Attacker", "ZZZZ-ZZZZ").await;
        if i == 5 && matches!(bad_res, Err(RemoteError::RateLimited(_))) {
            saw_rate_limit = true;
        }
        assert!(bad_res.is_err());
    }
    assert!(
        saw_rate_limit,
        "6th failed pairing attempt within 60s must return RateLimited"
    );

    let meta = fs::metadata(&log_path).expect("security.log written");
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    let log_contents = fs::read_to_string(&log_path).unwrap();
    assert!(log_contents.contains("pairing_failed"));
    assert!(log_contents.contains("rate_limited"));

    srv_task.abort();
}

#[tokio::test]
async fn live_revocation_aborts_active_shell_under_250ms_and_blocks_reconnect() {
    let tmp = tempfile::tempdir().expect("tempdir");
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
    ctrl.set_pairing_approver(Arc::new(|_| Some(PermissionsMask::SHELL)));
    let ticket = ctrl.issue_pairing_code(Duration::from_secs(180));

    // Also test local SO_PEERCRED Unix IPC control socket
    let sock_path = tmp.path().join("host.sock");
    let ipc_srv = HostIpcServer::bind(&sock_path, ctrl.clone()).expect("bind host.sock");
    assert_eq!(
        fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let ipc_task = tokio::spawn(async move { ipc_srv.serve().await });
    let srv_task = tokio::spawn(async move { server.serve().await });

    let _ = RemoteClientSession::pair_with_code(addr, &client_id, "Laptop", &ticket.code)
        .await
        .unwrap();

    let status_resp = send_ipc_command(&sock_path, &IpcCommand::GetStatus)
        .await
        .expect("IPC GetStatus");
    assert!(matches!(
        status_resp,
        IpcResponse::Status {
            paired_devices: 1,
            ..
        }
    ));

    let sess = RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex())
        .await
        .unwrap();
    let mut sh = sess.open_shell(80, 24, "xterm-256color").await.unwrap();
    let remote_pid = sh.remote_pid() as i32;
    sh.write_input(b"sleep 30\n").await.unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;

    // Revoke via live controller -> active shell must terminate in < 250 ms!
    let t0 = Instant::now();
    ctrl.revoke_device(client_id.device_id())
        .expect("revoke device");
    while sh.next_output().await.is_some() {}
    let elapsed = t0.elapsed();
    assert!(
        elapsed < Duration::from_millis(250),
        "Live revocation must terminate active shell in < 250ms, took {elapsed:?}"
    );

    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        unsafe { libc::kill(remote_pid, 0) },
        -1,
        "Revoked session's PTY shell PID must be reaped"
    );

    // Reconnect attempt by revoked client MUST fail!
    let reconn =
        RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex()).await;
    assert!(reconn.is_err(), "Revoked device must not reconnect");

    ipc_task.abort();
    srv_task.abort();
}

#[test]
fn prefer_keyring_always_syncs_0600_disk_key_preventing_early_boot_split_brain() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let role = format!("test_splitbrain_{}", std::process::id());

    // Ensure clean slate in keyring for this ephemeral test role
    let _ = std::process::Command::new("secret-tool")
        .args([
            "clear",
            "application",
            "org.banyux.DesktopRemote",
            "role",
            &role,
        ])
        .status();

    // 1. Create identity in interactive session (where DBUS + secret-tool are available)
    let id_session =
        IdentityStore::load_or_create_prefer_keyring(tmp.path(), &role).expect("session identity");

    let disk_key_path = tmp.path().join(format!("{role}_identity.key"));
    assert!(
        disk_key_path.exists(),
        "load_or_create_prefer_keyring MUST also persist 0600 disk key so early-boot systemd (before keyring unlock) never generates a second identity"
    );
    let mode = fs::metadata(&disk_key_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // 2. Simulate early-boot `systemd --user` loading when keyring is locked/unavailable
    let id_early_boot = IdentityStore::load_or_create_file_only_for_role(tmp.path(), &role)
        .expect("early-boot file-only load");
    assert_eq!(
        id_session.spki_sha256_hex(),
        id_early_boot.spki_sha256_hex(),
        "Early-boot disk identity must match interactive keyring identity (zero fingerprint mismatch)"
    );

    // 3. Simulate pre-existing split-brain (stale boot key on disk != paired keyring key):
    //    `load_or_create_prefer_keyring` must heal the stale disk file to match keyring!
    let keyring_has_session_key = std::process::Command::new("secret-tool")
        .args([
            "lookup",
            "application",
            "org.banyux.DesktopRemote",
            "role",
            &role,
        ])
        .output()
        .map(|out| out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty())
        .unwrap_or(false);

    if keyring_has_session_key {
        let stale_other = remote_core::identity::DeviceIdentity::generate().unwrap();
        remote_core::fs_safe::write_regular_file_atomic(
            tmp.path(),
            &format!("{role}_identity.key"),
            stale_other.pkcs8_der(),
            0o600,
            0o700,
        )
        .unwrap();

        let healed =
            IdentityStore::load_or_create_prefer_keyring(tmp.path(), &role).expect("healed load");
        assert_eq!(healed.spki_sha256_hex(), id_session.spki_sha256_hex());

        let after_heal_boot = IdentityStore::load_or_create_file_only_for_role(tmp.path(), &role)
            .expect("boot load after heal");
        assert_eq!(
            after_heal_boot.spki_sha256_hex(),
            id_session.spki_sha256_hex(),
            "Stale disk key must be overwritten with canonical keyring identity"
        );
    }

    let _ = std::process::Command::new("secret-tool")
        .args([
            "clear",
            "application",
            "org.banyux.DesktopRemote",
            "role",
            &role,
        ])
        .status();
}
