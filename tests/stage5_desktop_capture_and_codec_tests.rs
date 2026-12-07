// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use banyux_remote_host::server::{DesktopLeaseManager, HostServer};
use remote_backends::capture::{open_capture_backend_for_caps, DamageRect};
use remote_backends::codec::{create_decoder, create_encoder, CodecKind};
use remote_backends::probe::{probe_desktop_session_with_env, DisplayServer};
use remote_backends::x11_capture::{draw_solid_rect_on_x11_root, X11CaptureBackend};
use remote_core::audit::SecurityAuditLog;
use remote_core::config::ConfigStore;
use remote_core::error::RemoteError;
use remote_core::identity::IdentityStore;
use remote_core::permissions::PermissionsMask;
use std::sync::Arc;
use std::time::Duration;

fn build_synthetic_rgba(width: u32, height: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let off = ((y * width + x) * 4) as usize;
            let in_rect = (80..320).contains(&x) && (60..220).contains(&y);
            if in_rect {
                // Bright Sky-Cyan (#38BDF8)
                buf[off] = 0x38;
                buf[off + 1] = 0xBD;
                buf[off + 2] = 0xF8;
                buf[off + 3] = 0xFF;
            } else {
                // Deep Dark Slate (#0B1220)
                buf[off] = 0x0B;
                buf[off + 1] = 0x12;
                buf[off + 2] = 0x20;
                buf[off + 3] = 0xFF;
            }
        }
    }
    buf
}

#[test]
fn dirty_tiles_turbojpeg_zstd_and_openh264_roundtrip_encode_decode() {
    let w = 640u32;
    let h = 360u32;
    let mut rgba = build_synthetic_rgba(w, h);

    // 1. DirtyTiles codec (full keyframe + small lossless Zstd tile + larger TurboJPEG tile)
    let mut dt_enc = create_encoder(CodecKind::DirtyTiles, w, h, 80).expect("DirtyTiles encoder");
    let mut dt_dec = create_decoder(CodecKind::DirtyTiles).expect("DirtyTiles decoder");

    let full_rect = [DamageRect {
        x: 0,
        y: 0,
        width: w as u16,
        height: h as u16,
    }];
    let pkt0 = dt_enc
        .encode_rgba(&rgba, w, h, &full_rect, true)
        .expect("encode DirtyTiles keyframe");
    let dec0 = dt_dec
        .decode_packet(&pkt0)
        .expect("decode DirtyTiles keyframe");
    assert_eq!((dec0.width, dec0.height), (w, h));
    let cyan_off = ((120 * w + 160) * 4) as usize;
    assert!((dec0.rgba[cyan_off] as i32 - 0x38).abs() < 16);
    assert!((dec0.rgba[cyan_off + 1] as i32 - 0xBD).abs() < 16);
    assert!((dec0.rgba[cyan_off + 2] as i32 - 0xF8).abs() < 16);

    // Mutate a tiny 24x24 patch -> Zstd lossless sub-tile update
    for y in 10..34 {
        for x in 10..34 {
            let off = ((y * w + x) * 4) as usize;
            rgba[off] = 0xEE;
            rgba[off + 1] = 0x44;
            rgba[off + 2] = 0x22;
        }
    }
    let small_rect = [DamageRect {
        x: 10,
        y: 10,
        width: 24,
        height: 24,
    }];
    let pkt1 = dt_enc
        .encode_rgba(&rgba, w, h, &small_rect, false)
        .expect("encode small Zstd dirty tile");
    let dec1 = dt_dec
        .decode_packet(&pkt1)
        .expect("decode small Zstd dirty tile");
    let patch_off = ((20 * w + 20) * 4) as usize;
    assert_eq!(
        &dec1.rgba[patch_off..patch_off + 3],
        &[0xEE, 0x44, 0x22],
        "Small dirty tile must preserve exact lossless RGB values via Zstd"
    );

    // 2. OpenH264 real-time stream codec
    let mut h264_enc = create_encoder(CodecKind::OpenH264, w, h, 80).expect("OpenH264 encoder");
    let mut h264_dec = create_decoder(CodecKind::OpenH264).expect("OpenH264 decoder");

    let h_pkt = h264_enc
        .encode_rgba(&rgba, w, h, &full_rect, true)
        .expect("encode OpenH264 IDR frame");
    assert!(
        h_pkt.payload.windows(4).any(|s| s == [0, 0, 0, 1])
            || h_pkt.payload.windows(3).any(|s| s == [0, 0, 1]),
        "OpenH264 bitstream must contain H.264 Annex-B NAL start codes"
    );
    let h_dec = h264_dec
        .decode_packet(&h_pkt)
        .expect("decode OpenH264 IDR frame");
    assert_eq!((h_dec.width, h_dec.height), (w, h));
    assert!(
        h_dec.rgba[cyan_off + 2] > 180 && h_dec.rgba[cyan_off + 1] > 130,
        "Decoded H.264 cyan window region must retain bright blue/green channels"
    );
}

