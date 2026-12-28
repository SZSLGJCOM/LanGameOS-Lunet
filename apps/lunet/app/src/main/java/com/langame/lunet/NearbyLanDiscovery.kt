package com.langame.lunet

import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.SocketTimeoutException
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Out-of-band LAN probe for Lunet hosts. The reply is a pairing URI; it is not
 * approval and does not expand trust. Same public v1 constants as
 * lunet-stream-transport::discovery.
 */
internal object NearbyLanDiscovery {
    const val PORT = 47989
    const val PROBE = "lunet-discover/1"
    const val MAX_DATAGRAM = 512

    fun probe(
        cancelled: AtomicBoolean,
        timeoutMs: Long = 2_500,
        onHost: (NearbyPairingUri) -> Unit,
    ) {
        DatagramSocket().use { socket ->
            socket.broadcast = true
            socket.soTimeout = 400
            val payload = PROBE.toByteArray(Charsets.US_ASCII)
            socket.send(
                DatagramPacket(payload, payload.size, InetAddress.getByName("255.255.255.255"), PORT),
            )
            val deadline = System.nanoTime() + timeoutMs * 1_000_000L
            val seen = HashSet<String>()
            val buffer = ByteArray(MAX_DATAGRAM)
            while (!cancelled.get() && System.nanoTime() < deadline) {
                try {
                    val packet = DatagramPacket(buffer, buffer.size)
                    socket.receive(packet)
                    if (packet.length > MAX_DATAGRAM) continue
                    val parsed = NearbyPairingUri.parse(
                        String(packet.data, packet.offset, packet.length, Charsets.UTF_8),
                    )
                    if (seen.add(parsed.fingerprint)) onHost(parsed)
                } catch (_: SocketTimeoutException) {
                    // Keep listening until the overall deadline.
                }
            }
        }
    }
}
