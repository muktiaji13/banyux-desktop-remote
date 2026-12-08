// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.view.Surface

/**
 * Buffers the initial H.264 SPS+PPS+IDR keyframe (and up to 48 subsequent delta P-frames)
 * while `SurfaceView` is completing layout so Frame #1 is never lost on startup or codec switch.
 */
class H264KeyframeLatch(private val maxPendingDeltas: Int = 48) {
    private val pending = ArrayDeque<ByteArray>()
    private var hasKeyframe = false

    @Synchronized
    fun reset() {
        pending.clear()
        hasKeyframe = false
    }

    @Synchronized
    fun onIncomingH264Packet(
        framedPacket: ByteArray,
        isKeyframe: Boolean,
        surfaceReady: Boolean
    ): List<ByteArray> {
        if (isKeyframe) {
            pending.clear()
            pending.addLast(framedPacket)
            hasKeyframe = true
        } else if (hasKeyframe && pending.size <= maxPendingDeltas) {
            pending.addLast(framedPacket)
        } else if (!hasKeyframe && surfaceReady) {
            return listOf(framedPacket)
        }

        if (!surfaceReady || pending.isEmpty()) {
            return emptyList()
        }
        val out = pending.toList()
        pending.clear()
        hasKeyframe = false
        return out
    }
}

/**
 * Hardware-accelerated H.264 Annex-B decoder using Android's `MediaCodec` (`video/avc`),
 * rendering directly onto `SurfaceView` with low-latency mode on Android 11+.
 */
class H264SurfaceDecoder {

    private var codec: MediaCodec? = null
    private var configuredWidth: Int = 0
    private var configuredHeight: Int = 0
    private var boundSurface: Surface? = null
    private var presentationUs: Long = 0L

    @Synchronized
    fun ensureConfigured(surface: Surface, width: Int, height: Int): Boolean {
        if (!surface.isValid || width <= 0 || height <= 0) return false
        if (codec != null && boundSurface === surface && configuredWidth == width && configuredHeight == height) {
            return true
        }
        release()
        return runCatching {
            val dec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
            val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
            }
            dec.configure(format, surface, null, 0)
            dec.start()
            codec = dec
            boundSurface = surface
            configuredWidth = width
            configuredHeight = height
            presentationUs = 0L
            true
        }.getOrDefault(false)
    }

    @Synchronized
    fun decodeAnnexBNal(nalBytes: ByteArray, offset: Int, length: Int, isKeyframe: Boolean) {
        val dec = codec ?: return
        if (length <= 0) return
        runCatching {
            drainOutputs(dec)
            val maxAttempts = if (isKeyframe) 4 else 1
            for (attempt in 0 until maxAttempts) {
                val inIdx = dec.dequeueInputBuffer(10_000L)
                if (inIdx >= 0) {
                    val inBuf = dec.getInputBuffer(inIdx)
                    if (inBuf != null && inBuf.remaining() >= length) {
                        inBuf.clear()
                        inBuf.put(nalBytes, offset, length)
                        val flags = if (isKeyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                        presentationUs += 33_333L
                        dec.queueInputBuffer(inIdx, 0, length, presentationUs, flags)
                    } else {
                        dec.queueInputBuffer(inIdx, 0, 0, presentationUs, 0)
                    }
                    break
                }
                drainOutputs(dec)
            }
            drainOutputs(dec)
        }
    }

    private fun drainOutputs(dec: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        while (true) {
            val outIdx = dec.dequeueOutputBuffer(info, 0L)
            if (outIdx >= 0) {
                dec.releaseOutputBuffer(outIdx, true)
            } else {
                break
            }
        }
    }

    @Synchronized
    fun release() {
        val dec = codec ?: return
        codec = null
        boundSurface = null
        configuredWidth = 0
        configuredHeight = 0
        runCatching { dec.stop() }
        runCatching { dec.release() }
    }
}
