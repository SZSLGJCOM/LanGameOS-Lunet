package com.langame.lunet

import android.app.Activity
import android.animation.TimeInterpolator
import android.animation.ValueAnimator
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.graphics.drawable.StateListDrawable
import android.os.SystemClock
import android.view.Gravity
import android.view.View
import android.view.ViewOutlineProvider
import android.view.animation.LinearInterpolator
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView

/** Views of the home wall and the system tab entry panels; rules live in [HomeWall] / [SystemTabEntries]. */
internal object WallStyle {
    val focusRing = LunetStyle.accentStrong

    fun cardWidth(fontScale: Float) =
        (HomeWall.CARD_WIDTH_DP * fontScale.coerceAtLeast(1f)).toInt().coerceAtMost(HomeWall.CARD_HEIGHT_DP)

    fun titleShade() = GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
        HomePalette.title)

    fun frame(activity: Activity, focus: Boolean) = StateListDrawable().apply {
        fun ring(width: Int, color: Int) = GradientDrawable().apply {
            setColor(Color.TRANSPARENT)
            cornerRadius = activity.dp(HomeWall.CARD_RADIUS_DP).toFloat()
            setStroke(activity.dp(width), color)
        }
        if (focus) {
            val outline = LayerDrawable(arrayOf(ring(4, LunetStyle.glass), ring(3, focusRing))).apply {
                paddingMode = LayerDrawable.PADDING_MODE_STACK
            }
            addState(intArrayOf(android.R.attr.state_focused), outline)
        }
        addState(intArrayOf(android.R.attr.state_pressed), ring(2, focusRing))
        addState(intArrayOf(), ring(1, 0x25ffffff))
    }

    fun title(activity: Activity, title: String, size: Float) = LunetStyle.text(activity, title, size).apply {
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        typeface = Typeface.create(Typeface.DEFAULT, 650, false)
        maxLines = 3
        breakStrategy = android.text.Layout.BREAK_STRATEGY_BALANCED
        ellipsize = android.text.TextUtils.TruncateAt.END
        setShadowLayer(dp(4).toFloat(), 0f, 1f, Color.BLACK)
    }

    fun badge(activity: Activity, source: WallSource, sizeSp: Float): TextView =
        LunetStyle.text(activity, HomeWall.badge(source), sizeSp).apply {
            typeface = Typeface.create("sans-serif-medium", Typeface.BOLD)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            val padH = activity.dp(if (sizeSp < 11f) 5 else 8)
            setPadding(padH, activity.dp(2), padH, activity.dp(2))
            background = GradientDrawable().apply {
                setColor(LunetStyle.glass)
                setStroke(activity.dp(1), LunetStyle.glassBorder)
                cornerRadius = activity.dp(10).toFloat()
            }
        }
}

/**
 * One rail card: portrait art (2:3), the source badge top-left, a dim layer when not selected and
 * a warning dot when it cannot start. Missing art keeps a readable title.
 * A selected poster lifts in place. Cards with a separate banner also expand.
 */
