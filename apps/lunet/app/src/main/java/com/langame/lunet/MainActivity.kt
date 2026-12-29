package com.langame.lunet

import android.app.AlertDialog
import android.app.Dialog
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Insets
import android.net.Uri
import android.os.Bundle
import android.os.Build
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.KeyEvent
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import android.widget.FrameLayout
import android.widget.Toast
import java.util.concurrent.Executors
import org.json.JSONObject

class MainActivity : LunetActivity(), SurfaceHolder.Callback {
    private lateinit var surface: SurfaceView
    private lateinit var home: LunetHomeView
    private var settingsDialog: Dialog? = null
    private var switchingLanguage = false
    private lateinit var videoArea: FrameLayout
    private lateinit var viewport: StreamViewport
    private lateinit var layout: FrameLayout
    private lateinit var streamChrome: StreamChrome
    private lateinit var streamHud: StreamSessionHudView
    private val hudStore by lazy { SessionHudStore(this) }
    private lateinit var inputs: StreamInputControls
    private var fullscreen = false
    private var presentedInFullscreen = false
    private var fullscreenBack: OnBackInvokedCallback? = null
    private var currentStatus = ""
    private var currentNotice = HomeNotice.Hidden
    private val preferences by lazy { getSharedPreferences("display", MODE_PRIVATE) }
    private var fillPicture = false
    private val playbackRequest = PlaybackRequest()
    private val wantsPlayback get() = playbackRequest.requested
    private var loadingGrant = false
    private val grantStore by lazy { GrantStore(applicationContext) }
    private lateinit var playbackPreferences: PlaybackPreferences
    private val hostPicker by lazy { NearbyHostPicker(this, grantStore, documentWorker) { paired, hosts ->
        stopPlayback(uiText(R.string.main_paired), HomeNotice.Hidden)
        grant?.close(); grant = paired; savedHosts = hosts
        showStatus(uiText(R.string.main_paired_hint))
    } }
    private var negotiated = false
    private var modeChange: VideoModeChange? = null
    private val adjustingVideoMode get() = modeChange != null
    private val modeTimeout = Runnable {
        if (!confirmPresentedMode()) finishModeChange(uiText(R.string.main_mode_timeout))
    }
    private var streamTrial: StreamCheck.Limits? = null
    private var videoAspect = 16.0 / 9.0
    private var probe: SurfaceVideoProbe? = null
    private var pendingUri: Uri? = null
    private var visible = false
    private val localNetwork by lazy { LocalNetworkPermission(this, { visible }, ::showStatus) }
    private var generation = 0L
    private var pendingQualityNotice = false
    private var grant: NearbyGrant? = null
        set(value) {
            if (field?.hostId != value?.hostId) playbackPreferences = PlaybackPreferences(applicationContext, value?.hostId)
            pendingQualityNotice = false
            field = value
        }
    private var savedHosts: List<SavedHost> = emptyList()
    private var player: StreamVideoPlayer? = null
    private val playbackDisplay = PlaybackDisplay()
    /** The local guest already fell back once in this activity; stay on the stream. */
    private val remoteClipboard by lazy { RemoteClipboard(this) { player } }
    private val diagnosticScreen by lazy { DiagnosticScreen(this) }
    private var textComposer: AlertDialog? = null
    private var composerInset = 0
    private var homeSoftInputMode = 0
    private var playbackDialog: Dialog? = null
    private var playbackDetailsView: android.widget.TextView? = null
    /** Title line of the failure card in [playbackDetails]; drawn bold in 「播放详情」. */
    private var playbackFailureTitle: String? = null
    private var playbackDetails = uiText(R.string.main_playback_hint)
        set(value) { field = value; updatePlaybackDetails() }
    private val documentWorker = Executors.newSingleThreadExecutor()
    private var playbackCloseWait: java.util.concurrent.atomic.AtomicBoolean? = null
    private val videoWorker = SurfacePlaybackWorker { failure ->
        LunetDiagnostics.fault("lunet.playback_resources", "Playback resource release failed", failure)
        runOnUiThread {
            if (!isDestroyed && ::home.isInitialized) {
                stopPlayback(uiText(R.string.main_release_failed, failure.message ?: failure.javaClass.simpleName))
                playbackDetails = failure.toString()
                if (fullscreen) setFullscreen(false)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        playbackPreferences = PlaybackPreferences(applicationContext)
        fillPicture = preferences.getBoolean("fillPicture", false)
        layout = FrameLayout(this).apply { setBackgroundColor(LunetStyle.background) }
        surface = SurfaceView(this).apply {
            holder.addCallback(this@MainActivity); contentDescription = uiText(R.string.main_video_surface)
        }
        viewport = StreamViewport(this, surface)
        videoArea = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            addView(viewport, FrameLayout.LayoutParams(-1, -1))
            visibility = View.INVISIBLE
        }
        streamChrome = StreamChrome(this,
            back = { stopPlayback(uiText(R.string.main_disconnected), HomeNotice.Disconnected) },
            keyboard = {
                if (inputs.keyboardVisible) inputs.showKeyboard(false) else inputs.showPhoneKeyboard()
                refreshUi()
            },
            input = ::showInputOptions, picture = ::showPictureOptions,
            details = ::showPlaybackDetails, disconnect = { stopPlayback(uiText(R.string.main_disconnected), HomeNotice.Disconnected) },
            performance = ::showStreamHudSettings,
            toggleHud = { changeStreamHudSettings(hudStore.settingsAfterToggle()) })
        inputs = StreamInputControls(this, videoArea, viewport, streamChrome, ::fitVideoSurface, ::refreshUi) { reason ->
            playbackDetails = reason; stopPlayback(uiText(R.string.main_input_stopped, reason))
        }
        videoArea.addView(streamChrome, FrameLayout.LayoutParams(-1, -1))
        streamHud = StreamSessionHudView(this, ::showStreamHudSettings) { player?.hudReading() }
        streamChrome.attachHud(streamHud)
        fitVideoSurface()
        layout.addView(videoArea, FrameLayout.LayoutParams(-1, -1))
        home = LunetHomeView(this, connect = {
            negotiated = false; playbackRequest.connect(); startHostPlayback()
        }, addHost = ::showAddHost, settings = { showSettings() }, hostDetails = ::showHostDetails,
            selectHost = ::selectHost)
        layout.addView(home, FrameLayout.LayoutParams(-1, -1))
        layout.setOnApplyWindowInsetsListener { _, insets ->
            val content = insets.contentInsets()
            val safe = Insets.max(content, insets.cutoutInsets())
            val gesture = insets.gestureBottom()
            home.safeInsets(safe.left, safe.top, safe.right, maxOf(content.bottom, gesture))
            val controlsBottom = maxOf(insets.navigationBottom(), gesture)
            streamChrome.safeInsets(safe.left, safe.top, safe.right, controlsBottom)
            inputs.insets(safe.left, safe.right, controlsBottom)
            insets
        }
        window.layoutBehindSystemBars()
        setContentView(layout)
        window.hideLunetSystemBars()
        (lastNonConfigurationInstance as? HomeNavigation)?.let { navigation ->
            home.restoreNavigation(navigation)
            if (navigation.settingsOpen) layout.post {
                if (!isFinishing && !isDestroyed) showSettings(focusLanguage = true)
            }
        }
        restoreHost(savedInstanceState != null)
        if (intent.action == Intent.ACTION_VIEW && intent.data?.scheme == "content") {
            pendingUri = intent.data; setFullscreen(true)
        }
        // A recreated activity keeps its launch intent; only a fresh launch opens the sheet.
        if (savedInstanceState == null) {
            openComponentsIfRequested(intent)
            runDevAutomation(intent)
            openGpuRouteIfRequested(intent)
            applyPreviewIntent(intent)
            openTitleShortcutIfRequested(intent)
            openStreamFromLocalFailureIfRequested(intent)
        }
    }

    /** Reached with CLEAR_TOP | SINGLE_TOP from a failed Linux session ([LinuxSessionActivity]). */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        openComponentsIfRequested(intent)
        runDevAutomation(intent)
        openGpuRouteIfRequested(intent)
        applyPreviewIntent(intent)
        openTitleShortcutIfRequested(intent)
        openStreamFromLocalFailureIfRequested(intent)
    }

