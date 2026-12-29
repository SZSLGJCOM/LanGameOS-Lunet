package com.langame.lunet

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.util.Log
import java.io.File
import java.io.IOException
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.file.Files
import java.nio.file.StandardOpenOption
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/**
 * Some networks return a mix of reachable and stalled Steam Directory addresses.
 * On each new network, try the TLS handshake for up to three answers in parallel.
 * No HTTP requests or account data. The guest can only prefer a result already in
 * its own DNS reply, and never waits for this optional hint.
 */
internal object SteamApiRoute {
    private const val HOST = "api.steampowered.com"
    private const val TIMEOUT_MS = 2_000
    private val workers = ThreadPoolExecutor(3, 3, 5L, TimeUnit.SECONDS, LinkedBlockingQueue()).apply {
        allowCoreThreadTimeOut(true)
    }
    @Volatile private var pending: Any? = null

    @Synchronized
    fun refresh(context: Context, network: Network?) {
        val hint = File(context.filesDir, "guest/run/steam-api.preferred")
        pending = null
        if (hint.exists() && !hint.delete()) return
        if (network == null) return
        val manager = context.getSystemService(ConnectivityManager::class.java) ?: return
        val ticket = Any()
        pending = ticket
        workers.execute {
            try {
                if (pending !== ticket || manager.activeNetwork != network || manager.defaultProxy != null) return@execute
                val addresses = candidates(InetAddress.getAllByName(HOST))
                if (addresses.size > 1) {
                    for (address in addresses) workers.execute probe@{
                        try {
                            if (pending !== ticket || manager.activeNetwork != network) return@probe
                            handshake(address)
                            if (manager.activeNetwork == network) publish(ticket, hint, address)
                        } catch (_: IOException) {
                            // An unreachable endpoint leaves every other candidate eligible.
                        }
                    }
                }
            } catch (_: IOException) {
                // Steam has its own resolver, including when Android DNS is unavailable.
            }
        }
    }

    fun candidates(addresses: Array<InetAddress>) = addresses.filterIsInstance<Inet4Address>()
        .filterNot { it.isAnyLocalAddress || it.isLoopbackAddress || it.isLinkLocalAddress ||
            it.isSiteLocalAddress || it.isMulticastAddress }
        .distinct().take(3)

    private fun handshake(address: Inet4Address) {
        Socket().use { tcp ->
            tcp.connect(InetSocketAddress(address, 443), TIMEOUT_MS)
            val factory = SSLSocketFactory.getDefault() as SSLSocketFactory
            (factory.createSocket(tcp, HOST, 443, true) as SSLSocket).use { tls ->
                tls.soTimeout = TIMEOUT_MS
                tls.sslParameters = tls.sslParameters.apply { endpointIdentificationAlgorithm = "HTTPS" }
                tls.startHandshake()
            }
        }
    }

    @Synchronized
    private fun publish(ticket: Any, hint: File, address: Inet4Address) {
        if (pending !== ticket) return
        pending = null
        try {
            val ip = address.hostAddress ?: return
            Files.createDirectories(hint.toPath().parent)
            Files.write(hint.toPath(), ip.toByteArray(), StandardOpenOption.CREATE_NEW)
            Log.i("LinuxSession", "Steam API TLS candidate ready")
        } catch (_: IOException) {
            Log.w("LinuxSession", "Steam API preference unavailable, keeping DNS order")
        }
    }
}
