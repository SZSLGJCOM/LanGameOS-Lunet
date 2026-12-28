package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import kotlin.io.path.createTempDirectory

class LocalRuntimeStateTest {
    private val app = LocalRuntimeProcess.Identity("com.langame.lunet", pid = 100)
    private val runtime = LocalRuntimeProcess.Identity("com.langame.lunet:runtime", pid = 200)

    private fun tempFile(): Pair<File, File> {
        val dir = createTempDirectory("lunet-runtime-state").toFile()
        return dir to File(dir, LocalRuntimeState.FILE_NAME)
    }

    @Test
    fun onlyReattachingTheSameSessionKeepsItsProgress() {
        val fresh = LocalRuntimeState.Snapshot("com.langame.lunet:runtime", 200, 281474976710656L)
        val last = fresh.copy(firstPresent = true, failed = true)
        assertEquals(last, fresh.reattached(last))
        assertEquals(fresh, fresh.reattached(last.copy(pid = 201)))
        assertEquals(fresh, fresh.reattached(last.copy(handle = 0L)))
        assertEquals(fresh, fresh.reattached(last.copy(handle = 45L)))
        assertEquals(fresh, fresh.reattached(null))
    }

    @Test
    fun failureDoesNotInheritAnEarlierGamesFirstFrame() {
        val (dir, file) = tempFile()
        try {
            val launch = LocalRuntimeState.Snapshot(runtime.processName, 200, 7L)
            val presented = launch.recordPresentation(error = false)
            LocalRuntimeState.write(file, presented)
            val next = launch.copy(handle = 8L)
            val failure = next.reattached(LocalRuntimeState.read(file) { true }).recordPresentation(error = true)
            LocalRuntimeState.write(file, failure)
            assertEquals(next.copy(failed = true), LocalRuntimeState.read(file) { true })
            assertEquals(presented.copy(failed = true), presented.recordPresentation(error = true))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun stalePidIsNotTreatedAsALiveSession() {
        val (dir, file) = tempFile()
        try {
            LocalRuntimeState.write(
                file,
                LocalRuntimeState.Snapshot("com.langame.lunet:runtime", 200, 99L, firstPresent = true),
            )
            val live = LocalRuntimeState.read(file) { it == 200 }!!
            assertEquals(99L, live.handle)
            assertTrue(live.isLive { it == 200 })

            val stale = LocalRuntimeState.read(file) { false }!!
            assertEquals(0L, stale.handle)
            assertFalse(stale.isLive { false })
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun awaitStoppedSucceedsWhenHandleClearsOrPidDies() {
        val (dir, file) = tempFile()
        try {
            LocalRuntimeState.write(file, LocalRuntimeState.Snapshot("com.langame.lunet:runtime", 200, 7L))
            var now = 0L
            assertTrue(
                LocalRuntimeState.awaitStopped(
                    file,
                    timeoutMs = 1_000L,
                    pidAlive = { false },
                    nowMs = { now },
                    sleepMs = { now += it },
                ),
            )

            LocalRuntimeState.write(file, LocalRuntimeState.Snapshot("com.langame.lunet:runtime", 200, 7L))
            now = 0L
            assertTrue(
                LocalRuntimeState.awaitStopped(
                    file,
                    timeoutMs = 200L,
                    pidAlive = { it == 200 },
                    nowMs = { now },
                    sleepMs = { delta ->
                        now += delta
                        if (now >= 50L) file.delete()
                    },
                ),
            )
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun sameAppUidIsRequiredAndForeignUidIsRejected() {
        assertTrue(LocalRuntimeState.sameAppUid(1001, 1001))
        assertFalse(LocalRuntimeState.sameAppUid(1002, 1001))
        assertFalse(LocalRuntimeState.sameAppUid(0, 1001))
    }

    @Test
    fun sharedProcessOrRuntimeFailureDoesNotCountAsLocalPassed() {
        LocalPlaySession.resetForTests()
        assertFalse(LocalPlaySession.onLocalFirstPresent(app, app).localPassed)
        LocalPlaySession.resetForTests()
        assertFalse(LocalPlaySession.onLocalFirstPresent(app, runtime, failed = true).localPassed)
        LocalPlaySession.resetForTests()
        assertTrue(LocalPlaySession.onLocalFirstPresent(app, runtime).localPassed)
    }
}
