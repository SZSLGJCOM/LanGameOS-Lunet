package com.langame.lunet

/** Input admission is not decoder progress. Only real output ends this wait;
 * Surface callback delivery is deliberately not used as a decoder clock. */
internal class VideoDecodeLiveness {
    private var waitingSince: Long? = null

    fun submitted(now: Long) {
        if (waitingSince == null) waitingSince = now
    }

    fun decoded() { waitingSince = null }
    fun reset() { waitingSince = null }

    fun checkProgress(now: Long) {
        if (waitingSince?.let { now - it >= PlaybackIdleWatchdog.TIMEOUT } == true) {
            throw VideoDecodeStall()
        }
    }
}

internal class VideoDecodeStall : IllegalStateException(uiText(R.string.video_no_output))
