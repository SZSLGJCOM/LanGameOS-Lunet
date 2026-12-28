package com.langame.lunet

import android.content.Context
import android.os.SystemClock
import java.io.File
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.LinkOption

/** One archived Linux session log: what the guest left in its runtime directory when it ended. */
internal data class SessionLog(
    /** Source end time in Unix milliseconds, 13 digits; also the directory name. */
    val id: String,
    val endedAtMs: Long,
    /** `reason=` of the guest's `stderr_tail` (see [DiagnosticTriage.sessionEnd]). */
    val reason: String,
    val sizeBytes: Long,
    /** Archived file name → content. Read lazily by [DiagnosticSessionLogs.read]. */
    val files: List<String>,
    /** Session type code (`steam`, `vkcube`, …) when the session start was recorded; else null. */
    val kind: String? = null,
)

/** Which local items a keep-count and an age limit remove. Pure. */
internal object LocalRetention {
    /** [items] are `id to createdAtMs`, any order; returns the ids to delete (oldest first). */
    fun excess(items: List<Pair<String, Long>>, keep: Int, nowMs: Long, maxAgeMs: Long?): List<String> {
        val newest = items.sortedByDescending { it.second }
        val over = newest.drop(keep.coerceAtLeast(0))
        val old = if (maxAgeMs == null) emptyList() else newest.filter { nowMs - it.second > maxAgeMs }
        return (over + old).distinctBy { it.first }.sortedBy { it.second }.map { it.first }
    }
}

/**
 * Archive of the Linux session logs. The runtime directory keeps only the last session's files
 * (`stderr_tail`, `guest-stage.log`, …), overwritten by the next session; this copies them, once
 * per session end, into `noBackupFiles/session-logs/<endedAtMs>/` so the diagnostics page can list
 * sessions with date and size and share or delete each one.
 *
 * Write-time redaction ([DiagnosticRedaction]) is the first layer; packaging redacts again. Only
 * the [SOURCES] names are read, only regular files (a symbolic link is skipped, never followed),
 * and only their last [MAX_SOURCE_BYTES]. Deletion is limited to directories named like [ID]
 * directly below [root]. Call [archiveLatest] only while no session runs.
 */
internal class DiagnosticSessionLogs(private val runtimeDir: File, private val root: File) {
    /** [kindOf] maps the session end time to the recorded session type, when known. */
    fun archiveLatest(
        startedAtOf: (Long) -> Long? = { null },
        nowWallMs: Long? = null,
        uptimeMs: Long? = null,
        kindOf: (Long) -> String? = { null },
    ): SessionLog? {
        val tail = regular(File(runtimeDir, STDERR_TAIL)) ?: return null
        val id = tail.lastModified().takeIf { it > 0 }?.toString()?.padStart(13, '0') ?: return null
        if (!ID.matches(id)) return null
        val target = File(root, id)
        if (target.exists()) return null
        if (!root.isDirectory && !root.mkdirs()) return null
        val staging = File(root, ".$id.tmp")
        staging.deleteRecursively()
        if (!staging.mkdirs()) return null
        var reason = "unknown"
        for ((source, archived) in SOURCES) {
            val file = regular(File(runtimeDir, source)) ?: continue
            val text = tailText(file, MAX_SOURCE_BYTES)
            if (source == STDERR_TAIL) reason = reasonOf(text)
            File(staging, archived).writeText(DiagnosticRedaction.redact(text))
        }
        val kind = kindOf(id.toLong())?.takeIf { KIND.matches(it) }?.let { "kind=$it\n" }.orEmpty()
        File(staging, META).writeText("reason=$reason\nendedAtMs=${id.toLong()}\n$kind")
        val wall = nowWallMs ?: System.currentTimeMillis()
        val uptime = uptimeMs ?: uptimeElapsedMs()
        val estimate = SessionRestartEstimate.note(wall, uptime, startedAtOf(id.toLong()))
        File(staging, SessionRestartEstimate.FILE).writeText(estimate.text)
        if (!staging.renameTo(target)) {
            staging.deleteRecursively()
            return null
        }
        return entry(target)
    }

    /** Newest first. */
    fun list(): List<SessionLog> = (root.listFiles() ?: emptyArray())
        .filter { ID.matches(it.name) && isRealDirectory(it) }
        .mapNotNull(::entry)
        .sortedByDescending { it.endedAtMs }

