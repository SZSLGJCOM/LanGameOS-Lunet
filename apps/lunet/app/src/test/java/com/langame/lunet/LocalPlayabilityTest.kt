package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class LocalPlayabilityTest {
    private val blocked = TitleRow(
        TitleSource.Local,
        File("/games"),
        "game-1",
        "Example",
        launchable = false,
        error = "wine_missing",
    )

    private val streamOk = LocalPlayability.Outcome(
        LocalPlayability.Path.Stream,
        firstPresent = true,
        completed = true,
    )

    private val storeOk = LocalPlayability.Outcome(
        LocalPlayability.Path.Store,
        firstPresent = true,
        completed = true,
    )

    @Test
    fun streamSuccessDoesNotCountAsLocalPassed() {
        val after = LocalPlayability.record(LocalPlayability.Acceptance(), streamOk)
        assertFalse(after.localPassed)
        assertTrue(after.streamSucceeded)
    }

    @Test
    fun onlyALocalFirstPresentMarksLocalPassed() {
        val afterStream = LocalPlayability.record(LocalPlayability.Acceptance(), streamOk)
        val afterLocalFail = LocalPlayability.record(
            afterStream,
            LocalPlayability.Outcome(LocalPlayability.Path.Local, firstPresent = false),
        )
        assertFalse(afterLocalFail.localPassed)
        val afterLocalOk = LocalPlayability.record(
            afterLocalFail,
            LocalPlayability.Outcome(LocalPlayability.Path.Local, firstPresent = true),
        )
        assertTrue(afterLocalOk.localPassed)
        assertTrue(afterLocalOk.streamSucceeded)
    }

    @Test
    fun streamSuccessDoesNotMakeALocalTitleLaunchable() {
        val after = LocalPlayability.applySession(blocked, streamOk)
        assertEquals(blocked, after)
        assertFalse(HomeTitles.canLaunch(after))
    }

    @Test
    fun aPriorLocalPassIsKeptWhenALaterStreamSucceeds() {
        val localOk = LocalPlayability.record(
            LocalPlayability.Acceptance(),
            LocalPlayability.Outcome(LocalPlayability.Path.Local, firstPresent = true),
        )
        assertTrue(localOk.localPassed)
        val afterStream = LocalPlayability.record(localOk, streamOk)
        assertTrue(afterStream.localPassed)
        assertTrue(afterStream.streamSucceeded)
    }

    @Test
    fun localImportOrRecoveryFailureDoesNotCountStoreOrStreamSuccessAsLocalPassed() {
        val afterImportFail = LocalPlayability.record(
            LocalPlayability.Acceptance(),
            LocalPlayability.Outcome(LocalPlayability.Path.Local, firstPresent = false, completed = false),
        )
        assertFalse(afterImportFail.localPassed)
        val afterStore = LocalPlayability.record(afterImportFail, storeOk)
        assertFalse(afterStore.localPassed)
        assertTrue(afterStore.storeSucceeded)
        val afterStream = LocalPlayability.record(afterStore, streamOk)
        assertFalse(afterStream.localPassed)
        assertTrue(afterStream.streamSucceeded)
        assertEquals(blocked, LocalPlayability.applySession(blocked, storeOk))
        assertFalse(HomeTitles.canLaunch(LocalPlayability.applySession(blocked, storeOk)))
    }
}