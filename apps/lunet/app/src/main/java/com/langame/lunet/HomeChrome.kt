package com.langame.lunet

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.roundToInt

/** The focused action supplies the gamepad hint, including icon-only controls. */
internal class HomeActions(private val context: Context, private val showHint: (CharSequence) -> Unit) {
    fun bind(view: View, label: CharSequence? = null) {
        view.setOnFocusChangeListener { button, focused ->
            if (focused) showHint(label ?: if (button is TextView) button.text else button.contentDescription)
        }
    }

    fun rescan(id: String, scanning: Boolean, scan: () -> Unit): View {
        val label = if (scanning) uiText(R.string.library_scanning) else HomeUiText.titleRescan
        return LunetStyle.icon(context, R.drawable.ic_rescan, label, scan).apply {
            tag = "$id-rescan"
            isEnabled = !scanning
            if (scanning) alpha = LunetStyle.disabledAlpha
        }
    }

    fun libraryBar(actions: View, count: Int?) = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
        addView(FrameLayout(context).apply {
            addView(actions, FrameLayout.LayoutParams(-2, dp(LunetStyle.TOOL_DP)))
        }, LinearLayout.LayoutParams(0, dp(LunetStyle.TOOL_DP), 1f))
        if (count != null && resources.configuration.screenWidthDp >= 720) {
            addView(LunetStyle.text(context, uiQuantity(R.plurals.home_game_count, count, count), 14f, LunetStyle.secondary),
                LinearLayout.LayoutParams(-2, -2).apply { marginEnd = dp(8) })
        }
    }

    fun row(vararg controls: View?): LinearLayout = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
        val size = context.dp(LunetStyle.TOOL_DP)
        for (control in controls.filterNotNull()) {
            bind(control)
            val labelled = control is TextView
            addView(control, LinearLayout.LayoutParams(if (labelled) -2 else size, size, if (labelled) 1f else 0f).apply {
                if (labelled && controls.last() !== control) marginEnd = context.dp(4)
            })
        }
    }
}

/** The translucent selection follows the active page. Keyboard focus stays independent. */
internal class TabIndicatorRow(context: Context) : LinearLayout(context) {
    private val indicator = GradientDrawable().apply {
        setColor(LunetStyle.accentSoft)
        setStroke(context.dp(1), LunetStyle.accentSoft)
        cornerRadius = context.dp(18).toFloat()
    }
    private val from = RectF()
    private val drawn = RectF()
    private var target: View? = null
    private var progress = 1f
    private var glide: ValueAnimator? = null

    init {
        gravity = Gravity.CENTER_VERTICAL
        setWillNotDraw(false)
    }

    /** Share available space until a tab would lose its touch target. Keep native focus scrolling. */
    fun scrollable(): HorizontalScrollView = object : HorizontalScrollView(context) {
        init {
            isFocusable = false
            isFillViewport = true
            isHorizontalScrollBarEnabled = false
            isHorizontalFadingEdgeEnabled = true
            setFadingEdgeLength(dp(14))
            addView(this@TabIndicatorRow, FrameLayout.LayoutParams(-2, -1))
        }

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val row = this@TabIndicatorRow
            val available = MeasureSpec.getSize(widthMeasureSpec) / row.childCount.coerceAtLeast(1)
            val minimum = maxOf(dp(LunetStyle.TOOL_DP), (dp(42) * resources.configuration.fontScale).roundToInt())
            val slot = maxOf(minimum, minOf(dp(78), available))
            for (i in 0 until row.childCount) row.getChildAt(i).layoutParams.width = slot
            super.onMeasure(widthMeasureSpec, heightMeasureSpec)
        }

