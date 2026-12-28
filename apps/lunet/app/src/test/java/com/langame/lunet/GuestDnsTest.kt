package com.langame.lunet

import java.net.InetAddress
import org.junit.Assert.assertEquals
import org.junit.Test

class GuestDnsTest {
    private fun ips(vararg literals: String) = literals.map(InetAddress::getByName)

    @Test
    fun vpnDoesNotInspectOtherNetworksEvenWithoutDns() {
        for (servers in listOf(emptyList(), ips("10.4.0.9", "10.4.0.2"))) {
            val selected = GuestDns.candidates(servers, restrictToActive = true) {
                error("Local DNS must stay out of VPN sessions")
            }
            assertEquals(servers.map { it.hostAddress }, selected)
        }
    }

    @Test
    fun suppliedOrderWinsWithinEachAddressFamilyAndGatewaysComeLast() {
        val active = ips("fe80::2", "2001:db8::2", "10.0.0.9", "10.0.0.2")
        val selected = GuestDns.candidates(active, restrictToActive = false) {
            listOf(
                GuestDns.LocalResolvers(active, ips("10.0.0.1")),
                GuestDns.LocalResolvers(ips("192.0.2.6", "10.0.0.9"), ips("192.0.2.6")),
            )
        }
        val expected = ips("10.0.0.9", "10.0.0.2", "2001:db8::2", "fe80::2", "192.0.2.6", "10.0.0.1")
        assertEquals(expected.map { it.hostAddress }, selected)
    }

    @Test
    fun noUsableAddressLeavesTheGuestResolverUntouched() {
        val selected = GuestDns.candidates(ips("0.0.0.0", "::"), restrictToActive = false) {
            listOf(GuestDns.LocalResolvers(ips("224.0.0.1"), ips("ff02::1")))
        }
        assertEquals(emptyList<String>(), selected)
    }
}
