package com.langame.lunet

import android.app.ActivityManager
import android.app.Dialog
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.IBinder
import android.os.SystemClock
import android.util.Log
import android.view.Gravity
import android.view.WindowInsets
import android.hardware.input.InputManager
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.ProgressBar
import android.widget.TextView
import java.io.File
import java.io.IOException
import java.lang.ref.WeakReference
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import kotlin.math.roundToInt
import android.view.inputmethod.InputConnection
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher

/**
 * Displays a guest owned by [LinuxSessionService]. Reattach the Surface on a
 * rebuild and detach it when hidden. [LinuxPointerInput] handles pointer and
 * keyboard events. Native input handles the gamepad.
 *
 * [EXTRA_TYPE] selects the guest. [EXTRA_STEAM_DIR] locates the library and
 * [EXTRA_GAME] selects per-game settings, including the virtual pad layout.
 * System Back toggles the toolbar in play. Select + Start opens the session menu directly.
 */
class LinuxSessionActivity : LunetActivity(), SurfaceHolder.Callback {
    private var service: LinuxSessionService? = null
    /** Handle this Activity instance last attached; ignore teardown for a newer session. */
    private var attachedHandle = 0L
    private var surfaceHolder: SurfaceHolder? = null
    private var lastAttachedSurface: Surface? = null
    private var lastAttachedWidth = 0
    private var lastAttachedHeight = 0
    private var adpfBoundHandle = 0L
    private var adpfBoundTidCount = 0
    private val pointerInput by lazy { LinuxPointerInput(resources.displayMetrics.density, handle = ::handle) }
    private val ui = Handler(Looper.getMainLooper())
    private val io = Executors.newSingleThreadExecutor { r -> Thread(r, "lunet-session-io").apply { isDaemon = true } }
    /** UI attempt ownership includes explicit launch/retry, stop, cancellation and destruction. */
    private val pollGeneration = SessionUiPollGeneration()
    /** Opaque layer over the Surface until the guest has a first frame; also shows failures. */
    private lateinit var takeover: SessionTakeoverView
    /** Null for engineering fixtures (x11echo / ximecho), which keep the progress-only overlay. */
    private var takeoverPolicy: SessionTakeoverPolicy? = null
    private lateinit var progressLabel: TextView
    private lateinit var progressBar: ProgressBar
    private lateinit var virtualPad: VirtualPadView
    private lateinit var gyroAim: GyroAimController
    private lateinit var padOutput: LinuxPadOutput
    private var padLayoutRevision = 0L
    private var nextPadWarning = 0L
    private lateinit var hotkeyBar: LinuxHotkeyBar
    private lateinit var perfOverlay: PerfOverlay
    private lateinit var sessionSettings: SessionGameSettings
    private lateinit var hudStore: SessionHudStore
    private lateinit var chordHint: TextView
    private var chordHintShown = false
    private lateinit var surfaceView: SurfaceView
    private lateinit var seatCursor: SeatCursorView
    private lateinit var inputChrome: SessionInputChrome
    private lateinit var imeAnchor: GuestImeAnchor
    private lateinit var typingFocus: TypingFocus
    /** Steam and games default to the virtual pad. Keep launcher and installer buttons clear. */
    private var gamepadUiRequested = false
    private var userPadVisible: Boolean? = null
    private var profileWantsPad = true
    /** The pad steps aside while a physical gamepad is used, back on a touch. */
    private val padAutoHide = PadAutoHide()
    /** The player's own pad layout (per game, local), the edit bar and whether it is open. */
    private lateinit var padStore: ScreenPadStore
    private lateinit var padEditBar: PadEditBar
    private var padLayoutKey = ScreenPadLayout.key(null, null)
    /** The game whose profile the pad came from; its layout is written back there (E4). */
    private var padGame: String? = null
    private var editingPad = false
    /** One perfSample loop for the detailed overlay and the compact HUD. */
    private lateinit var perfSampler: PerfSampler
    /** Android 12+ ADPF performance hint & thermal headroom session (Snapdragon + Dimensity). */
    private lateinit var adpfSession: AdpfPerformanceSession
    private var imeLifecyclePaused = false
    private var imeIcFocused = false
    private var lastImeWanted: Boolean? = null
    private var loginInputHandle = 0L

    private enum class SessionFiles { Pending, Preparing, Ready }
    private var sessionFiles = SessionFiles.Pending
    private var awaitingRootfsImport = false
    private var rootfsInstaller: GuestRootfsInstaller? = null
    /** Full-screen first-run Steam ARM64 bootstrap setup overlay (replaces stacked dialogs). */
    private lateinit var rootContainer: FrameLayout
    private var preparingSteamBootstrap = false
    private var steamSetupOverlay: SteamSetupOverlay? = null
    /** Physical key code → key code it sends, from the game's input profile. */
    @Volatile private var remap: Map<Int, Int> = emptyMap()
    /** Select + Start opens the session menu; every other gamepad key still goes to the guest. */
    private val menuChord = SessionMenuChord()
    private val inputDevices = object : InputManager.InputDeviceListener {
        override fun onInputDeviceAdded(deviceId: Int) = Unit
        override fun onInputDeviceChanged(deviceId: Int) = onInputDeviceRemoved(deviceId)
        override fun onInputDeviceRemoved(deviceId: Int) {
            menuChord.releaseDevice(deviceId)
            pointerInput.releaseDevice(deviceId)
            if (this@LinuxSessionActivity::padOutput.isInitialized) padOutput.releaseDevice(deviceId, remap)
        }
    }
    /** The session menu or one of its follow-up sheets while shown. */
    private var sessionSheet: Dialog? = null
    /** API 33+ system back (predictive back by default at targetSdk 36+) → [onSessionBack]. */
    private var backCallback: OnBackInvokedCallback? = null
    /** 「打开键盘」 from the menu: shown once this window has focus again. */
    private var pendingKeyboard = false

    /** The first end request wins (quiet exit, menu, panel buttons, finishing); see [SessionEndGuard]. */
    private val endGuard = SessionEndGuard()

    /** Structured session timeline (`guest/run/session-events.jsonl`) for post-mortem diagnostics. */
    private var stageTracker = SessionStageTracker(startMs = SystemClock.elapsedRealtime())
    private var firstFrameLogged = false
    private var lastStageThermalTier: String? = null

    private fun flushStageTimeline(memorySnapshot: String? = null) {
        val dir = File(filesDir, "guest/run")
        val tracker = stageTracker
        try {
            io.execute {
                try {
                    tracker.writeToFile(File(dir, "session-events.jsonl"))
                    if (memorySnapshot != null) {
                        val counters = File("/proc/meminfo").useLines { SessionStageTracker.memoryCounters(it) }
                        File(dir, "mem-pressure.log").writeText("$memorySnapshot\n$counters\n")
                    }
                } catch (e: IOException) {
                    Log.w(TAG, "Could not save session diagnostics", e)
                } catch (e: SecurityException) {
                    Log.w(TAG, "Session diagnostics unavailable", e)
                }
            }
        } catch (_: RejectedExecutionException) {
            // The session I/O executor closes in onDestroy.
        }
    }

    /** Shows component unpack / rootfs import progress from the session status until launch. */
    private val pollProgress: Runnable = object : Runnable {
        override fun run() {
            val svc = service
            // After our own end request the Activity is going away; do not render the final line.
            if (endGuard.requested || takeover.failed) return
            val ticket = pollGeneration.next() ?: return
            val h = handle()
            val seatRevision = pointerInput.seatRevision
            val startup = if (h != 0L) svc?.steamStartup else null
            val wantXim = isXimEcho() && this@LinuxSessionActivity::imeAnchor.isInitialized && h != 0L
            try {
                io.execute {
                    if (!pollGeneration.accepts(ticket) || endGuard.requested) return@execute
                    // lastStatus(): still the session's final line after the service let the handle go, so a
                    // watchdog end (steam_present_unavailable) or a Steam crash (steam_client_crashed) shows here.
                    val status = SessionTakeoverPolicy.pollStatus(endGuard.requested) { svc?.lastStatus() }
                    val steam = startup?.poll(SystemClock.elapsedRealtime(), status)
                    val xim = if (wantXim && !endGuard.requested) drainXimFocus(h) else emptyList()
                    ui.post {
                        if (!pollGeneration.accepts(ticket) || endGuard.requested) return@post
                        val keepPolling = try {
                            if (h != 0L && h == handle()) {
                                GuestLaunchStatus.cursor(status)?.let { pointerInput.syncCursor(it, seatRevision) }
                            }
                            val setup = if (h != 0L && h == handle()) startup?.takeSetup() else null
                            if (setup != null) {
                                pendingSteamSetup = setup
                                restartLaunch(Intent(intent).putExtra(EXTRA_GAME, setup.game))
                                false
                            } else applyPoll(status, xim, steam)
                        } catch (t: Throwable) {
                            Log.e(TAG, "applyPoll caught exception", t)
                            LunetDiagnostics.fault("lunet.session", "Session UI poll exception: ${t.message ?: t.javaClass.simpleName}", t)
                            showFailure(
                                TakeoverError(uiText(R.string.diag_lunet_issue), uiText(R.string.session_problem_help), SessionRecovery.Retry),
                                t.stackTraceToString(),
                            )
                            false
                        }
                        if (keepPolling) {
                            ui.postDelayed(pollProgress, SessionPollPolicy.PROGRESS_POLL_MS)
                        }
                    }
                }
            } catch (_: RejectedExecutionException) {
            }
        }
    }

    /** Retire queued/in-flight UI results synchronously; post one replacement only while started. */
    private fun restartProgressPolling() {
        val active = pollGeneration.invalidate()
        ui.removeCallbacks(pollProgress)
        if (active && !endGuard.requested) ui.post(pollProgress)
    }

    /** Drain JNI focus events off the main thread; the strings are applied in [applyXimImeEvents]. */
    private fun drainXimFocus(h: Long): List<String> {
        val evs = ArrayList<String>()
        while (true) {
            val ev = try {
                NativeBridge.pollXimFocus(h)
            } catch (_: IllegalStateException) {
                break
            }
            if (ev.isEmpty()) break
            evs.add(ev)
        }
        return evs
    }

    /** Returns false when polling should stop (quiet session end). */
    private fun applyPoll(status: String?, xim: List<String>, steam: SteamStartup.Progress?): Boolean {
        if (takeover.failed) return false
        if (sessionFiles != SessionFiles.Pending || pendingSteamSetup != null ||
            awaitingRootfsImport || preparingSteamBootstrap) return true
        // The player logged out of the desktop (or the host stopped it): no error, back to the home's Linux tab.
        if (GuestLaunchStatus.sessionEnd(status)?.quiet == true) {
            HomeReturnFocus.request(SystemTab.Linux)
            endSession()
            return false
        }
        val fallback = GuestLaunchStatus.fallback(status)
        val failure = GuestLaunchStatus.failure(status)
        val direct = intent.getBooleanExtra(EXTRA_DIRECT, false)
        val error = if (fallback != null) TakeoverError.launch(failure, repairContext(), fallback = fallback)
            else TakeoverError.specific(failure)
        if (error != null) {
            val detail = fallback?.detail ?: status
            showFailure(error, detail, SessionTakeoverPolicy.suggestSteamClient(direct, failure))
            return false
        }
        val policy = takeoverPolicy
        val progress = if (policy == null && status != null) SessionTakeoverPolicy.preparation(status) else null
        if (policy != null) {
            val state = policy.observe(status, steam)
            if (!firstFrameLogged && (state.handOver || steam != null && GuestLaunchStatus.firstPresent(status))) {
                firstFrameLogged = true
                stageTracker.record(
                    stage = "first_frame",
                    nowMs = SystemClock.elapsedRealtime(),
                    detail = "first_present_ms=${GuestLaunchStatus.firstPresentMs(status) ?: -1}",
                    fps = if (this::adpfSession.isInitialized) adpfSession.frameBudget?.effectiveCap else null,
                )
                flushStageTimeline()
            }
            if (steam != null) {
                val stage = "steam_${steam.phase.name.lowercase()}"
                if (stageTracker.lastStage() != stage) {
                    stageTracker.record(stage, SystemClock.elapsedRealtime())
                    flushStageTimeline()
                }
            }
            if (state.handOver) {
                if (!takeover.handedOver && takeover.visibility == android.view.View.VISIBLE) {
                    val fpMs = GuestLaunchStatus.firstPresentMs(status)
                    Log.i(TAG, "takeover hand-over first_present_ms=$fpMs")
                    service?.markSuspendedGame(false)
                    if (service?.steamStartup != null) {
                        stageTracker.record("steam_handover", SystemClock.elapsedRealtime())
                        flushStageTimeline()
                    }
                    LocalPlaySession.onLocalFirstPresent(
                        LocalRuntimeState.appIdentity(), LocalRuntimeState.selfIdentity(),
                    )
                    if (this::adpfSession.isInitialized && !imeLifecyclePaused) {
                        adpfSession.onFirstFramePresented()
                    }
                    takeover.handOver(::onTakeoverHandedOver)
                }
            } else {
                takeover.showStep(state)
            }
        } else if (progress == null) {
            takeover.hideNow()
            if (handle() != 0L && this::adpfSession.isInitialized && !imeLifecyclePaused) {
                adpfSession.onFirstFramePresented()
            }
        } else {
            takeover.showStep(progress)
        }
        if (SessionPollPolicy.shouldRequestDefaultSeat(takeover.failed, pointerInput.hasLiveSeat) && canPlaceDefaultSeat()) {
            pointerInput.requestVisibleDefaultSeat()
        }
        val live = handle()
        if (live != 0L && (adpfBoundHandle != live || adpfBoundTidCount < 2)) {
            syncAdpfWorkerThreads(live)
        }
        if ((takeover.handedOver || steam != null) && status != null && isCleanGuestExitStatus(status)) {
            Log.i(TAG, "clean guest exit after hand-over -> returning home")
            endSession()
            return false
        }
        syncLoginInput(live)
        maybeConsumeDebugPlaytestCommand(live)
        applyXimImeEvents(xim)
        return true
    }

