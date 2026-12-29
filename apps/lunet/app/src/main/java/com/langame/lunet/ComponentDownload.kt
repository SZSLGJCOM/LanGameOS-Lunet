package com.langame.lunet

import java.io.EOFException
import java.io.IOException
import java.net.HttpURLConnection
import java.net.SocketException
import java.net.SocketTimeoutException
import java.net.URL
import java.net.UnknownHostException
import java.util.concurrent.CancellationException
import javax.net.ssl.SSLException

/** The user cancelled the transfer; the part file is kept and the next attempt resumes there. Never retried. */
internal class DownloadCancelled : CancellationException(uiText(R.string.setup_download_cancelled))

/**
 * The transfer stopped for a reason that may clear up on its own (stream ended early, server
 * busy). Bytes already received stay in the part file.
 */
internal class DownloadInterrupted(message: String) : IOException(message)

internal class SlowDownload : IOException()

/** Measure only bytes received on this connection. Keep the final 512 KiB on the open socket. */
internal class DownloadRateWindow(private val clock: () -> Long = System::nanoTime) {
    private var start = clock()
    private var bytes = 0L

    fun check(written: Long, remaining: Long, now: Long = clock()) {
        val elapsed = now - start
        if (remaining <= 512 * 1024 || elapsed < 8_000_000_000L) return
        if (written - bytes < elapsed / 1_000_000_000.0 * 128 * 1024) throw SlowDownload()
        start = now
        bytes = written
    }
}

/** Reapply Range, proxy and timeouts at every hop. The caller owns only the final connection. */
internal object ComponentDownload {
    private val redirects = setOf(301, 302, 303, 307, 308)

    fun open(
        initial: URL,
        allowRedirect: (URL) -> Boolean,
        connect: (URL) -> HttpURLConnection,
    ): HttpURLConnection {
        var url = initial
        repeat(6) { hop ->
            val connection = connect(url)
            var handOff = false
            try {
                connection.instanceFollowRedirects = false
                if (DownloadRetry.networkRead { connection.responseCode } !in redirects) {
                    handOff = true
                    return connection
                }
                val location = connection.getHeaderField("Location")
                check(hop < 5 && !location.isNullOrBlank()) { uiText(R.string.setup_download_redirect_missing) }
                val next = try {
                    URL(url, location).toURI().toURL()
                } catch (_: Exception) {
                    error(uiText(R.string.setup_download_invalid_redirect))
                }
                check(next.userInfo == null && next.ref == null &&
                    (next.protocol == "https" || url.protocol == "http" && next.protocol == "http") &&
                    allowRedirect(next)) { uiText(R.string.setup_download_untrusted_redirect) }
                url = next
            } finally {
                if (!handOff) connection.disconnect()
            }
        }
        error(uiText(R.string.setup_download_redirects))
    }

    fun reviewedOrigin(target: URL, urls: List<String>): Boolean = urls.any {
        val source = URL(it)
        source.protocol == target.protocol && source.host.equals(target.host, ignoreCase = true) &&
            (if (source.port < 0) source.defaultPort else source.port) ==
            (if (target.port < 0) target.defaultPort else target.port)
    }
}

/** Shown while [ComponentManager.downloadAndInstall] waits before trying again. */
internal data class RetryNotice(
    /** 1-based number of the retry about to happen. */
    val retry: Int,
    /** Retries allowed for this download in total. */
    val retries: Int,
    val delayMs: Long,
    val cause: Throwable,
    /** True when the next attempt uses another configured source (mirror). */
    val switchesSource: Boolean,
)

/** Keep the last successful mirror across volumes. A failed detour returns to
 * the working route within the original per-volume retry budget. */
internal class ComponentMirrors(val urls: List<String>, private val automatic: Boolean) {
    private val retries = DownloadRetry.retries(urls.size)
    private val unavailable = mutableSetOf<Int>()
    private var attempt = 0
    private var slow: Int? = null
    var index = 0
        private set

    val monitorSpeed get() = automatic && attempt == 0 && urls.size > 1

    fun nextVolume() {
        attempt = 0
        slow = null
        unavailable.clear()
    }

    private class Missing : IOException(uiText(R.string.setup_network_error))

    fun checkStatus(status: Int) {
        if (urls.size > 1 && (status == 403 || status == 404 || status == 410)) throw Missing()
        if (DownloadRetry.transientStatus(status)) throw DownloadInterrupted(uiText(R.string.setup_http_error, status))
    }

    /** A null notice means switch immediately, without a countdown or an error dialog. */
    fun retry(failure: Exception): RetryNotice? {
        if (attempt >= retries) throw failure
        when (failure) {
            is Missing -> unavailable += index
            is SlowDownload -> if (!monitorSpeed) throw failure
            else -> if (!DownloadRetry.retryable(failure)) throw failure
        }
        val previous = index
        val fallback = slow
        index = fallback ?: (1..urls.size).asSequence()
            .map { DownloadRetry.sourceIndex(previous + it, urls.size) }
            .firstOrNull { it !in unavailable } ?: throw failure
        slow = if (failure is SlowDownload) previous else null
        attempt++
        if (failure is Missing || failure is SlowDownload || fallback != null) return null
        return RetryNotice(attempt, retries, DownloadRetry.delayMs(attempt), failure, previous != index)
    }
}

/**
 * Bounded automatic retry of one component download. Only failures of the connection itself are
 * retried; everything decided by Rust (unexpected HTTP status, Range mismatch, size or digest
 * errors), local disk errors and cancellation stop at once and are explained by the caller.
 * Each attempt asks Rust for the resume offset again, so a retry continues from the part file.
 */
internal object DownloadRetry {
    /** Waits before retry 1, 2, 3; the last value repeats when more sources need a turn. */
    private val delaysMs = longArrayOf(2_000, 5_000, 10_000)

    /** Retries after the first attempt: three, or enough to give every configured source one try. */
    fun retries(sources: Int): Int = maxOf(delaysMs.size, sources - 1)

    fun delayMs(retry: Int): Long = delaysMs[(retry - 1).coerceIn(0, delaysMs.size - 1)]

    /** Source used by attempt [attempt] (0-based): the primary first, then each mirror in turn. */
    fun sourceIndex(attempt: Int, sources: Int): Int = if (sources <= 1) 0 else attempt % sources

    /** HTTP statuses that mean "try again later" rather than "this request is wrong". */
    fun transientStatus(status: Int): Boolean = status == 408 || status == 429 || status in 500..599

    // Android may report a truncated HTTP body as ProtocolException or a plain IOException.
    // Only wrap the network operation, never a part-file write, fsync or validation step.
    inline fun <T> networkRead(read: () -> T): T = try {
        read()
    } catch (failure: IOException) {
        if (retryable(failure)) throw failure
        throw DownloadInterrupted(uiText(R.string.setup_download_interrupted)).apply { initCause(failure) }
    }

    fun retryable(error: Throwable): Boolean = when (error) {
        is DownloadCancelled -> false
        is DownloadInterrupted, is SocketTimeoutException, is SocketException, is UnknownHostException,
        is SSLException, is EOFException -> true
        else -> false
    }
}
