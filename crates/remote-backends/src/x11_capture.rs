// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::capture::{CapturedFrame, DamageRect, DesktopCaptureBackend};
use remote_core::error::RemoteError;
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr;

extern "C" {
    fn bdr_x11_cap_open(
        display_name: *const c_char,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> *mut c_void;
    fn bdr_x11_cap_poll(
        handle: *mut c_void,
        force_full: c_int,
        out_rgba: *mut u8,
        out_cap: usize,
        rx: *mut c_int,
        ry: *mut c_int,
        rw: *mut c_int,
        rh: *mut c_int,
    ) -> c_int;
    fn bdr_x11_cap_close(handle: *mut c_void);
    fn bdr_x11_fill_root_rect(x: c_int, y: c_int, w: c_int, h: c_int, rgb_hex: u32) -> c_int;
}

pub struct X11CaptureBackend {
    handle: *mut c_void,
    width: u32,
    height: u32,
    scratch_rgba: Vec<u8>,
}

// SAFETY: Each `X11CaptureBackend` opens its own dedicated `Display*` connection and owns it exclusively.
unsafe impl Send for X11CaptureBackend {}

impl X11CaptureBackend {
    pub fn open_default() -> Result<Self, RemoteError> {
        Self::open_display(None)
    }

    pub fn open_display(display_name: Option<&str>) -> Result<Self, RemoteError> {
        let c_disp = match display_name {
            Some(s) => Some(
                CString::new(s)
                    .map_err(|_| RemoteError::UnsupportedBackend("Invalid DISPLAY".to_string()))?,
            ),
            None => None,
        };
        let disp_ptr = c_disp.as_ref().map_or(ptr::null(), |c| c.as_ptr());
        let mut w: c_int = 0;
        let mut h: c_int = 0;
        let handle = unsafe { bdr_x11_cap_open(disp_ptr, &mut w, &mut h) };
        if handle.is_null() || w <= 0 || h <= 0 {
            return Err(RemoteError::UnsupportedBackend(
                "Failed initializing X11 MIT-SHM + XDamage screen capture".to_string(),
            ));
        }
        let width = w as u32;
        let height = h as u32;
        let scratch_rgba = vec![0u8; (width * height * 4) as usize];
        Ok(Self {
            handle,
            width,
            height,
            scratch_rgba,
        })
    }

    pub fn capture_next_dirty(&mut self) -> Result<Option<CapturedFrame>, RemoteError> {
        let mut rx: c_int = 0;
        let mut ry: c_int = 0;
        let mut rw: c_int = 0;
        let mut rh: c_int = 0;
        let rc = unsafe {
            bdr_x11_cap_poll(
                self.handle,
                0,
                self.scratch_rgba.as_mut_ptr(),
                self.scratch_rgba.len(),
                &mut rx,
                &mut ry,
                &mut rw,
                &mut rh,
            )
        };
        if rc < 0 {
            return Err(RemoteError::Io(format!(
                "X11 MIT-SHM frame poll failed (code {rc})"
            )));
        }
        if rc == 0 || rw <= 0 || rh <= 0 {
            return Ok(None);
        }
        let rect = DamageRect {
            x: (rx.max(0) as u32).min(self.width.saturating_sub(1)) as u16,
            y: (ry.max(0) as u32).min(self.height.saturating_sub(1)) as u16,
            width: (rw.max(1) as u32).min(self.width) as u16,
            height: (rh.max(1) as u32).min(self.height) as u16,
        };
        let is_full = u32::from(rect.width) == self.width && u32::from(rect.height) == self.height;
        Ok(Some(CapturedFrame {
            width: self.width,
            height: self.height,
            rgba: self.scratch_rgba.clone(),
            damage_rects: vec![rect],
            is_full_frame: is_full,
        }))
    }
}

impl DesktopCaptureBackend for X11CaptureBackend {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn capture_next_dirty(&mut self) -> Result<Option<CapturedFrame>, RemoteError> {
        Self::capture_next_dirty(self)
    }
}

impl Drop for X11CaptureBackend {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                bdr_x11_cap_close(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

pub fn draw_solid_rect_on_x11_root(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    rgb_hex: u32,
) -> Result<(), RemoteError> {
    let rc = unsafe { bdr_x11_fill_root_rect(x, y, width as c_int, height as c_int, rgb_hex) };
    if rc != 0 {
        return Err(RemoteError::Io(
            "Failed drawing rectangle on X11 root".to_string(),
        ));
    }
    Ok(())
}
