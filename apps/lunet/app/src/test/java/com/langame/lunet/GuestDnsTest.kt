package com.langame.lunet

import java.net.InetAddress
import org.junit.Assert.assertEquals
import org.junit.Test

class GuestDnsTest {
    private fun ips(vararg literals: String) = literals.map(InetAddress::getByName)

    @Test
    fun newVpnDropsWifiResolversBeforeItsOwnListArrives() {
        val updates = mutableListOf<List<String>>()
        val route = GuestDns.Route<String> { _, servers -> updates += servers }
        val wifi = listOf("192.0.2.9")
        val vpn = listOf("10.4.0.9", "10.4.0.2")
        route.available("wifi", wifi)
        route.available("vpn")
        route.changed("wifi", wifi)
        route.changed("vpn", emptyList())
        assertEquals(listOf(wifi, emptyList()), updates)
        route.changed("vpn", vpn)
        route.lost("wifi")
        assertEquals(listOf(wifi, emptyList(), vpn), updates)
    }

    @Test
    fun suppliedOrderWinsWithinEachAddressFamilyAndDuplicatesAreRemoved() {
        val active = ips("fe80::2", "2001:db8::2", "10.0.0.9", "10.0.0.2", "10.0.0.9")
        val selected = GuestDns.candidates(active)
        val expected = ips("10.0.0.9", "10.0.0.2", "2001:db8::2", "fe80::2")
        assertEquals(expected.map { it.hostAddress }, selected)
    }

    @Test
    fun noUsableAddressPublishesAnEmptyList() {
        val selected = GuestDns.candidates(ips("0.0.0.0", "::", "224.0.0.1", "ff02::1"))
        assertEquals(emptyList<String>(), selected)
    }

    @Test
    fun offlineLaunchRecoversAndIgnoresCallbacksAfterClose() {
        val updates = mutableListOf<Pair<String?, List<String>>>()
        val route = GuestDns.Route<String> { network, servers -> updates += network to servers }
        val dns = listOf("192.0.2.1")
        route.available(null)
        route.available("wifi")
        route.changed("wifi", dns)
        route.changed("wifi", dns)
        route.lost("wifi")
        route.available("mobile")
        route.changed("mobile", dns)
        route.close()
        route.changed("mobile", emptyList())
        route.lost("mobile")
        route.available("wifi")
        assertEquals(listOf(
            null to emptyList<String>(), "wifi" to emptyList(), "wifi" to dns,
            null to emptyList(), "mobile" to emptyList(), "mobile" to dns,
        ), updates)
    }

    @Test
    fun initialCallbackDoesNotRestartProbeUnlessResolversChange() {
        val dns = listOf("192.0.2.1")
        val next = listOf("192.0.2.2")
        val updates = mutableListOf<List<String>>()
        val route = GuestDns.Route<String> { _, servers -> updates += servers }
        route.available("wifi", dns)
        route.available("wifi")
        route.changed("wifi", dns)
        route.changed("wifi", next)
        assertEquals(listOf(dns, next), updates)
    }
}
