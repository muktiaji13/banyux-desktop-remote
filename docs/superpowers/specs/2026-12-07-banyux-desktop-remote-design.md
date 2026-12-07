# BANYUX Desktop Remote — Stage 0 Architecture, Wire Protocol & Security Specification

- **Project Name:** BANYUX Desktop Remote
- **Application ID:** `org.banyux.DesktopRemote`
- **Repository Path:** `/home/mukti/Projects/SO/banyux-desktop-remote` (standalone Git repository)
- **Primary Host & Development OS:** Arch Linux (`x86_64`, Linux `7.3.6`, XFCE/X11)
- **Target OS Ecosystem:** BANYUX OS (Ubuntu 24.04 LTS base) & general Linux distributions
- **Language & Stack:** Rust (`edition = "2021"`, `rustc >= 1.78`), Tokio, `rustls` (TLS 1.3 mTLS Ed25519), GTK4 (`gtk4`), `vte-2.91-gtk4`, `libsecret-1`, X11 (`XShm`, `XDamage`, `XFixes`, `XRandr`, `XTest`), Wayland (`XDG Desktop Portal` D-Bus capability detector + modular trait boundary), `libopenh264`, `libturbojpeg`, `libzstd`
- **License:** `GPL-3.0-or-later` (`Copyright (C) 2026 Mukutist`)
- **Date:** 2026-12-07

> [!IMPORTANT]
> **Stage 0 Architecture Gate:** No application source code, background services, or desktop streaming components are built prior to explicit approval of this Stage 0 architecture, wire protocol, and security threat model.

---

## 1. Intent, Product Scope, Goals, Non-Goals & Anti-Goals

### 1.1 Intent & Core Problem
BANYUX Desktop Remote provides a lightweight, cryptographically authenticated, non-root remote access suite for Linux users who want to access their personal workstation or laptop (e.g., an Arch Linux or BANYUX OS laptop at a dorm/home) from another computer or terminal (e.g., at campus) over a **Local Area Network (LAN)** or an existing **VPN Overlay** (WireGuard, Tailscale, NetBird) **without** relying on a private cloud relay, VPS, port-forwarding, or mandatory BANYUX cloud account.

It unifies two operating modes over a single device identity, pairing, permission, and encrypted transport layer:
1. **Shell Only Mode:** Interactive PTY terminal session running in the host user's normal unprivileged account while the local desktop continues running untouched — with **zero** screen capture threads and **zero** video encoder allocations.
2. **Desktop Mode:** Live view and keyboard/mouse control of the active desktop session with adaptive FPS/resolution, tearing down 100% of capture/encoder allocations immediately on disconnect.
3. **Shared Chunked File Transfer:** Bidirectional upload/download over the same encrypted connection with progress reporting, cancellation, SHA-256 verification, symlink/traversal defense, and explicit overwrite safety.

### 1.2 Goals
- **Lazy Resource Allocation:** Allocate PTYs only during active Shell sessions; allocate X11 SHM/Damage handles and video codecs only during active Desktop sessions; consume zero CPU timers when idle.
- **Strong Mutual Cryptography:** Mutual TLS 1.3 with pinned Ed25519 device identities, expiring rate-limited pairing codes bound to the TLS 1.3 transcript (`RFC 8446` key exporter), explicit host-owner approval, and instant device revocation.
- **Granular Live Permissions:** Independently toggleable per-device permissions (`shell`, `desktop_view`, `desktop_input`, `file_read`, `file_write`, `clipboard`, `system_actions`).
- **Honest Platform Semantics:** Accurately detect X11 vs Wayland vs headless sessions, lock state, capture readiness, and input readiness; surface actionable errors instead of black screens or silent input drops.
- **Visual Consistency:** Native GTK4 client & host manager styled with the BANYUX Stitch Dark Slate & Sky-Cyan palette (`#0B1220`, `#111827`, `#0F172A`, `#38BDF8`, `#2563EB`, plus `.light-theme`), matching BANYUX Control Center and BANYUX Quick Action.

