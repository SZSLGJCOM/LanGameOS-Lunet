package com.langame.lunet

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

class ArcadeInputTest {
    @Test fun cabinetHasSixDistinctActionsAndSeparateCreditAndStart() {
        val input = ArcadeInput(2)
        val buttons = listOf(KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_BUTTON_B,
            KeyEvent.KEYCODE_BUTTON_X, KeyEvent.KEYCODE_BUTTON_Y, KeyEvent.KEYCODE_BUTTON_L1,
            KeyEvent.KEYCODE_BUTTON_R1, KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_BUTTON_SELECT)
        buttons.forEachIndexed { index, code ->
            input.key(9, code, true)
            assertEquals(1 shl (4 + index), input.player1)
            input.key(9, code, false)
        }
        assertEquals(0, input.player1)
        assertFalse(input.key(9, KeyEvent.KEYCODE_VOLUME_UP, true))
    }

    @Test fun stickHatButtonsAndTouchReleaseIndependently() {
        val input = ArcadeInput(2)
        input.key(1, KeyEvent.KEYCODE_DPAD_RIGHT, true)
        input.touch(ArcadeInput.action(5), true)
        input.touch(ArcadeInput.action(6), true)
        input.motion(1, 0.7f, -0.7f, 0f, 0f)
        assertEquals(0x309, input.player1)
        input.motion(1, 0.1f, 0f, 0f, 1f)
        assertEquals(0x30A, input.player1)
        input.motion(1, 0f, 0f, 0f, 0f)
        input.touch(ArcadeInput.action(5), false)
        assertEquals(0x208, input.player1)
        input.release()
        assertEquals(0, input.player1)
        assertFalse(input.touching)
    }

    @Test fun idleReportsDoNotTakeSeatsAndDisconnectKeepsTheOtherSeat() {
        val input = ArcadeInput(2)
        input.motion(1, 0.1f, -0.1f, 0f, 0f)
        input.key(1, KeyEvent.KEYCODE_BUTTON_B, false)
        input.key(2, KeyEvent.KEYCODE_BUTTON_SELECT, true)
        input.key(3, KeyEvent.KEYCODE_BUTTON_START, true)
        input.key(4, KeyEvent.KEYCODE_BUTTON_X, true)
        assertEquals(0x800, input.player1)
        assertEquals(0x400, input.player2)
        input.release()
        input.key(3, KeyEvent.KEYCODE_BUTTON_B, true)
        input.key(2, KeyEvent.KEYCODE_BUTTON_A, true)
        input.disconnect(2)
        assertEquals(0, input.player1)
        assertEquals(0x20, input.player2)
        input.key(4, KeyEvent.KEYCODE_BUTTON_X, true)
        assertEquals(0x40, input.player1)
        assertEquals(0x20, input.player2)
    }

    @Test fun singlePlayerBoardNeverFeedsSecondCabinet() {
        val input = ArcadeInput(1)
        input.key(2, KeyEvent.KEYCODE_BUTTON_A, true)
        input.motion(3, 1f, 1f, 0f, 0f)
        assertEquals(0x10, input.player1)
        assertEquals(0, input.player2)
    }

    @Test fun fourControllersKeepTheirSeatsAcrossPauseAndHotplug() {
        val input = ArcadeInput(4)
        fun pads() = listOf(input.player1, input.player2, input.player3, input.player4)
        input.touch(ArcadeInput.COIN, true)
        input.key(10, KeyEvent.KEYCODE_BUTTON_A, true)
        input.key(20, KeyEvent.KEYCODE_BUTTON_B, true)
        input.motion(30, -1f, 0f, 0f, 0f)
        input.key(30, KeyEvent.KEYCODE_BUTTON_X, true)
        input.motion(40, 0f, 0f, 0f, 1f)
        input.key(40, KeyEvent.KEYCODE_BUTTON_START, true)
        input.key(50, KeyEvent.KEYCODE_BUTTON_Y, true)
        assertEquals(listOf(0x810, 0x20, 0x44, 0x402), pads())

        input.disconnect(30)
        assertEquals(listOf(0x810, 0x20, 0, 0x402), pads())
        input.key(30, KeyEvent.KEYCODE_BUTTON_X, false)
        input.key(50, KeyEvent.KEYCODE_BUTTON_Y, true)
        assertEquals(listOf(0x810, 0x20, 0x80, 0x402), pads())

        input.release()
        assertEquals(listOf(0, 0, 0, 0), pads())
        input.key(40, KeyEvent.KEYCODE_BUTTON_SELECT, true)
        input.key(50, KeyEvent.KEYCODE_BUTTON_START, true)
        assertEquals(listOf(0, 0, 0x400, 0x800), pads())
    }

    @Test fun threePlayerCabinetIgnoresAFourthDevice() {
        val input = ArcadeInput(3)
        for (device in 1..3) input.key(device, KeyEvent.KEYCODE_BUTTON_B, true)
        assertFalse(input.motion(4, 1f, 0f, 0f, 0f))
        assertEquals(listOf(0x20, 0x20, 0x20, 0), listOf(input.player1, input.player2, input.player3, input.player4))
    }
}
