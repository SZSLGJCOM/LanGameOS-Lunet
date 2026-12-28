package com.langame.lunet

import android.content.Context
import android.graphics.Rect
import android.view.Gravity
import android.view.MotionEvent
import android.view.SurfaceView
import android.view.ViewConfiguration
import android.widget.FrameLayout
import kotlin.math.hypot
import kotlin.math.roundToInt

/** Only the video is transformed. Sibling buttons, HUD and keyboard keep their own touch targets. */
internal class StreamViewport(context: Context, val picture: SurfaceView = SurfaceView(context)) : FrameLayout(context) {
    private val zoom = StreamZoom()
    val typing = TypingFocus(picture)
    var onFieldClick: (() -> Unit)? = null
    private var keyboardInset = 0
    private var aspect = 16.0 / 9.0
    private var fill = false
    private val configuration = ViewConfiguration.get(context)
    private val slop = configuration.scaledTouchSlop
    private val density = resources.displayMetrics.density
    private var downX = 0f
    private var downY = 0f
    private var lastX = 0f
    private var lastY = 0f
    private var span = 0f
    private var remainderX = 0f
    private var remainderY = 0f
    private var active = false
    private var moved = false
    private var twoFinger = TwoFingerAction.Pending
    private var tapTime = 0L
    private var tapX = 0f
    private var tapY = 0f
    private val hold = Runnable {
        clearTap()
        touchpad?.direct?.hold()
    }
    private val confirmTap = Runnable {
        tapTime = 0
        click(tapX, tapY)
    }
    var touchpad: TouchpadControls? = null
        set(value) {
            cancelGesture()
            field = value
        }
    val zoomed get() = zoom.zoomed

    init {
        addView(picture, LayoutParams(-1, -1, Gravity.CENTER))
    }

    fun fit(videoAspect: Double, crop: Boolean, keyboardHeight: Int) {
        if (aspect != videoAspect || fill != crop) {
            aspect = videoAspect
            fill = crop
            resetZoom()
            requestLayout()
        }
        if (keyboardInset != keyboardHeight) {
            cancelGesture()
            keyboardInset = keyboardHeight
            clipForKeyboard()
            typing.occluded(keyboardHeight)
        }
    }

    private fun clipForKeyboard() {
        clipBounds = if (keyboardInset > 0) Rect(0, 0, width, (height - keyboardInset).coerceAtLeast(0)) else null
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val w = MeasureSpec.getSize(widthMeasureSpec)
        val h = MeasureSpec.getSize(heightMeasureSpec)
        val fitWidth = (h * aspect).roundToInt()
        val params = picture.layoutParams
        params.width = (if (fill) maxOf(w, fitWidth) else minOf(w, fitWidth)).coerceAtLeast(1)
        params.height = (params.width / aspect).roundToInt().coerceAtLeast(1)
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        clipForKeyboard()
        resetZoom()
    }

    fun resetZoom() {
        cancelGesture()
        zoom.reset()
        applyTransform()
    }

    fun cancelGesture() {
        active = false
        endContact()
        clearTap()
    }

    private fun endContact() {
        removeCallbacks(hold)
        touchpad?.direct?.cancel()
    }

    private fun clearTap() {
        tapTime = 0
        removeCallbacks(confirmTap)
    }

    private fun point(x: Float, y: Float, clamp: Boolean = false): StreamTouchPoint? {
        val left = picture.x + picture.pivotX * (1f - picture.scaleX)
        val top = picture.y + picture.pivotY * (1f - picture.scaleY)
        return streamTouchPoint(x, y, left, top, picture.width * picture.scaleX, picture.height * picture.scaleY, clamp)
    }

    private fun applyTransform() {
        typing.rest(zoom.scale, zoom.x, zoom.y)
    }

