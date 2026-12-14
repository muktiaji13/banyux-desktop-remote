// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use gtk4::prelude::*;
use remote_core::permissions::PermissionsMask;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct DeviceRowModel {
    pub device_id: String,
    pub name: String,
    pub endpoint: String,
    pub permissions: PermissionsMask,
    pub online: bool,
}

#[derive(Clone)]
struct RowGeometryRefs {
    badge: gtk4::CenterBox,
    title: gtk4::Label,
}

type DeviceActionSlot = Rc<RefCell<Option<Box<dyn Fn(DeviceRowModel)>>>>;
type RevokeActionSlot = Rc<RefCell<Option<Box<dyn Fn(String)>>>>;

#[derive(Clone)]
pub struct DevicesView {
    root: gtk4::Box,
    list_box: gtk4::ListBox,
    pub addr_entry: gtk4::Entry,
    pub code_entry: gtk4::Entry,
    pub pair_btn: gtk4::Button,
    pub confirm_sas_btn: gtk4::Button,
    pub gen_ticket_btn: gtk4::Button,
    pub ticket_label: gtk4::Label,
    pub feedback_label: gtk4::Label,
    row_refs: Rc<RefCell<Vec<RowGeometryRefs>>>,
    on_open_shell: DeviceActionSlot,
    on_open_desktop: DeviceActionSlot,
    on_revoke: RevokeActionSlot,
}

impl DevicesView {
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        root.add_css_class("bdr-page");
        root.set_hexpand(true);
        root.set_vexpand(true);

