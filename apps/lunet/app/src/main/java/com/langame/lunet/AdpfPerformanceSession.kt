package com.langame.lunet

import android.app.GameManager
import android.app.GameState
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PerformanceHintManager
import android.os.PowerManager
import android.os.Process
import android.os.SystemClock
import android.util.Log
import kotlin.math.roundToInt
import kotlin.math.roundToLong

/** Performance / thermal bias matching Rust `lunet_components::game_config::PerfProfile`. */
internal enum class AdpfProfile(val id: String) {
    Balanced("balanced"),
    Performance("performance"),
    Battery("battery");

    companion object {
        fun fromId(id: String?): AdpfProfile = entries.firstOrNull { it.id == id } ?: Balanced
    }
}

/** Discrete thermal pressure band derived from Android PowerManager status & headroom. */
internal enum class ThermalTier {
    Normal,
    Warm,
    Hot,
    Critical,
}

/** Pure ADPF scheduling decision (host-testable without Android framework mocks). */
internal data class AdpfHintPlan(
    val targetWorkDurationNs: Long,
    val suggestedFpsCap: Int?,
    val thermalTier: ThermalTier,
)

internal fun measuredSubmitNs(statusLine: String?, fps: Double?): Long? {
    if (fps == null || !fps.isFinite() || fps <= 0.0) return null
    val submitMs = PresentSubmit.fromStatus(statusLine)?.takeIf { it.isFinite() && it > 0.0 } ?: return null
    return (submitMs * 1_000_000.0).roundToLong().takeIf { it > 0L }
}

/** Translate thermal samples and the game profile into a work deadline and FPS ceiling. */
internal object AdpfThermalPolicy {
    const val MIN_FPS = 15
    const val MAX_FPS = 240
    // Profile changes and activity restarts can arrive within the same headroom sample.
    const val THERMAL_POLL_INTERVAL_MS = 10_000L

    fun shouldPollThermalHeadroom(
        nowMs: Long,
        lastPollMs: Long,
        minIntervalMs: Long = THERMAL_POLL_INTERVAL_MS,
    ): Boolean = lastPollMs <= 0L || nowMs < lastPollMs || (nowMs - lastPollMs) >= minIntervalMs

    fun classifyThermal(
        profile: AdpfProfile,
        thermalStatus: Int,
        headroom: Float,
        batteryTempC: Float = Float.NaN,
    ): ThermalTier {
        val validHeadroom = headroom.isFinite() && headroom >= 0f
        // Headroom predicts future pressure. A value near 1.0 forecasts severe throttling.
        // The current status and battery temperature describe different sensors and times.
        val (warmHr, severeHr, hotHr, critHr) = when (profile) {
            AdpfProfile.Performance -> floatArrayOf(0.90f, 0.96f, 1.02f, 1.08f)
            AdpfProfile.Balanced -> floatArrayOf(0.85f, 0.92f, 0.98f, 1.05f)
            AdpfProfile.Battery -> floatArrayOf(0.75f, 0.84f, 0.90f, 0.98f)
        }
        val validBattery = batteryTempC.isFinite() && batteryTempC in 10f..85f
        val (warmC, hotC, critC) = when (profile) {
            AdpfProfile.Performance -> floatArrayOf(40.5f, 43.0f, 46.0f)
            AdpfProfile.Balanced -> floatArrayOf(39.0f, 41.5f, 44.5f)
            AdpfProfile.Battery -> floatArrayOf(37.5f, 39.5f, 42.5f)
        }
        val batteryTier = if (validBattery) {
            when {
                batteryTempC >= critC -> ThermalTier.Critical
                batteryTempC >= hotC -> ThermalTier.Hot
                batteryTempC >= warmC -> ThermalTier.Warm
                else -> ThermalTier.Normal
            }
        } else {
            ThermalTier.Normal
        }
        val rawAdpfTier = when {
            thermalStatus >= PowerManager.THERMAL_STATUS_CRITICAL || (validHeadroom && headroom >= critHr) ->
                ThermalTier.Critical
            validHeadroom && headroom >= hotHr -> ThermalTier.Hot
            thermalStatus >= PowerManager.THERMAL_STATUS_SEVERE -> when {
                !validHeadroom || headroom >= severeHr -> ThermalTier.Hot
                else -> ThermalTier.Warm
            }
            thermalStatus >= PowerManager.THERMAL_STATUS_MODERATE || (validHeadroom && headroom >= warmHr) ->
                ThermalTier.Warm
            else -> ThermalTier.Normal
        }
        // Charging can briefly raise the forecast while the battery is still cool.
        // A critical system status always takes priority over that adjustment.
        val adpfTier = if (validBattery && thermalStatus < PowerManager.THERMAL_STATUS_CRITICAL) {
            when {
                batteryTempC < warmC && rawAdpfTier.ordinal > ThermalTier.Warm.ordinal -> ThermalTier.Warm
                batteryTempC < hotC && rawAdpfTier == ThermalTier.Critical -> ThermalTier.Hot
                else -> rawAdpfTier
            }
        } else {
            rawAdpfTier
        }
        return if (batteryTier.ordinal > adpfTier.ordinal) batteryTier else adpfTier
    }

