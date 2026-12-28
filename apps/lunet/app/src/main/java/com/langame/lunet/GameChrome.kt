package com.langame.lunet

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Insets
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.PopupWindow
import android.widget.ScrollView

internal class GameMenuAction(val icon: Int, val label: String, val description: String, val run: () -> Unit)

/** Seven 48dp controls, the back button and enough room to recognise a truncated title. */
internal fun View.stackedGameToolbar(usableWidth: Int) = usableWidth < dp(496)

/** Above the game surface. Hidden controls never reserve touch targets. */
internal abstract class GameChrome(
    context: Context,
    backLabel: String,
    back: () -> Unit,
    menuLabel: String,
    private val exit: GameMenuAction,
    onKeyboard: (() -> Unit)? = null,
    onBackspace: (() -> Unit)? = null,
) : FrameLayout(context) {
    private val scrim = View(context).apply {
        background = GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
            intArrayOf(0xe0080808.toInt(), 0xa8080808.toInt(), Color.TRANSPARENT))
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }
    private val bar = object : LinearLayout(context) {
        // Ignore game input elsewhere on the screen. Never hide mid-press or mid-scroll.
        override fun dispatchTouchEvent(event: MotionEvent): Boolean {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    touchingToolbar = true
                    removeIdleTimer()
                }
                MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_UP -> {
                    touchingToolbar = false
                    resetIdleTimer()
                }
            }
            return super.dispatchTouchEvent(event)
        }

        override fun dispatchKeyEvent(event: KeyEvent): Boolean {
            resetIdleTimer()
            return super.dispatchKeyEvent(event)
        }
    }.apply {
        // Never send a press on the title or between the controls through to the game.
        isClickable = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        gravity = Gravity.CENTER_VERTICAL
    }
    private val identity = LinearLayout(context).apply { gravity = Gravity.CENTER_VERTICAL }
    private val title = LunetStyle.text(context, "", 16f).apply {
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        setSingleLine()
        ellipsize = TextUtils.TruncateAt.END
        compoundDrawablePadding = dp(8)
    }
    private val subtitle = LunetStyle.text(context, "", 12f, LunetStyle.secondary).apply {
        visibility = GONE
        setSingleLine()
        ellipsize = TextUtils.TruncateAt.END
    }
    private val live = GradientDrawable().apply {
        shape = GradientDrawable.OVAL
        setColor(LunetStyle.success)
        setBounds(0, 0, dp(7), dp(7))
    }
    private val actions = LinearLayout(context).apply {
        background = LunetStyle.toolbar(context)
        gravity = Gravity.CENTER_VERTICAL
    }
    private val rail = HorizontalScrollView(context).apply {
        isHorizontalScrollBarEnabled = false
        overScrollMode = OVER_SCROLL_NEVER
        addView(actions, LayoutParams(-2, -1))
    }
    private val more = LunetStyle.toolbarIcon(context, R.drawable.ic_more, menuLabel) { showMenu() }
    private val exitButton = LunetStyle.toolbarIcon(context, exit.icon, exit.label, exit.run).apply {
        imageTintList = ColorStateList.valueOf(LunetStyle.danger)
    }
    private val divider = View(context).apply { setBackgroundColor(LunetStyle.glassBorder) }
    private val collapse = LunetStyle.toolbarIcon(context, R.drawable.ic_input_collapse, uiText(R.string.session_collapse)) {
        setToolbarVisible(false)
    }
    private val dismissKeyboard = onKeyboard?.let {
        LunetStyle.icon(context, R.drawable.ic_keyboard, uiText(R.string.session_hide_keyboard), it).apply {
            isSelected = true
            visibility = GONE
        }
    }
    private val backspace = onBackspace?.let {
        LunetStyle.icon(context, R.drawable.ic_input_backspace, uiText(R.string.session_backspace), it).apply {
            visibility = GONE
        }
    }
    private var performanceButton: ImageButton? = null
    private var menu: PopupWindow? = null
    val toolbarVisible get() = bar.visibility == VISIBLE
    private val touchLocation = IntArray(2)
    private var touchingToolbar = false
    private val hideAfterIdle = Runnable { setToolbarVisible(false) }
    protected var autoHideEnabled = true
        set(value) {
            if (field == value) return
            field = value
            resetIdleTimer()
        }
    private fun stacked(spec: Int) = stackedGameToolbar(MeasureSpec.getSize(spec) - paddingLeft - paddingRight)
    protected fun headerSpace(spec: Int) = dp(if (stacked(spec)) 108 else 52)
    val toolbarBottom get() = if (toolbarVisible) bar.bottom else 0
    var onToolbarLayout: (() -> Unit)? = null

    init {
        clipToPadding = false
        identity.addView(LunetStyle.icon(context, R.drawable.ic_back, backLabel, back), buttonSize())
        identity.addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(title, LinearLayout.LayoutParams(-1, -2))
            addView(subtitle, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(4) })
        }, LinearLayout.LayoutParams(0, -2, 1f).apply { marginStart = dp(10) })
        actions.addView(more, buttonSize())
        actions.addView(exitButton, buttonSize())
        actions.addView(divider, LinearLayout.LayoutParams(dp(1), dp(20)))
        actions.addView(collapse, buttonSize())
        bar.addView(identity)
        bar.addView(rail)
        addView(scrim, LayoutParams(-1, dp(112), Gravity.TOP))
        addView(bar, LayoutParams(-1, -2, Gravity.TOP))
        backspace?.let {
            addView(it, LayoutParams(dp(48), dp(48), Gravity.TOP or Gravity.END).apply { marginEnd = dp(52) })
        }
        dismissKeyboard?.let { addView(it, LayoutParams(dp(48), dp(48), Gravity.TOP or Gravity.END)) }
    }

    private fun buttonSize() = LinearLayout.LayoutParams(dp(LunetStyle.TOOL_DP), dp(LunetStyle.TOOL_DP))

    protected fun tool(icon: Int, label: String, click: () -> Unit): ImageButton =
        LunetStyle.toolbarIcon(context, icon, label, click).also {
            actions.addView(it, actions.indexOfChild(exitButton), buttonSize())
        }

    protected fun ImageButton.label(value: String) {
        contentDescription = value
        tooltipText = value
    }

    protected fun keyboardHandle(shown: Boolean) {
        dismissKeyboard?.visibility = if (shown) VISIBLE else GONE
        backspace?.visibility = if (shown) VISIBLE else GONE
    }

    protected fun performanceTool(toggle: () -> Unit, settings: () -> Unit) {
        performanceButton = tool(R.drawable.ic_performance, HomeUiText.hudMenu, toggle).apply {
            setOnLongClickListener { settings(); true }
        }
        setHudMode(HudMode.DEFAULT)
    }

    fun setHudMode(mode: HudMode) {
        performanceButton?.apply {
            isSelected = mode != HudMode.Off
            val action = if (isSelected) uiText(R.string.session_hide_hud) else uiText(R.string.session_show_hud)
            label(uiText(R.string.session_hud_hint, action))
        }
    }

    protected fun identify(name: String, status: String, active: Boolean) {
        if (title.text != name) title.text = name
        if (subtitle.text != status) {
            subtitle.text = status
            subtitle.visibility = if (status.isEmpty()) GONE else VISIBLE
        }
        val dot = live.takeIf { active }
        if (title.compoundDrawablesRelative[0] !== dot) title.setCompoundDrawablesRelative(dot, null, null, null)
    }

    fun safeInsets(left: Int, top: Int, right: Int, bottom: Int) {
        setPadding(left + dp(16), top + dp(12), right + dp(16), bottom + dp(12))
    }

    protected fun followWindowInsets() {
        safeInsets(0, 0, 0, 0)
        setOnApplyWindowInsetsListener { _, insets ->
            val controls = insets.gamepadInsets()
            val safe = Insets.max(insets.contentInsets(), controls)
            safeInsets(safe.left, safe.top, safe.right, controls.bottom)
            insets
        }
    }

    /** Activity-level input routing must leave the header to Android, including gaps between buttons. */
    fun hitsToolbar(rawX: Float, rawY: Float): Boolean {
        if (visibility != VISIBLE) return false
        if (toolbarVisible) return hitsControl(bar, rawX, rawY)
        return hitsControl(dismissKeyboard, rawX, rawY) || hitsControl(backspace, rawX, rawY)
    }

    private fun hitsControl(target: View?, rawX: Float, rawY: Float): Boolean {
        if (target == null || target.visibility != VISIBLE) return false
        target.getLocationOnScreen(touchLocation)
        return rawX >= touchLocation[0] && rawX < touchLocation[0] + target.width &&
            rawY >= touchLocation[1] && rawY < touchLocation[1] + target.height
    }

    fun toggleToolbar() = setToolbarVisible(!toolbarVisible)

    fun setToolbarVisible(show: Boolean) {
        bar.visibility = if (show) VISIBLE else GONE
        scrim.visibility = bar.visibility
        if (!show) {
            touchingToolbar = false
            dismissMenu()
        }
        resetIdleTimer()
    }

    private fun removeIdleTimer() {
        removeCallbacks(hideAfterIdle)
    }

    private fun resetIdleTimer() {
        removeIdleTimer()
        if (autoHideEnabled && toolbarVisible && !touchingToolbar && menu == null &&
            isShown && hasWindowFocus()) {
            postDelayed(hideAfterIdle, IDLE_MS)
        }
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (!hasWindowFocus) touchingToolbar = false
        resetIdleTimer()
    }

    override fun onVisibilityAggregated(isVisible: Boolean) {
        super.onVisibilityAggregated(isVisible)
        if (isVisible) resetIdleTimer() else removeIdleTimer()
    }

    fun dismissMenu() {
        menu?.dismiss()
        menu = null
    }

    override fun onDetachedFromWindow() {
        touchingToolbar = false
        dismissMenu()
        removeIdleTimer()
        super.onDetachedFromWindow()
    }

    protected abstract fun menuItems(): List<GameMenuAction>

    private fun showMenu() {
        dismissMenu()
        val list = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(8), dp(8), dp(8), dp(8))
        }
        val hide = GameMenuAction(R.drawable.ic_input_collapse, uiText(R.string.session_hide_toolbar), uiText(R.string.session_restore_toolbar)) {
            setToolbarVisible(false)
        }
        for (item in menuItems()) {
            val row = menuRow(item)
            row.isFocusedByDefault = list.childCount == 0
            list.addView(row, LinearLayout.LayoutParams(-1, -2))
        }
        list.addView(View(context).apply { setBackgroundColor(LunetStyle.glassBorder) },
            LinearLayout.LayoutParams(-1, dp(1)).apply { setMargins(dp(12), dp(4), dp(12), dp(4)) })
        val footer = LinearLayout(context).apply {
            isBaselineAligned = false
            for (item in listOf(hide, exit)) addView(menuRow(item, centered = true), LinearLayout.LayoutParams(0, -2, 1f))
        }
        list.addView(footer, LinearLayout.LayoutParams(-1, -2))
        val scroll = object : ScrollView(context) {
            override fun dispatchKeyEvent(event: KeyEvent): Boolean {
                if (GamepadUi.isBack(event)) {
                    dismissMenu()
                    return true
                }
                return GamepadUi.dispatchConfirm(this, event) || super.dispatchKeyEvent(event)
            }
        }.apply {
            isVerticalScrollBarEnabled = false
            addView(list)
        }
        val availableWidth = (width - paddingLeft - paddingRight).coerceAtLeast(1)
        val menuWidth = minOf(dp(288), availableWidth)
        val menuHeight = (height - paddingBottom - bar.bottom - dp(8)).coerceAtLeast(dp(48))
        list.measure(MeasureSpec.makeMeasureSpec(menuWidth, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED))
        menu = PopupWindow(scroll, menuWidth, minOf(list.measuredHeight, menuHeight), true).apply {
            setBackgroundDrawable(LunetStyle.shape(context, 0xf3121212.toInt(), 20, LunetStyle.glassBorder))
            elevation = dp(12).toFloat()
            isOutsideTouchable = true
            more.isSelected = true
            removeIdleTimer()
            setOnDismissListener {
                more.isSelected = false
                menu = null
                resetIdleTimer()
            }
            showAsDropDown(rail, 0, dp(8), Gravity.END)
        }
    }

    private fun menuRow(item: GameMenuAction, centered: Boolean = false): View {
        val ink = if (item === exit) LunetStyle.danger else LunetStyle.foreground
        return LinearLayout(context).apply {
            gravity = if (centered) Gravity.CENTER else Gravity.CENTER_VERTICAL
            background = LunetStyle.interactive(context, Color.TRANSPARENT, 12, borderColor = Color.TRANSPARENT)
            minimumHeight = dp(LunetStyle.TOOL_DP)
            val edge = dp(if (centered) 6 else 12)
            setPadding(edge, dp(6), edge, dp(6))
            isFocusable = true
            contentDescription = item.label
            tooltipText = item.description
            LunetStyle.pressFeedback(this)
            setOnClickListener { dismissMenu(); item.run() }
            val size = dp(20)
            addView(ImageView(context).apply {
                setImageResource(item.icon)
                setColorFilter(ink)
                importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
            }, LinearLayout.LayoutParams(size, size))
            addView(LunetStyle.text(context, item.label, 14f, ink).apply {
                importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
            }, LinearLayout.LayoutParams(-2, -2).apply { marginStart = dp(if (centered) 6 else 12) })
        }
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val width = MeasureSpec.getSize(widthMeasureSpec)
        val stacked = stacked(widthMeasureSpec)
        // At 320dp the second row has room for six full touch targets. Keep collapse reachable.
        val narrow = width - paddingLeft - paddingRight < 7 * dp(LunetStyle.TOOL_DP) + dp(1)
        val destination = if (narrow) identity else actions
        if (collapse.parent !== destination) {
            (collapse.parent as LinearLayout).removeView(collapse)
            divider.visibility = if (narrow) GONE else VISIBLE
            collapse.background = LunetStyle.iconSurface(context, embedded = !narrow)
            destination.addView(collapse, buttonSize())
        }
        val shade = scrim.layoutParams as LayoutParams
        shade.width = width
        shade.height = dp(if (stacked) 168 else 112) + paddingTop
        shade.leftMargin = -paddingLeft
        shade.rightMargin = -paddingRight
        shade.topMargin = -paddingTop
        bar.orientation = if (stacked) LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
        (identity.layoutParams as LinearLayout.LayoutParams).apply {
            this.width = if (stacked) -1 else 0
            height = dp(48)
            weight = if (stacked) 0f else 1f
        }
        (rail.layoutParams as LinearLayout.LayoutParams).apply {
            this.width = -2
            height = dp(LunetStyle.TOOL_DP)
            gravity = Gravity.END or Gravity.CENTER_VERTICAL
            marginStart = if (stacked) 0 else dp(8)
            topMargin = if (stacked) dp(8) else 0
        }
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        onToolbarLayout?.invoke()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (oldw != 0 && oldh != 0) dismissMenu()
    }

    companion object {
        const val IDLE_MS = 4_000L
    }
}
