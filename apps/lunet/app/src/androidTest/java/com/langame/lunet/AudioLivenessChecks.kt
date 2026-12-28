package com.langame.lunet

internal fun verifyAudioPlaybackLiveness() {
    val second = 1_000_000_000L
    fun AudioPlaybackLiveness.observe(time: Long, input: Boolean = false, decoder: Boolean = false,
        writer: Boolean = false, submitted: Long = 0, decoded: Long = 0, written: Long = 0, played: Long = 0) =
        failure(time, input, decoder, writer, submitted, decoded, written, played)

    val silent = AudioPlaybackLiveness()
    check(silent.observe(0) == null)
    check(silent.observe(300 * second) == null) { "No-packet desktop silence was classified as a receiver failure" }
    check(silent.observe(301 * second, decoder = true, submitted = 1) == null)
    check(silent.observe(302 * second, submitted = 1, decoded = 960, written = 960, played = 960) == null)
    check(silent.observe(900 * second, submitted = 1, decoded = 960, written = 960, played = 960) == null) {
        "Drained audio followed by silence was classified as stalled playback"
    }
    check(silent.observe(901 * second, decoder = true, submitted = 2, decoded = 960, written = 960, played = 960) == null)
    check(silent.observe(916 * second, decoder = true, submitted = 2, decoded = 960, written = 960, played = 960)
        ?.contains("解码输出") == true) { "Earlier playback hid a later decoder stall" }

    val input = AudioPlaybackLiveness()
    check(input.observe(0, input = true) == null)
    check(input.observe(15 * second, input = true)?.contains("解码提交") == true)
    val writer = AudioPlaybackLiveness()
    check(writer.observe(0, writer = true, submitted = 1, decoded = 960) == null)
    check(writer.observe(15 * second, writer = true, submitted = 1, decoded = 960)?.contains("写入") == true)
    val playback = AudioPlaybackLiveness()
    check(playback.observe(0, submitted = 1, decoded = 960, written = 960) == null)
    check(playback.observe(15 * second, submitted = 1, decoded = 960, written = 960)?.contains("播放头") == true)

    val progressing = AudioPlaybackLiveness()
    for (index in 0L..30) {
        // Progress is counted in frames, including perfectly silent PCM, not nonzero samples.
        check(progressing.observe(index * 14 * second, decoder = true, writer = true,
            submitted = index + 2, decoded = (index + 1) * 960,
            written = (index + 1) * 960, played = index * 960) == null)
    }
    check(progressing.observe(435 * second, decoder = true, writer = true,
        submitted = 32, decoded = 31 * 960, written = 31 * 960, played = 30 * 960)?.contains("播放头") == true)
}
