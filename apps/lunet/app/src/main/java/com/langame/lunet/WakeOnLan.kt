package com.langame.lunet

import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress

internal object WakeOnLan {
    /** Normalize a MAC address string to `AA:BB:CC:DD:EE:FF` or return `null` if invalid. */
    fun normalizeMac(raw: String): String? {
        val hex = buildString(12) {
            for (ch in raw.trim()) {
                when (ch) {
                    ':', '-', '.' -> Unit
                    in '0'..'9', in 'a'..'f', in 'A'..'F' -> append(ch.uppercaseChar())
                    else -> return null
                }
            }
        }
        if (hex.length != 12) return null
        return (0 until 6).joinToString(":") { idx -> hex.substring(idx * 2, idx * 2 + 2) }
    }

    /** Parse `AA:BB:CC:DD:EE:FF` (or `AA-BB-...` / `AABBCCDDEEFF`) into 6 bytes. */
    fun parseMacBytes(raw: String): ByteArray {
        val normalized = normalizeMac(raw)
            ?: throw IllegalArgumentException(uiText(R.string.stream_mac_example))
        return ByteArray(6) { idx ->
            normalized.substring(idx * 3, idx * 3 + 2).toInt(16).toByte()
        }
    }

    /** Build a standard 102-byte AMD Magic Packet (`6x 0xFF` + `16x MAC`). */
    fun magicPacket(macBytes: ByteArray): ByteArray {
        require(macBytes.size == 6) { "MAC must be 6 bytes" }
        val packet = ByteArray(102)
        for (i in 0 until 6) packet[i] = 0xff.toByte()
        for (rep in 0 until 16) {
            System.arraycopy(macBytes, 0, packet, 6 + rep * 6, 6)
        }
        return packet
    }

    /** Extract bare host/IP from `host:port` or `[ipv6]:port`. */
    fun extractHostAddress(endpoint: String): String? {
        val trimmed = endpoint.trim()
        if (trimmed.isEmpty()) return null
        if (trimmed.startsWith('[')) {
            val end = trimmed.indexOf(']')
            if (end > 1) return trimmed.substring(1, end)
        }
        val colon = trimmed.lastIndexOf(':')
        return if (colon > 0) trimmed.substring(0, colon) else trimmed
    }

    /**
     * Send Magic Packet over UDP to `255.255.255.255` and (when `endpoint` resolves to IPv4)
     * both its `/24` directed broadcast and exact IP on ports 9 and 7. Call from a worker thread.
     */
    fun send(mac: String, endpoint: String? = null) {
        val payload = magicPacket(parseMacBytes(mac))
        val targets = linkedSetOf("255.255.255.255")
        val hostStr = endpoint?.let(::extractHostAddress)
        if (hostStr != null) {
            runCatching { InetAddress.getByName(hostStr) }.getOrNull()?.let { addr ->
                if (addr is Inet4Address) {
                    val b = addr.address
                    targets += "${b[0].toInt() and 0xff}.${b[1].toInt() and 0xff}.${b[2].toInt() and 0xff}.255"
                    addr.hostAddress?.let(targets::add)
                }
            }
        }
        DatagramSocket().use { socket ->
            socket.broadcast = true
            var sentAny = false
            var lastError: Exception? = null
            for (targetHost in targets) {
                val addr = runCatching { InetAddress.getByName(targetHost) }.getOrNull() ?: continue
                for (port in intArrayOf(9, 7)) {
                    try {
                        socket.send(DatagramPacket(payload, payload.size, addr, port))
                        sentAny = true
                    } catch (e: Exception) {
                        lastError = e
                    }
                }
            }
            if (!sentAny) {
                throw lastError ?: IllegalStateException(uiText(R.string.stream_wake_failed))
            }
        }
    }
}
