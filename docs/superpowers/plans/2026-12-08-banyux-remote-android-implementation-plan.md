# BANYUX Desktop Remote for Android (`v0.1.0`) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build and verify the native Android client (`org.banyux.desktopremote` `v0.1.0`) for **BANYUX Desktop Remote** supporting Shell Only, Desktop Mode (Virtual Trackpad + Direct Touch, `DirtyTiles` & hardware `MediaCodec` H.264), streaming File Transfer, Option A Smart LAN + Tailscale VPN workflow, and portable `.bdrkey` anti-lockout identity backup.

**Architecture:** Compiles `crates/remote-core` (extended with `backup.rs` and multi-endpoint `KnownHostRecord`) plus a new JNI bridge crate `crates/remote-android-ffi` (pure-Rust VT100/ANSI screen engine, `ruzstd` `DirtyTiles` RGBA compositor, async Tokio `BDR-Proto v1` session manager, and raw `<jni.h>` C ABI exports) into `libbanyux_remote_jni.so`. Wraps the native library in a lightweight Kotlin Android Views app (`android/`) styled in BANYUX Stitch Dark Slate (`#0B1220` / `#0F172A` / `#38BDF8` / `#2563EB`) with Android Keystore `AES-256-GCM` key wrapping, hardware `MediaCodec` (`video/avc`) decoding, and a session-only `RemoteSessionService`.

**Tech Stack:** Rust 2021 (`remote-core`, `tokio`, `rustls` + `ring`, `ruzstd`), Android NDK `26.1.10909125` (`arm64-v8a` + `x86_64`, `minSdk = 26`, `targetSdk = 34`), Kotlin `1.9.24`, Android Gradle Plugin `8.5.2`, Android Views (`Canvas`, `SurfaceView`, `MediaCodec`, `MaterialComponents`), JUnit 4.

**Spec:** `docs/superpowers/specs/2026-12-08-banyux-remote-android-design.md`

## Global Constraints

- **Application ID & Versioning:** `org.banyux.desktopremote`, `versionName = "0.1.0"`, `versionCode = 1`, `minSdk = 26` (Android 8.0), `targetSdk = 34` (Android 14), `GPL-3.0-or-later`.
- **Protocol & Host Compatibility:** Speaks unmodified `BDR-Proto v1` over TLS 1.3 (`ALPN_PAIR = b"bdr-pair/1"`, `ALPN_SESSION = b"bdr-sess/1"`, port `49420`) to `banyux-remote-host` with mutual Ed25519 SPKI SHA-256 pinning and mutual TLS 1.3 Key Exporter HMAC pairing proof + mandatory user 6-char SAS confirmation.
- **Rust Production Safety:** `0` `.unwrap()` and `0` `.expect()` across all production Rust files (`crates/**/src/**/*.rs`, `apps/**/src/**/*.rs`), `0` Clippy `-D warnings` warnings, and every `extern "C"` JNI entry point wrapped in `std::panic::catch_unwind`.
- **Zero Idle Background Services & Strict Permissions:** Manifest permissions must be strictly `INTERNET`, `ACCESS_NETWORK_STATE`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_DATA_SYNC`, `POST_NOTIFICATIONS` (`0` boot, storage, location, camera, or microphone permissions). `RemoteSessionService` runs only during an active connection and calls `stopSelf()` immediately upon disconnect or task removal.
- **Celeron N4020 `0-Swap` Build Safety:** Never run concurrent Cargo/Gradle builds; enforce `CARGO_BUILD_JOBS=1` on NDK builds and `org.gradle.jvmargs=-Xmx1024m -XX:MaxMetaspaceSize=384m`, `org.gradle.workers.max=2`, and `--no-daemon` for Gradle tasks; target APK size `<= 10 MiB`.
- **Visual Palette (BANYUX Stitch):** `#0B1220` primary background, `#0F172A` surface cards, `#1E293B` elevated controls/borders, `#38BDF8` sky-cyan accents & cursor, `#2563EB` primary buttons, `#F8FAFC` primary text, `#94A3B8` muted labels.

## Review Focus

1. **Unseekable Android SAF `ParcelFileDescriptor` on upload (`ESPIPE` from virtual/cloud providers):** When `lseek(fd, 0, SEEK_SET)` fails on an Android content-provider pipe, `upload_fd` must transparently spool through a `0600` temporary file (capped by `MAX_TRANSFER_FILE_BYTES`) instead of transmitting `0` payload bytes after computing SHA-256. *(Pinned in Task 3: `test_ffi_upload_from_unseekable_pipe_fd_succeeds`)*
2. **Split multi-byte UTF-8 codepoints and split ANSI CSI sequences across TCP/PTY chunks:** `VtScreen::feed_bytes` must carry partial UTF-8 lead bytes and partial `\x1b[...` CSI parameters across chunk boundaries without emitting `U+FFFD` replacement characters or raw escape text. *(Pinned in Task 2: `test_vt_screen_split_utf8_and_csi_across_chunks`)*
3. **Mid-stream failure or SHA-256 mismatch when downloading into an Android SAF output `fd`:** `download_fd` must `ftruncate(fd, 0)` before returning `Err` whenever the stream drops or final SHA-256 verification fails so zero unverified partial bytes remain in the user's storage. *(Pinned in Task 3: `test_ffi_download_fd_truncates_on_corrupt_sha256`)*
4. **Legacy single-endpoint `KnownHostRecord` and `.bdrkey` PBKDF2 DoS iteration bounds:** `.bdrkey` import must reject passphrases shorter than `8` chars and `kdf_iters` outside `210_000..=2_000_000` before running PBKDF2, while `KnownHostRecord::effective_endpoints()` preserves `last_endpoint` when `endpoints` is empty. *(Pinned in Task 1: `test_bdrkey_kdf_bounds_and_legacy_endpoints`)*
5. **Colliding LAN IP (`192.168.1.x`) on campus/cafe Wi-Fi & high-DPI finger jitter during Virtual Trackpad taps:** Multi-endpoint `connect_endpoints` must fall back from `lan_ip` to `overlay_ip` not only on TCP timeout/refusal (`1200 ms`), **but also on TLS/SPKI pin mismatch** when a foreign host occupies the same RFC1918 IP on another network *(Pinned in Task 3: `test_connect_endpoints_falls_back_on_colliding_ip_spki_mismatch`)*; `TrackpadGestureEngine` must absorb touch jitter within `tapSlopPx` (`<= 220 ms`) as a stationary left-click *(Pinned in Task 5: `tapWithMinorFingerJitterEmitsStationaryLeftClick`)*.

