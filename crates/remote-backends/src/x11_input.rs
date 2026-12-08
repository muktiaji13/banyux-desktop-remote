// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::probe::LockState;
use remote_core::error::RemoteError;
use remote_core::protocol::{InputEvent, MAX_KEY_TAP_MODIFIERS, MAX_TYPE_TEXT_BYTES};
use std::collections::BTreeSet;
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void, CString};
use std::ptr;

extern "C" {
    fn bdr_x11_in_open(
        display_name: *const c_char,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> *mut c_void;
    fn bdr_x11_in_move_norm(handle: *mut c_void, x_norm: c_int, y_norm: c_int) -> c_int;
    fn bdr_x11_in_button(handle: *mut c_void, button: c_uint, pressed: c_int) -> c_int;
    fn bdr_x11_in_keysym(
        handle: *mut c_void,
        keysym: c_ulong,
        pressed: c_int,
        out_keycode: *mut c_uint,
    ) -> c_int;
    fn bdr_x11_in_keycode(handle: *mut c_void, keycode: c_uint, pressed: c_int) -> c_int;
    fn bdr_x11_in_key_tap(
        handle: *mut c_void,
        keysym: c_ulong,
        mods: *const c_ulong,
        mod_count: c_int,
    ) -> c_int;
    fn bdr_x11_in_close(handle: *mut c_void);
    fn bdr_x11_query_input_state(
        keysym: c_ulong,
        out_x: *mut c_int,
        out_y: *mut c_int,
        out_mask: *mut c_uint,
        out_key_down: *mut c_int,
    ) -> c_int;
}

pub fn evaluate_input_lock_gate(
    lock_state: LockState,
    allow_desktop_when_locked: bool,
) -> Result<(), RemoteError> {
    match lock_state {
        LockState::Unlocked => Ok(()),
        LockState::LockedSameVt if allow_desktop_when_locked => Ok(()),
        LockState::LockedSameVt => Err(RemoteError::SessionLocked(
            "Host desktop is locked and allow_desktop_when_locked is disabled".to_string(),
        )),
        LockState::LockedOnSeparateGreeterVt => Err(RemoteError::SessionLocked(
            "Host desktop is inactive on a separate display-manager greeter VT".to_string(),
        )),
    }
}

#[derive(Debug, Default)]
pub struct InputStateTracker {
    held_keycodes: BTreeSet<u32>,
    held_buttons: BTreeSet<u8>,
}

impl InputStateTracker {
    pub fn record_keycode(&mut self, keycode: u32, pressed: bool) {
        if pressed {
            self.held_keycodes.insert(keycode);
        } else {
            self.held_keycodes.remove(&keycode);
        }
    }

    pub fn record_button(&mut self, button: u8, pressed: bool) {
        if pressed {
            self.held_buttons.insert(button);
        } else {
            self.held_buttons.remove(&button);
        }
    }

    pub fn drain_held(&mut self) -> (Vec<u8>, Vec<u32>) {
        let btns: Vec<u8> = self.held_buttons.iter().copied().collect();
        let keys: Vec<u32> = self.held_keycodes.iter().copied().collect();
        self.held_buttons.clear();
        self.held_keycodes.clear();
        (btns, keys)
    }
}

pub struct X11InputInjector {
    handle: *mut c_void,
    tracker: InputStateTracker,
}

// SAFETY: Each `X11InputInjector` opens and owns its dedicated X11 `Display*` handle exclusively.
unsafe impl Send for X11InputInjector {}

impl X11InputInjector {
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
        let handle = unsafe { bdr_x11_in_open(disp_ptr, &mut w, &mut h) };
        if handle.is_null() {
            return Err(RemoteError::UnsupportedBackend(
                "Failed initializing X11 XTest remote input backend".to_string(),
            ));
        }
        Ok(Self {
            handle,
            tracker: InputStateTracker::default(),
        })
    }

    pub fn inject(&mut self, event: &InputEvent) -> Result<(), RemoteError> {
        match event {
            InputEvent::Move {
                x_norm,
                y_norm,
                monitor: _,
            } => {
                let rc = unsafe {
                    bdr_x11_in_move_norm(self.handle, c_int::from(*x_norm), c_int::from(*y_norm))
                };
                if rc != 0 {
                    return Err(RemoteError::Io("XTest pointer move failed".to_string()));
                }
            }
            InputEvent::Button { button, pressed } => {
                let button = *button;
                let pressed = *pressed;
                if !(1..=9).contains(&button) {
                    return Err(RemoteError::ProtocolViolation(format!(
                        "Unsupported mouse button {button}"
                    )));
                }
                let rc = unsafe {
                    bdr_x11_in_button(self.handle, c_uint::from(button), c_int::from(pressed))
                };
                if rc != 0 {
                    return Err(RemoteError::Io("XTest button event failed".to_string()));
                }
                self.tracker.record_button(button, pressed);
            }
            InputEvent::Scroll { dx, dy } => {
                let dx = *dx;
                let dy = *dy;
                if dy != 0 {
                    let btn: c_uint = if dy < 0 { 4 } else { 5 };
                    let steps = dy.unsigned_abs().min(8);
                    for _ in 0..steps {
                        let rc1 = unsafe { bdr_x11_in_button(self.handle, btn, 1) };
                        let rc2 = unsafe { bdr_x11_in_button(self.handle, btn, 0) };
                        if rc1 != 0 || rc2 != 0 {
                            return Err(RemoteError::Io("XTest scroll event failed".to_string()));
                        }
                    }
                }
                if dx != 0 {
                    let btn: c_uint = if dx < 0 { 6 } else { 7 };
                    let steps = dx.unsigned_abs().min(8);
                    for _ in 0..steps {
                        let rc1 = unsafe { bdr_x11_in_button(self.handle, btn, 1) };
                        let rc2 = unsafe { bdr_x11_in_button(self.handle, btn, 0) };
                        if rc1 != 0 || rc2 != 0 {
                            return Err(RemoteError::Io(
                                "XTest horizontal scroll failed".to_string(),
                            ));
                        }
                    }
                }
            }
            InputEvent::Key { keysym, pressed } => {
                let keysym = *keysym;
                let pressed = *pressed;
                let mut keycode: c_uint = 0;
                let rc = unsafe {
                    bdr_x11_in_keysym(
                        self.handle,
                        c_ulong::from(keysym),
                        c_int::from(pressed),
                        &mut keycode,
                    )
                };
                if rc == -3 || rc == -1 {
                    return Err(RemoteError::Io("XTest key injection failed".to_string()));
                }
                if rc == 0 && keycode != 0 {
                    self.tracker.record_keycode(keycode, pressed);
                }
            }
            InputEvent::KeyTap { keysym, modifiers } => {
                if modifiers.len() > MAX_KEY_TAP_MODIFIERS {
                    return Err(RemoteError::ProtocolViolation(format!(
                        "KeyTap modifiers ({}) exceed MAX_KEY_TAP_MODIFIERS ({MAX_KEY_TAP_MODIFIERS})",
                        modifiers.len()
                    )));
                }
                let mod_ulongs: Vec<c_ulong> =
                    modifiers.iter().map(|&m| c_ulong::from(m)).collect();
                let mod_ptr = if mod_ulongs.is_empty() {
                    ptr::null()
                } else {
                    mod_ulongs.as_ptr()
                };
                let rc = unsafe {
                    bdr_x11_in_key_tap(
                        self.handle,
                        c_ulong::from(*keysym),
                        mod_ptr,
                        mod_ulongs.len() as c_int,
                    )
                };
                if rc == -3 || rc == -1 {
                    return Err(RemoteError::Io("XTest atomic key tap failed".to_string()));
                }
            }
            InputEvent::TypeText { text } => {
                if text.len() > MAX_TYPE_TEXT_BYTES {
                    return Err(RemoteError::ProtocolViolation(format!(
                        "TypeText length ({}) exceeds MAX_TYPE_TEXT_BYTES ({MAX_TYPE_TEXT_BYTES})",
                        text.len()
                    )));
                }
                let mut chars = text.chars().peekable();
                while let Some(ch) = chars.next() {
                    if ch == '\r' {
                        if chars.peek() == Some(&'\n') {
                            let _ = chars.next();
                        }
                        let rc = unsafe {
                            bdr_x11_in_key_tap(self.handle, 0xFF0D, ptr::null(), 0)
                        };
                        if rc == -3 || rc == -1 {
                            return Err(RemoteError::Io(
                                "XTest Return key tap failed".to_string(),
                            ));
                        }
                        continue;
                    }
                    let ks: c_ulong = match ch {
                        '\n' => 0xFF0D,
                        '\t' => 0xFF09,
                        c if (c as u32) < 0x20 => continue,
                        c if (c as u32) <= 0x7E => c_ulong::from(c as u32),
                        c => c_ulong::from(0x0100_0000u32 | (c as u32)),
                    };
                    let rc = unsafe { bdr_x11_in_key_tap(self.handle, ks, ptr::null(), 0) };
                    if rc == -3 || rc == -1 {
                        return Err(RemoteError::Io(
                            "XTest TypeText character injection failed".to_string(),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn release_all(&mut self) {
        if self.handle.is_null() {
            return;
        }
        let (btns, keys) = self.tracker.drain_held();
        for btn in btns {
            unsafe {
                let _ = bdr_x11_in_button(self.handle, c_uint::from(btn), 0);
            }
        }
        for kc in keys {
            unsafe {
                let _ = bdr_x11_in_keycode(self.handle, kc, 0);
            }
        }
    }
}

impl Drop for X11InputInjector {
    fn drop(&mut self) {
        self.release_all();
        if !self.handle.is_null() {
            unsafe {
                bdr_x11_in_close(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

pub fn query_x11_pointer_and_key_state(
    check_keysym: u32,
) -> Result<(i32, i32, u32, bool), RemoteError> {
    let mut rx: c_int = 0;
    let mut ry: c_int = 0;
    let mut mask: c_uint = 0;
    let mut key_down: c_int = 0;
    let rc = unsafe {
        bdr_x11_query_input_state(
            c_ulong::from(check_keysym),
            &mut rx,
            &mut ry,
            &mut mask,
            &mut key_down,
        )
    };
    if rc != 0 {
        return Err(RemoteError::Io(
            "Failed querying X11 pointer/keymap state".to_string(),
        ));
    }
    Ok((rx, ry, mask, key_down != 0))
}
