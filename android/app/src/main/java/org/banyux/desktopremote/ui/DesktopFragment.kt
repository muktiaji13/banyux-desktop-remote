// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.content.ClipboardManager
import android.content.Context
import android.text.InputType
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import org.banyux.desktopremote.bridge.NativeBridge
import org.banyux.desktopremote.input.DesktopInputFormatter
import org.banyux.desktopremote.input.RemoteInputCommand
import org.banyux.desktopremote.input.TouchMode
import org.banyux.desktopremote.service.RemoteSessionService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong

class DesktopFragment(private val activity: MainActivity) {

    val rootView = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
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

    private val statusLabel: TextView =
        StitchTheme.bodyText(activity, "Desktop", sizeSp = 11.5f, mono = true).apply {
            setTextColor(StitchTheme.ACCENT_CYAN)
            isSingleLine = true
        }

    private lateinit var topControlsScroll: HorizontalScrollView
    private lateinit var fullscreenBtn: Button
    private lateinit var touchModeBtn: Button
    private lateinit var codecBtn: Button
    private lateinit var scaleBtn: Button
    private lateinit var viewOnlyBtn: Button

    private lateinit var bottomExpandedBody: LinearLayout
    private lateinit var bottomCollapsedBar: LinearLayout
    private lateinit var ctrlStickyBtn: Button
    private lateinit var altStickyBtn: Button
    private lateinit var inlineKeyboardInput: EditText

    private var ctrlArmed: Boolean = false
    private var altArmed: Boolean = false

    // Fast mobile default: 75% (1440x810 on 1080p) @ 30 FPS (100% & 50% remain 1 tap away)
    private var preferredCodecId: Int = 1 // 1 = DirtyTiles, 2 = OpenH264
    private var preferredScale: Int = 75
    private var preferredFps: Int = 30

    init {
        buildLayout()
    }

