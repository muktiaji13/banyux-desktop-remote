# BANYUX Desktop Remote v0.1.1 — Atomic Typing, Low-Latency Video & Dual-Bar Desktop UI Design

- **Date:** 2026-12-08
- **Status:** Approved
- **Target:** Linux Host (`banyux-remote-host`) + Android Companion (`org.banyux.desktopremote`)

## 1. Intent & Why

Live real-device testing between an Arch Linux `1920x1080` Celeron N4020 laptop and an Infinix X6833B over Tailscale showed ideal CPU/RAM efficiency (`~5%` CPU, `~50 MB` RAM) and sub-5ms cursor responsiveness, while surfacing three concrete issues:

1. **Keyboard Autorepeat Glitch (`"kursor"` -> `"kurrrrrrrrrrsor"`)**: Sending `Key(down=true)` and `Key(down=false)` in separate network frames — combined with synchronous `probe_desktop_session()` subprocess calls in the host input loop — allows `>200 ms` gaps between press and release over Tailscale, triggering X11 XKB autorepeat.
2. **Video Stream Latency at `1920x1080` (`8.29 MB` RGBA/frame)**:
   - **Android**: `VIDEO_QUEUE_CAP = 64` + `STREAM_CHANNEL_CAP = 256` popped one old frame at a time (`pop_front` with `10 ms` sleep polling) and performed four full-frame `8.29 MB` copies across JNI per frame (`~33 MB/frame` GC churn).
   - **Host**: `x11_capture_shim.c` merged all XDamage rects into a single full-screen bounding box, converted all `1920x1080` pixels from BGRA to RGBA, cloned the `8.29 MB` buffer every frame, and slept the full `frame_interval()` without subtracting encode duration, ratcheting FPS down to `5–8 FPS`.
3. **Desktop Tab Ergonomics**: Mode controls belong at the top (with an optional **Fullscreen** toggle that hides Android system bars and the 5-tab navigation bar), while the empty bottom space should house the **`Keys` shortcut bar + a direct inline keyboard input row** permanently anchored at the bottom in both Portrait and Landscape (and in both Fullscreen and Normal modes).

## 2. Goals, Non-Goals & Anti-Goals

- **Goals**:
  - Zero unintended X11 key autorepeat when typing text or tapping shortcut keys over high-jitter links.
  - Sub-100ms perceived video latency on `1920x1080` hosts while maintaining `~5%` idle/light CPU and `~50 MB` RAM.
  - Top mode bar (`⛶ Full` toggle, `Trackpad/Direct`, `Scale`, `Codec`, `Input`, `Push Clip`, `1:1`, `Putus`, `▴/▾`) + Bottom input dock (`Keys` horizontal bar + inline `EditText` + `Kirim` + `↵` + `▾/▴` fold) in both Portrait & Landscape, Fullscreen & Normal.
- **Non-Goals**:
  - Adding third-party Cargo or Android UI dependencies.
  - Raw Android IME character-by-character composition interception (which breaks predictive keyboards).
- **Anti-Goals**:
  - Spinning busy-wait loops or forcing full-screen 60 FPS re-encoding when the desktop is static (`0 B/s` static-desktop guarantee must remain intact).

## 3. Approaches Considered

1. **(Chosen) Atomic Protocol Actions + In-Place Native Coalescing + Dual-Bar Layout**:
   - Add `InputEvent::KeyTap` and `InputEvent::TypeText` (`MAX_TYPE_TEXT_BYTES = 4096`) executed atomically inside X11 (`press + release` flushed in one batch), and make lock-state checks non-blocking.
   - Coalesce all queued `DirtyTiles` delta frames in Rust on wakeup (`Condvar`), blit only the union dirty rectangle directly into `android.graphics.Bitmap` via NDK `libjnigraphics` (`AndroidBitmap_lockPixels`), capture up to `16` separate XDamage rects without `8.29 MB` clones, and default mobile streams to `Scale: 75%` (`1440x810`) @ `30 FPS`.
   - Keep mode controls at top + inline `Keys` & keyboard bar at bottom with toggleable immersive Fullscreen.
2. **Client-Side Sleep Tuning + Higher Target FPS Only** *(Rejected)*: Leaves the `33 MB/frame` JNI allocation bottleneck and two-packet X11 key-repeat race intact.
3. **Move All Menus to Bottom Only** *(Rejected per user feedback)*: Wastes top space and cramps mode toggles together with typing controls.

## 4. Constraints & Builder Calls

- Zero new Cargo crates or Android Maven dependencies; preserve exact 5 Android manifest permissions and `0` `.unwrap()`/`.expect()` in production Rust crates.
- Backward-compatible wire protocol: existing `InputEvent::Key` remains supported alongside `KeyTap` and `TypeText`.
- Builder calls:
  - When the inline bottom text field is empty and the user taps **`↵`**, send an atomic `KeyTap` for `Return` (`0xFF0D`) directly so `↵` doubles as an instant Enter key.
  - Include a compact `▾/▴` fold button on the bottom keyboard dock so the user can collapse it to a small pill when watching fullscreen video in Landscape, and expand it back with 1 tap.
