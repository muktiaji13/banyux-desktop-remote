// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_remote_jni::jni_bridge::{
    jclass, jint, jlong, jobject, jsize, jstring, JNIEnv,
    Java_org_banyux_desktopremote_bridge_NativeBridge_nativeDownloadFd,
    Java_org_banyux_desktopremote_bridge_NativeBridge_nativeImportBdrkeyJson,
    Java_org_banyux_desktopremote_bridge_NativeBridge_nativeUploadFd,
};
use banyux_remote_jni::session_core::AndroidSessionManager;
use banyux_remote_jni::vt_screen::VtScreen;
use remote_core::identity::DeviceIdentity;
use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

#[test]
fn test_vt_screen_alt_screen_exit_after_resize_and_csi_u16_overflow() {
    let mut vt = VtScreen::new(20, 4, 100);
    vt.feed_bytes(b"row0\r\nrow1\r\nrow2\r\nprompt$ ");

    // Enter vim alt-screen (?1049h), then keyboard closes and terminal grows to 24x8!
    vt.feed_bytes(b"\x1b[?1049h~ vim ~");
    vt.resize(24, 8);
    assert_eq!(vt.dimensions(), (24, 8));

    // Exit alt-screen (?1049l): restored primary grid MUST be resized to 24x8, not left at 4 rows!
    vt.feed_bytes(b"\x1b[?1049l");
    assert_eq!(vt.dimensions(), (24, 8));

    // Writing onto row 7 (bottom of 8-row screen) and scrolling MUST work!
    vt.feed_bytes(b"\x1b[8;1Hbottom-line\r\nafter-scroll");
    assert!(
        vt.row_text(7).starts_with("after-scroll"),
        "Expected row 7 to hold 'after-scroll' after alt-screen resize restore, got {:?}",
        vt.row_text(7)
    );

    // Huge CSI cursor movement parameters (65535) must saturate without debug overflow panic!
    vt.feed_bytes(b"\x1b[5;5H\x1b[65535B\x1b[65535C\x1b[65535Eok");
    let (col, row, _) = vt.cursor_position();
    assert!(col < 24 && row < 8);
}

// Minimal mock UTF-16 JNI environment verifying:
// 1. nativeUploadFd / nativeDownloadFd close detached_fd even when jstring args are NULL
// 2. UTF-16 JNI string slots (163..166) handle 4-byte UTF-8 emojis without calling NewStringUTF (167) or GetStringUTFChars (169)
struct MockUtf16String {
    units: Vec<u16>,
}

unsafe extern "C" fn mock_find_class(_env: *mut JNIEnv, _name: *const i8) -> jclass {
    ptr::null_mut()
}

unsafe extern "C" fn mock_throw_new(_env: *mut JNIEnv, _cls: jclass, _msg: *const i8) -> jint {
    0
}

unsafe extern "C" fn mock_exception_check(_env: *mut JNIEnv) -> u8 {
    0
}

unsafe extern "C" fn mock_new_string(
    _env: *mut JNIEnv,
    chars: *const u16,
    len: jsize,
) -> jstring {
    let slice = if len > 0 && !chars.is_null() {
        std::slice::from_raw_parts(chars, len as usize)
    } else {
        &[]
    };
    let boxed = Box::new(MockUtf16String {
        units: slice.to_vec(),
    });
    Box::into_raw(boxed) as jstring
}

unsafe extern "C" fn mock_get_string_length(_env: *mut JNIEnv, s: jstring) -> jsize {
    let ms = &*(s as *const MockUtf16String);
    ms.units.len() as jsize
}

unsafe extern "C" fn mock_get_string_chars(
    _env: *mut JNIEnv,
    s: jstring,
    _is_copy: *mut u8,
) -> *const u16 {
    let ms = &*(s as *const MockUtf16String);
    ms.units.as_ptr()
}

unsafe extern "C" fn mock_release_string_chars(
    _env: *mut JNIEnv,
    _s: jstring,
    _chars: *const u16,
) {
}

unsafe extern "C" fn mock_get_array_length(_env: *mut JNIEnv, arr: jobject) -> jsize {
    let v = &*(arr as *const Vec<u8>);
    v.len() as jsize
}

unsafe extern "C" fn mock_get_byte_array_region(
    _env: *mut JNIEnv,
    arr: jobject,
    start: jsize,
    len: jsize,
    buf: *mut i8,
) {
    let v = &*(arr as *const Vec<u8>);
    ptr::copy_nonoverlapping(
        v.as_ptr().add(start as usize),
        buf as *mut u8,
        len as usize,
    );
}

fn build_utf16_only_jni_vtable() -> Vec<*const c_void> {
    let mut table = vec![ptr::null(); 234];
    table[6] = mock_find_class as *const c_void;
    table[14] = mock_throw_new as *const c_void;
    table[163] = mock_new_string as *const c_void;
    table[164] = mock_get_string_length as *const c_void;
    table[165] = mock_get_string_chars as *const c_void;
    table[166] = mock_release_string_chars as *const c_void;
    // Slots 167..170 (Modified UTF-8 NewStringUTF / GetStringUTFChars) intentionally left NULL!
    table[171] = mock_get_array_length as *const c_void;
    table[200] = mock_get_byte_array_region as *const c_void;
    table[228] = mock_exception_check as *const c_void;
    table
}

