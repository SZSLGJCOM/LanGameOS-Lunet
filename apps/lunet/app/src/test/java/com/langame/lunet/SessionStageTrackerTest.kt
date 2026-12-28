package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class SessionStageTrackerTest {
    @Test
    fun memorySnapshotExcludesUnrelatedAndSimilarlyNamedCounters() {
        val lines = sequenceOf(
            "MemTotal:   42000 kB", "MemAvailable:    1200 kB", "ShmemHugePages: 32 kB",
            "Shmem: 55 kB", "SwapFree:    0 kB", "Unevictable:      40 kB",
        )
        assertEquals("MemAvailable: 1200 kB | Shmem: 55 kB | SwapFree: 0 kB | Unevictable: 40 kB",
            SessionStageTracker.memoryCounters(lines))
    }

    @Test
    fun recordsTimelineComputesLowestMemoryAndFormatsSummary() {
        val tracker = SessionStageTracker(maxEvents = 16, startMs = 1000L)
        tracker.record("session_start", nowMs = 1000L, detail = "type=steam direct=true")
        tracker.record("first_frame", nowMs = 4500L, detail = "first_present_ms=3500", fps = 60)
        tracker.record("memory_trim", nowMs = 9200L, detail = "level=10", memAvailMb = 740L, thermalTier = "Warm")
        tracker.record("memory_trim", nowMs = 12000L, detail = "level=15", memAvailMb = 410L, thermalTier = "Hot")

        assertEquals("memory_trim", tracker.lastStage())
        assertEquals(410L, tracker.lowestMemAvailMb())

        val summary = tracker.formatSummary()
        assertTrue(summary.contains("终态=memory_trim"))
        assertTrue(summary.contains("耗时=11000ms"))
        assertTrue(summary.contains("最低可用内存=410MB"))
        assertTrue(summary.contains("first_frame@3500ms 60fps"))

        val jsonl = tracker.toJsonl()
        val lines = jsonl.trim().lines()
        assertEquals(4, lines.size)
        assertTrue(lines[0].contains("\"stage\":\"session_start\""))
        assertTrue(lines[3].contains("\"mem_avail_mb\":410"))
        assertTrue(lines[3].contains("\"thermal_tier\":\"Hot\""))
    }

    @Test
    fun enforcesBoundWhilePreservingInitialEventAndWritesJsonlFile() {
        val tracker = SessionStageTracker(maxEvents = 4, startMs = 100L)
        tracker.record("session_start", nowMs = 100L, detail = "boot")
        for (i in 1..6) {
            tracker.record("step_$i", nowMs = 100L + i * 50L)
        }
        val snap = tracker.snapshot()
        assertEquals(4, snap.size)
        assertEquals("session_start", snap.first().stage)
        assertEquals("step_6", snap.last().stage)

        val tmpDir = kotlin.io.path.createTempDirectory("lunet-stage-test").toFile()
        try {
            val out = File(tmpDir, "nested/session-events.jsonl")
            tracker.writeToFile(out)
            tracker.record("resume", nowMs = 30_000L)
            tracker.writeToFile(out)
            assertTrue(out.isFile)
            val content = out.readText(Charsets.UTF_8)
            assertFalse(content.isBlank())
            assertEquals(4, content.trim().lines().size)
            assertTrue(content.trim().lines().last().contains("resume"))
            assertEquals(listOf(out), out.parentFile?.listFiles()?.toList())
        } finally {
            tmpDir.deleteRecursively()
        }
    }
}