    private fun transform(x: Float, y: Float, factor: Float) {
        zoom.transform(factor, lastX, lastY, x, y, width, height, picture.width, picture.height)
        applyTransform()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN && event.y >= height - keyboardInset) return false
        if (typing.touch(event) { click(event.x, event.y) }) return true
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                active = true
                moved = false
                downX = event.x
                downY = event.y
                lastX = downX
                lastY = downY
                remainderX = 0f
                remainderY = 0f
                touchpad?.direct?.let { direct ->
                    removeCallbacks(hold)
                    direct.begin(point(downX, downY))
                    if (direct.tapPending) postDelayed(hold, ViewConfiguration.getLongPressTimeout().toLong())
                }
            }
            MotionEvent.ACTION_CANCEL -> {
                cancelGesture()
                touchpad?.cancel()
            }
            // Never turn a trailing finger into a click or sudden mouse movement.
            MotionEvent.ACTION_POINTER_UP -> active = false
            MotionEvent.ACTION_POINTER_DOWN -> {
                if (!active || event.pointerCount != 2) {
                    cancelGesture()
                    return true
                }
                endContact()
                clearTap()
                lastX = (event.getX(0) + event.getX(1)) / 2f
                lastY = (event.getY(0) + event.getY(1)) / 2f
                span = fingerSpan(event)
                twoFinger = TwoFingerAction.Pending
                remainderX = 0f
                remainderY = 0f
            }
            MotionEvent.ACTION_MOVE -> if (active) {
                if (event.pointerCount == 2) movePair(event) else moveSingle(event.x, event.y)
            }
            MotionEvent.ACTION_UP -> {
                if (active) {
                    val direct = touchpad?.direct
                    // A fast swipe may have its first displacement in the UP event.
                    if (direct != null) moveSingle(event.x, event.y)
                    if (!moved && (direct == null || direct.tapPending)) tap(event)
                }
                endContact()
                active = false
            }
        }
        return true
    }

    private fun moveSingle(x: Float, y: Float) {
        if (!moved && hypot(x - downX, y - downY) <= slop) return
        moved = true
        val direct = touchpad?.direct
        if (direct != null) {
            removeCallbacks(hold)
            clearTap()
            direct.move(point(x, y, clamp = direct.pressed))
        } else if (touchpad?.mouseAllowed == true) sendDelta(x - lastX, y - lastY, wheel = false)
        else if (zoomed) transform(x, y, 1f)
        lastX = x
        lastY = y
    }

    private fun fingerSpan(event: MotionEvent) =
        hypot(event.getX(1) - event.getX(0), event.getY(1) - event.getY(0)).coerceAtLeast(1f)

    private fun movePair(event: MotionEvent) {
        val x = (event.getX(0) + event.getX(1)) / 2f
        val y = (event.getY(0) + event.getY(1)) / 2f
        val distance = fingerSpan(event)
        if (twoFinger == TwoFingerAction.Pending) {
            twoFinger = twoFingerAction(distance - span, hypot(x - lastX, y - lastY), slop, zoomed)
        }
        when (twoFinger) {
            TwoFingerAction.Pending -> return
            TwoFingerAction.Wheel -> sendDelta(lastX - x, lastY - y, wheel = true)
            TwoFingerAction.Transform -> transform(x, y, distance / span)
        }
        lastX = x
        lastY = y
        span = distance
    }

    private fun sendDelta(dx: Float, dy: Float, wheel: Boolean) {
        val pad = touchpad ?: return
        val unit = if (wheel) 24 * density else density
        remainderX += dx / unit
        remainderY += dy / unit
        val x = remainderX.toInt()
        val y = remainderY.toInt()
        if (x != 0 || y != 0) {
            pad.move(x, y, wheel)
            remainderX -= x
            remainderY -= y
        }
    }

    private fun click(x: Float, y: Float) {
        val pad = touchpad ?: return
        if (!pad.mouseAllowed || pad.dragging) return
        val direct = pad.direct
        if (direct == null) {
            onFieldClick?.invoke()
            pad.tap()
        } else {
            val position = point(x, y) ?: return
            typing.clicked(position.x / 65535f, position.y / 65535f)
            onFieldClick?.invoke()
            direct.tap(position)
        }
    }

    private fun tap(event: MotionEvent) {
        // Do not queue a tap during a drag that could fire after the button is released.
        if (touchpad?.dragging == true) return
        if (!zoomed) {
            click(event.x, event.y)
            return
        }
        // At 1× a desktop double click stays immediate. Only a zoomed tap waits for reset.
        val timeout = ViewConfiguration.getDoubleTapTimeout().toLong()
        if (tapTime != 0L) {
            removeCallbacks(confirmTap)
            if (event.eventTime - tapTime <= timeout &&
                hypot(event.x - tapX, event.y - tapY) <= configuration.scaledDoubleTapSlop) {
                resetZoom()
                return
            }
            confirmTap.run()
        }
        tapTime = event.eventTime
        tapX = event.x
        tapY = event.y
        postDelayed(confirmTap, timeout)
    }
}
