package com.langame.lunet

/**
 * Which session [LinuxSessionService] still owes a [LunetDiagnostics.sessionEnded] for, so every
 * started handle is ended exactly once whichever path lets it go first:
 * - [LinuxSessionService.stopSession]: host stop, including [DesktopEndRequest] waits.
 * - [LinuxSessionService.setSurface]: native says the session is dead.
 * - [LinuxSessionService.startSession]: reusing the live handle finds it dead.
 * - [LinuxSessionService.onDestroy]: the service goes away with a live session.
 *
 * [begin] when a session starts; [end] answers true only the first time for that session's
 * handle. A repeated call, 0, a handle that was never started here, or a stale handle after a
 * newer [begin] all answer false. Pure and thread-safe, so the policy is unit-tested without a Service.
 */
internal class SessionEndLedger {
    private var open = 0L

    @Synchronized
    fun begin(handle: Long) {
        open = handle
    }

    @Synchronized
    fun end(handle: Long): Boolean {
        if (handle == 0L || handle != open) return false
        open = 0L
        return true
    }
}
