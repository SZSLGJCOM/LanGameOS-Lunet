package com.langame.lunet

import android.os.PowerManager
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AdpfSessionRefreshTest {
    private val phone = listOf(60f, 120f)
    private val handheld = listOf(60f, 90f, 120f, 144f, 165f, 185f)

    private fun screen(
        rates: List<Float> = handheld,
        active: Int = 0,
        peak: Float? = null,
        reported: Float = rates[active],
        display: Int = 0,
    ): SessionScreen {
        val modes = rates.mapIndexed { i, hz -> SessionMode(i + 1, 2400, 1080, hz) }
        return SessionScreen(display, modes[active], modes, reported, peak)
    }

    private fun SessionScreen.request(fps: Int, generation: FrameGeneration = FrameGeneration.Off) =
        vote(fps, AdpfProfile.Balanced, generation)

    @Test
    fun automaticBatteryAndThermalCapsUseAnAvailableCadenceButKeepManualLimits() {
        for ((rates, expected) in listOf(
            listOf(60f, 144f) to 36, listOf(60f, 165f) to 33, listOf(60f, 185f) to 37,
            listOf(60f, 240f) to 40, listOf(60f, 119.88f, 144f) to 40,
        )) {
            val panel = screen(rates)
            val cap = AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Battery, panel)
            val hot = AdpfThermalPolicy.evaluate(
                60, AdpfProfile.Balanced, PowerManager.THERMAL_STATUS_SEVERE, 1f, panel,
            )
            assertEquals(expected, cap)
            assertEquals(cap, hot.suggestedFpsCap)
            assertTrue(panel.request(cap).mode != null)
            assertEquals(40, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Battery, panel, 40))
        }
        val limited = screen(listOf(60f, 120f, 144f), peak = 60f)
        assertEquals(30, limited.batteryFps)
    }

    @Test
    fun usesAnActualMultipleAcrossBothModeListsWithoutChangingSourceFps() {
        for (rates in listOf(phone, handheld)) {
            for (active in rates.indices) {
                val screen = screen(rates, active)
                for ((fps, hz) in listOf(30 to 60f, 40 to 120f, 45 to 90f, 60 to 60f)) {
                    val request = screen.request(fps)
                    assertEquals(hz.takeIf { it in rates }, request.mode?.hz)
                    assertEquals(fps.toFloat(), request.surfaceFps, 0f)
                }
            }
        }
        assertEquals(144f, screen().vote(72, AdpfProfile.Performance, FrameGeneration.Off).mode!!.hz, 0f)
        assertEquals(165f, screen().request(55).mode!!.hz, 0f)
        assertEquals(185f, screen().request(185).mode!!.hz, 0f)
    }

    @Test
    fun displayCeilingFollowsAvailableModesAndTheCurrentOsLimit() {
        val rates = listOf(60f, 120f, 185f)
        assertEquals(120f, screen(rates, active = 1, peak = 120f).maxHz, 0f)
        assertEquals(185f, screen(rates, active = 2, peak = 185f).maxHz, 0f)
        for (unset in listOf(0f, null)) {
            assertEquals(185f, screen(rates, active = 1, peak = unset).maxHz, 0f)
        }
        assertEquals(60f, screen(listOf(60f), peak = 120f).maxHz, 0f)
        assertEquals(120f, screen(listOf(60f, 120f), peak = 120f).maxHz, 0f)
    }

    @Test
    fun deviceModeRoundingDoesNotExcludeTheOsLimitOrRaiseIt() {
        // Both HyperOS displays report 120.00001 for a 120 Hz ceiling.
        val k50 = screen(listOf(60f, 120.00001f), active = 1, peak = 120f)
        val snapdragon = screen(listOf(120.00001f, 185.00002f, 165f, 144.00002f, 90f, 60.000004f), peak = 120f)
        for (panel in listOf(k50, snapdragon)) {
            assertEquals(120_000, panel.observedMilliHz)
            assertEquals(120f, panel.maxHz, 0f)
            assertEquals(120.00001f, panel.request(40).mode!!.hz, 0f)
            assertNull(panel.request(72).mode)
        }
        assertEquals(1, screen(listOf(60.000004f, 90f), peak = 60f).request(60).mode?.id)
        assertNull(screen(listOf(60f, 120.01f), peak = 120f).request(40).mode)
        assertNull(screen(listOf(60f, 120f), peak = 119.88f).request(40).mode)
    }

    @Test
    fun honorsOsCeilingPhysicalResolutionAndFractionalRates() {
        val screen = screen(peak = 100f)
        assertEquals(90f, screen.maxHz, 0f)
        assertNull(screen.request(40).mode)
        assertEquals(90f, screen.request(45).mode!!.hz, 0f)
        val first = SessionMode(3, 2400, 1080, 59.94f)
        val modes = listOf(first, first.copy(id = 4, hz = 119.88f), first.copy(id = 5, height = 720, hz = 185f),
            first.copy(id = 6, hz = 89f), first.copy(id = 7, hz = Float.NaN))
        val fractional = SessionScreen(1, first, modes, 59.94f, 120f)
        assertEquals(59_940, fractional.observedMilliHz)
        assertEquals(119.88f, fractional.maxHz, 0.001f)
        assertEquals(4, fractional.request(40).mode?.id)
        assertEquals(3, fractional.request(60).mode?.id)
        assertNull(fractional.request(45).mode)
        assertEquals(120, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Performance, fractional))
        assertEquals(60, AdpfThermalPolicy.resolveGameBaselineFps(AdpfProfile.Balanced, fractional))
    }

    @Test
    fun noModeOrLowPowerReadbackClearsTheModeAndPreservesActualRate() {
        val capped = screen(phone, peak = 50f)
        assertNull(capped.request(45).mode)
        assertEquals(45f, capped.request(45).surfaceFps, 0f)
        val low = screen(reported = 23.976f)
        assertEquals(23_976, low.observedMilliHz)
        assertNull(low.request(60).mode)
        assertEquals(0f, low.request(60, FrameGeneration.Adaptive).surfaceFps, 0f)
        assertEquals(60_000, screen(reported = Float.NaN).observedMilliHz)
        val unknown = screen(listOf(Float.NaN))
        assertNull(unknown.request(60).mode)
        assertEquals(0, unknown.observedMilliHz)
    }

    @Test
    fun generatedFramesUseWholeOutputSlotsAtTheSelectedRate() {
        val display = screen()
        assertEquals(90f, display.request(45, FrameGeneration.Double).surfaceFps, 0f)
        assertEquals(90f, display.request(45, FrameGeneration.Adaptive).mode!!.hz, 0f)
        assertEquals(120f, display.request(40, FrameGeneration.Adaptive).surfaceFps, 0f)
        assertEquals(120f, screen(phone).request(30, FrameGeneration.Adaptive).mode!!.hz, 0f)
        assertEquals(60f, screen(peak = 90f).request(60, FrameGeneration.Double).surfaceFps, 0f)
        assertEquals(60f, screen(phone).request(30).mode!!.hz, 0f)
    }

    @Test
    fun refusalsDoNotLoopOrLeakIntoLaterSessions() {
        val requests = RefreshRequests()
        val full = screen()
        repeat(30) {
            assertTrue(requests.submit(full.request(45)))
            assertNull(requests.refusedVote(full, settled = false))
            assertEquals(full.request(45), requests.refusedVote(full, settled = true))
            assertFalse(requests.submit(full.request(45)))
            assertNull(requests.refusedVote(full, settled = true))
            assertTrue(requests.submit(full.request(40)))
            assertNull(requests.refusedVote(screen(active = 2, reported = 119.88f), settled = true))
            assertTrue(requests.submit(screen(phone).request(45)))
            assertNull(requests.refusedVote(null, settled = true))
            assertTrue(requests.submit(full.request(60)))
            assertEquals(full.request(60), requests.refusedVote(screen(display = 1), settled = true))
            requests.clear()
            assertNull(requests.refusedVote(null, settled = true))
        }
        val vote = full.request(45)
        assertTrue(requests.submit(vote))
        requests.clear()
        assertTrue(requests.submit(vote))
        assertNull(requests.refusedVote(screen(active = 1), settled = true))
    }

    @Test
    fun lateSystemOverrideDropsGeneratedFrameVoteAndRetainsSource() {
        val vote = screen().request(45, FrameGeneration.Double)
        val requests = RefreshRequests()
        assertTrue(requests.submit(vote))
        assertEquals(90f, vote.surfaceFps, 0f)
        assertNull(requests.refusedVote(screen(active = 1), settled = true))
        val limited = screen(active = 1, reported = 60f)
        val refused = requests.refusedVote(limited, settled = false)
        assertEquals(45f, refused!!.fallbackRate(limited), 0f)
        assertEquals(0f, refused.fallbackRate(screen(reported = 24f)), 0f)
        assertEquals(0f, refused.fallbackRate(screen(display = 1)), 0f)
        assertFalse(requests.submit(vote))
        assertNull(requests.refusedVote(limited, settled = false))
        requests.clear()
        assertTrue(requests.submit(vote))
        assertEquals(vote, requests.refusedVote(screen(reported = 90f), settled = true))
    }

    @Test
    fun criticalStatusEventInterruptsARecoveryBetweenHeadroomPolls() {
        val caps = AdpfCapController()
        val critical = AdpfThermalPolicy.evaluate(60, AdpfProfile.Balanced, PowerManager.THERMAL_STATUS_CRITICAL, 0.4f, screen(phone))
        val cool = AdpfThermalPolicy.evaluate(60, AdpfProfile.Balanced, PowerManager.THERMAL_STATUS_NONE, 0.4f, screen(phone))
        caps.configure(60, 60)
        caps.onThermalPlan(critical, true)
        repeat(2) { caps.onThermalPlan(cool, true) }
        caps.onThermalPlan(critical, false)
        repeat(2) { caps.onThermalPlan(cool, true) }
        assertEquals(30, caps.currentEffectiveFpsCap())
        caps.onThermalPlan(cool, true)
        assertEquals(60, caps.currentEffectiveFpsCap())
    }

    @Test
    fun heatSuspendsAutomaticGpuWorkEvenAtTheMinimumThermalStep() {
        val caps = AdpfCapController()
        caps.configure(30, 30)
        val hot = AdpfThermalPolicy.evaluate(30, AdpfProfile.Balanced, PowerManager.THERMAL_STATUS_SEVERE, 1f, screen(phone))
        val cool = AdpfThermalPolicy.evaluate(30, AdpfProfile.Balanced, PowerManager.THERMAL_STATUS_NONE, 0.5f, screen(phone))
        val baseline = requireNotNull(caps.onThermalPlan(cool, true))
        assertNull(caps.onThermalPlan(hot, true))
        val limited = requireNotNull(caps.onThermalPlan(hot, true))
        assertEquals(FrameBudget(30, thermalLimited = true), limited)
        assertEquals(FrameGeneration.Double, limited.forDisplay(FrameGeneration.Double))
        val panel = screen(phone)
        fun vote(budget: FrameBudget) = panel.request(30, budget.forDisplay(FrameGeneration.Adaptive))
        assertEquals(120f, vote(baseline).surfaceFps, 0f)
        assertEquals(30f, vote(limited).surfaceFps, 0f)
        repeat(2) { assertNull(caps.onThermalPlan(cool, true)) }
        assertEquals(limited, caps.lastBudget)
        assertEquals(baseline, caps.onThermalPlan(cool, true))
        caps.reset()
        assertNull(caps.lastBudget)
    }

    @Test
    fun thermalBudgetFollowsAppliedHysteresisAndActualDisplayWithoutLatching() {
        val caps = AdpfCapController()
        val profile = AdpfProfile.Balanced
        val hot = AdpfThermalPolicy.evaluate(60, profile, PowerManager.THERMAL_STATUS_SEVERE, 1f, screen(phone))
        val cool = AdpfThermalPolicy.evaluate(60, profile, PowerManager.THERMAL_STATUS_NONE, 0.5f, screen(phone))
        caps.configure(60, 60)
        caps.onThermalPlan(cool, true)
        repeat(5) {
            caps.onThermalPlan(hot, true)
            assertEquals(15_000_000L, caps.workBudgetNs(profile, hot.thermalTier, 120_000))
            repeat(5) { caps.onThermalPlan(hot, false) }
            assertEquals(60, caps.currentEffectiveFpsCap())
            caps.onThermalPlan(hot, true)
            assertEquals(40, caps.currentEffectiveFpsCap())
            assertEquals(22_500_000L, caps.workBudgetNs(profile, hot.thermalTier, 120_000))
            repeat(2) { caps.onThermalPlan(cool, true) }
            assertEquals(21_250_000L, caps.workBudgetNs(profile, cool.thermalTier, 120_000))
            caps.onThermalPlan(cool, true)
            assertEquals(60, caps.currentEffectiveFpsCap())
            assertEquals(28_333_333L, caps.workBudgetNs(profile, cool.thermalTier, 30_000))
            assertEquals(14_166_667L, caps.workBudgetNs(profile, cool.thermalTier, 120_000))
            assertEquals(60, caps.targetFps)
        }
    }

    @Test
    fun criticalStatusAppliesImmediatelyAndRestartPreservesOnlyTheSameGameCap() {
        val profile = AdpfProfile.Balanced
        val critical = AdpfThermalPolicy.evaluate(60, profile, PowerManager.THERMAL_STATUS_CRITICAL, 0.4f, screen(phone), 35f)
        val caps = AdpfCapController()
        caps.configure(60, null)
        caps.observeNativeCap(45)
        assertEquals(ThermalTier.Critical, critical.thermalTier)
        assertEquals(FrameBudget(30, thermalLimited = true), caps.onThermalPlan(critical, false))
        caps.configure(60, null)
        assertEquals(45, caps.baseFpsCap)
        assertEquals(30, caps.currentEffectiveFpsCap())
        caps.reset()
        caps.configure(60, null)
        assertNull(caps.currentEffectiveFpsCap())
        assertEquals(60, caps.targetFps)
    }

    @Test
    fun compositorTimingComesFromMeasuredSubmitTimeOnly() {
        assertEquals(2_300_000L, measuredSubmitNs("usable_present=1 present_latency_ms=2.3", 30.0))
        assertNull(measuredSubmitNs("p95_ms=25", 40.0))
        assertNull(measuredSubmitNs("present_latency_ms=45", 0.0))
        assertNull(measuredSubmitNs("present_latency_ms=0", 60.0))
    }
}