internal class WallTile(
    private val activity: Activity,
    val card: WallCard,
    mixed: Boolean,
    onClick: () -> Unit,
    onFocused: () -> Unit,
) : FrameLayout(activity) {
    val preview = card.arcade?.let { ArcadePreview(activity, it, card = true) }
    private val image = preview ?: ImageView(activity).apply {
        scaleType = ImageView.ScaleType.CENTER_CROP
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }
    val cover: Bitmap? get() = (image.drawable as? android.graphics.drawable.BitmapDrawable)?.bitmap
    /** Landscape art of the selected card, faded in over [image]. */
    private var landscape: ImageView? = null
    private val dim = View(activity).apply {
        setBackgroundColor(Color.argb(HomeMotion.CARD_DIM_ALPHA, 0, 0, 0))
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }
    private var sweep: SweepView? = null
    private var fallback: TextView? = null
    private var expanded: Boolean? = null
    private var resize: ValueAnimator? = null
    private var liftRun: ValueAnimator? = null
    private var sweepRun: ValueAnimator? = null

    init {
        isClickable = true
        isFocusable = true
        isFocusableInTouchMode = LunetStyle.gamepadNavigation
        contentDescription = listOfNotNull(card.badge, card.title, card.blockedReason).joinToString(uiText(R.string.list_separator))
        outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(view: View, outline: Outline) {
                outline.setRoundRect(0, 0, view.width, view.height, view.dp(HomeWall.CARD_RADIUS_DP).toFloat())
            }
        }
        clipToOutline = true
        if (preview == null) background = CoverDrawable(card.key)
        addView(image, LayoutParams(-1, -1))
        preview?.onPoster = { updateFallback() }
        addView(dim, LayoutParams(-1, -1))
        if (mixed) addView(WallStyle.badge(activity, card.source, 9f), LayoutParams(-2, -2, Gravity.TOP or Gravity.START).apply {
            leftMargin = dp(5); topMargin = dp(5)
        })
        if (card.needsAttention) {
            alpha = 0.6f
            addView(View(activity).apply {
                background = GradientDrawable().apply { shape = GradientDrawable.OVAL; setColor(LunetStyle.warning) }
                importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
            }, LayoutParams(dp(8), dp(8), Gravity.BOTTOM or Gravity.END).apply { rightMargin = dp(8); bottomMargin = dp(8) })
        }
        // The rail draws a single moving focus ring over the cards.
        foreground = WallStyle.frame(activity, focus = false)
        LunetStyle.pressFeedback(this)
        setOnClickListener { onClick() }
        setOnFocusChangeListener { _, focused -> if (focused) onFocused() }
    }

    // The rail tracks the transformed card bounds. A release animation can start at rest.
    override fun setScaleX(scaleX: Float) {
        if (this.scaleX == scaleX) return
        super.setScaleX(scaleX)
        (parent?.parent as? View)?.invalidate()
    }

    override fun setScaleY(scaleY: Float) {
        if (this.scaleY == scaleY) return
        super.setScaleY(scaleY)
        (parent?.parent as? View)?.invalidate()
    }

    override fun setTranslationY(translationY: Float) {
        if (this.translationY == translationY) return
        super.setTranslationY(translationY)
        (parent?.parent as? View)?.invalidate()
    }

    fun cardWidth(selected: Boolean) = dp(
        if (selected && card.artworkId != null) HomeWall.selectedWidth(resources.configuration.screenWidthDp)
        else WallStyle.cardWidth(resources.configuration.fontScale)
    )

    /** Keep the active card and its accessibility state current while geometry stays still. */
    fun highlight(selected: Boolean, immediate: Boolean = true) {
        isActivated = selected
        isSelected = selected
        if (!selected) {
            sweepRun?.cancel()
            sweep?.alpha = 0f
        }
        if (immediate) {
            dim.animate().cancel()
            dim.alpha = if (selected) 0f else 1f
        }
    }

    /**
     * Selected: width glides to the available width ([HomeMotion.CARD_RESIZE_MS]), lifts
     * [HomeMotion.CARD_LIFT_DP], dim fades ([HomeMotion.CARD_DIM_MS]). The first call (building
     * the rail) and [animate] false jump straight to the end state.
     */
    fun showSelected(selected: Boolean, animate: Boolean = true) {
        highlight(selected, immediate = false)
        if (expanded == selected) return
        val first = expanded == null
        expanded = selected
        val run = animate && !first && isAttachedToWindow && ValueAnimator.areAnimatorsEnabled()
        val target = cardWidth(selected)
        resize?.cancel()
        val params = layoutParams
        if (params != null && params.width != target) {
            if (run) {
                resize = ValueAnimator.ofInt(params.width, target).apply {
                    duration = HomeMotion.CARD_RESIZE_MS
                    interpolator = HomeMotion.GLIDE.interpolator()
                    addUpdateListener { a -> layoutParams?.let { it.width = a.animatedValue as Int; layoutParams = it } }
                    start()
                }
            } else {
                params.width = target; layoutParams = params
            }
        }
        val lift = if (selected) -dp(HomeMotion.CARD_LIFT_DP).toFloat() else 0f
        val dimAlpha = if (selected) 0f else 1f
        if (run) {
            // An ObjectAnimator (not animate()) so setTranslationY runs and the rail's ring follows the lift.
            liftRun?.cancel()
            liftRun = android.animation.ObjectAnimator.ofFloat(this, View.TRANSLATION_Y, lift).apply {
                duration = HomeMotion.CARD_LIFT_MS
                interpolator = HomeMotion.EASE.interpolator()
                start()
            }
            dim.animate().alpha(dimAlpha).setDuration(HomeMotion.CARD_DIM_MS).start()
        } else {
            liftRun?.cancel()
            if (translationY != lift) translationY = lift
            dim.alpha = dimAlpha
        }
        if (card.artworkId != null) {
            image.scaleType = if (selected) ImageView.ScaleType.FIT_CENTER else ImageView.ScaleType.CENTER_CROP
        }
        if (!selected && !first) showArt(wide = false, animate = run)
        updateFallback()
    }

    private fun showArt(wide: Boolean, animate: Boolean) {
        val landscape = landscape ?: return
        val wideAlpha = if (wide) 1f else 0f
        if (animate) {
            image.animate().alpha(1f - wideAlpha).setDuration(HomeMotion.CARD_ART_FADE_MS).start()
            landscape.animate().alpha(wideAlpha).setDuration(HomeMotion.CARD_ART_FADE_MS)
                .withEndAction { if (expanded == false) landscape.setImageDrawable(null) }.start()
        } else {
            image.animate().cancel()
            landscape.animate().cancel()
            image.alpha = 1f - wideAlpha
            landscape.alpha = wideAlpha
            if (!wide) landscape.setImageDrawable(null)
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        // Memory hits arrive before attachment and never need a title overlay.
        updateFallback()
    }

    private fun updateFallback() {
        if (!isAttachedToWindow) return
        val portrait = preview?.hasPoster ?: (image.drawable != null)
        val wide = expanded == true && card.artworkId != null
        if (portrait || (wide && landscape?.drawable != null)) {
            fallback?.visibility = GONE
            return
        }
        val fallback = fallback ?: WallStyle.title(activity, card.title, 12f).also {
            if (preview != null) it.background = WallStyle.titleShade()
            addView(it, indexOfChild(sweep ?: dim), LayoutParams(-1, -2, Gravity.BOTTOM))
            this.fallback = it
        }
        fallback.visibility = VISIBLE
        fallback.textSize = when {
            wide -> 15f
            resources.configuration.fontScale > 1.15f -> 10f
            else -> 12f
        }
        fallback.maxLines = if (preview != null || wide) 2 else 3
        fallback.setPadding(dp(if (wide) 12 else 6),
            if (preview != null) dp(22) else 0, dp(6), dp(9))
    }

    fun showPortrait(bitmap: Bitmap, fade: Boolean) {
        val first = image.drawable == null
        if (card.source == WallSource.Epic) image.showPoster(bitmap) else image.setImageBitmap(bitmap)
        if (first) setBackgroundColor(LunetStyle.glass)
        updateFallback()
        if (fade && first && isAttachedToWindow && (landscape?.alpha ?: 0f) == 0f && ValueAnimator.areAnimatorsEnabled()) {
            image.alpha = 0f
            image.animate().alpha(1f).setDuration(HomeMotion.CARD_ART_FADE_MS).start()
        }
    }

    fun showLandscape(bitmap: Bitmap, reveal: Boolean) {
        if (!isSelected || expanded != true) return
        val banner = landscape ?: ImageView(context).also {
            it.scaleType = ImageView.ScaleType.CENTER_CROP
            it.importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
            it.alpha = 0f
            addView(it, 1, LayoutParams(-1, -1))
            landscape = it
        }
        banner.setImageBitmap(bitmap)
        updateFallback()
        val run = isAttachedToWindow && ValueAnimator.areAnimatorsEnabled()
        showArt(wide = true, animate = run)
        if (!run || !reveal) return
        sweepRun?.cancel()
        val sweep = sweep ?: SweepView(activity).also {
            addView(it, indexOfChild(dim), LayoutParams(-1, -1))
            this.sweep = it
        }
        sweepRun = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = HomeMotion.CARD_SWEEP_MS
            interpolator = LinearInterpolator() // the per-keyframe curve is in HomeMotion.sweep
            addUpdateListener { a ->
                val (x, alpha) = HomeMotion.sweep(a.animatedValue as Float)
                sweep.translationX = x * width
                sweep.alpha = alpha
            }
            start()
        }
    }

    override fun onDetachedFromWindow() {
        resize?.cancel()
        liftRun?.cancel()
        sweepRun?.cancel()
        super.onDetachedFromWindow()
    }

}

