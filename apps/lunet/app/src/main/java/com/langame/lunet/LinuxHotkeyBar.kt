package com.langame.lunet

import android.content.Context
import android.graphics.drawable.InsetDrawable
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.widget.HorizontalScrollView
import android.widget.LinearLayout

private class LinuxHotkeySpec(val label: String, vararg codes: Int) {
    val keys = codes.map { requireNotNull(remoteKey(it)) }
}

private val shortcuts = listOf(
    LinuxHotkeySpec("Esc", KeyEvent.KEYCODE_ESCAPE),
    LinuxHotkeySpec("Tab", KeyEvent.KEYCODE_TAB),
    LinuxHotkeySpec("Enter", KeyEvent.KEYCODE_ENTER),
    LinuxHotkeySpec("Space", KeyEvent.KEYCODE_SPACE),
    LinuxHotkeySpec("F5", KeyEvent.KEYCODE_F5),
    LinuxHotkeySpec("F9", KeyEvent.KEYCODE_F9),
    LinuxHotkeySpec("F11", KeyEvent.KEYCODE_F11),
    LinuxHotkeySpec("Alt+F4", KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_F4),
    LinuxHotkeySpec("Ctrl+C", KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_C),
    LinuxHotkeySpec("Ctrl+V", KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_V),
)

/**
 * Collapsible floating shortcut strip for local Linux/Wine sessions (Esc, Tab, Enter, Space,
 * F5, F9, F11, Alt+F4, Ctrl+C, Ctrl+V). Toggled from the 「切换输入」 menu.
 */
internal class LinuxHotkeyBar(
    context: Context,
    private val send: (RemoteKey, Boolean) -> Boolean,
    onClose: () -> Unit,
) : LinearLayout(context) {
    private val held = mutableListOf<RemoteKey>()
    private val release = Runnable { releaseKeys() }
    private val location = IntArray(2)
    private val keyFingers = PadTouchPointers()
    private val gameFingers = PadTouchPointers()
    private var splitting = false
    private val toBar: (MotionEvent) -> Boolean = { event ->
        getLocationOnScreen(location)
        val copy = MotionEvent.obtain(event)
        try {
            copy.setLocation(event.rawX - location[0], event.rawY - location[1])
            dispatchTouchEvent(copy)
        } finally { copy.recycle() }
    }

    init {
        orientation = HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
        background = LunetStyle.toolbar(context)
        setPaddingRelative(dp(6), 0, 0, 0)

        val row = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        for (spec in shortcuts) {
            row.addView(LunetStyle.button(context, spec.label) { tap(spec) }.apply {
                textSize = 13f
                contentDescription = uiText(R.string.controls_hotkey, spec.label)
                minimumWidth = dp(LunetStyle.TOOL_DP)
                background = InsetDrawable(
                    LunetStyle.controlSurface(context, radius = 18), dp(2), dp(6), dp(2), dp(6))
                setPadding(dp(12), 0, dp(12), 0)
            })
        }
        // Keep the close target in place even when the shortcut list needs to scroll.
        addView(HorizontalScrollView(context).apply {
            isHorizontalScrollBarEnabled = false
            addView(row)
        }, LayoutParams(-2, -2, 1f))
        addView(LunetStyle.toolbarIcon(context, R.drawable.ic_close, uiText(R.string.controls_hide_hotkeys), onClose),
            LayoutParams(dp(LunetStyle.TOOL_DP), dp(LunetStyle.TOOL_DP)))
    }

    /** Each finger stays with its initial target. A second thumb can tap a shortcut
     * without interrupting a stick or turning the tap into a mouse click. */
    fun routeTouch(event: MotionEvent, game: (MotionEvent) -> Boolean): Boolean {
        val action = event.actionMasked
        if (action == MotionEvent.ACTION_DOWN) {
            keyFingers.cancel(toBar)
            gameFingers.cancel(game)
            splitting = isShown
        }
        if (!splitting) return game(event)
        if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) {
            val index = event.actionIndex
            getLocationOnScreen(location)
            val x = event.getRawX(index) - location[0]
            val y = event.getRawY(index) - location[1]
            val onBar = isShown && x >= 0 && x < width && y >= 0 && y < height
            val fingers = if (onBar) keyFingers else gameFingers
            fingers.add(event.getPointerId(index), event.eventTime)
        }
        keyFingers.dispatch(event, toBar)
        gameFingers.dispatch(event, game)
        return true
    }

    // Wait for Android to confirm a click so scrolling past Alt+F4 never activates it.
    private fun tap(spec: LinuxHotkeySpec) {
        if (!isShown || !hasWindowFocus()) return
        releaseKeys()
        for (key in spec.keys) {
            if (!send(key, true)) {
                releaseKeys()
                return
            }
            held.add(key)
        }
        // A game polling once per frame can miss down and up drained in the same input batch.
        postDelayed(release, TAP_MS)
    }

    private fun releaseKeys() {
        removeCallbacks(release)
        for (key in held.asReversed()) send(key, false)
        held.clear()
    }

    fun cancelShortcuts() {
        keyFingers.cancel(toBar)
        releaseKeys()
    }

    override fun onVisibilityAggregated(isVisible: Boolean) {
        super.onVisibilityAggregated(isVisible)
        if (!isVisible) cancelShortcuts()
    }

    override fun onDetachedFromWindow() {
        cancelShortcuts()
        super.onDetachedFromWindow()
    }

    private companion object {
        const val TAP_MS = 80L
    }
}
