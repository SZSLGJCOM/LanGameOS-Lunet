package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Screen pad menu key, edit-mode rules, gamepad auto-hide, the shared perf poll. */
class ScreenPadTest {
    private val a = PadControl("a", "A", PadKind.Button, 0.86f, 0.82f, 0.14f, keyCode = 96)
    private val stick = PadControl("ls", "", PadKind.Stick, 0.14f, 0.70f, 0.34f, axisX = 0, axisY = 1)

    @Test
    fun menuKindIsReadAndThePlaceholderIsAddedOnce() {
        assertEquals(PadKind.Menu, PadKind.of("menu"))
        assertEquals(PadKind.Button, PadKind.of("button"))
        assertEquals(PadKind.Stick, PadKind.of("stick"))
        assertNull(PadKind.of("dpad"))
        assertNull(PadKind.of(null))
        // No menu control from Rust yet: the placeholder joins, top centre, labelled from the copy.
        val withMenu = ScreenPadLayout.withMenuKey(listOf(a, stick))
        assertEquals(3, withMenu.size)
        assertEquals(ScreenPadLayout.DEFAULT_MENU, withMenu.last())
        assertEquals(HomeUiText.padMenuKey, ScreenPadLayout.DEFAULT_MENU.label)
        assertEquals(0.5f, ScreenPadLayout.DEFAULT_MENU.x)
        // On a 393dp-tall screen the key's top edge is below the guest's 56dp top status band.
        assertTrue((ScreenPadLayout.DEFAULT_MENU.y - ScreenPadLayout.DEFAULT_MENU.size / 2) * 393f >= 56f)
        // Idempotent, and a profile's own menu control wins over the placeholder.
        assertEquals(withMenu, ScreenPadLayout.withMenuKey(withMenu))
        val own = PadControl("menu", "≡", PadKind.Menu, 0.3f, 0.1f, 0.1f)
        assertEquals(listOf(a, own), ScreenPadLayout.withMenuKey(listOf(a, own)))
    }

    @Test
    fun placementsMoveAndResizeWithinLimits() {
        val moved = ScreenPadLayout.moved(a, 0.5f, -2f)
        assertEquals(1f - ScreenPadLayout.EDGE, moved.x)
        assertEquals(ScreenPadLayout.EDGE, moved.y)
        assertEquals(a.size, moved.size)
        assertEquals(ScreenPadLayout.MAX_SIZE, ScreenPadLayout.scaled(a, 10f).size)
        assertEquals(ScreenPadLayout.MIN_SIZE, ScreenPadLayout.scaled(a, 0.01f).size)
        assertEquals(a.size * 1.5f, ScreenPadLayout.scaled(a, 1.5f).size, 1e-6f)
        // The player's placement sits on top of the profile; others keep the profile's.
        val laid = ScreenPadLayout.applyPlacements(listOf(a, stick), mapOf("a" to PadPlacement(0.5f, 0.5f, 0.2f)))
        assertEquals(PadControl("a", "A", PadKind.Button, 0.5f, 0.5f, 0.2f, keyCode = 96), laid[0])
        assertEquals(stick, laid[1])
        // Reset = no placements = the profile again.
        assertEquals(listOf(a, stick), ScreenPadLayout.applyPlacements(listOf(a, stick), emptyMap()))
    }

    @Test
    fun layoutIsSavedPerGameAndReadBackSafely() {
        val placements = mapOf("a" to PadPlacement(0.7f, 0.8f, 0.2f), "lunet_menu" to PadPlacement(0.5f, 0.1f, 0.12f))
        assertEquals(placements, ScreenPadLayout.decode(ScreenPadLayout.encode(placements)))
        assertTrue(ScreenPadLayout.decode(null).isEmpty())
        assertTrue(ScreenPadLayout.decode("").isEmpty())
        // Broken entries are skipped, out-of-range values clamped.
        val read = ScreenPadLayout.decode("a:0.5,0.5;b:x,1,2;:1,1,1;c:9,-1,5")
        assertEquals(setOf("c"), read.keys)
        assertEquals(PadPlacement(1f - ScreenPadLayout.EDGE, ScreenPadLayout.EDGE, ScreenPadLayout.MAX_SIZE), read["c"])
        assertEquals("game:570", ScreenPadLayout.key("570", "t1"))
        assertEquals("title:t1", ScreenPadLayout.key(null, "t1"))
        assertEquals("default", ScreenPadLayout.key(" ", null))
    }