---

### Task 1: Portable `.bdrkey` Encrypted Backup & Multi-Endpoint `KnownHostRecord` (`crates/remote-core`)

**Files:**
- Modify: `crates/remote-core/src/config.rs:300-360`
- Modify: `crates/remote-core/src/fs_safe.rs:180-184`
- Modify: `crates/remote-core/src/lib.rs:1-14`
- Create: `crates/remote-core/src/backup.rs`
- Test: `tests/android_stage1_backup_tests.rs`

**Interfaces:**
- Consumes: `DeviceIdentity::from_pkcs8_der`, `KnownHostRecord`, `RemoteError`.
- Produces:
  - `KnownHostRecord { ..., #[serde(default)] pub endpoints: Vec<String> }` + `pub fn effective_endpoints(&self) -> Vec<String>` in `remote_core::config`.
  - `pub const BDRKEY_MAGIC: &[u8; 8] = b"BDRKEY01";`
  - `pub const DEFAULT_BDRKEY_PBKDF2_ITERS: u32 = 210_000;`
  - `pub const MAX_BDRKEY_PBKDF2_ITERS: u32 = 2_000_000;`
  - `pub struct BackupBundle { pub identity: DeviceIdentity, pub known_hosts: Vec<KnownHostRecord> }`
  - `pub fn export_bdrkey(identity: &DeviceIdentity, known_hosts: &[KnownHostRecord], passphrase: &str) -> Result<Vec<u8>, RemoteError>`
  - `pub fn import_bdrkey(blob: &[u8], passphrase: &str) -> Result<BackupBundle, RemoteError>`

- [ ] **Step 1: Write failing `.bdrkey` & multi-endpoint tests in `tests/android_stage1_backup_tests.rs`**

```rust
use remote_core::backup::{
    export_bdrkey, import_bdrkey, BDRKEY_MAGIC, DEFAULT_BDRKEY_PBKDF2_ITERS,
    MAX_BDRKEY_PBKDF2_ITERS,
};
use remote_core::config::KnownHostRecord;
use remote_core::error::RemoteError;
use remote_core::identity::DeviceIdentity;

#[test]
fn test_bdrkey_roundtrip_preserves_identity_and_multi_endpoints() {
    let id = DeviceIdentity::generate().unwrap();
    let host = KnownHostRecord {
        host_device_id: "bdr-0123456789abcdef".to_string(),
        host_name: "Arch-Kos".to_string(),
        spki_sha256: "a".repeat(64),
        paired_at_unix: 1_765_000_000,
        last_endpoint: "100.101.2.3:49420".to_string(),
        granted_permissions_bits: 0x1F,
        endpoints: vec![
            "100.101.2.3:49420".to_string(),
            "192.168.1.20:49420".to_string(),
        ],
    };

    let blob = export_bdrkey(&id, &[host.clone()], "kos-aman-2026").unwrap();
    assert_eq!(&blob[..8], BDRKEY_MAGIC);
    let iters = u32::from_be_bytes([blob[8], blob[9], blob[10], blob[11]]);
    assert_eq!(iters, DEFAULT_BDRKEY_PBKDF2_ITERS);

    let restored = import_bdrkey(&blob, "kos-aman-2026").unwrap();
    assert_eq!(restored.identity.device_id(), id.device_id());
    assert_eq!(restored.identity.spki_sha256_hex(), id.spki_sha256_hex());
    assert_eq!(restored.known_hosts.len(), 1);
    assert_eq!(
        restored.known_hosts[0].effective_endpoints(),
        vec!["100.101.2.3:49420", "192.168.1.20:49420"]
    );
}

#[test]
fn test_bdrkey_rejects_wrong_passphrase_and_tampered_ciphertext() {
    let id = DeviceIdentity::generate().unwrap();
    let mut blob = export_bdrkey(&id, &[], "correct-horse-88").unwrap();
    assert!(matches!(
        import_bdrkey(&blob, "wrong-passphrase"),
        Err(RemoteError::AuthenticationFailed(_))
    ));
    let last = blob.len() - 1;
    blob[last] ^= 0x55;
    assert!(matches!(
        import_bdrkey(&blob, "correct-horse-88"),
        Err(RemoteError::AuthenticationFailed(_))
    ));
}

#[test]
fn test_bdrkey_kdf_bounds_and_legacy_endpoints() {
    let id = DeviceIdentity::generate().unwrap();
    assert!(export_bdrkey(&id, &[], "short77").is_err());

    let mut blob = export_bdrkey(&id, &[], "valid-passphrase").unwrap();
    blob[8..12].copy_from_slice(&(DEFAULT_BDRKEY_PBKDF2_ITERS - 1).to_be_bytes());
    assert!(import_bdrkey(&blob, "valid-passphrase").is_err());

    blob[8..12].copy_from_slice(&(MAX_BDRKEY_PBKDF2_ITERS + 1).to_be_bytes());
    assert!(import_bdrkey(&blob, "valid-passphrase").is_err());

    let legacy_toml = r#"
        host_device_id = "bdr-legacy"
        host_name = "BANYUX-Laptop"
        spki_sha256 = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        paired_at_unix = 1700000000
        last_endpoint = "192.168.1.20:49420"
        granted_permissions_bits = 7
    "#;
    let parsed: KnownHostRecord = toml::from_str(legacy_toml).unwrap();
    assert_eq!(parsed.effective_endpoints(), vec!["192.168.1.20:49420"]);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test android_stage1_backup_tests`
