package com.langame.lunet

import android.content.Context
import android.graphics.Color
import android.view.Gravity
import android.view.MotionEvent
import android.view.KeyEvent
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import kotlin.math.roundToInt

/** Android dispatches gestures. Rust encodes the corresponding input events. */
internal interface PointerActions {
    fun move(x: Int, y: Int)
    fun scroll(x: Int, y: Int)
    fun button(right: Boolean, pressed: Boolean)
    fun click(right: Boolean)
    fun releaseAll()
    fun key(key: RemoteKey, pressed: Boolean, modifiers: Int)
}

internal class TouchpadControls(context: Context, private val viewport: StreamViewport,
    private val actions: PointerActions, absolute: ((Int, Int) -> Boolean)? = null) : LinearLayout(context) {
    val direct = absolute?.let { StreamDirectTouch(it, { down -> actions.button(false, down) }, ::tap) }
    var mouseAllowed = true
        private set
    private var keyboardAllowed = true
    private val density = resources.displayMetrics.density
    private val leftButton = PointerButton(context, false)
    private val rightButton = PointerButton(context, true)
    private val keyboardScroll = ScrollView(context).apply {
        visibility = GONE; isFillViewport = false
    }
    // The default direct mode needs no key views while watching or tapping the picture.
    private val keyboard = lazy { RemoteKeyboardControls(context, actions::key).also { keyboardScroll.addView(it) } }
    private val keyboardToggle = LunetStyle.button(context, uiText(R.string.controls_keyboard)) { showKeyboard(!keyboardVisible) }.apply {
        textSize = 13f
        LunetStyle.glyph(this, R.drawable.ic_keyboard, primary = false)
    }
    val keyboardVisible: Boolean get() = keyboardScroll.visibility == VISIBLE
    val reservedHeight: Int get() = if (keyboardVisible) height else 0
    private val toolbar = LinearLayout(context).apply {
        orientation = HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
    }

    init {
        orientation = VERTICAL
        isBaselineAligned = false
        gravity = Gravity.CENTER_VERTICAL
        setPadding((8 * density).roundToInt(), (6 * density).roundToInt(),
            (8 * density).roundToInt(), (6 * density).roundToInt())
        if (direct != null) {
            toolbar.visibility = GONE
            leftButton.visibility = INVISIBLE
            rightButton.visibility = INVISIBLE
        }
        toolbar.addView(leftButton, LayoutParams(dp(56), dp(56)))
        toolbar.addView(View(context), LayoutParams(0, 1, 1f))
        toolbar.addView(keyboardToggle)
        toolbar.addView(View(context), LayoutParams(0, 1, 1f))
        toolbar.addView(rightButton, LayoutParams(dp(56), dp(56)))
        addView(toolbar, LayoutParams(-1, -2))
        addView(keyboardScroll, LayoutParams(-1, 0, 1f))
        viewport.touchpad = this
    }

    fun setPermissions(mouse: Boolean, keyboard: Boolean) {
        mouseAllowed = mouse
        keyboardAllowed = keyboard
        leftButton.isEnabled = mouse; rightButton.isEnabled = mouse
        leftButton.alpha = if (mouse) 1f else LunetStyle.disabledAlpha
        rightButton.alpha = leftButton.alpha
        keyboardToggle.isEnabled = keyboard
        keyboardToggle.alpha = if (keyboard) 1f else LunetStyle.disabledAlpha
        if (!keyboard && keyboardVisible) showKeyboard(false)
    }

    fun showKeyboard(show: Boolean) {
        if (show && !keyboardAllowed) return
        if (show) keyboard.value else cancel()
        toolbar.visibility = if (direct == null || show) VISIBLE else GONE
        keyboardScroll.visibility = if (show) VISIBLE else GONE
        keyboardToggle.text = if (show) uiText(R.string.controls_hide_keyboard) else uiText(R.string.controls_keyboard)
        keyboardToggle.isSelected = show
        setBackgroundColor(if (show) LunetStyle.glass else Color.TRANSPARENT)
        requestLayout()
    }

    fun cancel() {
        viewport.cancelGesture()
        leftButton.isPressed = false; rightButton.isPressed = false
        if (keyboard.isInitialized()) keyboard.value.reset()
        actions.releaseAll()
    }

    fun detach() { viewport.touchpad = null; cancel() }

    fun dispatchKeyboard(event: KeyEvent): Boolean = keyboardAllowed && keyboard.value.dispatch(event)
    fun releaseDevice(deviceId: Int) {
        if (keyboard.isInitialized()) keyboard.value.releaseDevice(deviceId)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        if (direct != null && !keyboardVisible) {
            setMeasuredDimension(MeasureSpec.getSize(widthMeasureSpec), 0)
            return
        }
        if (keyboardScroll.visibility == VISIBLE && MeasureSpec.getMode(heightMeasureSpec) != MeasureSpec.UNSPECIFIED) {
            // Preserve some of the remote picture on short landscape displays; all keys remain
            // reachable by scrolling instead of being clipped below the Surface bounds.
            val height = minOf(dp(340), (MeasureSpec.getSize(heightMeasureSpec) * 0.62f).toInt())
            super.onMeasure(widthMeasureSpec, MeasureSpec.makeMeasureSpec(height, MeasureSpec.EXACTLY))
        } else super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    fun move(x: Int, y: Int, wheel: Boolean) {
        if (!mouseAllowed) return
        if (wheel) actions.scroll(x, y) else actions.move(x, y)
    }

    val dragging: Boolean get() = leftButton.isPressed || rightButton.isPressed

    fun tap() {
        if (mouseAllowed && !dragging) {
            actions.click(false)
            viewport.performClick()
        }
    }

    private inner class PointerButton(context: Context, private val right: Boolean) : Button(context) {
        private var finishingTouch = false
        init {
            text = if (right) uiText(R.string.controls_right_click) else uiText(R.string.controls_left_click)
            LunetStyle.key(this)
            background = LunetStyle.controlSurface(context, radius = 28)
            textSize = 13f
            LunetStyle.pressFeedback(this, HomeMotion.BUTTON_PRESS_SCALE)
        }
        override fun onTouchEvent(event: MotionEvent): Boolean {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> { isPressed = true; actions.button(right, true) }
                MotionEvent.ACTION_UP -> {
                    if (isPressed) actions.button(right, false)
                    isPressed = false
                    finishingTouch = true
                    try { performClick() } finally { finishingTouch = false }
                }
                MotionEvent.ACTION_CANCEL -> cancel()
            }
            return true
        }
        override fun performClick(): Boolean {
            super.performClick()
            if (!finishingTouch) actions.click(right)
            return true
        }
    }
}
