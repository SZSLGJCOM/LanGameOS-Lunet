package com.langame.lunet

import android.content.Context
import android.view.KeyEvent
import android.widget.Button
import android.widget.LinearLayout

/** Explicit remote keyboard; host keyboard layout/IME determines the produced characters. */
internal class RemoteKeyboardControls(context: Context, private val send: (RemoteKey, Boolean, Int) -> Unit) : LinearLayout(context) {
    private var modifiers = 0
    private val modifierButtons = mutableListOf<Pair<Button, RemoteKey>>()
    private val physicalKeys = mutableMapOf<Int, MutableSet<RemoteKey>>()

    init {
        orientation = VERTICAL
        contentDescription = uiText(R.string.stream_host_keyboard)
        row(listOf("Esc" to KeyEvent.KEYCODE_ESCAPE, "Tab" to KeyEvent.KEYCODE_TAB,
            "Ctrl" to KeyEvent.KEYCODE_CTRL_LEFT, "Alt" to KeyEvent.KEYCODE_ALT_LEFT,
            "Shift" to KeyEvent.KEYCODE_SHIFT_LEFT, "Win" to KeyEvent.KEYCODE_META_LEFT,
            uiText(R.string.stream_backspace) to KeyEvent.KEYCODE_DEL))
        for (letters in listOf("1234567890", "QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM")) {
            row(letters.map { label -> label.toString() to if (label.isDigit())
                KeyEvent.KEYCODE_0 + (label - '0') else KeyEvent.KEYCODE_A + (label - 'A') })
        }
        row(listOf(uiText(R.string.controls_space) to KeyEvent.KEYCODE_SPACE, "←" to KeyEvent.KEYCODE_DPAD_LEFT,
            "↑" to KeyEvent.KEYCODE_DPAD_UP, "↓" to KeyEvent.KEYCODE_DPAD_DOWN,
            "→" to KeyEvent.KEYCODE_DPAD_RIGHT, "Enter" to KeyEvent.KEYCODE_ENTER))
    }

    fun reset() {
        modifiers = 0
        physicalKeys.clear()
        modifierButtons.forEach { (button, _) -> button.isActivated = false; button.isSelected = false }
    }

    fun dispatch(event: KeyEvent): Boolean {
        if (event.action != KeyEvent.ACTION_DOWN && event.action != KeyEvent.ACTION_UP) return false
        val key = remoteKey(event.keyCode) ?: return false
        val pressed = event.action == KeyEvent.ACTION_DOWN
        if (pressed) physicalKeys.getOrPut(event.deviceId) { mutableSetOf() }.add(key)
        else if (physicalKeys[event.deviceId]?.remove(key) != true) return true
        // Keep key repeats, but release only when no other keyboard or latched panel key owns it.
        if (pressed || !held(key)) send(key, pressed, remoteModifiers(event) or combinedModifiers())
        return true
    }

    fun releaseDevice(deviceId: Int) {
        val keys = physicalKeys.remove(deviceId) ?: return
        for (key in keys) if (!held(key)) send(key, false, combinedModifiers())
    }

    private fun heldPhysically(key: RemoteKey) = physicalKeys.values.any { key in it }

    private fun held(key: RemoteKey) = heldPhysically(key) ||
        (modifiers and key.modifier != 0 && modifierButtons.any { it.second == key })

    private fun combinedModifiers(): Int = physicalKeys.values.fold(modifiers) { bits, keys ->
        keys.fold(bits) { current, key -> current or key.modifier }
    }

    private fun row(keys: List<Pair<String, Int>>) {
        val row = LinearLayout(context).apply { orientation = HORIZONTAL; isBaselineAligned = false }
        for ((label, code) in keys) {
            val key = requireNotNull(remoteKey(code))
            val button = Button(context).apply {
                LunetStyle.key(this)
                text = label; textSize = 12f
                if (code == KeyEvent.KEYCODE_DEL) {
                    setAutoSizeTextTypeUniformWithConfiguration(9, 12, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
                }
                LunetStyle.pressFeedback(this, HomeMotion.BUTTON_PRESS_SCALE)
                contentDescription = uiText(R.string.stream_host_key, label)
                setOnClickListener {
                    if (key.modifier != 0) {
                        val pressed = modifiers and key.modifier == 0
                        modifiers = if (pressed) modifiers or key.modifier else modifiers and key.modifier.inv()
                        if (!heldPhysically(key)) send(key, pressed, combinedModifiers())
                        isActivated = pressed; isSelected = pressed
                    } else {
                        send(key, true, combinedModifiers())
                        if (!heldPhysically(key)) send(key, false, combinedModifiers())
                    }
                }
            }
            if (key.modifier != 0) modifierButtons.add(button to key)
            row.addView(button, LayoutParams(0, dp(LunetStyle.TOOL_DP), 1f).apply { setMargins(dp(2), dp(2), dp(2), dp(2)) })
        }
        addView(row, LayoutParams(-1, -2))
    }
}
