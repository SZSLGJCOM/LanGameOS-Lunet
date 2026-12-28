package com.langame.lunet

import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.*
import org.junit.Test

class StorageReturnUiTest {
    private fun CountDownLatch.awaitChecked() = assertTrue("worker did not reach checkpoint", await(5, TimeUnit.SECONDS))

    @Test fun additiveClosingKeepsOwnerRevokeEvenWhenPrimaryIsReplaced() {
        val task = StorageUiTask()
        val calls = mutableListOf<String>()
        val hooks = SheetCloseHooks()
        hooks.primary = { calls += "old" }
        hooks.add { task.close(); calls += "revoke" }
        hooks.primary = { calls += "new" }
        hooks.close(); hooks.close()
        assertFalse(task.tryStart())
        assertEquals(listOf("new", "revoke", "new", "revoke"), calls)
    }

    @Test fun throwingClosingHookDoesNotSkipRemainingRevocation() {
        val task = StorageUiTask()
        val hooks = SheetCloseHooks()
        hooks.primary = { throw IOException("owner failure") }
        hooks.add(task::close)
        assertTrue(runCatching(hooks::close).exceptionOrNull() is IOException)
        assertFalse(task.tryStart())
    }

    @Test fun actionOrderingPreservesLegacyAndKeepsInternalNavigationOpen() {
        val calls = mutableListOf<String>()
        val hooks = SheetCloseHooks()
        hooks.performAction(true, true, { calls += "dismiss" }, { calls += "action" })
        assertEquals(listOf("dismiss", "action"), calls)
        calls.clear()
        hooks.performAction(true, false, { calls += "dismiss" }, { calls += "navigate" })
        assertEquals(listOf("navigate"), calls)
        calls.clear()
        hooks.performAction(false, true, { calls += "dismiss" }, { calls += "unsafe" })
        assertTrue(calls.isEmpty())
    }

    @Test fun queuedStatsCloseRevokesBothQueuesWithoutWaitingForUnusedWorker() {
        val returned = AtomicInteger()
        val visit = StorageReturnVisit { returned.incrementAndGet() }
        val primary = visit.replacePrimary()!!
        val task = StorageUiTask()
        val work = visit.register(task)!!
        val exit = StorageStatsExit(visit, task)
        val calls = AtomicInteger()
        assertTrue(exit.accepted)
        assertTrue(visit.dismissPrimary(primary))
        assertEquals(1, returned.get())
        work.run { calls.incrementAndGet() }
        exit.exited(); exit.exited()
        assertEquals(0, calls.get())
        assertEquals(1, returned.get())
    }

    @Test fun closingDuringUsageWaitsForActualFirstQueueExit() {
        val returned = AtomicInteger()
        val visit = StorageReturnVisit { returned.incrementAndGet() }
        val primary = visit.replacePrimary()!!
        val task = StorageUiTask()
        val work = visit.register(task)!!
        val exit = StorageStatsExit(visit, task)
        val started = CountDownLatch(1); val release = CountDownLatch(1)
        val worker = Executors.newSingleThreadExecutor()
        try {
            val job = worker.submit {
                work.run { started.countDown(); release.awaitChecked() }
                if (!task.isOpen) { task.finish(); exit.exited() }
            }
            started.awaitChecked()
            visit.dismissPrimary(primary)
            assertEquals(0, returned.get())
            release.countDown(); job.get(5, TimeUnit.SECONDS)
            assertEquals(1, returned.get())
            assertFalse(task.finish())
        } finally { release.countDown(); worker.shutdownNow() }
    }

    @Test fun queueHandoffDoesNotPretendWalkerHasAlreadyExited() {
        val returned = AtomicInteger(); val measures = AtomicInteger()
        val visit = StorageReturnVisit { returned.incrementAndGet() }
        val primary = visit.replacePrimary()!!
        val task = StorageUiTask(); val work = visit.register(task)!!
        val exit = StorageStatsExit(visit, task)
        val walker = Executors.newSingleThreadExecutor()
        val blocked = CountDownLatch(1); val release = CountDownLatch(1)
        try {
            walker.submit { blocked.countDown(); release.awaitChecked() }
            blocked.awaitChecked()
            work.run { "usage complete" }
            val job = walker.submit {
                try { if (task.isOpen) measures.incrementAndGet() else task.finish() }
                finally { exit.exited() }
            }
            visit.dismissPrimary(primary)
            assertEquals(0, returned.get())
            release.countDown(); job.get(5, TimeUnit.SECONDS)
            assertEquals(0, measures.get())
            assertEquals(1, returned.get())
        } finally { release.countDown(); walker.shutdownNow() }
    }

