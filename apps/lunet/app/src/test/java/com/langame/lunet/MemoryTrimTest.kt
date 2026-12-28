package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Test

class MemoryTrimTest {
    @Test
    fun slightPressureKeepsArtwork() {
        assertEquals(MemoryTrim.Ignore, MemoryTrim.from(5))
    }

    @Test
    fun runningLowAndCriticalPausePrefetch() {
        for (level in listOf(10, 15)) {
            assertEquals(MemoryTrim.RunningLow, MemoryTrim.from(level))
        }
    }

    @Test
    fun hidingTheUiAndEnteringTheBackgroundReleaseArtworkWithoutReportingPressure() {
        for (level in listOf(20, 40, 60, 80)) {
            assertEquals(MemoryTrim.Background, MemoryTrim.from(level))
        }
    }
}
