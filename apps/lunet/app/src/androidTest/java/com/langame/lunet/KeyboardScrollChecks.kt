package com.langame.lunet

import android.app.Dialog
import android.app.Instrumentation
import android.graphics.Rect
import android.view.Gravity
import android.view.KeyEvent
import android.widget.Button
import android.widget.FrameLayout

/** Real attached controls with a local event ledger, independent of host/session failures. */
internal fun verifyKeyboardScrolling(instrumentation: Instrumentation) {
    val activity = launchProbeActivity(instrumentation)
    val events = mutableListOf<Triple<RemoteKey, Boolean, Int>>()
    var releases = 0
    lateinit var dialog: Dialog
    lateinit var controls: TouchpadControls
    var closingDialog: Dialog? = null
    var closingControls: TouchpadControls? = null
    try {
        instrumentation.onMainChecked("Attach local keyboard fixture") {
            val stage = FrameLayout(activity)
            val surface = StreamViewport(activity)
            stage.addView(surface, FrameLayout.LayoutParams(-1, -1))
            controls = TouchpadControls(activity, surface, object : PointerActions {
                override fun move(x: Int, y: Int) = Unit
                override fun scroll(x: Int, y: Int) = Unit
                override fun button(right: Boolean, pressed: Boolean) = Unit
                override fun click(right: Boolean) = Unit
                override fun releaseAll() { releases++ }
                override fun key(key: RemoteKey, pressed: Boolean, modifiers: Int) { events.add(Triple(key, pressed, modifiers)) }
            })
            closingControls = controls
            stage.addView(controls, FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM))
            dialog = Dialog(activity).apply { setContentView(stage); show() }
            closingDialog = dialog
        }
        instrumentation.waitForIdleSync()
        fun toggleKeyboard(label: String, open: Boolean) {
            instrumentation.onMainChecked("Tap $label") {
                val button = descendants(controls).filterIsInstance<Button>().single { it.text == label }
                val visible = Rect()
                check(button.isEnabled && button.getGlobalVisibleRect(visible) &&
                    visible.width() == button.width && visible.height() == button.height)
                check(button.performClick() && controls.keyboardVisible == open && button.isSelected == open)
                check(button.currentTextColor == if (open) LunetStyle.onAccent else LunetStyle.foreground)
            }
            instrumentation.waitForIdleSync()
        }
        toggleKeyboard(uiText(R.string.controls_keyboard), true)
        for (heightDp in listOf(280, 420)) {
            instrumentation.onMainChecked("Resize keyboard fixture to $heightDp dp") {
                // Keep the whole dialog on the display. Only the keyboard content should scroll.
                val height = minOf(activity.dp(heightDp), activity.window.decorView.height)
                requireNotNull(dialog.window).setLayout(-1, height)
                events.clear()
            }
            instrumentation.waitForIdleSync()
            // Traverse between bottom and top rows, including the old failing Ctrl/A/Ctrl/Tab path.
            for (label in listOf("Enter", "Ctrl", "A", "Ctrl", "Tab", uiText(R.string.stream_backspace), "←", "Enter")) {
                lateinit var button: Button
                instrumentation.onMainChecked("Reveal local keyboard $label") {
                    check(controls.keyboardVisible && controls.isShown)
                    button = descendants(controls).filterIsInstance<Button>().single { it.text == label }
                    check(button.width > 0 && button.height > 0)
                    button.requestRectangleOnScreen(Rect(0, 0, button.width, button.height), true)
                }
                instrumentation.waitForIdleSync()
                instrumentation.onMainChecked("Activate local keyboard $label") {
                    val visible = Rect()
                    check(button.isShown && button.getGlobalVisibleRect(visible) &&
                        visible.height() == button.height && visible.width() == button.width) {
                        "$label is clipped in ${heightDp}dp fixture: $visible, key=${button.width}x${button.height}"
                    }
                    check(button.isEnabled && button.performClick())
                    check(controls.keyboardVisible && button in descendants(controls))
                    if (label == "Ctrl") {
                        check(button.isSelected == button.isActivated && button.alpha == 1f)
                        if (button.isSelected && heightDp == 420) controls.captureInputControls("input-keyboard")
                    }
                }
            }
            instrumentation.onMainChecked("Verify local keyboard event sequence") {
                fun key(code: Int) = requireNotNull(remoteKey(code))
                val expected = mutableListOf<Triple<RemoteKey, Boolean, Int>>()
                fun tap(code: Int, modifiers: Int = 0) {
                    expected.add(Triple(key(code), true, modifiers)); expected.add(Triple(key(code), false, modifiers))
                }
                tap(KeyEvent.KEYCODE_ENTER)
                expected.add(Triple(key(KeyEvent.KEYCODE_CTRL_LEFT), true, 1))
                tap(KeyEvent.KEYCODE_A, 1)
                expected.add(Triple(key(KeyEvent.KEYCODE_CTRL_LEFT), false, 0))
                for (code in listOf(KeyEvent.KEYCODE_TAB, KeyEvent.KEYCODE_DEL, KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_ENTER)) tap(code)
                check(events == expected) { "Scrolled keyboard changed key or modifier ownership: $events" }
            }
        }
        toggleKeyboard(uiText(R.string.controls_hide_keyboard), false)
        check(releases > 0)
    } finally {
        instrumentation.onMainChecked("Release local keyboard fixture") {
            closingControls?.detach()
            closingDialog?.dismiss()
            activity.finish()
        }
        check((activity as MainActivity).awaitPlaybackIdle(3_000))
    }
}