    private fun buildLayout() {
        val sp4 = StitchTheme.dp(activity, 4)
        val sp6 = StitchTheme.dp(activity, 6)
        val sp8 = StitchTheme.dp(activity, 8)

        // 1. TOP BAR — Mode & Fullscreen controls stay at the top
        val topBar = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(StitchTheme.BG_SURFACE)
            setPadding(sp8, sp4, sp8, sp4)
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            )
        }

        fullscreenBtn = StitchTheme.actionButton(
            activity,
            "⛶ Full",
            StitchTheme.PRIMARY_BLUE,
            compact = true
        ).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { rightMargin = sp6 }
            setOnClickListener {
                activity.setDesktopFullscreen(!activity.isDesktopFullscreen)
            }
        }
        topBar.addView(fullscreenBtn)

        topControlsScroll = HorizontalScrollView(activity).apply {
            isHorizontalScrollBarEnabled = false
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        }
        val topRow = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }

        fun addTopCtrl(
            label: String,
            bg: Int = StitchTheme.BG_ELEVATED,
            onClick: () -> Unit
        ): Button {
            val b = StitchTheme.actionButton(activity, label, bg, compact = true).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { rightMargin = sp6 }
                setOnClickListener { onClick() }
            }
            topRow.addView(b)
            return b
        }

        touchModeBtn = addTopCtrl("Trackpad", StitchTheme.PRIMARY_BLUE) {
            desktopView.gestureEngine.mode =
                if (desktopView.gestureEngine.mode == TouchMode.VIRTUAL_TRACKPAD) {
                    TouchMode.DIRECT_TOUCH
                } else {
                    TouchMode.VIRTUAL_TRACKPAD
                }
            touchModeBtn.text =
                if (desktopView.gestureEngine.mode == TouchMode.VIRTUAL_TRACKPAD) {
                    "Trackpad"
                } else {
                    "Direct"
                }
        }

        scaleBtn = addTopCtrl("75%") {
            preferredScale = when (preferredScale) {
                75 -> 100
                100 -> 50
                else -> 75
            }
            scaleBtn.text = "$preferredScale%"
            restartStreamWithNewSettings()
        }

        codecBtn = addTopCtrl("DirtyTiles") {
            preferredCodecId = if (preferredCodecId == 1) 2 else 1
            codecBtn.text = if (preferredCodecId == 1) "DirtyTiles" else "H.264"
            restartStreamWithNewSettings()
        }

        viewOnlyBtn = addTopCtrl("Input: ON") {
            desktopView.viewOnly = !desktopView.viewOnly
            viewOnlyBtn.text = if (desktopView.viewOnly) "View-Only" else "Input: ON"
        }

        addTopCtrl("1:1") { desktopView.resetZoom() }
        addTopCtrl("Clip") { pushLocalClipboardToHost() }
        addTopCtrl("Putus", StitchTheme.DANGER_RED) { activity.disconnectCurrentSession() }

        statusLabel.setPadding(sp4, 0, sp6, 0)
        topRow.addView(statusLabel)

        topControlsScroll.addView(topRow)
        topBar.addView(topControlsScroll)

        val topCollapseSpacer = View(activity).apply {
            visibility = View.GONE
            layoutParams = LinearLayout.LayoutParams(0, 1, 1f)
        }
        topBar.addView(topCollapseSpacer)

        val toggleTopBtn = StitchTheme.actionButton(
            activity,
            "▴",
            StitchTheme.BG_ELEVATED,
            compact = true
        )
        toggleTopBtn.setOnClickListener {
            val expand = topControlsScroll.visibility != View.VISIBLE
            topControlsScroll.visibility = if (expand) View.VISIBLE else View.GONE
            topCollapseSpacer.visibility = if (expand) View.GONE else View.VISIBLE
            toggleTopBtn.text = if (expand) "▴" else "▾"
        }
        topBar.addView(toggleTopBtn)
        rootView.addView(topBar)

        // 2. MIDDLE CANVAS — Remote Desktop Screen (takes all middle space, never covered by modal dialogs)
        rootView.addView(
            desktopView,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                0,
                1f
            )
        )

        // 3. PERMANENT BOTTOM DOCK — Keys Row + Direct Inline Keyboard Row (Portrait & Landscape, Full & Normal)
        val bottomDock = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(StitchTheme.BG_SURFACE)
            setPadding(sp6, sp4, sp6, sp6)
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            )
        }

        bottomExpandedBody = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.VISIBLE
        }

        // Row 1: Keys horizontal bar (with sticky CTRL/ALT modifiers + full navigation & function keys)
        val keysScroll = HorizontalScrollView(activity).apply {
            isHorizontalScrollBarEnabled = false
            setPadding(0, 0, 0, sp4)
        }
        val keysRow = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }

        ctrlStickyBtn = StitchTheme.actionButton(
            activity,
            "CTRL",
            StitchTheme.BG_ELEVATED,
            compact = true
        ).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { rightMargin = sp4 }
            setOnClickListener {
                ctrlArmed = !ctrlArmed
                refreshModifierButtons()
            }
        }
        keysRow.addView(ctrlStickyBtn)

        altStickyBtn = StitchTheme.actionButton(
            activity,
            "ALT",
            StitchTheme.BG_ELEVATED,
            compact = true
        ).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { rightMargin = sp6 }
            setOnClickListener {
                altArmed = !altArmed
                refreshModifierButtons()
            }
        }
        keysRow.addView(altStickyBtn)

        val specialKeys: List<Pair<String, () -> Unit>> = listOf(
            "Esc" to { sendAtomicKeyTap(0xFF1BL) },
            "Tab" to { sendAtomicKeyTap(0xFF09L) },
            "Super" to { sendAtomicKeyTap(0xFFEBL) },
            "Alt+Tab" to { sendAtomicKeyTap(0xFF09L, listOf(0xFFE9L)) },
            "Ctrl+C" to { sendAtomicKeyTap('c'.code.toLong(), listOf(0xFFE3L)) },
            "Ctrl+V" to { sendAtomicKeyTap('v'.code.toLong(), listOf(0xFFE3L)) },
            "Ctrl+Z" to { sendAtomicKeyTap('z'.code.toLong(), listOf(0xFFE3L)) },
            "←" to { sendAtomicKeyTap(0xFF51L) },
            "↓" to { sendAtomicKeyTap(0xFF54L) },
            "↑" to { sendAtomicKeyTap(0xFF52L) },
            "→" to { sendAtomicKeyTap(0xFF53L) },
            "Bksp" to { sendAtomicKeyTap(0xFF08L) },
            "Del" to { sendAtomicKeyTap(0xFFFFL) },
            "Home" to { sendAtomicKeyTap(0xFF50L) },
            "End" to { sendAtomicKeyTap(0xFF57L) },
            "F1" to { sendAtomicKeyTap(0xFFBEL) },
            "F2" to { sendAtomicKeyTap(0xFFBFL) },
            "F3" to { sendAtomicKeyTap(0xFFC0L) },
            "F4" to { sendAtomicKeyTap(0xFFC1L) },
            "F5" to { sendAtomicKeyTap(0xFFC2L) },
            "F11" to { sendAtomicKeyTap(0xFFC8L) },
            "F12" to { sendAtomicKeyTap(0xFFC9L) }
        )

        for ((label, action) in specialKeys) {
            val kb = StitchTheme.actionButton(
                activity,
                label,
                StitchTheme.BG_CANVAS,
                compact = true
            ).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { rightMargin = sp4 }
                setOnClickListener { action() }
            }
            keysRow.addView(kb)
        }
        keysScroll.addView(keysRow)
        bottomExpandedBody.addView(keysScroll)

        // Row 2: Direct Inline Keyboard Column (Kolom Keyboard Langsung + Kirim + ↵ + ▾)
        val inputRow = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }

        inlineKeyboardInput = StitchTheme.inputField(
            activity,
            "Ketik langsung ke desktop..."
        ).apply {
            val padH = StitchTheme.dp(activity, 10)
            val padV = StitchTheme.dp(activity, 7)
            setPadding(padH, padV, padH, padV)
            inputType = InputType.TYPE_CLASS_TEXT
            // IME_FLAG_NO_EXTRACT_UI prevents Landscape soft keyboard from hijacking the entire screen!
            imeOptions = EditorInfo.IME_ACTION_SEND or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            layoutParams = LinearLayout.LayoutParams(
                0,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                1f
            ).apply { rightMargin = sp6 }

            setOnEditorActionListener { _, actionId, event ->
                val isEnterKey = event != null &&
                    event.keyCode == KeyEvent.KEYCODE_ENTER &&
                    event.action == KeyEvent.ACTION_DOWN
                if (actionId == EditorInfo.IME_ACTION_SEND ||
                    actionId == EditorInfo.IME_ACTION_DONE ||
                    actionId == EditorInfo.IME_ACTION_GO ||
                    isEnterKey
                ) {
                    submitInlineText(appendEnter = true)
                    true
                } else {
                    false
                }
            }

            setOnKeyListener { _, keyCode, event ->
                if (event.action == KeyEvent.ACTION_DOWN &&
                    keyCode == KeyEvent.KEYCODE_DEL &&
                    text.isNullOrEmpty()
                ) {
                    sendAtomicKeyTap(0xFF08L)
                    true
                } else {
                    false
                }
            }
        }
        inputRow.addView(inlineKeyboardInput)

        val sendPlainBtn = StitchTheme.actionButton(
            activity,
            "Kirim",
            StitchTheme.PRIMARY_BLUE,
            compact = true
        ).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { rightMargin = sp4 }
            setOnClickListener { submitInlineText(appendEnter = false) }
        }
        inputRow.addView(sendPlainBtn)

        val sendEnterBtn = StitchTheme.actionButton(
            activity,
            "↵",
            StitchTheme.BG_ELEVATED,
            compact = true
        ).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { rightMargin = sp4 }
            setOnClickListener { submitInlineText(appendEnter = true) }
        }
        inputRow.addView(sendEnterBtn)

        val foldBottomBtn = StitchTheme.actionButton(
            activity,
            "▾",
            StitchTheme.BG_ELEVATED,
            compact = true
        ).apply {
            setOnClickListener { setBottomDockExpanded(false) }
        }
        inputRow.addView(foldBottomBtn)

        bottomExpandedBody.addView(inputRow)
        bottomDock.addView(bottomExpandedBody)

        // Slim folded bottom bar so user can optionally hide keyboard dock when watching full video
        bottomCollapsedBar = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.END or Gravity.CENTER_VERTICAL
            visibility = View.GONE
        }
        val expandBottomBtn = StitchTheme.actionButton(
            activity,
            "⌨ Keys & Keyboard ▴",
            StitchTheme.BG_ELEVATED,
            compact = true
        ).apply {
            setOnClickListener { setBottomDockExpanded(true) }
        }
        bottomCollapsedBar.addView(expandBottomBtn)
        bottomDock.addView(bottomCollapsedBar)

        rootView.addView(bottomDock)
    }

    private fun setBottomDockExpanded(expanded: Boolean) {
        bottomExpandedBody.visibility = if (expanded) View.VISIBLE else View.GONE
        bottomCollapsedBar.visibility = if (expanded) View.GONE else View.VISIBLE
        if (!expanded) {
            hideSoftIme()
        }
    }

    private fun hideSoftIme() {
        val imm = activity.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        imm?.hideSoftInputFromWindow(inlineKeyboardInput.windowToken, 0)
    }

    fun syncFullscreenButtonLabel() {
        if (::fullscreenBtn.isInitialized) {
            fullscreenBtn.text = if (activity.isDesktopFullscreen) "⛶ Normal" else "⛶ Full"
        }
    }

    private fun refreshModifierButtons() {
        ctrlStickyBtn.background = StitchTheme.roundedBg(
            activity,
            if (ctrlArmed) StitchTheme.PRIMARY_BLUE else StitchTheme.BG_ELEVATED,
            radiusDp = 8
        )
        altStickyBtn.background = StitchTheme.roundedBg(
            activity,
            if (altArmed) StitchTheme.PRIMARY_BLUE else StitchTheme.BG_ELEVATED,
            radiusDp = 8
        )
    }

    private fun consumeArmedModifiers(): List<Long> {
        if (!ctrlArmed && !altArmed) return emptyList()
        val mods = mutableListOf<Long>()
        if (ctrlArmed) mods.add(0xFFE3L)
        if (altArmed) mods.add(0xFFE9L)
        ctrlArmed = false
        altArmed = false
        activity.uiHandler.post { refreshModifierButtons() }
        return mods
    }

    fun onHostStart() {
        syncFullscreenButtonLabel()
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) {
            statusLabel.text = "Belum terhubung"
            return
        }
        startStreamInternal(h)
    }

    fun onHostStop() {
        hideSoftIme()
        stopStreamInternal()
    }

    fun releaseAll() {
        hideSoftIme()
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
        statusLabel.text = "Memulai..."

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
                        statusLabel.text = "Gagal: ${err.message}"
                    }
                }
                return@execute
            }

            var streamW = info.width.coerceAtLeast(1)
            var streamH = info.height.coerceAtLeast(1)
            val negotiatedCodec = info.codecId

            activity.uiHandler.post {
                if (streamGeneration.get() == myGen) {
                    desktopView.configureStreamGeometry(streamW, streamH, negotiatedCodec)
                    statusLabel.text = "${streamW}x${streamH}"
                }
            }

            try {
                while (streamGeneration.get() == myGen && RemoteSessionService.activeHandle == handle) {
                    val waitRes = runCatching { NativeBridge.waitForDesktopPacket(handle, 35) }
                    if (waitRes.isFailure) {
                        if (!NativeBridge.isSessionAlive(handle)) {
                            activity.uiHandler.post { activity.disconnectCurrentSession() }
                            break
                        }
                        continue
                    }
                    if (waitRes.getOrDefault(false) == false) {
                        if (!NativeBridge.isSessionAlive(handle)) {
                            activity.uiHandler.post { activity.disconnectCurrentSession() }
                            break
                        }
                        continue
                    }

                    if (negotiatedCodec == 1) {
                        val bmp = desktopView.obtainOrResizeTileBitmap(streamW, streamH)
                        val pollRes = runCatching {
                            NativeBridge.pollDirtyTilesBitmap(handle, bmp, 0)
                        }
                        if (pollRes.isFailure) {
                            if (!NativeBridge.isSessionAlive(handle)) {
                                activity.uiHandler.post { activity.disconnectCurrentSession() }
                                break
                            }
                            continue
                        }
                        val rc = pollRes.getOrDefault(0)
                        if (rc == 1) {
                            desktopView.notifyDirtyBitmapUpdated()
                        } else if (rc == -2) {
                            // Dynamic host screen resolution change: query fallback packet / resize bitmap cleanly
                            val fallback = runCatching { NativeBridge.pollDesktopFrame(handle) }.getOrNull()
                            if (fallback != null && fallback.size >= 8) {
                                val fw = ((fallback[2].toInt() and 0xFF) shl 8) or (fallback[3].toInt() and 0xFF)
                                val fh = ((fallback[4].toInt() and 0xFF) shl 8) or (fallback[5].toInt() and 0xFF)
                                if (fw > 0 && fh > 0) {
                                    streamW = fw
                                    streamH = fh
                                    val resizedBmp = desktopView.obtainOrResizeTileBitmap(fw, fh)
                                    runCatching { NativeBridge.syncCanvasToBitmap(handle, resizedBmp) }
                                    activity.uiHandler.post {
                                        desktopView.configureStreamGeometry(fw, fh, 1)
                                        statusLabel.text = "${fw}x${fh}"
                                    }
                                    desktopView.notifyDirtyBitmapUpdated()
                                }
                            }
                        }
                    } else {
                        // Drain all arrived H.264 NAL frames immediately without 10ms polling sleep
                        while (streamGeneration.get() == myGen) {
                            val frame = runCatching { NativeBridge.pollDesktopFrame(handle) }.getOrNull()
                                ?: break
                            if (frame.size < 8) continue
                            val isKeyframe = (frame[1].toInt() and 0xFF) != 0
                            val fw = ((frame[2].toInt() and 0xFF) shl 8) or (frame[3].toInt() and 0xFF)
                            val fh = ((frame[4].toInt() and 0xFF) shl 8) or (frame[5].toInt() and 0xFF)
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

    private fun submitInlineText(appendEnter: Boolean) {
        if (desktopView.viewOnly) return
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) return
        val raw = inlineKeyboardInput.text?.toString().orEmpty()
        inlineKeyboardInput.setText("")

        // If CTRL or ALT sticky modifier was armed and user typed a single char (e.g. CTRL + "l"), fire modified KeyTap!
        val armedMods = consumeArmedModifiers()
        if (armedMods.isNotEmpty() && raw.length == 1) {
            val ch = raw[0]
            val ks = if (ch.code in 0x20..0x7E) ch.lowercaseChar().code.toLong() else ch.code.toLong()
            activity.ioExecutor.execute {
                sendSingleInput(h, RemoteInputCommand.KeyTap(ks, armedMods))
                if (appendEnter) {
                    sendSingleInput(h, RemoteInputCommand.KeyTap(0xFF0DL))
                }
            }
            return
        }

        val cmds = DesktopInputFormatter.resolveInlineSubmitCommands(raw, appendEnter)
        if (cmds.isEmpty()) return
        activity.ioExecutor.execute {
            for (cmd in cmds) {
                sendSingleInput(h, cmd)
            }
        }
    }

    private fun sendAtomicKeyTap(keysym: Long, explicitMods: List<Long> = emptyList()) {
        if (desktopView.viewOnly) return
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) return
        val combinedMods = (consumeArmedModifiers() + explicitMods).distinct()
        activity.ioExecutor.execute {
            sendSingleInput(h, RemoteInputCommand.KeyTap(keysym, combinedMods))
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
