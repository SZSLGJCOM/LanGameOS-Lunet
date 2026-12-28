package com.langame.lunet

import android.os.Handler
import android.os.Looper
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Runs maintenance on the single component thread without queueing behind an install: that
 * thread is the store's install lock, so when [block] has not started within [waitMs] an install
 * or download is holding it, the task is abandoned and [busy] runs instead. Also refuses up front
 * and again on the thread while a Linux session runs. [done] and [busy] run on the main thread,
 * exactly one of them, once.
 */
internal object ComponentThreadGate {
    const val WAIT_MS = 800L
    private val main = Handler(Looper.getMainLooper())

    fun <T> run(block: () -> T, busy: () -> Unit, waitMs: Long = WAIT_MS, done: (Result<T>) -> Unit) {
        // Whoever claims first wins: the timer (busy) or the component thread (runs block).
        val claimed = AtomicBoolean()
        main.postDelayed({ if (claimed.compareAndSet(false, true)) busy() }, waitMs)
        ComponentManager.submit({
            if (!claimed.compareAndSet(false, true)) return@submit Skipped
            // Same type as a bridge refusal, so callers tell a running session apart without its text.
            if (StorageScreen.sessionLive()) throw SessionActiveException(StoragePolicy.SESSION_LIVE)
            Ran(block())
        }) { result ->
            if (result.getOrNull() === Skipped) return@submit
            main.post {
                @Suppress("UNCHECKED_CAST")
                done(result.map { (it as Ran<T>).value })
            }
        }
    }

    private object Skipped
    private class Ran<T>(val value: T)
}
