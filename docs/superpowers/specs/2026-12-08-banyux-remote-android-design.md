# BANYUX Desktop Remote for Android (`org.banyux.desktopremote`)
## Product Concept, UX Architecture & Technical Design Specification (`v0.1.0`)

**Date:** 2026-12-08  
**Application ID:** `org.banyux.desktopremote`  
**Display Name:** `BANYUX Remote`  
**Target Platform:** Android `8.0+` (`minSdk = 26`, `targetSdk = 34`, ABIs: `arm64-v8a` primary + `x86_64` emulator/Chromebook)  
**Host Compatibility:** `banyux-remote-host` (`BDR-Proto v1`, TCP port `49420`, `0` host daemon bloat)  
**License:** `GPL-3.0-or-later` (`Copyright (C) 2026 Mukutist`)

---

## 1. Intent & Why

Users of **BANYUX OS** and **Arch Linux** need to access their home/dorm laptop from an Android smartphone while on campus, traveling, or on cellular data—without running heavy cloud relays, without draining battery or leaving unwanted background services running on their phone, and without getting locked out if they reinstall the app while away from home.

**Success criteria from the operator's perspective:**
1. **Zero extra load on the Linux host**: Speaks native binary `BDR-Proto v1` directly to `banyux-remote-host` (`8.29 MiB` idle host RSS unchanged).
2. **Lightweight & comfortable mobile UX**: Small APK (`~4–7 MB`), instant cold start, zero persistent background service when closed, dark **BANYUX Stitch** visual identity (`#0B1220` / `#0F172A` / `#38BDF8` / `#2563EB`), smooth one-handed virtual trackpad for Desktop Mode, and a real interactive ANSI terminal with modifier keys for Shell Mode.
3. **Effortless LAN + Tailscale workflow (Option A)**: Zero Tailscale account credentials inside BANYUX Remote. Automatically prefers local Wi-Fi LAN when at home, detects whether an overlay tunnel (`100.64.0.0/10` / `tun*`) is active when away, and provides a 1-tap **"Open Tailscale"** shortcut when the VPN is off.
4. **One-time pairing & anti-lockout recovery**: Pairing code (`XXXX-XXXX`) is used only once. Subsequent connections authenticate silently via pinned Ed25519 mTLS 1.3. An encrypted portable **`.bdrkey` Identity & Hosts Backup** (`PBKDF2-HMAC-SHA256` + `ChaCha20-Poly1305`) lets the user restore their exact paired identity on a wiped or replacement phone while away from the laptop.

---

## 2. Goals, Non-Goals & Anti-Goals

### Goals (`v0.1.0`)
- Full `BDR-Proto v1` client parity on Android over TLS 1.3 (`rustls` + `ring`) with mutual Ed25519 X.509 SPKI SHA-256 pinning and mutual TLS 1.3 Key Exporter pairing proof + 6-char SAS confirmation.
- **Devices & Pairing Home Screen**: Multi-endpoint connection profiles (`[overlay_ip:port, lan_ip:port]`), live Tailscale/VPN tunnel status banner + 1-tap Tailscale launcher intent, SAS verification modal before pinning, and host card actions (`Shell`, `Desktop`, `Files`, `Edit Endpoints`, `Remove`).
- **Shell Only Screen**: Hardware-smooth `Canvas` terminal backed by a deterministic Rust VT100/ANSI/xterm-256color screen buffer (`crates/remote-android-ffi`), pinch-to-zoom font sizing (`10sp..22sp`), scrollback, and a sticky mobile extra-keys bar (`Esc`, `Tab`, latching `Ctrl`, latching `Alt`, `↑`, `↓`, `←`, `→`, `/`, `-`, `|`, `~`, `Ctrl+C`, `Paste`).
- **Desktop Mode Screen**:
  - Dual decoder pipeline: **`DirtyTiles`** (`Zstd` lossless `<= 64x64` tiles in Rust + `TurboJPEG`/Android `BitmapFactory` for JPEG 4:4:4 tiles composited onto a persistent RGBA framebuffer) and **`OpenH264`** decoded via Android's hardware **`MediaCodec` (`video/avc`)** onto a `Surface` / `Bitmap` (zero `libopenh264.so` needed in APK).
  - Dual touch modes: **Virtual Trackpad Mode** (default: 1-finger relative cursor motion with acceleration + on-screen cursor overlay, 1-finger tap = left click, 2-finger tap = right click, tap-hold-drag = left drag, 2-finger vertical drag = scroll wheel, pinch-zoom & pan `1.0x..4.0x`) and **Direct Touch Mode** (tap position maps to normalized `0..=65535` coordinates).
  - Collapsible floating HUD pill: soft keyboard trigger, special keys bar (`Super`, `Ctrl`, `Alt`, `Esc`, `Tab`, `F1..F12`), codec/scale selector (`DirtyTiles` vs `OpenH264`, `100%` / `75%` / `50%` for cellular data saving), view-only vs input-control toggle, and opt-in UTF-8 clipboard push (`<= 256 KiB`).
