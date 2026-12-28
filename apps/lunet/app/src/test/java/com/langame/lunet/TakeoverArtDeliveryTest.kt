package com.langame.lunet

import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Test

class TakeoverArtDeliveryTest {
    @Test fun currentGameAndLivingHostAcceptTheResult() {
        assertTrue(TakeoverArt.canApplyResult("570", "570", hostFinishing = false, hostDestroyed = false))
    }

    @Test fun changingTargetRejectsTheOldGamesArt() {
        assertFalse(TakeoverArt.canApplyResult("570", "730", hostFinishing = false, hostDestroyed = false))
    }

    @Test fun changingToAnArtlessTargetRejectsTheOldGame() {
        assertFalse(TakeoverArt.canApplyResult("570", null, hostFinishing = false, hostDestroyed = false))
    }

    @Test fun finishingHostRejectsEvenTheCorrectCacheKey() {
        assertFalse(TakeoverArt.canApplyResult("570", "570", hostFinishing = true, hostDestroyed = false))
    }

    @Test fun destroyedWithoutFinishingStillRejectsTheResult() {
        // Configuration recreation can destroy the old host without it being finishing.
        assertFalse(TakeoverArt.canApplyResult("570", "570", hostFinishing = false, hostDestroyed = true))
    }

    @Test fun sameGameRetryMayReuseTheSameCachedContent() {
        val loadedAppId = "570"
        var currentAppId: String? = loadedAppId
        assertTrue(TakeoverArt.canApplyResult(loadedAppId, currentAppId, hostFinishing = false, hostDestroyed = false))
        currentAppId = null
        assertFalse(TakeoverArt.canApplyResult(loadedAppId, currentAppId, hostFinishing = false, hostDestroyed = false))
        currentAppId = loadedAppId
        // The cache identity, not a new attempt label, is authoritative for this still image.
        assertTrue(TakeoverArt.canApplyResult(loadedAppId, currentAppId, hostFinishing = false, hostDestroyed = false))
    }

    @Test fun anOldSameKeyResultIsReusableAfterSwitchingAwayAndBack() {
        val loadedAppId = "570"
        for (currentAppId in listOf("730", "570")) {
            assertEquals(currentAppId == loadedAppId,
                TakeoverArt.canApplyResult(loadedAppId, currentAppId, hostFinishing = false, hostDestroyed = false))
        }
    }

    @Test fun rejectedOldResultNeverCallsTheSetterForTheCurrentGame() {
        val painted = mutableListOf<String>()
        val current = "730"
        for (loaded in listOf("570", "730")) {
            if (TakeoverArt.canApplyResult(loaded, current, hostFinishing = false, hostDestroyed = false)) painted += loaded
        }
        // The real callers put setArt/applyArt inside this predicate: an old game cannot retire
        // the current fallback by calling setArt and advancing its existing generation.
        assertEquals(listOf("730"), painted)
    }

    @Test fun realWorkerCompletionAfterDestructionCannotInvokeTheSetter() {
        val started = CountDownLatch(1); val release = CountDownLatch(1)
        val worker = Executors.newSingleThreadExecutor()
        var destroyed = false
        assertTrue(TakeoverArt.canApplyResult("570", "570", hostFinishing = false, hostDestroyed = destroyed))
        val painted = mutableListOf<String>()
        try {
            val completed = worker.submit<String> {
                started.countDown(); check(release.await(5, TimeUnit.SECONDS)); "570"
            }
            assertTrue(started.await(5, TimeUnit.SECONDS))
            destroyed = true // main-thread lifecycle event before the queued delivery.
            release.countDown()
            val loaded = completed.get(5, TimeUnit.SECONDS) // real worker completion with a fixture cache key, not Android decoding.
            if (TakeoverArt.canApplyResult(loaded, "570", hostFinishing = false, hostDestroyed = destroyed)) painted += loaded
            assertEquals(emptyList<String>(), painted)
        } finally { release.countDown(); worker.shutdownNow() }
    }

    @Test fun realWorkerCompletionForTheLivingHostStillInvokesTheSetter() {
        val worker = Executors.newSingleThreadExecutor()
        val painted = mutableListOf<String>()
        try {
            val loaded = worker.submit<String> { "570" }.get(5, TimeUnit.SECONDS)
            if (TakeoverArt.canApplyResult(loaded, "570", hostFinishing = false, hostDestroyed = false)) painted += loaded
            assertEquals(listOf("570"), painted)
        } finally { worker.shutdownNow() }
    }
}
