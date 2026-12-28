package com.langame.lunet

import android.app.Dialog
import android.app.Instrumentation
import android.content.Context
import android.net.ConnectivityManager
import android.os.Bundle
import android.os.SystemClock
import android.widget.TextView
import java.net.DatagramPacket
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.MulticastSocket
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.util.UUID
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/** LAN checks stay on the test network. Only the separate Internet check contacts public hosts. */
internal object PcLanChecks {
    /** Same DNS handoff as a guest launch, then Android DNS and TLS. No HTTP or account data. */
    fun internet(context: Context): String {
        val manager = checkNotNull(context.getSystemService(ConnectivityManager::class.java))
        check(GuestDns.collectServers(manager).isNotEmpty()) { "No guest resolver candidates" }
        GuestDns.publish(context)
        val factory = SSLSocketFactory.getDefault() as SSLSocketFactory
        for (host in listOf("api.steampowered.com", "store.epicgames.com")) {
            val endpoints = InetAddress.getAllByName(host)
            check(endpoints.isNotEmpty()) { "No DNS answer for $host" }
            var failure: java.io.IOException? = null
            for (address in endpoints.take(3)) {
                try {
                    Socket().use { tcp ->
                        tcp.connect(InetSocketAddress(address, 443), 5_000)
                        (factory.createSocket(tcp, host, 443, true) as SSLSocket).use { tls ->
                            tls.soTimeout = 5_000
                            tls.sslParameters = tls.sslParameters.apply { endpointIdentificationAlgorithm = "HTTPS" }
                            tls.startHandshake()
                        }
                    }
                    failure = null
                    break
                } catch (error: java.io.IOException) {
                    failure = error
                }
            }
            if (failure != null) throw IllegalStateException("TLS failed for $host", failure)
        }
        return "Guest DNS handoff and Android DNS/TLS to Steam and Epic passed. No login or game exercised.\n"
    }

    fun run(test: Instrumentation, mode: String, options: Bundle): String {
        val context = test.targetContext
        check(LocalNetworkPermission.granted(context)) { "Grant local network access in Lunet first" }
        val key = "pc-lan-check-" + UUID.randomUUID()
        val session = PcGameLan(context)
        val activity = if (mode == "ui") launchProbeActivity(test) as MainActivity else null
        var dialog: Dialog? = null
        try {
            check(PcGameLan.setting(context, key) == false)
            session.session(key)
            session.visible(true)
            if (activity != null) {
                test.onMainChecked("Open PC LAN settings") {
                    PcGameLan.show(activity, key, activity::withLocalNetwork, session) { dialog = it }
                }
                clickLunetDialog(test, "开启搜房辅助")
                check(PcGameLan.setting(context, key) == true)
                val deadline = SystemClock.elapsedRealtime() + 8_000
                val addresses = lanIpv4Addresses(context)
                while (true) {
                    val text = test.onMainChecked("Read game IP") {
                        dialog?.window?.decorView?.findViewWithTag<TextView>("game-lan-addresses")?.text.toString()
                    }
                    if (addresses.isNotEmpty() && addresses.all { it in text }) break
                    check(SystemClock.elapsedRealtime() < deadline) { "LAN addresses missing" }
                    Thread.sleep(50)
                }
                clickLunetDialog(test, "关闭搜房辅助")
                check(PcGameLan.setting(context, key) == false)
                clickLunetDialog(test, "返回游戏")
                val value = UUID.randomUUID().toString()
                val login = SaveDavLogin("https://example.invalid/saves", "test", value)
                val sealed = SaveDavVault.seal(login, key)
                check(value !in sealed && SaveDavVault.unseal(sealed, key).password == value)
                check(runCatching { SaveDavVault.unseal(sealed, "other") }.isFailure)
                return "PC LAN IP, per-title toggle and Android Keystore WebDAV credential binding passed.\n"
            }
            require(mode == "host" || mode == "join")
            check(PcGameLan.setting(context, key, true) == true)
            session.visible(true)
            val own = options.getString("own")!!
            val peer = options.getString("peer")!!
            val token = options.getString("nonce")!!
            require(own in lanIpv4Addresses(context) && isLanIpv4(peer) && peer != own)
            require(token.matches(Regex("[a-f0-9]{32}")))
            return exchange(mode == "host", InetAddress.getByName(own), InetAddress.getByName(peer), token)
        } finally {
            session.visible(false)
            session.session(null)
            PcGameLan.setting(context, key, false)
            if (activity != null) test.onMainChecked("Close LAN checks") { dialog?.dismiss(); activity.finish() }
        }
    }

    private fun exchange(host: Boolean, own: InetAddress, peer: InetAddress, nonce: String): String {
        val port = 37629
        val group = InetAddress.getByName("239.255.76.78")
        val iface = checkNotNull(NetworkInterface.getByInetAddress(own))
        fun MulticastSocket.sendProbe(address: InetAddress, kind: String) {
            val data = "lunet-test-$kind-$nonce".toByteArray()
            send(DatagramPacket(data, data.size, address, port))
        }
        MulticastSocket(null).use { udp ->
            udp.networkInterface = iface
            udp.timeToLive = 1
            udp.broadcast = true
            if (!host) {
                udp.bind(InetSocketAddress(own, 0))
                val broadcast = iface.interfaceAddresses.first { it.address == own }.broadcast
                Socket().use { tcp ->
                    tcp.bind(InetSocketAddress(own, 0))
                    tcp.connect(InetSocketAddress(peer, port), 5000)
                    tcp.soTimeout = 8000
                    tcp.getOutputStream().write(nonce.toByteArray())
                    repeat(3) {
                        udp.sendProbe(group, "multicast")
                        if (broadcast != null) udp.sendProbe(broadcast, "broadcast")
                        udp.sendProbe(peer, "unicast")
                        Thread.sleep(75)
                    }
                    check(tcp.getInputStream().read() == 1)
                }
                return "PC LAN TCP acknowledgement and UDP send passed.\n"
            }
            udp.bind(InetSocketAddress(port))
            udp.joinGroup(InetSocketAddress(group, port), iface)
            return ServerSocket(port, 1, own).use { server ->
                server.soTimeout = 30_000
                server.accept().use { tcp ->
                    check(tcp.inetAddress == peer)
                    tcp.soTimeout = 5000
                    val greeting = ByteArray(nonce.length)
                    java.io.DataInputStream(tcp.getInputStream()).readFully(greeting)
                    check(greeting.decodeToString() == nonce)
                    val seen = mutableSetOf<String>()
                    val deadline = SystemClock.elapsedRealtime() + 3500
                    udp.soTimeout = 500
                    while (SystemClock.elapsedRealtime() < deadline && seen.size < 3) {
                        val packet = DatagramPacket(ByteArray(128), 128)
                        try { udp.receive(packet) } catch (_: SocketTimeoutException) { continue }
                        if (packet.address != peer) continue
                        val text = String(packet.data, 0, packet.length, Charsets.UTF_8)
                        for (kind in listOf("unicast", "multicast", "broadcast")) {
                            if (text == "lunet-test-$kind-$nonce") seen += kind
                        }
                    }
                    check("unicast" in seen) { "UDP direct packet missing, got $seen" }
                    tcp.getOutputStream().write(1)
                    "PC LAN TCP connected, received UDP $seen. Game protocol not exercised.\n"
                }
            }
        }
    }
}
