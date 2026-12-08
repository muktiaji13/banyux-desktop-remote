# Project Roadmap

## `v0.1.0` — Native Linux MVP (Completed)

- Single-port TLS 1.3 (`BDR-Proto v1`) with mutual Ed25519 X.509 SPKI SHA-256 pinning and 3-tier `P0`/`P1`/`P2` priority frame scheduling.
- MITM-resistant single-use `180s` pairing codes bound to `RFC 8446` TLS 1.3 Key Exporter + 6-character SAS + per-IP rate limiting + owner approval.
- `Shell Only` interactive Linux PTY mode (`8.62 MiB` host RSS, `0` video/capture overhead).
- `Desktop Mode` for X11 (`MIT-SHM` `IPC_RMID` + `XDamage` + `XFixes` + `XTest` with RAII stuck-key auto-release, `DirtyTiles` TurboJPEG 4:4:4 + Zstd, and `OpenH264`), single-viewer lease with same-device preemption, and opt-in `<= 256 KiB` UTF-8 clipboard sync.
- `64 KiB` chunked encrypted file transfer with step-by-step `openat(..., O_NOFOLLOW)` sandboxing, dotdir guard, and SHA-256 verification.
- Native GTK4 Stitch GUI (`banyux-remote-gtk`) with embedded `vte-2.91-gtk4` terminal, `gdk::MemoryTexture` desktop viewer, `0` idle timers, CLI (`banyux-remote`), Arch `PKGBUILD`, Debian `.deb`, and disabled-by-default `systemd --user` service.
- Native Android Companion APK (`org.banyux.desktopremote` `v0.1.0`, `6.8 MiB` multi-ABI `arm64-v8a` + `x86_64`): Hybrid Rust JNI (`crates/remote-android-ffi`) + Stitch Kotlin Views, hardware Android Keystore `AES-256-GCM`, portable `.bdrkey` anti-lockout backup, Option A Smart LAN + Tailscale companion, `Canvas` VT100 terminal with mobile extra-keys bar, Virtual Trackpad + Direct Touch + hardware `MediaCodec` H.264 & `DirtyTiles`, SAF `64 KiB` streaming file transfer, and `0` idle background services.

---

## `v0.2.0` — Wayland PipeWire & Portal Desktop Mode

- Full `org.freedesktop.portal.ScreenCast` + `org.freedesktop.portal.RemoteDesktop` session negotiation over D-Bus in `crates/remote-backends/src/wayland_portal.rs`.
- Zero-copy `PipeWire` DMA-BUF / `MemFd` frame ingestion feeding the existing `DirtyTiles` and `OpenH264` encoder traits without changing `BDR-Proto v1` wire framing.
- Persistable XDG Desktop Portal `restore_token` support on GNOME, KDE Plasma Wayland, and wlroots compositors so authorized reconnections do not require repeated compositor picker dialogs.

---

## `v0.3.0` — Mobile Companion & Audio Forwarding

- Lightweight Android client speaking `BDR-Proto v1` (`Shell Only` + touch-mapped `Desktop Mode` + `File Transfer`) over Tailscale / WireGuard overlays.
- Opt-in low-latency PipeWire / PulseAudio Opus audio channel (`Channel 0x07`, disabled by default).
- Multi-monitor switcher pill in `DesktopView` utilizing `XRandR` per-CRTC geometry cropping.

---

## `v0.4.0` — BANYUX Control Center Deep Integration

- Optional DBus/socket status card inside **BANYUX Control Center** and quick-connect action provider for **BANYUX Quick Action** (`wf:` remote shell & file push actions).
