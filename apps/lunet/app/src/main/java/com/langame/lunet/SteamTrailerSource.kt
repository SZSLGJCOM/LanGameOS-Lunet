package com.langame.lunet

import java.io.ByteArrayOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.URL

/** GET of a public URL; null on any failure. Called on a background thread only. */
internal fun interface TrailerFetcher {
    fun get(url: String): String?
}

/**
 * Plain public GET: no cookies (the app installs no `CookieHandler`), no auth header, no HTTP
 * cache, no redirects (a redirect counts as failure), short timeouts, body capped at
 * [SteamTrailers.MAX_BODY_BYTES].
 */
internal object HttpTrailerFetcher : TrailerFetcher {
    override fun get(url: String): String? {
        val connection = runCatching { URL(url).openConnection() as HttpURLConnection }.getOrNull() ?: return null
        return try {
            connection.connectTimeout = 4_000
            connection.readTimeout = 6_000
            connection.instanceFollowRedirects = false
            connection.useCaches = false
            connection.setRequestProperty("Accept", "application/json")
            if (connection.responseCode != 200) return null
            connection.inputStream.use { input ->
                val out = ByteArrayOutputStream()
                val buffer = ByteArray(16 * 1024)
                while (true) {
                    val n = input.read(buffer)
                    if (n < 0) break
                    out.write(buffer, 0, n)
                    if (out.size() > SteamTrailers.MAX_BODY_BYTES) return null
                }
                out.toString(Charsets.UTF_8.name())
            }
        } catch (_: Exception) {
            null
        } finally {
            connection.disconnect()
        }
    }
}

/**
 * Small file cache of trailer lookups in `cacheDir/steam-trailers/<appid>.txt`: a found trailer
 * for [HIT_TTL_MS], "no trailer" (Steam answered, nothing playable) for [MISS_TTL_MS]. Network
 * failures are not cached. Written to `.part` and renamed, so a torn write is never read.
 */
internal class TrailerCache(private val dir: File, private val clock: () -> Long = System::currentTimeMillis) {
    data class Entry(val trailer: SteamTrailer?, val fetchedAt: Long)

    fun read(appId: String): Entry? {
        if (!SteamTrailers.validAppId(appId)) return null
        val lines = runCatching { file(appId).readLines() }.getOrNull() ?: return null
        if (lines.size < 2 || lines[0] != VERSION) return null
        val at = lines[1].toLongOrNull() ?: return null
        if (lines.size == 2) return Entry(null, at)
        if (lines.size != 6) return null
        val format = TrailerFormat.entries.firstOrNull { it.name == lines[2] } ?: return null
        val url = SteamTrailers.mediaUrl(lines[4], appId, lines[3], format) ?: return null
        return Entry(SteamTrailer(appId, lines[3], url, format, lines[5].ifEmpty { null }?.let(SteamTrailers::imageUrl)), at)
    }

    fun fresh(entry: Entry): Boolean {
        val age = clock() - entry.fetchedAt
        return age >= 0 && age < if (entry.trailer != null) HIT_TTL_MS else MISS_TTL_MS
    }

    fun write(appId: String, trailer: SteamTrailer?) {
        if (!SteamTrailers.validAppId(appId)) return
        val body = buildString {
            append(VERSION).append('\n').append(clock())
            if (trailer != null) {
                append('\n').append(trailer.format.name).append('\n').append(trailer.movieId)
                append('\n').append(trailer.url).append('\n').append(trailer.thumbnail ?: "")
            }
        }
        runCatching {
            dir.mkdirs()
            val target = file(appId)
            val part = File(dir, target.name + ".part")
            part.writeText(body)
            if (!part.renameTo(target)) { target.writeText(body); part.delete() }
        }
    }

    private fun file(appId: String) = File(dir, "$appId.txt")

    companion object {
        const val VERSION = "v2"
        const val HIT_TTL_MS = 24L * 60 * 60 * 1000
        const val MISS_TTL_MS = 6L * 60 * 60 * 1000
    }
}

/**
 * Trailer lookup for the hero: fresh cache, else one public appdetails request. A failed request
 * falls back to a stale cached trailer (or none, so the hero keeps its still). Blocking: call it
 * off the main thread, and only when [HeroVideoPolicy.lookupAllowed].
 */
internal class SteamTrailerSource(
    private val cache: TrailerCache,
    private val fetcher: TrailerFetcher = HttpTrailerFetcher,
) {
    fun lookup(appId: String): SteamTrailer? {
        val url = SteamTrailers.detailsUrl(appId) ?: return null
        val cached = cache.read(appId)
        if (cached != null && cache.fresh(cached)) return cached.trailer
        val body = fetcher.get(url) ?: return cached?.trailer
        if (!answered(appId, body)) return cached?.trailer
        val trailer = SteamTrailers.parse(appId, body)
        cache.write(appId, trailer)
        return trailer
    }

    /** Steam gave a well-formed answer for this app (so "no trailer" may be cached). */
    private fun answered(appId: String, body: String): Boolean =
        ((MiniJson.parse(body) as? Map<*, *>)?.get(appId) as? Map<*, *>)?.containsKey("success") == true
}
