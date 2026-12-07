// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use std::process::{Command, Stdio};

pub fn probe_wayland_portal_summary() -> String {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return "D-Bus session bus unavailable".to_string();
    }
    let portal_present = Command::new("gdbus")
        .args([
            "introspect",
            "--session",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            o.status.success() && s.contains("ScreenCast")
        })
        .unwrap_or(false);

    if portal_present {
        "org.freedesktop.portal.ScreenCast detected via D-Bus".to_string()
    } else {
        "org.freedesktop.portal.ScreenCast not advertised".to_string()
    }
}
