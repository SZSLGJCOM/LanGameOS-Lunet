package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SteamTrailerSourceTest {
    @get:Rule val tmp = TemporaryFolder()

    private val body = requireNotNull(javaClass.getResourceAsStream("/steam-trailers/appdetails-legacy-mp4.json")).bufferedReader().use { it.readText() }
    private var now = 1_000_000L
    private val requested = mutableListOf<String>()

    private fun source(answer: (String) -> String?) =
        SteamTrailerSource(TrailerCache(tmp.root, clock = { now }), TrailerFetcher { url -> requested += url; answer(url) })

    @Test
    fun fetchesOnceThenServesFromCache() {
        val s = source { body }
        val first = s.lookup("620")!!
        assertEquals("81613", first.movieId)
        assertEquals(first, s.lookup("620"))
        assertEquals(listOf("https://store.steampowered.com/api/appdetails?appids=620&filters=movies"), requested)
    }

    @Test
    fun expiredHitRefetchesAndNetworkFailureKeepsStale() {
        source { body }.lookup("620")
        now += TrailerCache.HIT_TTL_MS + 1
        val stale = source { null }.lookup("620")
        assertEquals("81613", stale?.movieId)
        assertEquals(2, requested.size)
    }

    @Test
    fun answeredMissIsCachedButGarbageIsNot() {
        val miss = source { "{\"620\":{\"success\":true,\"data\":[]}}" }
        assertNull(miss.lookup("620"))
        assertNull(miss.lookup("620"))
        assertEquals(1, requested.size)
        now += TrailerCache.MISS_TTL_MS + 1
        requested.clear()
        val garbage = source { "<html>busy</html>" }
        assertNull(garbage.lookup("620"))
        assertNull(garbage.lookup("620"))
        assertEquals(2, requested.size)
    }

    @Test
    fun badAppIdNeverFetches() {
        assertNull(source { body }.lookup("../620"))
        assertEquals(emptyList<String>(), requested)
    }

    @Test
    fun tamperedCacheFileIsIgnored() {
        source { body }.lookup("620")
        java.io.File(tmp.root, "620.txt").writeText("v2\n$now\nHls\n81613\nhttps://video.akamai.steamstatic.com/store_trailers/620/x.m3u8\n")
        requested.clear()
        assertEquals("81613", source { body }.lookup("620")?.movieId)
        assertEquals(1, requested.size)
    }

    @Test
    fun streamOnlyAnswerIsCachedAsMiss() {
        val hls = requireNotNull(javaClass.getResourceAsStream("/steam-trailers/appdetails-hls.json")).bufferedReader().use { it.readText() }
        val s = source { hls }
        assertNull(s.lookup("440"))
        assertNull(s.lookup("440"))
        assertEquals(1, requested.size)
    }

    @Test
    fun cacheOfAnOlderVersionIsRefetched() {
        java.io.File(tmp.root, "620.txt").writeText("v1\n$now\nMp4\n81613\nhttps://cdn.akamai.steamstatic.com/steam/apps/81613/movie_max.mp4\n\n")
        assertEquals("81613", source { body }.lookup("620")?.movieId)
        assertEquals(1, requested.size)
    }
}