Expected: FAIL (`unresolved import remote_core::backup`).

- [ ] **Step 3: Implement `KnownHostRecord::effective_endpoints`, `crates/remote-core/src/backup.rs`, and `fs_safe.rs` mode cast**

- In `crates/remote-core/src/fs_safe.rs:182`, cast `(st.st_mode as u32) & 0o7777` for cross-target `libc::mode_t` compatibility.
- In `crates/remote-core/src/config.rs`, add `#[serde(default)] pub endpoints: Vec<String>` to `KnownHostRecord`, fix any internal struct literals if needed, and add `pub fn effective_endpoints(&self) -> Vec<String>` returning deduplicated non-empty trimmed entries from `self.endpoints` followed by `self.last_endpoint`.
- In `crates/remote-core/src/backup.rs`, implement wire format `[b"BDRKEY01" (8B) | kdf_iters_be (4B) | salt (16B) | nonce (12B) | ChaCha20-Poly1305(AAD=b"BDRKEY01", JSON(BackupWirePayload))]` using `ring::pbkdf2::PBKDF2_HMAC_SHA256` (`NonZeroU32`), `ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305}`, and `ring::rand::{SecureRandom, SystemRandom}` with `64 KiB` max blob size guard and `>= 8` char passphrase check. Expose `pub mod backup;` in `crates/remote-core/src/lib.rs` (and update any `KnownHostRecord` literals in `apps/desktop-client`).

- [ ] **Step 4: Run tests and Clippy**

Run: `cargo test --test android_stage1_backup_tests && cargo clippy --workspace --all-targets -- -D warnings`
Expected: PASS (`3 passed`, `0` warnings).

- [ ] **Step 5: Commit Task 1**

```bash
git add crates/remote-core apps/desktop-client tests/android_stage1_backup_tests.rs
git commit -m "feat(core): add portable .bdrkey AEAD identity backup and multi-endpoint KnownHostRecord"
```

---

### Task 2: Pure-Rust VT100/ANSI Terminal Engine & `DirtyTiles` RGBA Compositor (`crates/remote-android-ffi`)

**Files:**
- Modify: `Cargo.toml:12-54`
- Create: `crates/remote-android-ffi/Cargo.toml`
- Create: `crates/remote-android-ffi/src/lib.rs`
- Create: `crates/remote-android-ffi/src/vt_screen.rs`
- Create: `crates/remote-android-ffi/src/dirty_tiles_android.rs`
- Test: `tests/android_stage2_vt_and_tiles_tests.rs`

**Interfaces:**
- Consumes: `remote_core::error::RemoteError`, `ruzstd::decoding::StreamingDecoder`.
- Produces:
  - `vt_screen::VtScreen`:
    - `pub fn new(cols: u16, rows: u16, max_scrollback: usize) -> Self`
    - `pub fn feed_bytes(&mut self, bytes: &[u8])`
    - `pub fn resize(&mut self, cols: u16, rows: u16)`
    - `pub fn cursor_position(&self) -> (u16, u16, bool)` (`(col, row, visible)`)
    - `pub fn row_text(&self, row: u16) -> String`
    - `pub fn cell_at(&self, col: u16, row: u16) -> VtCell` (`VtCell { ch: char, fg_argb: u32, bg_argb: u32, attrs: u8 }`, Stitch defaults `fg = 0xFFF8FAFC`, `bg = 0xFF0B1220`)
    - `pub fn pack_visible_cells(&self, scroll_offset: usize) -> Vec<i32>` (`4` `i32`s per cell: `[codepoint, fg_argb, bg_argb, attrs_and_flags]` for zero-allocation JNI `jintArray` transfer)
    - `pub fn encode_special_key(key: &str, ctrl: bool, alt: bool) -> Vec<u8>`
  - `dirty_tiles_android::AndroidDirtyTilesCompositor`:
    - `pub fn new() -> Self`
    - `pub fn dimensions(&self) -> (u32, u32)`
    - `pub fn rgba_bytes(&self) -> &[u8]`
    - `pub fn apply_wire_packet<F>(&mut self, raw_video_frame: &[u8], decode_jpeg_rgba: F) -> Result<(u32, u32), RemoteError> where F: FnMut(&[u8], u32, u32) -> Result<Vec<u8>, RemoteError>`

- [ ] **Step 1: Add `ruzstd` dependency and scaffold `crates/remote-android-ffi` + failing tests in `tests/android_stage2_vt_and_tiles_tests.rs`**

