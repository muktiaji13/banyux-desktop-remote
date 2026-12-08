// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote

import org.banyux.desktopremote.input.DesktopInputFormatter
import org.banyux.desktopremote.input.RemoteInputCommand
import org.banyux.desktopremote.input.TouchMode
import org.banyux.desktopremote.input.TrackpadGestureEngine
import org.banyux.desktopremote.net.OverlayDetector
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TrackpadAndOverlayTest {

    @Test
    fun cgnatTailscaleAddressesAreDetectedAccurately() {
        assertTrue(OverlayDetector.isOverlayIp("100.64.0.1:49420"))
        assertTrue(OverlayDetector.isOverlayIp("100.101.55.12"))
        assertTrue(OverlayDetector.isOverlayIp("100.127.255.254:49420"))
        assertTrue(OverlayDetector.isOverlayIp("[fd7a:115c:a1e0::1]:49420"))

        assertFalse(OverlayDetector.isOverlayIp("100.63.255.1:49420"))
        assertFalse(OverlayDetector.isOverlayIp("100.128.0.1:49420"))
        assertFalse(OverlayDetector.isOverlayIp("192.168.1.20:49420"))
    }

    @Test
    fun endpointOrderingPrefersLanOnWifiAndOverlayOnCellularVpn() {
        val raw = listOf("100.101.2.3:49420", "192.168.1.20:49420")

        val onWifi = OverlayDetector.orderEndpointsForCurrentNetwork(
            endpoints = raw,
            hasWifi = true,
            hasVpn = true
        )
        assertEquals(listOf("192.168.1.20:49420", "100.101.2.3:49420"), onWifi)

        val onCellularVpn = OverlayDetector.orderEndpointsForCurrentNetwork(
            endpoints = raw,
            hasWifi = false,
            hasVpn = true
        )
        assertEquals(listOf("100.101.2.3:49420", "192.168.1.20:49420"), onCellularVpn)
    }

    @Test
    fun tapWithMinorFingerJitterEmitsStationaryLeftClick() {
        val engine = TrackpadGestureEngine(tapSlopPx = 12f, sensitivity = 1.4f)
        engine.setRemoteDimensions(1920, 1080)
        engine.setViewport(1080, 2400)
        engine.mode = TouchMode.VIRTUAL_TRACKPAD

        val startCursor = engine.cursorPosition()
        assertEquals(emptyList<RemoteInputCommand>(), engine.onPrimaryDown(100f, 100f, 0L))
        assertEquals(emptyList<RemoteInputCommand>(), engine.onMove(104f, 103f, 60L, pointerCount = 1))
        val upCmds = engine.onPrimaryUp(104f, 103f, 110L)

        assertEquals(startCursor, engine.cursorPosition())
        assertEquals(
            listOf(
                RemoteInputCommand.Button(button = 1, pressed = true),
                RemoteInputCommand.Button(button = 1, pressed = false)
            ),
            upCmds
        )
    }

    @Test
    fun twoFingerTapEmitsRightClickAndTwoFingerDragEmitsScroll() {
        val engine = TrackpadGestureEngine(tapSlopPx = 12f, sensitivity = 1.4f)
        engine.setRemoteDimensions(1920, 1080)
        engine.setViewport(1080, 2400)

        val before = engine.cursorPosition()
        engine.onPrimaryDown(200f, 200f, 0L)
        engine.onSecondaryDown(260f, 210f, 20L)
        val rightClick = engine.onSecondaryUp(261f, 211f, 90L) + engine.onPrimaryUp(201f, 201f, 100L)
        assertEquals(before, engine.cursorPosition())
        assertEquals(
            listOf(
                RemoteInputCommand.Button(button = 3, pressed = true),
                RemoteInputCommand.Button(button = 3, pressed = false)
            ),
            rightClick
        )

        // Two-finger vertical drag emits scroll without moving cursor
        engine.onPrimaryDown(200f, 300f, 200L)
        engine.onSecondaryDown(260f, 300f, 210L)
        val scrollCmds = engine.onMove(200f, 380f, 260L, pointerCount = 2)
        engine.onSecondaryUp(260f, 380f, 300L)
        engine.onPrimaryUp(200f, 380f, 310L)

        assertEquals(before, engine.cursorPosition())
        assertTrue(scrollCmds.any { it is RemoteInputCommand.Scroll && it.dy != 0 })
    }

    @Test
    fun directTouchLetterboxClampsToNormalizedBounds() {
        val engine = TrackpadGestureEngine(tapSlopPx = 12f, sensitivity = 1.4f)
        engine.setRemoteDimensions(1920, 1080) // 16:9
        engine.setViewport(1080, 1920)         // portrait phone: letterboxed top & bottom!
        engine.mode = TouchMode.DIRECT_TOUCH

        // Touch in top black letterbox bar (y = 5f) -> yNorm must clamp to 0
        val topCmds = engine.onPrimaryDown(540f, 5f, 0L)
        val topMove = topCmds.first() as RemoteInputCommand.Move
        assertTrue(topMove.xNorm in 32700..32830)
        assertEquals(0, topMove.yNorm)
        engine.onPrimaryUp(540f, 5f, 40L)

        // Touch below bottom black letterbox bar (y = 1915f) & right edge -> clamp to 65535
        val botCmds = engine.onPrimaryDown(1200f, 1915f, 100L)
        val botMove = botCmds.first() as RemoteInputCommand.Move
        assertEquals(65535, botMove.xNorm)
        assertEquals(65535, botMove.yNorm)
        engine.onPrimaryUp(1200f, 1915f, 140L)

        // When pinch-zoomed 2.0x around center, touching (270f, 960f) maps to x = 25% of 1920 (~16384), NOT 25% unzoomed!
        engine.zoomFactor = 2.0f
        val zoomedCmds = engine.onPrimaryDown(270f, 960f, 200L)
        val zoomedMove = zoomedCmds.first() as RemoteInputCommand.Move
        assertTrue("Expected zoomed xNorm near 24576, got ${zoomedMove.xNorm}", zoomedMove.xNorm in 24000..25200)
        engine.onPrimaryUp(270f, 960f, 230L)
    }

    @Test
    fun twoFingerSequentialLiftAndPinchCancelPreventSpuriousScrollOrClick() {
        val engine = TrackpadGestureEngine(tapSlopPx = 12f, sensitivity = 1.4f)
        engine.setRemoteDimensions(1920, 1080)
        engine.setViewport(1080, 2400)

        // 1. Two-finger scroll followed by lifting 1 finger while other finger shifts coordinates must NOT emit extra scroll jump
        engine.onPrimaryDown(200f, 300f, 0L)
        engine.onSecondaryDown(260f, 300f, 10L)
        val initialScroll = engine.onMove(200f, 360f, 40L, pointerCount = 2)
        assertTrue(initialScroll.any { it is RemoteInputCommand.Scroll })

        // Secondary finger lifts -> remaining single-finger coordinates jump to (260f, 520f) before lifting
        engine.onSecondaryUp(260f, 360f, 60L)
        val afterSecondaryLift = engine.onMove(260f, 520f, 80L, pointerCount = 1)
        assertFalse(
            "Single remaining finger after 2-finger release must NOT fire spurious Scroll",
            afterSecondaryLift.any { it is RemoteInputCommand.Scroll }
        )
        assertEquals(emptyList<RemoteInputCommand>(), engine.onPrimaryUp(260f, 520f, 100L))

        // 2. Active pinch-zoom cancels tap/right-click/scroll emission
        engine.onPrimaryDown(300f, 300f, 200L)
        engine.onSecondaryDown(400f, 400f, 210L)
        engine.cancelGestureForPinch()
        assertEquals(emptyList<RemoteInputCommand>(), engine.onMove(250f, 250f, 240L, pointerCount = 2))
        assertEquals(emptyList<RemoteInputCommand>(), engine.onSecondaryUp(450f, 450f, 260L))
        assertEquals(emptyList<RemoteInputCommand>(), engine.onPrimaryUp(250f, 250f, 270L))
    }

    @Test
    fun h264KeyframeLatchBuffersInitialIdrUntilSurfaceBecomesReady() {
        val buffer = org.banyux.desktopremote.ui.H264KeyframeLatch()
        val spsPpsIdr = byteArrayOf(2, 1, 0x05, 0x00, 0x02, 0xD0.toByte(), 0, 0, 0, 0, 0, 1, 0x67)
        val pFrame1 = byteArrayOf(2, 0, 0x05, 0x00, 0x02, 0xD0.toByte(), 0, 0, 0, 0, 0, 1, 0x41)

        // Surface not ready yet: feed initial keyframe + subsequent P-frame
        assertEquals(emptyList<ByteArray>(), buffer.onIncomingH264Packet(spsPpsIdr, isKeyframe = true, surfaceReady = false))
        assertEquals(emptyList<ByteArray>(), buffer.onIncomingH264Packet(pFrame1, isKeyframe = false, surfaceReady = false))

        // Once Surface becomes ready on next packet (or flush), buffered SPS+PPS+IDR + P-frames replay in order!
        val pFrame2 = byteArrayOf(2, 0, 0x05, 0x00, 0x02, 0xD0.toByte(), 0, 0, 0, 0, 0, 1, 0x41)
        val readyBatch = buffer.onIncomingH264Packet(pFrame2, isKeyframe = false, surfaceReady = true)
        assertEquals(3, readyBatch.size)
        assertTrue(readyBatch[0].contentEquals(spsPpsIdr))
    }

    @Test
    fun boundedBdrkeyStreamReadAndShellHelpersPreventOomAndStale80x24() {
        // 1. Oversized stream (> 65_536 bytes) rejected without reading unbounded megabytes
        val hugeStream = java.io.ByteArrayInputStream(ByteArray(100_000) { 0x41 })
        var threw = false
        try {
            org.banyux.desktopremote.store.AndroidIdentityStore.readBoundedBdrkeyStream(hugeStream)
        } catch (_: IllegalArgumentException) {
            threw = true
        }
        assertTrue("Oversized .bdrkey stream must throw IllegalArgumentException", threw)

        // 2. Soft-IME newline normalization & post-openShell dimension sync calculation
        assertEquals("\r", org.banyux.desktopremote.ui.ShellInputNormalizer.normalizeCommittedText("\n"))
        assertEquals(
            46 to 28,
            org.banyux.desktopremote.ui.ShellInputNormalizer.pendingResizeAfterOpen(
                openedCols = 80,
                openedRows = 24,
                measuredCols = 46,
                measuredRows = 28
            )
        )
        assertEquals(
            null,
            org.banyux.desktopremote.ui.ShellInputNormalizer.pendingResizeAfterOpen(46, 28, 46, 28)
        )
    }

    @Test
    fun atomicKeyTapAndTypeTextSerializeProperlyAndEscapeJson() {
        val altTab = RemoteInputCommand.KeyTap(keysym = 0xFF09L, modifiers = listOf(0xFFE9L))
        assertEquals(
            """{"op":"key_tap","keysym":65289,"modifiers":[65513]}""",
            altTab.toProtocolJson()
        )

        val plainTap = RemoteInputCommand.KeyTap(keysym = 0xFF1BL)
        assertEquals(
            """{"op":"key_tap","keysym":65307,"modifiers":[]}""",
            plainTap.toProtocolJson()
        )

        val tricky = RemoteInputCommand.TypeText("echo \"kursor\\aman\"\n\t")
        assertEquals(
            """{"op":"type_text","text":"echo \"kursor\\aman\"\n\t"}""",
            tricky.toProtocolJson()
        )
    }

    @Test
    fun inlineKeyboardSubmitSendsAtomicTypeTextOrFallbackEnterWhenEmpty() {
        // Empty input + Kirim (appendEnter=false) -> nothing sent
        assertEquals(
            emptyList<RemoteInputCommand>(),
            DesktopInputFormatter.resolveInlineSubmitCommands("", appendEnter = false)
        )

        // Empty input + ↵ (appendEnter=true) -> sends single atomic Return KeyTap(0xFF0D)
        assertEquals(
            listOf(RemoteInputCommand.KeyTap(0xFF0DL)),
            DesktopInputFormatter.resolveInlineSubmitCommands("", appendEnter = true)
        )

        // Non-empty "kursor" + Kirim -> single atomic TypeText("kursor")
        assertEquals(
            listOf(RemoteInputCommand.TypeText("kursor")),
            DesktopInputFormatter.resolveInlineSubmitCommands("kursor", appendEnter = false)
        )

        // Non-empty "ls -la" + ↵ -> single atomic TypeText("ls -la\n")
        assertEquals(
            listOf(RemoteInputCommand.TypeText("ls -la\n")),
            DesktopInputFormatter.resolveInlineSubmitCommands("ls -la", appendEnter = true)
        )

        // Oversized paste (> 3000 UTF-8 bytes) splits cleanly into chunks <= 4096 bytes
        val bigText = "kursor_".repeat(800) // 5600 bytes
        val chunks = DesktopInputFormatter.resolveInlineSubmitCommands(bigText, appendEnter = true)
        assertTrue(chunks.size >= 2)
        val reconstructed = StringBuilder()
        for (cmd in chunks) {
            val tt = cmd as RemoteInputCommand.TypeText
            assertTrue(tt.text.toByteArray(Charsets.UTF_8).size <= 4096)
            reconstructed.append(tt.text)
        }
        assertEquals("$bigText\n", reconstructed.toString())

        // Armed sticky modifiers (e.g. ALT + empty ↵ -> Alt+Return; CTRL + "l" -> Ctrl+l)
        assertEquals(
            listOf(RemoteInputCommand.KeyTap(0xFF0DL, listOf(0xFFE9L))),
            DesktopInputFormatter.resolveInlineSubmitCommands("", appendEnter = true, armedModifiers = listOf(0xFFE9L))
        )
        assertEquals(
            listOf(RemoteInputCommand.KeyTap('l'.code.toLong(), listOf(0xFFE3L))),
            DesktopInputFormatter.resolveInlineSubmitCommands("L", appendEnter = false, armedModifiers = listOf(0xFFE3L))
        )
    }
}
