// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::vte_ffi::VteTerminalWidget;
use gtk4::prelude::*;

#[derive(Clone)]
pub struct ShellView {
    root: gtk4::Box,
    pub endpoint_entry: gtk4::Entry,
    pub spki_entry: gtk4::Entry,
    pub connect_btn: gtk4::Button,
    pub disconnect_btn: gtk4::Button,
    pub status_label: gtk4::Label,
    pub terminal: VteTerminalWidget,
}

impl ShellView {
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        root.add_css_class("bdr-page");
        root.set_hexpand(true);
        root.set_vexpand(true);

        let toolbar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        toolbar.add_css_class("bdr-card");

        let mode_badge = gtk4::Label::new(Some("SHELL ONLY · ZERO VIDEO OVERHEAD"));
        mode_badge.add_css_class("bdr-perm-chip");

        let endpoint_entry = gtk4::Entry::new();
        endpoint_entry.add_css_class("bdr-entry");
        endpoint_entry.set_placeholder_text(Some("Host IP:Port (e.g. 100.84.12.9:49420)"));
        endpoint_entry.set_hexpand(true);

        let spki_entry = gtk4::Entry::new();
        spki_entry.add_css_class("bdr-entry");
        spki_entry.set_placeholder_text(Some("Pinned Host SPKI SHA-256 (auto from paired list)"));
        spki_entry.set_width_chars(24);

        let connect_btn = gtk4::Button::with_label("Open PTY Shell");
        connect_btn.add_css_class("bdr-btn-primary");

        let disconnect_btn = gtk4::Button::with_label("Close Shell");
        disconnect_btn.add_css_class("bdr-btn-danger");

        let status_label = gtk4::Label::new(Some("Disconnected"));
        status_label.add_css_class("bdr-muted");

        toolbar.append(&mode_badge);
        toolbar.append(&endpoint_entry);
        toolbar.append(&spki_entry);
        toolbar.append(&connect_btn);
        toolbar.append(&disconnect_btn);
        toolbar.append(&status_label);

        let term_frame = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        term_frame.add_css_class("bdr-terminal-frame");
        term_frame.set_hexpand(true);
        term_frame.set_vexpand(true);

        let terminal = VteTerminalWidget::new();
        term_frame.append(terminal.widget());

        root.append(&toolbar);
        root.append(&term_frame);

        Self {
            root,
            endpoint_entry,
            spki_entry,
            connect_btn,
            disconnect_btn,
            status_label,
            terminal,
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }
}

impl Default for ShellView {
    fn default() -> Self {
        Self::new()
    }
}
