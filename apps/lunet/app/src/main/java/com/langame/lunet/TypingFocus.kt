package com.langame.lunet

import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewConfiguration
import kotlin.math.abs
import kotlin.math.hypot

/** A temporary crop of the live surface. Its buffer size and the user's normal zoom never change. */
internal class TypingFocus(
    private val picture: SurfaceView,
    private val transformed: () -> Unit = {},
) : SurfaceHolder.Callback {
    private val slop = ViewConfiguration.get(picture.context).scaledTouchSlop
    private var inset = 0
    private var originalScale = 1f
    private var originalX = 0f
    private var originalY = 0f
    private var frame: TypingFrame? = null
    private var bounds: TypingBounds? = null
    private var sampler: CaretSampler? = null
    private var target: CaretHit? = null
    private var candidate: CaretHit? = null
    private var tracked = false
    private var manual = false
    private var down = false
    private var moving = false
    private var lastX = 0f
    private var lastY = 0f
    private var span = 0f
    private var holdUntil = 0L
    val active get() = inset > 0

    init {
        picture.holder.addCallback(this)
        picture.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> layout() }
    }

    override fun surfaceCreated(holder: SurfaceHolder) { updateSampler() }
    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit
    override fun surfaceDestroyed(holder: SurfaceHolder) {
        stopSampler()
        clearTarget()
    }

    fun clearTarget() {
        target = null
        candidate = null
        tracked = false
        manual = false
        holdUntil = 0L
    }

    fun clicked(x: Float, y: Float) {
        if (x !in 0f..1f || y !in 0f..1f) return
        val hit = CaretHit(x, y)
        target = hit
        candidate = null
        tracked = false
        manual = false
        // The tap has already been mapped. Keep even a non-blinking field away from the keyboard edge.
        val area = bounds
        val current = frame
        if (area != null && current != null) {
            val next = area.follow(current, hit)
            if (next != current) show(next)
        }
        holdUntil = SystemClock.uptimeMillis() + 160L
    }

    fun edited() {
        sampler?.edited()
        manual = false
    }

    fun rest(scale: Float, x: Float, y: Float) {
        originalScale = scale
        originalX = x
        originalY = y
        if (!active) render(scale, x, y)
    }

    fun occluded(height: Int) {
        val next = height.coerceAtLeast(0)
        if (next == inset) return
        inset = next
        if (active) {
            layout()
        } else {
            stopSampler()
            bounds = null
            frame = null
            down = false
            manual = false
            tracked = false
            candidate = null
            render(originalScale, originalX, originalY)
        }
    }

    fun layout() {
        if (!active) return
        val parent = picture.parent as? View ?: return
        if (parent.width == 0 || parent.height <= inset || picture.width == 0 || picture.height == 0) return
        val area = TypingBounds(parent.width, parent.height - inset, picture.width, picture.height)
        bounds = area
        val center = target ?: CaretHit(
            .5f - originalX / (picture.width * originalScale),
            .5f - originalY / (picture.height * originalScale),
        )
        show(area.at(center, frame?.scale ?: area.initialScale(originalScale)))
        updateSampler()
    }

    private fun updateSampler() {
        if (active && frame != null && sampler == null && picture.holder.surface.isValid) {
            sampler = CaretSampler(picture, { target }, ::observe)
        }
    }

    private fun stopSampler() {
        sampler?.close()
        sampler = null
    }

    private fun observe(hit: CaretHit) {
        val area = bounds ?: return
        val current = frame ?: return
        if (manual || down || SystemClock.uptimeMillis() < holdUntil) return
        // A far-away blink may be a status indicator. Require it to repeat before jumping.
        val previous = target
        if (previous != null && (abs(previous.x - hit.x) > .24f || abs(previous.y - hit.y) > .12f)) {
            val check = candidate
            candidate = hit
            if (check == null || abs(check.x - hit.x) > .02f || abs(check.y - hit.y) > .02f) return
        }
        candidate = null
        target = hit
        val next = if (tracked) area.follow(current, hit) else area.at(hit, current.scale)
        tracked = true
        if (next != current) show(next)
    }

    private fun show(next: TypingFrame) {
        frame = next
        render(next.scale, next.left - picture.left - picture.pivotX * (1f - next.scale),
            next.top - picture.top - picture.pivotY * (1f - next.scale))
    }

    private fun render(scale: Float, x: Float, y: Float) {
        picture.scaleX = scale
        picture.scaleY = scale
        picture.translationX = x
        picture.translationY = y
        transformed()
    }

    /** Direct touch: tap the live field, or drag/pinch the crop without sending an accidental click. */
    fun touch(event: MotionEvent, tap: () -> Unit): Boolean {
        val area = bounds ?: return false
        if (event.isFromSource(InputDevice.SOURCE_MOUSE)) return false
        val pair = event.pointerCount == 2
        val x = if (pair) (event.x + event.getX(1)) * .5f else event.x
        val y = if (pair) (event.y + event.getY(1)) * .5f else event.y
        val distance = if (pair) hypot(event.x - event.getX(1), event.y - event.getY(1)).coerceAtLeast(1f) else 0f
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                down = true
                moving = false
            }
            MotionEvent.ACTION_POINTER_DOWN -> moving = true
            MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP -> if (down) {
                if (moving || hypot(x - lastX, y - lastY) > slop) {
                    moving = true
                    manual = true
                    val factor = if (pair && span > 0f) distance / span else 1f
                    frame?.let { show(area.move(it, lastX, lastY, x, y, factor)) }
                } else if (event.actionMasked != MotionEvent.ACTION_UP) return true
                if (event.actionMasked == MotionEvent.ACTION_UP) {
                    down = false
                    if (!moving) tap()
                }
            }
            MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_CANCEL -> down = false
        }
        lastX = x
        lastY = y
        span = distance
        return true
    }
}
