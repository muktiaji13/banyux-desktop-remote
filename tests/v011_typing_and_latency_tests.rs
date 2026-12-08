// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_remote_host::server::HostServer;
use banyux_remote_jni::dirty_tiles_android::{AndroidDirtyTilesCompositor, DirtyBounds};
use banyux_remote_jni::session_core::AndroidSessionManager;
use remote_backends::capture::{AdaptiveStreamGovernor, DamageRect, DesktopCaptureBackend};
use remote_backends::codec::{create_encoder, CodecKind};
use remote_backends::probe::fast_cached_session_lock_state;
use remote_backends::x11_capture::{draw_solid_rect_on_x11_root, X11CaptureBackend};
use remote_backends::x11_input::{query_x11_pointer_and_key_state, X11InputInjector};
use remote_core::audit::SecurityAuditLog;
use remote_core::config::ConfigStore;
use remote_core::error::RemoteError;
use remote_core::identity::IdentityStore;
use remote_core::permissions::PermissionsMask;
use remote_core::protocol::{InputEvent, MAX_KEY_TAP_MODIFIERS, MAX_TYPE_TEXT_BYTES};
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
                    for &b in buf.iter().take(n as usize) {
                        received.push((b as u8) as char);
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
        assert!(
            saw_alt_tab,
            "Expected atomic Alt+Tab KeyPress with Mod1Mask"
        );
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

#[test]
fn multi_rect_xdamage_keeps_disjoint_corners_separate() {
    if std::env::var_os("DISPLAY").is_none() {
        panic!("DISPLAY must be set (run under xvfb-run)");
    }

    let mut cap = X11CaptureBackend::open_default().expect("open X11CaptureBackend");
    let (w, h) = cap.dimensions();
    // Drain initial full snapshot
    let initial = cap
        .capture_next_dirty_borrowed()
        .expect("initial poll")
        .expect("initial full frame");
    assert!(initial.is_full_frame);

    // Draw two tiny disjoint rectangles at opposite corners of the screen
    draw_solid_rect_on_x11_root(10, 10, 24, 24, 0x00FF_2244).expect("draw top-left");
    let br_x = (w.saturating_sub(40)) as i32;
    let br_y = (h.saturating_sub(40)) as i32;
    draw_solid_rect_on_x11_root(br_x, br_y, 24, 24, 0x0022_CC88).expect("draw bottom-right");

    let dirty = cap
        .capture_next_dirty_borrowed()
        .expect("delta poll")
        .expect("delta frame present");
    assert!(!dirty.is_full_frame);
    assert!(
        dirty.damage_rects.len() >= 2,
        "Expected >= 2 separate XDamage rects for opposite corners, got {:?}",
        dirty.damage_rects
    );

    let total_dirty_area: u64 = dirty
        .damage_rects
        .iter()
        .map(|r| u64::from(r.width) * u64::from(r.height))
        .sum();
    let screen_area = u64::from(w) * u64::from(h);
    assert!(
        total_dirty_area * 10 < screen_area,
        "Disjoint corner rects must stay compact (<10% of screen), got {total_dirty_area} vs {screen_area}"
    );

    // Verify BGRA -> RGBA conversion occurred accurately inside both damaged corner rectangles
    let tl_off = ((15 * w + 15) * 4) as usize;
    assert_eq!(
        &dirty.rgba[tl_off..tl_off + 4],
        &[0xFF, 0x22, 0x44, 0xFF],
        "Top-left damaged pixel must be converted to RGBA"
    );
    let br_px_x = (br_x as u32) + 5;
    let br_px_y = (br_y as u32) + 5;
    let br_off = ((br_px_y * w + br_px_x) * 4) as usize;
    assert_eq!(
        &dirty.rgba[br_off..br_off + 4],
        &[0x22, 0xCC, 0x88, 0xFF],
        "Bottom-right damaged pixel must be converted to RGBA"
    );
}

#[test]
fn coalesced_dirty_tiles_drains_all_queued_deltas_and_tracks_union_bounds() {
    let mut enc = create_encoder(CodecKind::DirtyTiles, 128, 128, 85).expect("encoder");
    let mut img = vec![10u8; 128 * 128 * 4];

    let kf = enc
        .encode_rgba(
            &img,
            128,
            128,
            &[DamageRect {
                x: 0,
                y: 0,
                width: 64,
                height: 64,
            }],
            true,
        )
        .expect("kf");

    // Delta 1 at (4, 6, 16x16) = R=200
    for y in 6..22 {
        for x in 4..20 {
            img[(y * 128 + x) * 4] = 200;
        }
    }
    let d1 = enc
        .encode_rgba(
            &img,
            128,
            128,
            &[DamageRect {
                x: 4,
                y: 6,
                width: 16,
                height: 16,
            }],
            false,
        )
        .expect("d1");

    // Delta 2 at (80, 90, 20x18) = G=210
    for y in 90..108 {
        for x in 80..100 {
            img[(y * 128 + x) * 4 + 1] = 210;
        }
    }
    let d2 = enc
        .encode_rgba(
            &img,
            128,
            128,
            &[DamageRect {
                x: 80,
                y: 90,
                width: 20,
                height: 18,
            }],
            false,
        )
        .expect("d2");

    let mut comp = AndroidDirtyTilesCompositor::new();
    // Apply initial full keyframe (uses mock 128x128 JPEG callback returning 10u8)
    let (cw, ch, kf_bounds) = comp
        .apply_wire_packet_bounds(&kf.to_wire_bytes(), |_, tw, th| {
            Ok(vec![10u8; (tw * th * 4) as usize])
        })
        .expect("apply kf");
    assert_eq!((cw, ch), (128, 128));
    assert_eq!(
        kf_bounds,
        DirtyBounds {
            x: 0,
            y: 0,
            width: 128,
            height: 128
        }
    );

    // Apply two disjoint Zstd lossless delta tiles and union their bounds
    let (_, _, b1) = comp
        .apply_wire_packet_bounds(&d1.to_wire_bytes(), |_, _, _| Ok(Vec::new()))
        .expect("apply d1");
    let (_, _, b2) = comp
        .apply_wire_packet_bounds(&d2.to_wire_bytes(), |_, _, _| Ok(Vec::new()))
        .expect("apply d2");
    let union = b1.union(b2);
    assert_eq!(
        union,
        DirtyBounds {
            x: 4,
            y: 6,
            width: 96,   // 4..100
            height: 102  // 6..108
        }
    );
    assert_eq!(comp.rgba_bytes()[(10 * 128 + 10) * 4], 200);
    assert_eq!(comp.rgba_bytes()[(95 * 128 + 85) * 4 + 1], 210);

    // Also verify live end-to-end session poll_coalesced_dirty_tiles wakes promptly via Condvar
    if std::env::var_os("DISPLAY").is_some() {
        let tmp = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let store_cfg = ConfigStore::open(tmp.path().join("cfg")).unwrap();
        let audit = SecurityAuditLog::open(tmp.path().join("logs/sec.log")).unwrap();
        let host_id = IdentityStore::load_or_create_file_only(&tmp.path().join("hid")).unwrap();
        let (addr, ticket_code, srv_jh) = rt.block_on(async {
            let server = HostServer::bind_with_store(
                ([127, 0, 0, 1], 0).into(),
                host_id.clone(),
                store_cfg,
                audit,
            )
            .await
            .unwrap();
            let addr = server.local_addr();
            let ctrl = server.controller();
            ctrl.set_pairing_approver(Arc::new(|_| Some(PermissionsMask::all())));
            let ticket = ctrl.issue_pairing_code(Duration::from_secs(60));
            let jh = tokio::spawn(async move { server.serve().await });
            (addr, ticket.code, jh)
        });

        let id_json = AndroidSessionManager::generate_identity_json().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&id_json).unwrap();
        let hex = parsed["pkcs8_hex"].as_str().unwrap();
        let der: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();

        let mgr = AndroidSessionManager::global();
        let prev = mgr
            .pair_begin(&addr.to_string(), &der, "Android-Perf", &ticket_code)
            .unwrap();
        let handle = mgr
            .connect_endpoints(&[addr.to_string()], &der, &prev.host_spki_sha256, 1500)
            .unwrap();
        let (sw, sh, scodec) = mgr.start_desktop_stream(handle, 1, 30, 75).unwrap();
        assert_eq!(scodec, 1);
        assert!(sw > 0 && sh > 0);

        let mut blitted_dims = (0u32, 0u32);
        let coalesced = mgr
            .poll_coalesced_dirty_tiles(
                handle,
                1500,
                |_, tw, th| Ok(vec![88u8; (tw * th * 4) as usize]),
                |rgba, fw, fh, dirty| {
                    assert_eq!(rgba.len(), (fw * fh * 4) as usize);
                    assert!(dirty.width > 0 && dirty.height > 0);
                    blitted_dims = (fw, fh);
                    Ok(())
                },
            )
            .expect("poll_coalesced_dirty_tiles")
            .expect("initial coalesced frame received");
        assert_eq!((coalesced.width, coalesced.height), (sw, sh));
        assert_eq!(blitted_dims, (sw, sh));

        mgr.disconnect(handle);
        srv_jh.abort();
    }
}

