// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use banyux_desktop_client::ui::{load_banyux_remote_css, DeviceRowModel, RemoteAppWindow};
use banyux_remote_host::ipc::HostIpcServer;
use banyux_remote_host::server::HostServer;
use gtk4::glib;
use gtk4::prelude::*;
use remote_backends::codec::DecodedRgbaFrame;
use remote_backends::x11_capture::X11CaptureBackend;
use remote_core::audit::SecurityAuditLog;
use remote_core::config::ConfigStore;
use remote_core::identity::IdentityStore;
use remote_core::permissions::PermissionsMask;
use std::io::Write;
use std::time::{Duration, Instant};

fn pump_gtk_events(ms: u64) {
    let ctx = glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        while ctx.iteration(false) {}
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn make_test_frame(w: u32, h: u32) -> DecodedRgbaFrame {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let off = ((y * w + x) * 4) as usize;
            if (60..300).contains(&x) && (50..210).contains(&y) {
                rgba[off] = 0x38;
                rgba[off + 1] = 0xBD;
                rgba[off + 2] = 0xF8;
                rgba[off + 3] = 0xFF;
            } else {
                rgba[off] = 0x0B;
                rgba[off + 1] = 0x12;
                rgba[off + 2] = 0x20;
                rgba[off + 3] = 0xFF;
            }
        }
    }
    DecodedRgbaFrame {
        width: w,
        height: h,
        rgba,
    }
}

fn main() {
    gtk4::init().expect("initialize GTK4 under Xvfb");
    load_banyux_remote_css();

    let app_win = RemoteAppWindow::new_standalone();
    app_win.present();
    pump_gtk_events(120);

    // 1. Zero background polling timer invariant
    assert_eq!(
        app_win.active_idle_timer_count(),
        0,
        "Idle GTK4 UI must register 0 periodic polling timers"
    );

    // 2. Populate paired device rows and verify razor-straight horizontal column alignment!
    let sample_devices = vec![
        DeviceRowModel {
            device_id: "bdr-1111aaaa2222bbbb".to_string(),
            name: "Kampus ThinkPad X1 (Arch Linux)".to_string(),
            endpoint: "100.84.12.9:49420 · Tailscale VPN".to_string(),
            permissions: PermissionsMask::SHELL
                | PermissionsMask::DESKTOP_VIEW
                | PermissionsMask::DESKTOP_INPUT,
            online: true,
        },
        DeviceRowModel {
            device_id: "bdr-3333cccc4444dddd".to_string(),
            name: "BANYUX Kos Workstation".to_string(),
            endpoint: "192.168.1.44:49420 · Local LAN".to_string(),
            permissions: PermissionsMask::SHELL | PermissionsMask::FILE_READ,
            online: true,
        },
        DeviceRowModel {
            device_id: "bdr-5555eeee6666ffff".to_string(),
            name: "Tablet Termux Shell".to_string(),
            endpoint: "10.77.0.15:49420 · WireGuard".to_string(),
            permissions: PermissionsMask::SHELL,
            online: false,
        },
    ];
    app_win.set_device_rows(&sample_devices);
    pump_gtk_events(160);

    if let Ok(ppm_path) = std::env::var("BDR_QA_PPM_OUT") {
        if let Ok(mut cap) = X11CaptureBackend::open_default() {
            if let Ok(Some(shot)) = cap.capture_next_dirty() {
                if let Ok(mut f) = std::fs::File::create(&ppm_path) {
                    let _ = write!(f, "P6\n{} {}\n255\n", shot.width, shot.height);
                    let mut rgb = Vec::with_capacity((shot.width * shot.height * 3) as usize);
                    for px in shot.rgba.chunks_exact(4) {
                        rgb.push(px[0]);
                        rgb.push(px[1]);
                        rgb.push(px[2]);
                    }
                    let _ = f.write_all(&rgb);
                }
            }
        }
    }

    let offsets = app_win.device_row_column_x_offsets();
    assert_eq!(offsets.len(), 3, "All 3 device rows must be realized");
    let (badge_x0, title_x0) = offsets[0];
    for (idx, &(bx, tx)) in offsets.iter().enumerate() {
        assert!(
            (bx - badge_x0).abs() < 0.5 && (tx - title_x0).abs() < 0.5,
            "Row {idx} column misaligned: badge={bx} (expected {badge_x0}), title={tx} (expected {title_x0})"
        );
    }

    // 3. Switch across all 5 primary views and test VTE4 terminal + Desktop Mode frame paintable
    for tab in ["devices", "shell", "desktop", "transfer", "settings"] {
        assert!(
            app_win.switch_tab(tab),
            "Tab '{tab}' must exist in main Stack"
        );
        pump_gtk_events(45);
    }

    app_win.switch_tab("shell");
    pump_gtk_events(60);
    app_win.feed_shell_output(b"\x1b[1;36mBANYUX Remote Shell Ready\x1b[0m\r\nbdr-host:~$ ");
    pump_gtk_events(40);
    let (cols, rows) = app_win.vte_dimensions();
    assert!(
        cols >= 20 && rows >= 5,
        "Embedded VTE4 terminal must report positive grid dimensions (got {cols}x{rows})"
    );

    app_win.switch_tab("desktop");
    pump_gtk_events(60);
    let frame = make_test_frame(640, 360);
    app_win.render_remote_frame(&frame);
    pump_gtk_events(60);
    assert_eq!(
        app_win.desktop_paintable_dimensions(),
        Some((640, 360)),
        "Desktop Mode viewer must mount 640x360 Gdk MemoryTexture cleanly"
    );

    // 4. Light theme toggle support
    app_win.set_light_theme(true);
    assert!(app_win.is_light_theme());
    app_win.set_light_theme(false);
    assert!(!app_win.is_light_theme());

    // 5. End-to-End Incoming Phone Pairing Approval via Local Host IPC Modal Dialog!
    app_win.switch_tab("devices");
    pump_gtk_events(40);
    verify_incoming_phone_pairing_approval_via_gtk_ui(&app_win);

    app_win.close();
    pump_gtk_events(40);
    println!(
        "stage7_gtk_client_tests: all GTK4 Stitch UI, VTE4, DesktopView, alignment & IPC pairing approval checks passed"
    );
}

