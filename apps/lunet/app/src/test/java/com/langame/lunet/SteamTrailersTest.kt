package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Local appdetails samples only (`src/test/resources/steam-trailers`); no network. */
class SteamTrailersTest {
    private fun sample(name: String): String =
        requireNotNull(javaClass.getResourceAsStream("/steam-trailers/$name")) { name }.bufferedReader().use { it.readText() }

    @Test
    fun detailsUrlIsPublicMoviesFilterOnly() {
        assertEquals("https://store.steampowered.com/api/appdetails?appids=440&filters=movies", SteamTrailers.detailsUrl("440"))
        assertNull(SteamTrailers.detailsUrl("440&cc=us"))
        assertNull(SteamTrailers.detailsUrl(""))
        assertNull(SteamTrailers.detailsUrl("12345678901"))
    }

    @Test
    fun hlsOnlyMoviesGiveNoTrailer() {
        // 440 has only hls_h264 / dash streams: never handed to MediaPlayer, the hero keeps its still.
        assertNull(SteamTrailers.parse("440", sample("appdetails-hls.json")))
    }

    @Test
    fun legacyMp4PreferredOverWebmAndUpgradedToHttps() {
        val t = SteamTrailers.parse("620", sample("appdetails-legacy-mp4.json"))!!
        assertEquals("81613", t.movieId)
        assertEquals(TrailerFormat.Mp4, t.format)
        assertEquals("https://cdn.akamai.steamstatic.com/steam/apps/81613/movie_max.mp4?t=1452903069", t.url)
        assertEquals("https://cdn.akamai.steamstatic.com/steam/apps/81613/movie.293x165.jpg?t=1452903069", t.thumbnail)
    }

    @Test
    fun webmUsedWhenNoMp4AndStreamOnlyMovieSkipped() {
        val t = SteamTrailers.parse("570", sample("appdetails-webm-only.json"))!!
        assertEquals("2040250", t.movieId)
        assertEquals(TrailerFormat.WebM, t.format)
        assertEquals("https://cdn.akamai.steamstatic.com/steam/apps/2040250/movie_max.webm?t=1447376742", t.url)
    }

    @Test
    fun mp4FallsBackTo480WhenMaxIsUnusable() {
        val body = """{"620":{"success":true,"data":{"movies":[{"id":7,"mp4":{"max":"https://evil.example/steam/apps/7/m.mp4",
            "480":"https://cdn.akamai.steamstatic.com/steam/apps/7/movie480.mp4"}}]}}}"""
        assertEquals("https://cdn.akamai.steamstatic.com/steam/apps/7/movie480.mp4", SteamTrailers.parse("620", body)?.url)
    }

    @Test
    fun noMoviesFailureAndWrongAppGiveNothing() {
        assertNull(SteamTrailers.parse("1234560", sample("appdetails-no-movies.json")))
        assertNull(SteamTrailers.parse("999999", sample("appdetails-failure.json")))
        assertNull(SteamTrailers.parse("621", sample("appdetails-legacy-mp4.json")))
        assertNull(SteamTrailers.parse("440", "not json"))
        assertNull(SteamTrailers.parse("440", "{\"440\":{\"success\":true,\"data\":{\"movies\":[{\"id\":1,"))
    }

    @Test
    fun rejectsForeignHostsUserInfoPortsOtherMoviesAndStreams() {
        assertNull(SteamTrailers.parse("440", sample("appdetails-foreign-host.json")))
        assertNull(SteamTrailers.imageUrl("https://evil.example/movie.jpg"))
        assertNull(SteamTrailers.mediaUrl("https://cdn.akamai.steamstatic.com/steam/apps/1/../2/movie_max.mp4", "440", "1", TrailerFormat.Mp4))
        assertNull(SteamTrailers.mediaUrl("ftp://cdn.akamai.steamstatic.com/steam/apps/1/movie_max.mp4", "440", "1", TrailerFormat.Mp4))
        assertNull(SteamTrailers.mediaUrl("https://cdn.akamai.steamstatic.com/steam/apps/1/movie_max.webm", "440", "1", TrailerFormat.Mp4))
        // Stream manifests never pass, even on the Steam CDN.
        assertNull(SteamTrailers.mediaUrl("https://video.akamai.steamstatic.com/store_trailers/440/1/a/1/hls_264_master.m3u8", "440", "1", TrailerFormat.Mp4))
        assertNull(SteamTrailers.mediaUrl("https://video.akamai.steamstatic.com/store_trailers/440/1/a/1/dash_h264.mpd", "440", "1", TrailerFormat.WebM))
    }

    @Test
    fun miniJsonReadsEscapesNumbersAndNesting() {
        val v = MiniJson.parse("""{"a":[1,-2.5e1,true,false,null],"b":"x\"\\\/\u4e2d\n","c":{}}""") as Map<*, *>
        assertEquals(listOf(1L, -25.0, true, false, null), v["a"])
        assertEquals("x\"\\/中\n", v["b"])
        assertEquals(emptyMap<String, Any?>(), v["c"])
        assertNull(MiniJson.parse("[1,]"))
        assertNull(MiniJson.parse("{} trailing"))
        assertNull(MiniJson.parse("[".repeat(100) + "]".repeat(100)))
    }
}