    /**
     * A game handed over by [TitleShortcutActivity] (only its [GameShortcuts.ACTION_FORWARD]; a raw
     * shortcut intent is not accepted here). The home starts it through its own checks (refused
     * while a session runs; a missing game is reported, nothing else starts). The fields are
     * dropped first, so a recreated activity does not open it again.
     */
    private fun openTitleShortcutIfRequested(intent: Intent) {
        val target = GameShortcuts.forwarded(intent) ?: return
        GameShortcuts.consume(intent)
        home.post { if (!isDestroyed) home.openTitleShortcut(target) }
    }

    /**
     * Debug builds only ([DevComponentConfig.adbAutomation]; the release twin is false): install
     * the comma-separated component ids of [EXTRA_DEV_INSTALL] in order, then start the session
     * type named by [EXTRA_DEV_LAUNCH]. Progress goes to logcat tag `LunetDevAuto`.
     */
    private fun runDevAutomation(intent: Intent) {
        if (!DevComponentConfig.adbAutomation) return
        OfflineDriverUpdate.consume(applicationContext)
        val install = intent.getStringExtra(EXTRA_DEV_INSTALL).orEmpty().split(',').map { it.trim() }.filter { it.isNotEmpty() }
        val launch = intent.getStringExtra(EXTRA_DEV_LAUNCH)
        intent.removeExtra(EXTRA_DEV_INSTALL)
        intent.removeExtra(EXTRA_DEV_LAUNCH)
        if (install.isEmpty() && launch == null) return
        val type = launch?.let { code -> GuestSessionType.entries.firstOrNull { it.code == code } }
        if (launch != null && type == null) {
            android.util.Log.w(DEV_TAG, "unknown session type: $launch")
            return
        }
        Thread({
            for (id in install) {
                android.util.Log.i(DEV_TAG, "install $id: start")
                val failure = runCatching { ComponentManager.downloadAndInstall(this, id, { _, _ -> }) }.exceptionOrNull()
                android.util.Log.i(DEV_TAG, "install $id: ${failure?.message ?: "ok"}")
                if (failure != null) return@Thread
            }
            if (type != null) runOnUiThread {
                android.util.Log.i(DEV_TAG, "launch ${type.code}")
                startActivity(Intent(this, LinuxSessionActivity::class.java).putExtra(LinuxSessionActivity.EXTRA_TYPE, type.code))
            }
        }, "lunet-dev-automation").start()
    }


    /**
     * App ICD Smoke / adb path: `--ez com.langame.lunet.extra.FORCE_GPU_ROUTE 1` runs the same
     * [LunetHomeView.openLinuxSession] GPU route as the Linux tile (no INJECT_EVENTS needed).
     */
    private fun openGpuRouteIfRequested(intent: Intent) {
        if (intent.getBooleanExtra("com.langame.lunet.extra.GPU_COUNTERS", false)) {
            intent.removeExtra("com.langame.lunet.extra.GPU_COUNTERS")
            diagnosticScreen.showGpuCounters()
            return
        }
        if (!intent.getBooleanExtra(EXTRA_FORCE_GPU_ROUTE, false)) return
        intent.removeExtra(EXTRA_FORCE_GPU_ROUTE)
        // MIUI blocks adb input: auto-enter Linux session after full GpuCapability probe.
        home.openLinuxSession(autoLaunch = true)
    }

    private fun openComponentsIfRequested(intent: Intent) {
        if (!intent.getBooleanExtra(EXTRA_OPEN_COMPONENTS, false)) return
        intent.removeExtra(EXTRA_OPEN_COMPONENTS)
        ComponentsSheet.show(this)
    }

    private fun showStatus(message: String, notice: HomeNotice = HomeNotice.Hidden) {
        currentStatus = message
        currentNotice = notice
        refreshUi()
    }

    private fun refreshUi() {
        if (!::home.isInitialized) return
        if (!SessionPollPolicy.shouldRefreshHomeUi(visible)) return
        updatePlaybackDetails()
        val controller = GamepadUi.connectedGamepadPresent()
        if (!fullscreen) home.render(grant, loadingGrant, currentStatus, controller, currentNotice)
        home.renderSavedHosts(savedHosts, grant?.hostId, loadingGrant)
        inputs.bind(player)
        val presented = player?.presentedTarget()
        if (presented != null) playbackDisplay.update(window, surface.display, presented.fps)
        val streamPresented = presented != null
        if (fullscreen && streamPresented) presentedInFullscreen = true
        confirmPresentedMode()
        if (pendingQualityNotice && presented != null && presented == grant?.target) {
            pendingQualityNotice = false
            Toast.makeText(this, presented.qualityNotice(grant), Toast.LENGTH_LONG).show()
        }
        streamChrome.render(savedHosts.firstOrNull { it.id == grant?.hostId }?.name ?: uiText(R.string.main_host), presented ?: grant?.target,
            streamPresented, currentStatus,
            inputs.keyboardAllowed, inputs.mode, waitingForHost = wantsPlayback && probe == null)
        if (streamPresented) LocalPlaySession.onStreamPresented()
    }

    private fun showAddHost() {
        if (loadingGrant) return
        withLocalNetwork { hostPicker.show() }
    }

    override fun onRetainNonConfigurationInstance(): Any =
        home.navigation(switchingLanguage || settingsDialog?.isShowing == true)

    private fun showSettings(focusLanguage: Boolean = false) {
        if (settingsDialog?.isShowing == true) return
        val language = LunetStyle.compactButton(LunetStyle.button(this, getString(R.string.language_target)) {
            if (!switchingLanguage) {
                switchingLanguage = true
                if (AppLanguages.switch(this)) {
                    settingsDialog?.dismiss()
                } else {
                    switchingLanguage = false
                    Toast.makeText(this, R.string.language_save_failed, Toast.LENGTH_LONG).show()
                }
            }
        }).apply {
            tag = "settings-language"
            contentDescription = getString(R.string.language_switch)
            tooltipText = contentDescription
            isFocusedByDefault = focusLanguage
            minimumWidth = dp(LunetStyle.TOOL_DP)
        }
        val about = LunetStyle.icon(this, R.drawable.ic_info, HomeUiText.aboutLunet, ::showAbout)
        val picture = if (fillPicture) HomeUiText.pictureFill else HomeUiText.pictureFit
        val layout = ControllerPreferences(this).read().layout.label
        settingsDialog = LunetSheet(this, HomeUiText.settings, compact = true,
            headerActions = listOf(language, about), inlineDescriptions = true)
            .alsoOnClosing { settingsDialog = null }
            .action(HomeUiText.pictureSettings, description = uiText(R.string.main_display_description, picture), icon = R.drawable.ic_display) { showPictureOptions() }
            .action(HomeUiText.virtualController, description = uiText(R.string.main_controller_description, layout), icon = R.drawable.ic_input_pad) { showControllerOptions() }
            .action(HomeUiText.localGameControls, description = uiText(R.string.main_controls_description), icon = R.drawable.ic_touch) { InputProfileSheet.show(this, null) }
            .action(HomeUiText.settingsStorage, description = HomeUiText.settingsStorageDescription, icon = R.drawable.ic_folder) { StorageScreen(this).show() }
            .action(uiText(R.string.update_center), description = home.updateNotice ?: uiText(R.string.update_scope), icon = R.drawable.ic_download) {
                LunetUpdates.show(this, home.updateNotice)
            }
            .action(HomeUiText.developerOptions, description = HomeUiText.developerOptionsDesc, icon = R.drawable.ic_settings) { showDeveloperOptions() }
            .show()
        if (focusLanguage) language.post { language.requestFocus() }
    }

