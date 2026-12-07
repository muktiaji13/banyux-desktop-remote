// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote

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
    }
}
