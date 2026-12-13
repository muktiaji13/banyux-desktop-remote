// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::ui::{load_banyux_remote_css, DeviceRowModel, RemoteAppWindow};
use gtk4::glib;
use gtk4::prelude::*;
use remote_core::fs_safe::ensure_current_process_not_root;
use remote_core::permissions::PermissionsMask;
use std::process::ExitCode;
use std::time::Duration;

fn main() -> ExitCode {
    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--version" || arg == "-V")
    {
        println!("banyux-remote-gtk {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    if let Err(err) = ensure_current_process_not_root() {
        eprintln!("banyux-remote-gtk security error: {err}");
        return ExitCode::from(2);
    }

    if std::env::var_os("GSK_RENDERER").is_none() {
        std::env::set_var("GSK_RENDERER", "cairo");
    }

    let raw_args: Vec<String> = std::env::args().collect();
    let demo_qa = raw_args.iter().any(|a| a == "--qa-showcase");

    let app = gtk4::Application::builder()
        .application_id("org.banyux.DesktopRemote")
        .build();

    app.connect_startup(|_| {
        load_banyux_remote_css();
    });

    app.connect_activate(move |app| {
        let win = RemoteAppWindow::new_for_app(app);
        if demo_qa {
            win.set_device_rows(&[
                DeviceRowModel {
                    device_id: "bdr-8a41f09c2b1e7701".to_string(),
                    name: "Kampus ThinkPad X1 (Arch Linux)".to_string(),
                    endpoint: "100.84.12.9:49420 · Tailscale VPN".to_string(),
                    permissions: PermissionsMask::SHELL
                        | PermissionsMask::DESKTOP_VIEW
                        | PermissionsMask::DESKTOP_INPUT,
                    online: true,
                },
                DeviceRowModel {
                    device_id: "bdr-3c92b40e117aa509".to_string(),
                    name: "BANYUX Kos Workstation".to_string(),
                    endpoint: "192.168.1.44:49420 · Local LAN".to_string(),
                    permissions: PermissionsMask::SHELL
                        | PermissionsMask::FILE_READ
                        | PermissionsMask::FILE_WRITE,
                    online: true,
                },
                DeviceRowModel {
                    device_id: "bdr-7f19d04a8832c614".to_string(),
                    name: "Android Termux Pocket Shell".to_string(),
                    endpoint: "10.77.0.15:49420 · WireGuard".to_string(),
                    permissions: PermissionsMask::SHELL,
                    online: false,
                },
            ]);
            let win_quit = win.clone();
            glib::timeout_add_local_once(Duration::from_millis(1600), move || {
                win_quit.close();
            });
        }
        if !demo_qa {
            win.gtk_window().maximize();
        }
        win.present();
    });

    let gtk_args: Vec<String> = raw_args
        .into_iter()
        .filter(|a| a != "--qa-showcase")
        .collect();
    let code = app.run_with_args(&gtk_args);
    ExitCode::from(code.value() as u8)
}