    private fun showAbout() {
        val info = packageManager.getPackageInfo(packageName, 0)
        AlertDialog.Builder(this)
            .setIcon(R.drawable.os_symbol)
            .setTitle(applicationInfo.loadLabel(packageManager))
            .setMessage(uiText(R.string.main_version, info.versionName ?: info.longVersionCode))
            .setNegativeButton(R.string.update_check) { _, _ -> LunetUpdates.show(this) }
            .setNeutralButton(HomeUiText.openSourceLicenses) { _, _ ->
                startActivity(Intent(this, LicensesActivity::class.java))
            }
            .setPositiveButton(HomeUiText.close, null)
            .create().showLunetDialog()
    }

    private fun showDeveloperOptions() {
        enablePreviewIntents()
        LunetSheet(this, HomeUiText.developerOptions, compact = true, inlineDescriptions = true)
            .action(HomeUiText.components, description = HomeUiText.componentsDesc, icon = R.drawable.ic_package) { ComponentsSheet.show(this) }
            .action(HomeUiText.linuxSessionDebug, description = HomeUiText.linuxSessionDebugDesc, icon = R.drawable.ic_display) { home.openLinuxSession() }
            .action(HomeUiText.diagnostics, description = HomeUiText.diagnosticsDesc, icon = R.drawable.ic_info) { diagnosticScreen.show() }
            .action(HomeUiText.devWineLayer, description = HomeUiText.devWineLayerDescription, icon = R.drawable.ic_collection) { WineLayerScreen(this).show() }
            .action(HomeUiText.devResetSettings, description = HomeUiText.devResetSettingsDescription, icon = R.drawable.ic_rescan) { SettingsResetScreen(this).show() }
            .show()
    }

    private fun showPictureOptions() {
        val editable = !loadingGrant && !adjustingVideoMode && (!wantsPlayback || player?.hasPresentedFrame() == true)
        val hostName = savedHosts.firstOrNull { it.id == grant?.hostId }?.name
        val active = player
        val sheet = LunetSheet(this, HomeUiText.pictureSettings, compact = true, inlineDescriptions = active == null)
        val host = grant
        active?.presentedTarget()?.let { target ->
            val cap = host?.bitrateBps?.takeIf { it > 0 }?.div(1000)
            val received = active.hudReading()?.receiveKbps
            sheet.text(uiText(R.string.main_active_video, target.label, StreamHudFormat.bitrate(received), StreamHudFormat.bitrate(cap)) +
                host?.takeIf { it.target == target }?.adjustmentReason?.takeIf { it.isNotBlank() }?.let { "\n$it" }.orEmpty())
        }
        val quality = playbackPreferences.quality
        val summary = "${quality.size.second}p · ${quality.fps} FPS · ${quality.mbps} Mbps"
        sheet.action(if (adjustingVideoMode) uiText(R.string.main_adjusting) else uiText(R.string.stream_quality), enabled = editable,
            description = listOfNotNull(hostName, summary).joinToString(" · "), icon = R.drawable.ic_display) {
            playbackPreferences.show(this) { applyPlaybackPreferences() }
        }
        sheet.section(uiText(R.string.main_aspect_ratio))
            .action(HomeUiText.pictureFit, selected = !fillPicture, description = uiText(R.string.main_fit_hint)) { setPictureFill(false) }
            .action(HomeUiText.pictureFill, selected = fillPicture, description = uiText(R.string.main_fill_hint)) { setPictureFill(true) }
        if (viewport.zoomed) sheet.action(uiText(R.string.main_reset_zoom), icon = R.drawable.ic_display) { viewport.resetZoom() }
        if (active != null && host != null) {
            sheet.text(uiText(R.string.main_zoom_hint))
            StreamCheckSheet.addTo(sheet, this, active, host.bitrateBps, editable && host.interactivePairing,
                streamTrial, { player === active && grant === host && visible }) { limits ->
                applyPlaybackPreferences(limits)
            }
            StreamResponseProbe.addTo(sheet, this, active, surface.holder.surface) {
                visible && player === active && grant === host && !adjustingVideoMode &&
                    inputs.mode == StreamInputMode.GAMEPAD && inputs.gamepadAllowed && active.inputReady()
            }
        }
        sheet.show()
    }

    private fun applyPlaybackPreferences(trial: StreamCheck.Limits? = null, recovery: JSONObject? = null) {
        if (adjustingVideoMode && (recovery == null || modeChange?.waitingForFrame != true)) return
        val active = player
        val current = grant
        if (active == null || current == null || !visible || !wantsPlayback) {
            if (recovery == null) showStatus(uiText(R.string.main_quality_saved))
            return
        }
        if (!current.interactivePairing || !LocalNetworkPermission.granted(this)) {
            finishModeChange(uiText(R.string.main_quality_unavailable))
            return
        }
        // An automatic fallback may supersede a mode whose decoder failed before its first frame.
        layout.removeCallbacks(modeTimeout)
        val change = VideoModeChange(generation, current.sessionId, current.audioSessionId, active.presentedTarget())
        modeChange = change
        showStatus(uiText(R.string.main_negotiating))
        val preferences = playbackPreferences
        documentWorker.execute {
            try {
                val bytes = current.refresh { mode ->
                    recovery ?: preferences.request(currentMode = mode, trial = trial)
                }
                val accepted = try { NearbyGrant.parse(bytes) } finally { bytes.fill(0) }
                runOnUiThread {
                    if (modeChange !== change || player !== active || grant !== current || !visible || !wantsPlayback) {
                        accepted.close()
                        return@runOnUiThread
                    }
                    acceptVideoMode(change, active, current, accepted, trial)
                }
            } catch (failure: Exception) {
                runOnUiThread {
                    if (modeChange === change) finishModeChange(uiText(R.string.main_adjustment_failed, failure.message))
                }
            }
        }
    }

