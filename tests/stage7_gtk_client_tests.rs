// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::ui::{load_banyux_remote_css, DeviceRowModel, RemoteAppWindow};
use gtk4::glib;
use remote_backends::codec::DecodedRgbaFrame;
use remote_backends::x11_capture::X11CaptureBackend;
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

    app_win.close();
    pump_gtk_events(40);
    println!(
        "stage7_gtk_client_tests: all GTK4 Stitch UI, VTE4, DesktopView & alignment checks passed"
    );
}
