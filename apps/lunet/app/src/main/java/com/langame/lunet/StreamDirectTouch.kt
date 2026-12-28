package com.langame.lunet

import kotlin.math.roundToInt

internal data class StreamTouchPoint(val x: Int, val y: Int)

/** Use the transformed SurfaceView bounds, including the offscreen part of a cropped picture. */
internal fun streamTouchPoint(x: Float, y: Float, left: Float, top: Float, width: Float, height: Float,
    clamp: Boolean = false): StreamTouchPoint? {
    if (width <= 0f || height <= 0f) return null
    val u = (x - left) / width
    val v = (y - top) / height
    if (!u.isFinite() || !v.isFinite()) return null
    if (!clamp && (u < 0f || u >= 1f || v < 0f || v >= 1f)) return null
    return StreamTouchPoint((u.coerceIn(0f, 1f) * 65535).roundToInt(), (v.coerceIn(0f, 1f) * 65535).roundToInt())
}

/** A swipe moves the pointer without pressing. Only a hold can start a drag at the touch origin. */
internal class StreamDirectTouch(
    private val position: (Int, Int) -> Boolean,
    private val button: (Boolean) -> Unit,
    private val click: () -> Unit,
) {
    private var pending: StreamTouchPoint? = null
    private var lastSent: StreamTouchPoint? = null
    val tapPending get() = pending != null
    var pressed = false
        private set

    fun begin(point: StreamTouchPoint?) {
        cancel()
        pending = point
    }

    fun hold() {
        val start = pending ?: return
        move(start)
        if (lastSent == null) return
        pressed = true
        button(true)
    }

    fun move(point: StreamTouchPoint?) {
        // A gesture starting in a black bar or cancelled mid-swipe cannot resume on entry.
        if (pending == null && lastSent == null) return
        pending = null
        if (point == null || point == lastSent) return
        if (position(point.x, point.y)) lastSent = point else cancel()
    }

    fun cancel() {
        pending = null
        lastSent = null
        if (!pressed) return
        pressed = false
        button(false)
    }

    fun tap(point: StreamTouchPoint?) {
        if (!pressed && point != null && position(point.x, point.y)) click()
    }
}
