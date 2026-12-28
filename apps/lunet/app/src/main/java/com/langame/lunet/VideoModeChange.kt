package com.langame.lunet

/** One UI-owned negotiation. A host reply is an offer, not a decoder presentation receipt. */
internal class VideoModeChange(private val generation: Long, private val videoId: Long, private val audioId: Long,
    private val previous: VideoTarget?) {
    enum class Action { RECONNECT, WAIT_FOR_FRAME, SAME_MODE }

    private var expected: VideoTarget? = null
    private var reconnect = false
    val waitingForFrame get() = expected != null

    fun accept(nextVideoId: Long, nextAudioId: Long, target: VideoTarget): Action {
        reconnect = videoId != nextVideoId || audioId != nextAudioId
        if (!reconnect && previous == target) return Action.SAME_MODE
        expected = target
        return if (reconnect) Action.RECONNECT else Action.WAIT_FOR_FRAME
    }

    fun presented(owner: Long, rendered: VideoTarget?): Boolean =
        rendered != null && expected == rendered && (!reconnect || owner != generation)
}
