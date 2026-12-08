// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.text.InputType
import android.view.Gravity
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView

class SettingsFragment(private val activity: MainActivity) {

    val rootView = ScrollView(activity).apply {
        setBackgroundColor(StitchTheme.BG_CANVAS)
    }

    private val identityText: TextView = StitchTheme.bodyText(activity, "", sizeSp = 12.5f, mono = true)
    private val nicknameInput = StitchTheme.inputField(activity, "Nama HP (tampil di laptop)")
    private val vpnReminderSwitch = Switch(activity).apply {
        text = "Ingatkan matikan VPN Tailscale saat sesi selesai"
        setTextColor(StitchTheme.TEXT_PRIMARY)
    }
    private val backupStatusText: TextView = StitchTheme.bodyText(activity, "")

    init {
        buildLayout()
    }

    private fun buildLayout() {
        val sp8 = StitchTheme.dp(activity, 8)
        val sp12 = StitchTheme.dp(activity, 12)
        val col = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            val pad = StitchTheme.dp(activity, 14)
            setPadding(pad, pad, pad, pad)
        }

        col.addView(StitchTheme.titleText(activity, "Settings & Anti-Lockout Backup", 19f))
        col.addView(
            StitchTheme.bodyText(
                activity,
                "Kunci identitas Ed25519 terenkripsi hardware Android Keystore (AES-256-GCM)"
            ).apply { setPadding(0, StitchTheme.dp(activity, 4), 0, sp12) }
        )

