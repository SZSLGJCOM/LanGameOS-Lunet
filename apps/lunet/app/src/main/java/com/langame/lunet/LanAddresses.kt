package com.langame.lunet

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import java.net.Inet4Address
import java.net.NetworkInterface
import java.net.SocketException

/** Only canonical IPv4 literals. Never resolve a guest-supplied hostname. */
internal fun isLanIpv4(address: String): Boolean {
    val parts = address.split('.')
    if (parts.size != 4) return false
    val octets = parts.map {
        val value = it.toIntOrNull() ?: return false
        if (value !in 0..255 || value.toString() != it) return false
        value
    }
    val (a, b) = octets
    return a == 10 || a == 172 && b in 16..31 || a == 192 && b == 168 || a == 169 && b == 254
}

/** Include LANs without Internet access. A tethering interface may have no Android Network. */
@Suppress("DEPRECATION")
internal fun lanIpv4Addresses(context: Context): List<String> {
    val addresses = linkedSetOf<String>()
    val manager = context.getSystemService(ConnectivityManager::class.java)
    if (manager != null) {
        for (network in manager.allNetworks) {
            val caps = manager.getNetworkCapabilities(network) ?: continue
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) continue
            if (!caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) &&
                !caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) continue
            manager.getLinkProperties(network)?.linkAddresses?.forEach {
                if (it.address is Inet4Address) it.address.hostAddress?.let(addresses::add)
            }
        }
    }
    try {
        val lan = Regex("(wlan|swlan|ap|softap|wifi|br_ap|eth)[0-9]+")
        val interfaces = NetworkInterface.getNetworkInterfaces()
        while (interfaces != null && interfaces.hasMoreElements()) {
            val device = interfaces.nextElement()
            if (!lan.matches(device.name) || !device.isUp) continue
            for (ip in device.inetAddresses) if (ip is Inet4Address) ip.hostAddress?.let(addresses::add)
        }
    } catch (_: SocketException) {
        // An interface may disappear during enumeration. Keep the addresses reported by Android.
    }
    return addresses.filter(::isLanIpv4)
}