#[test]
fn test_jni_closes_detached_fd_on_early_argument_error_and_uses_utf16_for_astral_emoji() {
    let vtable = build_utf16_only_jni_vtable();
    let mut env: JNIEnv = vtable.as_ptr();
    let env_ptr: *mut JNIEnv = &mut env;

    // 1. Create two real file descriptors via pipe() and pass NULL jstring filename/path to nativeUploadFd & nativeDownloadFd
    let mut fds = [0i32; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let fd_up = fds[0];
    let fd_dl = fds[1];

    unsafe {
        let out = Java_org_banyux_desktopremote_bridge_NativeBridge_nativeUploadFd(
            env_ptr,
            ptr::null_mut(),
            99999 as jlong,
            fd_up,
            ptr::null_mut(), // NULL filename fails jni_get_string BEFORE session_core!
            0,
            ptr::null_mut(),
            ptr::null_mut(),
        );
        assert!(out.is_null());

        let dl_rc = Java_org_banyux_desktopremote_bridge_NativeBridge_nativeDownloadFd(
            env_ptr,
            ptr::null_mut(),
            99999 as jlong,
            ptr::null_mut(), // NULL remote_rel_path fails jni_get_string BEFORE session_core!
            fd_dl,
            ptr::null_mut(),
        );
        assert_eq!(dl_rc, -1);
    }

    // Both detached FDs MUST already be closed (F_GETFD == -1 / EBADF)!
    assert_eq!(
        unsafe { libc::fcntl(fd_up, libc::F_GETFD) },
        -1,
        "nativeUploadFd leaked detached_fd on early JNI string error!"
    );
    assert_eq!(
        unsafe { libc::fcntl(fd_dl, libc::F_GETFD) },
        -1,
        "nativeDownloadFd leaked detached_fd on early JNI string error!"
    );

    // 2. Verify 4-byte UTF-8 astral emoji passphrase + host name roundtrip through UTF-16 JNI slots (163..166)
    let id = DeviceIdentity::generate().unwrap();
    let pkcs8_hex: String = id.pkcs8_der().iter().map(|b| format!("{b:02x}")).collect();
    let emoji_pass = "kos-aman-🚀🔥-2026";
    let hosts_json = r#"[{"host_device_id":"bdr-123","host_name":"Laptop-🚀-Kampus","spki_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","paired_at_unix":1700000000,"last_endpoint":"100.64.1.2:49420","granted_permissions_bits":7,"endpoints":["100.64.1.2:49420"]}]"#;
    let blob =
        AndroidSessionManager::export_bdrkey_json(&pkcs8_hex, hosts_json, emoji_pass).unwrap();

    let j_pass = Box::into_raw(Box::new(MockUtf16String {
        units: emoji_pass.encode_utf16().collect(),
    })) as jstring;
    let j_blob = Box::into_raw(Box::new(blob)) as jobject;

    let j_out = unsafe {
        Java_org_banyux_desktopremote_bridge_NativeBridge_nativeImportBdrkeyJson(
            env_ptr,
            ptr::null_mut(),
            j_blob,
            j_pass,
        )
    };
    assert!(
        !j_out.is_null(),
        "JNI string bridge must use UTF-16 NewString/GetStringChars (slots 163..166), not Modified UTF-8!"
    );
    let out_str = unsafe {
        let boxed_out = Box::from_raw(j_out as *mut MockUtf16String);
        let _ = Box::from_raw(j_pass as *mut MockUtf16String);
        let _ = Box::from_raw(j_blob as *mut Vec<u8>);
        String::from_utf16(&boxed_out.units).unwrap()
    };
    assert!(out_str.contains("Laptop-🚀-Kampus"));
}

#[test]
fn test_pair_begin_enforces_fast_connect_timeout() {
    // Bind a TCP socket that accepts 0 connections / or test non-routable TEST-NET-1 with short timeout
    // Better: bind a local TCP socket where we accept TCP in background and NEVER complete TLS handshake!
    // Without a connect/handshake timeout in pair_begin_async, connector.connect() hangs forever!
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let _stall_thread = std::thread::spawn(move || {
        if let Ok((_sock, _)) = listener.accept() {
            std::thread::sleep(Duration::from_secs(30));
        }
    });

    let id = DeviceIdentity::generate().unwrap();
    let t0 = Instant::now();
    let res = AndroidSessionManager::global().pair_begin(
        &addr.to_string(),
        id.pkcs8_der(),
        "Phone",
        "ABCD-1234",
    );
    assert!(res.is_err());
    assert!(
        t0.elapsed() < Duration::from_secs(10),
        "pair_begin hung for {:?} without TCP/TLS handshake timeout!",
        t0.elapsed()
    );
}
