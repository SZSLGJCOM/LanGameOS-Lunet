package com.langame.lunet

/** Deadlines apply to work waiting inside the receiver, never absence of host audio. */
internal class AudioPlaybackLiveness {
    private class Stage {
        private var waitingSince: Long? = null
        private var previousProgress = 0L
        fun reset() { waitingSince = null }

        fun stalled(nowNanos: Long, pending: Boolean, progress: Long): Boolean {
            require(progress >= 0)
            if (!pending) waitingSince = null
            else if (waitingSince == null || previousProgress != progress) waitingSince = nowNanos
            previousProgress = progress
            return waitingSince?.let { nowNanos - it >= STALL_NANOS } == true
        }
    }
    private val input = Stage()
    private val decoder = Stage()
    private val writer = Stage()
    private val playback = Stage()

    fun reset() { input.reset(); decoder.reset(); writer.reset(); playback.reset() }

    fun failure(nowNanos: Long, inputPending: Boolean, decoderPending: Boolean, writePending: Boolean,
        submittedPackets: Long, decodedFrames: Long, writtenFrames: Long, playedFrames: Long): String? {
        val inputStalled = input.stalled(nowNanos, inputPending, submittedPackets)
        val decoderStalled = decoder.stalled(nowNanos, decoderPending, decodedFrames)
        val writerStalled = writer.stalled(nowNanos, writePending, writtenFrames)
        val playbackStalled = playback.stalled(nowNanos, writtenFrames > playedFrames, playedFrames)
        return when {
            playbackStalled -> uiText(R.string.video_audio_playhead_stalled)
            writerStalled -> uiText(R.string.video_audio_writer_stalled)
            decoderStalled -> uiText(R.string.video_audio_decoder_stalled)
            inputStalled -> uiText(R.string.video_audio_input_stalled)
            else -> null
        }
    }

    companion object { private const val STALL_NANOS = 15_000_000_000L }
}