        override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
            super.onLayout(changed, left, top, right, bottom)
            if (changed) reveal(focusedChild?.findFocus() ?: target)
        }
    }

    private fun reveal(view: View?) {
        if (view != null && view.width > 0) view.requestRectangleOnScreen(Rect(0, 0, view.width, view.height), true)
    }

    /** Move the selection behind [view]. The first bind is immediate. */
    fun select(view: View, animate: Boolean) {
        if (target === view) return
        val glideFrom = target != null && !drawn.isEmpty && isLaidOut && animate && ValueAnimator.areAnimatorsEnabled()
        target = view
        if (isLaidOut) reveal(view)
        glide?.cancel()
        if (!glideFrom) {
            progress = 1f
            invalidate()
            return
        }
        from.set(drawn)
        progress = 0f
        glide = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = HomeMotion.CARD_RESIZE_MS
            interpolator = HomeMotion.GLIDE.interpolator()
            addUpdateListener { progress = it.animatedValue as Float; invalidate() }
            start()
        }
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val view = target ?: return
        if (view.width == 0 || view.parent !== this) return
        val l = view.left.toFloat(); val t = view.top.toFloat(); val r = view.right.toFloat(); val b = view.bottom.toFloat()
        if (progress >= 1f) drawn.set(l, t, r, b)
        else drawn.set(HomeMotion.lerp(from.left, l, progress), HomeMotion.lerp(from.top, t, progress),
            HomeMotion.lerp(from.right, r, progress), HomeMotion.lerp(from.bottom, b, progress))
        val cx = drawn.centerX().roundToInt()
        val cy = drawn.centerY().roundToInt()
        val halfWidth = (drawn.width() / 2).roundToInt() - dp(2)
        val halfHeight = minOf(dp(18), (drawn.height() / 2).roundToInt())
        indicator.setBounds(cx - halfWidth, cy - halfHeight, cx + halfWidth, cy + halfHeight)
        indicator.draw(canvas)
    }

    override fun onDetachedFromWindow() {
        glide?.cancel()
        progress = 1f
        super.onDetachedFromWindow()
    }
}

/** Keep the current hint in touch mode and build its button labels when the bar is shown. */
internal class HintBar(context: Context) : LinearLayout(context) {
    var hint: String = ""
        set(value) {
            if (field == value) return
            field = value
            if (visibility == VISIBLE) rebuild()
        }

    init {
        gravity = Gravity.CENTER
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        tag = "gamepad-hint"
    }

    override fun onVisibilityChanged(changedView: View, visibility: Int) {
        super.onVisibilityChanged(changedView, visibility)
        if (changedView === this && visibility == VISIBLE) rebuild()
    }

    private fun rebuild() {
        removeAllViews()
        segments(hint).forEachIndexed { index, (key, label) ->
            val group = LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                isBaselineAligned = false
                if (key != null) addView(glyph(key))
                addView(LunetStyle.text(context, label, 12f, LunetStyle.secondary).apply {
                    maxLines = 1
                    ellipsize = android.text.TextUtils.TruncateAt.END
                }, LayoutParams(-2, -2).apply { if (key != null) marginStart = dp(6) })
            }
            addView(group, LayoutParams(-2, -2).apply { if (index > 0) marginStart = dp(16) })
        }
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        // Keep the focused action first. Drop trailing shortcuts as whole key/label pairs.
        var remaining = if (MeasureSpec.getMode(widthMeasureSpec) == MeasureSpec.UNSPECIFIED) Int.MAX_VALUE
            else MeasureSpec.getSize(widthMeasureSpec) - paddingLeft - paddingRight
        for (index in 0 until childCount) {
            val group = getChildAt(index)
            group.measure(MeasureSpec.UNSPECIFIED, heightMeasureSpec)
            remaining -= group.measuredWidth + (group.layoutParams as LayoutParams).marginStart
            group.visibility = if (index == 0 || remaining >= 0) VISIBLE else GONE
        }
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    private fun glyph(key: String): TextView = LunetStyle.text(context, key, 11f, if (key == "A") LunetStyle.onAccent else LunetStyle.foreground).apply {
        typeface = Typeface.create("sans-serif-medium", Typeface.BOLD)
        gravity = Gravity.CENTER
        minWidth = dp(20)
        minHeight = dp(20)
        maxLines = 1
        val pad = if (key.length > 1) dp(6) else 0
        setPadding(pad, 0, pad, 0)
        background = GradientDrawable().apply {
            setColor(if (key == "A") LunetStyle.accent else Color.argb(30, 255, 255, 255))
            cornerRadius = dp(10).toFloat()
            if (key != "A") setStroke(1, 0x70ffffff)
        }
    }

    companion object {
        /**
         * Parts split on 「 · 」 or 「 / 」; a part's first word is its button when a label follows
         * (「A 启动」 → A / 启动), otherwise the whole part is plain text.
         */
        fun segments(hint: String): List<Pair<String?, String>> =
            hint.split(" · ", " / ").map { it.trim() }.filter { it.isNotEmpty() }.map { part ->
                val space = part.indexOf(' ')
                if (space <= 0) null to part else part.substring(0, space) to part.substring(space + 1).trim()
            }
    }
}
