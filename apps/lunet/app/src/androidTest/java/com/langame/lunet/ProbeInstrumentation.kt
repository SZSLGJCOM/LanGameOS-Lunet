package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.graphics.Bitmap
import android.net.Uri
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.view.SurfaceView
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.Button
import android.widget.TextView

/** Runs packaged JNI checks and real decoder/session flows on the device. */
class ProbeInstrumentation : Instrumentation() {
    private var options = Bundle()
    override fun onCreate(arguments: Bundle?) { options = arguments ?: Bundle(); super.onCreate(arguments); start() }

    override fun callActivityOnCreate(activity: Activity, state: Bundle?) {
        prepareFixtureScreen(activity)
        super.callActivityOnCreate(activity, state)
    }

    override fun callActivityOnDestroy(activity: Activity) {
        restoreFixtureScreen(activity)
        super.callActivityOnDestroy(activity)
    }

    override fun onStart() {
        val result = Bundle()
        try {
            if (options.getString("appLanguage") == "true") {
                result.putString("stream", verifyAppLanguage(this))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("offlineDesktop") == "true") {
                result.putString("stream", verifyOfflineDesktop(this))
                finish(Activity.RESULT_OK, result)
                return
            }
            val streamIme = options.getString("streamIme")
            if (streamIme == "true" || streamIme == "typing") {
                result.putString("stream", verifyStreamIme(this, typeOnKeyboard = streamIme == "typing"))
                finish(Activity.RESULT_OK, result)
                return
            }
            val guestIme = options.getString("guestIme")
            if (guestIme == "true" || guestIme == "typing" || guestIme == "rename") {
                result.putString("stream", verifyGuestIme(this, guestIme))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("inputToolbar") == "true") {
                verifySessionInputChrome(this)
                verifyKeyboardScrolling(this)
                result.putString("stream", "Game toolbar gestures, auto-hide, touch modes and streaming keyboard passed")
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("virtualPad") == "true") {
                onMainChecked("Virtual pad gestures") { checkVirtualPadTouches(targetContext) }
                verifyControllerControls(this)
                verifyRemoteKeyboardOwnership(this)
                result.putString("stream", "Virtual pad gestures, controller hotplug and keyboard ownership passed")
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("decodedEnhancement") == "true") {
                result.putString("stream", verifyDecodedVideoEnhancement(this, options.getString("decoder"),
                    options.getString("expectNativeFallback") == "true"))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("enhancementColor") == "true") {
                verifyEnhancementColorOffscreen()
                result.putString("stream", "Actual GLES3 non-encoding framebuffer and production sRGB transfer shader match independent sRGB/SMPTE170M/linear reference values. API29–32 and unknown/P3/HDR color metadata policy rejection passed. Offscreen GPU checks only, not a window or decoder integration.\n")
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("enhancement") == "true") {
                result.putString("stream", verifyEnhancementQueuedColor() + verifyVideoEnhancement(this))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("pcInternet") == "true") {
                result.putString("stream", PcLanChecks.internet(targetContext))
                finish(Activity.RESULT_OK, result)
                return
            }
            options.getString("pcLan")?.let { mode ->
                result.putString("stream", PcLanChecks.run(this, mode, options))
                finish(Activity.RESULT_OK, result)
                return
            }
            options.getString("localNetwork")?.let { mode ->
                result.putString("stream", verifyLocalNetworkPermission(this, mode))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("textInput") == "true") {
                verifyImeTextComposition(this)
                verifyClipboardBridge(this)
                result.putString("stream", "Android IME composing/commit/send, Unicode, byte bound, cancellation, closed JNI generations, and actual Android clipboard bridge in both directions with departed-session fencing passed; remote fixture evidence only.\n")
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.containsKey("pairHost")) {
                result.putString("stream", verifyNearbyPairingJourney(this, options))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("streamViewport") == "true") {
                result.putString("stream", verifyStreamViewport(this))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("gameDisplay") == "true") {
                result.putString("stream", verifyGameDisplay(this))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("performanceHud") == "true") {
                result.putString("stream", verifyPerformanceHud(this))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("arcadeReview") == "true") {
                result.putString("stream", verifyArcadeControls(this))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("coverNetwork") == "true") {
                result.putString("stream", verifyCoverNetwork(targetContext))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("epicReview") == "true") {
                result.putString("stream", verifyEpicEntry(this))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("epicStatus") == "true") {
                result.putString("stream", epicDeviceStatus(targetContext))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("epicBootstrap") == "true") {
                result.putString("stream", verifyEpicBootstrap(targetContext))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("store") == "true") {
                result.putString("stream", SteamClientChecks.run(targetContext) + EpicClientChecks.run(targetContext))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("uiReview") == "true") {
                result.putString("stream", captureUiReview(this))
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("design") == "true") {
                verifyControllerControls(this)
                verifyLunetDesign(this)
                result.putString("stream", "Lunet native UI: responsive home, sheets, picture preferences, stream menu, gamepad cancellation and landscape layout passed. Android 17 large-screen orientation is controlled by the device. Fixture UI evidence only.\n")
                finish(Activity.RESULT_OK, result)
                return
            }
            if (options.getString("diagnosticShare") == "true") {
                DiagnosticShareProviderContractTest().verify(targetContext)
                result.putString("stream", "DiagnosticShareProviderContractTest: isolated narrow ZIP share contract passed.\n")
                finish(Activity.RESULT_OK, result)
                return
            }
            val direct = options.getString("direct") == "true"
            val nearby = options.getString("nearby") == "true" || direct
            val surface = options.getString("surface") == "true"
            require(!direct || options.getString("restored") != "true") {
                "Direct connection consumes its file once; verify restored hosts in a separate run"
            }
            require(!(nearby && surface) && (options.getString("storage") != "true" || (!nearby && !surface))) {
                "Select a single storage, Nearby, or Surface probe path"
            }
            val expectedAdmission = options.getString("admission")?.also {
                require(it in setOf("hardware", "software", "emulator")) { "Unknown admission requirement: $it" }
                require(nearby || surface) { "An admission requirement needs a Nearby or Surface probe" }
            }
            val expectedMime = options.getString("mime")?.also {
                require(it in setOf("video/avc", "video/hevc", "video/av01")) { "Unknown video MIME: $it" }
            }
            val soakSeconds = integerOption("soakSeconds", 0, 0..1_800)
            require(soakSeconds == 0 || nearby) { "Continuous observation requires a Nearby host" }
            val surfaceTarget = if (surface) VideoTarget(expectedMime ?: "video/avc",
                integerOption("width", 1920, 1..3840), integerOption("height", 1080, 1..2160),
                integerOption("fps", 60, 1..120), 1) else null
            require(surface || listOf("width", "height", "fps").none(options::containsKey)) {
                "Explicit width, height and fps configure the Surface fixture; Nearby uses the actual host grant"
            }
            check(!NativeBridge.acceptSurfaceProbe("video/avc", 1920, 1080, 60, 1, false, 1))
            check(!NativeBridge.acceptSurfaceProbe("video/avc", 1920, 1080, 60, 1, true, 0))
            check(!NativeBridge.acceptSurfaceProbe("video/hevc", -1, 1080, 60, 1, true, 1))
            check(!NativeBridge.acceptSurfaceProbe("video/hevc", 1920, 1080, 60, 0, true, 1))
            check(!NativeBridge.acceptSurfaceProbe("video/unknown", 1920, 1080, 60, 1, true, 1))
            // Synthetic positive control proves the ABI, not hardware rendering.
            check(NativeBridge.acceptSurfaceProbe("video/hevc", 1920, 1080, 60000, 1001, true, 1))
            val evidence = StringBuilder("JNI ABI: 6 admission boundary checks passed\n")
            if (!nearby && !surface && options.getString("storage") != "true") {
                verifyRemoteKeyboardMapping()
                verifyStreamInputBinding()
                verifyNearbyIdentityBridge()
                evidence.append("Nearby JNI: generated certificate fingerprint and closed session controls passed\n")
                verifyDecoderRecoveryBudget()
                verifyPlaybackPreferences()
                verifyRecoveryPreservesUserCapabilities()
                evidence.append("Recovery policy: H264/SDR cannot switch to HEVC/HDR; exact current mode, user 30FPS/dimensions, bitrate and static 60000/1001, 10FPS and 1/2FPS target/profile preservation through stream configuration with no recovery inventory, failed exact-probe and unnegotiated-policy rejection passed\n")
                evidence.append(verifyReceiverCurrentModeProbes(targetContext))
                evidence.append("Playback preferences: exact codec/color combinations and unavailable HDR rejection passed\n")
                verifyAudioPlaybackLiveness()
                evidence.append("Audio liveness: initial silence, drained silence, four actual stalls and PCM progress passed\n")
                evidence.append("Decoder recovery: bounded retries and first-frame deadlines passed\n")
                evidence.append("Playback timing: ${verifyPlaybackTiming()} pure clock/scheduling scenarios passed\n")
                for (operation in listOf<() -> Unit>({ NativeBridge.gamepadButton(0, 0, true) },
                    { NativeBridge.gamepadAxis(0, 0, 1) })) {
                    val failure = runCatching(operation).exceptionOrNull()
                    check(failure is IllegalStateException && failure.message == "Lunet input generation is closed")
                }
                evidence.append("Gamepad JNI generation boundaries passed\n")
                verifyRemoteKeyboardOwnership(this)
                verifyKeyboardScrolling(this)
                evidence.append("Keyboard mappings, local system keys and closed JNI generation passed\n")
                evidence.append("Panel and physical keyboard held-key ownership passed\n")
                evidence.append("Attached keyboard scrolling and Ctrl/A/Ctrl/Tab sequence passed at two viewport heights; fixture events only\n")
                evidence.append("Synthetic decoder preparation: ${verifyDecoderPreparation()} ownership/failure cases passed; no hardware evidence\n")
                evidence.append("Synthetic decoder performance: ${verifyDecoderPerformance()} metadata/ordering cases passed; no throughput evidence\n")
                evidence.append("Synthetic playback lifecycle: ${verifyPlaybackLifecycle(targetContext)} cancellation/handoff cases passed; no hardware evidence\n")
            }
            if (options.getString("storage") == "true") {
                verifyDebugLocalConnection(targetContext)
                verifyGrantStorage(targetContext)
                var activity = launchHome()
                awaitStatus(activity) { it.contains("已恢复") }
                click(activity, "详情"); clickDialog("移除主机"); clickDialog("确认移除")
                awaitStatus(activity) { it.contains("主机已移除") }
                check(GrantStore(targetContext).load() == null)
                check(!java.security.KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
                    .containsAlias("com.langame.lunet.paired-host"))
                runOnMainSync { activity.finish() }
                check((activity as MainActivity).awaitPlaybackIdle(3_000))
                activity = launchHome()
                awaitStatus(activity) { it.contains("添加同一网络") }
                evidence.append("Keystore GCM tamper rejection, invalid import preservation, random IV, process restore, remove and empty relaunch passed\n")
            } else if (nearby) {
                // Exercise the normal homepage; no local clip or Surface probe precedes connection.
                var activity = launchProbeActivity(this, connectLocalHost = direct)
                awaitStatus(activity) { !it.contains("正在读取") }
                if (direct) {
                    evidence.append("Debug local connection launched through MainActivity\n")
                } else if (options.getString("restored") == "true") {
                    awaitStatus(activity) { it.contains("已恢复") }
                    evidence.append("Encrypted host restored after process restart\n")
                } else {
                    val importedUri = Uri.fromFile(targetContext.filesDir.resolve("nearby-grant.json"))
                    // Explicit instrumentation fixture: ordinary users pair in NearbyHostPicker.
                    GrantStore(targetContext).importGrant(importedUri).close()
                    verifyGrantStorage(targetContext)
                    runOnMainSync { activity.finish() }
                    check((activity as MainActivity).awaitPlaybackIdle(3_000))
                    activity = launchHome()
                    awaitStatus(activity) { it.contains("已恢复") }
                    evidence.append("Keystore fixture persistence, tamper rejection and Activity relaunch restore passed; discovery/pairing is separate\n")
                }
                val touchTarget = options.getString("touchTarget") == "true"
                if (touchTarget) {
                    require(options.getString("restored") == "true")
                    onMainChecked("Open the paired desktop") {
                        lunetViews(activity).filterIsInstance<LunetHomeView>().single().selectSource(HomeSource.Stream)
                    }
                    waitForIdleSync()
                }
                if (!direct) click(activity, "连接主机")
                val playing = awaitStatus(activity) { NativeBridge.nearbySnapshot()[1] >= 120 }
                if (touchTarget) {
                    val main = activity as MainActivity
                    try {
                        evidence.append(verifyLiveTouchTarget(this, main))
                        if (options.getString("modeSwitch") == "true") {
                            evidence.append(verifyLivePlaybackModes(this, main, false))
                        }
                    } finally {
                        runOnMainSync { main.finish() }
                        check(main.awaitPlaybackIdle(5_000))
                    }
                    result.putString("stream", evidence.toString())
                    finish(Activity.RESULT_OK, result)
                    return
                }
                val initialSnapshot = NativeBridge.nearbySnapshot()
                val admission = verifyCurrentPlayback(activity, expectedMime, expectedAdmission)
                evidence.append("${admission.description}\n")
                if (options.getString("audio") == "true") {
                    awaitStatus(activity) { NativeBridge.nearbySnapshot()[4] >= 9_600 }
                    val audio = NativeBridge.nearbySnapshot()
                    check(audio[3] >= 9_600 && audio[5] > 0) { "No decoded non-silent host audio reached AudioTrack" }
                    evidence.append("Actual Opus/AudioTrack passed: decoded=${audio[3]}, played=${audio[4]}, nonzeroSamples=${audio[5]}\n")
                }
                evidence.append("Actual Nearby host stream passed\n$playing\nRendered callbacks: ${initialSnapshot[1]}\n")
                sendStatus(1, Bundle().apply { putString("stream", evidence.toString()) })
                saveScreenshot()
                if (options.getString("modeSwitch") == "true") {
                    try {
                        evidence.append(verifyLivePlaybackModes(this, activity as MainActivity, options.getString("audio") == "true"))
                        saveScreenshot("lunet-live-mode-switch.png")
                    } finally {
                        runOnMainSync { activity.finish() }
                        check((activity as MainActivity).awaitPlaybackIdle(5_000)) { "Mode-switch validation retained a playback owner" }
                    }
                    result.putString("stream", evidence.toString())
                    finish(Activity.RESULT_OK, result)
                    return
                }
                observePlaybackSoak(this, admission, soakSeconds, options.getString("audio") == "true", timingSnapshot = {
                    var timing: PlaybackTimingSnapshot? = null
                    runOnMainSync { timing = (activity as MainActivity).playbackTimingSnapshot() }
                    timing
                }) {
                    checkPlaybackStatus(readStatus(activity))
                }
                if (soakSeconds > 0) evidence.append("Continuous playback observation completed: ${soakSeconds}s; callbacks are not frame-rate measurements\n")
                if (options.getString("keyboard") == "true") {
                    verifyKeyboardUi(this, activity)
                    evidence.append("Remote keyboard UI and activity dispatch completed; host evidence is separate\n")
                }
                if (options.getString("inputHold") == "true") verifyPointerUi(this, activity, admission)
                else if (options.getString("pointer") == "true") verifyPointerUi(this, activity, admission, holdForExternalDisconnect = false)
                if (options.getString("rotation") == "true") {
                    runOnMainSync { activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE }
                    awaitStatus(activity) { activity.resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE }
                    check(!activity.isDestroyed) { "Rotation destroyed the paired host owner" }
                    awaitNewFrames(activity, admission)
                    // Start from the settled hidden state, independent of time spent in the earlier checks.
                    awaitStatus(activity) {
                        onMainChecked("Wait for the live toolbar to hide") {
                            views(activity).filterIsInstance<StreamChrome>().single().let { it.isShown && !it.toolbarVisible }
                        }
                    }
                    awaitNewFrames(activity, admission)
                    val owner = onMainChecked("Current playback owner") { (activity as MainActivity).playbackSessionIdentity() }
                    check(owner != 0L)
                    for (visible in listOf(true, false)) {
                        check(withLiveStreamToolbar(activity, visible)) {
                            "Expected system Back to change toolbar visibility to $visible"
                        }
                        if (visible) saveScreenshot("lunet-landscape.png")
                        awaitNewFrames(activity, admission)
                        check(onMainChecked("Back keeps the session") { (activity as MainActivity).playbackSessionIdentity() } == owner)
                    }
                    click(activity, "断开")
                    awaitStatus(activity) { views(activity).any { view -> view.contentDescription == "连接主机" && view.isShown } }
                    check((activity as MainActivity).awaitPlaybackIdle(3_000)) { "Disconnect did not release the streaming owner" }
                    click(activity, "连接主机")
                    awaitNewFrames(activity, admission)
                    runOnMainSync { activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE }
                    awaitStatus(activity) { activity.resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE }
                    awaitNewFrames(activity, admission)
                    click(activity, "详情")
                    runOnMainSync { views(activity).filterIsInstance<SurfaceView>().single().visibility = View.GONE }
                    awaitStatus(activity) { NativeBridge.nearbySnapshot()[0] == 0L }
                    check((activity as MainActivity).awaitPlaybackIdle(5_000))
                    val recoveringDetails = awaitPlaybackDetails { it.contains("正在恢复播放画面") }
                    check(presentedDetailsFrames(recoveringDetails) == null && !recoveringDetails.contains("低延迟模式")) {
                        "Destroyed Surface retained codec or frame evidence in the open details panel"
                    }
                    saveScreenshot("lunet-details-recovering.png")
                    runOnMainSync { views(activity).filterIsInstance<SurfaceView>().single().visibility = View.VISIBLE }
                    awaitStatus(activity) { NativeBridge.nearbySnapshot()[1] >= 30 }
                    awaitPlaybackDetails { (presentedDetailsFrames(it) ?: 0) > 0 && it.contains("低延迟模式") }
                    saveScreenshot("lunet-details-resumed.png")
                    clickDialog("关闭")
                    val resumedAdmission = verifyCurrentPlayback(activity, expectedMime, expectedAdmission)
                    check(resumedAdmission.nativeValue == admission.nativeValue) { "Surface recreation changed decoder admission" }
                    evidence.append("Surface recreation ${resumedAdmission.description}\n")
                    if (options.getString("audio") == "true") awaitStatus(activity) { NativeBridge.nearbySnapshot()[4] >= 4_800 }
                    check(!activity.isDestroyed && NativeBridge.nearbySnapshot()[0] == 1L)
                    evidence.append("Landscape/reverse landscape, fullscreen Back, actual Surface destruction/recreation passed with one session\n")
                }
                if (options.getString("foregroundPlayback") == "true") {
                    try {
                        verifyForegroundPlaybackStop(this, activity as MainActivity)
                        click(activity, "连接主机")
                        awaitStatus(activity) { NativeBridge.nearbySnapshot().let { it[0] == 1L && it[1] >= 60 && it[4] >= 4_800 } }
                        click(activity, "断开")
                        awaitStatus(activity) { it.contains("连接已断开") }
                        check(activity.awaitPlaybackIdle(5_000) && NativeBridge.nearbySnapshot()[0] == 0L)
                        evidence.append("Actual Activity background stop retired live audio/video and callback owners; foreground return stayed disconnected until an explicit user reconnect; new audio/video then explicit disconnect released the session.\n")
                    } finally {
                        runOnMainSync { activity.finish() }
                        check((activity as MainActivity).awaitPlaybackIdle(5_000))
                    }
                    result.putString("stream", evidence.toString())
                    finish(Activity.RESULT_OK, result)
                    return
                }
                click(activity, "断开")
                awaitStatus(activity) { it.contains("连接已断开") }
                check((activity as MainActivity).awaitPlaybackIdle(3_000)) { "Playback did not release after disconnect" }
                check(NativeBridge.nearbySnapshot()[0] == 0L)
                click(activity, "详情")
                // Disconnect returns to Home; Details now opens the saved host,
                // whose metadata must not retain the retired playback evidence.
                val stoppedDetails = awaitSheetDetails("主机详情") { it.contains("连接主机") }
                check(presentedDetailsFrames(stoppedDetails) == null && !stoppedDetails.contains("低延迟模式")) {
                    "Disconnected session retained codec or frame evidence"
                }
                clickDialog("关闭")
                evidence.append("Playback details refreshed live; disconnected host details contain no retired codec/frame evidence\n")
                if (direct) {
                    activity = recreateProbeActivity(this, activity)
                    awaitStatus(activity) { it.contains("已恢复") }
                    check(NativeBridge.nearbySnapshot()[0] == 0L) { "Recreation unexpectedly reconnected a consumed direct request" }
                    evidence.append("Consumed direct Intent restored its encrypted host after Activity.recreate without automatic playback\n")
                }
                onMainChecked("Rapid connect cancellation") {
                    val connect = views(activity).single { it.contentDescription == "连接主机" }
                    val disconnect = views(activity).single { it.contentDescription == "断开连接" }
                    repeat(12) { connect.performClick(); disconnect.performClick() }
                }
                // Observe completion receipts without inserting a queue entry.
                check((activity as MainActivity).awaitPlaybackIdle(5_000)) { "Rapid cancellation left a session owner" }
                check(NativeBridge.nearbySnapshot()[0] == 0L)
                check(Thread.getAllStackTraces().keys.none {
                    it.isAlive && it.name in setOf("lunet-nearby-render", "lunet-render-events")
                }) { "Surface callback thread survived cancellation" }
                evidence.append("12 rapid connect/disconnect handoffs: no session or Surface callback owner remained\n")
                // Normal paired hosts finish control-plane negotiation separately from
                // the video worker. Reconnect only when the production control is ready.
                awaitStatus(activity) {
                    onMainChecked("Await reconnect control") {
                        views(activity).any { it.contentDescription == "连接主机" && it.isShown && it.isEnabled }
                    }
                }
                click(activity, "连接主机")
                val reconnected = awaitStatus(activity) { NativeBridge.nearbySnapshot()[1] >= 60 }
                val reconnectedAdmission = verifyCurrentPlayback(activity, expectedMime, expectedAdmission)
                check(reconnectedAdmission.nativeValue == admission.nativeValue) { "Reconnect changed decoder admission" }
                evidence.append("Reconnect ${reconnectedAdmission.description}\n")
                evidence.append("Disconnect/reconnect passed\n$reconnected\nRendered callbacks: ${NativeBridge.nearbySnapshot()[1]}\n")
                click(activity, "断开")
                awaitStatus(activity) { it.contains("连接已断开") }
                check((activity as MainActivity).awaitPlaybackIdle(3_000))
                if (options.getString("remove") == "true") {
                    click(activity, "详情")
                    clickDialog("移除主机")
                    clickDialog("确认移除")
                    awaitStatus(activity) { it.contains("主机已移除") }
                    check(GrantStore(targetContext).load() == null)
                    check(!java.security.KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
                        .containsAlias("com.langame.lunet.paired-host"))
                    runOnMainSync { activity.finish() }
                    check((activity as MainActivity).awaitPlaybackIdle(3_000))
                    activity = launchHome()
                    awaitStatus(activity) { it.contains("添加同一网络") }
                    onMainChecked("No connect action after host removal") {
                        check(views(activity).none { it.contentDescription == "连接主机" && it.isShown })
                    }
                    check(NativeBridge.nearbySnapshot()[0] == 0L)
                    evidence.append("Remove host revoked encrypted file and Keystore key; relaunch retained no host\n")
                }
            } else if (surface) {
                val target = requireNotNull(surfaceTarget)
                val uri = generateSurfaceFixture(targetContext, target.mime, target)
                val activity = launchProbeActivity(this, uri)
                val status = awaitStatus(activity) { it.contains("验证完成") }
                onMainChecked("Local Surface playback does not wait for a network host") {
                    check(views(activity).none { it.contentDescription == "连接进度" && it.isShown })
                }
                check((activity as MainActivity).awaitPlaybackIdle(3_000)) { "Surface probe reported completion before successful release" }
                val admission = verifySurfaceProbeAdmission(status, target, expectedAdmission)
                evidence.append("${admission.description}\n")
                evidence.append("Actual Surface decode passed\n$status\n")
                saveScreenshot()
            }
            result.putString("stream", evidence.toString())
            finish(Activity.RESULT_OK, result)
        } catch (failure: Throwable) {
            result.putString("stream", "Lunet instrumentation failed: ${failure.stackTraceToString()}\n")
            finish(Activity.RESULT_CANCELED, result)
        }
    }

