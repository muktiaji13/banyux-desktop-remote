// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.text.InputType
import android.util.TypedValue
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import org.banyux.desktopremote.bridge.ShellScreenSnapshot
import kotlin.math.abs
import kotlin.math.floor

class AnsiTerminalView(
    context: Context,
    private val onSendBytes: (ByteArray) -> Unit,
    private val onSendSpecialKey: (String, Boolean, Boolean) -> Unit,
    private val onGridResized: (Int, Int) -> Unit,
    private val onLatchedModifiersConsumed: () -> Unit
) : View(context) {

    var latchedCtrl: Boolean = false
    var latchedAlt: Boolean = false
    var scrollOffsetLines: Int = 0
        private set

    private var fontSizeSp: Float = 13.5f
    private var charWidthPx: Float = 18f
    private var charHeightPx: Float = 34f
    private var charBaselinePx: Float = 27f

    private var gridCols: Int = 80
    private var gridRows: Int = 24
    private var latestSnapshot: ShellScreenSnapshot? = null

    private val bgPaint = Paint().apply {
        style = Paint.Style.FILL
    }
    private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = Typeface.MONOSPACE
        color = StitchTheme.TEXT_PRIMARY
    }
    private val cursorPaint = Paint().apply {
        style = Paint.Style.FILL
        color = StitchTheme.ACCENT_CYAN
    }

    private var touchLastY = 0f
    private var touchMoved = false
    private var scrollPixelAccum = 0f

    private val scaleDetector = ScaleGestureDetector(
        context,
        object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScale(detector: ScaleGestureDetector): Boolean {
                val nextSp = (fontSizeSp * detector.scaleFactor).coerceIn(10f, 22f)
                if (abs(nextSp - fontSizeSp) >= 0.25f) {
                    setFontSizeSp(nextSp)
                }
                return true
            }
        }
    )

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        setBackgroundColor(StitchTheme.BG_CANVAS)
        recomputeFontMetrics()
    }

    fun currentDimensions(): Pair<Int, Int> = gridCols to gridRows

    fun currentFontSp(): Float = fontSizeSp

    fun setFontSizeSp(newSp: Float) {
        fontSizeSp = newSp.coerceIn(10f, 22f)
        recomputeFontMetrics()
        recomputeGridSizeAndNotify(width, height)
        invalidate()
    }

    fun updateSnapshot(snapshot: ShellScreenSnapshot) {
        latestSnapshot = snapshot
        if (scrollOffsetLines > snapshot.scrollbackLen) {
            scrollOffsetLines = snapshot.scrollbackLen
        }
        invalidate()
    }

    fun resetScrollbackToLive() {
        if (scrollOffsetLines != 0) {
            scrollOffsetLines = 0
            invalidate()
        }
    }

    fun showKeyboard() {
        requestFocus()
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        imm?.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT)
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or
            InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or
            InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_ACTION_NONE

        return object : BaseInputConnection(this, false) {
            override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
                val s = text?.toString().orEmpty()
                if (s.isNotEmpty()) {
                    handleCommittedText(s)
                }
                return true
            }

            override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                if (beforeLength > 0) {
                    repeat(beforeLength) {
                        resetScrollbackToLive()
                        onSendSpecialKey("BS", false, false)
                    }
                    return true
                }
                return super.deleteSurroundingText(beforeLength, afterLength)
            }

            override fun sendKeyEvent(event: KeyEvent): Boolean {
                if (event.action == KeyEvent.ACTION_DOWN) {
                    if (handleHardwareKeyDown(event.keyCode, event)) {
                        return true
                    }
                }
                return super.sendKeyEvent(event)
            }
        }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (handleHardwareKeyDown(keyCode, event)) {
            return true
        }
        return super.onKeyDown(keyCode, event)
    }

    private fun handleCommittedText(text: String) {
        resetScrollbackToLive()
        val normalized = ShellInputNormalizer.normalizeCommittedText(text)
        if ((latchedCtrl || latchedAlt) && normalized.length == 1) {
            val ctrl = latchedCtrl
            val alt = latchedAlt
            latchedCtrl = false
            latchedAlt = false
            onLatchedModifiersConsumed()
            onSendSpecialKey(normalized, ctrl, alt)
        } else {
            onSendBytes(normalized.encodeToByteArray())
        }
    }

    private fun handleHardwareKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        resetScrollbackToLive()
        val ctrl = latchedCtrl || event.isCtrlPressed
        val alt = latchedAlt || event.isAltPressed
        val special: String? = when (keyCode) {
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> "ENTER"
            KeyEvent.KEYCODE_DEL -> "BS"
            KeyEvent.KEYCODE_FORWARD_DEL -> "DEL"
            KeyEvent.KEYCODE_TAB -> "TAB"
            KeyEvent.KEYCODE_ESCAPE -> "ESC"
            KeyEvent.KEYCODE_DPAD_UP -> "UP"
            KeyEvent.KEYCODE_DPAD_DOWN -> "DOWN"
            KeyEvent.KEYCODE_DPAD_LEFT -> "LEFT"
            KeyEvent.KEYCODE_DPAD_RIGHT -> "RIGHT"
            KeyEvent.KEYCODE_MOVE_HOME -> "HOME"
            KeyEvent.KEYCODE_MOVE_END -> "END"
            KeyEvent.KEYCODE_PAGE_UP -> "PGUP"
            KeyEvent.KEYCODE_PAGE_DOWN -> "PGDN"
            else -> null
        }
        if (special != null) {
            clearLatchedIfAny()
            onSendSpecialKey(special, ctrl, alt)
            return true
        }

        val unicode = event.unicodeChar
        if (unicode != 0) {
            val chStr = String(Character.toChars(unicode))
            clearLatchedIfAny()
            if (ctrl || alt) {
                onSendSpecialKey(chStr, ctrl, alt)
            } else {
                onSendBytes(chStr.encodeToByteArray())
            }
            return true
        }
        if (ctrl && keyCode in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z) {
            val ch = ('a'.code + (keyCode - KeyEvent.KEYCODE_A)).toChar().toString()
            clearLatchedIfAny()
            onSendSpecialKey(ch, true, alt)
            return true
        }
        return false
    }

    private fun clearLatchedIfAny() {
        if (latchedCtrl || latchedAlt) {
            latchedCtrl = false
            latchedAlt = false
            onLatchedModifiersConsumed()
        }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        scaleDetector.onTouchEvent(event)
        if (scaleDetector.isInProgress) {
            touchMoved = true
            return true
        }
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                touchLastY = event.y
                touchMoved = false
                scrollPixelAccum = 0f
            }
            MotionEvent.ACTION_MOVE -> {
                val dy = event.y - touchLastY
                if (abs(dy) > StitchTheme.dp(context, 4)) {
                    touchMoved = true
                }
                touchLastY = event.y
                if (touchMoved && charHeightPx > 1f) {
                    scrollPixelAccum += dy
                    val deltaLines = (scrollPixelAccum / charHeightPx).toInt()
                    if (deltaLines != 0) {
                        scrollPixelAccum -= deltaLines * charHeightPx
                        val maxSb = latestSnapshot?.scrollbackLen ?: 0
                        scrollOffsetLines = (scrollOffsetLines + deltaLines).coerceIn(0, maxSb)
                        invalidate()
                    }
                }
            }
            MotionEvent.ACTION_UP -> {
                if (!touchMoved) {
                    showKeyboard()
                }
            }
        }
        return true
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        recomputeGridSizeAndNotify(w, h)
    }

    private fun recomputeFontMetrics() {
        textPaint.textSize = TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_SP,
            fontSizeSp,
            resources.displayMetrics
        )
        charWidthPx = textPaint.measureText("M").coerceAtLeast(6f)
        val fm = textPaint.fontMetrics
        charHeightPx = (fm.descent - fm.ascent + fm.leading + 2f).coerceAtLeast(10f)
        charBaselinePx = -fm.ascent + 1f
    }

    private fun recomputeGridSizeAndNotify(w: Int, h: Int) {
        if (w <= 0 || h <= 0) return
        val newCols = floor(w / charWidthPx).toInt().coerceIn(20, 300)
        val newRows = floor(h / charHeightPx).toInt().coerceIn(6, 160)
        if (newCols != gridCols || newRows != gridRows) {
            gridCols = newCols
            gridRows = newRows
            onGridResized(newCols, newRows)
        }
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        canvas.drawColor(StitchTheme.BG_CANVAS)

        val snap = latestSnapshot ?: return
        val cols = snap.cols
        val rows = snap.rows
        val buf = snap.packedCells
        val base = snap.metaOffset
        val chBuf = CharArray(2)

        for (r in 0 until rows) {
            val top = r * charHeightPx
            val bot = top + charHeightPx
            val baseline = top + charBaselinePx

            for (c in 0 until cols) {
                val idx = base + (r * cols + c) * 4
                if (idx + 3 >= buf.size) break
                val cp = buf[idx]
                val fg = buf[idx + 1]
                val bg = buf[idx + 2]
                val flags = buf[idx + 3]

                val left = c * charWidthPx
                val right = left + charWidthPx

                val isCursor = (flags and 0x80) != 0
                if (isCursor) {
                    canvas.drawRect(left, top, right, bot, cursorPaint)
                } else if (bg != StitchTheme.BG_CANVAS) {
                    bgPaint.color = bg
                    canvas.drawRect(left, top, right, bot, bgPaint)
                }

                if (cp > 0x20) {
                    textPaint.color = if (isCursor) StitchTheme.BG_CANVAS else fg
                    textPaint.isFakeBoldText = (flags and 0x01) != 0
                    textPaint.isUnderlineText = (flags and 0x02) != 0
                    val count = Character.toChars(cp, chBuf, 0)
                    canvas.drawText(chBuf, 0, count, left, baseline, textPaint)
                }
            }
        }
    }
}
