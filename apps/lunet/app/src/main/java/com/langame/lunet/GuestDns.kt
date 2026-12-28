package com.langame.lunet

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.NetworkCapabilities
import android.util.Log
import java.net.Inet4Address
import java.net.InetAddress

/** Pass Android's resolvers to the guest. Native code validates and limits resolv.conf entries. */
internal object GuestDns {
    fun publish(context: Context) {
        val servers = try {
            context.getSystemService(ConnectivityManager::class.java)?.let(::collectServers).orEmpty()
        } catch (e: RuntimeException) {
            // Clear the previous network's servers even if Android cannot provide a new snapshot.
            Log.w("LunetGuestDns", "Cannot read network properties (${e.javaClass.simpleName})")
            emptyList()
        }
        NativeBridge.setGuestDns(servers.toTypedArray())
    }

    internal fun collectServers(cm: ConnectivityManager): List<String> {
        val active = cm.activeNetwork
        val activeCaps = active?.let(cm::getNetworkCapabilities)
        val primary = active?.let(cm::getLinkProperties)
        // A network that disappeared during collection might have been a VPN.
        val restrictToActive = active != null && activeCaps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) != false
        return candidates(primary?.dnsServers.orEmpty(), restrictToActive) {
            cm.allNetworks.mapNotNull { network ->
                val caps = if (network == active) activeCaps else cm.getNetworkCapabilities(network)
                if (caps == null || caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) return@mapNotNull null
                if (!caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) &&
                    !caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
                ) return@mapNotNull null
                val link = if (network == active) primary else cm.getLinkProperties(network)
                link?.localResolvers()
            }
        }
    }

    internal data class LocalResolvers(val dns: List<InetAddress>, val gateways: List<InetAddress>)

    private fun LinkProperties.localResolvers() = LocalResolvers(
        dnsServers,
        routes.mapNotNull { if (it.isDefaultRoute) it.gateway else null },
    )

    /** A VPN's empty list is authoritative. Gateways come after all DNS sources. */
    internal fun candidates(
        primary: List<InetAddress>,
        restrictToActive: Boolean,
        local: () -> List<LocalResolvers>,
    ): List<String> {
        val servers = linkedSetOf<String>()
        fun append(addresses: List<InetAddress>) {
            addresses.filterNot { it.isAnyLocalAddress || it.isMulticastAddress }
                .sortedBy {
                    when {
                        it is Inet4Address -> 0
                        it.isLinkLocalAddress -> 2
                        else -> 1
                    }
                }
                .mapNotNullTo(servers) { it.hostAddress }
        }

        append(primary)
        if (!restrictToActive) {
            val networks = local()
            networks.forEach { append(it.dns) }
            networks.forEach { append(it.gateways) }
        }
        return servers.toList()
    }
}
