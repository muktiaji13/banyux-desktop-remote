// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use gtk4::prelude::*;
use remote_backends::probe::probe_desktop_session;
use remote_core::network::discover_network_interfaces;

#[derive(Clone)]
pub struct SettingsView {
    root: gtk4::Box,
    pub port_entry: gtk4::Entry,
    pub allow_locked_switch: gtk4::Switch,
    pub allow_all_ifaces_switch: gtk4::Switch,
    pub query_ipc_btn: gtk4::Button,
    pub ipc_status_label: gtk4::Label,
}

impl SettingsView {
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.set_hexpand(true);
        root.set_vexpand(true);

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        content.add_css_class("bdr-page");
        content.set_hexpand(true);
        content.set_vexpand(true);

        let caps = probe_desktop_session();

        let env_card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        env_card.add_css_class("bdr-card");

        let env_hdr = gtk4::Label::new(Some("Local Session & Display Backend Diagnostics"));
        env_hdr.add_css_class("bdr-section-title");
        env_hdr.set_xalign(0.0);

        let env_summary = gtk4::Label::new(Some(&format!(
            "Desktop: {} · Display Server: {:?} · Capture: {} · Input: {}",
            caps.desktop_env,
            caps.display_server,
            if caps.capture_supported {
                "Supported (X11 MIT-SHM + XDamage)"
            } else {
                "Disabled"
            },
            if caps.input_supported {
                "Supported (X11 XTest)"
            } else {
                "Disabled"
            }
        )));
        env_summary.add_css_class("bdr-row-title");
        env_summary.set_xalign(0.0);
        env_summary.set_wrap(true);
        env_summary.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

        let env_note = gtk4::Label::new(Some(&caps.backend_note));
        env_note.add_css_class("bdr-muted");
        env_note.set_xalign(0.0);
        env_note.set_wrap(true);

        let endpoints_txt = match discover_network_interfaces() {
            Ok(ifaces) if !ifaces.is_empty() => ifaces
                .iter()
                .map(|i| {
                    let addrs = i
                        .addrs
                        .iter()
                        .map(|a| format!("{a}:49420"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{} ({} · {})", addrs, i.name, i.kind.label())
                })
                .collect::<Vec<_>>()
                .join("  |  "),
            _ => "127.0.0.1:49420 (Loopback)".to_string(),
        };
        let ep_lbl = gtk4::Label::new(Some(&format!("Detected Local Interfaces: {endpoints_txt}")));
        ep_lbl.add_css_class("bdr-muted");
        ep_lbl.set_xalign(0.0);
        ep_lbl.set_wrap(true);

        env_card.append(&env_hdr);
        env_card.append(&env_summary);
        env_card.append(&env_note);
        env_card.append(&ep_lbl);

        // Security & Host Policy Card
        let policy_card = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        policy_card.add_css_class("bdr-card");

        let pol_hdr = gtk4::Label::new(Some("Host Service Security & Network Policy"));
        pol_hdr.add_css_class("bdr-section-title");
        pol_hdr.set_xalign(0.0);

        let port_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let port_lbl = gtk4::Label::new(Some("Single TLS 1.3 TCP Listen Port:"));
        port_lbl.set_xalign(0.0);
        port_lbl.set_hexpand(true);
        let port_entry = gtk4::Entry::new();
        port_entry.add_css_class("bdr-entry");
        port_entry.set_text("49420");
        port_entry.set_width_chars(8);
        port_row.append(&port_lbl);
        port_row.append(&port_entry);

        let lock_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let lock_lbl = gtk4::Label::new(Some(
            "Allow Desktop Mode on same-VT X11 screen locker (blocked on separate greeter VT)",
        ));
        lock_lbl.set_xalign(0.0);
        lock_lbl.set_hexpand(true);
        lock_lbl.set_wrap(true);
        lock_lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        let allow_locked_switch = gtk4::Switch::new();
        allow_locked_switch.set_active(true);
        lock_row.append(&lock_lbl);
        lock_row.append(&allow_locked_switch);

        let bind_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let bind_lbl = gtk4::Label::new(Some(
            "Permit binding 0.0.0.0 / :: (Default OFF: binds explicit VPN overlay & LAN interfaces only)",
        ));
        bind_lbl.set_xalign(0.0);
        bind_lbl.set_hexpand(true);
        bind_lbl.set_wrap(true);
        bind_lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        let allow_all_ifaces_switch = gtk4::Switch::new();
        allow_all_ifaces_switch.set_active(false);
        bind_row.append(&bind_lbl);
        bind_row.append(&allow_all_ifaces_switch);

        policy_card.append(&pol_hdr);
        policy_card.append(&port_row);
        policy_card.append(&lock_row);
        policy_card.append(&bind_row);

        // Local Unix Socket IPC Card
        let ipc_card = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        ipc_card.add_css_class("bdr-card");

        let ipc_status_label = gtk4::Label::new(Some(
            "Local Host Daemon (systemd --user banyux-remote-host.service): disabled by default",
        ));
        ipc_status_label.add_css_class("bdr-muted");
        ipc_status_label.set_xalign(0.0);
        ipc_status_label.set_hexpand(true);
        ipc_status_label.set_wrap(true);
        ipc_status_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

        let query_ipc_btn = gtk4::Button::with_label("Check Local Host IPC");
        query_ipc_btn.add_css_class("bdr-btn-ghost");

        ipc_card.append(&ipc_status_label);
        ipc_card.append(&query_ipc_btn);

        content.append(&env_card);
        content.append(&policy_card);
        content.append(&ipc_card);

        let scroller = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .propagate_natural_width(false)
            .hexpand(true)
            .vexpand(true)
            .child(&content)
            .build();
        root.append(&scroller);

        Self {
            root,
            port_entry,
            allow_locked_switch,
            allow_all_ifaces_switch,
            query_ipc_btn,
            ipc_status_label,
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }
}

impl Default for SettingsView {
    fn default() -> Self {
        Self::new()
    }
}
