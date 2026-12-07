// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use gtk4::glib::translate::{from_glib_none, ToGlibPtr};
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::slice;

type VteCommitCb = unsafe extern "C" fn(*const c_char, c_uint, *mut c_void);
type VteDestroyCb = unsafe extern "C" fn(*mut c_void);

extern "C" {
    fn bdr_vte_new() -> *mut gtk4::ffi::GtkWidget;
    fn bdr_vte_feed(w: *mut gtk4::ffi::GtkWidget, data: *const u8, len: usize);
    fn bdr_vte_get_grid_size(
        w: *mut gtk4::ffi::GtkWidget,
        out_cols: *mut c_int,
        out_rows: *mut c_int,
    );
    fn bdr_vte_connect_commit(
        w: *mut gtk4::ffi::GtkWidget,
        cb: VteCommitCb,
        user_data: *mut c_void,
        destroy_fn: VteDestroyCb,
    );
}

#[derive(Clone)]
pub struct VteTerminalWidget {
    widget: gtk4::Widget,
}

unsafe extern "C" fn commit_trampoline<F: Fn(&[u8]) + 'static>(
    text: *const c_char,
    size: c_uint,
    user_data: *mut c_void,
) {
    if text.is_null() || user_data.is_null() || size == 0 {
        return;
    }
    let bytes = slice::from_raw_parts(text as *const u8, size as usize);
    let cb = &*(user_data as *const F);
    cb(bytes);
}

unsafe extern "C" fn destroy_trampoline<F: Fn(&[u8]) + 'static>(user_data: *mut c_void) {
    if !user_data.is_null() {
        drop(Box::from_raw(user_data as *mut F));
    }
}

impl VteTerminalWidget {
    pub fn new() -> Self {
        let raw = unsafe { bdr_vte_new() };
        let widget: gtk4::Widget = if raw.is_null() {
            gtk4::Box::new(gtk4::Orientation::Vertical, 0).into()
        } else {
            unsafe { from_glib_none(raw) }
        };
        Self { widget }
    }

    pub fn widget(&self) -> &gtk4::Widget {
        &self.widget
    }

    pub fn feed_bytes(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let ptr: *mut gtk4::ffi::GtkWidget = self.widget.to_glib_none().0;
        unsafe {
            bdr_vte_feed(ptr, bytes.as_ptr(), bytes.len());
        }
    }

    pub fn dimensions(&self) -> (u16, u16) {
        let mut c: c_int = 80;
        let mut r: c_int = 24;
        let ptr: *mut gtk4::ffi::GtkWidget = self.widget.to_glib_none().0;
        unsafe {
            bdr_vte_get_grid_size(ptr, &mut c, &mut r);
        }
        (c.clamp(10, 500) as u16, r.clamp(4, 300) as u16)
    }

    pub fn connect_user_input<F: Fn(&[u8]) + 'static>(&self, callback: F) {
        let boxed = Box::new(callback);
        let raw_ud = Box::into_raw(boxed) as *mut c_void;
        let ptr: *mut gtk4::ffi::GtkWidget = self.widget.to_glib_none().0;
        unsafe {
            bdr_vte_connect_commit(ptr, commit_trampoline::<F>, raw_ud, destroy_trampoline::<F>);
        }
    }
}

impl Default for VteTerminalWidget {
    fn default() -> Self {
        Self::new()
    }
}
