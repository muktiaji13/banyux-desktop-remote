// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.ui

import android.Manifest
import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import org.banyux.desktopremote.bridge.NativeBridge
import org.banyux.desktopremote.net.OverlayDetector
import org.banyux.desktopremote.service.RemoteSessionService
import org.banyux.desktopremote.store.AndroidIdentityStore
import org.banyux.desktopremote.store.SavedHostProfile
import org.json.JSONArray
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

class MainActivity : Activity() {

    enum class Tab { DEVICES, SHELL, DESKTOP, FILES, SETTINGS }

    lateinit var identityStore: AndroidIdentityStore
        private set

    val ioExecutor: ExecutorService = Executors.newCachedThreadPool()
    val uiHandler = Handler(Looper.getMainLooper())

    private lateinit var contentFrame: FrameLayout
    private lateinit var bannerBar: LinearLayout
    private lateinit var bannerText: TextView
    private lateinit var bannerActionBtn: TextView
    private lateinit var bottomNav: LinearLayout
    private val navButtons = mutableMapOf<Tab, TextView>()

    var isDesktopFullscreen: Boolean = false
        private set

    private lateinit var devicesScreen: DevicesFragment
    private lateinit var shellScreen: ShellFragment
    private lateinit var desktopScreen: DesktopFragment
    private lateinit var transferScreen: TransferFragment
    private lateinit var settingsScreen: SettingsFragment

    var currentTab: Tab = Tab.DEVICES
        private set

    private var safCallback: ((Uri?) -> Unit)? = null
    private var receiverRegistered = false
    private var connectingInFlight = false

