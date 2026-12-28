package com.langame.lunet

import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class NearbyQrDecoderTest {
    private val digest = "4c450b4be328f51c8c05b5e95525ccfe319ff59742edf4d186e6a91812dacb23"
    // Same URI the fixture below encodes.
    private val hostUri = "lunet://pair?v=1&a=192.168.31.150:47990&a=%5Bfe80::1%253%5D:47990&fp=sha256:$digest&n=PCOD"

    /** Grey plane with camera-style row padding: [scale] pixels per module, light = 255. */
    private class Frame(val pixels: ByteArray, val stride: Int, val width: Int, val height: Int)

    private fun frame(modules: List<BooleanArray>, scale: Int = 4, inverted: Boolean = false): Frame {
        val width = modules.first().size * scale + 40
        val height = modules.size * scale + 40
        val stride = width + 24
        val background = if (inverted) 0 else 255
        val pixels = ByteArray(stride * height) { background.toByte() }
        modules.forEachIndexed { row, line ->
            line.forEachIndexed { column, dark ->
                val value = if (dark != inverted) 0 else 255
                for (dy in 0 until scale) for (dx in 0 until scale) {
                    pixels[(20 + row * scale + dy) * stride + 20 + column * scale + dx] = value.toByte()
                }
            }
        }
        return Frame(pixels, stride, width, height)
    }

    private fun encoded(text: String): List<BooleanArray> {
        val matrix = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.MARGIN to 4))
        return (0 until matrix.height).map { y -> BooleanArray(matrix.width) { x -> matrix[x, y] } }
    }

    /** lunet-host pairing_qr::render output: two modules per cell, light modules drawn as glyph
     * on a dark console (full block = both light, space = both dark). */
    private fun hostConsole(): List<BooleanArray> {
        val art = requireNotNull(javaClass.getResourceAsStream("host-pairing-qr.txt")).use { it.readBytes().toString(Charsets.UTF_8) }
        return art.lines().filter(String::isNotEmpty).flatMap { line ->
            fun dark(upper: Boolean) = BooleanArray(line.length) { index ->
                when (line[index]) {
                    '\u2588' -> false; ' ' -> true
                    '\u2580' -> !upper; '\u2584' -> upper
                    else -> error("unexpected glyph ${line[index]}")
                }
            }
            listOf(dark(true), dark(false))
        }
    }

    private fun decode(frame: Frame) = NearbyQrDecoder().decode(frame.pixels, frame.stride, frame.width, frame.height)

    @Test fun hostConsoleQrDecodesToTheSamePairingUriAsPaste() {
        val text = requireNotNull(decode(frame(hostConsole())))
        assertEquals(hostUri, text)
        assertEquals(NearbyPairingUri.parse(hostUri), NearbyPairingUri.scanned(text))
        assertEquals("PCOD", NearbyPairingUri.scanned(text).name)
    }

    @Test fun lightTerminalThemeInvertedHostQrStillDecodes() {
        assertEquals(hostUri, decode(frame(hostConsole(), inverted = true)))
    }

    @Test fun ordinaryQrWithRowPaddingDecodes() {
        val uri = "lunet://pair?v=1&a=192.168.31.150:47990&fp=sha256:$digest"
        assertEquals(uri, decode(frame(encoded(uri), scale = 3)))
    }

    @Test fun otherQrPayloadsAreRejectedWithScanMessage() {
        for (payload in listOf("https://example.com/pair", "WIFI:T:WPA;S:home;P:secret;;", "192.168.31.150:47990")) {
            val text = requireNotNull(decode(frame(encoded(payload))))
            val failure = assertThrows(IllegalArgumentException::class.java) { NearbyPairingUri.scanned(text) }
            assertEquals(HomeUiText.scanNotPairing, failure.message)
        }
    }

    @Test fun framesWithoutQrReturnNothing() {
        assertNull(decode(Frame(ByteArray(64 * 48) { 128.toByte() }, 64, 64, 48)))
    }
}
