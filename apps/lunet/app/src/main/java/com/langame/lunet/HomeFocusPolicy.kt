package com.langame.lunet

import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup

/**
 * Decides when the product home should show a gamepad focus ring.
 * Pure touch must not request focus just to paint a highlight.
 * Pages open on their primary action unless the user is navigating the tab row.
 */
internal class HomeFocusPolicy {
    var gamepadConnected: Boolean = false
        private set
    var receivedGamepadEvent: Boolean = false
        private set

    private var touchActive = false
    val navigationActive: Boolean get() = !touchActive && (gamepadConnected || receivedGamepadEvent)

    fun onTouch() {
        touchActive = true
        receivedGamepadEvent = false
    }

    fun setGamepadConnected(connected: Boolean): Boolean {
        val changed = gamepadConnected != connected
        gamepadConnected = connected
        if (changed && connected) touchActive = false
        return changed
    }

    fun onKey(event: KeyEvent): Boolean {
        if (!isNavigationKey(event)) return false
        if (receivedGamepadEvent) return false
        val activate = !navigationActive
        touchActive = false
        receivedGamepadEvent = true
        return activate
    }

    fun applyTo(root: View, defaultFocus: View?) {
        LunetStyle.gamepadNavigation = navigationActive
        walk(root) { view ->
            if (view.isClickable) {
                view.isFocusable = true
                view.isFocusableInTouchMode = navigationActive
            }
        }
        if (navigationActive) {
            val target = defaultFocus?.takeIf { it.isShown && it.isEnabled }
            target?.let { it.post { if (navigationActive && it.isShown && it.isEnabled) it.requestFocus() } }
        } else {
            // A hardware keyboard may keep Android out of touch mode. Park focus off the tabs.
            if (!root.isFocused) root.requestFocus()
        }
    }

    companion object {
        fun isNavigationKey(event: KeyEvent): Boolean {
            if (event.action != KeyEvent.ACTION_DOWN && event.action != KeyEvent.ACTION_UP) return false
            return when (event.keyCode) {
                KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN,
                KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT,
                KeyEvent.KEYCODE_DPAD_CENTER,
                KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_BUTTON_B,
                KeyEvent.KEYCODE_BUTTON_X, KeyEvent.KEYCODE_BUTTON_Y,
                KeyEvent.KEYCODE_BUTTON_L1, KeyEvent.KEYCODE_BUTTON_R1,
                KeyEvent.KEYCODE_BUTTON_THUMBL, KeyEvent.KEYCODE_BUTTON_THUMBR,
                KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_BUTTON_SELECT,
                KeyEvent.KEYCODE_BUTTON_MODE, KeyEvent.KEYCODE_MENU -> true
                else -> false
            }
        }

        inline fun <T : Any> pickDefaultFocus(
            carousel: T?,
            primary: T?,
            fallback: T?,
            available: (T) -> Boolean,
        ): T? = carousel?.takeIf(available) ?: primary?.takeIf(available) ?: fallback?.takeIf(available)

        fun connectedGamepadPresent(): Boolean = GamepadUi.connectedGamepadPresent()

        private fun walk(view: View, body: (View) -> Unit) {
            body(view)
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i), body)
            }
        }
    }
}
