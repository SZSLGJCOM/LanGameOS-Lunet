package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StreamDirectTouchTest {
    @Test
    fun onlyAnAuthorizedMouseCanControlThePicture() {
        val direct = StreamInputMode.DIRECT
        assertEquals(StreamInputBinding.PENDING, streamInputBinding(direct, false, 18))
        assertEquals(StreamInputBinding.PENDING, streamInputBinding(direct, true, 2))
        assertEquals(StreamInputBinding.REVOKED, streamInputBinding(direct, true, 16))
        assertEquals(StreamInputBinding.REVOKED, streamInputBinding(direct, true, 20))
        assertEquals(StreamInputBinding.READY, streamInputBinding(direct, true, 18))
    }

    @Test
    fun letterboxRejectsTapsAndOnlyAnExistingDragMayReachTheEdge() {
        fun point(x: Float, y: Float, clamp: Boolean = false) =
            streamTouchPoint(x, y, 240f, 0f, 1920f, 1080f, clamp)
        assertNull(point(239f, 100f))
        assertNull(point(2160f, 1079f))
        assertNull(point(240f, 1080f))
        assertEquals(StreamTouchPoint(0, 0), point(240f, 0f))
        assertEquals(StreamTouchPoint(32768, 32768), point(1200f, 540f))
        assertEquals(StreamTouchPoint(65535, 0), point(2260f, -50f, true))
    }

    @Test
    fun croppedOrZoomedCoordinatesReferToTheCompletePicture() {
        assertEquals(StreamTouchPoint(16384, 49151), streamTouchPoint(0f, 600f, -500f, -300f, 2000f, 1200f))
        assertNull(streamTouchPoint(0f, 0f, 0f, 0f, 0f, 800f))
        assertNull(streamTouchPoint(Float.NaN, 0f, 0f, 0f, 1280f, 720f))
    }

    private val events = mutableListOf<String>()
    private var allowed = true
    private val touch = StreamDirectTouch(
        { x, y -> events += "move $x $y"; allowed },
        { down -> events += if (down) "press" else "release" },
        { events += "click" },
    )

    @Test
    fun aTapPositionsBeforeClickingAndADeniedMoveNeverClicks() {
        touch.tap(StreamTouchPoint(200, 400))
        touch.tap(null)
        allowed = false
        touch.tap(StreamTouchPoint(350, 550))
        assertEquals(listOf("move 200 400", "click", "move 350 550"), events)
    }

    @Test
    fun swipingMovesWithoutSelectingEvenWhenTheFingerPauses() {
        touch.begin(StreamTouchPoint(5, 9))
        touch.move(StreamTouchPoint(32, 90))
        assertFalse(touch.tapPending)
        touch.hold()
        touch.move(StreamTouchPoint(42, 95))
        touch.cancel()
        assertEquals(listOf("move 32 90", "move 42 95"), events)
    }

    @Test
    fun aDeniedMoveCannotTurnIntoALateHoldOrResumeAfterReauthorization() {
        touch.begin(StreamTouchPoint(5, 9))
        allowed = false
        touch.move(StreamTouchPoint(30, 40))
        allowed = true
        touch.hold()
        touch.move(StreamTouchPoint(50, 60))
        assertFalse(touch.tapPending)
        assertEquals(listOf("move 30 40"), events)
    }

    @Test
    fun aDragStartsAtTheOriginalPositionAndIsReleasedOnlyOnce() {
        touch.begin(StreamTouchPoint(5, 9))
        touch.hold()
        touch.move(StreamTouchPoint(32, 90))
        assertTrue(touch.pressed)
        touch.move(StreamTouchPoint(32, 90))
        touch.cancel()
        touch.cancel()
        assertFalse(touch.pressed)
        assertEquals(listOf("move 5 9", "press", "move 32 90", "release"), events)
    }

    @Test
    fun cancelledAndOutOfPictureHoldsCannotPress() {
        touch.begin(StreamTouchPoint(5, 9))
        touch.cancel()
        touch.hold()
        touch.begin(null)
        touch.move(StreamTouchPoint(300, 40))
        assertTrue(events.isEmpty())
        touch.begin(StreamTouchPoint(18, 77))
        touch.hold()
        touch.hold()
        allowed = false
        touch.move(StreamTouchPoint(33, 80))
        assertEquals(listOf("move 18 77", "press", "move 33 80", "release"), events)
        assertFalse(touch.pressed)
    }
}
