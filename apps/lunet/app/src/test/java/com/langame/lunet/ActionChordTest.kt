package com.langame.lunet

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ActionChordTest {
    private val a = KeyEvent.KEYCODE_BUTTON_A
    private val b = KeyEvent.KEYCODE_BUTTON_B
    private val x = KeyEvent.KEYCODE_BUTTON_X
    private val choices = mapOf(a to "A", b to "B", x to "X")

    @Test fun rollingAndTheExtraButtonAreIndependent() {
        assertTrue(ActionChord().rolling)
        assertEquals("未设置", ActionChord().label(choices))
        val chord = ActionChord(rolling = false, keys = setOf(b, a))
        assertEquals(setOf(a, b), chord.active(choices.keys))
        assertEquals("A+B", chord.label(choices))
        assertEquals("未设置", chord.copy(keys = emptySet()).label(choices))
    }

    @Test fun missingButtonsDisableTheEntireChordUntilTheLayoutReturns() {
        val chord = ActionChord(keys = setOf(x, a, b))
        assertTrue(chord.active(setOf(a, b)).isEmpty())
        assertEquals("未设置", chord.label(choices - x))
        assertEquals("A+B+X", chord.label(choices))
        assertTrue(ActionChord(keys = setOf(a)).active(choices.keys).isEmpty())
    }

    @Test fun cabinetBitsStaySeparateAndCorruptionNeverLeavesAPartialChord() {
        val first = ArcadeInput.action(1)
        val second = ArcadeInput.action(2)
        val stored = setOf(first.toString(), second.toString())
        assertEquals(setOf(first, second), ActionChord.readKeys(stored))
        for (bad in listOf("broken", "0", "-1", "0$first", "2147483648")) {
            assertTrue(ActionChord.readKeys(stored + bad).isEmpty())
        }
        assertTrue(ActionChord.readKeys(null).isEmpty())
        assertTrue(ActionChord.readKeys(setOf("96")).isEmpty())
        assertTrue(ActionChord.readKeys(setOf("96", "97", 99)).isEmpty())
    }
}