    /** Archived files of [id] in archive order, or empty. */
    fun read(id: String): List<Pair<String, String>> {
        val dir = owned(id) ?: return emptyList()
        return archivedNames().mapNotNull { name ->
            regular(File(dir, name))?.let { name to it.readText() }
        }
    }

    fun delete(id: String): Boolean {
        val dir = owned(id) ?: return false
        (dir.listFiles() ?: emptyArray()).forEach { Files.deleteIfExists(it.toPath()) }
        return dir.delete()
    }

    fun clear(): Int = list().count { delete(it.id) }

    /** Applies the keep-count and [MAX_AGE_MS]; returns how many were removed. */
    fun retain(keep: Int, nowMs: Long): Int =
        LocalRetention.excess(list().map { it.id to it.endedAtMs }, keep, nowMs, MAX_AGE_MS).count(::delete)

    /**
     * [SystemClock.elapsedRealtime] is the production source. Android unit-test
     * stubs throw; 0 then means "uptime unavailable", and with no session start
     * the estimate stays a fallback rather than a restart wording.
     */
    private fun uptimeElapsedMs(): Long =
        runCatching { SystemClock.elapsedRealtime() }.getOrDefault(0L)

    private fun entry(dir: File): SessionLog? {
        val meta = regular(File(dir, META))?.readLines().orEmpty()
        val reason = meta.firstOrNull { it.startsWith("reason=") }?.removePrefix("reason=") ?: "unknown"
        val files = archivedNames().filter { regular(File(dir, it)) != null }
        val size = (dir.listFiles() ?: emptyArray()).filter { regular(it) != null }.sumOf { it.length() }
        val kind = meta.firstOrNull { it.startsWith("kind=") }?.removePrefix("kind=")?.takeIf { KIND.matches(it) }
        return SessionLog(dir.name, dir.name.toLongOrNull() ?: return null, reason, size, files, kind)
    }

    /** [id]'s directory when it is a real directory directly below [root]. */
    private fun owned(id: String): File? {
        if (!ID.matches(id)) return null
        val dir = File(root, id)
        if (!isRealDirectory(dir)) return null
        return dir.takeIf { it.canonicalFile.parentFile == root.canonicalFile }
    }

    internal companion object {
        const val STDERR_TAIL = "stderr_tail"
        const val META = "meta.txt"
        const val MAX_SOURCE_BYTES = 256 * 1024
        const val MAX_AGE_MS = 30L * 24 * 60 * 60 * 1000
        const val DEFAULT_KEEP = 10
        val KEEP_CHOICES = listOf(5, 10, 20)
        val ID = Regex("\\d{13}")
        val KIND = Regex("[a-z0-9]{1,16}")

        /** Runtime file → archived name. The order is the package order. */
        val SOURCES = listOf(
            STDERR_TAIL to "stderr.log",
            "guest-stage.log" to "stage.log",
            "guest-stage.last" to "stage-last.log",
            "steam_present_unavailable.marker" to "steam-present.log",
        )

        fun archivedNames(): List<String> = SOURCES.map { it.second } + SessionRestartEstimate.FILE

        fun forApp(context: Context) = DiagnosticSessionLogs(File(context.filesDir, "guest/run"),
            File(context.noBackupFilesDir, "session-logs"))

        fun reasonOf(stderrTail: String): String =
            stderrTail.lineSequence().firstOrNull()?.takeIf { it.startsWith("reason=") }?.removePrefix("reason=")
                ?.trim()?.takeIf { Regex("[a-z0-9_-]{1,40}").matches(it) } ?: "unknown"

        fun regular(file: File): File? = file.takeIf { Files.isRegularFile(it.toPath(), LinkOption.NOFOLLOW_LINKS) }

        fun isRealDirectory(file: File) = Files.isDirectory(file.toPath(), LinkOption.NOFOLLOW_LINKS)

        fun tailText(file: File, maximumBytes: Int): String = RandomAccessFile(file, "r").use { input ->
            val start = (input.length() - maximumBytes).coerceAtLeast(0)
            input.seek(start)
            val bytes = ByteArray((input.length() - start).toInt())
            input.readFully(bytes)
            String(bytes, Charsets.UTF_8)
        }
    }
}
