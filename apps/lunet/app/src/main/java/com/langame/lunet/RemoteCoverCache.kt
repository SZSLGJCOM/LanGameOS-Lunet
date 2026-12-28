package com.langame.lunet

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import java.io.File
import java.io.IOException
import java.net.URL
import javax.net.ssl.HttpsURLConnection

/** Both sources supply their own allowlisted HTTPS URLs. Cache only complete, decodable images. */
internal class RemoteCoverCache(
    private val root: File,
    private val region: ((String, String?) -> String?)? = null,
) {
    @Volatile private var githubResetSeconds = 0L

    fun load(key: String, refresh: Boolean = false, sources: () -> Sequence<String>): Bitmap? {
        val cached = File(root, LocalCoverArt.key(key, null, 0) + ".img")
        if (!refresh && cached.length() in 1..MAX_BYTES) decode(cached)?.let { return it }
        if (!root.isDirectory && !root.mkdirs() && !root.isDirectory) return null
        var failure: IOException? = null
        for (url in sources().distinct()) {
            val tmp = File.createTempFile("cover-", ".part", root)
            try {
                val image = try { fetch(url, tmp) } catch (error: IOException) {
                    failure = error
                    continue
                }
                if (Thread.currentThread().isInterrupted) return null
                if (image == null) continue
                if (tmp.renameTo(cached)) trim()
                return image
            } finally {
                tmp.delete()
            }
        }
        if (failure != null) throw failure
        return null
    }

    @Synchronized
    private fun trim() {
        val files = root.listFiles { file -> file.extension == "img" }.orEmpty()
        var total = files.sumOf { it.length() }
        if (total <= CACHE_BYTES) return
        for (file in files.sortedBy { it.lastModified() }) {
            val size = file.length()
            if (file.delete()) total -= size
            if (total <= CACHE_BYTES) break
        }
    }

    private fun fetch(url: String, tmp: File, allowRegion: Boolean = true): Bitmap? {
        val connection = URL(url).openConnection() as HttpsURLConnection
        try {
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 4_000
            connection.readTimeout = 6_000
            val github = connection.url.host == "api.github.com"
            if (github) {
                if (System.currentTimeMillis() / 1000 < githubResetSeconds) return null
                connection.setRequestProperty("User-Agent", "LanGameOS-Lunet")
                connection.setRequestProperty("Accept", "application/vnd.github.raw+json")
            } else connection.setRequestProperty("Accept", "image/*")
            val status = connection.responseCode
            if (github && connection.getHeaderField("X-RateLimit-Remaining") == "0") {
                githubResetSeconds = connection.getHeaderField("X-RateLimit-Reset")?.toLongOrNull() ?: 0L
            }
            if (status == 302 && allowRegion) {
                val mirror = region?.invoke(url, connection.getHeaderField("Location")) ?: return null
                return fetch(mirror, tmp, allowRegion = false)
            }
            if (status != 200) {
                android.util.Log.d("LunetCovers", "${connection.url.host} HTTP $status")
                return null
            }
            if (connection.contentLengthLong > MAX_BYTES) return null
            connection.inputStream.use { input ->
                tmp.outputStream().use { out ->
                    var total = 0L
                    val buffer = ByteArray(16 * 1024)
                    while (!Thread.currentThread().isInterrupted) {
                        val count = input.read(buffer)
                        if (count == -1) break
                        total += count
                        if (total > MAX_BYTES) return null
                        out.write(buffer, 0, count)
                    }
                    if (Thread.currentThread().isInterrupted ||
                        connection.contentLengthLong >= 0 && total != connection.contentLengthLong) return null
                }
            }
            return decode(tmp)
        } catch (failure: IOException) {
            android.util.Log.d("LunetCovers", "${connection.url.host} ${failure.javaClass.simpleName}")
            throw failure
        } finally {
            connection.disconnect()
        }
    }

    private fun decode(file: File): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, bounds)
        if (bounds.outWidth !in 1..8192 || bounds.outHeight !in 1..8192) return null
        val options = BitmapFactory.Options().apply { inSampleSize = 1 }
        while (maxOf(bounds.outWidth, bounds.outHeight) / options.inSampleSize > 900) options.inSampleSize *= 2
        return BitmapFactory.decodeFile(file.path, options)
    }

    companion object {
        private const val MAX_BYTES = 5L * 1024 * 1024
        private const val CACHE_BYTES = 80L * 1024 * 1024
    }
}
