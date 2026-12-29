package com.langame.lunet

import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

internal fun UpdateFile.cachedIn(directory: File): File =
    File(directory, sha256 + if (name.endsWith(".apk")) ".apk" else ".json")

/** All files are app-private and named by the expected digest. Only the OS installs a verified APK. */
internal class UpdateTransfer(
    private val allowed: (String) -> Boolean,
    private val cancelled: () -> Boolean,
    private val autoSwitch: Boolean = false,
    private val clock: () -> Long = System::nanoTime,
    private val connect: (URL) -> HttpURLConnection = { it.openConnection() as HttpURLConnection },
) {
    private fun active() {
        if (cancelled() || Thread.currentThread().isInterrupted) throw DownloadCancelled()
    }

    private fun open(address: String, offset: Long, metadata: Boolean): HttpURLConnection {
        check(allowed(address)) { uiText(R.string.update_untrusted_address) }
        val connection = ComponentDownload.open(URL(address), { allowed(it.toString()) }) { url ->
            active()
            connect(url).apply {
                connectTimeout = if (metadata) 4500 else 10000
                readTimeout = if (metadata) 5000 else 20000
                useCaches = false
                setRequestProperty("Accept-Encoding", "identity")
                if (offset > 0) setRequestProperty("Range", "bytes=$offset-")
            }
        }
        if (!connection.contentEncoding.orEmpty().let { it.isBlank() || it.equals("identity", true) }) {
            connection.disconnect()
            error(uiText(R.string.update_unsupported_encoding))
        }
        return connection
    }

    fun document(url: String): String {
        val start = System.nanoTime()
        val connection = open(url, 0, true)
        try {
            check(connection.responseCode == 200)
            val declared = connection.contentLengthLong
            require(declared <= UpdateProtocol.MAX_DOCUMENT)
            val bytes = connection.inputStream.use {
                readDocument(it) {
                    active()
                    check(System.nanoTime() - start < 15_000_000_000L)
                }
            }
            check(declared < 0 || declared == bytes.size.toLong())
            return bytes.decodeToString(throwOnInvalidSequence = true)
        } finally {
            connection.disconnect()
        }
    }

    /** True only if the server actually resumed. A 200 to a Range request already replaces the prefix. */
    private fun downloadOne(url: String, file: File, expected: Long, monitorSpeed: Boolean, progress: (Long) -> Unit): Boolean {
        val offset = file.length()
        val connection = open(url, offset, false)
        try {
            val start = when (connection.responseCode) {
                200 -> 0L
                206 -> {
                    check(offset > 0 && connection.getHeaderField("Content-Range") == "bytes $offset-${expected - 1}/$expected")
                    offset
                }
                else -> throw IOException(uiText(R.string.update_unavailable))
            }
            val length = connection.contentLengthLong
            check(length < 0 || length == expected - start)
            connection.inputStream.use { input ->
                val window = if (monitorSpeed) DownloadRateWindow(clock) else null
                copy(input, file, start, expected) { cursor ->
                    progress(cursor)
                    window?.check(cursor - start, expected - cursor)
                }
            }
            return start > 0
        } finally {
            connection.disconnect()
        }
    }

    /** Return the route that finished a verified network transfer. Cached and local reads have none. */
    fun obtain(
        spec: UpdateFile, file: File, addresses: List<String>,
        progress: (Long) -> Unit, local: (() -> InputStream)? = null,
    ): String? {
        val directory = requireNotNull(file.parentFile)
        require(directory.isDirectory || directory.mkdirs())
        active()
        if (file.length() > spec.size) check(file.delete())
        if (file.length() == spec.size && verify(file, spec)) return null
        fun checkSpace() {
            active()
            check(directory.usableSpace >= spec.size - file.length()) { uiText(R.string.update_no_space) }
        }
        // A bad digest after resuming may come from an earlier source. verify() discards
        // the combined file, so the same source gets at most one fresh, fully verified read.
        if (local != null) {
            do {
                checkSpace()
                val start = file.length()
                local().use { copy(it, file, start, spec.size, start, progress) }
                if (verify(file, spec)) return null
            } while (start > 0)
            error(uiText(R.string.update_digest_mismatch))
        }
        val pending = ArrayDeque(addresses)
        var slow: String? = null
        while (pending.isNotEmpty()) {
            val url = pending.removeFirst()
            var monitor = autoSwitch && slow == null && pending.isNotEmpty() && spec.name.endsWith(".apk")
            do {
                checkSpace()
                val resumed = try {
                    downloadOne(url, file, spec.size, monitor, progress)
                } catch (cancel: DownloadCancelled) {
                    throw cancel
                } catch (_: SlowDownload) {
                    // Reserve this source's second attempt for recovery if all alternatives fail.
                    slow = url
                    pending.addLast(url)
                    break
                } catch (_: IOException) {
                    // The other mirror may resume a truncated transfer. Never expose signed URLs.
                    break
                } catch (_: IllegalStateException) {
                    // Redirect, encoding or range mismatch. Recheck on the other mirror.
                    break
                }
                if (verify(file, spec)) return url
                monitor = false
            } while (resumed && url != slow)
            if (file.length() >= spec.size) check(file.delete())
        }
        error(uiText(R.string.update_sources_failed))
    }

    fun hasDownloadedApp(cache: File, release: UpdateRelease, installedCode: Long): Boolean {
        val spec = release.newerThan(installedCode)?.file ?: return false
        return matches(spec.cachedIn(cache), spec)
    }

    private fun matches(file: File, spec: UpdateFile): Boolean =
        file.length() == spec.size && file.inputStream().use { sha256(it, ::active) } == spec.sha256

    private fun verify(file: File, spec: UpdateFile): Boolean {
        if (matches(file, spec)) return true
        check(file.delete())
        return false
    }

    /** The output bounds are absolute. Only offline inputs need to skip bytes within the current volume. */
    fun copy(input: InputStream, file: File, start: Long, end: Long, skip: Long = 0, progress: (Long) -> Unit) {
        check(start == 0L || file.length() == start)
        require(skip in 0..start)
        val buffer = ByteArray(128 * 1024)
        var remaining = skip
        // Some SAF streams cannot seek. Drain those in chunks before touching the saved prefix.
        while (remaining > 0) {
            active()
            val skipped = input.skip(minOf(remaining, 4L * 1024 * 1024))
            val count = if (skipped > 0) skipped
                else input.read(buffer, 0, minOf(remaining, buffer.size.toLong()).toInt()).toLong()
            if (count <= 0 || count > remaining) throw IOException(uiText(R.string.update_incomplete_file))
            remaining -= count
        }
        active()
        java.io.FileOutputStream(file, start > 0).use { output ->
            var written = start
            while (written < end) {
                active()
                val count = input.read(buffer, 0, minOf(buffer.size.toLong(), end - written).toInt())
                if (count <= 0) throw IOException(uiText(R.string.update_incomplete_download))
                output.write(buffer, 0, count)
                written += count
                progress(written)
            }
            active()
            check(input.read() == -1) { uiText(R.string.update_too_large) }
        }
    }

    companion object {
        fun sha256(input: InputStream, checkActive: () -> Unit = {}): String {
            val digest = MessageDigest.getInstance("SHA-256")
            val buffer = ByteArray(128 * 1024)
            while (true) {
                checkActive()
                val n = input.read(buffer)
                if (n < 0) return digest.digest().toHexString()
                digest.update(buffer, 0, n)
            }
        }

        fun readDocument(input: InputStream, checkActive: () -> Unit = {}): ByteArray {
            val buffer = ByteArray(8192)
            val output = ByteArrayOutputStream()
            while (true) {
                checkActive()
                val count = input.read(buffer)
                if (count < 0) break
                require(output.size() + count <= UpdateProtocol.MAX_DOCUMENT)
                output.write(buffer, 0, count)
            }
            return output.toByteArray()
        }
    }
}
