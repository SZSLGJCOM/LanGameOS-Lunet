package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class NearbyPairingUriTest {
    private val digest = "4c450b4be328f51c8c05b5e95525ccfe319ff59742edf4d186e6a91812dacb23"
    private val uri = "lunet://pair?v=1&a=192.168.31.150:47990&fp=sha256:$digest"

    @Test fun rustHostFixturePreservesIpv6ScopeNameAndPin() {
        val parsed = NearbyPairingUri.parse("LUNET://PAIR?v=1&a=192.168.31.150:47990&a=%5Bfe80::1%253%5D:47990&fp=SHA256:${digest.uppercase()}&n=PC%20%E6%A1%8C%E9%9D%A2")
        assertEquals(listOf("192.168.31.150:47990", "[fe80::1%3]:47990"), parsed.endpoints)
        assertEquals(digest, parsed.fingerprint)
        assertEquals("PC 桌面", parsed.name)
    }

    @Test fun plusIsLiteralAndUnknownFieldsDoNotChangeTrust() {
        assertEquals("PC+1", NearbyPairingUri.parse("$uri&n=PC+1&future=true").name)
        assertEquals(digest, NearbyPairingUri.parse("$uri&approval=true").fingerprint)
    }

    @Test fun rejectsAmbiguousPinsBadEscapesAndUnsupportedVersions() {
        for (text in listOf("$uri&fp=$digest", "$uri&v=1", "$uri&n=A&n=B", "$uri&n=%GG", "$uri&n=%FF", uri.replace("v=1", "v=2"), uri.replace("lunet://pair?", "https://pair?"), "$uri#ignored")) {
            assertThrows(Exception::class.java) { NearbyPairingUri.parse(text) }
        }
    }

    @Test fun scannedAcceptsOnlyCompletePairingUris() {
        assertEquals(NearbyPairingUri.parse(uri), NearbyPairingUri.scanned("  $uri\n"))
        for (text in listOf("", "192.168.31.150:47990", digest, "https://example.com/?u=$uri", "lunet:/pair?v=1")) {
            val failure = assertThrows(IllegalArgumentException::class.java) { NearbyPairingUri.scanned(text) }
            assertEquals(HomeUiText.scanNotPairing, failure.message)
        }
        // A Lunet-looking code still gets the full parser: no shortcut around address or pin checks.
        assertThrows(Exception::class.java) { NearbyPairingUri.scanned(uri.replace("192.168.31.150", "example.com")) }
        assertThrows(Exception::class.java) { NearbyPairingUri.scanned(uri.replace("v=1", "v=2")) }
    }

    @Test fun rejectsDnsUnspecifiedMulticastInvalidPortsAndTooManyAddresses() {
        for (address in listOf("example.com:47990", "0.0.0.0:47990", "224.0.0.1:47990", "255.255.255.255:1", "[::]:47990", "[ff02::1]:47990", "127.0.0.1:0", "127.0.0.1:65536")) {
            assertThrows(Exception::class.java) { NearbyPairingUri.parse(uri.replace("192.168.31.150:47990", address)) }
        }
        assertThrows(Exception::class.java) { NearbyPairingUri.parse(uri + "&a=127.0.0.1:1".repeat(4)) }
        assertThrows(Exception::class.java) { NearbyPairingUri.parse("$uri&n=" + "a".repeat(65)) }
    }
}
