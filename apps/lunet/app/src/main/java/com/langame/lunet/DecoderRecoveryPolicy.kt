package com.langame.lunet

import java.util.concurrent.CancellationException

internal enum class DecoderFailureClass { TRANSIENT, RECOVERABLE, RECLAIMED, FATAL, NO_OUTPUT }

internal fun classifyDecoderFailure(transient: Boolean, recoverable: Boolean, reclaimed: Boolean): DecoderFailureClass = when {
    reclaimed -> DecoderFailureClass.RECLAIMED
    transient -> DecoderFailureClass.TRANSIENT
    recoverable -> DecoderFailureClass.RECOVERABLE
    else -> DecoderFailureClass.FATAL
}

/** Retry the exact API call while it owns its buffer index. Restarting the whole
 * playback turn could lose an acquired input/output buffer or submit a frame twice. */
internal fun <T> retryTransientDecoderOperation(
    cancelled: () -> Boolean,
    transient: (Exception) -> Boolean,
    waitMillis: (Long) -> Unit,
    observed: (Exception) -> Unit = {},
    operation: () -> T,
): T {
    var retries = 0
    while (true) {
        if (cancelled()) throw CancellationException(uiText(R.string.video_decode_cancelled))
        try { return operation() } catch (failure: Exception) {
            if (!transient(failure) || retries == 3) throw failure
            if (retries == 0) observed(failure)
            // At most 21 ms of waiting per operation; a persistent fault enters
            // the bounded rebuild rather than holding the playback worker.
            waitMillis(3L shl retries)
            retries++
        }
    }
}

/** One same-candidate restart per exact target in a session; the global rolling
 * recovery budget still bounds all rebuilds, including successful short retries. */
internal class DecoderRecoveryPolicy {
    private val restarted = mutableSetOf<String>()
    fun reuseCandidate(key: String, failure: DecoderFailureClass): Boolean = when (failure) {
        DecoderFailureClass.TRANSIENT, DecoderFailureClass.RECOVERABLE, DecoderFailureClass.RECLAIMED -> restarted.add(key)
        DecoderFailureClass.FATAL, DecoderFailureClass.NO_OUTPUT -> false
    }
}

internal class DecoderOutputProgress {
    private var started: Long? = null
    private var previous: Long? = null
    private var reported = false
    fun reset() { started = null; previous = null; reported = false }
    fun decoded(now: Long): Boolean {
        if (previous?.let { now < it || now - it > 1_000_000_000L } == true) reset()
        if (started == null) started = now
        previous = now
        if (reported || now - requireNotNull(started) < 30_000_000_000L) return false
        reported = true
        return true
    }
}
