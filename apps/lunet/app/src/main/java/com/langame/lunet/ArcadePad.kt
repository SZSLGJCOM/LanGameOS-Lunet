package com.langame.lunet

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Shader
import android.graphics.Typeface
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.StateListDrawable
import android.util.TypedValue
import android.view.HapticFeedbackConstants
import android.view.View
import android.widget.FrameLayout
import kotlin.math.roundToInt

/** One split pointer stream per control. The stick and D-pad share the same digital input logic. */
internal class ArcadePad(
    context: Context,
    buttonCount: Int,
    private val change: (Int, Boolean) -> Unit,
    private val prefs: ControllerConfiguration = ControllerPreferences(context).read(),
    initialLayout: ArcadePadLayout = ArcadePadLayout.read(context, prefs),
    private val chordScope: String? = null,
    initialChord: ActionChord = chordScope?.let { ActionChord.load(context, it) } ?: ActionChord(),
) : FrameLayout(context) {
    var touchLayout = initialLayout
        private set
    val chordChoices = (1..buttonCount).associate { ArcadeInput.action(it) to ('A' + (it - 1)).toString() }
    var chord = initialChord
        private set
    val defaultLayout = ArcadePadLayout(prefs.sizePercent, prefs.opacityPercent)
    private val direction = when (prefs.layout) {
        ControllerLayout.STICK -> ArcadeStick(context, ::directionChanged, ::haptic)
        ControllerLayout.DIRECTION -> ControllerDirectionPad(context, ::directionChanged, ::haptic)
    }
    private val paint = Paint()
    // Direction-only cabinets still need a rail for Start.
    private val columns = if (buttonCount == 4) 2 else buttonCount.coerceIn(1, 3)
    private var leftSpace = 0
    private var rightSpace = 0
    var expanded = false
        private set
    private var header = 0
    var onPictureAvailabilityChanged: (() -> Unit)? = null
    var adjustable = false
        private set(value) {
            if (field == value) return
            field = value
            onPictureAvailabilityChanged?.invoke()
        }
    private var overGame = false
    var leftRail = 0
        private set
    var rightRail = 0
        private set
    private val actionTouch = ArcadeActionTouch(change, ::haptic)
    private var arrangeActions = true
    private val keys = List(buttonCount) { ArcadeKey() }
    private val actions = (1..buttonCount).map { number ->
        val letter = chordChoices.getValue(ArcadeInput.action(number))
        val key = keys[number - 1]
        ControllerButton(context, letter, context.getString(R.string.arcade_player_button, letter),
            { actionTouch.accessiblePress(number - 1, it) }, {}).apply {
            tag = "arcade-action-$number"
            setOnTouchListener(actionTouch)
            defaultFocusHighlightEnabled = false
            typeface = Typeface.create(Typeface.DEFAULT, 600, false)
            includeFontPadding = false
            letterSpacing = 0f
            setTextSize(TypedValue.COMPLEX_UNIT_DIP, if (buttonCount < 3) 23f else 20f)
            setShadowLayer(0f, 0f, 0f, 0)
            background = key
            setPadding(0, 0, 0, 0)
            addView(this)
        }
    }
    private val coin = utility(R.string.arcade_player_coin, R.drawable.ic_arcade_coin, ArcadeInput.COIN)
    private val start = utility(R.string.arcade_player_start, R.drawable.ic_play, ArcadeInput.START)
    private var combo = combinationButton()

    init {
        setWillNotDraw(false)
        isMotionEventSplittingEnabled = true
        direction.tag = "arcade-direction"
        addView(direction)
        // The stick paints under the original four accessible cardinal targets.
        listOf(uiText(R.string.arcade_ui_up), uiText(R.string.arcade_ui_down), uiText(R.string.arcade_ui_left), uiText(R.string.arcade_ui_right)).forEachIndexed { i, label ->
            val index = 10 + i
            val arm = ControllerButton(context, label, label, { directionChanged(index, it) }, ::haptic)
            arm.defaultFocusHighlightEnabled = false
            direction.addDirection(index, arm)
            if (direction is ArcadeStick) arm.background = StateListDrawable().apply {
                addState(intArrayOf(android.R.attr.state_focused),
                    LunetStyle.shape(context, Color.TRANSPARENT, 16, LunetStyle.accent))
            }
        }
        updateOpacity()
    }

    private fun updateOpacity() {
        // Keep alpha layers local to the controls when the thumb moves over the game.
        val opacity = touchLayout.opacityPercent / 100f
        for (index in 0 until childCount) getChildAt(index).alpha = opacity
        paint.alpha = (opacity * 255f).roundToInt()
        invalidate()
    }

    fun applyLayout(next: ArcadePadLayout) {
        val previous = touchLayout
        touchLayout = next
        if (next.opacityPercent != previous.opacityPercent) updateOpacity()
        if (next.sizePercent != previous.sizePercent || next.position != previous.position) {
            releaseTouch()
            requestLayout()
            invalidate()
        }
    }

    fun applyChord(next: ActionChord) {
        if (chord == next) return
        releaseTouch()
        chord = next
        chordScope?.let { next.save(context, it) }
        combo?.let { removeView(it) }
        combo = combinationButton()
        arrangeActions = true
        updateOpacity()
        requestLayout()
    }

    // The editor has no storage scope or input callback. Cancel can simply discard it.
    fun newPreview() = ArcadePad(context, actions.size, { _, _ -> }, prefs, touchLayout, initialChord = chord).also {
        it.tag = "arcade-layout-preview"
        it.expanded = expanded
        it.setPadding(paddingLeft, paddingTop, paddingRight, paddingBottom)
        it.descendantFocusability = FOCUS_BLOCK_DESCENDANTS
        it.importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
    }

    private fun setOverlayContrast(overlay: Boolean) {
        if (overGame == overlay) return
        overGame = overlay
        keys.forEach { it.overGame = overlay }
        if (direction is ArcadeStick) direction.overGame = overlay
        styleUtility(coin)
        styleUtility(start)
        combo?.let(::styleUtility)
    }

    private val controlFill get() = if (overGame) LunetStyle.panel else LunetStyle.glass

    private fun styleUtility(button: View) {
        val normal = LunetStyle.controlSurface(context, 18, controlFill)
        val isCombo = button.tag == "arcade-combo"
        val surface = if (isCombo) StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_pressed), LunetStyle.shape(context, LunetStyle.accentStrong, 18))
            addState(intArrayOf(), normal)
        } else normal
        button.background = InsetDrawable(surface, dp(4), dp(6), dp(4), dp(6))
        if (isCombo) button.setPadding(dp(6), 0, dp(6), 0) else button.setPadding(dp(13), 0, dp(12), 0)
    }

    override fun setVisibility(visibility: Int) {
        if (visibility == this.visibility) return
        if (visibility != View.VISIBLE) releaseTouch()
        super.setVisibility(visibility)
        onPictureAvailabilityChanged?.invoke()
    }

    fun togglePicture() {
        if (!adjustable) return
        expanded = !expanded
        requestLayout()
        invalidate()
    }

    private fun directionChanged(index: Int, pressed: Boolean) {
        change(1 shl (index - 10), pressed)
    }

    private fun haptic(view: View) {
        if (prefs.haptics) view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
    }

    private fun combinationButton(): ControllerButton? {
        if (chord.active(chordChoices.keys).isEmpty()) return null
        val label = chord.label(chordChoices)
        val lines = label.split('+').chunked(3).joinToString("\n") { it.joinToString("+") }
        return ControllerButton(context, lines, uiText(R.string.arcade_ui_chord, label),
            { actionTouch.accessiblePress(actions.size, it) }, {}).apply {
            tag = "arcade-combo"
            tooltipText = contentDescription
            setOnTouchListener(actionTouch)
            styleUtility(this)
            includeFontPadding = false
            maxLines = 2
            setShadowLayer(0f, 0f, 0f, 0)
            setAutoSizeTextTypeUniformWithConfiguration(10, 14, 1, TypedValue.COMPLEX_UNIT_DIP)
            addView(this)
        }
    }

    private fun utility(label: Int, icon: Int, bit: Int): ControllerButton {
        val name = context.getString(label)
        return ControllerButton(context, name, name, { change(bit, it) }, ::haptic).apply {
            tag = if (bit == ArcadeInput.COIN) "arcade-coin" else "arcade-start"
            val glyph = context.getDrawable(icon)!!.mutate().apply {
                setTint(LunetStyle.secondary)
                setBounds(0, 0, dp(15), dp(15))
            }
            styleUtility(this)
            setTextColor(LunetStyle.controlInk)
            typeface = Typeface.create(Typeface.DEFAULT, 500, false)
            letterSpacing = 0f
            setShadowLayer(0f, 0f, 0f, 0)
            setCompoundDrawablesRelative(glyph, null, null, null)
            compoundDrawablePadding = dp(4)
            includeFontPadding = false
            maxLines = 1
            setAutoSizeTextTypeUniformWithConfiguration(10, 12, 1, TypedValue.COMPLEX_UNIT_DIP)
            LunetStyle.pressFeedback(this)
            addView(this)
        }
    }

    fun releaseTouch() {
        direction.resetTouch()
        if (direction is ArcadeStick) direction.centerCap()
        actionTouch.cancel()
        coin.resetTouch()
        start.resetTouch()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        paint.shader = LinearGradient(0f, 0f, 0f, h.toFloat(),
            intArrayOf(LunetStyle.background, LunetStyle.panel, LunetStyle.background),
            floatArrayOf(0f, 0.64f, 1f), Shader.TileMode.CLAMP)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        canvas.drawRect(0f, 0f, leftRail.toFloat(), height.toFloat(), paint)
        canvas.drawRect((width - rightRail).toFloat(), 0f, width.toFloat(), height.toFloat(), paint)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val width = MeasureSpec.getSize(widthMeasureSpec)
        val height = MeasureSpec.getSize(heightMeasureSpec)
        setMeasuredDimension(width, height)
        val w = width - paddingLeft - paddingRight
        val h = height - paddingTop - paddingBottom
        // The native presenter fits a 4:3 or 3:4 picture. Spend existing letterbox space first.
        val edge = ((width - height * 4 / 3) / 2).coerceAtLeast(0)
        fun scaled(pixels: Int) = (pixels * touchLayout.sizePercent / 100f).roundToInt()
        val gap = dp(6)
        // Bound enlargement before falling back to overlays. Retain the minimum touch targets.
        val minPicture = width / 3
        val maxSpan = minOf(dp(216), (w - gap - minPicture) / 2)
        val minStick = if (direction is ArcadeStick) 104 else 144
        val baseDiameter = (edge - paddingLeft).coerceIn(dp(minStick), dp(162))
        // The pad uses 8dp edge insets, the toolbar 16dp horizontally and 12dp at the top.
        header = if (stackedGameToolbar(w - dp(16))) dp(108) else dp(52)
        val controlsHeight = h - header - dp(60)
        val diameter = minOf(scaled(baseDiameter), controlsHeight, maxSpan)
            .coerceAtLeast(dp(minStick))
        val base = if (actions.size < 3) 72 else if (columns == 2) 65 else 57
        val baseSize = ((edge - paddingRight - gap) / columns).coerceIn(dp(48), dp(base))
        val size = minOf(scaled(baseSize), controlsHeight * 4 / 9, maxSpan / columns).coerceAtLeast(dp(48))
        val utilityWidth = dp(76)
        val comboWidth = if (combo == null) 0 else dp(65)
        val leftNeeded = paddingLeft + diameter
        val rightNeeded = paddingRight + maxOf(utilityWidth + comboWidth, size * columns) + gap
        // A camera inset can be on either side. Shift the picture before reducing its size.
        leftSpace = maxOf(leftNeeded, minOf(edge, edge * 2 - rightNeeded))
        rightSpace = maxOf(rightNeeded, edge * 2 - leftSpace)
        // Offer the full-size view only if the side controls would reduce the picture.
        val room = width - leftSpace - rightSpace
        val canFit = room >= minPicture
        adjustable = canFit && leftSpace + rightSpace > edge * 2
        val overlay = !canFit || (adjustable && expanded)
        setOverlayContrast(overlay)
        leftRail = if (overlay) 0 else leftSpace
        rightRail = if (overlay) 0 else rightSpace
        fun exact(size: Int) = MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY)
        direction.measure(exact(diameter), exact(diameter))
        for (button in actions) button.measure(exact(size), exact(size))
        coin.measure(exact(utilityWidth), exact(dp(48)))
        start.measure(exact(utilityWidth), exact(dp(48)))
        combo?.measure(exact(comboWidth), exact(dp(48)))
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        if (changed) releaseTouch()
        fun place(view: View, centerX: Int, centerY: Int) {
            val x = centerX - view.measuredWidth / 2
            val y = centerY - view.measuredHeight / 2
            if (view.left != x || view.top != y || view.width != view.measuredWidth ||
                view.height != view.measuredHeight) arrangeActions = true
            view.layout(x, y, x + view.measuredWidth, y + view.measuredHeight)
        }
        // Center each hand over its own margin. Clamp reach on tablets and pillarboxed screens.
        val stickRadius = direction.measuredWidth / 2
        val leftCenter = paddingLeft + minOf((leftSpace - paddingLeft) / 2, dp(110))
        val count = actions.size
        val size = actions.firstOrNull()?.measuredWidth ?: 0
        val rightCenter = width - paddingRight - minOf((rightSpace - paddingRight - dp(6) + 1) / 2, dp(110))
        val h = height - paddingTop - paddingBottom
        val half = maxOf(stickRadius, if (count > columns) size + size / 8 else size / 2 + size / 8)
        // The game controls stay fixed when the toolbar folds.
        val lowest = h - half - 1
        val highest = minOf(lowest, header + coin.measuredHeight + dp(8) + half)
        val resting = (h * 0.69f).coerceIn(highest.toFloat(), lowest.toFloat())
        val position = touchLayout.position
        val centerY = paddingTop + if (position <= 50)
            HomeMotion.lerp(highest.toFloat(), resting, position / 50f).roundToInt()
        else HomeMotion.lerp(resting, lowest.toFloat(), (position - 50) / 50f).roundToInt()
        place(direction, leftCenter, centerY)
        for ((i, button) in actions.withIndex()) {
            val row = i / columns
            val col = i % columns
            val rise = when (columns) {
                1 -> 0
                2 -> if (col == 0) size / 8 else -size / 8
                else -> if (col == 0) size / 8 else if (col == 1) -size / 8 else -size / 16
            }
            val offset = if (count > columns) row * size - size / 2 else 0
            place(button, rightCenter - columns * size / 2 + col * size + size / 2, centerY + offset + rise)
        }
        val controlsY = maxOf(paddingTop + header + coin.measuredHeight / 2,
            centerY - half - coin.measuredHeight / 2 - dp(12))
        place(coin, leftCenter, controlsY)
        val extraWidth = combo?.measuredWidth ?: 0
        val rowLeft = rightCenter - (start.measuredWidth + extraWidth) / 2
        combo?.let { place(it, rowLeft + extraWidth / 2, controlsY) }
        place(start, rowLeft + extraWidth + start.measuredWidth / 2, controlsY)
        if (changed || arrangeActions) {
            actionTouch.arrange(width, height, actions, combo, chord)
            arrangeActions = false
        }
    }
}