If `ruzstd` is not yet in `~/.cargo/registry/cache`, run `cargo fetch` once (or implement `crates/remote-android-ffi/Cargo.toml` with `ruzstd = "0.7"`). Write `tests/android_stage2_vt_and_tiles_tests.rs` testing:
1. `test_vt_screen_sgr_truecolor_alt_screen_and_scrollback`: verifies TrueColor `\x1b[38;2;56;189;248m`, cursor motion `A/B/C/D/H`, erase in line/display `K/J`, `?1049h` / `?1049l` alternate screen (`vim` enter & exit restores shell prompt!), and scrollback ring buffer.
2. `test_vt_screen_split_utf8_and_csi_across_chunks`: feeds `"Halo "` + `&"─".as_bytes()[..1]` + `&"─".as_bytes()[1..]` and split `\x1b[31` + `mERR\x1b[0m` across separate `feed_bytes` calls; asserts exact codepoint `'─'` and red foreground without `U+FFFD` or leaked escape chars.
3. `test_dirty_tiles_compositor_decodes_real_host_zstd_and_jpeg_packets`: encodes a synthetic desktop frame with `remote_backends::codec::create_encoder(CodecKind::DirtyTiles, 128, 128, 85)` (both solid lossless Zstd tile and gradient TurboJPEG tile), feeds `pkt.to_wire_bytes()` into `AndroidDirtyTilesCompositor::apply_wire_packet`, and asserts decoded dimensions `(128, 128)` + pixel accuracy + rejection of `> 64x64` Zstd bomb packets!

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test android_stage2_vt_and_tiles_tests`
Expected: FAIL (unimplemented `VtScreen` / `AndroidDirtyTilesCompositor`).

- [ ] **Step 3: Implement `vt_screen.rs` and `dirty_tiles_android.rs`**

- `vt_screen.rs`: Full state-machine parser (`Ground`, `Utf8Partial`, `Esc`, `Csi`, `Osc`) handling UTF-8 1–4 byte sequences across boundaries, CSI `A/B/C/D/E/F/G/H/f/J/K/L/M/P/S/T/d/m/r/h/l`, DEC private modes `?25h/?25l` and `?1049h/?1049l` (`?47h/?47l`), SGR `0, 1, 4, 7, 22, 24, 27, 30..37, 38;5;n, 38;2;r;g;b, 39, 40..47, 48;5;n, 48;2;r;g;b, 49, 90..97, 100..107`, scrollback `VecDeque<Vec<VtCell>>` capped at `2,000` lines, and `encode_special_key` (`ESC`, `TAB`, `UP`, `DOWN`, `LEFT`, `RIGHT`, `HOME`, `END`, `PGUP`, `PGDN`, `F1..F12`, `CTRL+<ch>`, `ALT+<ch>`).
- `dirty_tiles_android.rs`: Parses `EncodedVideoPacket` 8-byte header (`codec_id == 1`, `1..=4096` bounds), validates `tile_count <= 2048`, `rw * rh <= 64 * 64` for `TILE_ZSTD_LOSSLESS` (`1`), cumulative pixel cap `2 * width * height`, decompresses Zstd tiles with `ruzstd::decoding::StreamingDecoder` reading exact `rw * rh * 4` bytes (rejecting trailing bomb bytes), delegates `TILE_TURBOJPEG_444` (`2`) to `decode_jpeg_rgba`, and blits tiles into `canvas_rgba`.

- [ ] **Step 4: Run tests and Clippy**

Run: `cargo test --test android_stage2_vt_and_tiles_tests && cargo clippy --workspace --all-targets -- -D warnings`
Expected: PASS (`3 passed`, `0` warnings).

- [ ] **Step 5: Commit Task 2**

```bash
git add Cargo.toml Cargo.lock crates/remote-android-ffi tests/android_stage2_vt_and_tiles_tests.rs
git commit -m "feat(android-ffi): add pure-Rust VT100 terminal engine and DirtyTiles RGBA compositor"
```

---

### Task 3: Async Android Session Manager, Multi-Endpoint Fallback, FD-Streaming Transfer & Raw `<jni.h>` Bridge (`crates/remote-android-ffi`)

**Files:**
- Create: `crates/remote-android-ffi/src/session_core.rs`
- Create: `crates/remote-android-ffi/src/jni_bridge.rs`
- Modify: `crates/remote-android-ffi/src/lib.rs`
- Test: `tests/android_stage3_ffi_session_tests.rs`

**Interfaces:**
- Consumes: `remote_core::{backup, config::KnownHostRecord, identity::DeviceIdentity, pairing, permissions::PermissionsMask, protocol, transfer, transport}`, `VtScreen`, `AndroidDirtyTilesCompositor`.
- Produces:
  - `session_core::AndroidSessionManager`:
    - `pub fn global() -> &'static Self`
    - `pub fn generate_identity_json() -> Result<String, RemoteError>` (`{ "device_id", "spki_sha256", "pkcs8_hex" }`)
    - `pub fn export_bdrkey_json(pkcs8_hex: &str, known_hosts_json: &str, passphrase: &str) -> Result<Vec<u8>, RemoteError>`
    - `pub fn import_bdrkey_json(blob: &[u8], passphrase: &str) -> Result<String, RemoteError>` (`{ "device_id", "spki_sha256", "pkcs8_hex", "known_hosts": [...] }`)
    - `pub fn pair_begin(&self, endpoint: &str, pkcs8_der: &[u8], client_name: &str, pairing_code: &str) -> Result<PairPreview, RemoteError>`
    - `pub fn connect_endpoints(&self, endpoints: &[String], pkcs8_der: &[u8], expected_host_spki: &str, per_attempt_timeout_ms: u64) -> Result<u64, RemoteError>` (returns `session_handle: u64`; falls back across endpoints on TCP timeout/error **and** on TLS/SPKI mismatch)
    - `pub fn connected_endpoint(&self, handle: u64) -> Result<String, RemoteError>`
    - `pub fn open_shell(&self, handle: u64, cols: u16, rows: u16) -> Result<(), RemoteError>`
    - `pub fn shell_write(&self, handle: u64, data: &[u8]) -> Result<(), RemoteError>`
    - `pub fn shell_resize(&self, handle: u64, cols: u16, rows: u16) -> Result<(), RemoteError>`
    - `pub fn shell_snapshot(&self, handle: u64, scroll_offset: usize) -> Result<ShellSnapshot, RemoteError>`
    - `pub fn start_desktop_stream(&self, handle: u64, codec_id: u8, target_fps: u8, scale_percent: u8) -> Result<(u32, u32, u8), RemoteError>`
    - `pub fn stop_desktop_stream(&self, handle: u64) -> Result<(), RemoteError>`
    - `pub fn poll_desktop_packet(&self, handle: u64) -> Result<Option<RawVideoPacket>, RemoteError>` + `pub fn composite_dirty_tiles_rgba<F>(&self, handle: u64, packet: &RawVideoPacket, jpeg_cb: F) -> Result<Vec<u8>, RemoteError>`
    - `pub fn send_input_event(&self, handle: u64, event: &InputEvent) -> Result<(), RemoteError>`
    - `pub fn send_clipboard_utf8(&self, handle: u64, text: &str) -> Result<(), RemoteError>`
    - `pub fn upload_fd(&self, handle: u64, owned_fd: i32, filename: &str, policy: OverwritePolicy, scratch_dir: &Path, progress: Option<&(dyn Fn(u64, u64) + Send + Sync)>) -> Result<String, RemoteError>`
    - `pub fn download_fd(&self, handle: u64, remote_rel_path: &str, owned_fd: i32, progress: Option<&(dyn Fn(u64, u64) + Send + Sync)>) -> Result<u64, RemoteError>`
    - `pub fn cancel_active_transfer(&self, handle: u64) -> Result<(), RemoteError>`
    - `pub fn disconnect(&self, handle: u64)`
  - `jni_bridge`: `Java_org_banyux_desktopremote_bridge_NativeBridge_*` C ABI exports matching `NativeBridge.kt` in Task 5.

