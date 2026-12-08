// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.bridge

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import java.nio.ByteBuffer

interface TransferProgressListener {
    fun onProgress(doneBytes: Long, totalBytes: Long)
}

data class DesktopStreamInfo(
    val width: Int,
    val height: Int,
    val codecId: Int
)

data class ShellScreenSnapshot(
    val cols: Int,
    val rows: Int,
    val scrollbackLen: Int,
    val shellAlive: Boolean,
    val packedCells: IntArray,
    val metaOffset: Int = 4
)

object NativeBridge {
    private var loaded = false

    @Synchronized
    private fun ensureLoaded() {
        if (!loaded) {
            System.loadLibrary("banyux_remote_jni")
            loaded = true
        }
    }

    fun generateIdentityJson(): String {
        ensureLoaded()
        return nativeGenerateIdentityJson()
    }

    fun exportBdrkey(pkcs8Hex: String, knownHostsJson: String, passphrase: String): ByteArray {
        ensureLoaded()
        return nativeExportBdrkey(pkcs8Hex, knownHostsJson, passphrase)
    }

    fun importBdrkeyJson(blob: ByteArray, passphrase: String): String {
        ensureLoaded()
        return nativeImportBdrkeyJson(blob, passphrase)
    }

    fun pairBeginJson(
        endpoint: String,
        pkcs8Der: ByteArray,
        clientName: String,
        pairingCode: String
    ): String {
        ensureLoaded()
        return nativePairBeginJson(endpoint, pkcs8Der, clientName, pairingCode)
    }

    fun connectEndpoints(
        endpointsJson: String,
        pkcs8Der: ByteArray,
        expectedHostSpki: String,
        perAttemptTimeoutMs: Long = 1200L
    ): Long {
        ensureLoaded()
        return nativeConnectEndpoints(endpointsJson, pkcs8Der, expectedHostSpki, perAttemptTimeoutMs)
    }

    fun connectedEndpoint(handle: Long): String {
        ensureLoaded()
        return nativeConnectedEndpoint(handle)
    }

    fun isSessionAlive(handle: Long): Boolean {
        if (handle <= 0L) return false
        ensureLoaded()
        return nativeIsSessionAlive(handle)
    }

    fun openShell(handle: Long, cols: Int, rows: Int) {
        ensureLoaded()
        nativeOpenShell(handle, cols, rows)
    }

    fun shellWrite(handle: Long, data: ByteArray) {
        ensureLoaded()
        nativeShellWrite(handle, data)
    }

    fun shellSpecialKey(handle: Long, keyName: String, ctrl: Boolean, alt: Boolean) {
        ensureLoaded()
        nativeShellSpecialKey(handle, keyName, ctrl, alt)
    }

    fun shellResize(handle: Long, cols: Int, rows: Int) {
        ensureLoaded()
        nativeShellResize(handle, cols, rows)
    }

    fun shellSnapshotPacked(handle: Long, scrollOffset: Int): ShellScreenSnapshot {
        ensureLoaded()
        val raw = nativeShellSnapshotPacked(handle, scrollOffset)
        return ShellScreenSnapshot(
            cols = raw[0],
            rows = raw[1],
            scrollbackLen = raw[2],
            shellAlive = raw[3] != 0,
            packedCells = raw,
            metaOffset = 4
        )
    }

    fun startDesktopStream(
        handle: Long,
        codecId: Int,
        targetFps: Int,
        scalePercent: Int
    ): DesktopStreamInfo {
        ensureLoaded()
        val res = nativeStartDesktopStream(handle, codecId, targetFps, scalePercent)
        return DesktopStreamInfo(width = res[0], height = res[1], codecId = res[2])
    }

    fun stopDesktopStream(handle: Long) {
        if (!loaded || handle <= 0L) return
        runCatching { nativeStopDesktopStream(handle) }
    }

    fun pollDesktopFrame(handle: Long): ByteArray? {
        ensureLoaded()
        return nativePollDesktopFrame(handle)
    }

    fun waitForDesktopPacket(handle: Long, timeoutMs: Int): Boolean {
        ensureLoaded()
        return nativeWaitForDesktopPacket(handle, timeoutMs)
    }

    fun pollDirtyTilesBitmap(handle: Long, bitmap: Bitmap, waitMs: Int): Int {
        ensureLoaded()
        return nativePollDirtyTilesBitmap(handle, bitmap, waitMs)
    }

    fun syncCanvasToBitmap(handle: Long, bitmap: Bitmap): Int {
        ensureLoaded()
        return nativeSyncCanvasToBitmap(handle, bitmap)
    }

    fun getCanvasDimensions(handle: Long): Pair<Int, Int> {
        ensureLoaded()
        val dims = nativeGetCanvasDimensions(handle)
        return if (dims != null && dims.size >= 2) {
            dims[0] to dims[1]
        } else {
            0 to 0
        }
    }

    fun sendInputJson(handle: Long, jsonEvent: String) {
        ensureLoaded()
        nativeSendInputJson(handle, jsonEvent)
    }

    fun sendClipboardUtf8(handle: Long, text: String) {
        ensureLoaded()
        nativeSendClipboardUtf8(handle, text)
    }

