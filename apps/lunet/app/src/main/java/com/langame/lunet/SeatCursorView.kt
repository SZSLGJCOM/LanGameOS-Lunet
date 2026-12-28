package com.langame.lunet

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.view.MotionEvent
import android.view.View

/**
 * Host overlay drawn at the last native-clamped guest seat (packed JNI ack), not an
 * independent decoration and not the Xwayland/client cursor image (default host arrow only).
 * It does not consume touches so chrome, pad and pointer keep receiving the real gesture.
 */
internal class SeatCursorView(context: Context) : View(context) {
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = 0xFFFFFFFF.toInt()
    }
    private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2f
        color = 0xFF111111.toInt()
    }
    private val arrow = Path()
    val hotspotX: Float
    val hotspotY: Float

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        isClickable = false
        isFocusable = false
        visibility = INVISIBLE
        val d = resources.displayMetrics.density
        val w = 16f * d
        val h = 24f * d
        hotspotX = 1.5f * d
        hotspotY = 1.5f * d
        arrow.moveTo(hotspotX, hotspotY)
        arrow.lineTo(hotspotX, h)
        arrow.lineTo(hotspotX + w * 0.38f, hotspotY + h * 0.62f)
        arrow.lineTo(hotspotX + w, hotspotY + h * 0.58f)
        arrow.close()
        val pad = (4 * d).toInt()
        setPadding(0, 0, pad, pad)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val d = resources.displayMetrics.density
        setMeasuredDimension((22 * d).toInt(), (30 * d).toInt())
    }

    override fun onDraw(canvas: Canvas) {
        canvas.drawPath(arrow, fill)
        canvas.drawPath(arrow, stroke)
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean = false

    fun placeOnScreen(screenX: Float, screenY: Float) {
        val loc = IntArray(2)
        (parent as? View)?.getLocationOnScreen(loc) ?: return
        translationX = screenX - loc[0] - hotspotX
        translationY = screenY - loc[1] - hotspotY
        if (visibility != VISIBLE) visibility = VISIBLE
    }
}
