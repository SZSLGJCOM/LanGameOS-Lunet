package com.langame.lunet

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.StateListDrawable
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.widget.Button
import android.widget.FrameLayout
import kotlin.math.hypot
import kotlin.math.roundToInt

private val controllerInk = ColorStateList(
    arrayOf(intArrayOf(android.R.attr.state_pressed), intArrayOf()),
    intArrayOf(LunetStyle.onAccent, LunetStyle.foreground),
)

/** A gesture belongs to its first pointer. Other fingers cannot inherit a held control. */
internal class ControllerButton(context: Context, label: String, description: String,
    private val pressed: (Boolean) -> Unit, private val haptic: (View) -> Unit) : Button(context) {
    private var activePointer = MotionEvent.INVALID_POINTER_ID
    private var finishingTouch = false

    init {
        text = label; textSize = if (label == "Select" || label == "Start") 12f else if (label.length == 1) 16f else 14f
        contentDescription = description; tooltipText = description
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        LunetStyle.key(this)
        setTextColor(controllerInk)
        setShadowLayer(dp(2).toFloat(), 0f, 0f, LunetStyle.background)
        val radius = if (label.length == 1) 28 else 12
        background = InsetDrawable(controllerSurface(context, radius, 0x96121212.toInt(), 0xbaf3f3f3.toInt()), dp(2))
        setPadding(0, 0, 0, 0)
        if (label == "Select" || label == "Start") {
            maxLines = 1; setHorizontallyScrolling(false)
            setPadding(dp(6), 0, dp(6), 0)
            setAutoSizeTextTypeUniformWithConfiguration(9, 12, 1, TypedValue.COMPLEX_UNIT_SP)
        }
        stateListAnimator = null
        isFocusable = true
    }

    fun resetTouch() {
        activePointer = MotionEvent.INVALID_POINTER_ID
        if (isPressed) { isPressed = false; pressed(false) }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (!isEnabled) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                resetTouch(); activePointer = event.getPointerId(event.actionIndex)
                parent?.requestDisallowInterceptTouchEvent(true)
                isPressed = true; pressed(true); haptic(this)
            }
            MotionEvent.ACTION_POINTER_UP -> if (event.getPointerId(event.actionIndex) == activePointer) resetTouch()
            MotionEvent.ACTION_UP -> {
                val owned = activePointer != MotionEvent.INVALID_POINTER_ID
                resetTouch()
                if (owned) {
                    finishingTouch = true
                    try { performClick() } finally { finishingTouch = false }
                }
                parent?.requestDisallowInterceptTouchEvent(false)
            }
            MotionEvent.ACTION_CANCEL -> { resetTouch(); parent?.requestDisallowInterceptTouchEvent(false) }
        }
        return true
    }

    override fun performClick(): Boolean {
        super.performClick()
        if (!finishingTouch && activePointer == MotionEvent.INVALID_POINTER_ID) {
            pressed(true); pressed(false); haptic(this)
        }
        return true
    }
}

internal class ControllerStick(context: Context, label: String,
    private val changed: (Int, Int) -> Unit, private val haptic: (View) -> Unit) : FrameLayout(context) {
    private val knob = LunetStyle.text(context, label, 12f).apply {
        gravity = Gravity.CENTER
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        setTextColor(controllerInk)
        background = controllerSurface(context, 30, 0x99121212.toInt(), 0xbff3f3f3.toInt())
        setShadowLayer(dp(2).toFloat(), 0f, 0f, LunetStyle.background)
    }
    private var activePointer = MotionEvent.INVALID_POINTER_ID

    init {
        contentDescription = uiText(R.string.controls_gamepad_stick, label)
        background = controllerSurface(context, 100, 0x26080808, 0x72f3f3f3, pressedFill = 0x5c080808)
        addView(knob, LayoutParams(dp(48), dp(48), Gravity.CENTER))
        isClickable = true
    }

    fun resetTouch() {
        activePointer = MotionEvent.INVALID_POINTER_ID
        isPressed = false; knob.isPressed = false
        knob.translationX = 0f; knob.translationY = 0f
        changed(0, 0)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (!isEnabled) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                activePointer = event.getPointerId(event.actionIndex)
                isPressed = true; knob.isPressed = true
                parent?.requestDisallowInterceptTouchEvent(true); haptic(this)
            }
            MotionEvent.ACTION_POINTER_UP -> if (event.getPointerId(event.actionIndex) == activePointer) {
                resetTouch(); return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                resetTouch(); parent?.requestDisallowInterceptTouchEvent(false)
                if (event.actionMasked == MotionEvent.ACTION_UP) performClick()
                return true
            }
        }
        val index = event.findPointerIndex(activePointer)
        if (index < 0) return true
        val radius = (width - knob.width) / 2f
        if (radius <= 0f) return true
        val x = event.getX(index) - width / 2f; val y = event.getY(index) - height / 2f
        val distance = hypot(x, y)
        val scale = radius / maxOf(radius, distance)
        knob.translationX = x * scale; knob.translationY = y * scale
        // A small radial neutral area prevents accidental camera drift on a resting thumb.
        val deadZone = radius * 0.08f
        val magnitude = ((minOf(distance, radius) - deadZone) / (radius - deadZone)).coerceIn(0f, 1f)
        if (distance == 0f) changed(0, 0)
        else changed((x / distance * magnitude * 32767).roundToInt(), (-y / distance * magnitude * 32767).roundToInt())
        return true
    }

    override fun performClick(): Boolean = super.performClick()
}

private fun controllerSurface(context: Context, radius: Int, fill: Int, outline: Int,
    pressedFill: Int = LunetStyle.accent) = StateListDrawable().apply {
    addState(intArrayOf(android.R.attr.state_pressed),
        LunetStyle.shape(context, pressedFill, radius, LunetStyle.accentStrong))
    addState(intArrayOf(android.R.attr.state_focused),
        LunetStyle.shape(context, 0xcd242424.toInt(), radius, LunetStyle.accentStrong).apply {
            setStroke(context.dp(2), LunetStyle.accentStrong)
        })
    addState(intArrayOf(), LunetStyle.shape(context, fill, radius, outline))
}
