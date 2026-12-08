// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use remote_backends::probe::fast_cached_session_lock_state;
use remote_backends::x11_input::{query_x11_pointer_and_key_state, X11InputInjector};
use remote_core::error::RemoteError;
use remote_core::protocol::{InputEvent, MAX_KEY_TAP_MODIFIERS, MAX_TYPE_TEXT_BYTES};
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::ptr;
use std::time::Instant;

const XK_SHIFT_L: u32 = 0xFFE1;
const XK_ALT_L: u32 = 0xFFE9;
const XK_TAB: u32 = 0xFF09;

#[repr(C)]
#[derive(Copy, Clone)]
struct XKeyEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut c_void,
    window: c_ulong,
    root: c_ulong,
    subwindow: c_ulong,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    keycode: c_uint,
    same_screen: c_int,
}

#[repr(C)]
union XEvent {
    type_: c_int,
    xkey: XKeyEvent,
    pad: [c_long; 24],
}

#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay(display_name: *const c_char) -> *mut c_void;
    fn XCloseDisplay(display: *mut c_void) -> c_int;
    fn XDefaultRootWindow(display: *mut c_void) -> c_ulong;
    fn XCreateSimpleWindow(
        display: *mut c_void,
        parent: c_ulong,
        x: c_int,
        y: c_int,
        width: c_uint,
        height: c_uint,
        border_width: c_uint,
        border: c_ulong,
        background: c_ulong,
    ) -> c_ulong;
    fn XMapRaised(display: *mut c_void, w: c_ulong) -> c_int;
    fn XSelectInput(display: *mut c_void, w: c_ulong, event_mask: c_long) -> c_int;
    fn XSetInputFocus(
        display: *mut c_void,
        focus: c_ulong,
        revert_to: c_int,
        time: c_ulong,
    ) -> c_int;
    fn XSync(display: *mut c_void, discard: c_int) -> c_int;
    fn XPending(display: *mut c_void) -> c_int;
    fn XNextEvent(display: *mut c_void, event_return: *mut XEvent) -> c_int;
    fn XLookupString(
        event_struct: *mut XKeyEvent,
        buffer_return: *mut c_char,
        bytes_buffer: c_int,
        keysym_return: *mut c_ulong,
        status_in_out: *mut c_void,
    ) -> c_int;
    fn XDestroyWindow(display: *mut c_void, w: c_ulong) -> c_int;
}