    @Test fun runningWalkerMustReallyFinishBeforeReturnAndCannotDeliverOldUi() {
        val returned = AtomicInteger(); val measured = AtomicInteger()
        val visit = StorageReturnVisit { returned.incrementAndGet() }
        val primary = visit.replacePrimary()!!
        val task = StorageUiTask(); val work = visit.register(task)!!
        val exit = StorageStatsExit(visit, task)
        val started = CountDownLatch(1); val release = CountDownLatch(1)
        val walker = Executors.newSingleThreadExecutor()
        try {
            work.run { "usage" }
            val job = walker.submit {
                try { started.countDown(); release.awaitChecked(); measured.incrementAndGet() }
                finally { exit.exited() }
            }
            started.awaitChecked(); visit.dismissPrimary(primary)
            assertEquals(0, returned.get())
            release.countDown(); job.get(5, TimeUnit.SECONDS)
            assertEquals(1, measured.get())
            assertEquals(1, returned.get())
            assertFalse(work.uiCompleted()) // still running-closed until UI retirement
            assertFalse(task.finish())
            assertFalse(work.uiCompleted()) // root close already removed its UI registration
        } finally { release.countDown(); walker.shutdownNow() }
    }

    @Test fun obsoletePrimaryCloseCannotCloseItsReplacement() {
        val returned = AtomicInteger()
        val visit = StorageReturnVisit { returned.incrementAndGet() }
        val old = visit.replacePrimary()!!
        val hooks = SheetCloseHooks().apply { add { visit.dismissPrimary(old) } }
        val current = visit.replacePrimary()!!
        hooks.close(); hooks.close()
        assertTrue(visit.open)
        assertEquals(0, returned.get())
        assertTrue(visit.dismissPrimary(current))
        assertEquals(1, returned.get())
    }

    @Test fun activityAbandonCannotNavigateAfterOutstandingWalkerEnds() {
        val returned = AtomicInteger()
        val visit = StorageReturnVisit { returned.incrementAndGet() }
        visit.replacePrimary()
        val task = StorageUiTask(); val work = visit.register(task)!!
        val exit = StorageStatsExit(visit, task)
        work.run { "usage" }
        visit.abandon(); visit.abandon()
        task.finish(); exit.exited(); exit.exited()
        assertEquals(0, returned.get())
        assertFalse(visit.open)
        assertFalse(task.isOpen)
    }

    @Test fun realWorkerExceptionStillReleasesCompletionTicket() {
        val returned = AtomicInteger()
        val visit = StorageReturnVisit { returned.incrementAndGet() }
        val primary = visit.replacePrimary()!!
        val task = StorageUiTask(); val work = visit.register(task)!!
        val exit = StorageStatsExit(visit, task)
        work.run { "usage" }
        visit.dismissPrimary(primary)
        assertEquals(0, returned.get())
        val error = runCatching {
            try { throw IOException("walker failure") } finally { exit.exited() }
        }.exceptionOrNull()
        assertTrue(error is IOException)
        assertEquals(1, returned.get())
        assertFalse(task.finish())
    }

    @Test fun asyncDesktopDiscardIsNeverOfferedInSetupModeButOrdinaryModeIsUnchanged() {
        val offered = CleanupItem.entries.toList()
        assertSame(offered, StorageSetupPolicy.offered(offered, false))
        assertEquals(offered.filterNot { it == CleanupItem.DesktopBreakpoint }, StorageSetupPolicy.offered(offered, true))
    }

    @Test fun closedVisitCannotAcquireANewStatsChild() {
        val returned = AtomicInteger()
        val visit = StorageReturnVisit { returned.incrementAndGet() }
        visit.dismissPrimary(visit.replacePrimary()!!)
        val exit = StorageStatsExit(visit, StorageUiTask())
        assertFalse(exit.accepted)
        exit.exited()
        assertEquals(1, returned.get())
    }
    @Test fun openVisitReclaimsOnlyActuallyFinishedUiRegistration() {
        val visit = StorageReturnVisit()
        visit.replacePrimary()
        val task = StorageUiTask(); val work = visit.register(task)!!
        work.run { "actual body exited" }
        assertFalse(work.uiCompleted())
        assertTrue(task.finish())
        assertTrue(work.uiCompleted())
        assertFalse(work.uiCompleted())
        assertTrue(visit.open)
    }

}
