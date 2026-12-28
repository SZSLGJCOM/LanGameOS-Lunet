package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class GameplayWindowTest {
    @Test fun longFramesStayInTheDenominatorAndAtTheTail() {
        val times = LongArray(40) { 10_000 }
        times[37] = 50_000
        times[38] = 70_000
        times[39] = 110_000
        val sample = GameplayWindow.summarize(times)
        assertEquals(40, sample.count)
        assertEquals(600_000L, sample.totalUs)
        assertEquals(66.667, sample.fps, 0.001)
        assertEquals(50_000L, sample.p95Us)
        assertEquals(2, sample.over50Ms)
    }

    @Test fun nearestRankIsComputedOverTheWholeUnorderedWindow() {
        val times = LongArray(31) { (31 - it) * 1_000L }
        val sample = GameplayWindow.summarize(times)
        assertEquals(30_000L, sample.p95Us)
        assertEquals(31_000L, times.first())
    }

    @Test fun shortReattachOrMalformedWindowCannotBecomeAnObservation() {
        for (n in listOf(0, 1, 29, 241)) {
            assertThrows(IllegalArgumentException::class.java) { GameplayWindow.summarize(LongArray(n) { 16_667 }) }
        }
        for (invalid in listOf(0L, -1L, Long.MAX_VALUE)) {
            val times = LongArray(240) { 16_667 }
            times[50] = invalid
            assertThrows(IllegalArgumentException::class.java) { GameplayWindow.summarize(times) }
        }
    }
}
