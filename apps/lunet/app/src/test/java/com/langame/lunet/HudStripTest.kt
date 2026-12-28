package com.langame.lunet

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class HudStripTest {
    @Test
    fun estimatedActivityTracksTheSamplingPeakWithoutTreatingTheFirstLightSampleAsFullLoad() {
        val scale = ArmGpuScale()
        fun sample(session: Long, rate: Long, total: Long = 0) = scale.estimate(
            session, requireNotNull(ArmGpuWindow.from(rate * 1_000_000, 1_000_000_000, total)))
        assertEquals(0.0, sample(1, 0))
        assertEquals(10.0, sample(1, 50))
        assertEquals(100.0, sample(1, 880))
        assertEquals(50.0, sample(1, 440))
        assertEquals(null, sample(1, 0, 800_000_000))
        assertEquals(25.0, sample(1, 220))
        assertEquals(44.0, sample(2, 220))
    }

    @Test
    fun estimateIsExplicitAndNeverOverridesMeasuredZeroOrProfessionalActivity() {
        val r = HudReading(gpuActiveMcyPerSec = 772.0, gpuEstimatedPercent = 87.73, gpuLoadRestricted = true)
        val gpu = HudItem.Gpu
        assertEquals("GPU 估算", gpu.label(r))
        assertEquals("88", gpu.value(r))
        assertEquals("%", gpu.displayUnit(r))
        assertEquals("GPU", gpu.label(r, HudMode.Pro))
        assertEquals("772", gpu.value(r, HudMode.Pro))
        assertEquals("Mcy/s", gpu.displayUnit(r, HudMode.Pro))
        val actual = r.copy(gpuPercent = 0.0)
        assertEquals("GPU", gpu.label(actual))
        assertEquals("0", gpu.value(actual))
        assertEquals("%", gpu.displayUnit(actual))
        assertEquals("受限", gpu.value(r.copy(gpuActiveMcyPerSec = null)))
        val text = PerfOverlay.formatValues(gpuEstimatedPercent = 87.73, gpuActiveMcyPerSec = 772.0)
        assertTrue(text.contains("估算 88%"))
        assertTrue(text.contains("772.0 Mcy/s"))
    }

    @Test
    fun armWorkWithoutAClockRemainsThroughputEvenWhenAccessIsRestricted() {
        val window = requireNotNull(ArmGpuWindow.from(123_049_811, 420_975_770, 0))
        assertEquals(292.297, window.activeMcyPerSec, 0.001)
        assertEquals(null, window.percent)
        val r = HudReading(gpuActiveMcyPerSec = window.activeMcyPerSec, gpuLoadRestricted = true)
        assertEquals("292", HudItem.Gpu.value(r))
        assertEquals("Mcy/s", HudItem.Gpu.displayUnit(r))
        val text = PerfOverlay.formatValues(gpuLoadRestricted = true, gpuActiveMcyPerSec = window.activeMcyPerSec)
        assertTrue(text.contains("292.3 Mcy/s"))
        assertFalse(text.contains("292%"))
        assertEquals("0", HudItem.Gpu.value(r.copy(gpuActiveMcyPerSec = 0.0)))
        assertEquals("18", HudItem.Gpu.value(r.copy(gpuPercent = 18.0)))
        assertEquals("%", HudItem.Gpu.displayUnit(r.copy(gpuPercent = 18.0)))
    }

    @Test
    fun armUtilizationNeedsAPlausibleDenominatorFromTheSameSample() {
        assertEquals(25.0, ArmGpuWindow.from(100_000_000, 1_000_000_000, 400_000_000)?.percent)
        assertEquals(0.0, ArmGpuWindow.from(0, 1_000_000_000, 400_000_000)?.percent)
        assertEquals(null, ArmGpuWindow.from(410_000_000, 1_000_000_000, 400_000_000)?.percent)
        assertEquals(null, ArmGpuWindow.from(300, 1_000_000_000, Long.MAX_VALUE)?.percent)
        assertEquals(null, ArmGpuWindow.from(-1, 1_000_000_000, 0))
        assertEquals(null, ArmGpuWindow.from(50, 0, 0))
        assertEquals(null, ArmGpuWindow.from(50, 6_000_000_000, 0))
    }

    @Test
    fun restrictedLoadIsDifferentFromUnknownAndCanCoexistWithAReadableClock() {
        val restricted = HudReading(gpuLoadRestricted = true, gpuClockMhz = 850.0)
        assertEquals("受限", HudItem.Gpu.value(restricted))
        assertFalse(HudItem.isNumeric(HudItem.Gpu.value(restricted)))
        assertEquals("850", HudItem.Clock.value(restricted))
        assertEquals("0", HudItem.Gpu.value(restricted.copy(gpuPercent = 0.0)))
        val clock = HudReading(gpuPercent = 37.0, gpuClockRestricted = true)
        assertEquals("37", HudItem.Gpu.value(clock))
        assertEquals("受限", HudItem.Clock.value(clock))
        assertTrue(PerfOverlay.formatValues(gpuLoadRestricted = true, gpuClockMhz = 850)
            .contains("GPU 占用率读取受限 850MHz"))
        assertTrue(PerfOverlay.formatValues(gpuPercent = 0.0, gpuClockRestricted = true)
            .contains("GPU 0% 频率读取受限"))
    }

    @Test
    fun traceKeepsAnIsolatedStutterAndItsTimeOrder() {
        val frames = IntArray(240) { 16_666 }
        frames[83] = 110_000
        frames[239] = 42_000
        assertArrayEquals(intArrayOf(16_666, 110_000, 16_666, 42_000), FrameTrace.peaks(frames, 4))
        assertArrayEquals(frames, FrameTrace.peaks(frames, 300))
        assertTrue(FrameTrace.peaks(intArrayOf(), 8).isEmpty())
        assertFalse(HudSettings(mode = HudMode.Off).showGraph)
        assertFalse(HudSettings(mode = HudMode.Minimal).showGraph)
        assertFalse(HudSettings(hidden = setOf(HudMetric.Graph)).showGraph)
        assertTrue(HudSettings().showGraph)
    }

    @Test
    fun smallWidthsRetainFrameRateAndTrendInDisplayOrder() {
        fun fit(width: Int) = HudItem.fit(HudItem.standard, width.toFloat()) { if (it == HudItem.Graph) 100f else 60f }
        assertEquals(listOf(HudItem.Fps), fit(120))
        assertEquals(listOf(HudItem.Fps, HudItem.Graph, HudItem.Low), fit(220))
        assertEquals(HudItem.standard, fit(600))
        assertEquals(HudItem.P99, HudItem.fit(HudItem.detail, 85f) { 80f }.single())
    }

    @Test
    fun unitsAndTemperatureSourcesAreUnambiguous() {
        val r = HudReading(fps = 29.7, fpsCap = 30, memUsedMib = 5632.0, batteryTempC = 38.6, p99Ms = 17.45)
        assertEquals("5.5", HudItem.Memory.value(r))
        assertEquals("GiB", HudItem.Memory.unit)
        assertEquals("电池", HudItem.Temp.label(r))
        assertEquals("39", HudItem.Temp.value(r))
        assertEquals("SoC", HudItem.Temp.label(r.copy(socTempC = 61.0)))
        assertEquals("61", HudItem.Temp.value(r.copy(socTempC = 61.0)))
        assertEquals("—", HudItem.Gpu.value(r))
        assertEquals("—", HudItem.Base.value(r))
        assertEquals("—", HudItem.Output.value(r))
        assertEquals("17.5", HudItem.P99.value(r))
        assertEquals(HudTone.Good, SessionHudFormat.fpsTone(r.fps, r.fpsCap))
        assertEquals(HudTone.Poor, SessionHudFormat.fpsTone(r.fps, 60))
        assertEquals(HudTone.Unknown, SessionHudFormat.fpsTone(null, 60))
    }
}
