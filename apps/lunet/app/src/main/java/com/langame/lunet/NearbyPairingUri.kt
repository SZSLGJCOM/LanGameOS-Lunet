package com.langame.lunet

import java.io.ByteArrayOutputStream
import java.net.InetAddress
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction

/** Same public v1 out-of-band format as lunet-stream-transport::PairingUri. It carries
 * addresses and a certificate pin, never approval or a private identity. No DNS lookup. */
internal data class NearbyPairingUri(val endpoints: List<String>, val fingerprint: String, val name: String?) {
    companion object {
        private const val PREFIX = "lunet://pair?"

        fun parse(raw: String): NearbyPairingUri {
            val text = raw.trim()
            require(text.toByteArray(Charsets.UTF_8).size <= 512) { uiText(R.string.stream_pairing_too_long) }
            require(text.startsWith(PREFIX, ignoreCase = true)) { uiText(R.string.stream_not_pairing) }
            val singleton = mutableMapOf<String, String>()
            val addresses = mutableListOf<String>()
            for (pair in text.substring(PREFIX.length).split('&').filter(String::isNotEmpty)) {
                val separator = pair.indexOf('=')
                require(separator >= 0) { uiText(R.string.stream_pairing_format) }
                val key = pair.substring(0, separator)
                val value = decode(pair.substring(separator + 1))
                when (key) {
                    "a" -> { require(addresses.size < 4) { uiText(R.string.stream_address_limit) }; addresses += endpoint(value) }
                    "v", "fp", "n" -> require(singleton.put(key, value) == null) { uiText(R.string.stream_duplicate_field) }
                }
            }
            require(singleton["v"] == "1") { uiText(R.string.stream_unsupported_version) }
            require(addresses.isNotEmpty()) { uiText(R.string.stream_missing_address) }
            val name = singleton["n"]?.trim()?.takeIf(String::isNotEmpty)?.also {
                require(it.codePointCount(0, it.length) <= 64 && it.none(Char::isISOControl)) { uiText(R.string.stream_invalid_name) }
            }
            return NearbyPairingUri(addresses, fingerprint(requireNotNull(singleton["fp"]) { uiText(R.string.stream_missing_fingerprint) }), name)
        }

        /** A camera result is untrusted text from any QR code: only a complete pairing URI is
         * accepted (never a bare address), and it still needs the normal confirmation code. */
        fun scanned(raw: String): NearbyPairingUri {
            require(raw.trim().startsWith(PREFIX, ignoreCase = true)) { HomeUiText.scanNotPairing }
            return parse(raw)
        }

        fun fingerprint(raw: String): String {
            val text = raw.trim().let { if (it.startsWith("sha256:", true)) it.substring(7) else it }
            require(text.length == 64 && text.all { it in '0'..'9' || it.lowercaseChar() in 'a'..'f' }) { uiText(R.string.stream_invalid_fingerprint) }
            return text.lowercase()
        }

        fun endpoint(text: String): String {
            val separator = text.lastIndexOf(':')
            require(separator > 0) { uiText(R.string.stream_missing_port) }
            val port = text.substring(separator + 1)
            require(port.isNotEmpty() && port.all(Char::isDigit) && port.toIntOrNull() in 1..65535) { uiText(R.string.stream_invalid_port) }
            val host = text.substring(0, separator)
            if (host.startsWith('[') && host.endsWith(']')) {
                val literal = host.substring(1, host.length - 1)
                val parts = literal.split('%')
                require(parts.size <= 2 && (parts.size == 1 || parts[1].toULongOrNull()?.let { it <= UInt.MAX_VALUE.toULong() } == true)) { uiText(R.string.stream_invalid_scope) }
                val ip = parts[0]
                require(':' in ip && ip.all { it in "0123456789abcdefABCDEF:." }) { uiText(R.string.stream_invalid_ipv6) }
                val parsed = InetAddress.getByName(ip) // validated colon-literal: never a DNS name
                require(!parsed.isAnyLocalAddress && !parsed.isMulticastAddress) { uiText(R.string.stream_unreachable_address) }
            } else {
                val octets = host.split('.')
                require(octets.size == 4 && octets.all { part ->
                    part.toIntOrNull()?.let { it in 0..255 && part == it.toString() } == true
                }) { uiText(R.string.stream_address_required) }
                val first = octets[0].toInt()
                require(host != "0.0.0.0" && host != "255.255.255.255" && first !in 224..239) { uiText(R.string.stream_unreachable_address) }
            }
            return text
        }

        private fun decode(value: String): String {
            val bytes = value.toByteArray(Charsets.UTF_8)
            val decoded = ByteArrayOutputStream(bytes.size)
            var index = 0
            while (index < bytes.size) {
                if (bytes[index] == '%'.code.toByte()) {
                    require(index + 2 < bytes.size) { uiText(R.string.stream_invalid_escape) }
                    val a = bytes[index + 1].toInt().toChar().digitToIntOrNull(16)
                    val b = bytes[index + 2].toInt().toChar().digitToIntOrNull(16)
                    require(a != null && b != null) { uiText(R.string.stream_invalid_escape) }
                    decoded.write(a * 16 + b); index += 3
                } else { decoded.write(bytes[index].toInt()); index += 1 }
            }
            return Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(decoded.toByteArray())).toString()
        }
    }
}
