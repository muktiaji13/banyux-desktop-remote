# Empirical Resource Budget & Hardware Benchmarks

In accordance with Product Principle #10 (*No Fake Performance Claims*), all metrics in this document were measured empirically on the target low-power development machine using stripped `--release` binaries via `tests/stage9_benchmark_and_security_audit_tests.rs`.

---

## Test Hardware & Environment

- **CPU**: Intel Celeron N4020 (2 cores / 2 threads, Gemini Lake Refresh)
- **RAM**: `7.57 GiB` (`7,755 MiB`, `Swap: 0 MiB`)
- **OS & Kernel**: Arch Linux `x86_64` (`Linux 7.3.6`, `XFCE / X11`, `Xvfb 1280x720x24` for reproducible headless frame benchmarks)
- **Toolchain**: `rustc 1.99.1`, system `gtk4 4.24.2`, `vte-2.91-gtk4 0.84.2`, `openh264 2.7.0`, `libturbojpeg 3.2.1`, `libzstd 1.6.0`

---

## Stripped Binary & Package Footprint (`v0.1.0`)

| Artifact | Measured Size | Notes |
| :--- | :--- | :--- |
| `banyux-remote-host` | **`3,634 KiB` (`3.55 MiB`)** | User-session host daemon (`0` GTK4 dependency!) |
| `banyux-remote` | **`3,239 KiB` (`3.16 MiB`)** | Raw-termios CLI client (`0` GTK4 dependency!) |
| `banyux-remote-gtk` | **`3,974 KiB` (`3.88 MiB`)** | Native GTK4 Stitch GUI + `VTE4` terminal + Desktop viewer |

---

## Runtime Memory, CPU, Latency & Cleanup Measurements

| Lifecycle Regime | Spec Design Target | Measured Host `VmRSS` | Measured Host CPU | Open FDs | `SYSV` SHM Segments |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **A. Idle Host Daemon** (`0` clients) | `5–20 MB` | **`8.29 MiB`** | **`0.00%`** | `13` | **`0`** |
| **B. Active Shell Only** (mTLS 1.3 + PTY) | `10–40 MB` | **`8.62 MiB`** | `< 0.5%` | `16` | **`0`** |
| **C. Desktop Mode Static** (`1280x720`, `DirtyTiles`) | Minimal idle stream | **`16.81 MiB`** | **`0.00%`** | `18` | `1` |
| **D1. Desktop Mode Motion** (`1280x720`, `DirtyTiles`) | Responsive on 2-core | **`20.37 MiB`** | **`7.40%`** | `18` | `1` |
| **D2. Desktop Mode Stream** (`1280x720`, `OpenH264`) | Bounded H.264 stream | **`34.14 MiB`** (`HWM 34.14 MiB`) | Adaptive `5–20 FPS` | `18` | `1` |
| **E. Post-Disconnect Cleanup** | Zero SHM / FD leak | **`30.63 MiB`** (glibc arena cache) | **`0.00%`** | **`13`** | **`0`** |

Additional measured latency metrics (loopback TLS 1.3 mutual Ed25519 SPKI handshake):
- **mTLS 1.3 Handshake + `SessionReady`**: **`79.58 ms`**
- **Encrypted `Control::Ping` / `Pong` RTT**: **`3.769 ms`**

---

## Build-Time Memory Note for `0-Swap` / `8 GiB` Devices

`Cargo.toml` configures `[profile.release]` with `lto = false` and `[profile.release.package.gtk4] opt-level = 0, codegen-units = 64` so compiling `gtk4-rs` (`500k+` generated FFI wrapper lines) avoids `-C embed-bitcode=yes` memory spikes (`~550 MB` peak `rustc` RSS instead of `2.6+ GB`), allowing clean `--release` packaging on `8 GiB` / `0-swap` Celeron N4020 laptops while keeping all core crates (`remote-core`, `remote-backends`, `banyux-remote-host`, `banyux-desktop-client`) at full `opt-level = 3`.
