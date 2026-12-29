package com.langame.lunet

import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View

/** Description of an input device for [GamepadUi.isConnectedGamepad]. */
internal data class GamepadDeviceInfo(
    val id: Int,
    val name: String,
    val sources: Int,
    val isVirtual: Boolean,
    val motionAxes: Set<Int>,
)

/** Shared gamepad confirm / back / menu handling for the product home and sheets. */
internal object GamepadUi {
    private val blockedNameParts = listOf("uinput-fpc", "uinput-goodix", "fpc", "goodix")

    fun isConfirm(event: KeyEvent): Boolean =
        event.action == KeyEvent.ACTION_UP && event.keyCode == KeyEvent.KEYCODE_BUTTON_A

    fun isBack(event: KeyEvent): Boolean =
        event.action == KeyEvent.ACTION_UP && event.keyCode == KeyEvent.KEYCODE_BUTTON_B

    fun isMenu(event: KeyEvent): Boolean =
        event.action == KeyEvent.ACTION_UP && (
            event.keyCode == KeyEvent.KEYCODE_MENU ||
                event.keyCode == KeyEvent.KEYCODE_BUTTON_START ||
                event.keyCode == KeyEvent.KEYCODE_BUTTON_MODE
            )

    fun clickFocused(root: View): Boolean {
        val focused = root.findFocus() ?: return false
        if (focused.isShown && focused.isEnabled && focused.isClickable) {
            focused.performClick()
            return true
        }
        return false
    }

    fun dispatchConfirm(root: View, event: KeyEvent): Boolean =
        isConfirm(event) && clickFocused(root)

    /**
     * A connected gamepad must expose a joystick source and stick axes, must not be virtual,
     * and must not use a fingerprint / virtual input name.
     */
    fun isConnectedGamepad(device: GamepadDeviceInfo): Boolean {
        if (device.isVirtual || device.id < 0) return false
        val name = device.name.lowercase()
        if (blockedNameParts.any { part -> name.contains(part) }) return false
        if (device.sources and InputDevice.SOURCE_JOYSTICK != InputDevice.SOURCE_JOYSTICK) return false
        val axes = device.motionAxes
        val leftStick = MotionEvent.AXIS_X in axes && MotionEvent.AXIS_Y in axes
        return leftStick || rightStickAxes { it in axes } != null
    }

    fun describe(device: InputDevice): GamepadDeviceInfo = GamepadDeviceInfo(
        id = device.id,
        name = device.name.orEmpty(),
        sources = device.sources,
        isVirtual = device.isVirtual,
        motionAxes = device.motionRanges.map { it.axis }.toSet(),
    )

    fun connectedGamepadPresent(): Boolean =
        InputDevice.getDeviceIds().any { id ->
            val device = InputDevice.getDevice(id) ?: return@any false
            isConnectedGamepad(describe(device))
        }
}
