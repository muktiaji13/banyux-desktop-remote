# BANYUX Desktop Remote (`org.banyux.DesktopRemote`)

**BANYUX Desktop Remote** (`v0.1.1`) adalah aplikasi **Remote Terminal (`Shell Only`)**, **Remote Layar Penuh (`Desktop Mode`)**, dan **Transfer File Terenkripsi (`Mutual TLS 1.3`)** super ringan (`~8.3 MiB` RAM idle, `~5%` CPU saat streaming) buatan native **Rust + GTK4 + VTE4 + Kotlin Android** untuk **BANYUX OS**, **Ubuntu/Debian**, **Arch Linux**, dan **HP Android**.

Licensed under **GPL-3.0-or-later** (`Copyright (C) 2026 Mukutist`).

---

# ⚠️ REQUIREMENTS (WAJIB ADA SEBELUM PASANG!)

> [!IMPORTANT]
> **PASTIKAN APLIKASI & SYARAT WAJIB DI BAWAH INI SUDAH TERPASANG AGAR SEMUA FITUR BERJALAN LANCAR:**

| No | Komponen Wajib | Status | Kegunaan & Cara Cek / Pasang |
| :-: | :--- | :---: | :--- |
| **1** | **TAILSCALE VPN** *(Laptop & HP Android)* | **WAJIB** *(untuk akses beda jaringan / dari kampus / kuota seluler)* | Harus terpasang & login ke **1 akun Tailscale yang sama** di Laptop Linux dan di HP Android (Play Store / F-Droid). *(Jika hanya dipakai di 1 Wi-Fi kos/rumah yang sama, koneksi LAN langsung jalan tanpa VPN).* |
| **2** | **SESI DESKTOP X11 / XORG** | **WAJIB** *(khusus fitur layar `Desktop Mode`)* | Gunakan sesi berbasis **X11** (XFCE, GNOME on Xorg, KDE Plasma X11, Cinnamon, MATE, i3 — cek `echo $XDG_SESSION_TYPE` = `x11`). *(Pada Wayland murni, **Shell Terminal** & **File Transfer** tetap jalan 100%, tapi layar Desktop Mode butuh X11 di `v0.1.x`).* |
| **3** | **LIBRARY RUNTIME LINUX** | **WAJIB** *(di Laptop Linux `x86_64`)* | `GTK4`, `VTE4`, `OpenH264`, `TurboJPEG`, `Zstd`, `Libsecret`, `X11/XTest/XDamage` — **otomatis terpasang** jika install lewat `.deb`, atau jalankan perintah `pacman` di bawah untuk Arch Linux. |
| **4** | **ANDROID `8.0+` (Oreo ke atas)** | **WAJIB** *(untuk aplikasi HP)* | Mendukung HP Android `arm64-v8a` & emulator `x86_64` (`banyux-remote-v0.1.1.apk`). |

### Perintah Pasang Aplikasi Wajib (`Tailscale` + Runtime) di Laptop:

- **Ubuntu 24.04 / BANYUX OS / Debian / Linux Mint**:
  ```bash
  # Pasang Tailscale (1x saja untuk akses lintas jaringan/kampus):
  curl -fsSL https://tailscale.com/install.sh | sh
  sudo systemctl enable --now tailscaled
  sudo tailscale up
  ```
  *(Library runtime GTK4/OpenH264/TurboJPEG lainnya otomatis ditarik saat kamu menginstal file `.deb` di bawah!)*

- **Arch Linux**:
  ```bash
  sudo pacman -Sy tailscale gtk4 vte4 libsecret libx11 libxext libxdamage libxfixes libxrandr libxtst openh264 libjpeg-turbo zstd
  sudo systemctl enable --now tailscaled
  sudo tailscale up
  ```

---

# 📦 TUTORIAL PASANG & SETUP LENGKAP

