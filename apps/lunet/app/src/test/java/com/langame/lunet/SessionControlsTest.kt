package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionControlsTest {
    @Test
    fun fullMenuPutsHudAndShortcutsBetweenInputAndTheExits() {
        assertEquals(
            listOf(SessionMenuItem.Resume, SessionMenuItem.Home, SessionMenuItem.Input, SessionMenuItem.Hud,
                SessionMenuItem.Controls, SessionMenuItem.ReportProblem, SessionMenuItem.End),
            SessionMenuPolicy.menu(exitDesktop = false),
        )
        val desktop = SessionMenuPolicy.menu(exitDesktop = true)
        assertEquals(SessionMenuItem.Resume, desktop.first())
        assertEquals(listOf(SessionMenuItem.ExitDesktop, SessionMenuItem.End), desktop.takeLast(2))
        // The short list still starts with Resume and ends with End, now including 报告问题.
        assertEquals(5, SessionMenuPolicy.items.size)
    }

    @Test
    fun hudModesUseTheSingleRowByDefaultAndPreserveSavedChoices() {
        for (mode in HudMode.entries) assertEquals(mode, HudMode.fromId(mode.id))
        assertEquals(HudMode.Standard, HudMode.fromId(null))
        assertEquals(HudMode.Standard, HudMode.fromId("x"))
        assertEquals(HudMode.Standard, HudMode.fromId("compact"))
        assertEquals(HudMode.Pro, HudMode.fromId("detailed"))
        assertEquals(HudMode.Off, HudMode.fromId("off"))
        assertEquals(HomeUiText.hudModeOff, SessionHudFormat.menuDescription(HudMode.Off))
        assertEquals(HomeUiText.hudModeMinimal, SessionHudFormat.menuDescription(HudMode.Minimal))
        assertEquals(HomeUiText.hudModeCompact, SessionHudFormat.menuDescription(HudMode.Standard))
        assertEquals(HomeUiText.hudModeDetailed, SessionHudFormat.menuDescription(HudMode.Pro))
    }

    @Test
    fun compactHudShowsKnownValuesAndDashesTheRest() {
        assertEquals("60 帧 · 显示提交 18 ms · 电量 82%", SessionHudFormat.compact(HudReading(59.6, 18.2, 82)))
        assertEquals("— 帧 · 显示提交 — · 电量 —", SessionHudFormat.compact(HudReading()))
        assertEquals("30 帧 · 显示提交 — · 电量 40% 充电中", SessionHudFormat.compact(HudReading(30.0, null, 40, charging = true)))
        // J: the pill must not read as input latency.
        assertFalse(SessionHudFormat.compact(HudReading(60.0, 4.0, 50)).contains("延迟"))
        assertFalse(HomeUiText.hudModeOff.contains("延迟") || HomeUiText.hudModeCompact.contains("延迟"))
        assertEquals(HudTone.Good, SessionHudFormat.fpsTone(60.0))
        assertEquals(HudTone.Good, SessionHudFormat.fpsTone(SessionHudFormat.FPS_GOOD))
        assertEquals(HudTone.Fair, SessionHudFormat.fpsTone(30.0))
        assertEquals(HudTone.Poor, SessionHudFormat.fpsTone(12.0))
        assertEquals(HudTone.Unknown, SessionHudFormat.fpsTone(null))
        assertTrue(SessionHudFormat.batteryLow(HudReading(batteryPercent = 15)))
        assertFalse(SessionHudFormat.batteryLow(HudReading(batteryPercent = 15, charging = true)))
        assertFalse(SessionHudFormat.batteryLow(HudReading(batteryPercent = 16)))
        assertFalse(SessionHudFormat.batteryLow(HudReading()))
    }

    @Test
    fun latencyIsReadOnlyFromItsOwnToken() {
        val line = "id=3 route=Local state=Running fallback=None first_present=1 present_latency_ms=23.5 running"
        assertEquals(23.5, PresentSubmit.fromStatus(line)!!, 0.0001)
        assertNull(PresentSubmit.fromStatus("id=3 first_present=1 running"))
        assertNull(PresentSubmit.fromStatus("x present_latency_ms=abc"))
        assertNull(PresentSubmit.fromStatus("xpresent_latency_ms=4"))
        assertNull(PresentSubmit.fromStatus(null))
        // Native order: after usable_present; absent until there is a frame.
        assertEquals(4.2, PresentSubmit.fromStatus("first_present=1 usable_present=1 present_latency_ms=4.2")!!, 0.0001)
        assertNull(PresentSubmit.fromStatus("first_present=0 usable_present=0"))
    }

    @Test
    fun chordHintOnlyForGamepadsAndOnlyAFewTimes() {
        assertTrue(SessionChordHint.shouldShow(gamepadConnected = true, shownBefore = 0, alreadyThisSession = false))
        assertFalse(SessionChordHint.shouldShow(gamepadConnected = false, shownBefore = 0, alreadyThisSession = false))
        assertFalse(SessionChordHint.shouldShow(gamepadConnected = true, shownBefore = 0, alreadyThisSession = true))
        assertFalse(SessionChordHint.shouldShow(gamepadConnected = true, shownBefore = SessionChordHint.MAX_SHOWS, alreadyThisSession = false))
        assertTrue(SessionChordHint.shouldShow(gamepadConnected = true, shownBefore = SessionChordHint.MAX_SHOWS - 1, alreadyThisSession = false))
        assertTrue(HomeUiText.chordHint.contains("选择") && HomeUiText.chordHint.contains("开始"))
    }

    @Test
    fun shortcutsListOnlyWhatThisBuildHandles() {
        val keys = SessionMenuPolicy.shortcuts.map { it.first }
        assertEquals(listOf(HomeUiText.controlsChordKeys, HomeUiText.controlsBackKeys, HomeUiText.controlsMoveKeys,
            HomeUiText.controlsConfirmKeys, HomeUiText.controlsCloseKeys), keys)
        // The chord the sheet names is the one SessionMenuChord listens to.
        val chord = SessionMenuChord()
        assertEquals(ChordDecision.Forward, chord.onKey(android.view.KeyEvent.KEYCODE_BUTTON_SELECT, true))
        assertTrue(chord.onKey(android.view.KeyEvent.KEYCODE_BUTTON_START, true) is ChordDecision.Open)
        assertEquals(HomeUiText.hudMenu, SessionMenuText.hud)
        assertEquals(HomeUiText.controlsMenu, SessionMenuText.controls)
    }

    @Test
    fun performanceShortcutRestoresTheLastVisibleMode() {
        for (mode in listOf(HudMode.Minimal, HudMode.Pro, HudMode.Standard)) {
            assertEquals(HudMode.Off, mode.toggled(HudMode.Standard.id))
            assertEquals(mode, HudMode.Off.toggled(mode.id))
        }
        for (previous in listOf(null, "unknown", HudMode.Off.id)) {
            assertEquals(HudMode.Standard, HudMode.Off.toggled(previous))
        }
    }
}
