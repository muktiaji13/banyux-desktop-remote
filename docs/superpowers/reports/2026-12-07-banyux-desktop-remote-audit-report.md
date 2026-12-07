# BANYUX Desktop Remote (`v0.1.0`) — Empirical Benchmark, QA & Security Audit Report

**Date:** 2026-12-08  
**Application ID:** `org.banyux.DesktopRemote`  
**License:** `GPL-3.0-or-later` (`Copyright (C) 2026 Mukutist`)  
**Target Branch:** `feat/banyux-desktop-remote`  
**Audit Hardware:** Intel Celeron N4020 (2C/2T) · `7.57 GiB` RAM (`0` Swap) · Arch Linux `x86_64` (`Linux 7.3.6`)

---

## 1. Executive Summary

Stages 1 through 9 of **BANYUX Desktop Remote** were implemented from zero using strict `RED -> GREEN -> REFACTOR` Test-Driven Development across 4 modular Rust crates (`remote-core`, `remote-backends`, `banyux-remote-host`, `banyux-desktop-client`). All 9 automated stage test suites, static panic-freedom verification, visual Xvfb UI QA, Debian `.deb` + Arch `PKGBUILD` packaging checks, and live `--release` Celeron N4020 benchmarks passed cleanly.

---

## 2. Static Code Quality & Panic-Freedom Audit

| Check | Scope | Result |
| :--- | :--- | :--- |
| `.unwrap()` count | `crates/**/src/**/*.rs` + `apps/**/src/**/*.rs` (`24` production `.rs` files) | **`0`** |
| `.expect()` count | `crates/**/src/**/*.rs` + `apps/**/src/**/*.rs` (`24` production `.rs` files) | **`0`** |
| `cargo clippy --all-features --all-targets -- -D warnings` | Entire workspace (including `gtk-ui` + C FFI shims + all 9 test targets) | **`0` warnings** |
| Developer `/home/` path strings in stripped release binaries | `banyux-remote-host`, `banyux-remote`, `banyux-remote-gtk` | **`0` matches** (`--remap-path-prefix` + `-ffile-prefix-map`) |
| Idle background polling timers in `banyux-remote-gtk` | `RemoteAppWindow::active_idle_timer_count()` | **`0` timers** (lazy `OnceLock` runtime + event-driven channels) |
| GTK4 Stitch device row horizontal alignment | `device_row_column_x_offsets()` + Xvfb PNG visual QA | **`0.0 px` drift** (`list.` CSS node + fixed `40x40` `gtk4::CenterBox`) |

---

## 3. Security Controls Verification Matrix

| Security Control | Automated Verification Test | Status |
| :--- | :--- | :--- |
| Refuse execution as `root` (`geteuid() == 0`) | `stage1_shell_lan_tests::root_euid_is_rejected` | Verified |
| Pre-allocation `2 MiB` frame header DoS cap | `stage1_shell_lan_tests::oversized_frame_header_over_2mib_is_rejected_without_allocation` | Verified |
| Mutual TLS 1.3 Ed25519 SPKI SHA-256 pinning | `stage1_shell_lan_tests::untrusted_client_cert_and_wrong_host_pin_fail_in_tls_handshake` | Verified |
| `RFC 8446` TLS 1.3 Exporter HMAC pairing binding (anti-MITM) | `stage2_pairing_and_security_tests::mitm_relayed_pairing_proof_across_different_tls_exporter_is_rejected` | Verified |
| Pairing rate limit (`5/60s`), ticket burn & `0600` `security.log` | `stage2_pairing_and_security_tests::expired_code_and_sixth_brute_force_attempt_are_rejected_and_logged` | Verified |
| Keyring + `0600` `O_NOFOLLOW` key permission rejection | `stage2_pairing_and_security_tests::identity_file_fallback_rejects_group_or_world_readable_key` | Verified |
| Live session revocation `< 250 ms` + PTY process-group reap | `stage2_pairing_and_security_tests::live_revocation_aborts_active_shell_under_250ms_and_blocks_reconnect` | Verified |
| Default refusal of wildcard `0.0.0.0` / `::` binds | `stage3_network_overlay_tests::default_bind_validator_blocks_unspecified_0_0_0_0_and_ipv6_any` | Verified |
| `openat(O_NOFOLLOW)` traversal, dotdir guard & `.part` cleanup | `stage4_file_transfer_tests::{rejects_path_traversal_symlinks_and_sensitive_dotdirs, mid_transfer_cancel_unlinks_partial_temp_file}` | Verified |
| Single-viewer Desktop Mode lease + same-device preemption | `stage5_desktop_capture_and_codec_tests::single_viewer_lease_preempts_same_device_reconnect_and_rejects_second_device` | Verified |
| Wayland honest `UnsupportedBackend` (no fake black screen) | `stage5_desktop_capture_and_codec_tests::wayland_session_env_returns_honest_unsupported_backend_error` | Verified |
| Lock-state VT gate & RAII stuck-key/button release on drop | `stage6_remote_input_tests::{locked_session_policy_blocks_when_disallowed_or_inactive_vt, disconnect_automatically_releases_all_depressed_keys_and_buttons}` | Verified |
| Disabled-by-default `systemd --user` (`NoNewPrivileges=yes`, no firewall mutation) | `stage8_packaging_integration_tests::{systemd_unit_pkgbuild_and_desktop_entry_enforce_security_and_non_root_policies, install_and_uninstall_scripts_stage_all_assets_without_auto_enabling_services}` | Verified |

---

## 4. Empirical Intel Celeron N4020 Benchmark Results (`--release`, Stripped)

- **Binary Sizes**: `banyux-remote-host = 3,634 KiB` · `banyux-remote = 3,239 KiB` · `banyux-remote-gtk = 3,974 KiB`
- **Loopback mTLS 1.3 Handshake**: `79.58 ms` · **Encrypted `Ping` RTT**: `3.769 ms`
- **Idle Host**: `8.29 MiB` RSS · `0.00%` CPU · `13` FDs · `0` SYSV SHM segments
- **Active Shell Only**: `8.62 MiB` RSS · `16` FDs · `0` SYSV SHM segments
- **Desktop Mode (`1280x720` Static, `DirtyTiles`)**: `16.81 MiB` RSS · `0.00%` CPU · `1` SYSV SHM segment
- **Desktop Mode (`1280x720` Motion, `DirtyTiles`)**: `20.37 MiB` RSS · `7.40%` CPU
- **Desktop Mode (`1280x720` Stream, `OpenH264`)**: `34.14 MiB` RSS (`34.14 MiB` HWM)
- **Post-Disconnect Teardown**: `13` FDs (`0` FD leak) · `0` SYSV SHM segments (`0` SHM leak)
