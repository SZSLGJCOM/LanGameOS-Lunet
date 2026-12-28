package com.langame.lunet

import java.net.URI

/** Direct-file trailer formats `MediaPlayer` plays without Media3. HLS / DASH are not trailers here. */
internal enum class TrailerFormat(val extension: String) { Mp4(".mp4"), WebM(".webm") }

/** One playable Steam store trailer of [appId]; [url] passed [SteamTrailers.mediaUrl]. */
internal data class SteamTrailer(
    val appId: String,
    val movieId: String,
    val url: String,
    val format: TrailerFormat,
    val thumbnail: String?,
)

/**
 * Steam public store data for hero trailers: `store.steampowered.com/api/appdetails` with
 * `filters=movies`. Read-only public data: no account, cookie, key or token is sent.
 *
 * Since 2025 `movies[]` entries carry `dash_av1`, `dash_h264` and `hls_h264` (streams under
 * `video.akamai.steamstatic.com/store_trailers/<appid>/…`); older entries have direct files in
 * `mp4.{480,max}` and `webm.{480,max}`. Only direct files are used: highlighted movies first, then
 * listing order; per movie `mp4.max`, `mp4.480`, `webm.max`, `webm.480`. HLS and DASH are never
 * handed to `MediaPlayer`: an app whose movies are stream-only gets no trailer (the hero keeps its
 * still image).
 */
internal object SteamTrailers {
    const val MAX_BODY_BYTES = 512 * 1024
    private val STEAM_HOST = Regex("""^[a-z0-9.-]+\.steamstatic\.com$""")

    fun validAppId(appId: String): Boolean = appId.length in 1..10 && appId.all { it in '0'..'9' }

    fun detailsUrl(appId: String): String? =
        if (validAppId(appId)) "https://store.steampowered.com/api/appdetails?appids=$appId&filters=movies" else null

    /** The trailer to play from an appdetails body; null for `success:false`, no movies or bad data. */
    fun parse(appId: String, body: String): SteamTrailer? {
        if (!validAppId(appId) || body.length > MAX_BODY_BYTES) return null
        val root = MiniJson.parse(body) as? Map<*, *> ?: return null
        val entry = root[appId] as? Map<*, *> ?: return null
        if (entry["success"] != true) return null
        // With filters=movies an app without movies answers `"data": []`.
        val data = entry["data"] as? Map<*, *> ?: return null
        val movies = (data["movies"] as? List<*>)?.mapNotNull { it as? Map<*, *> } ?: return null
        val ordered = movies.filter { it["highlight"] == true } + movies.filter { it["highlight"] != true }
        for (movie in ordered) {
            val id = when (val raw = movie["id"]) {
                is Number -> raw.toLong().takeIf { it > 0 }?.toString()
                is String -> raw.takeIf { s -> s.isNotEmpty() && s.all { it in '0'..'9' } }
                else -> null
            } ?: continue
            val thumbnail = (movie["thumbnail"] as? String)?.let(::imageUrl)
            for (format in TrailerFormat.entries) {
                val files = movie[format.name.lowercase()] as? Map<*, *> ?: continue
                listOf(files["max"], files["480"]).filterIsInstance<String>()
                    .firstNotNullOfOrNull { mediaUrl(it, appId, id, format) }
                    ?.let { return SteamTrailer(appId, id, it, format, thumbnail) }
            }
        }
        return null
    }

    /**
     * Accepts only Steam CDN media of this app: https (http is upgraded), a `*.steamstatic.com`
     * host, no user info or port, and a direct file `/steam/apps/<movieid>/…` ending in the
     * format's extension (`.mp4` / `.webm`; the query is not part of the path).
     */
    fun mediaUrl(raw: String, appId: String, movieId: String, format: TrailerFormat): String? {
        val uri = steamUri(raw) ?: return null
        val path = uri.rawPath ?: return null
        val ok = path.startsWith("/steam/apps/$movieId/") && path.endsWith(format.extension)
        return if (ok && !path.contains("..")) uri.toString() else null
    }

