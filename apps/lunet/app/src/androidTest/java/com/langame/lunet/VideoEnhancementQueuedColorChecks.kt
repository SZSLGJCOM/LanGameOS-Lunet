package com.langame.lunet

import android.graphics.PixelFormat
import android.graphics.SurfaceTexture
import android.hardware.DataSpace
import android.hardware.HardwareBuffer
import android.media.Image
import android.media.ImageReader
import android.media.ImageWriter
import android.os.Handler
import android.os.HandlerThread
import android.view.Surface
import java.lang.reflect.InvocationTargetException
import kotlin.math.abs

/** Reads the actual queued buffer's metadata, not a producer setter's readback or PixelCopy's
 * window-level color hint. CPU pixels exist only in this independent test producer/consumer. */
internal fun verifyEnhancementQueuedColor(): String {
    val target = VideoTarget("video/avc", 16, 16, 30, 1)
    val callbacks = HandlerThread("lunet-queued-color").apply { start() }
    var readerToClose: ImageReader? = null
    var outputToClose: VideoEnhancementOutput? = null
    var writer: ImageWriter? = null
    try {
        val reader = ImageReader.newInstance(16, 16, PixelFormat.RGBA_8888, 2,
            HardwareBuffer.USAGE_GPU_COLOR_OUTPUT or HardwareBuffer.USAGE_CPU_READ_OFTEN)
        readerToClose = reader
        val original = reader.surface
        val output = VideoEnhancementOutput(original, VideoEnhancement.SHARPEN, Handler(callbacks.looper)) { false }
        outputToClose = output
        val configure = NativeBridge::class.java.getDeclaredMethod("configureEnhancementOutputSrgb", Surface::class.java)
        val nullFailure = runCatching { configure.invoke(null, null) }.exceptionOrNull()
        check(nullFailure is InvocationTargetException && nullFailure.cause is IllegalStateException)
        val detached = SurfaceTexture(false)
        try {
            val released = Surface(detached).also { it.release() }
            check(runCatching { NativeBridge.configureEnhancementOutputSrgb(released) }.exceptionOrNull() is IllegalStateException)
        } finally { detached.release() }
        output.prepare(target)
        check(output.enhanced) { output.details }
        val input = output.decoderSurface
        writer = ImageWriter.newInstance(input, 2, PixelFormat.RGBA_8888)
        val samples = listOf(DataSpace.DATASPACE_SRGB to intArrayOf(5, 102, 255),
            DataSpace.DATASPACE_BT709 to intArrayOf(14, 115, 255),
            DataSpace.DATASPACE_SRGB_LINEAR to intArrayOf(38, 170, 255),
            0x201 to intArrayOf(5, 102, 255), 0x104 to intArrayOf(14, 115, 255),
            0x200 to intArrayOf(38, 170, 255))
        for ((index, sample) in samples.withIndex()) {
            val timestamp = 10_000_000L + index * 33_333_333L
            queueColor(writer, sample.first, timestamp)
            awaitDecodedEnhancement("queued color enters production enhancement") { output.presentLatest() }
            check(output.lastSubmittedDataSpace == sample.first && output.lastSubmittedTimestampNanos == timestamp)
            acquireColor(reader).use { image ->
                check(image.dataSpace == DataSpace.DATASPACE_SRGB) { "Queued buffer lost sRGB: ${image.dataSpace}" }
                check(image.timestamp == timestamp) { "Queued output timestamp changed: ${image.timestamp}" }
                val plane = image.planes.single()
                for (channel in 0..2) {
                    val actual = plane.buffer.get(channel).toInt() and 255
                    check(abs(actual - sample.second[channel]) <= 1) {
                        "Queued source=${sample.first} channel=$channel actual=$actual expected=${sample.second[channel]}"
                    }
                }
            }
        }
        queueColor(writer, DataSpace.DATASPACE_UNKNOWN, 200_000_000L)
        var rejected: VideoEnhancementFailure? = null
        awaitDecodedEnhancement("actual unknown input reaches recovery boundary") {
            try { output.presentLatest(); false }
            catch (failure: VideoEnhancementFailure) { rejected = failure; true }
        }
        check(rejected?.cause is IllegalArgumentException && output.submittedFrames == samples.size.toLong())
        output.disableAfterFailure(checkNotNull(rejected))
        writer.close(); writer = null // release the producer before its OES/EGL consumer
        output.prepare(target)
        check(!input.isValid && !output.enhanced && output.decoderSurface === original)
        check(output.details.contains("本次连接使用原生 Surface"))
        check(!output.presentLatest() && output.submittedFrames == 0L)
        writer = ImageWriter.newInstance(output.decoderSurface, 2, PixelFormat.RGBA_8888)
        queueColor(writer, DataSpace.DATASPACE_SRGB, 300_000_000L)
        acquireColor(reader).use { image ->
            check(image.dataSpace == DataSpace.DATASPACE_SRGB && image.timestamp == 300_000_000L)
            check((image.planes.single().buffer.get(1).toInt() and 255) == 102)
        }
        return "Actual ImageWriter→production OES/GLES→ImageReader: queued sRGB metadata, exact timestamps and independent sRGB/170M/linear pixel references passed for modern and exact HAL legacy identities. An actual UNKNOWN input caused sticky enhancement disable and native output reuse with a real queued native frame. Null/released JNI Surface rejection passed. This fixture uses no codec or network.\n"
    } finally {
        try { writer?.close() } finally {
            try { outputToClose?.close() } finally {
                try { readerToClose?.close() } finally {
                    callbacks.quitSafely(); callbacks.join(1_000)
                    check(!callbacks.isAlive)
                }
            }
        }
    }
}

private fun queueColor(writer: ImageWriter, dataSpace: Int, timestamp: Long) {
    val image = writer.dequeueInputImage()
    try {
        image.dataSpace = dataSpace; image.timestamp = timestamp
        val plane = image.planes.single()
        for (y in 0 until image.height) for (x in 0 until image.width) {
            val offset = y * plane.rowStride + x * plane.pixelStride
            plane.buffer.put(offset, 5); plane.buffer.put(offset + 1, 102)
            plane.buffer.put(offset + 2, 255.toByte()); plane.buffer.put(offset + 3, 255.toByte())
        }
        writer.queueInputImage(image)
    } catch (failure: Exception) { image.close(); throw failure }
}

private fun acquireColor(reader: ImageReader): Image {
    var image: Image? = null
    awaitDecodedEnhancement("actual queued output buffer") {
        image = reader.acquireNextImage()
        image != null
    }
    return checkNotNull(image)
}
