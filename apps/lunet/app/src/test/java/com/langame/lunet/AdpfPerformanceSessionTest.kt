package com.langame.lunet

import android.app.GameState
import android.os.PowerManager
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AdpfPerformanceSessionTest {
    private fun screen(hz: Float): SessionScreen {
        val mode = SessionMode(1, 2400, 1080, hz)
        return SessionScreen(0, mode, listOf(mode), hz, null)
    }

    @Test
    fun adpfPolicyBalancesPerformanceAndThermalStepDown() {
        val normalPerf = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Performance,
            thermalStatus = PowerManager.THERMAL_STATUS_NONE,
            headroom = 0.45f,
        )
        assertEquals(ThermalTier.Normal, normalPerf.thermalTier)
        assertNull(normalPerf.suggestedFpsCap)
        assertTrue(normalPerf.targetWorkDurationNs in 12_500_000L..13_500_000L)

        val balanced = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_NONE,
            headroom = Float.NaN,
        )
        assertEquals(ThermalTier.Normal, balanced.thermalTier)
        assertTrue(balanced.targetWorkDurationNs > normalPerf.targetWorkDurationNs)

        val hot = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 0.92f,
        )
        assertEquals(ThermalTier.Hot, hot.thermalTier)
        assertEquals(45, hot.suggestedFpsCap)

        val critical = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_CRITICAL,
            headroom = 0.99f,
        )
        assertEquals(ThermalTier.Critical, critical.thermalTier)
        assertEquals(40, critical.suggestedFpsCap)

        // Normal Dimensity/HyperOS burst headroom (~0.91 with THERMAL_STATUS_NONE) stays Warm
        // without prematurely capping SteamOS UI down to 45 FPS.
        val dimensityWarmBurst = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_NONE,
            headroom = 0.91f,
        )
        assertEquals(ThermalTier.Warm, dimensityWarmBurst.thermalTier)
        assertNull(dimensityWarmBurst.suggestedFpsCap)
    }

    @Test
    fun frameCopyHudIncludesUnknownInTheDenominatorAndSeparatesSynthesizedFrames() {
        assertEquals(
            "提交原帧 10  直写 4 (40%)  GPU 拷贝 3  CPU 拷贝 1  未知 2  合成 12\n" +
                "最近回退或未知原因  颜色格式不匹配  上次直呈连接  生产端已断开",
            PerfOverlay.formatFrameCopies(10, 4, 3, 1, 2, 12, "format_mismatch", "eof"),
        )
        assertEquals("提交原帧 0  直写 0 (—)  GPU 拷贝 0  CPU 拷贝 0  未知 0",
            PerfOverlay.formatFrameCopies(0, 0, 0, 0, 0, 0, null, null))
    }

    @Test
    fun perfOverlayFormatShowsDualSocGpuClockTempAndLow1() {
        assertEquals(
            "FPS 60/60  1%低 52  dmabuf 100%  应用CPU 38%  GPU 78% 850MHz  温度 64℃",
            PerfOverlay.formatValues(
                fps = 59.8,
                fpsCap = 60,
                low1Fps = 52.4,
                dmabufRatio = 1.0,
                cpuPercent = 38.0,
                gpuPercent = 78.0,
                gpuClockMhz = 850,
                socTempC = 64.2,
            ),
        )

        assertEquals(
            "FPS 45  1%低 —  dmabuf —  应用CPU 20%  GPU —  温度 电池39℃",
            PerfOverlay.formatValues(fps = 45.0, cpuPercent = 20.0, batteryTempC = 38.6),
        )

        assertEquals(
            "FPS 60  1%低 55  dmabuf —  应用CPU 12%  GPU —  温度 电池40℃ HR86%",
            PerfOverlay.formatValues(
                fps = 60.0,
                low1Fps = 55.0,
                cpuPercent = 12.0,
                batteryTempC = 40.2,
                thermalHeadroom = 0.86,
            ),
        )

        assertEquals(
            "FPS —  1%低 —  dmabuf —  应用CPU —  GPU —  温度 —",
            PerfOverlay.formatValues(),
        )

        assertEquals(
            "FPS 52/60 [FG 2x 原生26]  1%低 46  dmabuf 100%  应用CPU 40%  GPU —  温度 电池38℃",
            PerfOverlay.formatValues(
                fps = 52.0,
                fpsCap = 30,
                low1Fps = 46.0,
                dmabufRatio = 1.0,
                cpuPercent = 40.0,
                batteryTempC = 37.8,
                frameGenMultiplier = 2,
                frameGenBaseFps = 26.0,
            ),
        )
    }

    @Test
    fun sessionHudCompactAppendsLow1AndTempOnlyWhenPresent() {
        val base = HudReading(fps = 60.0, presentSubmitMs = 4.0, batteryPercent = 82)
        assertEquals("60 帧 · 显示提交 4 ms · 电量 82%", SessionHudFormat.compact(base))

        val enriched = base.copy(low1Fps = 54.0, socTempC = 61.4)
        assertEquals("60 帧 · 1%低 54 · 显示提交 4 ms · 61℃ · 电量 82%", SessionHudFormat.compact(enriched))
    }

    @Test
    fun effectiveCapCombinesSteamHomeBaselineAndThermalStepDown() {
        // SteamOS Home locks steady 60 FPS when cool/warm, steps down to 45/40 when hot/critical,
        // and recovers cleanly back to 60 (never uncapped).
        assertEquals(60, AdpfThermalPolicy.resolveEffectiveFpsCap(baselineCap = 60, thermalCap = null))
        assertEquals(45, AdpfThermalPolicy.resolveEffectiveFpsCap(baselineCap = 60, thermalCap = 45))
        assertEquals(40, AdpfThermalPolicy.resolveEffectiveFpsCap(baselineCap = 60, thermalCap = 40))
        // Uncapped game respects thermal cap only when hot.
        assertNull(AdpfThermalPolicy.resolveEffectiveFpsCap(baselineCap = null, thermalCap = null))
        assertEquals(45, AdpfThermalPolicy.resolveEffectiveFpsCap(baselineCap = null, thermalCap = 45))
    }

    @Test
    fun preferredDisplayRefreshSyncsPanelToTargetAndProfile() {
        // K50 Pro 120 Hz panel: SteamOS Home Balanced 60 FPS requests seamless 60 Hz (1:1 cadence).
        assertEquals(60f, AdpfThermalPolicy.preferredDisplayRefreshHz(60, AdpfProfile.Balanced, 120f), 0.01f)
        // Thermal 40 FPS on a 120 Hz panel switches back to 120 Hz (exact 3:1 divisor = 25.0 ms flat).
        assertEquals(120f, AdpfThermalPolicy.preferredDisplayRefreshHz(40, AdpfProfile.Balanced, 120f), 0.01f)
        // 30 FPS stays at 60 Hz (exact 2:1 divisor, lower AMOLED power).
        assertEquals(60f, AdpfThermalPolicy.preferredDisplayRefreshHz(30, AdpfProfile.Balanced, 120f), 0.01f)
        // 45 FPS on a 90 Hz panel uses exact 2:1 90 Hz scanout.
        assertEquals(90f, AdpfThermalPolicy.preferredDisplayRefreshHz(45, AdpfProfile.Balanced, 90f), 0.01f)
        // Performance mode targeting 120 FPS unlocks full 120 Hz ceiling.
        assertEquals(120f, AdpfThermalPolicy.preferredDisplayRefreshHz(120, AdpfProfile.Performance, 120f), 0.01f)
        // Balanced SteamOS Big Picture targeting 120 FPS on a 120 Hz panel keeps native 120 Hz scanout.
        assertEquals(120f, AdpfThermalPolicy.preferredDisplayRefreshHz(120, AdpfProfile.Balanced, 120f), 0.01f)
        // Ultra-high-refresh 185 Hz panel (e.g. K100 Pro Max) keeps native 185 Hz scanout when targeted.
        assertEquals(185f, AdpfThermalPolicy.preferredDisplayRefreshHz(185, AdpfProfile.Balanced, 185f), 0.01f)
        // Never requests above panel max refresh rate.
        assertEquals(60f, AdpfThermalPolicy.preferredDisplayRefreshHz(120, AdpfProfile.Performance, 60f), 0.01f)
    }

    @Test
    fun panelAwareThermalStepDownPicksExactVsyncDivisors() {
        // 120 Hz panel (K50 Pro / flagships): 60 -> 40 -> 30 (never 45, avoiding 60 Hz beat judder).
        val hot120 = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 1.0f,
            screen = screen(120f),
        )
        assertEquals(40, hot120.suggestedFpsCap)
        val crit120 = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_CRITICAL,
            headroom = 1.08f,
            screen = screen(120f),
        )
        assertEquals(30, crit120.suggestedFpsCap)

        // 90 Hz panel: 90 -> 45 -> 30.
        val hot90 = AdpfThermalPolicy.evaluate(
            targetFps = 90,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 1.0f,
            screen = screen(90f),
        )
        assertEquals(45, hot90.suggestedFpsCap)

        // 60 Hz panel: 60 -> 30.
        val hot60 = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 1.0f,
            screen = screen(60f),
        )
        assertEquals(30, hot60.suggestedFpsCap)
    }

    @Test
    fun oemChargingSevereFalsePositiveWithCoolHeadroomDoesNotThrottle() {
        // Observed live on Redmi K50 Pro (HyperOS) at 34-37 C while USB-charging:
        // currentThermalStatus == SEVERE (3), getThermalHeadroom(10) == 0.676..0.86.
        // Must stay Warm without falsely capping SteamOS Home or games to 40 FPS.
        val coolCharging = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 0.676f,
            screen = screen(120f),
        )
        assertEquals(ThermalTier.Warm, coolCharging.thermalTier)
        assertNull(coolCharging.suggestedFpsCap)

        val warmCharging = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 0.86f,
            screen = screen(120f),
        )
        assertEquals(ThermalTier.Warm, warmCharging.thermalTier)
        assertNull(warmCharging.suggestedFpsCap)

        // When headroom is unavailable (NaN), SEVERE still throttles safely.
        val statusOnly = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = Float.NaN,
            screen = screen(120f),
        )
        assertEquals(ThermalTier.Hot, statusOnly.thermalTier)
        assertEquals(40, statusOnly.suggestedFpsCap)

        // EMERGENCY always triggers Critical regardless of headroom.
        val emergency = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Performance,
            thermalStatus = PowerManager.THERMAL_STATUS_EMERGENCY,
            headroom = 0.50f,
            screen = screen(120f),
        )
        assertEquals(ThermalTier.Critical, emergency.thermalTier)
        assertEquals(30, emergency.suggestedFpsCap)

        // Battery default FPS picks exact VSync divisors per panel class.
        assertEquals(40, screen(120f).batteryFps)
        assertEquals(45, screen(90f).batteryFps)
        assertEquals(30, screen(60f).batteryFps)
    }

    @Test
    fun capControllerIgnoresCachedPollsAndNeverLatchesStaleThermalCap() {
        val ctrl = AdpfCapController(initialTargetFps = 60)
        ctrl.configure(fps = 60, baselineFpsCap = 60)

        val warm = AdpfThermalPolicy.evaluate(60, AdpfProfile.Balanced, PowerManager.THERMAL_STATUS_NONE, 0.70f, screen(120f))
        val hot = AdpfThermalPolicy.evaluate(60, AdpfProfile.Balanced, PowerManager.THERMAL_STATUS_SEVERE, 0.99f, screen(120f))

        // Initial baseline emits 60.
        assertEquals(FrameBudget(60, thermalLimited = false), ctrl.onThermalPlan(warm, freshThermalSample = true))

        // First fresh Hot poll does not cap yet; repeated cached HUD samples must NOT advance hotStreak.
        assertNull(ctrl.onThermalPlan(hot, freshThermalSample = true))
        repeat(10) {
            assertNull(ctrl.onThermalPlan(hot, freshThermalSample = false))
        }
        assertEquals(60, ctrl.currentEffectiveFpsCap())

        // Second fresh Hot poll (20 s sustained) steps down to 40 FPS.
        assertEquals(FrameBudget(40, thermalLimited = true), ctrl.onThermalPlan(hot, freshThermalSample = true))
        assertEquals(40, ctrl.currentEffectiveFpsCap())

        // Cooling requires 3 fresh Warm/Normal polls; cached samples must NOT accelerate recovery either.
        assertNull(ctrl.onThermalPlan(warm, freshThermalSample = true))
        repeat(5) { assertNull(ctrl.onThermalPlan(warm, freshThermalSample = false)) }
        assertNull(ctrl.onThermalPlan(warm, freshThermalSample = true))
        assertEquals(FrameBudget(60, thermalLimited = false), ctrl.onThermalPlan(warm, freshThermalSample = true))
        assertEquals(60, ctrl.currentEffectiveFpsCap())

        // Crucial regression check: stale async native `fpsCap = 40` echoed right after recovery
        // must NEVER overwrite baseFpsCap or lock the session at 40 FPS.
        ctrl.observeNativeCap(40)
        assertNull(ctrl.onThermalPlan(warm, freshThermalSample = false))
        assertEquals(60, ctrl.baseFpsCap)
        assertEquals(60, ctrl.targetFps)
        assertEquals(60, ctrl.currentEffectiveFpsCap())
    }

    @Test
    fun capControllerStillAdoptsStartupEnvCapWhenNoExplicitBaseline() {
        val ctrl = AdpfCapController(initialTargetFps = 60)
        ctrl.configure(fps = 60, baselineFpsCap = null)
        val normal = AdpfThermalPolicy.evaluate(60, AdpfProfile.Balanced, PowerManager.THERMAL_STATUS_NONE, 0.50f, screen(120f))

        // Before any emission, no baseline is pushed so startup LUNET_FPS_LIMIT stays intact.
        assertNull(ctrl.onThermalPlan(normal, freshThermalSample = true))
        ctrl.observeNativeCap(45)
        assertEquals(45, ctrl.baseFpsCap)
        assertEquals(45, ctrl.targetFps)
        assertEquals(FrameBudget(45, thermalLimited = false), ctrl.onThermalPlan(normal, freshThermalSample = false))
    }

    @Test
    fun gameBaselineFpsMatchesProfileAndDisplayRefresh() {
        // 120 Hz panel (K50 Pro / flagships): Balanced locks 60, Performance locks 120, Battery locks 40.
        assertEquals(60, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Balanced, screen(120f)))
        assertEquals(120, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Performance, screen(120f)))
        assertEquals(40, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Battery, screen(120f)))

        // 90 Hz and 60 Hz panels clamp cleanly.
        assertEquals(90, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Performance, screen(90f)))
        assertEquals(45, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Battery, screen(90f)))
        assertEquals(60, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Performance, screen(60f)))
        assertEquals(30, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Battery, screen(60f)))

        // Explicit per-game fpsLimit overrides the profile baseline; out-of-range values fall back.
        assertEquals(45, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Balanced, screen(120f), explicitFpsCap = 45))
        assertEquals(60, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Balanced, screen(120f), explicitFpsCap = 0))
    }

    @Test
    fun thermalHeadroomPollEnforcesTenSecondRateLimit() {
        assertTrue(AdpfThermalPolicy.shouldPollThermalHeadroom(nowMs = 1_000L, lastPollMs = 0L))
        assertTrue(!AdpfThermalPolicy.shouldPollThermalHeadroom(nowMs = 1_137L, lastPollMs = 1_000L))
        assertTrue(!AdpfThermalPolicy.shouldPollThermalHeadroom(nowMs = 10_999L, lastPollMs = 1_000L))
        assertTrue(AdpfThermalPolicy.shouldPollThermalHeadroom(nowMs = 11_000L, lastPollMs = 1_000L))
    }

    @Test
    fun batteryTemperatureFloorCatchesSustainedHeatWhenHeadroomLags() {
        // Cool USB charging (35.5 C) with OEM SEVERE false-positive still avoids throttling.
        val coolUsb = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 0.72f,
            screen = screen(120f),
            batteryTempC = 35.5f,
        )
        assertEquals(ThermalTier.Warm, coolUsb.thermalTier)
        assertNull(coolUsb.suggestedFpsCap)

        // Real K50 Pro hot battery (42.2 C, skin ~47 C) while headroom lags at 0.913 triggers Hot -> 40 FPS.
        val hotBattery = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 0.913f,
            screen = screen(120f),
            batteryTempC = 42.2f,
        )
        assertEquals(ThermalTier.Hot, hotBattery.thermalTier)
        assertEquals(40, hotBattery.suggestedFpsCap)

        // Critical battery heat (45.0 C Balanced) triggers Critical -> 30 FPS.
        val critBattery = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 0.913f,
            screen = screen(120f),
            batteryTempC = 45.0f,
        )
        assertEquals(ThermalTier.Critical, critBattery.thermalTier)
        assertEquals(30, critBattery.suggestedFpsCap)

        // Observed live on K50 Pro (Dimensity 9000 / HyperOS) during R.E.P.O. while USB-charging:
        // status=SEVERE (3), headroom=1.054, battC=38.7 C (< warmC=39.0 C). Must stay Warm without
        // slamming an instant 30 FPS cap.
        val dimensityFalseCritical = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 1.054f,
            screen = screen(120f),
            batteryTempC = 38.7f,
        )
        assertEquals(ThermalTier.Warm, dimensityFalseCritical.thermalTier)
        assertNull(dimensityFalseCritical.suggestedFpsCap)

        // Warm battery (40.0 C < hotC=41.5 C) with transient headroom spike (1.06) clamps to Hot
        // (subject to 20 s hysteresis + gentle 40 FPS step) instead of instant Critical 30 FPS.
        val warmHeadroomSpike = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_SEVERE,
            headroom = 1.06f,
            screen = screen(120f),
            batteryTempC = 40.0f,
        )
        assertEquals(ThermalTier.Hot, warmHeadroomSpike.thermalTier)
        assertEquals(40, warmHeadroomSpike.suggestedFpsCap)

        // Real THERMAL_STATUS_CRITICAL still overrides cool battery for hard thermal safety.
        val realCriticalStatus = AdpfThermalPolicy.evaluate(
            targetFps = 60,
            profile = AdpfProfile.Balanced,
            thermalStatus = PowerManager.THERMAL_STATUS_CRITICAL,
            headroom = 1.054f,
            screen = screen(120f),
            batteryTempC = 38.7f,
        )
        assertEquals(ThermalTier.Critical, realCriticalStatus.thermalTier)
        assertEquals(30, realCriticalStatus.suggestedFpsCap)
    }

    @Test
    fun gameStateModeMapsLifecyclePhasesToAndroidGameStateFlags() {
        assertTrue(GameStateMode.Loading.isLoading)
        assertEquals(GameState.MODE_CONTENT, GameStateMode.Loading.frameworkMode)

        assertFalse(GameStateMode.Gameplay.isLoading)
        assertEquals(GameState.MODE_GAMEPLAY_UNINTERRUPTIBLE, GameStateMode.Gameplay.frameworkMode)

        assertFalse(GameStateMode.None.isLoading)
        assertEquals(GameState.MODE_NONE, GameStateMode.None.frameworkMode)
    }

    @Test
    fun gameStateControllerTransitionsLoadingGameplayNoneIdempotently() {
        val controller = GameStateController()
        assertEquals(GameStateMode.None, controller.current)

        // Closing/pausing while already None is a no-op.
        assertNull(controller.onPausedOrClosed())
        assertEquals(GameStateMode.None, controller.current)

        // Session start enters Loading once; duplicate start / loading calls are idempotent.
        assertEquals(GameStateMode.Loading, controller.onSessionStart())
        assertEquals(GameStateMode.Loading, controller.current)
        assertNull(controller.onSessionStart())
        assertNull(controller.onLoading())
        assertNull(controller.transitionTo(GameStateMode.Loading))
        assertEquals(GameStateMode.Loading, controller.current)

        // First guest frame transitions Loading -> Gameplay; duplicate first-frame is idempotent.
        assertEquals(GameStateMode.Gameplay, controller.onFirstFramePresented())
        assertEquals(GameStateMode.Gameplay, controller.current)
        assertNull(controller.onFirstFramePresented())
        assertNull(controller.transitionTo(GameStateMode.Gameplay))

        // Mid-session profile reload calling onSessionStart() must NOT downgrade Gameplay to Loading.
        assertNull(controller.onSessionStart())
        assertEquals(GameStateMode.Gameplay, controller.current)

        // Pause transitions Gameplay -> None; subsequent close/pause is idempotent.
        assertEquals(GameStateMode.None, controller.onPausedOrClosed())
        assertEquals(GameStateMode.None, controller.current)
        assertNull(controller.onPausedOrClosed())

        // Resume directly into Gameplay (e.g. brief pause without Surface teardown) emits Gameplay.
        assertEquals(GameStateMode.Gameplay, controller.onFirstFramePresented())
        assertEquals(GameStateMode.Gameplay, controller.current)

        // Explicit reconnect / retry transitions Gameplay -> Loading, then back to None on stop.
        assertEquals(GameStateMode.Loading, controller.onLoading())
        assertEquals(GameStateMode.Loading, controller.current)
        assertEquals(GameStateMode.None, controller.onPausedOrClosed())
        assertEquals(GameStateMode.None, controller.current)

        // Fresh session restart from None re-enters Loading.
        assertEquals(GameStateMode.Loading, controller.onSessionStart())
        assertEquals(GameStateMode.Loading, controller.current)
    }
}
