// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use gtk4::gdk;
use gtk4::glib;
use gtk4::glib::translate::IntoGlib;
use gtk4::prelude::*;
use remote_backends::codec::{CodecKind, DecodedRgbaFrame};
use remote_core::protocol::InputEvent;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type InputCallbackSlot = Rc<RefCell<Option<Box<dyn Fn(InputEvent)>>>>;

#[derive(Clone)]
pub struct DesktopView {
    root: gtk4::Box,
    pub endpoint_entry: gtk4::Entry,
    pub spki_entry: gtk4::Entry,
    pub codec_dropdown: gtk4::DropDown,
    pub scale_dropdown: gtk4::DropDown,
    pub input_toggle: gtk4::ToggleButton,
    pub connect_btn: gtk4::Button,
    pub disconnect_btn: gtk4::Button,
    pub clip_btn: gtk4::Button,
    pub stats_label: gtk4::Label,
    picture: gtk4::Picture,
    frame_size: Rc<Cell<Option<(u32, u32)>>>,
    on_input: InputCallbackSlot,
}

impl DesktopView {
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        root.add_css_class("bdr-page");
        root.set_hexpand(true);
        root.set_vexpand(true);

        let toolbar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        toolbar.add_css_class("bdr-card");

        let endpoint_entry = gtk4::Entry::new();
        endpoint_entry.add_css_class("bdr-entry");
        endpoint_entry.set_placeholder_text(Some("Host IP:Port"));
        endpoint_entry.set_hexpand(true);

        let spki_entry = gtk4::Entry::new();
        spki_entry.add_css_class("bdr-entry");
        spki_entry.set_placeholder_text(Some("Pinned Host SPKI SHA-256"));
        spki_entry.set_width_chars(18);

        let codec_dropdown =
            gtk4::DropDown::from_strings(&["DirtyTiles (Low CPU)", "OpenH264 (Stream)"]);
        codec_dropdown.set_selected(0);

        let scale_dropdown = gtk4::DropDown::from_strings(&["100%", "75%", "50%"]);
        scale_dropdown.set_selected(0);

        let input_toggle = gtk4::ToggleButton::with_label("Control Input");
        input_toggle.add_css_class("bdr-btn-ghost");
        input_toggle.set_active(true);

        let clip_btn = gtk4::Button::with_label("Push Clipboard");
        clip_btn.add_css_class("bdr-btn-ghost");

        let connect_btn = gtk4::Button::with_label("Start Stream");
        connect_btn.add_css_class("bdr-btn-primary");

        let disconnect_btn = gtk4::Button::with_label("Stop");
        disconnect_btn.add_css_class("bdr-btn-danger");

        let stats_label = gtk4::Label::new(Some("Idle · 0 B/s"));
        stats_label.add_css_class("bdr-muted");

        toolbar.append(&endpoint_entry);
        toolbar.append(&spki_entry);
        toolbar.append(&codec_dropdown);
        toolbar.append(&scale_dropdown);
        toolbar.append(&input_toggle);
        toolbar.append(&clip_btn);
        toolbar.append(&connect_btn);
        toolbar.append(&disconnect_btn);
        toolbar.append(&stats_label);

        let viewport = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        viewport.add_css_class("bdr-viewport-frame");
        viewport.set_hexpand(true);
        viewport.set_vexpand(true);

        let picture = gtk4::Picture::new();
        picture.set_content_fit(gtk4::ContentFit::Contain);
        picture.set_can_shrink(true);
        picture.set_hexpand(true);
        picture.set_vexpand(true);
        picture.set_focusable(true);
        viewport.append(&picture);

        root.append(&toolbar);
        root.append(&viewport);

        let frame_size = Rc::new(Cell::new(None));
        let on_input: InputCallbackSlot = Rc::new(RefCell::new(None));

        // Pointer motion controller -> normalized 0..=65535 aspect-aware coordinates
        let motion = gtk4::EventControllerMotion::new();
        let pic_m = picture.clone();
        let fs_m = Rc::clone(&frame_size);
        let toggle_m = input_toggle.clone();
        let cb_m = Rc::clone(&on_input);
        motion.connect_motion(move |_, x, y| {
            if !toggle_m.is_active() {
                return;
            }
            if let Some((xn, yn)) = map_widget_coords_to_norm(&pic_m, fs_m.get(), x, y) {
                if let Some(f) = cb_m.borrow().as_ref() {
                    f(InputEvent::Move {
                        x_norm: xn,
                        y_norm: yn,
                        monitor: 0,
                    });
                }
            }
        });
        picture.add_controller(motion);

        // Mouse click controller
        let click = gtk4::GestureClick::new();
        click.set_button(0);
        let pic_c = picture.clone();
        let toggle_c = input_toggle.clone();
        let cb_c = Rc::clone(&on_input);
        click.connect_pressed(move |gest, _, _, _| {
            pic_c.grab_focus();
            if !toggle_c.is_active() {
                return;
            }
            let btn = map_gdk_button_to_x11(gest.current_button());
            if let Some(f) = cb_c.borrow().as_ref() {
                f(InputEvent::Button {
                    button: btn,
                    pressed: true,
                });
            }
        });
        let toggle_cr = input_toggle.clone();
        let cb_cr = Rc::clone(&on_input);
        click.connect_released(move |gest, _, _, _| {
            if !toggle_cr.is_active() {
                return;
            }
            let btn = map_gdk_button_to_x11(gest.current_button());
            if let Some(f) = cb_cr.borrow().as_ref() {
                f(InputEvent::Button {
                    button: btn,
                    pressed: false,
                });
            }
        });
        picture.add_controller(click);

