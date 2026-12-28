package com.langame.lunet

import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Test

class SessionUiPollGenerationTest {
    @Test fun aStoppedActivityCannotStartAPoll() {
        val generation = SessionUiPollGeneration()
        assertNull(generation.next())
        assertFalse(generation.invalidate())
    }

    @Test fun repeatedActivationKeepsOneLoopAndItsValidResult() {
        val generation = SessionUiPollGeneration()
        assertTrue(generation.resume())
        val ticket = generation.next()!!
        assertFalse(generation.resume())
        assertTrue(generation.accepts(ticket))
    }

    @Test fun aLaterPollSupersedesTheEarlierPoll() {
        val generation = SessionUiPollGeneration()
        generation.resume()
        val old = generation.next()!!
        val current = generation.next()!!
        assertFalse(generation.accepts(old))
        assertTrue(generation.accepts(current))
    }

    @Test fun explicitNewAttemptRejectsOldResultBeforeReplacementPollHasRun() {
        val generation = SessionUiPollGeneration()
        generation.resume()
        val old = generation.next()!!
        assertTrue(generation.invalidate())
        // Critical gap: no next() yet. The old Activity counter did not change on launch/retry.
        assertFalse(generation.accepts(old))
        assertTrue(generation.accepts(generation.next()!!))
    }

    @Test fun retryWithTheSameGameStillHasDifferentUiOwnership() {
        val generation = SessionUiPollGeneration()
        generation.resume()
        val previousAttempt = generation.next()!!
        generation.invalidate()
        val retry = generation.next()!!
        assertNotSame(previousAttempt, retry)
        assertFalse(generation.accepts(previousAttempt))
        assertTrue(generation.accepts(retry))
    }

    @Test fun repeatedExplicitRequestsKeepOnlyTheLastResult() {
        val generation = SessionUiPollGeneration()
        generation.resume()
        val first = generation.next()!!
        generation.invalidate()
        val second = generation.next()!!
        generation.invalidate()
        val third = generation.next()!!
        assertFalse(generation.accepts(first))
        assertFalse(generation.accepts(second))
        assertTrue(generation.accepts(third))
    }

    @Test fun cancellationRetiresOldResultWithoutPretendingToStopNativeIo() {
        val generation = SessionUiPollGeneration()
        val ending = SessionEndGuard()
        generation.resume()
        val inFlight = generation.next()!!
        assertTrue(ending.request())
        generation.invalidate()
        assertFalse(generation.accepts(inFlight))
        assertTrue(ending.requested)
        assertFalse(ending.request())
    }

    @Test fun stoppedResultsCannotApplyAfterResume() {
        val generation = SessionUiPollGeneration()
        generation.resume()
        val old = generation.next()!!
        generation.pause()
        assertFalse(generation.accepts(old))
        assertNull(generation.next())
        assertTrue(generation.resume())
        val resumed = generation.next()!!
        assertFalse(generation.accepts(old))
        assertTrue(generation.accepts(resumed))
    }

    @Test fun destroyIsTerminalEvenWithoutAPrecedingStop() {
        val generation = SessionUiPollGeneration()
        generation.resume()
        val old = generation.next()!!
        generation.close(); generation.close()
        assertFalse(generation.accepts(old))
        assertFalse(generation.resume())
        assertFalse(generation.invalidate())
        assertNull(generation.next())
    }

    @Test fun aTicketFromAnotherActivityCannotMatch() {
        val first = SessionUiPollGeneration(); val second = SessionUiPollGeneration()
        first.resume(); second.resume()
        val firstTicket = first.next()!!; val secondTicket = second.next()!!
        assertFalse(second.accepts(firstTicket))
        assertFalse(first.accepts(secondTicket))
        assertTrue(first.accepts(firstTicket))
        assertTrue(second.accepts(secondTicket))
    }

    @Test fun lateRealWorkerResultDoesNotOverwriteTheNewAttempt() {
        val generation = SessionUiPollGeneration()
        generation.resume()
        val old = generation.next()!!
        val started = CountDownLatch(1); val release = CountDownLatch(1)
        val worker = Executors.newSingleThreadExecutor()
        val rendered = mutableListOf<String>()
        try {
            val result = worker.submit<String> {
                started.countDown()
                check(release.await(5, TimeUnit.SECONDS))
                "old failure"
            }
            assertTrue(started.await(5, TimeUnit.SECONDS))
            generation.invalidate()
            val current = generation.next()!!
            if (generation.accepts(current)) rendered += "current success"
            release.countDown()
            val oldResult = result.get(5, TimeUnit.SECONDS) // IO really completed, not fake-cancelled.
            if (generation.accepts(old)) rendered += oldResult
            assertEquals(listOf("current success"), rendered)
        } finally { release.countDown(); worker.shutdownNow() }
    }

    @Test fun staleFailureCannotReCoverTheSuccessfulNewTakeover() {
        val generation = SessionUiPollGeneration()
        generation.resume()
        val old = generation.next()!!
        generation.invalidate()
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverGame)
        val current = generation.next()!!
        if (generation.accepts(current)) policy.observe("id=8 route=Local state=Running fallback=None first_present=1")
        assertTrue(policy.handedOver)
        if (generation.accepts(old)) policy.observe("id=7 route=Local state=Running fallback=None first_present=1 usable_present=0 launch_error=${GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE} no usable Steam present")
        assertTrue(policy.handedOver)
        assertNotNull(SessionTakeoverPolicy.sessionError("id=7 route=Local state=Running fallback=None first_present=1 usable_present=0 launch_error=${GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE} no usable Steam present"))
    }

    @Test fun validFailureControlStillReCoversTheGuest() {
        val generation = SessionUiPollGeneration()
        generation.resume()
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverGame)
        policy.observe("id=8 route=Local state=Running fallback=None first_present=1")
        val current = generation.next()!!
        if (generation.accepts(current)) policy.observe("id=8 route=Local state=Running fallback=None first_present=1 usable_present=0 launch_error=${GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE} no usable Steam present")
        assertFalse(policy.handedOver)
    }
}
