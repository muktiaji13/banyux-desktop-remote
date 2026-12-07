// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use banyux_remote_host::server::HostServer;
use remote_backends::capture::DesktopCaptureBackend;
use remote_backends::probe::LockState;
use remote_backends::x11_capture::X11CaptureBackend;
use remote_backends::x11_input::{
    evaluate_input_lock_gate, query_x11_pointer_and_key_state, X11InputInjector,
};
use remote_core::audit::SecurityAuditLog;
use remote_core::config::ConfigStore;
use remote_core::error::RemoteError;
use remote_core::identity::IdentityStore;
use remote_core::permissions::PermissionsMask;
use remote_core::protocol::{InputEvent, MAX_CLIPBOARD_UTF8_BYTES};
use std::sync::Arc;
use std::time::Duration;

const XK_SHIFT_L: u32 = 0xFFE1;

#[test]
fn locked_session_policy_blocks_when_disallowed_or_inactive_vt() {
    // Active unlocked session -> always allowed
    assert!(evaluate_input_lock_gate(LockState::Unlocked, false).is_ok());
    assert!(evaluate_input_lock_gate(LockState::Unlocked, true).is_ok());

    // Same-VT X11 lock screen -> allowed iff allow_desktop_when_locked == true
    assert!(evaluate_input_lock_gate(LockState::LockedSameVt, true).is_ok());
    assert!(matches!(
        evaluate_input_lock_gate(LockState::LockedSameVt, false),
        Err(RemoteError::SessionLocked(_))
    ));

    // Separate greeter VT (Active == false) -> strictly blocked regardless of config
    assert!(matches!(
        evaluate_input_lock_gate(LockState::LockedOnSeparateGreeterVt, true),
        Err(RemoteError::SessionLocked(_))
    ));
    assert!(matches!(
        evaluate_input_lock_gate(LockState::LockedOnSeparateGreeterVt, false),
        Err(RemoteError::SessionLocked(_))
    ));
}

#[test]
fn disconnect_automatically_releases_all_depressed_keys_and_buttons() {
    if std::env::var_os("DISPLAY").is_none() {
        panic!("DISPLAY must be set (run under xvfb-run)");
    }

    let mut injector = X11InputInjector::open_default().expect("open X11 XTest injector");
    injector
        .inject(&InputEvent::Key {
            keysym: XK_SHIFT_L,
            pressed: true,
        })
        .expect("press Shift_L");
    injector
        .inject(&InputEvent::Button {
            button: 1,
            pressed: true,
        })
        .expect("press mouse button 1");

    let (_x, _y, btn_mask_held, shift_held) =
        query_x11_pointer_and_key_state(XK_SHIFT_L).expect("query X11 held state");
    assert!(shift_held, "Shift_L must be depressed before drop");
    assert!(
        (btn_mask_held & (1 << 8)) != 0,
        "Button1Mask (1<<8) must be active before drop (got 0x{btn_mask_held:x})"
    );

    // Simulate sudden session disconnect / drop without explicit release frames
    drop(injector);

    let (_x2, _y2, btn_mask_after, shift_after) =
        query_x11_pointer_and_key_state(XK_SHIFT_L).expect("query X11 state after drop");
    assert!(
        !shift_after,
        "Drop of X11InputInjector must automatically release depressed Shift_L"
    );
    assert_eq!(
        btn_mask_after & (1 << 8),
        0,
        "Drop of X11InputInjector must automatically release mouse Button 1"
    );
}

#[tokio::test]
async fn x11_xtest_moves_pointer_injects_keys_and_syncs_clipboard_only_when_permitted() {
    if std::env::var_os("DISPLAY").is_none() {
        panic!("DISPLAY must be set (run under xvfb-run)");
    }

    let cap = X11CaptureBackend::open_default().expect("query screen dimensions");
    let (raw_w, raw_h) = cap.dimensions();
    let (screen_w, screen_h) = (raw_w as i32, raw_h as i32);
    drop(cap);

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
    ctrl.set_pairing_approver(Arc::new(|_| {
        Some(
            PermissionsMask::DESKTOP_VIEW
                | PermissionsMask::DESKTOP_INPUT
                | PermissionsMask::CLIPBOARD,
        )
    }));
    let ticket = ctrl.issue_pairing_code(Duration::from_secs(180));
    let srv_task = tokio::spawn(async move { server.serve().await });

    let _ = RemoteClientSession::pair_with_code(addr, &client_id, "InputController", &ticket.code)
        .await
        .unwrap();
    let sess = RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex())
        .await
        .unwrap();

    // Move normalized pointer to exact screen center (32768 / 65535)
    sess.send_input_event_sync(&InputEvent::Move {
        x_norm: 32768,
        y_norm: 32768,
        monitor: 0,
    })
    .await
    .expect("remote pointer move permitted");

    let (px, py, _, _) =
        query_x11_pointer_and_key_state(XK_SHIFT_L).expect("query pointer after remote move");
    assert!(
        (px - screen_w / 2).abs() <= 2 && (py - screen_h / 2).abs() <= 2,
        "Pointer ({px}, {py}) must be centered near ({}, {})",
        screen_w / 2,
        screen_h / 2
    );

    // Opt-in UTF-8 clipboard roundtrip (<= 256 KiB allowed; > 256 KiB rejected)
    sess.send_clipboard_text("BANYUX Clipboard Sync 2026")
        .await
        .expect("clipboard push permitted");
    let oversized = "x".repeat(MAX_CLIPBOARD_UTF8_BYTES + 16);
    assert!(
        sess.send_clipboard_text(&oversized).await.is_err(),
        "Clipboard payloads exceeding 256 KiB must be rejected"
    );

    // Live-revoke DESKTOP_INPUT & CLIPBOARD while keeping DESKTOP_VIEW
    let paired_devices = ctrl.list_devices();
    let dev_id = &paired_devices[0].0.device_id;
    ctrl.update_permissions(dev_id, PermissionsMask::DESKTOP_VIEW)
        .expect("strip DESKTOP_INPUT and CLIPBOARD live");
    tokio::time::sleep(Duration::from_millis(40)).await;

    let denied = sess
        .send_input_event_sync(&InputEvent::Move {
            x_norm: 1000,
            y_norm: 1000,
            monitor: 0,
        })
        .await;
    assert!(
        matches!(denied, Err(RemoteError::PermissionDenied(_))),
        "Input must be immediately rejected once DESKTOP_INPUT is removed (got {denied:?})"
    );
    assert!(
        matches!(
            sess.send_clipboard_text("blocked").await,
            Err(RemoteError::PermissionDenied(_))
        ),
        "Clipboard must be rejected once CLIPBOARD permission is removed"
    );

    sess.close().await;
    srv_task.abort();
}