    private fun acceptVideoMode(change: VideoModeChange, active: StreamVideoPlayer, current: NearbyGrant,
        accepted: NearbyGrant, trial: StreamCheck.Limits?) {
        val target = accepted.target
        if (target == null || !LocalNetworkPermission.granted(this)) {
            accepted.close()
            finishModeChange(uiText(R.string.main_negotiation_failed))
            return
        }
        val action = change.accept(accepted.sessionId, accepted.audioSessionId, target)
        if (action != VideoModeChange.Action.RECONNECT) {
            try { active.updateRecoveryPolicy(accepted) }
            catch (failure: Exception) {
                accepted.close()
                finishModeChange(uiText(R.string.main_decode_limit, failure.message))
                return
            }
        }
        // Keep this grant in memory. Trial limits and Steam launch requests must never
        // be saved or replayed when a different subscription is needed.
        grant = accepted
        current.close()
        streamTrial = trial
        active.invalidateCheck()
        when (action) {
            VideoModeChange.Action.SAME_MODE ->
                finishModeChange(target.qualityNotice(accepted))
            VideoModeChange.Action.RECONNECT -> {
                negotiated = true
                releasePlayback(uiText(R.string.main_reconnecting))
                startHostPlayback()
            }
            VideoModeChange.Action.WAIT_FOR_FRAME -> {
                active.requestKeyFrame()
                if (!confirmPresentedMode()) {
                    showStatus(uiText(R.string.main_waiting_video))
                    layout.postDelayed(modeTimeout, 15_000L)
                }
            }
        }
    }

    private fun confirmPresentedMode(): Boolean {
        val change = modeChange ?: return false
        val target = player?.presentedTarget() ?: return false
        if (!change.presented(generation, target)) return false
        videoAspect = target.width.toDouble() / target.height
        fitVideoSurface()
        finishModeChange(target.qualityNotice(grant))
        return true
    }

    private fun VideoTarget.qualityNotice(host: NearbyGrant?): String {
        val rate = StreamHudFormat.bitrate(host?.bitrateBps?.takeIf { it > 0 }?.div(1000))
        val reason = host?.adjustmentReason.orEmpty()
        val status = if (reason.isBlank()) uiText(R.string.main_current_video) else uiText(R.string.main_actual_video)
        return uiText(R.string.main_video_cap, status, label, rate) +
            if (reason.isBlank()) "" else "\n$reason"
    }

    private fun finishModeChange(message: String? = null) {
        layout.removeCallbacks(modeTimeout)
        modeChange = null
        if (visible && message != null) Toast.makeText(this, message, Toast.LENGTH_LONG).show()
    }

    private fun setPictureFill(fill: Boolean) {
        viewport.resetZoom()
        fillPicture = fill
        preferences.edit().putBoolean("fillPicture", fill).apply()
        fitVideoSurface()
    }

    private fun showInputOptions() {
        inputs.cancel()
        LunetSheet(this, uiText(R.string.stream_input))
            .section(uiText(R.string.main_control_mode))
            .action(uiText(R.string.main_direct_touch), selected = inputs.mode == StreamInputMode.DIRECT, enabled = inputs.pointerAllowed,
                description = if (inputs.pointerAllowed) uiText(R.string.main_touch_hint) else uiText(R.string.main_pointer_required), icon = R.drawable.ic_touch) { selectInput(StreamInputMode.DIRECT) }
            .action(uiText(R.string.main_watch), selected = inputs.mode == StreamInputMode.WATCH, description = uiText(R.string.main_watch_hint), icon = R.drawable.ic_display) { selectInput(StreamInputMode.WATCH) }
            .action(uiText(R.string.main_gamepad), selected = inputs.mode == StreamInputMode.GAMEPAD, enabled = inputs.gamepadAllowed,
                description = if (inputs.gamepadAllowed) uiText(R.string.main_gamepad_hint) else StreamFailureText.forClient(StreamFailureText.GAMEPAD_INPUT_OFF).title, icon = R.drawable.ic_input_pad) { selectInput(StreamInputMode.GAMEPAD) }
            .action(uiText(R.string.main_touchpad), selected = inputs.mode == StreamInputMode.TOUCHPAD, enabled = inputs.pointerAllowed,
                description = if (inputs.pointerAllowed) uiText(R.string.main_touchpad_hint) else uiText(R.string.main_pointer_required), icon = R.drawable.ic_input_mouse) { selectInput(StreamInputMode.TOUCHPAD) }
            .action(HomeUiText.virtualController, description = uiText(R.string.main_try_controller), icon = R.drawable.ic_settings) { showControllerOptions() }
            .section(uiText(R.string.main_keyboard_text))
            .action(uiText(R.string.main_phone_keyboard), enabled = inputs.keyboardAllowed, icon = R.drawable.ic_keyboard,
                description = uiText(R.string.main_phone_keyboard_hint)) { inputs.showPhoneKeyboard() }
            .action(uiText(R.string.main_pc_keyboard), enabled = inputs.keyboardAllowed, description = uiText(R.string.main_pc_keyboard_hint)) {
                inputs.showKeyboard(true); refreshUi()
            }
            .action(uiText(R.string.main_compose_text), enabled = inputs.keyboardAllowed, description = uiText(R.string.main_compose_hint)) { showTextComposer() }
            .action(uiText(R.string.main_copy_to_host), enabled = inputs.clipboardAllowed && !remoteClipboard.busy) { remoteClipboard.transfer(true) }
            .action(uiText(R.string.main_copy_from_host), enabled = inputs.clipboardAllowed && !remoteClipboard.busy) { remoteClipboard.transfer(false) }.show()
    }

    private fun showTextComposer() {
        val active = player ?: return
        inputs.showKeyboard(false)
        textComposer?.dismiss()
        textComposer = showRemoteTextComposer(this, onOccludedHeight = { height ->
            composerInset = height
            fitVideoSurface()
        }) { text ->
            if (player !== active || !inputs.keyboardAllowed) false
            else try { active.commitText(text); true } catch (failure: IllegalStateException) {
                android.widget.Toast.makeText(this, uiText(R.string.main_send_failed, failure.message), android.widget.Toast.LENGTH_LONG).show()
                false
            }
        }
    }

    private fun selectInput(mode: StreamInputMode) { inputs.select(mode); refreshUi() }

    private fun showControllerOptions() {
        inputs.cancel()
        showControllerSettings(this) { inputs.reloadGamepadPreferences() }
    }

    private fun changeStreamHudSettings(settings: HudSettings) {
        hudStore.settings = settings
        streamChrome.setHudMode(settings.mode)
        if (player != null) streamHud.start(settings)
    }

    private fun showStreamHudSettings() {
        showHudSettings(this, hudStore.settings, onChange = ::changeStreamHudSettings,
            onDiagnostics = ::showPlaybackDetails, streaming = true)
    }

    private fun showPlaybackDetails() {
        playbackDialog?.dismiss()
        val details = LunetStyle.text(this, playbackDetailsMessage(), 13f, LunetStyle.secondary).apply {
            text = styledPlaybackDetails()
            setTextIsSelectable(true); setLineSpacing(dp(5).toFloat(), 1f)
            setPadding(0, dp(16), 0, dp(12))
        }
        playbackDetailsView = details
        val dialog = LunetSheet(this, uiText(R.string.stream_playback_details)).view(details).show()
        playbackDialog = dialog
        dialog.setOnDismissListener {
            if (playbackDialog === dialog) { playbackDialog = null; playbackDetailsView = null }
        }
    }

