package com.langame.lunet

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException

class ComponentSetupOfferTest {
    @Test
    fun blockedDevicesCanChooseStreamingButCannotRetryTheSamePlan() {
        assertTrue(SetupOfferCase.Unsupported.stream)
        assertFalse(SetupOfferCase.Unsupported.retry)
        val failed = SetupOfferCase.forInstall(IOException("download failed"))
        assertTrue(failed.stream)
        assertTrue(failed.retry)
    }

    @Test
    fun localInterruptionsOfferRetryWithoutSendingThePlayerToStreaming() {
        val plan = SetupSpace.of(listOf(SetupItem("wine", "wine", "1", 1024)), freeBytes = 0)
        for (error in listOf(DownloadCancelled(), NotEnoughSpace(plan), SessionActiveException("running"))) {
            val options = SetupOfferCase.forInstall(error)
            assertTrue(options.retry)
            assertFalse(options.stream)
        }
    }
}
