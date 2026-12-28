package com.langame.lunet

import android.content.Context
import android.view.MotionEvent
import android.widget.ImageButton

internal class SessionInputChrome(
    context: Context,
    onTogglePad: () -> Unit,
    onToggleMode: () -> Unit,
    onKeyboard: () -> Unit,
    onHome: () -> Unit,
    onEnd: () -> Unit,
    private val onMenu: () -> Unit,
    private val onInput: () -> Unit,
    private val onHud: () -> Unit,
    onToggleHud: () -> Unit,
    private val onQuickSwitch: () -> Unit,
    onBackspace: (() -> Unit)? = null,
) : GameChrome(context, SessionMenuText.home, onHome, SessionMenuText.menuTitle,
    GameMenuAction(R.drawable.ic_arcade_exit, SessionMenuText.end, SessionMenuText.endDescription, onEnd),
    onKeyboard, onBackspace) {
    private val modeButton: ImageButton
    private val padButton: ImageButton
    private var ownsGesture = false

    init {
        followWindowInsets()
        tool(R.drawable.ic_keyboard, SessionMenuText.keyboard, onKeyboard)
        modeButton = tool(R.drawable.ic_touch, uiText(R.string.session_use_touchpad), onToggleMode)
        padButton = tool(R.drawable.ic_input_pad, uiText(R.string.session_show_pad), onTogglePad)
        performanceTool(onToggleHud, onHud)
        setToolbarVisible(false)
    }

    fun setGame(name: String, platform: String) = identify(name, platform, true)

    override fun menuItems() = listOf(
        GameMenuAction(R.drawable.ic_gamepad, SessionMenuText.menuTitle, uiText(R.string.session_menu_hint), onMenu),
        GameMenuAction(R.drawable.ic_touch, SessionMenuText.input, SessionMenuText.inputDescription, onInput),
        GameMenuAction(R.drawable.ic_performance, SessionMenuText.hud, uiText(R.string.session_show_performance), onHud),
        GameMenuAction(R.drawable.ic_display, SessionMenuText.quickSwitch, HomeUiText.quickSwitchMenuDescription, onQuickSwitch),
    )

    /** Keep the keyboard controls in the gutter while typing. */
    fun setKeyboardShown(shown: Boolean) {
        setToolbarVisible(false)
        keyboardHandle(shown)
    }

    fun setPadShown(shown: Boolean) {
        if (padButton.isSelected == shown) return
        padButton.isSelected = shown
        padButton.label(if (shown) uiText(R.string.session_hide_pad) else uiText(R.string.session_show_pad))
    }

    fun setRelative(relative: Boolean) {
        modeButton.isSelected = relative
        modeButton.setImageResource(if (relative) R.drawable.ic_input_mouse else R.drawable.ic_touch)
        modeButton.label(if (relative) uiText(R.string.session_use_direct) else uiText(R.string.session_use_touchpad))
    }

    private val location = IntArray(2)

    /** Never take over a finger already dragging the guest pointer or a stick. */
    fun consumeTouch(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) ownsGesture = hitsToolbar(event.rawX, event.rawY)
        if (!ownsGesture) return false
        getLocationOnScreen(location)
        val copy = MotionEvent.obtain(event)
        try {
            copy.setLocation(event.rawX - location[0], event.rawY - location[1])
            dispatchTouchEvent(copy)
        } finally {
            copy.recycle()
            if (event.actionMasked == MotionEvent.ACTION_CANCEL || event.actionMasked == MotionEvent.ACTION_UP) {
                ownsGesture = false
            }
        }
        return true
    }
}
