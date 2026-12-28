package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class EnhancedDiagnosticsTest {
    private val m = EnhancedDiagnosticsMachine
    private val a = SessionRef(100, 1)
    private val b = SessionRef(100, 2)

    @Test
    fun offByDefaultAndOnlyForTheNextSession() {
        val armed = m.arm(EnhancedState.Off, 1_000, live = null)
        assertEquals(EnhancedState.Armed(1_000, null), armed)
        assertTrue(m.markerWanted(armed))
        val (active, started) = m.sessionStarted(armed, a, 2_000)
        assertEquals(EnhancedState.Active(a, 2_000), active)
        assertEquals(EnhancedTransition.Activated, started)
        // Another session's end does not count.
        assertEquals(active to null, m.sessionEnded(active, b))
        val (off, finished) = m.sessionEnded(active, a)
        assertEquals(EnhancedState.Off, off)
        assertEquals(EnhancedTransition.Finished, finished)
        assertFalse(m.markerWanted(off))
        // A later session runs without it.
        assertEquals(EnhancedState.Off to null, m.sessionStarted(off, b, 3_000))
    }

    @Test
    fun armedDuringASessionWaitsForTheNextOne() {
        val armed = m.arm(EnhancedState.Off, 1_000, live = a) as EnhancedState.Armed
        assertEquals(a, armed.skip)
        assertEquals(armed to null, m.observe(armed, a, 1_500))
        assertEquals(armed to null, m.sessionStarted(armed, a, 1_500))
        val (cleared, _) = m.sessionEnded(armed, a)
        assertEquals(EnhancedState.Armed(1_000, null), cleared)
        assertEquals(EnhancedState.Active(b, 5_000) to EnhancedTransition.Activated, m.observe(armed, b, 5_000))
        assertEquals("已开启：当前会话已经启动，详细日志要从下一次会话开始。需要的话，结束当前会话后重新进入。",
            EnhancedDiagnosticsText.status(armed, sessionLive = true))
    }

    @Test
    fun observeFinishesAfterTheSessionOrAProcessRestart() {
        val active = EnhancedState.Active(a, 2_000)
        assertEquals(active to null, m.observe(active, a, 3_000))
        assertEquals(EnhancedState.Off to EnhancedTransition.Finished, m.observe(active, null, 3_000))
        // Same handle number in a new process is a different session.
        assertEquals(EnhancedState.Off to EnhancedTransition.Finished, m.observe(active, SessionRef(200, 1), 3_000))
        assertEquals(EnhancedState.Off to null, m.observe(EnhancedState.Off, a, 3_000))
    }

    @Test
    fun unusedArmingExpiresAndArmIsIdempotent() {
        val armed = EnhancedState.Armed(0, null)
        assertEquals(armed to null, m.observe(armed, null, EnhancedDiagnosticsMachine.ARMED_TTL_MS - 1))
        assertEquals(EnhancedState.Off to EnhancedTransition.Expired, m.observe(armed, null, EnhancedDiagnosticsMachine.ARMED_TTL_MS))
        val active = EnhancedState.Active(a, 1)
        assertEquals(active, m.arm(active, 5, b))
        assertEquals(EnhancedState.Off, m.disarm())
        assertNull(EnhancedDiagnosticsText.finished(EnhancedTransition.Activated))
        assertTrue(EnhancedDiagnosticsText.cost.contains("日志也会更大"))
    }
}
