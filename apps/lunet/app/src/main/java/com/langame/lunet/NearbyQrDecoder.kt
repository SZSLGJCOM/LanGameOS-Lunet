package com.langame.lunet

import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer

/** Finds QR text in one grey (camera Y) plane. The text is untrusted: NearbyPairingUri decides
 * whether it is a Lunet pairing URI. Not thread-safe; one instance per scanning thread. */
internal class NearbyQrDecoder {
    private val reader = MultiFormatReader().apply {
        setHints(mapOf(
            DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
            DecodeHintType.CHARACTER_SET to "UTF-8",
            // lunet-host prints light modules on a dark console; a light terminal theme inverts it.
            DecodeHintType.ALSO_INVERTED to true,
        ))
    }

    /** [luminance] holds [height] rows of [rowStride] bytes; only the first [width] of each row are pixels. */
    fun decode(luminance: ByteArray, rowStride: Int, width: Int, height: Int): String? {
        require(width in 1..rowStride && height > 0 && luminance.size >= rowStride.toLong() * (height - 1) + width)
        val source = PlanarYUVLuminanceSource(luminance, rowStride, height, 0, 0, width, height, false)
        return try {
            reader.decodeWithState(BinaryBitmap(HybridBinarizer(source))).text
        } catch (_: ReaderException) {
            null
        } finally {
            reader.reset()
        }
    }
}