        // Scroll controller
        let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
        let toggle_s = input_toggle.clone();
        let cb_s = Rc::clone(&on_input);
        scroll.connect_scroll(move |_, dx, dy| {
            if !toggle_s.is_active() {
                return glib::Propagation::Proceed;
            }
            let sx = (dx.round() as i16).clamp(-8, 8);
            let sy = (dy.round() as i16).clamp(-8, 8);
            if (sx != 0 || sy != 0) && cb_s.borrow().is_some() {
                if let Some(f) = cb_s.borrow().as_ref() {
                    f(InputEvent::Scroll { dx: sx, dy: sy });
                }
            }
            glib::Propagation::Stop
        });
        picture.add_controller(scroll);

        // Keyboard controller (GDK keyvals match X11 KeySyms!)
        let keys = gtk4::EventControllerKey::new();
        let toggle_k = input_toggle.clone();
        let cb_k = Rc::clone(&on_input);
        keys.connect_key_pressed(move |_, keyval, _, _| {
            if !toggle_k.is_active() {
                return glib::Propagation::Proceed;
            }
            if let Some(f) = cb_k.borrow().as_ref() {
                f(InputEvent::Key {
                    keysym: keyval.into_glib(),
                    pressed: true,
                });
            }
            glib::Propagation::Stop
        });
        let toggle_kr = input_toggle.clone();
        let cb_kr = Rc::clone(&on_input);
        keys.connect_key_released(move |_, keyval, _, _| {
            if !toggle_kr.is_active() {
                return;
            }
            if let Some(f) = cb_kr.borrow().as_ref() {
                f(InputEvent::Key {
                    keysym: keyval.into_glib(),
                    pressed: false,
                });
            }
        });
        picture.add_controller(keys);

        Self {
            root,
            endpoint_entry,
            spki_entry,
            codec_dropdown,
            scale_dropdown,
            input_toggle,
            connect_btn,
            disconnect_btn,
            clip_btn,
            stats_label,
            picture,
            frame_size,
            on_input,
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    pub fn selected_codec(&self) -> CodecKind {
        if self.codec_dropdown.selected() == 1 {
            CodecKind::OpenH264
        } else {
            CodecKind::DirtyTiles
        }
    }

    pub fn selected_scale_percent(&self) -> u8 {
        match self.scale_dropdown.selected() {
            1 => 75,
            2 => 50,
            _ => 100,
        }
    }

    pub fn connect_input_event<F: Fn(InputEvent) + 'static>(&self, cb: F) {
        *self.on_input.borrow_mut() = Some(Box::new(cb));
    }

    pub fn render_frame(&self, frame: &DecodedRgbaFrame) {
        let expected_len = (frame.width as usize)
            .saturating_mul(frame.height as usize)
            .saturating_mul(4);
        if frame.width == 0 || frame.height == 0 || frame.rgba.len() < expected_len {
            return;
        }
        let bytes = glib::Bytes::from(&frame.rgba[..expected_len]);
        let tex = gdk::MemoryTexture::new(
            frame.width as i32,
            frame.height as i32,
            gdk::MemoryFormat::R8g8b8a8,
            &bytes,
            (frame.width as usize) * 4,
        );
        self.picture.set_paintable(Some(&tex));
        self.frame_size.set(Some((frame.width, frame.height)));
        self.stats_label
            .set_text(&format!("{}×{} · Live", frame.width, frame.height));
    }

    pub fn paintable_dimensions(&self) -> Option<(u32, u32)> {
        self.picture.paintable().and_then(|p| {
            let w = p.intrinsic_width();
            let h = p.intrinsic_height();
            if w > 0 && h > 0 {
                Some((w as u32, h as u32))
            } else {
                None
            }
        })
    }
}

impl Default for DesktopView {
    fn default() -> Self {
        Self::new()
    }
}

fn map_gdk_button_to_x11(gdk_btn: u32) -> u8 {
    match gdk_btn {
        2 => 2,
        3 => 3,
        8 => 8,
        9 => 9,
        _ => 1,
    }
}

fn map_widget_coords_to_norm(
    pic: &gtk4::Picture,
    remote_dim: Option<(u32, u32)>,
    x: f64,
    y: f64,
) -> Option<(u16, u16)> {
    let (rw, rh) = remote_dim?;
    let ww = f64::from(pic.width().max(1));
    let wh = f64::from(pic.height().max(1));
    let scale = (ww / f64::from(rw)).min(wh / f64::from(rh));
    if scale <= 0.0 {
        return None;
    }
    let drawn_w = f64::from(rw) * scale;
    let drawn_h = f64::from(rh) * scale;
    let pad_x = (ww - drawn_w) * 0.5;
    let pad_y = (wh - drawn_h) * 0.5;
    let rx = ((x - pad_x) / drawn_w).clamp(0.0, 1.0);
    let ry = ((y - pad_y) / drawn_h).clamp(0.0, 1.0);
    Some(((rx * 65535.0).round() as u16, (ry * 65535.0).round() as u16))
}
