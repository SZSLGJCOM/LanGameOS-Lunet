package com.langame.lunet

import android.app.Activity
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.os.Build
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as RowParams
import android.widget.TextView

internal class HomeHeader(
    activity: Activity,
    settings: () -> Unit,
    openLibrary: () -> Unit,
    onTabFocus: () -> Unit,
    onTab: (SystemTab) -> Unit,
) : LinearLayout(activity) {
    private val brand = LanGameBrand(activity)
    private val tabRow = TabIndicatorRow(activity)
    private val settingsButton = LunetStyle.icon(activity, R.drawable.ic_settings, HomeUiText.settings, settings).apply {
        tag = "open-settings"
    }
    private var updateWatch: AutoCloseable? = null
    var updateNotice: String? = null
        private set
    val libraryButton = LunetStyle.icon(activity, R.drawable.ic_library, HomeUiText.gameLibrary, openLibrary).apply {
        tag = "open-library"
    }
    private val tabButtons = linkedMapOf<SystemTab, TextView>()
    private val controller = ImageView(activity).apply {
        setImageResource(R.drawable.ic_input_pad)
        setColorFilter(LunetStyle.secondary)
        contentDescription = HomeUiText.gamepadConnected
        tooltipText = contentDescription
        visibility = GONE
    }
    private val clock = LunetStyle.text(activity, "", 14f, LunetStyle.secondary).apply {
        fontFeatureSettings = "tnum"
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }
    private val clockTick = object : Runnable {
        override fun run() {
            val now = System.currentTimeMillis()
            clock.text = android.text.format.DateFormat.format("HH:mm", now)
            clock.postDelayed(this, 60_000L - now % 60_000L)
        }
    }

    init {
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
        addView(brand, RowParams(-2, -2))
        tabRow.gravity = Gravity.CENTER
        for (item in SystemTab.entries) {
            val button = LunetStyle.text(activity, item.label, 16f, LunetStyle.secondary).apply {
                typeface = Typeface.create(Typeface.DEFAULT, 540, false)
                tag = "tab-${item.name.lowercase()}"
                gravity = Gravity.CENTER
                isClickable = true
                isFocusable = true
                maxLines = 1
                setPadding(dp(4), 0, dp(4), 0)
                setAutoSizeTextTypeUniformWithConfiguration(11, 17, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
                background = LunetStyle.interactive(activity, Color.TRANSPARENT, 12, borderColor = Color.TRANSPARENT)
                LunetStyle.pressFeedback(this, HomeMotion.BUTTON_PRESS_SCALE)
                setOnFocusChangeListener { _, focused -> if (focused) onTabFocus() }
                setOnClickListener { onTab(item) }
            }
            tabButtons[item] = button
            tabRow.addView(button, RowParams(dp(74), dp(48)))
        }
        addView(tabRow.scrollable(), RowParams(0, -1, 1f).apply { marginStart = dp(8); marginEnd = dp(8) })
        addView(controller, RowParams(dp(20), dp(20)).apply { marginEnd = dp(8) })
        addView(clock, RowParams(-2, -2).apply { marginEnd = dp(8) })
        addView(libraryButton, RowParams(dp(48), dp(48)))
        addView(settingsButton, RowParams(dp(48), dp(48)))
    }

    fun button(tab: SystemTab): View = tabButtons.getValue(tab)

    fun focusedTab(): SystemTab? = tabButtons.entries.firstOrNull { it.value.isFocused }?.key

    fun showController(connected: Boolean) {
        controller.visibility = if (connected) VISIBLE else GONE
    }

    fun showUpdateNotice(notice: String?) {
        if (updateNotice == notice) return
        updateNotice = notice
        val label = if (notice == null) HomeUiText.settings else "${HomeUiText.settings} · $notice"
        settingsButton.tooltipText = label
        if (Build.VERSION.SDK_INT >= 30) settingsButton.stateDescription = notice
        else settingsButton.contentDescription = label
        settingsButton.foreground = if (notice == null) null else {
            val dot = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(LunetStyle.success)
                setStroke(dp(1), LunetStyle.background)
            }
            LayerDrawable(arrayOf(dot)).apply {
                setLayerSize(0, dp(10), dp(10))
                setLayerGravity(0, Gravity.TOP or Gravity.END)
                setLayerInsetRelative(0, 0, dp(6), dp(6), 0)
            }
        }
    }

    fun select(tab: SystemTab, installing: Boolean) {
        val linux = tabButtons.getValue(SystemTab.Linux)
        val label = if (installing) SystemTab.Linux.label + " ·" else SystemTab.Linux.label
        if (linux.text != label) linux.text = label
        tabButtons.forEach { (key, view) ->
            val selected = key == tab
            if (view.isSelected == selected) return@forEach
            view.isSelected = selected
            view.typeface = Typeface.create(Typeface.DEFAULT, if (selected) 700 else 540, false)
            view.setTextColor(if (selected) LunetStyle.accentStrong else LunetStyle.secondary)
        }
        tabRow.select(tabButtons.getValue(tab), animate = tabRow.isLaidOut)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val width = MeasureSpec.getSize(widthMeasureSpec)
        // Protect the six tabs and both actions before expanding the brand.
        val controls = dp(48) * (tabRow.childCount + 2) + dp(8) * 2
        val pad = if (controller.visibility == VISIBLE) dp(20) + dp(8) else 0
        clock.visibility = if (width >= dp(680)) VISIBLE else GONE
        val time = if (clock.visibility == VISIBLE) {
            clock.measure(MeasureSpec.UNSPECIFIED, MeasureSpec.UNSPECIFIED)
            clock.measuredWidth + dp(8)
        } else 0
        brand.fitIn(width - controls - pad - time)
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        clock.post(clockTick)
        updateWatch = LunetUpdates.observeNotice(context, ::showUpdateNotice)
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        // Applying a catalog changes the installed file without changing the signed release.
        if (hasWindowFocus && updateNotice != null) LunetUpdates.restoreNotice(context, ::showUpdateNotice)
    }

    override fun onDetachedFromWindow() {
        updateWatch?.close()
        updateWatch = null
        clock.removeCallbacks(clockTick)
        super.onDetachedFromWindow()
    }
}
