package com.langame.lunet

import android.content.Context

/** One JNI snapshot. A negative RTT means the socket has no usable measurement yet. */
internal class ArcadeLinkMetrics(values: LongArray) {
    private val snapshot = values.takeIf { it.size >= 6 }
    val rttMs = snapshot?.get(0)?.takeIf { it >= 0 }
    private val corrections = snapshot?.get(1) ?: 0L
    val window = snapshot?.get(2)?.takeIf { it >= 0 }
    val recoveries = snapshot?.get(5)

    fun subtitle(context: Context, hosting: Boolean, waiting: Boolean): String {
        val timing = when {
            waiting -> context.getString(R.string.arcade_link_waiting)
            rttMs == null -> context.getString(R.string.arcade_link_unknown)
            else -> context.getString(R.string.arcade_link_rtt, rttMs)
        }
        return buildString {
            append(if (hosting) "1P" else "2P")
            append("  ·  ").append(timing)
            when (window) {
                null -> Unit
                0L -> append("  ·  ").append(context.getString(R.string.arcade_link_lockstep))
                else -> {
                    append("  ·  ").append(context.getString(R.string.arcade_link_rollback, window))
                    if (corrections > 0) {
                        append("  ·  ").append(context.getString(R.string.arcade_link_corrections, corrections))
                    }
                }
            }
        }
    }
}

/** One non-interactive banner. Only time actually showing the start instructions counts. */
internal class ArcadeLinkNotices(private var seatRemainingMs: Long) {
    enum class Hint { SEAT, WAITING, WIFI, RECOVERED, NONE }

    private var seatSince: Long? = null
    private var waitingSince: Long? = null
    private var previousRecoveries: Long? = null
    private var recoveredUntil = 0L
    private var wifiUntil = 0L
    var waitSeconds = 0L
        private set
    var wifiWhileWaiting = false
        private set

    fun wifiChanged(now: Long) {
        wifiUntil = now + 4_000L
    }

    private fun accountSeat(now: Long) {
        seatSince?.let { seatRemainingMs -= now - it }
        seatSince = null
    }

    fun hide(now: Long) {
        accountSeat(now)
        previousRecoveries = null
        waitingSince = null
        wifiWhileWaiting = false
        recoveredUntil = 0L
        wifiUntil = 0L
    }

    fun update(now: Long, waiting: Boolean, recoveries: Long?): Hint {
        accountSeat(now)
        val recovered = recoveries != null && recoveries > (previousRecoveries ?: recoveries)
        // Status and metrics are read separately. Do not consume a new recovery count while
        // the earlier status snapshot still says the worker is waiting.
        if (recoveries != null && (!waiting || previousRecoveries == null)) previousRecoveries = recoveries
        if (waiting) {
            recoveredUntil = 0L
            val start = waitingSince ?: now.also { waitingSince = it }
            waitSeconds = (now - start) / 1000L
            if (now < wifiUntil) wifiWhileWaiting = true
            return Hint.WAITING
        }
        waitingSince = null
        wifiWhileWaiting = false
        if (recovered) {
            recoveredUntil = now + 2_000L
            wifiUntil = 0L
        }
        return when {
            now < wifiUntil -> Hint.WIFI
            now < recoveredUntil -> Hint.RECOVERED
            seatRemainingMs > 0L -> Hint.SEAT.also { seatSince = now }
            else -> Hint.NONE
        }
    }
}
