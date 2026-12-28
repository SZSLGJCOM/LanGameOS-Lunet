package com.langame.lunet

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Handler
import android.os.Looper
import android.util.LruCache
import java.io.File
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executor
import java.util.concurrent.Executors

/** Reuse the installed library's covers and the app cache before requesting Steam CDN artwork. */
internal class SteamCoverStore(context: Context) {
    private val app = context.applicationContext
    private val cacheDir by lazy { File(app.cacheDir, "steam-covers") }
    private val main = Handler(Looper.getMainLooper())
    private val memory = object : LruCache<Pair<String, Kind>, Bitmap>(16 * 1024 * 1024) {
        override fun sizeOf(key: Pair<String, Kind>, value: Bitmap) = value.allocationByteCount
    }
    private val work = CoverArtWork(heroIo, prefetchIo)
    private val heroes = queue(Kind.Hero, Executor { task -> work.execute { task.run() } })
    private val portraits = queue(Kind.Portrait, portraitIo)
    private var closed = false
    @Volatile private var libraryCovers: Map<String, String> = emptyMap()

    fun bindLibrary(games: List<SteamGame>) {
        libraryCovers = games.mapNotNull { game -> game.localCoverPath?.let { game.appId to it } }.toMap()
    }

    enum class Kind { Hero, Portrait }

    private fun queue(kind: Kind, io: Executor) = CoverLoadQueue<String, Bitmap>(
        io, Executor { main.post(it) }, newestFirst = kind == Kind.Hero,
        read = { appId -> download(appId, kind) },
        remember = { appId, bitmap -> memory.put(appId to kind, bitmap) },
    )

    /** Same full-size hero/cache file as load; no callbacks, decoding or I/O on the caller. */
    fun prefetchHero(appId: String): AutoCloseable {
        if (closed || portraits.busy || heroes.busy) return AutoCloseable {}
        return work.prefetch { cancelled ->
            val target = file(appId, Kind.Hero)
            if (!target.isFile || target.length() < 32) download(appId, Kind.Hero, cancelled)?.recycle()
        }
    }

    fun file(appId: String, kind: Kind): File {
        val suffix = if (kind == Kind.Hero) "hero" else "portrait"
        return File(cacheDir, "${appId}_$suffix.jpg")
    }

    fun url(appId: String, kind: Kind): String =
        if (kind == Kind.Hero) SteamCoverUrls.hero(appId) else SteamCoverUrls.portrait(appId)

    /** Synchronous UI lookup. A miss goes through [load], never a disk read. */
    fun memoryBitmap(appId: String, kind: Kind): Bitmap? = memory.get(appId to kind)

    /** Full-resolution, disk-only lookup for the takeover's background threads. */
    fun cachedBitmap(appId: String, kind: Kind): Bitmap? {
        val target = file(appId, kind)
        if (!target.isFile || target.length() < 32) return null
        return runCatching { BitmapFactory.decodeFile(target.absolutePath) }.getOrNull()
    }

    fun load(appId: String, kind: Kind, done: (Bitmap?) -> Unit) {
        // The takeover can call from its cache worker. The queue and its subscribers belong to main.
        if (Looper.myLooper() !== main.looper) {
            main.post { load(appId, kind, done) }
            return
        }
        if (closed) return
        work.cancelPrefetch()
        memoryBitmap(appId, kind)?.let { done(it); return }
        (if (kind == Kind.Hero) heroes else portraits).load(appId, done)
    }

    private fun download(appId: String, kind: Kind, cancelled: (() -> Boolean)? = null): Bitmap? {
        fun stopped() = cancelled?.invoke() == true
        if (stopped()) return null
        val target = file(appId, kind)
        // A 600 x 900 portrait only needs 300 x 450 pixels on the shelf. Keep full bytes on disk.
        val options = BitmapFactory.Options().apply { if (kind == Kind.Portrait) inSampleSize = 2 }
        if (target.isFile && target.length() >= 32) {
            BitmapFactory.decodeFile(target.absolutePath, options)?.let { return it }
        }
        libraryCovers[appId]?.let { path ->
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(path, bounds)
            val portrait = bounds.outHeight > bounds.outWidth
            if (bounds.outWidth > 0 && bounds.outHeight > 0 && portrait == (kind == Kind.Portrait)) {
                val local = BitmapFactory.Options().apply { inSampleSize = 1 }
                val limit = if (portrait) 600 else 1920
                while (maxOf(bounds.outWidth, bounds.outHeight) / local.inSampleSize > limit) {
                    local.inSampleSize *= 2
                }
                BitmapFactory.decodeFile(path, local)?.let { return it }
            }
        }
        val connection = (URL(url(appId, kind)).openConnection() as HttpURLConnection).apply {
            connectTimeout = 4_000
            readTimeout = 6_000
            instanceFollowRedirects = true
            setRequestProperty("Accept", "image/jpeg,image/*")
        }
        try {
            if (connection.responseCode !in 200..299) return null
            val bytes = connection.inputStream.use { input ->
                val output = ByteArrayOutputStream()
                val chunk = ByteArray(8192)
                while (!stopped()) {
                    val count = input.read(chunk)
                    if (count < 0) break
                    output.write(chunk, 0, count)
                }
                output.toByteArray()
            }
            if (stopped() || bytes.size < 32) return null
            // Invalid/failed speculative responses must never poison the formal cache.
            val bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options) ?: return null
            target.parentFile?.mkdirs()
            val tmp = File.createTempFile("${target.name}.", ".part", target.parentFile)
            try {
                if (stopped()) { bitmap.recycle(); return null }
                tmp.writeBytes(bytes)
                if (stopped()) { bitmap.recycle(); return null }
                // Only foreground keeps the old non-atomic fallback. Speculation can simply miss.
                if (!tmp.renameTo(target) && cancelled == null) target.writeBytes(bytes)
                return bitmap
            } finally { tmp.delete() }
        } catch (_: Exception) {
            return if (stopped() || !target.isFile) null else BitmapFactory.decodeFile(target.absolutePath, options)
        } finally {
            connection.disconnect()
        }
    }

    /** Drop old-page callbacks immediately, even if the current request is in a blocking read. */
    fun cancelLoads() {
        work.cancelPrefetch()
        heroes.cancel()
        portraits.cancel()
    }

    fun trimMemory() = memory.evictAll()

    fun shutdown() {
        if (Looper.myLooper() !== main.looper) {
            main.post { shutdown() }
            return
        }
        closed = true
        cancelLoads()
        trimMemory()
    }

    private companion object {
        // App-wide: a slow portrait must never hold up the selected game's backdrop.
        val heroIo = Executors.newSingleThreadExecutor { Thread(it, "lunet-steam-hero").apply { isDaemon = true } }
        val portraitIo = Executors.newSingleThreadExecutor { Thread(it, "lunet-steam-covers").apply { isDaemon = true } }
        // App-wide, one low-priority still fetch. Not shared with visible image work.
        val prefetchIo = Executors.newFixedThreadPool(1) { task ->
            Thread(task, "lunet-hero-prefetch").apply { isDaemon = true; priority = Thread.MIN_PRIORITY }
        }
    }
}

internal object SteamCoverUrls {
    private const val CDN = "https://cdn.cloudflare.steamstatic.com/steam/apps"

    fun hero(appId: String): String = "$CDN/${appId.trim()}/library_hero.jpg"

    fun portrait(appId: String): String = "$CDN/${appId.trim()}/library_600x900.jpg"
}
