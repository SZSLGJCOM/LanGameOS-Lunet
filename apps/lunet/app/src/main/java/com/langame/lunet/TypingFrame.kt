package com.langame.lunet

import kotlin.math.max

/** Coordinates in the unscaled parent, with the keyboard excluded from its visible height. */
internal data class TypingFrame(val left: Float, val top: Float, val scale: Float)

internal class TypingBounds(val width: Int, val height: Int, val pictureWidth: Int, val pictureHeight: Int) {
    fun at(point: CaretHit, scale: Float): TypingFrame {
        val x = point.x * pictureWidth * scale
        val y = point.y * pictureHeight * scale
        val frame = clamp(width * .46f - x, height * .5f - y, scale)
        // Only expose a gutter when the caret itself would touch an edge.
        return TypingFrame(
            (frame.left + x).coerceIn(width * .06f, width * .90f) - x,
            (frame.top + y).coerceIn(height * .1f, height * .9f) - y,
            scale,
        )
    }

    fun follow(frame: TypingFrame, point: CaretHit): TypingFrame {
        val x = frame.left + point.x * pictureWidth * frame.scale
        val y = frame.top + point.y * pictureHeight * frame.scale
        // Keep the line stable during ordinary typing. Pan only near an edge or after a line jump.
        if (x in width * .14f..width * .82f && y in height * .26f..height * .74f) return frame
        return at(point, frame.scale)
    }

    fun move(frame: TypingFrame, fromX: Float, fromY: Float, x: Float, y: Float, factor: Float): TypingFrame {
        val next = (frame.scale * factor).coerceIn(1f, 4f)
        val ratio = next / frame.scale
        return clamp(x - (fromX - frame.left) * ratio, y - (fromY - frame.top) * ratio, next)
    }

    fun initialScale(existing: Float) = max(existing, max(1.7f, width * 1.1f / pictureWidth)).coerceAtMost(4f)

    private fun clamp(left: Float, top: Float, scale: Float): TypingFrame {
        fun axis(offset: Float, size: Int, extent: Float): Float {
            val gap = size - extent
            if (gap >= 0f) return gap / 2f
            return offset.coerceIn(gap, 0f)
        }
        return TypingFrame(axis(left, width, pictureWidth * scale), axis(top, height, pictureHeight * scale), scale)
    }
}