    private fun views(activity: Activity): List<View> {
        fun children(view: View): List<View> = listOf(view) + if (view is ViewGroup)
            (0 until view.childCount).flatMap { children(view.getChildAt(it)) } else emptyList()
        return children(activity.findViewById(android.R.id.content))
    }

    private fun click(activity: Activity, label: String) {
        when (label) {
            "连接主机" -> clickLunetView(this, activity, "连接主机")
            "断开" -> clickLiveStreamTool(this, activity, "断开连接")
            "详情" -> {
                val atHome = onMainChecked("Locate details entry") {
                    lunetViews(activity).filterIsInstance<LunetHomeView>().single().isShown
                }
                if (atHome) {
                    clickLunetView(this, activity, "主机详情")
                } else { clickLiveStreamTool(this, activity, "串流菜单"); clickDialog("播放详情") }
            }
            else -> clickLunetView(this, activity, label)
        }
    }

    private fun clickDialog(label: String) = clickLunetDialog(this, label)

    private fun awaitStatus(activity: Activity, complete: (String) -> Boolean): String {
        val deadline = System.nanoTime() + 25_000_000_000L
        var status = ""
        while (System.nanoTime() < deadline) {
            status = readStatus(activity)
            checkPlaybackStatus(status)
            if (complete(status)) return status
            Thread.sleep(100)
        }
        error("Lunet UI timeout: $status")
    }

