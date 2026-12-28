package com.langame.lunet

import android.content.Context
import android.graphics.Bitmap
import android.util.LruCache
import java.io.File
import java.net.URLEncoder
import java.util.concurrent.Executors

/** The index stores the loader's board and title. For CPS-1 this is the registered title, for
 * other supported sets it is the layout ID. Only bundled catalog titles reach the network. */
internal class ArcadePosterCatalog(json: String) {
    private val boards = MiniJson.parse(json, strict = true) as? Map<*, *>

    fun entry(board: String, title: String): String? {
        val games = boards?.get(board) as? Map<*, *> ?: return null
        return games[title] as? String
    }

    fun describe(game: ArcadeGame): ArcadeGame {
        val poster = entry(game.board, game.title) ?: return game
        return game.copy(poster = poster)
    }

    companion object {
        private var bundled: ArcadePosterCatalog? = null

        @Synchronized
        fun from(context: Context): ArcadePosterCatalog = bundled ?: context.resources
            .openRawResource(R.raw.arcade_posters).bufferedReader().use { ArcadePosterCatalog(it.readText()) }
            .also { bundled = it }

        fun sources(entry: String): Sequence<String> {
            val (repo, revision) = when (entry.substringBefore('/')) {
                "NeoGeo" -> "SNK_-_Neo_Geo" to "c174624891a7f669fe5177a305bc14270f1ceb24"
                "MAME" -> "MAME" to "98a416763471b2325914712aec42b9fe7cf5d37b"
                "FBNeo" -> "FBNeo_-_Arcade_Games" to "701bce96b276cabee65970b57d8aa00926f692bc"
                else -> return emptySequence()
            }
            // Libretro replaces punctuation in database titles with underscores in its PNG names.
            val name = entry.substringAfter('/', "").replace('/', '_').replace(':', '_').replace('&', '_')
            if (name.isBlank() || ".." in name || '\\' in name) return emptySequence()
            val file = URLEncoder.encode(name, "UTF-8").replace("+", "%20")
            val path = "Named_Boxarts/$file.png"
            return sequenceOf(
                "https://cdn.jsdelivr.net/gh/libretro-thumbnails/$repo@$revision/$path",
                "https://raw.githubusercontent.com/libretro-thumbnails/$repo/$revision/$path",
                // jsDelivr can redirect to the raw host. The Contents API serves the same pinned file directly.
                "https://api.github.com/repos/libretro-thumbnails/$repo/contents/$path?ref=$revision",
            )
        }
    }
}

internal class ArcadePosters(app: Context) {
    private val cache = RemoteCoverCache(File(app.cacheDir, "arcade-posters"))
    private val memory = object : LruCache<String, Bitmap>(16 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Bitmap) = value.allocationByteCount
    }
    private data class Request(val entry: String, val refresh: Boolean)
    private val requests = CoverLoadQueue<Request, Bitmap>(
        Executors.newFixedThreadPool(3) { Thread(it, "lunet-arcade-posters") }, app.mainExecutor,
        newestFirst = false, parallelism = 3,
        read = { request ->
            cache.load(request.entry, request.refresh) { ArcadePosterCatalog.sources(request.entry) }
        },
        remember = { request, bitmap -> memory.put(request.entry, bitmap) },
    )

    fun trimMemory() = memory.evictAll()

    fun peek(game: ArcadeGame): Bitmap? = game.poster?.let(memory::get)

    fun load(entry: String, refresh: Boolean = false, ready: (Bitmap?) -> Unit): AutoCloseable =
        requests.load(Request(entry, refresh), ready)
}