    private val playtestRunning = java.util.concurrent.atomic.AtomicBoolean(false)

    /**
     * Strictly FLAG_DEBUGGABLE-only, app-private (`filesDir/guest/run/playtest-input.cmd`) input
     * script runner so real gameplay soak tests & crash-UI verification can exercise the exact
     * production JNI input paths (`PlaySessionNative.linuxPad*` / `NativeBridge.mouse*` / `keyboardKey`)
     * on devices where OEM security blocks external `adb shell input`.
     */
    private fun maybeConsumeDebugPlaytestCommand(liveHandle: Long) {
        if ((applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) == 0) return
        // When Rust's opt-in PlaytestInputGuard is active, defer playtest-input.cmd to it so
        // the two pollers never race on the same command file.
        if (android.system.Os.getenv(LunetPresentEnv.EXTRA_PLAYTEST_INPUT) == "1") return
        val cmdFile = File(filesDir, "guest/run/playtest-input.cmd")
        if (!cmdFile.isFile) return
        if (!playtestRunning.compareAndSet(false, true)) return
        val lines = runCatching {
            val text = cmdFile.readText(Charsets.UTF_8)
            cmdFile.delete()
            text.lines().map { it.trim() }.filter { it.isNotEmpty() && !it.startsWith("#") }
        }.getOrElse {
            playtestRunning.set(false)
            return
        }
        if (lines.isEmpty()) {
            playtestRunning.set(false)
            return
        }
        if (lines.any { it == "trigger_crash_test" }) {
            playtestRunning.set(false)
            ui.post { throw IllegalStateException("Lunet Crash-to-Bug-UI verification test (:runtime)") }
            return
        }
        if (liveHandle == 0L) {
            playtestRunning.set(false)
            return
        }
        Thread({
            try {
                Log.i(TAG, "playtest-input: executing ${lines.size} steps handle=$liveHandle")
                for (line in lines) {
                    val h = handle()
                    if (h == 0L || endGuard.requested || isFinishing) break
                    val parts = line.split(Regex("\\s+"))
                    when (parts[0]) {
                        "wait" -> Thread.sleep((parts.getOrNull(1)?.toLongOrNull() ?: 250L).coerceIn(10L, 15_000L))
                        "pad_key" -> {
                            val code = parts.getOrNull(1)?.toIntOrNull() ?: continue
                            val holdMs = (parts.getOrNull(2)?.toLongOrNull() ?: 120L).coerceIn(20L, 5_000L)
                            PlaySessionNative.linuxPadKey(h, code, true)
                            Thread.sleep(holdMs)
                            PlaySessionNative.linuxPadKey(h, code, false)
                        }
                        "pad_stick" -> {
                            val x = (parts.getOrNull(1)?.toFloatOrNull() ?: 0f).coerceIn(-1f, 1f)
                            val y = (parts.getOrNull(2)?.toFloatOrNull() ?: 0f).coerceIn(-1f, 1f)
                            val holdMs = (parts.getOrNull(3)?.toLongOrNull() ?: 400L).coerceIn(20L, 5_000L)
                            PlaySessionNative.linuxPadStick(h, MotionEvent.AXIS_X, x, MotionEvent.AXIS_Y, y)
                            Thread.sleep(holdMs)
                            PlaySessionNative.linuxPadStick(h, MotionEvent.AXIS_X, 0f, MotionEvent.AXIS_Y, 0f)
                        }
                        "mouse_click" -> {
                            val nx = (parts.getOrNull(1)?.toFloatOrNull() ?: 0.5f).coerceIn(0f, 1f)
                            val ny = (parts.getOrNull(2)?.toFloatOrNull() ?: 0.5f).coerceIn(0f, 1f)
                            val gw = lastAttachedWidth.takeIf { it > 0 } ?: 1280
                            val gh = lastAttachedHeight.takeIf { it > 0 } ?: 720
                            val px = (nx * gw).toInt().coerceIn(0, gw - 1)
                            val py = (ny * gh).toInt().coerceIn(0, gh - 1)
                            NativeBridge.movePointerAbsolute(h, px, py)
                            Thread.sleep(40)
                            NativeBridge.mouseButton(h, 0, 0)
                            Thread.sleep(90)
                            NativeBridge.mouseButton(h, 0, 1)
                        }
                        "mouse_move" -> {
                            val nx = (parts.getOrNull(1)?.toFloatOrNull() ?: 0.5f).coerceIn(0f, 1f)
                            val ny = (parts.getOrNull(2)?.toFloatOrNull() ?: 0.5f).coerceIn(0f, 1f)
                            val gw = lastAttachedWidth.takeIf { it > 0 } ?: 1280
                            val gh = lastAttachedHeight.takeIf { it > 0 } ?: 720
                            NativeBridge.movePointerAbsolute(h, (nx * gw).toInt().coerceIn(0, gw - 1), (ny * gh).toInt().coerceIn(0, gh - 1))
                        }
                        "key" -> {
                            val scan = parts.getOrNull(1)?.toIntOrNull() ?: continue
                            val holdMs = (parts.getOrNull(2)?.toLongOrNull() ?: 100L).coerceIn(20L, 5_000L)
                            val ext = parts.getOrNull(3) == "ext"
                            NativeBridge.keyboardKey(h, scan, ext, true, 0)
                            Thread.sleep(holdMs)
                            NativeBridge.keyboardKey(h, scan, ext, false, 0)
                        }
                    }
                }
                Log.i(TAG, "playtest-input: completed")
            } catch (t: Throwable) {
                Log.w(TAG, "playtest-input error", t)
            } finally {
                playtestRunning.set(false)
            }
        }, "lunet-playtest-input").start()
    }

