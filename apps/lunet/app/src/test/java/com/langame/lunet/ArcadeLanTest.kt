package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ArcadeLanTest {
    @Test fun hostSeesOnlyTheCurrentJoinProblemAndSupportsEarlierWorkers() {
        fun notice(reason: Long) = arcadeOpenSeatHint(longArrayOf(-1, 2, 3, 600, 5, 1, 600, reason))
        assertEquals(R.string.arcade_lan_wait, arcadeOpenSeatHint(longArrayOf(-1, 2, 3, 600, 5, 1, 600)))
        assertEquals(R.string.arcade_lan_wait, notice(0))
        assertEquals(R.string.arcade_lan_join_wrong_code, notice(1))
        assertEquals(R.string.arcade_lan_join_wrong_game, notice(2))
        assertEquals(R.string.arcade_lan_join_wrong_firmware, notice(3))
        assertEquals(R.string.arcade_lan_join_wrong_state, notice(4))
        assertEquals(R.string.arcade_lan_join_interrupted, notice(5))
        assertEquals(R.string.arcade_lan_guest_left, notice(6))
        assertEquals(R.string.arcade_lan_wait, notice(99))
    }

    @Test fun acceptsLocalNetworksAndHotspotAddresses() {
        for (address in listOf("10.0.0.2", "172.16.0.1", "172.31.255.254", "192.168.43.1", "169.254.2.4")) {
            assertTrue(address, ArcadeLan.validAddress(address))
        }
    }

    @Test fun rejectsHostnamesPortsAndNonLocalOrAmbiguousAddresses() {
        for (address in listOf("host.local", "127.0.0.1", "0.0.0.0", "172.15.0.1", "172.32.0.1", "192.169.0.1",
            "169.255.0.1", "10.0.0.256", "10.1", "10.01.0.1", "10.0.0.1:37623", "10.+0.0.1", "10.0.-1.1",
            "::ffff:192.168.1.1", "10.0.0.", "10.0.0.1.")) {
            assertFalse(address, ArcadeLan.validAddress(address))
        }
    }

    @Test fun codeKeepsLeadingZeroesAndRequiresSixAsciiDigits() {
        assertTrue(ArcadeLan.validCode("000042"))
        for (code in listOf("", "12345", "1234567", "12345 ", "+23456", "１２３４５６")) {
            assertFalse(ArcadeLan.validCode(code))
        }
    }
}