    /** An explicit game limit takes precedence over automatic profile defaults. */
    fun resolveGameBaselineFps(
        profile: AdpfProfile,
        screen: SessionScreen?,
        explicitFpsCap: Int? = null,
    ): Int {
        explicitFpsCap?.takeIf { it in MIN_FPS..MAX_FPS }?.let { return it }
        val maxHz = screen?.maxHz?.takeIf { it >= 30f } ?: 60f
        val displayHz = maxHz.roundToInt().coerceIn(MIN_FPS, MAX_FPS)
        return when (profile) {
            AdpfProfile.Performance -> displayHz
            AdpfProfile.Balanced -> minOf(displayHz, 60)
            AdpfProfile.Battery -> minOf(displayHz, screen?.batteryFps ?: 30)
        }
    }

    fun evaluate(
        targetFps: Int,
        profile: AdpfProfile,
        thermalStatus: Int,
        headroom: Float,
        screen: SessionScreen? = null,
        batteryTempC: Float = Float.NaN,
    ): AdpfHintPlan {
        val clampedFps = targetFps.coerceIn(MIN_FPS, MAX_FPS)
        val tier = classifyThermal(profile, thermalStatus, headroom, batteryTempC)
        val suggestedFps = when (tier) {
            ThermalTier.Normal, ThermalTier.Warm -> clampedFps
            ThermalTier.Hot -> stepDown(clampedFps, steps = 1, screen = screen)
            ThermalTier.Critical -> stepDown(clampedFps, steps = 2, screen = screen)
        }
        return AdpfHintPlan(
            targetWorkDurationNs = workBudgetNs(suggestedFps, profile, tier),
            suggestedFpsCap = suggestedFps.takeIf { tier >= ThermalTier.Hot },
            thermalTier = tier,
        )
    }

    /** Apply hysteresis before computing the live budget. Scanout can relax the deadline,
     * but generated frames never increase the game's CPU work rate. */
    fun workBudgetNs(fps: Int, profile: AdpfProfile, tier: ThermalTier, observedMilliHz: Int = 0): Long {
        val source = fps.coerceIn(MIN_FPS, MAX_FPS).toDouble()
        val observed = observedMilliHz.takeIf { it in 1000..1_000_000 }?.div(1000.0)
        val framePeriodNs = 1_000_000_000.0 / minOf(source, observed ?: source)
        val budgetFraction = when (profile) {
            // Ask EAS for more clock headroom in Performance mode unless already hot.
            AdpfProfile.Performance -> if (tier == ThermalTier.Normal) 0.78 else 0.85
            AdpfProfile.Balanced -> if (tier == ThermalTier.Normal) 0.85 else 0.90
            AdpfProfile.Battery -> 0.94
        }
        return (framePeriodNs * budgetFraction).roundToLong().coerceAtLeast(1_000_000L)
    }

