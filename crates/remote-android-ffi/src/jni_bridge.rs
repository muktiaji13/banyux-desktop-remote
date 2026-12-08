// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

//! Raw `<jni.h>` C ABI exports for `org.banyux.desktopremote.bridge.NativeBridge`.
//! Uses verified `<jni.h>` vtable slot indices (`0..234`) with zero proc-macro dependencies,
//! zero unwrap/expect calls, and `std::panic::catch_unwind` on every FFI boundary.

#![allow(non_camel_case_types, non_snake_case, clippy::missing_safety_doc)]

use crate::dirty_tiles_android::{DirtyBounds, CODEC_DIRTY_TILES};
use crate::session_core::AndroidSessionManager;
use remote_core::error::RemoteError;
use remote_core::transfer::OverwritePolicy;
use std::ffi::{c_char, c_void, CString};
use std::mem::transmute;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::ptr;

pub type JNIEnv = *const *const c_void;
pub type jboolean = u8;
pub type jbyte = i8;
pub type jchar = u16;
pub type jint = i32;
pub type jlong = i64;
pub type jsize = jint;
pub type jobject = *mut c_void;
pub type jclass = jobject;
pub type jstring = jobject;
pub type jbyteArray = jobject;
pub type jintArray = jobject;
pub type jmethodID = *mut c_void;

const JNI_FALSE: jboolean = 0;
const JNI_TRUE: jboolean = 1;

#[repr(C)]
#[derive(Copy, Clone)]
pub union jvalue {
    pub z: jboolean,
    pub b: jbyte,
    pub i: jint,
    pub j: jlong,
    pub l: jobject,
}

// Verified `<jni.h>` `JNINativeInterface_` function table indices:
const SLOT_FIND_CLASS: usize = 6;
const SLOT_THROW_NEW: usize = 14;
const SLOT_EXCEPTION_CLEAR: usize = 17;
const SLOT_DELETE_LOCAL_REF: usize = 23;
const SLOT_GET_METHOD_ID: usize = 33;
const SLOT_CALL_VOID_METHOD_A: usize = 63;
const SLOT_GET_STATIC_METHOD_ID: usize = 113;
const SLOT_CALL_STATIC_OBJECT_METHOD_A: usize = 116;
const SLOT_NEW_STRING: usize = 163;
const SLOT_GET_STRING_LENGTH: usize = 164;
const SLOT_GET_STRING_CHARS: usize = 165;
const SLOT_RELEASE_STRING_CHARS: usize = 166;
const SLOT_GET_ARRAY_LENGTH: usize = 171;
const SLOT_NEW_BYTE_ARRAY: usize = 176;
const SLOT_NEW_INT_ARRAY: usize = 179;
const SLOT_GET_BYTE_ARRAY_REGION: usize = 200;
const SLOT_SET_BYTE_ARRAY_REGION: usize = 208;
const SLOT_SET_INT_ARRAY_REGION: usize = 211;
const SLOT_EXCEPTION_CHECK: usize = 228;

unsafe fn vtable_slot(env: *mut JNIEnv, idx: usize) -> Result<*const c_void, RemoteError> {
    if env.is_null() || (*env).is_null() {
        return Err(RemoteError::Io("Null JNIEnv pointer".to_string()));
    }
    let fn_ptr = *(*env).add(idx);
    if fn_ptr.is_null() {
        return Err(RemoteError::Io(format!("Null JNI vtable slot {idx}")));
    }
    Ok(fn_ptr)
}

unsafe fn jni_throw_runtime_exception(env: *mut JNIEnv, message: &str) {
    let Ok(find_ptr) = vtable_slot(env, SLOT_FIND_CLASS) else {
        return;
    };
    let Ok(throw_ptr) = vtable_slot(env, SLOT_THROW_NEW) else {
        return;
    };
    let find_class: unsafe extern "C" fn(*mut JNIEnv, *const c_char) -> jclass =
        transmute(find_ptr);
    let throw_new: unsafe extern "C" fn(*mut JNIEnv, jclass, *const c_char) -> jint =
        transmute(throw_ptr);
    let clean: String = message
        .chars()
        .map(|c| if c.is_ascii() && c != '\0' { c } else { '?' })
        .collect();
    let c_msg = CString::new(clean).unwrap_or_default();
    let cls = find_class(env, c"java/lang/RuntimeException".as_ptr());
    if !cls.is_null() {
        let _ = throw_new(env, cls, c_msg.as_ptr());
        jni_delete_local_ref(env, cls);
    }
}

