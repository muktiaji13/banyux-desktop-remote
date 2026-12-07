// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use banyux_remote_host::server::HostServer;
use remote_core::error::RemoteError;
use remote_core::fs_safe::ensure_not_root;
use remote_core::identity::DeviceIdentity;
use remote_core::protocol::{read_frame, MAX_PAYLOAD_LEN};
use remote_core::transport::TrustedPeerSet;
use std::time::Duration;

#[test]
fn root_euid_is_rejected() {
    assert!(matches!(
        ensure_not_root(0),
        Err(RemoteError::SafetyViolation(_))
    ));
    assert!(ensure_not_root(1000).is_ok());
}

#[tokio::test]
async fn oversized_frame_header_over_2mib_is_rejected_without_allocation() {
    assert_eq!(MAX_PAYLOAD_LEN, 2 * 1024 * 1024);
    // 8-byte header claiming 0x7FFF_FFFF bytes (~2 GiB)
    let malicious_header: [u8; 8] = [0x01, 0x01, 0x00, 0x00, 0x7F, 0xFF, 0xFF, 0xFF];
    let mut cursor = std::io::Cursor::new(&malicious_header[..]);
    let res = read_frame(&mut cursor).await;
    assert!(
        matches!(res, Err(RemoteError::ProtocolViolation(_))),
        "Expected ProtocolViolation before buffer allocation, got {res:?}"
    );
}

#[tokio::test]
async fn untrusted_client_cert_and_wrong_host_pin_fail_in_tls_handshake() {
    let host_id = DeviceIdentity::generate().expect("host identity");
    let trusted_client = DeviceIdentity::generate().expect("trusted client");
    let rogue_client = DeviceIdentity::generate().expect("rogue client");

    let trusted = TrustedPeerSet::new();
    trusted.insert_trusted(trusted_client.spki_sha256_hex().to_string());

    let server = HostServer::bind_loopback(host_id.clone(), trusted)
        .await
        .expect("bind loopback host");
    let addr = server.local_addr();
    let server_handle = tokio::spawn(async move { server.serve().await });

    // 1. Rogue client (not in TrustedPeerSet) must be rejected
    let rogue_res =
        RemoteClientSession::connect_pinned(addr, &rogue_client, host_id.spki_sha256_hex()).await;
    assert!(
        rogue_res.is_err(),
        "Unpaired rogue client certificate must fail mTLS handshake"
    );

    // 2. Trusted client with wrong host SPKI pin must reject rogue/MITM host
    let wrong_pin = "0000000000000000000000000000000000000000000000000000000000000000";
    let bad_host_res = RemoteClientSession::connect_pinned(addr, &trusted_client, wrong_pin).await;
    assert!(
        bad_host_res.is_err(),
        "Mismatched host SPKI pin must fail TLS verification"
    );

    server_handle.abort();
}

#[tokio::test]
async fn mtls_shell_session_executes_commands_resizes_pty_and_reaps_on_disconnect() {
    let host_id = DeviceIdentity::generate().expect("host identity");
    let client_id = DeviceIdentity::generate().expect("client identity");

    let trusted = TrustedPeerSet::new();
    trusted.insert_trusted(client_id.spki_sha256_hex().to_string());

    let server = HostServer::bind_loopback(host_id.clone(), trusted)
        .await
        .expect("bind loopback host");
    let addr = server.local_addr();
    let server_handle = tokio::spawn(async move { server.serve().await });

    let client = RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex())
        .await
        .expect("mTLS pinned client connect");

    let rtt = client
        .ping_rtt()
        .await
        .expect("ping over encrypted control channel");
    assert!(rtt < Duration::from_secs(2));

    let mut shell = client
        .open_shell(80, 24, "xterm-256color")
        .await
        .expect("open remote PTY shell");

    shell
        .resize(132, 43)
        .await
        .expect("resize PTY via TIOCSWINSZ");
    shell
        .write_input(b"echo BDR_STAGE1_OK_$$; stty size; exit 0\n")
        .await
        .expect("send command to PTY");

    let mut transcript = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), shell.next_output()).await {
            Ok(Some(chunk)) => {
                transcript.push_str(&String::from_utf8_lossy(&chunk));
                if transcript.contains("BDR_STAGE1_OK_") && transcript.contains("43 132") {
                    break;
                }
            }
            Ok(None) => break,
            Err(_) => {}
        }
    }

    assert!(
        transcript.contains("BDR_STAGE1_OK_"),
        "Expected shell echo in PTY output, got: {transcript:?}"
    );
    assert!(
        transcript.contains("43 132"),
        "Expected TIOCSWINSZ resize 43x132 in stty size output, got: {transcript:?}"
    );

    // Extract shell PID from BDR_STAGE1_OK_<pid> and verify process is reaped after closing session
    let shell_pid: Option<i32> = transcript
        .lines()
        .find_map(|l| l.trim().strip_prefix("BDR_STAGE1_OK_"))
        .and_then(|s| s.trim().parse::<i32>().ok());

    drop(shell);
    client.close().await;
    tokio::time::sleep(Duration::from_millis(150)).await;

    if let Some(pid) = shell_pid {
        let alive = unsafe { libc::kill(pid, 0) };
        assert_eq!(
            alive, -1,
            "Remote PTY shell PID {pid} must be reaped after disconnect"
        );
    }

    // Reconnect check: second session succeeds cleanly
    let client2 = RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex())
        .await
        .expect("reconnect succeeds");
    assert!(client2.ping_rtt().await.is_ok());
    client2.close().await;

    server_handle.abort();
}