    /** Combine an optional steady baseline cap (e.g. 60 FPS SteamOS Home) with a thermal cap. */
    fun resolveEffectiveFpsCap(baselineCap: Int?, thermalCap: Int?): Int? {
        val base = baselineCap?.coerceIn(MIN_FPS, MAX_FPS)
        val therm = thermalCap?.coerceIn(MIN_FPS, MAX_FPS)
        return when {
            base != null && therm != null -> minOf(base, therm)
            therm != null -> therm
            else -> base
        }
    }

    /**
     * Pick a seamless Android `Surface.setFrameRate` / window refresh hint that is an exact
     * integer multiple of [targetFps] whenever the panel supports it (avoiding 60 Hz VSync beat
     * judder when throttling to 40 FPS on a 120 Hz display, while dropping to 60 Hz for 60/30 FPS
     * to save AMOLED display power).
     */
    fun preferredDisplayRefreshHz(
        targetFps: Int,
        profile: AdpfProfile,
        displayMaxHz: Float,
    ): Float {
        val maxHz = if (displayMaxHz.isFinite() && displayMaxHz >= 30f) displayMaxHz else 60f
        val desired = targetFps.coerceIn(MIN_FPS, MAX_FPS)
        if (profile == AdpfProfile.Performance && desired > 60) {
            return maxHz
        }
        // 40 FPS is an exact 3:1 divisor of 120 Hz (25.0 ms flat cadence) but jitters badly on 60 Hz.
        if (desired in 36..44 && maxHz >= 115f) {
            return 120f
        }
        // 45 FPS is an exact 2:1 divisor of 90 Hz.
        if (desired in 41..49 && maxHz >= 85f && maxHz < 115f) {
            return 90f
        }
        // 60 FPS (1:1) and <= 30 FPS (2:1) stay at 60 Hz to minimize AMOLED DDIC power.
        if (desired <= 30 || desired == 60) {
            return minOf(60f, maxHz)
        }
        return minOf(desired.toFloat(), maxHz)
    }

    private fun stepDown(fps: Int, steps: Int, screen: SessionScreen?): Int {
        // Share the low-power step with Battery mode. Keep the generic ladder when
        // the display is unavailable, and never raise an already lower game cap.
        val ladder = when {
            screen == null -> intArrayOf(30, 40, 45, 60, 90, 120, 144, 165, 185, 240)
            screen.maxHz >= 115f -> intArrayOf(30, screen.batteryFps, 60, 120, 144, 165, 185, 240)
            screen.maxHz >= 85f -> intArrayOf(30, screen.batteryFps, 90)
            else -> intArrayOf(30, 60)
        }
        var limit = fps
        repeat(steps) {
            limit = ladder.lastOrNull { it < limit } ?: return limit
        }
        return limit
    }
}

/** A thermal limit can change GPU work even when the FPS cap stays the same. */
internal data class FrameBudget(val effectiveCap: Int?, val thermalLimited: Boolean) {
    fun forDisplay(requested: FrameGeneration) =
        if (thermalLimited && requested == FrameGeneration.Adaptive) FrameGeneration.Off else requested
}

