package com.langame.lunet

/** What [LinuxSessionService.requestEnd] should do for an overlapping call. */
internal enum class DesktopEndAction {
    /** Logout cannot be delivered, or there is no session: stop at once and [done](false). */
    StopNow,
    /** First wait for this handle: write the quit file and start the timeout poll. */
    StartWait,
    /** A wait for this handle is already running: join it, do not start another timer. */
    JoinWait,
}

/** Testable policy for repeated / [LinuxSessionService.requestEnd] calls. */
internal object DesktopEndRequest {
    fun action(handle: Long, endingHandle: Long, canLogout: Boolean): DesktopEndAction = when {
        handle == 0L || !canLogout -> DesktopEndAction.StopNow
        endingHandle == handle -> DesktopEndAction.JoinWait
        else -> DesktopEndAction.StartWait
    }
}
