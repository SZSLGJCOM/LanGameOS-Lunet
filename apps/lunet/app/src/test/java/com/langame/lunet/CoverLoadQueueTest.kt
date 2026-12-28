package com.langame.lunet

import java.io.IOException
import java.util.concurrent.Executor
import org.junit.Assert.*
import org.junit.Test

class CoverLoadQueueTest {
    private class Lane : Executor {
        private val tasks = ArrayDeque<Runnable>()
        override fun execute(command: Runnable) { tasks.addLast(command) }
        fun step() = tasks.removeFirst().run()
        fun idle() = tasks.isEmpty()
    }

    private val io = Lane()
    private val main = Lane()
    private val reads = mutableListOf<String>()
    private val cached = mutableListOf<String>()
    private val received = mutableListOf<String?>()
    private fun queue(hero: Boolean = true) = CoverLoadQueue<String, String>(io, main, newestFirst = hero, read = { id ->
        reads += id
        if (id == "bad") throw IOException()
        "art-$id"
    }, remember = { _, image -> cached += image })

    @Test fun tileAndHeroShareOneReadEvenWhenSecondRequestArrivesAfterDecode() {
        val queue = queue()
        queue.load("1") { received += it }
        assertTrue(reads.isEmpty())
        io.step()
        queue.load("1") { received += it }
        assertTrue(received.isEmpty())
        assertTrue(cached.isEmpty())
        main.step()
        assertEquals(listOf("1"), reads)
        assertEquals(listOf("art-1"), cached)
        assertEquals(listOf("art-1", "art-1"), received)
        assertTrue(io.idle())
        assertFalse(queue.busy)
    }

    @Test fun mostRecentSelectionGoesNextWhilePortraitsKeepShelfOrder() {
        for (hero in listOf(true, false)) {
            val queue = queue(hero)
            reads.clear()
            for (key in listOf("1", "2", "3", "4", "3")) queue.load(key) {}
            repeat(4) { io.step(); main.step() }
            assertEquals(if (hero) listOf("1", "3", "4", "2") else listOf("1", "2", "3", "4"), reads)
            assertFalse(queue.busy)
        }
    }

    @Test fun rebuildingReusesRunningReadWithoutCallingStaleViews() {
        val queue = queue()
        queue.load("1") { fail("stale view") }
        queue.load("2") { fail("offscreen view") }
        io.step()
        queue.cancel()
        queue.load("1") { received += it }
        main.step()
        assertEquals(listOf("art-1"), received)
        assertTrue(io.idle())
        assertFalse(queue.busy)
    }

    @Test fun cancelledResultsStayOutOfMemoryAndFailureDoesNotBlockFollowingArt() {
        val queue = queue(hero = false)
        queue.load("1") { fail("stale view") }
        queue.cancel()
        queue.load("bad") { received += it }
        queue.load("2") { received += it }
        repeat(3) { io.step(); main.step() }
        assertEquals(listOf(null, "art-2"), received)
        assertEquals(listOf("art-2"), cached)
        assertFalse(queue.busy)
    }

    @Test fun cancellingOneOffscreenTileKeepsItsOtherReadersAndSkipsQueuedWork() {
        val queue = CoverLoadQueue<String, String>(io, main, newestFirst = false, parallelism = 2,
            read = { key -> reads += key; "poster-$key" }, remember = { _, image -> cached += image })
        val first = queue.load("1") { fail("detached grid tile") }
        queue.load("1") { received += it }
        queue.load("2") { received += it }
        queue.load("3") { fail("never became visible") }.close()
        first.close()
        io.step()
        io.step()
        assertEquals(listOf("1", "2"), reads)
        assertTrue(io.idle())
        main.step()
        main.step()
        assertEquals(listOf("poster-1", "poster-2"), received)
        assertEquals(received, cached)
        assertTrue(io.idle())
        assertFalse(queue.busy)
    }
}