unsafe fn jni_exception_check_and_clear(env: *mut JNIEnv) -> bool {
    let Ok(chk_ptr) = vtable_slot(env, SLOT_EXCEPTION_CHECK) else {
        return false;
    };
    let chk: unsafe extern "C" fn(*mut JNIEnv) -> jboolean = transmute(chk_ptr);
    if chk(env) != JNI_FALSE {
        if let Ok(clr_ptr) = vtable_slot(env, SLOT_EXCEPTION_CLEAR) {
            let clr: unsafe extern "C" fn(*mut JNIEnv) = transmute(clr_ptr);
            clr(env);
        }
        return true;
    }
    false
}

unsafe fn jni_delete_local_ref(env: *mut JNIEnv, obj: jobject) {
    if obj.is_null() {
        return;
    }
    if let Ok(del_ptr) = vtable_slot(env, SLOT_DELETE_LOCAL_REF) {
        let del: unsafe extern "C" fn(*mut JNIEnv, jobject) = transmute(del_ptr);
        del(env, obj);
    }
}

unsafe fn jni_get_string(env: *mut JNIEnv, s: jstring) -> Result<String, RemoteError> {
    if s.is_null() {
        return Err(RemoteError::Config("Null Java string argument".to_string()));
    }
    let len_ptr = vtable_slot(env, SLOT_GET_STRING_LENGTH)?;
    let get_ptr = vtable_slot(env, SLOT_GET_STRING_CHARS)?;
    let rel_ptr = vtable_slot(env, SLOT_RELEASE_STRING_CHARS)?;
    let len_fn: unsafe extern "C" fn(*mut JNIEnv, jstring) -> jsize = transmute(len_ptr);
    let get_fn: unsafe extern "C" fn(*mut JNIEnv, jstring, *mut jboolean) -> *const jchar =
        transmute(get_ptr);
    let rel_fn: unsafe extern "C" fn(*mut JNIEnv, jstring, *const jchar) = transmute(rel_ptr);

    let len = len_fn(env, s);
    if len < 0 {
        return Err(RemoteError::ProtocolViolation(
            "Negative Java string length".to_string(),
        ));
    }
    if len == 0 {
        return Ok(String::new());
    }
    let chars = get_fn(env, s, ptr::null_mut());
    if chars.is_null() {
        let _ = jni_exception_check_and_clear(env);
        return Err(RemoteError::Io("GetStringChars returned null".to_string()));
    }
    let slice = std::slice::from_raw_parts(chars, len as usize);
    let out = String::from_utf16_lossy(slice);
    rel_fn(env, s, chars);
    Ok(out)
}

unsafe fn jni_new_string(env: *mut JNIEnv, text: &str) -> Result<jstring, RemoteError> {
    let new_ptr = vtable_slot(env, SLOT_NEW_STRING)?;
    let new_fn: unsafe extern "C" fn(*mut JNIEnv, *const jchar, jsize) -> jstring =
        transmute(new_ptr);
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let len = jsize::try_from(utf16.len())
        .map_err(|_| RemoteError::ProtocolViolation("UTF-16 string exceeds jsize".to_string()))?;
    let ptr_arg = if utf16.is_empty() {
        ptr::null()
    } else {
        utf16.as_ptr()
    };
    let js = new_fn(env, ptr_arg, len);
    if js.is_null() {
        let _ = jni_exception_check_and_clear(env);
        return Err(RemoteError::Io("NewString allocation failed".to_string()));
    }
    Ok(js)
}