### 1.3 Non-Goals (MVP)
- Unattended stealth access, enterprise fleet management, multi-user concurrent remote desktop broadcasting, or pre-login (`gdm`/`lightdm` root greeter) remote control.
- Built-in public relay servers, custom NAT hole-punching infrastructure, or bundling a custom VPN client.
- Virtual off-screen Xvfb desktop creation in MVP (Desktop Mode attaches to the user's active local session).
- Native Android/iOS GUI app in MVP (`banyux-remote` CLI compiles cleanly on Linux/Termux for **Shell Only** & **File Transfer** from a phone today, while `remote-core` remains pure OS-agnostic Rust for a future mobile GUI client).

### 1.4 Anti-Goals (Hard Failures Even If Technically Functional)
- Running `banyux-remote-host` or client as `root` (`geteuid() == 0` must immediately exit with a clear refusal error).
- Binding `0.0.0.0` (`INADDR_ANY`) by default or opening ports silently upon package installation.
- Enabling `banyux-remote-host.service` automatically in `postinst` / `PKGBUILD` without explicit user action.
- Building a WebView, Electron, or browser-based UI.
- Implementing custom cryptography or custom homebrew video compression algorithms.
- Faking Wayland capture/input support, or claiming benchmark numbers that were not measured on real hardware.

---

## 2. Stage 0 Hardware & Environment Audit Baseline

Audited directly on the primary target host (`2026-12-07`):

| Layer | Audited Host Environment | Packaging Target (Ubuntu 24.04 / BANYUX OS) |
|---|---|---|
| **CPU / GPU / RAM** | `Intel(R) Celeron(R) N4020 @ 1.10GHz` (2C/2T), Intel UHD 600 (`/dev/dri/renderD128`), `7.57 GiB` RAM | Low-end `x86_64` & `arm64` hardware baseline |
| **Kernel & Session** | Arch Linux `7.3.6-arch1-2`, `DESKTOP_SESSION=xfce` (X11) | Ubuntu 24.04 LTS (X11 active Desktop Mode; Wayland Shell/File + honest Desktop probe) |
| **Rust Toolchain** | `rustc 1.99.1`, `cargo 1.99.1` | `rustc >= 1.78` |
| **GUI & Terminal** | `gtk4 4.24.2`, `vte-2.91-gtk4 0.84.2`, `libsecret-1 0.21.8.2` | `libgtk-4-1 (>= 4.10)`, `libvte-2.91-gtk4-0`, `libsecret-1-0` |
| **X11 Stack** | `x11 1.8.14`, `xext 1.3.7` (`XShm`), `xdamage 1.1.7`, `xfixes 6.0.2`, `xrandr 1.5.5`, `xtst 1.2.6` | `libx11-6`, `libxext6`, `libxdamage1`, `libxfixes3`, `libxrandr2`, `libxtst6` |
| **Codecs** | `openh264 2.7.0`, `libturbojpeg 3.2.1`, `libzstd 1.6.0` | `libopenh264-7`, `libturbojpeg0`, `libzstd1` |

### 2.1 Resource Budget Targets (To Be Verified Empirically on Celeron N4020)
- **Disabled Host:** `0 B` RSS, `0` processes, `0` open ports.
- **Idle Host Service (`banyux-remote-host` listening, 0 clients):** Design target `5–20 MiB` RSS, `0.0%` steady CPU (pure async `epoll` wait, zero background polling timers).
- **Active Shell Only Host (1 PTY client):** Design target `10–40 MiB` RSS, `0` X11/Wayland/codec allocations.
- **Active Desktop Mode Host (static desktop via `XDamage`):** Design target `20–50 MiB` RSS, `< 2%` CPU while screen has zero damage events.
- **Active Desktop Mode Host (`720p`/`1080p` motion, adaptive `10–30 FPS`):** Design target `30–150 MiB` RSS; automatic frame-drop & resolution downscale (`100%` → `75%` → `50%`) when encode time or network send latency exceeds frame budget.

---

## 3. Architectural Approaches Evaluated

### Option A (Selected) — Multiplexed TLS 1.3 (`tokio` + `rustls` mTLS Ed25519) over Single TCP Port + Hybrid `XDamage` (`DirtyTiles` TurboJPEG/Zstd + `OpenH264`) + Pure GTK4 Stitch & `VTE4`
- **Mechanism:** Single configurable TCP listener secured by mutual TLS 1.3 (`rustls`). Application-level 8-byte binary framing multiplexes 6 logical channels with a 3-tier priority writer queue and latest-frame dropping on video backpressure. Desktop capture uses X11 MIT-SHM + `XDamage` dirty rectangles, encoding sparse UI/text updates as SIMD TurboJPEG/Zstd tiles (near-zero idle CPU, razor-sharp text) and full-screen motion via Cisco `libopenh264`. Client GUI uses pure GTK4 + `vte-2.91-gtk4` with BANYUX Stitch CSS.
- **Trade-offs:** Requires priority scheduling (`16–64 KiB` max slice) so bulk file chunks never delay keystrokes over TCP — solved via bounded priority queues. Wins decisively on **campus Wi-Fi firewalls** and **Tailscale DERP TCP relays** where UDP/QUIC is throttled or blocked, and fits the 2-core Celeron N4020 CPU envelope.

### Option B (Rejected) — QUIC (`quinn` UDP TLS 1.3) + `libvpx` VP8 Video Pipeline
- **Trade-offs:** Native transport-level stream isolation, but UDP/QUIC frequently degrades or fails over restrictive campus NATs/firewalls and VPN TCP fallback relays; `libvpx` software VP8 encoding also imposes higher CPU load on a 2-core Celeron N4020.

### Option C (Rejected) — Dual-Socket (TCP Control/Shell/File + Encrypted UDP Video) + VA-API Hardware-First
- **Trade-offs:** Lower GPU encode CPU when VA-API matches, but requires two ports across firewalls/VPN ACLs and suffers VA-API driver variance across distros (VA-API stays cleanly pluggable later behind `FrameEncoder`).

---

## 4. System Architecture & Lean 4-Crate Workspace

```mermaid
flowchart LR
    subgraph Client["Remote Client (banyux-remote / banyux-remote-gtk)"]
        CUI["GTK4 Stitch UI + VTE4 Terminal + Picture Canvas"]
        CCLI["CLI (pair / shell / transfer / devices / doctor)"]
        CCORE["remote-core (TLS 1.3 mTLS + Multiplexer + Transfer)"]
        CDEC["remote-backends::codec (OpenH264 / TurboJPEG / Zstd Decoder)"]
        CUI --> CCORE
        CCLI --> CCORE
        CUI --> CDEC
    end

    subgraph Net["LAN or VPN Overlay (WireGuard / Tailscale / NetBird)"]
        TLS["Single TCP Port (Default 49420) — Mutual TLS 1.3 (Ed25519 Pinning)"]
    end

    subgraph Host["Remote Host (banyux-remote-host, non-root user)"]
        HCORE["remote-core (Pairing Gate, Live Permissions, Audit Log)"]
        HIPC["Unix Control Socket ($XDG_RUNTIME_DIR/banyux-remote/host.sock 0600)"]
        HPTY["Lazy PTY Engine (openpty + user shell)"]
        HX11["Lazy Desktop Engine (X11 XShm + XDamage + XFixes + XTest)"]
        HENC["Lazy Encoder (DirtyTiles TurboJPEG/Zstd + OpenH264)"]
        HCORE --> HPTY
        HCORE --> HX11
        HX11 --> HENC
        HIPC <--> HCORE
    end

    CCORE <==>|"BDR-Proto v1 (P0/P1/P2 Priority Frames)"| TLS
    TLS <==> HCORE
```

Per Specification Section 14 (*"Jangan membuat crate kosong berlebihan"*), code is organized into **4 cohesive workspace crates** (`remote-core` has zero X11/GTK4 dependencies):

```text
banyux-desktop-remote/
├── Cargo.toml                         # Workspace root (edition = 2021, resolver = 2, lto = "thin")
├── LICENSE                            # GPL-3.0-or-later
├── README.md
├── SECURITY.md
├── CONTRIBUTING.md
├── docs/
│   ├── architecture.md
│   ├── protocol.md
│   ├── security.md
│   ├── network-model.md
│   ├── pairing.md
│   ├── desktop-backends.md
│   ├── resource-budget.md
│   └── roadmap.md
├── crates/
│   ├── remote-core/                   # Pure Rust: protocol, TLS 1.3 mTLS/Ed25519, pairing, permissions,
│   │   └── src/                       #   TOML config, LAN/VPN discovery, 64 KiB chunked file transfer
│   └── remote-backends/               # Native Linux backends: POSIX PTY, session probe, X11 capture/input,
│       ├── build.rs                   #   Wayland D-Bus portal probe + trait boundary, OpenH264/TurboJPEG/Zstd
│       └── src/
├── apps/
│   ├── host-service/                  # Binary: `banyux-remote-host` (headless user daemon + local control CLI)
│   └── desktop-client/                # Binaries: `banyux-remote` (CLI) & `banyux-remote-gtk` (Native GTK4 UI)
│       ├── build.rs                   #   pkg-config linkage for vte-2.91-gtk4 & libsecret-1
│       ├── resources/                 #   style.css, org.banyux.DesktopRemote.desktop, hicolor SVG/PNG icons
│       └── src/
├── packaging/
│   ├── arch/PKGBUILD
│   ├── debian/                        # copyright + control/postinst/postrm templates
│   └── systemd/banyux-remote-host.service
└── scripts/
    ├── install.sh
    ├── uninstall.sh
    └── build-deb.sh
```

---

## 5. Wire Protocol (`BDR-Proto v1`) & Security Model

### 5.1 Bind Policy & Network Discovery
- **Default Disabled & Explicit Private Bind:** `remote_access_enabled = false` by default. When enabled, `banyux-remote-host` binds only user-configured interface addresses (e.g., detected `tailscale0`/`wg0`/`nb-*` overlay IP, specific LAN IP, or `127.0.0.1`, default port `49420`). Binding `0.0.0.0` / `::` is blocked unless `allow_all_interfaces = true` is explicitly set with a warning.
- **Vendor-Neutral VPN Overlay Discovery (`network.rs`):** Enumerates local network interfaces via `getifaddrs` + `/sys/class/net`, classifying `Loopback`, `Lan` (`wlan*`, `en*`, `eth*`), and `VpnOverlay` (`tailscale*`, `wg*`, `tun*`, `wt*`, `nb*`, `zt*`, plus carrier-grade NAT `100.64.0.0/10` overlay ranges) without calling proprietary VPN daemons. Connection profiles try configured `[overlay_addr, lan_addr, manual_addr]` endpoints with clear per-address diagnostics.

### 5.2 Device Identity, Pairing & Mutual TLS 1.3
1. **Ed25519 Identity & Key Storage:**
   - Each endpoint generates a unique Ed25519 keypair, deterministic `device_id` (`bdr-<16-hex-spki-sha256>`), and self-signed X.509 certificate.
   - Private keys are stored via **`libsecret-1`** (`org.freedesktop.Secret.Service`), with an atomic `O_NOFOLLOW` `0600` file fallback (`~/.config/banyux-desktop-remote/identity.key`, rejected if `mode & 0o077 != 0`) for headless sessions without a keyring daemon.
2. **Pairing Flow (`ALPN = "banyux-remote-pair/1"`):**
   - Host generates a single-use **`180-second`** pairing code (`XXXX-XXXX`) and enforces a **5 failed attempts / 60s** per-IP token bucket + active-code burn after 5 bad proofs.
   - Over TLS 1.3, both sides derive a 32-byte **TLS 1.3 Key Exporter** (`"EXPORTER-banyux-pair-v1"`). Client proves knowledge of the pairing code via `HMAC-SHA256(pairing_code, exporter || host_spki_sha256 || client_spki_sha256)`.
   - Host displays a 6-character **Short Authentication String (SAS)** + client device metadata and requires **explicit host-owner approval** (via GTK4 prompt over `host.sock` or `banyux-remote-host pair` CLI) before persisting the client's `spki_sha256` and initial permissions to `devices.toml` / `permissions.toml`.
3. **Session Authentication (`ALPN = "banyux-remote/1"`):**
   - Mutual TLS 1.3 (`rustls`) with custom `PinnedHostVerifier` (client verifies exact pinned Host SPKI SHA-256) and `TrustedClientVerifier` (host verifies client SPKI SHA-256 exists in `devices.toml` and `revoked == false`). Unknown or revoked peers fail inside the TLS handshake before application framing runs.

### 5.3 Binary Framing & 3-Tier Priority Scheduler
8-byte big-endian frame header (`MAX_PAYLOAD_LEN = 2 MiB`):
`[channel: u8][msg_type: u8][stream_id: u16][payload_len: u32]`

- **P0 (Highest — `Control 0x01`, `ShellPty 0x02`, `DesktopInput 0x04`, `Clipboard 0x06`):** Drained first (`<= 16 KiB` PTY slices) so interactive typing and mouse movement never stall.
- **P1 (Real-Time — `DesktopVideo 0x05`):** Bounded latest-frame slot (capacity `2`); merges dirty regions or drops stale intermediate frames under TCP send backpressure so latency never snowballs on slow networks.
- **P2 (Bulk — `FileTransfer 0x03`):** `64 KiB` chunks interleaved behind P0 and P1.

---

## 6. Resolved Engineering Policies (Wayland Scope, Screen Lock, Concurrency & File Safety)

1. **MVP Desktop Backend Scope (X11 Active + Honest Modular Wayland Boundary):**
   - In MVP (Stages 5–8), **X11 (`XShm` + `XDamage` + `XFixes` + `XRandr` + `XTest`)** is the fully active capture & input backend (covering XFCE/X11 and Xorg sessions on Arch Linux, Ubuntu, and BANYUX OS).
   - **Wayland** implements the `DesktopCaptureBackend` / `DesktopInputBackend` traits with an honest session/D-Bus `org.freedesktop.portal.Desktop` (`ScreenCast` / `RemoteDesktop`) probe: **Shell Only** and **File Transfer** work 100% natively on Wayland, while requesting **Desktop Mode** on Wayland returns a clear, structured `UnsupportedBackend` diagnostic (never a black screen or silent failure) and avoids linking unused `libpipewire` C libraries in MVP packages.
2. **Locked Host Screen Policy (`allow_desktop_when_locked`):**
   - **Same-VT X11 Lockers & DPMS Blanking (`Active == true`, e.g. `xfce4-screensaver`, `xscreensaver`, `i3lock`):** Controlled by `allow_desktop_when_locked` in `config.toml` (default: `true`). When `true` and the client holds `desktop_view` + `desktop_input`, connecting wakes DPMS (`XResetScreenSaver`/`DPMSForceLevel`) and streams the lock screen so the owner at campus can type their real OS password to unlock their laptop; when set to `false`, host immediately suspends `DesktopVideo`/`DesktopInput` while `LockedHint == true`.
   - **Separate-VT System Greeters (`Active == false`, e.g. `light-locker` / `gdm` VT switch):** `probe.rs` detects `Active == false` and honestly returns `SessionLockedOnGreeterVt` (explaining that the display is on an isolated root greeter VT, while keeping `Shell Only` & `File Transfer` available if permitted).
3. **Single Exclusive Desktop Mode Lease (`max_desktop_viewers = 1`):**
   - To stay strictly within the Celeron N4020 `< 150 MiB` RAM and 2-core CPU budget, at most **one** Desktop Mode stream runs at a time (`X11CaptureSession` + encoder allocated only while that lease is held).
   - If the **same `device_id`** reconnects (e.g. after a transient Wi-Fi drop), its new session seamlessly preempts its own stale Desktop lease. If a **different paired device** requests Desktop Mode while busy, host returns `SessionBusy { active_device_name }` (host owner can kick/disconnect any session from `banyux-remote-gtk` or `banyux-remote-host`). Multiple concurrent `Shell Only` and `File Transfer` sessions remain supported.
4. **File Transfer Sandbox & Overwrite Safety:**
   - Uploads land strictly in `receive_dir` (default `~/Downloads/BanyuxRemote`, `0700`) via `O_NOFOLLOW` traversal-proof handles to `.part.<id>` temp files, verified by end-to-end `SHA-256`, with `RejectIfExists` default (plus `RenameUnique` or explicit `OverwriteConfirmed`).
   - Downloads are confined to `$HOME` (or configured `allowed_share_dirs`) and hard-block sensitive directories (`~/.ssh`, `~/.gnupg`, `~/.config/banyux-desktop-remote`, `~/.local/share/keyrings`).

---

## 7. Staged Implementation Roadmap (Stages 1 → 9)

Each stage follows strict **RED → GREEN → REFACTOR** TDD, `cargo fmt`, `cargo clippy --all-targets -- -D warnings` (`0` warnings), `0` `.unwrap()`/`.expect()` in production crates, and honest verification before advancing:

- **Stage 1 — Remote Shell LAN MVP:** Workspace scaffold, `remote-core` TLS 1.3 transport & 8-byte priority multiplexer, POSIX `pty.rs`, `banyux-remote-host` & `banyux-remote shell` interactive raw-TTY session (`0` capture/video allocations).
- **Stage 2 — Device Pairing, Secret Service & Live Permissions:** Ed25519 identity + `libsecret-1`/`0600` storage, `ALPN pair/1` expiring OTP + TLS 1.3 exporter HMAC + SAS approval + rate limiting, live `PermissionsMask` enforcement, instant revocation, and `0600` `security.log`.
- **Stage 3 — VPN Overlay & LAN Connectivity:** Interface discovery (`tailscale*`/`wg*`/`nb*`/`tun*`/LAN), connection profiles, latency diagnostics, and strict private-bind validation.
- **Stage 4 — Chunked File Transfer:** `64 KiB` upload/download engine, progress & cancel, SHA-256 integrity, `O_NOFOLLOW` symlink/traversal & dotdir guards, and overwrite policies.
- **Stage 5 — Desktop Capture & Adaptive Streaming:** `probe.rs`, X11 `XShm` + `XDamage` + `XFixes` + `XRandr`, `DirtyTiles` (TurboJPEG/Zstd) & `OpenH264` codecs, adaptive FPS/downscale governor, single-viewer lease, Wayland honest probe, and 100% SHM teardown on disconnect.
- **Stage 6 — Remote Input:** `x11_input.rs` (`XTest` keysym/pointer/scroll), `desktop_input` live permission check, `allow_desktop_when_locked` / DPMS wake / inactive-VT detection, and automatic key/button release on disconnect.
- **Stage 7 — Native GTK4 Client & Host Manager (`banyux-remote-gtk`):** BANYUX Stitch Dark/Light UI, `VteTerminal` Shell tab, `gtk4::Picture` Desktop viewer + HUD, File Transfer drawer, Pairing & Permissions manager over event-driven `host.sock` (`SO_PEERCRED`), verified under Xvfb.
- **Stage 8 — Packaging & BANYUX OS Integration:** Arch `PKGBUILD`, Debian `build-deb.sh`, `banyux-remote-host.service` (disabled by default), `.desktop` + hicolor icons, `install.sh`/`uninstall.sh`, and Control Center IPC integration guide.
- **Stage 9 — Real Celeron N4020 Performance & Security Audit:** Empirical Idle / Shell / Desktop RAM, CPU, startup, latency, bandwidth & disconnect-cleanup measurements on this Celeron N4020 host, full adversarial security suite, and complete `docs/*.md` + release notes.
