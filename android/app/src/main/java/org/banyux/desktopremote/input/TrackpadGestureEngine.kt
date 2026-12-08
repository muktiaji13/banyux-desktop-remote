// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.input

import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt

enum class TouchMode {
    VIRTUAL_TRACKPAD,
    DIRECT_TOUCH
}

sealed class RemoteInputCommand {
    abstract fun toProtocolJson(): String

    data class Move(val xNorm: Int, val yNorm: Int, val monitor: Int = 0) : RemoteInputCommand() {
        override fun toProtocolJson(): String =
            """{"op":"move","x_norm":$xNorm,"y_norm":$yNorm,"monitor":$monitor}"""
    }

    data class Button(val button: Int, val pressed: Boolean) : RemoteInputCommand() {
        override fun toProtocolJson(): String =
            """{"op":"button","button":$button,"pressed":$pressed}"""
    }

    data class Scroll(val dx: Int, val dy: Int) : RemoteInputCommand() {
        override fun toProtocolJson(): String =
            """{"op":"scroll","dx":$dx,"dy":$dy}"""
    }

    data class Key(val keysym: Long, val pressed: Boolean) : RemoteInputCommand() {
        override fun toProtocolJson(): String =
            """{"op":"key","keysym":$keysym,"pressed":$pressed}"""
    }

    data class KeyTap(val keysym: Long, val modifiers: List<Long> = emptyList()) : RemoteInputCommand() {
        override fun toProtocolJson(): String {
            val modsJson = modifiers.joinToString(",")
            return """{"op":"key_tap","keysym":$keysym,"modifiers":[$modsJson]}"""
        }
    }

    data class TypeText(val text: String) : RemoteInputCommand() {
        override fun toProtocolJson(): String =
            """{"op":"type_text","text":"${DesktopInputFormatter.escapeJsonString(text)}"}"""
    }
}

object DesktopInputFormatter {
    private const val MAX_CHUNK_UTF8_BYTES = 3072
    private const val XK_RETURN = 0xFF0DL

    fun escapeJsonString(s: String): String {
        val sb = StringBuilder(s.length + 8)
        for (ch in s) {
            when (ch) {
                '\\' -> sb.append("\\\\")
                '"' -> sb.append("\\\"")
                '\n' -> sb.append("\\n")
                '\r' -> sb.append("\\r")
                '\t' -> sb.append("\\t")
                '\b' -> sb.append("\\b")
                '\u000C' -> sb.append("\\f")
                else -> {
                    if (ch.code < 0x20) {
                        sb.append(String.format("\\u%04x", ch.code))
                    } else {
                        sb.append(ch)
                    }
                }
            }
        }
        return sb.toString()
    }

    fun resolveInlineSubmitCommands(
        rawText: String,
        appendEnter: Boolean,
        armedModifiers: List<Long> = emptyList()
    ): List<RemoteInputCommand> {
        if (rawText.isEmpty()) {
            return if (appendEnter) {
                listOf(RemoteInputCommand.KeyTap(XK_RETURN, armedModifiers))
            } else {
                emptyList()
            }
        }
        if (armedModifiers.isNotEmpty() && rawText.length == 1) {
            val ch = rawText[0]
            val ks = if (ch.code in 0x20..0x7E) {
                ch.lowercaseChar().code.toLong()
            } else {
                0x01000000L or ch.code.toLong()
            }
            val cmds = mutableListOf<RemoteInputCommand>(RemoteInputCommand.KeyTap(ks, armedModifiers))
            if (appendEnter) {
                cmds.add(RemoteInputCommand.KeyTap(XK_RETURN))
            }
            return cmds
        }
        val payload = if (appendEnter) "$rawText\n" else rawText
        if (payload.toByteArray(Charsets.UTF_8).size <= MAX_CHUNK_UTF8_BYTES) {
            return listOf(RemoteInputCommand.TypeText(payload))
        }

        val out = mutableListOf<RemoteInputCommand>()
        val cur = StringBuilder()
        var curBytes = 0
        var i = 0
        while (i < payload.length) {
            val cp = payload.codePointAt(i)
            val charCount = Character.charCount(cp)
            val cpBytes = when {
                cp <= 0x7F -> 1
                cp <= 0x7FF -> 2
                cp <= 0xFFFF -> 3
                else -> 4
            }
            if (curBytes + cpBytes > MAX_CHUNK_UTF8_BYTES && cur.isNotEmpty()) {
                out.add(RemoteInputCommand.TypeText(cur.toString()))
                cur.setLength(0)
                curBytes = 0
            }
            cur.appendCodePoint(cp)
            curBytes += cpBytes
            i += charCount
        }
        if (cur.isNotEmpty()) {
            out.add(RemoteInputCommand.TypeText(cur.toString()))
        }
        return out
    }
}

