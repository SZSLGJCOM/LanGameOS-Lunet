package com.langame.lunet

import java.nio.file.Files
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.*
import org.junit.Test

class StorageUiTaskTest {
    @Test fun closeBeforeQueueReleaseNeverStartsOrDeletes() {
        val root = Files.createTempDirectory("lunet-ui-cancel-")
        val file = root.resolve("owned-test-cache")
        val original = "unchanged".toByteArray()
        val queue = Executors.newSingleThreadExecutor()
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        try {
            Files.write(file, original)
            queue.submit { entered.countDown(); check(release.await(5, TimeUnit.SECONDS)) }
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            val task = StorageUiTask()
            val pending = queue.submit {
                if (task.tryStart()) { Files.delete(file); task.finish() }
            }
            task.close()
            release.countDown()
            pending.get(5, TimeUnit.SECONDS)
            assertArrayEquals(original, Files.readAllBytes(file))
            assertFalse(task.finish())
            assertFalse(task.isOpen)
            assertFalse(task.isBusy)
            // Same real queue and destructive body: valid/open control must actually execute.
            val control = StorageUiTask()
            queue.submit {
                check(control.tryStart()); Files.delete(file); check(control.finish())
            }.get(5, TimeUnit.SECONDS)
            assertFalse(Files.exists(file))
        } finally {
            release.countDown(); queue.shutdownNow()
            check(queue.awaitTermination(5, TimeUnit.SECONDS))
            Files.deleteIfExists(file); Files.deleteIfExists(root)
        }
    }
    @Test fun deadlineDiscardsOnlyQueuedWork() {
        val task = StorageUiTask()
        assertTrue(task.cancelQueued())
        assertFalse(task.cancelQueued())
        assertFalse(task.tryStart())
        assertFalse(task.finish())
    }
    @Test fun runningWorkIsNotCalledRolledBack() {
        val task = StorageUiTask()
        assertTrue(task.tryStart())
        assertFalse(task.cancelQueued())
        task.close()
        assertTrue(task.isBusy)
        assertFalse(task.isOpen)
        assertFalse(task.finish())
        assertFalse(task.isBusy)
    }
    @Test fun closedChildCompletionCannotShowFailureOrReport() {
        val task = StorageUiTask()
        assertTrue(task.tryStart())
        task.close()
        var panels = 0
        if (task.finish()) panels++
        assertEquals(0, panels)
        assertFalse(task.finish())
    }
    @Test fun validControlStartsOnceAndDeliversOnce() {
        val task = StorageUiTask()
        assertTrue(task.tryStart())
        assertFalse(task.tryStart())
        assertTrue(task.finish())
        assertFalse(task.finish())
        assertFalse(task.isBusy)
    }
    @Test fun lateCloseRetiresCompletedUiOwnership() {
        val task = StorageUiTask()
        task.tryStart()
        assertTrue(task.finish())
        task.close()
        assertFalse(task.isOpen)
        assertFalse(task.finish())
    }
    @Test fun activityDestructionAndRepeatedCloseAreIdempotent() {
        val task = StorageUiTask()
        repeat(3) { task.close() }
        assertFalse(task.tryStart())
        assertFalse(task.cancelQueued())
    }
    @Test fun oldClosedTaskCannotCancelReplacement() {
        val old = StorageUiTask()
        old.tryStart(); old.close()
        val current = StorageUiTask()
        old.finish()
        assertTrue(current.tryStart())
        assertTrue(current.finish())
    }
    @Test fun completionWithoutStartCannotAuthorizeUi() {
        val task = StorageUiTask()
        assertFalse(task.finish())
        assertTrue(task.tryStart())
        assertTrue(task.finish())
    }
    @Test fun deadlineRacingAdmissionHasOnlyOneWinner() {
        repeat(100) {
            val task = StorageUiTask()
            val start = CountDownLatch(1)
            val admitted = AtomicInteger()
            val cancelled = AtomicInteger()
            val worker = Thread { start.await(); if (task.tryStart()) admitted.incrementAndGet() }
            val deadline = Thread { start.await(); if (task.cancelQueued()) cancelled.incrementAndGet() }
            worker.start(); deadline.start(); start.countDown()
            worker.join(5000); deadline.join(5000)
            assertFalse(worker.isAlive); assertFalse(deadline.isAlive)
            assertEquals(1, admitted.get() + cancelled.get())
            assertEquals(admitted.get() == 1, task.finish())
        }
    }
    @Test fun closeRacingAdmissionNeverDeliversToClosedPanel() {
        repeat(100) {
            val task = StorageUiTask()
            val start = CountDownLatch(1)
            val worker = Thread { start.await(); task.tryStart() }
            val close = Thread { start.await(); task.close() }
            worker.start(); close.start(); start.countDown()
            worker.join(5000); close.join(5000)
            assertFalse(worker.isAlive); assertFalse(close.isAlive)
            assertFalse(task.isOpen)
            assertFalse(task.tryStart())
            assertFalse(task.finish())
        }
    }
}
