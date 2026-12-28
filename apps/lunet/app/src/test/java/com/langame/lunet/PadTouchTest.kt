package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PadTouchTest {
    private val a = PadControl("A", "A", PadKind.Button, .88f, .78f, .13f, 96)
    private val b = PadControl("B", "B", PadKind.Button, .95f, .62f, .13f, 97)
    private val stick = PadControl("LSTICK", "", PadKind.Stick, .14f, .62f, .30f, axisX = 0, axisY = 1)
    private fun direction(name: String, x: Float, y: Float, code: Int) =
        PadControl("DPAD_$name", name, PadKind.Button, x, y, .10f, code, group = ScreenPadLayout.DPAD_GROUP)

    private val cross = listOf(
        direction("UP", .30f, .70f, 19), direction("DOWN", .30f, .90f, 20),
        direction("LEFT", .25f, .80f, 21), direction("RIGHT", .35f, .80f, 22),
    )
    private val layout = PadTouchLayout(listOf(a, b, stick, ScreenPadLayout.DEFAULT_MENU) + cross, 2400, 1080)
    private val buttons = mutableListOf<String>()
    private val sticks = mutableListOf<Pair<Float, Float>>()
    private var menu = 0
    private var accepted = true
    private val touch = PadTouch(
        button = { code, down -> buttons.add("$code$down"); accepted },
        stick = { _, x, _, y -> sticks.add(x to y) },
        menu = { menu++ },
    )

    @Test
    fun thumbBetweenDefaultKeysHoldsBothEvenInTheGapWhileTheStickMoves() {
        assertTrue(touch.down(4, layout, 440f, 600f))
        // Midpoint of A and B on the default 2400 x 1080 layout, outside both individual hits.
        assertTrue(touch.down(8, layout, 2196f, 756f))
        assertTrue(touch.pressed(layout.targets[0]) && touch.pressed(layout.targets[1]))
        assertEquals(listOf("96true", "97true"), buttons)
        touch.move(4, 460f, 700f)
        touch.up(8)
        assertEquals(listOf("96true", "97true", "96false", "97false"), buttons)
        assertTrue(sticks.last().first > 0f)
        touch.up(4)
        assertEquals(0f to 0f, sticks.last())
    }

    @Test
    fun slidingKeepsTheFirstButtonAndSharesTheSecondUntilItsLastOwnerLifts() {
        touch.down(7, layout, 2112f, 842f)
        assertTrue(touch.move(7, 2280f, 670f))
        assertFalse(touch.move(7, 2112f, 842f))
        touch.down(9, layout, 2280f, 670f)
        touch.move(7, 1200f, 238f)
        touch.move(7, 720f, 756f)
        touch.up(7)
        assertEquals(listOf("96true", "97true", "96false"), buttons)
        assertTrue(touch.pressed(layout.targets[1]))
        assertEquals(0, menu)
        touch.cancel()
        assertEquals("97false", buttons.last())
    }

    @Test
    fun disablingRollingKeepsSingleKeysAndDedicatedCombinationsIndependent() {
        val extra = PadControl(ACTION_CHORD_ID, "A+B", PadKind.Button, .6f, .4f, .14f, ACTION_CHORD_CODE)
        val pad = PadTouchLayout(listOf(a, b, extra), 2400, 1080, chord = ActionChord(false, setOf(96, 97)))
        assertFalse(touch.down(9, pad, 2196f, 756f))
        touch.down(3, pad, 2112f, 842f)
        assertFalse(touch.move(3, 2280f, 670f))
        assertEquals(listOf("96true"), buttons)
        assertTrue(touch.down(9, pad, 1440f, 432f))
        assertTrue(pad.targets.all(touch::pressed))
        touch.up(9)
        assertEquals(listOf("96true", "97true", "97false"), buttons)
        assertTrue(touch.pressed(pad.targets.first()))
        assertFalse(touch.pressed(pad.targets.last()))
        touch.cancel()
        assertEquals("96false", buttons.last())
    }

    @Test
    fun noDistantPairOrBridgeAcrossAnotherKeyOrThroughRemappedStart() {
        val distant = PadTouchLayout(listOf(a, b.copy(x = .5f)), 2400, 1080)
        touch.down(7, distant, 2112f, 842f)
        assertFalse(touch.move(7, 1200f, 670f))
        touch.up(7)
        val middle = PadControl("START", "Start", PadKind.Button, .915f, .7f, .10f, 108)
        val obstructed = PadTouchLayout(listOf(a, b, middle), 2400, 1080)
        touch.down(8, obstructed, 2196f, 756f)
        touch.up(8)
        val swapped = PadTouchLayout(listOf(a, b.copy(keyCode = 108)), 2400, 1080)
        assertFalse(touch.down(9, swapped, 2196f, 756f))
        assertEquals(listOf("96true", "96false", "108true", "108false"), buttons)
    }

    @Test
    fun remappedDuplicateAndRejectedButtonsNeverEmitExtraReleases() {
        val duplicate = PadTouchLayout(listOf(a, b.copy(keyCode = 96)), 2400, 1080)
        touch.down(5, duplicate, 2196f, 756f)
        touch.cancel()
        assertEquals(listOf("96true", "96false"), buttons)
        buttons.clear()
        touch.down(5, layout, 2112f, 842f)
        accepted = false
        touch.move(5, 2280f, 670f)
        assertFalse(touch.pressed(layout.targets[1]))
        touch.up(5)
        assertEquals(listOf("96true", "97true", "96false"), buttons)
    }

    @Test
    fun twoFingersOnOneKeyOnlyReleaseItWhenTheLastFingerLeaves() {
        assertTrue(touch.down(7, layout, 2112f, 842f))
        assertTrue(touch.down(3, layout, 2140f, 848f))
        touch.up(3)
        assertTrue(touch.pressed(layout.targets[0]))
        assertEquals(listOf("96true"), buttons)
        touch.up(7)
        assertEquals(listOf("96true", "96false"), buttons)
        assertFalse(touch.touching)
    }

    @Test
    fun independentlyMappedButtonsCanHoldOneOutput() {
        val mapped = PadTouchLayout(listOf(a, b.copy(keyCode = 96)), 2400, 1080)
        touch.down(3, mapped, 2112f, 842f)
        touch.down(7, mapped, 2280f, 670f)
        touch.up(3)
        assertFalse(touch.pressed(mapped.targets[0]))
        assertTrue(touch.pressed(mapped.targets[1]))
        assertEquals(listOf("96true"), buttons)
        touch.cancel()
        assertEquals(listOf("96true", "96false"), buttons)
    }

    @Test
    fun chordSurvivesSingleFingerLiftAndCancelDoesNotOpenMenu() {
        touch.down(5, layout, 2112f, 842f)
        touch.down(11, layout, 2280f, 670f)
        touch.down(12, layout, 1200f, 238f)
        touch.up(5)
        assertTrue(touch.pressed(layout.targets[1]))
        assertEquals(listOf("96true", "97true", "96false"), buttons)
        touch.cancel()
        touch.cancel()
        assertFalse(touch.touching)
        assertEquals(listOf("96true", "97true", "96false", "97false"), buttons)
        assertEquals(0, menu)
        touch.down(5, layout, 1200f, 238f)
        touch.up(5)
        assertEquals(1, menu)
    }

    @Test
    fun rejectedOutputNeitherLightsTheKeyNorEmitsAFalseRelease() {
        accepted = false
        assertTrue(touch.down(3, layout, 2112f, 842f))
        assertFalse(touch.pressed(layout.targets[0]))
        touch.up(3)
        assertEquals(listOf("96true"), buttons)
        accepted = true
        touch.down(3, layout, 2112f, 842f)
        assertTrue(touch.pressed(layout.targets[0]))
        touch.up(3)
        assertEquals(listOf("96true", "96true", "96false"), buttons)
    }

    @Test
    fun diagonalGapIsReachableAndDraggingReleasesBeforeReversingDirection() {
        assertTrue(touch.down(9, layout, 780f, 810f))
        assertEquals(listOf("19true", "22true"), buttons)
        touch.move(9, 840f, 864f)
        touch.move(9, 600f, 864f)
        touch.move(9, 720f, 864f)
        assertEquals(listOf("19true", "22true", "19false", "22false", "21true", "21false"), buttons)
        touch.move(9, 720f, 756f)
        touch.move(9, 840f, 864f)
        touch.up(9)
        assertEquals(listOf("19true", "19false", "22true", "22false"), buttons.takeLast(4))
    }

    @Test
    fun allEightDirectionsAndCentreAreStable() {
        val positions = listOf(0 to -1, 1 to -1, 1 to 0, 1 to 1, 0 to 1, -1 to 1, -1 to 0, -1 to -1)
        assertEquals(listOf(1, 9, 8, 10, 2, 6, 4, 5), positions.map { (x, y) -> padDirections(x.toFloat(), y.toFloat()) })
        assertEquals(0, padDirections(-.08f, .11f))
        assertEquals(8, padDirections(.25f, 0f))
    }

    @Test
    fun movingOneThumbDoesNotReleaseAnotherHoldingTheSameDirection() {
        touch.down(1, layout, 720f, 756f)
        touch.down(2, layout, 780f, 810f)
        touch.move(2, 840f, 864f)
        touch.up(1)
        touch.up(2)
        assertEquals(listOf("19true", "22true", "19false", "22false"), buttons)
    }

    @Test
    fun customIdAndRemapDoNotChangeWhichDirectionIsTouched() {
        val changed = cross.toMutableList().apply { this[0] = first().copy(id = "jump", keyCode = 96) }
        val mapped = PadTouchLayout(changed, 2400, 1080, mapOf("jump" to "DPAD_UP"))
        touch.down(3, mapped, 720f, 756f)
        touch.move(3, 780f, 810f)
        touch.move(3, 840f, 864f)
        touch.up(3)
        assertEquals(listOf("96true", "22true", "96false", "22false"), buttons)
    }

    @Test
    fun stickNeverRecentresOnUnrelatedFingerAndCancelsOnce() {
        assertFalse(touch.down(4, layout, 1200f, 540f))
        touch.down(7, layout, 480f, 670f)
        assertTrue(sticks.single().first > .99f)
        touch.down(11, layout, 200f, 670f)
        touch.up(11)
        assertEquals(1, sticks.size)
        touch.down(12, layout, 210f, 670f)
        touch.up(7)
        assertTrue(sticks.last().first < -.8f)
        touch.cancel()
        assertEquals(0f to 0f, sticks.last())
        assertEquals(3, sticks.size)
    }
}
