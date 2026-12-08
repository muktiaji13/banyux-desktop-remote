// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.app.AlertDialog
import android.content.ClipboardManager
import android.content.Context
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import org.banyux.desktopremote.bridge.NativeBridge
import org.banyux.desktopremote.input.RemoteInputCommand
import org.banyux.desktopremote.input.TouchMode
import org.banyux.desktopremote.service.RemoteSessionService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong

class DesktopFragment(private val activity: MainActivity) {

    val rootView = FrameLayout(activity).apply {
        setBackgroundColor(StitchTheme.BG_CANVAS)
    }

    private val h264Decoder = H264SurfaceDecoder()
    private val h264Latch = H264KeyframeLatch()
    private val streamSerialExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "bdr-desktop-serial")
    }
    private val streamGeneration = AtomicLong(0L)

    private val desktopView = RemoteDesktopView(activity) { cmds ->
        val h = RemoteSessionService.activeHandle
        if (h > 0L) {
            activity.ioExecutor.execute {
                for (c in cmds) {
                    runCatching { NativeBridge.sendInputJson(h, c.toProtocolJson()) }
                }
            }
        }
    }

    private val statusLabel: TextView = StitchTheme.bodyText(activity, "Desktop Mode", sizeSp = 12f, mono = true).apply {
        setTextColor(StitchTheme.ACCENT_CYAN)
    }

    private lateinit var hudExpandedPanel: LinearLayout
    private lateinit var specialKeysBar: HorizontalScrollView
    private lateinit var touchModeBtn: Button
    private lateinit var codecBtn: Button
    private lateinit var scaleBtn: Button
    private lateinit var viewOnlyBtn: Button

    private var preferredCodecId: Int = 1 // 1 = DirtyTiles, 2 = OpenH264
    private var preferredScale: Int = 100
    private var preferredFps: Int = 20

    init {
        buildLayout()
    }

    private fun buildLayout() {
        val sp6 = StitchTheme.dp(activity, 6)
        val sp10 = StitchTheme.dp(activity, 10)

        rootView.addView(
            desktopView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        )

        val hudWrapper = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            background = StitchTheme.roundedBg(
                activity,
                0xE60F172A.toInt(),
                radiusDp = 12,
                strokeColor = StitchTheme.BG_ELEVATED
            )
            setPadding(sp10, sp6, sp10, sp6)
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP
            ).apply { setMargins(sp10, sp10, sp10, 0) }
        }

        val topHudRow = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        statusLabel.layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        topHudRow.addView(statusLabel)

        val toggleHudBtn = StitchTheme.actionButton(activity, "HUD ▾", StitchTheme.BG_ELEVATED, compact = true)
        topHudRow.addView(toggleHudBtn)
        hudWrapper.addView(topHudRow)

        hudExpandedPanel = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.VISIBLE
            setPadding(0, sp6, 0, 0)
        }
        toggleHudBtn.setOnClickListener {
            val show = hudExpandedPanel.visibility != View.VISIBLE
            hudExpandedPanel.visibility = if (show) View.VISIBLE else View.GONE
            toggleHudBtn.text = if (show) "HUD ▴" else "HUD ▾"
        }

        val controlsScroll = HorizontalScrollView(activity).apply {
            isHorizontalScrollBarEnabled = false
        }
        val controlsRow = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
        }

        fun addCtrl(label: String, bg: Int = StitchTheme.BG_ELEVATED, onClick: () -> Unit): Button {
            val b = StitchTheme.actionButton(activity, label, bg, compact = true).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { rightMargin = sp6 }
                setOnClickListener { onClick() }
            }
            controlsRow.addView(b)
            return b
        }

        touchModeBtn = addCtrl("Mode: Trackpad", StitchTheme.PRIMARY_BLUE) {
            desktopView.gestureEngine.mode =
                if (desktopView.gestureEngine.mode == TouchMode.VIRTUAL_TRACKPAD) {
                    TouchMode.DIRECT_TOUCH
                } else {
                    TouchMode.VIRTUAL_TRACKPAD
                }
            touchModeBtn.text = if (desktopView.gestureEngine.mode == TouchMode.VIRTUAL_TRACKPAD) {
                "Mode: Trackpad"
            } else {
                "Mode: Direct"
            }
        }

        addCtrl("Ketik Teks", StitchTheme.PRIMARY_BLUE) { showTypeTextDialog() }

        addCtrl("Keys") {
            specialKeysBar.visibility =
                if (specialKeysBar.visibility == View.VISIBLE) View.GONE else View.VISIBLE
        }

        codecBtn = addCtrl("Codec: DirtyTiles") {
            preferredCodecId = if (preferredCodecId == 1) 2 else 1
            codecBtn.text = if (preferredCodecId == 1) "Codec: DirtyTiles" else "Codec: H.264"
            restartStreamWithNewSettings()
        }

        scaleBtn = addCtrl("Scale: 100%") {
            preferredScale = when (preferredScale) {
                100 -> 75
                75 -> 50
                else -> 100
            }
            scaleBtn.text = "Scale: $preferredScale%"
            restartStreamWithNewSettings()
        }

        viewOnlyBtn = addCtrl("Input: ON") {
            desktopView.viewOnly = !desktopView.viewOnly
            viewOnlyBtn.text = if (desktopView.viewOnly) "View-Only" else "Input: ON"
        }

        addCtrl("Push Clip") { pushLocalClipboardToHost() }
        addCtrl("1:1") { desktopView.resetZoom() }
        addCtrl("Putus", StitchTheme.DANGER_RED) { activity.disconnectCurrentSession() }

        controlsScroll.addView(controlsRow)
        hudExpandedPanel.addView(controlsScroll)

        specialKeysBar = HorizontalScrollView(activity).apply {
            visibility = View.GONE
            isHorizontalScrollBarEnabled = false
            setPadding(0, sp6, 0, 0)
        }
        val keysRow = LinearLayout(activity).apply { orientation = LinearLayout.HORIZONTAL }
        val specialKeys = listOf(
            "Super" to { tapKeysym(0xFFEBL) },
            "Esc" to { tapKeysym(0xFF1BL) },
            "Tab" to { tapKeysym(0xFF09L) },
            "Enter" to { tapKeysym(0xFF0DL) },
            "Bksp" to { tapKeysym(0xFF08L) },
            "Alt+Tab" to { tapModifiedKeysym(0xFFE9L, 0xFF09L) },
            "Ctrl+C" to { tapModifiedKeysym(0xFFE3L, 'c'.code.toLong()) },
            "Ctrl+V" to { tapModifiedKeysym(0xFFE3L, 'v'.code.toLong()) },
            "F1" to { tapKeysym(0xFFBEL) },
            "F2" to { tapKeysym(0xFFBFL) },
            "F3" to { tapKeysym(0xFFC0L) },
            "F4" to { tapKeysym(0xFFC1L) },
            "F5" to { tapKeysym(0xFFC2L) },
            "F11" to { tapKeysym(0xFFC8L) },
            "F12" to { tapKeysym(0xFFC9L) }
        )
        for ((label, action) in specialKeys) {
            val kb = StitchTheme.actionButton(activity, label, StitchTheme.BG_CANVAS, compact = true).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { rightMargin = sp6 }
                setOnClickListener { action() }
            }
            keysRow.addView(kb)
        }
        specialKeysBar.addView(keysRow)
        hudExpandedPanel.addView(specialKeysBar)

        hudWrapper.addView(hudExpandedPanel)
        rootView.addView(hudWrapper)
    }

    fun onHostStart() {
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) {
            statusLabel.text = "Belum terhubung — pilih laptop di tab Devices"
            return
        }
        startStreamInternal(h)
    }

    fun onHostStop() {
        stopStreamInternal()
    }

    fun releaseAll() {
        stopStreamInternal()
        desktopView.releaseBitmaps()
    }

    private fun restartStreamWithNewSettings() {
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) return
        startStreamInternal(h)
    }

    private fun startStreamInternal(handle: Long) {
        val myGen = streamGeneration.incrementAndGet()
        val reqCodec = preferredCodecId
        val reqFps = preferredFps
        val reqScale = preferredScale
        statusLabel.text = "Memulai Desktop Stream..."

        // Serialized single-thread executor guarantees any prior pump loop exits, calls stopDesktopStream,
        // and releases H264SurfaceDecoder BEFORE the new stream opens!
        streamSerialExecutor.execute {
            if (streamGeneration.get() != myGen) return@execute
            NativeBridge.stopDesktopStream(handle)
            h264Decoder.release()
            h264Latch.reset()

            val info = runCatching {
                NativeBridge.startDesktopStream(handle, reqCodec, reqFps, reqScale)
            }.getOrElse { err ->
                activity.uiHandler.post {
                    if (!NativeBridge.isSessionAlive(handle)) {
                        activity.disconnectCurrentSession()
                    } else {
                        statusLabel.text = "Desktop gagal: ${err.message}"
                    }
                }
                return@execute
            }

            activity.uiHandler.post {
                if (streamGeneration.get() == myGen) {
                    desktopView.configureStreamGeometry(info.width, info.height, info.codecId)
                    val codecName = if (info.codecId == 1) "DirtyTiles" else "H.264 HW"
                    statusLabel.text =
                        "${RemoteSessionService.activeHostName} • ${info.width}x${info.height} ($codecName)"
                }
            }

            try {
                while (streamGeneration.get() == myGen && RemoteSessionService.activeHandle == handle) {
                    val pollRes = runCatching { NativeBridge.pollDesktopFrame(handle) }
                    if (pollRes.isFailure) {
                        if (!NativeBridge.isSessionAlive(handle)) {
                            activity.uiHandler.post { activity.disconnectCurrentSession() }
                            break
                        }
                        Thread.sleep(16L)
                        continue
                    }

                    val frame = pollRes.getOrNull()
                    if (frame == null || frame.size < 8) {
                        if (!NativeBridge.isSessionAlive(handle)) {
                            activity.uiHandler.post { activity.disconnectCurrentSession() }
                            break
                        }
                        Thread.sleep(10L)
                        continue
                    }

                    val codec = frame[0].toInt() and 0xFF
                    val isKeyframe = (frame[1].toInt() and 0xFF) != 0
                    val fw = ((frame[2].toInt() and 0xFF) shl 8) or (frame[3].toInt() and 0xFF)
                    val fh = ((frame[4].toInt() and 0xFF) shl 8) or (frame[5].toInt() and 0xFF)

                    if (codec == 1) {
                        desktopView.updateDirtyTilesRgba(fw, fh, frame, headerOffset = 8)
                    } else if (codec == 2) {
                        val surface = desktopView.availableSurface
                        val ready = surface != null && surface.isValid &&
                            h264Decoder.ensureConfigured(surface, fw, fh)
                        val batch = h264Latch.onIncomingH264Packet(frame, isKeyframe, ready)
                        for (pkt in batch) {
                            val kf = (pkt[1].toInt() and 0xFF) != 0
                            h264Decoder.decodeAnnexBNal(pkt, 8, pkt.size - 8, kf)
                        }
                    }
                }
            } catch (_: InterruptedException) {
                // Exiting cleanly
            } finally {
                NativeBridge.stopDesktopStream(handle)
                h264Decoder.release()
                h264Latch.reset()
            }
        }
    }

    private fun stopStreamInternal() {
        streamGeneration.incrementAndGet()
        val h = RemoteSessionService.activeHandle
        streamSerialExecutor.execute {
            if (h > 0L) {
                NativeBridge.stopDesktopStream(h)
            }
            h264Decoder.release()
            h264Latch.reset()
        }
    }

    private fun showTypeTextDialog() {
        val input = StitchTheme.inputField(activity, "Ketik teks / perintah untuk dikirim ke desktop...")
        AlertDialog.Builder(activity)
            .setTitle("Kirim Ketikan ke Desktop")
            .setView(input)
            .setPositiveButton("Kirim") { _, _ ->
                sendAsciiOrUnicodeString(input.text.toString(), appendEnter = false)
            }
            .setNeutralButton("Kirim + Enter") { _, _ ->
                sendAsciiOrUnicodeString(input.text.toString(), appendEnter = true)
            }
            .setNegativeButton("Batal", null)
            .show()
    }

    private fun sendAsciiOrUnicodeString(text: String, appendEnter: Boolean) {
        if (desktopView.viewOnly) return
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) return
        val shiftedSymbols = "~!@#$%^&*()_+{}|:\"<>?"
        activity.ioExecutor.execute {
            for (ch in text) {
                val cp = ch.code
                val keysym = when {
                    ch == '\n' -> 0xFF0DL
                    cp in 0x20..0x7E -> cp.toLong()
                    else -> 0x01000000L or cp.toLong()
                }
                val needsShift = ch in 'A'..'Z' || shiftedSymbols.indexOf(ch) >= 0
                if (needsShift) {
                    sendSingleInput(h, RemoteInputCommand.Key(0xFFE1L, true))
                }
                sendSingleInput(h, RemoteInputCommand.Key(keysym, true))
                sendSingleInput(h, RemoteInputCommand.Key(keysym, false))
                if (needsShift) {
                    sendSingleInput(h, RemoteInputCommand.Key(0xFFE1L, false))
                }
            }
            if (appendEnter) {
                sendSingleInput(h, RemoteInputCommand.Key(0xFF0DL, true))
                sendSingleInput(h, RemoteInputCommand.Key(0xFF0DL, false))
            }
        }
    }

    private fun tapKeysym(keysym: Long) {
        if (desktopView.viewOnly) return
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) return
        activity.ioExecutor.execute {
            sendSingleInput(h, RemoteInputCommand.Key(keysym, true))
            sendSingleInput(h, RemoteInputCommand.Key(keysym, false))
        }
    }

    private fun tapModifiedKeysym(modifierKeysym: Long, mainKeysym: Long) {
        if (desktopView.viewOnly) return
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) return
        activity.ioExecutor.execute {
            sendSingleInput(h, RemoteInputCommand.Key(modifierKeysym, true))
            sendSingleInput(h, RemoteInputCommand.Key(mainKeysym, true))
            sendSingleInput(h, RemoteInputCommand.Key(mainKeysym, false))
            sendSingleInput(h, RemoteInputCommand.Key(modifierKeysym, false))
        }
    }

    private fun sendSingleInput(handle: Long, cmd: RemoteInputCommand) {
        runCatching { NativeBridge.sendInputJson(handle, cmd.toProtocolJson()) }
    }

    private fun pushLocalClipboardToHost() {
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) return
        val cm = activity.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        val text = cm.primaryClip?.getItemAt(0)?.coerceToText(activity)?.toString().orEmpty()
        if (text.isEmpty()) {
            activity.showBanner("Clipboard HP kosong.", "OK") { activity.hideBanner() }
            return
        }
        activity.ioExecutor.execute {
            val res = runCatching { NativeBridge.sendClipboardUtf8(h, text) }
            activity.uiHandler.post {
                res.onSuccess {
                    activity.showBanner("Clipboard berhasil dikirim ke laptop.", "OK") {
                        activity.hideBanner()
                    }
                }.onFailure { err ->
                    activity.showBanner("Clipboard gagal: ${err.message}", "Tutup") {
                        activity.hideBanner()
                    }
                }
            }
        }
    }
}
