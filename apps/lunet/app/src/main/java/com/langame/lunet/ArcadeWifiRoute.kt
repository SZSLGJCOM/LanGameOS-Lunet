package com.langame.lunet

import android.content.Context
import android.net.ConnectivityManager
import android.net.InetAddresses
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.Looper
import android.util.Log
import java.net.Inet4Address

/** Observe only Wi-Fi paths to this cabinet. The game socket alone decides whether play can continue. */
internal class ArcadeWifiRoute private constructor(
    private val manager: ConnectivityManager,
    room: ArcadeLan,
    private val changed: () -> Unit,
) : ConnectivityManager.NetworkCallback(), AutoCloseable {
    private val hosting = room.hosting
    private val host = InetAddresses.parseNumericAddress(room.address) as Inet4Address
    private val paths = mutableMapOf<Network, Set<Inet4Address>>()
    private var closed = false

    override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
        if (closed) return
        val addresses = properties.linkAddresses.mapNotNull { it.address as? Inet4Address }.toSet()
        val matches = if (hosting) host in addresses else properties.routes.any {
            !it.isDefaultRoute && !it.hasGateway() && it.matches(host)
        }
        val previous = if (matches) paths.put(network, addresses) else paths.remove(network)
        if (previous != null && (!matches || previous != addresses)) changed()
    }

    override fun onLost(network: Network) {
        if (!closed && paths.remove(network) != null) changed()
    }

    override fun close() {
        if (closed) return
        closed = true
        try {
            manager.unregisterNetworkCallback(this)
        } catch (error: RuntimeException) {
            Log.w("Arcade", "Could not unregister Wi-Fi path observer", error)
        }
    }

    companion object {
        fun observe(context: Context, room: ArcadeLan, changed: () -> Unit): ArcadeWifiRoute? {
            val manager = context.getSystemService(ConnectivityManager::class.java) ?: return null
            val request = NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_WIFI).build()
            val observer = ArcadeWifiRoute(manager, room, changed)
            return try {
                manager.registerNetworkCallback(request, observer, Handler(Looper.getMainLooper()))
                observer
            } catch (error: RuntimeException) {
                // Callback quotas and vendor restrictions must not interrupt an established match.
                Log.w("Arcade", "Wi-Fi path information unavailable", error)
                null
            }
        }
    }
}
