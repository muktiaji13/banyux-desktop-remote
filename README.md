# BANYUX Desktop Remote (`org.banyux.DesktopRemote`)

**BANYUX Desktop Remote** (`v0.1.0`) is a lightweight, security-first Linux remote shell, remote desktop, and encrypted file transfer suite built natively in **Rust + GTK4 + VTE4** for **Arch Linux**, **BANYUX OS** (Ubuntu-based), and general Linux distributions.

Licensed under **GPL-3.0-or-later** (`Copyright (C) 2026 Mukutist`).

---

## Key Capabilities

1. **Shell Only Mode (`Channel::ShellPty`)**
   - Full interactive Linux PTY terminal (`TIOCSWINSZ`, ANSI/256-color, job control) over mutual TLS 1.3 without allocating screen capture buffers, System V MIT-SHM segments, or video codecs.
   - Measured **`8.62 MiB` RAM (`VmRSS`)** on a 2-core Intel Celeron N4020 host during active PTY execution.
2. **Desktop Mode (`Channel::DesktopVideo` + `Channel::DesktopInput`)**
   - Native X11 `MIT-SHM` (`IPC_RMID` leak-proof) + `XDamage` dirty-region capture with **`0.00%` host CPU** when the screen is static.
   - Dual C-accelerated codecs: **`DirtyTiles`** (`libturbojpeg` 4:4:4 + lossless `libzstd` for `<= 64x64` crisp UI/text tiles) and **`OpenH264`** (`libopenh264` real-time Annex-B H.264 stream).
   - Remote keyboard, mouse, and scroll control via X11 `XTest` with deterministic RAII auto-release (`InputStateTracker`) on disconnect or live permission revocation.
   - Honest modular Wayland detection (`probe_desktop_session`): returns an explicit `UnsupportedBackend` diagnostic on Wayland sessions in `v0.1.0` instead of streaming a fake black screen, while keeping Shell Only and File Transfer fully operational.
3. **Encrypted Chunked File Transfer (`Channel::FileTransfer`)**
   - `64 KiB` streaming chunks over low-priority `P2` bulk queues (never starving `P0` interactive terminal or pointer frames), step-by-step `openat(..., O_NOFOLLOW)` directory traversal, sensitive dotdir protection (`~/.ssh`, `~/.gnupg`, keyrings, remote identity store), atomic `renameat2(RENAME_NOREPLACE)`, `.part.*` RAII cleanup on cancel, and end-to-end SHA-256 verification.
4. **Zero-Cloud Mutual TLS 1.3 & TLS Exporter Pairing**
   - Single configurable TCP port (default `49420`, disabled by default; refuses `0.0.0.0` / `::` unless `allow_all_interfaces = true`).
   - Ephemeral `180s` single-use `XXXX-XXXX` pairing codes bound via `HMAC-SHA256` to `RFC 8446` TLS 1.3 Keying Material Exporter (`"EXPORTER-banyux-pair-v1"`) + both peers' Ed25519 X.509 SPKI SHA-256 hashes, 6-character SAS verification, `5 attempts / 60s` rate limiting, and explicit host-owner approval.

---

## Workspace Layout

| Path | Target | Description |
| :--- | :--- | :--- |
| `crates/remote-core` | `remote-core` (lib) | `BDR-Proto v1` framing, 3-tier priority writer, Ed25519 SPKI mTLS, TLS exporter pairing, `.bdrkey` AEAD identity backup, `O_NOFOLLOW` transfer sandbox, VPN/LAN interface discovery, TOML config & `0600` security audit log |
| `crates/remote-backends` | `remote-backends` (lib) | Linux PTY session manager, X11/Wayland session probe, X11 `MIT-SHM`+`XDamage` capture, `TurboJPEG`+`Zstd` & `OpenH264` codecs, X11 `XTest` injector with stuck-key auto-release |
| `crates/remote-android-ffi` | `libbanyux_remote_jni.so` (`cdylib`/`rlib`) | Android JNI C ABI bridge (`0` proc-macro bloat, `catch_unwind` guarded), pure-Rust VT100/ANSI/TrueColor terminal engine, `ruzstd` `DirtyTiles` RGBA compositor, multi-endpoint fallback session manager, and `O(1)`-RAM FD streaming transfer |
| `apps/host-service` | `banyux-remote-host` (bin) | User-session host daemon (refuses `geteuid() == 0`), single-viewer Desktop Mode lease manager, live revocation controller, and `0600` `SO_PEERCRED` Unix control socket |
| `apps/desktop-client` | `banyux-remote` & `banyux-remote-gtk` (bins) | Raw-termios CLI client (`doctor`, `pair`, `ping`, `shell`, `upload`, `download`) and native GTK4 Stitch GUI client (`Devices`, `Shell Only` VTE4, `Desktop Mode`, `File Transfer`, `Settings & Host`) |
| `android/` | `org.banyux.desktopremote` (`.apk`) | Native Kotlin Android `8.0+` Stitch companion client (`6.8 MiB` multi-ABI APK: Keystore `AES-256-GCM`, Smart LAN/Tailscale companion, Canvas VT100 shell + extra-keys bar, Virtual Trackpad + hardware `MediaCodec` H.264 & `DirtyTiles`, SAF streaming transfer, and `.bdrkey` backup/restore) |

