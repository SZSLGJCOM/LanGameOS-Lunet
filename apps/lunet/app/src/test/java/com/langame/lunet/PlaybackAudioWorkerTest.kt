package com.langame.lunet

import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class PlaybackAudioWorkerTest {
    private open class Output : PlaybackAudioOutput {
        override fun prepare() {}
        override fun pump(handle: Long, active: () -> Boolean) {}
        override fun suspendForTransport() {}
        override fun resumeAfterTransport() {}
        override fun close() {}
    }

    @Test(timeout = 5_000)
    fun blockedPumpLeavesClockReadableAndFastRecoveryRetiresItsTrack() {
        val pumping = CountDownLatch(1)
        val unblock = CountDownLatch(1)
        val resumed = CountDownLatch(1)
        val events = mutableListOf<String>()
        lateinit var state: PlaybackAudioState
        lateinit var owner: Thread
        val worker = PlaybackAudioWorker({ shared ->
            state = shared
            owner = Thread.currentThread()
            object : Output() {
                private fun event(name: String) {
                    check(Thread.currentThread() === owner)
                    events.add(name)
                }
                override fun prepare() {
                    event("prepare")
                    state.ledger { resetTrack() }
                }
                override fun pump(handle: Long, active: () -> Boolean) {
                    check(handle == 41L)
                    if (pumping.count == 0L) {
                        resumed.countDown()
                        return
                    }
                    event("pump")
                    state.ledger {
                        recordWrite(2_000_000, 0, 1_440)
                        observeTimestamp(0, 1_000_000_000, 1_000_000_000)
                        observeTimestamp(480, 1_010_000_000, 1_010_000_000)
                    }
                    state.counters = PlaybackAudioCounters(3, 1_440, 480, 78)
                    pumping.countDown()
                    check(unblock.await(3, TimeUnit.SECONDS))
                    check(!active())
                }
                override fun suspendForTransport() {
                    event("suspend")
                    state.ledger { invalidateTimestamp() }
                }
                override fun resumeAfterTransport() {
                    event("resume")
                    state.ledger { resetTrack() }
                }
                override fun close() = event("close")
            }
        }) { id -> id == 0L || id == 41L }
        try {
            worker.prepare()
            assertNotSame(Thread.currentThread(), owner)
            worker.start(41)
            assertTrue(pumping.await(1, TimeUnit.SECONDS))
            assertArrayEquals(longArrayOf(1_440, 480, 78), worker.playbackCounters())
            assertEquals(2_020_000_000L, worker.presentationTimeNanos(1_020_000_000))
            assertNull(worker.presentationTimeNanos(1_030_000_000)) // No unwritten PCM.
            state.routeChanged.set(true)
            assertNull(worker.presentationTimeNanos(1_020_000_000))
            state.routeChanged.set(false)
            worker.suspendForTransport()
            assertNull(worker.presentationTimeNanos(1_020_000_000))
            worker.resumeAfterTransport()
            assertFalse(worker.clockSnapshot(1_020_000_000).mapped)
            unblock.countDown()
            assertTrue(resumed.await(1, TimeUnit.SECONDS))
            assertEquals(2L, worker.clockSnapshot(1_020_000_000).trackGeneration)
            assertNull(worker.presentationTimeNanos(1_020_000_000))
        } finally {
            unblock.countDown()
            worker.close()
        }
        worker.checkFailure()
        assertFalse(owner.isAlive)
        assertEquals(listOf("prepare", "pump", "suspend", "resume", "close"), events)
    }

    @Test
    fun retiringTheNativeSessionStopsFurtherPolling() {
        val live = AtomicBoolean(true)
        val retired = CountDownLatch(1)
        val worker = PlaybackAudioWorker({
            object : Output() {
                override fun pump(handle: Long, active: () -> Boolean) {
                    check(active() && handle == 29L)
                    live.set(false)
                    check(!active())
                }
                override fun close() = retired.countDown()
            }
        }) { live.get() }
        try {
            worker.prepare()
            worker.start(29)
            assertTrue(retired.await(1, TimeUnit.SECONDS))
        } finally { worker.close() }
        worker.checkFailure()
        assertFalse(live.get())
    }

    @Test
    fun preparationAndPlaybackFailuresReachTheOwnerAndCleanupIsAcknowledged() {
        for (failDuringPrepare in listOf(true, false)) {
            val failure = IllegalStateException("focus lost")
            val released = CountDownLatch(1)
            val worker = PlaybackAudioWorker({
                object : Output() {
                    override fun prepare() { if (failDuringPrepare) throw failure }
                    override fun pump(handle: Long, active: () -> Boolean) { throw failure }
                    override fun close() = released.countDown()
                }
            }) { true }
            try {
                if (failDuringPrepare) {
                    assertSame(failure, assertThrows(IllegalStateException::class.java) { worker.prepare() })
                } else {
                    worker.prepare()
                    worker.start(66)
                }
                assertTrue(released.await(1, TimeUnit.SECONDS))
                assertSame(failure, assertThrows(IllegalStateException::class.java) { worker.checkFailure() })
            } finally { worker.close() }
        }
    }

    @Test
    fun deviceReleaseFailureReachesSurfaceHandoffEvenBeforeConnect() {
        val failure = IllegalStateException("release failed")
        val worker = PlaybackAudioWorker({
            object : Output() {
                override fun close() { throw failure }
            }
        }) { true }
        worker.prepare()
        assertSame(failure, assertThrows(IllegalStateException::class.java) { worker.close() })
    }

    @Test(timeout = 5_000)
    fun aBlockedDriverFailsHandoffWithoutLosingTheOwner() {
        val release = CountDownLatch(1)
        lateinit var owner: Thread
        val worker = PlaybackAudioWorker({
            owner = Thread.currentThread()
            object : Output() {
                override fun close() { check(release.await(3, TimeUnit.SECONDS)) }
            }
        }) { true }
        worker.prepare()
        try {
            assertThrows(IllegalStateException::class.java) { worker.close() }
            assertTrue(owner.isAlive)
        } finally {
            release.countDown()
            worker.close()
        }
        assertFalse(owner.isAlive)
    }
}