- [ ] **Step 1: Write failing end-to-end FFI session tests in `tests/android_stage3_ffi_session_tests.rs`**

Tests against a live in-process `banyux_remote_host::server::RemoteHostServer`:
1. `test_ffi_pair_connect_shell_and_dirty_tiles_lifecycle`: pairs via `pair_begin`, connects via `connect_endpoints`, opens PTY shell, sends `"printf 'BDR_ANDROID_OK\\n'\n"`, polls `shell_snapshot` until `VtScreen` contains `"BDR_ANDROID_OK"`, starts & stops desktop stream, disconnects cleanly.
2. `test_connect_endpoints_falls_back_on_colliding_ip_spki_mismatch`: starts a rogue/foreign `RemoteHostServer` with a *different* Ed25519 identity on `127.0.0.1:portA` and the real paired host on `127.0.0.1:portB`; calls `connect_endpoints(&[addrA, addrB], ..., real_host_spki, 1200)` and asserts it rejects `addrA`'s mismatched SPKI and connects cleanly to `addrB`!
3. `test_ffi_upload_from_unseekable_pipe_fd_succeeds`: creates a UNIX `libc::pipe`, writes `150 KiB` test payload into write-end on a thread, passes read-end `fd` into `upload_fd`, and verifies exact SHA-256 file lands in host `receive_dir`.
4. `test_ffi_download_fd_truncates_on_corrupt_sha256`: verifies normal `download_fd` writes verified bytes to an output `File` fd, and against a simulated server sending a mismatched `DownloadMetaWire.sha256` after `64 KiB` chunk, verifies `download_fd` returns `Err` **and** `output_file.metadata().len() == 0` (`ftruncate(fd, 0)`).

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test android_stage3_ffi_session_tests`
Expected: FAIL (missing `session_core` module).

- [ ] **Step 3: Implement `session_core.rs` and `jni_bridge.rs`**

- `session_core.rs`: Uses a 2-worker-thread Tokio `Runtime`, bounded `mpsc::channel(256)` stream demuxers, background PTY reader task feeding `Arc<Mutex<VtScreen>>`, latest-frame video queue (dropping stale queued video frames if UI lags >4 frames while keeping keyframe consistency for `DirtyTiles` / H.264 IDR), `AtomicBool` transfer cancellation flag, `lseek(fd, 0, SEEK_SET)` check in `upload_fd` with `0600` `O_NOFOLLOW` spool file fallback in `scratch_dir` on `ESPIPE`, and `libc::ftruncate(fd, 0)` cleanup on any `download_fd` error.
- `jni_bridge.rs`: Minimal `<jni.h>` `JNIEnv` function-table definitions (`GetStringUTFChars`, `ReleaseStringUTFChars`, `NewStringUTF`, `GetByteArrayElements`, `ReleaseByteArrayElements`, `NewByteArray`, `SetByteArrayRegion`, `NewIntArray`, `SetIntArrayRegion`, `FindClass`, `ThrowNew`, `CallStaticByteMethod` for Android `BitmapFactory` JPEG tile decode callback), with every `extern "C"` function wrapped in `std::panic::catch_unwind` throwing `java/lang/RuntimeException` cleanly on `Err` and zero `.unwrap()`/`.expect()`.

- [ ] **Step 4: Run all Rust workspace tests and Clippy**

Run: `cargo test --test android_stage3_ffi_session_tests && cargo clippy --workspace --all-targets -- -D warnings`
Expected: PASS (`4 passed`, `0` warnings).

- [ ] **Step 5: Commit Task 3**

```bash
git add crates/remote-android-ffi tests/android_stage3_ffi_session_tests.rs
git commit -m "feat(android-ffi): implement async session manager, multi-endpoint fallback, FD streaming transfer, and JNI bridge"
```

---

### Task 4: Android SDK/NDK User-Space Toolchain & Multi-ABI `libbanyux_remote_jni.so` Cross-Compilation

**Files:**
- Create: `scripts/setup-android-sdk.sh`
- Create: `scripts/build-android-rust.sh`
- Modify: `.gitignore` (ignore `android/.gradle/`, `android/build/`, `android/app/build/`, `android/local.properties`, `android/app/src/main/jniLibs/`, `dist/`)

**Interfaces:**
- Consumes: `crates/remote-android-ffi` (`cdylib`), `JAVA_HOME=/usr/lib/jvm/java-17-openjdk`.
- Produces:
  - `android/app/src/main/jniLibs/arm64-v8a/libbanyux_remote_jni.so` (stripped ELF 64-bit LSB shared object, ARM aarch64, API 26)
  - `android/app/src/main/jniLibs/x86_64/libbanyux_remote_jni.so` (stripped ELF 64-bit LSB shared object, x86-64, API 26)

- [ ] **Step 1: Write `scripts/setup-android-sdk.sh` and `scripts/build-android-rust.sh`**

- `scripts/setup-android-sdk.sh`: Installs Google `commandlinetools-linux-11076708_latest.zip` into `${ANDROID_SDK_ROOT:-$HOME/.android-sdk}`, accepts licenses non-interactively, installs `platforms;android-34`, `build-tools;34.0.0`, and `ndk;26.1.10909125`, and runs `rustup target add aarch64-linux-android x86_64-linux-android`.
- `scripts/build-android-rust.sh`: Sets `CC_aarch64_linux_android`, `AR_aarch64_linux_android`, `CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER` (`aarch64-linux-android26-clang`) and `x86_64-linux-android26-clang` from `$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin`, runs `CARGO_BUILD_JOBS=1 cargo build --release -p remote-android-ffi --target <triple>`, runs `llvm-strip --strip-unneeded`, and copies `libbanyux_remote_jni.so` to `android/app/src/main/jniLibs/<abi>/`.

- [ ] **Step 2: Provision toolchain and run `scripts/build-android-rust.sh`**

Run: `bash scripts/setup-android-sdk.sh && bash scripts/build-android-rust.sh`
Expected: Exit `0`; both `arm64-v8a/libbanyux_remote_jni.so` and `x86_64/libbanyux_remote_jni.so` created.

- [ ] **Step 3: Verify ELF architectures and zero `/home/` path leaks**

Run: `file android/app/src/main/jniLibs/arm64-v8a/libbanyux_remote_jni.so android/app/src/main/jniLibs/x86_64/libbanyux_remote_jni.so && ! strings android/app/src/main/jniLibs/arm64-v8a/libbanyux_remote_jni.so | grep -q "/home/"`
Expected: `ARM aarch64` + `x86-64` shared objects confirmed, `0` `/home/` strings leaked.

- [ ] **Step 4: Commit Task 4**

```bash
git add .gitignore scripts/setup-android-sdk.sh scripts/build-android-rust.sh
git commit -m "build(android): add reproducible Android SDK/NDK setup and multi-ABI JNI cross-compile scripts"
```

---

### Task 5: Android Gradle Project Core — Keystore Identity Store, `OverlayDetector`, `TrackpadGestureEngine`, `RemoteSessionService` & JVM Unit Tests

**Files:**
- Create: `android/settings.gradle.kts`
- Create: `android/build.gradle.kts`
- Create: `android/gradle.properties`
- Create: `android/app/build.gradle.kts`
- Create: `android/app/proguard-rules.pro`
- Create: `android/app/src/main/AndroidManifest.xml`
- Create: `android/app/src/main/java/org/banyux/desktopremote/bridge/NativeBridge.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/store/AndroidIdentityStore.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/net/OverlayDetector.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/input/TrackpadGestureEngine.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/service/RemoteSessionService.kt`
- Test: `android/app/src/test/java/org/banyux/desktopremote/TrackpadAndOverlayTest.kt`

**Interfaces:**
- Consumes: `libbanyux_remote_jni.so` C ABI symbols from Task 3.
- Produces:
  - `NativeBridge` (`object NativeBridge`: `generateIdentityJson`, `exportBdrkey`, `importBdrkeyJson`, `pairBeginJson`, `connectEndpoints`, `connectedEndpoint`, `openShell`, `shellWrite`, `shellResize`, `shellSnapshotPacked`, `startDesktopStream`, `stopDesktopStream`, `pollDesktopFrame`, `sendInputJson`, `sendClipboardUtf8`, `uploadFd`, `downloadFd`, `cancelTransfer`, `disconnect`, plus `@JvmStatic fun decodeJpegTileRgba(jpegBytes: ByteArray, expectedW: Int, expectedH: Int): ByteArray?`).
  - `AndroidIdentityStore(context: Context)`: `loadOrCreateIdentity(): LocalIdentity`, `listHosts(): List<SavedHostProfile>`, `upsertHost(profile: SavedHostProfile)`, `removeHost(hostDeviceId: String)`, `exportBdrkeyBytes(passphrase: String): ByteArray`, `importBdrkeyBytes(blob: ByteArray, passphrase: String): Int`, `isVpnExitReminderEnabled(): Boolean`, `setVpnExitReminderEnabled(enabled: Boolean)`.
  - `OverlayDetector`: `isOverlayIp(hostOrIp: String): Boolean` (`100.64.0.0/10` CGNAT & `fd7a:115c:a1e0::/48` Tailscale IPv6), `orderEndpointsForCurrentNetwork(endpoints: List<String>, hasWifi: Boolean, hasVpn: Boolean): List<String>`, `detectActiveTunnel(context: Context): TunnelStatus`, `buildOpenVpnAppIntent(context: Context): Intent?`.
  - `TrackpadGestureEngine(tapSlopPx: Float, sensitivity: Float = 1.4f)`: pure JVM gesture processor producing `List<RemoteInputCommand>` (`MoveNorm`, `ButtonDown`, `ButtonUp`, `WheelVertical`) for both `TouchMode.VIRTUAL_TRACKPAD` and `TouchMode.DIRECT_TOUCH`, with letterbox viewport mapping `(viewW, viewH, remoteW, remoteH) -> 0..65535`.
  - `RemoteSessionService`: `ACTION_START_SESSION`, `ACTION_DISCONNECT_NOW`; notification channel `"bdr_active_session"` with 1-tap **Disconnect** action; calls `NativeBridge.disconnect` + `stopForeground(STOP_FOREGROUND_REMOVE)` + `stopSelf()` on disconnect or `onTaskRemoved`.

- [ ] **Step 1: Scaffold Gradle project (`-Xmx1024m`) and write failing JVM unit tests in `TrackpadAndOverlayTest.kt`**

Write JUnit 4 tests in `android/app/src/test/java/org/banyux/desktopremote/TrackpadAndOverlayTest.kt`:
1. `cgnatTailscaleAddressesAreDetectedAccurately`: asserts `100.64.0.1`, `100.101.55.12`, `100.127.255.254`, and `[fd7a:115c:a1e0::1]:49420` return `isOverlayIp == true`, while `100.63.255.1`, `100.128.0.1`, and `192.168.1.20:49420` return `false`.
2. `endpointOrderingPrefersLanOnWifiAndOverlayOnCellularVpn`: asserts Wi-Fi active orders `["192.168.1.20:49420", "100.101.2.3:49420"]` first (for `<50 ms` home LAN with `1200 ms` fallback), whereas cellular + VPN orders `["100.101.2.3:49420", "192.168.1.20:49420"]` first.
3. `tapWithMinorFingerJitterEmitsStationaryLeftClick`: simulates `DOWN(100f, 100f, t=0)` -> `MOVE(104f, 103f, t=60)` (within `tapSlopPx = 12f`) -> `UP(104f, 103f, t=110)` in `VIRTUAL_TRACKPAD` mode; asserts cursor did **not** drift and exact `[ButtonDown(1), ButtonUp(1)]` left-click emitted.
4. `twoFingerTapEmitsRightClickAndTwoFingerDragEmitsScroll`: verifies 2-finger tap emits right-click (`button = 3`) and 2-finger vertical drag emits scroll wheel steps (`button = 4`/`5`) without moving the cursor.
5. `directTouchLetterboxClampsToNormalizedBounds`: maps touch coordinates inside and outside a `16:9` remote desktop letterboxed inside a `20:9` phone viewport strictly into `0..65535`.

- [ ] **Step 2: Run Gradle unit test task (`--no-daemon`) to verify failure before implementation**

Run: `cd android && gradle testDebugUnitTest --no-daemon` (or `./gradlew testDebugUnitTest --no-daemon`)
Expected: FAIL (classes not implemented yet).

- [ ] **Step 3: Implement `NativeBridge.kt`, `AndroidIdentityStore.kt`, `OverlayDetector.kt`, `TrackpadGestureEngine.kt`, `RemoteSessionService.kt`, and `AndroidManifest.xml`**

- Ensure `AndroidManifest.xml` declares **only** `INTERNET`, `ACCESS_NETWORK_STATE`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_DATA_SYNC`, and `POST_NOTIFICATIONS`, plus `<queries>` for `com.tailscale.ipn`, `io.netbird.client`, and `com.wireguard.android`.
- Implement hardware-backed Android Keystore `AES/GCM/NoPadding` (`256`-bit key `bdr_device_identity_v1`, `12`-byte IV prepended to ciphertext) in `AndroidIdentityStore.kt`.

