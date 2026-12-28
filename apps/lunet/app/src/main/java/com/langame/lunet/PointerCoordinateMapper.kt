package com.langame.lunet

import kotlin.math.min

/**
 * Maps Android screen coordinates to compositor output pixels and back.
 *
 * The guest output follows the Android window size; when the surface and output
 * disagree, content is letterboxed (contain) rather than stretched. Touches
 * outside the content rectangle are still clamped for cursor placement and
 * marked [GuestPoint.inside] = false so callers can refuse a press.
 */
internal class PointerCoordinateMapper {
    var originX = 0f
        private set
    var originY = 0f
        private set
    var viewW = 1f
        private set
    var viewH = 1f
        private set
    var guestW = 1f
        private set
    var guestH = 1f
        private set

    private var scale = 1f
    private var left = 0f
    private var top = 0f
    private var right = 1f
    private var bottom = 1f

    fun update(originX: Float, originY: Float, viewW: Float, viewH: Float, guestW: Float, guestH: Float) {
        this.originX = originX
        this.originY = originY
        this.viewW = viewW.coerceAtLeast(1f)
        this.viewH = viewH.coerceAtLeast(1f)
        this.guestW = guestW.coerceAtLeast(1f)
        this.guestH = guestH.coerceAtLeast(1f)
        scale = min(this.viewW / this.guestW, this.viewH / this.guestH)
        val width = this.guestW * scale
        val height = this.guestH * scale
        left = originX + (this.viewW - width) / 2f
        top = originY + (this.viewH - height) / 2f
        right = left + width
        bottom = top + height
    }

    fun toGuest(screenX: Float, screenY: Float) = GuestPoint(
        x = ((screenX - left) / scale).coerceIn(0f, guestW - 1f),
        y = ((screenY - top) / scale).coerceIn(0f, guestH - 1f),
        inside = screenX >= left && screenX <= right && screenY >= top && screenY <= bottom,
    )

    fun screenX(guestX: Float): Float = left + guestX * scale
    fun screenY(guestY: Float): Float = top + guestY * scale
}

internal data class GuestPoint(val x: Float, val y: Float, val inside: Boolean)