/** The card light: a 110° band, transparent 38 % · white 0.18 at 49 % · transparent 60 %. */
internal class SweepView(activity: Activity) : View(activity) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)

    init {
        alpha = 0f
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        // CSS 110°: the gradient runs toward 110° clockwise from "up", i.e. mostly left → right, a little down.
        val rad = Math.toRadians(110.0 - 90.0)
        val half = (w * kotlin.math.abs(kotlin.math.cos(rad)) + h * kotlin.math.abs(kotlin.math.sin(rad))).toFloat()
        val cx = w / 2f; val cy = h / 2f
        val dx = (kotlin.math.cos(rad) * half).toFloat(); val dy = (kotlin.math.sin(rad) * half).toFloat()
        paint.shader = LinearGradient(cx - dx, cy - dy, cx + dx, cy + dy,
            intArrayOf(Color.TRANSPARENT, Color.argb(HomeMotion.CARD_SWEEP_ALPHA, 255, 255, 255), Color.TRANSPARENT),
            floatArrayOf(0.38f, 0.49f, 0.60f), Shader.TileMode.CLAMP)
    }

    override fun onDraw(canvas: Canvas) {
        canvas.drawRect(-width.toFloat(), 0f, width * 2f, height.toFloat(), paint)
    }
}

/**
 * Keep the focused card fully visible as its width animates. The same ring marks the
 * selected game when focus moves to the action buttons.
 */
