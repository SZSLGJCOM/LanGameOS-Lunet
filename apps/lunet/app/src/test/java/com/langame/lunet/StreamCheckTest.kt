package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class StreamCheckTest {
    private val target = VideoTarget("video/avc", 1920, 1080, 60, 1)
    private val start = StreamHudLine.parse("v=1 rx_frames=100 rx_bytes=1000 rx_late=1 rx_unrecoverable=5 " +
        "ingress_dropped=8 host_dropped=9")!!
    private val end = start.copy(receivedFrames = 1000, receivedBytes = 30_001_000)
    private val elapsed = 15_000_000_000L
    private val cap = 40_000_000L

    private fun measure(interval: Long = 16, decode: Long = 5, frames: Int = 100): StreamCheck {
        val run = StreamCheck(target, start, 0L)
        repeat(frames) {
            val time = it * interval * 1_000_000L
            val pts = it * 16667L
            run.submitted(pts, time)
            run.decoded(pts, time + decode * 1_000_000L)
            run.rendered(pts, time + (decode + 3L) * 1_000_000L)
        }
        return run
    }

    @Test fun usesCumulativeDifferencesAndRenderTimestamps() {
        val check = measure()
        val result = check.finish(end, elapsed, cap)
        assertEquals(900L, result.received)
        assertEquals(0L, result.hostDrops)
        assertEquals(16.0, result.payloadMbps!!, 1e-6)
        assertEquals(StreamCheck.Sample(100, 5.0, 5.0), result.decode)
        assertEquals(StreamCheck.Sample(100, 8.0, 8.0), result.surface)
        assertEquals(StreamCheck.Sample(99, 16.0, 16.0), result.interval)
        assertNull(result.trial)
        assertSame(result, check.finish(start, 0L, 0L))
    }

    @Test fun missingAmbiguousAndDroppedOutputsAreNeverPresented() {
        val check = measure(frames = 30)
        check.submitted(550000, 1_000_000_000)
        check.submitted(550000, 1_001_000_000)
        check.decoded(550000, 1_002_000_000)
        check.rendered(550000, 1_003_000_000)
        check.submitted(600000, 2_000_000_000)
        check.decoded(600000, 2_005_000_000)
        check.discarded(600000)
        check.rendered(600000, 2_010_000_000)
        check.rendered(666666, 3_000_000_000)
        val report = check.finish(end, elapsed, cap)
        assertEquals(31, report.decode!!.count)
        assertEquals(30, report.surface!!.count)
        assertNull(report.interval)
        assertNull(report.trial)
    }

    @Test fun lowerBitrateForLossAndFpsOnlyWithBothPressureAndIrregularity() {
        val network = measure().finish(end.copy(unrecoverableFrames = 20L), elapsed, cap)
        assertEquals(StreamCheck.Limits(1920, 1080, 60, 12_800_000L), network.trial)
        val receiver = measure(34, 20).finish(end, elapsed, cap)
        assertEquals(StreamCheck.Limits(1920, 1080, 30, cap), receiver.trial)
        assertNull(measure(34, 5).finish(end, elapsed, cap).trial)
        assertNull(measure(16, 20).finish(end, elapsed, cap).trial)
        assertNull(measure(34, 20).finish(end.copy(hostDroppedFrames = 70L), elapsed, cap).trial)
        assertNull(measure().finish(end.copy(lateFrames = 14L), elapsed, 500_000L).trial)
    }

    @Test fun counterResetOrDelayedSampleCannotSuggestModes() {
        val stream = end.copy(lateFrames = 16L)
        assertNull(measure().finish(stream.copy(receivedFrames = 99), elapsed, cap).trial)
        assertNull(measure().finish(stream.copy(unrecoverableFrames = null), elapsed, cap).trial)
        assertNull(measure().finish(stream, elapsed * 2, cap).trial)
    }
}
