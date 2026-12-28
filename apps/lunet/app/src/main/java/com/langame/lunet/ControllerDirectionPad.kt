package com.langame.lunet

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.RectF
import android.graphics.drawable.Drawable
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout

/** One thumb slides through eight directions; accessible cardinal buttons keep their own input source. */
internal open class ControllerDirectionPad(context: Context, private val changed: (Int, Boolean) -> Unit,
    private val haptic: (View) -> Unit) : FrameLayout(context) {
    private val buttons = linkedMapOf<Int, ControllerButton>()
    private var activePointer = MotionEvent.INVALID_POINTER_ID
    protected var directions = emptySet<Int>()
        private set
    private val cross = Path()
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG)

    init {
        contentDescription = uiText(R.string.controls_dpad_eight_way)
        isClickable = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        isMotionEventSplittingEnabled = false
        setWillNotDraw(false)
    }

    fun addDirection(index: Int, button: ControllerButton) {
        require(index in 10..13)
        // Keep the four native buttons and their 48 dp bounds, but draw one connected pad.
        button.background = DirectionArmDrawable(context, index)
        button.setTextColor(Color.TRANSPARENT)
        button.setShadowLayer(0f, 0f, 0f, Color.TRANSPARENT)
        buttons[index] = button; addView(button)
    }

    override fun onSizeChanged(width: Int, height: Int, oldWidth: Int, oldHeight: Int) {
        super.onSizeChanged(width, height, oldWidth, oldHeight)
        val key = width / 3f
        val inset = key * 0.085f
        val radius = key * 0.16f
        cross.reset()
        cross.addRoundRect(RectF(key + inset, inset, key * 2 - inset, height - inset), radius, radius, Path.Direction.CW)
        val horizontal = Path().apply {
            addRoundRect(RectF(inset, key + inset, width - inset, key * 2 - inset), radius, radius, Path.Direction.CW)
        }
        cross.op(horizontal, Path.Op.UNION)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        ink.style = Paint.Style.FILL; ink.color = 0x85121212.toInt()
        canvas.drawPath(cross, ink)
        ink.style = Paint.Style.STROKE; ink.strokeWidth = dp(1).toFloat(); ink.color = 0x9ef3f3f3.toInt()
        canvas.drawPath(cross, ink)
    }

    fun resetTouch() {
        val wasTouching = activePointer != MotionEvent.INVALID_POINTER_ID
        activePointer = MotionEvent.INVALID_POINTER_ID
        updateDirections(emptySet())
        if (wasTouching) onThumbPosition(0f, 0f, false)
    }

    // A movable cap follows the same pointer as the digital buttons, even inside one sector.
    protected open fun onThumbPosition(x: Float, y: Float, touching: Boolean) = Unit

    private fun updateDirections(next: Set<Int>) {
        // Reverse a thumb through neutral before pressing its new direction. Other input
        // sources are merged by GamepadControls and keep their independent held state.
        for ((index, button) in buttons) {
            if (index in directions && index !in next) {
                button.isPressed = false
                changed(index, false)
            }
        }
        for ((index, button) in buttons) {
            if (index !in directions && index in next) {
                button.isPressed = true
                changed(index, true)
            }
        }
        if (next != directions && next.isNotEmpty()) haptic(this)
        directions = next
    }

    override fun onInterceptTouchEvent(event: MotionEvent): Boolean = true

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (!isEnabled) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                activePointer = event.getPointerId(event.actionIndex)
                parent?.requestDisallowInterceptTouchEvent(true)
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
        val pointer = event.findPointerIndex(activePointer)
        if (pointer < 0 || width == 0 || height == 0) return true
        val x = (event.getX(pointer) - width / 2f) / (width / 2f)
        val y = (event.getY(pointer) - height / 2f) / (height / 2f)
        onThumbPosition(x, y, true)
        val mask = padDirections(x, y)
        updateDirections((10..13).filterTo(mutableSetOf()) { mask and (1 shl (it - 10)) != 0 })
        return true
    }

    override fun performClick(): Boolean = super.performClick()

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val size = MeasureSpec.getSize(widthMeasureSpec)
        setMeasuredDimension(size, size)
        val key = size / 3
        for (button in buttons.values) button.measure(MeasureSpec.makeMeasureSpec(key, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(key, MeasureSpec.EXACTLY))
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        val key = width / 3
        for ((index, button) in buttons) {
            val x = if (index == 12) 0 else if (index == 13) key * 2 else key
            val y = if (index == 10) 0 else if (index == 11) key * 2 else key
            button.layout(x, y, x + key, y + key)
        }
    }
}