internal class WallRail(activity: Activity) : HorizontalScrollView(activity) {
    private val row = LinearLayout(activity).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        clipToPadding = false
        clipChildren = false
        setPadding(dp(HomeMotion.RAIL_EDGE_DP), dp(4), dp(HomeMotion.RAIL_EDGE_DP), dp(4))
    }
    private var tracked: View? = null
    private var ringTile: View? = null
    private var expandedTile: WallTile? = null
    private val motion = HomeRailMotion()
    private val reveal = Runnable { motion.settle() }
    val browsing: Boolean get() = motion.browsing
    private val ringFrom = RectF()
    private val ringDrawn = RectF()
    private var ringProgress = 1f
    private var ringGlide: ValueAnimator? = null
    private val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }

    init {
        isHorizontalScrollBarEnabled = false
        isHorizontalFadingEdgeEnabled = false
        clipToPadding = false
        clipChildren = false
        addView(row, LayoutParams(-2, -1))
    }

    fun add(view: View, width: Int) {
        row.addView(view, LinearLayout.LayoutParams(width, -1).apply { rightMargin = dp(HomeWall.CARD_GAP_DP) })
        val previous = view.onFocusChangeListener
        view.setOnFocusChangeListener { v, focused ->
            previous?.onFocusChange(v, focused)
            if (focused) { tracked = v; post { keepInView() } } else if (tracked === v) tracked = null
            if (v === ringTile) invalidate()
        }
    }

    /** Keep the single wide slot in place during a burst. Only the final card needs its banner. */
    fun selectGame(tile: WallTile, onBrowse: () -> Unit, onSettled: () -> Unit) {
        removeCallbacks(reveal)
        val previous = ringTile as? WallTile
        if (expandedTile == null) expandedTile = previous
        if (previous !== expandedTile) previous?.highlight(false)
        motion.select(SystemClock.uptimeMillis(), onBrowse = {
            if (previous === expandedTile) previous?.highlight(false)
            tile.highlight(true)
            selectRing(tile, animate = false)
            postDelayed(reveal, HomeRailMotion.SETTLE_MS)
            onBrowse()
        }, onSettled = {
            if (expandedTile !== tile) expandedTile?.showSelected(false)
            expandedTile = tile
            tile.showSelected(true)
            selectRing(tile, animate = true)
            onSettled()
        })
    }

    /** Moves the ring to [tile]; [animate] false (building the rail) puts it there at once. */
    fun selectRing(tile: View, animate: Boolean) {
        if (ringTile === tile) return
        val glideFrom = ringTile != null && !ringDrawn.isEmpty && isLaidOut && animate && ValueAnimator.areAnimatorsEnabled()
        ringTile = tile
        tracked = tile
        ringGlide?.cancel()
        if (!glideFrom) {
            ringProgress = 1f
            invalidate()
            return
        }
        ringFrom.set(ringDrawn)
        ringProgress = 0f
        ringGlide = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = HomeMotion.RING_GLIDE_MS
            interpolator = HomeMotion.GLIDE.interpolator()
            addUpdateListener { ringProgress = it.animatedValue as Float; invalidate() }
            start()
        }
    }

    override fun dispatchDraw(canvas: Canvas) {
        super.dispatchDraw(canvas)
        val tile = ringTile ?: return
        if (tile.width == 0 || tile.parent !== row) return
        // Live bounds, so the ring rides the card's width glide, lift and press scale.
        val cx = row.left + tile.left + tile.width / 2f + tile.translationX
        val cy = row.top + tile.top + tile.height / 2f + tile.translationY
        val hw = tile.width * tile.scaleX / 2f
        val hh = tile.height * tile.scaleY / 2f
        if (ringProgress >= 1f) ringDrawn.set(cx - hw, cy - hh, cx + hw, cy + hh)
        else ringDrawn.set(HomeMotion.lerp(ringFrom.left, cx - hw, ringProgress), HomeMotion.lerp(ringFrom.top, cy - hh, ringProgress),
            HomeMotion.lerp(ringFrom.right, cx + hw, ringProgress), HomeMotion.lerp(ringFrom.bottom, cy + hh, ringProgress))
        val focused = tile.isFocused
        val stroke = dp(if (focused) 3 else 2).toFloat()
        // Keep a dark keyline inside the silver ring on pale covers.
        ringPaint.strokeWidth = 2f * (stroke + dp(1))
        ringPaint.color = LunetStyle.glass
        canvas.drawRoundRect(ringDrawn, dp(HomeWall.CARD_RADIUS_DP).toFloat(), dp(HomeWall.CARD_RADIUS_DP).toFloat(), ringPaint)
        ringPaint.color = if (focused) WallStyle.focusRing else LunetStyle.secondary
        ringPaint.strokeWidth = stroke
        val inset = stroke / 2f
        val radius = dp(HomeWall.CARD_RADIUS_DP) - inset
        canvas.drawRoundRect(ringDrawn.left + inset, ringDrawn.top + inset, ringDrawn.right - inset, ringDrawn.bottom - inset,
            radius, radius, ringPaint)
    }

    override fun onDetachedFromWindow() {
        removeCallbacks(reveal)
        motion.cancel()
        ringGlide?.cancel()
        ringProgress = 1f
        super.onDetachedFromWindow()
    }

    override fun dispatchTouchEvent(event: android.view.MotionEvent): Boolean {
        // A fresh drag is free to browse past the selected game.
        if (event.actionMasked == android.view.MotionEvent.ACTION_DOWN) tracked = null
        return super.dispatchTouchEvent(event)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        super.onLayout(changed, l, t, r, b)
        // Width glides can move the tile even when the total row width stays unchanged.
        keepInView()
    }

    private fun keepInView() {
        val v = tracked ?: return
        val max = row.width - width
        val target = HomeMotion.nearestScroll(scrollX, width, v.left, v.right, dp(HomeMotion.RAIL_EDGE_DP), max)
        if (target != scrollX) scrollTo(target, 0)
    }

    /** Thin vertical line between the recent cards and the rest. */
    fun addDivider() {
        row.addView(View(context).apply {
            setBackgroundColor(LunetStyle.border)
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        }, LinearLayout.LayoutParams(dp(1), dp(72)).apply { rightMargin = dp(HomeWall.CARD_GAP_DP) })
    }
}

