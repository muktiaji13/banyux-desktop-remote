# BANYUX Desktop Remote v0.1.1 (Atomic Typing, Low-Latency Video & Dual-Bar UI) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate X11 typing autorepeat glitches (`"kurrrrrrsor"`), cut `1920x1080` Desktop Mode video latency end-to-end without raising CPU/RAM overhead, and add toggleable Fullscreen plus a permanent bottom `Keys` + inline keyboard dock on Android.

**Architecture:** Extend `InputEvent` with backward-compatible atomic `KeyTap` and `TypeText` variants executed in single-flush XTest bursts while removing synchronous `loginctl` subprocess blocking from the host input path. Eliminate full-frame `8.29 MB` clones on both Host (multi-rect XDamage partial BGRA->RGBA conversion, borrowed capture buffer, strided TurboJPEG, elapsed-adjusted frame pacing) and Android (`Condvar` frame wakeup, coalesced `DirtyTiles` queue draining, and direct dirty-rect blitting via NDK `AndroidBitmap_lockPixels`), paired with a dual-bar Desktop UI (`Top` mode/fullscreen bar + `Bottom` `Keys` & inline keyboard bar).

**Tech Stack:** Rust 2021, X11 (`XShm`, `XDamage`, `XTest`), TurboJPEG, Zstd, Android NDK r26b (`libjnigraphics.so` API 26), Kotlin (`minSdk 26`, zero external UI dependencies).

**Spec:** `docs/superpowers/specs/2026-12-08-banyux-remote-v011-ux-perf-design.md`

## Global Constraints

