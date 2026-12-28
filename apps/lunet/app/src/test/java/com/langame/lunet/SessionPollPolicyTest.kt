package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionPollPolicyTest {
    @Test
    fun defaultSeatIsRequestedOnlyUntilItIsLiveAndThereIsNoStartError() {
        assertTrue(SessionPollPolicy.shouldRequestDefaultSeat(hasStartError = false, hasLiveSeat = false))
        assertFalse(SessionPollPolicy.shouldRequestDefaultSeat(hasStartError = false, hasLiveSeat = true))
        assertFalse(SessionPollPolicy.shouldRequestDefaultSeat(hasStartError = true, hasLiveSeat = false))
        assertFalse(SessionPollPolicy.shouldRequestDefaultSeat(hasStartError = true, hasLiveSeat = true))
    }

    @Test
    fun desktopAndEpicWaitForXwaylandBeforePlacingThePointer() {
        assertFalse(SessionPollPolicy.canPlaceDefaultSeat(desktop = true, handedOver = false))
        assertTrue(SessionPollPolicy.canPlaceDefaultSeat(desktop = true, handedOver = true))
        assertTrue(SessionPollPolicy.canPlaceDefaultSeat(desktop = false, handedOver = false))
    }

    @Test
    fun homeUiRefreshesOnlyWhileTheActivityIsVisible() {
        assertTrue(SessionPollPolicy.shouldRefreshHomeUi(visible = true))
        assertFalse(SessionPollPolicy.shouldRefreshHomeUi(visible = false))
    }

    @Test
    fun aBurstOfDeviceChangesSchedulesOnePass() {
        val coalesce = TrailingCoalesce()
        assertTrue(coalesce.schedule())
        assertFalse(coalesce.schedule())
        assertFalse(coalesce.schedule())
        coalesce.fired()
        assertTrue(coalesce.schedule())
    }

    @Test
    fun progressPollIntervalMatchesTheObservedTwoFpsWindow() {
        assertEquals(500L, SessionPollPolicy.PROGRESS_POLL_MS)
        assertEquals(100L, SessionPollPolicy.INPUT_DEVICE_COALESCE_MS)
    }
}