/** [CubicBezier] as an Android animation curve. */
internal fun CubicBezier.interpolator(): TimeInterpolator = TimeInterpolator { ease(it) }

internal fun homeIntroCopy(activity: Activity, title: String, body: String, actions: View) =
    LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        val config = resources.configuration
        val compact = config.fontScale > 1.25f || config.screenHeightDp < 360
        val titleSize = when {
            compact -> 21f
            config.screenHeightDp < 400 -> 26f
            else -> 32f
        }
        addView(homeHeading(activity, title, titleSize))
        val instructions = LunetStyle.text(activity, body, 15f, LunetStyle.secondary).apply {
            breakStrategy = android.text.Layout.BREAK_STRATEGY_BALANCED
            if (!compact) {
                setLineSpacing(dp(4).toFloat(), 1f)
                maxWidth = dp(440)
            }
        }
        // Keep the primary action above the fold when the instructions wrap.
        fun append(view: View, gap: Int) {
            addView(view, LinearLayout.LayoutParams(-2, -2).apply { topMargin = dp(gap) })
        }
        if (compact) {
            append(actions, 4)
            append(instructions, 4)
        } else {
            append(instructions, 10)
            append(actions, 16)
        }
    }

/** Leave the full width to the controls on small displays and at large font scales. */
internal fun homeIntro(copy: View, illustration: Drawable?): View =
    LinearLayout(copy.context).apply {
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
        setPadding(dp(6), 0, dp(6), 0)
        addView(copy, LinearLayout.LayoutParams(0, -2, 1f))
        val config = resources.configuration
        if (config.screenWidthDp >= 640 && config.fontScale <= 1.25f) {
            // Reserve space for the longest action plus three tools, gutters and landscape cutouts.
            val width = dp(minOf(320, config.screenWidthDp - 448))
            addView(View(context).apply {
                background = illustration
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }, LinearLayout.LayoutParams(width, width * 9 / 16).apply { marginStart = dp(18) })
        }
    }