unsafe fn jni_get_bytes(env: *mut JNIEnv, arr: jbyteArray) -> Result<Vec<u8>, RemoteError> {
    if arr.is_null() {
        return Err(RemoteError::Config("Null Java byte[] argument".to_string()));
    }
    let len_ptr = vtable_slot(env, SLOT_GET_ARRAY_LENGTH)?;
    let reg_ptr = vtable_slot(env, SLOT_GET_BYTE_ARRAY_REGION)?;
    let len_fn: unsafe extern "C" fn(*mut JNIEnv, jobject) -> jsize = transmute(len_ptr);
    let reg_fn: unsafe extern "C" fn(*mut JNIEnv, jbyteArray, jsize, jsize, *mut jbyte) =
        transmute(reg_ptr);

    let len = len_fn(env, arr);
    if len < 0 {
        return Err(RemoteError::ProtocolViolation(
            "Negative byte[] length".to_string(),
        ));
    }
    let mut out = vec![0u8; len as usize];
    if len > 0 {
        reg_fn(env, arr, 0, len, out.as_mut_ptr() as *mut jbyte);
        if jni_exception_check_and_clear(env) {
            return Err(RemoteError::Io("GetByteArrayRegion failed".to_string()));
        }
    }
    Ok(out)
}

unsafe fn jni_new_bytes(env: *mut JNIEnv, data: &[u8]) -> Result<jbyteArray, RemoteError> {
    let len = jsize::try_from(data.len())
        .map_err(|_| RemoteError::ProtocolViolation("byte[] exceeds jsize".to_string()))?;
    let new_ptr = vtable_slot(env, SLOT_NEW_BYTE_ARRAY)?;
    let set_ptr = vtable_slot(env, SLOT_SET_BYTE_ARRAY_REGION)?;
    let new_fn: unsafe extern "C" fn(*mut JNIEnv, jsize) -> jbyteArray = transmute(new_ptr);
    let set_fn: unsafe extern "C" fn(*mut JNIEnv, jbyteArray, jsize, jsize, *const jbyte) =
        transmute(set_ptr);

    let arr = new_fn(env, len);
    if arr.is_null() {
        let _ = jni_exception_check_and_clear(env);
        return Err(RemoteError::Io(
            "NewByteArray allocation failed".to_string(),
        ));
    }
    if len > 0 {
        set_fn(env, arr, 0, len, data.as_ptr() as *const jbyte);
        if jni_exception_check_and_clear(env) {
            jni_delete_local_ref(env, arr);
            return Err(RemoteError::Io("SetByteArrayRegion failed".to_string()));
        }
    }
    Ok(arr)
}

unsafe fn jni_new_ints(env: *mut JNIEnv, data: &[i32]) -> Result<jintArray, RemoteError> {
    let len = jsize::try_from(data.len())
        .map_err(|_| RemoteError::ProtocolViolation("int[] exceeds jsize".to_string()))?;
    let new_ptr = vtable_slot(env, SLOT_NEW_INT_ARRAY)?;
    let set_ptr = vtable_slot(env, SLOT_SET_INT_ARRAY_REGION)?;
    let new_fn: unsafe extern "C" fn(*mut JNIEnv, jsize) -> jintArray = transmute(new_ptr);
    let set_fn: unsafe extern "C" fn(*mut JNIEnv, jintArray, jsize, jsize, *const jint) =
        transmute(set_ptr);

    let arr = new_fn(env, len);
    if arr.is_null() {
        let _ = jni_exception_check_and_clear(env);
        return Err(RemoteError::Io("NewIntArray allocation failed".to_string()));
    }
    if len > 0 {
        set_fn(env, arr, 0, len, data.as_ptr());
        if jni_exception_check_and_clear(env) {
            jni_delete_local_ref(env, arr);
            return Err(RemoteError::Io("SetIntArrayRegion failed".to_string()));
        }
    }
    Ok(arr)
}