- [ ] **Step 4: Run JVM unit tests to verify PASS**

Run: `cd android && ./gradlew testDebugUnitTest --no-daemon`
Expected: `BUILD SUCCESSFUL`, all 5 unit tests in `TrackpadAndOverlayTest` PASS.

- [ ] **Step 5: Commit Task 5**

```bash
git add android
git commit -m "feat(android): add Gradle core, Keystore AES-GCM store, Tailscale OverlayDetector, TrackpadGestureEngine, and session service"
```

---

### Task 6: BANYUX Stitch Android UI (`Devices`, `Shell`, `Desktop`, `Files`, `Settings`), APK Packaging & Final QA Audit

**Files:**
- Create: `android/app/src/main/res/values/colors.xml`
- Create: `android/app/src/main/res/values/themes.xml`
- Create: `android/app/src/main/res/values/strings.xml`
- Create: `android/app/src/main/res/drawable/ic_launcher_foreground.xml`
- Create: `android/app/src/main/res/mipmap-anydpi-v26/ic_launcher.xml`
- Create: `android/app/src/main/java/org/banyux/desktopremote/ui/MainActivity.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/ui/DevicesFragment.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/ui/AnsiTerminalView.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/ui/ShellFragment.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/ui/H264SurfaceDecoder.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/ui/RemoteDesktopView.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/ui/DesktopFragment.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/ui/TransferFragment.kt`
- Create: `android/app/src/main/java/org/banyux/desktopremote/ui/SettingsFragment.kt`
- Create: `scripts/build-android-apk.sh`
- Modify: `README.md`, `docs/user-guide.md`, `docs/roadmap.md`

