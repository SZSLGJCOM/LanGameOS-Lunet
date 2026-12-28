package com.langame.lunet

import android.view.KeyEvent

/** Cabinet bits are shared with ArcadeNative.setPads. Touch always controls player one. */
internal class ArcadeInput(players: Int) {
    private class Seat {
        var id: Int? = null
        var buttons = 0
        var directions = 0
        val bits: Int get() = buttons or directions
        fun release() { buttons = 0; directions = 0 }
    }

    private val seats = Array(players.coerceIn(1, MAX_ARCADE_PLAYERS)) { Seat() }
    private var touch = 0

    val player1: Int get() = touch or seats[0].bits
    val player2: Int get() = seats.getOrNull(1)?.bits ?: 0
    val player3: Int get() = seats.getOrNull(2)?.bits ?: 0
    val player4: Int get() = seats.getOrNull(3)?.bits ?: 0
    val touching: Boolean get() = touch != 0

    // Claim a seat on deliberate input only. Neutral axis reports and releases are common
    // on device discovery, and pausing must not reshuffle players.
    private fun seat(device: Int, claim: Boolean): Seat? =
        seats.firstOrNull { it.id == device }
            ?: if (claim) seats.firstOrNull { it.id == null }?.also { it.id = device } else null

    fun disconnect(device: Int) {
        seat(device, false)?.apply { release(); id = null }
    }

    fun release() {
        touch = 0
        seats.forEach { it.release() }
    }

    fun touch(bit: Int, pressed: Boolean) {
        touch = if (pressed) touch or bit else touch and bit.inv()
    }

    fun key(device: Int, code: Int, pressed: Boolean): Boolean {
        val bit = when (code) {
            KeyEvent.KEYCODE_DPAD_UP -> UP
            KeyEvent.KEYCODE_DPAD_DOWN -> DOWN
            KeyEvent.KEYCODE_DPAD_LEFT -> LEFT
            KeyEvent.KEYCODE_DPAD_RIGHT -> RIGHT
            KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_Z -> action(1)
            KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_X -> action(2)
            KeyEvent.KEYCODE_BUTTON_X, KeyEvent.KEYCODE_C -> action(3)
            KeyEvent.KEYCODE_BUTTON_Y, KeyEvent.KEYCODE_A -> action(4)
            KeyEvent.KEYCODE_BUTTON_L1, KeyEvent.KEYCODE_S -> action(5)
            KeyEvent.KEYCODE_BUTTON_R1, KeyEvent.KEYCODE_D -> action(6)
            KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_ENTER -> START
            KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_5 -> COIN
            else -> return false
        }
        val seat = seat(device, pressed) ?: return true
        seat.buttons = if (pressed) seat.buttons or bit else seat.buttons and bit.inv()
        return true
    }

    /** DPAD key events and stick / HAT axes have distinct ownership, even on the same device. */
    fun motion(device: Int, x: Float, y: Float, hatX: Float, hatY: Float): Boolean {
        val bits = directions(x, y) or directions(hatX, hatY)
        val seat = seat(device, bits != 0) ?: return false
        if (bits == seat.directions) return false
        seat.directions = bits
        return true
    }

    private fun directions(x: Float, y: Float): Int {
        var bits = 0
        if (x < -0.45f) bits = bits or LEFT
        if (x > 0.45f) bits = bits or RIGHT
        if (y < -0.45f) bits = bits or UP
        if (y > 0.45f) bits = bits or DOWN
        return bits
    }

    companion object {
        const val UP = 1
        const val DOWN = 2
        const val LEFT = 4
        const val RIGHT = 8
        fun action(number: Int) = 1 shl (number + 3)
        const val START = 1 shl 10
        const val COIN = 1 shl 11
    }
}