        // 1. Local Device Identity Card
        val idCard = StitchTheme.cardContainer(activity).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = sp12 }
        }
        idCard.addView(StitchTheme.titleText(activity, "Identitas Perangkat Android Ini", 15f))
        idCard.addView(identityText.apply { setPadding(0, sp8, 0, sp8) })

        val copySpkiBtn = StitchTheme.actionButton(
            activity,
            "Salin SPKI Fingerprint",
            bgColor = StitchTheme.BG_ELEVATED,
            compact = true
        ).apply {
            setOnClickListener {
                activity.ioExecutor.execute {
                    val id = runCatching { activity.identityStore.loadOrCreateIdentity() }.getOrNull()
                    activity.uiHandler.post {
                        if (id != null) {
                            val cm = activity.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                            cm?.setPrimaryClip(ClipData.newPlainText("BANYUX SPKI", id.spkiSha256))
                            activity.showBanner("SPKI SHA-256 disalin ke clipboard.", "OK") {
                                activity.hideBanner()
                            }
                        }
                    }
                }
            }
        }
        idCard.addView(copySpkiBtn)

        idCard.addView(
            StitchTheme.bodyText(activity, "Nama Perangkat (saat Pairing):").apply {
                setPadding(0, sp12, 0, StitchTheme.dp(activity, 4))
            }
        )
        val nickRow = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        nicknameInput.layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        val saveNickBtn = StitchTheme.actionButton(activity, "Simpan", compact = true).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { leftMargin = sp8 }
            setOnClickListener {
                activity.identityStore.setDeviceNickname(nicknameInput.text.toString())
                activity.showBanner("Nama perangkat disimpan.", "OK") { activity.hideBanner() }
            }
        }
        nickRow.addView(nicknameInput)
        nickRow.addView(saveNickBtn)
        idCard.addView(nickRow)
        col.addView(idCard)

        // 2. VPN Companion Preferences Card
        val vpnCard = StitchTheme.cardContainer(activity).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = sp12 }
        }
        vpnCard.addView(StitchTheme.titleText(activity, "Preferensi VPN Overlay (Opsi A)", 15f))
        vpnReminderSwitch.setOnCheckedChangeListener { _, isChecked ->
            activity.identityStore.setVpnExitReminderEnabled(isChecked)
        }
        vpnCard.addView(vpnReminderSwitch.apply { setPadding(0, sp8, 0, 0) })
        col.addView(vpnCard)

        // 3. Portable Anti-Lockout .bdrkey Backup & Restore Card
        val backupCard = StitchTheme.cardContainer(activity)
        backupCard.addView(StitchTheme.titleText(activity, "Backup & Restore Anti-Lockout (.bdrkey)", 15f))
        backupCard.addView(
            StitchTheme.bodyText(
                activity,
                "Simpan file `.bdrkey` (PBKDF2-HMAC-SHA256 210.000 iterasi + ChaCha20-Poly1305) agar jika HP ke-reset atau ganti HP saat jauh dari kos, kamu bisa langsung nyambung kembali tanpa perlu pairing ulang di laptop!"
            ).apply { setPadding(0, StitchTheme.dp(activity, 4), 0, sp12) }
        )

        val btnRow = LinearLayout(activity).apply { orientation = LinearLayout.HORIZONTAL }
        val exportBtn = StitchTheme.actionButton(activity, "Export Backup (.bdrkey)").apply {
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
            setOnClickListener { promptExportBdrkey() }
        }
        val importBtn = StitchTheme.actionButton(
            activity,
            "Import Backup (.bdrkey)",
            bgColor = StitchTheme.BG_ELEVATED
        ).apply {
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                leftMargin = sp8
            }
            setOnClickListener { promptImportBdrkey() }
        }
        btnRow.addView(exportBtn)
        btnRow.addView(importBtn)
        backupCard.addView(btnRow)
        backupCard.addView(backupStatusText.apply { setPadding(0, sp8, 0, 0) })
        col.addView(backupCard)

        rootView.addView(col)
    }

    fun refresh() {
        nicknameInput.setText(activity.identityStore.deviceNickname())
        vpnReminderSwitch.isChecked = activity.identityStore.isVpnExitReminderEnabled()
        identityText.text = "Memuat identitas Ed25519..."
        activity.ioExecutor.execute {
            val res = runCatching { activity.identityStore.loadOrCreateIdentity() }
            activity.uiHandler.post {
                res.onSuccess { id ->
                    identityText.text = "Device ID : ${id.deviceId}\nSPKI-256  : ${id.spkiSha256}"
                    identityText.setTextColor(StitchTheme.ACCENT_CYAN)
                }.onFailure { err ->
                    identityText.text = "Gagal membaca Keystore: ${err.message}"
                    identityText.setTextColor(StitchTheme.DANGER_RED)
                }
            }
        }
    }

    private fun promptExportBdrkey() {
        val passInput = StitchTheme.inputField(activity, "Passphrase minimal 8 karakter").apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        }
        AlertDialog.Builder(activity)
            .setTitle("Buat Passphrase Backup .bdrkey")
            .setView(passInput)
            .setPositiveButton("Lanjut Simpan") { _, _ ->
                val pass = passInput.text.toString()
                if (pass.length < 8) {
                    backupStatusText.text = "Passphrase wajib minimal 8 karakter."
                    backupStatusText.setTextColor(StitchTheme.WARNING_AMBER)
                    return@setPositiveButton
                }
                val createIntent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = "application/octet-stream"
                    putExtra(Intent.EXTRA_TITLE, "banyux-remote-identity.bdrkey")
                }
                activity.launchSafIntent(createIntent) { uri ->
                    if (uri != null) {
                        activity.ioExecutor.execute {
                            val res = runCatching {
                                val bytes = activity.identityStore.exportBdrkeyBytes(pass)
                                activity.contentResolver.openOutputStream(uri, "wt")?.use { out ->
                                    out.write(bytes)
                                    out.flush()
                                } ?: error("Gagal menulis file .bdrkey")
                                bytes.size
                            }
                            activity.uiHandler.post {
                                res.onSuccess { len ->
                                    backupStatusText.text =
                                        "Backup .bdrkey ($len bytes) berhasil disimpan terenkripsi!"
                                    backupStatusText.setTextColor(StitchTheme.SUCCESS_GREEN)
                                }.onFailure { err ->
                                    backupStatusText.text = "Export gagal: ${err.message}"
                                    backupStatusText.setTextColor(StitchTheme.DANGER_RED)
                                }
                            }
                        }
                    }
                }
            }
            .setNegativeButton("Batal", null)
            .show()
    }

    private fun promptImportBdrkey() {
        val openIntent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
        }
        activity.launchSafIntent(openIntent) { uri ->
            if (uri != null) {
                val passInput = StitchTheme.inputField(activity, "Masukkan passphrase file .bdrkey").apply {
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
                }
                AlertDialog.Builder(activity)
                    .setTitle("Dekripsi & Restore .bdrkey")
                    .setView(passInput)
                    .setPositiveButton("Restore") { _, _ ->
                        val pass = passInput.text.toString()
                        activity.ioExecutor.execute {
                            val res = runCatching {
                                val blob = activity.contentResolver.openInputStream(uri)?.use {
                                    org.banyux.desktopremote.store.AndroidIdentityStore.readBoundedBdrkeyStream(it)
                                } ?: error("Gagal membaca file .bdrkey")
                                activity.identityStore.importBdrkeyBytes(blob, pass)
                            }
                            activity.uiHandler.post {
                                res.onSuccess { hostCount ->
                                    backupStatusText.text =
                                        "Identitas & $hostCount profil laptop berhasil dipulihkan!"
                                    backupStatusText.setTextColor(StitchTheme.SUCCESS_GREEN)
                                    refresh()
                                }.onFailure { err ->
                                    backupStatusText.text = "Restore gagal: ${err.message}"
                                    backupStatusText.setTextColor(StitchTheme.DANGER_RED)
                                }
                            }
                        }
                    }
                    .setNegativeButton("Batal", null)
                    .show()
            }
        }
    }
}
