package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionRestartEstimateTest {
    @Test
    fun probablyRestartedWhenStartIsClearlyBeforeEstimatedBoot() {
        val startedAtMs = 1_000L
        val nowWallMs = 200_000L
        val uptimeMs = 80_000L
        val note = SessionRestartEstimate.note(nowWallMs, uptimeMs, startedAtMs)
        assertEquals(120_000L, note.estimatedBootAtMs)
        assertTrue(startedAtMs + SessionRestartEstimate.CLOCK_SLACK_MS < note.estimatedBootAtMs)
        assertEquals(SessionRestartEstimate.Kind.ProbablyRestarted, note.kind)
        assertTrue(note.text.contains("probably restarted"))
        assertTrue(note.text.contains("Estimated boot time: 120000"))
        assertTrue(note.text.contains("clock and uptime"))
        assertTrue(note.text.contains("clock change can fake it"))
        assertTrue(note.text.contains("not a definite restart verdict"))
        assertFalse(note.text.contains("definitely restarted"))
        assertFalse(note.text.contains("boot id", ignoreCase = true))
        assertFalse(note.text.contains("BOOT_COUNT"))
    }

    @Test
    fun doesNotAppearToHaveRestartedWhenBootIsEarlierThanSessionStart() {
        val startedAtMs = 80_000L
        val nowWallMs = 200_000L
        val uptimeMs = 150_000L
        val note = SessionRestartEstimate.note(nowWallMs, uptimeMs, startedAtMs)
        assertEquals(50_000L, note.estimatedBootAtMs)
        assertTrue(note.estimatedBootAtMs < startedAtMs)
        assertEquals(SessionRestartEstimate.Kind.DoesNotAppearToHaveRestarted, note.kind)
        assertTrue(note.text.contains("does not appear to have restarted"))
        assertTrue(note.text.contains("Estimated boot time: 50000"))
        assertTrue(note.text.contains("clock change can fake it"))
        assertFalse(note.text.contains("probably restarted"))
    }

    @Test
    fun clockCorrectionWithinSlackIsNotTreatedAsARestart() {
        val startedAtMs = 50_000L
        val nowWallMs = 200_000L
        val uptimeMs = 120_000L
        val note = SessionRestartEstimate.note(nowWallMs, uptimeMs, startedAtMs)
        assertEquals(80_000L, note.estimatedBootAtMs)
        val ahead = note.estimatedBootAtMs - startedAtMs
        assertTrue(ahead > 0)
        assertTrue(ahead < SessionRestartEstimate.CLOCK_SLACK_MS)
        assertEquals(SessionRestartEstimate.Kind.DoesNotAppearToHaveRestarted, note.kind)
        assertTrue(note.text.contains("does not appear to have restarted"))
    }

    @Test
    fun justBeyondSlackIsEstimatedAsProbablyRestarted() {
        val startedAtMs = 50_000L
        val nowWallMs = 200_000L
        val uptimeMs = 80_000L
        val note = SessionRestartEstimate.note(nowWallMs, uptimeMs, startedAtMs)
        assertEquals(120_000L, note.estimatedBootAtMs)
        assertEquals(70_000L, note.estimatedBootAtMs - startedAtMs)
        assertTrue(startedAtMs + SessionRestartEstimate.CLOCK_SLACK_MS < note.estimatedBootAtMs)
        assertEquals(SessionRestartEstimate.Kind.ProbablyRestarted, note.kind)
    }

    @Test
    fun missingStartTimeStaysAFallbackAndIsNotAVerdict() {
        val nowWallMs = 200_000L
        val uptimeMs = 80_000L
        for (started in listOf(null, 0L, -1L)) {
            val note = SessionRestartEstimate.note(nowWallMs, uptimeMs, started)
            assertEquals(SessionRestartEstimate.Kind.FallbackNoStartTime, note.kind)
            assertEquals(120_000L, note.estimatedBootAtMs)
            assertTrue(note.text.contains("fallback"))
            assertTrue(note.text.contains("not a verdict"))
            assertTrue(note.text.contains("Estimated boot time: 120000"))
            assertFalse(note.text.contains("probably restarted"))
            assertFalse(note.text.contains("does not appear to have restarted"))
        }
    }

    @Test
    fun recordedStartOnlyWhenItBelongsToTheEndedSession() {
        assertEquals(50_000L, SessionKinds.recordedStart(50_000L, 80_000L))
        assertEquals(80_000L, SessionKinds.recordedStart(80_000L, 80_000L))
        assertEquals(null, SessionKinds.recordedStart(0L, 80_000L))
        assertEquals(null, SessionKinds.recordedStart(90_000L, 80_000L))
    }
}