internal class EntryPanel(val view: View, val button: View)

internal fun entryPanel(
    activity: Activity,
    entry: TabEntry,
    controls: HomeActions,
    illustration: Drawable?,
    onAction: (EntryAction) -> Unit,
): EntryPanel {
    val compact = activity.resources.configuration.screenHeightDp < 400
    val col = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
    val toneColor = when (entry.tone) {
        EntryTone.Good -> LunetStyle.success
        EntryTone.Warn -> LunetStyle.warning
        EntryTone.Normal -> LunetStyle.accent
    }
    val heading = LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        entry.kicker?.let {
            addView(LunetStyle.text(activity, it, 13f, LunetStyle.secondary))
        }
        addView(LunetStyle.text(activity, entry.status, 13f, toneColor).apply {
            tag = "entry-status"
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }, LinearLayout.LayoutParams(-2, -2).apply { marginStart = activity.dp(12) })
    }
    col.addView(heading)
    col.addView(homeHeading(activity, entry.title, if (compact) 26f else 32f).apply {
        tag = "entry-title"
    }, LinearLayout.LayoutParams(-2, -2).apply { topMargin = activity.dp(4) })
    entry.installStep?.let {
        val progressRow = LinearLayout(activity).apply { gravity = Gravity.CENTER_VERTICAL }
        progressRow.addView(ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
            isIndeterminate = entry.percent == null
            max = 100
            entry.percent?.let { progress = it }
            tag = "entry-progress"
        }, LinearLayout.LayoutParams(0, activity.dp(8), 1f))
        entry.body.firstOrNull()?.let {
            progressRow.addView(LunetStyle.text(activity, it, 14f, LunetStyle.secondary).apply { tag = "entry-progress-line" },
                LinearLayout.LayoutParams(-2, -2).apply { marginStart = activity.dp(12) })
        }
        col.addView(progressRow, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(6) })
    }
    // While installing the first body line is the progress line (shown in the bar row above).
    val bodyLines = if (entry.installStep != null) entry.body.drop(1) else entry.body
    bodyLines.forEach { line ->
        col.addView(LunetStyle.text(activity, line, 15f, LunetStyle.secondary).apply { setLineSpacing(activity.dp(3).toFloat(), 1f) },
            LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(8) })
    }
    entry.reminder?.let {
        col.addView(LunetStyle.text(activity, it, 13f, LunetStyle.warning).apply { tag = "entry-reminder" },
            LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(8) })
    }
    val action = entry.primary.action
    val icon = when (action) {
        EntryAction.InstallDesktop -> R.drawable.ic_download
        EntryAction.RetryInstall -> R.drawable.ic_rescan
        EntryAction.ConfigureDesktop -> R.drawable.ic_package
        EntryAction.OpenStream -> R.drawable.ic_display
        EntryAction.EnterDesktop -> R.drawable.ic_play
        EntryAction.CancelInstall -> R.drawable.ic_close
    }
    val button = LunetStyle.pageAction(activity, icon, entry.primary.label,
        showLabel = action != EntryAction.CancelInstall) { onAction(action) }
    button.tag = "entry-${action.name.lowercase()}"
    val row = controls.row(button)
    val noteBeside = entry.installStep != null
    col.addView(row, LinearLayout.LayoutParams(if (noteBeside) -1 else -2, -2).apply { topMargin = activity.dp(if (compact) 9 else 16) })
    entry.note?.let {
        val note = LunetStyle.text(activity, it, 12f, LunetStyle.muted).apply { tag = "entry-note" }
        if (noteBeside) {
            note.maxLines = 3
            note.ellipsize = android.text.TextUtils.TruncateAt.END
            row.addView(note, LinearLayout.LayoutParams(0, -2, 1f).apply { marginStart = activity.dp(16) })
        } else {
            col.addView(note, LinearLayout.LayoutParams(-1, -2).apply { topMargin = activity.dp(10) })
        }
    }
    val root = homeIntro(col, illustration).apply { tag = "entry-panel" }
    return EntryPanel(root, button)
}

