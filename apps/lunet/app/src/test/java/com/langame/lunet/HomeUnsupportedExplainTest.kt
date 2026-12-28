package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class HomeUnsupportedExplainTest {
    private val blocked = GpuProbeResult(GpuCapabilityProbe.ROUTE_NONE, routeFailed = false, supportCode = 0)

    @Test
    fun unsupportedDeviceCanStreamFromAnAlreadyPairedComputer() {
        val explain = HomeUiFormat.unsupportedExplain(blocked, hasHost = true)
        assertEquals(HomeUiText.desktopUnsupportedPaired, explain.status)
        assertEquals(HomeUiText.unsupportedBodyPaired, explain.body)
        assertTrue(explain.body.contains("已配对"))
        assertEquals(HomeUiText.seeStreaming, explain.action)
        assertFalse(explain.body.contains(HomeUiText.addDevice))
        assertFalse(explain.status.contains(HomeUiText.addDevice))
    }

    @Test
    fun fingerprintStatusDoesNotChangeThePlayersOptions() {
        for (hasHost in listOf(false, true)) {
            val expected = HomeUiFormat.unsupportedExplain(blocked, hasHost)
            assertFalse(expected.body.contains("未检测到"))
            assertTrue(expected.body.contains("串流"))
            for (support in listOf(1, 2)) {
                assertEquals(expected, HomeUiFormat.unsupportedExplain(blocked.copy(supportCode = support), hasHost))
            }
        }
    }

    @Test
    fun noneUnsupportedDoesNotOfferAddDevice() {
        val explain = HomeUiFormat.unsupportedExplain(blocked, hasHost = false)
        assertEquals(HomeUiText.desktopUnsupportedNone, explain.status)
        assertEquals(HomeUiText.unsupportedBodyNone, explain.body)
        assertFalse(explain.body.contains("已配对"))
        assertEquals(HomeUiText.seeStreaming, explain.action)
        assertFalse(explain.body.contains(HomeUiText.addDevice))
        assertFalse(explain.status.contains(HomeUiText.addDevice))
        assertFalse(explain.body.contains(HomeUiText.unsupportedBodyPaired))
    }

    @Test
    fun streamingAndFailedProbesCannotStartLocalGames() {
        val stream = blocked.copy(route = GpuCapabilityProbe.ROUTE_STREAM)
        val failed = blocked.copy(route = GpuCapabilityProbe.ROUTE_LOCAL, routeFailed = true)
        for (probe in listOf(stream, failed, blocked)) {
            assertEquals(HomeUiFormat.DesktopKind.Unsupported, HomeUiFormat.classify(probe, steamReady = true))
        }
    }

    @Test
    fun routeFailedDoesNotClaimDeviceHasNoLocalPath() {
        val failed = blocked.copy(routeFailed = true)
        for (explain in listOf(
            HomeUiFormat.unsupportedExplain(failed, hasHost = false),
            HomeUiFormat.unsupportedExplain(failed, hasHost = true),
            HomeUiFormat.unsupportedExplain(null, hasHost = false),
        )) {
            assertEquals(HomeUiText.desktopUnsupportedCheckIncomplete, explain.status)
            assertEquals(HomeUiText.unsupportedBodyCheckFailed, explain.body)
            assertEquals(HomeUiText.seeStreaming, explain.action)
            assertFalse(explain.body.contains("图形驱动"))
            assertFalse(explain.body.contains(HomeUiText.addDevice))
            assertFalse(explain.body.contains(HomeUiText.unsupportedBodyPaired))
            assertFalse(explain.body.contains(HomeUiText.unsupportedBodyNone))
        }
    }

    @Test
    fun unknownRouteDoesNotOfferInstallation() {
        val unknown = blocked.copy(route = 99)
        assertEquals(HomeUiFormat.DesktopKind.Unsupported, HomeUiFormat.classify(unknown, steamReady = true))
        val explain = HomeUiFormat.unsupportedExplain(unknown, hasHost = false)
        assertEquals(HomeUiText.desktopUnsupportedNone, explain.status)
        assertEquals(HomeUiText.unsupportedBodyNone, explain.body)
        assertEquals(HomeUiText.seeStreaming, explain.action)
    }

    @Test
    fun titleAndDefaultStatusStayUnchanged() {
        assertEquals("暂时不能在本地运行", HomeUiText.unsupportedTitle)
        assertEquals(HomeUiText.desktopUnsupported, HomeUiFormat.status(HomeUiFormat.DesktopKind.Unsupported))
        val stream = HomeUiFormat.unsupportedExplain(blocked, hasHost = true)
        assertEquals(stream.status, HomeUiFormat.status(HomeUiFormat.DesktopKind.Unsupported, stream.status))
        assertEquals(HomeUiText.desktopChecking, HomeUiFormat.status(HomeUiFormat.DesktopKind.Checking, stream.status))
    }
}