#[test]
fn wayland_session_env_returns_honest_unsupported_backend_error() {
    let caps =
        probe_desktop_session_with_env(Some("wayland"), None, Some("wayland-0"), Some("GNOME"));
    assert_eq!(caps.display_server, DisplayServer::Wayland);
    assert!(!caps.capture_supported);
    let err = open_capture_backend_for_caps(&caps);
    assert!(
        matches!(err, Err(RemoteError::UnsupportedBackend(ref m)) if m.to_ascii_lowercase().contains("wayland")),
        "Wayland Desktop Mode must fail honestly without fake black screen"
    );
}

#[test]
fn single_viewer_lease_preempts_same_device_reconnect_and_rejects_second_device() {
    let mgr = DesktopLeaseManager::new();
    let lease_a1 = mgr
        .acquire_or_preempt_same_device("bdr-aaaa111122223333", "Laptop-A")
        .expect("Device A acquires initial lease");
    assert!(!lease_a1.is_preempted());

    // Distinct Device B is rejected with SessionBusy
    let busy = mgr.acquire_or_preempt_same_device("bdr-bbbb444455556666", "Tablet-B");
    assert!(
        matches!(busy, Err(RemoteError::SessionBusy(_))),
        "Second distinct device must receive SessionBusy"
    );

    // Same Device A reconnecting preempts its own stale lease immediately
    let lease_a2 = mgr
        .acquire_or_preempt_same_device("bdr-aaaa111122223333", "Laptop-A")
        .expect("Same device reconnect preempts stale lease");
    assert!(
        lease_a1.is_preempted(),
        "Stale lease must be marked preempted"
    );
    assert!(!lease_a2.is_preempted());

    drop(lease_a1);
    drop(lease_a2);

    // After Device A releases, Device B acquires cleanly
    let lease_b = mgr
        .acquire_or_preempt_same_device("bdr-bbbb444455556666", "Tablet-B")
        .expect("Device B acquires once free");
    assert!(!lease_b.is_preempted());
}

#[tokio::test]
async fn x11_shm_xdamage_captures_initial_frame_emits_none_when_static_and_streams_over_tls() {
    if std::env::var_os("DISPLAY").is_none() {
        panic!("DISPLAY must be set (run under xvfb-run)");
    }

    // 1. Direct X11 MIT-SHM + XDamage verification
    let mut cap = X11CaptureBackend::open_default().expect("open X11 MIT-SHM + XDamage capture");
    let first = cap
        .capture_next_dirty()
        .expect("poll initial frame")
        .expect("initial full frame must be emitted");
    assert!(first.width >= 320 && first.height >= 240);
    assert_eq!(first.rgba.len(), (first.width * first.height * 4) as usize);

    // Static untouched screen -> MUST return Ok(None) (0 CPU encoding!)
    let second = cap.capture_next_dirty().expect("poll static screen");
    assert!(
        second.is_none(),
        "Static X11 screen without damage events must emit None (zero redundant frame work)"
    );

    // Draw a bright cyan 100x80 rectangle onto X11 root window -> XDamage MUST fire!
    draw_solid_rect_on_x11_root(32, 32, 100, 80, 0x0038_BDF8).expect("draw rect on X11 root");
    tokio::time::sleep(Duration::from_millis(35)).await;
    let damaged = cap
        .capture_next_dirty()
        .expect("poll after X11 draw")
        .expect("XDamage must report drawn rectangle");
    assert!(!damaged.damage_rects.is_empty());
    let sample_off = ((50 * damaged.width + 50) * 4) as usize;
    assert_eq!(
        &damaged.rgba[sample_off..sample_off + 3],
        &[0x38, 0xBD, 0xF8],
        "Captured MIT-SHM RGBA pixel must match drawn #38BDF8 rectangle"
    );
    drop(cap);

    // 2. End-to-end Desktop Mode frame streaming over TLS 1.3 mTLS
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
    ctrl.set_pairing_approver(Arc::new(|_| Some(PermissionsMask::DESKTOP_VIEW)));
    let ticket = ctrl.issue_pairing_code(Duration::from_secs(180));
    let srv_task = tokio::spawn(async move { server.serve().await });

    let _ = RemoteClientSession::pair_with_code(addr, &client_id, "DesktopViewer", &ticket.code)
        .await
        .unwrap();
    let sess = RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex())
        .await
        .unwrap();

    let mut stream = sess
        .open_desktop_stream(CodecKind::DirtyTiles, 15, 100)
        .await
        .expect("start Desktop Mode stream");
    let remote_frame = tokio::time::timeout(Duration::from_secs(5), stream.next_frame())
        .await
        .expect("frame timeout")
        .expect("received decoded desktop frame");
    assert!(remote_frame.width >= 320 && remote_frame.height >= 240);

    drop(stream);
    sess.close().await;
    srv_task.abort();
}
