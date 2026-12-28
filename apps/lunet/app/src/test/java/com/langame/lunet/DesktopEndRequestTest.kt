package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Test

class DesktopEndRequestTest {
    @Test
    fun stopsAtOnceWhenThereIsNoSessionOrLogoutCannotBeDelivered() {
        assertEquals(DesktopEndAction.StopNow, DesktopEndRequest.action(0L, 0L, canLogout = false))
        assertEquals(DesktopEndAction.StopNow, DesktopEndRequest.action(5L, 0L, canLogout = false))
        assertEquals(DesktopEndAction.StopNow, DesktopEndRequest.action(0L, 0L, canLogout = true))
    }

    @Test
    fun aSecondCallForTheSameHandleJoinsTheInFlightWait() {
        assertEquals(DesktopEndAction.StartWait, DesktopEndRequest.action(7L, 0L, canLogout = true))
        assertEquals(DesktopEndAction.JoinWait, DesktopEndRequest.action(7L, 7L, canLogout = true))
        // A different live session is a new wait (the previous handle is gone).
        assertEquals(DesktopEndAction.StartWait, DesktopEndRequest.action(8L, 7L, canLogout = true))
    }
}