unsafe fn jni_decode_jpeg_via_bridge(
    env: *mut JNIEnv,
    bridge_cls: jclass,
    jpeg_bytes: &[u8],
    tw: u32,
    th: u32,
) -> Result<Vec<u8>, RemoteError> {
    let get_static_ptr = vtable_slot(env, SLOT_GET_STATIC_METHOD_ID)?;
    let call_static_ptr = vtable_slot(env, SLOT_CALL_STATIC_OBJECT_METHOD_A)?;
    let get_static: unsafe extern "C" fn(
        *mut JNIEnv,
        jclass,
        *const c_char,
        *const c_char,
    ) -> jmethodID = transmute(get_static_ptr);
    let call_static: unsafe extern "C" fn(
        *mut JNIEnv,
        jclass,
        jmethodID,
        *const jvalue,
    ) -> jobject = transmute(call_static_ptr);

    let mid = get_static(
        env,
        bridge_cls,
        c"decodeJpegTileRgba".as_ptr(),
        c"([BII)[B".as_ptr(),
    );
    if mid.is_null() || jni_exception_check_and_clear(env) {
        return Err(RemoteError::Io(
            "NativeBridge.decodeJpegTileRgba method lookup failed".to_string(),
        ));
    }

    let j_jpeg = jni_new_bytes(env, jpeg_bytes)?;
    let args = [
        jvalue { l: j_jpeg },
        jvalue { i: tw as jint },
        jvalue { i: th as jint },
    ];
    let out_obj = call_static(env, bridge_cls, mid, args.as_ptr());
    jni_delete_local_ref(env, j_jpeg);

    if jni_exception_check_and_clear(env) || out_obj.is_null() {
        return Err(RemoteError::ProtocolViolation(
            "Android BitmapFactory failed decoding JPEG tile".to_string(),
        ));
    }
    let decoded = jni_get_bytes(env, out_obj);
    jni_delete_local_ref(env, out_obj);
    decoded
}

unsafe fn jni_emit_progress(env: *mut JNIEnv, listener: jobject, done: u64, total: u64) {
    if listener.is_null() {
        return;
    }
    let Ok(find_ptr) = vtable_slot(env, SLOT_FIND_CLASS) else {
        return;
    };
    let Ok(mid_ptr) = vtable_slot(env, SLOT_GET_METHOD_ID) else {
        return;
    };
    let Ok(call_ptr) = vtable_slot(env, SLOT_CALL_VOID_METHOD_A) else {
        return;
    };
    let find_cls: unsafe extern "C" fn(*mut JNIEnv, *const c_char) -> jclass = transmute(find_ptr);
    let get_mid: unsafe extern "C" fn(
        *mut JNIEnv,
        jclass,
        *const c_char,
        *const c_char,
    ) -> jmethodID = transmute(mid_ptr);
    let call_void: unsafe extern "C" fn(*mut JNIEnv, jobject, jmethodID, *const jvalue) =
        transmute(call_ptr);

    let cls = find_cls(
        env,
        c"org/banyux/desktopremote/bridge/TransferProgressListener".as_ptr(),
    );
    if cls.is_null() || jni_exception_check_and_clear(env) {
        return;
    }
    let mid = get_mid(env, cls, c"onProgress".as_ptr(), c"(JJ)V".as_ptr());
    if !mid.is_null() && !jni_exception_check_and_clear(env) {
        let args = [jvalue { j: done as jlong }, jvalue { j: total as jlong }];
        call_void(env, listener, mid, args.as_ptr());
        let _ = jni_exception_check_and_clear(env);
    }
    jni_delete_local_ref(env, cls);
}