    private fun showHostDetails() {
        val current = grant ?: return
        val saved = savedHosts.firstOrNull { it.id == current.hostId }
        val name = saved?.name ?: uiText(R.string.main_host)
        val mac = saved?.wolMac
        LunetSheet(this, HomeUiText.hostDetails)
            .text(buildString {
                append("$name\n${current.endpoint}")
                if (!mac.isNullOrBlank()) append("\n").append(uiText(R.string.label_value, "MAC", mac))
                append(uiText(R.string.main_saved_identity))
            })
            .action(HomeUiText.connectHost, icon = R.drawable.ic_arrow) { negotiated = false; playbackRequest.connect(); startHostPlayback() }
            .action(
                if (mac.isNullOrBlank()) uiText(R.string.main_wake_no_mac) else uiText(R.string.main_wake),
                enabled = !mac.isNullOrBlank(),
            ) {
                val targetMac = mac ?: return@action
                Thread({
                    val result = runCatching { WakeOnLan.send(targetMac, current.endpoint) }
                    runOnUiThread {
                        if (isFinishing) return@runOnUiThread
                        result.fold(
                            onSuccess = {
                                android.widget.Toast.makeText(this, uiText(R.string.main_wake_sent), android.widget.Toast.LENGTH_LONG).show()
                            },
                            onFailure = {
                                LunetSheet(this, uiText(R.string.main_wake_failed)).text(uiText(R.string.main_wake_help)).show()
                            },
                        )
                    }
                }, "lunet-wol").start()
            }
            .action(uiText(R.string.main_wake_address), description = mac ?: uiText(R.string.main_set_mac)) {
                val input = LunetStyle.input(this, uiText(R.string.main_mac_hint)).apply {
                    setText(mac.orEmpty())
                    setSelection(text.length)
                }
                showLunetEditor(this, uiText(R.string.main_mac_address), input) {
                    val address = input.text.toString().trim()
                    if (address.isNotEmpty() && WakeOnLan.normalizeMac(address) == null) {
                        input.error = uiText(R.string.main_mac_invalid)
                        return@showLunetEditor false
                    }
                    runCatching { grantStore.updateWolMac(current.hostId, address) }.fold(
                        onSuccess = { updated ->
                            savedHosts = grantStore.hosts()
                            val message = updated?.let { uiText(R.string.main_mac_saved, it) } ?: uiText(R.string.main_mac_cleared)
                            android.widget.Toast.makeText(this, message, android.widget.Toast.LENGTH_SHORT).show()
                            true
                        },
                        onFailure = {
                            input.error = uiText(R.string.main_mac_failed)
                            false
                        },
                    )
                }
            }
            .action(uiText(R.string.main_remove_host), description = uiText(R.string.main_remove_hint), icon = R.drawable.ic_disconnect, destructive = true) {
                LunetSheet(this, uiText(R.string.main_remove_confirm, name))
                    .text(uiText(R.string.main_remove_warning))
                    .action(uiText(R.string.main_remove_action), destructive = true) { if (grant?.hostId == current.hostId) removeHost() }.show()
            }.show()
    }