/** Drawn chevrons avoid font-dependent arrow shapes and leave the shared cross visible at rest. */
private class DirectionArmDrawable(context: Context, private val direction: Int) : Drawable() {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        strokeCap = Paint.Cap.ROUND; strokeJoin = Paint.Join.ROUND
    }
    private val density = context.resources.displayMetrics.density
    private val chevron = Path()
    private val arm = RectF()
    private var held = false
    private var focused = false
    private var drawableOpacity = 255

    override fun isStateful(): Boolean = true
    override fun onStateChange(state: IntArray): Boolean {
        val nextHeld = android.R.attr.state_pressed in state
        val nextFocused = android.R.attr.state_focused in state
        if (held == nextHeld && focused == nextFocused) return false
        held = nextHeld; focused = nextFocused; invalidateSelf()
        return true
    }

    override fun draw(canvas: Canvas) {
        val edgeInset = bounds.width() * 0.085f
        arm.set(bounds); arm.inset(edgeInset, edgeInset)
        val radius = bounds.width() * 0.16f
        fun color(value: Int) { ink.color = value; ink.alpha = Color.alpha(value) * drawableOpacity / 255 }
        if (held) {
            ink.style = Paint.Style.FILL; color(LunetStyle.accent)
            canvas.drawRoundRect(arm, radius, radius, ink)
        }
        if (focused) {
            ink.style = Paint.Style.STROKE; ink.strokeWidth = density * 2; color(LunetStyle.foreground)
            canvas.drawRoundRect(arm, radius, radius, ink)
        }
        val centerX = bounds.exactCenterX(); val centerY = bounds.exactCenterY()
        val spread = bounds.width() * 0.105f
        chevron.reset()
        when (direction) {
            10 -> { chevron.moveTo(centerX - spread, centerY + spread / 2); chevron.lineTo(centerX, centerY - spread / 2); chevron.lineTo(centerX + spread, centerY + spread / 2) }
            11 -> { chevron.moveTo(centerX - spread, centerY - spread / 2); chevron.lineTo(centerX, centerY + spread / 2); chevron.lineTo(centerX + spread, centerY - spread / 2) }
            12 -> { chevron.moveTo(centerX + spread / 2, centerY - spread); chevron.lineTo(centerX - spread / 2, centerY); chevron.lineTo(centerX + spread / 2, centerY + spread) }
            13 -> { chevron.moveTo(centerX - spread / 2, centerY - spread); chevron.lineTo(centerX + spread / 2, centerY); chevron.lineTo(centerX - spread / 2, centerY + spread) }
        }
        ink.style = Paint.Style.STROKE; ink.strokeWidth = density * 3.5f
        color(if (held) LunetStyle.accentStrong else 0xcc080808.toInt())
        canvas.drawPath(chevron, ink)
        ink.strokeWidth = density * 1.8f
        color(when {
            held -> LunetStyle.onAccent
            focused -> LunetStyle.accentStrong
            else -> LunetStyle.foreground
        })
        canvas.drawPath(chevron, ink)
    }

    override fun setAlpha(alpha: Int) { drawableOpacity = alpha; invalidateSelf() }
    override fun setColorFilter(colorFilter: ColorFilter?) { ink.colorFilter = colorFilter; invalidateSelf() }
    @Deprecated("Deprecated in android.graphics.drawable.Drawable")
    override fun getOpacity(): Int = PixelFormat.TRANSLUCENT
}