/** Reserve the same space as the title, actions and visible covers during the first scan. */
internal class WallSkeleton(activity: Activity) : View(activity) {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = LunetStyle.border }
    private val pulse = android.animation.ObjectAnimator.ofFloat(this, ALPHA, 1f, HomeMotion.SKELETON_LOW_ALPHA).apply {
        duration = HomeMotion.SKELETON_PULSE_MS
        repeatMode = ValueAnimator.REVERSE
        repeatCount = ValueAnimator.INFINITE
        interpolator = android.view.animation.AccelerateDecelerateInterpolator()
    }

    init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        if (ValueAnimator.areAnimatorsEnabled()) pulse.start()
    }

    override fun onDetachedFromWindow() {
        pulse.cancel()
        alpha = 1f
        super.onDetachedFromWindow()
    }

    override fun hasOverlappingRendering() = false

    override fun onDraw(canvas: Canvas) {
        val rail = minOf(height, dp(HomeWall.RAIL_DP))
        val hero = height - rail - dp(HomeWall.HERO_RAIL_GAP_DP)
        val left = dp(4).toFloat()
        val info = if (hero >= dp(108)) dp(20) else 0
        val title = if (hero >= dp(80)) dp(36) else 0
        val tool = dp(LunetStyle.TOOL_FACE_DP).toFloat()
        var top = (hero - info - title - tool) / 2f
        if (info > 0) {
            canvas.drawRoundRect(left, top, left + dp(106), top + dp(11), dp(5).toFloat(), dp(5).toFloat(), ink)
            top += info
        }
        if (title > 0) {
            canvas.drawRoundRect(left, top, left + minOf(width * 0.6f, dp(232).toFloat()), top + dp(24),
                dp(6).toFloat(), dp(6).toFloat(), ink)
            top += title
        }
        if (hero >= tool) {
            val right = left + dp(100)
            canvas.drawRoundRect(left, top, right, top + tool, tool / 2, tool / 2, ink)
            for (i in 0..1) {
                val x = right + dp(9 + i * LunetStyle.TOOL_DP) + tool / 2
                if (x + tool / 2 <= width) canvas.drawCircle(x, top + tool / 2, tool / 2, ink)
            }
        }

        val cardHeight = minOf(rail, dp(HomeWall.CARD_HEIGHT_DP))
        val y = height - (rail + cardHeight) / 2f
        val radius = dp(HomeWall.CARD_RADIUS_DP).toFloat()
        var x = dp(HomeMotion.RAIL_EDGE_DP).toFloat()
        var cardWidth = dp(HomeWall.selectedWidth(resources.configuration.screenWidthDp))
        while (x < width) {
            canvas.drawRoundRect(x, y, x + cardWidth, y + cardHeight, radius, radius, ink)
            x += cardWidth + dp(HomeWall.CARD_GAP_DP)
            cardWidth = dp(WallStyle.cardWidth(resources.configuration.fontScale))
        }
    }
}
