package com.langame.lunet

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class GamepadPresenceTest {
    private val sticks = setOf(GamepadUi.AXIS_X, GamepadUi.AXIS_Y)

    @Test
    fun fingerprintFpcIsNotAGamepadEvenWithGamepadSource() {
        // uinput-fpc reports a GAMEPAD class but has no joystick axes.
        val device = GamepadDeviceInfo(
            id = 6,
            name = "uinput-fpc",
            sources = 0x00000401, // SOURCE_GAMEPAD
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
            sources = GamepadUi.SOURCE_JOYSTICK,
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
            sources = GamepadUi.SOURCE_JOYSTICK,
            isVirtual = true,
            motionAxes = sticks,
        )
        val negative = GamepadDeviceInfo(
            id = -1,
            name = "Xbox Wireless Controller",
            sources = GamepadUi.SOURCE_JOYSTICK,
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
            sources = GamepadUi.SOURCE_JOYSTICK,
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
            sources = GamepadUi.SOURCE_JOYSTICK or 0x00000401,
            isVirtual = false,
            motionAxes = setOf(GamepadUi.AXIS_X, GamepadUi.AXIS_Y, GamepadUi.AXIS_Z, GamepadUi.AXIS_RZ),
        )
        assertTrue(GamepadUi.isConnectedGamepad(device))
    }

    @Test
    fun ordinary8BitDoControllerIsAccepted() {
        val device = GamepadDeviceInfo(
            id = 13,
            name = "8BitDo Pro 2",
            sources = GamepadUi.SOURCE_JOYSTICK,
            isVirtual = false,
            motionAxes = setOf(GamepadUi.AXIS_X, GamepadUi.AXIS_Y),
        )
        assertTrue(GamepadUi.isConnectedGamepad(device))
    }
}
