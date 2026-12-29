package com.langame.lunet

import java.io.IOException
import java.net.URL
import java.util.concurrent.Callable
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors

/** Only the file selected by the Steam ARM64 manifest may move between these origins. */
internal object SteamCdn {
    const val PRIMARY = "client-update.steamstatic.com"
    val hosts = listOf(PRIMARY, "client-update.fastly.steamstatic.com", "client-update.akamai.steamstatic.com")
    const val SAMPLE_BYTES = 512 * 1024

    fun allows(url: URL, manifest: Boolean): Boolean =
        url.protocol == "https" && url.userInfo == null && url.port in listOf(-1, 443) &&
            if (manifest) url.host == PRIMARY else url.host in hosts

    fun matchesRange(value: String?, first: Long, last: Long, total: Long): Boolean =
        value == "bytes $first-$last/$total"

    data class Sample(val host: String, val bytes: ByteArray)

    /** The winner supplies the next bytes of the archive. Losing requests never write to disk. */
    fun fastest(candidates: List<String>, fetch: (String) -> ByteArray): Sample? {
        val pool = Executors.newFixedThreadPool(candidates.size)
        try {
            return pool.invokeAny(candidates.map { host ->
                Callable {
                    val bytes = fetch(host)
                    if (bytes.size != SAMPLE_BYTES) throw IOException("Incomplete Steam CDN sample")
                    Sample(host, bytes)
                }
            })
        } catch (e: ExecutionException) {
            // A server can ignore a bounded Range while still serving a normal download.
            if (e.cause !is IOException) throw e
            return null
        } finally {
            pool.shutdownNow()
        }
    }

    /** Reconsider a route below 128 KiB/s over a full window, never on an isolated slow read. */
    class RateWindow(startNs: Long) {
        private var start = startNs
        private var bytes = 0L

        fun slow(nowNs: Long, written: Long): Boolean {
            val elapsed = nowNs - start
            if (elapsed < 8_000_000_000L) return false
            val slow = (written - bytes) * 1_000_000_000L < elapsed * 128 * 1024
            start = nowNs
            bytes = written
            return slow
        }
    }
}
