package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HeroVideoPolicyTest {
    private val trailer = SteamTrailer("620", "81613", "https://cdn.akamai.steamstatic.com/steam/apps/81613/movie_max.mp4", TrailerFormat.Mp4, null)
    private val ok = HeroVideoConditions(
        unmetered = true, powerSave = false, lowMemory = false, animatorScale = 1f, sessionRunning = false,
        homeForeground = true, heroVisible = true, trailer = trailer, alreadyPlayed = false,
    )

    @Test
    fun playsOnlyWhenEveryConditionHolds() {
        assertNull(HeroVideoPolicy.block(ok))
        assertTrue(HeroVideoPolicy.canPlay(ok))
        assertEquals(HeroVideoBlock.Metered, HeroVideoPolicy.block(ok.copy(unmetered = false)))
        assertEquals(HeroVideoBlock.PowerSave, HeroVideoPolicy.block(ok.copy(powerSave = true)))
        assertEquals(HeroVideoBlock.LowMemory, HeroVideoPolicy.block(ok.copy(lowMemory = true)))
        assertEquals(HeroVideoBlock.AnimationsOff, HeroVideoPolicy.block(ok.copy(animatorScale = 0f)))
        assertEquals(HeroVideoBlock.SessionRunning, HeroVideoPolicy.block(ok.copy(sessionRunning = true)))
        assertEquals(HeroVideoBlock.NotForeground, HeroVideoPolicy.block(ok.copy(homeForeground = false)))
        assertEquals(HeroVideoBlock.HeroHidden, HeroVideoPolicy.block(ok.copy(heroVisible = false)))
        assertEquals(HeroVideoBlock.NoTrailer, HeroVideoPolicy.block(ok.copy(trailer = null)))
        assertEquals(HeroVideoBlock.AlreadyPlayed, HeroVideoPolicy.block(ok.copy(alreadyPlayed = true)))
    }

    @Test
    fun lookupNeverOnMeteredOrDuringSession() {
        assertTrue(HeroVideoPolicy.lookupAllowed(ok.copy(trailer = null)))
        assertFalse(HeroVideoPolicy.lookupAllowed(ok.copy(trailer = null, unmetered = false)))
        assertFalse(HeroVideoPolicy.lookupAllowed(ok.copy(trailer = null, sessionRunning = true)))
        assertFalse(HeroVideoPolicy.lookupAllowed(ok.copy(alreadyPlayed = true)))
    }

    @Test
    fun fadeTiming() {
        assertEquals(28_400L, HeroVideoPolicy.fadeOutAtMs(30_000))
        assertEquals(0L, HeroVideoPolicy.fadeOutAtMs(1_000))
        assertNull(HeroVideoPolicy.fadeOutAtMs(-1))
    }

    @Test
    fun onlyAFullPlayCountsAndErrorsAreNotRetried() {
        val plays = HeroVideoPlays()
        for (stop in listOf(HeroVideoStop.SelectionChanged, HeroVideoStop.Pause, HeroVideoStop.TabChanged,
            HeroVideoStop.Launch, HeroVideoStop.Takeover, HeroVideoStop.LowMemory,
            HeroVideoStop.NetworkMetered, HeroVideoStop.NetworkLost)) {
            plays.onStop("steam:440", stop)
            assertFalse(stop.name, HeroVideoPolicy.countsAsPlayed(stop))
            assertNull(stop.name, plays.block("steam:440"))
        }
        plays.onStop("steam:440", HeroVideoStop.Ended)
        assertTrue(plays.wasPlayed("steam:440"))
        assertEquals(HeroVideoBlock.AlreadyPlayed, plays.block("steam:440"))
        plays.onStop("steam:730", HeroVideoStop.Error)
        assertFalse(plays.wasPlayed("steam:730"))
        assertTrue(plays.failed("steam:730"))
        assertEquals(HeroVideoBlock.FailedThisRun, plays.block("steam:730"))
        assertNull(plays.block("steam:10"))
    }
}
