package com.langame.lunet

import java.io.File
import java.io.InputStream
import java.io.RandomAccessFile

/** One server object in a joined download. The resume offset on disk is always absolute. */
internal class ComponentVolume(
    private val start: Long,
    size: Long,
    val offset: Long,
    private val total: Long,
) {
    private val end = start + size

    init { require(start >= 0 && offset in start until end && end <= total) }

    val range: String? get() = if (offset > start) "bytes=${offset - start}-" else null

    fun receive(
        part: File,
        decision: String,
        length: Long,
        input: InputStream,
        cancelled: () -> Boolean,
        window: DownloadRateWindow? = null,
        progress: (Long, Long) -> Unit,
    ) {
        var cursor = when (decision) {
            "restart" -> start // HTTP 200 ignores Range. Keep all earlier volumes.
            "append" -> offset
            else -> error(uiText(R.string.setup_volume_invalid_response))
        }
        val initial = cursor
        if (length >= 0 && length != end - cursor) throw DownloadInterrupted(uiText(R.string.setup_volume_bad_length))
        if (cancelled()) throw DownloadCancelled()
        RandomAccessFile(part, "rw").use { out ->
            check(out.length() == offset) { uiText(R.string.setup_volume_progress_changed) }
            if (cursor < offset) out.setLength(cursor)
            out.seek(cursor)
            val buffer = ByteArray(64 * 1024)
            while (true) {
                if (cancelled()) throw DownloadCancelled()
                val count = DownloadRetry.networkRead { input.read(buffer) }
                if (count < 0) break
                check(cursor + count <= end) { uiText(R.string.setup_volume_too_large) }
                out.write(buffer, 0, count)
                cursor += count
                progress(cursor, total)
                window?.check(cursor - initial, end - cursor)
            }
            out.fd.sync()
        }
        if (cursor < end) throw DownloadInterrupted(uiText(R.string.setup_volume_interrupted, cursor, total))
    }
}
