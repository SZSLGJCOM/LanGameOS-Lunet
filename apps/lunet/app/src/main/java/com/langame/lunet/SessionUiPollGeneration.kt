package com.langame.lunet

/** Main-thread poll ownership; accepts() also fences the worker before reading.
 * This replaces the Activity's poll sequence, NOT a native session ID or global launch lease.
 */
internal class SessionUiPollGeneration {
    internal class Ticket internal constructor()
    @Volatile private var current: Ticket? = null
    @Volatile private var active = false
    @Volatile private var closed = false

    /** Only one poll loop is activated for an already-started Activity. */
    fun resume(): Boolean {
        if (closed || active) return false
        active = true
        return true
    }

    fun next(): Ticket? {
        if (!active || closed) return null
        return Ticket().also { current = it }
    }

    fun accepts(ticket: Ticket): Boolean = active && !closed && current === ticket

    /** A new explicit launch/retry invalidates old results BEFORE a new poll can run. */
    fun invalidate(): Boolean {
        current = null
        return active && !closed
    }

    fun pause() { active = false; current = null }
    fun close() { closed = true; pause() }
}