unsafe fn guard_jni<T>(
    env: *mut JNIEnv,
    fallback: T,
    body: impl FnOnce() -> Result<T, RemoteError>,
) -> T {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(val)) => val,
        Ok(Err(err)) => {
            jni_throw_runtime_exception(env, &err.to_string());
            fallback
        }
        Err(_) => {
            jni_throw_runtime_exception(env, "Internal panic caught at Rust JNI boundary");
            fallback
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeGenerateIdentityJson(
    env: *mut JNIEnv,
    _cls: jclass,
) -> jstring {
    guard_jni(env, ptr::null_mut(), || {
        let json = AndroidSessionManager::generate_identity_json()?;
        jni_new_string(env, &json)
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeExportBdrkey(
    env: *mut JNIEnv,
    _cls: jclass,
    pkcs8_hex: jstring,
    known_hosts_json: jstring,
    passphrase: jstring,
) -> jbyteArray {
    guard_jni(env, ptr::null_mut(), || {
        let hex = jni_get_string(env, pkcs8_hex)?;
        let hosts = jni_get_string(env, known_hosts_json)?;
        let pass = jni_get_string(env, passphrase)?;
        let bytes = AndroidSessionManager::export_bdrkey_json(&hex, &hosts, &pass)?;
        jni_new_bytes(env, &bytes)
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeImportBdrkeyJson(
    env: *mut JNIEnv,
    _cls: jclass,
    blob: jbyteArray,
    passphrase: jstring,
) -> jstring {
    guard_jni(env, ptr::null_mut(), || {
        let raw = jni_get_bytes(env, blob)?;
        let pass = jni_get_string(env, passphrase)?;
        let json = AndroidSessionManager::import_bdrkey_json(&raw, &pass)?;
        jni_new_string(env, &json)
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativePairBeginJson(
    env: *mut JNIEnv,
    _cls: jclass,
    endpoint: jstring,
    pkcs8_der: jbyteArray,
    client_name: jstring,
    pairing_code: jstring,
) -> jstring {
    guard_jni(env, ptr::null_mut(), || {
        let ep = jni_get_string(env, endpoint)?;
        let der = jni_get_bytes(env, pkcs8_der)?;
        let name = jni_get_string(env, client_name)?;
        let code = jni_get_string(env, pairing_code)?;
        let preview = AndroidSessionManager::global().pair_begin(&ep, &der, &name, &code)?;
        let json = serde_json::to_string(&preview)?;
        jni_new_string(env, &json)
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeConnectEndpoints(
    env: *mut JNIEnv,
    _cls: jclass,
    endpoints_json: jstring,
    pkcs8_der: jbyteArray,
    expected_host_spki: jstring,
    per_attempt_timeout_ms: jlong,
) -> jlong {
    guard_jni(env, 0, || {
        let eps_raw = jni_get_string(env, endpoints_json)?;
        let endpoints: Vec<String> = serde_json::from_str(&eps_raw)?;
        let der = jni_get_bytes(env, pkcs8_der)?;
        let spki = jni_get_string(env, expected_host_spki)?;
        let timeout = u64::try_from(per_attempt_timeout_ms).unwrap_or(1200);
        let handle =
            AndroidSessionManager::global().connect_endpoints(&endpoints, &der, &spki, timeout)?;
        Ok(handle as jlong)
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeConnectedEndpoint(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
) -> jstring {
    guard_jni(env, ptr::null_mut(), || {
        let ep = AndroidSessionManager::global().connected_endpoint(handle as u64)?;
        jni_new_string(env, &ep)
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeOpenShell(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    cols: jint,
    rows: jint,
) {
    guard_jni(env, (), || {
        let c = u16::try_from(cols).unwrap_or(80);
        let r = u16::try_from(rows).unwrap_or(24);
        AndroidSessionManager::global().open_shell(handle as u64, c, r)
    });
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeShellWrite(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    data: jbyteArray,
) {
    guard_jni(env, (), || {
        let bytes = jni_get_bytes(env, data)?;
        AndroidSessionManager::global().shell_write(handle as u64, &bytes)
    });
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeShellSpecialKey(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    key_name: jstring,
    ctrl: jboolean,
    alt: jboolean,
) {
    guard_jni(env, (), || {
        let key = jni_get_string(env, key_name)?;
        AndroidSessionManager::global().shell_special_key(
            handle as u64,
            &key,
            ctrl != JNI_FALSE,
            alt != JNI_FALSE,
        )
    });
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeShellResize(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    cols: jint,
    rows: jint,
) {
    guard_jni(env, (), || {
        let c = u16::try_from(cols).unwrap_or(80);
        let r = u16::try_from(rows).unwrap_or(24);
        AndroidSessionManager::global().shell_resize(handle as u64, c, r)
    });
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeShellSnapshotPacked(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    scroll_offset: jint,
) -> jintArray {
    guard_jni(env, ptr::null_mut(), || {
        let off = usize::try_from(scroll_offset.max(0)).unwrap_or(0);
        let snap = AndroidSessionManager::global().shell_snapshot(handle as u64, off)?;
        let mut out = Vec::with_capacity(4 + snap.packed_cells.len());
        out.push(i32::from(snap.cols));
        out.push(i32::from(snap.rows));
        out.push(snap.scrollback_len as i32);
        out.push(i32::from(snap.shell_alive));
        out.extend_from_slice(&snap.packed_cells);
        jni_new_ints(env, &out)
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeStartDesktopStream(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    codec_id: jint,
    target_fps: jint,
    scale_percent: jint,
) -> jintArray {
    guard_jni(env, ptr::null_mut(), || {
        let (w, h, negotiated) = AndroidSessionManager::global().start_desktop_stream(
            handle as u64,
            codec_id.clamp(1, 2) as u8,
            target_fps.clamp(5, 60) as u8,
            scale_percent.clamp(25, 100) as u8,
        )?;
        jni_new_ints(env, &[w as i32, h as i32, i32::from(negotiated)])
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeStopDesktopStream(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
) {
    guard_jni(env, (), || {
        AndroidSessionManager::global().stop_desktop_stream(handle as u64)
    });
}

#[cfg(target_os = "android")]
#[repr(C)]
struct AndroidBitmapInfo {
    width: u32,
    height: u32,
    stride: u32,
    format: i32,
    flags: u32,
}

#[cfg(target_os = "android")]
const ANDROID_BITMAP_FORMAT_RGBA_8888: i32 = 1;

#[cfg(target_os = "android")]
#[link(name = "jnigraphics")]
extern "C" {
    fn AndroidBitmap_getInfo(
        env: *mut JNIEnv,
        jbitmap: jobject,
        info: *mut AndroidBitmapInfo,
    ) -> i32;
    fn AndroidBitmap_lockPixels(
        env: *mut JNIEnv,
        jbitmap: jobject,
        addr_ptr: *mut *mut c_void,
    ) -> i32;
    fn AndroidBitmap_unlockPixels(env: *mut JNIEnv, jbitmap: jobject) -> i32;
}

const BITMAP_MISMATCH_SENTINEL: &str = "__BDR_BITMAP_DIM_MISMATCH__";

#[cfg(target_os = "android")]
unsafe fn blit_dirty_rgba_into_jbitmap(
    env: *mut JNIEnv,
    jbitmap: jobject,
    rgba: &[u8],
    fw: u32,
    fh: u32,
    dirty: DirtyBounds,
) -> Result<(), RemoteError> {
    if jbitmap.is_null() {
        return Err(RemoteError::Config(
            "Target Android Bitmap is null".to_string(),
        ));
    }
    let mut info = AndroidBitmapInfo {
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
        flags: 0,
    };
    if AndroidBitmap_getInfo(env, jbitmap, &mut info) != 0 {
        return Err(RemoteError::Io("AndroidBitmap_getInfo failed".to_string()));
    }
    if info.format != ANDROID_BITMAP_FORMAT_RGBA_8888
        || info.width != fw
        || info.height != fh
        || info.stride < fw.saturating_mul(4)
    {
        return Err(RemoteError::Config(BITMAP_MISMATCH_SENTINEL.to_string()));
    }
    let src_stride = (fw as usize).saturating_mul(4);
    if rgba.len() < (fh as usize).saturating_mul(src_stride) {
        return Err(RemoteError::ProtocolViolation(
            "Source RGBA buffer smaller than declared frame dimensions".to_string(),
        ));
    }

    let mut pixels_void: *mut c_void = ptr::null_mut();
    if AndroidBitmap_lockPixels(env, jbitmap, &mut pixels_void) != 0 || pixels_void.is_null() {
        return Err(RemoteError::Io(
            "AndroidBitmap_lockPixels failed".to_string(),
        ));
    }

    let x1 = dirty.x.min(fw) as usize;
    let y1 = dirty.y.min(fh) as usize;
    let x2 = dirty.x.saturating_add(dirty.width).min(fw) as usize;
    let y2 = dirty.y.saturating_add(dirty.height).min(fh) as usize;
    let dst_stride = info.stride as usize;
    let dst_base = pixels_void as *mut u8;

    if x2 > x1 && y2 > y1 {
        let copy_bytes = (x2 - x1) * 4;
        for row in y1..y2 {
            let src_off = row * src_stride + x1 * 4;
            let dst_off = row * dst_stride + x1 * 4;
            ptr::copy_nonoverlapping(
                rgba.as_ptr().add(src_off),
                dst_base.add(dst_off),
                copy_bytes,
            );
        }
    }

    let _ = AndroidBitmap_unlockPixels(env, jbitmap);
    Ok(())
}

#[cfg(not(target_os = "android"))]
unsafe fn blit_dirty_rgba_into_jbitmap(
    _env: *mut JNIEnv,
    _jbitmap: jobject,
    _rgba: &[u8],
    _fw: u32,
    _fh: u32,
    _dirty: DirtyBounds,
) -> Result<(), RemoteError> {
    Err(RemoteError::UnsupportedBackend(
        "AndroidBitmap NDK blitter is only available on target_os=android".to_string(),
    ))
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativePollDirtyTilesBitmap(
    env: *mut JNIEnv,
    cls: jclass,
    handle: jlong,
    jbitmap: jobject,
    wait_ms: jint,
) -> jint {
    guard_jni(env, 0, || {
        let mgr = AndroidSessionManager::global();
        let res = mgr.poll_coalesced_dirty_tiles(
            handle as u64,
            wait_ms.max(0) as u64,
            |jpeg, tw, th| jni_decode_jpeg_via_bridge(env, cls, jpeg, tw, th),
            |rgba, fw, fh, dirty| blit_dirty_rgba_into_jbitmap(env, jbitmap, rgba, fw, fh, dirty),
        );
        match res {
            Ok(Some(_)) => Ok(1),
            Ok(None) => Ok(0),
            Err(RemoteError::Config(ref msg)) if msg == BITMAP_MISMATCH_SENTINEL => Ok(-2),
            Err(e) => Err(e),
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeGetCanvasDimensions(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
) -> jintArray {
    guard_jni(env, ptr::null_mut(), || {
        let (w, h) = AndroidSessionManager::global().compositor_dimensions(handle as u64)?;
        jni_new_ints(env, &[w as i32, h as i32])
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeSyncCanvasToBitmap(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    jbitmap: jobject,
) -> jint {
    guard_jni(env, 0, || {
        let mgr = AndroidSessionManager::global();
        let res = mgr.sync_current_canvas(handle as u64, |rgba, fw, fh, dirty| {
            blit_dirty_rgba_into_jbitmap(env, jbitmap, rgba, fw, fh, dirty)
        });
        match res {
            Ok(true) => Ok(1),
            Ok(false) => Ok(0),
            Err(RemoteError::Config(ref msg)) if msg == BITMAP_MISMATCH_SENTINEL => Ok(-2),
            Err(e) => Err(e),
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeWaitForDesktopPacket(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    timeout_ms: jint,
) -> jboolean {
    guard_jni(env, JNI_FALSE, || {
        let ready = AndroidSessionManager::global()
            .wait_for_desktop_packet(handle as u64, timeout_ms.max(0) as u64)?;
        Ok(if ready { JNI_TRUE } else { JNI_FALSE })
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativePollDesktopFrame(
    env: *mut JNIEnv,
    cls: jclass,
    handle: jlong,
) -> jbyteArray {
    guard_jni(env, ptr::null_mut(), || {
        let mgr = AndroidSessionManager::global();
        let Some(pkt) = mgr.poll_desktop_packet(handle as u64)? else {
            return Ok(ptr::null_mut());
        };
        if pkt.codec_id == CODEC_DIRTY_TILES {
            let rgba = mgr.composite_dirty_tiles_rgba(handle as u64, &pkt, |jpeg, tw, th| {
                jni_decode_jpeg_via_bridge(env, cls, jpeg, tw, th)
            })?;
            let mut framed = Vec::with_capacity(8 + rgba.len());
            framed.push(CODEC_DIRTY_TILES);
            framed.push(u8::from(pkt.is_keyframe));
            framed.extend_from_slice(&(pkt.width as u16).to_be_bytes());
            framed.extend_from_slice(&(pkt.height as u16).to_be_bytes());
            framed.extend_from_slice(&0u16.to_be_bytes());
            framed.extend_from_slice(&rgba);
            jni_new_bytes(env, &framed)
        } else {
            // OpenH264: wire_bytes already carries [2, is_keyframe, w_hi, w_lo, h_hi, h_lo, 0, 0, ...Annex-B NALs]
            jni_new_bytes(env, &pkt.wire_bytes)
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeSendInputJson(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    json_event: jstring,
) {
    guard_jni(env, (), || {
        let js = jni_get_string(env, json_event)?;
        AndroidSessionManager::global().send_input_json(handle as u64, &js)
    });
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeSendClipboardUtf8(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    text: jstring,
) {
    guard_jni(env, (), || {
        let t = jni_get_string(env, text)?;
        AndroidSessionManager::global().send_clipboard_utf8(handle as u64, &t)
    });
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeIsSessionAlive(
    _env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
) -> jboolean {
    match catch_unwind(AssertUnwindSafe(|| {
        if handle > 0 && AndroidSessionManager::global().is_session_alive(handle as u64) {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    })) {
        Ok(v) => v,
        Err(_) => JNI_FALSE,
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeUploadFd(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    detached_fd: jint,
    filename: jstring,
    overwrite_policy_code: jint,
    scratch_dir: jstring,
    progress_listener: jobject,
) -> jstring {
    // Wrap detached_fd immediately in OwnedFd so ANY early JNI string error closes it without leaking!
    let mut fd_guard = (detached_fd >= 0).then(|| OwnedFd::from_raw_fd(detached_fd));
    guard_jni(env, ptr::null_mut(), || {
        let owned = fd_guard.take().ok_or_else(|| {
            RemoteError::Io("Invalid negative upload file descriptor".to_string())
        })?;
        let fname = jni_get_string(env, filename)?;
        let scratch = PathBuf::from(jni_get_string(env, scratch_dir)?);
        let policy = match overwrite_policy_code {
            1 => OverwritePolicy::RejectIfExists,
            2 => OverwritePolicy::OverwriteConfirmed,
            _ => OverwritePolicy::RenameUnique,
        };
        let env_addr = env as usize;
        let listener_addr = progress_listener as usize;
        let saved = AndroidSessionManager::global().upload_fd(
            handle as u64,
            owned.into_raw_fd(),
            &fname,
            policy,
            &scratch,
            Some(&move |done, total| {
                jni_emit_progress(
                    env_addr as *mut JNIEnv,
                    listener_addr as jobject,
                    done,
                    total,
                );
            }),
        )?;
        jni_new_string(env, &saved)
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeDownloadFd(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
    remote_rel_path: jstring,
    detached_fd: jint,
    progress_listener: jobject,
) -> jlong {
    let mut fd_guard = (detached_fd >= 0).then(|| OwnedFd::from_raw_fd(detached_fd));
    guard_jni(env, -1, || {
        let owned = fd_guard.take().ok_or_else(|| {
            RemoteError::Io("Invalid negative download file descriptor".to_string())
        })?;
        let rel = jni_get_string(env, remote_rel_path)?;
        let env_addr = env as usize;
        let listener_addr = progress_listener as usize;
        let written = AndroidSessionManager::global().download_fd(
            handle as u64,
            &rel,
            owned.into_raw_fd(),
            Some(&move |done, total| {
                jni_emit_progress(
                    env_addr as *mut JNIEnv,
                    listener_addr as jobject,
                    done,
                    total,
                );
            }),
        )?;
        Ok(written as jlong)
    })
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeCancelTransfer(
    env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
) {
    guard_jni(env, (), || {
        AndroidSessionManager::global().cancel_active_transfer(handle as u64)
    });
}

#[no_mangle]
pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_nativeDisconnect(
    _env: *mut JNIEnv,
    _cls: jclass,
    handle: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        AndroidSessionManager::global().disconnect(handle as u64);
    }));
}
