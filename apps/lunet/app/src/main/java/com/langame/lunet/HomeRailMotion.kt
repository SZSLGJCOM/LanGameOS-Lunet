package com.langame.lunet

/** A single move reveals the game immediately. Repeated moves replace one pending reveal. */
internal class HomeRailMotion {
    private var lastMoveMs: Long? = null
    private var pending: (() -> Unit)? = null
    val browsing: Boolean get() = pending != null

    fun select(nowMs: Long, onBrowse: () -> Unit, onSettled: () -> Unit) {
        val previous = lastMoveMs
        lastMoveMs = nowMs
        if (previous != null && nowMs - previous < SETTLE_MS) {
            pending = onSettled
            onBrowse()
        } else {
            pending = null
            onSettled()
        }
    }

    fun settle() {
        val reveal = pending ?: return
        pending = null
        reveal()
    }

    fun cancel() {
        pending = null
        lastMoveMs = null
    }

    companion object {
        /** Long enough to combine held directions, shorter than one card resize. */
        const val SETTLE_MS = 150L
    }
}
