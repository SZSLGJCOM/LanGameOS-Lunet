package com.langame.lunet

import android.view.InputDevice
import android.view.MotionEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class GamepadPresenceTest {
    private val sticks = setOf(MotionEvent.AXIS_X, MotionEvent.AXIS_Y)

    @Test
    fun fingerprintFpcIsNotAGamepadEvenWithGamepadSource() {
        // uinput-fpc reports a GAMEPAD class but has no joystick axes.
        val device = GamepadDeviceInfo(
            id = 6,
            name = "uinput-fpc",
            sources = InputDevice.SOURCE_GAMEPAD,
            isVirtual = false,
            motionAxes = emptySet(),
        )
        assertFalse(GamepadUi.isConnectedGamepad(device))
    }

    @Test
    fun blockedNameWithoutFullPrefixIsRejected() {
        val device = GamepadDeviceInfo(
            id = 3,
            name = "Goodix Fingerprint",
            sources = InputDevice.SOURCE_JOYSTICK,
            isVirtual = false,
            motionAxes = sticks,
        )
        assertFalse(GamepadUi.isConnectedGamepad(device))
    }

    @Test
    fun virtualOrNegativeIdIsRejected() {
        val virtual = GamepadDeviceInfo(
            id = 8,
            name = "Virtual Xbox",
            sources = InputDevice.SOURCE_JOYSTICK,
            isVirtual = true,
            motionAxes = sticks,
        )
        val negative = GamepadDeviceInfo(
            id = -1,
            name = "Xbox Wireless Controller",
            sources = InputDevice.SOURCE_JOYSTICK,
            isVirtual = false,
            motionAxes = sticks,
        )
        assertFalse(GamepadUi.isConnectedGamepad(virtual))
        assertFalse(GamepadUi.isConnectedGamepad(negative))
    }

    @Test
    fun joystickWithoutStickAxesIsRejected() {
        val device = GamepadDeviceInfo(
            id = 4,
            name = "Something Joystick",
            sources = InputDevice.SOURCE_JOYSTICK,
            isVirtual = false,
            motionAxes = emptySet(),
        )
        assertFalse(GamepadUi.isConnectedGamepad(device))
    }

    @Test
    fun ordinaryXboxControllerIsAccepted() {
        val device = GamepadDeviceInfo(
            id = 12,
            name = "Xbox Wireless Controller",
            sources = InputDevice.SOURCE_JOYSTICK or InputDevice.SOURCE_GAMEPAD,
            isVirtual = false,
            motionAxes = sticks + setOf(MotionEvent.AXIS_Z, MotionEvent.AXIS_RZ),
        )
        assertTrue(GamepadUi.isConnectedGamepad(device))
    }

    @Test
    fun ordinary8BitDoControllerIsAccepted() {
        val device = GamepadDeviceInfo(
            id = 13,
            name = "8BitDo Pro 2",
            sources = InputDevice.SOURCE_JOYSTICK,
            isVirtual = false,
            motionAxes = sticks,
        )
        assertTrue(GamepadUi.isConnectedGamepad(device))
    }

    @Test
    fun rightStickUsesOneCompletePairAndPrefersTheStandardAxes() {
        val rotation = setOf(MotionEvent.AXIS_RX, MotionEvent.AXIS_RY)
        val device = GamepadDeviceInfo(5, "Gamepad", InputDevice.SOURCE_JOYSTICK, false, rotation)
        assertTrue(GamepadUi.isConnectedGamepad(device))
        assertFalse(GamepadUi.isConnectedGamepad(device.copy(motionAxes = setOf(MotionEvent.AXIS_Z, MotionEvent.AXIS_RY))))
        val partial = rotation + MotionEvent.AXIS_Z
        assertEquals(RightStickAxes.RX_RY, rightStickAxes { it in partial })
        val complete = partial + MotionEvent.AXIS_RZ
        assertEquals(RightStickAxes.Z_RZ, rightStickAxes { it in complete })
    }
}
