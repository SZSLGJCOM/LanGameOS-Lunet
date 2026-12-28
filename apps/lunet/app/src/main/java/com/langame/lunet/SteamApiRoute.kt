package com.langame.lunet

import android.content.Context
import android.net.ConnectivityManager
import android.util.Log
import java.io.File
import java.io.IOException
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.file.Files
import java.nio.file.StandardOpenOption
import java.util.concurrent.Executors
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/**
 * Some networks return a mix of reachable and stalled Steam Directory addresses.
 * While the guest starts, try the TLS handshake for up to three answers in parallel.
 * No HTTP requests or account data. The guest can only prefer a result already in
 * its own DNS reply, and never waits for this optional hint.
 */
internal object SteamApiRoute {
    private const val HOST = "api.steampowered.com"
    private const val TIMEOUT_MS = 2_000
    private var pending: Any? = null

    @Synchronized
    fun start(context: Context) {
        val hint = File(context.filesDir, "guest/run/steam-api.preferred")
        val ticket = Any()
        pending = ticket
        if (hint.exists() && !hint.delete()) return
        if (context.getSystemService(ConnectivityManager::class.java)?.defaultProxy != null) return
        val workers = Executors.newFixedThreadPool(3)
        workers.execute {
            try {
                val addresses = candidates(InetAddress.getAllByName(HOST))
                if (addresses.size > 1) {
                    for (address in addresses) workers.execute {
                        try {
                            handshake(address)
                            publish(ticket, hint, address)
                        } catch (_: IOException) {
                            // An unreachable endpoint leaves every other candidate eligible.
                        }
                    }
                }
            } catch (_: IOException) {
                // Steam has its own resolver, including when Android DNS is unavailable.
            } finally {
                workers.shutdown()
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
            Files.write(hint.toPath(), ip.toByteArray(), StandardOpenOption.CREATE_NEW)
            Log.i("LinuxSession", "Steam API TLS candidate ready")
        } catch (_: IOException) {
            Log.w("LinuxSession", "Steam API preference unavailable, keeping DNS order")
        }
    }
}
