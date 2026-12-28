package com.langame.lunet

import android.graphics.Bitmap
import android.graphics.Color
import android.media.MediaCodec
import android.media.MediaExtractor
import android.os.Handler
import android.view.PixelCopy
import android.view.SurfaceView
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** A bounded local compressed-frame feeder, not a transport/session substitute. */
internal class DecodedEnhancementFrames(private val extractor: MediaExtractor) {
    private val info = MediaCodec.BufferInfo()
    private var ended = false

    fun rewind() { extractor.seekTo(0, MediaExtractor.SEEK_TO_CLOSEST_SYNC); ended = false }

    fun next(codec: MediaCodec): Pair<Int, Long> {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (System.nanoTime() < deadline) {
            if (!ended) {
                val inputIndex = codec.dequeueInputBuffer(2_000)
                if (inputIndex >= 0) {
                    val input = checkNotNull(codec.getInputBuffer(inputIndex))
                    val bytes = extractor.readSampleData(input, 0)
                    if (bytes < 0) {
                        codec.queueInputBuffer(inputIndex, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                        ended = true
                    } else {
                        check(bytes <= input.capacity())
                        codec.queueInputBuffer(inputIndex, 0, bytes, extractor.sampleTime, 0)
                        extractor.advance()
                    }
                }
            }
            val output = codec.dequeueOutputBuffer(info, 2_000)
            if (output >= 0) {
                if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) {
                    codec.releaseOutputBuffer(output, false)
                    error("Fixture ended before the requested real decoded frame")
                }
                if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) codec.releaseOutputBuffer(output, false)
                else return output to info.presentationTimeUs
            }
        }
        error("No real decoder output within 5 seconds: ${codec.name}")
    }
}

internal fun copyDecodedEnhancementPixels(view: SurfaceView, handler: Handler): Bitmap {
    val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
    try {
        val ready = CountDownLatch(1)
        var status = -1
        PixelCopy.request(view, bitmap, { status = it; ready.countDown() }, handler)
        check(ready.await(3, TimeUnit.SECONDS) && status == PixelCopy.SUCCESS) { "Decoded window pixels unavailable: $status" }
        // The encoded fixture has increasing luma bands at x=120 and x=240.
        val colors = listOf(30, 180, 280).map { Color.red(bitmap.getPixel(it, 120)) }
        check(colors[1] > colors[0] + 12 && colors[2] > colors[1] + 12) {
            "Window did not contain the first decoded H.264 color bars: $colors"
        }
        return bitmap
    } catch (failure: Exception) { bitmap.recycle(); throw failure }
}

internal fun awaitDecodedEnhancement(label: String, checkProgress: () -> Boolean) {
    val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
    while (!checkProgress()) {
        check(System.nanoTime() < deadline) { "Timed out: $label" }
        Thread.sleep(2)
    }
}
