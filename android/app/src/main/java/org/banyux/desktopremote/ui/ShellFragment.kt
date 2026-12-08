// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.content.ClipboardManager
import android.content.Context
import android.view.Gravity
import android.view.ViewGroup
import android.widget.Button
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import org.banyux.desktopremote.bridge.NativeBridge
import org.banyux.desktopremote.service.RemoteSessionService

object ShellInputNormalizer {
    fun normalizeCommittedText(raw: String): String =
        raw.replace("\r\n", "\r").replace("\n", "\r")

    fun pendingResizeAfterOpen(
        openedCols: Int,
        openedRows: Int,
        measuredCols: Int,
        measuredRows: Int
    ): Pair<Int, Int>? =
        if (measuredCols != openedCols || measuredRows != openedRows) {
            measuredCols to measuredRows
        } else {
            null
        }
}

class ShellFragment(private val activity: MainActivity) {

    val rootView = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setBackgroundColor(StitchTheme.BG_CANVAS)
    }

    private val headerStatus: TextView = StitchTheme.bodyText(activity, "Shell Only", sizeSp = 12.5f, mono = true).apply {
        setTextColor(StitchTheme.ACCENT_CYAN)
    }

    private lateinit var ctrlKeyBtn: Button
    private lateinit var altKeyBtn: Button

    private val terminalView = AnsiTerminalView(
        context = activity,
        onSendBytes = { bytes ->
            val h = RemoteSessionService.activeHandle
            if (h > 0L) {
                activity.ioExecutor.execute {
                    runCatching { NativeBridge.shellWrite(h, bytes) }
                }
            }
        },
        onSendSpecialKey = { key, ctrl, alt ->
            val h = RemoteSessionService.activeHandle
            if (h > 0L) {
                activity.ioExecutor.execute {
                    runCatching { NativeBridge.shellSpecialKey(h, key, ctrl, alt) }
                }
            }
        },
        onGridResized = { cols, rows ->
            val h = RemoteSessionService.activeHandle
            if (h > 0L && shellOpenedForHandle == h) {
                activity.ioExecutor.execute {
                    runCatching { NativeBridge.shellResize(h, cols, rows) }
                }
            }
        },
        onLatchedModifiersConsumed = {
            activity.uiHandler.post { updateModifierButtonStyles() }
        }
    )

    private var shellOpenedForHandle: Long = 0L
    private var openingShellInFlight = false
    private var pollingActive = false

    private val pollRunnable = object : Runnable {
        override fun run() {
            if (!pollingActive) return
            val h = RemoteSessionService.activeHandle
            if (h <= 0L) {
                headerStatus.text = "Belum terhubung — pilih laptop di tab Devices"
                return
            }
            val scrollOff = terminalView.scrollOffsetLines
            activity.ioExecutor.execute {
                val res = runCatching { NativeBridge.shellSnapshotPacked(h, scrollOff) }
                val alive = if (res.isFailure) NativeBridge.isSessionAlive(h) else true
                activity.uiHandler.post {
                    if (!alive) {
                        pollingActive = false
                        activity.disconnectCurrentSession()
                        return@post
                    }
                    res.getOrNull()?.let { snap ->
                        terminalView.updateSnapshot(snap)
                        val sbTag = if (scrollOff > 0) " [Scroll -$scrollOff]" else ""
                        headerStatus.text =
                            "${RemoteSessionService.activeHostName} • ${snap.cols}x${snap.rows}$sbTag"
                    }
                    if (pollingActive) {
                        activity.uiHandler.postDelayed(this, 33L)
                    }
                }
            }
        }
    }

    init {
        buildLayout()
    }

    private fun buildLayout() {
        val sp6 = StitchTheme.dp(activity, 6)

        val topBar = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(StitchTheme.BG_SURFACE)
            setPadding(sp6 * 2, sp6, sp6 * 2, sp6)
        }
        headerStatus.layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        topBar.addView(headerStatus)

        val zoomOutBtn = StitchTheme.actionButton(activity, "A-", StitchTheme.BG_ELEVATED, compact = true).apply {
            setOnClickListener { terminalView.setFontSizeSp(terminalView.currentFontSp() - 1f) }
        }
        val zoomInBtn = StitchTheme.actionButton(activity, "A+", StitchTheme.BG_ELEVATED, compact = true).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { leftMargin = sp6 }
            setOnClickListener { terminalView.setFontSizeSp(terminalView.currentFontSp() + 1f) }
        }
        val kbdBtn = StitchTheme.actionButton(activity, "Kbd", StitchTheme.PRIMARY_BLUE, compact = true).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { leftMargin = sp6 }
            setOnClickListener { terminalView.showKeyboard() }
        }
        val discBtn = StitchTheme.actionButton(activity, "Putus", StitchTheme.DANGER_RED, compact = true).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { leftMargin = sp6 }
            setOnClickListener { activity.disconnectCurrentSession() }
        }
        topBar.addView(zoomOutBtn)
        topBar.addView(zoomInBtn)
        topBar.addView(kbdBtn)
        topBar.addView(discBtn)
        rootView.addView(topBar)

        rootView.addView(
            terminalView,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f)
        )

        val extraScroll = HorizontalScrollView(activity).apply {
            setBackgroundColor(StitchTheme.BG_SURFACE)
            isHorizontalScrollBarEnabled = false
        }
        val extraRow = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(sp6, sp6, sp6, sp6)
        }

        fun addKey(label: String, onClick: () -> Unit): Button {
            val b = StitchTheme.actionButton(activity, label, StitchTheme.BG_ELEVATED, compact = true).apply {
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { rightMargin = sp6 }
                setOnClickListener { onClick() }
            }
            extraRow.addView(b)
            return b
        }

        addKey("Esc") { sendSpecial("ESC") }
        addKey("Tab") { sendSpecial("TAB") }
        ctrlKeyBtn = addKey("Ctrl") {
            terminalView.latchedCtrl = !terminalView.latchedCtrl
            updateModifierButtonStyles()
        }
        altKeyBtn = addKey("Alt") {
            terminalView.latchedAlt = !terminalView.latchedAlt
            updateModifierButtonStyles()
        }
        addKey("↑") { sendSpecial("UP") }
        addKey("↓") { sendSpecial("DOWN") }
        addKey("←") { sendSpecial("LEFT") }
        addKey("→") { sendSpecial("RIGHT") }
        addKey("Ctrl+C") { sendSpecial("c", forceCtrl = true) }
        addKey("/") { sendLiteral("/") }
        addKey("-") { sendLiteral("-") }
        addKey("|") { sendLiteral("|") }
        addKey("~") { sendLiteral("~") }
        addKey("Home") { sendSpecial("HOME") }
        addKey("End") { sendSpecial("END") }
        addKey("Paste") { pasteLocalClipboard() }

        extraScroll.addView(extraRow)
        rootView.addView(extraScroll)
    }

    fun onVisible() {
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) {
            headerStatus.text = "Belum terhubung — pilih laptop di tab Devices"
            return
        }
        pollingActive = true
        if (shellOpenedForHandle == h) {
            startPollingLoop()
            return
        }
        if (terminalView.width <= 0 || terminalView.height <= 0) {
            // Defer until Android completes initial layout pass so openShell gets real phone cols x rows!
            terminalView.post {
                if (pollingActive && RemoteSessionService.activeHandle == h) {
                    openShellWithMeasuredGrid(h)
                }
            }
        } else {
            openShellWithMeasuredGrid(h)
        }
    }

    private fun openShellWithMeasuredGrid(h: Long) {
        if (shellOpenedForHandle == h || openingShellInFlight) return
        openingShellInFlight = true
        val (openedCols, openedRows) = terminalView.currentDimensions()
        headerStatus.text = "Membuka PTY Shell (${openedCols}x${openedRows})..."
        activity.ioExecutor.execute {
            val res = runCatching { NativeBridge.openShell(h, openedCols, openedRows) }
            activity.uiHandler.post {
                openingShellInFlight = false
                res.onSuccess {
                    shellOpenedForHandle = h
                    val (curCols, curRows) = terminalView.currentDimensions()
                    ShellInputNormalizer.pendingResizeAfterOpen(openedCols, openedRows, curCols, curRows)
                        ?.let { (nc, nr) ->
                            activity.ioExecutor.execute {
                                runCatching { NativeBridge.shellResize(h, nc, nr) }
                            }
                        }
                    startPollingLoop()
                }.onFailure { err ->
                    if (!NativeBridge.isSessionAlive(h)) {
                        activity.disconnectCurrentSession()
                    } else {
                        headerStatus.text = "Shell gagal: ${err.message}"
                    }
                }
            }
        }
    }

    fun onHidden() {
        pollingActive = false
        activity.uiHandler.removeCallbacks(pollRunnable)
    }

    private fun startPollingLoop() {
        activity.uiHandler.removeCallbacks(pollRunnable)
        activity.uiHandler.post(pollRunnable)
    }

    private fun sendSpecial(key: String, forceCtrl: Boolean = false) {
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) return
        terminalView.resetScrollbackToLive()
        val ctrl = forceCtrl || terminalView.latchedCtrl
        val alt = terminalView.latchedAlt
        terminalView.latchedCtrl = false
        terminalView.latchedAlt = false
        updateModifierButtonStyles()
        activity.ioExecutor.execute {
            runCatching { NativeBridge.shellSpecialKey(h, key, ctrl, alt) }
        }
    }

    private fun sendLiteral(s: String) {
        val h = RemoteSessionService.activeHandle
        if (h <= 0L) return
        terminalView.resetScrollbackToLive()
        val normalized = ShellInputNormalizer.normalizeCommittedText(s)
        val bytes = normalized.encodeToByteArray()
        activity.ioExecutor.execute {
            runCatching { NativeBridge.shellWrite(h, bytes) }
        }
    }

    private fun pasteLocalClipboard() {
        val cm = activity.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        val text = cm.primaryClip?.getItemAt(0)?.coerceToText(activity)?.toString().orEmpty()
        if (text.isNotEmpty()) {
            sendLiteral(text)
        }
    }

    private fun updateModifierButtonStyles() {
        ctrlKeyBtn.background = StitchTheme.roundedBg(
            activity,
            if (terminalView.latchedCtrl) StitchTheme.ACCENT_CYAN else StitchTheme.BG_ELEVATED,
            radiusDp = 8
        )
        ctrlKeyBtn.setTextColor(
            if (terminalView.latchedCtrl) StitchTheme.BG_CANVAS else StitchTheme.TEXT_PRIMARY
        )
        altKeyBtn.background = StitchTheme.roundedBg(
            activity,
            if (terminalView.latchedAlt) StitchTheme.ACCENT_CYAN else StitchTheme.BG_ELEVATED,
            radiusDp = 8
        )
        altKeyBtn.setTextColor(
            if (terminalView.latchedAlt) StitchTheme.BG_CANVAS else StitchTheme.TEXT_PRIMARY
        )
    }
}