#[test]
fn type_text_and_key_tap_wire_validation_and_x11_atomic_injection() {
    // 1. Wire JSON roundtrip for KeyTap and TypeText
    let tap = InputEvent::KeyTap {
        keysym: XK_TAB,
        modifiers: vec![XK_ALT_L],
    };
    let tap_json = serde_json::to_string(&tap).expect("serialize KeyTap");
    assert!(tap_json.contains("\"op\":\"key_tap\""));
    let tap_back: InputEvent = serde_json::from_str(&tap_json).expect("deserialize KeyTap");
    assert_eq!(tap_back, tap);

    let typed = InputEvent::TypeText {
        text: "kursor".to_string(),
    };
    let typed_json = serde_json::to_string(&typed).expect("serialize TypeText");
    assert!(typed_json.contains("\"op\":\"type_text\""));
    let typed_back: InputEvent = serde_json::from_str(&typed_json).expect("deserialize TypeText");
    assert_eq!(typed_back, typed);

    if std::env::var_os("DISPLAY").is_none() {
        panic!("DISPLAY must be set (run under xvfb-run)");
    }

    let mut injector = X11InputInjector::open_default().expect("open X11InputInjector");

    // 2. Reject oversized TypeText (> MAX_TYPE_TEXT_BYTES) and oversized KeyTap modifiers (> 8)
    let huge_text = "a".repeat(MAX_TYPE_TEXT_BYTES + 1);
    let err_huge = injector
        .inject(&InputEvent::TypeText { text: huge_text })
        .expect_err("must reject oversized TypeText");
    assert!(matches!(err_huge, RemoteError::ProtocolViolation(_)));

    let too_many_mods = vec![XK_SHIFT_L; MAX_KEY_TAP_MODIFIERS + 1];
    let err_mods = injector
        .inject(&InputEvent::KeyTap {
            keysym: XK_TAB,
            modifiers: too_many_mods,
        })
        .expect_err("must reject excessive KeyTap modifiers");
    assert!(matches!(err_mods, RemoteError::ProtocolViolation(_)));

    // 3. Real X11 window verification: TypeText("Kursor!_123\r\n") delivers exact chars once with 0 held keys
    unsafe {
        let dpy = XOpenDisplay(ptr::null());
        assert!(!dpy.is_null(), "XOpenDisplay failed");
        let root = XDefaultRootWindow(dpy);
        let win = XCreateSimpleWindow(dpy, root, 0, 0, 400, 300, 0, 0, 0);
        // KeyPressMask (1<<0) | KeyReleaseMask (1<<1)
        XSelectInput(dpy, win, 0x03);
        XMapRaised(dpy, win);
        // RevertToParent = 2, CurrentTime = 0
        XSetInputFocus(dpy, win, 2, 0);
        XSync(dpy, 0);

        injector
            .inject(&InputEvent::TypeText {
                text: "Kursor!_123\r\n".to_string(),
            })
            .expect("atomic TypeText injection");

        injector
            .inject(&InputEvent::KeyTap {
                keysym: XK_TAB,
                modifiers: vec![XK_ALT_L],
            })
            .expect("atomic Alt+Tab KeyTap injection");

        XSync(dpy, 0);

        let mut received = String::new();
        let mut saw_alt_tab = false;
        while XPending(dpy) > 0 {
            let mut ev = XEvent { pad: [0; 24] };
            XNextEvent(dpy, &mut ev);
            // KeyPress == 2
            if ev.type_ == 2 {
                let mut buf = [0 as c_char; 16];
                let mut ks: c_ulong = 0;
                let n = XLookupString(
                    &mut ev.xkey,
                    buf.as_mut_ptr(),
                    buf.len() as c_int,
                    &mut ks,
                    ptr::null_mut(),
                );
                if ks == c_ulong::from(XK_TAB) && (ev.xkey.state & 0x08) != 0 {
                    saw_alt_tab = true;
                } else if n > 0 {
                    for i in 0..(n as usize) {
                        let ch = (buf[i] as u8) as char;
                        received.push(ch);
                    }
                }
            }
        }

        XDestroyWindow(dpy, win);
        XCloseDisplay(dpy);

        assert_eq!(
            received, "Kursor!_123\r",
            "Expected exact single 'Kursor!_123\\r' without autorepeat, got {received:?}"
        );
        assert!(saw_alt_tab, "Expected atomic Alt+Tab KeyPress with Mod1Mask");
    }

    // Verify zero modifier keys remain depressed after atomic injection
    let (_x, _y, _mask, shift_down) =
        query_x11_pointer_and_key_state(XK_SHIFT_L).expect("query Shift_L state");
    let (_x2, _y2, _mask2, alt_down) =
        query_x11_pointer_and_key_state(XK_ALT_L).expect("query Alt_L state");
    assert!(!shift_down, "Shift_L must not remain held after TypeText");
    assert!(!alt_down, "Alt_L must not remain held after KeyTap");
}

#[test]
fn fast_cached_lock_state_never_blocks_caller_thread() {
    let _warm = fast_cached_session_lock_state();
    let t0 = Instant::now();
    for _ in 0..1_000 {
        let _ = fast_cached_session_lock_state();
    }
    let elapsed = t0.elapsed();
    assert!(
        elapsed.as_millis() < 15,
        "1,000 calls to fast_cached_session_lock_state must complete in < 15ms (took {:?})",
        elapsed
    );
}