    /** Thumbnail of a movie: Steam CDN image over https, else none. */
    fun imageUrl(raw: String): String? {
        val uri = steamUri(raw) ?: return null
        val path = uri.rawPath ?: return null
        return if (!path.contains("..") && (path.endsWith(".jpg") || path.endsWith(".png"))) uri.toString() else null
    }

    private fun steamUri(raw: String): URI? {
        if (raw.length > 1024 || raw.any { it.isWhitespace() }) return null
        val upgraded = if (raw.startsWith("http://")) "https://" + raw.removePrefix("http://") else raw
        val uri = runCatching { URI(upgraded) }.getOrNull() ?: return null
        val host = uri.host?.lowercase() ?: return null
        if (uri.scheme != "https" || uri.rawUserInfo != null || uri.port != -1 || !STEAM_HOST.matches(host)) return null
        return uri
    }
}

/**
 * Minimal JSON reader for small public responses (objects → Map, arrays → List, numbers → Long or
 * Double). `org.json` is not used so the parser runs in plain JVM unit tests.
 */
internal object MiniJson {
    private const val MAX_DEPTH = 64
    private val jsonNumber = Regex("""-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?""")

    fun parse(text: String, strict: Boolean = false): Any? = runCatching {
        val p = Parser(text, strict)
        val value = p.value(0)
        p.skipWs()
        if (p.i != text.length) null else value
    }.getOrNull()

    private class Parser(val s: String, val strict: Boolean) {
        var i = 0

        fun skipWs() { while (i < s.length && s[i] in " \t\r\n") i++ }

        fun value(depth: Int): Any? {
            require(depth <= MAX_DEPTH)
            skipWs()
            require(i < s.length)
            return when (s[i]) {
                '{' -> obj(depth)
                '[' -> arr(depth)
                '"' -> str()
                't' -> word("true", true)
                'f' -> word("false", false)
                'n' -> word("null", null)
                else -> num()
            }
        }

        fun obj(depth: Int): Map<String, Any?> {
            val out = LinkedHashMap<String, Any?>()
            i++; skipWs()
            if (s[i] == '}') { i++; return out }
            while (true) {
                skipWs(); require(s[i] == '"')
                val key = str()
                if (strict) require(key !in out)
                skipWs(); require(s[i] == ':'); i++
                out[key] = value(depth + 1)
                skipWs()
                val c = s[i++]
                if (c == '}') return out
                require(c == ',')
            }
        }

        fun arr(depth: Int): List<Any?> {
            val out = ArrayList<Any?>()
            i++; skipWs()
            if (s[i] == ']') { i++; return out }
            while (true) {
                out += value(depth + 1)
                skipWs()
                val c = s[i++]
                if (c == ']') return out
                require(c == ',')
            }
        }

        fun str(): String {
            val b = StringBuilder()
            i++
            while (true) {
                val c = s[i++]
                when {
                    c == '"' -> return b.toString()
                    c == '\\' -> when (val e = s[i++]) {
                        '"', '\\', '/' -> b.append(e)
                        'b' -> b.append('\b')
                        'f' -> b.append('\u000C')
                        'n' -> b.append('\n')
                        'r' -> b.append('\r')
                        't' -> b.append('\t')
                        'u' -> {
                            val hex = s.substring(i, i + 4)
                            if (strict) require(hex.all { it in "0123456789abcdefABCDEF" })
                            b.append(hex.toInt(16).toChar())
                            i += 4
                        }
                        else -> error("escape")
                    }
                    c < ' ' -> error("control")
                    else -> b.append(c)
                }
            }
        }

        fun word(w: String, v: Any?): Any? { require(s.startsWith(w, i)); i += w.length; return v }

        fun num(): Any {
            val start = i
            while (i < s.length && s[i] in "+-0123456789.eE") i++
            val t = s.substring(start, i)
            require(t.isNotEmpty() && (!strict || jsonNumber.matches(t)))
            return t.toLongOrNull() ?: t.toDouble().also { if (strict) require(it.isFinite()) }
        }
    }
}
