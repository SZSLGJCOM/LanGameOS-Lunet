package com.langame.lunet

import java.util.concurrent.CancellationException

internal fun verifyDecoderRecoveryPolicy() {
    check(classifyDecoderFailure(true, false, false) == DecoderFailureClass.TRANSIENT)
    check(classifyDecoderFailure(false, true, false) == DecoderFailureClass.RECOVERABLE)
    check(classifyDecoderFailure(true, true, true) == DecoderFailureClass.RECLAIMED)
    check(classifyDecoderFailure(false, false, false) == DecoderFailureClass.FATAL)
    val policy = DecoderRecoveryPolicy()
    check(policy.reuseCandidate("codec:1080p", DecoderFailureClass.RECOVERABLE))
    check(!policy.reuseCandidate("codec:1080p", DecoderFailureClass.RECOVERABLE))
    check(policy.reuseCandidate("codec:720p", DecoderFailureClass.RECOVERABLE))
    check(!policy.reuseCandidate("other", DecoderFailureClass.FATAL))
    check(!policy.reuseCandidate("other", DecoderFailureClass.NO_OUTPUT))
    val delays = mutableListOf<Long>()
    var attempts = 0
    var observations = 0
    val result = retryTransientDecoderOperation(cancelled = { false }, transient = { true },
        waitMillis = { delays += it }, observed = { observations++ }) {
        attempts++; if (attempts < 4) error("temporary resource contention") else 17
    }
    check(result == 17 && attempts == 4 && observations == 1 && delays == listOf(3L, 6L, 12L))
    attempts = 0
    val original = IllegalStateException("still unavailable")
    val exhausted = runCatching {
        retryTransientDecoderOperation(cancelled = { false }, transient = { true }, waitMillis = {}) {
            attempts++; throw original
        }
    }.exceptionOrNull()
    check(exhausted === original && attempts == 4)
    var stopped = false
    val cancelled = runCatching {
        retryTransientDecoderOperation(cancelled = { stopped }, transient = { true }, waitMillis = { stopped = true }) {
            throw original
        }
    }.exceptionOrNull()
    check(cancelled is CancellationException)
    attempts = 0
    val fatal = runCatching {
        retryTransientDecoderOperation(cancelled = { false }, transient = { false }, waitMillis = { error("must not wait") }) {
            attempts++; throw original
        }
    }.exceptionOrNull()
    check(fatal === original && attempts == 1)

    val history = DecoderExperienceHistory()
    history.observe(DecoderExperience("build-A:codec:1080p", 100, DecoderFailureClass.FATAL, "driver failed"))
    check(history.penalty("build-A:codec:1080p", 101) == 2)
    history.observe(DecoderExperience("build-A:codec:1080p", 101, DecoderFailureClass.TRANSIENT, "resource contention"))
    check(history.penalty("build-A:codec:1080p", 102) == 2 && history.snapshot().single().observations == 2)
    check(history.penalty("build-B:codec:1080p", 101) == 0)
    check(history.penalty("build-A:codec:720p", 101) == 0)
    check(history.penalty("build-A:codec:1080p", 99) == 0)
    check(history.penalty("build-A:codec:1080p", DecoderExperienceHistory.MAX_AGE_MILLIS + 101) == 0)
    history.observe(DecoderExperience("build-A:codec:1080p", 102, null, "stable progress"))
    check(history.penalty("build-A:codec:1080p", 103) == 0)
    for (index in 0..70) history.observe(DecoderExperience("$index", 103, DecoderFailureClass.RECLAIMED, "resource reclaimed"))
    check(history.snapshot().size == 64 && history.penalty("70", 104) == 0)

    val output = DecoderOutputProgress()
    for (second in 0L..29) check(!output.decoded(second * 1_000_000_000))
    check(output.decoded(30_000_000_000)); check(!output.decoded(31_000_000_000))
    check(!output.decoded(40_000_000_000))
    for (second in 41L..69) check(!output.decoded(second * 1_000_000_000))
    check(output.decoded(70_000_000_000))
    output.reset(); check(!output.decoded(71_000_000_000))
}
