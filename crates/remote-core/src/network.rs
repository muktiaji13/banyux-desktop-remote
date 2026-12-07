// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::ptr;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceKind {
    VpnOverlay,
    Lan,
    Loopback,
}

impl InterfaceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::VpnOverlay => "VPN Overlay",
            Self::Lan => "LAN",
            Self::Loopback => "Loopback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredInterface {
    pub name: String,
    pub kind: InterfaceKind,
    pub addrs: Vec<IpAddr>,
}

#[derive(Debug, Clone)]
pub struct ConnectionProfile {
    pub device_id: String,
    pub host_spki_sha256: String,
    pub endpoints: Vec<SocketAddr>,
    pub per_attempt_timeout: Duration,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointAttempt {
    pub endpoint: SocketAddr,
    pub succeeded: bool,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DialDiagnostics {
    pub connected_endpoint: Option<SocketAddr>,
    pub attempts: Vec<EndpointAttempt>,
}

pub fn is_cgnat_or_tailscale_ip(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            // RFC 6598 100.64.0.0/10 used by Tailscale, Headscale, NetBird, and CGNAT overlays
            oct[0] == 100 && (oct[1] & 0xC0) == 64
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            // Tailscale ULA prefix fd7a:115c:a1e0::/48
            seg[0] == 0xfd7a && seg[1] == 0x115c && seg[2] == 0xa1e0
        }
    }
}

pub fn classify_interface(name: &str, addr: IpAddr) -> InterfaceKind {
    if addr.is_loopback() || name == "lo" {
        return InterfaceKind::Loopback;
    }
    let lc = name.to_ascii_lowercase();
    let vpn_prefixes = [
        "tailscale",
        "wg",
        "wt",
        "nb-",
        "nb0",
        "netbird",
        "zt",
        "zerotier",
        "nebula",
        "tun",
        "tap",
        "utun",
    ];
    if vpn_prefixes.iter().any(|p| lc.starts_with(p)) || is_cgnat_or_tailscale_ip(addr) {
        return InterfaceKind::VpnOverlay;
    }
    InterfaceKind::Lan
}

pub fn validate_bind_addrs(
    addrs: &[SocketAddr],
    allow_all_interfaces: bool,
) -> Result<(), RemoteError> {
    if addrs.is_empty() {
        return Err(RemoteError::Config(
            "At least one bind address is required".to_string(),
        ));
    }
    if !allow_all_interfaces {
        for addr in addrs {
            if addr.ip().is_unspecified() {
                return Err(RemoteError::SafetyViolation(format!(
                    "Refusing to bind unspecified wildcard address '{addr}' by default. Choose a specific LAN or VPN overlay interface, or set allow_all_interfaces = true explicitly."
                )));
            }
        }
    }
    Ok(())
}

struct IfAddrsGuard(*mut libc::ifaddrs);

impl Drop for IfAddrsGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                libc::freeifaddrs(self.0);
            }
        }
    }
}

pub fn discover_network_interfaces() -> Result<Vec<DiscoveredInterface>, RemoteError> {
    let mut raw_head: *mut libc::ifaddrs = ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut raw_head) } != 0 {
        return Err(RemoteError::Io(format!(
            "getifaddrs failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let _guard = IfAddrsGuard(raw_head);

    let mut grouped: BTreeMap<String, Vec<IpAddr>> = BTreeMap::new();
    let mut cur = raw_head;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;

        if ifa.ifa_name.is_null() || ifa.ifa_addr.is_null() {
            continue;
        }
        if (ifa.ifa_flags as libc::c_int & libc::IFF_UP) == 0 {
            continue;
        }

        let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
            .to_string_lossy()
            .into_owned();
        let family = unsafe { (*ifa.ifa_addr).sa_family } as libc::c_int;

        let ip_opt = if family == libc::AF_INET {
            let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
            let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            Some(IpAddr::V4(ip))
        } else if family == libc::AF_INET6 {
            let sin6 = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
            let ip = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
            // Skip IPv6 link-local fe80::/10 addresses requiring scope_id
            if (ip.segments()[0] & 0xffc0) == 0xfe80 {
                None
            } else {
                Some(IpAddr::V6(ip))
            }
        } else {
            None
        };

        if let Some(ip) = ip_opt {
            let list = grouped.entry(name).or_default();
            if !list.contains(&ip) {
                list.push(ip);
            }
        }
    }

    let mut out: Vec<DiscoveredInterface> = grouped
        .into_iter()
        .filter_map(|(name, addrs)| {
            let first = *addrs.first()?;
            let kind = if addrs
                .iter()
                .any(|a| classify_interface(&name, *a) == InterfaceKind::VpnOverlay)
            {
                InterfaceKind::VpnOverlay
            } else {
                classify_interface(&name, first)
            };
            Some(DiscoveredInterface { name, kind, addrs })
        })
        .collect();

    out.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}
