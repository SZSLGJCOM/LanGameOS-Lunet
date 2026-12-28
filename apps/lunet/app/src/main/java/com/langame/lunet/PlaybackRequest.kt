package com.langame.lunet

/** UI-thread ownership of the user's connection intent, independent of Surface generations. */
internal class PlaybackRequest {
    var requested = false; private set
    private var revision = 0L

    fun revision(): Long = revision
    fun isCurrent(observed: Long): Boolean = revision == observed
    fun connect() { revision++; requested = true }
    fun stop() { revision++; requested = false }

    fun connectIfCurrent(observed: Long): Boolean {
        if (!isCurrent(observed)) return false
        connect()
        return true
    }
}
