package com.langame.lunet

import com.langame.lunet.StreamResponse.Marker.*
import org.junit.Assert.*
import org.junit.Test

class StreamResponseTest {
    private val ms = 1_000_000L
    private val run = StreamResponse()
    private fun frame(time: Long, marker: StreamResponse.Marker, request: Long = time - 1) =
        run.observe(marker, request * ms, time * ms)

    private fun arm(at: Long) {
        frame(at - 20, DARK)
        frame(at - 10, DARK)
        assertTrue(run.ready(at * ms))
    }

    @Test fun recognisesTargetAfterCompressionAndRejectsOtherFrames() {
        val tiles = intArrayOf(0x12d7dc, 0xfdfaf8, 0x0c0d01, 0x020305, 0xde0de0)
        assertEquals(DARK, StreamResponse.classify(tiles))
        tiles[2] = 0xffffff
        assertEquals(BRIGHT, StreamResponse.classify(tiles))
        for (i in tiles.indices) {
            val changed = tiles.copyOf()
            changed[i] = 0x909090
            assertEquals(UNKNOWN, StreamResponse.classify(changed))
        }
        assertEquals(UNKNOWN, StreamResponse.classify(IntArray(5)))
        assertEquals(UNKNOWN, StreamResponse.classify(IntArray(0)))
    }

    @Test fun twoRecentDarkReceiptsAreRequired() {
        frame(1, DARK)
        assertFalse(run.ready(5 * ms))
        frame(201, DARK)
        assertFalse(run.ready(205 * ms))
        frame(207, DARK)
        assertTrue(run.ready(210 * ms))
        assertFalse(run.ready(400 * ms))
        frame(410, UNKNOWN)
        frame(417, DARK)
        assertFalse(run.ready(420 * ms))
    }

    @Test fun callbackTimeEndsEachSampleAndHeldButtonsAreCountedOnce() {
        repeat(20) { index ->
            val at = 500L * (index + 1)
            arm(at)
            run.button(true, at * ms)
            run.button(true, (at + 1) * ms)
            frame(at + 5, DARK, at - 2)
            frame(at + 21 + index, BRIGHT, at + 10)
            frame(at + 55, BRIGHT)
            run.button(false, (at + 60) * ms)
        }
        assertEquals(StreamResponse.Report(20, 20, 30.0, 39.0), run.finish())
    }

    @Test fun shortPressCanReturnAfterReleaseButNeedsAnotherNeutralBeforeRearming() {
        arm(100)
        run.button(true, 100 * ms)
        run.button(false, 112 * ms)
        frame(121, BRIGHT)
        assertFalse(run.ready(125 * ms))
        frame(132, DARK)
        assertFalse(run.ready(136 * ms))
        assertEquals(StreamResponse.Report(1, 1, null, null), run.finish())
    }

    @Test fun overlappingPressTimeoutAndInFlightBrightCannotProducePairs() {
        arm(100)
        run.button(true, 100 * ms)
        frame(111, BRIGHT, 99)
        frame(125, BRIGHT)
        run.button(false, 130 * ms)
        arm(200)
        run.button(true, 200 * ms)
        run.button(false, 205 * ms)
        run.button(true, 220 * ms)
        frame(233, BRIGHT)
        run.button(false, 240 * ms)
        arm(400)
        run.button(true, 400 * ms)
        frame(901, BRIGHT)
        assertEquals(StreamResponse.Report(4, 0, null, null), run.finish())
    }

    @Test fun aMissSuppressesPercentilesEvenWithTwentyPairs() {
        repeat(21) { index ->
            val at = 700L * (index + 1)
            arm(at)
            run.button(true, at * ms)
            if (index == 20) frame(at + 14, UNKNOWN)
            frame(at + 27, BRIGHT)
            run.button(false, (at + 50) * ms)
        }
        assertEquals(StreamResponse.Report(21, 20, null, null), run.finish())
    }
}