    fun uploadFd(
        handle: Long,
        detachedFd: Int,
        filename: String,
        overwritePolicyCode: Int,
        scratchDir: String,
        listener: TransferProgressListener?
    ): String {
        ensureLoaded()
        return nativeUploadFd(handle, detachedFd, filename, overwritePolicyCode, scratchDir, listener)
    }

    fun downloadFd(
        handle: Long,
        remoteRelPath: String,
        detachedFd: Int,
        listener: TransferProgressListener?
    ): Long {
        ensureLoaded()
        return nativeDownloadFd(handle, remoteRelPath, detachedFd, listener)
    }

    fun cancelTransfer(handle: Long) {
        if (!loaded || handle <= 0L) return
        runCatching { nativeCancelTransfer(handle) }
    }

    fun disconnect(handle: Long) {
        if (!loaded || handle <= 0L) return
        runCatching { nativeDisconnect(handle) }
    }

    /**
     * Invoked from Rust `jni_bridge.rs` to decode `TILE_TURBOJPEG_444` sub-tiles using
     * Android's native `BitmapFactory` SIMD JPEG decoder into raw `[R, G, B, A]` bytes.
     */
    @JvmStatic
    fun decodeJpegTileRgba(jpegBytes: ByteArray, expectedW: Int, expectedH: Int): ByteArray? {
        val opts = BitmapFactory.Options().apply {
            inPreferredConfig = Bitmap.Config.ARGB_8888
            inScaled = false
            inPremultiplied = false
        }
        val bmp = BitmapFactory.decodeByteArray(jpegBytes, 0, jpegBytes.size, opts) ?: return null
        return try {
            if (bmp.width != expectedW || bmp.height != expectedH) {
                return null
            }
            val out = ByteArray(expectedW * expectedH * 4)
            bmp.copyPixelsToBuffer(ByteBuffer.wrap(out))
            out
        } finally {
            bmp.recycle()
        }
    }

    @JvmStatic
    private external fun nativeGenerateIdentityJson(): String

    @JvmStatic
    private external fun nativeExportBdrkey(
        pkcs8Hex: String,
        knownHostsJson: String,
        passphrase: String
    ): ByteArray

    @JvmStatic
    private external fun nativeImportBdrkeyJson(blob: ByteArray, passphrase: String): String

    @JvmStatic
    private external fun nativePairBeginJson(
        endpoint: String,
        pkcs8Der: ByteArray,
        clientName: String,
        pairingCode: String
    ): String

    @JvmStatic
    private external fun nativeConnectEndpoints(
        endpointsJson: String,
        pkcs8Der: ByteArray,
        expectedHostSpki: String,
        perAttemptTimeoutMs: Long
    ): Long

    @JvmStatic
    private external fun nativeConnectedEndpoint(handle: Long): String

    @JvmStatic
    private external fun nativeIsSessionAlive(handle: Long): Boolean

    @JvmStatic
    private external fun nativeOpenShell(handle: Long, cols: Int, rows: Int)

    @JvmStatic
    private external fun nativeShellWrite(handle: Long, data: ByteArray)

    @JvmStatic
    private external fun nativeShellSpecialKey(
        handle: Long,
        keyName: String,
        ctrl: Boolean,
        alt: Boolean
    )

    @JvmStatic
    private external fun nativeShellResize(handle: Long, cols: Int, rows: Int)

    @JvmStatic
    private external fun nativeShellSnapshotPacked(handle: Long, scrollOffset: Int): IntArray

    @JvmStatic
    private external fun nativeStartDesktopStream(
        handle: Long,
        codecId: Int,
        targetFps: Int,
        scalePercent: Int
    ): IntArray

    @JvmStatic
    private external fun nativeStopDesktopStream(handle: Long)

    @JvmStatic
    private external fun nativePollDesktopFrame(handle: Long): ByteArray?

    @JvmStatic
    private external fun nativeWaitForDesktopPacket(handle: Long, timeoutMs: Int): Boolean

    @JvmStatic
    private external fun nativePollDirtyTilesBitmap(handle: Long, bitmap: Bitmap, waitMs: Int): Int

    @JvmStatic
    private external fun nativeSyncCanvasToBitmap(handle: Long, bitmap: Bitmap): Int

    @JvmStatic
    private external fun nativeGetCanvasDimensions(handle: Long): IntArray?

    @JvmStatic
    private external fun nativeSendInputJson(handle: Long, jsonEvent: String)

    @JvmStatic
    private external fun nativeSendClipboardUtf8(handle: Long, text: String)

    @JvmStatic
    private external fun nativeUploadFd(
        handle: Long,
        detachedFd: Int,
        filename: String,
        overwritePolicyCode: Int,
        scratchDir: String,
        listener: TransferProgressListener?
    ): String

    @JvmStatic
    private external fun nativeDownloadFd(
        handle: Long,
        remoteRelPath: String,
        detachedFd: Int,
        listener: TransferProgressListener?
    ): Long

    @JvmStatic
    private external fun nativeCancelTransfer(handle: Long)

    @JvmStatic
    private external fun nativeDisconnect(handle: Long)
}
