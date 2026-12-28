package com.langame.lunet

import kotlin.math.abs

/** Normalized coordinates in the complete, untransformed video frame. */
internal data class CaretHit(val x: Float, val y: Float)

/**
 * Compare consecutive downsampled ARGB frames on the capture worker. A blinking caret changes
 * a thin vertical strip, in either direction. A wider edit is useful only after a keystroke
 * near a known text position. Ambiguous frames leave the user's current view alone.
 */
internal class CaretDetector {
    private var previous = ByteArray(0)
    private var previousWidth = 0

    fun reset() {
        previous = ByteArray(0)
        previousWidth = 0
    }

    fun detect(
        pixels: IntArray, width: Int, height: Int,
        anchorX: Float?, anchorY: Float?, typing: Boolean,
    ): CaretHit? {
        if (width <= 0 || height <= 0 || height > pixels.size / width) {
            reset()
            return null
        }
        val size = width * height
        if (width != previousWidth || previous.size != size) {
            previousWidth = width
            previous = ByteArray(size) { luma(pixels[it]).toByte() }
            return null
        }

        val band = ChangeBand()
        var best: CaretHit? = null
        var bestDistance = Float.POSITIVE_INFINITY
        var ambiguous = false
        var changes = 0
        for (y in 0 until height) {
            val before = changes
            for (x in 0 until width) {
                val i = y * width + x
                val value = luma(pixels[i])
                val delta = value - (previous[i].toInt() and 255)
                previous[i] = value.toByte()
                if (abs(delta) < 28) continue // Ignore small video compression fluctuations.
                changes++
                band.add(x, y, delta)
            }
            // A quiet row separates text from changes elsewhere, such as a clock or status bar.
            if (band.count == 0 || (changes != before && y != height - 1)) continue
            val hit = band.candidate(width, height, anchorX, anchorY, typing)
            band.count = 0
            if (hit == null) continue
            val distance = if (anchorX != null && anchorY != null) {
                abs(hit.x - anchorX) + 3f * abs(hit.y - anchorY)
            } else 0f
            if (distance < bestDistance) {
                ambiguous = bestDistance - distance < .04f
                bestDistance = distance
                best = hit
            } else if (distance - bestDistance < .04f) ambiguous = true
        }
        // Even when rejecting an animated scene, keep the new baseline to avoid a stale comparison.
        return best.takeUnless { ambiguous || changes > (size / 160).coerceIn(128, 4096) }
    }

    private fun luma(pixel: Int) =
        ((pixel ushr 16 and 255) + 2 * (pixel ushr 8 and 255) + (pixel and 255)) ushr 2

    private class ChangeBand {
        var count = 0
        private var lighter = 0
        private var left = 0
        private var right = 0
        private var top = 0
        private var bottom = 0

        fun add(x: Int, y: Int, delta: Int) {
            if (count == 0) {
                top = y
                left = x
                right = x
                lighter = 0
            }
            count++
            if (delta > 0) lighter++
            left = minOf(left, x)
            right = maxOf(right, x)
            bottom = y
        }

        fun candidate(
            width: Int, height: Int, anchorX: Float?, anchorY: Float?, typing: Boolean,
        ): CaretHit? {
            val w = right - left + 1
            val h = bottom - top + 1
            if (h !in 5..maxOf(24, height / 10) || w > 4 * h) return null
            val x = (left + right + 1) / 2f
            val y = (top + bottom + 1) / 2f
            val density = count.toFloat() / (w * h)
            // Moving the mouse usually changes a similar number of light and dark pixels.
            val opposite = minOf(lighter, count - lighter)
            if (w <= minOf(4, h / 3) && density >= .65f && opposite * 8 <= count) {
                return CaretHit(x / width, y / height)
            }
            if (!typing || anchorX == null || anchorY == null) return null
            if (density !in 0.12f..0.84f || opposite * 3 > count) return null
            val start = anchorX * width
            if (abs(y - anchorY * height) > h || abs(x - start) > w / 2f + 2 * h) return null
            // Insertion and backspace both move toward the far end of the changed span.
            val edge = if (start < x) right + 1 else left
            return CaretHit(edge.toFloat() / width, y / height)
        }
    }
}