/** Only fresh samples advance hysteresis. Native echoes never replace the user's baseline. */
internal class AdpfCapController(
    initialTargetFps: Int = 60,
) {
    var targetFps: Int = initialTargetFps.coerceIn(AdpfThermalPolicy.MIN_FPS, AdpfThermalPolicy.MAX_FPS)
        private set
    var baseFpsCap: Int? = null
        private set
    private var hasExplicitBaseline: Boolean = false
    private var appliedThermalCap: Int? = null
    var lastBudget: FrameBudget? = null
        private set
    private var hotStreak: Int = 0
    private var coolStreak: Int = 0

    fun configure(fps: Int, baselineFpsCap: Int?) {
        val clampedBaseline = baselineFpsCap?.coerceIn(AdpfThermalPolicy.MIN_FPS, AdpfThermalPolicy.MAX_FPS)
        // Keep a startup cap observed from native across pause/resume and display changes.
        if (clampedBaseline != null || hasExplicitBaseline) baseFpsCap = clampedBaseline
        hasExplicitBaseline = clampedBaseline != null
        targetFps = (baseFpsCap ?: fps).coerceIn(AdpfThermalPolicy.MIN_FPS, AdpfThermalPolicy.MAX_FPS)
    }

    /**
     * Adopt an initial startup native `fpsCap` (such as `LUNET_FPS_LIMIT`) only before ADPF has
     * taken ownership of pushing caps and only when no explicit baseline was configured. Never
     * overwrite `baseFpsCap` with a stale async echo of our own prior thermal cap.
     */
    fun observeNativeCap(observedCap: Int?) {
        if (lastBudget != null || hasExplicitBaseline) return
        val valid = observedCap?.takeIf { it in AdpfThermalPolicy.MIN_FPS..AdpfThermalPolicy.MAX_FPS } ?: return
        baseFpsCap = valid
        targetFps = valid
    }

    fun currentEffectiveFpsCap(): Int? =
        AdpfThermalPolicy.resolveEffectiveFpsCap(baseFpsCap, appliedThermalCap)

    fun workBudgetNs(profile: AdpfProfile, tier: ThermalTier, observedMilliHz: Int): Long =
        AdpfThermalPolicy.workBudgetNs(currentEffectiveFpsCap() ?: targetFps, profile, tier, observedMilliHz)

    /** Null means no update. A budget with no cap restores uncapped rendering. */
    fun onThermalPlan(plan: AdpfHintPlan, freshThermalSample: Boolean): FrameBudget? {
        val desiredThermalCap = if (!freshThermalSample) {
            // A new session may start inside the process-wide headroom polling interval.
            // Enforce critical limits immediately without counting another sample.
            if (plan.thermalTier == ThermalTier.Critical) {
                coolStreak = 0
                AdpfThermalPolicy.resolveEffectiveFpsCap(appliedThermalCap, plan.suggestedFpsCap)
            } else appliedThermalCap
        } else {
            when (plan.thermalTier) {
                ThermalTier.Critical -> {
                    coolStreak = 0
                    hotStreak += 1
                    plan.suggestedFpsCap
                }
                ThermalTier.Hot -> {
                    coolStreak = 0
                    hotStreak += 1
                    // Cached HUD readings do not advance the two-sample threshold.
                    if (hotStreak >= 2 || appliedThermalCap != null) plan.suggestedFpsCap else null
                }
                ThermalTier.Warm, ThermalTier.Normal -> {
                    hotStreak = 0
                    if (appliedThermalCap != null) {
                        coolStreak += 1
                        if (coolStreak >= 3) {
                            coolStreak = 0
                            null
                        } else {
                            appliedThermalCap
                        }
                    } else {
                        coolStreak = 0
                        null
                    }
                }
            }
        }
        appliedThermalCap = desiredThermalCap
        val effective = currentEffectiveFpsCap()
        // Leave a native startup cap intact until the first reading reveals it.
        val previous = lastBudget
        if (previous == null && effective == null) return null
        val limited = appliedThermalCap != null
        if (previous != null && previous.effectiveCap == effective && previous.thermalLimited == limited) return null
        return FrameBudget(effective, limited).also { lastBudget = it }
    }

    fun reset() {
        baseFpsCap = null
        appliedThermalCap = null
        lastBudget = null
        hasExplicitBaseline = false
        hotStreak = 0
        coolStreak = 0
    }
}

/**
 * Pure, host-testable representation of Android 13+ (API 33+) `android.app.GameState` hints.
 *
 * Maps Linux/Windows guest session phases onto Android PowerHAL / MediaTek Dimensity FPSGO+GED /
 * Qualcomm performance hints:
 * - [None]: idle / paused / closed — releases game boost so power savings resume immediately.
 * - [Loading]: startup / Steam / Wine / shader compilation — triggers `GAME_LOADING` CPU/IO boost.
 * - [Gameplay]: active first-frame / gameplay — sustains high Mali/Adreno GPU & CPU OPP clocks.
 */