Unduh file rilis terbaru dari halaman **[GitHub Releases](https://github.com/muktiaji13/banyux-desktop-remote/releases/latest)**:
- **`banyux-desktop-remote_0.1.1_amd64.deb`** -> untuk Ubuntu / BANYUX OS / Debian / Mint
- **`install.sh`** atau **`banyux-desktop-remote-linux-amd64.tar.gz`** -> untuk Arch Linux / Fedora / semua distro `x86_64`
- **`banyux-remote-v0.1.1.apk`** -> untuk HP Android (`Android 8.0+`, ukuran `~6.7 MiB`, sudah di-sign siap pasang)

### Langkah 1 — Pasang di Laptop Linux

- **Cara A: Pakai File `.deb` (Ubuntu / BANYUX OS / Debian / Mint — Paling Gampang)**
  ```bash
  sudo apt update
  sudo apt install -y ./banyux-desktop-remote_0.1.1_amd64.deb
  ```

- **Cara B: Pakai Script `install.sh` Otomatis (Arch Linux / Ubuntu / Semua Distro)**
  ```bash
  curl -fsSLO https://github.com/muktiaji13/banyux-desktop-remote/releases/latest/download/install.sh
  chmod +x install.sh
  sudo ./install.sh
  ```

- **Cara C: Pakai Bundle `.tar.gz` Portable**
  ```bash
  tar -xzf banyux-desktop-remote-linux-amd64.tar.gz
  cd banyux-desktop-remote-0.1.1-linux-amd64
  sudo ./install.sh
  ```

### Langkah 2 — Pasang APK di HP Android
1. Download **`banyux-remote-v0.1.1.apk`** dari **[GitHub Releases](https://github.com/muktiaji13/banyux-desktop-remote/releases/latest)** di HP Android lalu ketuk untuk menginstal *(atau lewat USB: `adb install -r banyux-remote-v0.1.1.apk`)*.
2. Pasang aplikasi **Tailscale** dari Play Store / F-Droid di HP dan login ke **akun yang sama** dengan laptop.

### Langkah 3 — Aktifkan Host & Pairing Pertama Kali (`Cukup 1x Seumur Hidup`)

Jalankan di terminal laptop sebagai **user biasa** (jangan pakai `sudo` saat menjalankan `banyux-remote-host`):

```bash
# 1. Cek IP Tailscale (100.x.y.z) & IP Wi-Fi lokal laptop kamu
tailscale ip -4
ip -4 -br addr show

# 2. Buat konfigurasi agar laptop siap diakses dari Wi-Fi lokal MAUPUN Tailscale
mkdir -p ~/.config/banyux-desktop-remote ~/Public ~/Downloads
cat > ~/.config/banyux-desktop-remote/config.toml <<EOF
schema_version = 1
device_name = "$(hostname)"
remote_access_enabled = true
bind_addresses = ["0.0.0.0:49420"]
allow_all_interfaces = true
default_port = 49420
allow_desktop_when_locked = true
receive_dir = "$HOME/Downloads"
allowed_share_dirs = ["$HOME/Public"]
EOF

# 3. Munculkan kode pairing sekali pakai (XXXX-XXXX, berlaku 180 detik)
banyux-remote-host serve --pair-shell
```

Sekarang buka aplikasi **BANYUX Remote** di HP Android (tab **Devices**):
1. Isi **IP Utama** dengan `<IP_TAILSCALE_LAPTOP>:49420` (misal `100.101.2.3:49420`) dan **IP Cadangan** dengan `<IP_WIFI_LAPTOP>:49420` (misal `192.168.1.20:49420`).
2. Masukkan **Kode Pairing** `XXXX-XXXX` -> tap **Mulai Pairing & Verifikasi SAS**.
3. Di terminal laptop ketik **`y`** lalu **Enter** -> pastikan 6 huruf SAS cocok -> tap **Cocok & Simpan Host** di HP -> tekan **`Ctrl+C`** di terminal laptop.
4. Aktifkan izin penuh (`Shell` + `Desktop Mode` + `File Transfer` + `Clipboard` = `63`) dan jalankan otomatis di background setiap laptop menyala (tanpa perlu buka terminal lagi!):
   ```bash
   sed -i 's/= 25$/= 63/' ~/.config/banyux-desktop-remote/permissions.toml
   systemctl --user enable --now banyux-remote-host.service
   ```
5. **Wajib Anti-Lockout**: Buka tab **Settings** di aplikasi Android -> **Export Backup (`.bdrkey`)**, simpan file terenkripsi tersebut ke cloud pribadimu agar tidak perlu pairing ulang jika suatu hari ganti/reset HP saat jauh dari kos.

---

## Key Capabilities

1. **Shell Only Mode (`Channel::ShellPty`)**
   - Full interactive Linux PTY terminal (`TIOCSWINSZ`, ANSI/256-color/TrueColor, job control) over mutual TLS 1.3 without allocating screen capture buffers, System V MIT-SHM segments, or video codecs.
   - Measured **`8.62 MiB` RAM (`VmRSS`)** on a 2-core Intel Celeron N4020 host during active PTY execution.
2. **Desktop Mode (`Channel::DesktopVideo` + `Channel::DesktopInput`)**
   - Native X11 `MIT-SHM` (`IPC_RMID` leak-proof) + multi-rect `XDamage` (`XFixesFetchRegion`) dirty-region capture with **`0.00%` host CPU** when the screen is static, zero `8.3 MB` full-frame clones, coalesced Android `DirtyTiles` queue draining, and direct NDK `AndroidBitmap_lockPixels` sub-rectangle blitting.
   - Dual C-accelerated codecs: **`DirtyTiles`** (`libturbojpeg` strided 4:4:4 / 4:2:0 + lossless `libzstd` for `<= 64x64` crisp UI/text tiles) and **`OpenH264`** (`libopenh264` real-time Annex-B H.264 stream + Android hardware `MediaCodec`).
   - Atomic anti-autorepeat X11 `XTest` typing (`KeyTap` & `TypeText`), dual-bar Android Desktop UI (top mode & `⛶ Full` toggle bar + permanent bottom `Keys` & direct inline keyboard bar in Portrait & Landscape), and deterministic RAII stuck-key auto-release on disconnect.
3. **Encrypted Chunked File Transfer (`Channel::FileTransfer`)**
   - `64 KiB` streaming chunks over low-priority `P2` bulk queues, step-by-step `openat(..., O_NOFOLLOW)` directory traversal, sensitive dotdir protection (`~/.ssh`, `~/.gnupg`, keyrings), atomic `renameat2(RENAME_NOREPLACE)`, and end-to-end SHA-256 verification.
4. **Zero-Cloud Mutual TLS 1.3 & TLS Exporter Pairing**
   - Single configurable TCP port (default `49420`, disabled by default), ephemeral `180s` single-use `XXXX-XXXX` pairing codes bound via `HMAC-SHA256` to `RFC 8446` TLS 1.3 Keying Material Exporter (`"EXPORTER-banyux-pair-v1"`), 6-character SAS verification, and `.bdrkey` (`PBKDF2-HMAC-SHA256` + `ChaCha20-Poly1305`) portable backup.

---

## Workspace Layout

| Path | Target | Description |
| :--- | :--- | :--- |
| `crates/remote-core` | `remote-core` (lib) | `BDR-Proto v1` framing, 3-tier priority writer, Ed25519 SPKI mTLS, TLS exporter pairing, `.bdrkey` AEAD identity backup, `O_NOFOLLOW` transfer sandbox, VPN/LAN interface discovery, TOML config & `0600` security audit log |
| `crates/remote-backends` | `remote-backends` (lib) | Linux PTY session manager, non-blocking X11/Wayland lock-state cache, X11 `MIT-SHM`+`XDamage` multi-rect capture, strided `TurboJPEG`+`Zstd` & `OpenH264` codecs, atomic X11 `XTest` injector |
| `crates/remote-android-ffi` | `libbanyux_remote_jni.so` (`cdylib`/`rlib`) | Android JNI C ABI bridge + NDK `libjnigraphics` direct `Bitmap` blitter, pure-Rust VT100/ANSI/TrueColor terminal engine, `Condvar` coalesced `DirtyTiles` compositor, and `O(1)`-RAM FD streaming transfer |
| `apps/host-service` | `banyux-remote-host` (bin) | User-session host daemon (refuses `geteuid() == 0`), single-viewer Desktop Mode lease manager, live revocation controller, and `0600` `SO_PEERCRED` Unix control socket |
| `apps/desktop-client` | `banyux-remote` & `banyux-remote-gtk` (bins) | Raw-termios CLI client (`doctor`, `pair`, `ping`, `shell`, `upload`, `download`) and native GTK4 Stitch GUI client |
| `android/` | `org.banyux.desktopremote` (`.apk`) | Native Kotlin Android `8.0+` Stitch companion client (`~6.7 MiB` multi-ABI APK: Keystore `AES-256-GCM`, Smart LAN/Tailscale companion, VT100 shell, Virtual Trackpad + Fullscreen + Bottom `Keys` & inline keyboard) |

---

## Measured Footprint (Intel Celeron N4020 · Arch Linux x86_64)

| Metric / Lifecycle Regime | Measured Value (`--release`, Stripped) |
| :--- | :--- |
| Binary Sizes (`host` / `cli` / `gtk`) | `3,634 KiB` / `3,239 KiB` / `3,974 KiB` |
| TLS 1.3 mTLS Handshake / `Ping` RTT | `79.58 ms` / `3.769 ms` (loopback) |
| Idle Host (`0` sessions) | **`8.29 MiB` RSS** · **`0.00%` CPU** · `0` SHM segments |
| Active Shell Only (`PTY` session) | **`8.62 MiB` RSS** · `0` SHM segments |
| Desktop Mode (`1280x720` Static, `DirtyTiles`) | **`16.81 MiB` RSS** · **`0.00%` CPU** · `1` SHM segment |
| Desktop Mode (`1280x720` Motion, `DirtyTiles`) | **`20.37 MiB` RSS** · **`~5–7%` CPU** |
| Desktop Mode (`1280x720` Stream, `OpenH264`) | **`34.14 MiB` RSS** |
| Post-Disconnect Cleanup | `0` SHM segments · `13` FDs (exact return to baseline) |

---

## Building from Source

```bash
# Arch Linux build dependencies:
sudo pacman -S rust gcc pkgconf gtk4 vte4 libsecret libx11 libxext libxdamage libxfixes libxrandr libxtst openh264 libjpeg-turbo zstd xorg-server-xvfb

# Ubuntu 24.04 / BANYUX OS build dependencies:
sudo apt install cargo rustc build-essential pkg-config libgtk-4-dev libvte-2.91-gtk4-dev libsecret-1-dev libx11-dev libxext-dev libxdamage-dev libxfixes-dev libxrandr-dev libxtst-dev libopenh264-dev libturbojpeg0-dev libzstd-dev xvfb

# Build Android APK + Linux .deb/.tar.gz/install.sh + run packaging tests:
bash scripts/build-android-apk.sh
bash scripts/build-deb.sh
xvfb-run -a -s "-noreset -screen 0 1280x720x24" cargo test --workspace --features gtk-ui -- --test-threads=1
```

---

## Documentation Index

- [Step-by-Step User Guide (Linux Host, Android APK, Tailscale & `.bdrkey`)](docs/user-guide.md)
- [End-User Release Install Guide](packaging/release/INSTALL.md)
- [Architecture Overview](docs/architecture.md)
- [Wire Protocol (`BDR-Proto v1`)](docs/protocol.md)
- [Security Model & Threat Mitigations](docs/security.md)
- [Network & VPN Overlay Model](docs/network-model.md)
- [Pairing & Key Pinning Flow](docs/pairing.md)
- [Desktop Display & Input Backends](docs/desktop-backends.md)
- [Empirical Resource Budget & Benchmarks](docs/resource-budget.md)
- [Roadmap (`v0.2` Wayland PipeWire Portal & Cross-Platform)](docs/roadmap.md)