- Zero new Cargo crates or Android Gradle dependencies (`100%` offline reproducible build).
- Zero `.unwrap()` or `.expect()` in production Rust library crates (`remote-core`, `remote-backends`, `remote-android-ffi`).
- Preserve exact 5 Android manifest permissions (`INTERNET`, `ACCESS_NETWORK_STATE`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_DATA_SYNC`, `POST_NOTIFICATIONS`).
- Static desktop (`0` XDamage events) must continue encoding and transmitting `0 B/s`.
- Single-threaded / sequential builds (`CARGO_BUILD_JOBS=1`, `--max-workers=1`) on this 0-swap workstation.

## Review Focus

1. Oversized or control-character `TypeText` payloads (`> 4096` bytes, embedded `\r\n`, tabs, or unmapped Unicode codepoints): must reject `> MAX_TYPE_TEXT_BYTES` cleanly with `ProtocolViolation`, normalize `\r\n`/`\n` to `XK_Return` and `\t` to `XK_Tab`, and never leave Shift (`0xFFE1`) or temporary keycodes depressed on exit or error.
2. Multi-packet `DirtyTiles` coalescing when a resolution change or keyframe arrives mid-queue: compositor must resize cleanly and reset/expand `DirtyBounds` to the new dimensions without out-of-bounds slice panics.
3. `AndroidBitmap_lockPixels` stride mismatch (`info.stride != info.width * 4` on padded GPU surfaces) or dimension mismatch before `configureStreamGeometry` runs on the UI thread: must copy row-by-row using `info.stride` and return `false` cleanly (without corrupting memory) if `Bitmap` dimensions or format (`ANDROID_BITMAP_FORMAT_RGBA_8888`) do not match the composited frame.
4. Fullscreen toggle state across tab switches (`Desktop` -> `Devices` -> `Desktop`) and session disconnect: leaving the `Desktop` tab or disconnecting must automatically restore `MainActivity`'s bottom navigation bar and system bars so the user is never trapped without navigation tabs.
5. Disjoint XDamage rectangles touching screen edges (`x + w == 1920`, `y + h == 1080`) and >16 burst damage events: coalescing must clamp strictly within `[0..width, 0..height]` and collapse gracefully without dropping damaged pixels.

---

### Task 1: Atomic Anti-Autorepeat Typing (`KeyTap` & `TypeText`) + Non-Blocking Lock Cache

**Files:**
- Modify: `crates/remote-core/src/protocol.rs`
- Modify: `crates/remote-backends/csrc/x11_input_shim.c`
- Modify: `crates/remote-backends/src/x11_input.rs`
- Modify: `crates/remote-backends/src/probe.rs`
- Modify: `apps/host-service/src/session.rs`
- Create: `tests/v011_typing_and_latency_tests.rs`

**Interfaces:**
- Produces in `remote_core::protocol`:
  - `pub const MAX_TYPE_TEXT_BYTES: usize = 4096;`
  - `pub const MAX_KEY_TAP_MODIFIERS: usize = 8;`
  - `InputEvent::KeyTap { keysym: u32, #[serde(default)] modifiers: Vec<u32> }`
  - `InputEvent::TypeText { text: String }`
- Produces in `remote_backends::probe`:
  - `pub fn fast_cached_session_lock_state() -> LockState` (returns atomic cached `LockState` in `O(1)` nanoseconds and triggers at most one background refresh thread when older than `1500 ms`; caches `XDG_SESSION_ID` lookup once).

- [ ] **Step 1: Write failing tests in `tests/v011_typing_and_latency_tests.rs` for atomic `KeyTap`, `TypeText` (`"kursor"` + shifted symbols + `\n`/`\t` + `>4096` byte rejection), and non-blocking `fast_cached_session_lock_state`**

```rust
#[test]
fn type_text_and_key_tap_wire_validation_and_x11_atomic_injection() {
    // 1. Wire roundtrip for KeyTap and TypeText
    // 2. Rejects TypeText > MAX_TYPE_TEXT_BYTES (4096) and KeyTap modifiers > 8
    // 3. Under Xvfb (DISPLAY present), injecting TypeText { text: "Kursor!_123\n".into() }
    //    and KeyTap { keysym: 0xFF09, modifiers: vec![0xFFE9] } leaves 0 held keys in XQueryKeymap
}

#[test]
fn fast_cached_lock_state_never_blocks_caller_thread() {
    // Subsequent calls within refresh window complete in < 1ms total across 1000 iterations
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `CARGO_BUILD_JOBS=1 cargo test --test v011_typing_and_latency_tests`
Expected: FAIL (compile error: `InputEvent::KeyTap`, `InputEvent::TypeText`, `MAX_TYPE_TEXT_BYTES`, and `fast_cached_session_lock_state` do not exist).

- [ ] **Step 3: Implement atomic `KeyTap` / `TypeText` and non-blocking lock-state cache**

1. In `crates/remote-core/src/protocol.rs`, remove `Copy` from `InputEvent` and add `KeyTap { keysym: u32, #[serde(default)] modifiers: Vec<u32> }` (`op = "key_tap"`) and `TypeText { text: String }` (`op = "type_text"`), plus `MAX_TYPE_TEXT_BYTES = 4096` and `MAX_KEY_TAP_MODIFIERS = 8`.
2. In `crates/remote-backends/csrc/x11_input_shim.c`, add `int bdr_x11_in_key_tap(void *handle, unsigned long keysym, const unsigned long *mods, int mod_count)` that resolves keycodes (falling back to an unused scratch keycode via `XGetKeyboardMapping`/`XChangeKeyboardMapping` if `XKeysymToKeycode` returns `0`), emits modifier presses + key press + key release + reverse modifier releases back-to-back, and flushes with a single `XSync(ctx->dpy, False)` so zero network or scheduling delay can ever occur between press and release.
3. In `crates/remote-backends/src/x11_input.rs`, validate `modifiers.len() <= MAX_KEY_TAP_MODIFIERS` and `text.len() <= MAX_TYPE_TEXT_BYTES`; map `TypeText` characters (`\r\n`/`\n` -> `0xFF0D`, `\t` -> `0xFF09`, shifted ASCII `'A'..='Z'` & `"~!@#$%^&*()_+{}|:\"<>?"` with `0xFFE1` Shift modifier, ASCII `0x20..=0x7E` direct keysym, other Unicode `cp` -> `0x0100_0000 | cp as u32`) through `bdr_x11_in_key_tap`.
4. In `crates/remote-backends/src/probe.rs` & `apps/host-service/src/session.rs`, cache `resolve_graphical_session_id()` in a `OnceLock<Option<String>>`, implement `fast_cached_session_lock_state()` backed by an atomic state + non-blocking background refresh (`1500 ms` TTL), and use `fast_cached_session_lock_state()` in `handle_desktop_input_frame` and `spawn_desktop_capture_worker` instead of calling synchronous `probe_desktop_session()` on every input packet.

- [ ] **Step 4: Run tests under Xvfb to verify GREEN**

Run: `CARGO_BUILD_JOBS=1 xvfb-run -a -s "-noreset -screen 0 1280x720x24" cargo test --test v011_typing_and_latency_tests --test stage6_remote_input_tests`
Expected: PASS (`0` failures).

- [ ] **Step 5: Commit Task 1**

```bash
git add crates/remote-core/src/protocol.rs crates/remote-backends/csrc/x11_input_shim.c crates/remote-backends/src/x11_input.rs crates/remote-backends/src/probe.rs apps/host-service/src/session.rs tests/v011_typing_and_latency_tests.rs
git commit -m "fix(input): add atomic KeyTap/TypeText injection and non-blocking lock cache"
```

---

### Task 2: Low-Latency End-to-End Video Pipeline (Host Multi-Rect Zero-Clone + Android Coalesced Queue & Direct Bitmap Blit)

**Files:**
- Modify: `crates/remote-backends/csrc/x11_capture_shim.c`
- Modify: `crates/remote-backends/src/x11_capture.rs`
- Modify: `crates/remote-backends/src/capture.rs`
- Modify: `crates/remote-backends/csrc/codec_shim.c`
- Modify: `crates/remote-backends/src/codec.rs`
- Modify: `apps/host-service/src/session.rs`
- Modify: `crates/remote-android-ffi/src/dirty_tiles_android.rs`
- Modify: `crates/remote-android-ffi/src/session_core.rs`
- Modify: `crates/remote-android-ffi/src/jni_bridge.rs`
- Modify: `tests/v011_typing_and_latency_tests.rs`

**Interfaces:**
- Produces in `remote_android_ffi::dirty_tiles_android`:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct DirtyBounds { pub x: u32, pub y: u32, pub width: u32, pub height: u32 }`
  - `AndroidDirtyTilesCompositor::apply_wire_packet_bounds<F>(&mut self, raw_video_frame: &[u8], decode_jpeg_rgba: F) -> Result<(u32, u32, DirtyBounds), RemoteError>`
- Produces in `remote_android_ffi::session_core`:
  - `pub struct CoalescedDirtyFrame { pub width: u32, pub height: u32, pub dirty: DirtyBounds, pub is_keyframe: bool }`
  - `AndroidSessionManager::wait_for_desktop_packet(&self, handle: u64, timeout_ms: u64) -> Result<bool, RemoteError>`
  - `AndroidSessionManager::poll_coalesced_dirty_tiles<F, B>(&self, handle: u64, wait_ms: u64, jpeg_cb: F, blit_cb: B) -> Result<Option<CoalescedDirtyFrame>, RemoteError>`
- Produces in `remote_android_ffi::jni_bridge`:
  - `Java_org_banyux_desktopremote_bridge_NativeBridge_nativePollDirtyTilesBitmap(env: *mut JNIEnv, cls: jclass, handle: jlong, jbitmap: jobject, wait_ms: jint) -> jint` (`1` = updated bitmap in-place, `0` = no new frame within `wait_ms`, `-2` = bitmap dimension mismatch requiring resize).

- [ ] **Step 1: Add failing tests in `tests/v011_typing_and_latency_tests.rs` for multi-rect X11 damage capture, non-punitive keyframe governor pacing, `Condvar` wakeup, and multi-packet `DirtyTiles` coalescing**

```rust
#[test]
fn multi_rect_xdamage_keeps_disjoint_corners_separate() {
    // Drawing a 24x24 rect at (10,10) and a 24x24 rect at (1200,660) on 1280x720 Xvfb
    // produces >= 2 small damage rects whose total area is < 10% of 1280*720 (not 1 full-screen box!)
}

#[test]
fn coalesced_dirty_tiles_drains_all_queued_deltas_and_tracks_union_bounds() {
    // Enqueue 1 keyframe + 3 disjoint delta packets; a single poll drains all 4 packets,
    // preserves pixel content from all 3 deltas, leaves 0 stale frames queued, and reports accurate DirtyBounds
}

#[test]
fn adaptive_governor_does_not_down_throttle_on_initial_keyframe() {
    // Slow initial keyframe encode does not drop 30 FPS governor to 5-8 FPS
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `CARGO_BUILD_JOBS=1 xvfb-run -a -s "-noreset -screen 0 1280x720x24" cargo test --test v011_typing_and_latency_tests`
Expected: FAIL (missing `DirtyBounds`, `poll_coalesced_dirty_tiles`, and single-bounding-box capture fails `< 10%` area assertion).

- [ ] **Step 3: Implement Host zero-clone multi-rect capture/encode and Android `Condvar` coalesced `AndroidBitmap` blitter**

1. **Host X11 Multi-Rect + Partial BGRA->RGBA + Borrowed Buffer**:
   - In `x11_capture_shim.c`, add `bdr_x11_cap_poll_rects(..., uint16_t *out_rects_xywh, int max_rects, int *out_rect_count)` collecting up to `16` coalesced damage rects (merging rects that overlap or lie within `32 px` margin; collapsing into bounding union only if >16 disjoint clusters occur), and convert `BGRA -> RGBA` **only** across rows/columns of those damage rects instead of all `width * height` pixels.
   - Add `DesktopCaptureBackend::capture_next_dirty_borrowed(&mut self) -> Result<Option<CapturedFrameRef<'_>>, RemoteError>` so `session.rs` encodes directly from `&self.scratch_rgba` with **zero `8.29 MB` `Vec::clone()` per frame** (keeping `capture_next_dirty` for existing tests).
   - In `codec.rs` & `codec_shim.c`, pass strided `&rgba[(ry * width + rx) * 4..]` with `pitch = width * 4` directly to `bdr_tj_compress_rgba_subsampled` (zero `sub_rgba` allocation for JPEG tiles, using `TJSAMP_420` when `rw * rh > 384 * 384` and `TJSAMP_444` otherwise).
   - In `capture.rs` & `session.rs`, add `AdaptiveStreamGovernor::observe_frame_cycle(started, dropped_backpressure, is_keyframe)` (ignoring one-off keyframe spikes, recovering `+2` FPS when clean) and sleep `governor.frame_interval().saturating_sub(cycle_t0.elapsed())`.
2. **Android Bounded Coalescing + `Condvar` + `libjnigraphics` Direct Bitmap Blit**:
   - In `dirty_tiles_android.rs`, track `DirtyBounds` union across all tiles decoded in `apply_wire_packet_bounds` (returning full `(0, 0, width, height)` when canvas dimensions resize).
   - In `session_core.rs`, lower video channel/queue caps (`VIDEO_STREAM_CHANNEL_CAP = 8`, `VIDEO_QUEUE_CAP = 8`), attach a `Condvar` to `ActiveVideoState` notified on every pushed frame or stream stop, implement `poll_coalesced_dirty_tiles` to drain **all** queued `CODEC_DIRTY_TILES` packets in a single compositor lock pass (and update `poll_desktop_packet` / `nativePollDesktopFrame` to coalesce `DirtyTiles` packets too).
   - In `jni_bridge.rs`, link `#[cfg(target_os = "android")] #[link(name = "jnigraphics")]` (`AndroidBitmap_getInfo`, `AndroidBitmap_lockPixels`, `AndroidBitmap_unlockPixels`) and implement `nativePollDirtyTilesBitmap`: verify `ANDROID_BITMAP_FORMAT_RGBA_8888 (1)` and matching `(width, height)` (returning `-2` if Java must recreate `Bitmap`), otherwise copy **only** `dirty.y .. dirty.y + dirty.height` (`dirty.x .. dirty.x + dirty.width`) honoring `info.stride`!

- [ ] **Step 4: Run full Rust test suites + cross-compile Android `.so` to verify GREEN**

Run: `CARGO_BUILD_JOBS=1 xvfb-run -a -s "-noreset -screen 0 1280x720x24" cargo test --test v011_typing_and_latency_tests --test stage5_capture_codec_tests --test android_stage2_vt_and_tiles_tests --test android_stage3_ffi_session_tests && bash scripts/build-android-rust.sh`
Expected: PASS (`0` failures) and stripped `arm64-v8a` + `x86_64` `libbanyux_remote_jni.so` linked cleanly against NDK API-26 `libjnigraphics.so`.

- [ ] **Step 5: Commit Task 2**

```bash
git add crates/remote-backends/ crates/remote-android-ffi/ apps/host-service/src/session.rs tests/v011_typing_and_latency_tests.rs
git commit -m "perf(video): add multi-rect zero-clone capture, frame coalescing, and direct AndroidBitmap blit"
```

---

### Task 3: Android Dual-Bar Desktop UI (Top Mode/Fullscreen Bar + Permanent Bottom `Keys` & Direct Inline Keyboard)

**Files:**
- Modify: `android/app/src/main/java/org/banyux/desktopremote/bridge/NativeBridge.kt`
- Modify: `android/app/src/main/java/org/banyux/desktopremote/input/TrackpadGestureEngine.kt`
- Modify: `android/app/src/main/java/org/banyux/desktopremote/ui/MainActivity.kt`
- Modify: `android/app/src/main/java/org/banyux/desktopremote/ui/RemoteDesktopView.kt`
- Modify: `android/app/src/main/java/org/banyux/desktopremote/ui/DesktopFragment.kt`
- Modify: `android/app/src/test/java/org/banyux/desktopremote/TrackpadAndOverlayTest.kt`
- Modify: `docs/user-guide.md`

**Interfaces:**
- Consumes from Task 1 & 2:
  - `InputEvent` JSON `{"op":"key_tap","keysym":...,"modifiers":[...]}` and `{"op":"type_text","text":"..."}`
  - `NativeBridge.pollDirtyTilesBitmap(handle: Long, bitmap: Bitmap, waitMs: Int): Int`
- Produces in `org.banyux.desktopremote`:
  - `RemoteInputCommand.KeyTap(val keysym: Long, val modifiers: List<Long> = emptyList())`
  - `RemoteInputCommand.TypeText(val text: String)`
  - `DesktopInputFormatter.resolveInlineSubmitCommands(rawText: String, appendEnter: Boolean): List<RemoteInputCommand>`
  - `MainActivity.setDesktopFullscreen(enabled: Boolean)` (automatically resets to `false` when switching away from `Tab.DESKTOP` or disconnecting).

- [ ] **Step 1: Write failing Kotlin JUnit tests in `TrackpadAndOverlayTest.kt`**

```kotlin
@Test
fun atomicKeyTapAndTypeTextSerializeProperlyAndEscapeJson() {
    // KeyTap with modifiers -> {"op":"key_tap","keysym":65289,"modifiers":[65513]}
    // TypeText with quotes/backslashes/newlines -> valid escaped {"op":"type_text","text":...}
}

@Test
fun inlineKeyboardSubmitSendsAtomicTypeTextOrFallbackEnterWhenEmpty() {
    // Empty text + appendEnter=true -> single KeyTap(0xFF0D)
    // Empty text + appendEnter=false -> emptyList()
    // "kursor" + appendEnter=false -> [TypeText("kursor")]
    // "ls -la" + appendEnter=true -> [TypeText("ls -la\n")]
}
```

- [ ] **Step 2: Run Gradle JUnit tests to verify FAIL**

Run: `cd android && ./gradlew testDebugUnitTest --offline --max-workers=1`
Expected: FAIL (`KeyTap`, `TypeText`, and `DesktopInputFormatter` unresolved).

- [ ] **Step 3: Implement `KeyTap`/`TypeText`, zero-copy `Bitmap` loop, Fullscreen toggle, and Top + Bottom Desktop UI**

1. In `TrackpadGestureEngine.kt`, add `RemoteInputCommand.KeyTap` and `RemoteInputCommand.TypeText` with proper JSON string escaping (`\`, `"`, `\n`, `\r`, `\t`, control chars `<= 0x1F`) plus `DesktopInputFormatter.resolveInlineSubmitCommands(rawText, appendEnter)` (chunking texts > `3000` UTF-8 bytes safely under `4096` byte cap).
2. In `NativeBridge.kt` & `RemoteDesktopView.kt`, expose `pollDirtyTilesBitmap(handle, bitmap, waitMs)` and `ensureDirtyTileBitmap(width, height): Bitmap` + `notifyDirtyBitmapUpdated()`, updating `DesktopFragment` default stream settings to `preferredScale = 75` (`1440x810` on `1080p`) and `preferredFps = 30` (`100%` and `50%` remain 1 tap away).
3. In `MainActivity.kt`, store `bottomNav` reference and add `setDesktopFullscreen(enabled: Boolean)` toggling `bottomNav.visibility` and Android system bars (`WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE` on API 30+ / `SYSTEM_UI_FLAG_IMMERSIVE_STICKY` fallback on API 26-29), auto-exiting fullscreen whenever `switchTab(tab != Tab.DESKTOP)` or `onSessionDisconnectedUi` runs.
4. In `DesktopFragment.kt`, structure layout into a vertical `LinearLayout` (so top bar, middle remote canvas `weight=1f`, and bottom keyboard dock never overlap or block XFCE panels, and automatically resize cleanly above the Android soft IME in both **Portrait** and **Landscape**!):
   - **Top Bar**: Compact status + **`⛶ Full` / `⛶ Normal`** toggle + `Trackpad/Direct` + `Scale: 75%` + `Codec: DirtyTiles` + `Input: ON` + `1:1` + `Push Clip` + `Putus` + `▴/▾` fold.
   - **Middle**: `RemoteDesktopView` (`height = 0, weight = 1f`).
   - **Bottom Dock** (always at the bottom in Portrait & Landscape, Fullscreen & Normal, with `▾/▴` fold button):
     - Row 1 (`Keys` horizontal scroll): `Esc`, `Tab`, `Super`, `Alt+Tab`, `Ctrl+C`, `Ctrl+V`, `Ctrl+Z`, `←`, `↓`, `↑`, `→`, `Bksp`, `Del`, `Home`, `End`, `F1..F12` (all firing atomic `RemoteInputCommand.KeyTap`!).
     - Row 2 (`Kolom Keyboard Langsung`): inline `EditText` (`IME_ACTION_SEND` / `IME_FLAG_NO_EXTRACT_UI` so Landscape doesn't hijack full screen with opaque white Android extract editor!) + **`Kirim`** button (sends text without Enter & clears box) + **`↵`** button (sends text + Enter & clears box, or sends `Return` key when empty) + **`▾`** fold button.

- [ ] **Step 4: Run Gradle unit tests + build multi-ABI APK**

Run: `cd android && ./gradlew testDebugUnitTest --offline --max-workers=1 && cd .. && bash scripts/build-android-apk.sh`
Expected: PASS (`0` failures) and fresh `dist/android/banyux-remote-v0.1.0-debug.apk` built cleanly.

- [ ] **Step 5: Commit Task 3**

```bash
git add android/ docs/user-guide.md
git commit -m "feat(android-ui): add fullscreen toggle, permanent bottom keys + inline keyboard bar, and zero-copy bitmap stream"
```
