# BANYUX Desktop Remote Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build **BANYUX Desktop Remote** (`org.banyux.DesktopRemote`, `v0.1.0`, `GPL-3.0-or-later`), a lightweight, non-root Linux remote access suite uniting **Shell Only** (interactive PTY with zero capture/codec overhead), **Desktop Mode** (X11 MIT-SHM + `XDamage` + hybrid `DirtyTiles`/OpenH264 streaming + `XTest` input + honest Wayland portal boundary), and **Chunked File Transfer** over a single mutual-TLS 1.3 multiplexed TCP connection across LAN and VPN overlays.

**Architecture:** Four cohesive Cargo workspace crates (`crates/remote-core`, `crates/remote-backends`, `apps/host-service`, `apps/desktop-client`) communicate over `BDR-Proto v1` — a single configurable TCP port (`49420`, disabled by default) running `rustls` TLS 1.3 with two ALPN modes (`banyux-remote-pair/1` with `RFC 8446` TLS Exporter HMAC + SAS host-owner approval, and `banyux-remote/1` with pinned Ed25519 SPKI mutual auth) and an 8-byte binary frame multiplexer scheduled by a 3-tier priority writer (`P0` Control/PTY/Input, `P1` droppable/coalesced DesktopVideo, `P2` `64 KiB` FileTransfer chunks). Desktop capture and codecs (`libopenh264`, `libturbojpeg`, `libzstd`) allocate lazily only during an active single-viewer Desktop Mode lease, while the native GTK4 Stitch UI (`banyux-remote-gtk`) embeds `vte-2.91-gtk4` and talks to the local host daemon over an event-driven `0600` `SO_PEERCRED` Unix socket (`$XDG_RUNTIME_DIR/banyux-remote/host.sock`) with zero polling timers.

**Tech Stack:** Rust (`edition = "2021"`, `rustc >= 1.78`), `tokio`, `rustls` + `tokio-rustls` + `rcgen` / `ed25519-dalek` (TLS 1.3 mTLS Ed25519), `hmac` + `sha2`, `serde` + `serde_json` + `toml`, `gtk4` (`0.9`, `v4_10`), `pkg-config` C FFI (`vte-2.91-gtk4`, `libsecret-1`, `x11`, `xext`, `xdamage`, `xfixes`, `xrandr`, `xtst`, `openh264`, `libturbojpeg`, `libzstd`), `libc` (`openpty`, `TIOCSWINSZ`, `getifaddrs`, `O_NOFOLLOW`, `SO_PEERCRED`).

**Spec:** `docs/superpowers/specs/2026-12-07-banyux-desktop-remote-design.md`

## Global Constraints

- **Application ID & Binaries:** `org.banyux.DesktopRemote`; host daemon/CLI `banyux-remote-host`; client CLI `banyux-remote`; native GTK4 GUI `banyux-remote-gtk`.
- **License & Copyright:** `GPL-3.0-or-later`, `Copyright (C) 2026 Mukutist`.
- **Non-Root Enforcement:** Both `banyux-remote-host` and client binaries MUST immediately refuse execution when `geteuid() == 0`.
- **Default Disabled & Private Bind Safety:** `remote_access_enabled = false` by default; default port `49420/tcp`; binding `0.0.0.0` or `::` MUST fail unless `allow_all_interfaces = true` is explicitly configured; package installation (`install.sh`, `.deb` `postinst`, Arch `PKGBUILD`) MUST NOT auto-start `banyux-remote-host.service` or mutate firewall rules.
- **Zero Production Panics & Path Leaks:** `0` `.unwrap()` and `0` `.expect()` across all non-test library/binary source files (`crates/**/src/**/*.rs`, `apps/**/src/**/*.rs`), `0` `cargo clippy --all-targets -- -D warnings` warnings, and `0` developer `"/home/"` path strings inside stripped `--release` binaries.
- **Zero Custom Crypto or Codecs & Honest Backends:** Use only audited `rustls` TLS 1.3 + Ed25519/HMAC-SHA256 and system `libopenh264`/`libturbojpeg`/`libzstd`; never fake Wayland Desktop Mode with a black screen or report unexecuted benchmark numbers.
- **Git Hygiene:** Work on branch `feat/banyux-desktop-remote` in `/home/mukti/Projects/SO/banyux-desktop-remote`; never merge to `main` or `git push` without explicit user permission; run Cargo commands sequentially (never two `cargo` jobs concurrently on the 2-core Celeron N4020).

## Review Focus

1. **Oversized `> 2 MiB` Frame Header OOM DoS (`Task 1`):** A peer sending an 8-byte frame header with `payload_len > 2_097_152` (e.g. `0x7FFF_FFFF`) must be rejected with `RemoteError::ProtocolViolation` *before* allocating the payload `Vec<u8>`.
2. **Active MITM Relay of Valid Pairing Code Across Separate TLS Connections (`Task 2`):** A valid `180s` pairing code relayed across two distinct TLS 1.3 handshakes has mismatched `RFC 8446` `EXPORTER-banyux-pair-v1` bytes and SPKI hashes, and must be rejected with `RemoteError::AuthenticationFailed`.
3. **Symlink Escape & Sensitive Dotdir Exfiltration in File Transfer (`Task 4`):** Uploading `../../evil` or traversing a symlink inside `receive_dir`, or requesting download of `~/.ssh/*`, `~/.gnupg/*`, `~/.config/banyux-desktop-remote/*`, or `~/.local/share/keyrings/*`, must fail with `RemoteError::SafetyViolation` and leave zero `.part` files.
4. **Mid-Session Device Revocation & Reconnect Lease Preemption (`Task 2` & `Task 5`):** Revoking a live paired `device_id` must tear down its active TLS socket + child PTY process group within `< 250 ms` and block reconnect at the TLS handshake, while a non-revoked `device_id` reconnecting to Desktop Mode must preempt its own stale single-viewer lease instead of receiving `SessionBusy`.
5. **Abrupt Disconnect While Modifier Keys (`Ctrl`/`Alt`/`Shift`) Are Depressed (`Task 6`):** Dropping a Desktop Mode connection while keys or mouse buttons are pressed must synthesize release events for every held input on cleanup so modifiers never stick on the host X11 display.