fn collect_descendants(root: &gtk4::Widget, out: &mut Vec<gtk4::Widget>) {
    out.push(root.clone());
    let mut child = root.first_child();
    while let Some(c) = child {
        collect_descendants(&c, out);
        child = c.next_sibling();
    }
}

fn find_button_with_label(root: &gtk4::Window, want: &str) -> Option<gtk4::Button> {
    let mut all = Vec::new();
    collect_descendants(root.upcast_ref::<gtk4::Widget>(), &mut all);
    for w in all {
        if let Ok(b) = w.downcast::<gtk4::Button>() {
            if b.label().as_deref() == Some(want) {
                return Some(b);
            }
        }
    }
    None
}

fn find_ticket_code_in_window(root: &gtk4::Window) -> Option<String> {
    let mut all = Vec::new();
    collect_descendants(root.upcast_ref::<gtk4::Widget>(), &mut all);
    for w in all {
        if w.has_css_class("bdr-code-pill") {
            if let Ok(lbl) = w.downcast::<gtk4::Label>() {
                let txt = lbl.text().trim().to_string();
                if txt.len() == 9 && txt.as_bytes()[4] == b'-' && !txt.contains('·') {
                    return Some(txt);
                }
            }
        }
    }
    None
}

fn verify_incoming_phone_pairing_approval_via_gtk_ui(app_win: &RemoteAppWindow) {
    let tmp = tempfile::tempdir().expect("tempdir for IPC pairing test");
    let prev_xdg_rt = std::env::var_os("XDG_RUNTIME_DIR");
    std::env::set_var("XDG_RUNTIME_DIR", tmp.path());

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    let store = ConfigStore::open(tmp.path().join("cfg")).expect("store");
    let audit = SecurityAuditLog::open(tmp.path().join("logs/security.log")).expect("audit");
    let host_id = IdentityStore::load_or_create_file_only(&tmp.path().join("hid")).expect("hid");
    let friend_phone_id =
        IdentityStore::load_or_create_file_only(&tmp.path().join("phone_id")).expect("phone_id");

    let sock_path = tmp.path().join("banyux-remote/host.sock");
    let (addr, srv_task, ipc_task) = rt.block_on(async {
        let server = HostServer::bind_with_store(([127, 0, 0, 1], 0).into(), host_id, store, audit)
            .await
            .expect("bind host server without CLI approver");
        let addr = server.local_addr();
        let ctrl = server.controller();
        let ipc = HostIpcServer::bind(&sock_path, ctrl).expect("bind host.sock");
        let ipc_t = tokio::spawn(async move { ipc.serve().await });
        let srv_t = tokio::spawn(async move { server.serve().await });
        (addr, srv_t, ipc_t)
    });

    // Click "New Code" in `banyux-remote-gtk`!
    let new_code_btn =
        find_button_with_label(app_win.gtk_window(), "New Code").expect("find 'New Code' button");
    new_code_btn.emit_clicked();

    let mut issued_code = None;
    for _ in 0..20 {
        pump_gtk_events(40);
        if let Some(c) = find_ticket_code_in_window(app_win.gtk_window()) {
            issued_code = Some(c);
            break;
        }
    }
    let code = issued_code.expect("Clicking 'New Code' must display 9-char XXXX-XXXX code");

    // Friend's Android phone submits the pairing code over TLS 1.3 ALPN_PAIR
    let pair_join = rt.spawn(async move {
        RemoteClientSession::pair_with_code(addr, &friend_phone_id, "Friend-Xiaomi-Phone", &code)
            .await
    });

    // `banyux-remote-gtk` must detect `ListPendingPairings` and pop up the Approval Dialog!
    let mut approve_btn_opt = None;
    for _ in 0..35 {
        pump_gtk_events(50);
        for top in gtk4::Window::list_toplevels() {
            if let Ok(win) = top.downcast::<gtk4::Window>() {
                if win.is_visible() {
                    if let Some(btn) = find_button_with_label(&win, "Approve & Trust") {
                        approve_btn_opt = Some(btn);
                        break;
                    }
                }
            }
        }
        if approve_btn_opt.is_some() {
            break;
        }
    }

    let approve_btn = approve_btn_opt.expect(
        "banyux-remote-gtk never opened an 'Approve & Trust' dialog for the incoming phone pairing request!",
    );
    approve_btn.emit_clicked();
    pump_gtk_events(120);

    let outcome = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(3), pair_join).await })
        .expect("pair_join completed within 3s")
        .expect("join ok")
        .expect("Friend phone pairing must succeed once host owner clicks 'Approve & Trust'");

    let expected_default_perms = PermissionsMask::SHELL
        | PermissionsMask::DESKTOP_VIEW
        | PermissionsMask::DESKTOP_INPUT
        | PermissionsMask::FILE_READ
        | PermissionsMask::FILE_WRITE
        | PermissionsMask::CLIPBOARD;
    assert_eq!(
        outcome.granted_permissions, expected_default_perms,
        "Approved phone must receive full standard remote permissions (0x3F)"
    );

    srv_task.abort();
    ipc_task.abort();
    if let Some(prev) = prev_xdg_rt {
        std::env::set_var("XDG_RUNTIME_DIR", prev);
    } else {
        std::env::remove_var("XDG_RUNTIME_DIR");
    }
}
