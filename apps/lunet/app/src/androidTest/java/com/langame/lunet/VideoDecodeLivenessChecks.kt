package com.langame.lunet

internal fun verifyVideoDecodeLiveness() {
    val second = 1_000_000_000L
    val decoder = VideoDecodeLiveness()
    decoder.checkProgress(60 * second) // No submitted work: no decoder failure.
    decoder.submitted(60 * second)
    for (elapsed in 1L..14L) {
        decoder.submitted((60 + elapsed) * second)
        decoder.checkProgress((60 + elapsed) * second)
    }
    check(runCatching { decoder.checkProgress(75 * second) }.exceptionOrNull() is VideoDecodeStall) {
        "Continuing input admission hid a decoder that never produced output"
    }
    decoder.decoded()
    decoder.checkProgress(100 * second) // Delayed Surface callbacks are not decoder failure.
    decoder.submitted(100 * second)
    decoder.checkProgress(114 * second)
    decoder.decoded()
    decoder.submitted(114 * second)
    decoder.checkProgress(128 * second)
    decoder.reset() // Configuration or transport owner changed.
    decoder.checkProgress(200 * second)
    decoder.submitted(200 * second)
    check(runCatching { decoder.checkProgress(215 * second) }.exceptionOrNull() is VideoDecodeStall)
}