#[test]
fn adaptive_governor_does_not_down_throttle_on_initial_keyframe() {
    let mut gov = AdaptiveStreamGovernor::new(30, 75);
    assert_eq!(gov.scale_percent(), 75);
    assert_eq!(gov.frame_interval(), Duration::from_millis(33));

    // Simulate a 120ms initial full-screen keyframe encode without socket drop
    let slow_t0 = Instant::now() - Duration::from_millis(120);
    gov.observe_frame_cycle(slow_t0, false, true);
    assert_eq!(
        gov.frame_interval(),
        Duration::from_millis(33),
        "Initial keyframe spike must not down-throttle target 30 FPS stream"
    );
}

#[test]
fn bridged_xdamage_clusters_never_overlap_and_force_full_resyncs_cleanly() {
    if std::env::var_os("DISPLAY").is_none() {
        panic!("DISPLAY must be set (run under xvfb-run)");
    }

    let mut cap = X11CaptureBackend::open_default().expect("open X11CaptureBackend");
    let (w, h) = cap.dimensions();
    let _ = cap.capture_next_dirty_borrowed().expect("initial");

    // Draw two nearby clusters separated by 50px (> 32px merge_pad), then a bridging rect spanning both!
    draw_solid_rect_on_x11_root(100, 100, 20, 20, 0x00AA_1122).expect("r1");
    draw_solid_rect_on_x11_root(170, 100, 20, 20, 0x0011_AA22).expect("r2");
    draw_solid_rect_on_x11_root(110, 100, 70, 20, 0x0022_11AA).expect("bridge");

    let dirty = cap
        .capture_next_dirty_borrowed()
        .expect("poll bridged")
        .expect("bridged dirty frame");

    // Verify ZERO pairwise overlap between any two returned damage_rects
    for i in 0..dirty.damage_rects.len() {
        for j in (i + 1)..dirty.damage_rects.len() {
            let a = dirty.damage_rects[i];
            let b = dirty.damage_rects[j];
            let ax2 = u32::from(a.x) + u32::from(a.width);
            let ay2 = u32::from(a.y) + u32::from(a.height);
            let bx2 = u32::from(b.x) + u32::from(b.width);
            let by2 = u32::from(b.y) + u32::from(b.height);
            let overlaps = u32::from(a.x) < bx2
                && ax2 > u32::from(b.x)
                && u32::from(a.y) < by2
                && ay2 > u32::from(b.y);
            assert!(
                !overlaps,
                "Returned XDamage clusters must never overlap: {a:?} vs {b:?}"
            );
        }
    }

    // Even with 0 new XDamage events, force_full=true must produce a full (0,0,w,h) resync frame
    let resync = cap
        .capture_next_dirty_borrowed_with_full(true)
        .expect("force_full resync")
        .expect("resync frame must be emitted even when static");
    assert!(resync.is_full_frame);
    assert_eq!(
        resync.damage_rects,
        vec![DamageRect {
            x: 0,
            y: 0,
            width: w as u16,
            height: h as u16,
        }]
    );
}

