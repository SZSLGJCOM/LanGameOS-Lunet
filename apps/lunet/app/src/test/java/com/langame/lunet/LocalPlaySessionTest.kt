package com.langame.lunet

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class LocalPlaySessionTest {
    @Test
    fun streamPresentedDoesNotMarkLocalPassedOrLaunchable() {
        LocalPlaySession.resetForTests()
        val after = LocalPlaySession.onStreamPresented()
        assertTrue(after.streamSucceeded)
        assertFalse(after.localPassed)
        val blocked = TitleRow(
            TitleSource.Local,
            File("/games"),
            "game-1",
            "Example",
            launchable = false,
            error = "wine_missing",
        )
        val row = LocalPlayability.applySession(
            blocked,
            LocalPlayability.Outcome(LocalPlayability.Path.Stream, firstPresent = true, completed = true),
        )
        assertFalse(HomeTitles.canLaunch(row))
        assertFalse(HomeReadiness.canStartTitles(emptySet()))
    }

    @Test
    fun onlyLocalFirstPresentSetsLocalPassed() {
        LocalPlaySession.resetForTests()
        LocalPlaySession.onStreamPresented()
        assertFalse(LocalPlaySession.current().localPassed)
        val after = LocalPlaySession.onLocalFirstPresent(
            LocalRuntimeProcess.Identity("com.langame.lunet", pid = 100),
            LocalRuntimeProcess.Identity("com.langame.lunet:runtime", pid = 200),
        )
        assertTrue(after.localPassed)
        assertTrue(after.streamSucceeded)
    }
}
