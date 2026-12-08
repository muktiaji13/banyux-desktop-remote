// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.os.Build
import android.os.IBinder
import org.banyux.desktopremote.bridge.NativeBridge
import org.banyux.desktopremote.net.OverlayDetector

/**
 * Session-scoped `ForegroundService` (`dataSync`) active ONLY while a remote session is connected.
 * Prevents Android 11-14 from dropping the mTLS PTY/FileTransfer socket when switching apps briefly,
 * provides a 1-tap "Disconnect" notification button, and calls `stopSelf()` immediately upon disconnect
 * or task removal (`0` background services when idle).
 */
class RemoteSessionService : Service() {

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START_SESSION -> {
                val handle = intent.getLongExtra(EXTRA_HANDLE, 0L)
                val hostId = intent.getStringExtra(EXTRA_HOST_ID).orEmpty()
                val hostName = intent.getStringExtra(EXTRA_HOST_NAME) ?: "BANYUX Host"
                val endpoint = intent.getStringExtra(EXTRA_ENDPOINT).orEmpty()
                if (handle <= 0L) {
                    stopSelf()
                    return START_NOT_STICKY
                }
                activeHandle = handle
                activeHostDeviceId = hostId
                activeHostName = hostName
                activeEndpoint = endpoint
                activeOverOverlay = OverlayDetector.isOverlayIp(endpoint)

                ensureChannel()
                val notification = buildNotification(hostName, endpoint)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    startForeground(
                        NOTIF_ID,
                        notification,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
                    )
                } else {
                    startForeground(NOTIF_ID, notification)
                }
            }
            ACTION_DISCONNECT_NOW -> {
                teardownAndStop()
            }
            else -> {
                if (activeHandle <= 0L) {
                    stopSelf()
                }
            }
        }
        return START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        teardownAndStop()
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        val h = activeHandle
        if (h > 0L) {
            activeHandle = 0L
            activeHostDeviceId = ""
            Thread({ NativeBridge.disconnect(h) }, "bdr-svc-disc").start()
        }
        super.onDestroy()
    }

    private fun teardownAndStop() {
        val h = activeHandle
        val wasOverlay = activeOverOverlay
        activeHandle = 0L
        activeHostDeviceId = ""
        activeHostName = ""
        activeEndpoint = ""
        activeOverOverlay = false
        if (h > 0L) {
            Thread({ NativeBridge.disconnect(h) }, "bdr-svc-disc").start()
            sendBroadcast(
                Intent(ACTION_SESSION_ENDED).apply {
                    setPackage(packageName)
                    putExtra(EXTRA_WAS_OVERLAY, wasOverlay)
                }
            )
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun ensureChannel() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        val channel = NotificationChannel(
            CHANNEL_ID,
            "BANYUX Active Remote Session",
            NotificationManager.IMPORTANCE_LOW
        ).apply {
            description = "Shown only while an active BANYUX Remote session is connected"
            setShowBadge(false)
        }
        nm.createNotificationChannel(channel)
    }

    private fun buildNotification(hostName: String, endpoint: String): Notification {
        val launchIntent = packageManager.getLaunchIntentForPackage(packageName)
        val contentPi = if (launchIntent != null) {
            PendingIntent.getActivity(
                this,
                1,
                launchIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
        } else {
            null
        }

        val disconnectIntent = Intent(this, RemoteSessionService::class.java).apply {
            action = ACTION_DISCONNECT_NOW
        }
        val disconnectPi = PendingIntent.getService(
            this,
            2,
            disconnectIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val disconnectAction = Notification.Action.Builder(
            Icon.createWithResource(this, android.R.drawable.ic_menu_close_clear_cancel),
            "Disconnect",
            disconnectPi
        ).build()

        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_notify_sync_noanim)
            .setContentTitle("Terhubung ke $hostName")
            .setContentText("$endpoint • Ketuk Disconnect untuk memutus sesi")
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(contentPi)
            .addAction(disconnectAction)
            .build()
    }

    companion object {
        const val CHANNEL_ID = "bdr_active_session"
        const val NOTIF_ID = 49420
        const val ACTION_START_SESSION = "org.banyux.desktopremote.action.START_SESSION"
        const val ACTION_DISCONNECT_NOW = "org.banyux.desktopremote.action.DISCONNECT_NOW"
        const val ACTION_SESSION_ENDED = "org.banyux.desktopremote.action.SESSION_ENDED"

        const val EXTRA_HANDLE = "extra_handle"
        const val EXTRA_HOST_ID = "extra_host_id"
        const val EXTRA_HOST_NAME = "extra_host_name"
        const val EXTRA_ENDPOINT = "extra_endpoint"
        const val EXTRA_WAS_OVERLAY = "extra_was_overlay"

        @Volatile
        var activeHandle: Long = 0L
            private set

        @Volatile
        var activeHostDeviceId: String = ""
            private set

        @Volatile
        var activeHostName: String = ""
            private set

        @Volatile
        var activeEndpoint: String = ""
            private set

        @Volatile
        var activeOverOverlay: Boolean = false
            private set

        fun startForSession(
            context: Context,
            handle: Long,
            hostDeviceId: String,
            hostName: String,
            endpoint: String
        ) {
            activeHandle = handle
            activeHostDeviceId = hostDeviceId
            activeHostName = hostName
            activeEndpoint = endpoint
            activeOverOverlay = OverlayDetector.isOverlayIp(endpoint)
            val intent = Intent(context, RemoteSessionService::class.java).apply {
                action = ACTION_START_SESSION
                putExtra(EXTRA_HANDLE, handle)
                putExtra(EXTRA_HOST_ID, hostDeviceId)
                putExtra(EXTRA_HOST_NAME, hostName)
                putExtra(EXTRA_ENDPOINT, endpoint)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun disconnectActive(context: Context): Boolean {
            val wasOverlay = activeOverOverlay
            val h = activeHandle
            activeHandle = 0L
            activeHostDeviceId = ""
            activeHostName = ""
            activeEndpoint = ""
            activeOverOverlay = false
            if (h > 0L) {
                Thread({ NativeBridge.disconnect(h) }, "bdr-disc").start()
            }
            val intent = Intent(context, RemoteSessionService::class.java).apply {
                action = ACTION_DISCONNECT_NOW
            }
            runCatching { context.startService(intent) }
            return wasOverlay
        }
    }
}
