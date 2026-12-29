package com.langame.lunet

import android.view.KeyEvent

/** The Windows host expects Set 1 scan codes. */
internal data class RemoteKey(val scanCode: Int, val extended: Boolean = false, val modifier: Int = 0)

private val letters = intArrayOf(
    0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17,
    0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1f, 0x14,
    0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
).map { RemoteKey(it) }
private val numpad = intArrayOf(0x52, 0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47, 0x48, 0x49).map { RemoteKey(it) }

internal fun remoteKey(keyCode: Int): RemoteKey? {
    if (keyCode in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z) return letters[keyCode - KeyEvent.KEYCODE_A]
    if (keyCode in KeyEvent.KEYCODE_1..KeyEvent.KEYCODE_9) return RemoteKey(keyCode - KeyEvent.KEYCODE_1 + 2)
    if (keyCode in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F10) return RemoteKey(keyCode - KeyEvent.KEYCODE_F1 + 0x3b)
    return when (keyCode) {
        KeyEvent.KEYCODE_0 -> RemoteKey(0x0b)
        KeyEvent.KEYCODE_ESCAPE -> RemoteKey(0x01)
        KeyEvent.KEYCODE_TAB -> RemoteKey(0x0f)
        KeyEvent.KEYCODE_DEL -> RemoteKey(0x0e)
        KeyEvent.KEYCODE_ENTER -> RemoteKey(0x1c)
        KeyEvent.KEYCODE_SPACE -> RemoteKey(0x39)
        KeyEvent.KEYCODE_CTRL_LEFT -> RemoteKey(0x1d, modifier = 1)
        KeyEvent.KEYCODE_CTRL_RIGHT -> RemoteKey(0x1d, true, 1)
        KeyEvent.KEYCODE_ALT_LEFT -> RemoteKey(0x38, modifier = 2)
        KeyEvent.KEYCODE_ALT_RIGHT -> RemoteKey(0x38, true, 2)
        KeyEvent.KEYCODE_SHIFT_LEFT -> RemoteKey(0x2a, modifier = 4)
        KeyEvent.KEYCODE_SHIFT_RIGHT -> RemoteKey(0x36, modifier = 4)
        KeyEvent.KEYCODE_META_LEFT -> RemoteKey(0x5b, true, 8)
        KeyEvent.KEYCODE_META_RIGHT -> RemoteKey(0x5c, true, 8)
        KeyEvent.KEYCODE_DPAD_UP -> RemoteKey(0x48, true)
        KeyEvent.KEYCODE_DPAD_DOWN -> RemoteKey(0x50, true)
        KeyEvent.KEYCODE_DPAD_LEFT -> RemoteKey(0x4b, true)
        KeyEvent.KEYCODE_DPAD_RIGHT -> RemoteKey(0x4d, true)
        KeyEvent.KEYCODE_MOVE_HOME -> RemoteKey(0x47, true)
        KeyEvent.KEYCODE_MOVE_END -> RemoteKey(0x4f, true)
        KeyEvent.KEYCODE_PAGE_UP -> RemoteKey(0x49, true)
        KeyEvent.KEYCODE_PAGE_DOWN -> RemoteKey(0x51, true)
        KeyEvent.KEYCODE_INSERT -> RemoteKey(0x52, true)
        KeyEvent.KEYCODE_FORWARD_DEL -> RemoteKey(0x53, true)
        KeyEvent.KEYCODE_MINUS -> RemoteKey(0x0c)
        KeyEvent.KEYCODE_EQUALS -> RemoteKey(0x0d)
        KeyEvent.KEYCODE_LEFT_BRACKET -> RemoteKey(0x1a)
        KeyEvent.KEYCODE_RIGHT_BRACKET -> RemoteKey(0x1b)
        KeyEvent.KEYCODE_BACKSLASH -> RemoteKey(0x2b)
        KeyEvent.KEYCODE_SEMICOLON -> RemoteKey(0x27)
        KeyEvent.KEYCODE_APOSTROPHE -> RemoteKey(0x28)
        KeyEvent.KEYCODE_GRAVE -> RemoteKey(0x29)
        KeyEvent.KEYCODE_COMMA -> RemoteKey(0x33)
        KeyEvent.KEYCODE_PERIOD -> RemoteKey(0x34)
        KeyEvent.KEYCODE_SLASH -> RemoteKey(0x35)
        KeyEvent.KEYCODE_CAPS_LOCK -> RemoteKey(0x3a)
        KeyEvent.KEYCODE_NUM_LOCK -> RemoteKey(0x45)
        KeyEvent.KEYCODE_SCROLL_LOCK -> RemoteKey(0x46)
        KeyEvent.KEYCODE_F11 -> RemoteKey(0x57)
        KeyEvent.KEYCODE_F12 -> RemoteKey(0x58)
        KeyEvent.KEYCODE_NUMPAD_ENTER -> RemoteKey(0x1c, true)
        KeyEvent.KEYCODE_NUMPAD_DIVIDE -> RemoteKey(0x35, true)
        KeyEvent.KEYCODE_NUMPAD_MULTIPLY -> RemoteKey(0x37)
        KeyEvent.KEYCODE_NUMPAD_SUBTRACT -> RemoteKey(0x4a)
        KeyEvent.KEYCODE_NUMPAD_ADD -> RemoteKey(0x4e)
        KeyEvent.KEYCODE_NUMPAD_DOT -> RemoteKey(0x53)
        in KeyEvent.KEYCODE_NUMPAD_0..KeyEvent.KEYCODE_NUMPAD_9 -> numpad[keyCode - KeyEvent.KEYCODE_NUMPAD_0]
        else -> null // Android Back, Home, volume and power remain local system actions.
    }
}

internal fun remoteModifiers(event: KeyEvent): Int =
    (if (event.isCtrlPressed) 1 else 0) or (if (event.isAltPressed) 2 else 0) or
        (if (event.isShiftPressed) 4 else 0) or (if (event.isMetaPressed) 8 else 0)