    @Test
    fun opacityStepsLikeTheInputProfileSheet() {
        assertEquals(listOf(0.3, 0.5, 0.8), ScreenPadLayout.OPACITIES)
        assertEquals(0.8, ScreenPadLayout.nextOpacity(0.5), 0.0)
        assertEquals(0.3, ScreenPadLayout.nextOpacity(0.8), 0.0)
        assertEquals(0.5, ScreenPadLayout.nextOpacity(0.3), 0.0)
        // An odd profile value goes to the step after its nearest one.
        assertEquals(0.8, ScreenPadLayout.nextOpacity(0.55), 0.0)
        assertEquals("不透明度 50%", HomeUiText.padEditOpacity(0.5))
        assertEquals(HomeUiText.padEditOpacityLabel + " 80%", HomeUiText.padEditOpacity(0.8))
    }

    @Test
    fun aPhysicalGamepadHidesThePadAndATouchBringsItBack() {
        val hide = PadAutoHide(debounceMs = 1_000)
        assertFalse(hide.hidden)
        assertTrue(hide.onGamepadInput(10_000))
        assertTrue(hide.hidden)
        // More gamepad input: already hidden, nothing to do.
        assertFalse(hide.onGamepadInput(10_100))
        // A touch right after gamepad input (palm on the screen) is ignored...
        assertFalse(hide.onTouch(10_500))
        assertTrue(hide.hidden)
        // ...a later touch brings it back.
        assertTrue(hide.onTouch(11_600))
        assertFalse(hide.hidden)
        // A gamepad press right after a touch (held phone) does not hide it at once.
        assertFalse(hide.onGamepadInput(12_000))
        assertFalse(hide.hidden)
        assertTrue(hide.onGamepadInput(12_700))
        // An explicit choice resets the auto-hide.
        hide.reset()
        assertFalse(hide.hidden)
        // Touches while shown change nothing.
        assertFalse(PadAutoHide().onTouch(5_000))
    }

    @Test
    fun onlyRealStickDeflectionCounts() {
        assertFalse(PadAutoHide.significant(0.05f, -0.1f))
        assertFalse(PadAutoHide.significant(0.2f, 0f))
        assertTrue(PadAutoHide.significant(0f, -0.6f))
        assertTrue(PadAutoHide.significant(1f, 0f))
        assertTrue(PadAutoHide.significant(-0.35f, 0f))
    }

    @Test
    fun bothHudLevelsShareOnePoll() {
        val poll = SharedPoll<Int>()
        val overlay = mutableListOf<Int>()
        val compact = mutableListOf<Int>()
        val o: (Int) -> Unit = { overlay += it }
        val c: (Int) -> Unit = { compact += it }
        assertTrue(poll.add(o))          // first listener starts the poll
        assertFalse(poll.add(c))         // the second shares it
        assertFalse(poll.add(o))
        poll.deliver(60)
        assertEquals(listOf(60), overlay)
        assertEquals(listOf(60), compact)
        assertFalse(poll.remove(o))      // one left: keeps running
        poll.deliver(58)
        assertEquals(listOf(60), overlay)
        assertEquals(listOf(60, 58), compact)
        assertTrue(poll.remove(c))       // last one: stops
        assertFalse(poll.active)
        assertFalse(poll.remove(c))
    }

    @Test
    fun menuOffersPadEditAndQuickSwitchWhenProvided() {
        assertEquals(
            listOf(SessionMenuItem.Resume, SessionMenuItem.Home, SessionMenuItem.Input, SessionMenuItem.PadEdit,
                SessionMenuItem.Hud, SessionMenuItem.QuickSwitch, SessionMenuItem.Controls, SessionMenuItem.ReportProblem, SessionMenuItem.End),
            SessionMenuPolicy.menu(exitDesktop = false, padEdit = true, quickSwitch = true),
        )
        val compact = SessionMenuPolicy.menu(exitDesktop = true, padEdit = true, quickSwitch = false)
        assertFalse(SessionMenuItem.QuickSwitch in compact)
        assertEquals(listOf(SessionMenuItem.ExitDesktop, SessionMenuItem.End), compact.takeLast(2))
        assertEquals(SessionMenuItem.Resume, compact.first())
        // Old callers: unchanged.
        assertFalse(SessionMenuItem.PadEdit in SessionMenuPolicy.menu(exitDesktop = false))
    }

    // Rust's D-pad group, the all-or-nothing write-back and its notes.
    private val dpad = listOf(
        PadControl("DPAD_UP", "↑", PadKind.Button, 0.28f, 0.69f, 0.10f, keyCode = 19, group = ScreenPadLayout.DPAD_GROUP),
        PadControl("DPAD_DOWN", "↓", PadKind.Button, 0.28f, 0.91f, 0.10f, keyCode = 20, group = ScreenPadLayout.DPAD_GROUP),
        PadControl("DPAD_LEFT", "←", PadKind.Button, 0.235f, 0.80f, 0.10f, keyCode = 21, group = ScreenPadLayout.DPAD_GROUP),
        PadControl("DPAD_RIGHT", "→", PadKind.Button, 0.325f, 0.80f, 0.10f, keyCode = 22, group = ScreenPadLayout.DPAD_GROUP),
    )