---

## Measured Footprint (Intel Celeron N4020 · Arch Linux x86_64)

| Metric / Lifecycle Regime | Measured Value (`--release`, Stripped) |
| :--- | :--- |
| Binary Sizes (`host` / `cli` / `gtk`) | `3,634 KiB` / `3,239 KiB` / `3,974 KiB` |
| TLS 1.3 mTLS Handshake / `Ping` RTT | `79.58 ms` / `3.769 ms` (loopback) |
| Idle Host (`0` sessions) | **`8.29 MiB` RSS** · **`0.00%` CPU** · `0` SHM segments |
| Active Shell Only (`PTY` session) | **`8.62 MiB` RSS** · `0` SHM segments |
| Desktop Mode (`1280x720` Static, `DirtyTiles`) | **`16.81 MiB` RSS** · **`0.00%` CPU** · `1` SHM segment |
| Desktop Mode (`1280x720` Motion, `DirtyTiles`) | **`20.37 MiB` RSS** · **`7.40%` CPU** |
| Desktop Mode (`1280x720` Stream, `OpenH264`) | **`34.14 MiB` RSS** |
| Post-Disconnect Cleanup | `0` SHM segments · `13` FDs (exact return to baseline) |

---

## Building & Packaging

### Arch Linux Dependencies

```bash
sudo pacman -S rust gcc pkgconf gtk4 vte4 libsecret libx11 libxext libxdamage libxfixes libxrandr libxtst openh264 libjpeg-turbo zstd xorg-server-xvfb
```

### Ubuntu / BANYUX OS Dependencies

```bash
sudo apt install cargo rustc build-essential pkg-config libgtk-4-dev libvte-2.91-gtk4-dev libsecret-1-dev libx11-dev libxext-dev libxdamage-dev libxfixes-dev libxrandr-dev libxtst-dev libopenh264-dev libturbojpeg0-dev libzstd-dev xvfb
```

### Build, Test & Package

```bash
# Run full automated Stages 1-9 integration & security test suite under Xvfb
xvfb-run -a cargo test --features gtk-ui -- --test-threads=1

# Build stripped, path-remapped release binaries + Debian .deb + portable tarball
bash scripts/build-deb.sh

# Build native Android companion APK (arm64-v8a + x86_64 -> dist/android/banyux-remote-v0.1.0-debug.apk)
bash scripts/setup-android-sdk.sh
bash scripts/build-android-apk.sh
```

---

## Quick Start (LAN or WireGuard / Tailscale / NetBird Overlay)

Remote access is **disabled by default** and never auto-starts on package installation.

```bash
# 1. On the host machine (as your regular non-root desktop user):
banyux-remote-host enable --bind 100.84.12.9:49420
banyux-remote-host serve --pair-shell

# 2. On the client machine:
banyux-remote pair 100.84.12.9:49420 ABCD-EFGH LaptopKampus
banyux-remote shell 100.84.12.9:49420 <PRINTED_HOST_SPKI_SHA256>

# Or launch the native GTK4 Stitch desktop client:
banyux-remote-gtk
```

Optional user-level systemd service (explicit user opt-in only):

```bash
systemctl --user enable --now banyux-remote-host.service
```

---

## Documentation Index

- [Step-by-Step User Guide (Linux Host, Android APK, Tailscale & `.bdrkey`)](docs/user-guide.md)
- [Architecture Overview](docs/architecture.md)
- [Wire Protocol (`BDR-Proto v1`)](docs/protocol.md)
- [Security Model & Threat Mitigations](docs/security.md)
- [Network & VPN Overlay Model](docs/network-model.md)
- [Pairing & Key Pinning Flow](docs/pairing.md)
- [Desktop Display & Input Backends](docs/desktop-backends.md)
- [Empirical Resource Budget & Benchmarks](docs/resource-budget.md)
- [Roadmap (`v0.2` Wayland PipeWire Portal & Cross-Platform)](docs/roadmap.md)