- **File Transfer Screen**: Android Storage Access Framework (`ACTION_OPEN_DOCUMENT` / `ACTION_CREATE_DOCUMENT`, zero invasive `MANAGE_EXTERNAL_STORAGE` permission) streaming `64 KiB` chunks with SHA-256 verification, overwrite policy (`Auto-Rename`, `Reject if Exists`, `Overwrite`), live progress, and mid-transfer cancellation.
- **Settings & Anti-Lockout `.bdrkey` Backup**: View local Android `device_id` & SPKI fingerprint, export passphrase-encrypted `.bdrkey` bundle (Ed25519 private key + saved `KnownHostRecord`s), and import `.bdrkey` bundle with passphrase verification.

### Non-Goals (`v0.1.0`)
- Acting as a remote *host* (streaming the Android phone's screen *to* a PC); the Android app is strictly a **client** controlling Linux hosts.
- Embedding a custom `VpnService` inside the APK (Option A delegates VPN tunneling cleanly to the official Tailscale/NetBird/WireGuard Android app).
- Audio streaming or multi-window Wayland capture (planned for `v0.2+`).

### Anti-Goals (Failure Conditions Even If Functional)
- Running any permanent background service, wakelock, or polling timer on Android when no remote session is open.
- Requiring Google Play Services, Firebase, telemetry SDKs, or cloud accounts.
- Bloating the APK with Flutter, React Native, Electron/WebView, or Jetpack Compose heavy runtime dependencies that slow down builds on an `8 GiB` / `0-swap` Intel Celeron N4020.
- Auto-pinning a remote host's SPKI certificate during pairing without explicit user SAS confirmation.

---

## 3. Architectural Approaches Considered

| Approach | Description | Trade-offs | Decision |
| :--- | :--- | :--- | :--- |
| **1. Hybrid Rust Core JNI (`remote-core` + `remote-android-ffi`) + Lightweight Native Kotlin Android Views + Hardware `MediaCodec`** | Compiles shared `crates/remote-core` + a new `crates/remote-android-ffi` (`cdylib`) to `libbanyux_remote_jni.so` via Android NDK. UI uses native Kotlin + Android Views (`SurfaceView` / `Canvas`, `MaterialComponents` XML/Kotlin views) with `-Xmx1024m` Gradle budget. | Requires one-time Android command-line SDK + NDK setup; delivers `~4–7 MB` APK, 100% bit-identical `BDR-Proto v1` & `ring` TLS 1.3 security, hardware H.264 decoding, and low-RAM compilation on Celeron N4020. | **Selected by User** |
| **2. Pure Kotlin / JVM Protocol Rewrite (BouncyCastle + Conscrypt)** | Reimplements `BDR-Proto v1`, Ed25519 X.509, `RFC 8446` TLS 1.3 Key Exporter, and Zstd in Kotlin/Java without NDK. | Avoids NDK, but duplicates security-critical cryptography across two languages, struggles with `RFC 8446` Key Exporter on stock Android `SSLSocket`, and bloats APK (`~15–18 MB`) with Conscrypt + BouncyCastle. | Rejected |
| **3. Cross-Platform UI Framework (Flutter / React Native)** | Wraps Rust FFI inside a Flutter or React Native shell. | Inflates APK to `25–50 MB`, adds high build-time RAM pressure on `0-swap` hardware, and adds extra input/rendering latency. | Rejected |

---

## 4. Workspace & Module Design

The Android client lives inside the existing `/home/mukti/Projects/SO/banyux-desktop-remote` repository so `crates/remote-core` remains the single source of truth:

```text
banyux-desktop-remote/
├── crates/
│   ├── remote-core/                 # Shared protocol, TLS 1.3 mTLS, pairing, transfer, + NEW backup.rs (.bdrkey)
│   ├── remote-backends/             # Linux-only host backends (unchanged)
│   └── remote-android-ffi/          # NEW: JNI cdylib + pure-Rust VT100 terminal engine + DirtyTiles RGBA compositor
├── android/                         # NEW: Gradle Kotlin Android project (org.banyux.desktopremote)
│   ├── app/src/main/
│   │   ├── AndroidManifest.xml      # Minimal session-only permissions (INTERNET, ACCESS_NETWORK_STATE, FOREGROUND_SERVICE*) + VPN <queries>
│   │   ├── java/org/banyux/desktopremote/
│   │   │   ├── bridge/NativeBridge.kt        # Safe Kotlin wrapper over libbanyux_remote_jni.so
│   │   │   ├── service/RemoteSessionService.kt # Session-scoped ForegroundService (alive ONLY while connected; 1-tap Disconnect; stopSelf() on close)
│   │   │   ├── store/AndroidIdentityStore.kt # Keystore AES-256-GCM envelope wrapping Ed25519 key + KnownHosts JSON
│   │   │   ├── net/OverlayDetector.kt        # Detects 100.64.0.0/10 & tun* + launches Tailscale/NetBird/WireGuard intent
│   │   │   ├── ui/MainActivity.kt            # Stitch bottom-nav shell (Devices, Shell, Desktop, Files, Settings)
│   │   │   ├── ui/DevicesFragment.kt         # Host cards, Pair + SAS confirm dialog, VPN status banner
│   │   │   ├── ui/ShellFragment.kt           # AnsiTerminalView (Canvas + InputConnection) + sticky ExtraKeysBar
│   │   │   ├── ui/DesktopFragment.kt         # RemoteDesktopView (Trackpad/Direct gestures, MediaCodec H.264 & DirtyTiles)
│   │   │   ├── ui/TransferFragment.kt        # SAF file picker upload & download with 64 KiB streaming progress
│   │   │   └── ui/SettingsFragment.kt        # Fingerprint viewer, .bdrkey Export/Import, VPN quick-close reminder toggle
│   │   └── res/                              # Stitch Dark Slate colors (#0B1220, #0F172A, #38BDF8, #2563EB) & vector icons
└── scripts/
    └── build-android-apk.sh         # Reproducible cargo-ndk / rustc NDK build + Gradle assembleRelease/assembleDebug
```

---

## 5. Detailed Subsystem Specifications

### 5.1 Encrypted Identity Storage & Portable `.bdrkey` Backup (`remote-core::backup`)

1. **On-Device Storage (`AndroidIdentityStore.kt`)**:
   - At first launch, generates an Ed25519 `DeviceIdentity` via `NativeBridge.generateIdentity()`.
   - Encrypts the PKCS#8 DER bytes using an hardware-backed **Android Keystore `AES/GCM/NoPadding` (256-bit) master key** (`alias = "bdr_device_identity_v1"`) before writing to `context.filesDir/identity.enc` (`MODE_PRIVATE`). Private key bytes never rest in plaintext on flash storage.
2. **Portable Anti-Lockout `.bdrkey` Format (`crates/remote-core/src/backup.rs`)**:
   - Wire layout:
     - `magic`: `8` bytes (`b"BDRKEY01"`)
     - `kdf_iters`: `u32` BE (`210_000` minimum enforced on decrypt; `<= 2_000_000` DoS cap)
     - `salt`: `16` random bytes (`ring::rand::SystemRandom`)
     - `nonce`: `12` random bytes
     - `ciphertext_and_tag`: `ring::aead::CHACHA20_POLY1305` encrypting JSON `BackupPayload { pkcs8_der_hex, known_hosts: Vec<KnownHostRecord> }` with AAD `b"BDRKEY01"`. (`KnownHostRecord` in `crates/remote-core/src/config.rs` is extended with `#[serde(default)] pub endpoints: Vec<String>` so multi-endpoint `[overlay_ip:port, lan_ip:port]` profiles survive `.bdrkey` export/import across both Android and Linux).
   - Passphrase minimum length: `8` characters. Wrong passphrase or tampered bytes fail AEAD tag verification cleanly with `RemoteError::AuthenticationFailed`.

### 5.2 JNI Bridge & Async Session Handle (`crates/remote-android-ffi`)

- Uses raw `<jni.h>` C ABI types (`#[no_mangle] pub unsafe extern "C" fn Java_org_banyux_desktopremote_bridge_NativeBridge_*`) so zero heavy macro codegen is needed, with every FFI boundary wrapped in `std::panic::catch_unwind` (guaranteed `0` unwinds across JNI into ART VM) and `0` `.unwrap()`/`.expect()` in production Rust code.
- Owns a lazy multi-threaded Tokio runtime (`2` worker threads) managing opaque `u64` session handles stored in a `Mutex<HashMap<u64, AndroidSessionContext>>`:
  - `nativePairBegin(endpoint, clientPkcs8, clientName, pairingCode) -> PairPreviewJson`: Executes `ALPN_PAIR` TLS 1.3 handshake + mutual client/server `RFC 8446` Exporter HMAC verification and returns `{ hostDeviceId, hostName, hostSpkiSha256, sas6Char, grantedPermissionsBits }` **without persisting anything**. Only after the user taps **"Confirm SAS"** in the Android dialog does `AndroidIdentityStore` save the `KnownHostRecord`.
  - `nativeConnect(endpointsJson, clientPkcs8, expectedHostSpki, perAttemptTimeoutMs) -> sessionHandle`: Dials `[lan_endpoint, overlay_endpoint]` or `[overlay_endpoint, lan_endpoint]` (ordered dynamically: if phone is on Wi-Fi RFC1918 matching the host's LAN subnet, tries `192.168.x.y` first with a fast `1200 ms` timeout before falling back to `100.x.y.z`; otherwise dials `100.x.y.z` directly).
  - **Streaming File Transfer (`O(1)` RAM)**:
    - `nativeUploadFileFromFd(sessionHandle, detachedFd, filename, totalBytes, policy, progressCallback)`: Reads `64 KiB` chunks directly from the Android SAF `ParcelFileDescriptor` (`dup`ed native fd) in Rust, hashes SHA-256 in two passes or streaming pre-hash without buffering the file in JVM/native heap, and sends over `P2`.
    - `nativeDownloadFileToFd(sessionHandle, remoteRelPath, detachedFd, progressCallback)`: Streams incoming `64 KiB` chunks directly into the SAF output file descriptor, verifies final SHA-256 against `DownloadMetaWire.sha256`, and truncates to `0` + returns error if SHA-256 mismatches or transfer cancels!

### 5.3 VT100 / ANSI Terminal Engine (`crates/remote-android-ffi/src/vt_screen.rs`)

- Pure-Rust terminal state machine (`VtScreen`) unit-tested on host Linux before Android packaging:
  - Supports printable UTF-8, CR/LF/BS/TAB, CSI cursor movement (`A..H`, `J`, `K`, `m` SGR 16/256/TrueColor foreground/background/bold/inverse/underline, `r` scroll regions, `?25h/?25l` cursor visibility, `?1049h/?1049l` alternate screen buffer for `vim`/`htop`/`nano`), and `2,000`-line ring-buffer scrollback.
  - Exposes packed cell snapshots (`fg_argb: u32`, `bg_argb: u32`, `codepoint: u32`, `attrs: u8`) to Kotlin `AnsiTerminalView` for single-pass `Canvas.drawText` rendering at 60fps.
  - Dynamic grid resize: when phone rotates or keyboard opens/closes, `AnsiTerminalView.onSizeChanged` computes `(cols, rows)` from monospace glyph metrics, resizes `VtScreen`, and sends `pty_msg::RESIZE` (`TIOCSWINSZ`) over `P0`.

### 5.4 Dual-Codec Desktop Mode Pipeline on Android

1. **`CodecKind::DirtyTiles` (Default — Crisp Text & Ultra-Low Cellular Data)**:
   - `crates/remote-android-ffi/src/dirty_tiles_android.rs` maintains the persistent `width x height` RGBA8888 canvas buffer (`<= 4096 x 4096`, enforcing the exact `2048`-tile and `64x64` Zstd decompression-bomb guards from `remote-backends`).
   - `TILE_ZSTD_LOSSLESS` (`1`): decompressed in Rust via pure-Rust `ruzstd` (`StreamingDecoder`).
   - `TILE_TURBOJPEG_444` (`2`): decoded via Android NDK `<android/bitmap.h>` / JNI callback to `BitmapFactory.decodeByteArray` (`Bitmap.Config.ARGB_8888`, reusable `inBitmap` pool to avoid GC churn!) and blitted directly into the persistent `Bitmap` rendered on `RemoteDesktopView`.
2. **`CodecKind::OpenH264` (Hardware-Accelerated Stream)**:
   - Incoming Annex-B H.264 NAL packets (`video_msg::FRAME`) are fed directly into Android's `MediaCodec.createDecoderByType("video/avc")` configured with `KEY_LOW_LATENCY` (on API 30+) rendering straight onto `RemoteDesktopView`'s hardware `SurfaceView`!
3. **Touch & Virtual Trackpad Input Mapping**:
   - **Virtual Trackpad Mode**: Accumulates sub-pixel `(dx, dy)` deltas scaled by pointer sensitivity (`1.4x`), clamps virtual cursor `(cx, cy)` within `[0..remoteWidth, 0..remoteHeight]`, draws a crisp Sky-Cyan `#38BDF8` cursor arrow overlay locally for zero-lag visual feedback, and throttles `InputEvent::Move` frames to `<= 60 Hz` over `P0`.
   - **Session Survival & Video Pause Lifecycle**: While a Shell, Desktop, or File Transfer session is actively connected, `RemoteSessionService` runs a lightweight session-scoped `ForegroundService` (`foregroundServiceType="dataSync"`, `0` wakelocks, with a 1-tap **"Disconnect"** button on the notification) so switching briefly to copy text from another app or uploading a large file does not drop the PTY/TLS socket on Android 11–14. When `DesktopFragment` enters `onStop()`, video streaming automatically sends `video_msg::STOP` (`0.00%` host CPU & `0 B/s` video bandwidth while backgrounded) and resumes `video_msg::START` on `onStart()`. The instant the user taps **Disconnect** or closes the session (`onTaskRemoved` / `Disconnect`), `RemoteSessionService` tears down the TLS session and calls `stopSelf()` immediately (`0` background services when idle/closed; `RECEIVE_BOOT_COMPLETED` is strictly absent).

### 5.5 Smart Tailscale / VPN Companion UX (Option A)

- `OverlayDetector.kt` inspects `ConnectivityManager` + `NetworkInterface.getNetworkInterfaces()` on demand (event-driven, zero background polling):
  - Detects active VPN transport (`NetworkCapabilities.TRANSPORT_VPN`) and overlay IPs (`100.64.0.0/10` Tailscale/NetBird, `10.x`/`172.x`/`fd7a:*` `tun*`/`wg*`).
  - Checks whether official VPN apps (`com.tailscale.ipn`, `io.netbird.client`, `com.wireguard.android`) are installed via explicit `<queries>` in `AndroidManifest.xml`.
- **On Open / Connect Failure to `100.x.y.z`**: If no VPN tunnel is active, displays an inline Stitch card: *"Tailscale VPN sedang nonaktif"* with a **"Buka Tailscale"** button launching the installed VPN app directly.
- **On Disconnect / Exit Reminder (Opt-in Toggle, ON by default)**: When the user taps **Disconnect** from a session over `100.x.y.z`, shows a non-intrusive bottom snackbar action **"Matikan VPN Tailscale?"** opening Tailscale in 1 tap so the user never forgets VPN running if they prefer on-demand usage.

---

## 6. Build, Testing & Verification Strategy (Celeron N4020 `0-Swap` Safe)

1. **Toolchain Setup**:
   - Portable user-space Android Command-Line Tools + `platforms;android-34`, `build-tools;34.0.0`, and `ndk;26.1.10909125` under `$HOME/.android-sdk` (or existing SDK path), plus `rustup target add aarch64-linux-android x86_64-linux-android`.
   - Strict memory caps for `7.57 GiB` / `0-swap` host: `CARGO_BUILD_JOBS=1` for NDK release builds and `org.gradle.jvmargs=-Xmx1024m -XX:MaxMetaspaceSize=384m` + `org.gradle.workers.max=2` (`--no-daemon` in CI/scripts so `0 MB` Gradle daemon remains in RAM after `.apk` build completes!).
2. **TDD Verification Pyramid**:
   - **Layer 1 (Rust Core & FFI Unit/Integration Tests on Linux Host)**:
     - `.bdrkey` encryption/decryption roundtrip, wrong-passphrase rejection, tampered ciphertext rejection, iteration bounds.
     - `VtScreen` ANSI/VT100 parser tests (colors, cursor motion, scrollback, `vim` alternate screen, resize).
     - `DirtyTiles` pure-Rust `ruzstd` + RGBA tile compositor & decompression-bomb tests.
     - Live end-to-end Rust FFI session test against real `banyux-remote-host` (`pair_begin` -> `confirm` -> `PTY shell` -> `DirtyTiles` stream -> `FD streaming upload/download` -> `revoke`).
   - **Layer 2 (JVM Kotlin Unit Tests — `./gradlew testDebugUnitTest --no-daemon`)**:
     - Virtual trackpad gesture math (1-finger move, tap click, 2-finger right-click, 2-finger scroll, aspect-ratio coordinate normalization `0..=65535`).
     - `OverlayDetector` CGNAT `100.64.0.0/10` vs RFC1918 LAN endpoint ordering.
   - **Layer 3 (APK Packaging & Inspection)**:
     - Builds signed debug APK (`banyux-remote-v0.1.0-debug.apk`, ready for direct `adb install`!) and release-configured APK, verifying APK size (`<= 10 MiB`), presence of `lib/arm64-v8a/libbanyux_remote_jni.so`, strict minimal permission whitelist (`INTERNET`, `ACCESS_NETWORK_STATE`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_DATA_SYNC`, `POST_NOTIFICATIONS` — `0` boot/storage/location/camera/mic permissions), and `0` `.unwrap()`/`.expect()` in Rust production sources.

---

## 7. Builder Calls (Technical Defaults Settled for Review)

1. **Session-Scoped `RemoteSessionService` (`ForegroundService` `dataSync`)** *(Builder Call)*: Android 11–14 aggressively kills network sockets ~60 seconds after switching apps (e.g. copying text from another app or uploading a large file). We run a lightweight session-scoped `ForegroundService` **only while a session is actively connected** (`0` wakelocks, pauses video stream in `onStop()`, includes a 1-tap **"Disconnect"** notification button, and calls `stopSelf()` immediately upon disconnect/close so `0` background service runs when idle).
2. **Minimal Manifest Permission Whitelist** *(Builder Call)*: Restrict `AndroidManifest.xml` strictly to `INTERNET`, `ACCESS_NETWORK_STATE`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_DATA_SYNC`, and `POST_NOTIFICATIONS` (using Android Storage Access Framework `ACTION_OPEN_DOCUMENT` / `ACTION_CREATE_DOCUMENT` for file transfer so `0` storage, boot, location, camera, or microphone permissions are requested).
3. **Shared Multi-Endpoint `KnownHostRecord` Schema** *(Builder Call)*: Extend `KnownHostRecord` in `crates/remote-core/src/config.rs` with `#[serde(default)] pub endpoints: Vec<String>` so dual `[tailscale_ip:port, lan_ip:port]` host profiles survive `.bdrkey` encrypted backup/restore across both Android and Linux without breaking existing `known_hosts.toml` files.
4. **Native Android Views + Hardware `MediaCodec` (`-Xmx1024m --no-daemon`)** *(Builder Call)*: Use lightweight Kotlin Android Views (`Canvas` / `SurfaceView` / `MaterialComponents`) and Android's built-in hardware `MediaCodec` (`video/avc`) instead of Jetpack Compose or bundled `libopenh264.so` to keep the APK compact (`~4–7 MB`) and prevent RAM spikes on this `0-swap` host.
