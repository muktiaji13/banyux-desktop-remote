# Security Policy (`BANYUX Desktop Remote`)

## Security Design Invariants

BANYUX Desktop Remote treats remote terminal execution, screen streaming, input injection, and file transfer as high-trust operations. Every build enforces the following non-negotiable security controls:

1. **Non-Root Execution Enforcement**: All binaries (`banyux-remote-host`, `banyux-remote`, `banyux-remote-gtk`) inspect `geteuid()` at startup and before network binds/connections, refusing execution immediately if `geteuid() == 0`. No root daemon, `setuid` helper, or stored `sudo` password exists anywhere in the project.
2. **Disabled by Default & Narrow Network Binding**: Installation scripts, `.deb` packages, and Arch `PKGBUILD` recipes never enable or start `banyux-remote-host.service` and never modify firewall rules (`ufw`, `iptables`, `nftables`). By default, `validate_bind_addrs` rejects wildcard binds (`0.0.0.0` / `::`) unless `allow_all_interfaces = true` is explicitly configured.
3. **Mutual TLS 1.3 with Ed25519 SPKI SHA-256 Pinning**: Every session uses TLS 1.3 (`rustls` + `ring`) with mutual certificate verification against exact pinned `SubjectPublicKeyInfo` SHA-256 fingerprints. Untrusted or revoked peers are rejected before any application channel opens.
4. **MITM-Resistant TLS Exporter Pairing**: Single-use `180s` pairing codes (`XXXX-XXXX`) never cross the wire in cleartext. Proofs bind the code via `HMAC-SHA256` to `RFC 8446` TLS 1.3 Keying Material Exporter (`"EXPORTER-banyux-pair-v1"`) and both peers' SPKI hashes, combined with a 6-character SAS verification code, per-IP rate limiting (`5 attempts / 60s`), ticket burn after 5 failures, and mandatory host-owner approval.
5. **Granular Live Permissions & Instant Revocation**: Each paired device carries an explicit bitmask (`SHELL`, `DESKTOP_VIEW`, `DESKTOP_INPUT`, `FILE_READ`, `FILE_WRITE`, `CLIPBOARD`). Revoking a device or removing a permission bit immediately terminates active PTYs, drops active capture/lease workers, releases depressed X11 keys/buttons, and aborts active file uploads in `< 250 ms`.
6. **Symlink-Proof `O_NOFOLLOW` File Transfer Sandbox**: All uploads and downloads traverse directory components step-by-step using `openat(..., O_RDONLY | O_DIRECTORY | O_NOFOLLOW)`, block sensitive dotdirs (`.ssh`, `.gnupg`, `.pki`, keyrings, `banyux-desktop-remote`), cap frame headers strictly at `2 MiB` before allocation, and verify end-to-end SHA-256 digests before atomic `renameat2(..., RENAME_NOREPLACE)` finalization.

## Supported Versions

| Version | Supported | Notes |
| :--- | :--- | :--- |
| `0.1.x` | Yes | Initial BANYUX OS & Arch Linux release (`BDR-Proto v1`) |

## Reporting a Vulnerability

Please report suspected security vulnerabilities privately to **Mukutist** at `banyux-dev@mukutist.my.id` with:

- Affected component (`remote-core`, `remote-backends`, `banyux-remote-host`, `banyux-remote`, or `banyux-remote-gtk`) and commit hash.
- Minimal reproduction steps or proof-of-concept test case.
- Impact assessment (authentication, privilege boundary, filesystem confinement, or denial-of-service).

Please allow coordinated remediation before public disclosure. Security fixes are accompanied by regression tests in `tests/stage*_tests.rs`.
