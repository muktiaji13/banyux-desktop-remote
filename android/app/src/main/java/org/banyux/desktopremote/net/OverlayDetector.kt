// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.net

import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import java.net.Inet4Address
import java.net.NetworkInterface

data class TunnelStatus(
    val hasWifi: Boolean,
    val hasVpnTransport: Boolean,
    val overlayIp: String?,
    val installedVpnPackage: String?,
    val installedVpnLabel: String?
) {
    val isOverlayActive: Boolean
        get() = hasVpnTransport || overlayIp != null
}

object OverlayDetector {

    private val KNOWN_VPN_APPS = listOf(
        "com.tailscale.ipn" to "Tailscale",
        "io.netbird.client" to "NetBird",
        "com.wireguard.android" to "WireGuard"
    )

    /**
     * Detects Tailscale/NetBird CGNAT IPv4 (`100.64.0.0/10`), Tailscale ULA IPv6 (`fd7a:115c:a1e0::/48`),
     * and MagicDNS `.ts.net` hostnames.
     */
    fun isOverlayIp(endpointOrHost: String): Boolean {
        val host = extractHostPart(endpointOrHost).lowercase()
        if (host.isEmpty()) return false
        if (host.startsWith("fd7a:115c:a1e0:") || host.endsWith(".ts.net")) {
            return true
        }
        val parts = host.split('.')
        if (parts.size == 4) {
            val o0 = parts[0].toIntOrNull() ?: return false
            val o1 = parts[1].toIntOrNull() ?: return false
            val o2 = parts[2].toIntOrNull() ?: return false
            val o3 = parts[3].toIntOrNull() ?: return false
            if (o0 !in 0..255 || o1 !in 0..255 || o2 !in 0..255 || o3 !in 0..255) {
                return false
            }
            // RFC 6598 CGNAT block 100.64.0.0/10 used by Tailscale & NetBird
            if (o0 == 100 && o1 in 64..127) {
                return true
            }
        }
        return false
    }

    /**
     * Dynamically orders `[lan_endpoint, overlay_endpoint]` vs `[overlay_endpoint, lan_endpoint]`:
     * - On Wi-Fi: tries non-overlay LAN endpoints first (`1200 ms` timeout) for `<50 ms` direct LAN speed,
     *   falling back automatically to Tailscale/overlay if on a different Wi-Fi (campus/cafe).
     * - On Cellular (no Wi-Fi): dials overlay (`100.64.0.0/10`) directly without waiting on unreachable RFC1918 LAN IPs.
     */
    fun orderEndpointsForCurrentNetwork(
        endpoints: List<String>,
        hasWifi: Boolean,
        hasVpn: Boolean
    ): List<String> {
        val unique = mutableListOf<String>()
        for (raw in endpoints) {
            val t = raw.trim()
            if (t.isNotEmpty() && !unique.contains(t)) {
                unique.add(t)
            }
        }
        if (unique.size <= 1) return unique

        val (overlayEps, lanEps) = unique.partition { isOverlayIp(it) }
        return if (hasWifi) {
            lanEps + overlayEps
        } else if (hasVpn) {
            overlayEps + lanEps
        } else {
            lanEps + overlayEps
        }
    }

    fun detectActiveTunnel(context: Context): TunnelStatus {
        val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        var hasWifi = false
        var hasVpn = false

        @Suppress("DEPRECATION")
        val allNets = cm?.allNetworks.orEmpty()
        for (net in allNets) {
            val caps = cm?.getNetworkCapabilities(net) ?: continue
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) {
                hasWifi = true
            }
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) {
                hasVpn = true
            }
        }

        var foundOverlayIp: String? = null
        runCatching {
            val ifaces = NetworkInterface.getNetworkInterfaces()
            while (ifaces != null && ifaces.hasMoreElements()) {
                val nif = ifaces.nextElement()
                if (!nif.isUp || nif.isLoopback) continue
                val addrs = nif.inetAddresses
                while (addrs.hasMoreElements()) {
                    val addr = addrs.nextElement()
                    val ip = addr.hostAddress?.substringBefore('%').orEmpty()
                    if (addr is Inet4Address && isOverlayIp(ip)) {
                        foundOverlayIp = ip
                        break
                    } else if (nif.name.startsWith("tun") || nif.name.startsWith("wg") || nif.name.startsWith("tailscale")) {
                        if (foundOverlayIp == null && ip.isNotEmpty() && !addr.isLinkLocalAddress) {
                            foundOverlayIp = ip
                        }
                    }
                }
            }
        }

        val pm = context.packageManager
        var vpnPkg: String? = null
        var vpnLabel: String? = null
        for ((pkg, label) in KNOWN_VPN_APPS) {
            if (pm.getLaunchIntentForPackage(pkg) != null) {
                vpnPkg = pkg
                vpnLabel = label
                break
            }
        }

        return TunnelStatus(
            hasWifi = hasWifi,
            hasVpnTransport = hasVpn,
            overlayIp = foundOverlayIp,
            installedVpnPackage = vpnPkg,
            installedVpnLabel = vpnLabel
        )
    }

    fun buildOpenVpnAppIntent(context: Context): Intent? {
        val pm = context.packageManager
        for ((pkg, _) in KNOWN_VPN_APPS) {
            val launch = pm.getLaunchIntentForPackage(pkg)
            if (launch != null) {
                launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                return launch
            }
        }
        return null
    }

    private fun extractHostPart(raw: String): String {
        val trimmed = raw.trim()
        if (trimmed.startsWith("[")) {
            val endBracket = trimmed.indexOf(']')
            if (endBracket > 1) {
                return trimmed.substring(1, endBracket)
            }
        }
        val firstColon = trimmed.indexOf(':')
        val lastColon = trimmed.lastIndexOf(':')
        // Unbracketed IPv6 has multiple colons; host:port has a single colon
        return if (firstColon > 0 && firstColon == lastColon) {
            trimmed.substring(0, firstColon)
        } else {
            trimmed
        }
    }
}