**Interfaces:**
- Consumes: `NativeBridge`, `AndroidIdentityStore`, `OverlayDetector`, `TrackpadGestureEngine`, `RemoteSessionService`.
- Produces:
  - Installable APK `dist/android/banyux-remote-v0.1.0-debug.apk` (`adb install` ready) and `dist/android/banyux-remote-v0.1.0-release-unsigned.apk`.

- [ ] **Step 1: Implement Stitch resources and all 5 UI screens (`MainActivity`, `DevicesFragment`, `ShellFragment` + `AnsiTerminalView`, `DesktopFragment` + `RemoteDesktopView` + `H264SurfaceDecoder`, `TransferFragment`, `SettingsFragment`)**

- **Devices screen (`DevicesFragment.kt`)**:
  - Top live connectivity banner (`Wi-Fi LAN` / `Tailscale VPN Aktif (100.x.y.z)` / `Tailscale VPN Nonaktif` + 1-tap **"Buka Tailscale"** button).
  - **"Pair Laptop Baru"** card accepting primary endpoint (`100.x.y.z:49420` or `192.168.x.y:49420`), optional secondary LAN/Tailscale endpoint, device nickname, and `XXXX-XXXX` pairing code -> runs `NativeBridge.pairBeginJson` on background executor -> displays **6-char SAS Confirmation Dialog** (`Host ID`, `SPKI prefix`, `6-char SAS`) before saving to `AndroidIdentityStore`.
  - Saved Host Cards with 1-tap **Shell**, **Desktop**, **Files**, **Edit IPs**, and **Hapus** actions.
  - When disconnecting from an overlay `100.x.y.z` session (and `isVpnExitReminderEnabled()`), shows bottom `Snackbar` **"Sesi selesai. Matikan VPN Tailscale?"** with action **"Buka Tailscale"**.
