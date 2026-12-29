package com.langame.lunet

import java.io.File
import java.io.IOException
import kotlin.math.roundToLong

/** A local snapshot of the latest SteamPipe directory response and the transfers that followed it. */
internal data class SteamDownloadRecord(
    val at: String,
    val sources: Int?,
    val bytesPerSecond: Long?,
    val timeouts: Int,
) {
    companion object {
        private val entry = Regex("""\[(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)] (.*)""")
        private val directory = Regex("""^Got (\d{1,5}) download sources and \d+ caching proxies via ContentServerDirectoryService::BYieldingGetServersForSteamPipe\b""")
        private val rate = Regex("""Current download rate: (\d{1,9}(?:[.,]\d{1,6})?) Mbps""")

        fun read(steam: File): SteamDownloadRecord? {
            val logs = File(steam, "logs")
            if (!DiagnosticSessionLogs.isRealDirectory(steam) || !DiagnosticSessionLogs.isRealDirectory(logs)) return null
            val file = DiagnosticSessionLogs.regular(File(logs, "content_log.txt")) ?: return null
            val tail = try {
                DiagnosticSessionLogs.tailText(file, 64 * 1024)
            } catch (_: IOException) {
                // Steam rotates or truncates this file while it is running.
                return null
            }
            var record: SteamDownloadRecord? = null
            for (line in tail.lineSequence()) {
                if (line.length > 4096) continue
                val (time, message) = entry.matchEntire(line)?.destructured ?: continue
                when {
                    message.startsWith("Client version:") -> record = null
                    message.startsWith("Got ") -> {
                        val count = directory.find(message)?.groupValues?.get(1)?.toInt() ?: continue
                        record = SteamDownloadRecord(time, count, null, 0)
                    }
                    message.startsWith("Current download rate:") -> {
                        val value = rate.matchEntire(message)?.groupValues?.get(1) ?: continue
                        val bytesPerSecond = (value.replace(',', '.').toDouble() * 125_000).roundToLong()
                        record = SteamDownloadRecord(time, record?.sources, bytesPerSecond, record?.timeouts ?: 0)
                    }
                    message.startsWith("HTTP (") && (message.contains("ERROR: timeout", ignoreCase = true) ||
                        message.contains("timed out", ignoreCase = true)) -> {
                        val previous = record ?: SteamDownloadRecord(time, null, null, 0)
                        record = previous.copy(timeouts = previous.timeouts + 1)
                    }
                }
            }
            return record
        }
    }
}
