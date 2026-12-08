// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.content.Context
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.util.TypedValue
import android.view.Gravity
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView

object StitchTheme {
    const val BG_CANVAS = 0xFF0B1220.toInt()
    const val BG_SURFACE = 0xFF0F172A.toInt()
    const val BG_ELEVATED = 0xFF1E293B.toInt()
    const val BORDER_SLATE = 0xFF334155.toInt()
    const val ACCENT_CYAN = 0xFF38BDF8.toInt()
    const val PRIMARY_BLUE = 0xFF2563EB.toInt()
    const val TEXT_PRIMARY = 0xFFF8FAFC.toInt()
    const val TEXT_MUTED = 0xFF94A3B8.toInt()
    const val SUCCESS_GREEN = 0xFF22C55E.toInt()
    const val WARNING_AMBER = 0xFFF59E0B.toInt()
    const val DANGER_RED = 0xFFDC2626.toInt()

    fun dp(context: Context, value: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            context.resources.displayMetrics
        ).toInt()

    fun roundedBg(
        context: Context,
        fillColor: Int,
        radiusDp: Int = 12,
        strokeColor: Int = 0,
        strokeDp: Int = 1
    ): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(context, radiusDp).toFloat()
        setColor(fillColor)
        if (strokeColor != 0) {
            setStroke(dp(context, strokeDp).coerceAtLeast(1), strokeColor)
        }
    }

    fun cardContainer(context: Context): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        background = roundedBg(context, BG_SURFACE, radiusDp = 14, strokeColor = BG_ELEVATED)
        val pad = dp(context, 14)
        setPadding(pad, pad, pad, pad)
    }

    fun titleText(context: Context, text: String, sizeSp: Float = 16f): TextView =
        TextView(context).apply {
            this.text = text
            setTextColor(TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp)
            typeface = Typeface.DEFAULT_BOLD
        }

    fun bodyText(context: Context, text: String, sizeSp: Float = 13f, mono: Boolean = false): TextView =
        TextView(context).apply {
            this.text = text
            setTextColor(TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp)
            if (mono) {
                typeface = Typeface.MONOSPACE
            }
        }

    fun inputField(context: Context, hintText: String, mono: Boolean = false): EditText =
        EditText(context).apply {
            hint = hintText
            setHintTextColor(TEXT_MUTED)
            setTextColor(TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            isSingleLine = true
            if (mono) {
                typeface = Typeface.MONOSPACE
            }
            background = roundedBg(context, BG_CANVAS, radiusDp = 10, strokeColor = BORDER_SLATE)
            val padH = dp(context, 12)
            val padV = dp(context, 10)
            setPadding(padH, padV, padH, padV)
        }

    fun actionButton(
        context: Context,
        label: String,
        bgColor: Int = PRIMARY_BLUE,
        textColor: Int = TEXT_PRIMARY,
        compact: Boolean = false
    ): Button = Button(context).apply {
        text = label
        isAllCaps = false
        setTextColor(textColor)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, if (compact) 12f else 13.5f)
        typeface = Typeface.DEFAULT_BOLD
        gravity = Gravity.CENTER
        minHeight = 0
        minimumHeight = 0
        minWidth = 0
        minimumWidth = 0
        background = roundedBg(context, bgColor, radiusDp = if (compact) 8 else 10)
        val padH = dp(context, if (compact) 10 else 14)
        val padV = dp(context, if (compact) 7 else 10)
        setPadding(padH, padV, padH, padV)
    }
}