    private fun readStatus(activity: Activity): String {
        var status = ""
        runOnMainSync { status = (activity as MainActivity).playbackStatus() }
        return status
    }

    private fun checkPlaybackStatus(status: String) {
        check(!status.contains("失败") && !status.contains("无法完成") &&
            !status.contains("无效") && !status.contains("已停止")) { status }
    }

    private fun integerOption(name: String, default: Int, allowed: IntRange): Int {
        val value = options.getString(name) ?: return default
        return requireNotNull(value.toIntOrNull()) { "$name must be an integer" }.also {
            require(it in allowed) { "$name must be in ${allowed.first}..${allowed.last}" }
        }
    }


    private fun launchHome() = launchProbeActivity(this)

    private fun awaitNewFrames(activity: Activity, admission: PlaybackAdmissionEvidence) {
        val before = NativeBridge.nearbySnapshot()[1]
        awaitStatus(activity) {
            val now = NativeBridge.nearbySnapshot()
            if (now[0] == 1L && now[1] > 0) admission.verifyActive(now)
            now[0] == 1L && (now[1] > before + 20 || now[1] in 30 until before)
        }
    }

    private fun verifyCurrentPlayback(activity: Activity, mime: String?, admission: String?): PlaybackAdmissionEvidence {
        click(activity, "详情")
        try {
            val initial = awaitPlaybackDetails { presentedDetailsFrames(it) != null }
            val firstCount = requireNotNull(presentedDetailsFrames(initial))
            val details = awaitPlaybackDetails { (presentedDetailsFrames(it) ?: 0) > firstCount }
            check(details.contains("低延迟模式：")) { "Live playback omitted its low-latency request status" }
            return verifyPlaybackAdmission(NativeBridge.nearbySnapshot(), details, mime, admission)
        } finally { clickDialog("关闭") }
    }

