// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use gtk4::prelude::*;
use remote_core::transfer::OverwritePolicy;

#[derive(Clone)]
pub struct TransferView {
    root: gtk4::Box,
    pub endpoint_entry: gtk4::Entry,
    pub spki_entry: gtk4::Entry,
    pub local_upload_entry: gtk4::Entry,
    pub overwrite_dropdown: gtk4::DropDown,
    pub upload_btn: gtk4::Button,
    pub remote_download_entry: gtk4::Entry,
    pub local_save_entry: gtk4::Entry,
    pub download_btn: gtk4::Button,
    pub progress_bar: gtk4::ProgressBar,
    pub status_label: gtk4::Label,
}

impl TransferView {
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.set_hexpand(true);
        root.set_vexpand(true);

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        content.add_css_class("bdr-page");
        content.set_hexpand(true);
        content.set_vexpand(true);

        let target_card = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        target_card.add_css_class("bdr-card");

        let target_lbl = gtk4::Label::new(Some("Target Host:"));
        target_lbl.add_css_class("bdr-section-title");

        let endpoint_entry = gtk4::Entry::new();
        endpoint_entry.add_css_class("bdr-entry");
        endpoint_entry.set_placeholder_text(Some("Host IP:Port"));
        endpoint_entry.set_hexpand(true);

        let spki_entry = gtk4::Entry::new();
        spki_entry.add_css_class("bdr-entry");
        spki_entry.set_placeholder_text(Some("Pinned Host SPKI SHA-256"));
        spki_entry.set_width_chars(24);

        target_card.append(&target_lbl);
        target_card.append(&endpoint_entry);
        target_card.append(&spki_entry);

        // Upload Card
        let upload_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        upload_card.add_css_class("bdr-card");

        let up_hdr = gtk4::Label::new(Some(
            "Encrypted Upload (64 KiB Chunks · O_NOFOLLOW Sandbox · SHA-256 Verified)",
        ));
        up_hdr.add_css_class("bdr-section-title");
        up_hdr.set_xalign(0.0);
        up_hdr.set_wrap(true);
        up_hdr.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

        let up_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let local_upload_entry = gtk4::Entry::new();
        local_upload_entry.add_css_class("bdr-entry");
        local_upload_entry.set_placeholder_text(Some("/path/to/local/file.tar.zst"));
        local_upload_entry.set_hexpand(true);

        let overwrite_dropdown =
            gtk4::DropDown::from_strings(&["Auto-Rename", "Reject if Exists", "Overwrite"]);
        overwrite_dropdown.set_selected(0);

        let upload_btn = gtk4::Button::with_label("Upload to Host");
        upload_btn.add_css_class("bdr-btn-primary");

        up_row.append(&local_upload_entry);
        up_row.append(&overwrite_dropdown);
        up_row.append(&upload_btn);

        upload_card.append(&up_hdr);
        upload_card.append(&up_row);

        // Download Card
        let download_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        download_card.add_css_class("bdr-card");

        let down_hdr = gtk4::Label::new(Some(
            "Encrypted Download (Allowed Share Roots · Dotdir Guarded)",
        ));
        down_hdr.add_css_class("bdr-section-title");
        down_hdr.set_xalign(0.0);
        down_hdr.set_wrap(true);
        down_hdr.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

        let down_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let remote_download_entry = gtk4::Entry::new();
        remote_download_entry.add_css_class("bdr-entry");
        remote_download_entry.set_placeholder_text(Some("Relative path on host (e.g. report.pdf)"));
        remote_download_entry.set_hexpand(true);

        let local_save_entry = gtk4::Entry::new();
        local_save_entry.add_css_class("bdr-entry");
        local_save_entry.set_placeholder_text(Some("Local save path"));
        local_save_entry.set_hexpand(true);

        let download_btn = gtk4::Button::with_label("Download File");
        download_btn.add_css_class("bdr-btn-ghost");

        down_row.append(&remote_download_entry);
        down_row.append(&local_save_entry);
        down_row.append(&download_btn);

        download_card.append(&down_hdr);
        download_card.append(&down_row);

        // Progress Card
        let status_card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        status_card.add_css_class("bdr-card");

        let progress_bar = gtk4::ProgressBar::new();
        progress_bar.set_show_text(true);
        progress_bar.set_text(Some("Idle"));

        let status_label = gtk4::Label::new(Some(
            "Default host destination: ~/Downloads/BanyuxRemote · Partial .part files auto-cleaned on cancel",
        ));
        status_label.add_css_class("bdr-muted");
        status_label.set_xalign(0.0);
        status_label.set_wrap(true);
        status_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

        status_card.append(&progress_bar);
        status_card.append(&status_label);

        content.append(&target_card);
        content.append(&upload_card);
        content.append(&download_card);
        content.append(&status_card);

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
            endpoint_entry,
            spki_entry,
            local_upload_entry,
            overwrite_dropdown,
            upload_btn,
            remote_download_entry,
            local_save_entry,
            download_btn,
            progress_bar,
            status_label,
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    pub fn selected_overwrite_policy(&self) -> OverwritePolicy {
        match self.overwrite_dropdown.selected() {
            1 => OverwritePolicy::RejectIfExists,
            2 => OverwritePolicy::OverwriteConfirmed,
            _ => OverwritePolicy::RenameUnique,
        }
    }
}

impl Default for TransferView {
    fn default() -> Self {
        Self::new()
    }
}