---

### Task 1: Workspace Scaffold, TLS 1.3 Priority Multiplexer, POSIX PTY & Remote Shell LAN MVP (Stage 1)

**Files:**
- Create: `Cargo.toml`
- Create: `crates/remote-core/Cargo.toml`
- Create: `crates/remote-core/src/{lib.rs, error.rs, fs_safe.rs, identity.rs, protocol.rs, transport.rs}`
- Create: `crates/remote-backends/Cargo.toml`
- Create: `crates/remote-backends/src/{lib.rs, pty.rs}`
- Create: `apps/host-service/Cargo.toml`
- Create: `apps/host-service/src/{main.rs, lib.rs, server.rs, session.rs}`
- Create: `apps/desktop-client/Cargo.toml`
- Create: `apps/desktop-client/src/{lib.rs, client_conn.rs, bin/banyux_remote.rs}`
- Test: `tests/stage1_shell_lan_tests.rs`

**Interfaces:**
- Consumes: none (foundational workspace task).
- Produces:
  - `remote_core::error::RemoteError` (`Io`, `Tls`, `ProtocolViolation`, `AuthenticationFailed`, `PermissionDenied`, `RateLimited`, `SafetyViolation`, `UnsupportedBackend`, `SessionBusy`, `SessionLocked`, `NotFound`, `Config`)
  - `remote_core::fs_safe::{open_dir_nofollow, read_regular_file_nofollow, write_regular_file_atomic, ensure_not_root}`
  - `remote_core::identity::DeviceIdentity` (`generate() -> Result<Self, RemoteError>`, `from_pkcs8_der(der: &[u8]) -> Result<Self, RemoteError>`, `pkcs8_der(&self) -> &[u8]`, `cert_der(&self) -> &[u8]`, `spki_sha256_hex(&self) -> &str`, `device_id(&self) -> &str`)
  - `remote_core::protocol::{Channel, RawFrame, MAX_PAYLOAD_LEN, ControlMessage, PtyControl, read_frame, write_frame, spawn_priority_writer, PriorityWriterHandle}`
  - `remote_core::transport::{ALPN_SESSION, ALPN_PAIR, build_mtls_server_config, build_pinned_client_config, TrustedPeerSet}`
  - `remote_backends::pty::PtySession` (`spawn_user_shell(cols: u16, rows: u16, term: &str) -> Result<Self, RemoteError>`, `resize(&self, cols: u16, rows: u16) -> Result<(), RemoteError>`, `try_read` / `write_all`, `terminate_and_reap(&mut self)`)
  - `banyux_remote_host::server::HostServer` (`bind_loopback_or_addrs`, `serve_until_cancelled`)
  - `banyux_desktop_client::client_conn::RemoteClientSession` (`connect_pinned`, `open_shell`, `ping_rtt`)