    private fun awaitPlaybackDetails(complete: (String) -> Boolean): String =
        awaitSheetDetails("播放详情", complete)

    private fun awaitSheetDetails(title: String, complete: (String) -> Boolean): String {
        val deadline = System.nanoTime() + 5_000_000_000L
        var details = ""
        fun hasHeading(node: AccessibilityNodeInfo): Boolean =
            (node.isHeading && node.text?.toString() == title) ||
                (0 until node.childCount).any { node.getChild(it)?.let(::hasHeading) == true }
        while (System.nanoTime() < deadline) {
            if (android.os.Build.VERSION.SDK_INT >= 34) uiAutomation.clearCache()
            val root = uiAutomation.rootInActiveWindow
            details = root?.let { accessibilityText(it).joinToString("\n") }.orEmpty()
            // Settings also contains a Host Details action. Its label is not
            // evidence that the destination sheet has become the active window.
            if (root != null && hasHeading(root) && complete(details)) return details
            Thread.sleep(50)
        }
        error("$title did not update: $details")
    }

    private fun accessibilityText(node: AccessibilityNodeInfo): List<String> {
        val result = mutableListOf<String>()
        node.text?.toString()?.let(result::add)
        for (index in 0 until node.childCount) node.getChild(index)?.let { result += accessibilityText(it) }
        return result
    }

    private fun saveScreenshot(name: String = "lunet-surface.png") {
        val screenshot = requireNotNull(uiAutomation.takeScreenshot())
        requireNotNull(targetContext.getExternalFilesDir(null)).resolve(name).outputStream().use {
            check(screenshot.compress(Bitmap.CompressFormat.PNG, 100, it))
        }
        screenshot.recycle()
    }
}