    private fun playbackDetailsMessage() = buildString {
        grant?.endpoint?.let { appendLine(it) }
        if (player != null) grant?.adjustmentReason?.takeIf { it.isNotBlank() }?.let { appendLine(it) }
        append(playbackDetails)
        player?.hudReading()?.let { sample ->
            for ((label, value) in StreamHudFormat.detailed(sample)) append("\n$label  $value")
        }
    }
    private fun updatePlaybackDetails() { playbackDetailsView?.text = styledPlaybackDetails() }
    private fun styledPlaybackDetails(): CharSequence {
        val text = playbackDetailsMessage()
        val range = PlaybackDetailsText.titleRange(text, playbackFailureTitle) ?: return text
        return android.text.SpannableString(text).apply {
            setSpan(android.text.style.StyleSpan(android.graphics.Typeface.BOLD), range.first, range.last + 1,
                android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        }
    }

    internal fun playbackStatus(): String = currentStatus
    internal fun playbackTimingSnapshot(): PlaybackTimingSnapshot? = player?.timingSnapshot()
    internal fun playbackInputPermissions(): Int = player?.inputPermissions() ?: 0
    internal fun playbackSessionIdentity(): Long = player?.sessionIdentity() ?: 0L
    /** Observe the actual room UI projection without issuing another registration/catalog request. */
    internal fun withLocalNetwork(proceed: () -> Unit) = localNetwork.request(proceed)

    override fun onStart() {
        super.onStart()
        visible = true
        if (::inputs.isInitialized) inputs.resume()
        if (playbackResourcesAvailable()) { startPending(); startHostPlaybackIfRequested() }
        refreshUi()
    }
    override fun onStop() {
        visible = false
        if (::inputs.isInitialized) inputs.pause()
        textComposer?.dismiss(); hostPicker.close()
        // The document picker and local players also stop this Activity.
        val hadPlayback = wantsPlayback || player != null || probe != null
        stopPlayback(if (hadPlayback) uiText(R.string.main_paused) else "",
            if (hadPlayback) HomeNotice.Paused else HomeNotice.Hidden)
        super.onStop()
    }
    override fun onResume() {
        super.onResume()
        localNetwork.resumed()
        if (!fullscreen && ::home.isInitialized) home.reloadSteam()
        checkPendingCrashReport()
        layout.postDelayed(pollUpdates, 3000L)
    }

    internal fun refreshGameRuntime() {
        if (::home.isInitialized && home.isAttachedToWindow) home.refreshDesktopStatus()
    }

    internal fun idleForUpdate(): Boolean = visible && !fullscreen && player == null && probe == null &&
        LinuxSessionService.currentHandle() == 0L && !ComponentSetupFlow.installing()

    private val pollUpdates = object : Runnable {
        override fun run() {
            if (!visible || isFinishing || isDestroyed) return
            if (idleForUpdate() && hasWindowFocus()) LunetUpdates.automatic(this@MainActivity)
            layout.postDelayed(this, 15 * 60_000L)
        }
    }

    override fun onPause() {
        layout.removeCallbacks(pollUpdates)
        super.onPause()
    }

    private fun checkPendingCrashReport() {
        val app = applicationContext
        runCatching {
            documentWorker.execute {
                val report = CrashReportStore.findUnacknowledgedCrash(app) ?: return@execute
                CrashReportStore.acknowledge(app, report.timestampMs)
                runOnUiThread {
                    if (isDestroyed || isFinishing) return@runOnUiThread
                    startActivity(
                        Intent(this, CrashReportActivity::class.java).apply {
                            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                            putExtra(CrashReportActivity.EXTRA_REPORT_JSON, report.toJsonString())
                        },
                    )
                }
            }
        }
    }
    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (!localNetwork.result(requestCode) && !hostPicker.permissionResult(requestCode)) {
            super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        }
    }
    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus) inputs.cancel()
        else if (visible) {
            inputs.resume()
            refreshUi()
        }
    }
    override fun onDestroy() {
        settingsDialog?.dismiss()
        if (::home.isInitialized) home.releaseArtwork()
        localNetwork.close()
        textComposer?.dismiss(); remoteClipboard.close(); diagnosticScreen.close()
        playbackDialog?.dismiss()
        if (Build.VERSION.SDK_INT >= 33) fullscreenBack?.let { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it) }
        hostPicker.close(); inputs.close(); probe?.close(); player?.close(); grant?.close(); documentWorker.shutdownNow(); videoWorker.shutdown()
        super.onDestroy()
    }

    private fun restoreHost(recreated: Boolean) {
        val direct = try { DebugLocalConnection.takeRequest(this, intent, recreated) } catch (failure: Exception) {
            showStatus(uiText(R.string.main_restore_failed, failure.message ?: failure.javaClass.simpleName), HomeNotice.Failure)
            return
        }
        val requestRevision = playbackRequest.revision()
        loadingGrant = true
        showStatus(uiText(R.string.main_loading_hosts))
        documentWorker.execute {
            try {
                val restored = if (direct) DebugLocalConnection.consume(this, grantStore) else grantStore.load()
                val hosts = grantStore.hosts()
                runOnUiThread {
                    loadingGrant = false
                    savedHosts = hosts
                    if (isDestroyed) restored?.close() else if (restored != null) {
                        grant?.close(); grant = restored
                        if (playbackRequest.isCurrent(requestRevision)) {
                            showStatus(uiText(R.string.main_restored, restored.endpoint, restored.target?.label ?: uiText(R.string.main_quality_at_connect)))
                        }
                        if (direct) playbackRequest.connectIfCurrent(requestRevision)
                        // A newer explicit connect is authoritative too. Loading
                        // only decides the host; it must not erase the user's intent.
                        startHostPlaybackIfRequested()
                    } else if (playbackRequest.requested) {
                        startHostPlayback()
                    } else if (playbackRequest.isCurrent(requestRevision)) {
                        showStatus(uiText(R.string.main_add_host_hint))
                    }
                }
            } catch (failure: Exception) { runOnUiThread {
                loadingGrant = false
                if (!isDestroyed && (playbackRequest.isCurrent(requestRevision) || playbackRequest.requested)) {
                    playbackRequest.stop()
                    showStatus(uiText(R.string.main_restore_failed, failure.message ?: failure.javaClass.simpleName), HomeNotice.Failure)
                }
            } }
        }
    }

    private fun removeHost() {
        if (loadingGrant) return
        val removedId = grant?.hostId ?: return
        loadingGrant = true
        stopPlayback(uiText(R.string.main_removing), HomeNotice.Hidden)
        grant?.close(); grant = null
        documentWorker.execute {
            try {
                grantStore.remove(removedId)
                PlaybackPreferences(applicationContext, removedId).forgetHost()
                val next = grantStore.load()
                val hosts = grantStore.hosts()
                runOnUiThread {
                    loadingGrant = false
                    if (isDestroyed) next?.close() else {
                        grant = next; savedHosts = hosts
                        showStatus(uiText(R.string.main_removed))
                    }
                }
            } catch (failure: Exception) { runOnUiThread {
                loadingGrant = false
                if (!isDestroyed) showStatus(uiText(R.string.main_remove_failed, failure.message ?: failure.javaClass.simpleName), HomeNotice.Failure)
            } }
        }
    }

    private fun selectHost(id: String) {
        if (loadingGrant || grant?.hostId == id) return
        loadingGrant = true
        stopPlayback(uiText(R.string.main_switching), HomeNotice.Hidden)
        documentWorker.execute {
            try {
                val selected = grantStore.select(id)
                runOnUiThread {
                    loadingGrant = false
                    if (isDestroyed) selected.close() else {
                        grant?.close(); grant = selected
                        showStatus(uiText(R.string.main_selected, savedHosts.firstOrNull { it.id == id }?.name ?: selected.endpoint))
                    }
                }
            } catch (failure: Exception) { runOnUiThread {
                loadingGrant = false
                if (!isDestroyed) showStatus(uiText(R.string.main_switch_failed, failure.message ?: failure.javaClass.simpleName), HomeNotice.Failure)
            } }
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        home.requestLayout()
        // Keep the paired identity in this Activity's memory. Layout and Surface
        // ownership still adapt; no private material enters saved instance state.
        videoArea.post { fitVideoSurface() }
    }

    override fun surfaceCreated(holder: SurfaceHolder) { startPending(); startHostPlaybackIfRequested() }
    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        // Viewport layout is independent of the encoded target. Revoke proof on
        // actual Surface destruction/Activity recreation, not status-text resize.
        startPending()
    }
    override fun surfaceDestroyed(holder: SurfaceHolder) {
        releasePlayback(if (wantsPlayback) uiText(R.string.main_restoring_video) else null)
        // This callback owns the Surface destruction boundary. Ordinary user
        // disconnect remains asynchronous, but destruction needs a bounded receipt.
        videoWorker.handoff(1_000)
    }

    private fun startHostPlaybackIfRequested() {
        if (wantsPlayback && player == null) startHostPlayback()
    }

    internal fun streamSteamGame(appId: String, title: String) {
        val id = appId.toUIntOrNull()?.takeIf { it != 0u } ?: return
        val host = grant
        if (host == null || !host.interactivePairing) {
            openStreamTabFromLocalFailure()
            showStatus(uiText(R.string.main_steam_pair), HomeNotice.Failure)
            return
        }
        val name = savedHosts.firstOrNull { it.id == host.hostId }?.name ?: host.endpoint
        LunetSheet(this, uiText(R.string.main_play_pc))
            .text(uiText(R.string.main_steam_request, name, title, id))
            .action(uiText(R.string.main_launch_stream)) {
                fun requestLaunch() {
                    if (isDestroyed || isFinishing || grant !== host || loadingGrant || player != null ||
                        playbackCloseWait != null || !playbackResourcesAvailable()) {
                        showStatus(uiText(R.string.main_session_busy), HomeNotice.Failure)
                        return
                    }
                    home.selectSource(HomeSource.Stream)
                    negotiated = false
                    playbackRequest.connect()
                    negotiateHost(host, id)
                }
                if (LocalNetworkPermission.granted(this)) requestLaunch()
                else localNetwork.request { requestLaunch() }
            }
            .action(uiText(R.string.action_cancel)) {}.show()
    }

    private fun negotiateHost(current: NearbyGrant, steamAppId: UInt? = null) {
        val revision = playbackRequest.revision()
        loadingGrant = true; showStatus(uiText(R.string.main_negotiating))
        val preferences = playbackPreferences
        documentWorker.execute {
            try {
                val bytes = current.refresh { mode ->
                    preferences.request(currentMode = mode).also { profile ->
                        // Never persist this one-shot action in the grant or reconnect settings.
                        if (steamAppId != null) profile.put("steamAppId", steamAppId.toLong())
                    }
                }
                val updated = try { grantStore.saveGrant(bytes) } finally { bytes.fill(0) }
                runOnUiThread {
                    loadingGrant = false
                    if (isDestroyed || grant !== current) updated.close() else {
                        current.close(); grant = updated; negotiated = true
                        pendingQualityNotice = updated.adjustmentReason.isNotBlank()
                        playbackDetails = uiText(R.string.main_bitrate_limit, updated.target?.label, StreamHudFormat.bitrate(updated.bitrateBps / 1000), updated.adjustmentReason)
                        if (visible && wantsPlayback && revision == playbackRequest.revision()) startHostPlayback()
                        else refreshUi()
                    }
                }
            } catch (failure: Exception) { runOnUiThread {
                loadingGrant = false
                if (!isDestroyed && grant === current) stopPlayback(uiText(R.string.main_declined, failure.message ?: failure.javaClass.simpleName))
            } }
        }
    }

    private fun startHostPlayback() {
        if (!visible) return
        if (!playbackResourcesAvailable()) return
        if (!LocalNetworkPermission.granted(this)) {
            playbackRequest.stop()
            localNetwork.request { playbackRequest.connect(); startHostPlayback() }
            return
        }
        if (playbackCloseWait != null) { showStatus(uiText(R.string.main_closing)); return }
        if (loadingGrant) { showStatus(uiText(R.string.main_reading_grant)); return }
        val currentGrant = grant
        if (currentGrant == null) { playbackRequest.stop(); showStatus(uiText(R.string.main_add_first), HomeNotice.Failure); return }
        if (currentGrant.interactivePairing && !negotiated) {
            negotiateHost(currentGrant)
            return
        }
        setFullscreen(true)
        if (!visible || !surface.holder.surface.isValid) { showStatus(uiText(R.string.main_preparing_video)); return }
        val source = NearbyPlaybackSource(currentGrant)
        val target = source.target ?: run { stopPlayback(uiText(R.string.main_quality_missing)); return }
        if (player != null) releasePlayback(uiText(R.string.main_closing))
        if (!videoWorker.awaitIdle(0)) {
            awaitPreviousPlayback()
            return
        }
        videoAspect = target.width.toDouble() / target.height
        fitVideoSurface()
        releasePlayback(uiText(R.string.main_connecting))
        playbackFailureTitle = null
        val activeGeneration = generation
        surface.keepScreenOn = true
        playbackDisplay.update(window, surface.display, target.fps)
        val recovery: ((JSONObject) -> Unit)? = if (!currentGrant.interactivePairing) null else { profile ->
            runOnUiThread {
                if (visible && generation == activeGeneration) applyPlaybackPreferences(streamTrial, profile)
            }
        }
        player = StreamVideoPlayer(applicationContext, surface.holder.surface, videoWorker, recovery, playbackDisplay) { message, details, failed ->
            runOnUiThread { if (visible && generation == activeGeneration) {
                playbackDetails = details; showStatus(message)
                if (failed) {
                    // Native failure code of this session (kept after it stopped); empty when the
                    // stop was not a transport failure, e.g. a decoder fault or a local stop.
                    val failure = StreamHudNative.lastFailure().takeIf { it.isNotEmpty() }?.let(StreamFailureText::forClient)
                    stopPlayback(failure?.let { uiText(R.string.label_value, it.title, it.nextSteps.first()) } ?: message)
                    if (failure != null) playbackDetails = "${StreamFailureText.cardText(failure)}\n\n${HomeUiText.streamRawInfo}$message\n$details"
                    playbackFailureTitle = failure?.title
                }
                refreshUi()
            } }
        }.also { it.start(source) }
        if (modeChange?.waitingForFrame == true) {
            layout.removeCallbacks(modeTimeout)
            layout.postDelayed(modeTimeout, 25_000L)
        }
        val settings = hudStore.settings
        streamChrome.setHudMode(settings.mode)
        streamHud.start(settings)
    }

    private fun awaitPreviousPlayback() {
        val cancelled = java.util.concurrent.atomic.AtomicBoolean()
        val revision = playbackRequest.revision()
        playbackCloseWait = cancelled
        showStatus(uiText(R.string.main_closing))
        documentWorker.execute {
            val result = runCatching { if (cancelled.get()) false else videoWorker.awaitIdle(30_000) }
            runOnUiThread {
                if (playbackCloseWait !== cancelled) return@runOnUiThread
                playbackCloseWait = null
                if (isDestroyed || cancelled.get() || !playbackRequest.isCurrent(revision) || !wantsPlayback) return@runOnUiThread
                result.fold({ closed ->
                    if (closed) startHostPlayback() else stopPlayback(uiText(R.string.main_close_timeout))
                }, { failure -> stopPlayback(failure.message ?: uiText(R.string.main_close_failed)) })
            }
        }
    }

    private fun startPending() {
        val uri = pendingUri ?: return
        if (!visible || !surface.holder.surface.isValid) return
        pendingUri = null
        if (!playbackResourcesAvailable()) return
        playbackRequest.stop()
        inputs.resetSelection()
        releasePlayback(null)
        val activeGeneration = generation
        probe = SurfaceVideoProbe(applicationContext, surface.holder.surface, videoWorker, { message ->
            runOnUiThread { if (visible && generation == activeGeneration) showStatus(message) }
        }).also { it.start(uri) }
    }

    private fun stopPlayback(message: String, notice: HomeNotice = HomeNotice.Failure) {
        localNetwork.cancel()
        playbackCloseWait?.set(true); playbackCloseWait = null
        playbackRequest.stop()
        pendingQualityNotice = false
        inputs.resetSelection()
        val failure = videoWorker.failure()
        if (failure == null) releasePlayback(message, notice)
        else releasePlayback(uiText(R.string.main_release_failed, failure.message ?: failure.javaClass.simpleName), HomeNotice.Failure)
        if (fullscreen) setFullscreen(false)
    }

    private fun releasePlayback(message: String?, notice: HomeNotice = HomeNotice.Hidden) {
        generation++
        textComposer?.dismiss()
        composerInset = 0
        // A replacement Surface must earn its own codec and frame evidence.
        playbackDetails = message ?: uiText(R.string.main_preparing_video)
        probe?.close(); probe = null
        val oldPlayer = player; player = null
        playbackDisplay.restore(window)
        if (!wantsPlayback) streamTrial = null
        if (!wantsPlayback || modeChange?.waitingForFrame != true) finishModeChange()
        if (::streamHud.isInitialized) streamHud.stop()
        viewport.resetZoom()
        inputs.bind(null)
        oldPlayer?.close()
        if (::surface.isInitialized) surface.keepScreenOn = false
        if (::home.isInitialized && message != null) showStatus(message, notice)
    }

    private fun playbackResourcesAvailable(): Boolean {
        val failure = videoWorker.failure() ?: return true
        stopPlayback(uiText(R.string.main_release_failed, failure.message ?: failure.javaClass.simpleName))
        playbackDetails = failure.toString()
        return false
    }

    private fun setFullscreen(enabled: Boolean) {
        if (fullscreen == enabled) return
        fullscreen = enabled
        if (enabled) homeSoftInputMode = window.attributes.softInputMode
        window.setSoftInputMode(if (enabled) android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING else homeSoftInputMode)
        presentedInFullscreen = false
        streamChrome.dismissMenu()
        if (enabled) {
            streamChrome.setHudMode(hudStore.settings.mode)
            streamChrome.beginConnection()
        }
        home.visibility = if (enabled) View.GONE else View.VISIBLE
        videoArea.visibility = if (enabled) View.VISIBLE else View.INVISIBLE
        if (Build.VERSION.SDK_INT >= 33) {
            fullscreenBack?.let { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it) }
            fullscreenBack = null
            if (enabled) {
                val callback = OnBackInvokedCallback { handleStreamBack() }
                fullscreenBack = callback
                onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback)
            }
        }
        window.hideLunetSystemBars()
        layout.requestApplyInsets()
        refreshUi()
    }

    private fun handleStreamBack() {
        when {
            inputs.keyboardVisible -> inputs.showKeyboard(false)
            // Allow cancellation before the first frame, but keep a live session through surface recovery.
            !presentedInFullscreen && player?.hasPresentedFrame() != true -> stopPlayback(uiText(R.string.main_disconnected), HomeNotice.Disconnected)
            else -> streamChrome.toggleToolbar()
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (inputs.dispatch(event)) return true
        if (!fullscreen) {
            if (::home.isInitialized && home.onGamepadKey(event)) return true
            if (GamepadUi.dispatchConfirm(layout, event)) return true
            if (GamepadUi.isMenu(event)) {
                showSettings()
                return true
            }
        }
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: android.view.MotionEvent): Boolean =
        inputs.motion(event) || super.dispatchGenericMotionEvent(event)

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean {
        if (fullscreen && (keyCode == KeyEvent.KEYCODE_ESCAPE ||
                (Build.VERSION.SDK_INT < 33 && keyCode == KeyEvent.KEYCODE_BACK))) {
            handleStreamBack(); return true
        }
        if (!fullscreen && ::home.isInitialized && !event.isCanceled &&
            (keyCode == KeyEvent.KEYCODE_ESCAPE || (Build.VERSION.SDK_INT < 33 && keyCode == KeyEvent.KEYCODE_BACK)) &&
            home.backToWall()) return true
        return super.onKeyUp(keyCode, event)
    }

    private fun fitVideoSurface() {
        val keyboardHeight = maxOf(inputs.reservedHeight, composerInset)
        viewport.fit(videoAspect, fillPicture, keyboardHeight)
        streamChrome.setTyping(keyboardHeight > 0)
        streamChrome.updateControls(inputs.controlsHeight, inputs.keyboardVisible)
    }

    /** Diagnostic barrier runs off the UI thread, after each codec owner's finally block. */
    internal fun awaitPlaybackIdle(timeoutMillis: Long): Boolean {
        check(android.os.Looper.myLooper() != android.os.Looper.getMainLooper())
        return videoWorker.awaitIdle(timeoutMillis) && NativeBridge.nearbySnapshot()[0] == 0L
    }

    companion object {
        /** Boolean extra: open the components sheet ([ComponentsSheet]) on arrival. */
        const val EXTRA_OPEN_COMPONENTS = "com.langame.lunet.extra.OPEN_COMPONENTS"
        /** Debug-only (see [runDevAutomation]): comma-separated component ids to install. */
        const val EXTRA_DEV_INSTALL = "com.langame.lunet.extra.DEV_INSTALL"
        /** Debug-only (see [runDevAutomation]): session type to start, e.g. `vkcube`. */
        const val EXTRA_DEV_LAUNCH = "com.langame.lunet.extra.DEV_LAUNCH"
        /** Boolean extra: run [GpuCapabilityProbe.route] via the Linux session entry (App ICD Smoke). */
        const val EXTRA_FORCE_GPU_ROUTE = "com.langame.lunet.extra.FORCE_GPU_ROUTE"
        /** Debug or developer-preview: open a system tab or a library source. */
        const val EXTRA_OPEN_HOME_TAB = "com.langame.lunet.extra.OPEN_HOME_TAB"
        /** Debug or developer-preview: open settings. Never starts a session. */
        const val EXTRA_OPEN_SETTINGS = "com.langame.lunet.extra.OPEN_SETTINGS"
        /** Debug or developer-preview: open developer options. Never starts a session. */
        const val EXTRA_OPEN_DEVELOPER_OPTIONS = "com.langame.lunet.extra.OPEN_DEVELOPER_OPTIONS"
        private const val DEV_TAG = "LunetDevAuto"
        private const val PREVIEW_PREFS = "home_preview_intents"
        private const val PREVIEW_ALLOWED = "allowed"
    }

    private fun previewIntentsAllowed(): Boolean =
        DevComponentConfig.previewUiIntents || getSharedPreferences(PREVIEW_PREFS, MODE_PRIVATE).getBoolean(PREVIEW_ALLOWED, false)

    private fun enablePreviewIntents() {
        getSharedPreferences(PREVIEW_PREFS, MODE_PRIVATE).edit().putBoolean(PREVIEW_ALLOWED, true).apply()
    }

    /** Production stream entry after a local failure. Not gated by [previewIntentsAllowed]. */
    private fun openStreamFromLocalFailureIfRequested(intent: Intent) {
        if (!intent.getBooleanExtra(LocalFailureStreamEntry.EXTRA, false)) return
        intent.removeExtra(LocalFailureStreamEntry.EXTRA)
        openStreamTabFromLocalFailure()
    }

    internal fun openStreamTabFromLocalFailure() {
        if (!::home.isInitialized) return
        home.post { home.selectSource(HomeSource.Stream) }
    }

    /** Opens a tab or settings sheet only. Must not start a session or export data. */
    private fun applyPreviewIntent(intent: Intent) {
        if (!previewIntentsAllowed()) return
        val name = intent.getStringExtra(EXTRA_OPEN_HOME_TAB)
        val systemTab = SystemTab.entries.firstOrNull { it.name.lowercase() == name }
        val tab = HomeSource.fromExtra(name)
        val openSettings = intent.getBooleanExtra(EXTRA_OPEN_SETTINGS, false)
        val openDeveloper = intent.getBooleanExtra(EXTRA_OPEN_DEVELOPER_OPTIONS, false)
        intent.removeExtra(EXTRA_OPEN_HOME_TAB)
        intent.removeExtra(EXTRA_OPEN_SETTINGS)
        intent.removeExtra(EXTRA_OPEN_DEVELOPER_OPTIONS)
        if (systemTab == null && tab == null && !openSettings && !openDeveloper) return
        home.post {
            if (systemTab != null) home.selectTab(systemTab)
            else if (tab != null) home.selectSource(tab)
            when {
                openDeveloper -> showDeveloperOptions()
                openSettings -> showSettings()
            }
        }
    }

    private var transferCallback: ((Uri) -> Unit)? = null
    private var syncFolderCallback: ((Uri) -> Unit)? = null

    internal fun pickSyncFolder(done: (Uri) -> Unit) {
        val picker = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
        syncFolderCallback = done
        try {
            startActivityForResult(picker, 0x4754)
        } catch (_: android.content.ActivityNotFoundException) {
            syncFolderCallback = null
            LunetSheet(this, uiText(R.string.main_folder_picker_failed)).text(uiText(R.string.main_picker_disabled)).show()
        }
    }

    internal fun pickGameData(fileName: String?, mime: String, done: (Uri) -> Unit) {
        val action = if (fileName == null) Intent.ACTION_OPEN_DOCUMENT else Intent.ACTION_CREATE_DOCUMENT
        val picker = Intent(action).addCategory(Intent.CATEGORY_OPENABLE).setType(mime)
        if (fileName != null) picker.putExtra(Intent.EXTRA_TITLE, fileName)
        transferCallback = done
        try {
            startActivityForResult(picker, 0x4753)
        } catch (_: android.content.ActivityNotFoundException) {
            transferCallback = null
            LunetSheet(this, uiText(R.string.main_file_open_failed)).text(uiText(R.string.main_picker_disabled)).show()
        }
    }

    @Deprecated("Framework folder picker still uses the Activity result callback.")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (LunetUpdates.result(this, requestCode, resultCode, data)) return
        if (requestCode == ArcadeTab.PICK_MEDIA) {
            if (resultCode == RESULT_OK) home.onArcadePicked(data)
            return
        }
        if (requestCode == 0x4754) {
            val callback = syncFolderCallback
            syncFolderCallback = null
            if (resultCode == RESULT_OK) data?.data?.takeIf { it.scheme == "content" }?.let { callback?.invoke(it) }
            return
        }
        if (requestCode == 0x4753) {
            val callback = transferCallback
            transferCallback = null
            if (resultCode == RESULT_OK) data?.data?.takeIf { it.scheme == "content" }?.let { callback?.invoke(it) }
            return
        }
    }
}