class TrackpadGestureEngine(
    private val tapSlopPx: Float = 12f,
    var sensitivity: Float = 1.4f
) {
    var mode: TouchMode = TouchMode.VIRTUAL_TRACKPAD
    var zoomFactor: Float = 1.0f

    private var remoteWidth: Int = 1920
    private var remoteHeight: Int = 1080
    private var viewWidth: Int = 1080
    private var viewHeight: Int = 1920

    private var cursorX: Float = 960f
    private var cursorY: Float = 540f

    private var downX: Float = 0f
    private var downY: Float = 0f
    private var lastX: Float = 0f
    private var lastY: Float = 0f
    private var downTimeMs: Long = 0L
    private var movedBeyondSlop: Boolean = false
    private var twoFingerActive: Boolean = false
    private var twoFingerScrolled: Boolean = false
    private var pendingTwoFingerTap: Boolean = false
    private var postTwoFingerCooldown: Boolean = false
    private var gestureCancelled: Boolean = false
    private var scrollAccumY: Float = 0f
    private var draggingLeftButton: Boolean = false
    private var lastTapUpTimeMs: Long = -1000L

    fun setRemoteDimensions(width: Int, height: Int) {
        val w = width.coerceAtLeast(1)
        val h = height.coerceAtLeast(1)
        if (w != remoteWidth || h != remoteHeight) {
            remoteWidth = w
            remoteHeight = h
            cursorX = cursorX.coerceIn(0f, (w - 1).toFloat())
            cursorY = cursorY.coerceIn(0f, (h - 1).toFloat())
        }
    }

    fun setViewport(width: Int, height: Int) {
        viewWidth = width.coerceAtLeast(1)
        viewHeight = height.coerceAtLeast(1)
    }

    fun cursorPosition(): Pair<Float, Float> = cursorX to cursorY

    fun cursorNormalized(): Pair<Int, Int> {
        val xn = ((cursorX / (remoteWidth - 1).coerceAtLeast(1).toFloat()) * 65535f)
            .roundToInt()
            .coerceIn(0, 65535)
        val yn = ((cursorY / (remoteHeight - 1).coerceAtLeast(1).toFloat()) * 65535f)
            .roundToInt()
            .coerceIn(0, 65535)
        return xn to yn
    }

    fun cancelGestureForPinch() {
        gestureCancelled = true
        twoFingerActive = false
        twoFingerScrolled = false
        pendingTwoFingerTap = false
        postTwoFingerCooldown = true
        draggingLeftButton = false
    }

    fun onPrimaryDown(x: Float, y: Float, timeMs: Long): List<RemoteInputCommand> {
        downX = x
        downY = y
        lastX = x
        lastY = y
        downTimeMs = timeMs
        movedBeyondSlop = false
        twoFingerActive = false
        twoFingerScrolled = false
        pendingTwoFingerTap = false
        postTwoFingerCooldown = false
        gestureCancelled = false
        scrollAccumY = 0f

        if (mode == TouchMode.DIRECT_TOUCH) {
            val (rx, ry) = mapViewportToRemote(x, y)
            cursorX = rx
            cursorY = ry
            val (xn, yn) = cursorNormalized()
            draggingLeftButton = true
            return listOf(
                RemoteInputCommand.Move(xn, yn),
                RemoteInputCommand.Button(1, true)
            )
        }

        if (timeMs - lastTapUpTimeMs in 0..260L) {
            draggingLeftButton = true
            return listOf(RemoteInputCommand.Button(1, true))
        }
        draggingLeftButton = false
        return emptyList()
    }

    fun onSecondaryDown(x: Float, y: Float, timeMs: Long): List<RemoteInputCommand> {
        val _unused = x + y + timeMs
        if (gestureCancelled) return emptyList()
        if (mode == TouchMode.VIRTUAL_TRACKPAD) {
            twoFingerActive = true
            twoFingerScrolled = false
            pendingTwoFingerTap = false
            scrollAccumY = 0f
        }
        return emptyList()
    }

    fun onMove(
        x: Float,
        y: Float,
        timeMs: Long,
        pointerCount: Int = 1
    ): List<RemoteInputCommand> {
        val _unused = timeMs
        if (gestureCancelled || postTwoFingerCooldown) {
            lastX = x
            lastY = y
            return emptyList()
        }

        if (mode == TouchMode.DIRECT_TOUCH) {
            val (rx, ry) = mapViewportToRemote(x, y)
            cursorX = rx
            cursorY = ry
            val (xn, yn) = cursorNormalized()
            return listOf(RemoteInputCommand.Move(xn, yn))
        }

        if (pointerCount >= 2) {
            twoFingerActive = true
            val dy = y - lastY
            lastX = x
            lastY = y
            if (abs(y - downY) > tapSlopPx || twoFingerScrolled) {
                twoFingerScrolled = true
                pendingTwoFingerTap = false
                scrollAccumY += dy
                val stepPx = 28f
                val steps = (scrollAccumY / stepPx).toInt()
                if (steps != 0) {
                    scrollAccumY -= steps * stepPx
                    return listOf(RemoteInputCommand.Scroll(dx = 0, dy = steps.coerceIn(-12, 12)))
                }
            }
            return emptyList()
        }

        if (twoFingerActive || pendingTwoFingerTap) {
            lastX = x
            lastY = y
            return emptyList()
        }

        val distFromDown = hypot(x - downX, y - downY)
        if (!movedBeyondSlop && distFromDown <= tapSlopPx) {
            return emptyList()
        }
        if (!movedBeyondSlop) {
            movedBeyondSlop = true
            lastX = x
            lastY = y
        }

        val dx = x - lastX
        val dy = y - lastY
        lastX = x
        lastY = y
        if (dx == 0f && dy == 0f) return emptyList()

        val speed = hypot(dx, dy)
        val accel = (1.0f + (speed / 36f).coerceAtMost(1.35f)) * sensitivity
        cursorX = (cursorX + dx * accel).coerceIn(0f, (remoteWidth - 1).toFloat())
        cursorY = (cursorY + dy * accel).coerceIn(0f, (remoteHeight - 1).toFloat())

        val (xn, yn) = cursorNormalized()
        return listOf(RemoteInputCommand.Move(xn, yn))
    }

    fun onSecondaryUp(x: Float, y: Float, timeMs: Long): List<RemoteInputCommand> {
        val _unused = x + y
        if (gestureCancelled) return emptyList()
        if (twoFingerActive) {
            val elapsed = timeMs - downTimeMs
            if (!twoFingerScrolled && elapsed <= 300L) {
                pendingTwoFingerTap = true
            } else {
                postTwoFingerCooldown = true
            }
            twoFingerActive = false
            twoFingerScrolled = false
        }
        return emptyList()
    }

    fun onPrimaryUp(x: Float, y: Float, timeMs: Long): List<RemoteInputCommand> {
        if (gestureCancelled) {
            gestureCancelled = false
            postTwoFingerCooldown = false
            return emptyList()
        }
        if (mode == TouchMode.DIRECT_TOUCH) {
            val (rx, ry) = mapViewportToRemote(x, y)
            cursorX = rx
            cursorY = ry
            val (xn, yn) = cursorNormalized()
            val cmds = mutableListOf<RemoteInputCommand>(RemoteInputCommand.Move(xn, yn))
            if (draggingLeftButton) {
                draggingLeftButton = false
                cmds.add(RemoteInputCommand.Button(1, false))
            }
            return cmds
        }

        if (draggingLeftButton) {
            draggingLeftButton = false
            return listOf(RemoteInputCommand.Button(1, false))
        }

        if (postTwoFingerCooldown) {
            postTwoFingerCooldown = false
            pendingTwoFingerTap = false
            return emptyList()
        }

        val elapsed = timeMs - downTimeMs
        if (pendingTwoFingerTap || twoFingerActive) {
            val wasTap = (pendingTwoFingerTap || !twoFingerScrolled) && elapsed <= 300L
            pendingTwoFingerTap = false
            twoFingerActive = false
            twoFingerScrolled = false
            return if (wasTap) {
                listOf(
                    RemoteInputCommand.Button(3, true),
                    RemoteInputCommand.Button(3, false)
                )
            } else {
                emptyList()
            }
        }

        if (!movedBeyondSlop && elapsed <= 220L) {
            lastTapUpTimeMs = timeMs
            return listOf(
                RemoteInputCommand.Button(1, true),
                RemoteInputCommand.Button(1, false)
            )
        }
        return emptyList()
    }

    fun mapViewportToRemote(vx: Float, vy: Float): Pair<Float, Float> {
        val vw = viewWidth.toFloat()
        val vh = viewHeight.toFloat()
        val rw = remoteWidth.toFloat()
        val rh = remoteHeight.toFloat()

        val scale = minOf(vw / rw, vh / rh) * zoomFactor.coerceIn(1.0f, 4.0f)
        val drawnW = rw * scale
        val drawnH = rh * scale
        val offsetX = (vw - drawnW) * 0.5f
        val offsetY = (vh - drawnH) * 0.5f

        val rx = ((vx - offsetX) / scale).coerceIn(0f, (remoteWidth - 1).toFloat())
        val ry = ((vy - offsetY) / scale).coerceIn(0f, (remoteHeight - 1).toFloat())
        return rx to ry
    }
}
