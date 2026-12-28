package com.langame.lunet

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionEndLedgerTest {
    @Test
    fun hostStopEndsOnceAndALaterDestroyDoesNotRepeatIt() {
        val ledger = SessionEndLedger().apply { begin(5L) }
        assertTrue(ledger.end(5L)) // stopSession
        assertFalse(ledger.end(5L)) // second stopSession / DesktopEndRequest wait stopping again
        assertFalse(ledger.end(5L)) // onDestroy
    }

    @Test
    fun aSurfaceThatFindsTheSessionDeadEndsItOnce() {
        val ledger = SessionEndLedger().apply { begin(6L) }
        assertTrue(ledger.end(6L)) // setSurface: native is_live false
        assertFalse(ledger.end(6L)) // a second setSurface failure or onDestroy
    }

    @Test
    fun aReuseThatFindsTheSessionDeadEndsItBeforeTheNewOneStarts() {
        val ledger = SessionEndLedger().apply { begin(7L) }
        assertTrue(ledger.end(7L)) // startSession reuse: setSurface threw
        ledger.begin(8L) // the replacement session
        assertFalse(ledger.end(7L)) // stale handle never ends the new session
        assertTrue(ledger.end(8L))
        assertFalse(ledger.end(8L))
    }

    @Test
    fun destroyWithALiveSessionEndsIt() {
        val ledger = SessionEndLedger().apply { begin(9L) }
        assertTrue(ledger.end(9L)) // onDestroy
        assertFalse(ledger.end(9L))
    }

    @Test
    fun noSessionOrAnUnstartedHandleNeverEnds() {
        val ledger = SessionEndLedger()
        assertFalse(ledger.end(0L))
        assertFalse(ledger.end(3L))
        ledger.begin(4L)
        assertFalse(ledger.end(0L))
        assertFalse(ledger.end(3L))
        assertTrue(ledger.end(4L))
    }
}
