package com.langame.lunet

/** Shared Room recovery owns its own deadline; ordinary media stalls retain a 15s limit. */
internal class PlaybackIdleWatchdog(now: Long) {
    var receivedAt = now
    private var connectedAt = now
    var recovering = false
        private set

    fun beginPresentation(now: Long) { connectedAt = now }

    fun observeRecovery(active: Boolean, now: Long): Boolean {
        val changed = active != recovering
        if (active || recovering) {
            receivedAt = now
            connectedAt = now
        }
        recovering = active
        return changed
    }

    fun failure(now: Long, presented: Boolean): String? = when {
        recovering -> null
        now - receivedAt >= TIMEOUT -> uiText(R.string.video_video_idle)
        !presented && now - connectedAt >= TIMEOUT -> uiText(R.string.video_first_frame_timeout)
        else -> null
    }

    companion object { const val TIMEOUT = 15_000_000_000L }
}
