package com.langame.lunet

import java.io.IOException
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Test

class HeroArtPrefetchTest {
    private class Clock : HeroClock {
        val tasks = mutableListOf<Runnable>()
        val cancelled = mutableListOf<Runnable>()
        override fun postDelayed(delayMs: Long, task: Runnable) { tasks += task }
        override fun cancel(task: Runnable) { tasks.remove(task); cancelled += task }
        fun settle() { val ready = tasks.toList(); tasks.clear(); ready.forEach(Runnable::run) }
    }
    private class Queue : Executor {
        val tasks = mutableListOf<Runnable>()
        override fun execute(task: Runnable) { tasks += task }
        fun drain() { val ready = tasks.toList(); tasks.clear(); ready.forEach(Runnable::run) }
    }

    @Test fun sameSelectionDoesNotRepeatBeforeOrAfterCompletion() {
        val clock = Clock(); val calls = mutableListOf<String>()
        val prefetch = HeroArtPrefetch(clock, { true }) { id -> calls += id; AutoCloseable {} }
        prefetch.select("42"); prefetch.select("42"); clock.settle()
        prefetch.select("42"); clock.settle()
        assertEquals(listOf("42"), calls)
    }

    @Test fun switchingCancelsOldWorkAndIgnoresLateSameKeyRunnable() {
        val clock = Clock(); val calls = mutableListOf<String>(); val closed = mutableListOf<String>()
        val prefetch = HeroArtPrefetch(clock, { true }) { id -> calls += id; AutoCloseable { closed += id } }
        prefetch.select("A"); val stale = clock.tasks.single()
        prefetch.select("B"); prefetch.select("A"); stale.run()
        assertTrue(calls.isEmpty()); clock.settle()
        prefetch.select("B"); assertEquals(listOf("A"), closed); clock.settle()
        assertEquals(listOf("A", "B"), calls)
    }

    @Test fun focusLossCancelsQueuedAndRunningWorkIdempotently() {
        val clock = Clock(); var allowed = true; var starts = 0; var closes = 0
        val prefetch = HeroArtPrefetch(clock, { allowed }) { starts++; AutoCloseable { closes++ } }
        prefetch.select("42"); allowed = false; prefetch.select("42"); clock.settle()
        assertEquals(0, starts)
        allowed = true; prefetch.select("42"); clock.settle()
        prefetch.cancel(); prefetch.cancel()
        assertEquals(1, starts); assertEquals(1, closes)
    }

    @Test fun eligibilityIsRecheckedAtIdleTime() {
        val clock = Clock(); var allowed = true; var starts = 0
        val prefetch = HeroArtPrefetch(clock, { allowed }) { starts++; AutoCloseable {} }
        prefetch.select("42"); allowed = false; clock.settle()
        assertEquals(0, starts)
    }

    @Test fun launchBlocksSpeculationUntilActualResume() {
        val clock = Clock(); var starts = 0; var closes = 0
        val prefetch = HeroArtPrefetch(clock, { true }) { starts++; AutoCloseable { closes++ } }
        prefetch.select("42"); clock.settle(); prefetch.launch()
        prefetch.select("42"); clock.settle()
        assertEquals(1, starts); assertEquals(1, closes)
        prefetch.resume(); prefetch.select("42"); clock.settle()
        assertEquals(2, starts)
    }

    @Test fun failedWarmIsSilentAndNotRetriedForSameSelection() {
        val clock = Clock(); var attempts = 0
        val prefetch = HeroArtPrefetch(clock, { true }) { attempts++; throw IOException("optional art") }
        prefetch.select("42"); clock.settle(); prefetch.select("42"); clock.settle()
        assertEquals(1, attempts)
    }

    @Test fun localOrAbsentSelectionStartsNothing() {
        val clock = Clock(); var starts = 0
        val prefetch = HeroArtPrefetch(clock, { true }) { starts++; AutoCloseable {} }
        prefetch.select(null); clock.settle()
        assertEquals(0, starts)
    }

