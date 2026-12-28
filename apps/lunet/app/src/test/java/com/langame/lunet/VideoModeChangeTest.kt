package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class VideoModeChangeTest {
    private val original = VideoTarget("video/avc", 1920, 1080, 60, 1)
    private val next = VideoTarget("video/hevc", 2560, 1440, 60, 1)

    @Test fun sameSessionNeedsExactPresentedFormatBeforeConfirmation() {
        val change = VideoModeChange(7, 11, 13, original)
        assertFalse(change.presented(7, next))
        assertEquals(VideoModeChange.Action.WAIT_FOR_FRAME, change.accept(11, 13, next))
        assertTrue(change.waitingForFrame)
        assertFalse(change.presented(7, null))
        assertFalse(change.presented(7, original))
        assertFalse(change.presented(7, next.copy(mime = "video/avc")))
        assertFalse(change.presented(7, next.copy(numerator = 30)))
        assertFalse(change.presented(7, next.copy(mediaProfile = HDR_PROFILE)))
        assertTrue(change.presented(7, next))
    }

    @Test fun eitherSessionIdChangingRequiresANewPlaybackOwnerEvenAtTheSameResolution() {
        for ((video, audio) in listOf(9L to 13L, 11L to 0L, 11L to 14L, Long.MIN_VALUE to 16L)) {
            val change = VideoModeChange(7, 11, 13, original)
            assertEquals(VideoModeChange.Action.RECONNECT, change.accept(video, audio, original))
            assertFalse(change.presented(7, original))
            assertFalse(change.presented(8, null))
            assertTrue(change.presented(9, original))
        }
    }

    @Test fun capOnlyReplyDoesNotClaimANewVideoFrame() {
        val change = VideoModeChange(7, 11, 0, original)
        assertEquals(VideoModeChange.Action.SAME_MODE, change.accept(11, 0, original))
        assertFalse(change.waitingForFrame)
        assertFalse(change.presented(7, original))
    }
}
