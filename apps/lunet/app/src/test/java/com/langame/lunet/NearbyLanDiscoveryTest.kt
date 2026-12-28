package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.charset.StandardCharsets

class NearbyLanDiscoveryTest {
    @Test
    fun probeMatchesRustConstantAndReplyReusesPairingUri() {
        assertEquals("lunet-discover/1", NearbyLanDiscovery.PROBE)
        assertEquals(47989, NearbyLanDiscovery.PORT)
        assertEquals(16, NearbyLanDiscovery.PROBE.toByteArray(StandardCharsets.US_ASCII).size)
        val uri = NearbyPairingUri.parse(
            "lunet://pair?v=1&a=192.168.31.150:47990&fp=sha256:4c450b4be328f51c8c05b5e95525ccfe319ff59742edf4d186e6a91812dacb23&n=PCOD",
        )
        assertEquals("4c450b4be328f51c8c05b5e95525ccfe319ff59742edf4d186e6a91812dacb23", uri.fingerprint)
        assertEquals("PCOD", uri.name)
        assertEquals(listOf("192.168.31.150:47990"), uri.endpoints)
    }

    @Test
    fun rejectsOversizedOrUnrelatedDatagramsTheSameWayAsPaste() {
        try {
            NearbyPairingUri.parse("hello")
            throw AssertionError("expected failure")
        } catch (error: IllegalArgumentException) {
            assertTrue(error.message!!.contains("不是 Lunet 配对串"))
        }
        val huge = "lunet://pair?v=1&a=192.168.1.2:47990&fp=" + "ab".repeat(300)
        try {
            NearbyPairingUri.parse(huge)
            throw AssertionError("expected failure")
        } catch (error: IllegalArgumentException) {
            assertTrue(error.message!!.contains("配对串过长") || error.message!!.contains("证书指纹"))
        }
    }
}