        // Top Grid: Pair Remote Host + Local Host Pairing Code Generator
        let top_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 14);
        top_row.set_homogeneous(false);

        let pair_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        pair_card.add_css_class("bdr-card");
        pair_card.set_hexpand(true);

        let pair_hdr = gtk4::Label::new(Some("Connect & Pair Remote Linux Host"));
        pair_hdr.add_css_class("bdr-section-title");
        pair_hdr.set_xalign(0.0);
        let pair_sub = gtk4::Label::new(Some(
            "Mutual TLS 1.3 Ed25519 SPKI pinning · LAN or WireGuard/Tailscale overlay",
        ));
        pair_sub.add_css_class("bdr-muted");
        pair_sub.set_xalign(0.0);
        pair_sub.set_wrap(true);
        pair_sub.set_wrap_mode(gtk4::pango::WrapMode::WordChar);

        let form_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let addr_entry = gtk4::Entry::new();
        addr_entry.add_css_class("bdr-entry");
        addr_entry.set_placeholder_text(Some("100.x.y.z:49420 or 192.168.1.x:49420"));
        addr_entry.set_hexpand(true);

        let code_entry = gtk4::Entry::new();
        code_entry.add_css_class("bdr-entry");
        code_entry.set_placeholder_text(Some("XXXX-XXXX"));
        code_entry.set_width_chars(11);

        let pair_btn = gtk4::Button::with_label("Pair & Pin");
        pair_btn.add_css_class("bdr-btn-primary");

        let confirm_sas_btn = gtk4::Button::with_label("Confirm SAS");
        confirm_sas_btn.add_css_class("bdr-btn-ghost");
        confirm_sas_btn.set_visible(false);

        form_row.append(&addr_entry);
        form_row.append(&code_entry);
        form_row.append(&pair_btn);
        form_row.append(&confirm_sas_btn);

        pair_card.append(&pair_hdr);
        pair_card.append(&pair_sub);
        pair_card.append(&form_row);

        // Local Host Ticket Card
        let host_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        host_card.add_css_class("bdr-card");
        host_card.set_size_request(248, -1);

        let host_hdr = gtk4::Label::new(Some("This Machine (Host Access)"));
        host_hdr.add_css_class("bdr-section-title");
        host_hdr.set_xalign(0.0);

        let host_sub = gtk4::Label::new(Some("Single-use 180s TLS-exporter code"));
        host_sub.add_css_class("bdr-muted");
        host_sub.set_xalign(0.0);

        let ticket_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let ticket_label = gtk4::Label::new(Some("---- · ----"));
        ticket_label.add_css_class("bdr-code-pill");
        ticket_label.set_xalign(0.5);
        ticket_label.set_hexpand(true);

        let gen_ticket_btn = gtk4::Button::with_label("New Code");
        gen_ticket_btn.add_css_class("bdr-btn-ghost");

        ticket_row.append(&ticket_label);
        ticket_row.append(&gen_ticket_btn);

        host_card.append(&host_hdr);
        host_card.append(&host_sub);
        host_card.append(&ticket_row);

        top_row.append(&pair_card);
        top_row.append(&host_card);

        // Paired Devices Card
        let list_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        list_card.add_css_class("bdr-card");
        list_card.set_hexpand(true);
        list_card.set_vexpand(true);

        let list_hdr_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let list_hdr = gtk4::Label::new(Some("Trusted & Paired Devices"));
        list_hdr.add_css_class("bdr-section-title");
        list_hdr.set_xalign(0.0);
        list_hdr.set_hexpand(true);

        let feedback_label = gtk4::Label::new(Some("Ready · 0 idle background timers"));
        feedback_label.add_css_class("bdr-muted");
        feedback_label.set_xalign(1.0);
        list_hdr_row.append(&list_hdr);
        list_hdr_row.append(&feedback_label);

        let scroller = gtk4::ScrolledWindow::new();
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_propagate_natural_width(false);
        scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

        let list_box = gtk4::ListBox::new();
        list_box.add_css_class("bdr-device-list");
        list_box.set_selection_mode(gtk4::SelectionMode::None);
        scroller.set_child(Some(&list_box));

        list_card.append(&list_hdr_row);
        list_card.append(&scroller);

        root.append(&top_row);
        root.append(&list_card);

        Self {
            root,
            list_box,
            addr_entry,
            code_entry,
            pair_btn,
            confirm_sas_btn,
            gen_ticket_btn,
            ticket_label,
            feedback_label,
            row_refs: Rc::new(RefCell::new(Vec::new())),
            on_open_shell: Rc::new(RefCell::new(None)),
            on_open_desktop: Rc::new(RefCell::new(None)),
            on_revoke: Rc::new(RefCell::new(None)),
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    pub fn connect_open_shell<F: Fn(DeviceRowModel) + 'static>(&self, cb: F) {
        *self.on_open_shell.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_open_desktop<F: Fn(DeviceRowModel) + 'static>(&self, cb: F) {
        *self.on_open_desktop.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_revoke<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_revoke.borrow_mut() = Some(Box::new(cb));
    }

    pub fn set_rows(&self, devices: &[DeviceRowModel]) {
        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }
        self.row_refs.borrow_mut().clear();

        for item in devices {
            let row = gtk4::ListBoxRow::new();
            row.add_css_class("bdr-device-row");
            row.set_selectable(false);
            row.set_activatable(false);

            let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
            hbox.set_hexpand(true);
            hbox.set_valign(gtk4::Align::Center);

            // Non-expanding fixed 40x40 CenterBox badge so every row aligns to sub-pixel 0.0!
            let badge = gtk4::CenterBox::new();
            badge.add_css_class("bdr-icon-badge");
            badge.set_hexpand(false);
            badge.set_vexpand(false);
            badge.set_halign(gtk4::Align::Start);
            badge.set_valign(gtk4::Align::Center);
            badge.set_size_request(40, 40);

            let icon = gtk4::Image::from_icon_name("computer-symbolic");
            icon.set_pixel_size(18);
            icon.set_hexpand(false);
            badge.set_center_widget(Some(&icon));

            let text_col = gtk4::Box::new(gtk4::Orientation::Vertical, 3);
            text_col.set_hexpand(true);
            text_col.set_halign(gtk4::Align::Fill);
            text_col.set_valign(gtk4::Align::Center);

            let title = gtk4::Label::new(Some(&item.name));
            title.add_css_class("bdr-row-title");
            title.set_xalign(0.0);
            title.set_halign(gtk4::Align::Fill);
            title.set_ellipsize(gtk4::pango::EllipsizeMode::End);

            let sub = gtk4::Label::new(Some(&format!("{} · {}", item.device_id, item.endpoint)));
            sub.add_css_class("bdr-row-sub");
            sub.set_xalign(0.0);
            sub.set_halign(gtk4::Align::Fill);
            sub.set_single_line_mode(true);
            sub.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);

            text_col.append(&title);
            text_col.append(&sub);

            let chips_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
            chips_box.set_valign(gtk4::Align::Center);
            for (flag, label) in [
                (PermissionsMask::SHELL, "Shell"),
                (PermissionsMask::DESKTOP_VIEW, "Desktop"),
                (PermissionsMask::DESKTOP_INPUT, "Input"),
                (PermissionsMask::FILE_READ, "Files"),
            ] {
                if item.permissions.contains(flag) {
                    let chip = gtk4::Label::new(Some(label));
                    chip.add_css_class("bdr-perm-chip");
                    chips_box.append(&chip);
                }
            }

            let state_lbl = gtk4::Label::new(Some(if item.online {
                "● Ready"
            } else {
                "○ Saved"
            }));
            state_lbl.add_css_class(if item.online {
                "bdr-dot-online"
            } else {
                "bdr-dot-offline"
            });

            let actions_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            actions_box.set_valign(gtk4::Align::Center);

            let shell_btn = gtk4::Button::with_label("Shell");
            shell_btn.add_css_class("bdr-btn-ghost");
            let item_shell = item.clone();
            let cb_shell = Rc::clone(&self.on_open_shell);
            shell_btn.connect_clicked(move |_| {
                if let Some(f) = cb_shell.borrow().as_ref() {
                    f(item_shell.clone());
                }
            });

            let desk_btn = gtk4::Button::with_label("Desktop");
            desk_btn.add_css_class("bdr-btn-primary");
            let item_desk = item.clone();
            let cb_desk = Rc::clone(&self.on_open_desktop);
            desk_btn.connect_clicked(move |_| {
                if let Some(f) = cb_desk.borrow().as_ref() {
                    f(item_desk.clone());
                }
            });

            let rev_btn = gtk4::Button::with_label("Revoke");
            rev_btn.add_css_class("bdr-btn-danger");
            let dev_id = item.device_id.clone();
            let cb_rev = Rc::clone(&self.on_revoke);
            rev_btn.connect_clicked(move |_| {
                if let Some(f) = cb_rev.borrow().as_ref() {
                    f(dev_id.clone());
                }
            });

            actions_box.append(&shell_btn);
            actions_box.append(&desk_btn);
            actions_box.append(&rev_btn);

            hbox.append(&badge);
            hbox.append(&text_col);
            hbox.append(&chips_box);
            hbox.append(&state_lbl);
            hbox.append(&actions_box);

            row.set_child(Some(&hbox));
            self.list_box.append(&row);
            self.row_refs
                .borrow_mut()
                .push(RowGeometryRefs { badge, title });
        }
    }

    pub fn row_column_x_offsets(&self) -> Vec<(f32, f32)> {
        let refs = self.row_refs.borrow();
        let mut out = Vec::with_capacity(refs.len());
        for r in refs.iter() {
            let bx = r
                .badge
                .compute_bounds(&self.list_box)
                .map_or(0.0, |b| b.x());
            let tx = r
                .title
                .compute_bounds(&self.list_box)
                .map_or(0.0, |b| b.x());
            out.push((bx, tx));
        }
        out
    }
}

impl Default for DevicesView {
    fn default() -> Self {
        Self::new()
    }
}
