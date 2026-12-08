// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.app.AlertDialog
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.banyux.desktopremote.bridge.NativeBridge
import org.banyux.desktopremote.net.OverlayDetector
import org.banyux.desktopremote.service.RemoteSessionService
import org.banyux.desktopremote.store.SavedHostProfile
import org.json.JSONObject

class DevicesFragment(private val activity: MainActivity) {

    val rootView: ScrollView = ScrollView(activity).apply {
        setBackgroundColor(StitchTheme.BG_CANVAS)
    }

    private val contentCol = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        val pad = StitchTheme.dp(activity, 14)
        setPadding(pad, pad, pad, pad)
    }

    private val networkStatusText = StitchTheme.bodyText(activity, "")
    private val vpnActionRow = LinearLayout(activity).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
    }
    private val activeSessionCard = StitchTheme.cardContainer(activity)
    private val activeSessionTitle = StitchTheme.titleText(activity, "", 14.5f)
    private val hostsListContainer = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
    }

    private val primaryEndpointInput = StitchTheme.inputField(
        activity,
        "IP Utama (cth: 100.101.2.3:49420 atau 192.168.1.20:49420)",
        mono = true
    )
    private val secondaryEndpointInput = StitchTheme.inputField(
        activity,
        "IP Cadangan Opsional (cth: 192.168.1.20:49420)",
        mono = true
    )
    private val pairCodeInput = StitchTheme.inputField(
        activity,
        "Kode Pairing 1x Pakai (XXXX-XXXX)",
        mono = true
    )
    private val pairStatusText = StitchTheme.bodyText(activity, "")

    init {
        rootView.addView(contentCol)
        buildLayout()
    }

    private fun buildLayout() {
        val sp8 = StitchTheme.dp(activity, 8)
        val sp12 = StitchTheme.dp(activity, 12)

        contentCol.addView(StitchTheme.titleText(activity, "BANYUX Desktop Remote", 20f))
        contentCol.addView(
            StitchTheme.bodyText(
                activity,
                "Kontrol terminal & desktop Linux via Wi-Fi LAN atau Tailscale VPN"
            ).apply { setPadding(0, StitchTheme.dp(activity, 2), 0, sp12) }
        )

        // 1. Live Network & Tailscale Companion Card (Option A)
        val netCard = StitchTheme.cardContainer(activity).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = sp12 }
        }
        netCard.addView(StitchTheme.titleText(activity, "Status Jaringan & Tailscale VPN", 14.5f))
        netCard.addView(networkStatusText.apply { setPadding(0, sp8, 0, sp8) })
        netCard.addView(vpnActionRow)
        contentCol.addView(netCard)

        // 2. Active Session Banner Card (visible only when connected)
        activeSessionCard.apply {
            visibility = View.GONE
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = sp12 }
        }
        val disconnectBtn = StitchTheme.actionButton(
            activity,
            "Disconnect Sesi",
            bgColor = StitchTheme.DANGER_RED,
            compact = true
        ).apply {
            setOnClickListener { activity.disconnectCurrentSession() }
        }
        activeSessionCard.addView(activeSessionTitle)
        activeSessionCard.addView(
            LinearLayout(activity).apply {
                orientation = LinearLayout.HORIZONTAL
                setPadding(0, sp8, 0, 0)
                addView(disconnectBtn)
            }
        )
        contentCol.addView(activeSessionCard)

        // 3. Saved Paired Laptops Section
        contentCol.addView(
            StitchTheme.titleText(activity, "Laptop Tersimpan (Auto-mTLS)", 15.5f).apply {
                setPadding(0, 0, 0, sp8)
            }
        )
        contentCol.addView(hostsListContainer)

        // 4. One-Time Pairing Card
        val pairCard = StitchTheme.cardContainer(activity).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { topMargin = sp8 }
        }
        pairCard.addView(StitchTheme.titleText(activity, "Pair Laptop Baru (Cukup 1x)", 15f))
        pairCard.addView(
            StitchTheme.bodyText(
                activity,
                "Jalankan `banyux-remote-host serve --pair-shell` di laptop, lalu masukkan IP & kode pairing:"
            ).apply { setPadding(0, StitchTheme.dp(activity, 4), 0, sp8) }
        )
        pairCard.addView(primaryEndpointInput)
        pairCard.addView(
            secondaryEndpointInput.apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { topMargin = sp8 }
            }
        )
        pairCard.addView(
            pairCodeInput.apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { topMargin = sp8 }
            }
        )

        val pairBtn = StitchTheme.actionButton(activity, "Mulai Pairing & Verifikasi SAS").apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { topMargin = sp12 }
            setOnClickListener { startPairingFlow() }
        }
        pairCard.addView(pairBtn)
        pairCard.addView(pairStatusText.apply { setPadding(0, sp8, 0, 0) })
        contentCol.addView(pairCard)
    }

    fun refresh() {
        val tunnel = OverlayDetector.detectActiveTunnel(activity)
        val wifiLabel = if (tunnel.hasWifi) "Wi-Fi LAN Aktif" else "Data Seluler / Non-Wi-Fi"
        val vpnLabel = if (tunnel.isOverlayActive) {
            val ipInfo = tunnel.overlayIp?.let { " ($it)" }.orEmpty()
            "VPN Overlay Aktif$ipInfo"
        } else {
            "VPN Overlay Nonaktif"
        }
        networkStatusText.text = "$wifiLabel  •  $vpnLabel"
        networkStatusText.setTextColor(
            if (tunnel.isOverlayActive || tunnel.hasWifi) StitchTheme.ACCENT_CYAN else StitchTheme.TEXT_MUTED
        )

        vpnActionRow.removeAllViews()
        val sp8 = StitchTheme.dp(activity, 8)
        val vpnIntent = OverlayDetector.buildOpenVpnAppIntent(activity)
        if (vpnIntent != null) {
            val appName = tunnel.installedVpnLabel ?: "Tailscale"
            val btnLabel = if (tunnel.isOverlayActive) "Kelola $appName" else "Buka $appName"
            val openVpnBtn = StitchTheme.actionButton(
                activity,
                btnLabel,
                bgColor = if (tunnel.isOverlayActive) StitchTheme.BG_ELEVATED else StitchTheme.PRIMARY_BLUE,
                compact = true
            ).apply {
                setOnClickListener { activity.startActivity(vpnIntent) }
            }
            vpnActionRow.addView(openVpnBtn)
        }
        val refreshBtn = StitchTheme.actionButton(
            activity,
            "Refresh",
            bgColor = StitchTheme.BG_ELEVATED,
            compact = true
        ).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { leftMargin = if (vpnIntent != null) sp8 else 0 }
            setOnClickListener { refresh() }
        }
        vpnActionRow.addView(refreshBtn)

        if (RemoteSessionService.activeHandle > 0L) {
            activeSessionTitle.text =
                "Sesi Aktif: ${RemoteSessionService.activeHostName} (${RemoteSessionService.activeEndpoint})"
            activeSessionTitle.setTextColor(StitchTheme.SUCCESS_GREEN)
            activeSessionCard.visibility = View.VISIBLE
        } else {
            activeSessionCard.visibility = View.GONE
        }

        renderSavedHosts()
    }

    private fun renderSavedHosts() {
        hostsListContainer.removeAllViews()
        val hosts = activity.identityStore.listHosts()
        val sp8 = StitchTheme.dp(activity, 8)
        val sp10 = StitchTheme.dp(activity, 10)

        if (hosts.isEmpty()) {
            val emptyCard = StitchTheme.cardContainer(activity).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { bottomMargin = sp10 }
            }
            emptyCard.addView(
                StitchTheme.bodyText(
                    activity,
                    "Belum ada laptop yang di-pair. Lakukan pairing 1x di bawah atau Import Backup (.bdrkey) di tab Settings."
                )
            )
            hostsListContainer.addView(emptyCard)
            return
        }

        for (host in hosts) {
            val card = StitchTheme.cardContainer(activity).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { bottomMargin = sp10 }
            }
            val isConnected = RemoteSessionService.activeHandle > 0L &&
                RemoteSessionService.activeHostDeviceId == host.hostDeviceId
            val title = if (isConnected) "${host.hostName}  •  ONLINE" else host.hostName
            card.addView(
                StitchTheme.titleText(activity, title, 15.5f).apply {
                    if (isConnected) setTextColor(StitchTheme.SUCCESS_GREEN)
                }
            )
            card.addView(
                StitchTheme.bodyText(
                    activity,
                    "Endpoints: ${host.effectiveEndpoints().joinToString(" | ")}\nID: ${host.hostDeviceId} • SPKI: ${host.spkiSha256.take(16)}…",
                    sizeSp = 12f,
                    mono = true
                ).apply { setPadding(0, StitchTheme.dp(activity, 4), 0, sp8) }
            )

            val row1 = LinearLayout(activity).apply { orientation = LinearLayout.HORIZONTAL }
            val shellBtn = StitchTheme.actionButton(activity, "Shell", compact = true).apply {
                setOnClickListener { activity.connectAndOpenHost(host, MainActivity.Tab.SHELL) }
            }
            val desktopBtn = StitchTheme.actionButton(activity, "Desktop", compact = true).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { leftMargin = sp8 }
                setOnClickListener { activity.connectAndOpenHost(host, MainActivity.Tab.DESKTOP) }
            }
            val filesBtn = StitchTheme.actionButton(
                activity,
                "Files",
                bgColor = StitchTheme.BG_ELEVATED,
                compact = true
            ).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { leftMargin = sp8 }
                setOnClickListener { activity.connectAndOpenHost(host, MainActivity.Tab.FILES) }
            }
            val editBtn = StitchTheme.actionButton(
                activity,
                "Edit IP",
                bgColor = StitchTheme.BG_ELEVATED,
                compact = true
            ).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { leftMargin = sp8 }
                setOnClickListener { showEditEndpointsDialog(host) }
            }
            val delBtn = StitchTheme.actionButton(
                activity,
                "Hapus",
                bgColor = StitchTheme.DANGER_RED,
                compact = true
            ).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { leftMargin = sp8 }
                setOnClickListener {
                    activity.identityStore.removeHost(host.hostDeviceId)
                    refresh()
                }
            }
            row1.addView(shellBtn)
            row1.addView(desktopBtn)
            row1.addView(filesBtn)
            row1.addView(editBtn)
            row1.addView(delBtn)
            card.addView(row1)
            hostsListContainer.addView(card)
        }
    }

    private fun startPairingFlow() {
        val rawPrimary = normalizeEndpointPort(primaryEndpointInput.text.toString())
        val rawSecondary = normalizeEndpointPort(secondaryEndpointInput.text.toString())
        val code = pairCodeInput.text.toString().trim().uppercase()

        if (rawPrimary.isEmpty() || code.isEmpty()) {
            pairStatusText.text = "Masukkan alamat IP host dan kode pairing XXXX-XXXX."
            pairStatusText.setTextColor(StitchTheme.WARNING_AMBER)
            return
        }

        pairStatusText.text = "Menghubungi $rawPrimary & memverifikasi TLS 1.3 Exporter..."
        pairStatusText.setTextColor(StitchTheme.ACCENT_CYAN)

        activity.ioExecutor.execute {
            val res = runCatching {
                val id = activity.identityStore.loadOrCreateIdentity()
                val json = NativeBridge.pairBeginJson(
                    endpoint = rawPrimary,
                    pkcs8Der = id.pkcs8DerBytes(),
                    clientName = activity.identityStore.deviceNickname(),
                    pairingCode = code
                )
                JSONObject(json)
            }
            activity.uiHandler.post {
                res.onSuccess { preview ->
                    pairStatusText.text = "Verifikasi kode SAS 6-karakter sebelum menyimpan host."
                    showSasConfirmationDialog(preview, rawPrimary, rawSecondary)
                }.onFailure { err ->
                    pairStatusText.text = "Pairing gagal: ${err.message}"
                    pairStatusText.setTextColor(StitchTheme.DANGER_RED)
                }
            }
        }
    }

    private fun showSasConfirmationDialog(
        preview: JSONObject,
        primaryEp: String,
        secondaryEp: String
    ) {
        val hostId = preview.getString("host_device_id")
        val hostName = preview.optString("host_name", "BANYUX-Host")
        val hostSpki = preview.getString("host_spki_sha256")
        val sas = preview.getString("sas_6char")
        val permsBits = preview.optLong("granted_permissions_bits", 0x1FL)

        val msg = buildString {
            append("Pastikan kode SAS 6-karakter ini SAMA dengan yang tampil di laptop:\n\n")
            append("SAS:  $sas\n\n")
            append("Host: $hostName ($hostId)\n")
            append("SPKI: ${hostSpki.take(24)}…")
        }

        AlertDialog.Builder(activity)
            .setTitle("Verifikasi Keamanan SAS")
            .setMessage(msg)
            .setCancelable(false)
            .setPositiveButton("Cocok & Simpan Host") { _, _ ->
                val eps = buildList {
                    add(primaryEp)
                    if (secondaryEp.isNotEmpty() && secondaryEp != primaryEp) {
                        add(secondaryEp)
                    }
                }
                val profile = SavedHostProfile(
                    hostDeviceId = hostId,
                    hostName = hostName,
                    spkiSha256 = hostSpki,
                    pairedAtUnix = System.currentTimeMillis() / 1000L,
                    lastEndpoint = primaryEp,
                    grantedPermissionsBits = permsBits,
                    endpoints = eps
                )
                activity.identityStore.upsertHost(profile)
                pairCodeInput.setText("")
                pairStatusText.text = "Host $hostName berhasil dipin! Selanjutnya tinggal 1-klik tanpa kode."
                pairStatusText.setTextColor(StitchTheme.SUCCESS_GREEN)
                refresh()
            }
            .setNegativeButton("Tolak (Batal)") { _, _ ->
                pairStatusText.text = "Pairing dibatalkan karena SAS tidak dikonfirmasi."
                pairStatusText.setTextColor(StitchTheme.WARNING_AMBER)
            }
            .show()
    }

    private fun showEditEndpointsDialog(host: SavedHostProfile) {
        val box = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            val p = StitchTheme.dp(activity, 16)
            setPadding(p, p, p, p)
        }
        val current = host.effectiveEndpoints()
        val ep1 = StitchTheme.inputField(activity, "Endpoint 1 (cth: 100.x.y.z:49420)", mono = true).apply {
            setText(current.getOrNull(0).orEmpty())
        }
        val ep2 = StitchTheme.inputField(activity, "Endpoint 2 (cth: 192.168.1.20:49420)", mono = true).apply {
            setText(current.getOrNull(1).orEmpty())
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { topMargin = StitchTheme.dp(activity, 8) }
        }
        box.addView(ep1)
        box.addView(ep2)

        AlertDialog.Builder(activity)
            .setTitle("Edit IP Tailscale & LAN (${host.hostName})")
            .setView(box)
            .setPositiveButton("Simpan") { _, _ ->
                val list = listOf(
                    normalizeEndpointPort(ep1.text.toString()),
                    normalizeEndpointPort(ep2.text.toString())
                ).filter { it.isNotEmpty() }.distinct()
                if (list.isNotEmpty()) {
                    activity.identityStore.upsertHost(
                        host.copy(lastEndpoint = list.first(), endpoints = list)
                    )
                    refresh()
                }
            }
            .setNegativeButton("Batal", null)
            .show()
    }

    private fun normalizeEndpointPort(raw: String): String {
        val t = raw.trim()
        if (t.isEmpty()) return ""
        if (t.startsWith("[") && t.contains("]:")) return t
        if (t.startsWith("[") && t.endsWith("]")) return "$t:49420"
        val firstColon = t.indexOf(':')
        val lastColon = t.lastIndexOf(':')
        return if (firstColon < 0) {
            "$t:49420"
        } else if (firstColon != lastColon) {
            // Unbracketed IPv6 without port
            "[$t]:49420"
        } else {
            t
        }
    }
}
