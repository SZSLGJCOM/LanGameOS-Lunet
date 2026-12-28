package com.langame.lunet

import android.view.KeyEvent
import java.util.Locale
import java.util.TimeZone
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionMenuTest {
    private val select = KeyEvent.KEYCODE_BUTTON_SELECT
    private val start = KeyEvent.KEYCODE_BUTTON_START
    private val a = KeyEvent.KEYCODE_BUTTON_A

    @Test
    fun backTogglesToolbarInPlayAndKeepsStartupControlsReachable() {
        fun back(live: Boolean = true, failed: Boolean = false, importing: Boolean = false, covered: Boolean = false) =
            SessionMenuPolicy.backAction(live, failed, importing, covered)
        assertEquals(SessionBackAction.ToggleToolbar, back())
        assertEquals(SessionBackAction.OpenMenu, back(covered = true))
        for (covered in listOf(true, false)) {
            assertEquals(SessionBackAction.Close, back(live = false, covered = covered))
            assertEquals(SessionBackAction.Close, back(failed = true, covered = covered))
            assertEquals(SessionBackAction.Close, back(importing = true, covered = covered))
        }
    }

    @Test
    fun menuOffersResumeFirstAndEndLast() {
        assertEquals(
            listOf(SessionMenuItem.Resume, SessionMenuItem.Home, SessionMenuItem.Input, SessionMenuItem.ReportProblem, SessionMenuItem.End),
            SessionMenuPolicy.items,
        )
    }

    @Test
    fun menuPutsReportProblemBeforeTheExits() {
        assertEquals("报告问题", SessionMenuText.reportProblem)
        assertEquals(HomeUiText.exportDiagnosticsDesc, SessionMenuText.reportProblemDescription)
        assertTrue(SessionMenuItem.ReportProblem in SessionMenuPolicy.items)
        val short = SessionMenuPolicy.items
        assertEquals(SessionMenuItem.Resume, short.first())
        assertEquals(SessionMenuItem.End, short.last())
        assertTrue(short.indexOf(SessionMenuItem.ReportProblem) < short.indexOf(SessionMenuItem.End))
        val desktop = SessionMenuPolicy.menu(exitDesktop = true)
        assertEquals(listOf(SessionMenuItem.ExitDesktop, SessionMenuItem.End), desktop.takeLast(2))
        assertTrue(desktop.indexOf(SessionMenuItem.ReportProblem) < desktop.indexOf(SessionMenuItem.ExitDesktop))
    }

    @Test
    fun otherKeysAndSingleChordKeysStillReachTheGuest() {
        val chord = SessionMenuChord()
        assertEquals(ChordDecision.Forward, chord.onKey(a, true))
        assertEquals(ChordDecision.Forward, chord.onKey(a, false))
        assertEquals(ChordDecision.Forward, chord.onKey(select, true))
        assertEquals(ChordDecision.Forward, chord.onKey(select, false))
        assertEquals(ChordDecision.Forward, chord.onKey(start, true))
        assertEquals(ChordDecision.Forward, chord.onKey(start, false))
    }

    @Test
    fun selectThenStartOpensTheMenuAndReleasesSelectToTheGuest() {
        val chord = SessionMenuChord()
        assertEquals(ChordDecision.Forward, chord.onKey(select, true))
        assertEquals(ChordDecision.Open(listOf(select)), chord.onKey(start, true))
        assertEquals(ChordDecision.Consume, chord.onKey(start, false))
        assertEquals(ChordDecision.Consume, chord.onKey(select, false))
        // Both releases swallowed: the next presses are ordinary guest keys again.
        assertEquals(ChordDecision.Forward, chord.onKey(start, true))
        assertEquals(ChordDecision.Forward, chord.onKey(start, false))
    }

    @Test
    fun startThenSelectWorksTheSameWay() {
        val chord = SessionMenuChord()
        assertEquals(ChordDecision.Forward, chord.onKey(start, true))
        assertEquals(ChordDecision.Open(listOf(start)), chord.onKey(select, true))
        assertEquals(ChordDecision.Consume, chord.onKey(select, false))
        assertEquals(ChordDecision.Consume, chord.onKey(start, false))
    }

    @Test
    fun twoPadsCannotOpenTheMenuTogetherOrSwallowEachOthersReleases() {
        val chord = SessionMenuChord()
        assertEquals(ChordDecision.Forward, chord.onKey(select, true, 3))
        assertEquals(ChordDecision.Forward, chord.onKey(start, true, 7))
        assertEquals(ChordDecision.Open(listOf(select)), chord.onKey(start, true, 3))
        assertEquals(ChordDecision.Forward, chord.onKey(start, false, 7))
        assertEquals(ChordDecision.Consume, chord.onKey(start, false, 3))
        assertEquals(ChordDecision.Consume, chord.onKey(select, false, 3))
    }

    @Test
    fun unplugDropsOnlyThatPadsPendingChordAndUnseenReleasesEvenWhenIdsAreReused() {
        val chord = SessionMenuChord()
        chord.onKey(select, true, 3)
        chord.onKey(start, true, 7)
        chord.releaseDevice(3)
        assertEquals(ChordDecision.Forward, chord.onKey(start, true, 3))
        assertEquals(ChordDecision.Open(listOf(start)), chord.onKey(select, true, 7))
        chord.releaseDevice(7)
        assertEquals(ChordDecision.Forward, chord.onKey(select, true, 7))
        assertEquals(ChordDecision.Open(listOf(start)), chord.onKey(select, true, 3))
    }

    @Test
    fun resetForgetsReleasesThatWentToAnotherWindow() {
        val chord = SessionMenuChord()
        chord.onKey(select, true)
        chord.onKey(start, true)
        // The menu took focus; the releases never came back here.
        chord.reset()
        assertEquals(ChordDecision.Forward, chord.onKey(select, true))
        assertEquals(ChordDecision.Forward, chord.onKey(select, false))
    }

    @Test
    fun copyIsPresentAndNamesTheChord() {
        for (text in listOf(
            SessionMenuText.menuTitle, SessionMenuText.resume, SessionMenuText.home, SessionMenuText.input,
            SessionMenuText.end, SessionMenuText.confirmTitle, SessionMenuText.confirmBody,
            SessionMenuText.reportProblem, SessionMenuText.reportProblemDescription,
        )) {
            assertTrue(text.isNotBlank())
        }
        assertTrue(SessionMenuText.menuBody.contains("选择") && SessionMenuText.menuBody.contains("开始"))
    }

    @Test
    fun guestLocaleEnvPublishesTagZoneAndOffset() {
        val values = GuestLocaleEnv.values(
            Locale.forLanguageTag("zh-Hans-CN"), TimeZone.getTimeZone("Asia/Shanghai"), 1_700_000_000_000L,
        ).toMap()
        assertEquals("zh-Hans-CN", values[GuestLocaleEnv.LOCALE_ENV])
        assertEquals("Asia/Shanghai", values[GuestLocaleEnv.TZ_ENV])
        assertEquals("28800", values[GuestLocaleEnv.TZ_OFFSET_ENV])
        val west = GuestLocaleEnv.values(Locale.US, TimeZone.getTimeZone("America/New_York"), 1_700_000_000_000L).toMap()
        assertEquals("en-US", west[GuestLocaleEnv.LOCALE_ENV])
        assertEquals("-18000", west[GuestLocaleEnv.TZ_OFFSET_ENV])
    }
}
