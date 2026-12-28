package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CaretDetectorTest {
    private val width = 240
    private val height = 120
    private val paper = 0xffeeeeee.toInt()
    private val ink = 0xff202020.toInt()
    private val frame = IntArray(width * height) { paper }
    private val detector = CaretDetector()

    private fun paint(x: Int, y: Int, w: Int, h: Int, color: Int = ink) {
        for (row in y until y + h) frame.fill(color, row * width + x, row * width + x + w)
    }

    private fun sample(x: Int? = null, y: Int? = null, typing: Boolean = false) =
        detector.detect(frame, width, height, x?.div(width.toFloat()), y?.div(height.toFloat()), typing)

    @Test
    fun blinkAppearsAndDisappearsInTheSameReusedBufferAtTheBottomEdge() {
        assertNull(sample())
        paint(219, 108, 2, 12)
        val expected = CaretHit(220f / width, 114f / height)
        assertEquals(expected, sample())
        assertNull(sample())
        paint(219, 108, 2, 12, paper)
        assertEquals(expected, sample())
    }

    @Test
    fun followsAnInsertedOrDeletedGlyphOnlyDuringTypingNearTheLine() {
        assertNull(sample())
        paint(60, 70, 8, 10)
        paint(62, 72, 4, 6, paper)
        assertEquals(CaretHit(68f / width, 75f / height), sample(60, 75, typing = true))
        paint(60, 70, 8, 10, paper)
        assertEquals(CaretHit(60f / width, 75f / height), sample(68, 75, typing = true))
        paint(60, 70, 8, 10)
        paint(62, 72, 4, 6, paper)
        assertNull(sample(60, 75))
        paint(60, 70, 8, 10, paper)
        assertNull(sample(60, 15, typing = true))
    }

    @Test
    fun simultaneousFlashesNeedAnUnambiguousAnchor() {
        assertNull(sample())
        paint(39, 10, 2, 10)
        paint(39, 90, 2, 10)
        assertNull(sample())
        frame.fill(paper)
        assertEquals(CaretHit(40f / width, 95f / height), sample(43, 96))
    }

    @Test
    fun ignoresSmallCompressionNoiseAndMovingPointerEvenNearTheLastKey() {
        fun arrow(x: Int) {
            for (i in 0..8) paint(x, 60 + i, 1 + i / 2, 1)
        }
        arrow(50)
        assertNull(sample())
        frame.fill(paper)
        arrow(60)
        assertNull(sample(58, 63, typing = true))
        paint(50, 60, 2, 12, 0xffe0e0e0.toInt())
        assertNull(sample())
    }

    @Test
    fun rejectsAnimatedScenesAndKeepsTheNewBaselineForTheNextBlink() {
        assertNull(sample())
        paint(0, 0, width, 50)
        paint(49, 95, 2, 10)
        assertNull(sample(50, 100))
        paint(49, 95, 2, 10, paper)
        assertEquals(CaretHit(50f / width, 100f / height), sample())
    }

    @Test
    fun resetAndAspectChangesNeverCompareUnrelatedFrames() {
        assertNull(sample())
        paint(0, 12, 1, 10)
        detector.reset()
        assertNull(sample())
        for (row in 30..42) frame[row * height] = ink
        assertNull(detector.detect(frame, height, width, null, null, typing = false))
        assertNull(detector.detect(frame, width + 1, height, null, null, typing = true))
    }
}