    @Test fun closeDuringStartRetiresReturnedHandle() {
        val clock = Clock(); var closes = 0
        lateinit var prefetch: HeroArtPrefetch
        prefetch = HeroArtPrefetch(clock, { true }) { prefetch.launch(); AutoCloseable { closes++ } }
        prefetch.select("42"); clock.settle()
        assertEquals(1, closes)
    }

    @Test fun queuedForegroundWorkSuppressesSpeculativeFetch() {
        val visible = Queue(); val idle = Queue(); val work = CoverArtWork(visible, idle)
        var foreground = 0; var prefetch = 0
        work.execute { foreground++ }; work.prefetch { prefetch++ }; idle.drain()
        assertEquals(0, prefetch); visible.drain()
        work.prefetch { prefetch++ }; idle.drain()
        assertEquals(1, foreground); assertEquals(1, prefetch)
    }

    @Test fun foregroundCancelsQueuedSpeculationWithoutWaiting() {
        val visible = Queue(); val idle = Queue(); val work = CoverArtWork(visible, idle)
        var prefetch = 0; var shown = false
        work.prefetch { prefetch++ }; work.execute { shown = true }
        visible.drain(); idle.drain()
        assertTrue(shown); assertEquals(0, prefetch)
    }

    @Test fun staleHandleCannotCancelReplacement() {
        val idle = Queue(); val work = CoverArtWork(Queue(), idle); val calls = mutableListOf<String>()
        val old = work.prefetch { calls += "A" }; work.prefetch { calls += "B" }
        old.close(); idle.drain()
        assertEquals(listOf("B"), calls)
    }

    @Test fun failedSpeculationDoesNotPoisonFormalWork() {
        val visible = Queue(); val idle = Queue(); val work = CoverArtWork(visible, idle)
        val cache = Files.createTempFile("lunet-cover-control", ".txt").toFile()
        try {
            cache.writeText("existing")
            work.prefetch { throw IOException("failed download") }; idle.drain()
            assertEquals("existing", cache.readText())
            work.execute { cache.writeText("formal image") }; visible.drain()
            assertEquals("formal image", cache.readText())
        } finally { cache.delete() }
    }

    @Test fun launchForegroundCompletesWhileCancelledIoHasNotReturned() {
        val visible = Executors.newFixedThreadPool(1); val idle = Executors.newFixedThreadPool(1)
        val entered = CountDownLatch(1); val release = CountDownLatch(1); val finished = CountDownLatch(1)
        val foregroundDone = CountDownLatch(1); val cache = Files.createTempFile("lunet-prefetch-io", ".txt").toFile()
        try {
            cache.writeText("original")
            val work = CoverArtWork(visible, idle)
            work.prefetch { cancelled ->
                entered.countDown()
                // Model a transport whose blocking read does not honour interruption immediately.
                var released = false
                while (!released) {
                    try { released = release.await(2, TimeUnit.SECONDS) } catch (_: InterruptedException) { }
                }
                if (!cancelled()) cache.writeText("stale speculative image")
                finished.countDown()
            }
            assertTrue(entered.await(2, TimeUnit.SECONDS))
            work.execute { cache.writeText("formal image"); foregroundDone.countDown() }
            assertTrue("foreground must not join speculative I/O", foregroundDone.await(2, TimeUnit.SECONDS))
            assertEquals(1L, finished.count)
            release.countDown(); assertTrue(finished.await(2, TimeUnit.SECONDS))
            assertEquals("formal image", cache.readText())
        } finally { release.countDown(); visible.shutdownNow(); idle.shutdownNow(); cache.delete() }
    }

    @Test fun unavailableBackgroundExecutorCannotBreakForeground() {
        val idle = Executors.newFixedThreadPool(1); idle.shutdownNow()
        val visible = Queue(); val work = CoverArtWork(visible, idle); var shown = false
        work.prefetch { fail("rejected task must not run") }.close()
        work.execute { shown = true }; visible.drain()
        assertTrue(shown)
    }
}
