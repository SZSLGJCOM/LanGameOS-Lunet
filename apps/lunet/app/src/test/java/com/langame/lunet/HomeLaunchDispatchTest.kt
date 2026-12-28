package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class HomeLaunchDispatchTest {
    @Test fun theLatestLaunchDuringTheInitialCheckRunsOnce() {
        val owner = HomeLaunchDispatch().apply { attach() }
        val started = mutableListOf<String>()
        owner.awaitCheck { started += "first" }
        owner.awaitCheck { started += "latest"; owner.checkFinished() }
        assertTrue(started.isEmpty())
        owner.checkFinished()
        owner.checkFinished()
        assertEquals(listOf("latest"), started)
    }

    @Test fun leavingHomeOrSubmittingAnotherIntentDropsTheWaitingLaunch() {
        val owner = HomeLaunchDispatch().apply { attach() }
        owner.awaitCheck { fail("The Activity left the foreground") }
        owner.pause(); owner.resume(); owner.checkFinished()
        owner.awaitCheck { fail("The view detached") }
        owner.detach(); owner.attach(); owner.checkFinished()
        owner.awaitCheck { fail("Another session already started") }
        assertTrue(owner.dispatch { true })
        owner.checkFinished()
        owner.pause(); owner.resume(); owner.checkFinished()
    }

    @Test fun detachedViewCannotSubmitEvenAnOtherwiseSuccessfulLauncher() {
        val owner = HomeLaunchDispatch()
        var submissions = 0
        assertFalse(owner.dispatch { submissions++; true })
        assertEquals(0, submissions)
    }

    @Test fun repeatedTouchAndControllerActivationsSubmitOnlyOnceBeforeHandoff() {
        val owner = HomeLaunchDispatch().apply { attach() }
        val submitted = mutableListOf<String>()
        val launch = { owner.dispatch { submitted += "app-id-10"; true } }
        assertTrue(launch()) // Both production activation paths use the same final submission.
        assertFalse(launch())
        assertFalse(launch())
        assertEquals(listOf("app-id-10"), submitted)
    }

    @Test fun reentrantActivationCannotSubmitASecondIntent() {
        val owner = HomeLaunchDispatch().apply { attach() }
        var submissions = 0
        assertTrue(owner.dispatch {
            submissions++
            assertFalse(owner.dispatch { submissions++; true })
            true
        })
        assertEquals(1, submissions)
    }

    @Test fun repeatedResumeOrSheetFocusReturnWithoutPauseDoesNotUnlockSubmission() {
        val owner = HomeLaunchDispatch().apply { attach() }
        assertTrue(owner.dispatch { true })
        owner.resume(); owner.resume(); owner.attach()
        assertFalse(owner.dispatch { fail("A focus gain is not an Activity return"); true })
    }

    @Test fun successfulLaunchAndActualReturnAllowsAnotherLaunch() {
        val owner = HomeLaunchDispatch().apply { attach() }
        var submissions = 0
        assertTrue(owner.dispatch { submissions++; true })
        owner.pause()
        assertFalse(owner.dispatch { submissions++; true })
        owner.resume()
        assertTrue(owner.dispatch { submissions++; true })
        assertEquals(2, submissions)
    }

    @Test fun backFromCancelledOrFailedSessionAllowsTheSameGameRetry() {
        val owner = HomeLaunchDispatch().apply { attach() }
        val submitted = mutableListOf<String>()
        assertTrue(owner.dispatch { submitted += "app-id-10"; true })
        // The home Activity really pauses for the session; Back (cancel/failure) resumes it.
        // We do not invent a Native failure signal or claim Native work was cancelled.
        owner.pause(); owner.resume()
        assertTrue(owner.dispatch { submitted += "app-id-10"; true })
        assertEquals(listOf("app-id-10", "app-id-10"), submitted)
    }

    @Test fun changingGameCannotRevokeASentIntentButReturnAllowsTheNewSelection() {
        val owner = HomeLaunchDispatch().apply { attach() }
        val submitted = mutableListOf<String>()
        assertTrue(owner.dispatch { submitted += "app-id-10"; true })
        assertFalse(owner.dispatch { submitted += "app-id-20"; true })
        owner.pause(); owner.resume()
        assertTrue(owner.dispatch { submitted += "app-id-20"; true })
        assertEquals(listOf("app-id-10", "app-id-20"), submitted)
    }

    @Test fun synchronousSubmissionFailureAllowsImmediateRetryAndNewGame() {
        val owner = HomeLaunchDispatch().apply { attach() }
        val attempted = mutableListOf<String>()
        assertFalse(owner.dispatch { attempted += "app-id-10"; false })
        assertTrue(owner.dispatch { attempted += "app-id-20"; true })
        assertEquals(listOf("app-id-10", "app-id-20"), attempted)
    }

    @Test fun thrownSubmissionFailureIsPreservedAndDoesNotLockOutRetry() {
        val owner = HomeLaunchDispatch().apply { attach() }
        val expected = IllegalStateException("submission failed")
        try { owner.dispatch { throw expected }; fail("Expected the original failure") }
        catch (actual: IllegalStateException) { assertSame(expected, actual) }
        assertTrue(owner.dispatch { true })
    }

    @Test fun backgroundWithoutAnySubmissionDoesNotConsumeAFutureLaunch() {
        val owner = HomeLaunchDispatch().apply { attach(); pause() }
        assertFalse(owner.dispatch { fail("Not foreground"); true })
        owner.resume()
        assertTrue(owner.dispatch { true })
    }

    @Test fun detachRejectsLateCallbacksAndReattachmentCanLaunchAgain() {
        val owner = HomeLaunchDispatch().apply { attach() }
        assertTrue(owner.dispatch { true })
        owner.detach()
        assertFalse(owner.dispatch { fail("Detached callback"); true })
        owner.attach()
        assertTrue(owner.dispatch { true })
    }

    @Test fun detachAndAttachWhilePausedMustNotPretendTheActivityReturned() {
        val owner = HomeLaunchDispatch().apply { attach(); pause(); detach(); attach() }
        assertFalse(owner.dispatch { fail("Still paused"); true })
        owner.resume()
        assertTrue(owner.dispatch { true })
    }

    @Test fun destroyIsTerminalDespiteLateAttachmentOrResume() {
        val owner = HomeLaunchDispatch().apply { attach() }
        assertTrue(owner.dispatch { true })
        owner.close(); owner.close(); owner.attach(); owner.resume()
        assertFalse(owner.dispatch { fail("Destroyed callback"); true })
    }

    @Test fun failureAfterPauseCannotAccidentallyReenableBackgroundSubmission() {
        val owner = HomeLaunchDispatch().apply { attach() }
        assertFalse(owner.dispatch { owner.pause(); false })
        assertFalse(owner.dispatch { fail("Background retry"); true })
        owner.resume()
        assertTrue(owner.dispatch { true })
    }

    @Test fun closureDuringSubmissionDoesNotPretendAnAlreadySentIntentWasUndone() {
        val owner = HomeLaunchDispatch().apply { attach() }
        var submissions = 0
        assertTrue(owner.dispatch { submissions++; owner.close(); true })
        assertFalse(owner.dispatch { submissions++; true })
        assertEquals(1, submissions)
    }

    @Test fun repeatedPauseStopAndResumeSignalsReleaseOnlyAtTheRealReturn() {
        val owner = HomeLaunchDispatch().apply { attach() }
        assertTrue(owner.dispatch { true })
        owner.pause(); owner.pause()
        assertFalse(owner.dispatch { true })
        owner.resume()
        assertTrue(owner.dispatch { true })
        owner.resume() // Duplicate notification must not release this new submission.
        assertFalse(owner.dispatch { true })
    }
}
