package com.langame.lunet

import kotlin.math.abs
import kotlin.math.max

/** Coordinates are in the unscaled viewport. The decoder's surface stays at its fitted size. */
internal class StreamZoom {
    var scale = 1f
        private set
    var x = 0f
        private set
    var y = 0f
        private set
    val zoomed get() = scale > 1f

    fun reset() {
        scale = 1f
        x = 0f
        y = 0f
    }

    /** Keep the image point under the previous midpoint under the new midpoint, until an edge. */
    fun transform(
        factor: Float, fromX: Float, fromY: Float, toX: Float, toY: Float,
        width: Int, height: Int, pictureWidth: Int, pictureHeight: Int,
    ) {
        val next = (scale * factor).coerceIn(1f, 4f)
        if (next == 1f) return reset()
        val ratio = next / scale
        val limitX = max(0f, (pictureWidth * next - width) / 2f)
        val limitY = max(0f, (pictureHeight * next - height) / 2f)
        x = (toX - width / 2f - (fromX - width / 2f - x) * ratio).coerceIn(-limitX, limitX)
        y = (toY - height / 2f - (fromY - height / 2f - y) * ratio).coerceIn(-limitY, limitY)
        scale = next
    }
}

internal enum class TwoFingerAction { Pending, Transform, Wheel }

/** Wait for intent before sending anything to the host. Once chosen, keep it until lift. */
internal fun twoFingerAction(spanDelta: Float, travel: Float, slop: Int, zoomed: Boolean): TwoFingerAction {
    val stretch = abs(spanDelta)
    return when {
        stretch >= slop && stretch >= travel -> TwoFingerAction.Transform
        travel >= slop && zoomed -> TwoFingerAction.Transform
        travel >= slop && travel > 2 * stretch -> TwoFingerAction.Wheel
        else -> TwoFingerAction.Pending
    }
}
