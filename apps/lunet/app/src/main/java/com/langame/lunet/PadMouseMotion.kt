package com.langame.lunet

import android.view.Choreographer
import kotlin.math.hypot

/** Keep panning while the thumb is still, at the same speed on 60 and 120 Hz screens. */
internal class PadMouseMotion(private val move: (Int, Int) -> Unit) : Choreographer.FrameCallback {
    private var x = 0f
    private var y = 0f
    private var remainderX = 0f
    private var remainderY = 0f
    private var last = 0L

    fun set(dx: Float, dy: Float) {
        val length = hypot(dx, dy)
        if (length <= .15f) {
            if (last != 0L) Choreographer.getInstance().removeFrameCallback(this)
            last = 0L
            remainderX = 0f
            remainderY = 0f
            return
        }
        val speed = (length.coerceAtMost(1f) - .15f) / .85f
        val scale = 1250f * speed * speed / length
        x = dx * scale
        y = dy * scale
        if (last == 0L) {
            last = System.nanoTime()
            Choreographer.getInstance().postFrameCallback(this)
        }
    }

    override fun doFrame(frameTimeNanos: Long) {
        if (last == 0L) return
        val elapsed = (frameTimeNanos - last).coerceIn(0L, 50_000_000L) * 1e-9f
        last = frameTimeNanos
        remainderX += x * elapsed
        remainderY += y * elapsed
        val dx = remainderX.toInt()
        val dy = remainderY.toInt()
        if (dx != 0 || dy != 0) {
            move(dx, dy)
            remainderX -= dx
            remainderY -= dy
        }
        Choreographer.getInstance().postFrameCallback(this)
    }
}