#[test]
fn compositor_dimensions_reports_latest_size_after_queue_drain() {
    let tmp = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let store_cfg = ConfigStore::open(tmp.path().join("cfg")).unwrap();
    let audit = SecurityAuditLog::open(tmp.path().join("logs/sec.log")).unwrap();
    let host_id = IdentityStore::load_or_create_file_only(&tmp.path().join("hid")).unwrap();
    let (addr, ticket_code, srv_jh) = rt.block_on(async {
        let server = HostServer::bind_with_store(
            ([127, 0, 0, 1], 0).into(),
            host_id.clone(),
            store_cfg,
            audit,
        )
        .await
        .unwrap();
        let addr = server.local_addr();
        let ctrl = server.controller();
        ctrl.set_pairing_approver(Arc::new(|_| Some(PermissionsMask::all())));
        let ticket = ctrl.issue_pairing_code(Duration::from_secs(60));
        let jh = tokio::spawn(async move { server.serve().await });
        (addr, ticket.code, jh)
    });

    let id_json = AndroidSessionManager::generate_identity_json().unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&id_json).unwrap();
    let hex = parsed["pkcs8_hex"].as_str().unwrap();
    let der: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();

    let mgr = AndroidSessionManager::global();
    let prev = mgr
        .pair_begin(&addr.to_string(), &der, "Android-Dim", &ticket_code)
        .unwrap();
    let handle = mgr
        .connect_endpoints(&[addr.to_string()], &der, &prev.host_spki_sha256, 1500)
        .unwrap();

    let mut enc = create_encoder(CodecKind::DirtyTiles, 64, 48, 85).unwrap();
    let solid = vec![77u8; 64 * 48 * 4];
    let pkt = enc
        .encode_rgba(
            &solid,
            64,
            48,
            &[DamageRect {
                x: 0,
                y: 0,
                width: 64,
                height: 48,
            }],
            true,
        )
        .unwrap();
    let raw_pkt = banyux_remote_jni::session_core::RawVideoPacket {
        codec_id: 1,
        is_keyframe: true,
        width: 64,
        height: 48,
        wire_bytes: pkt.to_wire_bytes(),
    };
    let _ = mgr
        .composite_dirty_tiles_rgba(handle, &raw_pkt, |_, _, _| Ok(Vec::new()))
        .unwrap();
    assert_eq!(mgr.compositor_dimensions(handle).unwrap(), (64, 48));

    mgr.disconnect(handle);
    srv_jh.abort();
}
