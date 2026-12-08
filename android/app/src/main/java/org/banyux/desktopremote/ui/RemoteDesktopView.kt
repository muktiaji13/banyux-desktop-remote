// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import org.banyux.desktopremote.input.RemoteInputCommand
import org.banyux.desktopremote.input.TouchMode
import org.banyux.desktopremote.input.TrackpadGestureEngine
import java.nio.ByteBuffer
import kotlin.math.roundToInt

class RemoteDesktopView(
    context: Context,
    private val onInputCommands: (List<RemoteInputCommand>) -> Unit
) : FrameLayout(context) {

    val gestureEngine = TrackpadGestureEngine(
        tapSlopPx = StitchTheme.dp(context, 10).toFloat(),
        sensitivity = 1.45f
    )

    var viewOnly: Boolean = false
    var activeCodecId: Int = 1 // 1 = DirtyTiles, 2 = OpenH264

    @Volatile
    var availableSurface: Surface? = null
        private set

    private var remoteW: Int = 1280
    private var remoteH: Int = 720
    private var tileBitmap: Bitmap? = null
    private val bitmapLock = Any()

    private var zoomFactor: Float = 1.0f
    private var lastMoveSendMs: Long = 0L

    // Keep INVISIBLE (never GONE) when inactive so SurfaceHolder creates the hardware Surface upfront!
    private val h264SurfaceView = SurfaceView(context).apply {
        visibility = View.INVISIBLE
        holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) {
                availableSurface = holder.surface
            }

            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
                availableSurface = holder.surface
            }

            override fun surfaceDestroyed(holder: SurfaceHolder) {
                availableSurface = null
            }
        })
    }

    private val overlayCanvasView = object : View(context) {
        private val bmpPaint = Paint(Paint.FILTER_BITMAP_FLAG)
        private val cursorFillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = StitchTheme.ACCENT_CYAN
        }
        private val cursorStrokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = StitchTheme.dp(context, 2).toFloat()
            color = StitchTheme.BG_CANVAS
        }
        private val dstRect = RectF()
        private val cursorPath = Path()

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val vw = width.toFloat().coerceAtLeast(1f)
            val vh = height.toFloat().coerceAtLeast(1f)
            val rw = remoteW.toFloat().coerceAtLeast(1f)
            val rh = remoteH.toFloat().coerceAtLeast(1f)

            val fitScale = minOf(vw / rw, vh / rh) * zoomFactor
            val drawnW = rw * fitScale
            val drawnH = rh * fitScale
            val left = (vw - drawnW) * 0.5f
            val top = (vh - drawnH) * 0.5f
            dstRect.set(left, top, left + drawnW, top + drawnH)

            if (activeCodecId == 1) {
                canvas.drawColor(StitchTheme.BG_CANVAS)
                synchronized(bitmapLock) {
                    val bmp = tileBitmap
                    if (bmp != null && !bmp.isRecycled) {
                        canvas.drawBitmap(bmp, null, dstRect, bmpPaint)
                    }
                }
            } else {
                canvas.drawColor(Color.TRANSPARENT)
            }

            if (!viewOnly && gestureEngine.mode == TouchMode.VIRTUAL_TRACKPAD) {
                val (cx, cy) = gestureEngine.cursorPosition()
                val px = left + (cx / rw) * drawnW
                val py = top + (cy / rh) * drawnH
                val sz = StitchTheme.dp(context, 16).toFloat()
                cursorPath.reset()
                cursorPath.moveTo(px, py)
                cursorPath.lineTo(px, py + sz)
                cursorPath.lineTo(px + sz * 0.32f, py + sz * 0.74f)
                cursorPath.lineTo(px + sz * 0.72f, py + sz * 0.74f)
                cursorPath.close()
                canvas.drawPath(cursorPath, cursorFillPaint)
                canvas.drawPath(cursorPath, cursorStrokePaint)
            }
        }
    }

    private val pinchDetector = ScaleGestureDetector(
        context,
        object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScaleBegin(detector: ScaleGestureDetector): Boolean {
                gestureEngine.cancelGestureForPinch()
                return true
            }

            override fun onScale(detector: ScaleGestureDetector): Boolean {
                if (detector.currentSpan > StitchTheme.dp(context, 72)) {
                    zoomFactor = (zoomFactor * detector.scaleFactor).coerceIn(1.0f, 4.0f)
                    gestureEngine.zoomFactor = zoomFactor
                    updateH264SurfaceViewport()
                    overlayCanvasView.invalidate()
                }
                return true
            }
        }
    )

    init {
        setBackgroundColor(StitchTheme.BG_CANVAS)
        addView(
            h264SurfaceView,
            LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT, Gravity.CENTER)
        )
        overlayCanvasView.setBackgroundColor(Color.TRANSPARENT)
        addView(
            overlayCanvasView,
            LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
        )
    }

    fun resetZoom() {
        zoomFactor = 1.0f
        gestureEngine.zoomFactor = 1.0f
        updateH264SurfaceViewport()
        overlayCanvasView.invalidate()
    }

    fun configureStreamGeometry(width: Int, height: Int, codecId: Int) {
        remoteW = width.coerceAtLeast(1)
        remoteH = height.coerceAtLeast(1)
        activeCodecId = codecId
        if (codecId == 1) {
            obtainOrResizeTileBitmap(remoteW, remoteH)
        }
        gestureEngine.setRemoteDimensions(remoteW, remoteH)
        h264SurfaceView.visibility = if (codecId == 2) View.VISIBLE else View.INVISIBLE
        updateH264SurfaceViewport()
        overlayCanvasView.invalidate()
    }

    fun obtainOrResizeTileBitmap(width: Int, height: Int): Bitmap {
        val w = width.coerceAtLeast(1)
        val h = height.coerceAtLeast(1)
        synchronized(bitmapLock) {
            var bmp = tileBitmap
            if (bmp == null || bmp.isRecycled || bmp.width != w || bmp.height != h) {
                bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
                tileBitmap = bmp
            }
            return bmp
        }
    }

    fun notifyDirtyBitmapUpdated() {
        postInvalidateOnAnimation()
        overlayCanvasView.postInvalidateOnAnimation()
    }

    private fun updateH264SurfaceViewport() {
        val vw = width.toFloat()
        val vh = height.toFloat()
        if (vw <= 0f || vh <= 0f) return
        val rw = remoteW.toFloat().coerceAtLeast(1f)
        val rh = remoteH.toFloat().coerceAtLeast(1f)
        val fitScale = minOf(vw / rw, vh / rh)
        val baseW = (rw * fitScale).roundToInt().coerceAtLeast(1)
        val baseH = (rh * fitScale).roundToInt().coerceAtLeast(1)
        val lp = h264SurfaceView.layoutParams as? LayoutParams ?: return
        if (lp.width != baseW || lp.height != baseH) {
            lp.width = baseW
            lp.height = baseH
            lp.gravity = Gravity.CENTER
            h264SurfaceView.layoutParams = lp
        }
        h264SurfaceView.scaleX = zoomFactor
        h264SurfaceView.scaleY = zoomFactor
    }

    fun updateDirtyTilesRgba(width: Int, height: Int, framedBytes: ByteArray, headerOffset: Int = 8) {
        val needed = width * height * 4
        if (framedBytes.size - headerOffset < needed) return
        synchronized(bitmapLock) {
            var bmp = tileBitmap
            if (bmp == null || bmp.isRecycled || bmp.width != width || bmp.height != height) {
                bmp = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
                tileBitmap = bmp
            }
            bmp.copyPixelsFromBuffer(ByteBuffer.wrap(framedBytes, headerOffset, needed))
        }
        if (remoteW != width || remoteH != height) {
            remoteW = width
            remoteH = height
            gestureEngine.setRemoteDimensions(width, height)
        }
        postInvalidateOnAnimation()
        overlayCanvasView.postInvalidateOnAnimation()
    }

    fun releaseBitmaps() {
        synchronized(bitmapLock) {
            // Drop reference without manual recycle() so ART NativeAllocationRegistry frees pixels
            // only after any concurrent JNI AndroidBitmap_lockPixels call finishes safely.
            tileBitmap = null
        }
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        gestureEngine.setViewport(w, h)
        post { updateH264SurfaceViewport() }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.pointerCount >= 2) {
            pinchDetector.onTouchEvent(event)
            if (pinchDetector.isInProgress) {
                gestureEngine.cancelGestureForPinch()
                return true
            }
        }
        if (viewOnly) return true

        val now = event.eventTime
        val cmds: List<RemoteInputCommand> = when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> gestureEngine.onPrimaryDown(event.x, event.y, now)
            MotionEvent.ACTION_POINTER_DOWN -> {
                val idx = event.actionIndex
                gestureEngine.onSecondaryDown(event.getX(idx), event.getY(idx), now)
            }
            MotionEvent.ACTION_MOVE -> {
                val raw = gestureEngine.onMove(event.x, event.y, now, event.pointerCount)
                overlayCanvasView.invalidate()
                val wallNow = SystemClock.uptimeMillis()
                if (raw.size == 1 && raw[0] is RemoteInputCommand.Move) {
                    if (wallNow - lastMoveSendMs < 16L) {
                        emptyList()
                    } else {
                        lastMoveSendMs = wallNow
                        raw
                    }
                } else {
                    raw
                }
            }
            MotionEvent.ACTION_POINTER_UP -> {
                val idx = event.actionIndex
                gestureEngine.onSecondaryUp(event.getX(idx), event.getY(idx), now)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                val up = gestureEngine.onPrimaryUp(event.x, event.y, now)
                overlayCanvasView.invalidate()
                up
            }
            else -> emptyList()
        }

        if (cmds.isNotEmpty()) {
            onInputCommands(cmds)
        }
        return true
    }
}
