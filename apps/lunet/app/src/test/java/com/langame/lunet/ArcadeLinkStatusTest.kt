package com.langame.lunet

import com.langame.lunet.ArcadeLinkNotices.Hint
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ArcadeLinkStatusTest {
    @Test fun readsOnlyMeasuredNetworkLatencyAndNegotiatedMode() {
        val lockstep = ArcadeLinkMetrics(longArrayOf(-1, 0, 0, 6300, 0, 0))
        assertNull(lockstep.rttMs)
        assertEquals(0L, lockstep.window)
        val rollback = ArcadeLinkMetrics(longArrayOf(9, 2, 4, 6300, 126, 3, 6000))
        assertEquals(9L, rollback.rttMs)
        assertEquals(4L, rollback.window)
        assertEquals(3L, rollback.recoveries)
        val incomplete = ArcadeLinkMetrics(longArrayOf(0, 0, 0))
        assertNull(incomplete.rttMs)
        assertNull(incomplete.window)
        assertNull(incomplete.recoveries)
    }

    @Test fun waitAndRecoveryLeaveTheFullStreetFighterInstructionsAvailable() {
        val notices = ArcadeLinkNotices(19_000)
        assertEquals(Hint.SEAT, notices.update(0, false, 0))
        assertEquals(Hint.WAITING, notices.update(4_000, true, 0))
        assertEquals(0L, notices.waitSeconds)
        notices.wifiChanged(4_500)
        assertEquals(Hint.WAITING, notices.update(12_000, true, 0))
        assertEquals(8L, notices.waitSeconds)
        assertEquals(Hint.RECOVERED, notices.update(12_200, false, 1))
        assertEquals(Hint.SEAT, notices.update(14_200, false, 1))
        assertEquals(Hint.SEAT, notices.update(29_199, false, 1))
        assertEquals(Hint.NONE, notices.update(29_200, false, 1))
    }

    @Test fun routeChangeIsAdvisoryAndAWaitTakesPriority() {
        val notices = ArcadeLinkNotices(0)
        notices.wifiChanged(1_000)
        assertEquals(Hint.WIFI, notices.update(1_100, false, 0))
        assertEquals(Hint.WAITING, notices.update(2_000, true, 0))
        assertTrue(notices.wifiWhileWaiting)
        assertEquals(Hint.WAITING, notices.update(8_000, true, 1))
        assertTrue(notices.wifiWhileWaiting)
        assertEquals(Hint.RECOVERED, notices.update(8_150, false, 1))
        assertFalse(notices.wifiWhileWaiting)
        assertEquals(Hint.NONE, notices.update(10_151, false, 1))
    }

    @Test fun pauseDoesNotCountTowardTheHintOrReplayOldNetworkEvents() {
        val notices = ArcadeLinkNotices(5_000)
        assertEquals(Hint.SEAT, notices.update(1_000, false, 8))
        notices.wifiChanged(2_000)
        notices.hide(3_000)
        assertEquals(Hint.SEAT, notices.update(11_000, false, 9))
        assertEquals(Hint.NONE, notices.update(14_000, false, 9))
        assertEquals(Hint.RECOVERED, notices.update(14_500, false, 10))
        assertEquals(Hint.NONE, notices.update(17_000, false, 10))
    }
}
