package com.langame.lunet

internal interface DesktopSessionControl {
    val available: Boolean
    fun requestEnd(timeoutMs: Long, done: (graceful: Boolean) -> Unit)
}

internal object DesktopSessionMenu {
    const val LOGOUT_TIMEOUT_MS = 8_000L

    /** 「退出桌面」 shows only in a desktop session with a working control. */
    fun showsExit(desktopSession: Boolean, control: DesktopSessionControl): Boolean = desktopSession && control.available
}

/** Only an explicit logout or a host stop can dismiss the session without an error. */
internal enum class DesktopSessionEnd(val code: String, val quiet: Boolean) {
    UserLogout("user_logout", true),
    HostStop("host_stop", true),
    Crash("crash", false),
    Timeout("timeout", false);

    companion object {
        fun fromStatus(status: String?): DesktopSessionEnd? {
            if (status == null) return null
            val value = status.split(' ', '\n', '\t').firstOrNull { it.startsWith("session_end=") }
                ?.removePrefix("session_end=") ?: return null
            return entries.firstOrNull { it.code == value }
        }

        fun endsQuietly(status: String?): Boolean = fromStatus(status)?.quiet == true
    }
}

/** Where the home puts focus when it comes back from a session (consumed once). Main thread. */
internal object HomeReturnFocus {
    private var pending: SystemTab? = null

    fun request(tab: SystemTab) { pending = tab }

    fun consume(): SystemTab? = pending.also { pending = null }
}

/** The Linux desktop has no game artwork or storefront fallback. */
internal object DesktopTakeover {
    val kicker: String get() = HomeUiText.linuxKicker
    val title: String get() = HomeUiText.linuxTitle

    fun policy(): SessionTakeoverPolicy = SessionTakeoverPolicy(HomeUiText.takeoverLinuxDesktop)
}