internal enum class GameStateMode(
    val isLoading: Boolean,
    val frameworkMode: Int,
) {
    None(isLoading = false, frameworkMode = GameState.MODE_NONE),
    Loading(isLoading = true, frameworkMode = GameState.MODE_CONTENT),
    Gameplay(isLoading = false, frameworkMode = GameState.MODE_GAMEPLAY_UNINTERRUPTIBLE),
}

/**
 * Pure, host-testable state machine for Android 13+ `GameManager.setGameState()` transitions.
 *
 * Deduplicates consecutive identical emissions (e.g. async profile reload re-entering `start()`,
 * duplicate `onFirstFramePresented()` calls, or `onPause()` followed by `onStop()` -> `close()`).
 */
internal class GameStateController {
    var current: GameStateMode = GameStateMode.None
        private set

    /**
     * Request a transition to [target]. Returns [target] when a new `GameManager.setGameState()`
     * IPC should be emitted, or `null` when already in [target] (idempotent no-op).
     */
    fun transitionTo(target: GameStateMode): GameStateMode? {
        if (current == target) return null
        current = target
        return target
    }

    /**
     * Session start / re-configuration hook: enters [GameStateMode.Loading] only from
     * [GameStateMode.None] so a mid-session profile reload does not downgrade active
     * [GameStateMode.Gameplay] back to loading.
     */
    fun onSessionStart(): GameStateMode? =
        if (current == GameStateMode.None) transitionTo(GameStateMode.Loading) else null

    /** Explicit loading/reconnecting phase (e.g. retry or surface reconnect takeover). */
    fun onLoading(): GameStateMode? = transitionTo(GameStateMode.Loading)

    /** First guest frame presented / gameplay active -> sustain high GPU/CPU OPP clocks. */
    fun onFirstFramePresented(): GameStateMode? = transitionTo(GameStateMode.Gameplay)

    /** Session paused, errored, or closed -> release boost so power savings resume immediately. */
    fun onPausedOrClosed(): GameStateMode? = transitionTo(GameStateMode.None)
}

/**
 * Lifecycle-managed Android 12+ (API 31+) ADPF `PerformanceHintManager.Session`, Android 13+
 * (API 33+) `GameManager.setGameState()` GPU/CPU boost hints, and `PowerManager` thermal
 * headroom monitor.
 *
 * Works cleanly across both Qualcomm Snapdragon and MediaTek Dimensity EAS/FPSGO+GED schedulers
 * without root. Silently degrades to a no-op on API < 31 / < 33 or ROMs where platform services
 * are absent or reject hints.
 */
