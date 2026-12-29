package com.langame.lunet

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.util.Log
import java.net.Inet4Address
import java.net.InetAddress

/** Only the app's default network can supply resolvers, including on a VPN. */
internal object GuestDns {
    fun publish(context: Context) {
        val (_, servers) = snapshot(context.getSystemService(ConnectivityManager::class.java))
        NativeBridge.setGuestDns(servers.toTypedArray())
    }

    fun watch(context: Context, steam: Boolean): AutoCloseable {
        val manager = context.getSystemService(ConnectivityManager::class.java)
        val route = Route<Network> { network, servers ->
            NativeBridge.setGuestDns(servers.toTypedArray())
            if (steam) SteamApiRoute.refresh(context, network?.takeIf { servers.isNotEmpty() })
        }
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = route.available(network)
            override fun onLinkPropertiesChanged(network: Network, link: LinkProperties) =
                route.changed(network, candidates(link.dnsServers))
            override fun onLost(network: Network) = route.lost(network)
        }
        // Subscribe before reading the initial network. Updates run on Android's
        // connectivity thread, serialized with startup and teardown.
        val registered = synchronized(route) {
            val subscribed = try {
                manager?.registerDefaultNetworkCallback(callback)
                manager != null
            } catch (e: RuntimeException) {
                Log.w("LunetGuestDns", "Cannot observe network changes (${e.javaClass.simpleName})")
                false
            }
            val (network, servers) = snapshot(manager)
            route.available(network, servers)
            subscribed
        }
        return AutoCloseable {
            route.close()
            if (steam) SteamApiRoute.refresh(context, null)
            if (registered) try {
                manager?.unregisterNetworkCallback(callback)
            } catch (e: RuntimeException) {
                Log.w("LunetGuestDns", "Cannot detach network callback (${e.javaClass.simpleName})")
            }
        }
    }

    internal fun collectServers(cm: ConnectivityManager): List<String> = snapshot(cm).second

    private fun snapshot(cm: ConnectivityManager?): Pair<Network?, List<String>> = try {
        val network = cm?.activeNetwork
        val link = network?.let { cm?.getLinkProperties(it) }
        if (network == cm?.activeNetwork) network to candidates(link?.dnsServers.orEmpty())
        else null to emptyList()
    } catch (e: RuntimeException) {
        Log.w("LunetGuestDns", "Cannot read network properties (${e.javaClass.simpleName})")
        null to emptyList()
    }

    internal fun candidates(addresses: List<InetAddress>): List<String> =
        addresses.filterNot { it.isAnyLocalAddress || it.isMulticastAddress }
            .sortedBy {
                when {
                    it is Inet4Address -> 0
                    it.isLinkLocalAddress -> 2
                    else -> 1
                }
            }
            .mapNotNull { it.hostAddress }.distinct()

    internal class Route<N : Any>(private val publish: (N?, List<String>) -> Unit) {
        private var current: N? = null
        private var servers: List<String>? = null
        private var closed = false

        @Synchronized fun available(network: N?, initial: List<String> = emptyList()) {
            if (closed || (network == current && servers != null)) return
            current = network
            servers = initial
            publish(network, initial)
        }

        @Synchronized fun changed(network: N, addresses: List<String>) {
            if (closed || current != network || addresses == servers) return
            servers = addresses
            publish(network, addresses)
        }

        @Synchronized fun lost(network: N) {
            if (current == network) available(null)
        }

        @Synchronized fun close() { closed = true }
    }
}
