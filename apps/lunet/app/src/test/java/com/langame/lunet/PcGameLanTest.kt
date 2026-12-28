package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PcGameLanTest {
    @Test fun onlyOptedInVisibleGamesWithAccessHoldOneLock() {
        var started = 0
        var stopped = 0
        val receiver = GameMulticast {
            started++
            AutoCloseable { stopped++ }
        }
        receiver.update(visible = true, granted = false, enabled = true)
        receiver.update(visible = true, granted = true, enabled = false)
        receiver.update(visible = false, granted = true, enabled = true)
        assertEquals(0, started)
        repeat(3) { receiver.update(true, true, true) }
        assertTrue(receiver.held)
        assertEquals(1, started)
        receiver.update(false, true, true)
        assertFalse(receiver.held)
        receiver.update(true, true, true)
        receiver.update(true, false, true)
        assertEquals(2, stopped)
        receiver.update(true, true, true)
        receiver.update(true, true, false)
        receiver.close()
        assertEquals(3, started)
        assertEquals(started, stopped)
    }

    @Test fun unavailableWifiNeverReportsAReceiverAndCanRecoverOnResume() {
        var available = false
        var closed = false
        val receiver = GameMulticast { if (available) AutoCloseable { closed = true } else null }
        receiver.update(true, true, true)
        assertFalse(receiver.held)
        receiver.update(false, true, true)
        available = true
        receiver.update(true, true, true)
        assertTrue(receiver.held)
        receiver.close()
        assertTrue(closed)
    }
}
