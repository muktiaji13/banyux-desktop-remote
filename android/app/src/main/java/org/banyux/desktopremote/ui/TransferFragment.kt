// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.content.Intent
import android.database.Cursor
import android.net.Uri
import android.provider.OpenableColumns
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import org.banyux.desktopremote.bridge.NativeBridge
import org.banyux.desktopremote.bridge.TransferProgressListener
import org.banyux.desktopremote.service.RemoteSessionService

class TransferFragment(private val activity: MainActivity) {

    val rootView = ScrollView(activity).apply {
        setBackgroundColor(StitchTheme.BG_CANVAS)
    }

    private val sessionInfoText = StitchTheme.bodyText(activity, "")
    private val policyBtn: Button = StitchTheme.actionButton(
        activity,
        "Policy: Auto-Rename",
        bgColor = StitchTheme.BG_ELEVATED,
        compact = true
    )
    private val remoteDownloadInput = StitchTheme.inputField(
        activity,
        "Nama/path file relatif di share folder laptop (cth: tugas.pdf)",
        mono = true
    )
    private val progressBar = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
        max = 1000
        progress = 0
        visibility = View.GONE
    }
    private val statusText: TextView = StitchTheme.bodyText(activity, "Siap transfer file terenkripsi (64 KiB chunk + SHA-256).")
    private val cancelBtn: Button = StitchTheme.actionButton(
        activity,
        "Batalkan Transfer",
        bgColor = StitchTheme.DANGER_RED,
        compact = true
    ).apply {
        visibility = View.GONE
    }

    // 0 = RenameUnique, 1 = RejectIfExists, 2 = OverwriteConfirmed
    private var overwritePolicyCode: Int = 0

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

        col.addView(StitchTheme.titleText(activity, "File Transfer (mTLS + SHA-256)", 19f))
        col.addView(sessionInfoText.apply { setPadding(0, StitchTheme.dp(activity, 4), 0, sp12) })

        // 1. Upload Card (HP -> Laptop)
        val uploadCard = StitchTheme.cardContainer(activity).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = sp12 }
        }
        uploadCard.addView(StitchTheme.titleText(activity, "Upload dari HP ke Laptop", 15.5f))
        uploadCard.addView(
            StitchTheme.bodyText(
                activity,
                "Memakai Android Storage Access Framework (tanpa izin akses seluruh memori HP). Streaming langsung dari file descriptor."
            ).apply { setPadding(0, StitchTheme.dp(activity, 4), 0, sp8) }
        )

        policyBtn.setOnClickListener {
            overwritePolicyCode = (overwritePolicyCode + 1) % 3
            policyBtn.text = when (overwritePolicyCode) {
                1 -> "Policy: Tolak Jika Ada"
                2 -> "Policy: Timpa (Overwrite)"
                else -> "Policy: Auto-Rename"
            }
        }
        uploadCard.addView(policyBtn)

        val pickUploadBtn = StitchTheme.actionButton(activity, "Pilih File & Upload ke Laptop").apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { topMargin = sp8 }
            setOnClickListener { pickAndUploadFile() }
        }
        uploadCard.addView(pickUploadBtn)
        col.addView(uploadCard)

        // 2. Download Card (Laptop -> HP)
        val dlCard = StitchTheme.cardContainer(activity).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = sp12 }
        }
        dlCard.addView(StitchTheme.titleText(activity, "Download dari Laptop ke HP", 15.5f))
        dlCard.addView(
            StitchTheme.bodyText(
                activity,
                "Mengambil file dari `allowed_share_dirs` yang diizinkan di laptop. Jika SHA-256 gagal, file lokal otomatis dikosongkan (0 byte)."
            ).apply { setPadding(0, StitchTheme.dp(activity, 4), 0, sp8) }
        )
        dlCard.addView(remoteDownloadInput)

        val dlBtn = StitchTheme.actionButton(activity, "Simpan ke HP & Download").apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { topMargin = sp8 }
            setOnClickListener { chooseDestinationAndDownload() }
        }
        dlCard.addView(dlBtn)
        col.addView(dlCard)

        // 3. Live Transfer Progress Card
        val progCard = StitchTheme.cardContainer(activity)
        progCard.addView(StitchTheme.titleText(activity, "Status Transfer", 14.5f))
        progCard.addView(progressBar.apply { setPadding(0, sp8, 0, sp8) })
        progCard.addView(statusText)
        cancelBtn.apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { topMargin = sp8 }
            setOnClickListener {
                val h = RemoteSessionService.activeHandle
                if (h > 0L) {
                    NativeBridge.cancelTransfer(h)
                    statusText.text = "Membatalkan transfer..."
                }
            }
        }
        progCard.addView(cancelBtn)
        col.addView(progCard)

        rootView.addView(col)
    }

    fun refreshSessionLabel() {
        val h = RemoteSessionService.activeHandle
        if (h > 0L) {
            sessionInfoText.text =
                "Terhubung ke ${RemoteSessionService.activeHostName} (${RemoteSessionService.activeEndpoint})"
            sessionInfoText.setTextColor(StitchTheme.SUCCESS_GREEN)
        } else {
            sessionInfoText.text = "Belum terhubung — pilih laptop di tab Devices terlebih dahulu."
            sessionInfoText.setTextColor(StitchTheme.WARNING_AMBER)
        }
    }

    private fun pickAndUploadFile() {
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) {
            statusText.text = "Hubungkan sesi ke laptop dulu di tab Devices."
            statusText.setTextColor(StitchTheme.WARNING_AMBER)
            return
        }
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
        }
        activity.launchSafIntent(intent) { uri ->
            if (uri != null) {
                startStreamingUpload(h, uri)
            }
        }
    }

    private fun startStreamingUpload(handle: Long, uri: Uri) {
        val filename = resolveDisplayName(uri) ?: "upload.bin"
        val pfd = runCatching { activity.contentResolver.openFileDescriptor(uri, "r") }.getOrNull()
        if (pfd == null) {
            statusText.text = "Gagal membuka file yang dipilih."
            statusText.setTextColor(StitchTheme.DANGER_RED)
            return
        }
        val policy = overwritePolicyCode
        val scratchPath = activity.cacheDir.absolutePath

        setTransferActiveUi(true, "Menghitung SHA-256 & mengunggah $filename...")

        val listener = object : TransferProgressListener {
            override fun onProgress(doneBytes: Long, totalBytes: Long) {
                val permille = if (totalBytes > 0L) ((doneBytes * 1000L) / totalBytes).toInt() else 0
                activity.uiHandler.post {
                    progressBar.progress = permille.coerceIn(0, 1000)
                    statusText.text =
                        "Mengunggah $filename: ${formatSize(doneBytes)} / ${formatSize(totalBytes)}"
                }
            }
        }

        val submitRes = runCatching {
            activity.ioExecutor.execute {
                val res = runCatching {
                    pfd.use { fdHolder ->
                        check(NativeBridge.isSessionAlive(handle)) { "Sesi remote sudah terputus." }
                        val detachedFd = fdHolder.detachFd()
                        NativeBridge.uploadFd(handle, detachedFd, filename, policy, scratchPath, listener)
                    }
                }
                activity.uiHandler.post {
                    setTransferActiveUi(false, "")
                    res.onSuccess { savedName ->
                        progressBar.visibility = View.VISIBLE
                        progressBar.progress = 1000
                        statusText.text = "Upload selesai & SHA-256 cocok! Tersimpan sebagai: $savedName"
                        statusText.setTextColor(StitchTheme.SUCCESS_GREEN)
                    }.onFailure { err ->
                        statusText.text = "Upload gagal: ${err.message}"
                        statusText.setTextColor(StitchTheme.DANGER_RED)
                    }
                }
            }
        }
        if (submitRes.isFailure) {
            runCatching { pfd.close() }
            setTransferActiveUi(false, "Gagal memulai worker upload.")
        }
    }

    private fun chooseDestinationAndDownload() {
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) {
            statusText.text = "Hubungkan sesi ke laptop dulu di tab Devices."
            statusText.setTextColor(StitchTheme.WARNING_AMBER)
            return
        }
        val relPath = remoteDownloadInput.text.toString().trim()
        if (relPath.isEmpty()) {
            statusText.text = "Masukkan nama/path file relatif yang ingin diunduh."
            statusText.setTextColor(StitchTheme.WARNING_AMBER)
            return
        }
        val suggestedName = relPath.substringAfterLast('/')
        val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_TITLE, suggestedName)
        }
        activity.launchSafIntent(intent) { uri ->
            if (uri != null) {
                startStreamingDownload(h, relPath, uri)
            }
        }
    }

    private fun startStreamingDownload(handle: Long, remoteRelPath: String, destUri: Uri) {
        val pfd = runCatching { activity.contentResolver.openFileDescriptor(destUri, "wt") }.getOrNull()
        if (pfd == null) {
            statusText.text = "Gagal membuat file tujuan di HP."
            statusText.setTextColor(StitchTheme.DANGER_RED)
            return
        }
        setTransferActiveUi(true, "Mengunduh $remoteRelPath...")

        val listener = object : TransferProgressListener {
            override fun onProgress(doneBytes: Long, totalBytes: Long) {
                val permille = if (totalBytes > 0L) ((doneBytes * 1000L) / totalBytes).toInt() else 0
                activity.uiHandler.post {
                    progressBar.progress = permille.coerceIn(0, 1000)
                    statusText.text =
                        "Mengunduh $remoteRelPath: ${formatSize(doneBytes)} / ${formatSize(totalBytes)}"
                }
            }
        }

        val submitRes = runCatching {
            activity.ioExecutor.execute {
                val res = runCatching {
                    pfd.use { fdHolder ->
                        check(NativeBridge.isSessionAlive(handle)) { "Sesi remote sudah terputus." }
                        val detachedFd = fdHolder.detachFd()
                        NativeBridge.downloadFd(handle, remoteRelPath, detachedFd, listener)
                    }
                }
                activity.uiHandler.post {
                    setTransferActiveUi(false, "")
                    res.onSuccess { writtenBytes ->
                        progressBar.visibility = View.VISIBLE
                        progressBar.progress = 1000
                        statusText.text =
                            "Download selesai (${formatSize(writtenBytes)}) • SHA-256 terverifikasi!"
                        statusText.setTextColor(StitchTheme.SUCCESS_GREEN)
                    }.onFailure { err ->
                        statusText.text = "Download gagal (output dikosongkan demi keamanan): ${err.message}"
                        statusText.setTextColor(StitchTheme.DANGER_RED)
                    }
                }
            }
        }
        if (submitRes.isFailure) {
            runCatching { pfd.close() }
            setTransferActiveUi(false, "Gagal memulai worker download.")
        }
    }

    private fun setTransferActiveUi(active: Boolean, msg: String) {
        progressBar.visibility = if (active) View.VISIBLE else View.GONE
        progressBar.progress = 0
        cancelBtn.visibility = if (active) View.VISIBLE else View.GONE
        if (msg.isNotEmpty()) {
            statusText.text = msg
            statusText.setTextColor(StitchTheme.ACCENT_CYAN)
        }
    }

    private fun resolveDisplayName(uri: Uri): String? {
        var cursor: Cursor? = null
        return try {
            cursor = activity.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            if (cursor != null && cursor.moveToFirst()) {
                val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0) cursor.getString(idx) else null
            } else {
                uri.lastPathSegment?.substringAfterLast('/')
            }
        } finally {
            cursor?.close()
        }
    }

    private fun formatSize(bytes: Long): String = when {
        bytes >= 1024L * 1024L -> String.format("%.2f MiB", bytes / (1024.0 * 1024.0))
        bytes >= 1024L -> String.format("%.1f KiB", bytes / 1024.0)
        else -> "$bytes B"
    }
}
