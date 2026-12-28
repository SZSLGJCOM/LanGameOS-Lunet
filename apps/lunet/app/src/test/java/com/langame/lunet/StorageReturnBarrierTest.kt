package com.langame.lunet

import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.IOException
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/** Actual production visit + actual merged UI CAS, with real synthetic file IO and worker queues. */
class StorageReturnBarrierTest {
    @get:Rule val temp = TemporaryFolder()
    private fun queue() = Executors.newSingleThreadExecutor { job -> Thread(job, "storage-return-fixture").apply { isDaemon = true } }
    @Test(timeout = 15000) fun closedVisitCancelsQueuedRealDeleteBeforeReturningToInstall() {
        val file = temp.newFile().toPath(); Files.writeString(file, "synthetic-keep")
        val entered = CountDownLatch(1); val unblock = CountDownLatch(1); val queue = queue()
        val returned = AtomicInteger(); val visit = StorageReturnVisit { returned.incrementAndGet() }
        val token = visit.replacePrimary()!!; val task = StorageUiTask(); val work = visit.register(task)!!
        try {
            val busy = queue.submit { entered.countDown(); check(unblock.await(5, TimeUnit.SECONDS)) }
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            val deletion = queue.submit { work.run { Files.delete(file) } }
            assertTrue(visit.dismissPrimary(token)); assertEquals(1, returned.get())
            unblock.countDown(); busy.get(5, TimeUnit.SECONDS); deletion.get(5, TimeUnit.SECONDS)
            assertEquals("synthetic-keep", Files.readString(file)); assertFalse(task.tryStart())
            assertFalse(visit.dismissPrimary(token)); assertEquals(1, returned.get())
        } finally { unblock.countDown(); queue.shutdownNow() }
    }
    @Test(timeout = 15000) fun openControlGroupActuallyDeletesSyntheticFile() {
        val file = temp.newFile().toPath(); val queue = queue(); val returned = AtomicInteger()
        val v = StorageReturnVisit { returned.incrementAndGet() }; val token = v.replacePrimary()!!
        val work = v.register(StorageUiTask())!!
        try {
            queue.submit { work.run { Files.delete(file) } }.get(5, TimeUnit.SECONDS)
            assertFalse(Files.exists(file)); assertEquals(0, returned.get())
            assertTrue(v.dismissPrimary(token)); assertEquals(1, returned.get())
        } finally { queue.shutdownNow() }
    }
    @Test(timeout = 15000) fun runningCleanupMustFinishRealIoBeforeReturnAndLateUiCannotRevive() {
        val file = temp.newFile().toPath(); val entered = CountDownLatch(1); val unblock = CountDownLatch(1)
        val finishedIo = AtomicBoolean(); val returned = AtomicInteger(); val queue = queue()
        val v = StorageReturnVisit { assertTrue(finishedIo.get()); assertFalse(Files.exists(file)); returned.incrementAndGet() }
        val token = v.replacePrimary()!!; val task = StorageUiTask(); val work = v.register(task)!!
        try {
            val worker = queue.submit { work.run {
                entered.countDown(); check(unblock.await(5, TimeUnit.SECONDS)); Files.delete(file); finishedIo.set(true)
            } }
            assertTrue(entered.await(5, TimeUnit.SECONDS)); assertTrue(v.dismissPrimary(token))
            assertEquals(0, returned.get()); assertTrue(task.isBusy); assertNull(v.register(StorageUiTask()))
            unblock.countDown(); worker.get(5, TimeUnit.SECONDS); assertEquals(1, returned.get())
            assertFalse("Closed UI must not show success", task.finish()); assertFalse(task.isBusy)
        } finally { unblock.countDown(); queue.shutdownNow() }
    }
    @Test fun childCloseRequestIsNotCompletionAndDuplicateExitCannotReturnTwice() {
        var returned = 0; var requested = 0
        val v = StorageReturnVisit { returned++ }; val token = v.replacePrimary()!!
        val child = v.child { requested++ }!!
        assertTrue(v.dismissPrimary(token)); assertEquals(1, requested); assertEquals(0, returned)
        assertTrue(child.exited()); assertEquals(1, returned); assertFalse(child.exited()); assertEquals(1, returned)
    }
    @Test(timeout = 15000) fun asyncChildExitWaitsForRealWorkNotJustDismissCallback() {
        val file = temp.newFile().toPath(); val entered = CountDownLatch(1); val unblock = CountDownLatch(1)
        val returned = AtomicInteger(); val queue = queue()
        val v = StorageReturnVisit { assertFalse(Files.exists(file)); returned.incrementAndGet() }; val token = v.replacePrimary()!!
        val child = v.child { /* request only, no fake exit */ }!!
        try {
            val worker = queue.submit { try { entered.countDown(); check(unblock.await(5, TimeUnit.SECONDS)); Files.delete(file) } finally { child.exited() } }
            assertTrue(entered.await(5, TimeUnit.SECONDS)); v.dismissPrimary(token); assertEquals(0, returned.get())
            unblock.countDown(); worker.get(5, TimeUnit.SECONDS); assertEquals(1, returned.get())
        } finally { unblock.countDown(); queue.shutdownNow() }
    }
    @Test fun uiCloseAndTimeoutUseSameExistingTaskCasNotASecondAdmissionGate() {
        val v = StorageReturnVisit(); val token = v.replacePrimary()!!; val task = StorageUiTask()
        val work = v.register(task)!!; assertTrue(task.cancelQueued())
        assertNull(work.run { fail("UI timeout already cancelled queued body") })
        assertTrue(v.dismissPrimary(token)); assertFalse(task.tryStart())
    }
    @Test fun abandonRequestsChildrenOnceAndNeverReturnsIntoDestroyedOwner() {
        var returned = 0; var requests = 0
        val v = StorageReturnVisit { returned++ }; val token = v.replacePrimary()!!
        val child = v.child { requests++ }!!
        v.dismissPrimary(token); v.abandon(); v.abandon(); assertEquals(1, requests)
        child.exited(); assertEquals(0, returned); assertNull(v.replacePrimary())
    }
    @Test fun synchronousChildExitDuringCloseDoesNotReturnBeforeOtherChild() {
        var returned = 0
        val v = StorageReturnVisit { returned++ }; val token = v.replacePrimary()!!
        lateinit var first: StorageReturnVisit.Child
        first = v.child { first.exited() }!!
        val second = v.child {}!!; v.dismissPrimary(token); assertEquals(0, returned)
        second.exited(); assertEquals(1, returned)
    }
    @Test fun throwingChildCloseStillRequestsOtherChildrenAndDoesNotFakeExit() {
        var requested = 0; var returned = 0
        val v = StorageReturnVisit { returned++ }; val token = v.replacePrimary()!!
        val bad = v.child { throw IOException("synthetic child") }!!
        val good = v.child { requested++ }!!
        try { v.dismissPrimary(token); fail() } catch (expected: IOException) { assertEquals("synthetic child", expected.message) }
        assertEquals(1, requested); assertEquals(0, returned)
        bad.exited(); assertEquals(0, returned); good.exited(); assertEquals(1, returned)
    }
    @Test fun workerFailureRetiresWorkButDoesNotAuthorizeLateUi() {
        var returned = 0; val v = StorageReturnVisit { returned++ }; val token = v.replacePrimary()!!
        val task = StorageUiTask(); val work = v.register(task)!!
        try { work.run { throw IOException("synthetic IO") }; fail() } catch (expected: IOException) { assertEquals("synthetic IO", expected.message) }
        assertEquals(0, returned); v.dismissPrimary(token); assertEquals(1, returned); assertFalse(task.finish())
    }
    @Test(timeout = 15000) fun beginCloseRaceNeverRunsBodyAfterReturn() {
        val pool = Executors.newFixedThreadPool(2) { job -> Thread(job, "storage-return-race").apply { isDaemon = true } }
        try { repeat(50) {
            val returned = AtomicBoolean(); val violations = AtomicInteger(); val barrier = CyclicBarrier(2)
            val v = StorageReturnVisit { returned.set(true) }; val token = v.replacePrimary()!!; val work = v.register(StorageUiTask())!!
            val start = pool.submit { barrier.await(5, TimeUnit.SECONDS); work.run { if (returned.get()) violations.incrementAndGet() } }
            val close = pool.submit { barrier.await(5, TimeUnit.SECONDS); v.dismissPrimary(token) }
            start.get(5, TimeUnit.SECONDS); close.get(5, TimeUnit.SECONDS)
            assertTrue(returned.get()); assertEquals(0, violations.get())
        } } finally { pool.shutdownNow() }
    }
    @Test fun primaryReplacementDoesNotRequestExitUntilCurrentTokenCloses() {
        var returned = 0; val v = StorageReturnVisit { returned++ }
        val old = v.replacePrimary()!!; val current = v.replacePrimary()!!
        assertFalse(v.dismissPrimary(old)); assertEquals(0, returned)
        assertTrue(v.dismissPrimary(current)); assertEquals(1, returned)
    }
}
