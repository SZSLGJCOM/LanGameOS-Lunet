package com.langame.lunet

import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.animation.PathInterpolator
import android.widget.FrameLayout
import kotlin.math.abs
import kotlin.math.min
import kotlin.math.roundToInt

/** Keep only the visible neighbours attached, even with a large library. */
internal class ArcadeFloor(
    context: Context,
    private val aisle: ArcadeAisle,
    private val changed: () -> Unit,
    private val sit: (ArcadeStation) -> Unit,
) : FrameLayout(context) {
    private val slop = ViewConfiguration.get(context).scaledTouchSlop
    private val units = mutableMapOf<ArcadeStation, ArcadeMachine>()
    private val offsets = mutableMapOf<View, Int>()
    private var down = 0f
    private var position = 0f
    private var motion: ValueAnimator? = null
    private val count get() = aisle.stations.size
    private var step = 0f
    private var spread = 0f
    private val pointer = Path()
    private val pointerPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = LunetStyle.accentStrong }
    private val ease = PathInterpolator(.2f, 0f, 0f, 1f)

    init {
        tag = "hall-floor"
        isFocusable = true
        isFocusedByDefault = true
        isClickable = true
        clipToPadding = false
        setOnClickListener { if (motion == null && aisle.current.canSit) sit(aisle.current) }
    }

    fun refresh() {
        cancelMotion()
        val slots = when (count) {
            1 -> 0..0
            2 -> -aisle.index..1 - aisle.index
            3 -> -1..1
            4 -> -1..2
            5 -> -2..2
            6 -> -2..3
            else -> -3..3
        }
        val visible = slots.associateWith { aisle.stations[Math.floorMod(aisle.index + it, count)] }
        val stale = units.keys - visible.values.toSet()
        for (station in stale) removeView(units.remove(station))
        offsets.clear()
        for ((slot, station) in visible) {
            val local = station.game
            val title = local?.title ?: checkNotNull(station.room).title
            val machine = units.getOrPut(station) {
                ArcadeMachine(context, local, local?.id ?: checkNotNull(station.room).gameId, title).apply {
                    tag = "cabinet-" + station.key
                    station.room?.let { showListing(it.occupancy) }
                    setOnClickListener {
                        val distance = offsets[this] ?: return@setOnClickListener
                        if (motion != null || alpha == 0f || station !in aisle.stations) return@setOnClickListener
                        when {
                            distance == 0 -> if (station.canSit) sit(station)
                            station.room?.open == true -> {
                                aisle.select(station.key)
                                refresh()
                                sit(station)
                            }
                            else -> move(distance)
                        }
                    }
                    isFocusable = false
                    this@ArcadeFloor.addView(this)
                }
            }
            val hint = when {
                station.room != null -> station.room.occupancy.label
                slot == 0 -> R.string.arcade_lan_take_host
                else -> R.string.arcade_lan_select
            }
            machine.contentDescription = title + " · " + context.getString(hint)
            machine.isSelected = slot == 0
            machine.isClickable = slot != 0 || station.canSit
            offsets[machine] = slot
        }
        contentDescription = units.getValue(aisle.current).contentDescription
        isClickable = aisle.current.canSit
        requestLayout()
        place(0f)
        changed()
    }

    override fun onMeasure(wSpec: Int, hSpec: Int) {
        val w = MeasureSpec.getSize(wSpec)
        val h = MeasureSpec.getSize(hSpec)
        setMeasuredDimension(w, h)
        // width and height still refer to the previous layout on the first measure pass.
        val available = (w - dp(92)).coerceAtLeast(0).toFloat()
        val crowded = count >= 5
        val size = min((h - dp(12)).coerceAtLeast(0).toFloat(), available / (if (crowded) 2.96f else 2.12f)).roundToInt()
        step = min(available / (if (crowded) 4.34f else 2.98f), size * .96f)
        spread = if (crowded) step * .81f else step
        for (child in offsets.keys) child.measure(
            MeasureSpec.makeMeasureSpec((size * .78f).roundToInt(), MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY))
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        for (v in offsets.keys) {
            val x = (width - v.measuredWidth) / 2
            val y = (height - v.measuredHeight + dp(12)) / 2
            v.layout(x, y, x + v.measuredWidth, y + v.measuredHeight)
            v.cameraDistance = height * 7f
        }
        place(position)
    }

    override fun dispatchDraw(canvas: Canvas) {
        super.dispatchDraw(canvas)
        val selected = units[aisle.current] ?: return
        val x = width * .5f + (if (count == 2) selected.translationX else 0f)
        val y = selected.top.toFloat()
        pointer.rewind()
        pointer.moveTo(x - dp(10), y - dp(11))
        pointer.lineTo(x + dp(10), y - dp(11))
        pointer.lineTo(x, y - dp(1))
        pointer.close()
        canvas.drawPath(pointer, pointerPaint)
    }

    /** A shallow arc. At the wrap point a cabinet turns up on the far side, never in duplicate. */
    private fun place(delta: Float) {
        position = delta
        val span = min(7, count)
        for ((v, slot) in offsets) {
            var distance = slot - delta
            if (count == 2) distance += (aisle.index + delta - .5f) * .84f
            if (count > 2) {
                if (distance > span * .5f) distance -= span
                if (distance < -span * .5f) distance += span
            }
            val away = abs(distance)
            val depth = if (count == 2) abs(slot - delta) else away
            val size = 1f - .18f * depth.coerceAtMost(1f) - .16f * (depth - 1).coerceIn(0f, 1f)
            v.scaleX = size
            v.scaleY = size
            v.translationX = step * distance + (spread - step) * (distance - distance.coerceIn(-1f, 1f))
            v.translationY = -height * (1f - size) * .21f
            v.rotationY = (-distance * 10f).coerceIn(-16f, 16f)
            v.translationZ = (3f - depth) * resources.displayMetrics.density
            val limit = if (count < 5) 1.5f else 2.5f
            v.alpha = ((limit - away) * 2).coerceIn(0f, 1f)
            v.importantForAccessibility = if (v.alpha > 0) IMPORTANT_FOR_ACCESSIBILITY_YES
                else IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        }
        if (count == 2) invalidate()
    }

    private fun direction(by: Int) = if (count == 2) 1 - 2 * aisle.index else by

    fun move(by: Int) {
        if (count < 2 || by == 0) return
        if (motion != null) motion?.end()
        settle(direction(by))
    }

    private fun settle(distance: Int) {
        val next = aisle.stations[Math.floorMod(aisle.index + distance, count)]
        fun finish() {
            if (distance == 0) place(0f)
            else if (aisle.select(next.key)) refresh()
        }
        if (!ValueAnimator.areAnimatorsEnabled()) return finish()
        val animation = ValueAnimator.ofFloat(position, distance.toFloat())
        motion = animation
        animation.duration = if (distance == 0) 170L else 285L
        animation.interpolator = ease
        animation.addUpdateListener { place(it.animatedValue as Float) }
        animation.addListener(object : AnimatorListenerAdapter() {
            override fun onAnimationEnd(a: Animator) {
                if (motion !== a) return
                motion = null
                finish()
            }
        })
        animation.start()
    }

    private fun cancelMotion() {
        val old = motion
        motion = null
        old?.cancel()
    }

    override fun onInterceptTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                motion?.end()
                down = event.x
            }
            MotionEvent.ACTION_MOVE -> if (count > 1 && abs(event.x - down) > slop) return true
        }
        return false
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (step <= 0) return false
        val dx = (down - event.x) / step
        when (event.actionMasked) {
            MotionEvent.ACTION_MOVE -> if (count > 1) {
                place(if (count == 2) dx.coerceIn(-aisle.index.toFloat(), 1f - aisle.index) else dx.coerceIn(-1f, 1f))
            }
            MotionEvent.ACTION_UP -> {
                when {
                    count > 1 && abs(dx) >= .20f -> settle(direction(if (dx > 0) 1 else -1))
                    else -> settle(0)
                }
            }
            MotionEvent.ACTION_CANCEL -> settle(0)
        }
        return true
    }

    override fun onKeyDown(code: Int, e: KeyEvent): Boolean {
        if (count > 1 && (code == KeyEvent.KEYCODE_DPAD_LEFT || code == KeyEvent.KEYCODE_DPAD_RIGHT)) {
            move(if (code == KeyEvent.KEYCODE_DPAD_LEFT) -1 else 1)
            return true
        }
        return super.onKeyDown(code, e)
    }

    override fun onDetachedFromWindow() {
        cancelMotion()
        super.onDetachedFromWindow()
    }
}
