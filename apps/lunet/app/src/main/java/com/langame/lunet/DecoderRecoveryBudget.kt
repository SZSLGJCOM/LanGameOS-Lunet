package com.langame.lunet

/** A successful frame ends one attempt; it never erases the rolling failure budget. */
internal class DecoderRecoveryBudget {
    private val attempts = ArrayDeque<Long>()
    private var deadline = 0L
    fun begin(now: Long): Boolean {
        while (attempts.isNotEmpty() && now - attempts.first() >= WINDOW_NANOS) attempts.removeFirst()
        if (attempts.size >= 3) return false
        attempts.addLast(now); deadline = now + 8_000_000_000L
        return true
    }
    fun presented() { deadline = 0 }
    fun transportInterrupted() { deadline = 0 }
    fun expired(now: Long): Boolean = deadline != 0L && now >= deadline
    val count: Int get() = attempts.size
    companion object { private const val WINDOW_NANOS = 60_000_000_000L }
}
