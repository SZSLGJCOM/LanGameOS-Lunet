package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class TypingFrameTest {
    private val bounds = TypingBounds(2400, 394, 1920, 1080)

    @Test fun bottomLineMovesAboveKeyboardWithoutSqueezing() {
        val scale = bounds.initialScale(1f)
        assertTrue(scale > 1f)
        for (x in listOf(.01f, .35f, .72f, .99f)) for (y in listOf(.01f, .5f, .87f, .99f)) {
            val frame = bounds.at(CaretHit(x, y), scale)
            assertTrue(frame.left + x * 1920 * scale in 0f..2400f)
            assertTrue(frame.top + y * 1080 * scale in 0f..394f)
        }
        val frame = bounds.at(CaretHit(.5f, .87f), scale)
        assertEquals(197f, frame.top + .87f * 1080 * scale, .1f)
    }

    @Test fun typingIsSteadyUntilTheCaretApproachesAnEdge() {
        val frame = bounds.at(CaretHit(.34f, .44f), 2f)
        assertSame(frame, bounds.follow(frame, CaretHit(.38f, .45f)))
        val next = bounds.follow(frame, CaretHit(.69f, .83f))
        assertEquals(197f, next.top + .83f * 2160, .1f)
        assertTrue(next.left < frame.left && next.top < frame.top)
    }

    @Test fun manualPanAndPinchKeepFocusAndClampAtEdges() {
        val start = bounds.at(CaretHit(.5f, .5f), 2f)
        val pan = bounds.move(start, 1104f, 197f, 1204f, 215f, 1f)
        assertEquals(start.left + 100f, pan.left, .1f)
        val zoom = bounds.move(pan, 1204f, 215f, 1204f, 215f, 1.5f)
        assertEquals(1204f, zoom.left + 960 * zoom.scale, .1f)
        assertEquals(215f, zoom.top + 540 * zoom.scale, .1f)
        val far = bounds.move(zoom, 0f, 0f, -50000f, 50000f, 10f)
        assertTrue(far.left + 1920 * far.scale >= 2200 && far.top <= 32)
        assertEquals(4f, far.scale, 0f)
    }
}