- **Shell screen (`AnsiTerminalView.kt` + `ShellFragment.kt`)**:
  - Custom `View` implementing `onCheckIsTextEditor() = true` & `BaseInputConnection`, rendering `NativeBridge.shellSnapshotPacked` cells on `Canvas` with `Typeface.MONOSPACE`, pinch-to-zoom (`10sp..22sp`), vertical swipe scrollback, and automatic `(cols, rows)` `shellResize` in `onSizeChanged`.
  - Sticky `ExtraKeysBar` (`Esc`, `Tab`, latching `Ctrl`, latching `Alt`, `↑`, `↓`, `←`, `→`, `/`, `-`, `|`, `~`, `Ctrl+C`, `Paste`).
- **Desktop screen (`RemoteDesktopView.kt` + `H264SurfaceDecoder.kt` + `DesktopFragment.kt`)**:
  - Supports `DirtyTiles` (blitting RGBA bytes into reusable `Bitmap.Config.ARGB_8888`) and `OpenH264` (`MediaCodec.createDecoderByType("video/avc")` rendering Annex-B NAL frames onto `SurfaceView` with `KEY_LOW_LATENCY` on API 30+).
  - Integrates `TrackpadGestureEngine` with crisp `#38BDF8` local cursor arrow overlay, pinch-zoom & pan (`1.0x..4.0x`), collapsible floating HUD pill (`Trackpad / Direct`, `Keyboard`, `Special Keys`, `DirtyTiles / H.264`, `100% / 75% / 50%`, `Clipboard Push`, `Disconnect`), and automatic `stopDesktopStream()` in `onStop()` + `startDesktopStream()` resume in `onStart()`.
- **File Transfer screen (`TransferFragment.kt`)**:
  - Uses `ActivityResultContracts.OpenDocument` (`uploadFd` via `ParcelFileDescriptor.detachFd()`) and `CreateDocument` (`downloadFd` via `ParcelFileDescriptor.detachFd()`), overwrite policy selector (`Auto-Rename`, `Reject`, `Overwrite`), progress bar, SHA-256 verification badge, and **Cancel** button.
- **Settings screen (`SettingsFragment.kt`)**:
  - Displays local Android `device_id` and `SPKI SHA-256` fingerprint, **Export Backup (`.bdrkey`)** & **Import Backup (`.bdrkey`)** via SAF + passphrase modal (`>= 8` chars), and toggle for Tailscale disconnect reminder.

- [ ] **Step 2: Write `scripts/build-android-apk.sh` and build the APKs (`--no-daemon`, `-Xmx1024m`)**

Run: `bash scripts/build-android-apk.sh`
Expected:
- Compiles `libbanyux_remote_jni.so` (`arm64-v8a` + `x86_64`).
- Runs `./gradlew testDebugUnitTest assembleDebug assembleRelease --no-daemon`.
- Copies `banyux-remote-v0.1.0-debug.apk` and `banyux-remote-v0.1.0-release-unsigned.apk` into `dist/android/`.

- [ ] **Step 3: Run APK Quality & Security Verification Gate**

Run:
```bash
# 1. APK size <= 10 MiB and native .so packaged
test -f dist/android/banyux-remote-v0.1.0-debug.apk
stat -c '%n: %s bytes' dist/android/banyux-remote-v0.1.0-debug.apk
unzip -l dist/android/banyux-remote-v0.1.0-debug.apk | grep -E "lib/(arm64-v8a|x86_64)/libbanyux_remote_jni.so"

# 2. Strict Manifest permission whitelist verification via aapt2
"$HOME/.android-sdk/build-tools/34.0.0/aapt2" dump permissions dist/android/banyux-remote-v0.1.0-debug.apk

# 3. Full Rust workspace test suite + zero .unwrap()/.expect() audit
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
! grep -rnE '\.(unwrap|expect)\(' crates/*/src apps/*/src
```
Expected:
- APK size `< 10,485,760` bytes (`~4–8 MiB`).
- Both `arm64-v8a` and `x86_64` `libbanyux_remote_jni.so` present.
- `aapt2 dump permissions` lists **only** the 5 approved permissions (`0` `RECEIVE_BOOT_COMPLETED`, `0` `READ_EXTERNAL_STORAGE`/`MANAGE_EXTERNAL_STORAGE`, `0` location/camera/mic).
- All Rust + JVM tests green, `0` Clippy warnings, `0` `.unwrap()`/`.expect()` in production Rust sources.

- [ ] **Step 4: Update `README.md`, `docs/user-guide.md`, and `docs/roadmap.md` with Android Client & `.bdrkey` instructions**

Document step-by-step setup: installing `banyux-remote-v0.1.0-debug.apk`, pairing once over Wi-Fi or Tailscale, exporting `.bdrkey` backup, and daily campus-to-dorm remote access.

- [ ] **Step 5: Commit Task 6**

```bash
git add android scripts/build-android-apk.sh README.md docs/user-guide.md docs/roadmap.md
git commit -m "feat(android): complete Stitch mobile UI, APK packaging script, QA verification, and Android user docs"
```
