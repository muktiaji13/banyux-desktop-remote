# Security Model & Threat Mitigations

BANYUX Desktop Remote is engineered for direct peer-to-peer remote access across local networks and private VPN overlays without trusting third-party relay servers or public Certificate Authorities.

---

## Threat Matrix & Implemented Defenses

| Threat Scenario | Defense Mechanism | Source Module |
| :--- | :--- | :--- |
| **Network Eavesdropping or Active MITM during Pairing** | Pairing proof computes `HMAC-SHA256(code, "BDR-PAIR-PROOF-v1" \|\| tls13_exporter \|\| host_spki \|\| client_spki)` using `RFC 8446` TLS 1.3 Keying Material Exporter (`"EXPORTER-banyux-pair-v1"`). An active MITM terminates two distinct TLS sessions with different exporter secrets, causing constant-time `subtle::ConstantTimeEq` verification to fail immediately. | `crates/remote-core/src/pairing.rs` |
| **Pairing Code Brute-Force** | 8-character ambiguous-free Crockford alphabet (`32^8 = 1.1 × 10^12` combinations), `180s` TTL, per-IP token bucket (`5 attempts / 60s`), automatic ticket invalidation after 5 failed guesses, and mandatory local owner approval. | `crates/remote-core/src/pairing.rs` |
| **Unauthorized Session Reconnect / Stolen Network IP** | `ALPN = "banyux-remote/1"` verifies the client's Ed25519 X.509 self-signature and checks membership of its SPKI SHA-256 hash inside `TrustedPeerSet` before sending `SessionReady`. | `crates/remote-core/src/transport.rs` |
| **Compromised Paired Device / Live Abuse** | Host owner can strip individual `PermissionsMask` bits or revoke trust via CLI (`banyux-remote-host revoke`) or GTK4 UI (`host.sock`). Live sessions receive `ControlMessage::Revoked` or `PermissionsUpdated` via biased `tokio::select!` and terminate PTYs/streams/keys in `< 250 ms`. | `apps/host-service/src/session.rs` |
| **Path Traversal, Symlink Escape, or Credential Theft via File Transfer** | Filenames and relative paths reject `..`, root prefixes, NULs, and sensitive dotdirs (`.ssh`, `.gnupg`, `.pki`, keyrings, `banyux-desktop-remote`). Every directory hop uses `openat(fd, seg, O_RDONLY \| O_DIRECTORY \| O_NOFOLLOW)` and files are committed atomically via `SYS_renameat2(..., RENAME_NOREPLACE)`. | `crates/remote-core/src/transfer.rs` |
| **Local Multi-User Privilege Escalation** | Processes refuse `geteuid() == 0`. Local Unix IPC socket `$XDG_RUNTIME_DIR/banyux-remote/host.sock` enforces `0700` parent directory, `0600` socket mode, and kernel `SO_PEERCRED` (`cred.uid() == geteuid()`). Private keys prefer `libsecret` (`secret-tool`) and reject fallback files if group/world permissions (`mode & 0o077 != 0`) are present. | `apps/host-service/src/ipc.rs`, `crates/remote-core/src/identity.rs` |
| **Pre-Auth Memory Exhaustion (Oversized Frame Header)** | `read_frame` validates `payload_len <= 2 MiB` on the 8-byte header before allocating `Vec<u8>`. | `crates/remote-core/src/protocol.rs` |

---

## Security Audit Logging

Security-relevant events (`tls_handshake_failed`, `session_auth_rejected`, `pair_rate_limited`, `pair_invalid_proof`, `pair_approved`, `pair_rejected_by_owner`, `session_connected`, `device_revoked`) are appended to `~/.config/banyux-desktop-remote/logs/security.log` created with `0600` permissions (`O_NOFOLLOW`) and control-character sanitization (`sanitize_text`) to prevent terminal log-injection attacks. Pairing codes, private keys, and clipboard contents are never written to logs.
