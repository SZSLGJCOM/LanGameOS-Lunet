package com.langame.lunet

import com.langame.lunet.SteamClientSnapshot.Download
import com.langame.lunet.SteamClientSnapshot.Phase
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test

class SteamClientSnapshotTest {
    private fun progress(done: Long?, total: Long?, phase: Phase = Phase.Downloading) =
        Download("11", "Game", false, phase, done, total)

    @Test
    fun profileLoggingOmitsPersonalData() {
        val account = SteamClientSnapshot.Account("76561198000000002", "潮汐")
        assertFalse(account.toString().contains(account.steamId64))
        assertFalse(account.toString().contains("潮汐"))
    }

    @Test
    fun percentageUsesOnlyTheCurrentPhaseAndReservesCompletionForSteam() {
        assertEquals(50, progress(2_500_000_000, 5_000_000_000).percent)
        assertEquals(25, progress(100, 400).percent)
        assertEquals(30, progress(240, 800, Phase.Staging).percent)
        assertNull(progress(null, null, Phase.Pending).percent)
        assertEquals(99, progress(Long.MAX_VALUE - 1, Long.MAX_VALUE).percent)
    }

    @Test
    fun malformedCountersDoNotInventPercentages() {
        for ((done, total) in listOf(75L to 0L, null to 100L, 200L to 100L, -1L to 100L)) {
            assertNull(progress(done, total).percent)
        }
    }

    @Test
    fun coverUrlsUsePublicCdn() {
        assertEquals(
            "https://cdn.cloudflare.steamstatic.com/steam/apps/570/library_hero.jpg",
            SteamCoverUrls.hero("570"),
        )
        assertEquals(
            "https://cdn.cloudflare.steamstatic.com/steam/apps/570/library_600x900.jpg",
            SteamCoverUrls.portrait("570"),
        )
    }
}
