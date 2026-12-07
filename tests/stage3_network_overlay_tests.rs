// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use banyux_remote_host::server::HostServer;
use remote_core::error::RemoteError;
use remote_core::identity::DeviceIdentity;
use remote_core::network::{
    classify_interface, discover_network_interfaces, validate_bind_addrs, ConnectionProfile,
    InterfaceKind,
};
use remote_core::transport::TrustedPeerSet;
use std::net::{IpAddr, SocketAddr, TcpListener as StdTcpListener};
use std::time::Duration;

#[test]
fn classifies_wireguard_tailscale_netbird_cgnat_lan_and_loopback_accurately() {
    assert_eq!(
        classify_interface("tailscale0", "100.101.2.3".parse::<IpAddr>().unwrap()),
        InterfaceKind::VpnOverlay
    );
    assert_eq!(
        classify_interface("wg0", "10.8.0.2".parse::<IpAddr>().unwrap()),
        InterfaceKind::VpnOverlay
    );
    assert_eq!(
        classify_interface("nb-campus", "100.77.1.9".parse::<IpAddr>().unwrap()),
        InterfaceKind::VpnOverlay
    );
    assert_eq!(
        classify_interface("zt2abc", "172.25.0.4".parse::<IpAddr>().unwrap()),
        InterfaceKind::VpnOverlay
    );
    assert_eq!(
        classify_interface("custom0", "100.88.4.5".parse::<IpAddr>().unwrap()),
        InterfaceKind::VpnOverlay
    );
    assert_eq!(
        classify_interface("wlan0", "192.168.1.20".parse::<IpAddr>().unwrap()),
        InterfaceKind::Lan
    );
    assert_eq!(
        classify_interface("lo", "127.0.0.1".parse::<IpAddr>().unwrap()),
        InterfaceKind::Loopback
    );

    let discovered = discover_network_interfaces().expect("getifaddrs interface discovery");
    assert!(
        discovered.iter().any(|i| i.kind == InterfaceKind::Loopback),
        "Live host must report at least loopback interface"
    );
}

#[tokio::test]
async fn default_bind_validator_blocks_unspecified_0_0_0_0_and_ipv6_any() {
    let any_v4: SocketAddr = "0.0.0.0:49420".parse().unwrap();
    let any_v6: SocketAddr = "[::]:49420".parse().unwrap();
    let overlay: SocketAddr = "100.64.1.2:49420".parse().unwrap();
    let lan: SocketAddr = "192.168.1.20:49420".parse().unwrap();

    assert!(matches!(
        validate_bind_addrs(&[any_v4], false),
        Err(RemoteError::SafetyViolation(_))
    ));
    assert!(matches!(
        validate_bind_addrs(&[any_v6], false),
        Err(RemoteError::SafetyViolation(_))
    ));
    assert!(validate_bind_addrs(&[any_v4], true).is_ok());
    assert!(validate_bind_addrs(&[overlay, lan], false).is_ok());

    let host_id = DeviceIdentity::generate().unwrap();
    let res = HostServer::bind_validated(
        "0.0.0.0:0".parse().unwrap(),
        false,
        host_id,
        TrustedPeerSet::new(),
    )
    .await;
    assert!(matches!(res, Err(RemoteError::SafetyViolation(_))));
}

#[tokio::test]
async fn connection_profile_falls_back_from_unreachable_overlay_to_reachable_endpoint_with_diagnostics(
) {
    let closed_addr = {
        let tmp_l = StdTcpListener::bind("127.0.0.1:0").unwrap();
        tmp_l.local_addr().unwrap()
    };

    let host_id = DeviceIdentity::generate().unwrap();
    let client_id = DeviceIdentity::generate().unwrap();
    let trusted = TrustedPeerSet::new();
    trusted.insert_trusted(client_id.spki_sha256_hex().to_string());

    let server = HostServer::bind_loopback(host_id.clone(), trusted)
        .await
        .unwrap();
    let live_addr = server.local_addr();
    let srv_task = tokio::spawn(async move { server.serve().await });

    let profile = ConnectionProfile {
        device_id: host_id.device_id().to_string(),
        host_spki_sha256: host_id.spki_sha256_hex().to_string(),
        endpoints: vec![closed_addr, live_addr],
        per_attempt_timeout: Duration::from_millis(600),
    };

    let (sess, diag) = RemoteClientSession::connect_profile(&profile, &client_id)
        .await
        .expect("profile fallback connects to second endpoint");
    assert_eq!(diag.attempts.len(), 2);
    assert!(!diag.attempts[0].succeeded);
    assert!(diag.attempts[1].succeeded);
    assert_eq!(diag.connected_endpoint, Some(live_addr));
    assert!(sess.ping_rtt().await.is_ok());

    sess.close().await;
    srv_task.abort();
}