- [ ] **Step 1: Scaffold 4-crate Cargo workspace and write failing Stage 1 integration & DoS tests in `tests/stage1_shell_lan_tests.rs`**
  - Test 1 (`mtls_shell_session_executes_commands_resizes_pty_and_reaps_on_disconnect`): Starts `HostServer` on `127.0.0.1:0` trusting client `DeviceIdentity`, connects `RemoteClientSession::connect_pinned`, runs `echo BDR_STAGE1_OK` and `tput cols` / `stty size` after `PtyResize { cols: 132, rows: 43 }`, verifies output, disconnects, and verifies PTY child PID no longer exists (`kill(pid, 0) == -1`) and zero X11/codec allocations exist.
  - Test 2 (`untrusted_client_cert_and_wrong_host_pin_fail_in_tls_handshake`): Connecting an untrusted `DeviceIdentity` or connecting with a mismatched pinned `host_spki_sha256` returns `Err(RemoteError::Tls(_))` / `AuthenticationFailed` before any `ControlMessage` is processed.
  - Test 3 (`oversized_frame_header_over_2mib_is_rejected_without_allocation` — **Review Focus #1**): Feeding an 8-byte header `[0x01, 0x01, 0x00, 0x00, 0x7F, 0xFF, 0xFF, 0xFF]` into `read_frame` immediately returns `Err(RemoteError::ProtocolViolation(_))` without allocating `2 GiB`.
  - Test 4 (`root_euid_is_rejected`): `ensure_not_root(0)` returns `Err(RemoteError::SafetyViolation(_))` while `ensure_not_root(1000)` returns `Ok(())`.

- [ ] **Step 2: Run `cargo test --test stage1_shell_lan_tests` to verify RED failure**
  - Run: `cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage1_shell_lan_tests`
  - Expected: FAIL (unimplemented stubs / compilation failure).

- [ ] **Step 3: Implement `remote-core` (`error`, `fs_safe`, `identity`, `protocol`, `transport`), `remote-backends::pty`, `host-service` MVP, and `banyux-remote` CLI (`shell`, `ping`)**
  - Use `rcgen` / `rustls` (`ring` or `aws-lc-rs` crypto provider) TLS 1.3 with custom `ClientCertVerifier` & `ServerCertVerifier` validating Ed25519 X.509 certificate signatures and SHA-256 over the certificate's `SubjectPublicKeyInfo` (`SPKI`).
  - Implement 8-byte big-endian frame codec (`MAX_PAYLOAD_LEN = 2_097_152`) and `spawn_priority_writer` with 3 queues: `p0_tx` (bounded `128`), `p1_video_latest` (`tokio::sync::watch` / mutex slot dropping stale unqueued frames), `p2_bulk_tx` (bounded `16`), drained via `biased` `tokio::select!`.
  - Implement `PtySession::spawn_user_shell` via `libc::openpty` + `Command::new(user_shell)` (`$SHELL` fallback `/bin/sh`) with `pre_exec` `setsid()` + `ioctl(TIOCSCTTY)` + `dup2`, and `Drop` sending `SIGHUP` -> `SIGKILL` to `-child_pgid` and `waitpid`.
  - Implement `banyux-remote` CLI raw-termios mode (`tcgetattr`/`cfmakeraw`/`tcsetattr` RAII guard + `SIGWINCH` -> `PtyResize`).

- [ ] **Step 4: Run tests, Clippy, and rustfmt to verify GREEN**
  - Run: `cargo fmt --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all && cargo clippy --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage1_shell_lan_tests`
  - Expected: `4 passed; 0 failed`, `0` Clippy warnings.

- [ ] **Step 5: Commit Stage 1**
  - Commit on `feat/banyux-desktop-remote`: `feat(stage1): implement TLS 1.3 priority multiplexer, POSIX PTY, and LAN remote shell MVP`

---

### Task 2: Expiring Pairing (`ALPN pair/1` + TLS Exporter + SAS), Secret Service Keyring, Live Permissions & Revocation (Stage 2)

**Files:**
- Create: `crates/remote-core/src/{config.rs, pairing.rs, permissions.rs, audit.rs}`
- Modify: `crates/remote-core/src/{lib.rs, identity.rs, transport.rs}`
- Create: `apps/host-service/src/ipc.rs`
- Modify: `apps/host-service/src/{lib.rs, main.rs, server.rs, session.rs}`
- Modify: `apps/desktop-client/src/{client_conn.rs, bin/banyux_remote.rs}`
- Test: `tests/stage2_pairing_and_security_tests.rs`

**Interfaces:**
- Consumes: `DeviceIdentity`, `RemoteError`, `RawFrame`, `ALPN_PAIR`, `ALPN_SESSION`, `HostServer`.
- Produces:
  - `remote_core::permissions::PermissionsMask` (bitflags: `SHELL`, `DESKTOP_VIEW`, `DESKTOP_INPUT`, `FILE_READ`, `FILE_WRITE`, `CLIPBOARD`, `SYSTEM_ACTIONS`)
  - `remote_core::config::{HostConfig, TrustedDeviceRecord, ConfigStore}` (`schema_version = 1`, `config.toml`, `devices.toml`, `permissions.toml`, `allow_desktop_when_locked: bool` default `true`, `remote_access_enabled: bool` default `false`)
  - `remote_core::identity::IdentityStore` (`load_or_create` using `libsecret-1` when available on session D-Bus, falling back to `0600` `O_NOFOLLOW` `identity.key` and rejecting `mode & 0o077 != 0`)
  - `remote_core::pairing::{PairingManager, PairingTicket, compute_pairing_hmac, derive_sas_6char}` (`180s` TTL, `5 attempts / 60s` per-IP token bucket + 5-failure ticket burn)
  - `remote_core::audit::{SecurityAuditLog, AuditEvent}` (`0600` JSONL audit entries)
  - `banyux_remote_host::ipc::{HostIpcServer, IpcCommand, IpcEvent}` (`$XDG_RUNTIME_DIR/banyux-remote/host.sock`, `0600`, `SO_PEERCRED` UID check)

- [ ] **Step 1: Write failing Stage 2 pairing, MITM, rate-limit, and live-revocation tests in `tests/stage2_pairing_and_security_tests.rs`**
  - Test 1 (`full_pairing_flow_with_tls_exporter_sas_and_owner_approval_persists_device`): Generates `180s` code on host, pairs client over `ALPN_PAIR`, verifies identical 6-char SAS on host & client, approves via `HostRegistry` / IPC callback, then connects over `ALPN_SESSION` and runs a shell command; attempting an ungranted permission (`DESKTOP_VIEW` when only `SHELL` granted) returns `PermissionDenied`.
  - Test 2 (`mitm_relayed_pairing_proof_across_different_tls_exporter_is_rejected` — **Review Focus #2**): Valid `proof_hmac` computed over connection A's `tls_exporter` and replayed on connection B (`tls_exporter_b != tls_exporter_a`) fails with `AuthenticationFailed`.
  - Test 3 (`expired_code_and_sixth_brute_force_attempt_are_rejected_and_logged`): Ticket with `ttl = 0ms` rejects immediately; 5 bad proofs burn the ticket and trigger `RateLimited` on attempt 6, writing structured entries to `security.log` (`mode == 0o600`).
  - Test 4 (`live_revocation_aborts_active_shell_under_250ms_and_blocks_reconnect` — **Review Focus #4a**): While a paired client holds an open `ShellPty`, calling `host.revoke_device(client_id)` terminates the TCP/TLS stream and reaps the PTY child in `< 250 ms`, and subsequent reconnect fails in TLS handshake.
  - Test 5 (`identity_file_fallback_rejects_group_or_world_readable_key`): `0644` `identity.key` returns `Err(RemoteError::SafetyViolation(_))`.

- [ ] **Step 2: Run `cargo test --test stage2_pairing_and_security_tests` to verify RED failure**
  - Run: `cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage2_pairing_and_security_tests`
  - Expected: FAIL.

- [ ] **Step 3: Implement `config`, `permissions`, `pairing` (TLS 1.3 `export_keying_material`), `audit`, `IdentityStore`, live revocation registry, and `SO_PEERCRED` Unix IPC**
  - Extract 32-byte exporter material via `rustls::ConnectionCommon::export_keying_material(&mut out, b"EXPORTER-banyux-pair-v1", None)` on both sides of the `ALPN_PAIR` TLS connection.
  - Store per-session `(device_id, Arc<AtomicU32>, CancellationToken)` in `HostServer` so `update_permissions` mutates live capabilities atomically and `revoke_device` fires `cancel()` immediately.

- [ ] **Step 4: Verify GREEN across Stage 1–2 tests, Clippy, and rustfmt**
  - Run: `cargo fmt --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all && cargo clippy --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage1_shell_lan_tests --test stage2_pairing_and_security_tests`
  - Expected: `100%` pass, `0` warnings.

- [ ] **Step 5: Commit Stage 2**
  - Commit on `feat/banyux-desktop-remote`: `feat(stage2): add TLS-exporter pairing, Secret Service identity store, live permissions, and revocation`

---

### Task 3: LAN & Vendor-Neutral VPN Overlay Discovery, Connection Profiles & Bind Safety (Stage 3)

**Files:**
- Create: `crates/remote-core/src/network.rs`
- Modify: `crates/remote-core/src/{lib.rs, config.rs}`
- Modify: `apps/host-service/src/{main.rs, server.rs}`
- Modify: `apps/desktop-client/src/{client_conn.rs, bin/banyux_remote.rs}`
- Test: `tests/stage3_network_overlay_tests.rs`

**Interfaces:**
- Consumes: `HostConfig`, `RemoteClientSession`, `RemoteError`.
- Produces:
  - `remote_core::network::{InterfaceKind, DiscoveredInterface, classify_interface, discover_network_interfaces, validate_bind_addrs, ConnectionProfile, EndpointAttempt, DialDiagnostics, connect_with_profile}`

- [ ] **Step 1: Write failing Stage 3 VPN overlay classification, `0.0.0.0` bind rejection, and multi-endpoint fallback tests in `tests/stage3_network_overlay_tests.rs`**
  - Test 1 (`classifies_wireguard_tailscale_netbird_cgnat_lan_and_loopback_accurately`): `classify_interface("tailscale0", 100.101.2.3)` -> `VpnOverlay`, `("wg0", 10.8.0.2)` -> `VpnOverlay`, `("nb-main", 100.77.1.9)` -> `VpnOverlay`, `("wlan0", 192.168.1.20)` -> `Lan`, `("lo", 127.0.0.1)` -> `Loopback`.
  - Test 2 (`default_bind_validator_blocks_unspecified_0_0_0_0_and_ipv6_any`): `validate_bind_addrs(&["0.0.0.0:49420".parse()?], false)` and `[::]:49420` return `Err(RemoteError::SafetyViolation(_))`, while `100.64.1.2:49420` and `192.168.1.20:49420` pass.
  - Test 3 (`connection_profile_falls_back_from_unreachable_overlay_to_reachable_endpoint_with_diagnostics`): Given `[127.0.0.1:<closed_port>, 127.0.0.1:<live_host_port>]`, `connect_with_profile` connects to the second endpoint and populates `DialDiagnostics` showing the failed first attempt reason and measured RTT of the succeeded endpoint.

- [ ] **Step 2: Run `cargo test --test stage3_network_overlay_tests` to verify RED failure**
  - Run: `cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage3_network_overlay_tests`
  - Expected: FAIL.

- [ ] **Step 3: Implement `network.rs` (`getifaddrs` + `/sys/class/net` inspection, `validate_bind_addrs`, `connect_with_profile`) and `banyux-remote doctor` / `--bind` CLI**
  - Use `libc::getifaddrs` (RAII `freeifaddrs`) so discovery uses zero external subprocesses (`ip`/`ifconfig` not required).

- [ ] **Step 4: Verify GREEN across Stage 1–3 tests, Clippy, and rustfmt**
  - Run: `cargo fmt --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all && cargo clippy --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage3_network_overlay_tests`
  - Expected: `3 passed; 0 failed`, `0` warnings.

- [ ] **Step 5: Commit Stage 3**
  - Commit on `feat/banyux-desktop-remote`: `feat(stage3): add LAN/VPN overlay interface discovery, connection profiles, and bind safety`

---

### Task 4: Encrypted `64 KiB` Chunked File Transfer with SHA-256, `O_NOFOLLOW` & Overwrite Safety (Stage 4)

**Files:**
- Create: `crates/remote-core/src/transfer.rs`
- Modify: `crates/remote-core/src/{lib.rs, protocol.rs}`
- Modify: `apps/host-service/src/session.rs`
- Modify: `apps/desktop-client/src/{client_conn.rs, bin/banyux_remote.rs}`
- Test: `tests/stage4_file_transfer_tests.rs`

**Interfaces:**
- Consumes: `Channel::FileTransfer`, `PriorityWriterHandle::send_bulk_p2`, `PermissionsMask::{FILE_READ, FILE_WRITE}`, `fs_safe`.
- Produces:
  - `remote_core::transfer::{FILE_CHUNK_SIZE, OverwritePolicy, TransferOffer, TransferProgress, TransferSandbox, ActiveUploadSink, open_verified_download_source}`

- [ ] **Step 1: Write failing Stage 4 upload/download, SHA-256, cancellation, overwrite, and traversal/dotdir tests in `tests/stage4_file_transfer_tests.rs`**
  - Test 1 (`chunked_upload_and_download_verify_sha256_and_enforce_overwrite_policies`): Uploads a `300 KiB` binary payload (5 chunks) over TLS 1.3, verifies SHA-256 match, verifies second upload with `RejectIfExists` fails without clobbering, `RenameUnique` creates `payload (1).bin`, and download retrieves byte-identical data.
  - Test 2 (`mid_transfer_cancel_unlinks_partial_temp_file_and_permission_gate_blocks_unauthorized`): Cancelling after chunk 2 unlinks `.part.*` on host; revoking `FILE_WRITE` rejects upload immediately with `PermissionDenied`.
  - Test 3 (`rejects_path_traversal_symlinks_and_sensitive_dotdirs` — **Review Focus #3**): Upload filenames `../escape.sh`, `/etc/passwd`, `sub/file`, or writing into a symlinked subdir fail with `SafetyViolation`; download requests for `~/.ssh/id_ed25519`, `~/.gnupg/secring`, `~/.config/banyux-desktop-remote/identity.key`, and `~/.local/share/keyrings/login.keyring` fail with `SafetyViolation`.

- [ ] **Step 2: Run `cargo test --test stage4_file_transfer_tests` to verify RED failure**
  - Run: `cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage4_file_transfer_tests`
  - Expected: FAIL.

- [ ] **Step 3: Implement `transfer.rs` (`64 KiB` streaming chunks, running `Sha256`, `.part.<id>` `O_NOFOLLOW` temp files, dotdir blacklist) and wire into `session.rs` + `banyux-remote upload/download`**

- [ ] **Step 4: Verify GREEN across Stage 4 tests, Clippy, and rustfmt**
  - Run: `cargo fmt --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all && cargo clippy --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage4_file_transfer_tests`
  - Expected: `3 passed; 0 failed`, `0` warnings.

- [ ] **Step 5: Commit Stage 4**
  - Commit on `feat/banyux-desktop-remote`: `feat(stage4): implement encrypted 64 KiB chunked file transfer with SHA-256 and O_NOFOLLOW sandbox`

---

### Task 5: Session Probe, X11 MIT-SHM + `XDamage` Capture, Hybrid `DirtyTiles`/`OpenH264` Codecs & Single-Viewer Lease (Stage 5)

**Files:**
- Create: `crates/remote-backends/build.rs`
- Create: `crates/remote-backends/src/{probe.rs, capture.rs, x11_capture.rs, wayland_portal.rs, codec.rs}`
- Modify: `crates/remote-backends/src/lib.rs`
- Modify: `crates/remote-core/src/protocol.rs`
- Modify: `apps/host-service/src/{server.rs, session.rs}`
- Modify: `apps/desktop-client/src/client_conn.rs`
- Test: `tests/stage5_desktop_capture_and_codec_tests.rs`

**Interfaces:**
- Consumes: `Channel::DesktopVideo`, `PriorityWriterHandle::send_video_p1_droppable`, `PermissionsMask::DESKTOP_VIEW`, `RemoteError`.
- Produces:
  - `remote_backends::probe::{DisplayServer, DesktopCapabilities, MonitorGeometry, LockState, probe_desktop_session}`
  - `remote_backends::capture::{CapturedFrame, DamageRect, DesktopCaptureBackend, AdaptiveStreamGovernor, open_capture_backend}`
  - `remote_backends::codec::{CodecKind, EncodedVideoPacket, DecodedRgbaFrame, FrameEncoder, FrameDecoder, create_encoder, create_decoder}`
  - `banyux_remote_host::server::DesktopLeaseManager` (`acquire_or_preempt_same_device(device_id: &str) -> Result<DesktopLeaseGuard, RemoteError>`)

- [ ] **Step 1: Write failing Stage 5 X11 capture, static-idle 0-frame, dual-codec roundtrip, Wayland honest probe, SHM cleanup, and lease preemption tests in `tests/stage5_desktop_capture_and_codec_tests.rs`**
  - Test 1 (`x11_shm_xdamage_captures_initial_frame_emits_none_when_static_and_detects_drawn_rect_with_zero_shm_leak`): Under Xvfb, opens `X11CaptureBackend`, receives initial full frame, verifies immediate second poll on unchanged screen returns `Ok(None)` (`0` bytes encoded!), draws a colored X11 window/rectangle, verifies `XDamage` emits only the damaged bounding box, drops backend, and verifies attached System V SHM segment is removed (`shmctl(IPC_RMID)`).
  - Test 2 (`dirty_tiles_turbojpeg_zstd_and_openh264_roundtrip_encode_decode`): Encodes and decodes synthetic `640x360` desktop frames with both `CodecKind::DirtyTiles` and `CodecKind::OpenH264`, asserting decoded dimensions and pixel fidelity (PSNR / region color match).
  - Test 3 (`wayland_session_env_returns_honest_unsupported_backend_error`): Probing/opening capture with synthetic `XDG_SESSION_TYPE=wayland` (without falling back to fake black frames) returns `Err(RemoteError::UnsupportedBackend(_))` containing an actionable Wayland message.
  - Test 4 (`single_viewer_lease_preempts_same_device_reconnect_and_rejects_second_device` — **Review Focus #4b**): Device A holds Desktop Mode lease; Device B requesting Desktop Mode receives `Err(RemoteError::SessionBusy(_))`; Device A reconnecting preempts its own prior lease and streams immediately.

- [ ] **Step 2: Run `xvfb-run -a cargo test --test stage5_desktop_capture_and_codec_tests` to verify RED failure**
  - Run: `xvfb-run -a cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage5_desktop_capture_and_codec_tests`
  - Expected: FAIL.

- [ ] **Step 3: Implement `build.rs` (`pkg-config` for `x11`, `xext`, `xdamage`, `xfixes`, `xrandr`, `xtst`, `openh264`, `libturbojpeg`, `libzstd`), `probe.rs`, `x11_capture.rs`, `wayland_portal.rs`, `codec.rs`, `AdaptiveStreamGovernor`, and `DesktopLeaseManager`**
  - Immediately call `shmctl(shmid, IPC_RMID, null_mut())` right after `XShmAttach` + `XSync` on Linux so even an unexpected `SIGKILL` of the host process automatically reaps the kernel SHM segment with zero orphan memory!

- [ ] **Step 4: Verify GREEN under Xvfb, Clippy, and rustfmt**
  - Run: `cargo fmt --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all && cargo clippy --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all-targets -- -D warnings && xvfb-run -a cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage5_desktop_capture_and_codec_tests`
  - Expected: `4 passed; 0 failed`, `0` warnings.

- [ ] **Step 5: Commit Stage 5**
  - Commit on `feat/banyux-desktop-remote`: `feat(stage5): implement X11 MIT-SHM/XDamage capture, DirtyTiles & OpenH264 codecs, and single-viewer lease`

---

### Task 6: X11 `XTest` Remote Input, Live Permission & Lock-State Gates, and Stuck-Key Auto-Release (Stage 6)

**Files:**
- Create: `crates/remote-backends/src/x11_input.rs`
- Modify: `crates/remote-backends/src/{lib.rs, probe.rs}`
- Modify: `crates/remote-core/src/protocol.rs`
- Modify: `apps/host-service/src/session.rs`
- Modify: `apps/desktop-client/src/client_conn.rs`
- Test: `tests/stage6_remote_input_tests.rs`

**Interfaces:**
- Consumes: `Channel::{DesktopInput, Clipboard}`, `PermissionsMask::{DESKTOP_VIEW, DESKTOP_INPUT, CLIPBOARD}`, `HostConfig::allow_desktop_when_locked`, `MonitorGeometry`.
- Produces:
  - `remote_core::protocol::{InputEvent, ClipboardPayload}` (`Key { keysym: u32, pressed: bool }`, `Move { x_norm: u16, y_norm: u16, monitor: u8 }`, `Button { button: u8, pressed: bool }`, `Scroll { dx: i16, dy: i16 }`; opt-in UTF-8 `ClipboardPayload` capped at `256 KiB`)
  - `remote_backends::x11_input::{DesktopInputBackend, InputStateTracker, X11InputInjector, open_input_backend}`

- [ ] **Step 1: Write failing Stage 6 X11 pointer/key injection, permission gate, lock-policy gate, and disconnect auto-release tests in `tests/stage6_remote_input_tests.rs`**
  - Test 1 (`x11_xtest_moves_pointer_and_injects_keys_only_when_desktop_input_permitted`): Under Xvfb, sends `InputEvent::Move { x_norm: 32768, y_norm: 32768, monitor: 0 }`, queries `XQueryPointer` on root window to assert pointer moved to screen center `(w/2, h/2)`; toggling off `DESKTOP_INPUT` rejects subsequent input with `PermissionDenied`.
  - Test 2 (`locked_session_policy_blocks_when_disallowed_or_inactive_vt`): Enforces `SessionLocked` when `allow_desktop_when_locked == false && locked == true` or when `LockState::LockedOnSeparateGreeterVt` (`active == false`), while permitting input + DPMS wake when `allow_desktop_when_locked == true && active == true`.
  - Test 3 (`disconnect_automatically_releases_all_depressed_keys_and_buttons` — **Review Focus #5**): Injects `Key { keysym: XK_Shift_L, pressed: true }` and `Button { button: 1, pressed: true }`, drops `X11InputInjector` without sending release events, and queries `XQueryKeymap` / `XQueryPointer` on Xvfb to prove `Shift_L` and Button 1 are both released (`0` stuck keys/buttons).

- [ ] **Step 2: Run `xvfb-run -a cargo test --test stage6_remote_input_tests` to verify RED failure**
  - Run: `xvfb-run -a cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage6_remote_input_tests`
  - Expected: FAIL.

- [ ] **Step 3: Implement `x11_input.rs` (`XTest` motion/button/scroll/keysym injection, `DPMSForceLevel`/`XResetScreenSaver`, `InputStateTracker` RAII release in `Drop`) and opt-in `Channel::Clipboard` (`<= 256 KiB` UTF-8 gated by `PermissionsMask::CLIPBOARD`) in `session.rs` & `client_conn.rs`**

- [ ] **Step 4: Verify GREEN under Xvfb, Clippy, and rustfmt**
  - Run: `cargo fmt --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all && cargo clippy --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all-targets -- -D warnings && xvfb-run -a cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage6_remote_input_tests`
  - Expected: `3 passed; 0 failed`, `0` warnings.

- [ ] **Step 5: Commit Stage 6**
  - Commit on `feat/banyux-desktop-remote`: `feat(stage6): add X11 XTest remote input, live permission/lock gates, and stuck-key auto-release`

---

### Task 7: Native GTK4 Client & Host Manager (`banyux-remote-gtk`) with Stitch UI, `VTE4` Terminal & Desktop Viewer (Stage 7)

**Files:**
- Create: `apps/desktop-client/build.rs`
- Create: `apps/desktop-client/resources/style.css`
- Create: `apps/desktop-client/src/vte_ffi.rs`
- Create: `apps/desktop-client/src/ui/{mod.rs, devices_view.rs, shell_view.rs, desktop_view.rs, transfer_view.rs, settings_view.rs}`
- Create: `apps/desktop-client/src/bin/banyux_remote_gtk.rs`
- Modify: `apps/desktop-client/{Cargo.toml, src/lib.rs}`
- Test: `tests/stage7_gtk_client_tests.rs`

**Interfaces:**
- Consumes: `RemoteClientSession`, `DecodedRgbaFrame`, `InputEvent`, `TransferProgress`, `IpcCommand`/`IpcEvent`, `HostConfig`.
- Produces:
  - `banyux_desktop_client::vte_ffi::VteTerminalWidget` (`new()`, `widget(&self) -> &gtk4::Widget`, `feed_bytes(&self, data: &[u8])`, `connect_user_input`, `connect_grid_resize`, `dimensions() -> (u16, u16)`)
  - `banyux_desktop_client::ui::RemoteAppWindow` (`new_standalone`, `active_idle_timer_count() -> usize`, `render_remote_frame(&self, frame: &DecodedRgbaFrame)`, `feed_shell_output(&self, bytes: &[u8])`)

- [ ] **Step 1: Write failing Stage 7 Xvfb GTK4 lifecycle, `VTE4` terminal feed, `DesktopView` frame texture render, column alignment, and 0-timer tests in `tests/stage7_gtk_client_tests.rs`**
  - Test (`harness = false` GTK main-thread test under Xvfb): Initializes `gtk4`, loads Stitch `style.css` (using `list.` GTK4 CSS node selectors and fixed `CenterBox` badges!), mounts `RemoteAppWindow`, verifies all 5 views (`Devices`, `Shell Only`, `Desktop Mode`, `File Transfer`, `Settings`), feeds ANSI bytes `\x1b[32mBDR_VTE_OK\x1b[0m\r\n` into `VteTerminalWidget`, renders a `640x360` `DecodedRgbaFrame` into `DesktopView`'s `gtk4::Picture`, verifies horizontal column alignment across device rows (`(x_i - x_0).abs() < 0.5`), toggles `.light-theme`, and asserts `active_idle_timer_count() == 0`.

- [ ] **Step 2: Run `xvfb-run -a cargo test --test stage7_gtk_client_tests` to verify RED failure**
  - Run: `xvfb-run -a cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage7_gtk_client_tests`
  - Expected: FAIL.

- [ ] **Step 3: Implement `vte_ffi.rs` (`vte-2.91-gtk4` C FFI), Stitch `style.css`, async Tokio <-> `glib::MainContext` bridge, and all 5 GTK4 views in `banyux-remote-gtk`**
  - Use `list.` CSS selectors and `gtk4::CenterBox` non-expanding icon badges (`set_hexpand(false)`) so device, transfer, and permission rows render razor-straight across both dark and light system GTK themes.

- [ ] **Step 4: Verify GREEN under Xvfb, Clippy, and rustfmt**
  - Run: `cargo fmt --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all && cargo clippy --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all-targets -- -D warnings && xvfb-run -a cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage7_gtk_client_tests`
  - Expected: `exit 0`, `0` warnings.

- [ ] **Step 5: Commit Stage 7**
  - Commit on `feat/banyux-desktop-remote`: `feat(stage7): build native GTK4 Stitch client, VTE4 terminal tab, desktop viewer, and host manager`

---

### Task 8: Arch `PKGBUILD`, Debian `.deb`, Disabled-by-Default `systemd` User Service & BANYUX Ecosystem Integration (Stage 8)

**Files:**
- Create: `packaging/systemd/banyux-remote-host.service`
- Create: `packaging/arch/PKGBUILD`
- Create: `packaging/debian/copyright`
- Create: `apps/desktop-client/resources/org.banyux.DesktopRemote.desktop`
- Create: `apps/desktop-client/resources/icons/hicolor/{scalable/apps/org.banyux.DesktopRemote.svg, 16x16..512x512/apps/org.banyux.DesktopRemote.png}`
- Create: `scripts/{install.sh, uninstall.sh, build-deb.sh}`
- Test: `tests/stage8_packaging_integration_tests.rs`

**Interfaces:**
- Consumes: Release binaries `banyux-remote-host`, `banyux-remote`, `banyux-remote-gtk`.
- Produces:
  - `banyux-desktop-remote_0.1.0_amd64.deb`, `packaging/arch/PKGBUILD`, `/usr/lib/systemd/user/banyux-remote-host.service`, `/usr/share/applications/org.banyux.DesktopRemote.desktop`.

- [ ] **Step 1: Write failing Stage 8 packaging, staging install/uninstall, non-auto-enable audit, and path-leak tests in `tests/stage8_packaging_integration_tests.rs`**
  - Asserts `install.sh --prefix <tmp>/usr` installs all 3 binaries, `systemd/user/banyux-remote-host.service`, `.desktop`, and 8 PNG + SVG hicolor icons, and `uninstall.sh` removes them cleanly.
  - Asserts `build-deb.sh` produces a valid `.deb` whose `postinst` contains **zero** `systemctl enable`, `systemctl start`, `ufw`, `iptables`, or `nft` invocations, and stripped binaries contain **zero** `"/home/"` strings.
  - Asserts `banyux-remote-host.service` has no `User=root`, sets `NoNewPrivileges=yes`, and passes `desktop-file-validate` on `.desktop` (if installed).

- [ ] **Step 2: Run `cargo test --test stage8_packaging_integration_tests` to verify RED failure**
  - Run: `cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage8_packaging_integration_tests`
  - Expected: FAIL.

- [ ] **Step 3: Author `banyux-remote-host.service`, `PKGBUILD`, `.desktop`, SVG/PNG icons, `install.sh`, `uninstall.sh`, and path-remapped `build-deb.sh`**

- [ ] **Step 4: Build `--release` binaries + `.deb` and verify GREEN**
  - Run: `bash /home/mukti/Projects/SO/banyux-desktop-remote/scripts/build-deb.sh && cargo clippy --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage8_packaging_integration_tests`
  - Expected: `exit 0`, `0` warnings.

- [ ] **Step 5: Commit Stage 8**
  - Commit on `feat/banyux-desktop-remote`: `feat(stage8): add Arch PKGBUILD, Debian packaging, systemd user unit, and desktop integration`

---

### Task 9: Real Celeron N4020 Performance Benchmarks, Adversarial Security Audit & Full Documentation (Stage 9)

**Files:**
- Create: `tests/stage9_benchmark_and_security_audit_tests.rs`
- Create: `README.md`, `SECURITY.md`, `CONTRIBUTING.md`
- Create: `docs/{architecture.md, protocol.md, security.md, network-model.md, pairing.md, desktop-backends.md, resource-budget.md, roadmap.md}`
- Create: `docs/superpowers/reports/2026-12-07-banyux-desktop-remote-audit-report.md`

**Interfaces:**
- Consumes: Complete workspace (`crates/*`, `apps/*`, `packaging/*`, `scripts/*`).
- Produces: Verified benchmark & security audit report with real Intel Celeron N4020 measurements and complete user/developer documentation.

- [ ] **Step 1: Write `tests/stage9_benchmark_and_security_audit_tests.rs`**
  - Static source audit enforcing `0` `.unwrap()` and `0` `.expect()` across `crates/**/src/**/*.rs` and `apps/**/src/**/*.rs`.
  - Real runtime measurement harness spawning `--release` `banyux-remote-host` and `banyux-remote` (under Xvfb for Desktop Mode) to measure and print `/proc/<pid>/status` `VmRSS` / `VmHWM`, `/proc/<pid>/stat` CPU ticks, TLS handshake + `Ping` RTT latency, `Shell Only` RSS (verifying `0` SHM segments attached), `Desktop Mode` static vs active RSS & FPS, and post-disconnect RSS/FD/SHM cleanup, plus verifying all required `docs/*.md`, `README.md`, `SECURITY.md`, and `CONTRIBUTING.md` exist and are non-empty.

- [ ] **Step 2: Run `tests/stage9_benchmark_and_security_audit_tests.rs` before authoring docs to verify RED failure**
  - Run: `xvfb-run -a cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --test stage9_benchmark_and_security_audit_tests -- --nocapture`
  - Expected: FAIL on missing docs / audit report.

- [ ] **Step 3: Author `README.md`, `SECURITY.md`, `CONTRIBUTING.md`, all 8 `docs/*.md` guides, and record the real measured Celeron N4020 benchmark numbers into `docs/resource-budget.md` and `docs/superpowers/reports/2026-12-07-banyux-desktop-remote-audit-report.md`**

- [ ] **Step 4: Run complete workspace verification suite sequentially (fmt, clippy, Stages 1–9 tests)**
  - Run: `cargo fmt --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all -- --check && cargo clippy --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml --all-targets -- -D warnings && xvfb-run -a cargo test --manifest-path /home/mukti/Projects/SO/banyux-desktop-remote/Cargo.toml -- --test-threads=1`
  - Expected: `100%` pass across all 9 stage test suites, `0` Clippy warnings, clean working tree.

- [ ] **Step 5: Commit Stage 9**
  - Commit on `feat/banyux-desktop-remote`: `docs(stage9): record Celeron N4020 benchmarks, security audit, and complete documentation`