    private var activityStarted = false
    private val lanPermission = LocalNetworkPermission(this, { activityStarted && handle() != 0L }) { message ->
        android.widget.Toast.makeText(this, message, android.widget.Toast.LENGTH_LONG).show()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (!lanPermission.result(requestCode)) super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    }

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, binder: IBinder) {
            service = (binder as LinuxSessionService.LocalBinder).service
            service?.gameLan?.visible(activityStarted)
            surfaceHolder?.let { attach(it) }
        }

        override fun onServiceDisconnected(name: ComponentName) {
            service = null
            if (endGuard.requested || isFinishing || isDestroyed || takeover.failed) return
            Log.e(TAG, "LinuxSessionService disconnected unexpectedly")
            showFailure(
                TakeoverError(uiText(R.string.session_interrupted), uiText(R.string.session_report_again), SessionRecovery.Retry),
                "LinuxSessionService disconnected unexpectedly",
            )
        }

        override fun onBindingDied(name: ComponentName) {
            onServiceDisconnected(name)
        }
    }

    private var pendingSteamAction: SteamClientAction? = null
    private var pendingSetupTool: SteamProtonTool? = null
    @Volatile private var pendingSteamSetup: SteamStartup.Setup? = null

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        // Reorder-to-front has no guest extras. Keep the original type; do not start vkcube.
        if (guestKind(intent) != null) {
            restartProgressPolling()
            pendingSteamAction = null
            pendingSetupTool = null
            pendingSteamSetup = null
            if (awaitingRootfsImport) {
                rootfsInstaller?.cancel()
                rootfsInstaller = null
                awaitingRootfsImport = false
            }
            setIntent(intent)
            takeover.clearFailure()
            if (LinuxSessionService.currentHandle() == 0L && this::takeover.isInitialized) {
                takeoverPolicy = takeoverPolicyFor(resolveGuestType(intent), intent.getStringExtra(EXTRA_GAME),
                    intent.getBooleanExtra(EXTRA_DIRECT, false), directTitleFrom(intent))
                bindTakeoverGame(intent)
                if (takeoverPolicy != null) takeover.reveal()
            }
        }
        surfaceHolder?.let { attach(it) }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        liveActivity = WeakReference(this)
        window.setBackgroundDrawableResource(android.R.color.black)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        // The IME viewport handles the inset without panning or resizing the native output.
        window.setSoftInputMode(
            WindowManager.LayoutParams.SOFT_INPUT_STATE_UNCHANGED or
                WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING,
        )
        val view = SurfaceView(this)
        surfaceView = view
        val kind = guestKind(intent)
        val launchType = GuestSessionType.fromKind(kind)
        if (launchType == GuestSessionType.XIMECHO &&
            LunetPresentEnv.flagValue(intent, LunetPresentEnv.EXTRA_AHB_DIRECT_PRESENT) == true
        ) {
            // The GPU probe needs to sit above the activity window to stay visible in captures.
            if (kind == "ahb-gpu-host-test") view.setZOrderOnTop(true) else view.setZOrderMediaOverlay(true)
        }
        gamepadUiRequested = launchType == GuestSessionType.STEAM || directTitleFrom(intent)?.isGame == true
        view.holder.addCallback(this)
        view.isFocusable = true
        view.isFocusableInTouchMode = true
        val density = resources.displayMetrics.density
        val root = FrameLayout(this).apply { setBackgroundColor(android.graphics.Color.BLACK) }
        takeover = SessionTakeoverView(this, root) { covered ->
            if (covered) {
                pendingKeyboard = false
                if (editingPad) endPadEdit()
                if (imeAnchor.keyboardVisible) imeAnchor.hideKeyboard()
                pauseGameInput()
            } else {
                resumeGameInput()
            }
        }
        takeoverPolicy = takeoverPolicyFor(launchType, intent.getStringExtra(EXTRA_GAME), intent.getBooleanExtra(EXTRA_DIRECT, false),
            directTitleFrom(intent))
        progressLabel = takeover.label
        progressBar = takeover.bar
        takeover.cancel.setOnClickListener {
            rootfsInstaller?.cancel()
            if (endGuard.request()) service?.stopSession()
            finish()
        }
        takeover.alternate.setOnClickListener { retryThroughSteamClient() }
        takeover.showSteam.setOnClickListener {
            service?.steamStartup?.dismiss()
            restartProgressPolling()
        }
        if (takeoverPolicy == null) takeover.hideNow()
        root.addView(view)
        seatCursor = SeatCursorView(this)
        root.addView(seatCursor, FrameLayout.LayoutParams(FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT))
        imeAnchor = GuestImeAnchor(this, ::handle)
        liveIme = WeakReference(imeAnchor)
        root.addView(imeAnchor, FrameLayout.LayoutParams(1, 1, Gravity.TOP or Gravity.START))
        typingFocus = view.followGuestIme(imeAnchor, ::onKeyboardVisibilityChanged, ::updatePointerMapper)
        virtualPad = VirtualPadView(this)
        if (!gamepadUiRequested) virtualPad.visibility = android.view.View.GONE
        // The pad's 「菜单」 key opens the same session menu as Select + Start.
        virtualPad.onMenu = { if (!editingPad) showSessionMenu() }
        // Every move / resize in edit mode is kept locally at once; 「完成」 writes it back to the game's profile.
        virtualPad.onPlacementChanged = { _, _ -> savePadLayout(writeBack = false) }
        val pan = PadMouseMotion(pointerInput::move)
        padOutput = LinuxPadOutput(
            sendButton = { code, down ->
                val h = handle()
                h != 0L && PlaySessionNative.linuxPadKey(h, code, down)
            },
            sendStick = { axisX, x, axisY, y ->
                val h = handle()
                if (h != 0L) PlaySessionNative.linuxPadStick(h, axisX, x, axisY, y)
            },
            sendTrigger = { axis, value ->
                val h = handle()
                if (h != 0L) PlaySessionNative.linuxPadMotion(h, axis, value)
            },
            sendMapping = pointerInput::mapping,
            mouseVelocity = pan::set,
            onLeftTrigger = { gyroAim.setLeftTriggerPressed(it) },
        )
        gyroAim = GyroAimController(
            this,
            onStick = { rx, ry -> padOutput.gyro(rx / 32767f, -ry / 32767f) },
            onMouseDelta = pointerInput::move,
        )
        virtualPad.onButton = { code, down ->
            val sent = padOutput.button(code, down)
            if (!sent && down && SystemClock.uptimeMillis() >= nextPadWarning) {
                nextPadWarning = SystemClock.uptimeMillis() + 3000L
                flashNote(uiText(R.string.session_controller_wait))
            }
            sent
        }
        virtualPad.onStick = padOutput::stick
        root.addView(virtualPad, FrameLayout.LayoutParams(-1, -1))
        padStore = ScreenPadStore(this)
        padLayoutKey = ScreenPadLayout.key(intent.getStringExtra(EXTRA_GAME), intent.getStringExtra(EXTRA_TITLE_ID))
        configurePad(PadProfiles.load(this, padLayoutKey))
        inputChrome = SessionInputChrome(
            this,
            onTogglePad = { togglePad() },
            onToggleMode = {
                pointerInput.mode = if (pointerInput.mode == PointerMode.Absolute) PointerMode.Relative else PointerMode.Absolute
                inputChrome.setRelative(pointerInput.mode == PointerMode.Relative)
            },
            onKeyboard = ::toggleKeyboard,
            onHome = ::goHomeKeepingSession,
            onEnd = ::confirmEndSession,
            onMenu = { showSessionMenu() },
            onInput = ::showInputSheet,
            onHud = ::showPerformanceSettings,
            onToggleHud = { changeHudSettings(hudStore.settingsAfterToggle()) },
            onQuickSwitch = { sessionSettings.show() },
            onBackspace = if (isXimEcho()) null else imeAnchor::backspace,
        )
        bindTakeoverGame(intent)
        pointerInput.mode = PointerMode.Absolute
        pointerInput.onGuestClick = {
            imeAnchor.onGuestClick()
            if (pointerInput.hasLiveSeat) {
                typingFocus.clicked(pointerInput.seatX / pointerInput.mapper.guestW,
                    pointerInput.seatY / pointerInput.mapper.guestH)
            }
        }
        pointerInput.onTouchTap = {
            // Wait for release before the IME moves the surface. Leave the QR code unobstructed until a tap.
            if (loginInputHandle != 0L && loginInputHandle == handle() && !imeLifecyclePaused && !gameCovered) {
                imeAnchor.onLoginTap()
            }
        }
        pointerInput.onSeatMoved = { x, y, visible ->
            if (visible) {
                val mapper = pointerInput.mapper
                seatCursor.placeOnScreen(mapper.screenX(x), mapper.screenY(y))
            } else {
                seatCursor.visibility = android.view.View.INVISIBLE
            }
        }
        val chromePad = dp(8)
        hotkeyBar = LinuxHotkeyBar(this, { key, down ->
            val sent = pointerInput.shortcut(key, down)
            if (down && !sent) flashNote(uiText(R.string.session_keyboard_wait))
            sent
        }) { hotkeyBar.visibility = android.view.View.GONE }
        hotkeyBar.visibility = android.view.View.GONE
        val hotkeyLp = FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.WRAP_CONTENT,
            FrameLayout.LayoutParams.WRAP_CONTENT,
            Gravity.TOP or Gravity.CENTER_HORIZONTAL,
        )
        hotkeyLp.setMargins(chromePad, chromePad, chromePad, 0)
        root.addView(hotkeyBar, hotkeyLp)
        applyPadVisibility()
        adpfSession = AdpfPerformanceSession(this)
        sessionRefresh = SessionRefresh(this, ui) { applySurfaceFrameRate(surfaceHolder?.surface) }
        bindGameSettings(intent)
        perfSampler = PerfSampler(this, { service?.handle ?: 0L }) {
            adpfSession.lastThermalHeadroom to adpfSession.lastThermalStatus
        }
        adpfSession.onFrameBudgetChanged = { budget ->
            val cap = budget.effectiveCap
            val tierName = adpfSession.lastPlan?.thermalTier?.name
            if (tierName != null && tierName != lastStageThermalTier) {
                lastStageThermalTier = tierName
                stageTracker.record(
                    stage = "thermal_tier",
                    nowMs = SystemClock.elapsedRealtime(),
                    detail = "cap=${cap ?: 0}",
                    thermalTier = tierName,
                    fps = cap,
                )
            }
            ui.post {
                if (!isFinishing && !isDestroyed) {
                    applySurfaceFrameRate(surfaceHolder?.surface)
                }
            }
            sendFrameBudget(handle(), budget)
        }
        perfSampler.onReading = { adpfSession.onPerfReading(it) }
        perfOverlay = PerfOverlay(this, perfSampler) { sessionSettings.show() }
        root.addView(perfOverlay, FrameLayout.LayoutParams(-2, -2, Gravity.TOP or Gravity.CENTER_HORIZONTAL))
        root.addView(inputChrome, FrameLayout.LayoutParams(-1, -1))
        inputChrome.onToolbarLayout = { updateHotkeyPosition(perfOverlay.bottom) }
        hudStore = SessionHudStore(this)
        perfOverlay.addOnLayoutChangeListener { _, _, _, _, bottom, _, _, _, _ ->
            if (perfOverlay.visibility == android.view.View.VISIBLE) updateHotkeyPosition(bottom)
        }
        chordHint = TextView(this).apply {
            text = HomeUiText.chordHint
            textSize = 14f
            setTextColor(android.graphics.Color.WHITE)
            background = android.graphics.drawable.GradientDrawable().apply {
                setColor(0xB3000000.toInt()); cornerRadius = 18 * density
            }
            setPadding((16 * density).toInt(), (8 * density).toInt(), (16 * density).toInt(), (8 * density).toInt())
            alpha = 0f
            visibility = android.view.View.GONE
            accessibilityLiveRegion = android.view.View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        root.addView(chordHint, FrameLayout.LayoutParams(-2, -2, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL).apply {
            bottomMargin = (24 * density).toInt()
        })
        padEditBar = PadEditBar(this, onDone = ::endPadEdit, onReset = ::resetPadLayout, onOpacity = ::nextPadOpacity)
        root.addView(padEditBar, FrameLayout.LayoutParams(-2, -2, Gravity.CENTER))
        loadInputProfile(sessionSettings.game)
        seatCursor.bringToFront()
        rootContainer = FrameLayout(this).apply {
            addView(root, FrameLayout.LayoutParams(-1, -1))
            addView(takeover, FrameLayout.LayoutParams(-1, -1))
        }
        setContentView(rootContainer)
        val intent = Intent(this, LinuxSessionService::class.java)
        startService(intent)
        bindService(intent, connection, Context.BIND_AUTO_CREATE)
        if (Build.VERSION.SDK_INT >= 33) {
            val callback = OnBackInvokedCallback { onSessionBack() }
            backCallback = callback
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback)
        }
    }

    /** These APK files are shared by every launch. Reacquire the current Surface and
     * request on completion, including after a new intent or a trip to the background. */
    private fun prepareSessionFiles() {
        sessionFiles = SessionFiles.Preparing
        val app = applicationContext
        io.execute {
            if (!PlaySessionNative.awaitGuestStop(LocalRuntimeState.STOP_TIMEOUT_MS)) {
                ui.post {
                    if (isFinishing || isDestroyed || endGuard.requested) return@post
                    sessionFiles = SessionFiles.Pending
                    showFailure(
                        TakeoverError(HomeUiText.takeoverErrorTitle, uiText(R.string.session_still_closing), SessionRecovery.Retry),
                        stage = "session_stop_timeout",
                    )
                }
                return@execute
            }
            val failure = try {
                GuestRuntimeFiles.stageSessionFiles(app)
                null
            } catch (e: Exception) {
                e
            }
            ui.post {
                if (isFinishing || isDestroyed || endGuard.requested) return@post
                sessionFiles = SessionFiles.Pending
                if (takeover.failed) return@post
                if (failure != null) {
                    val hint = if (failure is IOException || failure.cause is IOException) {
                        uiText(R.string.session_space_help)
                    } else {
                        uiText(R.string.session_retry_setup)
                    }
                    showFailure(
                        TakeoverError(uiText(R.string.session_prepare_error), hint, SessionRecovery.Retry),
                        failure.stackTraceToString(),
                        stage = "session_files_failed",
                    )
                } else {
                    val setup = pendingSteamSetup
                    if (setup == null) sessionFilesReady() else finishSteamSetup(setup)
                }
            }
        }
    }

    private fun sessionFilesReady() {
        sessionFiles = SessionFiles.Ready
        if (activityStarted) surfaceHolder?.takeIf { it.surface.isValid }?.let(::attach)
    }

    private fun attach(holder: SurfaceHolder) {
        if (endGuard.requested || isFinishing || isDestroyed || sessionFiles == SessionFiles.Preparing) return
        val svc = service ?: return
        // A failed start or active first-run setup stays on screen; a recreated Surface does not retry it.
        if (takeover.failed || awaitingRootfsImport || preparingSteamBootstrap) return
        val surface = holder.surface
        if (svc.handle != 0L) {
            Log.i(TAG, "session attach existing handle=${svc.handle}")
            svc.setSurface(surface)
            if (svc.handle != 0L) {
                sessionFiles = SessionFiles.Pending
                Log.i(TAG, "session reuse handle=${svc.handle}")
                attachedHandle = svc.handle
                recordAttachedSurface(surface, surfaceView.width, surfaceView.height)
                applySurfaceFrameRate(surface)
                syncAdpfToLiveHandle(attachedHandle)
                takeoverPolicy?.let {
                    it.resumeExisting()
                    // Cover the new Surface at once; pollProgress hands over when the picture is back.
                    takeover.reveal()
                    takeover.showStep(SessionTakeoverPolicy.RECONNECTING)
                    if (this::adpfSession.isInitialized && !imeLifecyclePaused) {
                        adpfSession.onLoadingStarted()
                    }
                }
                return
            }
            Log.i(TAG, "session handle was not live; starting a new identity")
            // A dead service handle can still have the previous policy's sticky hand-over.
            takeoverPolicy = takeoverPolicyFor(resolveGuestType(intent), intent.getStringExtra(EXTRA_GAME),
                intent.getBooleanExtra(EXTRA_DIRECT, false), directTitleFrom(intent))
            if (takeoverPolicy != null) takeover.reveal()
        }
        // A live handle returned above keeps its own game, even when another
        // launch brought this activity to the front.
        if (sessionSettings.launch !== intent) bindGameSettings(intent)
        val type = resolveGuestType(intent)
        val nextKey = ScreenPadLayout.key(intent.getStringExtra(EXTRA_GAME), intent.getStringExtra(EXTRA_TITLE_ID))
        if (padLayoutKey != nextKey) {
            padLayoutKey = nextKey
            userPadVisible = null
            profileWantsPad = false
            gamepadUiRequested = type == GuestSessionType.STEAM || directTitleFrom(intent)?.isGame == true
            padAutoHide.reset()
            remap = emptyMap()
            configurePad(PadProfiles.load(this, nextKey))
            applyPadVisibility()
            loadInputProfile(sessionSettings.game)
        }
        val menuOnly = intent.hasExtra(EngineeringGuestEnv.MENU_REQUEST)
        if (menuOnly && (type != GuestSessionType.X11ECHO ||
                intent.getStringExtra(EngineeringGuestEnv.MENU_REQUEST) != "1" ||
                !EngineeringToken.matches(this, intent.getStringExtra("token")))) {
            showFailure(TakeoverError(HomeUiText.takeoverErrorTitle, uiText(R.string.session_test_invalid)))
            return
        }
        if (type == GuestSessionType.STEAM && intent.getBooleanExtra(EXTRA_IMPORT_ROOTFS, false)) {
            showRootfsImportUi()
            return
        }
        val direct = intent.getBooleanExtra(EXTRA_DIRECT, false)
        if (!ComponentManager.configured(this) &&
            !(type == GuestSessionType.DESKTOP && ComponentManager.desktopKit(this) != null)) {
            val acceptsImage = type.acceptsSteamImage(direct)
            if (!acceptsImage || !GuestRuntimeFiles.hasBundle(this, type)) {
                showFailure(if (acceptsImage) TakeoverError.missingImage else TakeoverError.missingComponents)
                return
            }
        }
        if (sessionFiles == SessionFiles.Pending) {
            prepareSessionFiles()
            return
        }
        if (!activityStarted || !surface.isValid) return

        // Redeem one-shot requests only after setup, against the current launch.
        if (intent.hasExtra(EXTRA_STEAM_ACTION) && pendingSteamAction == null) {
            val ticket = intent.getStringExtra(EXTRA_STEAM_ACTION)
            if (type == GuestSessionType.STEAM && !intent.hasExtra(EXTRA_GAME) && ticket != null) {
                pendingSteamAction = LocalRuntimeStateProvider.consumeSteamAction(this, ticket)
            }
            if (pendingSteamAction == null) {
                showFailure(TakeoverError(uiText(R.string.session_expired_steam), uiText(R.string.session_select_again)))
                return
            }
        }
        val steamDir = intent.getStringExtra(EXTRA_STEAM_DIR)?.let(::File)
            ?: GuestRuntimeFiles.defaultSteamDir(this)
        if (intent.hasExtra(SteamProtonSetup.EXTRA) && pendingSetupTool == null) {
            val game = intent.getStringExtra(EXTRA_GAME)
            val ticket = intent.getStringExtra(SteamProtonSetup.EXTRA)
            if (type == GuestSessionType.STEAM && !direct && steamDir != null && game != null && ticket != null) {
                pendingSetupTool = SteamProtonSetup.redeem(this, ticket, game, steamDir)
            }
            if (pendingSetupTool == null) {
                showFailure(TakeoverError(uiText(R.string.session_expired_setup), uiText(R.string.session_launch_again)))
                return
            }
        }
        // Direct start runs the game's own executable under Wine; it does not need the Steam client.
        if (type == GuestSessionType.STEAM && steamDir != null && !direct) {
            if (!SteamBootstrap.ready(steamDir)) {
                showSteamBootstrapSetup(steamDir)
                return
            }
        }
        sessionFiles = SessionFiles.Pending
        try {
            LunetPresentEnv.applyFromIntent(intent, type)
            val panelHz = (sessionRefresh.read()?.maxHz ?: displayMaxHz).roundToInt().coerceIn(60, 240)
            LunetPresentEnv.setEngineeringEnv(LunetPresentEnv.EXTRA_DISPLAY_REFRESH_HZ, panelHz.toString())
            Log.i(TAG, "session start type=${type.code} game=${intent.getStringExtra(EXTRA_GAME)} direct=$direct")
            val title = directTitleFrom(intent)
            if (title != null) Log.i(TAG, "direct title source=${title.source.id} id=${title.id}")
            stageTracker = SessionStageTracker(startMs = SystemClock.elapsedRealtime())
            firstFrameLogged = false
            lastStageThermalTier = null
            stageTracker.record(
                stage = "session_start",
                nowMs = SystemClock.elapsedRealtime(),
                detail = "type=${type.code} game=${intent.getStringExtra(EXTRA_GAME) ?: "-"} direct=$direct",
            )
            svc.startSession(
                type, steamDir, surface, intent.getStringExtra(EXTRA_GAME), direct, title = title,
                menuOnly = menuOnly,
                steamAction = pendingSteamAction,
                setupTool = pendingSetupTool,
            )
            pendingSetupTool = null
            intent.removeExtra(SteamProtonSetup.EXTRA)
            pendingSteamAction = null
            intent.removeExtra(EXTRA_STEAM_ACTION)
            pointerInput.resetSeat()
            attachedHandle = svc.handle
            restartProgressPolling()
            recordAttachedSurface(surface, surfaceView.width, surfaceView.height)
            applySurfaceFrameRate(surface)
            syncAdpfToLiveHandle(attachedHandle)
            if (this::adpfSession.isInitialized && !imeLifecyclePaused) {
                adpfSession.onLoadingStarted()
            }
        } catch (e: RuntimeException) {
            // Expected outcome (shown in the panel), so no stack trace in the log.
            Log.w(TAG, "Linux guest start failed: ${e.message ?: e.javaClass.simpleName}")
            val failure = (e as? GuestLaunchStatus.Refused)?.failure
            svc.stopSession()
            showFailure(
                TakeoverError.launch(failure, repairContext()),
                e.message ?: e.javaClass.simpleName,
                SessionTakeoverPolicy.suggestSteamClient(direct, failure),
                stage = "session_start_failed",
            )
        }
    }

    /**
     * 「在 Steam 中启动」 after a direct-launch failure: same game and title, without
     * [EXTRA_DIRECT], so the session goes through the Steam client (`steam://rungameid`). Only an
     * offer to try; the client path keeps its own gates (ARM64 Steam client) and errors.
     */
    private fun retryThroughSteamClient() {
        val game = intent.getStringExtra(EXTRA_GAME) ?: return
        Log.i(TAG, "retry through Steam client game=$game")
        restartLaunch(Intent(intent).apply { removeExtra(EXTRA_DIRECT) })
    }

    /**
     * 「组件」 on a failed start: the first-run setup ([ComponentSetupFlow]) runs over this screen
     * and, once everything is installed, the same launch (game, direct or Steam client) starts
     * again here, instead of leaving for the component list.
     */
    private fun openComponentSetup() {
        val type = resolveGuestType(intent)
        val retry = Intent(intent).apply { removeExtra(EXTRA_IMPORT_ROOTFS) }
        service?.stopSession()
        val resume = {
            if (!isFinishing && !isDestroyed) restartLaunch(retry)
        }
        when {
            type == GuestSessionType.STEAM -> ComponentSetupFlow.prepareGame(this,
                if (retry.getBooleanExtra(EXTRA_DIRECT, false)) GameRuntime.SteamDirect else GameRuntime.SteamClient, resume)
            type == GuestSessionType.D3D11 && directTitleFrom(retry) != null ->
                ComponentSetupFlow.prepareGame(this,
                    if (directTitleFrom(retry)?.epicTicket != null) GameRuntime.EpicClient else GameRuntime.Local, resume)
            else -> ComponentSetupFlow.show(this, type, onReady = resume)
        }
    }

    private fun repairContext() = RepairContext(
        game = intent.getStringExtra(EXTRA_GAME),
        profile = SelfRepairScreen.profileOf(resolveGuestType(intent).code),
    )

    private fun showFailure(
        error: TakeoverError,
        diagnostic: String? = null,
        suggestSteam: Boolean = false,
        stage: String = "session_error",
    ) {
        LocalPlaySession.onLocalFailed()
        stageTracker.record(
            stage = stage,
            nowMs = SystemClock.elapsedRealtime(),
            detail = diagnostic ?: error.message,
            thermalTier = if (this::adpfSession.isInitialized) adpfSession.lastPlan?.thermalTier?.name else null,
        )
        flushStageTimeline()
        if (this::adpfSession.isInitialized) adpfSession.onPause()
        virtualPad.visibility = android.view.View.GONE
        takeover.showError(error, diagnostic, suggestSteam) { recovery ->
            when (recovery) {
                SessionRecovery.Retry -> restartLaunch(Intent(intent).apply { removeExtra(EXTRA_IMPORT_ROOTFS) })
                SessionRecovery.Components -> openComponentSetup()
                SessionRecovery.ImportImage -> showRootfsImportUi()
                is SessionRecovery.Repair -> SelfRepairScreen(this).show(recovery.triage, recovery.context)
            }
        }
    }

    /**
     * Full-screen first-run Steam ARM64 setup: starts acquiring Valve's updater right away without
     * showing an error screen behind stacked dialogs, then hands off seamlessly to [takeover].
     */
    private fun showSteamBootstrapSetup(steamDir: File) {
        if (preparingSteamBootstrap && steamSetupOverlay != null) return
        preparingSteamBootstrap = true
        virtualPad.visibility = android.view.View.GONE
        if (this::adpfSession.isInitialized) adpfSession.onPause()
        val overlay = steamSetupOverlay ?: SteamSetupOverlay(
            this,
            onRetry = { startSteamBootstrapInOverlay(steamDir) },
            onCancel = { cancelSteamBootstrapAndClose() },
        ).also {
            steamSetupOverlay = it
            takeover.setSessionCovered(true)
            rootContainer.addView(it, FrameLayout.LayoutParams(-1, -1))
            it.requestApplyInsets()
            it.playEntrance()
        }
        startSteamBootstrapInOverlay(steamDir)
    }

    private fun startSteamBootstrapInOverlay(steamDir: File) {
        val overlay = steamSetupOverlay ?: return
        SteamBootstrapFlow.startInline(
            activity = this,
            steamDir = steamDir,
            overlay = overlay,
            onReady = {
                if (isFinishing || isDestroyed) return@startInline
                preparingSteamBootstrap = false
                takeover.reveal()
                takeover.showStep(TakeoverState(TakeoverStep.Preparing, HomeUiText.takeoverPreparing, null, false))
                dismissSteamBootstrapOverlay(fade = true)
                surfaceHolder?.takeIf { it.surface.isValid }?.let(::attach)
            },
            onCancel = { cancelSteamBootstrapAndClose() },
        )
    }

    private fun cancelSteamBootstrapAndClose() {
        val overlay = steamSetupOverlay
        if (overlay != null) {
            SteamBootstrapFlow.cancelInline(overlay)
            dismissSteamBootstrapOverlay(fade = false)
        }
        preparingSteamBootstrap = false
        if (endGuard.request()) service?.stopSession()
        if (!isFinishing) finish()
    }

    private fun dismissSteamBootstrapOverlay(fade: Boolean) {
        val overlay = steamSetupOverlay ?: return
        steamSetupOverlay = null
        val remove = {
            rootContainer.removeView(overlay)
            if (steamSetupOverlay == null) takeover.setSessionCovered(false)
        }
        if (fade) {
            overlay.fadeOut(remove)
        } else {
            overlay.animate().cancel()
            remove()
        }
    }

    private fun finishSteamSetup(setup: SteamStartup.Setup) {
        sessionFiles = SessionFiles.Preparing
        ComponentManager.submit({
            if (pendingSteamSetup === setup && !endGuard.requested) {
                SteamProtonSetup.complete(applicationContext, setup)
            }
        }) { result ->
            ui.post {
                if (isFinishing || isDestroyed || endGuard.requested) return@post
                val failure = result.exceptionOrNull()?.takeIf { pendingSteamSetup === setup }
                pendingSteamSetup = null
                if (failure != null) {
                    sessionFiles = SessionFiles.Pending
                    showFailure(TakeoverError(uiText(R.string.steam_tool_failed),
                        failure.message ?: uiText(R.string.steam_prepare_failed)))
                } else {
                    sessionFilesReady()
                }
            }
        }
    }

    /** Reuse the Surface for the next launch after setup or a retry. */
    private fun restartLaunch(next: Intent) {
        restartProgressPolling()
        service?.takeIf { it.handle != 0L }?.stopSession()
        setIntent(next)
        bindTakeoverGame(next)
        preparingSteamBootstrap = false
        dismissSteamBootstrapOverlay(fade = false)
        takeover.clearFailure()
        takeoverPolicy = takeoverPolicyFor(resolveGuestType(next), next.getStringExtra(EXTRA_GAME),
            next.getBooleanExtra(EXTRA_DIRECT, false), directTitleFrom(next))
        takeover.reveal()
        takeover.showStep(TakeoverState(TakeoverStep.Preparing, HomeUiText.takeoverPreparing, null, false))
        if (this::adpfSession.isInitialized && !imeLifecyclePaused) {
            adpfSession.onLoadingStarted()
        }
        surfaceHolder?.let { attach(it) }
    }

    private fun showRootfsImportUi(message: String = HomeUiText.chooseSteamImage) {
        awaitingRootfsImport = true
        virtualPad.visibility = android.view.View.GONE
        takeover.showImagePicker(message) {
            startActivityForResult(
                Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    setType("*/*")
                },
                PICK_ROOTFS,
            )
        }
    }

    @Deprecated("Activity result API retained for the rootfs document picker")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != PICK_ROOTFS || resultCode != RESULT_OK || !awaitingRootfsImport || rootfsInstaller != null) return
        val uri = data?.data ?: return
        val copy = GuestRootfsInstaller(this, GuestSessionType.STEAM)
        rootfsInstaller = copy
        takeover.showMessage(HomeUiText.takeoverRootfs)
        Thread({
            val done = try {
                val asset = contentResolver.openAssetFileDescriptor(uri, "r") ?: throw IOException("Cannot open image")
                asset.use {
                    var last = -1L
                    copy.install(it.createInputStream(), it.length) { copied, size ->
                        val value = if (size > 0) (copied * 100 / size).coerceAtMost(100) else copied shr 20
                        if (value != last) {
                            last = value
                            ui.post {
                                if (rootfsInstaller !== copy || isFinishing || isDestroyed) return@post
                                progressBar.isIndeterminate = size <= 0
                                if (size > 0) progressBar.progress = value.toInt()
                                val progress = if (size > 0) "$value%" else "$value MiB"
                                progressLabel.text = "${HomeUiText.takeoverRootfs}  $progress"
                            }
                        }
                    }
                }
            } catch (e: Exception) {
                Log.w(TAG, "Steam image import failed: ${e.javaClass.simpleName}")
                ui.post {
                    if (rootfsInstaller !== copy || isFinishing || isDestroyed) return@post
                    rootfsInstaller = null
                    showRootfsImportUi(when (e) {
                        is GuestRootfsInstaller.ImageMismatch -> uiText(R.string.session_image_mismatch)
                        is SecurityException -> uiText(R.string.session_read_image)
                        else -> uiText(R.string.session_import_failed)
                    })
                }
                return@Thread
            }
            ui.post {
                if (rootfsInstaller !== copy || isFinishing || isDestroyed) return@post
                rootfsInstaller = null
                if (!done) {
                    showRootfsImportUi(uiText(R.string.session_import_cancelled))
                    return@post
                }
                intent.removeExtra(EXTRA_IMPORT_ROOTFS)
                awaitingRootfsImport = false
                takeover.showMessage(HomeUiText.takeoverSteam)
                restartProgressPolling()
                surfaceHolder?.let { attach(it) }
            }
        }, "lunet-rootfs-copy").start()
    }

    /** Title and cached cover of the game being started (cache only; no download here). */
    private fun bindTakeoverGame(launch: Intent) {
        // The KDE Plasma desktop has no game: kicker 「Linux 桌面」, title 「KDE Plasma」, plain art.
        inputChrome.setToolbarVisible(false)
        val type = resolveGuestType(launch)
        if (type == GuestSessionType.DESKTOP) {
            inputChrome.setGame(DesktopTakeover.title, DesktopTakeover.kicker)
            takeover.showDesktop()
            return
        }
        takeover.setKicker(null)
        val game = launch.getStringExtra(EXTRA_GAME)
        val name = launch.getStringExtra(EXTRA_GAME_TITLE)?.takeIf { it.isNotBlank() }
            ?: if (type == GuestSessionType.STEAM) HomeUiText.desktopTitle else null
        takeover.setGame(name)
        inputChrome.setGame(name ?: uiText(R.string.session_local), if (type == GuestSessionType.STEAM) "Steam · Linux" else "Linux")
        takeover.setArt(null)
        if (game.isNullOrBlank()) return
        Thread({
            val bitmap = runCatching { SteamCoverStore(this).cachedBitmap(game, SteamCoverStore.Kind.Hero) }.getOrNull()
            ui.post {
                if (bitmap != null && TakeoverArt.canApplyResult(game, intent.getStringExtra(EXTRA_GAME),
                        hostFinishing = isFinishing, hostDestroyed = isDestroyed)) takeover.setArt(bitmap)
            }
        }, "lunet-takeover-art").start()
    }

    private fun onTakeoverHandedOver() {
        if (isFinishing) return
        if (this::adpfSession.isInitialized && !imeLifecyclePaused) {
            adpfSession.onFirstFramePresented()
        }
        seatCursor.bringToFront()
        applyPadVisibility()
        if (!imeAnchor.keyboardVisible) surfaceView.requestFocus()
        maybeShowChordHint()
    }

    /** One short 「选择 + 开始」 hint once the picture is up, for gamepad players ([SessionChordHint]). */
    private fun maybeShowChordHint() {
        if (!SessionChordHint.shouldShow(SessionChordHint.gamepadConnected(), hudStore.chordHintShows, chordHintShown)) return
        chordHintShown = true
        hudStore.chordHintShows = hudStore.chordHintShows + 1
        flashNote(HomeUiText.chordHint)
    }

    /** A short pill bottom centre (the chord hint's): shows [text], then fades out. */
    private fun flashNote(text: String) {
        if (!this::chordHint.isInitialized) return
        chordHint.text = text
        chordHint.bringToFront()
        chordHint.visibility = android.view.View.VISIBLE
        chordHint.animate().cancel()
        // The animator keeps the last start delay: the fade-in of a second note starts at once.
        chordHint.animate().alpha(1f).setStartDelay(0).setDuration(HomeMotion.CARD_ART_FADE_MS).withEndAction {
            chordHint.animate().alpha(0f).setStartDelay(SessionChordHint.SHOW_MS).setDuration(HomeMotion.CARD_ART_FADE_MS)
                .withEndAction { chordHint.visibility = android.view.View.GONE }.start()
        }.start()
    }

    private fun applyHudMode(settings: HudSettings) {
        inputChrome.setHudMode(settings.mode)
        perfOverlay.applySettings(settings)
        if (imeAnchor.keyboardVisible && perfOverlay.visibility == android.view.View.VISIBLE) {
            perfOverlay.visibility = android.view.View.INVISIBLE
        }
        updateHotkeyPosition(perfOverlay.bottom)
    }

    private fun updateHotkeyPosition(hudBottom: Int) {
        val top = (perfOverlay.layoutParams as FrameLayout.LayoutParams).gravity and Gravity.VERTICAL_GRAVITY_MASK == Gravity.TOP
        val header = inputChrome.toolbarBottom
        val shift = if (top && header > 0) (header + dp(4) - perfOverlay.top).coerceAtLeast(0) else 0
        perfOverlay.translationY = shift.toFloat()
        val margin = dp(8) + if (perfOverlay.visibility == android.view.View.VISIBLE && top) hudBottom + shift else header
        val params = hotkeyBar.layoutParams as FrameLayout.LayoutParams
        if (params.topMargin != margin) {
            params.topMargin = margin
            hotkeyBar.layoutParams = params
        }
    }

    private fun loadInputProfile(game: String?) {
        padGame = game
        val revision = ++padLayoutRevision
        ComponentManager.submit({ ComponentManager.inputProfile(this, game) }) { result ->
            ui.post {
                if (isFinishing || revision != padLayoutRevision) return@post
                result.onSuccess(::applyInputProfile).onFailure { Log.w(TAG, "input profile", it) }
            }
        }
    }

    /** Show an `inputProfile` / `setInputLayout` / `resetInputLayout` reply, with any local layout on top. */
    private fun applyInputProfile(reply: org.json.JSONObject) {
        val gameDefault = PadProfiles.gameDefault(this, padLayoutKey, reply.optString("source"))
        configurePad(gameDefault ?: PadProfiles.load(this, padLayoutKey), usePhysicalMouse = gameDefault?.rightMouse == true)
        val codes = reply.optJSONObject("remapCodes")
        remap = codes?.keys()?.asSequence()?.associate { it.toInt() to codes.getInt(it) } ?: emptyMap()
        val profile = reply.getJSONObject("profile")
        profileWantsPad = gameDefault == null && profile.optBoolean("showControls", true)
        virtualPad.setProfile(reply.getJSONArray("controls"), profile.optDouble("opacity", 0.5), profileWantsPad)
        virtualPad.setLocalLayout(padStore.placements(padLayoutKey), padStore.opacity(padLayoutKey))
        applyPadVisibility()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        surfaceHolder = holder
        attach(holder)
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        surfaceHolder = holder
        val surface = holder.surface
        val live = LinuxSessionService.currentHandle()
        val sameSurface = surface === lastAttachedSurface &&
            width == lastAttachedWidth &&
            height == lastAttachedHeight
        if (attachedHandle != 0L && live == attachedHandle && !sameSurface) {
            service?.setSurface(surface)
            recordAttachedSurface(surface, width, height)
        } else if (surface === lastAttachedSurface) {
            lastAttachedWidth = width
            lastAttachedHeight = height
        }
        applySurfaceFrameRate(surface)
        updatePointerMapper()
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        releaseInputs()
        if (this::sessionRefresh.isInitialized) {
            sessionRefresh.detach()
            publishDisplayRate(0)
        }
        surfaceHolder = null
        lastAttachedSurface = null
        lastAttachedWidth = 0
        lastAttachedHeight = 0
        val live = LinuxSessionService.currentHandle()
        if (attachedHandle != 0L && live == attachedHandle) {
            service?.setSurface(null)
        }
    }

    private fun recordAttachedSurface(surface: Surface?, width: Int, height: Int) {
        lastAttachedSurface = surface
        lastAttachedWidth = width
        lastAttachedHeight = height
    }


    private fun isXimEcho(): Boolean = resolveGuestType(intent) == GuestSessionType.XIMECHO

    private fun writeImeRequest(line: String) {
        val dir = filesDir
        try {
            io.execute {
                val file = File(dir, "guest/run/xim-ime-request")
                file.parentFile?.mkdirs()
                file.writeText(line + "\n")
            }
        } catch (_: RejectedExecutionException) {
        }
    }

    private var lastViewportLogMs = 0L

    private fun logViewport(reason: String) {
        if (!isXimEcho() || !this::surfaceView.isInitialized || !this::imeAnchor.isInitialized) return
        val now = SystemClock.uptimeMillis()
        if (reason == "layout" && now - lastViewportLogMs < 750L) return
        lastViewportLogMs = now
        val decor = window.decorView
        val treeRoot = decor.rootView
        fun loc(view: android.view.View): String {
            val point = IntArray(2)
            view.getLocationOnScreen(point)
            return "${point[0]},${point[1]}"
        }
        val vis = Rect()
        decor.getWindowVisibleDisplayFrame(vis)
        val insetPart = if (Build.VERSION.SDK_INT >= 30) {
            val insets = decor.rootWindowInsets
            val ime = insets?.getInsets(WindowInsets.Type.ime())
            val nav = insets?.getInsets(WindowInsets.Type.navigationBars())
            "imeVis=${insets?.isVisible(WindowInsets.Type.ime())} ime=${ime?.left},${ime?.top},${ime?.right},${ime?.bottom} navBottom=${nav?.bottom}"
        } else {
            "ime=legacy"
        }
        val line = "xim viewport reason=$reason" +
            " surface=${surfaceView.width}x${surfaceView.height} loc=${loc(surfaceView)}" +
            " svTransY=${surfaceView.translationY} svScrollY=${surfaceView.scrollY}" +
            " decor=${decor.width}x${decor.height} loc=${loc(decor)} dTransY=${decor.translationY} dScrollY=${decor.scrollY}" +
            " root=${treeRoot.width}x${treeRoot.height} loc=${loc(treeRoot)} rTransY=${treeRoot.translationY} rScrollY=${treeRoot.scrollY}" +
            " anchor=${imeAnchor.width}x${imeAnchor.height} loc=${loc(imeAnchor)}" +
            " visFrame=${vis.left},${vis.top},${vis.right},${vis.bottom}" +
            " $insetPart softInput=${window.attributes.softInputMode}"
        Log.i(TAG, line)
        val dir = filesDir
        try {
            io.execute {
                val out = File(dir, "guest/run/xim-viewport.txt")
                out.parentFile?.mkdirs()
                out.appendText(line + "\n")
            }
        } catch (_: RejectedExecutionException) {
        }
    }

    private fun applyXimImeEvents(events: List<String>) {
        if (!isXimEcho() || !this::imeAnchor.isInitialized) return
        for (ev in events) {
            Log.i(TAG, "xim host-focus $ev")
            if (ev.contains("event=focused")) imeIcFocused = true
            if (ev.contains("event=unfocused")) imeIcFocused = false
        }
        syncXimKeyboard()
    }

    private fun syncXimKeyboard() {
        if (!isXimEcho() || !this::imeAnchor.isInitialized) return
        val wantShow = !imeLifecyclePaused && imeIcFocused && !imeAnchor.userHidKeyboard && !isFinishing
        if (lastImeWanted == wantShow) return
        lastImeWanted = wantShow
        if (wantShow) {
            val shownRequested = imeAnchor.showKeyboard()
            writeImeRequest("action=show requested=$shownRequested focused=$imeIcFocused")
            Log.i(TAG, "xim ime request show requested=$shownRequested")
            imeAnchor.post { logViewport("ime-show") }
            imeAnchor.postDelayed({ logViewport("ime-show-insets") }, 300L)
        } else {
            imeAnchor.hideKeyboard()
            writeImeRequest("action=hide focused=$imeIcFocused paused=$imeLifecyclePaused userHid=${imeAnchor.userHidKeyboard}")
            Log.i(TAG, "xim ime request hide focused=$imeIcFocused paused=$imeLifecyclePaused")
            imeAnchor.post { logViewport("ime-hide") }
            imeAnchor.postDelayed({ logViewport("ime-hide-insets") }, 300L)
        }
    }

    private fun handle(): Long = LinuxSessionService.currentHandle()

    private val gameCovered: Boolean
        get() = preparingSteamBootstrap ||
            (this::takeover.isInitialized && takeover.visibility == android.view.View.VISIBLE)

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (gameCovered) {
            if (GamepadUi.isBack(event)) {
                onSessionBack()
                return true
            }
            return super.dispatchKeyEvent(event)
        }
        val h = handle()
        val gamepad = event.isFromSource(InputDevice.SOURCE_GAMEPAD) || event.isFromSource(InputDevice.SOURCE_DPAD) ||
            event.isFromSource(InputDevice.SOURCE_JOYSTICK)
        // While the pad is edited the gamepad moves between 「完成 / 恢复默认 / 不透明度」 and
        // nothing reaches the guest; B / back finishes the edit.
        if (editingPad) {
            if (GamepadUi.isBack(event)) {
                if (event.action == KeyEvent.ACTION_UP) endPadEdit()
                return true
            }
            return super.dispatchKeyEvent(event)
        }
        // A physical gamepad press puts the on-screen pad aside.
        if (gamepad && !virtualPad.touching && event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0 &&
            padAutoHide.onGamepadInput(SystemClock.uptimeMillis())
        ) {
            applyPadVisibility()
        }
        if (h != 0L && gamepad && event.repeatCount == 0 &&
            (event.action == KeyEvent.ACTION_DOWN || event.action == KeyEvent.ACTION_UP)
        ) {
            if (onMenuChord(event)) return true
            val key = event.keyCode
            val down = event.action == KeyEvent.ACTION_DOWN
            if (padOutput.physicalKey(key, remap[key] ?: key, down, event.deviceId, event.hasTriggerAxis())) return true
        }
        if (!gamepad && pointerInput.key(event)) return true
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (gameCovered) return super.dispatchTouchEvent(event)
        // Edit mode: drags / pinches go to the pad, the rest to the edit bar; never to the guest.
        if (editingPad) return virtualPad.touch(event) || super.dispatchTouchEvent(event)
        // Chrome first so hidden-pad / keyboard / mode buttons are not eaten by the touchpad.
        if (this::inputChrome.isInitialized && inputChrome.consumeTouch(event)) return true
        if (this::perfOverlay.isInitialized && perfOverlay.consumeGearTouch(event)) return true
        return hotkeyBar.routeTouch(event, gameTouch)
    }

    private val gameTouch = ::dispatchGameTouch

    private fun dispatchGameTouch(event: MotionEvent): Boolean {
        if (typingFocus.touch(event) { pointerInput.typingTap(event.rawX, event.rawY) }) return true
        // A touch brings back a pad the gamepad put aside (this touch still goes to the pointer).
        if (!imeAnchor.keyboardVisible && event.actionMasked == MotionEvent.ACTION_DOWN &&
            padAutoHide.onTouch(SystemClock.uptimeMillis())) {
            applyPadVisibility()
        }
        if (virtualPad.touch(event)) return true
        return pointerInput.touch(event) || super.dispatchTouchEvent(event)
    }

    private fun padShouldShow(): Boolean = userPadVisible ?: (loginInputHandle == 0L && profileWantsPad && gamepadUiRequested)

    /** What is on screen now: edit mode shows it, otherwise the choice minus the gamepad auto-hide (E5). */
    private fun padVisibleNow(): Boolean =
        editingPad || (!imeAnchor.keyboardVisible && padShouldShow() && !padAutoHide.hidden)

    private fun applyPadVisibility() {
        if (!this::virtualPad.isInitialized) return
        val show = padVisibleNow()
        if (!show) virtualPad.releaseAll()
        virtualPad.visibility = if (show) android.view.View.VISIBLE else android.view.View.GONE
        if (this::inputChrome.isInitialized) inputChrome.setPadShown(show)
    }

    /**
     * 「屏幕手柄」 (chrome or the input sheet). A pad the gamepad put aside comes back first (that
     * is what the player sees as hidden); otherwise the explicit show / hide flips. Either way the
     * auto-hide starts over.
     */
    private fun togglePad() {
        if (padAutoHide.hidden && padShouldShow()) {
            padAutoHide.reset()
        } else {
            userPadVisible = !padShouldShow()
            padAutoHide.reset()
        }
        applyPadVisibility()
    }

    private fun startPadEdit() {
        if (isFinishing || gameCovered) return
        editingPad = true
        inputChrome.setToolbarVisible(false)
        inputChrome.visibility = android.view.View.GONE
        if (hotkeyBar.isShown) hotkeyBar.visibility = android.view.View.INVISIBLE
        padAutoHide.reset()
        releaseInputs()
        virtualPad.editing = true
        applyPadVisibility()
        virtualPad.bringToFront()
        padEditBar.showOpacity(virtualPad.opacity)
        padEditBar.visibility = android.view.View.VISIBLE
        padEditBar.bringToFront()
        padEditBar.done.requestFocus()
    }

    private fun endPadEdit() {
        if (!editingPad) return
        editingPad = false
        virtualPad.editing = false
        padEditBar.visibility = android.view.View.GONE
        savePadLayout(writeBack = true)
        applyPadVisibility()
        // The cursor and chrome stay above the pad as before.
        if (hotkeyBar.visibility == android.view.View.INVISIBLE && !imeAnchor.keyboardVisible) {
            hotkeyBar.visibility = android.view.View.VISIBLE
        }
        hotkeyBar.bringToFront()
        inputChrome.visibility = android.view.View.VISIBLE
        inputChrome.bringToFront()
        seatCursor.bringToFront()
    }

    /**
     * Keeps the layout locally; with [writeBack] (edit mode ended) also in the game's profile.
     * Rust takes every control's placement or none ([VirtualPadView.writeBackPlacements]).
     */
    private fun savePadLayout(writeBack: Boolean) {
        val revision = ++padLayoutRevision
        val opacity = virtualPad.ownOpacity
        // Kept locally first, so a refused or failed write-back loses nothing.
        padStore.save(padLayoutKey, virtualPad.placements(), opacity)
        if (!writeBack) return
        // Only a game's own profile takes the layout: the default profile is shared by every game.
        val game = padGame ?: return
        val placements = virtualPad.writeBackPlacements()
        if (placements.isEmpty() && opacity == null) return
        val key = padLayoutKey
        ComponentManager.submit({ ComponentManager.setInputLayout(this, game, placements, opacity) }) { result ->
            ui.post {
                if (isFinishing) return@post
                result.onSuccess { reply ->
                    // The profile has it now; the local copy would only shadow later profile edits.
                    if (key == padLayoutKey && revision == padLayoutRevision && !editingPad) {
                        padStore.clear(key, keepChord = true)
                        applyInputProfile(reply)
                    }
                }.onFailure {
                    Log.w(TAG, "pad layout write-back (kept locally)", it)
                    ScreenPadLayout.writeBackNote(it.message ?: it.javaClass.simpleName, reset = false)?.let(::flashNote)
                }
            }
        }
    }

    private fun resetPadLayout() {
        val revision = ++padLayoutRevision
        padStore.clear(padLayoutKey)
        virtualPad.setLocalLayout(emptyMap(), null)
        padEditBar.showOpacity(virtualPad.opacity)
        val game = padGame ?: return
        ComponentManager.submit({ ComponentManager.resetInputLayout(this, game) }) { result ->
            ui.post {
                if (isFinishing || revision != padLayoutRevision) return@post
                result.onSuccess { reply ->
                    applyInputProfile(reply)
                    padEditBar.showOpacity(virtualPad.opacity)
                }.onFailure {
                    Log.w(TAG, "pad layout reset", it)
                    ScreenPadLayout.writeBackNote(it.message ?: it.javaClass.simpleName, reset = true)?.let(::flashNote)
                }
            }
        }
    }

    private fun nextPadOpacity() {
        val next = ScreenPadLayout.nextOpacity(virtualPad.opacity)
        virtualPad.setLocalLayout(virtualPad.placements(), next)
        savePadLayout(writeBack = false)
        padEditBar.showOpacity(next)
    }

    private fun canPlaceDefaultSeat() = SessionPollPolicy.canPlaceDefaultSeat(
        desktop = resolveGuestType(intent) == GuestSessionType.DESKTOP,
        handedOver = this::takeover.isInitialized && takeover.handedOver,
    )

    private fun updatePointerMapper() {
        if (!this::surfaceView.isInitialized || surfaceView.width <= 0 || surfaceView.height <= 0) return
        val mapper = pointerInput.mapper
        mapper.updateFromSurface(surfaceView)
        if (imeAnchor.keyboardVisible) {
            pointerInput.publishSeat()
            return
        }
        if (!canPlaceDefaultSeat() || !pointerInput.requestVisibleDefaultSeat()) {
            pointerInput.publishSeat()
        }
        Log.i(
            TAG,
            "seat ${pointerInput.seatX.toInt()} ${pointerInput.seatY.toInt()} live=${pointerInput.hasLiveSeat} view=${mapper.viewW}x${mapper.viewH} origin=${mapper.originX},${mapper.originY}",
        )
        logViewport("layout")
    }

    private fun releaseInputs() {
        menuChord.reset()
        if (this::hotkeyBar.isInitialized) hotkeyBar.cancelShortcuts()
        if (this::virtualPad.isInitialized) virtualPad.releaseAll()
        if (this::padOutput.isInitialized) padOutput.release()
        pointerInput.release()
    }

    private fun configurePad(profile: PadProfile, usePhysicalMouse: Boolean = false) {
        menuChord.reset()
        virtualPad.releaseAll()
        padOutput.configure(profile, usePhysicalMouse)
        virtualPad.chord = ActionChord.load(this, padLayoutKey)
        virtualPad.skin = profile.skin
        virtualPad.buttonLabels = profile.bindings.mapValues { it.value.label }
        virtualPad.onPointer = { event -> !profile.allowPointer || pointerInput.touch(event) }
    }

    private fun showPadProfiles() {
        val key = padLayoutKey
        PadProfiles.show(this, key, padOutput.profile, virtualPad) { profile, layout, alpha ->
            if (key != padLayoutKey) return@show
            if (profile != padOutput.profile) configurePad(profile)
            else virtualPad.chord = ActionChord.load(this, key)
            if (layout != null) {
                if (layout.isEmpty()) resetPadLayout()
                else {
                    virtualPad.setLocalLayout(layout, alpha ?: virtualPad.ownOpacity)
                    savePadLayout(writeBack = true)
                }
            }
            padAutoHide.reset()
            userPadVisible = true
            applyPadVisibility()
        }
    }

    private fun syncLoginInput(live: Long) {
        val target = if (service?.steamStartup?.waitingForCredentials == true) live else 0L
        if (loginInputHandle == target) return
        val enabled = target != 0L
        if (live != 0L) {
            try {
                NativeBridge.setGuestFormInput(live, enabled)
            } catch (_: IllegalStateException) {
                // The session may have ended while its last status was in flight.
                return
            }
        }
        loginInputHandle = target
        if (!enabled) imeAnchor.hideKeyboard()
        imeAnchor.setSensitiveInput(enabled)
        applyPadVisibility()
    }

    private fun toggleKeyboard() {
        imeAnchor.userHidKeyboard = imeAnchor.keyboardVisible
        if (imeAnchor.keyboardVisible) imeAnchor.hideKeyboard() else imeAnchor.showKeyboard()
    }

    private fun onKeyboardVisibilityChanged(visible: Boolean) {
        inputChrome.setKeyboardShown(visible)
        applyPadVisibility()
        for (overlay in listOf(perfOverlay, hotkeyBar)) {
            if (overlay.visibility != android.view.View.GONE) {
                overlay.visibility = if (visible) android.view.View.INVISIBLE else android.view.View.VISIBLE
            }
        }
        if (!visible && imeAnchor.hasFocus()) surfaceView.requestFocus()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) resumeGameInput() else pauseGameInput()
    }

    // The overlay can take a key-up without the activity losing window focus.
    private fun pauseGameInput() {
        if (this::gyroAim.isInitialized) gyroAim.stop()
        releaseInputs()
        if (this::imeAnchor.isInitialized) imeAnchor.releaseHeldKeys()
    }

    private fun resumeGameInput() {
        if (imeLifecyclePaused || !hasWindowFocus() || gameCovered || isFinishing) return
        if (this::gyroAim.isInitialized) gyroAim.start()
        if (pendingKeyboard) {
            pendingKeyboard = false
            imeAnchor.userHidKeyboard = false
            imeAnchor.showKeyboard()
        }
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (gameCovered) return super.onGenericMotionEvent(event)
        val h = handle()
        if (h != 0L && event.isFromSource(InputDevice.SOURCE_JOYSTICK) && event.action == MotionEvent.ACTION_MOVE) {
            if (editingPad) return true
            event.readGamepadMotion(defaultFlat = 0f) { lx, ly, rx, ry, hatX, hatY, lt, rt ->
                val active = PadAutoHide.significant(lx, ly) || PadAutoHide.significant(rx, ry) ||
                    PadAutoHide.significant(hatX, hatY) || PadAutoHide.significant(lt, rt)
                if (!virtualPad.touching && active && padAutoHide.onGamepadInput(SystemClock.uptimeMillis())) {
                    applyPadVisibility()
                }
                padOutput.motion(event.deviceId, remap, lx, ly, rx, ry, hatX, hatY, lt, rt)
            }
            return true
        }
        if (pointerInput.generic(event)) return true
        return super.onGenericMotionEvent(event)
    }

    /** True when [event] belongs to the Select + Start menu chord and must not reach the guest. */
    private fun onMenuChord(event: KeyEvent): Boolean =
        when (val decision = menuChord.onKey(event.keyCode, event.action == KeyEvent.ACTION_DOWN, event.deviceId)) {
            ChordDecision.Forward -> false
            ChordDecision.Consume -> true
            is ChordDecision.Open -> {
                for (code in decision.releaseToGuest) padOutput.physicalKey(code, remap[code] ?: code, false, event.deviceId)
                showSessionMenu()
                true
            }
        }

    /**
     * System back below API 33, or where the platform does not deliver [backCallback]. Never
     * `super`: that would finish the Activity and, with it, the session.
     */
    @Deprecated("Back is routed through OnBackInvokedCallback on API 33+")
    override fun onBackPressed() {
        onSessionBack()
    }

    /** Keep startup controls reachable while the takeover covers the in-game toolbar. */
    private fun onSessionBack() {
        if (imeAnchor.keyboardVisible) {
            toggleKeyboard()
            return
        }
        if (editingPad) {
            endPadEdit()
            return
        }
        if (preparingSteamBootstrap) {
            steamSetupOverlay?.requestCancel()
            return
        }
        val action = SessionMenuPolicy.backAction(
            sessionLive = handle() != 0L,
            startFailed = takeover.failed,
            importingRootfs = awaitingRootfsImport,
            covered = gameCovered,
        )
        when (action) {
            SessionBackAction.ToggleToolbar -> inputChrome.toggleToolbar()
            SessionBackAction.OpenMenu -> showSessionMenu()
            SessionBackAction.Close -> {
                rootfsInstaller?.cancel()
                if (endGuard.request()) service?.stopSession()
                finish()
            }
        }
    }

    private fun showSessionMenu(focus: SessionMenuItem = SessionMenuItem.Resume) {
        if (isFinishing || sessionSheet?.isShowing == true) return
        inputChrome.setToolbarVisible(false)
        val canSuspend = GuestLaunchStatus.firstPresent(service?.lastStatus()) && service?.isDesktopSession() == false
        val checkpoint = if (canSuspend) service?.checkpointExit() else null
        val lan = service?.gameLan
        // Take the rolling window before the menu can replace gameplay with idle frames.
        val review = if (canSuspend) LocalPlayReview.capture(handle()) else null
        sessionSheet = SessionMenuSheets.showMenu(
            this,
            onHome = ::goHomeKeepingSession,
            onSuspend = if (canSuspend) {
                {
                    if (PlaySessionNative.suspendOnDetach(handle())) {
                        service?.markSuspendedGame(true)
                        goHomeKeepingSession()
                    } else LunetSheet(this, uiText(R.string.session_pause_failed)).text(uiText(R.string.session_ended)).show()
                }
            } else null,
            onCheckpoint = if (checkpoint == null) null else {
                {
                    sessionSheet = LunetSheet(this, uiText(R.string.session_create_checkpoint))
                        .text(checkpoint.binding.folder)
                        .text(uiText(R.string.session_checkpoint_warning))
                        .action(uiText(R.string.session_resume)) {}
                        .action(uiText(R.string.session_saved_end), destructive = true) {
                            if (service?.checkpointExit() == checkpoint) endSession(checkpoint)
                            else LunetSheet(this, uiText(R.string.session_save_changed)).text(uiText(R.string.session_reopen_menu)).show()
                        }.show()
                }
            },
            onInput = ::showInputSheet,
            onReview = review?.let { sample -> { sessionSheet = sample.show(this) } },
            onLan = lan?.key?.let { key ->
                { PcGameLan.show(this, key, lanPermission::request, lan) { sessionSheet = it } }
            },
            onEnd = ::confirmEndSession,
            onExitDesktop = desktopExitAction(),
            hudMode = hudStore.settings.mode,
            onHud = ::showPerformanceSettings,
            onControls = {
                if (!isFinishing) sessionSheet = SessionMenuSheets.showControls(this) {
                    ui.post { showSessionMenu(SessionMenuItem.Controls) }
                }
            },
            onPadEdit = if (gameCovered) null else { { ui.post { startPadEdit() } } },
            // Quick switching stays available to gamepads even when the strip is hidden.
            onQuickSwitch = { sessionSettings.show() },
            focus = focus,
        )
    }

    private fun changeHudSettings(settings: HudSettings) {
        hudStore.settings = settings
        applyHudMode(settings)
    }

    private fun showPerformanceSettings() {
        sessionSheet = showHudSettings(this, hudStore.settings, onChange = ::changeHudSettings,
            onDiagnostics = { sessionSheet = perfOverlay.showDiagnostics() },
        )
    }

    /** I7 「退出桌面」: only in a desktop session with a working control ([DesktopSessionMenu.showsExit]). */
    private fun desktopExitAction(): (() -> Unit)? {
        val control = LinuxSessionService.desktopControl()
        if (!DesktopSessionMenu.showsExit(resolveGuestType(intent) == GuestSessionType.DESKTOP, control)) return null
        return {
            // Log out first; the service stops the session after LOGOUT_TIMEOUT_MS either way.
            control.requestEnd(DesktopSessionMenu.LOGOUT_TIMEOUT_MS) {
                HomeReturnFocus.request(SystemTab.Linux)
                endSession()
            }
        }
    }

    /**
     * Home on top; this Activity stays in the task (its Surface is detached while hidden) and the
     * home screen's resume entry brings it back with the same session.
     */
    private fun goHomeKeepingSession() {
        inputChrome.setToolbarVisible(false)
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT))
    }

    /** The same pad / touch-mode / keyboard switches as [SessionInputChrome], reachable by gamepad. */
    private fun showInputSheet() {
        if (isFinishing) return
        sessionSheet = SessionMenuSheets.showInput(
            this,
            SessionInputState(padShown = padVisibleNow(), touchpad = pointerInput.mode == PointerMode.Relative),
            onTogglePad = { togglePad() },
            onPadProfiles = ::showPadProfiles,
            onToggleTouchpad = {
                pointerInput.mode = if (pointerInput.mode == PointerMode.Absolute) PointerMode.Relative else PointerMode.Absolute
                inputChrome.setRelative(pointerInput.mode == PointerMode.Relative)
            },
            onKeyboard = if (gameCovered) null else { { pendingKeyboard = !gameCovered } },
            hotkeyBarShown = this::hotkeyBar.isInitialized && hotkeyBar.visibility == android.view.View.VISIBLE,
            onToggleHotkeyBar = {
                if (this::hotkeyBar.isInitialized) {
                    hotkeyBar.visibility = if (hotkeyBar.visibility == android.view.View.VISIBLE) android.view.View.GONE else android.view.View.VISIBLE
                }
            },
            gyroDescription = uiText(R.string.session_current, ControllerPreferences(this).read().gyroMode.label, ControllerPreferences(this).read().gyroTarget.label),
            onGyroSettings = {
                showControllerSettings(this) {
                    if (this::gyroAim.isInitialized) gyroAim.reloadPreferences()
                }
            },
        )
    }

    /** Same two-step shape as the home screen's switch-game confirmation (`confirmSwitch`). */
    private fun confirmEndSession() {
        if (isFinishing) return
        sessionSheet = SessionMenuSheets.confirmEnd(this) { endSession() }
    }

    /**
     * As the home's 「结束并开始」: stop off the main thread through [LinuxSessionService.stopLive],
     * which also finishes this Activity ([finishLive]).
     */
    private fun endSession(checkpoint: LinuxSessionService.CheckpointExit? = null) {
        // The quiet exit is seen on every poll until the stop lands; the menu can race it.
        if (!endGuard.request()) {
            Log.i(TAG, "end already requested")
            return
        }
        stageTracker.record(
            stage = "session_stop",
            nowMs = SystemClock.elapsedRealtime(),
            thermalTier = if (this::adpfSession.isInitialized) adpfSession.lastPlan?.thermalTier?.name else null,
        )
        flushStageTimeline()
        restartProgressPolling() // endGuard is already set: invalidate/remove, never reschedule.
        Thread({ LinuxSessionService.stopLive(checkpoint) }, "lunet-session-end").start()
    }

    private var adpfProfile: AdpfProfile = AdpfProfile.Balanced
    private var adpfTargetFps: Int = 60
    private var activeFrameGeneration = FrameGeneration.Off
    private var adpfBaselineFpsCap: Int? = null
    private var pacingScreen: SessionScreen? = null
    private val displayMaxHz get() = pacingScreen?.maxHz ?: 60f
    private lateinit var sessionRefresh: SessionRefresh
    private var gameProfileLoaded = false
    private var gameFpsLimit: Int? = null
    private var reportedHandle = 0L
    private var reportedMilliHz = 0

    private fun publishDisplayRate(milliHz: Int) {
        val h = if (milliHz == 0) reportedHandle else attachedHandle
        if (h == 0L || h != handle() || (h == reportedHandle && milliHz == reportedMilliHz)) return
        reportedHandle = if (milliHz == 0) 0L else h
        reportedMilliHz = milliHz
        adpfSession.updateDisplayRate(milliHz)
        Log.i(TAG, "Display readback mHz=$milliHz handle=$h")
        try {
            io.execute {
                if (h == handle() && !PlaySessionNative.setDisplayRefreshMilliHz(h, milliHz)) {
                    Log.w(TAG, "Display readback ignored for handle=$h")
                }
            }
        } catch (_: RejectedExecutionException) {
            // Activity teardown closed the session executor.
        }
    }

    private fun applySurfaceFrameRate(surface: Surface?) {
        if (!this::sessionRefresh.isInitialized || !sessionRefresh.listening) return
        val screen = sessionRefresh.read()
        if (screen == null || surface == null || !surface.isValid) {
            sessionRefresh.detach()
            publishDisplayRate(0)
            return
        }
        publishDisplayRate(screen.observedMilliHz)
        if (displayMaxHz != screen.maxHz || pacingScreen?.batteryFps != screen.batteryFps) {
            pacingScreen = screen
            configurePacing()
        }
        val budget = adpfSession.frameBudget
        val source = budget?.effectiveCap ?: adpfTargetFps
        val generation = budget?.forDisplay(activeFrameGeneration) ?: activeFrameGeneration
        sessionRefresh.apply(surface, screen, screen.vote(source, adpfProfile, generation))
    }

    private fun sendFrameBudget(h: Long, budget: FrameBudget) {
        if (h == 0L) return
        try {
            io.execute {
                if (h == handle() && !PlaySessionNative.setFrameBudget(h, budget.effectiveCap ?: 0, budget.thermalLimited)) {
                    Log.w(TAG, "Frame budget ignored for handle=$h")
                }
            }
        } catch (_: RejectedExecutionException) {
            // Activity teardown closed the session executor.
        }
    }

    private fun syncAdpfToLiveHandle(h: Long) {
        if (h == 0L || !this::adpfSession.isInitialized) return
        adpfBoundHandle = 0L
        adpfBoundTidCount = 0
        adpfSession.frameBudget?.let { sendFrameBudget(h, it) }
        syncAdpfWorkerThreads(h)
    }

    private fun syncAdpfWorkerThreads(h: Long) {
        if (h == 0L || !this::adpfSession.isInitialized) return
        try {
            io.execute {
                val tids = runCatching { PlaySessionNative.sessionThreadIds(h) }.getOrNull() ?: return@execute
                if (tids.isEmpty()) return@execute
                ui.post {
                    if (isFinishing || isDestroyed || handle() != h) return@post
                    adpfBoundHandle = h
                    adpfBoundTidCount = tids.size
                    adpfSession.updateWorkerThreads(tids)
                }
            }
        } catch (_: RejectedExecutionException) {
        }
    }

    private fun applyLiveEffect(change: (Long) -> Boolean, onApplied: () -> Unit = {}) {
        val h = handle()
        if (h == 0L) return
        val settings = sessionSettings
        io.execute {
            val applied = change(h)
            ui.post {
                if (settings !== sessionSettings || h != handle() || isFinishing || isDestroyed) return@post
                if (applied) onApplied() else flashNote(uiText(R.string.session_display_failed))
            }
        }
    }

    private fun bindGameSettings(launch: Intent) {
        if (this::sessionSettings.isInitialized) {
            sessionSettings.close()
            adpfSession.close()
        }
        val settings = SessionGameSettings(this, launch,
            onLiveUpscale = { mode, strength ->
                applyLiveEffect({ h -> PlaySessionNative.setPresentUpscale(h, mode, strength) })
            },
            onLiveFrameGen = { mode ->
                applyLiveEffect({ h -> PlaySessionNative.setFrameGen(h, mode.nativeMode) }) {
                    activeFrameGeneration = mode
                    applySurfaceFrameRate(surfaceHolder?.surface)
                }
            },
        )
        sessionSettings = settings
        pacingScreen = sessionRefresh.read()
        gameProfileLoaded = false
        gameFpsLimit = null
        // A new launch starts from its intent, never the previous guest's process environment.
        val initial = FrameGeneration.read(launch.getStringExtra(LunetPresentEnv.EXTRA_FRAME_GEN))
        activeFrameGeneration = initial
        adpfProfile = AdpfProfile.Balanced
        configurePacing()
        applySurfaceFrameRate(surfaceHolder?.surface)
        if (settings.game == null) return
        ComponentManager.submit(settings::readConfig) { result ->
            ui.post {
                if (sessionSettings !== settings || isFinishing || isDestroyed) return@post
                val cfg = result.onFailure { Log.w(TAG, "Cannot load game display settings", it) }
                    .getOrNull() ?: return@post
                adpfProfile = AdpfProfile.fromId(cfg.optString("perfProfile", "balanced"))
                val saved = FrameGeneration.read(cfg.optString("frameGen"))
                if (saved != FrameGeneration.Off && activeFrameGeneration == initial) activeFrameGeneration = saved
                gameFpsLimit = cfg.optInt("fpsLimit").takeIf { it in AdpfThermalPolicy.MIN_FPS..AdpfThermalPolicy.MAX_FPS }
                gameProfileLoaded = true
                configurePacing()
                applySurfaceFrameRate(surfaceHolder?.surface)
            }
        }
    }

    private fun configurePacing() {
        val steamClient = sessionSettings.steam && sessionSettings.game == null
        val displayHz = displayMaxHz.roundToInt().coerceIn(AdpfThermalPolicy.MIN_FPS, AdpfThermalPolicy.MAX_FPS)
        val envCap = System.getenv("LUNET_FPS_LIMIT")
        adpfTargetFps = when {
            gameProfileLoaded -> AdpfThermalPolicy.resolveGameBaselineFps(adpfProfile, pacingScreen, gameFpsLimit)
            steamClient -> displayHz
            else -> minOf(displayHz, 60)
        }
        adpfBaselineFpsCap = when {
            !envCap.isNullOrBlank() -> envCap.toIntOrNull()?.takeIf { it in AdpfThermalPolicy.MIN_FPS..AdpfThermalPolicy.MAX_FPS }
            gameProfileLoaded || steamClient -> adpfTargetFps
            else -> null
        }
        if (!sessionRefresh.listening) return
        adpfSession.start(
            fps = adpfTargetFps,
            profile = adpfProfile,
            baselineFpsCap = adpfBaselineFpsCap,
            screen = pacingScreen,
        )
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        val trim = MemoryTrim.from(level)
        if (trim == MemoryTrim.Ignore) return
        if (this::chordHint.isInitialized) {
            chordHint.animate().cancel()
            chordHint.visibility = android.view.View.GONE
        }
        if (trim != MemoryTrim.RunningLow) return

        val manager = getSystemService(ActivityManager::class.java) ?: return
        val memory = ActivityManager.MemoryInfo()
        manager.getMemoryInfo(memory)
        val availMiB = memory.availMem / (1024L * 1024L)
        val totalMiB = memory.totalMem / (1024L * 1024L)
        stageTracker.record(
            stage = "memory_trim",
            nowMs = SystemClock.elapsedRealtime(),
            detail = "level=$level lowMemory=${memory.lowMemory}",
            memAvailMb = availMiB,
            thermalTier = if (this::adpfSession.isInitialized) adpfSession.lastPlan?.thermalTier?.name else null,
        )
        flushStageTimeline(
            "ts=${System.currentTimeMillis()} level=$level availMiB=$availMiB totalMiB=$totalMiB lowMemory=${memory.lowMemory}",
        )
    }

    override fun onStart() {
        super.onStart()
        activityStarted = true
        if (pollGeneration.resume()) ui.post(pollProgress)
        if (sessionFiles == SessionFiles.Ready) surfaceHolder?.takeIf { it.surface.isValid }?.let(::attach)
        if (this::hudStore.isInitialized) applyHudMode(hudStore.settings)
    }

    override fun onResume() {
        super.onResume()
        // The full-size desktop surface places Plasma's panel underneath Android's gesture bar.
        if (resolveGuestType(intent) == GuestSessionType.DESKTOP) window.hideLunetSystemBars()
        if (this::sessionRefresh.isInitialized) {
            sessionRefresh.resume()
            pacingScreen = sessionRefresh.read() ?: pacingScreen
            configurePacing()
            applySurfaceFrameRate(surfaceHolder?.surface)
            val live = handle()
            if (live != 0L) syncAdpfToLiveHandle(live)
        }
        lanPermission.resumed()
        service?.gameLan?.visible(true)
        getSystemService(InputManager::class.java)?.registerInputDeviceListener(inputDevices, ui)
        imeLifecyclePaused = false
        resumeGameInput()
        if (this::adpfSession.isInitialized && !takeover.failed && !awaitingRootfsImport && !preparingSteamBootstrap) {
            val gameplayActive = lastAttachedSurface != null && handle() != 0L &&
                (!this::takeover.isInitialized || takeover.handedOver || takeoverPolicy == null)
            if (gameplayActive) {
                adpfSession.onFirstFramePresented()
            } else {
                adpfSession.onLoadingStarted()
            }
        }
        if (isXimEcho()) syncXimKeyboard()
    }

    override fun onPause() {
        getSystemService(InputManager::class.java)?.unregisterInputDeviceListener(inputDevices)
        imeLifecyclePaused = true
        imeIcFocused = false
        pauseGameInput()
        if (this::sessionRefresh.isInitialized) {
            sessionRefresh.pause()
            publishDisplayRate(0)
            adpfSession.pause()
        }
        if (isXimEcho() && this::imeAnchor.isInitialized) {
            lastImeWanted = null
            imeAnchor.hideKeyboard()
            writeImeRequest("action=hide reason=lifecycle-pause")
        }
        super.onPause()
    }

    override fun onStop() {
        activityStarted = false
        lanPermission.cancel()
        service?.gameLan?.visible(false)
        pollGeneration.pause()
        ui.removeCallbacks(pollProgress)
        if (this::gyroAim.isInitialized) gyroAim.stop()
        if (this::sessionSettings.isInitialized) sessionSettings.dismiss()
        if (this::adpfSession.isInitialized) adpfSession.pause()
        if (this::perfOverlay.isInitialized) perfOverlay.stop()
        if (isXimEcho() && this::imeAnchor.isInitialized) {
            imeAnchor.hideKeyboard()
            writeImeRequest("action=hide reason=lifecycle-stop")
        }
        super.onStop()
    }

    override fun onDestroy() {
        pendingSteamSetup = null
        lanPermission.close()
        if (this::sessionRefresh.isInitialized) sessionRefresh.pause()
        pollGeneration.close()
        ui.removeCallbacks(pollProgress)
        if (this::gyroAim.isInitialized) gyroAim.stop()
        if (this::sessionSettings.isInitialized) sessionSettings.close()
        if (this::adpfSession.isInitialized) adpfSession.close()
        sessionSheet?.dismiss()
        sessionSheet = null
        if (Build.VERSION.SDK_INT >= 33) backCallback?.let { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it) }
        backCallback = null
        rootfsInstaller?.cancel()
        steamSetupOverlay?.let(SteamBootstrapFlow::detachOverlay)
        steamSetupOverlay = null
        if (isFinishing) {
            if (isXimEcho() && this::imeAnchor.isInitialized) {
                imeIcFocused = false
                imeAnchor.hideKeyboard()
                writeImeRequest("action=hide reason=session-end")
            }
            val live = LinuxSessionService.currentHandle()
            if (attachedHandle != 0L && live == attachedHandle && endGuard.request()) {
                service?.stopSession()
            }
        }
        if (liveActivity?.get() === this) liveActivity = null
        if (this::imeAnchor.isInitialized && liveIme?.get() === imeAnchor) liveIme = null
        unbindService(connection)
        service = null
        io.shutdown()
        super.onDestroy()
    }

    companion object {
        @Volatile
        private var liveIme: WeakReference<GuestImeAnchor>? = null

        @Volatile
        private var liveActivity: WeakReference<LinuxSessionActivity>? = null

        internal fun finishLive() {
            liveActivity?.get()?.let { act ->
                when (SessionStopDispatch.finishAction(act.isFinishing, Looper.myLooper() == Looper.getMainLooper())) {
                    FinishAction.None -> {}
                    FinishAction.FinishNow -> act.finish()
                    FinishAction.PostToMain -> act.runOnUiThread {
                        if (!act.isFinishing) act.finish()
                    }
                }
            }
        }

        fun engineeringInputConnection(): InputConnection? =
            liveIme?.get()?.engineeringInputConnection()

        /**
         * Engineering-only: remove then re-add the live SurfaceView so the platform
         * delivers surfaceDestroyed then surfaceCreated without finishing the Activity
         * or starting a new guest session. [attach] reuses the existing handle.
         */
        fun engineeringRebuildSurface(): Boolean {
            val act = liveActivity?.get() ?: return false
            val handle = act.attachedHandle
            act.runOnUiThread {
                if (act.isFinishing || !act::surfaceView.isInitialized) return@runOnUiThread
                val view = act.surfaceView
                val parent = view.parent as? ViewGroup ?: return@runOnUiThread
                val index = parent.indexOfChild(view)
                val lp = view.layoutParams
                Log.i(TAG, "engineering surface-rebuild start handle=$handle index=$index view=${view.width}x${view.height}")
                parent.removeView(view)
                parent.addView(view, index, lp)
                Log.i(TAG, "engineering surface-rebuild add handle=$handle live=${LinuxSessionService.currentHandle()}")
            }
            return true
        }

        /**
         * Engineering-only: change the SurfaceView layout size (0/negative restores MATCH_PARENT)
         * so surfaceChanged reports a real window resize without PRESENT_SCALE.
         */
        fun engineeringSetSurfaceWindowSize(width: Int, height: Int): Boolean {
            val act = liveActivity?.get() ?: return false
            val handle = act.attachedHandle
            act.runOnUiThread {
                if (act.isFinishing || !act::surfaceView.isInitialized) return@runOnUiThread
                val view = act.surfaceView
                val restore = width <= 0 || height <= 0
                view.layoutParams = if (restore) {
                    FrameLayout.LayoutParams(
                        FrameLayout.LayoutParams.MATCH_PARENT,
                        FrameLayout.LayoutParams.MATCH_PARENT
                    )
                } else {
                    FrameLayout.LayoutParams(width, height, Gravity.CENTER)
                }
                view.requestLayout()
                Log.i(
                    TAG,
                    "engineering surface-window-size handle=$handle requested=${if (restore) "match-parent" else "${width}x${height}"} view=${view.width}x${view.height}"
                )
            }
            return true
        }

        /** The short key is used by adb probes. Reordering a live activity has neither key. */
        internal fun guestKind(intent: Intent): String? =
            (intent.getStringExtra(EXTRA_TYPE) ?: intent.getStringExtra("GUEST_TYPE"))?.trim()?.lowercase()

        internal fun resolveGuestType(intent: Intent): GuestSessionType = GuestSessionType.fromKind(guestKind(intent))

        const val EXTRA_TYPE = "com.langame.lunet.extra.GUEST_TYPE"
        const val EXTRA_STEAM_DIR = "com.langame.lunet.extra.STEAM_DIR"
        const val EXTRA_STEAM_ACTION = "com.langame.lunet.extra.STEAM_ACTION"
        const val EXTRA_GAME = "com.langame.lunet.extra.GAME"
        /** Optional display name of [EXTRA_GAME] for the takeover layer. */
        const val EXTRA_GAME_TITLE = "com.langame.lunet.extra.GAME_TITLE"
        /**
         * With [EXTRA_GAME] on a Steam session: start the installed game's own executable under
         * Wine without the Steam client (`linuxGuestSpec(direct = true)`, guest `steamDirect`).
         */
        const val EXTRA_DIRECT = "com.langame.lunet.extra.DIRECT"
        /**
         * Local / Epic direct start (with [EXTRA_TYPE] `d3d11`): [TitleSource] id, the library
         * directory the row was listed from, and the row id; together a [DirectTitle].
         */
        const val EXTRA_TITLE_SOURCE = "com.langame.lunet.extra.TITLE_SOURCE"
        const val EXTRA_TITLE_DIR = "com.langame.lunet.extra.TITLE_DIR"
        const val EXTRA_TITLE_ID = "com.langame.lunet.extra.TITLE_ID"
        const val EXTRA_TITLE_INSTALL_DIR = "com.langame.lunet.extra.TITLE_INSTALL_DIR"

        /** The [DirectTitle] of a Local / Epic launch intent, or null (incomplete extras included). */
        internal fun directTitleFrom(intent: Intent?): DirectTitle? {
            val source = TitleSource.fromId(intent?.getStringExtra(EXTRA_TITLE_SOURCE)) ?: return null
            val dir = intent?.getStringExtra(EXTRA_TITLE_DIR)?.takeIf { it.isNotBlank() } ?: return null
            val id = intent.getStringExtra(EXTRA_TITLE_ID)?.takeIf { it.isNotBlank() } ?: return null
            return DirectTitle(source, File(dir), id, epicTicket = intent.getStringExtra(EpicClientAction.EXTRA))
        }

        /** Ask for a Steam system image once, then continue the original launch. */
        const val EXTRA_IMPORT_ROOTFS = "com.langame.lunet.extra.IMPORT_ROOTFS"
        private const val TAG = "LinuxSession"
        private const val PROGRESS_POLL_MS = SessionPollPolicy.PROGRESS_POLL_MS
        private const val PICK_ROOTFS = 0x5246

        /** True when the session ended cleanly (`guest exited`) without any failure/fallback token. */
        internal fun isCleanGuestExitStatus(status: String): Boolean {
            if (status.contains("fallback=Some(") || status.contains("launch_error=")) return false
            return status.trimEnd().endsWith("guest exited")
        }

        /**
         * Product session types get the takeover layer; engineering text fixtures keep the
         * progress-only overlay so their adb-driven checks see the Surface as before.
         */
        internal fun takeoverPolicyFor(
            type: GuestSessionType,
            game: String?,
            direct: Boolean = false,
            directTitle: DirectTitle? = null,
        ): SessionTakeoverPolicy? = when (type) {
            GuestSessionType.STEAM ->
                SessionTakeoverPolicy(SessionTakeoverPolicy.steamLaunchingLabel(game, direct), waitsForUsablePresent = !direct)
            GuestSessionType.D3D11 -> SessionTakeoverPolicy(SessionTakeoverPolicy.d3d11LaunchingLabel(directTitle))
            GuestSessionType.VKCUBE -> SessionTakeoverPolicy(HomeUiText.takeoverDisplay)
            GuestSessionType.X11ECHO, GuestSessionType.XIMECHO -> null
            GuestSessionType.DESKTOP -> DesktopTakeover.policy()
        }
    }
}
