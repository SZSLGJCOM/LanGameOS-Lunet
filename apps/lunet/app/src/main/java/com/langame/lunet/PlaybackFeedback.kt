package com.langame.lunet

import android.media.MediaCodec
import android.media.MediaFormat

/** Reports actual output observations; MediaCodec API wall time includes waits
 * and is deliberately not reported as decoder/GPU execution duration. */
internal class PlaybackFeedback(private val handle: Long) {
    private var visibleSize: Pair<Int, Int>? = null
    private var generation = 0L

    fun beginConfiguration(value: Long) {
        generation = value
        visibleSize = null
    }

    fun outputFormatChanged(format: MediaFormat) { visibleSize = visibleVideoSize(format) }

    fun decoded(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
        if (info.flags and (MediaCodec.BUFFER_FLAG_CODEC_CONFIG or MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) return
        val size = visibleSize ?: visibleVideoSize(codec.getOutputFormat(index)).also { visibleSize = it }
        NativeBridge.recordVideoDecoded(handle, generation, info.presentationTimeUs, size.first, size.second, System.nanoTime())
    }
}

internal fun visibleVideoSize(format: MediaFormat): Pair<Int, Int> {
    val width = if (format.containsKey("crop-left") && format.containsKey("crop-right"))
        format.getInteger("crop-right") - format.getInteger("crop-left") + 1 else format.getInteger(MediaFormat.KEY_WIDTH)
    val height = if (format.containsKey("crop-top") && format.containsKey("crop-bottom"))
        format.getInteger("crop-bottom") - format.getInteger("crop-top") + 1 else format.getInteger(MediaFormat.KEY_HEIGHT)
    require(width > 0 && height > 0) { uiText(R.string.video_dimensions_invalid) }
    return width to height
}