    @Test
    fun theDpadMovesAndResizesAsOneGroup() {
        val pad = dpad + a
        assertEquals(dpad, ScreenPadLayout.members(pad, dpad[2]))
        assertEquals(listOf(a), ScreenPadLayout.members(pad, a))
        val moved = ScreenPadLayout.movedGroup(dpad, 0.1f, -0.1f)
        assertEquals(4, moved.size)
        for (c in dpad) {
            assertEquals(c.x + 0.1f, moved.getValue(c.id).x, 1e-6f)
            assertEquals(c.y - 0.1f, moved.getValue(c.id).y, 1e-6f)
            assertEquals(c.size, moved.getValue(c.id).size)
        }
        // The shift stops where the lowest key (DOWN, y 0.91) meets the edge; the shape stays.
        val down = ScreenPadLayout.movedGroup(dpad, 0f, 1f)
        assertEquals(1f - ScreenPadLayout.EDGE, down.getValue("DPAD_DOWN").y, 1e-6f)
        assertEquals(0.69f + (1f - ScreenPadLayout.EDGE - 0.91f), down.getValue("DPAD_UP").y, 1e-6f)
        // Resizing scales the keys and their gaps around the common centre.
        val big = ScreenPadLayout.scaledGroup(dpad, 1.5f)
        assertEquals(0.15f, big.getValue("DPAD_UP").size, 1e-6f)
        assertEquals(0.80f - 0.11f * 1.5f, big.getValue("DPAD_UP").y, 1e-5f)
        assertEquals(0.28f - 0.045f * 1.5f, big.getValue("DPAD_LEFT").x, 1e-5f)
        // Never past MAX_SIZE, never forced bigger than the profile made it.
        assertEquals(ScreenPadLayout.MAX_SIZE, ScreenPadLayout.scaledGroup(dpad, 100f).getValue("DPAD_UP").size, 1e-6f)
        val small = PadControl("s", "s", PadKind.Button, 0.5f, 0.5f, 0.05f, keyCode = 96)
        assertEquals(0.05f, ScreenPadLayout.scaled(small, 0.5f).size, 1e-6f)
        assertEquals(0.075f, ScreenPadLayout.scaled(small, 1.5f).size, 1e-6f)
    }

    @Test
    fun writeBackSendsEveryControlOrNone() {
        val pad = dpad + a + stick
        assertTrue(ScreenPadLayout.writeBack(emptyMap(), pad).isEmpty())
        val placed = ScreenPadLayout.applyPlacements(pad, mapOf("a" to PadPlacement(0.5f, 0.5f, 0.2f)))
        val sent = ScreenPadLayout.writeBack(mapOf("a" to PadPlacement(0.5f, 0.5f, 0.2f)), placed)
        assertEquals(pad.map { it.id }.toSet(), sent.keys)
        assertEquals(PadPlacement(0.5f, 0.5f, 0.2f), sent["a"])
        assertEquals(PadPlacement(0.28f, 0.69f, 0.10f), sent["DPAD_UP"])
        // Within Rust's ranges: centre 0..1, size 0.04..0.45.
        val odd = listOf(PadControl("X", "X", PadKind.Button, 1.2f, -0.1f, 0.01f, keyCode = 99), PadControl("Y", "Y", PadKind.Button, 0.5f, 0.5f, 0.9f, keyCode = 100))
        val clamped = ScreenPadLayout.writeBack(mapOf("X" to PadPlacement(1f, 0f, 0.1f)), odd)
        assertEquals(PadPlacement(1f, 0f, ScreenPadLayout.PROFILE_MIN_SIZE), clamped["X"])
        assertEquals(ScreenPadLayout.MAX_SIZE, clamped.getValue("Y").size)
    }

    @Test
    fun aFailedWriteBackIsToldOlderServicesStayQuiet() {
        assertNull(ScreenPadLayout.writeBackNote(null, reset = false))
        assertNull(ScreenPadLayout.writeBackNote("未知操作：setInputLayout", reset = false))
        assertEquals(HomeUiText.padLayoutSaveFailed, ScreenPadLayout.writeBackNote("位置越界", reset = false))
        assertEquals(HomeUiText.padLayoutResetFailed, ScreenPadLayout.writeBackNote("磁盘出错", reset = true))
        assertTrue(HomeUiText.padLayoutSaveFailed.contains("本机"))
    }
}