    private val sessionEndedReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            val wasOverlay = intent?.getBooleanExtra(RemoteSessionService.EXTRA_WAS_OVERLAY, false) == true
            onSessionDisconnectedUi(wasOverlay)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        identityStore = AndroidIdentityStore(applicationContext)
        requestNotificationPermissionIfNeeded()

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(StitchTheme.BG_CANVAS)
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        }

        contentFrame = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                0,
                1f
            )
        }
        root.addView(contentFrame)

        // Bottom non-intrusive Stitch snackbar / Tailscale reminder banner
        bannerBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            visibility = View.GONE
            background = StitchTheme.roundedBg(
                this@MainActivity,
                StitchTheme.BG_ELEVATED,
                radiusDp = 10,
                strokeColor = StitchTheme.ACCENT_CYAN
            )
            val m = StitchTheme.dp(this@MainActivity, 8)
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply { setMargins(m, 0, m, m) }
            val p = StitchTheme.dp(this@MainActivity, 10)
            setPadding(p, p, p, p)
        }
        bannerText = StitchTheme.bodyText(this, "").apply {
            setTextColor(StitchTheme.TEXT_PRIMARY)
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        }
        bannerActionBtn = StitchTheme.actionButton(
            this,
            "Tutup",
            bgColor = StitchTheme.PRIMARY_BLUE,
            compact = true
        )
        bannerBar.addView(bannerText)
        bannerBar.addView(bannerActionBtn)
        root.addView(bannerBar)

        // Stitch 5-item bottom navigation bar
        bottomNav = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(StitchTheme.BG_SURFACE)
            val padV = StitchTheme.dp(this@MainActivity, 6)
            setPadding(0, padV, 0, padV)
        }
        val tabs = listOf(
            Tab.DEVICES to "Devices",
            Tab.SHELL to "Shell",
            Tab.DESKTOP to "Desktop",
            Tab.FILES to "Files",
            Tab.SETTINGS to "Settings"
        )
        for ((tab, title) in tabs) {
            val btn = TextView(this).apply {
                text = title
                gravity = Gravity.CENTER
                setPadding(0, StitchTheme.dp(context, 8), 0, StitchTheme.dp(context, 8))
                layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
                setOnClickListener { switchTab(tab) }
            }
            navButtons[tab] = btn
            bottomNav.addView(btn)
        }
        root.addView(bottomNav)
        setContentView(root)

        devicesScreen = DevicesFragment(this)
        shellScreen = ShellFragment(this)
        desktopScreen = DesktopFragment(this)
        transferScreen = TransferFragment(this)
        settingsScreen = SettingsFragment(this)

        registerSessionEndedReceiver()
        switchTab(Tab.DEVICES)
    }

    override fun onStart() {
        super.onStart()
        if (currentTab == Tab.DEVICES) {
            devicesScreen.refresh()
        } else if (currentTab == Tab.SHELL) {
            shellScreen.onVisible()
        } else if (currentTab == Tab.DESKTOP) {
            desktopScreen.onHostStart()
        }
    }

    override fun onStop() {
        shellScreen.onHidden()
        desktopScreen.onHostStop()
        super.onStop()
    }

    override fun onDestroy() {
        if (receiverRegistered) {
            runCatching { unregisterReceiver(sessionEndedReceiver) }
            receiverRegistered = false
        }
        shellScreen.onHidden()
        desktopScreen.releaseAll()
        if (isFinishing) {
            ioExecutor.shutdownNow()
        }
        super.onDestroy()
    }

    fun setDesktopFullscreen(enabled: Boolean) {
        isDesktopFullscreen = enabled
        bottomNav.visibility = if (enabled) View.GONE else View.VISIBLE
        if (Build.VERSION.SDK_INT >= 30) {
            val controller = window.insetsController
            if (controller != null) {
                if (enabled) {
                    controller.hide(WindowInsets.Type.statusBars() or WindowInsets.Type.navigationBars())
                    controller.systemBarsBehavior =
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                } else {
                    controller.show(WindowInsets.Type.statusBars() or WindowInsets.Type.navigationBars())
                }
            }
        } else {
            @Suppress("DEPRECATION")
            window.decorView.systemUiVisibility = if (enabled) {
                View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or
                    View.SYSTEM_UI_FLAG_FULLSCREEN or
                    View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
                    View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or
                    View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION or
                    View.SYSTEM_UI_FLAG_LAYOUT_STABLE
            } else {
                View.SYSTEM_UI_FLAG_VISIBLE
            }
        }
        if (::desktopScreen.isInitialized) {
            desktopScreen.syncFullscreenButtonLabel()
        }
    }

    fun switchTab(tab: Tab) {
        if (tab != Tab.DESKTOP && isDesktopFullscreen) {
            setDesktopFullscreen(false)
        }
        if (currentTab == Tab.SHELL && tab != Tab.SHELL) {
            shellScreen.onHidden()
        }
        if (currentTab == Tab.DESKTOP && tab != Tab.DESKTOP) {
            desktopScreen.onHostStop()
        }
        currentTab = tab
        contentFrame.removeAllViews()
        val view: View = when (tab) {
            Tab.DEVICES -> {
                devicesScreen.refresh()
                devicesScreen.rootView
            }
            Tab.SHELL -> shellScreen.rootView
            Tab.DESKTOP -> desktopScreen.rootView
            Tab.FILES -> {
                transferScreen.refreshSessionLabel()
                transferScreen.rootView
            }
            Tab.SETTINGS -> {
                settingsScreen.refresh()
                settingsScreen.rootView
            }
        }
        contentFrame.addView(
            view,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        )
        if (tab == Tab.SHELL) {
            shellScreen.onVisible()
        } else if (tab == Tab.DESKTOP) {
            desktopScreen.onHostStart()
        }
        for ((t, btn) in navButtons) {
            val active = t == tab
            btn.setTextColor(if (active) StitchTheme.ACCENT_CYAN else StitchTheme.TEXT_MUTED)
            btn.typeface = if (active) android.graphics.Typeface.DEFAULT_BOLD else android.graphics.Typeface.DEFAULT
        }
    }

    fun connectAndOpenHost(profile: SavedHostProfile, targetTab: Tab) {
        if (connectingInFlight) return
        val existingHandle = RemoteSessionService.activeHandle
        if (existingHandle > 0L && RemoteSessionService.activeHostDeviceId == profile.hostDeviceId) {
            switchTab(targetTab)
            return
        }
        if (existingHandle > 0L) {
            RemoteSessionService.disconnectActive(this)
        }
        connectingInFlight = true

        val tunnel = OverlayDetector.detectActiveTunnel(this)
        val ordered = OverlayDetector.orderEndpointsForCurrentNetwork(
            endpoints = profile.effectiveEndpoints(),
            hasWifi = tunnel.hasWifi,
            hasVpn = tunnel.isOverlayActive
        )
        showBanner("Menghubungkan ke ${profile.hostName} (${ordered.joinToString(" -> ")})...", "Tutup") {
            hideBanner()
        }

        ioExecutor.execute {
            val res = runCatching {
                val id = identityStore.loadOrCreateIdentity()
                val epsJson = JSONArray(ordered).toString()
                val handle = NativeBridge.connectEndpoints(
                    endpointsJson = epsJson,
                    pkcs8Der = id.pkcs8DerBytes(),
                    expectedHostSpki = profile.spkiSha256,
                    perAttemptTimeoutMs = 1200L
                )
                val connectedEp = NativeBridge.connectedEndpoint(handle)
                handle to connectedEp
            }
            uiHandler.post {
                connectingInFlight = false
                res.onSuccess { (handle, connectedEp) ->
                    hideBanner()
                    identityStore.upsertHost(profile.copy(lastEndpoint = connectedEp))
                    RemoteSessionService.startForSession(
                        context = this,
                        handle = handle,
                        hostDeviceId = profile.hostDeviceId,
                        hostName = profile.hostName,
                        endpoint = connectedEp
                    )
                    devicesScreen.refresh()
                    switchTab(targetTab)
                }.onFailure { err ->
                    val needsVpn = ordered.any { OverlayDetector.isOverlayIp(it) } && !tunnel.isOverlayActive
                    val vpnIntent = OverlayDetector.buildOpenVpnAppIntent(this)
                    if (needsVpn && vpnIntent != null) {
                        val label = tunnel.installedVpnLabel ?: "Tailscale"
                        showBanner(
                            "Gagal terhubung: VPN $label sedang nonaktif.",
                            "Buka $label"
                        ) {
                            hideBanner()
                            startActivity(vpnIntent)
                        }
                    } else {
                        showBanner("Koneksi gagal: ${err.message ?: "Host tidak terjangkau"}", "Tutup") {
                            hideBanner()
                        }
                    }
                }
            }
        }
    }

    fun disconnectCurrentSession() {
        shellScreen.onHidden()
        desktopScreen.releaseAll()
        val wasOverlay = RemoteSessionService.disconnectActive(this)
        onSessionDisconnectedUi(wasOverlay)
    }

    private fun onSessionDisconnectedUi(wasOverlay: Boolean) {
        if (isDesktopFullscreen) {
            setDesktopFullscreen(false)
        }
        devicesScreen.refresh()
        if (currentTab == Tab.SHELL || currentTab == Tab.DESKTOP) {
            switchTab(Tab.DEVICES)
        }
        if (wasOverlay && identityStore.isVpnExitReminderEnabled()) {
            val vpnIntent = OverlayDetector.buildOpenVpnAppIntent(this)
            if (vpnIntent != null) {
                showBanner("Sesi selesai. Matikan VPN Tailscale?", "Buka Tailscale") {
                    hideBanner()
                    startActivity(vpnIntent)
                }
                return
            }
        }
        showBanner("Sesi remote telah diputus.", "OK") { hideBanner() }
    }

    fun showBanner(message: String, actionLabel: String, onAction: () -> Unit) {
        bannerText.text = message
        bannerActionBtn.text = actionLabel
        bannerActionBtn.setOnClickListener { onAction() }
        bannerBar.visibility = View.VISIBLE
    }

    fun hideBanner() {
        bannerBar.visibility = View.GONE
    }

    fun launchSafIntent(intent: Intent, callback: (Uri?) -> Unit) {
        safCallback = callback
        @Suppress("DEPRECATION")
        startActivityForResult(intent, REQ_SAF_DOCUMENT)
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_SAF_DOCUMENT) {
            val cb = safCallback
            safCallback = null
            val uri = if (resultCode == RESULT_OK) data?.data else null
            cb?.invoke(uri)
        }
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= 33) {
            if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_POST_NOTIF)
            }
        }
    }

    private fun registerSessionEndedReceiver() {
        val filter = IntentFilter(RemoteSessionService.ACTION_SESSION_ENDED)
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(sessionEndedReceiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            @Suppress("UnspecifiedRegisterReceiverFlag")
            registerReceiver(sessionEndedReceiver, filter)
        }
        receiverRegistered = true
    }

    companion object {
        private const val REQ_SAF_DOCUMENT = 4901
        private const val REQ_POST_NOTIF = 4902
    }
}
