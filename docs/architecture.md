# Architecture Overview

BANYUX Desktop Remote is structured as a modular 4-crate Rust workspace separating pure protocol/cryptographic logic, OS/display backends, the user-session host daemon, and CLI/GTK4 client interfaces.

---

## Crate Dependency Graph

```text
                +-------------------------------+
                |      crates/remote-core       |
                |  - BDR-Proto v1 framing       |
                |  - 3-tier priority scheduler  |
                |  - Ed25519 SPKI mTLS (rustls) |
                |  - TLS 1.3 Exporter pairing   |
                |  - O_NOFOLLOW file sandbox    |
                |  - VPN/LAN interface discovery|
                +---------------+---------------+
                                |
                +---------------+---------------+
                |    crates/remote-backends     |
                |  - Linux PTY (forkpty/reap)   |
                |  - Session & Wayland probe    |
                |  - X11 MIT-SHM + XDamage      |
                |  - DirtyTiles (TJ + Zstd)     |
                |  - OpenH264 real-time codec   |
                |  - X11 XTest + RAII release   |
                +-------+---------------+-------+
                        |               |
        +---------------+               +---------------+
        v                                               v
+-------------------------------+       +-------------------------------+
|       apps/host-service       |       |      apps/desktop-client      |
|  bin: banyux-remote-host      |       |  bin: banyux-remote (CLI)     |
|  - Single-port TLS 1.3 server |       |  bin: banyux-remote-gtk (GUI) |
|  - DesktopLeaseManager (1x)   |       |  - Stitch GTK4 5-tab UI       |
|  - Live revocation (<250 ms)  |       |  - Native vte-2.91-gtk4 PTY   |
|  - 0600 SO_PEERCRED host.sock |       |  - Gdk MemoryTexture viewer   |
+-------------------------------+       +-------------------------------+
```

---

## Core Architectural Principles

### 1. Lazy Subsystem Lifecycle
Subsystems exist only while actively used by an authorized stream:
- **Idle Host (`8.29 MiB` RSS)**: Holds only a single async `TcpListener`, the `0600` local Unix control socket (`$XDG_RUNTIME_DIR/banyux-remote/host.sock`), and in-memory SPKI trust set. Zero X11 display connections, zero SHM segments, and zero polling tasks run.
- **Shell Only (`8.62 MiB` RSS)**: Allocates a kernel PTY master/slave pair (`openpty`) wrapped in Tokio's event-driven `AsyncFd`. No display server or codec library is touched. When dropped, `ActivePtyEntry::drop` sends `SIGHUP` -> `SIGTERM` -> `SIGKILL` to the process group and `waitpid`-reaps the child (`0` zombies).
- **Desktop Mode (`16.81–34.14 MiB` RSS)**: Acquires the exclusive `DesktopLeaseGuard` (`max_desktop_viewers = 1`, with automatic stale-lease preemption when the same `device_id` reconnects), opens a dedicated X11 connection + `MIT-SHM` buffer (immediately marked `shmctl(IPC_RMID)` so even `SIGKILL` leaves zero kernel SHM leaks), and encodes only `XDamage`-reported dirty rectangles.

### 2. Three-Tier Priority Frame Scheduler
All six logical channels multiplex over a single TLS 1.3 TCP connection (`TCP_NODELAY`) governed by `spawn_priority_writer`:
- **`P0` (Interactive Control, PTY, Input, Clipboard)**: Drained first via biased `try_recv` before any video or file frame so keystrokes and mouse movement remain crisp even during saturated uploads.
- **`P1` (Droppable Single-Slot Video)**: Holds at most **1** unsent `DesktopVideo` frame (`Arc<Mutex<Option<RawFrame>>>`). Under network congestion, newer frames atomically replace stale unsent frames instead of building multi-second latency queues, and signal `AdaptiveStreamGovernor` to step down FPS smoothly.
- **`P2` (Bulk `64 KiB` File Transfer Chunks)**: Bounded `16`-chunk queue transmitted only when `P0` and `P1` have no pending frames.

### 3. Event-Driven GTK4 Client (`0` Idle Timers)
`banyux-remote-gtk` uses GTK4 + native `vte-2.91-gtk4` C FFI without WebViews or periodic timers. Its 2-thread Tokio worker runtime is initialized lazily via `OnceLock` only when the user invokes a network or IPC action, bridging events back to the GLib main loop via `glib::MainContext::default().spawn_local`.
