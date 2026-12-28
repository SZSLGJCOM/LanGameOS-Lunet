package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class WakeOnLanTest {
    @Test
    fun normalizes_and_builds_standard_102_byte_magic_packet() {
        assertEquals("AA:BB:CC:11:22:33", WakeOnLan.normalizeMac("aa-bb-cc-11-22-33"))
        assertEquals("AA:BB:CC:11:22:33", WakeOnLan.normalizeMac(" aabb.cc11.2233 "))
        assertNull(WakeOnLan.normalizeMac("not-a-mac"))
        assertNull(WakeOnLan.normalizeMac("aa:bb:cc"))

        val mac = WakeOnLan.parseMacBytes("00:11:22:33:44:55")
        val packet = WakeOnLan.magicPacket(mac)
        assertEquals(102, packet.size)
        for (i in 0 until 6) assertEquals(0xff.toByte(), packet[i])
        for (rep in 0 until 16) {
            assertEquals(0x00.toByte(), packet[6 + rep * 6])
            assertEquals(0x11.toByte(), packet[6 + rep * 6 + 1])
            assertEquals(0x55.toByte(), packet[6 + rep * 6 + 5])
        }
        assertThrows(IllegalArgumentException::class.java) {
            WakeOnLan.parseMacBytes("invalid")
        }
    }

    @Test
    fun extracts_ipv4_and_ipv6_hosts_from_endpoints() {
        assertEquals("192.168.1.50", WakeOnLan.extractHostAddress("192.168.1.50:48010"))
        assertEquals("fe80::1", WakeOnLan.extractHostAddress("[fe80::1]:48010"))
        assertNull(WakeOnLan.extractHostAddress("   "))
    }
}
