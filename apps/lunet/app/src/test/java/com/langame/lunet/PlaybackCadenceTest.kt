package com.langame.lunet

import kotlin.math.abs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PlaybackCadenceTest {
    private val standard = PlaybackDisplayMode(1, 1440, 3200, 60f)
    private val fast = standard.copy(id = 2, hz = 120f)

    @Test fun surfaceTimestampsStayInsideDistinctDisplayIntervals() {
        for (period in listOf(16_666_667L, 8_333_333L)) {
            val phase = 1_000_000_000L
            val sample = PlaybackVsync(phase, period)
            for (i in 0..6) {
                val now = phase + i * period
                val target = now + period / 4 + if (i % 2 == 0) 900_000L else -900_000L
                assertEquals(now + period / 5, sample.timestamp(target, now, period))
            }
            assertEquals(phase, sample.timestamp(phase, phase + period, period))
            assertEquals(phase + 1, sample.timestamp(phase + 1, phase, period / 2))
            val stale = phase + 200_000_000L
            assertEquals(stale + 2, sample.timestamp(stale + 2, stale, period))
        }
    }

    @Test fun preferExtraScanoutSlotsOnlyAtNativeSizeAndCompatibleCadence() {
        val smaller = fast.copy(id = 3, width = 1080, height = 2400)
        val modes = listOf(smaller, standard, fast)
        assertEquals(fast, playbackDisplayMode(standard, modes, 60.0))
        assertEquals(fast, playbackDisplayMode(standard, modes, 60_000.0 / 1001))
        assertEquals(fast, playbackDisplayMode(fast, modes, 30.0))
        assertNull(playbackDisplayMode(standard, listOf(standard, smaller), 60.0))
        assertNull(playbackDisplayMode(standard, modes, 50.0))
        assertNull(playbackDisplayMode(standard, modes, 120.0))
    }

    @Test fun smallJitterDoesNotConsumeTwoFramesInOneDisplayInterval() {
        val clock = VideoPresentationClock(60, 1)
        var previous = -1L
        val deadlines = (0 until 600).map { i ->
            val us = 1_000_000L + i * 1_000_000L / 60
            val now = us * 1_000
            val skew = 10_000_000L + if (i == 0) 0 else if (i % 2 == 0) 4_000_000 else -4_000_000
            val plan = clock.plan(us, now, now - skew, now)
            val again = clock.plan(us, now, now - skew + 50_000, now + 50_000)
            // The raw audio skew shrinks as the device advances. The same
            // pending frame must retain its absolute display deadline.
            assertEquals(plan.copy(audioSkewMicros = skew / 1_000 - 50), again)
            assertTrue(!plan.drop && abs(plan.renderNanos - (now + skew)) < clock.framePeriodNanos / 2)
            if (previous >= 0) assertTrue(abs(plan.renderNanos - previous - clock.framePeriodNanos) < 150_000)
            previous = plan.renderNanos
            clock.record(plan, now, now)
            plan.renderNanos
        }
        // At most one frame is visible per display slot. Vary the relative phase.
        for (phase in 0..15) {
            val slots = deadlines.map { (it + phase * 1_000_000L) / 16_500_000 }.distinct()
            assertEquals(600, slots.size)
        }
        assertEquals(600L, clock.scheduled)
    }

    @Test fun lossOfAudioAndRealStallsDoNotInheritPreviousPhase() {
        val clock = VideoPresentationClock(60, 1)
        val first = 1_000_000_000L
        clock.record(clock.plan(1_000_000, first, first - 8_000_000, first), first, first)
        val now = first + 16_667_000
        val video = clock.plan(1_016_667, now, null, now)
        assertEquals(PresentationClockSource.VIDEO, video.source)
        clock.record(video, now, now)
        val resumed = now + 16_667_000
        val aligned = clock.plan(1_033_334, resumed, resumed - 12_000_000, resumed)
        assertEquals(resumed + 12_000_000, aligned.renderNanos)
        clock.record(aligned, resumed, resumed)
        val stalled = resumed + 400_000_000
        val late = clock.plan(1_050_001, stalled, 1_080_000_000, stalled)
        assertTrue(late.drop)
        clock.record(late, stalled, stalled)
        val after = clock.plan(1_500_000, stalled, 1_490_000_000, stalled)
        assertEquals(stalled + 10_000_000, after.renderNanos)
        assertEquals(1L, clock.dropped)
    }
}