internal class AdpfPerformanceSession(
    private val context: Context,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private var started: Boolean = false
    private var hintSession: PerformanceHintManager.Session? = null
    private var boundTids: IntArray = intArrayOf()
    private var extraWorkerTids: IntArray = intArrayOf()
    private var activeProfile: AdpfProfile = AdpfProfile.Balanced
    private var activeScreen: SessionScreen? = null
    private val capController = AdpfCapController(DEFAULT_TARGET_FPS)
    private val gameStateController = GameStateController()
    private var lastTargetNs: Long = 0L
    private var observedMilliHz = 0
    private var listeningForStatus = false
    private val statusListener = PowerManager.OnThermalStatusChangedListener { status ->
        if (started && status != lastThermalStatus) {
            cachedPowerManagerStatus = status
            // Status events are independent of the rate-limited predictive headroom samples.
            updateTargetIfChanged(evaluateBudget(reevaluatePolicy = true))
        }
    }
    val currentGameState: GameStateMode
        get() = gameStateController.current
    var onFrameBudgetChanged: ((FrameBudget) -> Unit)? = null
    val frameBudget: FrameBudget? get() = capController.lastBudget
    var lastPlan: AdpfHintPlan? = null
        private set
    @Volatile var lastThermalStatus: Int? = null
        private set
    @Volatile var lastThermalHeadroom: Float? = null
        private set

    /**
     * Background thermal watchdog so ADPF thermal governance stays active even when the user
     * turns off the HUD (`HudMode.Off`, where `PerfSampler` is paused).
     */
    private val thermalWatchdog = object : Runnable {
        override fun run() {
            if (!started) return
            updateTargetIfChanged(evaluateBudget(reevaluatePolicy = false))
            scheduleThermalPoll()
        }
    }

    private fun scheduleThermalPoll() {
        val elapsed = (SystemClock.elapsedRealtime() - lastPowerManagerPollMs).coerceAtLeast(0)
        mainHandler.removeCallbacks(thermalWatchdog)
        mainHandler.postDelayed(thermalWatchdog, (AdpfThermalPolicy.THERMAL_POLL_INTERVAL_MS - elapsed).coerceAtLeast(1L))
    }

    fun start(
        fps: Int = DEFAULT_TARGET_FPS,
        profile: AdpfProfile = AdpfProfile.Balanced,
        baselineFpsCap: Int? = null,
        screen: SessionScreen? = null,
    ) {
        started = true
        applyGameState(gameStateController.onSessionStart())
        activeProfile = profile
        activeScreen = screen
        if (!listeningForStatus) {
            val power = context.getSystemService(PowerManager::class.java)
            if (power != null) runCatching {
                power.addThermalStatusListener(context.mainExecutor, statusListener)
                listeningForStatus = true
            }.onFailure { Log.w(TAG, "Thermal status listener unavailable", it) }
        }
        capController.configure(fps = fps, baselineFpsCap = baselineFpsCap)
        val budget = evaluateBudget(reevaluatePolicy = true)
        scheduleThermalPoll()
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return
        val desiredTids = buildMergedTids(extraWorkerTids)
        if (hintSession != null) {
            updateTargetIfChanged(budget)
            if (!boundTids.contentEquals(desiredTids)) {
                rebindHintThreads(desiredTids, budget)
            }
            return
        }
        createHintSession(desiredTids, budget)
    }

    fun updateDisplayRate(milliHz: Int) {
        if (observedMilliHz == milliHz) return
        observedMilliHz = milliHz
        if (started) updateTargetIfChanged(evaluateBudget(reevaluatePolicy = false))
    }

    /**
     * Bind the live native compositor & present thread TIDs into the ADPF hint session so
     * Snapdragon & Dimensity EAS schedulers boost the actual hot render threads, not only UI.
     */
    fun updateWorkerThreads(tids: IntArray) {
        val clean = tids.filter { it > 0 }.distinct().sorted().toIntArray()
        if (extraWorkerTids.contentEquals(clean)) return
        extraWorkerTids = clean
        if (!started || Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return
        val merged = buildMergedTids(clean)
        if (boundTids.contentEquals(merged)) return
        val targetNs = lastTargetNs.takeIf { it > 0L }
            ?: lastPlan?.targetWorkDurationNs
            ?: (1_000_000_000L / capController.targetFps.coerceIn(AdpfThermalPolicy.MIN_FPS, AdpfThermalPolicy.MAX_FPS))
        rebindHintThreads(merged, targetNs)
    }

    /** Feed a periodic `PerfSampler.Reading` to report measured work duration and check thermals. */
    fun onPerfReading(reading: PerfSampler.Reading) {
        if (!started) return
        val observedCap = reading.number("fpsCap")?.toInt()
        val previousFps = capController.targetFps
        capController.observeNativeCap(observedCap)
        updateTargetIfChanged(evaluateBudget(reevaluatePolicy = previousFps != capController.targetFps))
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || currentGameState != GameStateMode.Gameplay) return
        val session = hintSession ?: return
        // Frame spacing includes intentional pacing and idle time. The native submit timer
        // measures work on the bound presentation path, even with generated frames.
        val actualNs = measuredSubmitNs(reading.statusLine, reading.number("fps")) ?: return
        runCatching {
            session.reportActualWorkDuration(actualNs)
        }.onFailure {
            Log.w(TAG, "ADPF reportActualWorkDuration failed: ${it.message}")
        }
    }

    /** Signal session loading / reconnecting (`GameState(true, MODE_CONTENT)` on API 33+). */
    fun onLoadingStarted() {
        if (!started) return
        applyGameState(gameStateController.onLoading())
    }

    /** Signal first guest frame / active gameplay (`GameState(false, MODE_GAMEPLAY_UNINTERRUPTIBLE)` on API 33+). */
    fun onFirstFramePresented() {
        if (!started) return
        applyGameState(gameStateController.onFirstFramePresented())
    }

    /** Signal session pause / idle (`GameState(false, MODE_NONE)` on API 33+) so power savings resume. */
    fun onPause() {
        applyGameState(gameStateController.onPausedOrClosed())
    }

    fun pause() {
        started = false
        mainHandler.removeCallbacks(thermalWatchdog)
        if (listeningForStatus) {
            listeningForStatus = false
            runCatching { context.getSystemService(PowerManager::class.java)?.removeThermalStatusListener(statusListener) }
                .onFailure { Log.w(TAG, "Cannot unregister thermal status listener", it) }
        }
        applyGameState(gameStateController.onPausedOrClosed())
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            runCatching { hintSession?.close() }
        }
        hintSession = null
        boundTids = intArrayOf()
        extraWorkerTids = intArrayOf()
        lastTargetNs = 0L
        observedMilliHz = 0
    }

    fun close() {
        pause()
        capController.reset()
        lastPlan = null
        lastThermalStatus = null
        lastThermalHeadroom = null
    }

    private fun applyGameState(mode: GameStateMode?) {
        if (mode == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        runCatching {
            val manager = context.getSystemService(GameManager::class.java) ?: return
            manager.setGameState(GameState(mode.isLoading, mode.frameworkMode))
            Log.i(
                TAG,
                "GameManager.setGameState mode=${mode.name} isLoading=${mode.isLoading} frameworkMode=${mode.frameworkMode}",
            )
        }.onFailure {
            Log.w(TAG, "GameManager.setGameState(${mode.name}) failed: ${it.message}")
        }
    }

    private fun buildMergedTids(workers: IntArray): IntArray =
        (listOf(Process.myTid()) + workers.filter { it > 0 }).distinct().sorted().toIntArray()

    private fun createHintSession(tids: IntArray, targetNs: Long) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || tids.isEmpty()) return
        runCatching {
            val manager = context.getSystemService(PerformanceHintManager::class.java) ?: return
            hintSession = manager.createHintSession(tids, targetNs)
            if (hintSession != null) {
                boundTids = tids
                lastTargetNs = targetNs
            }
            Log.i(TAG, "ADPF hint session started fps=${capController.targetFps} profile=${activeProfile.id} tids=${tids.contentToString()} targetNs=$targetNs created=${hintSession != null}")
        }.onFailure {
            Log.w(TAG, "ADPF hint session unavailable: ${it.message}")
            hintSession = null
            boundTids = intArrayOf()
        }
    }

    private fun rebindHintThreads(tids: IntArray, targetNs: Long) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || tids.isEmpty()) return
        val existing = hintSession
        if (existing != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val updated = runCatching {
                existing.setThreads(tids)
                boundTids = tids
                Log.i(TAG, "ADPF setThreads updated tids=${tids.contentToString()}")
                true
            }.getOrDefault(false)
            if (updated) return
        }
        runCatching { existing?.close() }
        hintSession = null
        boundTids = intArrayOf()
        createHintSession(tids, targetNs)
    }

    private fun evaluateBudget(reevaluatePolicy: Boolean): Long {
        val (plan, polled) = evaluateNow(reevaluatePolicy)
        val emission = capController.onThermalPlan(plan, polled)
        val targetNs = capController.workBudgetNs(activeProfile, plan.thermalTier, observedMilliHz)
        if (plan.targetWorkDurationNs != targetNs) lastPlan = plan.copy(targetWorkDurationNs = targetNs)
        if (emission != null) onFrameBudgetChanged?.invoke(emission)
        return targetNs
    }

    private fun updateTargetIfChanged(targetNs: Long) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return
        if (targetNs == lastTargetNs) return
        val session = hintSession ?: return
        runCatching {
            session.updateTargetWorkDuration(targetNs)
            lastTargetNs = targetNs
        }.onFailure {
            Log.w(TAG, "ADPF updateTargetWorkDuration failed: ${it.message}")
        }
    }

    private fun evaluateNow(reevaluatePolicy: Boolean): Pair<AdpfHintPlan, Boolean> {
        val now = SystemClock.elapsedRealtime()
        val existing = lastPlan
        val canPollPowerManager = AdpfThermalPolicy.shouldPollThermalHeadroom(now, lastPowerManagerPollMs)
        if (!canPollPowerManager && !reevaluatePolicy && existing != null) {
            return existing to false
        }
        val polled: Boolean
        val status: Int
        val headroom: Float
        val batteryTempC: Float
        if (canPollPowerManager) {
            lastPowerManagerPollMs = now
            val signals = readThermalSignals()
            status = signals.first
            headroom = signals.second
            batteryTempC = readBatteryTempC()
            cachedPowerManagerStatus = status
            cachedPowerManagerHeadroom = headroom
            cachedBatteryTempC = batteryTempC
            polled = true
        } else {
            status = cachedPowerManagerStatus
            headroom = cachedPowerManagerHeadroom
            batteryTempC = cachedBatteryTempC
            polled = false
        }
        lastThermalStatus = status
        lastThermalHeadroom = headroom.takeIf { it.isFinite() && it >= 0f }
        val plan = AdpfThermalPolicy.evaluate(
            capController.targetFps,
            activeProfile,
            status,
            headroom,
            screen = activeScreen,
            batteryTempC = batteryTempC,
        )
        if (existing?.thermalTier != plan.thermalTier) {
            Log.i(TAG, "ADPF thermal tier=${plan.thermalTier} status=$status headroom=$headroom battC=$batteryTempC suggestedCap=${plan.suggestedFpsCap}")
        }
        lastPlan = plan
        return plan to polled
    }

    private fun readBatteryTempC(): Float = runCatching {
        val intent = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val tenths = intent?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, Int.MIN_VALUE) ?: Int.MIN_VALUE
        if (tenths in 100..850) tenths / 10f else Float.NaN
    }.getOrDefault(Float.NaN)

    private fun readThermalSignals(): Pair<Int, Float> {
        val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager
            ?: return PowerManager.THERMAL_STATUS_NONE to Float.NaN
        val status = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            runCatching { pm.currentThermalStatus }.getOrDefault(PowerManager.THERMAL_STATUS_NONE)
        } else {
            PowerManager.THERMAL_STATUS_NONE
        }
        val headroom = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            runCatching { pm.getThermalHeadroom(HEADROOM_FORECAST_SECONDS) }.getOrDefault(Float.NaN)
        } else {
            Float.NaN
        }
        return status to headroom
    }

    private companion object {
        const val TAG = "LunetAdpf"
        const val DEFAULT_TARGET_FPS = 60
        const val HEADROOM_FORECAST_SECONDS = 10
        /** Process-wide `getThermalHeadroom` rate-limit timestamp & last sample (Android enforces 10 s per process). */
        @Volatile var lastPowerManagerPollMs: Long = 0L
        @Volatile var cachedPowerManagerStatus: Int = PowerManager.THERMAL_STATUS_NONE
        @Volatile var cachedPowerManagerHeadroom: Float = Float.NaN
        @Volatile var cachedBatteryTempC: Float = Float.NaN
    }
}
