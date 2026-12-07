# Network & VPN Overlay Model

BANYUX Desktop Remote operates without mandatory BANYUX cloud servers, central signaling brokers, or UPnP router mutation.

---

## Single-Port Transport & Safe Bind Policy

- **Default Port**: TCP `49420` (configurable in `~/.config/banyux-desktop-remote/config.toml`).
- **Narrow Interface Binding by Default**: `validate_bind_addrs` refuses wildcard binds (`0.0.0.0` or `::`) when `allow_all_interfaces == false`. Users bind explicitly to their VPN overlay IP (such as `100.x.y.z:49420`), private LAN IP (`192.168.x.y:49420`), or loopback (`127.0.0.1:49420`).

---

## Vendor-Neutral Interface Classification (`getifaddrs`)

`crates/remote-core/src/network.rs` inspects active kernel network interfaces directly via `libc::getifaddrs` (zero subprocess spawning) and classifies endpoints in priority order:

1. **`VpnOverlay`**:
   - Interface prefixes `tailscale*`, `wg*`, `tun*`, `tap*`, `zt*`, `nb*`, `wt*`, `nebula*`.
   - `RFC 6598` CGNAT overlay range `100.64.0.0/10` (used by Tailscale, Headscale, and NetBird) and IPv6 ULA `fd7a:115c:a1e0::/48`.
2. **`Lan`**:
   - `RFC 1918` private IPv4 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) and IPv6 link-local/ULA on physical Ethernet/Wi-Fi adapters (`eth*`, `en*`, `wl*`).
3. **`Loopback`**:
   - `127.0.0.0/8` and `::1`.
4. **`PublicOrOther`**:
   - Non-private routable addresses (never auto-selected unless explicitly bound by the user).

Note: Layer-3 VPN encryption (WireGuard/Tailscale) complements, and **never replaces**, BANYUX Desktop Remote's application-layer mutual TLS 1.3 and Ed25519 SPKI pinning. Even on a shared VPN tailnet or university Wi-Fi, unpinned peers cannot authenticate.

---

## Multi-Endpoint Fallback & Diagnostics (`banyux-remote doctor`)

`ConnectionProfile` stores ordered endpoints (typically `[overlay_addr, lan_addr]`) alongside the pinned `host_spki_sha256`. `RemoteClientSession::connect_profile` dials endpoints sequentially with bounded per-attempt timeouts and records structured `DialDiagnostics` (`elapsed_ms`, `succeeded`, `error`) for clear troubleshooting without exposing internal stack traces.
